//! PDF documents (e.g. LinkedIn carousels) rendered to one JPEG per page.
//!
//! Layout inside `MEDIA_PROXY_DIR`: `pages/<key>/<n>.jpg` (n from 1) and `pages/<key>/pages.json`,
//! where `key` is the media store's key for the PDF URL. A render is written into
//! `pages/<key>.<unique>.tmp/` and renamed into place, so a half-rendered document is never served.
//!
//! The mtime of `pages.json` is the last time the document was part of the shown feed: the
//! janitor refreshes it for every document the current snapshot references and deletes the
//! directories that have been absent for longer than `MEDIA_PROXY_MAX_AGE`.

use std::{
    any::Any,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, SystemTime},
};

use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use hayro::{
    PixmapSettings, RenderCache, RenderSettings, hayro_interpret::InterpreterSettings, hayro_syntax::Pdf,
    vello_cpu::color::palette::css::WHITE,
};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tower_http::services::ServeFile;

use crate::{
    media::{
        janitor::{PAGES_DIR, PAGES_MARKER},
        store::{MediaStore, key_for},
    },
    model::{Media, MediaKind, Post},
};

/// At most this many pages of a document are rendered.
pub const MAX_PAGES: usize = 20;
pub const MAX_PDF_BYTES: u64 = 50 * 1024 * 1024;
/// Width of every rendered page in pixels.
pub const TARGET_WIDTH: u32 = 1080;
pub const JPEG_QUALITY: u8 = 85;
/// Pages that would become taller than this are rejected (also keeps the pixmap size in `u16`).
const MAX_PAGE_HEIGHT: u32 = 20_000;
/// URL prefix of rendered pages.
pub const PAGES_PREFIX: &str = "/media/pages/";
const CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageInfo {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PagesManifest {
    pub url: String,
    pub pages: Vec<PageInfo>,
    pub rendered_at: DateTime<Utc>,
}

#[derive(Clone)]
pub struct DocumentRenderer {
    store: MediaStore,
    permit: Arc<Semaphore>,
}

fn temp_dir_name(key: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{key}.{:x}{:x}{:x}.tmp",
        std::process::id(),
        nanos,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

fn panic_message(p: Box<dyn Any + Send>) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

fn plain(status: StatusCode) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        status.canonical_reason().unwrap_or(""),
    )
        .into_response()
}

/// `key` has to be 64 lowercase hex chars, `file` `<digits>.jpg`.
pub fn valid_request(key: &str, file: &str) -> bool {
    key.len() == 64
        && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && file
            .strip_suffix(".jpg")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

impl DocumentRenderer {
    pub fn new(store: MediaStore) -> Self {
        Self {
            store,
            permit: Arc::new(Semaphore::new(1)),
        }
    }

    fn pages_root(&self) -> PathBuf {
        self.store.dir().join(PAGES_DIR)
    }

    fn dir_for(&self, key: &str) -> PathBuf {
        self.pages_root().join(key)
    }

    /// Returns the pages of a document, rendering it first if necessary.
    pub async fn render(&self, url: &str) -> Result<Vec<PageInfo>, String> {
        if !self.store.is_fetchable(url) {
            return Err("URL points to a local or private address".into());
        }
        let key = key_for(url);
        if let Some(pages) = self.cached(&key).await {
            return Ok(pages);
        }
        // One render at a time; a concurrent identical request finds the result afterwards.
        let _permit = self.permit.acquire().await.map_err(|e| e.to_string())?;
        if let Some(pages) = self.cached(&key).await {
            return Ok(pages);
        }
        let started = Instant::now();
        let pdf = self.store.fetch_limited(url, MAX_PDF_BYTES).await?;
        let root = self.pages_root();
        let tmp = root.join(temp_dir_name(&key));
        let dest = self.dir_for(&key);
        let url_owned = url.to_owned();
        let tmp_clone = tmp.clone();
        let result = tokio::task::spawn_blocking(move || {
            catch_unwind(AssertUnwindSafe(|| render_to_dir(&pdf, &url_owned, &tmp_clone)))
                .unwrap_or_else(|p| Err(format!("renderer panicked: {}", panic_message(p))))
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
        let pages = match result {
            Ok(pages) => pages,
            Err(e) => {
                let _ = tokio::fs::remove_dir_all(&tmp).await;
                return Err(e);
            }
        };
        if let Err(e) = publish(&tmp, &dest).await {
            let _ = tokio::fs::remove_dir_all(&tmp).await;
            return Err(e);
        }
        tracing::info!(
            %url,
            pages = pages.len(),
            duration_ms = started.elapsed().as_millis() as u64,
            "document rendered"
        );
        Ok(pages)
    }

    /// Reads an existing manifest and marks the document as accessed.
    async fn cached(&self, key: &str) -> Option<Vec<PageInfo>> {
        let marker = self.dir_for(key).join(PAGES_MARKER);
        let json = tokio::fs::read(&marker).await.ok()?;
        let manifest: PagesManifest = serde_json::from_slice(&json).ok()?;
        Some(manifest.pages)
    }

    /// Replaces every `Document` media by one `Image` per rendered page. Documents that cannot
    /// be rendered are removed.
    pub async fn apply(&self, posts: &mut [Post]) {
        for post in posts {
            let media = std::mem::take(&mut post.media);
            for m in media {
                if m.kind != MediaKind::Document {
                    post.media.push(m);
                    continue;
                }
                match self.render(&m.original_url).await {
                    Ok(pages) => {
                        let key = key_for(&m.original_url);
                        for (i, page) in pages.iter().enumerate() {
                            post.media.push(Media {
                                kind: MediaKind::Image,
                                url: format!("{PAGES_PREFIX}{key}/{}.jpg", i + 1),
                                original_url: m.original_url.clone(),
                                width: Some(page.width),
                                height: Some(page.height),
                            });
                        }
                    }
                    Err(e) => {
                        tracing::warn!(url = %m.original_url, error = %e, "document dropped: rendering failed");
                    }
                }
            }
        }
    }

    /// Serves `GET`/`HEAD /media/pages/{key}/{file}`.
    pub async fn handle(&self, key: &str, file: &str, req_headers: &HeaderMap, head: bool) -> Response {
        if !valid_request(key, file) {
            return plain(StatusCode::NOT_FOUND);
        }
        let dir = self.dir_for(key);
        let path = dir.join(file);
        if !tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_file()) {
            return plain(StatusCode::NOT_FOUND);
        }

        let mut req = Request::new(Body::empty());
        *req.method_mut() = if head { Method::HEAD } else { Method::GET };
        for name in [header::IF_NONE_MATCH, header::IF_MODIFIED_SINCE] {
            if let Some(v) = req_headers.get(&name) {
                req.headers_mut().insert(name, v.clone());
            }
        }
        let Ok(resp) = ServeFile::new(path).try_call(req).await else {
            return plain(StatusCode::NOT_FOUND);
        };
        let mut resp = resp.map(Body::new);
        let ok = matches!(resp.status(), StatusCode::OK | StatusCode::NOT_MODIFIED);
        let headers = resp.headers_mut();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(if ok { CACHE_CONTROL } else { "no-store" }),
        );
        resp
    }
}

/// Moves the finished temp directory into place (atomic rename).
async fn publish(tmp: &Path, dest: &Path) -> Result<(), String> {
    if tokio::fs::metadata(dest.join(PAGES_MARKER)).await.is_err() {
        // Incomplete leftovers without marker are replaced.
        let _ = tokio::fs::remove_dir_all(dest).await;
    }
    match tokio::fs::rename(tmp, dest).await {
        Ok(()) => Ok(()),
        // Someone else finished the same document in the meantime.
        Err(_) if tokio::fs::metadata(dest.join(PAGES_MARKER)).await.is_ok() => {
            let _ = tokio::fs::remove_dir_all(tmp).await;
            Ok(())
        }
        Err(e) => Err(format!("could not move the rendered pages into place: {e}")),
    }
}

/// Blocking: parses the PDF, renders up to [`MAX_PAGES`] pages into `dir` and writes the manifest.
fn render_to_dir(pdf: &[u8], url: &str, dir: &Path) -> Result<Vec<PageInfo>, String> {
    let pdf = Pdf::new(pdf.to_vec()).map_err(|e| format!("invalid PDF: {e:?}"))?;
    let pages = pdf.pages();
    if pages.is_empty() {
        return Err("the PDF has no pages".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;

    let cache = RenderCache::new();
    let interpreter = InterpreterSettings::default();
    let render_settings = RenderSettings::default();
    let mut infos = Vec::new();
    for (i, page) in pages.iter().take(MAX_PAGES).enumerate() {
        let (w, h) = page.render_dimensions();
        if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
            return Err(format!("page {} has invalid dimensions", i + 1));
        }
        // Slightly above the target so the truncating cast in the renderer yields TARGET_WIDTH.
        let scale = (TARGET_WIDTH as f32 + 0.01) / w;
        if h * scale > MAX_PAGE_HEIGHT as f32 {
            return Err(format!("page {} is too tall", i + 1));
        }
        let pixmap = hayro::render(
            page,
            &cache,
            &interpreter,
            &render_settings,
            &PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: WHITE,
            },
        );
        let (pw, ph) = (pixmap.width(), pixmap.height());
        let rgb: Vec<u8> = pixmap
            .data_as_u8_slice()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|px| [px[0], px[1], px[2]])
            .collect();
        let mut jpeg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpeg, JPEG_QUALITY)
            .encode(&rgb, pw, ph, jpeg_encoder::ColorType::Rgb)
            .map_err(|e| format!("JPEG encoding failed: {e}"))?;
        std::fs::write(dir.join(format!("{}.jpg", i + 1)), jpeg).map_err(|e| e.to_string())?;
        infos.push(PageInfo {
            width: pw.into(),
            height: ph.into(),
        });
    }
    let manifest = PagesManifest {
        url: url.to_owned(),
        pages: infos.clone(),
        rendered_at: Utc::now(),
    };
    let json = serde_json::to_vec(&manifest).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(PAGES_MARKER), json).map_err(|e| e.to_string())?;
    Ok(infos)
}
