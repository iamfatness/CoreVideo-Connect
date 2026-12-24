//! `connect-load`: measures how many members one mixer node can serve (plan Task 11 step 3, spec 5
//! "Slots": tick overruns at or under 0.1% of ticks).
//!
//! ```text
//! connect-load run   --node <ws-url> --test-key            [step options]   local node (trusts the test key)
//! connect-load run   --worker <url> --codes <codes.json>   [step options]   production: guest links
//! connect-load setup --worker <url> --shows <K> --out <codes.json> [--org o_...] [--expires-days 2]
//! connect-load teardown --worker <url> --codes <codes.json>
//!
//! step options: --step 20  --max 1000  --settle-s 10  --window-s 120
//!               --limit-pct 0.1  (overruns a step may reach; the capacity verdict is 0.1)
//!               --require <n>    (exit 1 unless a step of at least n clients passed: CI smoke)
//!               --distinct-mixes (every client listens at its own level: one encode per client,
//!                                 the worst case; default: listeners share one mix)
//! ```
//!
//! Secrets come from the environment only: `CONNECT_LOAD_NODE_SECRET` (the node secret, for the
//! node's `GET /internal/stats`) and `CONNECT_ADMIN_KEY` (setup and teardown).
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

async fn admin(
    http: &reqwest::Client,
    key: &str,
    method: reqwest::Method,
    url: Url,
    body: Option<serde_json::Value>,
) -> Result<serde_json::Value> {
    let mut req = http.request(method.clone(), url.clone()).bearer_auth(key);
    if let Some(b) = body {
        req = req
            .header("content-type", "application/json")
            .body(b.to_string());
    }
    let res = req
        .send()
        .await
        .with_context(|| format!("{method} {url}"))?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("{method} {} answered {status}: {text}", url.path());
    }
    Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
}

/// Creates `shows` load shows (one channel, 100 guest-link members each, no guest slots) and one
/// guest link per member, and writes the codes.
async fn setup(mut a: Args) -> Result<()> {
    let worker = a.url("--worker")?.context("--worker")?;
    let shows = a.num("--shows", 2)? as usize;
    let out = a.opt("--out")?.context("--out")?;
    let org = a.opt("--org")?.unwrap_or_else(|| LOAD_ORG.into());
    let days = a.num("--expires-days", 2)?;
    a.done()?;
    let key = env_secret("CONNECT_ADMIN_KEY")?;
    let http = http()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    let mut codes = Vec::new();
    for i in 0..shows {
        let cfg = load_show(i);
        let show = &cfg.show;
        let base = worker.join(&format!("api/admin/shows/{show}"))?;
        admin(
            &http,
            &key,
            reqwest::Method::PUT,
            base.clone(),
            Some(serde_json::json!({ "org": org, "name": cfg.name, "guest_slots": 0 })),
        )
        .await?;
        admin(
            &http,
            &key,
            reqwest::Method::PUT,
            worker.join(&format!("api/admin/shows/{show}/channels"))?,
            Some(serde_json::to_value(&cfg.channels)?),
        )
        .await?;
        for m in &cfg.members {
            admin(
                &http,
                &key,
                reqwest::Method::PUT,
                worker.join(&format!("api/admin/shows/{show}/members/{}", m.id))?,
                Some(serde_json::json!({
                    "kind": "guest_link", "person": null, "name": m.name, "assigns": m.assigns,
                })),
            )
            .await?;
            let link = admin(
                &http,
                &key,
                reqwest::Method::POST,
                worker.join(&format!("api/admin/shows/{show}/links"))?,
                Some(serde_json::json!({
                    "member": m.id, "expires_at": now + days * 86_400, "max_uses": 1000,
                })),
            )
            .await?;
            codes.push(GuestCode {
                show: show.clone(),
                member: m.id.clone(),
                code: link["code"].as_str().context("link has no code")?.into(),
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

/// Revokes every link in the codes file.
async fn teardown(mut a: Args) -> Result<()> {
    let worker = a.url("--worker")?.context("--worker")?;
    let path = a.opt("--codes")?.context("--codes")?;
    a.done()?;
    let key = env_secret("CONNECT_ADMIN_KEY")?;
    let http = http()?;
    for c in read_codes(&path)? {
        admin(
            &http,
            &key,
            reqwest::Method::DELETE,
            worker.join(&format!("api/admin/links/{}", c.link))?,
            None,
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
        _ => bail!("run needs either --node <ws-url> --test-key, or --worker <url> --codes <file>"),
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
