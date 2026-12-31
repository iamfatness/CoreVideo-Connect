//! In-process node and guest endpoint for the Swift FFI end-to-end test (phase 2 plan Task 7,
//! `apple/ConnectKit/Tests/ConnectKitTests/FFITests.swift`). Dev only: it trusts the committed test
//! signing key (examples build with this crate's `[dev-dependencies]`, which turn on connect-auth's
//! `insecure-test-key`), serves loopback only and is never part of a product build.
//!
//! `cargo build -p connect-core --example core-testnode`, then run `target/debug/examples/core-testnode`:
//! it starts `connect_server::run_for_test` with a two-channel show (the guest `mb_c1` talks and
//! listens on channel 1 and listens on channel 2) and a loopback HTTP server answering
//! `POST /api/guest` with `{node, token, ice: []}` (a fresh test-key token per request), prints one
//! line `{"origin":"http://127.0.0.1:<port>","code":"<code>"}` and runs until its stdin closes or
//! it is killed.

#[path = "../../connect-server/tests/common/mod.rs"]
mod common;

use std::io::{Read, Write};
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::routing::post;
use connect_proto::{Channel, ShowConfig};
use connect_server::StaticShowSource;
use serde_json::{Value, json};
use tokio::net::TcpListener;

/// The guest's member id in the show.
const GUEST: &str = "mb_c1";
/// A guest link code (22+ characters of `[A-Za-z0-9_-]`, as `LinkPolicy` accepts).
const CODE: &str = "core-testnode-guest-code";

fn show() -> ShowConfig {
    let a = common::assign;
    ShowConfig {
        show: common::SHOW.into(),
        org: common::ORG.into(),
        name: "Test node".into(),
        version: 1,
        channels: (1..=2)
            .map(|id| Channel {
                id,
                name: format!("Ch {id}"),
                color: "#336699".into(),
            })
            .collect(),
        members: vec![common::member(
            GUEST,
            "Guest",
            vec![a(1, true, true), a(2, false, true)],
        )],
        feeds: vec![],
        ifbs: vec![],
        ifb_duck_db: connect_proto::DEFAULT_DUCK_DB,
        slug: None,
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let shows = Arc::new(StaticShowSource::new(vec![show()]));
    let node = connect_server::run_for_test(shows, common::verifier()).await;
    // The Worker's answer: the node's origin (the core appends `/ws`).
    let node_url = format!("http://{}", node.ws);

    let app = Router::new().route(
        "/api/guest",
        post(move |Json(_body): Json<Value>| {
            let node_url = node_url.clone();
            async move { Json(json!({"node": node_url, "token": common::token(GUEST), "ice": []})) }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let origin = format!("http://{}", listener.local_addr().expect("addr"));
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });

    let line = json!({"origin": origin, "code": CODE}).to_string();
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}").expect("stdout");
    out.flush().expect("stdout");
    drop(out);

    // Runs until the test closes stdin (or kills the process): never outlives its parent.
    tokio::task::spawn_blocking(|| {
        let mut sink = [0u8; 64];
        let mut stdin = std::io::stdin().lock();
        while matches!(stdin.read(&mut sink), Ok(n) if n > 0) {}
    })
    .await
    .expect("stdin");
    node.shutdown();
}
