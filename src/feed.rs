//! Refresh pipeline: fetch, transcode, rewrite media URLs, publish the snapshot.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

use tokio::{task::JoinHandle, time::MissedTickBehavior};

use crate::{
    AppState,
    model::{MediaKind, Post},
    providers::ContentProvider,
};

/// File name of the persisted snapshot inside `MEDIA_PROXY_DIR`.
pub const SNAPSHOT_FILE: &str = "feed.json";

/// Last good posts per provider id.
#[derive(Default)]
pub struct FeedState {
    by_provider: Mutex<HashMap<String, Vec<Post>>>,
    /// Serialises snapshot file writes.
    persist: tokio::sync::Mutex<()>,
}

impl FeedState {
    /// Replaces one provider's posts and returns the concatenation of all providers' posts.
    fn replace(&self, provider: &str, posts: Vec<Post>) -> Vec<Post> {
        let mut map = self.by_provider.lock().unwrap();
        map.insert(provider.to_owned(), posts);
        map.values().flatten().cloned().collect()
    }
}

fn snapshot_path(state: &AppState) -> Option<PathBuf> {
    state.media.as_ref().map(|m| m.dir().join(SNAPSHOT_FILE))
}

/// Fetches one provider and publishes the result; on a fetch error the previous posts stay.
pub async fn refresh(state: &AppState, provider: &dyn ContentProvider) {
    let started = Instant::now();
    let id = provider.id();
    let mut posts = match provider.fetch().await {
        Ok(posts) => posts,
        Err(e) => {
            tracing::warn!(provider = id, error = %e, "refresh failed, keeping previous posts");
            return;
        }
    };

    if let Some(transcoder) = &state.transcoder
        && let Err(e) = transcoder.apply(&mut posts).await
    {
        tracing::warn!(provider = id, error = %e, "transcoding failed, using original videos");
    }

    // Documents become page images (or vanish) before URLs are rewritten.
    if let Some(documents) = &state.documents {
        documents.apply(&mut posts).await;
    } else {
        for post in &mut posts {
            post.media.retain(|m| m.kind != MediaKind::Document);
        }
    }

    if let Some(store) = &state.media {
        for url in crate::media::rewrite(&mut posts, |url| store.is_fetchable(url)) {
            store.prefetch(url);
        }
    }

    let count = posts.len();
    let all = state.feed.replace(id, posts);
    if let Some(store) = &state.media {
        store.register(&all);
    }
    state.posts.store(Arc::new(all.clone()));
    persist(state, &all).await;
    tracing::info!(
        provider = id,
        posts = count,
        duration_ms = started.elapsed().as_millis() as u64,
        "refresh finished"
    );
}

/// Writes the snapshot atomically (temp file + rename) if the media proxy is enabled.
async fn persist(state: &AppState, posts: &[Post]) {
    let Some(path) = snapshot_path(state) else {
        return;
    };
    let _guard = state.feed.persist.lock().await;
    let json = match serde_json::to_vec(posts) {
        Ok(j) => j,
        Err(e) => {
            tracing::warn!(error = %e, "could not serialise the snapshot");
            return;
        }
    };
    let tmp = path.with_extension("json.tmp");
    let result = async {
        tokio::fs::write(&tmp, json).await?;
        tokio::fs::rename(&tmp, &path).await
    }
    .await;
    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&tmp).await;
        tracing::warn!(path = %path.display(), error = %e, "could not write the snapshot");
    }
}

/// Loads `feed.json` (if any) into the snapshot and the per-provider state.
/// Returns the number of posts loaded.
pub async fn load_snapshot(state: &AppState) -> usize {
    let Some(path) = snapshot_path(state) else {
        return 0;
    };
    load_from(state, &path).await
}

async fn load_from(state: &AppState, path: &Path) -> usize {
    let bytes = match tokio::fs::read(path).await {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "could not read the snapshot");
            return 0;
        }
    };
    let posts: Vec<Post> = match serde_json::from_slice(&bytes) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "ignoring unparsable snapshot");
            return 0;
        }
    };
    let count = posts.len();
    let mut grouped: HashMap<String, Vec<Post>> = HashMap::new();
    for post in &posts {
        grouped.entry(post.provider.clone()).or_default().push(post.clone());
    }
    *state.feed.by_provider.lock().unwrap() = grouped;
    if let Some(store) = &state.media {
        store.register(&posts);
    }
    state.posts.store(Arc::new(posts));
    tracing::info!(posts = count, "loaded the stored snapshot");
    count
}

/// Starts one refresh loop per provider (first refresh immediately).
pub fn spawn(state: AppState, providers: Vec<Arc<dyn ContentProvider>>) -> Vec<JoinHandle<()>> {
    providers
        .into_iter()
        .map(|provider| {
            let state = state.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(provider.refresh_interval());
                interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
                loop {
                    interval.tick().await;
                    refresh(&state, provider.as_ref()).await;
                }
            })
        })
        .collect()
}
