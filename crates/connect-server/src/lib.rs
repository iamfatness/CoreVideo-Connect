//! CoreVideo Connect mixer node.
//!
//! Threads and channels:
//!
//! - A tokio runtime runs the HTTP listener (`/ws`, `/healthz`, `/internal/*`), one task per
//!   WebSocket, one config poller and one tally follower ([`tally::follow`]) per running show, the
//!   JWKS refresher and the node report loop.
//! - One shared non-blocking UDP socket. Its reader (`udp-rx`, its own thread) routes each datagram
//!   to the owning show by ICE ufrag, then by remote address ([`media::rtc::Demux`]), through a
//!   bounded crossbeam channel.
//! - One media thread per show owns that show's str0m `Rtc`s, Opus decoders and encoders, jitter
//!   buffers and [`connect_mixer::Mixer`], and ticks every 10 ms on absolute deadlines. Control
//!   commands reach it through a crossbeam channel ([`media::Cmd`]); what it says to a client goes
//!   back through that client's bounded tokio mpsc ([`media::Outbound`]). Per-listener encodes run on
//!   a shared rayon pool.

pub mod config;
pub mod control;
pub mod media;
pub mod nodeagent;
pub mod session;
pub mod showsource;
pub mod tally;

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result};
use connect_auth::Verifier;
use tokio_util::sync::CancellationToken;

pub use config::ServerConfig;
pub use media::Stats;
pub use showsource::{HttpShowSource, ShowSource, StaticShowSource};
pub use tally::{HttpTallySource, StaticTallySource, TallySource};

use media::rtc::{self, Demux};
use media::{MediaEnv, clock};
use session::Node;

/// A started node.
pub struct Started {
    /// HTTP listener: `ws://{http}/ws`.
    pub http: SocketAddr,
    /// Media socket.
    pub udp: SocketAddr,
    pub stats: Arc<Stats>,
    /// Ends when the node has shut down.
    pub done: tokio::task::JoinHandle<()>,
}

/// Binds and starts everything, returning once the node accepts connections. Cancelling
/// `shutdown` stops it. `tally` feeds members bound to a tally PIN.
pub async fn start(
    cfg: ServerConfig,
    shows: Arc<dyn ShowSource>,
    tally: Arc<dyn TallySource>,
    verifier: Verifier,
    shutdown: CancellationToken,
) -> Result<Started> {
    cfg.check()?;
    clock::hires_process();
    str0m::crypto::from_feature_flags().install_process_default();

    let listener = tokio::net::TcpListener::bind(cfg.http_addr)
        .await
        .with_context(|| format!("bind {}", cfg.http_addr))?;
    let http = listener.local_addr()?;
    let udp_socket = rtc::bind_udp(cfg.udp_addr)?;
    let udp = udp_socket.local_addr()?;
    let local = SocketAddr::new(cfg.public_ip, udp.port());
    let demux = Arc::new(Demux::default());
    let reader = rtc::spawn_reader(&udp_socket, demux.clone(), shutdown.child_token())?;
    let stats = Arc::new(Stats::default());
    let env = MediaEnv {
        socket: Arc::new(udp_socket),
        demux,
        local,
        stats: stats.clone(),
    };
    let node_id = cfg.node_id.clone();
    let node = Arc::new(Node::new(
        cfg,
        shows,
        tally,
        verifier,
        env,
        shutdown.clone(),
    ));

    tokio::spawn(refresh_jwks_loop(node.clone()));
    if let Some(id) = node_id {
        tokio::spawn(nodeagent::report_loop(node.clone(), id));
    }

    let app = control::router(node.clone());
    let done = {
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            let serve = axum::serve(listener, app)
                .with_graceful_shutdown(shutdown.clone().cancelled_owned());
            if let Err(e) = serve.await {
                tracing::error!("http server: {e}");
            }
            shutdown.cancel();
            node.stop_all();
            let _ = tokio::task::spawn_blocking(move || reader.join()).await;
        })
    };
    tracing::info!(%http, %udp, candidate = %local, "connect-server up");
    Ok(Started {
        http,
        udp,
        stats,
        done,
    })
}

/// Runs the node until `shutdown` is cancelled.
pub async fn run(
    cfg: ServerConfig,
    shows: Arc<dyn ShowSource>,
    tally: Arc<dyn TallySource>,
    verifier: Verifier,
    shutdown: CancellationToken,
) -> Result<()> {
    let started = start(cfg, shows, tally, verifier, shutdown).await?;
    started.done.await.context("server task")?;
    Ok(())
}

/// An in-process node started by [`run_for_test`]. Dropping it shuts the node down (HTTP listener,
/// media threads, the UDP reader and its socket), so tests do not leak a node each.
pub struct TestNode {
    /// HTTP listener: `ws://{ws}/ws`.
    pub ws: SocketAddr,
    /// Media socket.
    pub udp: SocketAddr,
    pub stats: Arc<Stats>,
    shutdown: CancellationToken,
}

impl TestNode {
    /// Shuts the node down now (also done on drop).
    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }
}

impl Drop for TestNode {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

/// An in-process node on loopback ephemeral ports (tests), with a tally source that never
/// publishes (bound members see `NoSignal`). It runs until the returned [`TestNode`] is dropped (or
/// the runtime it was started on ends).
pub async fn run_for_test(shows: Arc<dyn ShowSource>, verifier: Verifier) -> TestNode {
    let cfg = ServerConfig {
        http_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        udp_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        public_ip: [127, 0, 0, 1].into(),
        // Never contacted: no node id, and the test verifier already holds its keys.
        worker_url: "http://127.0.0.1:9/".parse().expect("url"),
        node_secret: String::new(),
        jwks_url: "http://127.0.0.1:9/.well-known/jwks.json"
            .parse()
            .expect("url"),
        iss: connect_auth::CONNECT_ISS.into(),
        node_id: None,
    };
    let shutdown = CancellationToken::new();
    let tally = Arc::new(StaticTallySource::default());
    let s = start(cfg, shows, tally, verifier, shutdown.clone())
        .await
        .expect("test server starts");
    TestNode {
        ws: s.http,
        udp: s.udp,
        stats: s.stats,
        shutdown,
    }
}

/// Whether this build trusts the committed test signing key (connect-auth's `insecure-test-key`
/// feature, which only test builds enable). A node binary refuses to start if it does: anyone could
/// sign a join token with that key.
pub fn trusts_test_key() -> bool {
    let jwk = serde_json::json!({ "keys": [{
        "kty": "EC", "crv": "P-256", "kid": "connect-test-1",
        "x": connect_auth::TEST_KEY_X, "y": connect_auth::TEST_KEY_Y,
    }]});
    connect_auth::Jwks::from_json(jwk.to_string().as_bytes()).is_ok_and(|j| j.usable_count() > 0)
}

async fn refresh_jwks_loop(node: Arc<Node>) {
    let mut every = tokio::time::interval(session::JWKS_REFRESH);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    every.tick().await;
    loop {
        tokio::select! {
            _ = node.shutdown.cancelled() => return,
            _ = every.tick() => {
                node.refresh_jwks().await;
            }
        }
    }
}
