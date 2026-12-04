//! Shared helpers for the integration tests.
#![allow(dead_code)]

use std::collections::HashMap;

use axum::{
    Router,
    body::Body,
    http::{Request, Response},
};
use chrono::{TimeZone, Utc};
use http_body_util::BodyExt;
use litfass::{
    App, AppState,
    config::Config,
    model::{Author, Media, MediaKind, Post},
    router,
};
use tower::ServiceExt;

/// Builds a configuration from `from_lookup` with SWAT enabled and dummy values.
pub fn test_config(extra: &[(&str, &str)]) -> Config {
    let mut vars: HashMap<String, String> = HashMap::from([
        ("PROVIDER_SWAT_IO_ENABLED".into(), "true".into()),
        ("PROVIDER_SWAT_IO_TOKEN".into(), "dummy-token".into()),
        ("PROVIDER_SWAT_IO_WORKSPACE_ID".into(), "1".into()),
        ("PROVIDER_SWAT_IO_CHANNEL_IDS".into(), "1,2".into()),
    ]);
    for (k, v) in extra {
        vars.insert(k.to_string(), v.to_string());
    }
    Config::from_lookup(|k| vars.get(k).cloned()).expect("test config")
}

pub fn test_state() -> AppState {
    App::new(test_config(&[])).expect("app")
}

pub fn sample_post() -> Post {
    Post {
        id: "swat:123".into(),
        provider: "swat".into(),
        network: Some("linkedin".into()),
        published_at: Utc.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap(),
        text: "Hello Litfass".into(),
        author: Author {
            name: "Acme".into(),
            picture: None,
            url: Some("https://example.com/acme".into()),
        },
        media: vec![Media {
            kind: MediaKind::Video,
            url: "https://example.com/v.mp4".into(),
            original_url: "https://example.com/v.mp4".into(),
            width: Some(1080),
            height: Some(1920),
        }],
    }
}

/// Sends a GET request through the router.
pub async fn get(app: Router, path: &str) -> Response<Body> {
    app.oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

pub async fn body_string(res: Response<Body>) -> String {
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

pub fn app(state: &AppState) -> Router {
    router(state.clone())
}

/// State with a custom background colour and refresh interval.
pub fn frontend_state(background: &str, refresh_secs: &str) -> AppState {
    App::new(test_config(&[
        ("FRONTEND_BACKGROUND_COLOR", background),
        ("FRONTEND_REFRESH_SECS", refresh_secs),
    ]))
    .expect("app")
}

/// Builds a minimal valid PDF whose pages are filled red rectangles of the given sizes (points).
pub fn make_pdf(sizes: &[(u32, u32)]) -> Vec<u8> {
    let n = sizes.len();
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    let mut obj = |out: &mut Vec<u8>, id: usize, body: &str| {
        offsets.push((id, out.len()));
        out.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    };
    obj(&mut out, 1, "<< /Type /Catalog /Pages 2 0 R >>");
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + 2 * i)).collect();
    obj(
        &mut out,
        2,
        &format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")),
    );
    for (i, (w, h)) in sizes.iter().enumerate() {
        let (page, content) = (3 + 2 * i, 4 + 2 * i);
        obj(
            &mut out,
            page,
            &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {content} 0 R >>"),
        );
        let stream = format!("1 0 0 rg 0 0 {} {} re f", w / 2, h / 2);
        obj(
            &mut out,
            content,
            &format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
        );
    }
    let xref = out.len();
    let total = 3 + 2 * n;
    offsets.sort();
    out.extend_from_slice(format!("xref\n0 {total}\n0000000000 65535 f \n").as_bytes());
    for (_, off) in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {total} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}
