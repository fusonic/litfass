use std::{
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};

use litfass::{App, config::Config, feed, media::janitor, providers, router};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

type BoxError = Box<dyn std::error::Error>;

fn port() -> Result<u16, BoxError> {
    Ok(litfass::config::port(std::env::var("PORT").ok().as_deref())?)
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), BoxError> {
    match std::env::args().nth(1).as_deref() {
        Some("healthcheck") => return healthcheck().await,
        Some("--version") => {
            println!("litfass {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {}
    }

    // Logging comes first so configuration errors are reported properly.
    let level = litfass::config::log_level(std::env::var("LOG_LEVEL").ok().as_deref())?;
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(format!("litfass={level},warn")))
        .init();

    let cfg = Config::from_env().map_err(|e| format!("configuration error: {e}"))?;
    let port = port().map_err(|e| format!("configuration error: {e}"))?;

    if let Some(proxy) = &cfg.media_proxy {
        ensure_writable_dir(&proxy.dir)
            .map_err(|e| format!("MEDIA_PROXY_DIR {} is not usable: {e}", proxy.dir.display()))?;
    }

    tracing::info!(
        swat = cfg.swat.is_some(),
        api_video = cfg.api_video.is_some(),
        media_proxy = cfg.media_proxy.is_some(),
        "starting litfass {}",
        env!("CARGO_PKG_VERSION")
    );

    let state = App::new(cfg)?;
    let mut tasks = Vec::new();
    if let (Some(store), Some(proxy)) = (&state.media, &state.cfg.media_proxy) {
        store.remove_temp_files().await;
        // The snapshot has to be loaded first: the janitor keeps everything it references.
        feed::load_snapshot(&state).await;
        tasks.push(janitor::spawn(
            state.clone(),
            Duration::from_secs(proxy.max_age_days.saturating_mul(86_400)),
        ));
    }
    if state.cfg.api_video.is_some() {
        let covered = state
            .cfg
            .media_proxy
            .as_ref()
            .is_some_and(|p| p.allowed_hosts.matches("https://vod.api.video/x"));
        if !covered {
            tracing::warn!(
                "API_VIDEO is enabled but vod.api.video is not in MEDIA_PROXY_ALLOWED_HOSTS; transcoded videos will not be cached"
            );
        }
    }
    let providers = providers::build(&state.cfg, &state.http);
    tracing::debug!("{} content provider(s) active", providers.len());
    tasks.extend(feed::spawn(state.clone(), providers));

    let (listener, bind) = bind_listener(port).await?;
    tracing::info!("listening on {bind}");
    let result = axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await;
    for task in tasks {
        task.abort();
    }
    result?;
    Ok(())
}

/// Creates the directory and checks that files can be written to it.
fn ensure_writable_dir(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let probe = dir.join(format!(".write-test-{}", std::process::id()));
    std::fs::write(&probe, b"")?;
    std::fs::remove_file(&probe)
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}

/// Listens on all interfaces. `[::]` also accepts IPv4 on a default Linux
/// setup and is the only option in IPv6-only clusters; where IPv6 is disabled
/// it falls back to `0.0.0.0`.
async fn bind_listener(port: u16) -> Result<(TcpListener, SocketAddr), BoxError> {
    let v6 = SocketAddr::from((Ipv6Addr::UNSPECIFIED, port));
    if let Ok(listener) = TcpListener::bind(v6).await {
        return Ok((listener, v6));
    }
    let v4 = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    let listener = TcpListener::bind(v4)
        .await
        .map_err(|e| format!("could not bind {v4}: {e}"))?;
    Ok((listener, v4))
}

/// `litfass healthcheck`: used by the container HEALTHCHECK (the image has no curl).
async fn healthcheck() -> Result<(), BoxError> {
    let port = port()?;
    let mut stream = tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(("127.0.0.1", port)))
        .await
        .map_err(|_| "timeout")??;
    stream
        .write_all(b"GET /_health HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .await?;
    let mut buf = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut buf))
        .await
        .map_err(|_| "timeout")??;
    if buf.starts_with(b"HTTP/1.1 200") || buf.starts_with(b"HTTP/1.0 200") {
        Ok(())
    } else {
        Err("unhealthy".into())
    }
}
