//! Refresh pipeline, snapshot persistence and media routing, against in-process mocks.

mod common;

use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::State,
    http::{StatusCode, Uri, header},
    response::{IntoResponse, Redirect},
    routing::{get, post},
};
use common::{app, body_string, get as http_get, test_config};
use jiff::{SignedDuration, Timestamp};
use litfass::{
    App, AppState,
    feed::{self, SNAPSHOT_FILE},
    media::{decode_token, encode_token},
    model::MediaKind,
    providers::{ContentProvider, swat::SwatProvider},
    web::Endpoints,
};
use serde_json::{Value, json};
use tempfile::TempDir;

const BODY: &[u8] = b"0123456789abcdefghij";

#[derive(Default)]
struct Flags {
    swat_fail: AtomicBool,
    swat_requests: AtomicUsize,
    api_video_fail: AtomicBool,
    origin_hits: std::sync::Mutex<Vec<String>>,
}

type Shared = Arc<Flags>;

async fn spawn_server(app: Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

// ------------------------------------------------------------------ origin

async fn origin_handler(State(f): State<Shared>, uri: Uri) -> impl IntoResponse {
    let path = uri.path().to_owned();
    f.origin_hits.lock().unwrap().push(path.clone());
    match path.as_str() {
        "/redir-bad" => Redirect::temporary("http://127.0.0.1:1/evil").into_response(),
        "/redir-ok" => Redirect::temporary("/final.mp4").into_response(),
        _ => ([(header::CONTENT_TYPE, "application/octet-stream")], BODY).into_response(),
    }
}

async fn start_origin(f: Shared) -> SocketAddr {
    spawn_server(Router::new().fallback(get(origin_handler)).with_state(f)).await
}

// -------------------------------------------------------------------- SWAT

async fn swat_handler(State((f, origin)): State<(Shared, SocketAddr)>) -> impl IntoResponse {
    f.swat_requests.fetch_add(1, Ordering::SeqCst);
    if f.swat_fail.load(Ordering::SeqCst) {
        return (StatusCode::INTERNAL_SERVER_ERROR, "boom".to_owned());
    }
    let published = (Timestamp::now() - SignedDuration::from_hours(1))
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let body = json!({"data": {"postList": {"pagination": {"after": null}, "posts": [{
        "id": 1,
        "published": true,
        "publication_at": published,
        "message": "hello",
        "profile": {
            "name": "Acme",
            "picture": format!("http://{origin}/pic.png"),
            "link": "https://www.linkedin.com/company/x",
        },
        "attachments": [
            {"category": "video", "source_uploaded": format!("http://{origin}/source.mov")},
            {"category": "photo", "source_uploaded": format!("http://{origin}/img.png")},
            {"category": "photo", "source_uploaded": "https://elsewhere.invalid/x.jpg"},
        ],
    }]}}});
    (StatusCode::OK, body.to_string())
}

async fn start_swat(f: Shared, origin: SocketAddr) -> String {
    let app = Router::new().route("/api", post(swat_handler)).with_state((f, origin));
    format!("http://{}/api", spawn_server(app).await)
}

// --------------------------------------------------------------- api.video

async fn av_list(State((f, origin)): State<(Shared, SocketAddr)>) -> impl IntoResponse {
    if f.api_video_fail.load(Ordering::SeqCst) {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({})));
    }
    let source = format!("http://{origin}/source.mov");
    (
        StatusCode::OK,
        Json(json!({
            "data": [{
                "videoId": "vi1",
                "metadata": [{"key": "url", "value": source}],
                "assets": {"mp4": format!("http://{origin}/vod/vi1/mp4/source.mp4")},
            }],
            "pagination": {"currentPage": 1, "pagesTotal": 1},
        })),
    )
}

async fn av_status() -> Json<Value> {
    Json(json!({"encoding": {"playable": true}}))
}

async fn start_api_video(f: Shared, origin: SocketAddr) -> String {
    let app = Router::new()
        .route("/videos", get(av_list))
        .route("/videos/{id}/status", get(av_status))
        .with_state((f, origin));
    format!("http://{}", spawn_server(app).await)
}

// ----------------------------------------------------------------- fixture

struct Fixture {
    state: AppState,
    provider: SwatProvider,
    flags: Shared,
    origin: SocketAddr,
    dir: TempDir,
    swat_url: String,
}

fn config_for(dir: &TempDir, proxy: bool, api_video: bool) -> litfass::config::Config {
    let mut extra = vec![];
    if proxy {
        extra.push(("MEDIA_PROXY_ENABLED", "true"));
        extra.push(("MEDIA_PROXY_DIR", dir.path().to_str().unwrap()));
    }
    if api_video {
        extra.push(("API_VIDEO_ENABLED", "true"));
        extra.push(("API_VIDEO_TOKEN", "av-token"));
    }
    let mut cfg = test_config(&extra);
    // The mock origin listens on 127.0.0.1.
    if let Some(proxy) = cfg.media_proxy.as_mut() {
        proxy.allow_private_addresses = true;
    }
    cfg
}

async fn fixture(proxy: bool, api_video: bool) -> Fixture {
    let flags = Shared::default();
    let origin = start_origin(flags.clone()).await;
    let swat_url = start_swat(flags.clone(), origin).await;
    let api_video_url = start_api_video(flags.clone(), origin).await;
    let dir = TempDir::new().unwrap();
    let cfg = config_for(&dir, proxy, api_video);
    let state = App::with_endpoints(
        cfg,
        Endpoints {
            api_video: api_video_url,
        },
    )
    .unwrap();
    let provider = SwatProvider::new(state.cfg.swat.clone().unwrap(), state.http.clone(), swat_url.clone());
    Fixture {
        state,
        provider,
        flags,
        origin,
        dir,
        swat_url,
    }
}

async fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
    for _ in 0..100 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

fn token_url(url: &str) -> String {
    let token = url
        .strip_prefix("/media/")
        .unwrap_or_else(|| panic!("not proxied: {url}"));
    decode_token(token).expect("valid token")
}

// ------------------------------------------------------------------- tests

#[tokio::test]
async fn refresh_maps_transcodes_rewrites_and_prefetches() {
    let fx = fixture(true, true).await;
    feed::refresh(&fx.state, &fx.provider).await;

    let snapshot = fx.state.posts.load_full();
    assert_eq!(snapshot.len(), 1);
    let post = &snapshot[0];
    assert_eq!(post.id, "swat:1");
    assert_eq!(post.media.len(), 3);

    let origin = fx.origin;
    let video = &post.media[0];
    assert_eq!(video.kind, MediaKind::Video);
    assert_eq!(token_url(&video.url), format!("http://{origin}/vod/vi1/mp4/source.mp4"));
    assert_eq!(video.original_url, format!("http://{origin}/source.mov"));

    let image = &post.media[1];
    assert_eq!(
        image.url,
        format!("/media/{}", encode_token(&format!("http://{origin}/img.png")))
    );
    assert_eq!(token_url(&post.media[2].url), "https://elsewhere.invalid/x.jpg");
    assert_eq!(
        token_url(post.author.picture.as_deref().unwrap()),
        format!("http://{origin}/pic.png")
    );

    let store = fx.state.media.as_ref().unwrap();
    let mp4 = format!("http://{origin}/vod/vi1/mp4/source.mp4");
    wait_for("prefetched files", || {
        [
            &mp4,
            &format!("http://{origin}/img.png"),
            &format!("http://{origin}/pic.png"),
        ]
        .iter()
        .all(|u| store.data_path(u).exists())
    })
    .await;
    let hits = fx.flags.origin_hits.lock().unwrap().clone();
    assert!(hits.contains(&"/vod/vi1/mp4/source.mp4".to_owned()), "{hits:?}");
    assert!(!hits.iter().any(|h| h.contains("elsewhere")));
}

#[tokio::test]
async fn provider_failure_keeps_previous_posts() {
    let fx = fixture(false, false).await;
    feed::refresh(&fx.state, &fx.provider).await;
    assert_eq!(fx.state.posts.load().len(), 1);

    fx.flags.swat_fail.store(true, Ordering::SeqCst);
    feed::refresh(&fx.state, &fx.provider).await;
    assert_eq!(fx.flags.swat_requests.load(Ordering::SeqCst), 2);
    let snapshot = fx.state.posts.load_full();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].id, "swat:1");
    // proxy disabled: nothing rewritten
    assert!(snapshot[0].media[1].url.starts_with("http://"));
}

#[tokio::test]
async fn transcoder_failure_still_publishes_proxied_original_urls() {
    let fx = fixture(true, true).await;
    fx.flags.api_video_fail.store(true, Ordering::SeqCst);
    feed::refresh(&fx.state, &fx.provider).await;

    let snapshot = fx.state.posts.load_full();
    assert_eq!(snapshot.len(), 1);
    let video = &snapshot[0].media[0];
    assert_eq!(token_url(&video.url), format!("http://{}/source.mov", fx.origin));
}

#[tokio::test]
async fn snapshot_is_persisted_and_loaded_at_startup() {
    let fx = fixture(true, false).await;
    feed::refresh(&fx.state, &fx.provider).await;
    let file = fx.dir.path().join(SNAPSHOT_FILE);
    assert!(file.is_file());
    assert!(!fx.dir.path().join("feed.json.tmp").exists());
    let written: Vec<Value> = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(written.len(), 1);

    let fresh = App::new(config_for(&fx.dir, true, false)).unwrap();
    assert!(fresh.posts.load().is_empty());
    assert_eq!(feed::load_snapshot(&fresh).await, 1);
    assert_eq!(fresh.posts.load()[0].id, "swat:1");
    let res = http_get(app(&fresh), "/api/posts").await;
    assert!(body_string(res).await.contains("swat:1"));
}

#[tokio::test]
async fn unparsable_snapshot_is_ignored() {
    let fx = fixture(true, false).await;
    std::fs::write(fx.dir.path().join(SNAPSHOT_FILE), b"not json").unwrap();
    assert_eq!(feed::load_snapshot(&fx.state).await, 0);
    assert!(fx.state.posts.load().is_empty());
}

#[tokio::test]
async fn janitor_leaves_snapshot_alone() {
    let fx = fixture(true, false).await;
    feed::refresh(&fx.state, &fx.provider).await;
    litfass::media::janitor::sweep(fx.dir.path(), Duration::ZERO, &Default::default())
        .await
        .unwrap();
    assert!(fx.dir.path().join(SNAPSHOT_FILE).is_file());
}

#[tokio::test]
async fn media_route_serves_only_registered_urls() {
    let fx = fixture(true, false).await;
    let url = format!("http://{}/img.png", fx.origin);
    let path = format!("/media/{}", encode_token(&url));
    let before = http_get(app(&fx.state), &path).await;
    assert_eq!(before.status(), StatusCode::NOT_FOUND, "not in the feed yet");

    feed::refresh(&fx.state, &fx.provider).await;
    let res = http_get(app(&fx.state), &path).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_string(res).await.as_bytes(), BODY);

    let unknown = http_get(
        app(&fx.state),
        &format!("/media/{}", encode_token(&format!("http://{}/other.png", fx.origin))),
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert!(!fx.flags.origin_hits.lock().unwrap().iter().any(|h| h == "/other.png"));
}

#[tokio::test]
async fn media_route_is_404_when_the_proxy_is_disabled() {
    let fx = fixture(false, false).await;
    let url = format!("http://{}/img.png", fx.origin);
    let res = http_get(app(&fx.state), &format!("/media/{}", encode_token(&url))).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn redirects_are_followed() {
    let fx = fixture(true, false).await;
    let origin = fx.origin;
    let store = fx.state.media.as_ref().unwrap();
    let mut post = common::sample_post();
    post.media[0].url = format!("/media/{}", encode_token(&format!("http://{origin}/redir-bad")));
    let mut ok_post = post.clone();
    ok_post.media[0].url = format!("/media/{}", encode_token(&format!("http://{origin}/redir-ok")));
    store.register(&[post, ok_post]);

    let bad = http_get(
        app(&fx.state),
        &format!("/media/{}", encode_token(&format!("http://{origin}/redir-bad"))),
    )
    .await;
    assert_eq!(bad.status(), StatusCode::BAD_GATEWAY);
    assert!(!fx.flags.origin_hits.lock().unwrap().iter().any(|h| h == "/evil"));

    let ok = http_get(
        app(&fx.state),
        &format!("/media/{}", encode_token(&format!("http://{origin}/redir-ok"))),
    )
    .await;
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(body_string(ok).await.as_bytes(), BODY);
    assert!(fx.flags.origin_hits.lock().unwrap().iter().any(|h| h == "/final.mp4"));
}

#[tokio::test]
async fn spawn_runs_the_first_refresh_immediately() {
    let fx = fixture(false, false).await;
    let provider: Arc<dyn ContentProvider> = Arc::new(SwatProvider::new(
        fx.state.cfg.swat.clone().unwrap(),
        fx.state.http.clone(),
        fx.swat_url.clone(),
    ));
    let tasks = feed::spawn(fx.state.clone(), vec![provider]);
    wait_for("first refresh", || !fx.state.posts.load().is_empty()).await;
    for t in tasks {
        t.abort();
    }
}
