//! The Connect Worker client (plan Task 6): placements for guest and signed-in joins, and the
//! native app's account calls (Task 5 endpoints). Behaviour matches the web client
//! (`web/src/net/join.ts`, `web/src/net/me.ts`) answer for answer:
//!
//! - `POST /api/guest {code, name}` or `{code, rejoin}` (the code only ever in the JSON body):
//!   200 `{node, token, ice[, rejoin]}`; 202 `{retry_after_s}` waits and asks again, until waiting
//!   would pass 180 s from the first request (`NotStarted`); 503 at capacity, never retried; 429
//!   waits `Retry-After` (60 s when unusable) within the same 180 s; 404 is an invalid link, except
//!   that a refused `rejoin` falls back once to `{code, name}` on a fresh join; 409 used up; 400
//!   name refused (`error: "name"`) or invalid link.
//! - `POST /api/join {show}` with `Authorization: ConnectApp <session>` (no cookie ever): 202 / 429
//!   as above; 401 signed out; 403 not on the show; 409 not open; 503 at capacity when the body says
//!   `at_capacity`, otherwise (`platform_unavailable`) a server error.
//! - `POST /api/app/token`, `GET /api/me`, `POST /api/app/signout` for the app's account.
//!
//! Plain `http://` only to a loopback origin (the e2e tests, the LAN lab is `https`); a placement's
//! node goes through `connect_proto::node_socket_url` (web `socketUrl`'s rule: `https://` ->
//! `wss://`, `http://` -> `ws://` on loopback only, `/ws` appended). No cookies, proxies or redirects; TLS is the
//! core's own rustls config (aws-lc-rs, the platform's trust store, plan decision 8).

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

use crate::client::StopReason;
use crate::net::control;
use crate::session::IceServer;

/// A node that is still starting is asked again for at most this long (web `GIVE_UP_MS`).
pub const GIVE_UP: Duration = Duration::from_secs(180);
/// A 429 without a usable `Retry-After` waits this long (web `DEFAULT_RETRY_AFTER_S`).
const DEFAULT_RETRY_AFTER_S: f64 = 60.0;
/// A 202 without a usable `retry_after_s` waits this long.
const DEFAULT_STARTING_S: f64 = 15.0;
/// One HTTP request (connect + answer) gets this long.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// A node to join and how: the join token and the TURN servers (`ice`).
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub node: Url,
    pub token: String,
    pub ice: Vec<IceServer>,
}

/// A guest placement and, on a join that minted one, the new rejoin credential for the code.
#[derive(Clone, Debug, PartialEq)]
pub struct GuestPlacement {
    pub placement: Placement,
    pub rejoin: Option<String>,
}

/// Why a placement failed. `Network` is the only transient one (the request never got an answer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceError {
    /// The node was still starting when waiting would pass [`GIVE_UP`].
    NotStarted,
    AtCapacity,
    LinkInvalid,
    LinkUsedUp,
    NameRefused,
    SignedOut,
    NotOnShow,
    /// Signed-in: outside the show's join window.
    NotOpen,
    ServerError,
    /// `http://` (or anything but `https://`) off loopback.
    InsecureOrigin,
    Network(String),
}

impl std::fmt::Display for PlaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlaceError::Network(e) => write!(f, "network: {e}"),
            e => write!(f, "{e:?}"),
        }
    }
}

impl std::error::Error for PlaceError {}

impl From<&PlaceError> for StopReason {
    fn from(e: &PlaceError) -> StopReason {
        match e {
            PlaceError::NotStarted | PlaceError::NotOpen => StopReason::NotOpen,
            PlaceError::AtCapacity => StopReason::AtCapacity,
            PlaceError::LinkInvalid | PlaceError::LinkUsedUp | PlaceError::InsecureOrigin => {
                StopReason::LinkInvalid
            }
            PlaceError::NameRefused => StopReason::NameRefused,
            PlaceError::SignedOut => StopReason::SignedOut,
            PlaceError::NotOnShow => StopReason::NotOnShow,
            PlaceError::ServerError => StopReason::ServerError,
            PlaceError::Network(_) => StopReason::GaveUp,
        }
    }
}

/// What a placement in progress is waiting for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlaceStatus {
    /// The show's node is starting; asking again in `retry_after_s`.
    Starting { retry_after_s: u32 },
    /// Rate limited; asking again in `wait_s`.
    RateLimited { wait_s: u32 },
}

/// The clock a placement waits on. Real time in the app; tests drive a virtual one.
#[doc(hidden)]
pub trait Pace: Send + Sync {
    /// Time since an arbitrary fixed point.
    fn now(&self) -> Duration;
    fn sleep(&self, d: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// Real time (tokio's clock).
#[doc(hidden)]
pub struct RealPace(Instant);

impl RealPace {
    pub fn new() -> RealPace {
        RealPace(Instant::now())
    }
}

impl Default for RealPace {
    fn default() -> Self {
        Self::new()
    }
}

impl Pace for RealPace {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
    fn sleep(&self, d: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(tokio::time::sleep(d))
    }
}

/// `https://` anywhere, `http://` only on loopback.
pub fn check_origin(origin: &Url) -> Result<(), PlaceError> {
    match origin.scheme() {
        "https" => Ok(()),
        "http" if control::is_loopback(origin) => Ok(()),
        _ => Err(PlaceError::InsecureOrigin),
    }
}

/// The node's WebSocket URL from the Worker's `node` (`connect_proto::node_socket_url`, the rule
/// web `socketUrl` follows): `https://` to `wss://`, `http://` to `ws://` on loopback only, `wss://`
/// and loopback `ws://` kept, `/ws` appended. `control::check_url` gates it again on connect.
fn node_url(s: &str) -> Option<Url> {
    connect_proto::node_socket_url(s)
}

/// The answer's `ice`, kept as far as it is well formed (web `parseIce`): entries with
/// `turn:`/`turns:`/`stun:` URLs and string credentials; anything else is dropped.
pub fn parse_ice(v: Option<&Value>) -> Vec<IceServer> {
    let Some(Value::Array(list)) = v else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in list {
        let Value::Object(o) = e else { continue };
        let urls: Vec<&Value> = match o.get("urls") {
            Some(Value::String(_)) => vec![&o["urls"]],
            Some(Value::Array(a)) => a.iter().collect(),
            _ => continue,
        };
        let good: Vec<String> = urls
            .into_iter()
            .filter_map(Value::as_str)
            .filter(|u| {
                let rest = u
                    .strip_prefix("turns:")
                    .or_else(|| u.strip_prefix("turn:"))
                    .or_else(|| u.strip_prefix("stun:"));
                rest.is_some_and(|r| !r.is_empty() && !r.chars().any(char::is_whitespace))
            })
            .map(str::to_owned)
            .collect();
        if good.is_empty() {
            continue;
        }
        let text = |k: &str| match o.get(k) {
            None => Some(String::new()),
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => None,
        };
        let (Some(username), Some(credential)) = (text("username"), text("credential")) else {
            continue;
        };
        out.push(IceServer {
            urls: good,
            username,
            credential,
        });
    }
    out
}

fn positive(v: Option<f64>, fallback: f64) -> f64 {
    match v {
        Some(x) if x.is_finite() && x > 0.0 => x,
        _ => fallback,
    }
}

/// The HTTP client: the core's TLS config, HTTP/1.1, no cookies, proxies or redirects.
fn http() -> Result<reqwest::Client, PlaceError> {
    control::install_crypto();
    let tls = control::tls().map_err(|e| PlaceError::Network(format!("TLS: {e}")))?;
    reqwest::Client::builder()
        .use_preconfigured_tls((*tls).clone())
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|e| PlaceError::Network(format!("client: {e}")))
}

/// One Connect Worker: placements and the app's account calls.
pub struct Worker {
    http: reqwest::Client,
    origin: Url,
    pace: Arc<dyn Pace>,
}

/// An answer: status, the `Retry-After` header (seconds) and the JSON body (`Null` when none).
struct Answer {
    status: StatusCode,
    retry_after: Option<f64>,
    body: Value,
}

impl Worker {
    /// A client for the Worker at `origin` (refused unless `https`, or `http` on loopback).
    pub fn new(origin: &Url) -> Result<Worker, PlaceError> {
        Self::with_pace(origin, Arc::new(RealPace::new()))
    }

    #[doc(hidden)]
    pub fn with_pace(origin: &Url, pace: Arc<dyn Pace>) -> Result<Worker, PlaceError> {
        check_origin(origin)?;
        Ok(Worker {
            http: http()?,
            origin: origin.clone(),
            pace,
        })
    }

    fn url(&self, path: &str) -> Result<Url, PlaceError> {
        self.origin
            .join(path)
            .map_err(|_| PlaceError::InsecureOrigin)
    }

    async fn post(
        &self,
        path: &str,
        auth: Option<&str>,
        body: &Value,
    ) -> Result<Answer, PlaceError> {
        let mut req = self.http.post(self.url(path)?).json(body);
        if let Some(a) = auth {
            req = req.header(reqwest::header::AUTHORIZATION, format!("ConnectApp {a}"));
        }
        self.send(req).await
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Answer, PlaceError> {
        let res = req
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| PlaceError::Network(e.without_url().to_string()))?;
        let status = res.status();
        let retry_after = res
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<f64>().ok());
        // A body that is not JSON (or none) reads as null, as the web's `res.json().catch()`.
        let body = match res.bytes().await {
            Ok(b) => serde_json::from_slice(&b).unwrap_or(Value::Null),
            Err(_) => Value::Null,
        };
        Ok(Answer {
            status,
            retry_after,
            body,
        })
    }

    /// The 200's node, token and ice; anything malformed is a server error.
    fn placement(body: &Value) -> Result<Placement, PlaceError> {
        let node = body.get("node").and_then(Value::as_str);
        let token = body.get("token").and_then(Value::as_str);
        let (Some(node), Some(token)) = (node, token) else {
            return Err(PlaceError::ServerError);
        };
        Ok(Placement {
            node: node_url(node).ok_or(PlaceError::ServerError)?,
            token: token.to_owned(),
            ice: parse_ice(body.get("ice")),
        })
    }

    /// How long to wait before asking again after a 202 or 429, or the error when that wait
    /// would pass [`GIVE_UP`] from `start`.
    fn wait(
        &self,
        a: &Answer,
        start: Duration,
        give_up: PlaceError,
        on_status: &mut (dyn FnMut(PlaceStatus) + Send),
    ) -> Result<Duration, PlaceError> {
        let starting = a.status == StatusCode::ACCEPTED;
        let s = if starting {
            positive(
                a.body.get("retry_after_s").and_then(Value::as_f64),
                DEFAULT_STARTING_S,
            )
        } else {
            positive(a.retry_after, DEFAULT_RETRY_AFTER_S)
        };
        let wait = Duration::from_secs_f64(s.min(3600.0));
        if self.pace.now() + wait - start > GIVE_UP {
            return Err(give_up);
        }
        let secs = s.ceil() as u32;
        on_status(if starting {
            PlaceStatus::Starting {
                retry_after_s: secs,
            }
        } else {
            PlaceStatus::RateLimited { wait_s: secs }
        });
        Ok(wait)
    }

    /// A guest placement (`POST /api/guest`). With `rejoin` it rejoins (no use spent); if the
    /// Worker refuses the rejoin, a `fresh` join (the person pressed Join) falls back once to the
    /// name, a re-placement (reconnect) fails as `LinkInvalid` (web `placeGuest`).
    pub async fn place_guest(
        &self,
        code: &str,
        name: &str,
        rejoin: Option<&str>,
        fresh: bool,
        on_status: &mut (dyn FnMut(PlaceStatus) + Send),
    ) -> Result<GuestPlacement, PlaceError> {
        let start = self.pace.now();
        let mut rejoin = rejoin.filter(|r| !r.is_empty()).map(str::to_owned);
        loop {
            let body = match &rejoin {
                Some(r) => json!({ "code": code, "rejoin": r }),
                None => json!({ "code": code, "name": name }),
            };
            let a = self.post("/api/guest", None, &body).await?;
            let wait = match a.status.as_u16() {
                200 => {
                    let placement = Self::placement(&a.body)?;
                    let minted = a
                        .body
                        .get("rejoin")
                        .and_then(Value::as_str)
                        .filter(|r| !r.is_empty())
                        .map(str::to_owned);
                    return Ok(GuestPlacement {
                        placement,
                        rejoin: minted,
                    });
                }
                202 => self.wait(&a, start, PlaceError::NotStarted, on_status)?,
                429 => self.wait(&a, start, PlaceError::ServerError, on_status)?,
                503 => return Err(PlaceError::AtCapacity),
                404 => {
                    if rejoin.is_some() && fresh {
                        rejoin = None;
                        continue;
                    }
                    return Err(PlaceError::LinkInvalid);
                }
                409 => return Err(PlaceError::LinkUsedUp),
                400 => {
                    return Err(
                        if a.body.get("error").and_then(Value::as_str) == Some("name") {
                            PlaceError::NameRefused
                        } else {
                            PlaceError::LinkInvalid
                        },
                    );
                }
                _ => return Err(PlaceError::ServerError),
            };
            self.pace.sleep(wait).await;
        }
    }

    /// A signed-in placement (`POST /api/join {show}`, `Authorization: ConnectApp`); every
    /// reconnect calls it again (web `placeSignedIn`).
    pub async fn place_signed_in(
        &self,
        app_session: &str,
        show: &str,
        on_status: &mut (dyn FnMut(PlaceStatus) + Send),
    ) -> Result<Placement, PlaceError> {
        let start = self.pace.now();
        loop {
            let a = self
                .post("/api/join", Some(app_session), &json!({ "show": show }))
                .await?;
            let wait = match a.status.as_u16() {
                200 => return Self::placement(&a.body),
                202 => self.wait(&a, start, PlaceError::NotStarted, on_status)?,
                429 => self.wait(&a, start, PlaceError::ServerError, on_status)?,
                503 => {
                    return Err(
                        if a.body.get("status").and_then(Value::as_str) == Some("at_capacity") {
                            PlaceError::AtCapacity
                        } else {
                            PlaceError::ServerError
                        },
                    );
                }
                401 => return Err(PlaceError::SignedOut),
                403 => return Err(PlaceError::NotOnShow),
                409 => return Err(PlaceError::NotOpen),
                _ => return Err(PlaceError::ServerError),
            };
            self.pace.sleep(wait).await;
        }
    }

    async fn redeem(&self, code: &str, verifier: &str) -> Result<AppSession, AccountError> {
        let a = self
            .post(
                "/api/app/token",
                None,
                &json!({ "code": code, "verifier": verifier }),
            )
            .await
            .map_err(AccountError::from)?;
        match a.status.as_u16() {
            200 => {
                let session = a.body.get("session").and_then(Value::as_str);
                let name = a
                    .body
                    .get("person")
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str);
                let expires = a.body.get("expires_at").and_then(Value::as_f64);
                match (session, name, expires) {
                    (Some(s), Some(n), Some(e)) if !s.is_empty() && e.is_finite() && e >= 0.0 => {
                        Ok(AppSession {
                            session: s.to_owned(),
                            person_name: n.to_owned(),
                            expires_at: e as u64,
                        })
                    }
                    _ => Err(AccountError::Unavailable),
                }
            }
            400 => Err(AccountError::InvalidCode),
            _ => Err(AccountError::Unavailable),
        }
    }

    async fn me(&self, app_session: &str) -> Result<Me, AccountError> {
        let req = self
            .http
            .get(self.url("/api/me").map_err(AccountError::from)?)
            .header(
                reqwest::header::AUTHORIZATION,
                format!("ConnectApp {app_session}"),
            );
        let a = self.send(req).await.map_err(AccountError::from)?;
        match a.status.as_u16() {
            200 => me_of(&a.body).ok_or(AccountError::Unavailable),
            401 => Err(AccountError::SignedOut),
            _ => Err(AccountError::Unavailable),
        }
    }

    async fn sign_out(&self, app_session: &str) -> Result<(), AccountError> {
        let a = self
            .post("/api/app/signout", Some(app_session), &Value::Null)
            .await
            .map_err(AccountError::from)?;
        if a.status == StatusCode::NO_CONTENT {
            Ok(())
        } else {
            Err(AccountError::Unavailable)
        }
    }
}

/// A guest placement through the Worker at `origin` (fresh join: a refused rejoin falls back to
/// the name once).
pub async fn place_guest(
    origin: &Url,
    code: &str,
    name: &str,
    rejoin: Option<&str>,
) -> Result<GuestPlacement, PlaceError> {
    Worker::new(origin)?
        .place_guest(code, name, rejoin, true, &mut |_| {})
        .await
}

/// A signed-in placement through the Worker at `origin`.
pub async fn place_signed_in(
    origin: &Url,
    app_session: &str,
    show: &str,
) -> Result<Placement, PlaceError> {
    Worker::new(origin)?
        .place_signed_in(app_session, show, &mut |_| {})
        .await
}

// ---------------------------------------------------------------------------------------------
// The app's account calls (UniFFI).

/// A Connect app session (`POST /api/app/token`): sent as `Authorization: ConnectApp <session>`.
/// `expires_at` is Unix seconds (the absolute end; 12 h unused also ends it).
/// `Debug` never prints `session` (a bearer credential; the repo and any log are public enough).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct AppSession {
    pub session: String,
    pub person_name: String,
    pub expires_at: u64,
}

impl std::fmt::Debug for AppSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppSession")
            .field("session", &"<redacted>")
            .field("person_name", &self.person_name)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Error)]
pub enum AccountError {
    /// The app session is gone (401): sign in again.
    SignedOut,
    /// The app code was refused (spent, expired or the verifier did not match).
    InvalidCode,
    /// The Worker answered something else (Manage down, a server error, a malformed answer).
    Unavailable,
    /// No answer (no network, timeout).
    Network,
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for AccountError {}

impl From<PlaceError> for AccountError {
    fn from(e: PlaceError) -> AccountError {
        match e {
            PlaceError::Network(_) => AccountError::Network,
            _ => AccountError::Unavailable,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ShowState {
    Live,
    Scheduled,
    Idle,
}

/// One show of "Your shows" (web `MeShow`). `starts_at` is Unix seconds.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct MeShow {
    pub id: String,
    pub name: String,
    pub org_name: String,
    pub state: ShowState,
    pub starts_at: Option<i64>,
    pub joinable: bool,
}

/// The signed-in person and their shows (web `Me`). Org names are shown only when `multi_org`.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Me {
    pub person_name: String,
    pub multi_org: bool,
    pub shows: Vec<MeShow>,
}

fn show_of(v: &Value) -> Option<MeShow> {
    let state = match v.get("state")?.as_str()? {
        "live" => ShowState::Live,
        "scheduled" => ShowState::Scheduled,
        "idle" => ShowState::Idle,
        _ => return None,
    };
    let starts_at = match v.get("starts_at")? {
        Value::Null => None,
        n => {
            let x = n.as_f64().filter(|x| x.is_finite())?;
            Some(x as i64)
        }
    };
    Some(MeShow {
        id: v.get("id")?.as_str()?.to_owned(),
        name: v.get("name")?.as_str()?.to_owned(),
        org_name: v.get("org_name")?.as_str()?.to_owned(),
        state,
        starts_at,
        joinable: v.get("joinable")?.as_bool()?,
    })
}

/// The Worker's answer read as untrusted data: well formed, or none (web `meOf`).
fn me_of(v: &Value) -> Option<Me> {
    let person_name = v.get("person")?.get("name")?.as_str()?.to_owned();
    let multi_org = v.get("multi_org")?.as_bool()?;
    let shows = v
        .get("shows")?
        .as_array()?
        .iter()
        .map(show_of)
        .collect::<Option<Vec<_>>>()?;
    Some(Me {
        person_name,
        multi_org,
        shows,
    })
}

/// The account calls' runtime (one worker, `cc-api`): a UniFFI future is polled by Swift's
/// executor, so the HTTP work runs here and the future only waits for its answer.
fn api_runtime() -> Option<&'static tokio::runtime::Runtime> {
    static RT: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("cc-api")
            .enable_all()
            .build()
            .ok()
    })
    .as_ref()
}

async fn on_api_runtime<T, F>(f: F) -> Result<T, AccountError>
where
    T: Send + 'static,
    F: Future<Output = Result<T, AccountError>> + Send + 'static,
{
    let rt = api_runtime().ok_or(AccountError::Network)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    rt.spawn(async move {
        let _ = tx.send(f.await);
    });
    rx.await.unwrap_or(Err(AccountError::Network))
}

fn parse_origin(origin: &str) -> Result<Url, AccountError> {
    Url::parse(origin).map_err(|_| AccountError::Unavailable)
}

/// Exchanges the app code from `/app/signed-in` and its PKCE verifier for an app session.
#[uniffi::export]
pub async fn redeem_app_code(
    origin: String,
    code: String,
    verifier: String,
) -> Result<AppSession, AccountError> {
    on_api_runtime(async move {
        let w = Worker::new(&parse_origin(&origin)?)?;
        w.redeem(&code, &verifier).await
    })
    .await
}

/// "Your shows" for the app session.
#[uniffi::export]
pub async fn fetch_me(origin: String, app_session: String) -> Result<Me, AccountError> {
    on_api_runtime(async move {
        let w = Worker::new(&parse_origin(&origin)?)?;
        w.me(&app_session).await
    })
    .await
}

/// Ends the app session at the Worker (which revokes its grant). The app forgets the session
/// whatever this returns.
#[uniffi::export]
pub async fn sign_out(origin: String, app_session: String) -> Result<(), AccountError> {
    on_api_runtime(async move {
        let w = Worker::new(&parse_origin(&origin)?)?;
        w.sign_out(&app_session).await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_session_debug_never_prints_the_session() {
        let s = AppSession {
            session: "app-session-secret-token".into(),
            person_name: "Jo Park".into(),
            expires_at: 1,
        };
        for out in [format!("{s:?}"), format!("{s:#?}")] {
            assert!(!out.contains("app-session-secret-token"), "{out}");
            assert!(
                out.contains("<redacted>") && out.contains("Jo Park"),
                "{out}"
            );
        }
    }

    #[test]
    fn ice_keeps_only_well_formed_entries() {
        let v = json!([
            {"urls": "turn:a:3478?transport=udp", "username": "u", "credential": "c"},
            {"urls": ["turns:a:5349?transport=tcp", "http://x", 5], "username": "u", "credential": "c"},
            {"urls": "stun:a"},
            {"urls": ["http://x"]},
            {"urls": "turn:a", "username": 1},
            "nope",
        ]);
        let ice = parse_ice(Some(&v));
        assert_eq!(ice.len(), 3);
        assert_eq!(ice[1].urls, vec!["turns:a:5349?transport=tcp".to_owned()]);
        assert_eq!(ice[2].username, "");
        assert!(parse_ice(Some(&json!({"urls": "turn:a"}))).is_empty());
        assert!(parse_ice(None).is_empty());
    }

    #[test]
    fn node_url_is_the_web_socket_rule() {
        let u = |s: &str| node_url(s).map(String::from);
        // The Worker's capacity placement (services/connect/src/alloc/allocator.ts).
        assert_eq!(
            u("https://n-abcdefghijklmnop.connect.corevideo.io").as_deref(),
            Some("wss://n-abcdefghijklmnop.connect.corevideo.io/ws")
        );
        assert_eq!(
            u("https://n.example").as_deref(),
            Some("wss://n.example/ws")
        );
        assert_eq!(
            u("http://127.0.0.1:9").as_deref(),
            Some("ws://127.0.0.1:9/ws")
        );
        assert_eq!(u("wss://n.example").as_deref(), Some("wss://n.example/ws"));
        assert_eq!(
            u("ws://127.0.0.1:9/").as_deref(),
            Some("ws://127.0.0.1:9/ws")
        );
        // Plain off loopback, and anything not a node origin, is refused.
        assert_eq!(u("http://n.example"), None);
        assert_eq!(u("ws://n.example/ws"), None);
        assert_eq!(u("ftp://n.example"), None);
        // What the second gate (`control::check_url`) sees is always a WebSocket URL it accepts.
        for s in [
            "https://n.example",
            "http://127.0.0.1:9",
            "ws://localhost:9",
        ] {
            assert!(control::check_url(&node_url(s).unwrap()).is_ok(), "{s}");
        }
    }
}
