//! Provider-neutral post model, as served by `GET /api/posts`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Post {
    /// Globally unique, prefixed with the provider, e.g. `swat:123`.
    pub id: String,
    pub provider: String,
    /// Social network the post came from, e.g. `linkedin`.
    pub network: Option<String>,
    pub published_at: DateTime<Utc>,
    pub text: String,
    pub author: Author,
    pub media: Vec<Media>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Author {
    pub name: String,
    pub picture: Option<String>,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Media {
    pub kind: MediaKind,
    /// Best URL to display: transcoded > original, proxied if the media proxy is enabled.
    pub url: String,
    /// URL as delivered by the provider.
    pub original_url: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Image,
    Video,
    /// PDF document; only exists between a provider and the feed pipeline, which replaces it
    /// by one `Image` per page (or drops it).
    Document,
}
