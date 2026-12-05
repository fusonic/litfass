//! Keeps the media proxy away from local and private network addresses.
//!
//! Media URLs come from third-party APIs, so the proxy must never be usable to reach the
//! network it runs in (cloud metadata endpoints, cluster services, `localhost`). Two checks
//! cover every way a URL can lead there:
//!
//! * [`is_fetchable`] rejects URLs whose host is local by name or a local or private IP literal. It
//!   runs before every fetch and on every redirect (IP literals never reach a DNS resolver).
//! * [`NonLocalResolver`] drops local and private addresses from DNS answers, so a public host
//!   name that resolves to a private address cannot be reached either.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

/// Maximum number of redirects followed when fetching proxied media.
const MAX_REDIRECTS: usize = 5;

/// Whether the proxy may fetch `url`: http(s) without userinfo, and a host that is neither a
/// `localhost` name nor a local or private IP literal. With `allow_private` (tests only) every
/// http(s) URL without userinfo passes.
pub fn is_fetchable(url: &str, allow_private: bool) -> bool {
    let Ok(url) = url::Url::parse(url) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.host() {
        None => false,
        Some(_) if allow_private => true,
        Some(url::Host::Ipv4(ip)) => !is_private_or_local(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => !is_private_or_local(IpAddr::V6(ip)),
        Some(url::Host::Domain(host)) => {
            let host = host.trim_end_matches('.').to_ascii_lowercase();
            !(host == "localhost" || host.ends_with(".localhost"))
        }
    }
}

/// Whether `ip` is a local or private address: unspecified, "this network" (`0.0.0.0/8`),
/// loopback, private (`10/8`, `172.16/12`, `192.168/16`), shared (`100.64/10`, carrier-grade
/// NAT, also used for cloud metadata), link-local, IPv6 unique local or site-local, and
/// IPv4-mapped IPv6 forms of these. Every other address, public or not, is allowed.
pub fn is_private_or_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_private_or_local_v4(ip),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(v4) => is_private_or_local_v4(v4),
            None => {
                let s = ip.segments()[0];
                ip.is_unspecified()
                    || ip.is_loopback()
                    || (s & 0xfe00) == 0xfc00 // unique local
                    || (s & 0xffc0) == 0xfe80 // link-local
                    || (s & 0xffc0) == 0xfec0 // site-local (deprecated)
            }
        },
    }
}

fn is_private_or_local_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 0 // includes 0.0.0.0, which reaches the local host
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || (a == 100 && (64..128).contains(&b)) // shared address space
}

/// DNS resolver that drops local and private addresses.
pub struct NonLocalResolver;

impl Resolve for NonLocalResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| !is_private_or_local(a.ip()))
                .collect();
            if addrs.is_empty() {
                return Err(format!("{host} resolves only to local or private addresses").into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// Client for proxied media: no total timeout (large videos), no local or private addresses (for the
/// first request and every redirect) unless `allow_private` (tests only).
pub fn client(allow_private: bool) -> Result<reqwest::Client, reqwest::Error> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if is_fetchable(attempt.url().as_str(), allow_private) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }));
    if !allow_private {
        builder = builder.dns_resolver(Arc::new(NonLocalResolver));
    }
    builder.build()
}
