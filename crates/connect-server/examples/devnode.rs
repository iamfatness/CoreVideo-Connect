//! Local development and browser e2e node (`cargo run -p connect-server --example devnode`).
//!
//! The same node as the `connect-server` binary, except that it trusts the committed test signing
//! key: examples build with this crate's `[dev-dependencies]`, which turn on connect-auth's
//! `insecure-test-key`. A local `wrangler dev` (`ALLOW_TEST_KEY=1`) signs join tokens with that key,
//! so only this node can verify them. It is never a node build: the release binary refuses to start
//! when the test key is trusted, and this example refuses anything but a loopback Worker and no
//! capacity-manager identity.
//!
//! Environment: as `ServerConfig::from_env` (`CONNECT_HTTP_ADDR`, `CONNECT_UDP_ADDR`,
//! `CONNECT_PUBLIC_IP`, `CONNECT_WORKER_URL`, `CONNECT_JWKS_URL`, `CONNECT_NODE_SECRET`).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use connect_auth::{Verifier, fetch_jwks};
use connect_server::{HttpShowSource, HttpTallySource, ServerConfig};
use tokio_util::sync::CancellationToken;

fn loopback(u: &url::Url) -> bool {
    match u.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => false,
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,str0m=warn".into()),
        )
        .init();
    let cfg = ServerConfig::from_env()?;
    if cfg.node_id.is_some() {
        bail!("devnode is for local development only: unset CONNECT_NODE_ID");
    }
    if !loopback(&cfg.worker_url) || !loopback(&cfg.jwks_url) {
        bail!(
            "devnode trusts the committed test key: CONNECT_WORKER_URL and CONNECT_JWKS_URL must be loopback"
        );
    }
    tracing::warn!("devnode: trusts the committed test signing key (local development only)");

    let jwks = loop {
        match fetch_jwks(cfg.jwks_url.as_str()).await {
            Ok(j) if j.usable_count() > 0 => break j,
            Ok(_) => tracing::error!(url = %cfg.jwks_url, "JWKS has no usable key; retrying"),
            Err(e) => tracing::error!(url = %cfg.jwks_url, "JWKS fetch failed: {e}; retrying"),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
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
            let _ = tokio::signal::ctrl_c().await;
            shutdown.cancel();
        });
    }
    connect_server::run(cfg, shows, tally, verifier, shutdown).await
}
