//! `connect-server`: a CoreVideo Connect mixer node. Configuration comes from the environment
//! (see [`connect_server::ServerConfig::from_env`]).

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use connect_auth::{Verifier, fetch_jwks};
use connect_server::{HttpShowSource, HttpTallySource, ServerConfig};
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,str0m=warn".into()),
        )
        .init();
    if connect_server::trusts_test_key() {
        anyhow::bail!(
            "this build trusts the committed test signing key (insecure-test-key); refusing to run"
        );
    }
    let cfg = ServerConfig::from_env()?;

    // No keys, no joins: wait for the first usable JWKS rather than start blind.
    let jwks = loop {
        match fetch_jwks(cfg.jwks_url.as_str()).await {
            Ok(j) if j.usable_count() > 0 => break j,
            Ok(_) => tracing::error!(url = %cfg.jwks_url, "JWKS has no usable key; retrying"),
            Err(e) => tracing::error!(url = %cfg.jwks_url, "JWKS fetch failed: {e}; retrying"),
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    };
    let verifier = Verifier::new(jwks, &cfg.iss);
    let shows = Arc::new(HttpShowSource::new(
        cfg.worker_url.clone(),
        cfg.node_secret.clone(),
    )?);
    let tally = Arc::new(HttpTallySource::new(
        cfg.worker_url.clone(),
        cfg.node_secret.clone(),
    )?);

    let shutdown = CancellationToken::new();
    {
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            stop_signal().await;
            tracing::info!("shutting down");
            shutdown.cancel();
        });
    }
    connect_server::run(cfg, shows, tally, verifier, shutdown).await
}

/// Ctrl-C, or SIGTERM on Unix (`docker stop`, systemd; as a container's PID 1 the process has no
/// default SIGTERM action, so without this handler a stop waits for the kill timeout).
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
                return;
            }
            Err(e) => tracing::warn!("SIGTERM handler: {e}"),
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
