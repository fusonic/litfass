mod common;

use axum::http::{StatusCode, header};
use common::*;

/// Values of every `src="/static/..."` / `href="/static/..."` in the page.
fn static_links(html: &str) -> Vec<String> {
    html.split(['"', '\''])
        .filter(|s| s.starts_with("/static/"))
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn index_renders_configuration_and_assets() {
    let state = frontend_state("#123abc", "120");
    let res = get(app(&state), "/").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-cache");
    let html = body_string(res).await;
    assert!(html.contains("lang=\"de\""));
    assert!(html.contains("--background: #123abc"));
    assert!(html.contains("data-refresh-secs=\"120\""));
    assert!(html.contains("https://fonts.bunny.net/css?family=dm-sans:400,700&display=swap"));
    assert!(html.contains("<link rel=\"preconnect\" href=\"https://fonts.bunny.net\">"));
    assert!(!html.contains("eruda"));
    assert!(!html.contains("fonts.googleapis.com"));
    let links = static_links(&html);
    assert_eq!(links.len(), 3, "{links:?}");
    for ext in [".css", ".js", ".svg"] {
        assert!(links.iter().any(|l| l.ends_with(ext)), "missing {ext}");
    }
}

#[tokio::test]
async fn hashed_assets_are_served_immutable() {
    let state = test_state();
    let html = body_string(get(app(&state), "/").await).await;
    for link in static_links(&html) {
        let res = get(app(&state), &link).await;
        assert_eq!(res.status(), StatusCode::OK, "{link}");
        assert_eq!(
            res.headers()[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable",
            "{link}"
        );
        let expected = if link.ends_with(".css") {
            "text/css; charset=utf-8"
        } else if link.ends_with(".js") {
            "text/javascript; charset=utf-8"
        } else {
            "image/svg+xml"
        };
        assert_eq!(res.headers()[header::CONTENT_TYPE], expected, "{link}");
        assert!(!body_string(res).await.is_empty());
    }
}

#[tokio::test]
async fn unknown_static_file_is_404() {
    let state = test_state();
    assert_eq!(
        get(app(&state), "/static/app.0000000000.css").await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(get(app(&state), "/static/nope").await.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn icon_is_an_svg_and_there_is_no_favicon_ico() {
    let state = test_state();
    let html = body_string(get(app(&state), "/").await).await;
    let icon = static_links(&html)
        .into_iter()
        .find(|p| p.starts_with("/static/icon."))
        .expect("icon link in the page");
    let res = get(app(&state), &icon).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/svg+xml");
    assert_eq!(get(app(&state), "/favicon.ico").await.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn frontend_responses_carry_security_headers() {
    let state = test_state();
    let html = body_string(get(app(&state), "/").await).await;
    let mut paths = static_links(&html);
    paths.extend(["/".into(), "/static/nope".into()]);
    for path in paths {
        let res = get(app(&state), &path).await;
        assert_eq!(res.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{path}");
        assert_eq!(res.headers()[header::REFERRER_POLICY], "no-referrer", "{path}");
    }
}
