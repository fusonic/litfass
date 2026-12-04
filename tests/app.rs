mod common;

use axum::http::{StatusCode, header};
use common::*;

#[tokio::test]
async fn health_returns_ok() {
    let state = test_state();
    let res = get(app(&state), "/_health").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_string(res).await, "OK");
}

#[tokio::test]
async fn posts_are_empty_by_default() {
    let state = test_state();
    let res = get(app(&state), "/api/posts").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    assert!(
        res.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    assert_eq!(body_string(res).await, "[]");
}

#[tokio::test]
async fn posts_serve_the_current_snapshot() {
    let state = test_state();
    state.posts.store(std::sync::Arc::new(vec![sample_post()]));
    let res = get(app(&state), "/api/posts").await;
    let json: serde_json::Value = serde_json::from_str(&body_string(res).await).unwrap();
    let post = &json[0];
    assert_eq!(post["id"], "swat:123");
    assert_eq!(post["provider"], "swat");
    assert_eq!(post["network"], "linkedin");
    assert_eq!(post["published_at"], "2026-12-01T09:00:00Z");
    assert_eq!(post["text"], "Hello Litfass");
    assert_eq!(post["author"]["name"], "Acme");
    assert!(post["author"]["picture"].is_null());
    assert_eq!(post["author"]["url"], "https://example.com/acme");
    let media = &post["media"][0];
    assert_eq!(media["kind"], "video");
    assert_eq!(media["url"], "https://example.com/v.mp4");
    assert_eq!(media["original_url"], "https://example.com/v.mp4");
    assert_eq!(media["width"], 1080);
    assert_eq!(media["height"], 1920);
}

#[tokio::test]
async fn responses_carry_security_headers() {
    let state = test_state();
    for path in ["/", "/_health", "/api/posts", "/missing"] {
        let res = get(app(&state), path).await;
        assert_eq!(res.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{path}");
        assert_eq!(res.headers()[header::REFERRER_POLICY], "no-referrer", "{path}");
    }
}

#[tokio::test]
async fn unknown_paths_are_404() {
    let state = test_state();
    assert_eq!(get(app(&state), "/missing").await.status(), StatusCode::NOT_FOUND);
}
