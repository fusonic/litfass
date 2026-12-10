//! PDF page rendering: renderer, feed integration, route and janitor.

mod common;

use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

use axum::{
    Router,
    extract::State,
    http::{StatusCode, Uri, header},
    response::IntoResponse,
    routing::get,
};
use common::{app, body_string, get as http_get, make_pdf, test_config};
use jiff::{SignedDuration, Timestamp};
use litfass::{
    App, AppState,
    documents::{PagesManifest, TARGET_WIDTH},
    feed,
    media::{encode_token, janitor, store::key_for},
    model::MediaKind,
    providers::swat::SwatProvider,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const IMMUTABLE: &str = "public, max-age=31536000, immutable";

#[derive(Default)]
struct Hits {
    pdf: AtomicUsize,
}

async fn origin(State(h): State<Arc<Hits>>, uri: Uri) -> impl IntoResponse {
    match uri.path() {
        "/doc.pdf" => {
            h.pdf.fetch_add(1, Ordering::SeqCst);
            (
                [(header::CONTENT_TYPE, "application/pdf")],
                make_pdf(&[(200, 100), (100, 200)]),
            )
                .into_response()
        }
        "/broken.pdf" => (
            [(header::CONTENT_TYPE, "application/pdf")],
            b"this is not a pdf".to_vec(),
        )
            .into_response(),
        _ => ([(header::CONTENT_TYPE, "image/png")], b"png".to_vec()).into_response(),
    }
}

async fn spawn(app: Router) -> SocketAddr {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    a
}

struct Fx {
    state: AppState,
    dir: TempDir,
    origin: SocketAddr,
    hits: Arc<Hits>,
    swat_url: String,
}

/// `attachments` are built from the origin address by the closure.
async fn fixture(proxy: bool, attachments: impl Fn(SocketAddr) -> Value) -> Fx {
    let hits = Arc::new(Hits::default());
    let origin_addr = spawn(Router::new().fallback(get(origin)).with_state(hits.clone())).await;
    let published = (Timestamp::now() - SignedDuration::from_hours(1))
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let body = json!({"data": {"postList": {"pagination": {"after": null}, "posts": [{
        "id": 1, "published": true, "publication_at": published, "message": "m",
        "profile": {"name": "F", "picture": null, "link": "https://www.linkedin.com/company/x"},
        "attachments": attachments(origin_addr),
    }]}}})
    .to_string();
    let swat = Router::new().route(
        "/api",
        axum::routing::post(move || {
            let b = body.clone();
            async move { b }
        }),
    );
    let swat_url = format!("http://{}/api", spawn(swat).await);
    let dir = TempDir::new().unwrap();
    let mut extra = vec![];
    if proxy {
        extra.push(("MEDIA_PROXY_ENABLED", "true"));
        extra.push(("MEDIA_PROXY_DIR", dir.path().to_str().unwrap()));
    }
    let mut cfg = test_config(&extra);
    // The mock origin listens on 127.0.0.1.
    if let Some(proxy) = cfg.media_proxy.as_mut() {
        proxy.allow_private_addresses = true;
    }
    let state = App::new(cfg).unwrap();
    Fx {
        state,
        dir,
        origin: origin_addr,
        hits,
        swat_url,
    }
}

impl Fx {
    async fn refresh(&self) {
        let p = SwatProvider::new(
            self.state.cfg.swat.clone().unwrap(),
            self.state.http.clone(),
            self.swat_url.clone(),
        );
        feed::refresh(&self.state, &p).await;
    }

    fn pdf_url(&self) -> String {
        format!("http://{}/doc.pdf", self.origin)
    }

    fn key(&self) -> String {
        key_for(&self.pdf_url())
    }
}

fn doc_attachments(o: SocketAddr) -> Value {
    json!([
        {"category": "photo", "source_uploaded": format!("http://{o}/img.png")},
        {"category": "document", "source_uploaded": format!("http://{o}/doc.pdf")},
    ])
}

fn set_age(path: &std::path::Path, age: Duration) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
}

fn mtime(path: &std::path::Path) -> SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

// ---------------------------------------------------------------- renderer

#[tokio::test]
async fn renders_pages_as_jpegs_and_does_not_render_twice() {
    let fx = fixture(true, doc_attachments).await;
    let docs = fx.state.documents.as_ref().unwrap();
    let pages = docs.render(&fx.pdf_url()).await.unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!((pages[0].width, pages[0].height), (TARGET_WIDTH, 540));
    assert_eq!((pages[1].width, pages[1].height), (TARGET_WIDTH, 2160));

    let dir = fx.dir.path().join("pages").join(fx.key());
    for (i, p) in pages.iter().enumerate() {
        let bytes = std::fs::read(dir.join(format!("{}.jpg", i + 1))).unwrap();
        let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).unwrap();
        assert_eq!((img.width(), img.height()), (p.width, p.height));
    }
    // red rectangle lower-left quarter, white elsewhere
    let img = image::open(dir.join("1.jpg")).unwrap().to_rgb8();
    let red = img.get_pixel(100, 540 - 50);
    assert!(red[0] > 200 && red[1] < 60, "{red:?}");
    let white = img.get_pixel(1000, 10);
    assert!(white.0.iter().all(|c| *c > 240), "{white:?}");

    let manifest: PagesManifest = serde_json::from_slice(&std::fs::read(dir.join("pages.json")).unwrap()).unwrap();
    assert_eq!(manifest.url, fx.pdf_url());
    assert_eq!(manifest.pages, pages);
    // no temp directories left behind
    let leftovers = std::fs::read_dir(fx.dir.path().join("pages"))
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp"))
        .count();
    assert_eq!(leftovers, 0);

    let before = mtime(&dir.join("1.jpg"));
    assert_eq!(fx.hits.pdf.load(Ordering::SeqCst), 1);
    let again = docs.render(&fx.pdf_url()).await.unwrap();
    assert_eq!(again, pages);
    assert_eq!(fx.hits.pdf.load(Ordering::SeqCst), 1, "no second download");
    assert_eq!(mtime(&dir.join("1.jpg")), before, "not rendered again");
}

// -------------------------------------------------------------------- feed

#[tokio::test]
async fn feed_replaces_documents_with_page_images() {
    let fx = fixture(true, doc_attachments).await;
    fx.refresh().await;
    let post = &fx.state.posts.load_full()[0];
    assert_eq!(post.media.len(), 3);
    assert_eq!(post.media[0].kind, MediaKind::Image);
    assert!(post.media[0].url.starts_with("/media/"), "{}", post.media[0].url);
    let key = fx.key();
    for (i, m) in post.media[1..].iter().enumerate() {
        assert_eq!(m.kind, MediaKind::Image);
        assert_eq!(m.url, format!("/media/pages/{key}/{}.jpg", i + 1));
        assert_eq!(m.original_url, fx.pdf_url());
        assert_eq!(m.width, Some(TARGET_WIDTH));
    }
    assert_eq!(post.media[1].height, Some(540));
    assert_eq!(post.media[2].height, Some(2160));
    assert!(
        !body_string(http_get(app(&fx.state), "/api/posts").await)
            .await
            .contains("\"document\"")
    );

    // second refresh reuses the render
    fx.refresh().await;
    assert_eq!(fx.hits.pdf.load(Ordering::SeqCst), 1);
    assert_eq!(fx.state.posts.load_full()[0].media.len(), 3);
}

#[tokio::test]
async fn feed_removes_documents_when_the_proxy_is_disabled() {
    let fx = fixture(false, doc_attachments).await;
    assert!(fx.state.documents.is_none());
    fx.refresh().await;
    let post = &fx.state.posts.load_full()[0];
    assert_eq!(post.media.len(), 1);
    assert_eq!(post.media[0].kind, MediaKind::Image);
    assert_eq!(fx.hits.pdf.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn broken_pdf_is_dropped_and_other_media_stay() {
    let fx = fixture(true, |o| {
        json!([
            {"category": "photo", "source_uploaded": format!("http://{o}/img.png")},
            {"category": "document", "source_uploaded": format!("http://{o}/broken.pdf")},
        ])
    })
    .await;
    fx.refresh().await;
    let post = &fx.state.posts.load_full()[0];
    assert_eq!(post.media.len(), 1);
    assert_eq!(post.media[0].kind, MediaKind::Image);
    let key = key_for(&format!("http://{}/broken.pdf", fx.origin));
    assert!(!fx.dir.path().join("pages").join(key).exists());
}

#[tokio::test]
async fn unreachable_pdf_is_dropped() {
    let fx = fixture(
        true,
        |_| json!([{"category": "document", "source_uploaded": "http://127.0.0.1:1/doc.pdf"}]),
    )
    .await;
    fx.refresh().await;
    assert!(fx.state.posts.load_full()[0].media.is_empty());
    assert_eq!(fx.hits.pdf.load(Ordering::SeqCst), 0);
}

// ------------------------------------------------------------------- route

#[tokio::test]
async fn route_serves_pages_with_immutable_cache_header() {
    let fx = fixture(true, doc_attachments).await;
    fx.refresh().await;
    let key = fx.key();
    let res = http_get(app(&fx.state), &format!("/media/pages/{key}/1.jpg")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(res.headers()[header::CACHE_CONTROL], IMMUTABLE);
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&bytes[..2], &[0xff, 0xd8]);

    let head = app(&fx.state)
        .oneshot(
            axum::http::Request::head(format!("/media/pages/{key}/2.jpg"))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(head.headers()[header::CACHE_CONTROL], IMMUTABLE);
}

#[tokio::test]
async fn route_rejects_bad_keys_files_and_missing_pages() {
    let fx = fixture(true, doc_attachments).await;
    fx.refresh().await;
    let key = fx.key();
    let upper = key.to_uppercase();
    for path in [
        format!("/media/pages/{upper}/1.jpg"),
        format!("/media/pages/{}/1.jpg", &key[..63]),
        format!("/media/pages/{key}/1.png"),
        format!("/media/pages/{key}/pages.json"),
        format!("/media/pages/{key}/..%2f1.jpg"),
        format!("/media/pages/{key}/a1.jpg"),
        format!("/media/pages/{key}/.jpg"),
        format!("/media/pages/{key}/99.jpg"),
        format!("/media/pages/{}/1.jpg", "0".repeat(64)),
    ] {
        let res = http_get(app(&fx.state), &path).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
        assert_ne!(
            res.headers().get(header::CACHE_CONTROL).map(|v| v.to_str().unwrap()),
            Some(IMMUTABLE)
        );
    }
}

#[tokio::test]
async fn route_is_404_when_the_proxy_is_disabled() {
    let fx = fixture(false, doc_attachments).await;
    let res = http_get(app(&fx.state), &format!("/media/pages/{}/1.jpg", "a".repeat(64))).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn pages_route_does_not_shadow_the_media_token_route() {
    let fx = fixture(true, doc_attachments).await;
    fx.refresh().await;
    let url = format!("http://{}/img.png", fx.origin);
    let res = http_get(app(&fx.state), &format!("/media/{}", encode_token(&url))).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_string(res).await, "png");
    // a token that is literally "pages" is still handled by the token route (not a page)
    let res = http_get(app(&fx.state), "/media/pages").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

// ----------------------------------------------------------------- janitor

#[tokio::test]
async fn janitor_sweeps_page_directories() {
    let dir = TempDir::new().unwrap();
    let day = Duration::from_secs(24 * 3600);
    let pages = dir.path().join("pages");
    let mk = |name: &str| {
        let d = pages.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("1.jpg"), b"jpg").unwrap();
        std::fs::write(d.join("pages.json"), b"{}").unwrap();
        d
    };
    let expired = mk(&"a".repeat(64));
    let fresh = mk(&"b".repeat(64));
    set_age(&expired.join("pages.json"), 31 * day);
    // an old image file does not matter, only the marker counts
    set_age(&fresh.join("1.jpg"), 90 * day);

    let old_tmp = pages.join(format!("{}.1.tmp", "c".repeat(64)));
    let new_tmp = pages.join(format!("{}.2.tmp", "d".repeat(64)));
    for t in [&old_tmp, &new_tmp] {
        std::fs::create_dir_all(t).unwrap();
        std::fs::write(t.join("1.jpg"), b"x").unwrap();
    }
    std::fs::File::open(&old_tmp)
        .unwrap()
        .set_modified(SystemTime::now() - 2 * day)
        .unwrap();

    let stats = janitor::sweep(dir.path(), 30 * day, &Default::default()).await.unwrap();
    assert_eq!((stats.page_dirs, stats.temp_dirs), (1, 1));
    assert!(!expired.exists());
    assert!(fresh.exists());
    assert!(!old_tmp.exists());
    assert!(new_tmp.exists());

    // startup cleanup removes remaining temp directories
    let fx = fixture(true, doc_attachments).await;
    let t = fx.dir.path().join("pages").join("x.tmp");
    std::fs::create_dir_all(&t).unwrap();
    fx.state.media.as_ref().unwrap().remove_temp_files().await;
    assert!(!t.exists());
}

#[tokio::test]
async fn janitor_keeps_referenced_page_dirs_and_route_hits_do_not_touch() {
    let fx = fixture(true, doc_attachments).await;
    fx.refresh().await;
    let day = Duration::from_secs(24 * 3600);
    let key = fx.key();
    let marker = fx.dir.path().join("pages").join(&key).join("pages.json");
    set_age(&marker, 400 * day);

    // a browser request leaves the mtime alone
    let before = mtime(&marker);
    http_get(app(&fx.state), &format!("/media/pages/{key}/1.jpg")).await;
    assert_eq!(mtime(&marker), before);

    // unreferenced and old: deleted
    let other = fx.dir.path().join("pages").join("e".repeat(64));
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("pages.json"), b"{}").unwrap();
    set_age(&other.join("pages.json"), 8 * day);
    // unreferenced but young: kept
    let young = fx.dir.path().join("pages").join("d".repeat(64));
    std::fs::create_dir_all(&young).unwrap();
    std::fs::write(young.join("pages.json"), b"{}").unwrap();
    set_age(&young.join("pages.json"), 2 * day);

    let keep = litfass::media::referenced_keys(&fx.state.posts.load());
    assert!(keep.contains(&key));
    janitor::sweep(fx.dir.path(), 7 * day, &keep).await.unwrap();
    assert!(marker.exists());
    assert!(SystemTime::now().duration_since(mtime(&marker)).unwrap() < Duration::from_secs(60));
    assert!(!other.exists());
    assert!(young.exists());
}
