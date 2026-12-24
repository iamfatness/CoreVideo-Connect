//! Tally for members bound to a tally PIN (phase 1 Task 6).
//!
//! The CVP tally service publishes, per show, which panelist PINs are on program and preview. Its
//! binding-only internal stream (cvp-platform-core `services/tally`, entrypoint `TallyInternal`)
//! sends `{"v":1,"status":…,"program":[…],"preview":[…],"known":[…],"ageMs":n}` on connect, on
//! every publish (change or 2 s heartbeat) and on the stale alarm; PIN lists are ascending and empty
//! unless `status` is `live`. The Connect Worker relays it to a node at
//! `GET /internal/shows/:id/tally` (WebSocket, node secret), opening the stream under the show's
//! platform slug at connect time.
//!
//! - [`TallySource`]: where a show's feed comes from. [`HttpTallySource`] holds one WebSocket to
//!   the Worker per watched show (reconnect backoff 0.5, 1, 2, 4, 5 s; a 429 waits its
//!   `retry-after`; quiet for 4 s it asks `state`, quiet for 10 s it reconnects) and closes it when
//!   the last receiver is dropped. [`StaticTallySource`] is the tests' stand-in.
//! - [`follow`]: per running show, subscribes only while a member of the show has a `tally_pin`,
//!   resubscribes when the show's slug (its tally show name, `ShowConfig::slug`) changes (or on
//!   every config version bump when an older Worker sends no slug), and hands each feed message to the media thread ([`Cmd::Tally`]).
//! - [`tally_state`]: the node tally rule. The media thread re-evaluates every session on each feed
//!   message and at least every 100 ms, and sends `Tally` only on change; a member without a PIN is
//!   sent `Tally { state: None }` once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use connect_proto::{MAX_TALLY_PIN, ShowConfig, ShowId, TallyState};
use crossbeam_channel::Sender;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode, header};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{Connector, connect_async_tls_with_config};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::media::Cmd;

/// A feed message this old (its `ageMs` included) never shows a colour (spec 7, Review Focus 3).
pub const TALLY_STALE: Duration = Duration::from_secs(6);
/// Reconnect waits after consecutive failures (then 5 s each time).
pub const BACKOFF: [Duration; 5] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(5),
];
/// Quiet this long, the relay is asked for the state again (`state`).
const ASK_AFTER: Duration = Duration::from_secs(4);
/// Quiet this long, the relay counts as dead and is reconnected.
const DEAD_AFTER: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Reconnect waits after a refusal that will not fix itself soon (a 4xx other than 429, a 500 or a
/// 502: wrong secret, show no longer placed here, misconfigured Worker): 30 s, then 60 s each time.
pub const REFUSED_BACKOFF: [Duration; 2] = [Duration::from_secs(30), Duration::from_secs(60)];
/// A `retry-after` is honoured up to this (the tally service says 30 s).
const MAX_RETRY_AFTER: Duration = Duration::from_secs(120);
/// After a source ended (or refused a watch), wait this long before subscribing again.
const RESUBSCRIBE: Duration = Duration::from_secs(1);
/// Largest relay message accepted (512 PINs in each of three lists is about 15 KB).
const MAX_MESSAGE_BYTES: usize = 64 * 1024;
const MAX_PINS: usize = 512;
const STATUSES: [&str; 6] = ["live", "no-core", "no-meeting", "off", "stale", "no-show"];
const KEYS: [&str; 6] = ["ageMs", "known", "preview", "program", "status", "v"];

/// One tally message as the node holds it. `at` is when the tally service last heard from the
/// app: arrival time less the message's `ageMs`.
#[derive(Clone, Debug, PartialEq)]
pub struct TallyFeed {
    pub status: String,
    pub program: Vec<u32>,
    pub preview: Vec<u32>,
    pub known: Vec<u32>,
    pub at: Instant,
}

impl TallyFeed {
    /// Parses one internal stream message received at `received`, checked against the tally
    /// service's schema (`validateInternalMessage` in `services/tally/lib/internal.mjs`): exactly
    /// the six keys, `v` 1, a known status, ascending PINs `0..=99_999_999` (at most 512 a list),
    /// lists empty unless live, `ageMs` a non-negative integer.
    pub fn parse(text: &str, received: Instant) -> Result<TallyFeed> {
        let v: serde_json::Value = serde_json::from_str(text).context("tally message json")?;
        let Some(o) = v.as_object() else {
            bail!("tally message is not an object");
        };
        let mut keys: Vec<&str> = o.keys().map(String::as_str).collect();
        keys.sort_unstable();
        if keys != KEYS {
            bail!("tally message keys {keys:?}");
        }
        if o["v"].as_u64() != Some(1) {
            bail!("tally message v {}", o["v"]);
        }
        let status = o["status"].as_str().unwrap_or_default();
        if !STATUSES.contains(&status) {
            bail!("tally status {}", o["status"]);
        }
        let list = |name: &str| -> Result<Vec<u32>> {
            let Some(a) = o[name].as_array() else {
                bail!("tally {name} is not a list");
            };
            if a.len() > MAX_PINS {
                bail!("tally {name} has {} PINs", a.len());
            }
            let mut out = Vec::with_capacity(a.len());
            for n in a {
                let Some(p) = n.as_u64().filter(|&p| p <= u64::from(MAX_TALLY_PIN)) else {
                    bail!("tally {name} PIN {n}");
                };
                let p = p as u32;
                if out.last().is_some_and(|&l| l >= p) {
                    bail!("tally {name} not ascending");
                }
                out.push(p);
            }
            if status != "live" && !out.is_empty() {
                bail!("tally {name} not empty while {status}");
            }
            Ok(out)
        };
        let (program, preview, known) = (list("program")?, list("preview")?, list("known")?);
        let Some(age_ms) = o["ageMs"].as_u64() else {
            bail!("tally ageMs {}", o["ageMs"]);
        };
        // Any age of 6 s or more reads the same; an age the clock cannot go back to is stale.
        let age = Duration::from_millis(age_ms.min(3_600_000));
        match received.checked_sub(age) {
            Some(at) => Ok(TallyFeed {
                status: status.into(),
                program,
                preview,
                known,
                at,
            }),
            None => Ok(TallyFeed::no_signal("stale", received)),
        }
    }

    /// A feed that shows no colour (`status` is not live).
    fn no_signal(status: &str, at: Instant) -> TallyFeed {
        TallyFeed {
            status: status.into(),
            program: Vec::new(),
            preview: Vec::new(),
            known: Vec::new(),
            at,
        }
    }
}

/// The node tally rule: `NoSignal` unless the feed is under 6 s old, live and knows `pin`; then
/// `Program` if `pin` is on program, else `Preview` if on preview, else `Clear`.
pub fn tally_state(feed: Option<&TallyFeed>, pin: u32, now: Instant) -> TallyState {
    let Some(f) = feed else {
        return TallyState::NoSignal;
    };
    if now.saturating_duration_since(f.at) >= TALLY_STALE
        || f.status != "live"
        || !f.known.contains(&pin)
    {
        TallyState::NoSignal
    } else if f.program.contains(&pin) {
        TallyState::Program
    } else if f.preview.contains(&pin) {
        TallyState::Preview
    } else {
        TallyState::Clear
    }
}

/// Where a show's tally feed comes from. The receiver starts at the latest feed (`None` before
/// any); dropping every receiver of a show ends its subscription. A receiver whose sender is
/// dropped means the source ended: subscribe again.
#[async_trait]
pub trait TallySource: Send + Sync {
    async fn watch(&self, show: &ShowId) -> Result<watch::Receiver<Option<TallyFeed>>>;
}

// ---- the Connect Worker relay ----

/// `GET {worker}/internal/shows/{id}/tally` (WebSocket) with the node secret.
pub struct HttpTallySource {
    worker_url: Url,
    node_secret: String,
    tls: Arc<rustls::ClientConfig>,
}

impl HttpTallySource {
    pub fn new(worker_url: Url, node_secret: String) -> Result<HttpTallySource> {
        crate::config::check_secure_url("worker url", &worker_url)?;
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        // aws-lc-rs: the crypto library str0m already links.
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .context("TLS versions")?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(HttpTallySource {
            worker_url,
            node_secret,
            tls: Arc::new(tls),
        })
    }

    /// The relay URL for `show`, `ws://` or `wss://`.
    pub fn url(&self, show: &ShowId) -> Result<Url> {
        let mut u = crate::showsource::internal_url(&self.worker_url, show, "tally")?;
        let scheme = if u.scheme() == "https" { "wss" } else { "ws" };
        u.set_scheme(scheme)
            .map_err(|_| anyhow::anyhow!("cannot make {u} a WebSocket URL"))?;
        Ok(u)
    }
}

#[async_trait]
impl TallySource for HttpTallySource {
    async fn watch(&self, show: &ShowId) -> Result<watch::Receiver<Option<TallyFeed>>> {
        let url = self.url(show)?;
        let mut auth = HeaderValue::from_str(&format!("Bearer {}", self.node_secret))
            .context("node secret is not a header value")?;
        auth.set_sensitive(true);
        let (tx, rx) = watch::channel(None);
        tokio::spawn(relay_loop(show.clone(), url, auth, self.tls.clone(), tx));
        Ok(rx)
    }
}

/// How one relay connection ended.
struct Ended {
    /// At least one message arrived (the backoff starts over).
    heard: bool,
    /// The Worker said when to come back (429).
    retry_after: Option<Duration>,
    /// The handshake was refused in a way retrying soon will not fix (see [`REFUSED_BACKOFF`]).
    refused: Option<StatusCode>,
}

/// Whether a handshake refusal is one retrying soon will not fix: any 4xx but 429, a 500, a 502.
fn lasting_refusal(status: StatusCode) -> bool {
    (status.is_client_error() && status != StatusCode::TOO_MANY_REQUESTS)
        || status == StatusCode::INTERNAL_SERVER_ERROR
        || status == StatusCode::BAD_GATEWAY
}

/// Keeps one relay connection up for `show` until every receiver is gone.
async fn relay_loop(
    show: ShowId,
    url: Url,
    auth: HeaderValue,
    tls: Arc<rustls::ClientConfig>,
    tx: watch::Sender<Option<TallyFeed>>,
) {
    let mut failures = 0usize;
    // Consecutive lasting refusals: warned once, then logged at debug while they repeat.
    let mut refusals = 0usize;
    loop {
        let ended = tokio::select! {
            _ = tx.closed() => return,
            e = relay_once(&show, &url, &auth, &tls, &tx) => e,
        };
        if ended.heard {
            failures = 0;
        }
        let wait = if let Some(status) = ended.refused {
            let wait = REFUSED_BACKOFF[refusals.min(REFUSED_BACKOFF.len() - 1)];
            if refusals == 0 {
                tracing::warn!(%show, %status, ?wait, "tally relay refused; retrying slowly (repeats logged at debug)");
            } else {
                tracing::debug!(%show, %status, ?wait, refusals, "tally relay still refused");
            }
            refusals += 1;
            wait
        } else {
            refusals = 0;
            match ended.retry_after {
                Some(d) => d,
                None => BACKOFF[failures.min(BACKOFF.len() - 1)],
            }
        };
        failures += 1;
        tokio::select! {
            _ = tx.closed() => return,
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

fn retry_after(res: &tungstenite::http::Response<Option<Vec<u8>>>) -> Duration {
    res.headers()
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|s| Duration::from_secs(s.max(1)).min(MAX_RETRY_AFTER))
        .unwrap_or(Duration::from_secs(30))
}

async fn relay_once(
    show: &ShowId,
    url: &Url,
    auth: &HeaderValue,
    tls: &Arc<rustls::ClientConfig>,
    tx: &watch::Sender<Option<TallyFeed>>,
) -> Ended {
    let mut ended = Ended {
        heard: false,
        retry_after: None,
        refused: None,
    };
    let mut req = match url.as_str().into_client_request() {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(%show, "tally relay request: {e}");
            return ended;
        }
    };
    req.headers_mut()
        .insert(header::AUTHORIZATION, auth.clone());
    let connector = (url.scheme() == "wss").then(|| Connector::Rustls(tls.clone()));
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let conn = tokio::time::timeout(
        CONNECT_TIMEOUT,
        connect_async_tls_with_config(req, Some(config), true, connector),
    )
    .await;
    let mut ws = match conn {
        Ok(Ok((ws, _))) => ws,
        Ok(Err(tungstenite::Error::Http(res))) if res.status() == StatusCode::TOO_MANY_REQUESTS => {
            let wait = retry_after(&res);
            tracing::warn!(%show, ?wait, "tally relay refused (429: too many sockets for the show); waiting");
            ended.retry_after = Some(wait);
            return ended;
        }
        Ok(Err(tungstenite::Error::Http(res))) if lasting_refusal(res.status()) => {
            ended.refused = Some(res.status());
            return ended;
        }
        Ok(Err(tungstenite::Error::Http(res))) => {
            tracing::warn!(%show, status = %res.status(), "tally relay refused");
            return ended;
        }
        Ok(Err(e)) => {
            tracing::warn!(%show, "tally relay connect failed: {e}");
            return ended;
        }
        Err(_) => {
            tracing::warn!(%show, "tally relay connect timed out");
            return ended;
        }
    };
    tracing::info!(%show, "tally relay connected");
    let mut last = Instant::now();
    let mut asked = false;
    loop {
        let quiet = if asked { DEAD_AFTER } else { ASK_AFTER };
        match tokio::time::timeout_at((last + quiet).into(), ws.next()).await {
            Err(_) if !asked => {
                if ws.send(Message::Text("state".into())).await.is_err() {
                    break;
                }
                asked = true;
            }
            Err(_) => {
                tracing::warn!(%show, "tally relay silent for 10 s; reconnecting");
                break;
            }
            Ok(Some(Ok(Message::Text(t)))) => {
                last = Instant::now();
                asked = false;
                match TallyFeed::parse(t.as_str(), last) {
                    Ok(f) => {
                        ended.heard = true;
                        tx.send_replace(Some(f));
                    }
                    Err(e) => {
                        // Loud, and never a colour from a message outside the contract.
                        tracing::error!(%show, "TALLY MESSAGE REFUSED: {e:#}");
                        tx.send_replace(Some(TallyFeed::no_signal("invalid", last)));
                    }
                }
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(Some(Err(_))) | Ok(None) => break,
            // Ping, Pong and Binary deliberately do not count as liveness: only a tally message
            // (text) proves the stream behind the relay is alive. A relay that only answers pings
            // is asked `state` at 4 s and dropped at 10 s like a silent one.
            Ok(Some(Ok(_))) => {}
        }
    }
    let _ = ws.close(None).await;
    tracing::info!(%show, "tally relay closed");
    ended
}

// ---- tests ----

/// A source the test drives: [`StaticTallySource::publish`] sets a show's feed (as a relay
/// message would), [`StaticTallySource::silence`] ends its stream (a relay gone quiet for good:
/// nothing more arrives until the node subscribes again).
#[derive(Default)]
pub struct StaticTallySource {
    shows: Mutex<HashMap<ShowId, watch::Sender<Option<TallyFeed>>>>,
}

impl StaticTallySource {
    pub fn publish(&self, show: &ShowId, feed: TallyFeed) {
        self.shows
            .lock()
            .unwrap()
            .entry(show.clone())
            .or_insert_with(|| watch::channel(None).0)
            .send_replace(Some(feed));
    }

    pub fn silence(&self, show: &ShowId) {
        self.shows.lock().unwrap().remove(show);
    }

    /// Receivers subscribed to `show` now.
    pub fn subscribers(&self, show: &ShowId) -> usize {
        self.shows
            .lock()
            .unwrap()
            .get(show)
            .map_or(0, |t| t.receiver_count())
    }
}

#[async_trait]
impl TallySource for StaticTallySource {
    async fn watch(&self, show: &ShowId) -> Result<watch::Receiver<Option<TallyFeed>>> {
        Ok(self
            .shows
            .lock()
            .unwrap()
            .entry(show.clone())
            .or_insert_with(|| watch::channel(None).0)
            .subscribe())
    }
}

// ---- per show ----

/// What [`follow`] needs from a show's config: whether any member has a PIN, and which stream
/// the relay opens (the slug; the version when the Worker sends no slug).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TallyNeed {
    pub bound: bool,
    pub stream: TallyStream,
}

/// Identifies the tally stream a relay connection carries: a new value means reconnect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TallyStream {
    Slug(String),
    /// An older Worker sends no slug: every config version may have moved it.
    Version(u64),
}

impl TallyNeed {
    pub fn of(cfg: &ShowConfig) -> TallyNeed {
        TallyNeed {
            bound: cfg.members.iter().any(|m| m.tally_pin.is_some()),
            stream: match &cfg.slug {
                Some(s) => TallyStream::Slug(s.clone()),
                None => TallyStream::Version(cfg.version),
            },
        }
    }
}

/// Feeds one running show's media thread from `source`: subscribed only while a member has a
/// PIN, again when the show's tally stream (its slug) changes, and again (after a pause) when the source ends.
/// Removing the last PIN drops the subscription and clears the media thread's feed.
pub async fn follow(
    source: Arc<dyn TallySource>,
    show: ShowId,
    mut need: watch::Receiver<TallyNeed>,
    cmd: Sender<Cmd>,
    stop: CancellationToken,
) {
    loop {
        let stream = loop {
            let n = need.borrow_and_update().clone();
            if n.bound {
                break n.stream;
            }
            tokio::select! {
                _ = stop.cancelled() => return,
                r = need.changed() => if r.is_err() { return },
            }
        };
        let mut feed = match source.watch(&show).await {
            Ok(rx) => rx,
            Err(e) => {
                tracing::error!(%show, "tally watch failed: {e:#}");
                tokio::select! {
                    _ = stop.cancelled() => return,
                    _ = tokio::time::sleep(RESUBSCRIBE) => continue,
                }
            }
        };
        tracing::info!(%show, ?stream, "tally subscribed");
        let first = feed.borrow_and_update().clone();
        if first.is_some() && cmd.send(Cmd::Tally(first)).is_err() {
            return;
        }
        loop {
            tokio::select! {
                _ = stop.cancelled() => return,
                r = feed.changed() => {
                    if r.is_err() {
                        tracing::warn!(%show, "tally source ended; subscribing again");
                        tokio::select! {
                            _ = stop.cancelled() => return,
                            _ = tokio::time::sleep(RESUBSCRIBE) => break,
                        }
                    }
                    let f = feed.borrow_and_update().clone();
                    if f.is_some() && cmd.send(Cmd::Tally(f)).is_err() {
                        return;
                    }
                }
                r = need.changed() => {
                    if r.is_err() {
                        return;
                    }
                    let n = need.borrow().clone();
                    if !n.bound {
                        tracing::info!(%show, "no member bound to tally; unsubscribed");
                        if cmd.send(Cmd::Tally(None)).is_err() {
                            return;
                        }
                        break;
                    }
                    if n.stream != stream {
                        tracing::info!(%show, "tally stream moved (slug changed); resubscribing");
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let s = HttpTallySource::new("https://connect.corevideo.io".parse().unwrap(), "x".into())
            .unwrap();
        assert_eq!(
            s.url(&"s_abc".into()).unwrap().as_str(),
            "wss://connect.corevideo.io/internal/shows/s_abc/tally"
        );
        let s =
            HttpTallySource::new("http://127.0.0.1:8787/".parse().unwrap(), "x".into()).unwrap();
        assert_eq!(
            s.url(&"s_abc".into()).unwrap().as_str(),
            "ws://127.0.0.1:8787/internal/shows/s_abc/tally"
        );
        assert!(s.url(&"../x".into()).is_err());
        assert!(HttpTallySource::new("http://w.example".parse().unwrap(), "x".into()).is_err());
    }

    #[test]
    fn lasting_refusals() {
        for code in [400, 401, 403, 404, 409, 426, 500, 502] {
            assert!(
                lasting_refusal(StatusCode::from_u16(code).unwrap()),
                "{code}"
            );
        }
        for code in [429, 503, 504] {
            assert!(
                !lasting_refusal(StatusCode::from_u16(code).unwrap()),
                "{code}"
            );
        }
    }

    #[test]
    fn backoff_schedule() {
        let secs: Vec<f64> = BACKOFF.iter().map(Duration::as_secs_f64).collect();
        assert_eq!(secs, vec![0.5, 1.0, 2.0, 4.0, 5.0]);
    }
}
