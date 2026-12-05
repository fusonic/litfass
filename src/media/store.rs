//! Disk store for proxied media.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use arc_swap::ArcSwap;
use axum::{
    body::Body,
    http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tower_http::services::ServeFile;

use super::{decode_token, guard};
use crate::model::Post;

/// Largest object that is cached (like Squid's `maximum_object_size`).
pub const MAX_OBJECT_BYTES: u64 = 2 * 1024 * 1024 * 1024;

const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
/// Entries accessed more recently than this are not touched again.
const TOUCH_AFTER: Duration = Duration::from_secs(3600);
/// Successful responses never change for a given token, so browsers may keep them forever.
/// Expiry does not depend on browser hits: the janitor keeps whatever the current snapshot
/// still references (see `janitor::sweep`).
pub const CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

/// Sidecar stored next to every cached file as `<key>.json`.
#[derive(Debug, Serialize, Deserialize)]
pub struct Sidecar {
    pub url: String,
    pub content_type: String,
    pub length: u64,
    pub etag: Option<String>,
    pub fetched_at: DateTime<Utc>,
}

struct Inner {
    dir: PathBuf,
    /// Tests only: lets the proxy fetch from local and private addresses.
    allow_private: bool,
    http: reqwest::Client,
    /// Cache keys of the URLs the current snapshot references; only these are fetched for
    /// browsers (see [`MediaStore::handle`]).
    registered: ArcSwap<HashSet<String>>,
    max_object_bytes: u64,
    /// Keys with a download in progress (single-flight).
    inflight: Mutex<HashSet<String>>,
}

#[derive(Clone)]
pub struct MediaStore(Arc<Inner>);

/// Removes the key from the in-flight set when the download task ends, however it ends.
struct InflightGuard {
    store: MediaStore,
    key: String,
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        self.store.0.inflight.lock().unwrap().remove(&self.key);
    }
}

enum Outcome {
    Stored,
    /// Not cached on purpose (too large).
    Skipped,
}

pub fn key_for(url: &str) -> String {
    Sha256::digest(url.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn temp_name(key: &str, suffix: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{key}{suffix}.{:x}{:x}{:x}.tmp",
        std::process::id(),
        nanos,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

fn plain(status: StatusCode) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        status.canonical_reason().unwrap_or(""),
    )
        .into_response()
}

impl MediaStore {
    /// `allow_private` lets the proxy fetch from local and private addresses: tests only.
    pub fn new(dir: PathBuf, allow_private: bool) -> Result<Self, reqwest::Error> {
        Ok(Self(Arc::new(Inner {
            dir,
            allow_private,
            http: guard::client(allow_private)?,
            registered: ArcSwap::default(),
            max_object_bytes: MAX_OBJECT_BYTES,
            inflight: Mutex::new(HashSet::new()),
        })))
    }

    /// Replaces the registry with the proxied URLs `posts` reference. Call it before the posts
    /// are published, so browsers never see a URL the proxy does not know yet.
    pub fn register(&self, posts: &[Post]) {
        self.0.registered.store(Arc::new(super::referenced_keys(posts)));
    }

    /// Only for tests; call before the store is cloned.
    pub fn with_max_object_bytes(mut self, max: u64) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("with_max_object_bytes must be called before cloning")
            .max_object_bytes = max;
        self
    }

    pub fn dir(&self) -> &Path {
        &self.0.dir
    }

    /// Whether the proxy may fetch `url` (see [`guard::is_fetchable`]).
    pub fn is_fetchable(&self, url: &str) -> bool {
        guard::is_fetchable(url, self.0.allow_private)
    }

    /// Downloads a URL into memory (no local or private addresses, redirects included); fails above
    /// `max` bytes.
    pub async fn fetch_limited(&self, url: &str, max: u64) -> Result<Vec<u8>, String> {
        if !self.is_fetchable(url) {
            return Err("URL points to a local or private address".into());
        }
        let resp = self
            .0
            .http
            .get(url)
            .header(header::USER_AGENT, USER_AGENT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if resp.status() != StatusCode::OK {
            return Err(format!("upstream answered {}", resp.status()));
        }
        if resp.content_length().is_some_and(|l| l > max) {
            return Err(format!("larger than {max} bytes"));
        }
        let mut out = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| e.to_string())?;
            if (out.len() + chunk.len()) as u64 > max {
                return Err(format!("larger than {max} bytes"));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }

    /// Path of the data file for a URL.
    pub fn data_path(&self, url: &str) -> PathBuf {
        self.paths(&key_for(url)).0
    }

    fn paths(&self, key: &str) -> (PathBuf, PathBuf) {
        let sub = self.0.dir.join(&key[0..2]);
        (sub.join(key), sub.join(format!("{key}.json")))
    }

    async fn read_sidecar(&self, key: &str) -> Option<Sidecar> {
        let (data, side) = self.paths(key);
        let json = tokio::fs::read(side).await.ok()?;
        let meta: Sidecar = serde_json::from_slice(&json).ok()?;
        let file = tokio::fs::metadata(data).await.ok()?;
        (file.is_file() && file.len() == meta.length).then_some(meta)
    }

    /// Starts a background download unless the URL points to a local or private address, is
    /// already cached or already being downloaded.
    pub fn prefetch(&self, url: String) {
        if !self.is_fetchable(&url) {
            return;
        }
        let key = key_for(&url);
        if !self.0.inflight.lock().unwrap().insert(key.clone()) {
            return;
        }
        let guard = InflightGuard {
            store: self.clone(),
            key: key.clone(),
        };
        let store = self.clone();
        tokio::spawn(async move {
            let _guard = guard;
            if store.read_sidecar(&key).await.is_some() {
                return;
            }
            match store.download(&url, &key).await {
                Ok(Outcome::Stored) => tracing::debug!(%url, "media cached"),
                Ok(Outcome::Skipped) => tracing::info!(%url, "media too large to cache"),
                Err(e) => tracing::warn!(%url, error = %e, "media download failed"),
            }
        });
    }

    /// Removes leftover `*.tmp` files and page temp directories (call at startup, before any
    /// download or render).
    pub async fn remove_temp_files(&self) {
        super::janitor::remove_page_temp_dirs(&self.0.dir).await;
        let Ok(mut top) = tokio::fs::read_dir(&self.0.dir).await else {
            return;
        };
        while let Ok(Some(entry)) = top.next_entry().await {
            if !entry.file_type().await.is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Ok(mut files) = tokio::fs::read_dir(entry.path()).await else {
                continue;
            };
            while let Ok(Some(file)) = files.next_entry().await {
                if file.file_name().to_string_lossy().ends_with(".tmp") {
                    let _ = tokio::fs::remove_file(file.path()).await;
                }
            }
        }
    }

    async fn download(&self, url: &str, key: &str) -> Result<Outcome, String> {
        let (data, side) = self.paths(key);
        let sub = data.parent().expect("data path has a parent").to_owned();
        tokio::fs::create_dir_all(&sub).await.map_err(|e| e.to_string())?;
        let tmp = sub.join(temp_name(key, ""));
        let result = self.download_to(url, &tmp, &data, &side).await;
        if !matches!(result, Ok(Outcome::Stored)) {
            let _ = tokio::fs::remove_file(&tmp).await;
        }
        result
    }

    async fn download_to(&self, url: &str, tmp: &Path, data: &Path, side: &Path) -> Result<Outcome, String> {
        let resp = self
            .0
            .http
            .get(url)
            .header(header::USER_AGENT, USER_AGENT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if resp.status() != StatusCode::OK {
            return Err(format!("upstream answered {}", resp.status()));
        }
        let expected = resp.content_length();
        if expected.is_some_and(|l| l > self.0.max_object_bytes) {
            return Ok(Outcome::Skipped);
        }
        let header_str = |name: HeaderName| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let content_type = header_str(header::CONTENT_TYPE).unwrap_or_else(|| "application/octet-stream".to_owned());
        let etag = header_str(header::ETAG);

        let mut file = tokio::fs::File::create(tmp).await.map_err(|e| e.to_string())?;
        let mut total: u64 = 0;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| e.to_string())?;
            total += chunk.len() as u64;
            if total > self.0.max_object_bytes {
                return Ok(Outcome::Skipped);
            }
            file.write_all(&chunk).await.map_err(|e| e.to_string())?;
        }
        file.flush().await.map_err(|e| e.to_string())?;
        drop(file);
        if expected.is_some_and(|l| l != total) {
            return Err(format!("incomplete download: {total} of {expected:?} bytes"));
        }

        let meta = Sidecar {
            url: url.to_owned(),
            content_type,
            length: total,
            etag,
            fetched_at: Utc::now(),
        };
        let side_tmp = side.with_file_name(temp_name(
            side.file_stem().and_then(|s| s.to_str()).unwrap_or("x"),
            ".json",
        ));
        let json = serde_json::to_vec(&meta).map_err(|e| e.to_string())?;
        let finish = async {
            tokio::fs::write(&side_tmp, json).await?;
            tokio::fs::rename(tmp, data).await?;
            tokio::fs::rename(&side_tmp, side).await
        };
        if let Err(e) = finish.await {
            let _ = tokio::fs::remove_file(&side_tmp).await;
            let _ = tokio::fs::remove_file(data).await;
            return Err(e.to_string());
        }
        Ok(Outcome::Stored)
    }

    /// Serves `GET`/`HEAD /media/{token}`.
    ///
    /// Cached items are always served (they were registered when they were fetched, and pages
    /// still showing older posts keep working). Anything else is only fetched if the current
    /// snapshot references it, so the proxy never fetches a URL it did not hand out itself.
    pub async fn handle(&self, token: &str, req_headers: &HeaderMap, head: bool) -> Response {
        let Some(url) = decode_token(token) else {
            return plain(StatusCode::NOT_FOUND);
        };
        let key = key_for(&url);
        if let Some(meta) = self.read_sidecar(&key).await
            && let Some(resp) = self.serve_cached(&key, &meta, req_headers, head).await
        {
            return resp;
        }
        if !self.0.registered.load().contains(&key) || !self.is_fetchable(&url) {
            return plain(StatusCode::NOT_FOUND);
        }
        self.prefetch(url.clone());
        self.stream_upstream(&url, req_headers, head).await
    }

    async fn serve_cached(&self, key: &str, meta: &Sidecar, req_headers: &HeaderMap, head: bool) -> Option<Response> {
        let (data, _) = self.paths(key);

        let mut req = Request::new(Body::empty());
        *req.method_mut() = if head { Method::HEAD } else { Method::GET };
        for name in [
            header::RANGE,
            header::IF_RANGE,
            header::IF_NONE_MATCH,
            header::IF_MODIFIED_SINCE,
        ] {
            if let Some(v) = req_headers.get(&name) {
                req.headers_mut().insert(name, v.clone());
            }
        }
        let resp = ServeFile::new(data).try_call(req).await.ok()?;
        let mut resp = resp.map(Body::new);
        let ok = matches!(
            resp.status(),
            StatusCode::OK | StatusCode::PARTIAL_CONTENT | StatusCode::NOT_MODIFIED
        );
        let headers = resp.headers_mut();
        if let Ok(v) = HeaderValue::from_str(&meta.content_type) {
            headers.insert(header::CONTENT_TYPE, v);
        }
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(if ok { CACHE_CONTROL } else { "no-store" }),
        );
        if let Some(etag) = meta.etag.as_deref().and_then(|e| HeaderValue::from_str(e).ok())
            && !headers.contains_key(header::ETAG)
        {
            headers.insert(header::ETAG, etag);
        }
        Some(resp)
    }

    async fn stream_upstream(&self, url: &str, req_headers: &HeaderMap, head: bool) -> Response {
        let mut req = self.0.http.get(url).header(header::USER_AGENT, USER_AGENT);
        if let Some(range) = req_headers.get(header::RANGE) {
            req = req.header(header::RANGE, range);
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(%url, error = %e, "media upstream request failed");
                return plain(StatusCode::BAD_GATEWAY);
            }
        };
        let status = resp.status();
        if !matches!(
            status,
            StatusCode::OK | StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE
        ) {
            tracing::warn!(%url, %status, "media upstream answered with an error");
            return plain(StatusCode::BAD_GATEWAY);
        }
        let cache_control = if status == StatusCode::RANGE_NOT_SATISFIABLE {
            "no-store"
        } else {
            CACHE_CONTROL
        };
        let mut builder = Response::builder()
            .status(status)
            .header(header::CACHE_CONTROL, cache_control);
        for name in [
            header::CONTENT_TYPE,
            header::CONTENT_LENGTH,
            header::CONTENT_RANGE,
            header::ACCEPT_RANGES,
        ] {
            if let Some(v) = resp.headers().get(&name) {
                builder = builder.header(name, v);
            }
        }
        let body = if head {
            Body::empty()
        } else {
            Body::from_stream(resp.bytes_stream())
        };
        builder.body(body).unwrap_or_else(|_| plain(StatusCode::BAD_GATEWAY))
    }
}

/// Marks an entry as accessed by setting its mtime to now, at most once per hour.
pub async fn touch_if_old(path: PathBuf) {
    let _ = tokio::task::spawn_blocking(move || {
        let file = std::fs::File::open(&path)?;
        let modified = file.metadata()?.modified()?;
        if SystemTime::now()
            .duration_since(modified)
            .is_ok_and(|age| age > TOUCH_AFTER)
        {
            file.set_modified(SystemTime::now())?;
        }
        std::io::Result::Ok(())
    })
    .await;
}
