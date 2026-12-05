//! Media caching proxy: tokens, rewriting and the registry of served URLs.

pub mod guard;
pub mod janitor;
pub mod store;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

use crate::model::Post;

/// Prefix of rewritten URLs.
pub const MEDIA_PREFIX: &str = "/media/";

/// `base64url(url)` without padding.
pub fn encode_token(url: &str) -> String {
    URL_SAFE_NO_PAD.encode(url.as_bytes())
}

/// Inverse of [`encode_token`]; only returns http(s) URLs.
pub fn decode_token(token: &str) -> Option<String> {
    let bytes = URL_SAFE_NO_PAD.decode(token).ok()?;
    let url = String::from_utf8(bytes).ok()?;
    (url.starts_with("http://") || url.starts_with("https://")).then_some(url)
}

/// Cache keys of every proxied item (`/media/{token}` and `/media/pages/{key}/..`, including
/// author pictures) the posts reference.
pub fn referenced_keys(posts: &[Post]) -> std::collections::HashSet<String> {
    let mut keys = std::collections::HashSet::new();
    let mut add = |url: &str| {
        if let Some(rest) = url.strip_prefix(crate::documents::PAGES_PREFIX) {
            if let Some(key) = rest.split('/').next() {
                keys.insert(key.to_owned());
            }
        } else if let Some(token) = url.strip_prefix(MEDIA_PREFIX)
            && let Some(original) = decode_token(token)
        {
            keys.insert(store::key_for(&original));
        }
    };
    for post in posts {
        for media in &post.media {
            add(&media.url);
        }
        if let Some(picture) = &post.author.picture {
            add(picture);
        }
    }
    keys
}

/// Rewrites media and author picture URLs to `/media/{token}`, except those `fetchable` rejects
/// (local or private addresses), which stay as they are.
/// Returns the original URLs that were rewritten (deduplicated, in order), for prefetching.
pub fn rewrite(posts: &mut [Post], fetchable: impl Fn(&str) -> bool) -> Vec<String> {
    let mut rewritten: Vec<String> = Vec::new();
    let mut handle = |url: &mut String| {
        if url.starts_with(MEDIA_PREFIX) || !fetchable(url) {
            return;
        }
        let original = std::mem::replace(url, format!("{MEDIA_PREFIX}{}", encode_token(url)));
        if !rewritten.contains(&original) {
            rewritten.push(original);
        }
    };
    for post in posts {
        for media in &mut post.media {
            handle(&mut media.url);
        }
        if let Some(picture) = post.author.picture.as_mut() {
            handle(picture);
        }
    }
    rewritten
}
