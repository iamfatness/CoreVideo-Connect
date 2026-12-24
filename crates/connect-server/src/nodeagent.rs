//! The capacity manager's view of this node (plan, Shared interfaces, "Node <-> Worker").
//!
//! - Every 10 s: `POST {worker}/internal/nodes/{id}/report` with
//!   `{sessions: {[show]: n}, overruns_per_min, cpu}` and the node secret.
//! - `POST /internal/drain`: `200 {drained: true}` only with zero sessions (then every `Hello` gets
//!   `Draining`), else `409 {sessions: n}`. `POST /internal/undrain`: `200`.
//! - `GET /internal/stats`: `{ticks, overruns, sessions, shows, rt}` since start (the capacity
//!   measurement, `connect-load`), with the node secret.
//!
//! Without `CONNECT_NODE_ID` (local dev, tests) there are no reports and drain/undrain are 404;
//! `/internal/stats` answers whenever a node secret is configured.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::json;

use crate::session::Node;

/// Report period.
pub const REPORT_EVERY: Duration = Duration::from_secs(10);
const REPORT_TIMEOUT: Duration = Duration::from_secs(5);

pub fn routes() -> Router<Arc<Node>> {
    Router::new()
        .route("/internal/drain", post(drain))
        .route("/internal/undrain", post(undrain))
        .route("/internal/stats", get(stats))
}

/// Constant-time byte comparison (length is not secret).
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `None` when the request may proceed, else the refusal.
fn refuse(node: &Node, headers: &HeaderMap) -> Option<Response> {
    if node.cfg.node_id.is_none() {
        return Some(StatusCode::NOT_FOUND.into_response());
    }
    refuse_secret(node, headers)
}

/// The node secret check alone: 404 when none is configured, 401 when it does not match.
fn refuse_secret(node: &Node, headers: &HeaderMap) -> Option<Response> {
    if node.cfg.node_secret.is_empty() {
        return Some(StatusCode::NOT_FOUND.into_response());
    }
    let presented = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if node.cfg.node_secret.is_empty()
        || !same(presented.as_bytes(), node.cfg.node_secret.as_bytes())
    {
        return Some(StatusCode::UNAUTHORIZED.into_response());
    }
    None
}

async fn drain(State(node): State<Arc<Node>>, headers: HeaderMap) -> Response {
    if let Some(r) = refuse(&node, &headers) {
        return r;
    }
    match node.drain() {
        Ok(()) => {
            tracing::info!("drained: refusing new joins");
            Json(json!({ "drained": true })).into_response()
        }
        Err(sessions) => {
            (StatusCode::CONFLICT, Json(json!({ "sessions": sessions }))).into_response()
        }
    }
}

async fn stats(State(node): State<Arc<Node>>, headers: HeaderMap) -> Response {
    if let Some(r) = refuse_secret(&node, &headers) {
        return r;
    }
    let st = &node.env.stats;
    let shows = node.sessions_per_show();
    Json(json!({
        "ticks": st.ticks.load(Ordering::Relaxed),
        "overruns": st.overruns.load(Ordering::Relaxed),
        "sessions": shows.values().sum::<usize>(),
        "shows": shows,
        "rt": crate::media::clock::rt_state().as_str(),
        "encodes": st.encodes.load(Ordering::Relaxed),
        "max_jitter_extra": st.max_jitter_extra.load(Ordering::Relaxed),
        "phase_ns": crate::media::Phase::ALL
            .iter()
            .map(|p| (p.name().to_owned(), json!(st.phase_ns[*p as usize].load(Ordering::Relaxed))))
            .collect::<serde_json::Map<_, _>>(),
    }))
    .into_response()
}

async fn undrain(State(node): State<Arc<Node>>, headers: HeaderMap) -> Response {
    if let Some(r) = refuse(&node, &headers) {
        return r;
    }
    node.undrain();
    tracing::info!("undrained: accepting joins");
    Json(json!({ "drained": false })).into_response()
}

/// Process CPU use as a fraction of the whole machine since the last call.
struct Cpu {
    at: Instant,
    cpu: Option<cpu_time::ProcessTime>,
    cores: f64,
}

impl Cpu {
    fn new() -> Cpu {
        Cpu {
            at: Instant::now(),
            cpu: cpu_time::ProcessTime::try_now().ok(),
            cores: std::thread::available_parallelism().map_or(1, |n| n.get()) as f64,
        }
    }

    fn sample(&mut self) -> f64 {
        let now = Instant::now();
        let cpu = cpu_time::ProcessTime::try_now().ok();
        let wall = now.duration_since(self.at).as_secs_f64();
        let used = match (cpu, self.cpu) {
            (Some(c), Some(p)) => c
                .as_duration()
                .saturating_sub(p.as_duration())
                .as_secs_f64(),
            _ => 0.0,
        };
        self.at = now;
        self.cpu = cpu;
        if wall <= 0.0 {
            return 0.0;
        }
        (used / wall / self.cores).clamp(0.0, 1.0)
    }
}

/// Reports to the Worker every 10 s (the first at once) until shutdown.
pub async fn report_loop(node: Arc<Node>, node_id: String) {
    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(REPORT_TIMEOUT)
        .https_only(node.cfg.worker_url.scheme() == "https")
        .no_proxy()
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("report client: {e}");
            return;
        }
    };
    let mut url = node.cfg.worker_url.clone();
    match url.path_segments_mut() {
        Ok(mut p) => {
            p.pop_if_empty()
                .extend(["internal", "nodes", node_id.as_str(), "report"]);
        }
        Err(_) => {
            tracing::error!("worker url cannot carry a path");
            return;
        }
    }
    let mut cpu = Cpu::new();
    let mut last_overruns = node.env.stats.overruns.load(Ordering::Relaxed);
    let mut last_at = Instant::now();
    let mut every = tokio::time::interval(REPORT_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = node.shutdown.cancelled() => return,
            _ = every.tick() => {}
        }
        let overruns = node.env.stats.overruns.load(Ordering::Relaxed);
        let mins = last_at.elapsed().as_secs_f64() / 60.0;
        let per_min = if mins > 0.0 {
            (overruns - last_overruns) as f64 / mins
        } else {
            0.0
        };
        last_overruns = overruns;
        last_at = Instant::now();
        let body = json!({
            "sessions": node.sessions_per_show(),
            "overruns_per_min": per_min,
            "cpu": cpu.sample(),
        });
        let res = client
            .post(url.clone())
            .bearer_auth(&node.cfg.node_secret)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_string())
            .send()
            .await;
        match res {
            Ok(r) if r.status().is_success() => {}
            Ok(r) => tracing::warn!(status = %r.status(), "node report refused"),
            Err(e) => tracing::warn!("node report failed: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::same;

    #[test]
    fn constant_time_compare() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"abc", b"ab"));
        assert!(same(b"", b""));
    }
}
