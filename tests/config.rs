use std::{collections::HashMap, path::PathBuf};

use litfass::config::{Config, log_level, port};

fn cfg(vars: &[(&str, &str)]) -> Result<Config, String> {
    let mut m: HashMap<String, String> = HashMap::from([
        ("PROVIDER_SWAT_IO_ENABLED".into(), "true".into()),
        ("PROVIDER_SWAT_IO_TOKEN".into(), "secret-swat-token".into()),
        ("PROVIDER_SWAT_IO_WORKSPACE_ID".into(), "1001".into()),
        ("PROVIDER_SWAT_IO_CHANNEL_IDS".into(), "2001, 2002".into()),
    ]);
    for (k, v) in vars {
        m.insert(k.to_string(), v.to_string());
    }
    Config::from_lookup(|k| m.get(k).cloned())
}

fn err(vars: &[(&str, &str)]) -> String {
    cfg(vars).unwrap_err()
}

#[test]
fn defaults() {
    let c = cfg(&[]).unwrap();
    assert_eq!(c.log_level, "info");
    assert_eq!(c.frontend.refresh_secs, 3600);
    assert_eq!(c.frontend.background_color, "#f0f0f0");
    assert!(c.media_proxy.is_none());
    assert!(c.api_video.is_none());
    let swat = c.swat.unwrap();
    assert_eq!(swat.token, "secret-swat-token");
    assert_eq!(swat.workspace_id, 1001);
    assert_eq!(swat.channel_ids, vec![2001, 2002]);
    assert_eq!(swat.days, 30);
    assert_eq!(swat.refresh_secs, 600);
}

#[test]
fn media_proxy_defaults_and_values() {
    let c = cfg(&[
        ("MEDIA_PROXY_ENABLED", "true"),
        ("MEDIA_PROXY_ALLOWED_HOSTS", " VOD.api.video , *.fbcdn.net,a.test:8080 "),
    ])
    .unwrap();
    let p = c.media_proxy.unwrap();
    assert!(p.allowed_hosts.matches("https://vod.api.video/x"));
    assert!(p.allowed_hosts.matches("https://x.fbcdn.net/x"));
    assert!(p.allowed_hosts.matches("http://a.test:8080/x"));
    assert!(!p.allowed_hosts.matches("http://a.test/x"));
    assert_eq!(p.max_age_days, 7);
    assert_eq!(p.dir, PathBuf::from("/tmp/media"));

    let c = cfg(&[
        ("MEDIA_PROXY_ENABLED", "1"),
        ("MEDIA_PROXY_ALLOWED_HOSTS", "x"),
        ("MEDIA_PROXY_MAX_AGE", "7"),
        ("MEDIA_PROXY_DIR", "/data"),
    ])
    .unwrap();
    let p = c.media_proxy.unwrap();
    assert_eq!((p.max_age_days, p.dir), (7, PathBuf::from("/data")));
}

#[test]
fn media_proxy_is_ignored_when_disabled() {
    let c = cfg(&[("MEDIA_PROXY_ALLOWED_HOSTS", "ftp://invalid")]).unwrap();
    assert!(c.media_proxy.is_none());
}

#[test]
fn media_proxy_validation() {
    let on = ("MEDIA_PROXY_ENABLED", "true");
    assert!(err(&[on]).contains("MEDIA_PROXY_ALLOWED_HOSTS is required"));
    for bad in [
        " , ",
        "a,,b",
        "https://a.com",
        "a.com/x",
        "a.com?x",
        "*",
        "*.",
        "a.*.com",
        "*a.com",
        "**.a.com",
        "a.com:",
        "a.com:0",
        "a.com:70000",
        "a.com:x",
        "u@a.com",
    ] {
        let e = err(&[on, ("MEDIA_PROXY_ALLOWED_HOSTS", bad)]);
        assert!(e.contains("MEDIA_PROXY_ALLOWED_HOSTS"), "{bad}: {e}");
    }
    let ok = ("MEDIA_PROXY_ALLOWED_HOSTS", "a");
    assert!(err(&[on, ok, ("MEDIA_PROXY_MAX_AGE", "0")]).contains("MEDIA_PROXY_MAX_AGE"));
    assert!(err(&[on, ok, ("MEDIA_PROXY_MAX_AGE", "x")]).contains("MEDIA_PROXY_MAX_AGE"));
}

#[test]
fn frontend_validation() {
    assert_eq!(
        cfg(&[("FRONTEND_REFRESH_SECS", "60")]).unwrap().frontend.refresh_secs,
        60
    );
    assert!(err(&[("FRONTEND_REFRESH_SECS", "59")]).contains("at least 60"));
    assert!(err(&[("FRONTEND_REFRESH_SECS", "abc")]).contains("FRONTEND_REFRESH_SECS"));
    assert!(err(&[("FRONTEND_REFRESH_SECS", "-5")]).contains("FRONTEND_REFRESH_SECS"));
}

#[test]
fn background_colour_validation() {
    let colour = |v: &str| cfg(&[("FRONTEND_BACKGROUND_COLOR", v)]).map(|c| c.frontend.background_color);
    assert_eq!(colour("#FFC800").unwrap(), "#ffc800");
    assert_eq!(colour(" #AbC ").unwrap(), "#abc");
    for bad in [
        "ffc800",
        "#ff",
        "#ffff",
        "#fffff",
        "#fffffff",
        "#gggggg",
        "red",
        "#fff;}</style><script>",
        "rgb(1,2,3)",
    ] {
        assert!(colour(bad).is_err(), "{bad} should be rejected");
    }
}

#[test]
fn swat_required_values() {
    assert!(err(&[("PROVIDER_SWAT_IO_TOKEN", "")]).contains("PROVIDER_SWAT_IO_TOKEN is required"));
    assert!(err(&[("PROVIDER_SWAT_IO_WORKSPACE_ID", "")]).contains("PROVIDER_SWAT_IO_WORKSPACE_ID is required"));
    assert!(err(&[("PROVIDER_SWAT_IO_CHANNEL_IDS", "")]).contains("PROVIDER_SWAT_IO_CHANNEL_IDS is required"));
    assert!(err(&[("PROVIDER_SWAT_IO_CHANNEL_IDS", " , ")]).contains("PROVIDER_SWAT_IO_CHANNEL_IDS"));
}

#[test]
fn swat_validation() {
    assert!(err(&[("PROVIDER_SWAT_IO_WORKSPACE_ID", "abc")]).contains("PROVIDER_SWAT_IO_WORKSPACE_ID"));
    assert!(err(&[("PROVIDER_SWAT_IO_CHANNEL_IDS", "1,x")]).contains("`x`"));
    assert!(err(&[("PROVIDER_SWAT_IO_DAYS", "0")]).contains("between 1 and 365"));
    assert!(err(&[("PROVIDER_SWAT_IO_DAYS", "366")]).contains("between 1 and 365"));
    assert!(err(&[("PROVIDER_SWAT_IO_DAYS", "x")]).contains("PROVIDER_SWAT_IO_DAYS"));
    assert_eq!(
        cfg(&[("PROVIDER_SWAT_IO_DAYS", "365")]).unwrap().swat.unwrap().days,
        365
    );
    assert!(err(&[("PROVIDER_SWAT_IO_REFRESH_SECS", "9")]).contains("at least 10"));
    assert_eq!(
        cfg(&[("PROVIDER_SWAT_IO_REFRESH_SECS", "10")])
            .unwrap()
            .swat
            .unwrap()
            .refresh_secs,
        10
    );
}

#[test]
fn api_video() {
    assert!(err(&[("API_VIDEO_ENABLED", "true")]).contains("API_VIDEO_TOKEN is required"));
    let c = cfg(&[("API_VIDEO_ENABLED", "true"), ("API_VIDEO_TOKEN", "  tok ")]).unwrap();
    assert_eq!(c.api_video.unwrap().token, "tok");
    assert!(cfg(&[("API_VIDEO_TOKEN", "tok")]).unwrap().api_video.is_none());
}

#[test]
fn at_least_one_provider_is_required() {
    assert_eq!(
        err(&[("PROVIDER_SWAT_IO_ENABLED", "false")]),
        "at least one content provider must be enabled (PROVIDER_SWAT_IO_ENABLED)"
    );
}

#[test]
fn bool_parsing() {
    for v in ["1", "true", "TRUE", "yes", "On", " true "] {
        assert!(
            cfg(&[("API_VIDEO_ENABLED", v)])
                .unwrap_err()
                .contains("API_VIDEO_TOKEN"),
            "{v}"
        );
    }
    for v in ["0", "false", "No", "OFF"] {
        assert!(cfg(&[("API_VIDEO_ENABLED", v)]).unwrap().api_video.is_none(), "{v}");
    }
    assert!(err(&[("API_VIDEO_ENABLED", "maybe")]).contains("API_VIDEO_ENABLED must be true or false"));
    assert!(err(&[("PROVIDER_SWAT_IO_ENABLED", "2")]).contains("PROVIDER_SWAT_IO_ENABLED must be true or false"));
    assert!(err(&[("MEDIA_PROXY_ENABLED", "enabled")]).contains("MEDIA_PROXY_ENABLED"));
}

#[test]
fn log_level_validation() {
    assert_eq!(log_level(None).unwrap(), "info");
    assert_eq!(log_level(Some(" ")).unwrap(), "info");
    assert_eq!(log_level(Some("DEBUG")).unwrap(), "debug");
    assert_eq!(log_level(Some("trace")).unwrap(), "trace");
    assert!(log_level(Some("verbose")).is_err());
    assert_eq!(cfg(&[("LOG_LEVEL", "warn")]).unwrap().log_level, "warn");
    assert!(err(&[("LOG_LEVEL", "verbose")]).contains("LOG_LEVEL"));
}

#[test]
fn port_defaults_and_validates() {
    assert_eq!(port(None), Ok(8080));
    assert_eq!(port(Some("  ")), Ok(8080));
    assert_eq!(port(Some("3000")), Ok(3000));
    assert_eq!(port(Some("65535")), Ok(65535));
    assert!(port(Some("0")).is_err());
    assert!(port(Some("65536")).is_err());
    assert!(port(Some("abc")).is_err());
}

#[test]
fn tokens_are_not_in_debug_output() {
    let c = cfg(&[
        ("API_VIDEO_ENABLED", "true"),
        ("API_VIDEO_TOKEN", "secret-api-video-token"),
    ])
    .unwrap();
    let debug = format!("{c:?} {:#?}", c);
    assert!(!debug.contains("secret-swat-token"));
    assert!(!debug.contains("secret-api-video-token"));
    assert!(debug.contains("redacted"));
}
