# Connect Phase 0: Mixer, Server, Worker and Web Client Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Two browsers talk on two party lines through a cloud mixer node, with channel isolation
proven by chirp probe and latency measured and published; cloud nodes are placed, started, launched and
stopped by a capacity manager, with node capacity measured on the real instance.

**Architecture:** A Rust workspace holds the protocol types, a pure mixer (no I/O, fully unit-tested),
token verification, and `connect-server` (str0m WebRTC + Opus on one media thread, tokio for WebSocket
control). A Cloudflare Worker (`services/connect`) stores show config in D1, mints short-lived ES256 join
tokens, and serves the React web client. A per-region allocator (Durable Object) in the same Worker
places shows on nodes by capacity and drives AWS EC2 start/stop/launch through a narrow `Cloud`
interface. A headless Rust test client drives end-to-end isolation and latency tests in CI; Playwright
does the same through real browsers.

**Tech Stack:** Rust stable (tokio, str0m, opus/audiopus, p256, serde, ts-rs, rayon, proptest),
TypeScript (Cloudflare Workers + D1, wrangler 4.176.0, vitest), React + Vite, Playwright, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-19-corevideo-connect-design.md` (approved 2026-12-19). Phase 0
row of section 13; cloud capacity is spec section 5 "Cloud capacity" (amended 2026-12-22). Platform token contract: `D:\dev\cvp-platform-core\services\platform\src\verify\`
(platform spec section 7.3).

## Global Constraints

- Opus 48 kHz. Uplink mono, 10 ms frames, ~32 kbit/s, in-band FEC on, DTX off. Downlink stereo personal
  mix, 10 ms frames, ~64 kbit/s.
- Mixer tick 10 ms (480 samples at 48 kHz). Server jitter buffer 0-30 ms extra (floor = play at the
  first tick after arrival); client 20-60 ms. Server SDP answer carries `a=ptime:10`; padding-only RTP
  packets are dropped before decode. LAN gate 75 ms p95 wired native (spike: docs/spikes/2026-12-latency-budget.md).
- Up to 128 channels and 100 members per show.
- WebRTC DTLS-SRTP on every media path, WSS on control; **no unencrypted mode exists** (local dev uses
  `ws://localhost` only; the server refuses non-loopback plain WS).
- Channel access is enforced in the mixer from show config, **never from client claims**.
- Talk gating twice: the client sends audio only while a key is down/latched, and the mixer ignores
  input from anyone not keyed.
- Platform tokens: ES256 JWTs from `https://manage.corevideo.io/.well-known/jwks.json`, verified with the
  platform's own `src/verify/` code (vendored, not rewritten).
- Rust code must build and test on Linux, Windows and macOS (the same server later runs in the Windows
  and Mac box). Linux is a server host only, never a product platform.
- Merge as we go: each PR branches from fresh `main` and merges before the next starts. Never stack.
- Visual design of the web panel is approved by the owner on mockups before the UI is built (spec 7).
- Production deploys, DNS and AWS changes need the owner's explicit yes.
- **Never on air:** nothing stops a node that has sessions. Stopping needs both the allocator's view
  (no live show) and the node's own drain answer (zero sessions). Live shows are never moved.
- Capacity numbers: place against 70% of measured node capacity, refuse joins above 100%; maximum node
  count default 10; one stopped spare per region; show start lead 5 min; idle grace 15 min; extra
  stopped nodes terminated after 24 h; node reports every 10 s, unhealthy after 3 missed.
- Commit attribution: end commit messages with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Dependencies outside this repo

- **Signed-in joins need platform phase 3.** The platform issues no person tokens until its phase 3
  (platform spec 7.3, open question 7). Phase 0 builds and tests the Worker's signed-in join against
  fixture tokens; the web client's "Sign in" button and live signed-in joins land when platform phase 3
  ships. Guest links carry the phase 0 done-when.
- Show admin in phase 0 uses a bootstrap admin key (Worker secret) through a CLI script. It is replaced
  by org-admin sign-in in phase 1 and must be deleted then (tracked in the phase 1 plan, not left behind).

## Review Focus

1. **A member's connection drops while a talk key is latched.** They must stop being heard: the server
   releases all keys and calls of a session whose WebSocket closes or whose media is silent for 3 s.
   Test in Task 6.
2. **The same person joins on two devices.** Neither device hears that person's own voice from the
   other; each gets its own mix. Test in Task 4.
3. **An admin removes a talk or listen permission while it is in use.** The change applies within one
   config poll (2 s) plus one tick, without anyone reconnecting. Tests in Tasks 4 and 6.
4. **The browser has no microphone or the user denies it.** The user joins listen-only, the panel says
   so, and talk keys are disabled. Test in Task 10.
5. **A burst of lost or late packets.** Loss concealment, no clicks, and the jitter buffer never grows
   past its cap. Test in Task 6.
6. **Someone joins while their node is draining.** The node refuses with `Draining`, the client goes
   back to the Worker and is placed on another node; the drain never completes with that person on it.
   Tests in Tasks 6, 12 and 10.

## File structure

```
Cargo.toml                      workspace
crates/connect-proto/           wire messages + show config types (serde), TS export (ts-rs)
crates/connect-mixer/           pure per-listener mixer: sessions, keys, listens, calls, limiter
crates/connect-auth/            join-token verification (ES256, JWKS), jti replay set
crates/connect-server/          binary: WS control, str0m media thread, jitter buffer, opus, config source
crates/connect-testclient/      headless WebRTC client for e2e tests
crates/chirp/                   probe signal + matched-filter detector (lib + CLI), port of ZComms
services/connect/               Cloudflare Worker: D1, join, guest links, admin, JWKS, serves web/dist
services/connect/src/platform-verify/   vendored copy of cvp-platform-core services/platform/src/verify/
services/connect/src/alloc/     capacity manager: allocator Durable Object, Cloud (AWS) and Dns interfaces, cron
infra/aws/                      scoped IAM policy, launch template notes, node image build
web/                            React + Vite client
tests/e2e-browser/              Playwright isolation + latency
tests/fixtures/                 test keypairs + signed token vectors shared by Rust and TS
infra/node/                     Dockerfile, Caddyfile, coturn config, runbook
spikes/latency/                 throwaway spike (Task 1), report kept in docs/spikes/
docs/latency.md                 published numbers (only from measured runs)
docs/capacity.md                measured node capacity per instance type
CLAUDE.md, README.md
.github/workflows/ci.yml
```

## Shared interfaces (referenced by tasks)

**`connect-proto`** (all `#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]`,
`#[serde(tag = "type", rename_all = "snake_case")]` on message enums):

```rust
pub const PROTOCOL_VERSION: u32 = 1;
pub type ShowId = String;     // platform show id
pub type MemberId = String;   // "mb_" + 16 base32
pub type SessionId = u32;     // server-assigned per connection
pub type ChannelId = u16;     // 1..=128
pub type CallId = u32;

pub struct ShowConfig { pub show: ShowId, pub org: String, pub name: String, pub version: u64,
                        pub channels: Vec<Channel>, pub members: Vec<MemberConfig> }
pub struct Channel { pub id: ChannelId, pub name: String, pub color: String /* "#rrggbb" */ }
pub enum MemberKind { Person, GuestLink }
pub struct MemberConfig { pub id: MemberId, pub kind: MemberKind, pub person: Option<String>,
                          pub name: String, pub assigns: Vec<Assign> }
pub struct Assign { pub channel: ChannelId, pub talk: bool, pub listen: bool,
                    pub level_db: f32 /* -60.0..=6.0 */, pub pan: f32 /* -1.0..=1.0 */ }

pub enum KeyAction { Down, Up, Latch, Unlatch }

pub enum ClientMsg {
  Hello { v: u32, token: String, sdp_offer: String },
  Key { channel: ChannelId, action: KeyAction },
  Listen { channel: ChannelId, on: bool, level_db: f32 },
  CallStart { to: SessionId }, CallAnswer { call: CallId }, CallEnd { call: CallId },
  CallKey { call: CallId, down: bool },
  Ping { t: f64 },
}
pub struct ChannelView { pub channel: Channel, pub talk: bool, pub listen: bool, pub level_db: f32, pub pan: f32 }
pub struct ShowView { pub name: String, pub channels: Vec<ChannelView> }
pub struct RosterEntry { pub session: SessionId, pub member: MemberId, pub name: String }
pub enum CallState { Ringing, Active, Ended { reason: String } }
pub enum ErrorCode { BadVersion, BadToken, NotAMember, ShowFull, NotPermitted, Draining, Internal }
pub enum ServerMsg {
  Welcome { session: SessionId, member: MemberId, sdp_answer: String, show: ShowView },
  Config { show: ShowView },
  Roster { sessions: Vec<RosterEntry> },
  Talking { channels: Vec<(ChannelId, Vec<SessionId>)> },   // at most 10 Hz, only on change
  CallIncoming { call: CallId, from: SessionId },
  CallUpdate { call: CallId, state: CallState },
  Error { code: ErrorCode, message: String },
  Pong { t: f64, server_t: f64 },
}
pub fn validate(cfg: &ShowConfig) -> Result<(), ConfigError>; // ids unique, channel ids 1..=128, ≤128 channels, ≤100 members, levels/pans in range, assigns reference existing channels
```

**Join token** (Connect-issued, ES256, header `typ: "cj+jwt"`, `kid` from Connect JWKS): claims
`iss = "https://connect.corevideo.io"`, `aud = "connect-node"`, `sub` (MemberId), `show`, `org`,
`name`, `iat`, `exp = iat + 120`, `jti` (128-bit random, base64url). Single use per node.

**Node ↔ Worker (capacity manager).** Node identity: env `CONNECT_NODE_ID`, secret from bootstrap
(Task 12). Node → Worker every 10 s: `POST {worker}/internal/nodes/:id/report`
`{sessions: {[show]: number}, overruns_per_min: number, cpu: number}` with `Authorization: Bearer <node secret>`.
Worker → node: `POST https://<node>/internal/drain` → `200 {drained: true}` only with zero sessions
(node then refuses `Hello` with `Draining`), else `409 {sessions: number}`; `POST /internal/undrain` → `200`.
Bootstrap (Task 11): `POST {worker}/internal/nodes/bootstrap {code}` → `{node_id, secret, turn_secret}`
(`turn_secret`: the node's coturn REST shared secret, HMAC of `NODE_SECRET_KEY` under its own label).
Node `GET /internal/stats` (node secret) → `{ticks, overruns, sessions, shows, rt}` for `connect-load`.
Join answers (`ready`) are `200 {node, token, ice}`: `ice` is `RTCIceServer[]`, the placed node's
coturn with a 24 h TURN REST credential (`<expiry>:<member>`, HMAC-SHA1 under that node's
`turn_secret`), `[]` for the static node.
Both authenticated with the same node secret.

## Execution

Per platform spec 12.1. "Most capable model" = Fable 5.1 today; the executor confirms it is still the
strongest before starting.

| Task | Method | Builds | Reviews |
|---|---|---|---|
| 1 Latency spike | Native (throwaway) | Opus | owner reads the report |
| 2 Workspace, proto, CI | Native | Opus | branch review |
| 3 Chirp | Native | Opus | branch review |
| 4 Mixer | Subagent | Opus | per-task Fable (isolation is the zero-tolerance gate) |
| 5 Join-token auth | Subagent, security-critical | Opus | per-task Fable, briefed to attack |
| 6 Server | Subagent, concurrency | Opus | per-task Fable |
| 7 Test client + e2e | Subagent | Opus | per-task Sonnet spec check |
| 8 Worker | Subagent, security-critical | Opus | per-task Fable, briefed to attack |
| 12 Capacity manager | Subagent, security-critical (AWS spend, never on air) | Opus | per-task Fable, briefed to attack |
| 9 Panel design round | Native, impeccable skill | session | **owner** |
| 10 Web client | Subagent with impeccable | Opus | impeccable design review + per-task Sonnet |
| 11 Cloud nodes, capacity + live proof | **Native only** | session | **owner yes** for every deploy and AWS change |

Run order is the table order: Task 12 runs after Task 8 and before Task 9 (numbered 12 because it was
added 2026-12-22). PRs: (A) Tasks 2-3, (B) Task 4, (C) Task 5, (D) Tasks 6-7, (E) Task 8, (F) Task 12,
(G) Task 10, (H) Task 11. Task 1
is a spike branch that is never merged; only its report is committed (in PR A). Whole-branch review on
the most capable model before each merge.

---

### Task 1: Latency spike (throwaway)

Measures the real budget before the mixer design is locked (spec goal 4). Code lives on branch
`spike/latency` and is not merged. No tests beyond what the measurement needs.

**Files:**
- Create (spike branch only): `spikes/latency/` (minimal str0m echo-mix server, a browser page, a cpal
  native client)
- Create (kept): `docs/spikes/2026-12-latency-budget.md`

- [ ] **Step 1: Install the toolchain on this box.** `winget install Rustlang.Rustup`, then
  `rustup default stable`, `rustup component add clippy rustfmt`. Install CMake (`winget install
  Kitware.CMake`) for libopus. Verify: `cargo --version` and `cmake --version` print versions.
- [ ] **Step 2: Build a one-file str0m server** that accepts one WebRTC peer per browser tab over a
  plain WebSocket on localhost, decodes Opus, sums all other peers (no channels), re-encodes stereo, and
  sends back. 10 ms tick on a dedicated thread with absolute deadlines.
- [ ] **Step 3: Measure each stage** with two Chrome tabs and two native cpal clients on the same LAN
  (one wired, one Wi-Fi), with the talker generating the ZComms chirp (Task 3 parameters) in software
  and the listener timestamping detections on the same clock. Record: browser `getStats`
  (`jitterBufferDelay/jitterBufferEmittedCount`, `totalPlayoutDelay`), server jitter-buffer depth, tick
  wait, encode/decode time, native capture/playout buffer sizes, and whether Chrome honours `ptime=10`
  and `minptime=10` in the answer.
- [ ] **Step 4: Write `docs/spikes/2026-12-latency-budget.md`** with a table per client type (browser
  wired, browser Wi-Fi, native wired, native Wi-Fi): p50/p95 network+server path and device I/O
  separately, and the decisions it supports: server jitter target bounds, whether 10 ms frames hold in
  Chrome, the server-path loopback budget used as the CI gate in Task 7
  (`tests/latency-budget.toml`: `server_path_p95_ms = <measured p95 + 10>`), and whether the 50 ms
  wired-native goal is reachable. If it is not, stop and bring the numbers to the owner before Task 4.
- [ ] **Step 5: Commit the report** on the Task 2 branch (PR A). Leave `spike/latency` unmerged.

### Task 2: Workspace, protocol crate, CI, repo docs

**Files:**
- Create: `Cargo.toml`, `rust-toolchain.toml` (stable), `crates/connect-proto/{Cargo.toml,src/lib.rs,src/config.rs,src/msg.rs}`,
  `crates/connect-proto/tests/roundtrip.rs`, `.github/workflows/ci.yml`, `CLAUDE.md`, `README.md`,
  `.gitignore`, `.gitattributes` (`* text=auto eol=lf`)
- Generated (committed): `web/src/protocol/*.ts` via ts-rs

**Interfaces:** Produces every `connect-proto` item in "Shared interfaces" above.

- [ ] **Step 1: Write failing tests** in `crates/connect-proto/tests/roundtrip.rs`:

```rust
#[test] fn hello_json_shape() {
    let m = ClientMsg::Hello { v: 1, token: "t".into(), sdp_offer: "o".into() };
    assert_eq!(serde_json::to_string(&m).unwrap(), r#"{"type":"hello","v":1,"token":"t","sdp_offer":"o"}"#);
}
#[test] fn every_message_roundtrips() { /* one value of each ClientMsg and ServerMsg variant, to JSON and back, assert_eq */ }
#[test] fn validate_rejects_channel_0_and_129() { /* both -> Err(ConfigError::ChannelId) */ }
#[test] fn validate_rejects_129_channels_and_101_members() { /* -> Err(TooManyChannels), Err(TooManyMembers) */ }
#[test] fn validate_rejects_assign_to_missing_channel_and_out_of_range_level_and_pan() {}
#[test] fn validate_rejects_duplicate_member_ids() {}
#[test] fn ts_bindings_are_current() { /* export to a temp dir, compare byte-for-byte with web/src/protocol */ }
```

- [ ] **Step 2: Run** `cargo test -p connect-proto` — expect compile failure (types missing).
- [ ] **Step 3: Implement the types and `validate`** exactly as in Shared interfaces. ts-rs exports to
  `web/src/protocol/` via `cargo test -p connect-proto --features export-ts`.
- [ ] **Step 4: Run** `cargo test -p connect-proto` — expect all pass.
- [ ] **Step 5: CI** `.github/workflows/ci.yml`: job `rust` on `ubuntu-latest`, `windows-latest`,
  `macos-latest` running `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test --workspace`; jobs `worker` and `web` added by Tasks 8 and 10. Pin action versions by SHA.
- [ ] **Step 6: CLAUDE.md** — what Connect is (one paragraph), the spec and plan paths, build/test
  commands, the Global Constraints list, "merge as we go". README — one-paragraph description and how to
  build.
- [ ] **Step 7: Commit** `feat(proto): wire messages and show config` and push; CI green on all three OSes.

### Task 3: Chirp probe and detector

Port of ZComms `src/audio/signal.*` and `src/audio/correlator.*` (D:\dev\ZComms) to Rust. Used by the
e2e tests (Task 7, Task 10) and the live proof (Task 11).

**Files:**
- Create: `crates/chirp/{Cargo.toml,src/lib.rs,src/signal.rs,src/detect.rs,src/main.rs,src/wav.rs}`
- Test: `crates/chirp/tests/detect.rs`

**Interfaces:**
- Produces: `pub struct SignalParams { burst_ms: f64 = 40.0, ramp_ms: 8.0, f_start_hz: 500.0,
  f_end_hz: 3500.0, burst_dbfs: -12.0, bed_dbfs: -45.0, period_ms: 2000.0 }` (Default),
  `pub fn make_burst(p: &SignalParams, up: bool, rate: u32) -> Vec<f32>`,
  `pub fn make_probe(p: &SignalParams, seconds: f64, rate: u32) -> (Vec<f32>, Vec<f64> /* onset seconds */)`,
  `pub struct DetectorConfig { min_peak: 0.15, min_psr: 3.0, guard_ms: 2.0 }`,
  `pub struct Detection { found: bool, lag_samples: f64, peak: f64, psr: f64 }`,
  `pub fn find_burst(hay: &[f32], needle: &[f32], cfg: &DetectorConfig, rate: u32) -> Detection`,
  `pub fn detect_onsets(hay: &[f32], p: &SignalParams, cfg: &DetectorConfig, rate: u32) -> Vec<f64>`.
  CLI: `chirp gen --seconds N out.wav`; `chirp detect in.wav` prints one onset (seconds) per line.

- [ ] **Step 1: Failing tests:** `burst_found_at_exact_lag` (burst inserted at sample 12_345 of
  1 s of -45 dBFS noise → `found`, `|lag - 12345| < 1.0`); `polarity_inverted_still_found`;
  `amplitude_scaled_by_0_05_still_found`; `pure_noise_not_found` (10 s of noise, zero onsets);
  `up_and_down_bursts_do_not_cross_match` (peak of up-needle on a down-burst `< 0.15`);
  `opus_roundtrip_detected` (probe through `opus` encode/decode at 32 kbit/s 10 ms frames → every onset
  detected within ±0.5 ms of truth).
- [ ] **Step 2: Run** `cargo test -p chirp` — fails.
- [ ] **Step 3: Implement** by porting the ZComms code (normalised cross-correlation on `|corr|`,
  sub-sample peak by parabolic interpolation, PSR excluding ±`guard_ms`). Use FFT correlation
  (`realfft`) for haystacks over 1 s.
- [ ] **Step 4: Run** `cargo test -p chirp` — passes.
- [ ] **Step 5: Commit** `feat(chirp): probe signal and matched-filter detector (port of ZComms)`.
  Open PR A (Tasks 1 report, 2, 3); merge when green and reviewed.

### Task 4: Mixer core (pure, no I/O)

**Files:**
- Create: `crates/connect-mixer/{Cargo.toml,src/lib.rs,src/state.rs,src/mix.rs,src/limiter.rs,src/calls.rs}`
- Test: `crates/connect-mixer/tests/{isolation.rs,keys.rs,calls.rs,limiter.rs,config_change.rs}`

**Interfaces:**
- Consumes: `connect-proto` types.
- Produces:

```rust
pub const RATE: u32 = 48_000; pub const FRAME: usize = 480;
pub struct Mixer;
#[derive(Debug, PartialEq)] pub enum MixError { UnknownSession, UnknownMember, NotPermitted, NoSuchCall }
impl Mixer {
  pub fn new(cfg: &ShowConfig) -> Self;
  pub fn apply_config(&mut self, cfg: &ShowConfig);           // keeps sessions; drops keys/listens/calls no longer allowed; removes sessions whose member is gone (returned)
  pub fn add_session(&mut self, s: SessionId, member: &MemberId) -> Result<ShowView, MixError>;
  pub fn remove_session(&mut self, s: SessionId);             // releases keys, ends calls
  pub fn view(&self, s: SessionId) -> Option<ShowView>;
  pub fn key(&mut self, s: SessionId, ch: ChannelId, a: KeyAction) -> Result<(), MixError>;
  pub fn listen(&mut self, s: SessionId, ch: ChannelId, on: bool, level_db: f32) -> Result<(), MixError>;
  pub fn call_start(&mut self, from: SessionId, to: SessionId) -> Result<CallId, MixError>;
  pub fn call_answer(&mut self, s: SessionId, c: CallId) -> Result<(), MixError>;
  pub fn call_end(&mut self, s: SessionId, c: CallId) -> Result<(), MixError>;
  pub fn call_key(&mut self, s: SessionId, c: CallId, down: bool) -> Result<(), MixError>;
  pub fn is_transmitting(&self, s: SessionId) -> bool;        // any talk key down/latched or call key down
  pub fn mix(&mut self, inputs: &HashMap<SessionId, [f32; FRAME]>, out: &mut HashMap<SessionId, [f32; 2 * FRAME]>);
  pub fn talking(&self) -> Vec<(ChannelId, Vec<SessionId>)>;  // sorted by channel, sessions sorted
}
```

Rules the tests pin (spec sections 6-7):

- A session's talk on channel `c` counts only if its member's assign for `c` has `talk` and the key is
  `Down` or latched. `Key` on a channel without talk permission → `NotPermitted`, state unchanged.
- On join, a session listens to every channel whose assign has `listen`, at the assign's `level_db`.
  `Listen` without listen permission → `NotPermitted`.
- **Self** = the same session, or two sessions whose members are both `Person` with the same member id.
  A listener never hears self. Guest-link sessions are distinct people even when they share a member.
- Listener `L` hears talker `T` (not self) through the set of routes: every channel `c` where `T` talks
  on `c` and `L` listens on `c`, plus an active call between `L` and `T` with `T`'s call key down. With
  no routes, nothing. Otherwise `T` is summed **once**, at the gain of the loudest route
  (`10^(level_db/20)`; a call route is 0 dB) and that route's pan (a call route pans 0).
- Pan is linear balance with unity at centre: `left = min(1, 1 - pan)`, `right = min(1, 1 + pan)`.
- Output limiter per listener: ceiling 0.891 (−1 dBFS), instant attack, 50 ms exponential release.
- Calls: `call_start` → callee gets `Ringing`; only the callee may answer; either side may end; each
  side's call key gates its own voice; a session can be in at most 4 calls.

- [ ] **Step 1: Failing isolation test** (`tests/isolation.rs`), proptest with up to 8 channels, 12
  members (mix of Person and GuestLink, some sharing a person member), 16 sessions, random assigns, keys,
  listens and calls. For each talker `T` alone (input `[0.25; FRAME]`, all others silent), run one
  `mix` and assert for every listener `L`:

```rust
let heard = out[&l].iter().any(|s| s.abs() > 1e-6);
assert_eq!(heard, reference_hears(&state, l, t), "talker {t} listener {l}");
```

  where `reference_hears` is written plainly in the test from the rules above (it must not call mixer
  internals). Run 10,000 cases.
- [ ] **Step 2: Failing behaviour tests:** `key_without_talk_permission_is_rejected`;
  `latched_key_survives_up` (Latch then Up → still talking; Unlatch → silent);
  `two_routes_sum_once_at_loudest_gain` (T on ch1 −6 dB and ch2 0 dB → L output = 0.25 exactly);
  `pan_full_left_is_unity_left_silent_right`; `same_person_two_devices_never_hear_each_other`;
  `two_guests_on_one_link_hear_each_other`; `limiter_caps_at_minus_1_dbfs` (10 talkers at 0.9 →
  max |sample| ≤ 0.891); `limiter_releases_in_50ms`; `call_only_callee_can_answer`;
  `call_key_gates_voice`; `remove_session_ends_calls_and_keys`;
  `config_change_revokes_talk_while_keyed` (apply config without talk → next `mix` T unheard);
  `config_change_revokes_listen`; `config_change_removes_member_returns_sessions`;
  `talking_reports_keyed_sessions_per_channel`.
- [ ] **Step 3: Run** `cargo test -p connect-mixer` — fails.
- [ ] **Step 4: Implement** in the listed files. `mix` computes each talker's route set once per tick;
  allocation-free in steady state (reuse buffers).
- [ ] **Step 5: Run** `cargo test -p connect-mixer` — passes, including 10,000 proptest cases.
- [ ] **Step 6: Bench** `benches/mix.rs` (criterion): 100 sessions, 32 channels, 10 talkers →
  `mix` under 1 ms on the CI runner; record the number in the PR.
- [ ] **Step 7: Commit** `feat(mixer): per-listener mix-minus with isolation proof`; PR B.

### Task 5: Join-token verification (Rust)

**Files:**
- Create: `crates/connect-auth/{Cargo.toml,src/lib.rs,src/jwks.rs,src/replay.rs}`,
  `tests/fixtures/connect-test-key.jwk.json` (private, test only), `tests/fixtures/join-tokens.json`
  (vectors: valid, expired, wrong aud, wrong iss, wrong typ, alg none, unknown kid, bad signature,
  exp − iat > 120, iat 2 min in the future)
- Test: `crates/connect-auth/tests/verify.rs`

**Interfaces:**
- Produces: `pub struct JoinClaims { sub: MemberId, show: ShowId, org: String, name: String, iat: u64, exp: u64, jti: String }`,
  `pub enum AuthError { Malformed, BadAlg, WrongType, UnknownKid, BadSignature, Expired, IatInFuture, BadIss, BadAud, BadClaims, Replayed }`,
  `pub struct Verifier` with `pub fn new(jwks: Jwks, iss: &str) -> Self`, `pub fn set_jwks(&mut self, jwks: Jwks)`,
  `pub fn verify(&mut self, token: &str, now_s: u64) -> Result<JoinClaims, AuthError>` (rejects
  `typ != "cj+jwt"`, `alg != "ES256"`, `aud != "connect-node"`, `exp - iat > 120`, `exp <= now - 60`,
  `iat > now + 60`, a seen `jti` until its `exp`). `pub async fn fetch_jwks(url: &str) -> Result<Jwks, AuthError>`.
  Fixture vectors are also consumed by Task 8's signer tests.

- [ ] **Step 1: Failing tests:** one per fixture vector asserting the exact `AuthError`;
  `valid_token_verifies_once_then_replayed`; `replay_set_forgets_after_exp`;
  `jwks_swap_keeps_working_for_new_kid`; `name_over_40_chars_is_bad_claims`.
- [ ] **Step 2: Run** `cargo test -p connect-auth` — fails.
- [ ] **Step 3: Implement** with `p256::ecdsa` (verify only) and base64url; parse the compact JWS by
  hand (no generic JWT crate that accepts other algorithms). Mirror the platform verifier's checks
  (`cvp-platform-core/services/platform/src/verify/jws.ts`).
- [ ] **Step 4: Run** — passes. **Step 5: Commit** `feat(auth): join-token verification`; PR C, with a
  per-task adversarial review on the most capable model.

### Task 6: connect-server

**Files:**
- Create: `crates/connect-server/src/{main.rs,config.rs,control.rs,session.rs,nodeagent.rs,media/mod.rs,media/jitter.rs,media/codec.rs,media/rtc.rs,showsource.rs}`
- Test: `crates/connect-server/tests/{jitter.rs,control.rs}`, unit tests in `media/jitter.rs`

**Interfaces:**
- Consumes: `Mixer` (Task 4), `Verifier` (Task 5), proto messages.
- Produces:
  - `pub trait ShowSource: Send + Sync { async fn config(&self, show: &ShowId) -> Result<ShowConfig>; async fn version(&self, show: &ShowId) -> Result<u64>; }`
    with `HttpShowSource { worker_url, node_secret }` (GET `{worker}/internal/shows/{id}/config` and
    `/version`, `Authorization: Bearer <node_secret>`) and `StaticShowSource` for tests.
  - `pub struct ServerConfig { http_addr: SocketAddr, udp_addr: SocketAddr, public_ip: IpAddr, worker_url: Url, node_secret: String, jwks_url: Url, iss: String }`
    from env `CONNECT_HTTP_ADDR` (default `127.0.0.1:8080`), `CONNECT_UDP_ADDR` (default `0.0.0.0:40000`),
    `CONNECT_PUBLIC_IP`, `CONNECT_WORKER_URL`, `CONNECT_NODE_SECRET`, `CONNECT_JWKS_URL`,
    `CONNECT_ISS` (default `https://connect.corevideo.io`), plus `node_id: Option<String>` from
    `CONNECT_NODE_ID` (unset = local dev/test: no reports, drain endpoints disabled).
  - `crates/connect-server/src/nodeagent.rs`: the report loop and `/internal/drain`, `/internal/undrain`
    (contract in Shared interfaces, "Node ↔ Worker").
  - `pub async fn run(cfg: ServerConfig, shows: Arc<dyn ShowSource>, verifier: Verifier, shutdown: CancellationToken) -> Result<()>`
    and `pub async fn run_for_test(...) -> (SocketAddr /* ws */, SocketAddr /* udp */)` for Task 7.
  - WebSocket endpoint `GET /ws`; health `GET /healthz` → `200 ok`.

Design the tests pin:

- **Threads:** tokio runtime for WebSocket tasks; **one media thread per show** owning the str0m `Rtc`
  instances, decoders, encoders and the `Mixer`; one shared non-blocking UDP socket demultiplexed to
  shows by ICE ufrag/remote address. The media thread ticks every 10 ms on absolute deadlines and
  reports overruns. Per-listener Opus encodes run in parallel with rayon. Control commands reach the
  media thread through a crossbeam channel; events return through a tokio mpsc.
- **Join:** `Hello` → check `v == 1` (else `BadVersion`), verify token (`BadToken`), load config through
  `ShowSource` (cached per show, polled for `version` every 2 s while the show has sessions; a newer
  version is fetched and given to `Mixer::apply_config`, then `Config` is sent to each session),
  `Mixer::add_session` (`NotAMember`), more than 100 sessions → `ShowFull`, accept the SDP offer, reply
  `Welcome`. Any error closes the socket after the `Error` message.
- **Opus:** decoder per transmitting session (skip decode when `!is_transmitting`, keep the jitter
  buffer flowing); encoder per listener: stereo, 64 kbit/s, 10 ms, complexity 5, FEC on, DTX off.
- **Jitter buffer** (`media/jitter.rs`, algorithm from the Task 1 spike, decision 1): ordered by RTP
  sequence (u16 wrap-safe). Extra delay starts at **0 frames** (a packet is consumed at the first tick
  after it arrives); each underrun adds 1 frame; after 0.5 s with no underrun it drains back 1 frame;
  capped at 3 frames (30 ms). Per tick: next seq present → decode it; missing but next+1 present → FEC
  decode from next+1; else PLC. Depth above target + 2 → drop oldest down to target. The Task 7 gate
  (`server_path_p95_ms = 44`) assumes this 0-extra floor; a fixed 10 ms floor would need 53.
- **Liveness (Review Focus 1):** WebSocket closed, or no RTP from a transmitting session for 3 s →
  `remove_session` (keys released, calls ended), `Roster` updated.
- **Roster** sent to all sessions on join/leave; `Talking` at most every 100 ms and only on change.

- [ ] **Step 1: Failing jitter tests:** `in_order_stream_plays_every_frame`;
  `reordered_pair_plays_in_order`; `single_loss_uses_fec_from_next`; `burst_loss_of_5_uses_plc_no_panic`;
  `sequence_wraps_at_65535`; `depth_never_exceeds_target_plus_2_under_bursty_arrival` (synthetic trace:
  30 frames arrive at once after 300 ms silence); `steady_arrival_plays_at_first_tick_with_zero_extra`;
  `underrun_grows_one_frame_then_drains_after_500ms`; `extra_delay_capped_at_3_frames`.
- [ ] **Step 2: Failing control tests** (in-process server with `StaticShowSource`, raw WebSocket
  client, SDP from a str0m client): `bad_version_rejected`; `bad_token_rejected`;
  `unknown_member_rejected`; `101st_session_gets_show_full`; `welcome_carries_show_view_for_member`;
  `key_without_permission_returns_not_permitted`; `ws_close_releases_latched_key` (Review Focus 1:
  latch ch1, drop socket, other session's `Talking` for ch1 becomes empty within 500 ms);
  `config_version_bump_applies_within_3s` (Review Focus 3); `plain_ws_refused_on_non_loopback_bind`;
  `answer_carries_ptime_10`; `padding_only_rtp_is_not_decoded` (spike: Chrome sends empty padding
  packets about every 5 s; decoding them as loss pushed 120 ms into the buffer);
  `drain_refused_with_sessions_409`; `drain_ok_when_empty_then_hello_gets_draining` (Review Focus 6);
  `undrain_accepts_hello_again`; `drain_requires_node_secret`;
  `report_counts_sessions_per_show` (fake Worker endpoint receives `{sessions: {show: 2}}` within 11 s).
- [ ] **Step 3: Run** `cargo test -p connect-server` — fails.
- [ ] **Step 4: Implement** the files above.
- [ ] **Step 5: Run** — passes; `cargo clippy` clean on all three OSes.
- [ ] **Step 6: Commit** `feat(server): WebRTC mixer node`.

### Task 7: Headless test client and end-to-end CI gates

**Files:**
- Create: `crates/connect-testclient/src/lib.rs`, `crates/connect-server/tests/e2e.rs`
- Uses: `tests/latency-budget.toml` (committed in PR A from the Task 1 spike: `server_path_p95_ms = 44`)

**Interfaces:**
- Consumes: `run_for_test` (Task 6), `make_probe`/`detect_onsets` (Task 3), fixture signer key (Task 5).
- Produces: `pub struct TestClient` with `async fn join(ws: SocketAddr, token: &str) -> Result<Self>`,
  `async fn send(&self, m: ClientMsg)`, `fn start_probe(&self, p: SignalParams) -> Vec<Instant>` (emit
  times), `fn stop_probe(&self)`, `fn received(&self) -> (Vec<f32> /* 48 kHz mono L */, Instant /* first sample time */)`,
  `async fn next_msg(&mut self) -> ServerMsg`. Sends Opus mono 32 kbit/s 10 ms FEC on; 20 ms fixed
  playout buffer. Also `pub fn sign_test_token(claims: JoinClaims) -> String` using the fixture key.

- [ ] **Step 1: Failing tests** in `e2e.rs` (show with 3 channels, 4 members):
  - `party_line_isolation_through_codec`: A keys ch1; B listens ch1; C listens ch2 only; D listens
    ch3 only → B detects ≥ 90% of bursts, C and D detect 0. Then each member in turn talks on each
    channel it may talk on, and every listener is checked: a detection at a listener not allowed is a
    failure (zero tolerance), a miss at an allowed listener above 10% is a failure.
  - `private_call_isolation`: A calls B, B answers, A call-key down → B detects, C and D detect 0.
  - `server_path_latency_within_budget`: 60 bursts A→B (GitHub runners are noisier than the spike box;
    if the gate is flaky on runners, measure runner noise and record it before changing the number), latency = detection onset − emit time minus the
    client's fixed 20 ms buffer; p95 ≤ `server_path_p95_ms` from `tests/latency-budget.toml`. Prints
    p50/p95.
  - `loss_5pct_still_intelligible` (Review Focus 5): drop 5% of A's packets at random in the test client
    → B still detects ≥ 90% of bursts, no sample outside [−1, 1].
- [ ] **Step 2: Run** `cargo test -p connect-server --test e2e` — fails.
- [ ] **Step 3: Implement** `connect-testclient`.
- [ ] **Step 4: Run** — passes locally and in CI on all three OSes.
- [ ] **Step 5: Commit** `test(e2e): isolation and latency gates`; PR D (Tasks 6-7).

### Task 8: Connect Worker (`services/connect`)

**Files:**
- Create: `services/connect/{package.json,wrangler.jsonc,tsconfig.json,src/index.ts,src/db.ts,src/join.ts,src/guest.ts,src/admin.ts,src/internal.ts,src/sign.ts,src/jwks.ts}`,
  `services/connect/migrations/0001_init.sql`, `services/connect/src/platform-verify/` (copy of
  `cvp-platform-core/services/platform/src/verify/*` with a header naming the source commit),
  `services/connect/scripts/admin.ts` (CLI for the bootstrap admin endpoints)
- Test: `services/connect/test/{join.test.ts,guest.test.ts,admin.test.ts,internal.test.ts,sign.test.ts}`

**Interfaces:**
- Consumes: `tests/fixtures/*` (signer key and vectors), proto TS types (`web/src/protocol`).
- Produces (HTTP):
  - `interface Placer { place(show: ShowId, reservation: number): Promise<Placement> }` with
    `type Placement = {state: "ready", node: string} | {state: "starting", retry_after_s: number} | {state: "at_capacity"}`,
    and `StaticPlacer` (always `ready` on the node URL in var `STATIC_NODE_URL`; local dev and e2e).
    Task 12 adds the capacity placer; the join code only sees `Placer`.
  - Both join endpoints, after auth: `Placer.place` → `ready`: `200 {node, token}` (Task 11 adds
    `ice`, Shared interfaces); `starting`:
    `202 {status: "starting", retry_after_s}` (the guest link use is **not** counted until a `200`);
    `at_capacity`: `503 {status: "at_capacity"}`.
  - `POST /api/guest` body `{code, name}` (name 1-40 chars, trimmed) → as above; `404` unknown,
    revoked or expired link; `409` max uses reached. The code never appears in any URL path or query
    the Worker sees (request URLs are logged): guest link URLs are `${PUBLIC_ORIGIN}/j#<code>`, a
    fragment the browser never sends, and the web client reads `location.hash`.
    A `200` also returns `rejoin`: an opaque 128-bit random credential (26 base32), only its SHA-256
    stored (`guest_rejoins`, migration 0003), bound to the link, the member and the normalized guest
    name, valid 12 h. `POST /api/guest {code, rejoin}` (any `name` ignored; the bound name is signed)
    re-mints a join token **without consuming a use**, also when the link is used up, while the link
    is unrevoked and unexpired and its member is still that guest_link member (revoking the link,
    deleting the member or changing its kind ends it for good). Unknown, expired or foreign rejoin →
    `404` like a bad code; rate limited like the rest; `202`/`503` unchanged and never consume.
    `200 {node, token}` (no new credential). Added in Task 10's fix round (controller ruling) so
    reconnects and the `Draining` re-join never spend a one-use link.
  - `POST /api/join` `Authorization: Bearer <platform access token>` body `{show}` → as above;
    `401` bad token; `403` wrong org, show not in `shows`, or person not a member of the show.
  - `GET /.well-known/jwks.json` → Connect public keys.
  - `GET /internal/shows/:id/config` and `/version`, `Authorization: Bearer <NODE_SECRET>` → `ShowConfig` / `{version}`.
  - Bootstrap admin (phase 0 only, `Authorization: Bearer <ADMIN_KEY>`, constant-time compare):
    `PUT /api/admin/shows/:id {org,name,region,starts_at?,ends_at?,guest_slots?}` (region default
    `us-east-1`, guest_slots default 5), `PUT /api/admin/shows/:id/channels Channel[]`,
    `PUT /api/admin/shows/:id/members/:mid MemberConfig`, `DELETE /api/admin/shows/:id/members/:mid`,
    `POST /api/admin/shows/:id/links {member,expires_at,max_uses}` → `{id,code,url}` (`url` = `${PUBLIC_ORIGIN}/j#<code>`),
    `DELETE /api/admin/links/:id`. Every config write validates (same rules as `connect-proto::validate`)
    and bumps `shows.version`.
  - Secrets: `CONNECT_SIGNING_JWK` (private P-256 JWK), `NODE_SECRET` (static node only; Task 12
    replaces it with per-node secrets), `ADMIN_KEY`. Vars:
    `PLATFORM_ISSUER = "https://manage.corevideo.io"`, `PLATFORM_JWKS_URL`, `STATIC_NODE_URL`.
- D1 tables: `shows(id, org, name, region, starts_at, ends_at, guest_slots, version)`, `channels(show_id, id, name, color)`,
  `members(show_id, id, kind, person, name)`, `assigns(show_id, member_id, channel_id, talk, listen, level_db, pan)`,
  `guest_links(id, code_hash, show_id, member_id, expires_at, max_uses, uses, revoked)`. Guest codes are
  128-bit random, base32 (26 chars); only the SHA-256 is stored.

- [ ] **Step 1: Failing tests** (vitest + `@cloudflare/vitest-plugin`, local D1):
  `guest_join_returns_token_verifiable_with_jwks` (verify with the vendored verifier pattern and the
  fixture vectors' rules: typ, aud, 120 s life); `guest_link_expired_404`; `guest_link_revoked_404`;
  `guest_link_max_uses_is_atomic` (20 parallel joins on `max_uses: 5` → exactly 5 succeed, 15 get 409);
  `guest_name_empty_or_over_40_rejected`; `signed_in_join_with_fixture_platform_token_ok`;
  `signed_in_join_wrong_org_403`; `signed_in_join_not_member_403`; `machine_token_rejected_for_join`;
  `internal_requires_node_secret`; `admin_requires_admin_key_constant_time`;
  `admin_write_bumps_version`; `admin_rejects_invalid_config` (channel 129, member assign to missing
  channel); `code_hash_only_stored` (no plaintext code in D1);
  `join_202_while_starting_does_not_consume_guest_use` (fake placer returns `starting` then `ready`:
  first call 202 with `uses` unchanged, second 200 with `uses + 1`); `join_503_at_capacity`.
- [ ] **Step 2: Run** `npm test -w services/connect` — fails.
- [ ] **Step 3: Implement.** Signing with WebCrypto ECDSA P-256 SHA-256 (IEEE P1363 signature format,
  as JWS requires).
- [ ] **Step 4: Run** — passes; `npm run typecheck` clean. Add CI job `worker`.
- [ ] **Step 5: Commit** `feat(worker): show config, guest links, join tokens`; PR E with a per-task
  adversarial review.

### Task 12: Capacity manager (runs after Task 8, before Task 9)

Spec section 5 "Cloud capacity". Every number below is in Global Constraints.

**Files:**
- Create: `services/connect/src/alloc/{allocator.ts,placer.ts,cloud.ts,aws.ts,dns.ts,cron.ts,nodes.ts}`,
  `services/connect/migrations/0002_capacity.sql`, `infra/aws/{iam-policy.json,README.md}`
- Modify: `services/connect/wrangler.jsonc` (Durable Object binding `ALLOCATOR`, cron `* * * * *`),
  `services/connect/src/internal.ts` (per-node secrets), `services/connect/scripts/admin.ts` (servers commands)
- Test: `services/connect/test/alloc/{placement.test.ts,lifecycle.test.ts,nodes.test.ts,aws.test.ts}`

**Interfaces:**
- Consumes: `Placer`/`Placement` (Task 8); node report/drain contract (Shared interfaces, Task 6).
- Produces:
  - `class Allocator` Durable Object, one per region (`idFromName("alloc:" + region)`), methods
    `place(show, reservation, now): Promise<Placement>`, `report(node, NodeReport, now)`, `tick(now)`.
    All placement state changes go through it, so placements never race.
  - `CapacityPlacer implements Placer` (routes to the show's region allocator; reservation = crew-list
    size + `guest_slots`).
  - `interface Cloud { list(region): Promise<Instance[]>; start(id): Promise<void>; stop(id): Promise<void>; launch(region, bootstrapCode, nodeId): Promise<Instance>; terminate(id): Promise<void> }`,
    `type Instance = {id: string, state: "pending"|"running"|"stopping"|"stopped"|"terminated", publicIp: string | null, nodeId: string | null}`
    (`nodeId` is the `ClientToken` idempotency key and the `corevideo-connect-node` tag, so a retried or
    half-recorded launch is found again);
    `AwsCloud` (EC2 Query API signed with `aws4fetch`; `RunInstances` uses only `LaunchTemplate.LaunchTemplateId`
    from var `AWS_LAUNCH_TEMPLATE_ID`, tags `corevideo-connect=node`, user data carries only the bootstrap
    code) and `FakeCloud` (tests: settable boot delay, quota, and failures).
  - `interface Dns { setA(name: string, ip: string): Promise<void> }`: `CloudflareDns` (zone-scoped
    token, DNS only, TTL 60) and `FakeDns`.
  - `POST /internal/nodes/bootstrap {code}` → `{node_id, secret}` (Task 11 adds `turn_secret`); code single-use, 10-minute life, only
    hashes stored; secret only hashed in D1. `/internal/shows/:id/config|version` now accept a node secret
    only for shows placed on that node (`403` otherwise).
  - Admin (bootstrap key now; platform-admin token in phase 1 for the Servers page): `GET /api/admin/nodes`
    (state, shows, slots used/cap, health, hours this month, estimated cost from var `NODE_HOURLY_USD`),
    `POST /api/admin/nodes/:id/start|stop|keep_on|keep_off` (stop → `409` while it has sessions),
    `PUT /api/admin/settings {max_nodes, capacity, spare_per_region}`, `POST /api/admin/shows/:id/start`.
  - `infra/aws/iam-policy.json`: `ec2:DescribeInstances` on `*`; `ec2:StartInstances`,
    `ec2:StopInstances`, `ec2:TerminateInstances` only where `aws:ResourceTag/corevideo-connect = node`;
    `ec2:RunInstances` only with the Connect launch template ARN (`ec2:LaunchTemplate` condition);
    `ec2:CreateTags` only when `ec2:CreateAction = RunInstances`. Nothing else.
- D1 (`0002_capacity.sql`): `nodes(id, region, instance_id, name, state, capacity, secret_hash, keep_on, last_report_at, last_sessions_json, public_ip, hours_month)`,
  `node_bootstrap(code_hash, node_id, expires_at, used)`, `placements(show_id, node_id, reserved, placed_at, last_member_at, ended_at)`,
  `settings(max_nodes, capacity, spare_per_region)`. Node `state` ∈ `launching|starting|running|draining|stopping|stopped|unhealthy|terminated`.

- [ ] **Step 1: Failing tests** (fake clock, `FakeCloud`, `FakeDns`, fake node drain endpoint):
  - placement: `best_fit_picks_fullest_node_that_fits`; `places_against_70_percent_of_capacity`;
    `no_room_starts_spare_before_launching`; `no_spare_launches_new_node`;
    `fifty_parallel_places_never_overcommit` (sum of reservations ≤ 70% cap on every node);
    `max_nodes_reached_returns_at_capacity_and_flags`; `starting_returns_retry_after`;
    `show_stays_on_its_node_when_node_fills`; `oversize_reservation_gets_an_empty_node_to_itself`
    (reservation above 70% of capacity is placed alone on an empty node, never refused for size); `region_isolated` (us-east-1 show never on another region's node).
  - lifecycle: `scheduled_show_starts_node_5_min_before`; `show_ends_15_min_after_last_member`;
    `idle_node_drained_then_stopped`; `node_with_show_due_in_30_min_not_stopped`;
    `drain_409_blocks_stop_even_when_db_idle` (never on air); `report_with_sessions_blocks_stop`;
    `join_while_draining_placed_elsewhere` (Review Focus 6); `three_missed_reports_unhealthy_no_new_shows_not_stopped`;
    `keep_on_node_never_idle_stopped`; `one_spare_kept_extra_stopped_terminated_after_24h`;
    `dns_rewritten_when_ip_changes_on_start`; `launch_failure_retried_once_then_flagged`
    (`FakeCloud` throws `InsufficientInstanceCapacity`); `ready_waits_for_dns_ttl_after_ip_change`,
    `ready_not_delayed_when_ip_unchanged`, `retry_after_reflects_remaining_dns_wait` (cold-start DNS
    race found by the Task 11 proof: `ready` only once the record was written this boot and, if its
    address changed, `DNS_SETTLE_S` (TTL 60 + 10) has passed; `migrations/0004_dns_settle.sql`).
  - nodes: `bootstrap_code_single_use_and_expires_10_min`; `node_secret_reads_only_its_own_shows`;
    `secrets_and_codes_stored_hashed_only`; `admin_stop_409_while_sessions`.
  - aws: `run_instances_uses_launch_template_only_and_tags` (snapshot of the signed EC2 query: no
    instance type, AMI or security group parameters); `requests_signed_sigv4`;
    `iam_policy_allows_only_listed_actions` (parse `iam-policy.json`, assert the action set and conditions).
- [ ] **Step 2: Run** `npm test -w services/connect` — fails.
- [ ] **Step 3: Implement.** `cron.ts` calls `tick` on each region's allocator every minute; `tick`
  handles scheduled starts, idle detection, drain-then-stop, spare upkeep, unhealthy marking and DNS.
  Add `servers list|start|stop|keep-on|keep-off|settings` to the admin CLI.
- [ ] **Step 4: Run** — passes; `npm run typecheck` clean.
- [ ] **Step 5: Commit** `feat(worker): capacity manager and node lifecycle`; PR F with a per-task
  adversarial review on the most capable model, briefed to find a way to stop a node with someone on
  it, overcommit a node, or make the Worker spend past `max_nodes`.

### Task 9: Panel design round with the owner

Spec section 7: all assigned channels at once, each a strip with talk and listen keys, level and
activity light; calls and roster in their own rows. The look is the owner's to decide.

- [ ] **Step 1:** Load the impeccable skill. Build 2-3 clickable HTML mockups of the web panel (desktop
  and phone widths) for a 12-channel show: the join screen, a "Starting" state (node booting), an
  "at capacity" state, the panel idle, two talkers active, an incoming call, listen-only (no mic) state,
  and a connection-lost state. Include the keyboard map
  proposal (keys 1-9 momentary talk on strips 1-9; Shift+key latches).
- [ ] **Step 2:** Show them to the owner (Artifact or local page) and ask them to pick and mark up,
  using the pick-one tool.
- [ ] **Step 3:** Write the chosen design into `docs/design/web-panel.md` (layout, states, keyboard map,
  copy) with the mockup committed under `docs/design/mockups/`. Commit on the Task 10 branch.

### Task 10: Web client

**Files:**
- Create: `web/{package.json,vite.config.ts,index.html,src/main.tsx}`, `web/src/net/session.ts`,
  `web/src/net/sdp.ts`, `web/src/state/panel.ts`, `web/src/ui/*` (per Task 9 design),
  `web/src/pages/{Join.tsx,Panel.tsx}`, `web/src/testhooks.ts` (built only when `mode === "e2e"`),
  `tests/e2e-browser/{playwright.config.ts,isolation.spec.ts,latency.spec.ts,seed.ts}`
- Modify: `services/connect/wrangler.jsonc` (assets from `web/dist`, SPA fallback)
- Test: `web/src/state/panel.test.ts`, `web/src/net/sdp.test.ts`

**Interfaces:**
- Consumes: proto TS types, Worker endpoints (Task 8), server protocol (Task 6), design doc (Task 9).
- Produces: `class ConnectSession { static join(node: string, token: string, mic: MediaStream | null): Promise<ConnectSession>; send(m: ClientMsg): void; onMessage(cb: (m: ServerMsg) => void): void; remoteAudio: MediaStream; close(): void }`;
  `function mungeOffer(sdp: string): string` (sets `ptime=10`, `minptime=10`, `useinbandfec=1`,
  `stereo=1`, `sprop-stereo=0`, `maxaveragebitrate=32000` on the Opus fmtp line; leaves everything
  else untouched); `function panelReducer(s: PanelState, e: PanelEvent): PanelState`.
- Mic constraints: `echoCancellation`, `noiseSuppression`, `autoGainControl` all `true`, mono.
- Gate 1: `sender.track.enabled` is true only while any talk key is down/latched or a call key is down.

- [ ] **Step 1: Failing unit tests:** `munge_sets_ptime_10_and_fec_and_stereo_receive`;
  `munge_leaves_non_opus_lines_untouched`; `reducer_track_enabled_only_while_keyed`;
  `reducer_latch_survives_key_up`; `reducer_no_mic_disables_talk_keys_and_sets_listen_only`
  (Review Focus 4); `reducer_config_message_removes_lost_channel_and_its_key`;
  `reducer_connection_lost_releases_all_keys`; `join_202_shows_starting_and_retries_after_retry_after_s`;
  `join_503_shows_at_capacity_no_retry_loop`; `draining_error_rejoins_through_worker_once` (Review Focus 6).
- [ ] **Step 2: Run** `npm test -w web` — fails. **Step 3: Implement** state, net, and UI per the
  Task 9 design. Join flow: `/j#<code>` (code read from `location.hash`, never sent in a URL) → name field →
  `POST /api/guest {code, name}` (`202` → "Starting",
  retry after `retry_after_s`, give up after 3 minutes; `503` → "at capacity") → mic permission
  (denied/absent → listen-only, said on screen) → `ConnectSession.join`. The `rejoin` from the `200`
  is kept in `sessionStorage` per tab, keyed by the code; every later placement for that code
  (reconnect loop, the `Draining` re-join, a reload) posts `{code, rejoin}` instead, so it never spends
  a use (a refused rejoin falls back to the name only when the person presses Join). No sign-in button yet
  (platform phase 3 dependency).
- [ ] **Step 4: Run** — passes.
- [ ] **Step 5: Failing Playwright tests** (`tests/e2e-browser`): `seed.ts` starts `wrangler dev` with
  a local D1 seeded through the admin CLI, `STATIC_NODE_URL` pointing at the local server, and
  `cargo run -p connect-server`; `testhooks.ts` (e2e mode
  only) replaces the mic with a WebAudio chirp generator and records the remote stream to PCM.
  - `isolation.spec.ts`: three browser contexts A, B, C; A latches ch1; B listens ch1; C listens ch2
    only → B's recording has ≥ 90% of bursts (via `cargo run -p chirp -- detect`), C's has 0.
  - `latency.spec.ts`: A→B 30 bursts; writes p50/p95 (network + server + browser buffers, excluding
    device I/O) to `test-results/latency.json`. Reported, not gated (spec goal 4).
  - `no_mic.spec.ts`: context without mic permission joins listen-only and hears A.
- [ ] **Step 6: Run** `npx playwright test` — passes. Add CI job `web` (unit + Playwright on
  `ubuntu-latest`). Run the a11y scan on the join and panel pages (axe via Playwright); zero serious
  violations.
- [ ] **Step 7: Commit** `feat(web): guest join and party-line panel`; PR F.

### Task 11: Cloud nodes, capacity and live proof (native only, owner yes for every deploy and AWS change)

**Files:**
- Create: `infra/node/{Dockerfile,Caddyfile,turnserver.conf,boot.sh,README.md}`,
  `crates/connect-testclient/src/bin/connect-load.rs`, `docs/latency.md`, `docs/capacity.md`

- [ ] **Step 1: Node image.** `Dockerfile` (multi-stage, `cargo build --release -p connect-server`,
  distroless runtime). `boot.sh` (runs from the launch template's user data on first boot): exchanges the
  bootstrap code at `POST /internal/nodes/bootstrap`, writes `CONNECT_NODE_ID` and the node secret to a
  root-only file, then starts the server, Caddy and coturn. `Caddyfile` terminates TLS on 443 for the
  node's own `n-<id>.connect.corevideo.io` (certificate kept on the instance disk across stop/start) and
  proxies `/ws` and `/internal/*` to `127.0.0.1:8080`. coturn on 3478 UDP/TCP and 5349 TLS with REST-API
  shared-secret credentials (the Worker adds short-lived TURN credentials to the join response:
  `{node, token, ice: RTCIceServer[]}` — extend Task 8's join tests for it in this task). `README.md`:
  EC2 `c7i.large` in `us-east-1`, launch template, security group (443/tcp, 3478/udp+tcp, 5349/tcp,
  40000/udp), how to build and roll the image.
- [ ] **Step 2: Owner steps** (ask, then wait): AWS account access and region; apply
  `infra/aws/iam-policy.json` to a Connect-only IAM user and create the launch template; the billing-alarm
  amount; a Cloudflare DNS token scoped to `connect.corevideo.io`; DNS for `connect.corevideo.io`
  (Worker); yes to deploy the Worker and to the first node launch.
- [ ] **Step 3: Measure capacity.** `connect-load` drives N listeners (and talkers at 1 in 10) against
  one node from a second EC2 instance in the same region, stepping N by 20 until tick overruns pass 0.1%
  of ticks over 2 minutes. Write the result, instance type and date into `docs/capacity.md` and set
  `capacity` with `servers settings`. If it is below 143, lower the per-show member limit to
  floor(capacity × 0.7) in `connect-proto::validate` and the Worker, in this PR (spec section 5).
- [ ] **Step 4:** Deploy; create a test show and two guest links with the admin CLI.
- [ ] **Step 5: Live proof (phase 0 done-when):**
  - Run the Playwright isolation and latency specs against production from this box (one context on
    wired, one via a phone hotspot), plus one manual check by the owner with two real browsers. Record
    p50/p95 per path in `docs/latency.md` with date, region, client types, and the words "network +
    server + browser buffers, excluding device I/O".
  - Capacity: with `max_nodes 2` and `capacity` set temporarily to 6, start two shows of 3 members and
    `guest_slots 0` each (one show fits 70% of 6, two do not) →
    the second show launches a second node; both shows pass isolation. Leave both → each node drains and
    stops after the grace period; a member who stays connected keeps their node running (check by
    leaving one session up past the grace period). Record the cold-start join time (stopped → first
    audio). Restore `capacity` to the measured value.
- [ ] **Step 6: Commit** `feat(infra): cloud nodes, measured capacity and latency`; PR H. Before saying
  "ready to test", list for the owner what does not work yet (signed-in joins, IFB, feeds, tally, the
  Servers page, native apps) and rehearse the guest-link flow end to end, including a cold start.
