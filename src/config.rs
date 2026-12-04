//! Configuration from environment variables. Every variable read here is
//! documented in the README.

use std::{fmt, path::PathBuf};

use crate::media::AllowedHosts;

#[derive(Clone, Debug)]
pub struct Config {
    /// `error`, `warn`, `info` (default), `debug` or `trace`.
    pub log_level: String,
    pub frontend: FrontendConfig,
    /// `None` when the media proxy is disabled.
    pub media_proxy: Option<MediaProxyConfig>,
    /// `None` when the SWAT.io provider is disabled.
    pub swat: Option<SwatConfig>,
    /// `None` when api.video transcoding is disabled.
    pub api_video: Option<ApiVideoConfig>,
}

#[derive(Clone, Debug)]
pub struct FrontendConfig {
    /// Full page reload interval in seconds.
    pub refresh_secs: u64,
    /// Lowercase `#rgb` or `#rrggbb`; safe to write into the page.
    pub background_color: String,
}

#[derive(Clone, Debug)]
pub struct MediaProxyConfig {
    /// Hosts the proxy may fetch from.
    pub allowed_hosts: AllowedHosts,
    /// Days an item may be absent from the shown feed before it is deleted.
    pub max_age_days: u64,
    pub dir: PathBuf,
}

#[derive(Clone)]
pub struct SwatConfig {
    pub token: String,
    pub workspace_id: u64,
    pub channel_ids: Vec<u64>,
    pub days: u32,
    pub refresh_secs: u64,
}

#[derive(Clone)]
pub struct ApiVideoConfig {
    pub token: String,
}

// Debug is written by hand so tokens can never end up in logs.
impl fmt::Debug for SwatConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SwatConfig")
            .field("token", &"<redacted>")
            .field("workspace_id", &self.workspace_id)
            .field("channel_ids", &self.channel_ids)
            .field("days", &self.days)
            .field("refresh_secs", &self.refresh_secs)
            .finish()
    }
}

impl fmt::Debug for ApiVideoConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiVideoConfig").field("token", &"<redacted>").finish()
    }
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Builds the configuration from any key/value source (used by tests).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let var = |key: &str| get(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());

        let frontend = FrontendConfig {
            refresh_secs: {
                let secs = parse_num(&var, "FRONTEND_REFRESH_SECS", 3600)?;
                if secs < 60 {
                    return Err("FRONTEND_REFRESH_SECS must be at least 60".into());
                }
                secs
            },
            background_color: background_color(var("FRONTEND_BACKGROUND_COLOR").as_deref())?,
        };

        let media_proxy = if parse_bool(&var, "MEDIA_PROXY_ENABLED", false)? {
            let raw = var("MEDIA_PROXY_ALLOWED_HOSTS")
                .ok_or("MEDIA_PROXY_ALLOWED_HOSTS is required when MEDIA_PROXY_ENABLED is true")?;
            let entries: Vec<&str> = raw.split(',').map(str::trim).collect();
            let allowed_hosts = AllowedHosts::parse(&entries).map_err(|e| format!("MEDIA_PROXY_ALLOWED_HOSTS: {e}"))?;
            let max_age_days = parse_num(&var, "MEDIA_PROXY_MAX_AGE", 7)?;
            if max_age_days < 1 {
                return Err("MEDIA_PROXY_MAX_AGE must be at least 1".into());
            }
            Some(MediaProxyConfig {
                allowed_hosts,
                max_age_days,
                dir: PathBuf::from(var("MEDIA_PROXY_DIR").unwrap_or_else(|| "/tmp/media".into())),
            })
        } else {
            None
        };

        let swat = if parse_bool(&var, "PROVIDER_SWAT_IO_ENABLED", false)? {
            let token = var("PROVIDER_SWAT_IO_TOKEN")
                .ok_or("PROVIDER_SWAT_IO_TOKEN is required when PROVIDER_SWAT_IO_ENABLED is true")?;
            let workspace_id = var("PROVIDER_SWAT_IO_WORKSPACE_ID")
                .ok_or("PROVIDER_SWAT_IO_WORKSPACE_ID is required when PROVIDER_SWAT_IO_ENABLED is true")?
                .parse::<u64>()
                .map_err(|_| "PROVIDER_SWAT_IO_WORKSPACE_ID must be a positive number")?;
            let channel_ids = parse_ids(
                "PROVIDER_SWAT_IO_CHANNEL_IDS",
                &var("PROVIDER_SWAT_IO_CHANNEL_IDS")
                    .ok_or("PROVIDER_SWAT_IO_CHANNEL_IDS is required when PROVIDER_SWAT_IO_ENABLED is true")?,
            )?;
            let days = parse_num(&var, "PROVIDER_SWAT_IO_DAYS", 30)?;
            if !(1..=365).contains(&days) {
                return Err("PROVIDER_SWAT_IO_DAYS must be between 1 and 365".into());
            }
            let refresh_secs = parse_num(&var, "PROVIDER_SWAT_IO_REFRESH_SECS", 600)?;
            if refresh_secs < 10 {
                return Err("PROVIDER_SWAT_IO_REFRESH_SECS must be at least 10".into());
            }
            Some(SwatConfig {
                token,
                workspace_id,
                channel_ids,
                days: days as u32,
                refresh_secs,
            })
        } else {
            None
        };

        let api_video = if parse_bool(&var, "API_VIDEO_ENABLED", false)? {
            let token = var("API_VIDEO_TOKEN").ok_or("API_VIDEO_TOKEN is required when API_VIDEO_ENABLED is true")?;
            Some(ApiVideoConfig { token })
        } else {
            None
        };

        if swat.is_none() {
            return Err("at least one content provider must be enabled (PROVIDER_SWAT_IO_ENABLED)".into());
        }

        Ok(Self {
            log_level: log_level(var("LOG_LEVEL").as_deref())?,
            frontend,
            media_proxy,
            swat,
            api_video,
        })
    }
}

/// Validates `LOG_LEVEL`.
pub fn log_level(raw: Option<&str>) -> Result<String, String> {
    let level = raw
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("info")
        .to_ascii_lowercase();
    match level.as_str() {
        "error" | "warn" | "info" | "debug" | "trace" => Ok(level),
        other => Err(format!(
            "LOG_LEVEL must be error, warn, info, debug or trace, got `{other}`"
        )),
    }
}

/// Validates `PORT`; defaults to 8080.
pub fn port(raw: Option<&str>) -> Result<u16, String> {
    match raw.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(8080),
        Some(v) => match v.parse::<u16>() {
            Ok(p) if p > 0 => Ok(p),
            _ => Err("PORT must be a number between 1 and 65535".into()),
        },
    }
}

/// Validates `FRONTEND_BACKGROUND_COLOR` (`#rgb` or `#rrggbb`), returned in
/// lowercase. The value is written into the page, so nothing else is allowed.
fn background_color(raw: Option<&str>) -> Result<String, String> {
    let color = raw.unwrap_or("#f0f0f0").to_ascii_lowercase();
    let digits = color.strip_prefix('#').unwrap_or("");
    if matches!(digits.len(), 3 | 6) && digits.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(color)
    } else {
        Err("FRONTEND_BACKGROUND_COLOR must be a hex colour like #f0f0f0 or #fff".into())
    }
}

fn parse_ids(key: &str, raw: &str) -> Result<Vec<u64>, String> {
    let ids = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse::<u64>()
                .map_err(|_| format!("{key} must be a comma-separated list of numbers, got `{s}`"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if ids.is_empty() {
        return Err(format!("{key} must contain at least one id"));
    }
    Ok(ids)
}

fn parse_num<T: std::str::FromStr>(var: &impl Fn(&str) -> Option<String>, key: &str, default: T) -> Result<T, String> {
    match var(key) {
        Some(v) => v.parse().map_err(|_| format!("{key} must be a positive number")),
        None => Ok(default),
    }
}

fn parse_bool(var: &impl Fn(&str) -> Option<String>, key: &str, default: bool) -> Result<bool, String> {
    match var(key).map(|v| v.to_ascii_lowercase()) {
        None => Ok(default),
        Some(v) if ["1", "true", "yes", "on"].contains(&v.as_str()) => Ok(true),
        Some(v) if ["0", "false", "no", "off"].contains(&v.as_str()) => Ok(false),
        Some(_) => Err(format!("{key} must be true or false")),
    }
}
