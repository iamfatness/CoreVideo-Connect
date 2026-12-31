//! `connect-load`: measures how many members one mixer node can serve (plan Task 11 step 3, spec 5
//! "Slots": tick overruns at or under 0.1% of ticks).
//!
//! ```text
//! connect-load run   --node <node-url> --test-key          [step options]   local node (trusts the test key)
//! connect-load run   --worker <url> --codes <codes.json>   [step options]   production: guest links
//! connect-load setup --harness <url> --shows <K> --out <codes.json> [--org o_...] [--expires-days 2]
//! connect-load teardown --harness <url> --codes <codes.json> [--org o_...]
//!
//! step options: --step 20  --max 1000  --settle-s 10  --window-s 120
//!               --limit-pct 0.1  (overruns a step may reach; the capacity verdict is 0.1)
//!               --require <n>    (exit 1 unless a step of at least n clients passed: CI smoke)
//!               --distinct-mixes (every client listens at its own level: one encode per client,
//!                                 the worst case; default: listeners share one mix)
//! <node-url>: the node as the Worker answers it (http://127.0.0.1:18080, https://n-<id>.<domain>);
//!             `/ws` is appended (connect_proto::node_socket_url)
//! ```
//!
//! Secrets come from the environment only: `CONNECT_LOAD_NODE_SECRET` (the node secret, for the
//! node's `GET /internal/stats`).
//!
//! `setup` and `teardown` create and revoke the load shows through the dev harness
//! (`tests/dev-harness`: loopback HTTP to a local Connect Worker's ConnectAdmin entrypoint, as an
//! owner of `--org`). Connect has no admin HTTP API: against production, the load shows are
//! created in Manage (Connect settings on each show), which reaches Connect over its service
//! binding, and their guest links go into the codes file by hand.
//!
//! `run` joins clients in steps (one in ten latches the talk channel and sends Opus every 10 ms),
//! lets each step settle, then compares the node's tick and overrun counters over the window. It
//! stops at the first step whose overruns pass 0.1% of ticks, or that loses a client, and prints
//! the capacity (the last passing step) and one JSON line per step.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use connect_testclient::load::{
    GuestCode, Joins, LOAD_ORG, MEMBERS_PER_SHOW, OVERRUN_LIMIT, Plan, capacity, load_show,
    measure, stats_url, ws_url,
};
use url::Url;

struct Args(Vec<String>);

impl Args {
    fn flag(&mut self, name: &str) -> bool {
        if let Some(i) = self.0.iter().position(|a| a == name) {
            self.0.remove(i);
            true
        } else {
            false
        }
    }

    fn opt(&mut self, name: &str) -> Result<Option<String>> {
        let Some(i) = self.0.iter().position(|a| a == name) else {
            return Ok(None);
        };
        if i + 1 >= self.0.len() {
            bail!("{name} needs a value");
        }
        let v = self.0.remove(i + 1);
        self.0.remove(i);
        Ok(Some(v))
    }

    fn num(&mut self, name: &str, default: u64) -> Result<u64> {
        match self.opt(name)? {
            Some(v) => v.parse().with_context(|| format!("{name}: not a number")),
            None => Ok(default),
        }
    }

    fn url(&mut self, name: &str) -> Result<Option<Url>> {
        self.opt(name)?
            .map(|v| Url::parse(&v).with_context(|| format!("{name}: not a URL")))
            .transpose()
    }

    fn done(&self) -> Result<()> {
        if !self.0.is_empty() {
            bail!("unexpected arguments: {:?}", self.0);
        }
        Ok(())
    }
}

fn env_secret(name: &str) -> Result<String> {
    let v = std::env::var(name).with_context(|| format!("set {name}"))?;
    if v.trim().is_empty() {
        bail!("{name} is empty");
    }
    Ok(v)
}

fn http() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

/// One ConnectAdmin call through the dev harness (`POST {harness}/rpc/{method} {caller, args}`),
/// as an owner of `org`. Returns the RpcResult value.
async fn rpc(
    http: &reqwest::Client,
    harness: &Url,
    org: &str,
    method: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value> {
    let caller = serde_json::json!({
        "person_id": "p_connectloadadmin", "org_id": org, "org_role": "owner",
        "platform_roles": [], "acting": false,
    });
    let url = harness.join(&format!("rpc/{method}"))?;
    let res = http
        .post(url.clone())
        .header("content-type", "application/json")
        .body(serde_json::json!({ "caller": caller, "args": args }).to_string())
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    let body: serde_json::Value = serde_json::from_str(&text)
        .with_context(|| format!("{method} answered {status}: {text}"))?;
    if body["ok"] != serde_json::Value::Bool(true) {
        bail!("{method}: {} {}", body["status"], body["error"]);
    }
    Ok(body["value"].clone())
}

/// The platform show the harness names for load show `show` (Manage passes the real one).
fn platform_show(show: &str, org: &str, name: &str, i: usize) -> serde_json::Value {
    serde_json::json!({ "id": show, "org_id": org, "name": name, "slug": format!("connect-load-{i}"), "archived": false })
}

/// Creates `shows` load shows (one channel, 100 guest-link members each, no guest slots) and one
/// guest link per member through the dev harness, and writes the codes.
async fn setup(mut a: Args) -> Result<()> {
    let harness = a.url("--harness")?.context("--harness")?;
    let shows = a.num("--shows", 2)? as usize;
    let out = a.opt("--out")?.context("--out")?;
    let org = a.opt("--org")?.unwrap_or_else(|| LOAD_ORG.into());
    let days = a.num("--expires-days", 2)?;
    a.done()?;
    let http = http()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    let mut codes = Vec::new();
    for i in 0..shows {
        let cfg = load_show(i);
        let show = &cfg.show;
        let ps = platform_show(show, &org, &cfg.name, i);
        let settings = serde_json::json!({
            "region": "us-east-1", "guest_slots": 0, "starts_at": null, "ends_at": null, "ifb_duck_db": -12,
        });
        rpc(
            &http,
            &harness,
            &org,
            "enableShow",
            serde_json::json!([ps, [], settings]),
        )
        .await?;
        rpc(
            &http,
            &harness,
            &org,
            "putChannels",
            serde_json::json!([ps, [], cfg.channels]),
        )
        .await?;
        for m in &cfg.members {
            let view = rpc(
                &http,
                &harness,
                &org,
                "addGuest",
                serde_json::json!([ps, [], { "name": m.name, "role": null }]),
            )
            .await?;
            let member = view["members"]
                .as_array()
                .and_then(|l| {
                    l.iter()
                        .find(|x| x["name"] == m.name.as_str() && x["kind"] == "guest_link")
                })
                .and_then(|x| x["member"].as_str())
                .context("added guest not in the answer")?
                .to_string();
            let settings = serde_json::json!({
                "member": member, "role": null, "tally_pin": null,
                "overrides": { "assigns": m.assigns, "feeds": [], "ifbs": [], "controller": null, "all_talk": null },
            });
            rpc(
                &http,
                &harness,
                &org,
                "putMember",
                serde_json::json!([ps, [], settings]),
            )
            .await?;
            let link = rpc(
                &http,
                &harness,
                &org,
                "createLink",
                serde_json::json!([ps, [], { "member": member, "expires_at": now + days * 86_400, "max_uses": 1000 }]),
            )
            .await?;
            let url = Url::parse(link["url"].as_str().context("link has no url")?)?;
            codes.push(GuestCode {
                show: show.clone(),
                member,
                code: url.fragment().context("link url has no code")?.into(),
                link: link["id"].as_str().context("link has no id")?.into(),
            });
        }
        eprintln!("show {show}: {} members, links created", cfg.members.len());
    }
    std::fs::write(&out, serde_json::to_string_pretty(&codes)?)?;
    eprintln!(
        "{} codes written to {out} (keep it private: each code joins a show)",
        codes.len()
    );
    Ok(())
}

fn read_codes(path: &str) -> Result<Vec<GuestCode>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {path}"))?;
    serde_json::from_str(&text).with_context(|| format!("{path}: not a codes file"))
}

/// Revokes every link in the codes file through the dev harness.
async fn teardown(mut a: Args) -> Result<()> {
    let harness = a.url("--harness")?.context("--harness")?;
    let path = a.opt("--codes")?.context("--codes")?;
    let org = a.opt("--org")?.unwrap_or_else(|| LOAD_ORG.into());
    a.done()?;
    let http = http()?;
    for c in read_codes(&path)? {
        let i: usize = c
            .show
            .trim_start_matches("s_connectload")
            .parse()
            .unwrap_or(0);
        let ps = platform_show(&c.show, &org, &format!("Load test {i}"), i);
        rpc(
            &http,
            &harness,
            &org,
            "revokeLink",
            serde_json::json!([ps, [], c.link]),
        )
        .await?;
    }
    eprintln!("links revoked");
    Ok(())
}

async fn run(mut a: Args) -> Result<()> {
    let node = a.url("--node")?;
    let test_key = a.flag("--test-key");
    let worker = a.url("--worker")?;
    let codes = a.opt("--codes")?;
    let plan = Plan {
        step: a.num("--step", 20)?.max(1) as usize,
        max: a.num("--max", 1000)? as usize,
        settle: Duration::from_secs(a.num("--settle-s", 10)?),
        window: Duration::from_secs(a.num("--window-s", 120)?),
        limit: match a.opt("--limit-pct")? {
            Some(v) => v.parse::<f64>().context("--limit-pct: not a number")? / 100.0,
            None => OVERRUN_LIMIT,
        },
        distinct: a.flag("--distinct-mixes"),
    };
    let require = a
        .opt("--require")?
        .map(|v| v.parse::<usize>())
        .transpose()
        .context("--require")?;
    a.done()?;
    let secret = env_secret("CONNECT_LOAD_NODE_SECRET")?;
    let (joins, stats) = match (node, test_key, worker, codes) {
        (Some(node), true, None, None) => {
            let node = ws_url(node.as_str())?;
            let stats = stats_url(&node)?;
            (Joins::TestKey { node }, stats)
        }
        (None, false, Some(worker), Some(codes)) => {
            let codes = read_codes(&codes)?;
            if codes.len() < plan.max {
                eprintln!(
                    "note: {} codes for up to {} clients; clients past {} reuse a member \
                     (two devices of one member never hear each other)",
                    codes.len(),
                    plan.max,
                    codes.len()
                );
            }
            let joins = Joins::Guest {
                worker,
                codes,
                http: http()?,
            };
            // The node every client is placed on: ask once (that join is not used).
            let (ws, _) = joins.join(0).await?;
            eprintln!("node: {ws}");
            (joins, stats_url(&ws)?)
        }
        _ => {
            bail!("run needs either --node <node-url> --test-key, or --worker <url> --codes <file>")
        }
    };
    eprintln!(
        "stepping by {} to {} ({} s settle, {} s window); limit {:.1}% of ticks; {} members per show",
        plan.step,
        plan.max,
        plan.settle.as_secs(),
        plan.window.as_secs(),
        plan.limit * 100.0,
        MEMBERS_PER_SHOW
    );
    let steps = measure(&joins, &stats, &secret, &plan, |s| {
        eprintln!(
            "{:>5} clients ({:>3} talking): {:>7} ticks, {:>5} overruns ({:.3}%), lost {}, min listener rx {:.1} pkt/s, node sessions {}, encodes/tick {:.1}",
            s.clients,
            s.talkers,
            s.ticks,
            s.overruns,
            s.overrun_ratio() * 100.0,
            s.lost,
            s.min_rx_pps,
            s.node_sessions,
            s.encodes_per_tick
        );
        println!(
            "{}",
            serde_json::json!({
                "clients": s.clients, "talkers": s.talkers, "ticks": s.ticks,
                "overruns": s.overruns, "overrun_ratio": s.overrun_ratio(), "lost": s.lost,
                "min_rx_pps": s.min_rx_pps, "node_sessions": s.node_sessions,
                "encodes_per_tick": s.encodes_per_tick,
            })
        );
    })
    .await?;
    let cap = capacity(&steps, plan.limit);
    match cap {
        Some(n) => eprintln!("capacity: {n} members (last step at or under the limit)"),
        None => eprintln!("capacity: below the first step ({})", plan.step),
    }
    if steps.last().is_some_and(|s| s.passes(plan.limit)) {
        eprintln!("note: stopped at --max before the limit was reached");
    }
    if let Some(need) = require
        && cap.is_none_or(|n| n < need)
    {
        bail!("required {need} members at the limit; the node held {cap:?}");
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() {
        bail!("usage: connect-load run|setup|teardown ... (see the source header)");
    }
    let cmd = argv.remove(0);
    let a = Args(argv);
    match cmd.as_str() {
        "run" => run(a).await,
        "setup" => setup(a).await,
        "teardown" => teardown(a).await,
        c => bail!("unknown command {c}"),
    }
}
