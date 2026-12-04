//! HTTP layer: router and shared state.

use std::{sync::Arc, time::Duration};

use axum::http::{HeaderMap, Method};

use arc_swap::ArcSwap;
use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};

use askama::Template;

use crate::{
    assets::Assets,
    config::Config,
    documents::DocumentRenderer,
    feed::FeedState,
    media::{AllowedHosts, store::MediaStore},
    model::Post,
    transcode::{
        Transcoder,
        api_video::{self, ApiVideo},
    },
};

/// Maximum number of redirects followed when fetching proxied media.
const MAX_MEDIA_REDIRECTS: usize = 5;

pub struct App {
    pub cfg: Config,
    pub http: reqwest::Client,
    /// Current snapshot served by `/api/posts`.
    pub posts: ArcSwap<Vec<Post>>,
    pub assets: Assets,
    /// `None` when the media proxy is disabled.
    pub media: Option<MediaStore>,
    /// `None` when the media proxy is disabled.
    pub documents: Option<DocumentRenderer>,
    /// `None` when api.video is disabled.
    pub transcoder: Option<Arc<dyn Transcoder>>,
    /// Per-provider posts the snapshot is built from.
    pub feed: FeedState,
}

/// External endpoints; tests point them at mock servers.
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub api_video: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            api_video: api_video::DEFAULT_BASE_URL.to_owned(),
        }
    }
}

/// Client for proxied media: no total timeout (large videos), redirects only to whitelisted URLs.
fn media_client(allowed: AllowedHosts) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= MAX_MEDIA_REDIRECTS {
                attempt.error("too many redirects")
            } else if allowed.matches(attempt.url().as_str()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
}

pub type AppState = Arc<App>;

impl App {
    pub fn new(cfg: Config) -> Result<AppState, reqwest::Error> {
        Self::with_endpoints(cfg, Endpoints::default())
    }

    pub fn with_endpoints(cfg: Config, endpoints: Endpoints) -> Result<AppState, reqwest::Error> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .build()?;
        let media = match &cfg.media_proxy {
            Some(proxy) => {
                let allowed = proxy.allowed_hosts.clone();
                Some(MediaStore::new(
                    proxy.dir.clone(),
                    allowed.clone(),
                    media_client(allowed)?,
                ))
            }
            None => None,
        };
        let documents = media.clone().map(DocumentRenderer::new);
        let transcoder = cfg.api_video.as_ref().map(|c| {
            Arc::new(ApiVideo::new(c.clone(), http.clone(), endpoints.api_video.clone())) as Arc<dyn Transcoder>
        });
        Ok(Arc::new(Self {
            cfg,
            http,
            posts: ArcSwap::from_pointee(Vec::new()),
            assets: Assets::default(),
            media,
            documents,
            transcoder,
            feed: FeedState::default(),
        }))
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/static/{file}", get(static_file))
        .route("/_health", get(health))
        .route("/api/posts", get(posts))
        .route("/media/{token}", get(media).head(media))
        .route("/media/pages/{key}/{file}", get(page).head(page))
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

async fn health() -> &'static str {
    "OK"
}

#[derive(Template)]
#[template(path = "index.html")]
struct IndexTemplate<'a> {
    icon_path: &'a str,
    css_path: &'a str,
    js_path: &'a str,
    background_color: &'a str,
    refresh_secs: u64,
}

async fn index(State(state): State<AppState>) -> Response {
    let page = IndexTemplate {
        icon_path: &state.assets.icon.path,
        css_path: &state.assets.app_css.path,
        js_path: &state.assets.js.path,
        background_color: &state.cfg.frontend.background_color,
        refresh_secs: state.cfg.frontend.refresh_secs,
    };
    match page.render() {
        Ok(html) => (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            html,
        )
            .into_response(),
        Err(err) => {
            tracing::error!(%err, "rendering index failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn static_file(State(state): State<AppState>, Path(file): Path<String>) -> Response {
    match state.assets.get(&format!("/static/{file}")) {
        Some(asset) => (
            [
                (header::CONTENT_TYPE, asset.content_type),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            ],
            asset.bytes,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn posts(State(state): State<AppState>) -> Response {
    let snapshot = state.posts.load_full();
    ([(header::CACHE_CONTROL, "no-store")], Json(&*snapshot)).into_response()
}

async fn media(
    State(state): State<AppState>,
    Path(token): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    match &state.media {
        Some(store) => store.handle(&token, &headers, method == Method::HEAD).await,
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn page(
    State(state): State<AppState>,
    Path((key, file)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    match &state.documents {
        Some(docs) => docs.handle(&key, &file, &headers, method == Method::HEAD).await,
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let headers = res.headers_mut();
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    res
}
