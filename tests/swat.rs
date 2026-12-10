//! SWAT.io provider tests against an in-process GraphQL mock server.

mod common;

use std::sync::{Arc, Mutex};

use axum::{Router, extract::State, http::HeaderMap, http::StatusCode, routing::post};
use jiff::{SignedDuration as Duration, Timestamp, ToSpan, tz::Offset};
use litfass::{
    config::SwatConfig,
    model::MediaKind,
    providers::{self, ContentProvider, ProviderError, swat::SwatProvider},
};
use serde_json::{Value, json};

type Responder = Arc<dyn Fn(usize, &Value) -> (u16, String) + Send + Sync>;

type Recorded = Vec<(Option<String>, Value)>;

#[derive(Clone)]
struct Mock {
    requests: Arc<Mutex<Recorded>>,
    responder: Responder,
}

async fn handle(State(m): State<Mock>, headers: HeaderMap, body: String) -> (StatusCode, String) {
    let json: Value = serde_json::from_str(&body).unwrap();
    let auth = headers.get("authorization").map(|v| v.to_str().unwrap().to_string());
    let n = {
        let mut reqs = m.requests.lock().unwrap();
        reqs.push((auth, json.clone()));
        reqs.len() - 1
    };
    let (status, text) = (m.responder)(n, &json);
    (StatusCode::from_u16(status).unwrap(), text)
}

async fn start(responder: impl Fn(usize, &Value) -> (u16, String) + Send + Sync + 'static) -> (String, Mock) {
    let mock = Mock {
        requests: Default::default(),
        responder: Arc::new(responder),
    };
    let app = Router::new().route("/api", post(handle)).with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, mock)
}

fn cfg() -> SwatConfig {
    SwatConfig {
        token: "secret-token".into(),
        workspace_id: 42,
        channel_ids: vec![7, 8],
        days: 10,
        refresh_secs: 123,
    }
}

fn provider(url: String) -> SwatProvider {
    SwatProvider::new(cfg(), reqwest::Client::new(), url)
}

fn ts(offset: Duration) -> String {
    (Timestamp::now() + offset).strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn page(posts: Vec<Value>, after: Option<&str>) -> (u16, String) {
    let body = json!({"data": {"postList": {"posts": posts, "pagination": {"after": after}}}});
    (200, body.to_string())
}

fn simple_post(id: u64) -> Value {
    json!({
        "id": id,
        "published": true,
        "publication_at": ts(Duration::from_hours(-1)),
        "message": format!("post {id}"),
        "profile": {"name": "N", "picture": null, "link": "https://www.linkedin.com/company/x"},
        "attachments": [],
    })
}

#[tokio::test]
async fn sends_auth_variables_and_paginates() {
    let (url, mock) = start(|n, _| match n {
        0 => page(vec![simple_post(1)], Some("cur\"sor\\1")),
        _ => page(vec![simple_post(2)], Some("")),
    })
    .await;
    let p = provider(url);
    assert_eq!(p.id(), "swat");
    assert_eq!(p.refresh_interval(), std::time::Duration::from_secs(123));

    let posts = p.fetch().await.unwrap();
    let ids: Vec<_> = posts.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["swat:1", "swat:2"]);

    let reqs = mock.requests.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    for (auth, _) in reqs.iter() {
        assert_eq!(auth.as_deref(), Some("Bearer secret-token"));
    }
    let today = Offset::UTC.to_datetime(Timestamp::now()).date();
    let q0 = reqs[0].1["query"].as_str().unwrap();
    assert!(q0.contains("workspace_id: 42"));
    assert!(q0.contains("channel_ids: [7,8]"));
    assert!(q0.contains("order: asc"));
    assert!(q0.contains(&format!("date_to: \"{}\"", today.strftime("%Y-%m-%d"))));
    assert!(q0.contains(&format!(
        "date_from: \"{}\"",
        today.checked_sub(10.days()).unwrap().strftime("%Y-%m-%d")
    )));
    assert!(!q0.contains("after:"));
    assert!(q0.contains("pagination {"));
    let q1 = reqs[1].1["query"].as_str().unwrap();
    assert!(q1.contains(r#"after: "cur\"sor\\1""#), "{q1}");
}

#[tokio::test]
async fn failing_follow_up_page_keeps_earlier_posts() {
    let (url, mock) = start(|n, _| match n {
        0 => page(vec![simple_post(1)], Some("next")),
        _ => (500, "boom".into()),
    })
    .await;
    let posts = provider(url).fetch().await.unwrap();
    assert_eq!(posts.len(), 1);
    assert_eq!(mock.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn filters_unpublished_and_future_posts() {
    let mut unpublished = simple_post(2);
    unpublished["published"] = json!(false);
    let mut future = simple_post(3);
    future["publication_at"] = json!(ts(Duration::from_hours(2)));
    let mut bad_date = simple_post(4);
    bad_date["publication_at"] = json!("garbage");
    let mut naive = simple_post(5);
    naive["publication_at"] = json!(
        Offset::UTC
            .to_datetime(Timestamp::now() - Duration::from_hours(3))
            .strftime("%Y-%m-%d %H:%M:%S")
            .to_string()
    );
    let (url, _) = start(move |_, _| {
        page(
            vec![
                simple_post(1),
                unpublished.clone(),
                future.clone(),
                bad_date.clone(),
                naive.clone(),
            ],
            None,
        )
    })
    .await;
    let posts = provider(url).fetch().await.unwrap();
    let ids: Vec<_> = posts.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["swat:1", "swat:5"]);
}

#[tokio::test]
async fn maps_posts() {
    let post = json!({
        "id": "abc",
        "published": true,
        "publication_at": "2026-01-02T03:04:05+01:00",
        "message": null,
        "profile": {"name": null, "picture": "", "link": "https://twitter.com/foo"},
        "attachments": [
            {"category": "video", "source_uploaded": "https://cdn/v.mp4",
             "source_uploaded_width": 1080, "source_uploaded_height": "1920"},
            {"category": "photo", "source_uploaded": "https://cdn/p.jpg",
             "source_uploaded_width": null},
            {"category": "link", "source_uploaded": "https://cdn/l"},
            {"category": "photo", "source_uploaded": ""},
            {"category": "photo", "source_uploaded": null},
        ],
    });
    let with_picture = json!({
        "id": 9, "published": true, "publication_at": ts(Duration::from_mins(-5)),
        "message": "hi",
        "profile": {"name": "Jane", "picture": "https://cdn/a.png", "link": "https://www.instagram.com/jane"},
        "attachments": null,
    });
    let (url, _) = start(move |_, _| page(vec![post.clone(), with_picture.clone()], None)).await;
    let posts = provider(url).fetch().await.unwrap();
    assert_eq!(posts.len(), 2);

    let p = &posts[0];
    assert_eq!(p.id, "swat:abc");
    assert_eq!(p.provider, "swat");
    assert_eq!(p.network.as_deref(), Some("x"));
    assert_eq!(p.text, "");
    assert_eq!(p.author.name, "");
    assert_eq!(p.author.picture, None);
    assert_eq!(p.author.url.as_deref(), Some("https://twitter.com/foo"));
    assert_eq!(p.published_at.to_string(), "2026-01-02T02:04:05Z");
    assert_eq!(p.media.len(), 2);
    assert_eq!(p.media[0].kind, MediaKind::Video);
    assert_eq!(p.media[0].url, "https://cdn/v.mp4");
    assert_eq!(p.media[0].original_url, "https://cdn/v.mp4");
    assert_eq!((p.media[0].width, p.media[0].height), (Some(1080), Some(1920)));
    assert_eq!(p.media[1].kind, MediaKind::Image);
    assert_eq!((p.media[1].width, p.media[1].height), (None, None));

    let q = &posts[1];
    assert_eq!(q.network.as_deref(), Some("instagram"));
    assert_eq!(q.author.picture.as_deref(), Some("https://cdn/a.png"));
    assert!(q.media.is_empty());
}

#[tokio::test]
async fn detects_networks() {
    let links = [
        ("https://www.linkedin.com/in/a", Some("linkedin")),
        ("https://instagram.com/a", Some("instagram")),
        ("https://www.facebook.com/a", Some("facebook")),
        ("https://www.tiktok.com/@a", Some("tiktok")),
        ("https://www.youtube.com/@a", Some("youtube")),
        ("https://x.com/a", Some("x")),
        ("https://example.com/a", None),
        ("https://notlinkedin.com/a", None),
    ];
    let posts: Vec<Value> = links
        .iter()
        .enumerate()
        .map(|(i, (l, _))| {
            let mut p = simple_post(i as u64);
            p["profile"]["link"] = json!(l);
            p
        })
        .collect();
    let (url, _) = start(move |_, _| page(posts.clone(), None)).await;
    let got = provider(url).fetch().await.unwrap();
    for (post, (link, expected)) in got.iter().zip(links) {
        assert_eq!(post.network.as_deref(), expected, "{link}");
    }
}

#[tokio::test]
async fn http_error_does_not_leak_token() {
    let (url, _) = start(|_, _| (500, "boom".into())).await;
    let err = provider(url).fetch().await.unwrap_err();
    assert!(matches!(err, ProviderError::Response(_)));
    let msg = err.to_string();
    assert!(msg.contains("500"), "{msg}");
    assert!(!msg.contains("secret-token"));
}

#[tokio::test]
async fn graphql_errors_are_reported() {
    let (url, _) = start(|_, _| {
        (
            200,
            json!({"errors": [{"message": "bad workspace"}, {"message": "other"}]}).to_string(),
        )
    })
    .await;
    let err = provider(url).fetch().await.unwrap_err();
    assert!(matches!(&err, ProviderError::Response(m) if m.contains("bad workspace")));
}

#[tokio::test]
async fn invalid_json_is_an_error() {
    let (url, _) = start(|_, _| (200, "not json".into())).await;
    let err = provider(url).fetch().await.unwrap_err();
    assert!(matches!(err, ProviderError::Response(_)));
}

#[tokio::test]
async fn pagination_is_capped() {
    let (url, mock) = start(|n, _| page(vec![simple_post(n as u64)], Some("more"))).await;
    let posts = provider(url).fetch().await.unwrap();
    assert_eq!(posts.len(), 50);
    assert_eq!(mock.requests.lock().unwrap().len(), 50);
}

#[tokio::test]
async fn build_returns_swat_provider_when_enabled() {
    let built = providers::build(&common::test_config(&[]), &reqwest::Client::new());
    assert_eq!(built.len(), 1);
    assert_eq!(built[0].id(), "swat");
}

#[tokio::test]
async fn maps_document_attachments() {
    let post = json!({
        "id": 1, "published": true, "publication_at": ts(Duration::from_hours(-1)),
        "message": "carousel",
        "profile": {"name": "N", "picture": null, "link": "https://www.linkedin.com/company/x"},
        "attachments": [
            {"category": "document", "source_uploaded": "https://cdn/doc.pdf",
             "source_uploaded_width": 595, "source_uploaded_height": "842"},
            {"category": "document", "source_uploaded": ""},
            {"category": "document", "source_uploaded": null},
        ],
    });
    let (url, _) = start(move |_, _| page(vec![post.clone()], None)).await;
    let posts = provider(url).fetch().await.unwrap();
    let media = &posts[0].media;
    assert_eq!(media.len(), 1);
    assert_eq!(media[0].kind, MediaKind::Document);
    assert_eq!(media[0].url, "https://cdn/doc.pdf");
    assert_eq!(media[0].original_url, "https://cdn/doc.pdf");
    assert_eq!((media[0].width, media[0].height), (Some(595), Some(842)));
    assert_eq!(serde_json::to_value(media[0].kind).unwrap(), "document");
}
