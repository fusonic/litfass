//! Integration tests for the api.video transcoder against an in-process mock.

mod common;

use std::{
    collections::HashSet,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use litfass::{
    config::ApiVideoConfig,
    model::{Media, MediaKind, Post},
    transcode::{Transcoder, api_video::ApiVideo},
};
use serde_json::{Value, json};

#[derive(Default)]
struct Mock {
    /// One entry per listing page.
    pages: Mutex<Vec<Vec<Value>>>,
    playable: Mutex<HashSet<String>>,
    fail_list: Mutex<bool>,
    fail_post: Mutex<bool>,
    /// "METHOD path" for every request.
    requests: Mutex<Vec<String>>,
    posts: Mutex<Vec<Value>>,
    missing_auth: Mutex<u32>,
}

impl Mock {
    fn count(&self, prefix: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.starts_with(prefix))
            .count()
    }
    fn total(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

type S = State<Arc<Mock>>;

fn record(m: &Mock, method: &str, path: &str, headers: &HeaderMap) {
    m.requests.lock().unwrap().push(format!("{method} {path}"));
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer secret-token") {
        *m.missing_auth.lock().unwrap() += 1;
    }
}

async fn list(State(m): S, headers: HeaderMap, Query(q): Query<Vec<(String, String)>>) -> (StatusCode, Json<Value>) {
    record(&m, "GET", "/videos", &headers);
    if *m.fail_list.lock().unwrap() {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "boom"})));
    }
    let page: usize = q
        .iter()
        .find(|(k, _)| k == "currentPage")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(1);
    let pages = m.pages.lock().unwrap();
    let data = pages.get(page - 1).cloned().unwrap_or_default();
    (
        StatusCode::OK,
        Json(json!({"data": data, "pagination": {"currentPage": page, "pagesTotal": pages.len()}})),
    )
}

async fn create(State(m): S, headers: HeaderMap, Json(body): Json<Value>) -> StatusCode {
    record(&m, "POST", "/videos", &headers);
    if *m.fail_post.lock().unwrap() {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    m.posts.lock().unwrap().push(body);
    StatusCode::CREATED
}

async fn status(State(m): S, headers: HeaderMap, Path(id): Path<String>) -> Json<Value> {
    record(&m, "GET", &format!("/videos/{id}/status"), &headers);
    let playable = m.playable.lock().unwrap().contains(&id);
    Json(json!({"encoding": {"playable": playable}}))
}

async fn start() -> (Arc<Mock>, ApiVideo) {
    let mock = Arc::new(Mock::default());
    let app = Router::new()
        .route("/videos", get(list).post(create))
        .route("/videos/{id}/status", get(status))
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let api = ApiVideo::new(
        ApiVideoConfig {
            token: "secret-token".into(),
        },
        reqwest::Client::new(),
        format!("http://{addr}"),
    );
    (mock, api)
}

fn video(id: &str, url: &str, with_other_meta_first: bool) -> Value {
    let mut meta = vec![json!({"key": "url", "value": url})];
    if with_other_meta_first {
        meta.insert(0, json!({"key": "other", "value": "x"}));
    }
    json!({
        "videoId": id,
        "title": "t",
        "metadata": meta,
        "assets": {"mp4": format!("https://vod.api.video/vod/{id}/mp4/source.mp4")},
    })
}

fn post_with(urls: &[&str]) -> Post {
    let mut post = common::sample_post();
    post.media = urls
        .iter()
        .map(|u| Media {
            kind: MediaKind::Video,
            url: (*u).into(),
            original_url: (*u).into(),
            width: None,
            height: None,
        })
        .collect();
    post
}

const U1: &str = "https://cdn.example.com/a/one.mp4?sig=1";
const U2: &str = "https://cdn.example.com/a/two.mp4";

#[tokio::test]
async fn no_video_media_makes_no_request() {
    let (mock, api) = start().await;
    let mut post = common::sample_post();
    post.media[0].kind = MediaKind::Image;
    let mut posts = [post];
    api.apply(&mut posts).await.unwrap();
    assert_eq!(mock.total(), 0);
}

#[tokio::test]
async fn paginates_and_matches_by_metadata_key() {
    let (mock, api) = start().await;
    *mock.pages.lock().unwrap() = vec![
        vec![video("v0", "https://other/0.mp4", false)],
        vec![video("v1", U1, true)],
        vec![video("v2", U2, false)],
    ];
    mock.playable
        .lock()
        .unwrap()
        .extend(["v1".to_string(), "v2".to_string()]);
    let mut posts = [post_with(&[U1, U2])];
    api.apply(&mut posts).await.unwrap();
    assert_eq!(mock.count("GET /videos"), 3 + 2);
    assert_eq!(posts[0].media[0].url, "https://vod.api.video/vod/v1/mp4/source.mp4");
    assert_eq!(posts[0].media[1].url, "https://vod.api.video/vod/v2/mp4/source.mp4");
    assert_eq!(posts[0].media[0].original_url, U1);
    assert_eq!(mock.count("POST"), 0);
}

#[tokio::test]
async fn playable_replaces_url_and_is_cached() {
    let (mock, api) = start().await;
    *mock.pages.lock().unwrap() = vec![vec![video("v1", U1, false), video("v2", U2, false)]];
    mock.playable.lock().unwrap().insert("v1".into());

    let mut posts = [post_with(&[U1, U2])];
    api.apply(&mut posts).await.unwrap();
    assert_eq!(posts[0].media[0].url, "https://vod.api.video/vod/v1/mp4/source.mp4");
    assert_eq!(posts[0].media[1].url, U2, "not playable stays unchanged");
    assert_eq!(mock.count("GET /videos/v1/status"), 1);
    assert_eq!(mock.count("GET /videos/v2/status"), 1);

    let mut posts = [post_with(&[U1, U2])];
    api.apply(&mut posts).await.unwrap();
    assert_eq!(mock.count("GET /videos/v1/status"), 1, "playable is cached");
    assert_eq!(mock.count("GET /videos/v2/status"), 2, "unplayable is asked again");

    mock.playable.lock().unwrap().insert("v2".into());
    let mut posts = [post_with(&[U2])];
    api.apply(&mut posts).await.unwrap();
    assert_eq!(posts[0].media[0].url, "https://vod.api.video/vod/v2/mp4/source.mp4");
}

#[tokio::test]
async fn unknown_video_is_uploaded_once() {
    let (mock, api) = start().await;
    *mock.pages.lock().unwrap() = vec![vec![]];
    let mut posts = [post_with(&[U1]), post_with(&[U1])];
    api.apply(&mut posts).await.unwrap();
    assert_eq!(mock.count("POST /videos"), 1, "duplicate URL uploads once");
    assert_eq!(
        mock.posts.lock().unwrap()[0],
        json!({
            "title": "one.mp4",
            "source": U1,
            "metadata": [{"key": "url", "value": U1}],
        })
    );
    assert_eq!(posts[0].media[0].url, U1);

    api.apply(&mut posts).await.unwrap();
    assert_eq!(mock.count("POST /videos"), 1, "no second upload");
}

#[tokio::test]
async fn failed_upload_is_retried() {
    let (mock, api) = start().await;
    *mock.pages.lock().unwrap() = vec![vec![]];
    *mock.fail_post.lock().unwrap() = true;
    let mut posts = [post_with(&[U2])];
    api.apply(&mut posts).await.unwrap();
    assert_eq!(mock.count("POST /videos"), 1);

    *mock.fail_post.lock().unwrap() = false;
    api.apply(&mut posts).await.unwrap();
    assert_eq!(mock.count("POST /videos"), 2);
    api.apply(&mut posts).await.unwrap();
    assert_eq!(mock.count("POST /videos"), 2);
}

#[tokio::test]
async fn listing_failure_is_an_error_and_leaves_posts_unchanged() {
    let (mock, api) = start().await;
    *mock.fail_list.lock().unwrap() = true;
    let mut posts = [post_with(&[U1])];
    let err = api.apply(&mut posts).await.unwrap_err();
    assert!(err.to_string().contains("500"), "{err}");
    assert!(!err.to_string().contains("secret-token"));
    assert_eq!(posts[0].media[0].url, U1);
    assert_eq!(mock.count("POST"), 0);
}

#[tokio::test]
async fn bearer_header_on_every_request() {
    let (mock, api) = start().await;
    *mock.pages.lock().unwrap() = vec![vec![video("v1", U1, false)]];
    let mut posts = [post_with(&[U1, U2])];
    api.apply(&mut posts).await.unwrap();
    assert!(mock.count("GET /videos?") + mock.count("GET /videos") >= 1);
    assert_eq!(mock.count("GET /videos/v1/status"), 1);
    assert_eq!(mock.count("POST"), 1);
    assert_eq!(*mock.missing_auth.lock().unwrap(), 0);
}
