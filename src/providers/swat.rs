//! SWAT.io content provider (GraphQL).

use std::time::Duration;

use async_trait::async_trait;
use jiff::{Timestamp, ToSpan, civil, tz::Offset};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ContentProvider, ProviderError};
use crate::{
    config::SwatConfig,
    model::{Author, Media, MediaKind, Post},
};

/// Hard cap on the number of pages fetched per refresh.
const MAX_PAGES: usize = 50;

/// Builds the query with inline literals, mirroring the known-working n8n query.
/// The first page has no `after` argument; the cursor is inlined as a JSON string.
fn build_query(cfg: &SwatConfig, from: &str, to: &str, after: Option<&str>) -> String {
    let channels = cfg.channel_ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    let after = after
        .map(|c| format!("\n    after: {}", serde_json::to_string(c).unwrap_or_default()))
        .unwrap_or_default();
    format!(
        r#"query list {{
  postList(
    workspace_id: {ws}
    channel_ids: [{channels}]
    order: asc
    date_from: "{from}"
    date_to: "{to}"{after}
  ) {{
    posts {{
      id
      published
      publication_at
      message
      thumbnail_link
      profile {{
        name
        picture
        link
      }}
      attachments {{
        category
        description
        link
        title
        source
        source_uploaded
        source_uploaded_size
        source_uploaded_width
        source_uploaded_height
      }}
    }}
    pagination {{
      after
    }}
  }}
}}"#,
        ws = cfg.workspace_id
    )
}

pub struct SwatProvider {
    cfg: SwatConfig,
    http: reqwest::Client,
    endpoint: String,
}

impl SwatProvider {
    pub const DEFAULT_ENDPOINT: &str = "https://graphql.swatio.app/api";

    pub fn new(cfg: SwatConfig, http: reqwest::Client, endpoint: impl Into<String>) -> Self {
        Self {
            cfg,
            http,
            endpoint: endpoint.into(),
        }
    }

    async fn fetch_page(&self, from: &str, to: &str, after: Option<&str>) -> Result<PostList, ProviderError> {
        let body = json!({
            "query": build_query(&self.cfg, from, to, after),
            "variables": {},
        });
        let res = self
            .http
            .post(&self.endpoint)
            // Assumption (to be verified with a real token): bearer authentication.
            .bearer_auth(&self.cfg.token)
            .json(&body)
            .send()
            .await?;
        let status = res.status();
        if !status.is_success() {
            return Err(ProviderError::Response(format!("HTTP status {status}")));
        }
        let bytes = res.bytes().await?;
        let parsed: GraphQlResponse =
            serde_json::from_slice(&bytes).map_err(|e| ProviderError::Response(format!("invalid JSON: {e}")))?;
        if let Some(first) = parsed.errors.as_ref().and_then(|e| e.first()) {
            let msg = first.message.as_deref().unwrap_or("unknown error");
            return Err(ProviderError::Response(format!("GraphQL error: {msg}")));
        }
        parsed
            .data
            .and_then(|d| d.post_list)
            .ok_or_else(|| ProviderError::Response("missing data.postList".into()))
    }
}

#[async_trait]
impl ContentProvider for SwatProvider {
    fn id(&self) -> &'static str {
        "swat"
    }

    fn refresh_interval(&self) -> Duration {
        Duration::from_secs(self.cfg.refresh_secs)
    }

    async fn fetch(&self) -> Result<Vec<Post>, ProviderError> {
        let now = Timestamp::now();
        let today = Offset::UTC.to_datetime(now).date();
        let to = today.strftime("%Y-%m-%d").to_string();
        let from = today
            .saturating_sub(i64::from(self.cfg.days).days())
            .strftime("%Y-%m-%d")
            .to_string();

        let mut posts = Vec::new();
        let mut after: Option<String> = None;
        let mut pages = 0;
        loop {
            let page = match self.fetch_page(&from, &to, after.as_deref()).await {
                Ok(page) => page,
                Err(e) if pages > 0 => {
                    tracing::warn!(error = %e, pages, "SWAT.io follow-up page failed, keeping posts so far");
                    break;
                }
                Err(e) => return Err(e),
            };
            pages += 1;
            let page_empty = page.posts.as_ref().is_none_or(Vec::is_empty);
            for raw in page.posts.unwrap_or_default() {
                if let Some(post) = map_post(raw, now) {
                    posts.push(post);
                }
            }
            let next = page.pagination.and_then(|p| p.after).filter(|a| !a.is_empty());
            match next {
                Some(next) if !page_empty => {
                    if pages >= MAX_PAGES {
                        tracing::warn!(pages, "SWAT.io pagination cap reached, truncating");
                        break;
                    }
                    after = Some(next);
                }
                _ => break,
            }
        }
        Ok(posts)
    }
}

#[derive(Deserialize)]
struct GraphQlResponse {
    data: Option<Data>,
    errors: Option<Vec<GraphQlError>>,
}

#[derive(Deserialize)]
struct GraphQlError {
    message: Option<String>,
}

#[derive(Deserialize)]
struct Data {
    #[serde(rename = "postList")]
    post_list: Option<PostList>,
}

#[derive(Deserialize)]
struct PostList {
    posts: Option<Vec<RawPost>>,
    pagination: Option<Pagination>,
}

#[derive(Deserialize)]
struct Pagination {
    after: Option<String>,
}

#[derive(Deserialize)]
struct RawPost {
    id: Option<Value>,
    published: Option<bool>,
    publication_at: Option<String>,
    message: Option<String>,
    profile: Option<Profile>,
    attachments: Option<Vec<Attachment>>,
}

#[derive(Deserialize)]
struct Profile {
    name: Option<String>,
    picture: Option<String>,
    link: Option<String>,
}

#[derive(Deserialize)]
struct Attachment {
    category: Option<String>,
    source_uploaded: Option<String>,
    source_uploaded_width: Option<Value>,
    source_uploaded_height: Option<Value>,
}

fn parse_date(s: &str) -> Option<Timestamp> {
    if let Ok(ts) = s.parse::<Timestamp>() {
        return Some(ts);
    }
    // Assumption: naive timestamps are UTC.
    civil::DateTime::strptime("%Y-%m-%d %H:%M:%S", s)
        .ok()
        .and_then(|dt| Offset::UTC.to_timestamp(dt).ok())
}

fn dimension(v: &Option<Value>) -> Option<u32> {
    match v.as_ref()? {
        Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn network(link: &str) -> Option<&'static str> {
    let rest = link.split_once("://").map_or(link, |(_, r)| r);
    let host = rest
        .split(['/', '?', '#'])
        .next()?
        .rsplit('@')
        .next()?
        .split(':')
        .next()?
        .to_ascii_lowercase();
    let is = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    if is("linkedin.com") {
        Some("linkedin")
    } else if is("instagram.com") {
        Some("instagram")
    } else if is("facebook.com") || is("fb.com") {
        Some("facebook")
    } else if is("tiktok.com") {
        Some("tiktok")
    } else if is("youtube.com") || is("youtu.be") {
        Some("youtube")
    } else if is("x.com") || is("twitter.com") {
        Some("x")
    } else {
        None
    }
}

fn map_post(raw: RawPost, now: Timestamp) -> Option<Post> {
    let id = match raw.id? {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    if raw.published != Some(true) {
        return None;
    }
    let published_at = match raw.publication_at.as_deref().and_then(parse_date) {
        Some(d) => d,
        None => {
            tracing::debug!(id, "skipping SWAT.io post with unparsable publication_at");
            return None;
        }
    };
    if published_at >= now {
        return None;
    }

    let profile = raw.profile;
    let link = profile.as_ref().and_then(|p| p.link.clone());
    let media = raw
        .attachments
        .unwrap_or_default()
        .into_iter()
        .filter_map(|a| {
            let kind = match a.category.as_deref() {
                Some("video") => MediaKind::Video,
                Some("photo") => MediaKind::Image,
                Some("document") => MediaKind::Document,
                _ => return None,
            };
            let url = a.source_uploaded.filter(|u| !u.is_empty())?;
            Some(Media {
                kind,
                original_url: url.clone(),
                url,
                width: dimension(&a.source_uploaded_width),
                height: dimension(&a.source_uploaded_height),
            })
        })
        .collect();

    Some(Post {
        id: format!("swat:{id}"),
        provider: "swat".into(),
        network: link.as_deref().and_then(network).map(str::to_string),
        published_at,
        text: raw.message.unwrap_or_default(),
        author: Author {
            name: profile.as_ref().and_then(|p| p.name.clone()).unwrap_or_default(),
            picture: profile
                .as_ref()
                .and_then(|p| p.picture.clone())
                .filter(|p| !p.is_empty()),
            url: link,
        },
        media,
    })
}
