//! A local mixer node for `connect-load` smoke runs. It trusts the committed test signing key
//! (connect-auth's `insecure-test-key`, a dev-dependency: examples build with dev-dependencies,
//! the node binary never does) and serves `connect_testclient::load::load_show` shows from memory.
//!
//! ```text
//! CONNECT_LOAD_NODE_SECRET=<16+ chars> cargo run --release -p connect-server --example load-node
//! CONNECT_LOAD_NODE_SECRET=<same> cargo run --release -p connect-testclient --bin connect-load -- \
//!     run --node http://127.0.0.1:18080 --test-key --step 20 --max 60 --window-s 20
//! ```
//!
//! `CONNECT_HTTP_ADDR` (default 127.0.0.1:18080) and `CONNECT_LOAD_SHOWS` (default 4) change the
//! address and the number of 100-member shows. Ctrl-C stops it.

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use connect_auth::{CONNECT_ISS, Jwks, Verifier};
use connect_server::{ServerConfig, StaticShowSource};
use connect_testclient::load::load_show;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,str0m=warn".into()),
        )
        .init();
    let secret =
        std::env::var("CONNECT_LOAD_NODE_SECRET").context("set CONNECT_LOAD_NODE_SECRET")?;
    if secret.len() < 16 {
        bail!("CONNECT_LOAD_NODE_SECRET must be at least 16 characters");
    }
    let http_addr: SocketAddr = std::env::var("CONNECT_HTTP_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:18080".into())
        .parse()
        .context("CONNECT_HTTP_ADDR")?;
    let shows: usize = std::env::var("CONNECT_LOAD_SHOWS")
        .unwrap_or_else(|_| "4".into())
        .parse()
        .context("CONNECT_LOAD_SHOWS")?;

    let jwk = serde_json::json!({ "keys": [{
        "kty": "EC", "crv": "P-256", "kid": "connect-test-1", "alg": "ES256", "use": "sig",
        "x": connect_auth::TEST_KEY_X, "y": connect_auth::TEST_KEY_Y,
    }]});
    let jwks = Jwks::from_json(jwk.to_string().as_bytes()).context("test JWKS")?;
    if jwks.usable_count() == 0 {
        bail!("the test key is not trusted in this build");
    }
    let cfg = ServerConfig {
        http_addr,
        udp_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        public_ip: [127, 0, 0, 1].into(),
        // Never contacted: no node id (no reports) and the verifier already holds its key.
        worker_url: "http://127.0.0.1:9/".parse()?,
        node_secret: secret,
        jwks_url: "http://127.0.0.1:9/.well-known/jwks.json".parse()?,
        iss: CONNECT_ISS.into(),
        node_id: None,
    };
    let source = Arc::new(StaticShowSource::new((0..shows).map(load_show).collect()));
    let shutdown = CancellationToken::new();
    let started = connect_server::start(
        cfg,
        source,
        Arc::new(connect_server::StaticTallySource::default()),
        Verifier::new(jwks, CONNECT_ISS),
        shutdown.clone(),
    )
    .await?;
    println!(
        "load node: --node http://{} ({shows} shows of 100), stats http://{}/internal/stats",
        started.http, started.http
    );
    tokio::signal::ctrl_c().await?;
    shutdown.cancel();
    started.done.await?;
    Ok(())
}
