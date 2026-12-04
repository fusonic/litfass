//! Static assets embedded in the binary, served under content-hashed names so
//! browsers can cache them forever.

use sha2::{Digest, Sha256};

pub struct Asset {
    pub path: String,
    pub content_type: &'static str,
    pub bytes: &'static [u8],
}

impl Asset {
    fn new(stem: &str, ext: &str, content_type: &'static str, bytes: &'static [u8]) -> Self {
        let hash: String = Sha256::digest(bytes)
            .iter()
            .take(5)
            .map(|b| format!("{b:02x}"))
            .collect();
        Self {
            path: format!("/static/{stem}.{hash}.{ext}"),
            content_type,
            bytes,
        }
    }
}

pub struct Assets {
    pub app_css: Asset,
    pub js: Asset,
    pub icon: Asset,
}

impl Default for Assets {
    fn default() -> Self {
        Self {
            app_css: Asset::new(
                "app",
                "css",
                "text/css; charset=utf-8",
                include_bytes!("../assets/app.css"),
            ),
            js: Asset::new(
                "app",
                "js",
                "text/javascript; charset=utf-8",
                include_bytes!("../assets/app.js"),
            ),
            icon: Asset::new("icon", "svg", "image/svg+xml", include_bytes!("../assets/icon.svg")),
        }
    }
}

impl Assets {
    /// Looks up a hashed asset by its full `/static/...` path.
    pub fn get(&self, path: &str) -> Option<&Asset> {
        [&self.app_css, &self.js, &self.icon]
            .into_iter()
            .find(|a| a.path == path)
    }
}
