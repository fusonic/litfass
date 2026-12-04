//! Video transcoding services.

pub mod api_video;

use async_trait::async_trait;

use crate::model::Post;

#[derive(Debug, thiserror::Error)]
pub enum TranscodeError {
    #[error("request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("unexpected response: {0}")]
    Response(String),
}

/// Replaces video `url`s with transcoded ones where ready and starts
/// transcoding for unknown ones.
#[async_trait]
pub trait Transcoder: Send + Sync {
    async fn apply(&self, posts: &mut [Post]) -> Result<(), TranscodeError>;
}
