//! The Connect Worker client against a mock Worker (wiremock), answer for answer as
//! `web/src/net/join.ts` and `web/src/net/me.ts` (plan Task 6). Waits run on a virtual clock
//! (`Pace`), so the 180 s give-up is checked without waiting.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use connect_core::api::{
    self, AccountError, Pace, PlaceError, PlaceStatus, Worker, place_guest, place_signed_in,
};
use connect_core::client::StopReason;
use serde_json::{Value, json};
use url::Url;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

/// A clock that only moves when slept on.
#[derive(Default)]
struct VirtualPace {
    now: Mutex<Duration>,
    slept: Mutex<Vec<Duration>>,
}

impl Pace for VirtualPace {
    fn now(&self) -> Duration {
        *self.now.lock().unwrap()
    }
    fn sleep(&self, d: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        *self.now.lock().unwrap() += d;
        self.slept.lock().unwrap().push(d);
        Box::pin(async {})
    }
}

fn origin(s: &MockServer) -> Url {
    Url::parse(&s.uri()).unwrap()
}

fn worker(s: &MockServer, pace: &Arc<VirtualPace>) -> Worker {
    Worker::with_pace(&origin(s), pace.clone()).unwrap()
}

fn ready(node: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "node": node, "token": "tok",
        "ice": [{"urls": ["turn:n:3478?transport=udp"], "username": "u", "credential": "c"}],
    }))
}

async fn requests(s: &MockServer) -> Vec<Request> {
    s.received_requests().await.unwrap()
}

fn body(r: &Request) -> Value {
    serde_json::from_slice(&r.body).unwrap()
}

#[tokio::test]
async fn guest_202_retries_after_retry_after_up_to_180_s() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .respond_with(
            ResponseTemplate::new(202)
                .set_body_json(json!({"status": "starting", "retry_after_s": 15})),
        )
        .mount(&s)
        .await;
    let pace = Arc::new(VirtualPace::default());
    let mut statuses = Vec::new();
    let r = worker(&s, &pace)
        .place_guest("c0de", "Ann", None, true, &mut |st| statuses.push(st))
        .await;
    assert_eq!(r, Err(PlaceError::NotStarted));
    let slept = pace.slept.lock().unwrap().clone();
    assert!(slept.iter().all(|d| *d == Duration::from_secs(15)));
    let total: Duration = slept.iter().sum();
    assert!(total <= Duration::from_secs(180), "waited {total:?}");
    // Asked at 0, 15, .., 180 s: the wait after the last would pass 180 s.
    assert_eq!(requests(&s).await.len(), 13);
    assert_eq!(slept.len(), 12);
    assert!(
        statuses
            .iter()
            .all(|x| *x == PlaceStatus::Starting { retry_after_s: 15 })
    );
    assert_eq!(
        StopReason::from(&PlaceError::NotStarted),
        StopReason::NotOpen
    );
}

#[tokio::test]
async fn guest_202_then_ready_places() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({"retry_after_s": 2})))
        .up_to_n_times(2)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .respond_with(ready("https://n.example"))
        .mount(&s)
        .await;
    let pace = Arc::new(VirtualPace::default());
    let g = worker(&s, &pace)
        .place_guest("c0de", "Ann", None, true, &mut |_| {})
        .await
        .unwrap();
    assert_eq!(g.placement.node.as_str(), "wss://n.example/ws");
    assert_eq!(g.placement.ice.len(), 1);
    assert_eq!(g.rejoin, None);
    assert_eq!(pace.slept.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn guest_503_at_capacity_never_loops() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .respond_with(ResponseTemplate::new(503).set_body_json(json!({"status": "at_capacity"})))
        .mount(&s)
        .await;
    let pace = Arc::new(VirtualPace::default());
    let r = worker(&s, &pace)
        .place_guest("c0de", "Ann", None, true, &mut |_| {})
        .await;
    assert_eq!(r, Err(PlaceError::AtCapacity));
    assert_eq!(requests(&s).await.len(), 1);
    assert!(pace.slept.lock().unwrap().is_empty());
    assert_eq!(
        StopReason::from(&PlaceError::AtCapacity),
        StopReason::AtCapacity
    );
}

#[tokio::test]
async fn guest_429_waits_retry_after() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "7"))
        .up_to_n_times(1)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .respond_with(ready("https://n.example"))
        .mount(&s)
        .await;
    let pace = Arc::new(VirtualPace::default());
    let mut statuses = Vec::new();
    worker(&s, &pace)
        .place_guest("c0de", "Ann", None, true, &mut |st| statuses.push(st))
        .await
        .unwrap();
    assert_eq!(*pace.slept.lock().unwrap(), vec![Duration::from_secs(7)]);
    assert_eq!(statuses, vec![PlaceStatus::RateLimited { wait_s: 7 }]);

    // Without a usable Retry-After: 60 s.
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "soon"))
        .up_to_n_times(1)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .respond_with(ready("https://n.example"))
        .mount(&s)
        .await;
    let pace = Arc::new(VirtualPace::default());
    worker(&s, &pace)
        .place_guest("c0de", "Ann", None, true, &mut |_| {})
        .await
        .unwrap();
    assert_eq!(*pace.slept.lock().unwrap(), vec![Duration::from_secs(60)]);

    // A wait past 180 s is a server error, never slept.
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "600"))
        .mount(&s)
        .await;
    let pace = Arc::new(VirtualPace::default());
    let r = worker(&s, &pace)
        .place_guest("c0de", "Ann", None, true, &mut |_| {})
        .await;
    assert_eq!(r, Err(PlaceError::ServerError));
    assert!(pace.slept.lock().unwrap().is_empty());
}

#[tokio::test]
async fn guest_404_is_link_invalid() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"error": "not_found"})))
        .mount(&s)
        .await;
    let pace = Arc::new(VirtualPace::default());
    let w = worker(&s, &pace);
    let r = w.place_guest("c0de", "Ann", None, true, &mut |_| {}).await;
    assert_eq!(r, Err(PlaceError::LinkInvalid));
    assert_eq!(requests(&s).await.len(), 1);
    assert_eq!(
        StopReason::from(&PlaceError::LinkInvalid),
        StopReason::LinkInvalid
    );

    // A refused rejoin on a re-placement (not fresh) never falls back to the name.
    let r = w
        .place_guest("c0de", "Ann", Some("rj"), false, &mut |_| {})
        .await;
    assert_eq!(r, Err(PlaceError::LinkInvalid));
    assert_eq!(requests(&s).await.len(), 2);

    // 409 used up, 400 name refused.
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .and(body_json(json!({"code": "used", "name": "Ann"})))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({"error": "used_up"})))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .and(body_json(json!({"code": "c0de", "name": ""})))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": "name"})))
        .mount(&s)
        .await;
    let w = worker(&s, &pace);
    assert_eq!(
        w.place_guest("used", "Ann", None, true, &mut |_| {}).await,
        Err(PlaceError::LinkUsedUp)
    );
    assert_eq!(
        w.place_guest("c0de", "", None, true, &mut |_| {}).await,
        Err(PlaceError::NameRefused)
    );
}

#[tokio::test]
async fn guest_rejoin_refused_falls_back_to_fresh_once() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .and(body_json(json!({"code": "c0de", "rejoin": "stale"})))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"error": "not_found"})))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .and(body_json(json!({"code": "c0de", "name": "Ann"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "node": "https://n.example", "token": "tok", "ice": [], "rejoin": "fresh-rj",
        })))
        .mount(&s)
        .await;
    let g = place_guest(&origin(&s), "c0de", "Ann", Some("stale"))
        .await
        .unwrap();
    assert_eq!(g.rejoin.as_deref(), Some("fresh-rj"));
    let reqs = requests(&s).await;
    assert_eq!(reqs.len(), 2);
    assert_eq!(body(&reqs[0]), json!({"code": "c0de", "rejoin": "stale"}));
    assert_eq!(body(&reqs[1]), json!({"code": "c0de", "name": "Ann"}));

    // Once only: a fresh join refused as well is an invalid link after two requests.
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&s)
        .await;
    let r = place_guest(&origin(&s), "c0de", "Ann", Some("stale")).await;
    assert_eq!(r, Err(PlaceError::LinkInvalid));
    assert_eq!(requests(&s).await.len(), 2);
}

#[tokio::test]
async fn guest_body_carries_code_only_in_json() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .respond_with(ready("https://n.example"))
        .mount(&s)
        .await;
    let code = "k3y9secretcode";
    place_guest(&origin(&s), code, "Ann", None).await.unwrap();
    let reqs = requests(&s).await;
    assert_eq!(reqs.len(), 1);
    let r = &reqs[0];
    assert_eq!(r.url.path(), "/api/guest");
    assert_eq!(r.url.query(), None);
    assert!(!r.url.as_str().contains(code));
    for (k, v) in &r.headers {
        assert!(
            !v.to_str().unwrap_or("").contains(code),
            "header {k} carries the code"
        );
    }
    assert!(
        r.headers
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    assert_eq!(body(r), json!({"code": code, "name": "Ann"}));
}

#[tokio::test]
async fn signed_in_sends_connectapp_header_and_no_cookie() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/join"))
        .and(header("authorization", "ConnectApp sess123"))
        .and(body_json(json!({"show": "s_show1"})))
        .respond_with(ready("https://n.example"))
        .mount(&s)
        .await;
    let p = place_signed_in(&origin(&s), "sess123", "s_show1")
        .await
        .unwrap();
    assert_eq!(p.token, "tok");
    let reqs = requests(&s).await;
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].headers.get("cookie").is_none());
    assert!(reqs[0].headers.get("origin").is_none());
}

async fn signed_in_status(status: u16, body: Value) -> Result<api::Placement, PlaceError> {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/join"))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(&s)
        .await;
    let r = place_signed_in(&origin(&s), "sess123", "s_show1").await;
    assert_eq!(requests(&s).await.len(), 1, "one request for {status}");
    r
}

#[tokio::test]
async fn signed_in_401_is_signed_out() {
    let r = signed_in_status(401, json!({"error": "signed_out"})).await;
    assert_eq!(r, Err(PlaceError::SignedOut));
    assert_eq!(
        StopReason::from(&PlaceError::SignedOut),
        StopReason::SignedOut
    );
}

#[tokio::test]
async fn signed_in_403_not_on_show() {
    let r = signed_in_status(403, json!({"error": "forbidden"})).await;
    assert_eq!(r, Err(PlaceError::NotOnShow));
    assert_eq!(
        StopReason::from(&PlaceError::NotOnShow),
        StopReason::NotOnShow
    );
}

#[tokio::test]
async fn signed_in_409_not_open() {
    let r = signed_in_status(409, json!({"error": "not_open"})).await;
    assert_eq!(r, Err(PlaceError::NotOpen));
    assert_eq!(StopReason::from(&PlaceError::NotOpen), StopReason::NotOpen);
}

#[tokio::test]
async fn signed_in_503_platform_unavailable_is_server_error() {
    let r = signed_in_status(503, json!({"error": "platform_unavailable"})).await;
    assert_eq!(r, Err(PlaceError::ServerError));
    assert_eq!(
        StopReason::from(&PlaceError::ServerError),
        StopReason::ServerError
    );
    let r = signed_in_status(503, json!({"status": "at_capacity"})).await;
    assert_eq!(r, Err(PlaceError::AtCapacity));
}

#[tokio::test]
async fn redeem_app_code_maps_400_to_invalid_code() {
    let s = MockServer::start().await;
    let code = "c".repeat(43);
    let verifier = "v".repeat(43);
    Mock::given(method("POST"))
        .and(path("/api/app/token"))
        .and(body_json(json!({"code": code, "verifier": "bad"})))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": "invalid_grant"})))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/app/token"))
        .and(body_json(json!({"code": code, "verifier": verifier})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "session": "s".repeat(43), "person": {"id": "p_1", "name": "Ann"}, "expires_at": 1_800_000_000,
        })))
        .mount(&s)
        .await;
    let r = api::redeem_app_code(s.uri(), code.clone(), "bad".into()).await;
    assert_eq!(r, Err(AccountError::InvalidCode));
    let ok = api::redeem_app_code(s.uri(), code, verifier).await.unwrap();
    assert_eq!(ok.session, "s".repeat(43));
    assert_eq!(ok.person_name, "Ann");
    assert_eq!(ok.expires_at, 1_800_000_000);
}

#[tokio::test]
async fn fetch_me_and_sign_out_use_the_app_session() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/me"))
        .and(header("authorization", "ConnectApp good"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "person": {"name": "Ann"}, "multi_org": true,
            "shows": [
                {"id": "s1", "name": "Morning", "org_name": "Org", "state": "live", "starts_at": null, "joinable": true},
                {"id": "s2", "name": "Late", "org_name": "Org 2", "state": "scheduled", "starts_at": 1_800_000_000, "joinable": false},
            ],
        })))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/me"))
        .and(header("authorization", "ConnectApp gone"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({"error": "signed_out"})))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/me"))
        .and(header("authorization", "ConnectApp odd"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"person": {}, "shows": []})))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/app/signout"))
        .and(header("authorization", "ConnectApp good"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&s)
        .await;
    let me = api::fetch_me(s.uri(), "good".into()).await.unwrap();
    assert_eq!(me.person_name, "Ann");
    assert!(me.multi_org);
    assert_eq!(me.shows.len(), 2);
    assert_eq!(me.shows[0].state, api::ShowState::Live);
    assert_eq!(me.shows[1].starts_at, Some(1_800_000_000));
    assert_eq!(
        api::fetch_me(s.uri(), "gone".into()).await,
        Err(AccountError::SignedOut)
    );
    assert_eq!(
        api::fetch_me(s.uri(), "odd".into()).await,
        Err(AccountError::Unavailable)
    );
    api::sign_out(s.uri(), "good".into()).await.unwrap();
    for r in requests(&s).await {
        assert!(r.headers.get("cookie").is_none());
    }
}

#[tokio::test]
async fn plain_http_refused_off_loopback() {
    let r = place_guest(
        &Url::parse("http://connect.example").unwrap(),
        "c0de",
        "Ann",
        None,
    )
    .await;
    assert_eq!(r, Err(PlaceError::InsecureOrigin));
    let r = place_signed_in(&Url::parse("http://192.168.1.9:8787").unwrap(), "s", "x").await;
    assert_eq!(r, Err(PlaceError::InsecureOrigin));
    assert_eq!(
        api::redeem_app_code("http://connect.example".into(), "c".into(), "v".into()).await,
        Err(AccountError::Unavailable)
    );
    assert!(api::check_origin(&Url::parse("https://connect.example").unwrap()).is_ok());
    assert!(api::check_origin(&Url::parse("http://127.0.0.1:8787").unwrap()).is_ok());
    assert!(api::check_origin(&Url::parse("http://localhost:8787").unwrap()).is_ok());

    // A placement naming a plain node off loopback (ws:// or http://) is a server error, never
    // joined.
    for node in ["ws://n.example/ws", "http://n.example"] {
        let s = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/guest"))
            .respond_with(ready(node))
            .mount(&s)
            .await;
        let r = place_guest(&origin(&s), "c0de", "Ann", None).await;
        assert_eq!(r, Err(PlaceError::ServerError), "{node}");
    }
}

#[tokio::test]
async fn no_answer_is_a_network_error() {
    // A port nothing listens on.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    drop(l);
    let r = place_guest(
        &Url::parse(&format!("http://{addr}")).unwrap(),
        "c0de",
        "Ann",
        None,
    )
    .await;
    assert!(matches!(r, Err(PlaceError::Network(_))), "{r:?}");
    assert_eq!(
        StopReason::from(&PlaceError::Network(String::new())),
        StopReason::GaveUp
    );
}

#[tokio::test]
async fn guest_400_name_is_name_refused() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .and(body_json(json!({"code": "c0de", "name": ""})))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": "name"})))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/guest"))
        .and(body_json(json!({"code": "c0de", "name": "Ann"})))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": "body"})))
        .mount(&s)
        .await;
    let r = place_guest(&origin(&s), "c0de", "", None).await;
    assert_eq!(r, Err(PlaceError::NameRefused));
    // Its own stop reason (web: back to the join form with the name marked), never LinkInvalid.
    assert_eq!(
        StopReason::from(&PlaceError::NameRefused),
        StopReason::NameRefused
    );
    // Any other 400 is an invalid link.
    let r = place_guest(&origin(&s), "c0de", "Ann", None).await;
    assert_eq!(r, Err(PlaceError::LinkInvalid));
    assert_eq!(requests(&s).await.len(), 2);
}
