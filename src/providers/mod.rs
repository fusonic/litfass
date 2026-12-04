//! Content providers: sources of posts for the wall.

use std::{sync::Arc, time::Duration};

pub mod swat;

use async_trait::async_trait;

use crate::{config::Config, model::Post};

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("unexpected response: {0}")]
    Response(String),
}

#[async_trait]
pub trait ContentProvider: Send + Sync {
    /// Short stable name, e.g. `swat`.
    fn id(&self) -> &'static str;
    fn refresh_interval(&self) -> Duration;
    async fn fetch(&self) -> Result<Vec<Post>, ProviderError>;
}

/// Builds every provider enabled in the configuration.
pub fn build(cfg: &Config, http: &reqwest::Client) -> Vec<Arc<dyn ContentProvider>> {
    let mut providers: Vec<Arc<dyn ContentProvider>> = Vec::new();
    if let Some(swat) = &cfg.swat {
        providers.push(Arc::new(swat::SwatProvider::new(
            swat.clone(),
            http.clone(),
            swat::SwatProvider::DEFAULT_ENDPOINT,
        )));
    }
    providers
}
