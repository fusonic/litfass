//! Media caching proxy: URL patterns, tokens and rewriting.

pub mod janitor;
pub mod store;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

use crate::model::Post;

/// Prefix of rewritten URLs.
pub const MEDIA_PREFIX: &str = "/media/";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    /// `*.domain`: matches any subdomain of `host` (the domain), not the domain itself.
    wildcard: bool,
    host: String,
    /// `None` means the scheme's default port.
    port: Option<u16>,
}

/// Allow-list of hosts the proxy may fetch from.
///
/// Entries are `host` or `*.domain` (wildcard only as the complete leftmost label, matching any
/// subdomain at any depth but not the domain itself), each with an optional `:port`. An entry
/// without port only matches the scheme's default port. Only http(s) URLs without userinfo match;
/// hosts are compared case-insensitively after the `url` crate's normalisation.
#[derive(Clone, Debug, Default)]
pub struct AllowedHosts(Vec<Entry>);

impl AllowedHosts {
    /// Parses entries such as `vod.api.video`, `*.fbcdn.net` or `127.0.0.1:3097`.
    pub fn parse<S: AsRef<str>>(entries: &[S]) -> Result<Self, String> {
        entries
            .iter()
            .map(|e| parse_entry(e.as_ref()))
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn matches(&self, url: &str) -> bool {
        let Ok(url) = url::Url::parse(url) else {
            return false;
        };
        if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
            return false;
        }
        let Some(host) = url.host_str() else {
            return false;
        };
        let port = url.port();
        self.0.iter().any(|e| {
            e.port == port
                && if e.wildcard {
                    host.len() > e.host.len() + 1
                        && host.ends_with(e.host.as_str())
                        && host.as_bytes()[host.len() - e.host.len() - 1] == b'.'
                } else {
                    host == e.host
                }
        })
    }
}

fn parse_entry(raw: &str) -> Result<Entry, String> {
    let bad = |why: &str| format!("`{raw}` {why}");
    let entry = raw.trim().to_ascii_lowercase();
    if entry.is_empty() {
        return Err("empty entry".into());
    }
    if entry.contains("://") || entry.contains(['/', '?', '#', '@', '[', ']']) || entry.contains(char::is_whitespace) {
        return Err(bad("must be a host name without scheme, path or userinfo"));
    }
    let (host, port) = match entry.split_once(':') {
        Some((host, port)) => {
            let port: u16 = port
                .parse()
                .ok()
                .filter(|p| *p != 0)
                .ok_or_else(|| bad("has an invalid port"))?;
            (host, Some(port))
        }
        None => (entry.as_str(), None),
    };
    let (wildcard, domain) = match host.strip_prefix("*.") {
        Some(domain) => (true, domain),
        None => (false, host),
    };
    if domain.is_empty() {
        return Err(bad("needs a host"));
    }
    if domain.contains('*') {
        return Err(bad("may only use `*` as the complete leftmost label (`*.example.com`)"));
    }
    let domain = url::Host::parse(domain)
        .map_err(|_| bad("is not a valid host name"))?
        .to_string();
    Ok(Entry {
        wildcard,
        host: domain,
        port,
    })
}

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

/// Rewrites whitelisted media and author picture URLs to `/media/{token}`.
/// Returns the original URLs that were rewritten (deduplicated, in order), for prefetching.
pub fn rewrite(posts: &mut [Post], allowed: &AllowedHosts) -> Vec<String> {
    let mut rewritten: Vec<String> = Vec::new();
    let mut handle = |url: &mut String| {
        if url.starts_with(MEDIA_PREFIX) || !allowed.matches(url) {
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
