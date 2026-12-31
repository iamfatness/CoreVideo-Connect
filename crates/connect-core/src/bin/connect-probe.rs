//! `connect-probe`: the far end of the on-device latency probe (plan Task 12, decision 17), run on
//! the owner's wired Mac with no device I/O: a `ConnectClient` driven by a software device (silence
//! as the mic, the output recorded by the probe), and the pairing of two reports.
//!
//! ```text
//! connect-probe run --link <url> --name <n> [--talk <ch>] --seconds <s> --out <json>
//! connect-probe pair <talker.json> <listener.json>
//! ```
//!
//! `run` joins the guest link (`https://<host>[:port]/j#<code>`; `http` on loopback only), probes
//! for `--seconds` (latching `--talk` when given) and writes the `ProbeReport` JSON. `pair` matches
//! each burst the talker emitted with the first the listener heard within 1000 ms and prints
//! `n`, `missed`, `p50`, `p95` and `max` (one line of JSON). The network is taken as wired and the
//! route as a headset (the wired jitter floor), as the far end of the wired gate runs.

use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use connect_core::audio::PortDevice;
use connect_core::client::{ClientListener, ClientState, ConnectClient, NetworkKind, Route};
use connect_core::panel::PanelSnapshot;
use connect_core::probe::{ProbeReport, pair, probe_report_json};
use url::Url;

const USAGE: &str = "usage:
  connect-probe run --link <url> --name <n> [--talk <ch>] --seconds <s> --out <json>
  connect-probe pair <talker.json> <listener.json>";

/// How long `run` waits for the join to go live.
const JOIN_WAIT: Duration = Duration::from_secs(240);

#[derive(Debug, PartialEq)]
struct RunArgs {
    origin: String,
    code: String,
    name: String,
    talk: Option<u16>,
    seconds: f64,
    out: String,
}

/// A guest link's origin and code: `https://host[:port]/j#<code>` (`http` only on loopback).
fn parse_link(s: &str) -> Result<(String, String), String> {
    let u = Url::parse(s.trim()).map_err(|e| format!("--link: {e}"))?;
    let loopback = match u.host() {
        Some(url::Host::Domain(d)) => d == "localhost",
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => false,
    };
    match u.scheme() {
        "https" => {}
        "http" if loopback => {}
        _ => return Err("--link: https only (http on loopback)".into()),
    }
    if u.path() != "/j" || u.query().is_some() {
        return Err("--link: not a guest link (https://<host>/j#<code>)".into());
    }
    let code = u.fragment().unwrap_or("");
    if code.is_empty()
        || !code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("--link: no code after #".into());
    }
    Ok((u.origin().ascii_serialization(), code.to_owned()))
}

fn parse_run(args: &[String]) -> Result<RunArgs, String> {
    let (mut link, mut name, mut talk, mut seconds, mut out) = (None, None, None, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{a} needs a value"))
        };
        match a.as_str() {
            "--link" => link = Some(val()?),
            "--name" => name = Some(val()?),
            "--talk" => {
                let v = val()?;
                talk = Some(v.parse::<u16>().map_err(|_| format!("--talk {v}"))?);
            }
            "--seconds" => {
                let v = val()?;
                let s = v.parse::<f64>().map_err(|_| format!("--seconds {v}"))?;
                if !(s.is_finite() && s > 0.0) {
                    return Err(format!("--seconds {v}"));
                }
                seconds = Some(s);
            }
            "--out" => out = Some(val()?),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let (origin, code) = parse_link(&link.ok_or("--link is required")?)?;
    let name = name.ok_or("--name is required")?;
    if name.trim().is_empty() {
        return Err("--name is empty".into());
    }
    Ok(RunArgs {
        origin,
        code,
        name,
        talk,
        seconds: seconds.ok_or("--seconds is required")?,
        out: out.ok_or("--out is required")?,
    })
}

#[derive(Default)]
struct States(Mutex<Vec<ClientState>>);

impl ClientListener for States {
    fn on_state(&self, state: ClientState) {
        eprintln!("state: {state:?}");
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(state);
    }
    fn on_panel(&self, _: PanelSnapshot) {}
    fn on_rejoin(&self, _: String, _: String) {}
}

impl States {
    fn last(&self) -> Option<ClientState> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last()
            .copied()
    }
}

fn run(a: &RunArgs) -> Result<(), String> {
    let states = Arc::new(States::default());
    let client = ConnectClient::new(a.origin.clone(), states.clone());
    // No device I/O: silence as the mic (never sent: probe mode replaces it), 5 ms cycles.
    let dev = PortDevice::start(client.audio_port(), 240, Box::new(|m| m.fill(0.0)));
    client.set_network(NetworkKind::Wired);
    client.route_changed(Route::Headset, false);
    client.join_guest(a.code.clone(), a.name.clone(), None);
    let deadline = Instant::now() + JOIN_WAIT;
    loop {
        match states.last() {
            Some(ClientState::Live { .. }) => break,
            Some(ClientState::Stopped { reason }) => {
                return Err(format!("join stopped: {reason:?}"));
            }
            _ if Instant::now() >= deadline => return Err("not live within 240 s".into()),
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    client.probe_start(a.talk);
    eprintln!(
        "probing {} s{}",
        a.seconds,
        a.talk
            .map_or(String::new(), |c| format!(", talking on {c}"))
    );
    let end = Instant::now() + Duration::from_secs_f64(a.seconds);
    let mut next = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100).min(end - Instant::now()));
        if Instant::now() >= next {
            eprintln!("{:.0} s left", (end - Instant::now()).as_secs_f64());
            next += Duration::from_secs(10);
        }
    }
    let report = client
        .probe_stop()
        .ok_or("no report (the probe never started)")?;
    client.leave();
    dev.stop();
    std::fs::write(&a.out, probe_report_json(report.clone()))
        .map_err(|e| format!("write {}: {e}", a.out))?;
    eprintln!(
        "emitted {} heard {} rtt p50 {:.2} ms path {} -> {}",
        report.emitted_node_ms.len(),
        report.heard_node_ms.len(),
        report.rtt_ms_p50,
        report.media_path,
        a.out
    );
    // The client's runtime stops in the background when it goes.
    std::thread::sleep(Duration::from_millis(600));
    Ok(())
}

fn read_report(path: &str) -> Result<ProbeReport, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("run") => parse_run(&args[1..]).and_then(|a| run(&a)),
        Some("pair") if args.len() == 3 => read_report(&args[1]).and_then(|t| {
            let l = read_report(&args[2])?;
            let s = pair(&t, &l);
            println!(
                "{}",
                serde_json::to_string(&s).map_err(|e| format!("json: {e}"))?
            );
            Ok(())
        }),
        _ => Err(USAGE.into()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("connect-probe: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn links() {
        assert_eq!(
            parse_link("https://mac.local:8444/j#AbC-_0123456789abcdefghij"),
            Ok((
                "https://mac.local:8444".into(),
                "AbC-_0123456789abcdefghij".into()
            ))
        );
        assert_eq!(
            parse_link("https://connect.corevideo.io/j#code").map(|l| l.0),
            Ok("https://connect.corevideo.io".into())
        );
        assert!(parse_link("http://127.0.0.1:8787/j#code").is_ok());
        assert!(parse_link("http://mac.local:8787/j#code").is_err());
        assert!(parse_link("https://mac.local/j?code=x").is_err());
        assert!(parse_link("https://mac.local/x#code").is_err());
        assert!(parse_link("https://mac.local/j#").is_err());
        assert!(parse_link("https://mac.local/j#a%20b").is_err());
    }

    #[test]
    fn run_args() {
        let a = parse_run(&args(
            "--link https://mac.local:8444/j#code --name Reference --talk 2 --seconds 300 --out ref.json",
        ))
        .unwrap();
        assert_eq!(
            a,
            RunArgs {
                origin: "https://mac.local:8444".into(),
                code: "code".into(),
                name: "Reference".into(),
                talk: Some(2),
                seconds: 300.0,
                out: "ref.json".into(),
            }
        );
        assert_eq!(
            parse_run(&args(
                "--link https://mac.local/j#code --name R --seconds 5 --out o.json"
            ))
            .unwrap()
            .talk,
            None
        );
        assert!(parse_run(&args("--link https://mac.local/j#code --name R --out o")).is_err());
        assert!(
            parse_run(&args(
                "--link https://mac.local/j#c --name R --seconds -1 --out o"
            ))
            .is_err()
        );
        assert!(parse_run(&args("--bogus")).is_err());
    }
}
