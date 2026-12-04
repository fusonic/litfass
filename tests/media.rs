//! Tests for the media caching proxy (allowed hosts, tokens, rewriting, store, janitor).

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use axum::{
    Router,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use chrono::{TimeZone, Utc};
use http_body_util::BodyExt;
use litfass::{
    media::{
        AllowedHosts, decode_token, encode_token, janitor,
        store::{MediaStore, key_for},
    },
    model::{Author, Media, MediaKind, Post},
};
use tempfile::TempDir;

fn hosts(p: &[&str]) -> AllowedHosts {
    AllowedHosts::parse(p).expect("valid hosts")
}

#[test]
fn hosts_wildcard_and_exact() {
    let p = hosts(&["*.fbcdn.net", "vod.api.video"]);
    assert!(p.matches("https://scontent-fra5-1.xx.fbcdn.net/v/a.jpg?x=1"));
    assert!(p.matches("https://a.fbcdn.net/x"));
    assert!(
        !p.matches("https://fbcdn.net/x"),
        "bare domain is not matched by *.domain"
    );
    assert!(!p.matches("https://xfbcdn.net/x"));
    assert!(p.matches("https://vod.api.video/vod/vi1/mp4/source.mp4"));
    assert!(p.matches("HTTPS://VOD.API.VIDEO/x"));
    assert!(!p.matches("https://a.vod.api.video/x"));
    assert!(!AllowedHosts::default().matches("https://vod.api.video/x"));
}

#[test]
fn hosts_cannot_be_tricked_through_url_structure() {
    let p = hosts(&["*.fbcdn.net"]);
    assert!(!p.matches("https://evil.example/.fbcdn.net/x"));
    assert!(!p.matches("https://evil.example/?h=.fbcdn.net"));
    assert!(!p.matches("https://evil.example#.fbcdn.net/"));
    assert!(!p.matches("https://fbcdn.net.evil.example/x"));
    assert!(!p.matches("https://user@x.fbcdn.net/"));
    assert!(!p.matches("https://user:pw@x.fbcdn.net/"));
    assert!(!p.matches("https://evil.example@x.fbcdn.net/x"));
    assert!(!p.matches("https://x.fbcdn.net:evil@a.fbcdn.net/x"));
    assert!(!p.matches("not a url"));
}

#[test]
fn hosts_scheme_and_ports() {
    let p = hosts(&["vod.api.video", "127.0.0.1:3097"]);
    assert!(p.matches("http://vod.api.video/x"));
    assert!(!p.matches("ftp://vod.api.video/x"));
    assert!(!p.matches("file://vod.api.video/x"));
    assert!(!p.matches("https://vod.api.video:8443/x"));
    assert!(
        p.matches("https://vod.api.video:443/x"),
        "default port is normalised away"
    );
    assert!(p.matches("http://127.0.0.1:3097/a"));
    assert!(!p.matches("http://127.0.0.1:9999/a"));
    assert!(!p.matches("http://127.0.0.1/a"));
}

#[test]
fn host_entry_validation() {
    for bad in [
        "",
        "https://a.com",
        "a.com/x",
        "*",
        "*.",
        "a.*.com",
        "*a.com",
        "a.com:0",
        "a.com:x",
        "u@a.com",
    ] {
        assert!(AllowedHosts::parse(&[bad]).is_err(), "{bad}");
    }
    assert!(AllowedHosts::parse(&["a.com", "*.b.com:8080"]).is_ok());
}

#[test]
fn token_round_trip_and_invalid() {
    let url = "https://vod.api.video/a b?x=1&y=ü";
    let t = encode_token(url);
    assert!(!t.contains('=') && !t.contains('/') && !t.contains('+'));
    assert_eq!(decode_token(&t).as_deref(), Some(url));

    assert_eq!(decode_token("!!!"), None);
    assert_eq!(decode_token(""), None);
    assert_eq!(decode_token(&encode_token("ftp://x/y")), None);
    assert_eq!(decode_token(&encode_token("file:///etc/passwd")), None);
    // invalid UTF-8
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    assert_eq!(decode_token(&URL_SAFE_NO_PAD.encode([0xff, 0xfe, 0xfd])), None);
}

fn post(media: &[&str], picture: Option<&str>) -> Post {
    Post {
        id: "swat:1".into(),
        provider: "swat".into(),
        network: None,
        published_at: Utc.with_ymd_and_hms(2025, 1, 1, 0, 0, 0).unwrap(),
        text: String::new(),
        author: Author {
            name: "A".into(),
            picture: picture.map(str::to_owned),
            url: None,
        },
        media: media
            .iter()
            .map(|u| Media {
                kind: MediaKind::Image,
                url: u.to_string(),
                original_url: u.to_string(),
                width: None,
                height: None,
            })
            .collect(),
    }
}

#[test]
fn rewrite_media_and_picture() {
    let p = hosts(&["vod.api.video", "cdn.swatio.app"]);
    let mut posts = vec![
        post(
            &["https://vod.api.video/a.mp4", "https://other.com/b.jpg"],
            Some("https://cdn.swatio.app/p.png"),
        ),
        post(&["/media/abc"], Some("https://other.com/p.png")),
    ];
    let list = rewrite(&mut posts, &p);
    assert_eq!(
        list,
        vec!["https://vod.api.video/a.mp4", "https://cdn.swatio.app/p.png"]
    );
    let t = encode_token("https://vod.api.video/a.mp4");
    assert_eq!(posts[0].media[0].url, format!("/media/{t}"));
    assert_eq!(posts[0].media[0].original_url, "https://vod.api.video/a.mp4");
    assert_eq!(posts[0].media[1].url, "https://other.com/b.jpg");
    assert_eq!(
        posts[0].author.picture.as_deref(),
        Some(format!("/media/{}", encode_token("https://cdn.swatio.app/p.png")).as_str())
    );
    assert_eq!(posts[1].media[0].url, "/media/abc");
    assert_eq!(posts[1].author.picture.as_deref(), Some("https://other.com/p.png"));
    // idempotent
    assert!(rewrite(&mut posts, &p).is_empty());
}

use litfass::media::rewrite;

// ---------------------------------------------------------------- mock origin

#[derive(Clone, Default)]
struct Origin {
    hits: Arc<Mutex<HashMap<String, usize>>>,
}

impl Origin {
    fn hits(&self, path: &str) -> usize {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }
}

const BODY: &[u8] = b"0123456789abcdefghij";
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

async fn serve_file(State(o): State<Origin>, uri: axum::http::Uri) -> impl IntoResponse {
    let path = uri.path().to_owned();
    *o.hits.lock().unwrap().entry(path.clone()).or_default() += 1;
    match path.as_str() {
        "/err" => (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response(),
        "/slow" => {
            tokio::time::sleep(Duration::from_millis(300)).await;
            ([(header::CONTENT_TYPE, "image/png")], BODY).into_response()
        }
        _ => {
            let mut h = HeaderMap::new();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
            h.insert(header::ETAG, HeaderValue::from_static("\"v1\""));
            (h, BODY).into_response()
        }
    }
}

async fn start_origin() -> (SocketAddr, Origin) {
    let origin = Origin::default();
    let app = Router::new().fallback(get(serve_file)).with_state(origin.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (addr, origin)
}

struct Fixture {
    store: MediaStore,
    origin: Origin,
    addr: SocketAddr,
    dir: TempDir,
}

async fn fixture(max: Option<u64>) -> Fixture {
    let (addr, origin) = start_origin().await;
    let dir = TempDir::new().unwrap();
    let mut store = MediaStore::new(
        dir.path().to_path_buf(),
        hosts(&[&addr.to_string()]),
        reqwest::Client::new(),
    );
    if let Some(m) = max {
        store = store.with_max_object_bytes(m);
    }
    Fixture {
        store,
        origin,
        addr,
        dir,
    }
}

impl Fixture {
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    fn token(&self, path: &str) -> String {
        encode_token(&self.url(path))
    }

    fn data(&self, path: &str) -> PathBuf {
        let key = key_for(&self.url(path));
        self.dir.path().join(&key[0..2]).join(key)
    }

    async fn wait_cached(&self, path: &str) {
        let f = self.data(path);
        let side = f.with_file_name(format!("{}.json", f.file_name().unwrap().to_str().unwrap()));
        for _ in 0..100 {
            if f.exists() && side.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("not cached in time: {path}");
    }

    async fn get(&self, path: &str, headers: &[(&str, &str)], head: bool) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut h = HeaderMap::new();
        for (k, v) in headers {
            h.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        let resp = self.store.handle(&self.token(path), &h, head).await;
        let (parts, body) = resp.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes().to_vec();
        (parts.status, parts.headers, bytes)
    }
}

#[tokio::test]
async fn miss_streams_then_serves_from_disk() {
    let f = fixture(None).await;
    let (status, headers, body) = f.get("/video", &[], false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, BODY);
    assert_eq!(headers[header::CONTENT_TYPE], "video/mp4");

    f.wait_cached("/video").await;
    // let the in-flight entry clear
    tokio::time::sleep(Duration::from_millis(100)).await;
    let hits = f.origin.hits("/video");
    assert_eq!(hits, 2, "one streamed request + one background download");

    let (status, headers, body) = f.get("/video", &[], false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, BODY);
    assert_eq!(headers[header::CONTENT_TYPE], "video/mp4");
    assert_eq!(headers[header::CACHE_CONTROL], IMMUTABLE);
    assert_eq!(f.origin.hits("/video"), hits, "served from disk");

    // sidecar content
    let side = std::fs::read_to_string(format!("{}.json", f.data("/video").display())).unwrap();
    let v: serde_json::Value = serde_json::from_str(&side).unwrap();
    assert_eq!(v["url"], f.url("/video"));
    assert_eq!(v["content_type"], "video/mp4");
    assert_eq!(v["length"], BODY.len());
    assert_eq!(v["etag"], "\"v1\"");
    assert!(v["fetched_at"].is_string());
}

#[tokio::test]
async fn cached_range_and_head() {
    let f = fixture(None).await;
    f.store.prefetch(f.url("/video"));
    f.wait_cached("/video").await;

    let (status, headers, body) = f.get("/video", &[("range", "bytes=2-5")], false).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, b"2345");
    assert_eq!(headers[header::CONTENT_RANGE], "bytes 2-5/20");
    assert_eq!(headers[header::CONTENT_TYPE], "video/mp4");
    assert_eq!(headers[header::CACHE_CONTROL], IMMUTABLE);

    let (status, headers, body) = f.get("/video", &[], true).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.is_empty());
    assert_eq!(headers[header::CONTENT_LENGTH], "20");
    assert_eq!(headers[header::CONTENT_TYPE], "video/mp4");
}

#[tokio::test]
async fn forbidden_and_bad_token() {
    let f = fixture(None).await;
    let h = HeaderMap::new();
    let r = f.store.handle(&encode_token("https://evil.example/x"), &h, false).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = f.store.handle("%%%not-a-token", &h, false).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = f.store.handle(&encode_token("ftp://x/y"), &h, false).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn origin_error_gives_502_and_caches_nothing() {
    let f = fixture(None).await;
    let (status, _, _) = f.get("/err", &[], false).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!f.data("/err").exists());
    let sub = f.data("/err").parent().unwrap().to_owned();
    assert!(
        !sub.exists() || std::fs::read_dir(sub).unwrap().next().is_none(),
        "no leftover files"
    );
}

#[tokio::test]
async fn single_flight_prefetch() {
    let f = fixture(None).await;
    for _ in 0..10 {
        f.store.prefetch(f.url("/slow"));
    }
    f.wait_cached("/slow").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(f.origin.hits("/slow"), 1);
    f.store.prefetch(f.url("/slow"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(f.origin.hits("/slow"), 1, "cached, no new download");
}

#[tokio::test]
async fn prefetch_ignores_non_whitelisted() {
    let f = fixture(None).await;
    f.store.prefetch("https://evil.example/x".into());
    assert!(std::fs::read_dir(f.dir.path()).unwrap().next().is_none());
}

#[tokio::test]
async fn over_max_size_is_served_but_not_cached() {
    let f = fixture(Some(10)).await;
    let (status, _, body) = f.get("/video", &[], false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, BODY);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!f.data("/video").exists());
    let sub = f.data("/video").parent().unwrap().to_owned();
    assert!(
        !sub.exists() || std::fs::read_dir(sub).unwrap().next().is_none(),
        "no temp file left"
    );
}

#[tokio::test]
async fn browser_hit_does_not_change_mtime() {
    let f = fixture(None).await;
    f.store.prefetch(f.url("/video"));
    f.wait_cached("/video").await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let path = f.data("/video");
    set_age(&path, Duration::from_secs(3 * 3600));
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    let (status, _, _) = f.get("/video", &[], false).await;
    assert_eq!(status, StatusCode::OK);
    f.store.prefetch(f.url("/video"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), before);
}

#[tokio::test]
async fn remove_temp_files_at_startup() {
    let f = fixture(None).await;
    let sub = f.dir.path().join("ab");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("x.123.tmp"), b"partial").unwrap();
    std::fs::write(sub.join("keep.txt"), b"x").unwrap();
    f.store.remove_temp_files().await;
    assert!(!sub.join("x.123.tmp").exists());
    assert!(sub.join("keep.txt").exists());
}

fn set_age(path: &std::path::Path, age: Duration) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
}

#[tokio::test]
async fn janitor_sweep() {
    let dir = TempDir::new().unwrap();
    let day = Duration::from_secs(24 * 3600);
    let sub = dir.path().join("ab");
    std::fs::create_dir_all(&sub).unwrap();

    let old_key = format!("ab{}", "0".repeat(62));
    let new_key = format!("ab{}", "1".repeat(62));
    let orphan_key = format!("ab{}", "2".repeat(62));
    for k in [&old_key, &new_key] {
        std::fs::write(sub.join(k), b"12345").unwrap();
        std::fs::write(sub.join(format!("{k}.json")), b"{}").unwrap();
    }
    std::fs::write(sub.join(format!("{orphan_key}.json")), b"{}").unwrap();
    std::fs::write(sub.join("old.tmp"), b"abc").unwrap();
    std::fs::write(sub.join("fresh.tmp"), b"abc").unwrap();
    std::fs::write(sub.join("unknown.txt"), b"abc").unwrap();
    std::fs::write(dir.path().join("feed.json"), b"[]").unwrap();

    set_age(&sub.join(&old_key), 31 * day);
    set_age(&sub.join(format!("{orphan_key}.json")), 2 * day);
    set_age(&sub.join("old.tmp"), 2 * day);
    set_age(&sub.join("unknown.txt"), 100 * day);

    let stats = janitor::sweep(dir.path(), 30 * day, &Default::default()).await.unwrap();
    assert_eq!(stats.expired, 1);
    assert_eq!(stats.orphaned_sidecars, 1);
    assert_eq!(stats.temp_files, 1);
    assert_eq!(stats.bytes_freed, 5 + 2 + 2 + 3);

    assert!(!sub.join(&old_key).exists());
    assert!(!sub.join(format!("{old_key}.json")).exists());
    assert!(sub.join(&new_key).exists());
    assert!(sub.join(format!("{new_key}.json")).exists());
    assert!(!sub.join(format!("{orphan_key}.json")).exists());
    assert!(!sub.join("old.tmp").exists());
    assert!(sub.join("fresh.tmp").exists());
    assert!(sub.join("unknown.txt").exists());
    assert!(dir.path().join("feed.json").exists());
}

#[tokio::test]
async fn janitor_missing_dir_is_ok() {
    let dir = TempDir::new().unwrap();
    let stats = janitor::sweep(&dir.path().join("nope"), Duration::from_secs(1), &Default::default())
        .await
        .unwrap();
    assert_eq!(stats.deleted(), 0);
}

#[tokio::test]
async fn immutable_cache_control_on_miss_pass_through_and_not_modified() {
    let f = fixture(None).await;
    let (status, headers, _) = f.get("/video", &[], false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], IMMUTABLE, "miss pass-through 200");

    let (status, headers, _) = f.get("/other", &[("range", "bytes=0-3")], false).await;
    assert!(status == StatusCode::OK || status == StatusCode::PARTIAL_CONTENT);
    assert_eq!(headers[header::CACHE_CONTROL], IMMUTABLE, "miss pass-through");

    f.wait_cached("/video").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (status, headers, _) = f.get("/video", &[], false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], IMMUTABLE, "hit");
    let (status, headers, _) = f.get("/video", &[("if-none-match", "\"v1\"")], false).await;
    if status == StatusCode::NOT_MODIFIED {
        assert_eq!(headers[header::CACHE_CONTROL], IMMUTABLE, "304");
    }
}

#[tokio::test]
async fn error_responses_are_not_immutable() {
    let f = fixture(None).await;
    let h = HeaderMap::new();
    for token in [
        encode_token("https://evil.example/x"),
        "%%%not-a-token".to_owned(),
        f.token("/err"),
    ] {
        let r = f.store.handle(&token, &h, false).await;
        assert!(!r.status().is_success());
        assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store", "{}", r.status());
    }
}

#[tokio::test]
async fn janitor_keeps_referenced_items_and_refreshes_their_mtime() {
    use std::collections::HashSet;
    let dir = TempDir::new().unwrap();
    let day = Duration::from_secs(24 * 3600);
    let sub = dir.path().join("ab");
    std::fs::create_dir_all(&sub).unwrap();
    let kept = format!("ab{}", "0".repeat(62));
    let gone = format!("ab{}", "1".repeat(62));
    let young = format!("ab{}", "2".repeat(62));
    for k in [&kept, &gone, &young] {
        std::fs::write(sub.join(k), b"12345").unwrap();
        std::fs::write(sub.join(format!("{k}.json")), b"{}").unwrap();
    }
    set_age(&sub.join(&kept), 400 * day);
    set_age(&sub.join(&gone), 8 * day);
    set_age(&sub.join(&young), 3 * day);

    let keep: HashSet<String> = [kept.clone()].into();
    janitor::sweep(dir.path(), 7 * day, &keep).await.unwrap();

    assert!(sub.join(&kept).exists());
    let age = SystemTime::now()
        .duration_since(std::fs::metadata(sub.join(&kept)).unwrap().modified().unwrap())
        .unwrap();
    assert!(age < Duration::from_secs(60), "mtime refreshed, age {age:?}");
    assert!(!sub.join(&gone).exists());
    assert!(!sub.join(format!("{gone}.json")).exists());
    assert!(sub.join(&young).exists(), "younger than max age stays");
}

#[test]
fn referenced_keys_cover_media_pictures_and_pages() {
    let mut p = post(&["/media/x", "https://other/a.png"], Some("/media/x"));
    let url = "https://cdn.swatio.app/a.png";
    let pic = "https://cdn.swatio.app/p.png";
    p.media[0].url = format!("/media/{}", encode_token(url));
    p.author.picture = Some(format!("/media/{}", encode_token(pic)));
    let page_key = "f".repeat(64);
    p.media.push(Media {
        kind: MediaKind::Image,
        url: format!("/media/pages/{page_key}/1.jpg"),
        original_url: "https://x/d.pdf".into(),
        width: None,
        height: None,
    });
    let keys = litfass::media::referenced_keys(&[p]);
    assert_eq!(keys.len(), 3);
    assert!(keys.contains(&key_for(url)) && keys.contains(&key_for(pic)) && keys.contains(&page_key));
}
