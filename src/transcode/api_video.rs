//! api.video transcoder.
//!
//! Videos are matched to api.video entries through their metadata key `url`
//! (the original upload URL). Ready videos get their MP4 asset as display URL,
//! unknown ones are uploaded (api.video pulls the source itself).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use async_trait::async_trait;
use serde::Deserialize;

use super::{TranscodeError, Transcoder};
use crate::{
    config::ApiVideoConfig,
    model::{MediaKind, Post},
};

pub const DEFAULT_BASE_URL: &str = "https://ws.api.video";

const PAGE_SIZE: u32 = 100;
const MAX_PAGES: u32 = 100;
const BODY_EXCERPT: usize = 200;

pub struct ApiVideo {
    cfg: ApiVideoConfig,
    http: reqwest::Client,
    base_url: String,
    /// Video ids known to be playable; no status call is needed for them again.
    playable: Mutex<HashSet<String>>,
    /// Source URLs this process has uploaded successfully.
    uploaded: Mutex<HashSet<String>>,
}

#[derive(Deserialize)]
struct ListResponse {
    #[serde(default)]
    data: Vec<RemoteVideo>,
    pagination: Option<Pagination>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    current_page: u32,
    pages_total: u32,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteVideo {
    video_id: String,
    #[serde(default)]
    metadata: Vec<Metadata>,
    assets: Option<Assets>,
}

#[derive(Clone, Deserialize)]
struct Metadata {
    key: String,
    value: String,
}

#[derive(Clone, Deserialize)]
struct Assets {
    mp4: Option<String>,
}

#[derive(Deserialize)]
struct StatusResponse {
    encoding: Option<Encoding>,
}

#[derive(Deserialize)]
struct Encoding {
    #[serde(default)]
    playable: bool,
}

impl ApiVideo {
    pub fn new(cfg: ApiVideoConfig, http: reqwest::Client, base_url: impl Into<String>) -> Self {
        Self {
            cfg,
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            playable: Mutex::new(HashSet::new()),
            uploaded: Mutex::new(HashSet::new()),
        }
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base_url))
            .bearer_auth(&self.cfg.token)
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response, TranscodeError> {
        let res = req.send().await?;
        let status = res.status();
        if status.is_success() {
            return Ok(res);
        }
        let body = res.text().await.unwrap_or_default();
        let excerpt: String = body.chars().take(BODY_EXCERPT).collect();
        Err(TranscodeError::Response(format!("status {status}: {excerpt}")))
    }

    /// Lists every video of the account, page by page.
    async fn list_all(&self) -> Result<Vec<RemoteVideo>, TranscodeError> {
        let mut all = Vec::new();
        for page in 1..=MAX_PAGES {
            let req = self.request(
                reqwest::Method::GET,
                &format!("/videos?pageSize={PAGE_SIZE}&currentPage={page}"),
            );
            let body: ListResponse = self.send(req).await?.json().await?;
            let empty = body.data.is_empty();
            all.extend(body.data);
            let last = match body.pagination {
                Some(p) => p.current_page >= p.pages_total,
                None => true,
            };
            if empty || last {
                break;
            }
            if page == MAX_PAGES {
                tracing::warn!("api.video listing stopped at the page cap of {MAX_PAGES}");
            }
        }
        Ok(all)
    }

    async fn is_playable(&self, video_id: &str) -> Result<bool, TranscodeError> {
        if self.playable.lock().unwrap().contains(video_id) {
            return Ok(true);
        }
        let req = self.request(reqwest::Method::GET, &format!("/videos/{video_id}/status"));
        let status: StatusResponse = self.send(req).await?.json().await?;
        let playable = status.encoding.is_some_and(|e| e.playable);
        if playable {
            self.playable.lock().unwrap().insert(video_id.to_string());
        }
        Ok(playable)
    }

    async fn upload(&self, url: &str) -> Result<(), TranscodeError> {
        let body = serde_json::json!({
            "title": title_of(url),
            "source": url,
            "metadata": [{ "key": "url", "value": url }],
        });
        self.send(self.request(reqwest::Method::POST, "/videos").json(&body))
            .await?;
        Ok(())
    }
}

/// Last path segment of the URL, without query or fragment.
fn title_of(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(path).to_string()
}

#[async_trait]
impl Transcoder for ApiVideo {
    async fn apply(&self, posts: &mut [Post]) -> Result<(), TranscodeError> {
        let has_video = posts.iter().flat_map(|p| &p.media).any(|m| m.kind == MediaKind::Video);
        if !has_video {
            return Ok(());
        }

        // Match by metadata key, never by position.
        let mut by_url: HashMap<String, RemoteVideo> = HashMap::new();
        for video in self.list_all().await? {
            if let Some(m) = video.metadata.iter().find(|m| m.key == "url") {
                by_url.entry(m.value.clone()).or_insert_with(|| video.clone());
            }
        }

        // Resolve each distinct URL once: Some(mp4) when ready.
        let mut ready: HashMap<String, String> = HashMap::new();
        let mut to_upload: Vec<String> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for url in posts
            .iter()
            .flat_map(|p| &p.media)
            .filter(|m| m.kind == MediaKind::Video)
            .map(|m| m.original_url.as_str())
        {
            if !seen.insert(url) {
                continue;
            }
            match by_url.get(url) {
                Some(video) => {
                    let Some(mp4) = video.assets.as_ref().and_then(|a| a.mp4.as_ref()) else {
                        continue;
                    };
                    match self.is_playable(&video.video_id).await {
                        Ok(true) => {
                            ready.insert(url.to_string(), mp4.clone());
                        }
                        Ok(false) => {}
                        Err(e) => tracing::warn!(video_id = %video.video_id, "api.video status check failed: {e}"),
                    }
                }
                None => {
                    if !self.uploaded.lock().unwrap().contains(url) {
                        to_upload.push(url.to_string());
                    }
                }
            }
        }

        for url in to_upload {
            match self.upload(&url).await {
                Ok(()) => {
                    self.uploaded.lock().unwrap().insert(url);
                }
                Err(e) => tracing::warn!(url = %url, "api.video upload failed: {e}"),
            }
        }

        for media in posts
            .iter_mut()
            .flat_map(|p| &mut p.media)
            .filter(|m| m.kind == MediaKind::Video)
        {
            if let Some(mp4) = ready.get(&media.original_url) {
                media.url = mp4.clone();
            }
        }
        Ok(())
    }
}
