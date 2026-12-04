//! Deletes expired cache entries and leftover temp files.
//!
//! An item's mtime is the last time it was part of the shown feed: every sweep refreshes the mtime
//! of everything the current snapshot references (at most once per hour) and deletes what is
//! older than `max_age` and not referenced. Browser hits do not count, and a provider outage
//! keeps the stored snapshot (and its media) alive.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use tokio::task::JoinHandle;

use super::store::touch_if_old;
use crate::AppState;

/// Orphaned sidecars and temp files are only deleted after this age.
const STALE_AFTER: Duration = Duration::from_secs(24 * 3600);
const SWEEP_INTERVAL: Duration = Duration::from_secs(3600);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SweepStats {
    /// Expired data files (each together with its sidecar).
    pub expired: u64,
    pub orphaned_sidecars: u64,
    pub temp_files: u64,
    /// Rendered document directories (`pages/<key>/`) not accessed for `max_age`.
    pub page_dirs: u64,
    /// Leftover temp directories of interrupted document renders.
    pub temp_dirs: u64,
    pub bytes_freed: u64,
}

impl SweepStats {
    pub fn deleted(&self) -> u64 {
        self.expired + self.orphaned_sidecars + self.temp_files + self.page_dirs + self.temp_dirs
    }
}

fn is_key(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn age(modified: SystemTime) -> Duration {
    SystemTime::now().duration_since(modified).unwrap_or_default()
}

async fn remove(path: &Path, size: u64, stats: &mut SweepStats) -> bool {
    match tokio::fs::remove_file(path).await {
        Ok(()) => {
            stats.bytes_freed += size;
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "could not delete cache file");
            false
        }
    }
}

/// Deletes data files not accessed (mtime) for `max_age` with their sidecar, plus orphaned
/// sidecars and `*.tmp` files older than one day. Unknown files are ignored.
pub async fn sweep(dir: &Path, max_age: Duration, keep: &HashSet<String>) -> std::io::Result<SweepStats> {
    let mut stats = SweepStats::default();
    sweep_pages(&dir.join(PAGES_DIR), max_age, keep, &mut stats).await;
    let mut top = match tokio::fs::read_dir(dir).await {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(stats),
        Err(e) => return Err(e),
    };
    while let Some(entry) = top.next_entry().await? {
        if !entry.file_type().await?.is_dir() || entry.file_name() == PAGES_DIR {
            continue;
        }
        let sub = entry.path();
        let Ok(mut files) = tokio::fs::read_dir(&sub).await else {
            continue;
        };
        while let Ok(Some(file)) = files.next_entry().await {
            let Ok(meta) = file.metadata().await else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let Some(name) = file.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            let path = file.path();
            if name.ends_with(".tmp") {
                if age(modified) > STALE_AFTER && remove(&path, meta.len(), &mut stats).await {
                    stats.temp_files += 1;
                }
            } else if let Some(key) = name.strip_suffix(".json").filter(|k| is_key(k)) {
                if age(modified) > STALE_AFTER
                    && !tokio::fs::try_exists(sub.join(key)).await.unwrap_or(true)
                    && remove(&path, meta.len(), &mut stats).await
                {
                    stats.orphaned_sidecars += 1;
                }
            } else if is_key(&name) && keep.contains(&name) {
                touch_if_old(path).await;
            } else if is_key(&name) && age(modified) > max_age {
                let sidecar: PathBuf = sub.join(format!("{name}.json"));
                let sidecar_size = tokio::fs::metadata(&sidecar).await.map(|m| m.len()).unwrap_or(0);
                if remove(&path, meta.len(), &mut stats).await {
                    stats.expired += 1;
                    remove(&sidecar, sidecar_size, &mut stats).await;
                }
            }
        }
    }
    Ok(stats)
}

/// Sub directory of the cache that holds rendered documents.
pub const PAGES_DIR: &str = "pages";
/// Name of the marker file whose mtime is the last access of a rendered document.
pub const PAGES_MARKER: &str = "pages.json";

async fn dir_size(dir: &Path) -> u64 {
    let mut total = 0;
    if let Ok(mut rd) = tokio::fs::read_dir(dir).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            if let Ok(m) = e.metadata().await {
                total += m.len();
            }
        }
    }
    total
}

/// Deletes `pages/<key>/` directories whose `pages.json` is older than `max_age` (or that have
/// none and are older than a day) and `*.tmp` directories older than a day.
async fn sweep_pages(pages: &Path, max_age: Duration, keep: &HashSet<String>, stats: &mut SweepStats) {
    let Ok(mut rd) = tokio::fs::read_dir(pages).await else {
        return;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_temp = name.ends_with(".tmp");
        if keep.contains(&name) {
            touch_if_old(path.join(PAGES_MARKER)).await;
            continue;
        }
        let (modified, limit) = if is_temp {
            (meta.modified().ok(), STALE_AFTER)
        } else {
            match tokio::fs::metadata(path.join(PAGES_MARKER))
                .await
                .and_then(|m| m.modified())
            {
                Ok(m) => (Some(m), max_age),
                Err(_) => (meta.modified().ok(), STALE_AFTER),
            }
        };
        let Some(modified) = modified else {
            continue;
        };
        if age(modified) <= limit {
            continue;
        }
        let size = dir_size(&path).await;
        match tokio::fs::remove_dir_all(&path).await {
            Ok(()) => {
                stats.bytes_freed += size;
                if is_temp {
                    stats.temp_dirs += 1;
                } else {
                    stats.page_dirs += 1;
                }
            }
            Err(e) => tracing::warn!(path = %path.display(), error = %e, "could not delete page directory"),
        }
    }
}

/// Removes all `pages/*.tmp` directories (startup, before any render).
pub async fn remove_page_temp_dirs(dir: &Path) {
    let Ok(mut rd) = tokio::fs::read_dir(dir.join(PAGES_DIR)).await else {
        return;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        if entry.file_name().to_string_lossy().ends_with(".tmp") {
            let _ = tokio::fs::remove_dir_all(entry.path()).await;
        }
    }
}

/// Sweeps once at start and then hourly; the keep-set comes from the current snapshot.
pub fn spawn(state: AppState, max_age: Duration) -> JoinHandle<()> {
    tokio::spawn(async move {
        let Some(store) = &state.media else {
            return;
        };
        let dir = store.dir().to_owned();
        let mut interval = tokio::time::interval(SWEEP_INTERVAL);
        loop {
            interval.tick().await;
            let keep = super::referenced_keys(&state.posts.load());
            match sweep(&dir, max_age, &keep).await {
                Ok(stats) if stats.deleted() > 0 => tracing::info!(
                    expired = stats.expired,
                    orphaned_sidecars = stats.orphaned_sidecars,
                    temp_files = stats.temp_files,
                    page_dirs = stats.page_dirs,
                    temp_dirs = stats.temp_dirs,
                    bytes_freed = stats.bytes_freed,
                    "media cache sweep"
                ),
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "media cache sweep failed"),
            }
        }
    })
}
