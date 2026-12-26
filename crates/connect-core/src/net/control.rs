//! The WSS control channel: tokio-tungstenite over rustls (aws-lc-rs, the platform's trust store
//! through `rustls-platform-verifier`, plan decision 8). `Hello` / `Welcome`, then a reader that
//! reads the whole time (the node drops a client that stops reading) and a writer that sends the
//! session's messages and a `Ping` every 2 s; pongs feed the [`NodeClock`]. Plain `ws://` only to
//! a loopback node.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

use connect_proto::{ClientMsg, PROTOCOL_VERSION, ServerMsg};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use rustls::ClientConfig;
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};
use url::{Host, Url};

use super::clock::{NodeClock, host_ms};
use super::threads::CloseGate;
use crate::session::{CloseReason, JoinError, SessionEvent, Welcome};

pub(crate) type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Pings every this often.
pub(crate) const PING_EVERY: Duration = Duration::from_secs(2);
/// Connect and `Hello` each get this long.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// One rustls provider (aws-lc-rs) for the process, and str0m's crypto from the same build.
pub(crate) fn install_crypto() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        str0m::crypto::from_feature_flags().install_process_default();
    });
}

/// Extra trusted roots (test builds only: the e2e coturn's certificate).
#[cfg(feature = "test-roots")]
static TEST_ROOTS: std::sync::Mutex<Vec<rustls::pki_types::CertificateDer<'static>>> =
    std::sync::Mutex::new(Vec::new());

/// Trusts `der` for every TLS connection made after this call (WSS and TURN over TLS). Test
/// builds only (`test-roots`), never a product build.
#[cfg(feature = "test-roots")]
pub fn add_test_root(der: Vec<u8>) {
    TEST_ROOTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(rustls::pki_types::CertificateDer::from(der));
}

fn verifier(
    provider: Arc<rustls::crypto::CryptoProvider>,
) -> Result<rustls_platform_verifier::Verifier, rustls::Error> {
    #[cfg(feature = "test-roots")]
    {
        let roots = TEST_ROOTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if !roots.is_empty() {
            return rustls_platform_verifier::Verifier::new_with_extra_roots(roots, provider);
        }
    }
    rustls_platform_verifier::Verifier::new(provider)
}

/// The process's TLS client config: aws-lc-rs, the platform's trust store. Shared by the
/// control channel and TURN over TLS. (Test builds with extra roots build it per call.)
pub(crate) fn tls() -> Result<Arc<ClientConfig>, String> {
    #[cfg(feature = "test-roots")]
    if !TEST_ROOTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_empty()
    {
        return build_tls();
    }
    static TLS: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();
    TLS.get_or_init(build_tls).clone()
}

fn build_tls() -> Result<Arc<ClientConfig>, String> {
    {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let verifier = verifier(provider.clone()).map_err(|e| format!("platform verifier: {e}"))?;
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS versions: {e}"))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        Ok(Arc::new(config))
    }
}

/// A loopback host (`localhost`, 127.0.0.0/8, ::1).
pub(crate) fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// `wss://` anywhere; `ws://` only to a loopback node.
pub(crate) fn check_url(url: &Url) -> Result<(), JoinError> {
    match url.scheme() {
        "wss" => Ok(()),
        "ws" if is_loopback(url) => Ok(()),
        "ws" => Err(JoinError::Network(
            "plain ws:// is refused off loopback".into(),
        )),
        s => Err(JoinError::Network(format!("not a WebSocket URL ({s})"))),
    }
}

pub(crate) async fn connect(url: &Url) -> Result<Ws, JoinError> {
    check_url(url)?;
    let connector = if url.scheme() == "wss" {
        Some(Connector::Rustls(tls().map_err(JoinError::Network)?))
    } else {
        Some(Connector::Plain)
    };
    let fut = tokio_tungstenite::connect_async_tls_with_config(url.as_str(), None, true, connector);
    match tokio::time::timeout(HANDSHAKE, fut).await {
        Ok(Ok((ws, _))) => Ok(ws),
        Ok(Err(e)) => Err(JoinError::Network(format!("WebSocket connect: {e}"))),
        Err(_) => Err(JoinError::Network("WebSocket connect timed out".into())),
    }
}

/// Sends `Hello` and waits for `Welcome` (its SDP answer second); an `Error` is a refusal.
pub(crate) async fn hello(
    ws: &mut Ws,
    token: &str,
    offer: &str,
) -> Result<(Welcome, String), JoinError> {
    let hello = ClientMsg::Hello {
        v: PROTOCOL_VERSION,
        token: token.into(),
        sdp_offer: offer.into(),
    };
    let json = serde_json::to_string(&hello).map_err(|e| JoinError::Network(e.to_string()))?;
    ws.send(Message::Text(json.into()))
        .await
        .map_err(|e| JoinError::Network(format!("send Hello: {e}")))?;
    let deadline = tokio::time::Instant::now() + HANDSHAKE;
    loop {
        let m = tokio::time::timeout_at(deadline, ws.next())
            .await
            .map_err(|_| JoinError::Network("no answer to Hello within 10 s".into()))?;
        match m {
            Some(Ok(Message::Text(t))) => match serde_json::from_str::<ServerMsg>(&t) {
                Ok(ServerMsg::Welcome {
                    session,
                    member,
                    sdp_answer,
                    show,
                }) => {
                    return Ok((
                        Welcome {
                            session,
                            member,
                            show,
                        },
                        sdp_answer,
                    ));
                }
                Ok(ServerMsg::Error { code, .. }) => return Err(JoinError::Refused(code)),
                _ => continue,
            },
            Some(Ok(Message::Close(_))) | None => {
                return Err(JoinError::Network("closed before Welcome".into()));
            }
            Some(Ok(_)) => continue,
            Some(Err(e)) => return Err(JoinError::Network(format!("WebSocket: {e}"))),
        }
    }
}

/// Reads every message: pongs to the clock, the rest to `events`. A close or error is
/// `Closed(WsClosed)`, once, and only after the join returned `Ok` (`closed` is shared with the
/// media side).
pub(crate) async fn reader(
    mut rx: SplitStream<Ws>,
    events: Sender<SessionEvent>,
    clock: Arc<Mutex<NodeClock>>,
    closed: Arc<CloseGate>,
) {
    while let Some(m) = rx.next().await {
        match m {
            Ok(Message::Text(t)) => match serde_json::from_str::<ServerMsg>(&t) {
                Ok(ServerMsg::Pong { t, server_t }) => {
                    let now = host_ms(Instant::now());
                    clock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .on_pong(t, server_t, now);
                }
                Ok(m) => {
                    let _ = events.send(SessionEvent::Msg(m));
                }
                Err(_) => {}
            },
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
    }
    if closed.report() {
        let _ = events.send(SessionEvent::Closed(CloseReason::WsClosed));
    }
}

/// Sends the session's messages and a ping every 2 s (the first at once). Ends, closing the
/// socket, when the session drops its sender.
pub(crate) async fn writer(
    mut tx: SplitSink<Ws, Message>,
    mut out: UnboundedReceiver<ClientMsg>,
    done: Sender<()>,
) {
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let m = tokio::select! {
            m = out.recv() => match m {
                Some(m) => m,
                None => break,
            },
            _ = ping.tick() => ClientMsg::Ping { t: host_ms(Instant::now()) },
        };
        let Ok(json) = serde_json::to_string(&m) else {
            continue;
        };
        if tx.send(Message::Text(json.into())).await.is_err() {
            break;
        }
    }
    let _ = tx.send(Message::Close(None)).await;
    let _ = tx.close().await;
    let _ = done.send(());
}
