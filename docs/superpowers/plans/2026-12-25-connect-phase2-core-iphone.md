# Connect Phase 2: connect-core + iPhone Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A shared Rust client core (`connect-core`) that joins a Connect show like the web panel does
(placement, WebSocket control, str0m WebRTC with TURN fallback, Opus, jitter buffer, panel state,
reconnect), bound to Swift, and a SwiftUI iPhone app on it that a crew member wears with a headset,
screen off, at the LAN latency target.

**Architecture:** `connect-core` owns everything except the audio device, the UI and OS integration:
the Worker API (guest, signed-in, app sign-in), the session (WSS + str0m peer on real-time threads,
TURN relay over UDP, TCP and TLS), the uplink encoder, the client jitter buffer and playout (ear fold,
sidetone, ring and call-signal tones), and a Rust port of the web panel reducer, so the Mac (phase 3)
and Windows (phase 4) apps reuse all of it. Control calls cross to Swift through UniFFI; the audio
hot path crosses through a four-function C ABI called from C AudioUnit callbacks, so nothing on the IO
thread allocates or locks. The iPhone app (SwiftUI, iOS 17.4+) owns the AVAudioSession and the
AudioUnit (Voice-Processing IO on the built-in speaker, plain Remote IO on headsets), background audio,
Keychain, sign-in through `ASWebAuthenticationSession` against Connect's own `/auth/signin` (Manage's
SSO is untouched), and universal links for `/j#code`.

**Tech Stack:** Rust 1.100.1 (str0m 0.26 with aws-lc-rs, `opus` 0.4, tokio, tokio-tungstenite,
reqwest, rustls + rustls-platform-verifier, rtrb, UniFFI, a sans-IO TURN client), Swift 6 / SwiftUI /
AudioToolbox / AVFAudio / AuthenticationServices / Security / Network, XcodeGen, Cloudflare Worker
(TypeScript, D1, vitest), GitHub Actions (`macos-latest`), Docker coturn (CI TURN tests).

**Spec:** `docs/superpowers/specs/2026-12-19-corevideo-connect-design.md` (sections 2, 3, 6, 7, 8,
10, 11, 12, 13 phase 2; sections 2, 6 and 8 amended 2026-12-25 on this branch). Latency evidence:
`docs/spikes/2026-12-latency-budget.md`. SSO design: `docs/superpowers/plans/2026-12-24-connect-signed-in-joins.md`
and CoreVideoPro `docs/superpowers/specs/2026-12-24-platform-sso-connect-addendum.md`.

## Global Constraints

- Everything in `CLAUDE.md` "Global constraints" holds (Opus 48 kHz; uplink mono 10 ms ~32 kbit/s,
  FEC on, DTX off; downlink stereo 10 ms ~64 kbit/s; DTLS-SRTP + WSS only, no unencrypted mode;
  channel access from show config only; talk gating twice).
- **Done when (spec 13, phase 2):** "iPhone member with headset meets latency target, keeps working
  with the screen off". **Owner 2026-12-25:** pass/fail is **75 ms p95 mouth to ear, end to end
  including the device-reported I/O latency, on wired only** (iPhone on wired Ethernet with a wired
  headset through a USB-C hub). Wi-Fi and AirPods are best effort: measured and published, never
  pass/fail.
- **Client jitter floor (owner 2026-12-25):** `JitterConfig { min_ms: 10, max_ms: 60 }` when the
  network path is wired Ethernet **and** the audio route is wired (headset jack, USB audio);
  `{ min_ms: 20, max_ms: 60 }` on Wi-Fi, cellular or Bluetooth.
- **Expected wired budget (p95, composed from the spike and iOS-reported values; checked in Task 13):**
  server path 34 + client jitter 10 + render alignment 5 + capture beyond the 10 ms frame ≤ 5 + iOS IO
  buffers 2 × 5 + USB audio device latency (reported, expected 5-10) ≈ **69-74 ms**. The gate stays 75
  end to end; if the hub's reported in + out latency exceeds 12 ms the gate is at risk and Task 13
  stops for the owner.
  **Amended 2026-12-30 (final review I3; the figures above are kept as first written):** the client
  jitter term is **20**, not 10. The WIRED floor stays 10, but a drain to 10 ms underruns on the next
  pop (the render ring's prefetch holds the last frame), so the target returns to 20 and the ruled
  steady state on the WIRED path is a 20 ms jitter target (Task 12 fix round 1). Composed the same
  way: server path 34 + client jitter **20** + render alignment 5 + capture ≤ 5 + iOS IO buffers 2 × 5
  + USB audio 5-10 ≈ **79-84 ms**, over the 75 gate on paper. The composition is conservative: the
  measured core path (`probe_e2e`, p95 45-53 ms on CI against a composed 59) already includes the 20 ms
  target, which puts the measured-basis expectation at about **65-73 ms**. The gate is unchanged (75
  p95 end to end, measured); Task 13 judges the measurement, not this sum.
- **TURN is in phase 2 (owner 2026-12-25):** the core uses every server in `Placement.ice`
  (`turn:host:3478?transport=udp`, `turn:host:3478?transport=tcp`, `turns:host:5349?transport=tcp`,
  and `turns:host:443?transport=tcp` last for a node whose image serves it (Task 3b), from
  `services/connect/src/turn.ts`) alongside direct host candidates. Media that cannot connect
  by any of them within one 10 s connect window stops with `StopReason::MediaBlocked` (no retry storm).
- **Apple platforms (owner 2026-12-25):** iOS 17.4+; macOS slices Apple Silicon only (phase 3 Mac is
  Apple Silicon only).
- Owner 2026-12-25: builds run on GitHub macOS runners (compile + tests, unsigned:
  `CODE_SIGNING_ALLOWED=NO`); the owner validates and signs on their own Mac with their Apple
  developer account (direct install and/or TestFlight). **No signing key, certificate, provisioning
  profile or Apple ID ever goes into CI or the repo.** The Team ID `42394L3353` (owner's account, public:
  it is in the AASA file) is committed: `DEVELOPMENT_TEAM = 42394L3353` in
  `apple/ConnectiPhone/Config/Base.xcconfig` and `APPLE_APP_ID = "42394L3353.io.corevideo.connect"` in
  `wrangler.jsonc`. The git-ignored `Local.xcconfig` holds only per-Mac overrides (associated-domain
  developer mode).
- **CI rule (owner 2026-12-25):** one narrow **required** job, `iPhone app compiles` (macos-latest):
  `cargo build -p connect-core --target aarch64-apple-ios` and `--target aarch64-apple-ios-sim`,
  `swift build` of `apple/ConnectKit`, and (from Task 9) `xcodebuild build -destination
  generic/platform=iOS CODE_SIGNING_ALLOWED=NO`. It runs only when the change touches `apple/**`,
  `crates/connect-core/**` or a crate it depends on (`connect-rt`, `connect-proto`, `chirp`),
  `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml` or `ci.yml`; otherwise it is skipped (a skipped
  required job passes). Everything else on macOS (the Rust matrix leg, audio e2e, simulator unit and UI
  tests, Swift FFI e2e) stays advisory. ubuntu, windows, worker and web keep gating.
- **iPad (owner 2026-12-26): one app, two layouts.** The iPhone app is universal
  (`TARGETED_DEVICE_FAMILY = 1,2`, one bundle `io.corevideo.connect`) with a dedicated iPad layout in
  landscape and portrait beside the iPhone layout; same core, panel model, sign-in and audio engine,
  only the views differ (`horizontalSizeClass == .regular` picks the iPad layout). Approved mockup:
  https://claude.ai/artifact/M3KfWcKX3aXcpMyH6X564d (spec 8).
- Phase 3 (Mac app) is a separate plan. `connect-core`, the XCFramework and `ConnectKit` carry a
  `macos-arm64` slice so it reuses them; no Mac UI here.
- Real-time rules (merged PR #30, server PR #19): no timed socket reads on any platform (one blocking
  reader thread per socket or TCP stream, no `SO_RCVTIMEO`); network, socket-reader, uplink and
  playout threads at real-time priority (Apple: Mach time-constraint policy; Windows: time critical);
  the device IO callbacks never allocate, lock, log or call Swift; listener callbacks to Swift never
  run on a real-time thread.
- Sign-in never weakens the SSO design: Manage's client `connect` and its one redirect URI
  `https://connect.corevideo.io/auth/callback` are unchanged; the SSO grant and person tokens never
  leave the Connect Worker; the app holds only a Connect app session (256-bit, same 12 h idle /
  7 day absolute life as a web session). An app sign-in never touches a web session on the same
  browser. No Manage change is needed.
- Never on air: sign-out, session expiry, Manage outage, app backgrounding or a route change never
  disconnects a connected member; a route change or interruption releases every talk key (the member
  never transmits on a route they did not pick).
- No explanatory UI copy (owner rule): labels, values, actions, status only. iOS permission strings
  are one short line each. UI in Direction A on an owner-approved mockup (spec 7 "Panel layout");
  every UI task loads `impeccable` and ends with the comms-domain check.
- Merge as we go: each task is one PR from fresh `origin/main`, merged before the next starts. Keep
  `CLAUDE.md` and `README.md` current in the same PR. Commit attribution:
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Production deploys need the owner's yes.

## Decisions (calls; one rejected alternative per line)

| # | Decision | Rejected |
|---|---|---|
| 1 | `connect-core` in Rust (spec 8), reusing str0m 0.26 (aws-lc-rs), the `opus` crate (bundled libopus, as chirp and the test client) and `connect-proto` | Pure Swift core (Windows would need a second core); libwebrtc (≈20 MB, its own threads and jitter buffer, no control over the 10 ms grid) |
| 2 | UniFFI (proc-macro, version pinned exactly in `[workspace.dependencies]`, `uniffi-bindgen` built from the same crate) for control; a 4-function C ABI (`cc_audio_*`) for the audio hot path, called from C callbacks | UniFFI on the IO thread (RustBuffer allocation, panic-catch shims per call); a C ABI for everything (hand-written Swift wrappers; spec names UniFFI) |
| 3 | **TURN client:** `turn-client-proto` (librice project, sans-IO, UDP/TCP/TLS) pinned exactly, driven from the core's own `cc-net` thread like str0m; the allocation's relayed address is a str0m relayed candidate; outbound str0m transmits from it are wrapped as ChannelData (Send indication before the bind); inbound ChannelData/Data is fed back as a `Receive` to the relayed address. TLS is rustls with the core's platform-verifier config. If at execution the crate lacks RFC 8656 long-term credentials, ChannelBind or a caller-supplied rustls config, the same `TurnAlloc` interface is implemented in-house over `stun-proto` (same project) and the PR says so | webrtc-rs `turn` (async `Conn` model and its own STUN/DTLS stack beside str0m's; UDP-centred client); TURN through Apple `NWConnection` (Windows would need its own); libwebrtc |
| 4 | Audio device in Swift + C: one AudioUnit, **Voice-Processing IO only when the output is the built-in receiver or speaker**, plain Remote IO on every headset route; 48 kHz float, preferred IO buffer 5 ms | VPIO on every route (processing delay, ducks other audio where no echo path exists); AVAudioEngine (extra graph latency, IO block not real-time-safe in Swift) |
| 5 | Decode on the `cc-playout` thread from an encoded-packet jitter buffer (FEC from the next packet, PLC otherwise); the render callback only copies from a PCM ring and adds sidetone | Decode in the render callback (Opus PLC/FEC on the IO thread); fixed 20 ms buffer like the test client (no growth on Wi-Fi) |
| 6 | Jitter target starts at `min_ms` (10 wired / 20 otherwise), +10 ms per underrun to 60, −10 ms after 2 s without one by dropping one quiet frame (< −50 dBFS) | Time-stretching (codec-quality risk for 10 ms of gain); NetEq port (size) |
| 7 | Real-time threads use the Mach time-constraint policy only. Joining the IO unit's `os_workgroup` (`kAudioOutputUnitProperty_OSWorkgroup`) is a follow-up taken only if Task 13 shows render underruns (`ProbeReport.underruns > 0` in a 300 s wired run): our threads are woken by, not run inside, the IO cycle | Workgroup join now (iOS-only API surface across the FFI for an unmeasured gain) |
| 8 | One rustls provider (aws-lc-rs) process-wide; TLS verified by `rustls-platform-verifier` (iOS trust store: user-installed roots for the LAN lab, enterprise roots) | webpki-roots (ignores roots the owner installs; breaks the lab and managed networks) |
| 9 | Minimum **iOS 17.4**: `ASWebAuthenticationSession.Callback.https` (callback bound to the associated domain, not a hijackable URL scheme) | iOS 17.0 with a custom URL scheme (any app can register it) |
| 10 | App sign-in = Connect's own `/auth/signin?app=1&app_challenge&app_state` in `ASWebAuthenticationSession` (non-ephemeral, so a Safari Manage session signs in with one tap); Connect redeems with Manage exactly as for the web, then 303s to `/app/signed-in?code&state` with a 60 s single-use **app code** the app exchanges with its PKCE verifier at `POST /api/app/token` for an app session; the app branch never reads, ends or revokes a web session | Register a native client in Manage (needs a public token endpoint the addendum rejected; the grant would leave Workers); device-code flow (extra screen and typing) |
| 11 | App session in Keychain, `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` (reconnect works while locked; never synced or backed up); sent as `Authorization: ConnectApp <id>`; a guest `rejoin` per code in Keychain too | UserDefaults (plaintext in backups); `WhenUnlocked` (reconnect with the screen off fails) |
| 12 | Guest links: universal link `https://connect.corevideo.io/j#code` (AASA served by the Worker from `APPLE_APP_ID`), plus paste; Debug builds also accept any `https` origin (LAN lab) | Custom scheme links (not shareable, hijackable) |
| 13 | Background: `UIBackgroundModes = audio`, session `.playAndRecord`, options `[.allowBluetoothHFP (named .allowBluetooth before the iOS 26 SDK; same bit — use whichever the CI Xcode SDK has without a deprecation warning), .defaultToSpeaker]`, the unit runs the whole show (silence keeps the app alive) | `.mixWithOthers` (a second call app interrupts us anyway); CallKit (phone-call UI for a party line); A2DP (phone mic while earbuds play) |
| 14 | **Out of phase 2:** iOS Push-to-Talk framework, lock-screen talk, APNs paging (spec 8), feed publishing from the phone, the Mac/Windows low-latency mode. Latched keys stay latched with the screen off; listen always works | PushToTalk framework now (half-duplex, push-woken; conflicts with an always-connected full-duplex listen) |
| 15 | Panel model = Rust port of `web/src/state/panel.ts` (`panel.rs`), held in step by a parity fixture generated from the TS reducer (outbound, tx and the serialized state after every event) | Re-implement the panel in Swift (three panel models by phase 4) |
| 16 | `AudioPipe` is owned by `ConnectClient` for its whole life and moved into each `Session`: `Session::join(.., pipe) -> Result<Session, (JoinError, AudioPipe)>`, `Session::close(self) -> AudioPipe`; the device ends (`AudioPort`) never change across reconnects or route rebuilds | `Arc<Mutex<..>>` pipe (a lock on the uplink/playout path) |
| 17 | **Latency model (named as a model, as the spike):** the core's probe mode swaps the mic for the chirp probe and records its own output; capture/render times are AudioTimeStamp host times corrected by `AVAudioSession.inputLatency`/`outputLatency` (device-reported, not acoustic), mapped to the node's clock with `Ping`/`Pong` (`server_t`); `connect-probe` on the owner's wired Mac is the far end (no device I/O); `connect-probe pair` gives each direction's p50/p95 | Acoustic loop rig (hardware the owner lacks); a reflector (adds a second server path to every sample) |
| 18 | LAN lab on the owner's Mac (`tools/lan-lab/`): wrangler dev + dev harness + devnode on loopback behind Caddy `tls internal` on `<mac>.local`, Caddy's root installed on the iPhone | Plain `ws://` on the LAN (breaks "no unencrypted mode"); waiting for the phase 5 box |
| 19 | Xcode project generated by XcodeGen from `project.yml`, the `.xcodeproj` committed (owner opens it with Xcode only); CI regenerates and fails on a diff | Hand-kept `.xcodeproj` (unreviewable diffs); SwiftPM-only app (no iOS app target) |
| 20 | Test rig for the gate (owner, USB-C iPhone): a **USB-C hub with Gigabit Ethernet (RTL8153 or AX88179 chip), USB-C power pass-through and a downstream USB-C data port**, with **Apple's USB-C to 3.5 mm Headphone Jack Adapter** in that port (USB audio class) and a wired TRRS headset; Lightning iPhone: Apple Lightning to USB 3 Camera Adapter + a USB hub with Ethernet and a USB headset | A hub's own 3.5 mm jack (its USB audio codec latency varies per model and is undocumented) |

## Review Focus

1. **Microphone permission denied** (or revoked in Settings mid-show). The member joins listen-only,
   talk keys disabled, still hears (web `no_mic`). Test in Task 9 (`MicDeniedJoinsListenOnly`).
2. **Headset unplugged or Bluetooth drops while a key is latched.** Every key releases, the route
   moves to the speaker with VPIO, the jitter floor goes back to 20, nothing is transmitted until the
   next press. Tests in Task 9 (`RoutePolicyTests`, `testRebuildKeepsAudioPort`) and Task 4
   (`route_lost_releases_every_key`).
3. **Phone call while locked.** Keys release at `.began`; at `.ended` the unit restarts in the
   background when iOS allows it; when reactivation is refused in the background (known iOS limit),
   the state is `resumeNeeded`, retried automatically on foreground and otherwise shown as "Resume".
   Tests in Task 9 (`InterruptionTests`), Task 6 (`audio_interrupted_during_reconnecting`); owner
   check in Task 9.
4. **Network change bursts with the screen off** (Wi-Fi to cellular, Wi-Fi sleep, several path
   changes in a second). One rejoin within 3 s, keys dropped, listen levels restored, jitter floor
   follows the new path. Tests in Task 6 (`network_change_rejoins_and_restores_listens`,
   `network_change_burst_rejoins_once`).
5. **UDP blocked** (venue or hotel network). Media connects through TURN TCP or TLS 5349; with every
   path blocked the member sees `MediaBlocked` within 11 s, never a retry loop. Tests in Task 3
   (`tls_only_when_udp_blocked`, `media_connect_timeout_stops_fast`).
6. **Keyed implies frames flowing** (from Task 2 review). The node removes a keyed session that
   sends no audio for 3 s, so the core must never stay keyed while its capture stalls: every route
   rebuild, interruption or device restart releases all keys first (Task 4 `route_lost_releases_every_key`,
   Task 9 `InterruptionTests` and the route-change rebuild), and nothing re-keys until the next press.

---

## File structure

```
crates/connect-rt/                      real-time thread policy + absolute-deadline sleep (core + test client)
crates/connect-core/                    the shared native client core (lib: rlib + staticlib)
  src/lib.rs                            uniffi::setup_scaffolding!(), module wiring
  src/audio/{mod,ffi,codec,jitter,playout,ear,tones,softdev}.rs
  src/net/peer.rs                       str0m peer: offer, answer, host + relayed candidates
  src/net/threads.rs                    socket-reader, net, uplink, playout threads (real-time)
  src/net/turn.rs                       TurnAlloc over UDP / TCP / TLS, ChannelData wrap/unwrap, refreshes
  src/net/control.rs                    WSS control: Hello/Welcome, reader task, pings
  src/net/clock.rs                      NodeClock (Pong -> node-clock offset, min-RTT filter)
  src/session.rs                        Session: one join (control + media + audio), close reasons
  src/panel/{mod,snapshot}.rs           port of panel.ts; UniFFI snapshot records
  src/api.rs                            Worker client: place_guest, place_signed_in, fetch_me, redeem_app_code, sign_out
  src/client.rs                         ConnectClient (UniFFI object), ClientListener, ClientState, reconnect loop
  src/probe.rs                          probe mode: ProbeReport, pairing
  src/bin/{connect-probe,uniffi-bindgen}.rs
  examples/core-testnode.rs             in-process node + guest endpoint for the Swift FFI e2e (dev only)
  tests/{audio,session_e2e,turn_e2e,panel,api,client_e2e,probe_e2e}.rs
crates/connect-server/tests/e2e.rs      + downlink_is_continuous_in_silence
tests/fixtures/panel-parity.json        event scripts + expected outbound/tx/state from the TS reducer
tests/latency-budget.toml               + core_path_p95_ms
web/src/state/parity.test.ts            writes/checks the parity fixture
services/connect/
  migrations/0009_app_sessions.sql      web_logins.app, web_sessions.kind, app_codes (0008 went to Task 3b)
  src/web/{app,aasa}.ts, test/{appAuth,aasa}.test.ts
apple/
  scripts/build-core.sh                 cargo builds -> build/ConnectCoreFFI.xcframework + generated Swift
  ConnectKit/Package.swift              ConnectCoreFFI (binary), ConnectCore (bindings), ConnectAudioC (C callbacks), ConnectKit
  ConnectKit/Sources/ConnectAudioC/     io_callbacks.c, include/connect_audio.h
  ConnectKit/Sources/ConnectKit/        PanelStore, AudioRoutePolicy, LinkPolicy, KeychainStore, AppSignIn
  ConnectKit/Tests/ConnectKitTests/
  ConnectiPhone/project.yml + ConnectiPhone.xcodeproj (generated, committed)
  ConnectiPhone/Config/{Base.xcconfig,Local.xcconfig.example}
  ConnectiPhone/Sources/{App,Audio,Views,Probe}/, Info.plist, ConnectiPhone.entitlements, PrivacyInfo.xcprivacy, UITests/
tools/lan-lab/                          lan-lab.sh, Caddyfile.tmpl, seed.ts, README.md (owner's Mac only)
docs/apple/iphone-build-sign-install.md owner-facing step by step
docs/design/iphone-panel.md, docs/design/mockups/iphone-*.html|png
docs/proof/2026-12-iphone-latency.md    acceptance numbers
.github/workflows/ci.yml                + jobs `core turn` (ubuntu, gating), `changes`, `iPhone app compiles` (required), `apple` (advisory)
```

## Shared interfaces (referenced by tasks)

**C audio ABI** (`apple/ConnectKit/Sources/ConnectAudioC/include/connect_audio.h`, implemented in
`crates/connect-core/src/audio/ffi.rs`). Wait-free, allocation-free, any frame count from 1 to 4096,
never panic across the boundary (an internal fault writes silence and counts it):

```c
typedef struct CcAudio CcAudio;              // owned by Rust; valid while the AudioPort lives
void cc_audio_capture(CcAudio *a, const float *mono, uint32_t frames, uint64_t first_sample_host_ns);
void cc_audio_render(CcAudio *a, float *interleaved_lr, uint32_t frames, uint64_t first_sample_host_ns);
void cc_audio_set_latency(CcAudio *a, uint32_t input_ns, uint32_t output_ns, uint32_t io_buffer_ns);
void cc_audio_set_route(CcAudio *a, uint32_t route);   // CC_ROUTE_HEADSET=0, CC_ROUTE_SPEAKER=1, CC_ROUTE_BLUETOOTH=2
```

**UniFFI surface** (`client.rs`, `api.rs`, `panel/snapshot.rs`, `probe.rs`):

```rust
#[derive(uniffi::Object)] pub struct ConnectClient;
#[uniffi::export] impl ConnectClient {
    #[uniffi::constructor] pub fn new(origin: String, listener: Arc<dyn ClientListener>) -> Arc<Self>;
    pub fn join_guest(&self, code: String, name: String, rejoin: Option<String>);
    pub fn join_signed_in(&self, app_session: String, show: String);
    pub fn input(&self, e: PanelInput);                 // UI events; `at` is taken inside
    pub fn set_ear(&self, ear: Ear);
    pub fn set_sidetone_db(&self, db: Option<f32>);    // None = off; applied on headset routes only
    pub fn set_mic(&self, available: bool);            // false = listen-only
    pub fn set_network(&self, kind: NetworkKind);      // also counts as a network change
    pub fn network_changed(&self);                     // debounced 1 s; ignored while Reconnecting
    pub fn audio_interrupted(&self, began: bool);
    pub fn route_changed(&self, route: Route, lost_previous: bool);
    pub fn audio_port(&self) -> Arc<AudioPort>;        // the same object for the client's whole life
    pub fn probe_start(&self, talk_channel: Option<u16>);
    pub fn probe_stop(&self) -> Option<ProbeReport>;
    pub fn leave(&self);
}
#[uniffi::export(with_foreign)] pub trait ClientListener: Send + Sync {
    fn on_state(&self, state: ClientState);
    fn on_panel(&self, panel: PanelSnapshot);          // coalesced, at most every 33 ms
    fn on_rejoin(&self, code: String, rejoin: String); // store in Keychain
}
#[derive(uniffi::Object)] pub struct AudioPort;      // raw() -> u64 = *mut CcAudio
#[derive(uniffi::Enum)] pub enum Ear { Both, Left, Right }
#[derive(uniffi::Enum)] pub enum Route { Headset, Speaker, Bluetooth }
#[derive(uniffi::Enum)] pub enum NetworkKind { Wired, WiFi, Cellular, Other }
#[derive(uniffi::Enum)] pub enum ClientState {
    Placing, Starting { retry_after_s: u32 }, Connecting, Live { path: MediaPath },
    Reconnecting { attempt: u32 }, Stopped { reason: StopReason },
}
#[derive(uniffi::Enum)] pub enum MediaPath { Direct, RelayUdp, RelayTcp, RelayTls }
#[derive(uniffi::Enum)] pub enum StopReason {
    Left, SignedOut, NotOnShow, NotOpen, AtCapacity, LinkInvalid, UpdateRequired, ServerError,
    GaveUp, MediaBlocked,
}
pub async fn redeem_app_code(origin: String, code: String, verifier: String) -> Result<AppSession, AccountError>;
pub async fn fetch_me(origin: String, app_session: String) -> Result<Me, AccountError>;
pub async fn sign_out(origin: String, app_session: String) -> Result<(), AccountError>;
#[derive(uniffi::Record)] pub struct AppSession { pub session: String, pub person_name: String, pub expires_at: u64 }
#[derive(uniffi::Error)] pub enum AccountError { SignedOut, InvalidCode, Unavailable, Network }
// Me / MeShow mirror web/src/net/me.ts (shows with name, org name when multi_org, live, joinable, starts_at).
```

**Session** (`session.rs`; Task 2, used by Tasks 3, 6, 12):

```rust
pub fn join(node_ws: &Url, token: &str, ice: &[IceServer], opts: &MediaOptions, pipe: AudioPipe,
            events: Sender<SessionEvent>) -> Result<Session, (JoinError, AudioPipe)>;
pub fn close(self) -> AudioPipe;
pub struct MediaOptions { pub jitter: JitterConfig, pub connect_window: Duration /* 10 s */,
                          #[doc(hidden)] pub test: TestNet /* RelayOnly, BlockUdp, BlockAll; default None */ }
pub enum JoinError { Refused(ErrorCode), MediaTimeout, Network(String) }
pub enum SessionEvent { Msg(ServerMsg), Closed(CloseReason) }
pub enum CloseReason { WsClosed, MediaLost }
```

**Worker app endpoints** (Task 5; all `no-store`, `no-referrer`, `AUTH_LIMIT` per IP):

| Route | Request | Answer |
|---|---|---|
| `GET /auth/signin?app=1&app_challenge=C&app_state=S[&provider=]` | C, S: exactly 43 chars `[A-Za-z0-9_-]` | as today (302 to Manage), login row carries `{C,S}`; without `app` = the web flow, byte for byte |
| `GET /auth/callback` (app login) | unchanged checks | 303 `/app/signed-in?code=<256-bit>&state=S`; failure 303 `/app/signed-in?error=failed&state=S`; never loads, ends or revokes a web session; sets no session cookie |
| `POST /api/app/token` | `{code, verifier}`; verifier = 43 base64url chars (32 random bytes), code the 43-char app code | 200 `{session, person:{id,name}, expires_at}`; 400 `invalid_grant` |
| `GET /api/me`, `POST /api/join {show}` | `Authorization: ConnectApp <session>` | as the session path, no Origin check, `kind='app'` rows only, `last_seen_at` touched as for web |
| `POST /api/app/signout` | `Authorization: ConnectApp <session>` | 204 always; grant revoked best effort |
| `GET /app/signed-in` | — | 200 minimal static page (title "Connect", no script, never echoes the query) |
| `GET /.well-known/apple-app-site-association` | — | JSON (below); 404 when `APPLE_APP_ID` is empty |

```json
{"applinks":{"details":[{"appIDs":["<APPLE_APP_ID>"],"components":[{"/":"/j","#":"?*"}]}]},
 "webcredentials":{"apps":["<APPLE_APP_ID>"]}}
```

---

### Task 1: connect-rt and the connect-core audio path

**Files:**
- Create: `crates/connect-rt/{Cargo.toml,src/lib.rs}`, `crates/connect-core/{Cargo.toml,src/lib.rs,src/audio/*.rs}`, `crates/connect-core/tests/audio.rs`
- Modify: `Cargo.toml` (members, workspace deps `rtrb`, `uniffi`), `crates/connect-testclient/src/lib.rs` (use `connect_rt`, delete its `realtime_thread`/`sleep_until`), `CLAUDE.md` (Documents: this plan; Layout), `README.md`

**Interfaces:**
- Produces: `connect_rt::realtime_thread() -> bool` (true when applied; `#[cfg(target_vendor = "apple")]` covers iOS), `connect_rt::sleep_until(deadline: Instant, spin_us: u64)`.
- Produces: `audio::{RATE = 48_000, FRAME = 480}`; `AudioPipe::new(cfg: JitterConfig) -> (AudioPipe, CaptureEnd, RenderEnd)`; `AudioPipe::set_jitter(&mut self, cfg: JitterConfig)`; `AudioPipe::reset(&mut self)` (clears rings and jitter, used between sessions); `CaptureEnd::push(&mut self, mono: &[f32], first_sample_host_ns: u64)`; `RenderEnd::pull(&mut self, lr: &mut [f32], first_sample_host_ns: u64)`; `AudioPipe::take_frame(&mut self) -> Option<CapturedFrame { pcm: [f32; 480], host_ns: u64 }>`; capture unparks the registered uplink thread per 480 samples.
- Produces: `UpEncoder::new()`, `encode(&mut self, pcm: &[f32; 480], out: &mut [u8]) -> usize`; `DownDecoder::new()`, `decode(&mut self, payload: Option<&[u8]>, fec: bool, out: &mut [f32; 960]) -> usize`.
- Produces: `JitterConfig { min_ms: u32, max_ms: u32 }` with `JitterConfig::WIRED = {10, 60}`, `JitterConfig::DEFAULT = {20, 60}`; `Jitter::push(&mut self, seq: u16, rtp_ts: u32, payload: &[u8])` (extends seq and timestamp across wrap internally), `Jitter::pop(&mut self) -> Pop` with `enum Pop<'a> { Frame(&'a [u8]), Lost { next: Option<&'a [u8]> }, Empty }`, `target_ms()`, `underruns()`.
- Produces: `Playout::fill(&mut self, ring: &mut rtrb::Producer<f32>)` (the jitter holds `target_ms` of packets and the ring at least one device period, the largest render callback of the last ~1 s and at least 5 ms: `target_ms` + one period = `target_ms + 5 ms` at a 5 ms IO buffer; amended in Task 1); `EarFold::{set, apply}`; `Tones::{ring, signal, mix}`; `SoftDevice::start(capture, render, period_frames: u32, source: Box<dyn FnMut(&mut [f32]) + Send>) -> SoftDevice` (real-time thread, absolute deadlines, records what it rendered with times).
- Produces: the four `cc_audio_*` functions.

- [ ] **Step 1: Write the failing tests** in `crates/connect-core/tests/audio.rs`:
  - `encoder_settings_match_spec`: mono, 48000, 32000 bit/s, VOIP, inband FEC 1, packet loss 5, DTX 0; every packet of 1 s of probe has `opus_packet_get_samples_per_frame == 480`.
  - `jitter_starts_at_min_and_grows_on_underrun`: with `DEFAULT` target 20, an empty pop → 30; three more → 60 and no higher; with `WIRED` it starts at 10.
  - `jitter_drains_only_quiet_frames`: at 40 after 2 s of loud frames the depth stays; a frame under −50 dBFS is dropped and target becomes 30; never below `min_ms`.
  - `jitter_skips_padding_sequence_numbers`: seq 10, 11 (empty payload), 12 with RTP time continuing from 10 → `Frame, Frame`.
  - `jitter_reports_lost_with_next_for_fec`: seq 10, 12 → `Frame`, `Lost { next: Some(12) }`, `Frame`.
  - `jitter_survives_seq_and_timestamp_wrap`: seq 65534, 65535, 0, 1 with RTP time wrapping past `u32::MAX` → four `Frame`s in order, no `Lost`.
  - `ear_left_folds_mono_into_left`: L=0.5 R=0.1 after the 480-sample ramp → L=0.3, R=0.0; Right mirrors; Both is identity; the ramp is linear over exactly 480 samples.
  - `tones_match_web`: ring = 1046.5 Hz at 0 s and 1318.5 Hz at 0.18 s, 0.14 s each, peak 0.18, every 2 s; signal = 3 × 1760 Hz, 0.07 s, gaps 0.06 s, peak 0.16; linear ramps 10 ms on the ring and 8 ms on the signal, as `web/src/ui/ring.ts` and `signal.ts` (amended in Task 1); tones pass through `EarFold`.
  - `sidetone_only_on_headset_routes`: route SPEAKER with sidetone −12 dB → no capture energy in the render output; HEADSET → capture at −12 dB ± 0.1 within one callback.
  - `odd_frame_counts_capture_and_render`: callbacks of 256, 1024 and 441 frames for 10 s each → uplink frames are exactly 480 samples with no gap or repeat (sample counter source), render output continuous (no discontinuity above the source's step), 0 underruns after warm-up.
  - `render_callback_never_allocates`: counting allocator, 10 s of `cc_audio_capture` + `cc_audio_render` at 240 frames → 0 allocations on the calling thread.
  - `softdevice_plays_through_playout`: `SoftDevice` in lockstep (`SoftDevice::lockstep`/`step`, device clock only; amended in Task 1) at 240 frames on a `Jitter` fed 2 s of encoded probe → `chirp::detect_onsets` finds every burst.
- [ ] **Step 2: Run** `cargo test -p connect-core --test audio` — FAIL (crate missing).
- [ ] **Step 3: Implement** `connect-rt` (moved code, unchanged behaviour), then `connect-core` `audio/*`. Rings are `rtrb` SPSC (capture mono 200 ms, render stereo 200 ms, sidetone 20 ms). `cc_audio_render` copies from the render ring, writes silence on underrun (counted), adds sidetone, unparks `cc-playout`. `crate-type = ["lib", "staticlib"]`. Workspace adds `rtrb` and `uniffi` (exact versions).
- [ ] **Step 4: Run** `cargo test -p connect-core --test audio && cargo test -p connect-testclient && cargo clippy --workspace --all-targets -- -D warnings` — PASS.
- [ ] **Step 5: Commit** `feat(core): connect-rt and the connect-core audio path`.

### Task 2: connect-core session over the real node

**Files:**
- Create: `crates/connect-core/src/net/{peer,threads,control,clock}.rs`, `src/session.rs`, `tests/session_e2e.rs`
- Modify: `crates/connect-core/Cargo.toml` (str0m, tokio, tokio-tungstenite, rustls, rustls-platform-verifier, if-addrs; dev: connect-server, connect-testclient, chirp), `crates/connect-server/tests/e2e.rs`, `tests/latency-budget.toml`, `CLAUDE.md`

**Interfaces:**
- Consumes: Task 1 audio types, `connect_rt`.
- Produces: `Session` (Shared interfaces); `NodeClock::on_pong(&mut self, t_sent_ms: f64, server_t: f64, t_recv_ms: f64)`, `to_node_ms(&self, host: Instant) -> Option<f64>`, `rtt_ms(&self) -> Option<f64>` (minimum-RTT pong of the last 10 s; pings every 2 s).
- Produces: `latency-budget.toml` `core_path_p95_ms = 60` (server path gate 44 + wired jitter floor 10 + one 5 ms IO period, rounded up), measured with `JitterConfig::WIRED`.

- [ ] **Step 1: Write the node precondition test** in `crates/connect-server/tests/e2e.rs`: `downlink_is_continuous_in_silence`: a listener on a show where nobody talks for 10 s receives a downlink RTP packet for every 10 ms of RTP time (no gap, no DTX). Run it. **If it fails, stop:** `MediaLost` (below) must then be built on DTLS/STUN consent instead, and the plan is amended before going on.
- [ ] **Step 2: Write the failing tests** in `tests/session_e2e.rs` (node from `connect_server::run_for_test`, shows and tokens from `#[path = "../../connect-server/tests/common/mod.rs"] mod common;`, two channels; core listeners use `SoftDevice` at 240 frames):
  - `core_hears_testclient_on_its_channel`: test client latches 1, probe 30 s; core on 1 detects ≥ 90%.
  - `core_isolated_from_other_channel`: core on 2 only: zero detections and render RMS < −60 dBFS while the talker is on 1; positive control on 2 heard.
  - `core_sends_nothing_without_key`: `set_tx(false)` for 5 s → node `Stats` count 0 audio packets from the session; `set_tx(true)` → heard on its channel.
  - `core_path_latency_within_budget`: 60 bursts, talker phase swept; emit = test client capture time of the onset; receive = the core `SoftDevice` render time of the onset sample; prints p50/p95; p95 ≤ `core_path_p95_ms`.
  - `uplink_loss_survives`: 5% seeded uplink loss → ≥ 90% detected.
  - `node_clock_offset_is_small_on_loopback`: after 3 pongs `|to_node_ms(now) − node now_ms| < 2`.
  - `socket_reader_has_no_timeout`: the reader socket's `read_timeout()` is `None`.
  - `close_reasons_and_pipe_returned`: node shutdown → `Closed(WsClosed)`; downlink dropped for 3 s → `Closed(MediaLost)`; bad token → `Err((Refused(BadToken), pipe))` and the returned pipe joins again successfully; `close()` returns the pipe.
- [ ] **Step 3: Run** `cargo test -p connect-core --test session_e2e -- --show-output` — FAIL.
- [ ] **Step 4: Implement.** `peer.rs`: one `SendRecv` audio m-line, UDP socket bound `0.0.0.0:0`, host candidates from `if-addrs` (IPv4 non-loopback; loopback only for a loopback node). `threads.rs` mirrors the test client: `cc-sock-rx` (blocking `recv_from`, no timeout) → channel → `cc-net` (owns `Rtc`, woken by a 1-byte waker datagram); `cc-uplink` (unparked by capture) encodes while tx is on; `cc-playout` fills the render ring. Each calls `connect_rt::realtime_thread()` first. `control.rs`: tokio-tungstenite over rustls (aws-lc-rs, `rustls-platform-verifier`), reader reads the whole time, `Ping` every 2 s. `MediaLost` = no downlink RTP for 3 s after connect (valid because of Step 1).
- [ ] **Step 5: Run** — PASS on ubuntu, windows (gating) and macOS (advisory); p50/p95 in the PR description.
- [ ] **Step 6: Commit** `feat(core): session over WSS + str0m with real-time threads`; `CLAUDE.md` gets the session, the thread list and the new budget key.

### Task 3: TURN relay in the core (UDP, TCP, TLS 5349) and fast media failure

**Files:**
- Create: `crates/connect-core/src/net/turn.rs`, `crates/connect-core/tests/turn_e2e.rs`, `crates/connect-core/tests/turn/coturn.conf.tmpl`
- Modify: `crates/connect-core/src/net/{peer,threads}.rs`, `src/session.rs`, `crates/connect-core/Cargo.toml` (`turn-client-proto` exact pin, `rcgen` dev-dep), `.github/workflows/ci.yml` (job `core turn`, ubuntu, gating), `CLAUDE.md`

**Interfaces:**
- Consumes: `Placement.ice` (`IceServer { urls, username, credential }`, URLs as in `services/connect/src/turn.ts`), Task 2 `Session`/`MediaOptions`.
- Produces: `TurnAlloc::start(server: &TurnUrl, user: &str, pass: &str, tls: Arc<rustls::ClientConfig>) -> TurnAlloc`; `TurnAlloc::relayed(&self) -> Option<SocketAddr>`; `TurnAlloc::wrap(&mut self, to: SocketAddr, data: &[u8]) -> Transmit`; `TurnAlloc::unwrap(&mut self, bytes: &[u8]) -> Option<(SocketAddr, Vec<u8>)>`; `TurnAlloc::poll_timeout`/`handle_timeout` (Refresh at lifetime − 60 s, CreatePermission every 240 s, ChannelBind every 540 s); `TurnUrl::parse(&str) -> Option<TurnUrl { host, port, transport: Udp | Tcp | Tls }>`. TCP and TLS streams are read by a dedicated blocking reader thread each (raw bytes to `cc-net`, which owns the rustls `ClientConnection` and the framing); UDP TURN shares the media socket reader.
- Produces: `ClientState::Live { path }` reports the nominated pair's `MediaPath`; `JoinError::MediaTimeout` after one `connect_window` (10 s) in which direct, relay UDP, relay TCP and relay TLS were all tried in parallel.

- [ ] **Step 1: Write the failing tests.** Unit (`turn.rs`): `parses_the_worker_ice_urls` (the three `turn.ts` URLs → Udp 3478, Tcp 3478, Tls 5349), `channeldata_round_trip_with_padding_on_streams`, `refresh_schedule_follows_lifetime`. `tests/turn_e2e.rs` (run when `CONNECT_TURN_TEST=1`; coturn from `infra/node/images.env` `COTURN_IMAGE`, `--network host`, config from the template: `use-auth-secret`, `static-auth-secret`, `listening-port=3478`, `tls-listening-port=5349` with an rcgen certificate the test trusts through a `#[cfg(feature = "test-roots")]` extra root, `allow-loopback-peers`, `allowed-peer-ip=127.0.0.1`; credentials minted as `turn.ts` mints them):
  - `relay_only_join_hears_and_is_heard` (`TestNet::RelayOnly`): Live with `RelayUdp`; ≥ 90% detection both ways with a test client.
  - `tcp_relay_when_udp_turn_blocked`: UDP to the TURN port dropped → `RelayTcp`.
  - `tls_only_when_udp_blocked` (`TestNet::BlockUdp`: every UDP send dropped) → `RelayTls`, ≥ 90% detection, `core_path` p95 printed (not gated).
  - `media_connect_timeout_stops_fast` (`TestNet::BlockAll`) → `Err(MediaTimeout)` between 10 and 11 s after `Welcome`, and the client (Task 6) maps it to `Stopped{MediaBlocked}` with no further placement (asserted there).
  - `relay_allocation_survives_refresh`: TURN lifetime set to 600 s in the template; a 660 s relay-only session keeps hearing across the refresh (amended in Task 3: `turn-client-proto` ignores a Refresh answer under its 600 s minimum lifetime, so 120 s / 150 s cannot cross a refresh).
- [ ] **Step 2: Run** `CONNECT_TURN_TEST=1 cargo test -p connect-core --features test-roots --test turn_e2e` — FAIL.
- [ ] **Step 3: Implement.** First check the pinned `turn-client-proto` against decision 3's three requirements and record the outcome in the PR; then `turn.rs`, relayed candidates in `peer.rs`, and the 10 s connect window in `session.rs`. The `test-roots` feature is never enabled by `build-core.sh` or the node. Task 2 offers IPv4 host candidates only, so an IPv6-only cellular network (NAT64) reaches the node through TURN alone; the relayed candidates here are what make it work.
- [ ] **Step 4: CI.** New gating job `core turn` (ubuntu-latest): toolchain, `docker pull` the pinned coturn image, `CONNECT_TURN_TEST=1 cargo test -p connect-core --features test-roots --test turn_e2e -- --show-output`. Run — PASS.
- [ ] **Step 5: Commit** `feat(core): TURN relay over UDP, TCP and TLS; MediaBlocked after one connect window`; `CLAUDE.md` gets the TURN layout and the new job.

### Task 3b: TURN over TLS on port 443 (follow-up, owner ruling 2026-12-25)

Owner 2026-12-25: venue and corporate networks that allow only 443 must still relay, so nodes also
serve TURN over TLS on 443. Its own small PR after Task 3, before Task 13's acceptance. **Deploying
it needs an AMI roll and the owner's yes.**

**Files:**
- Modify: `infra/node/Caddyfile` (or the node's 443 front: route by SNI/ALPN so WSS and the ACME
  TLS-ALPN-01 challenge stay with Caddy and TURN-over-TLS reaches coturn; or coturn on a second
  public address; the PR picks one and says why), `infra/node/turnserver.conf`,
  `infra/node/test/boot-test.sh`, `services/connect/src/turn.ts` (+ `turns:host:443?transport=tcp`)
  and its tests, `crates/connect-core/tests/turn_e2e.rs`, `infra/node/README.md`, `CLAUDE.md`

- [ ] **Step 1: Failing tests.** Worker: `ice` lists four URLs, the 443 one last. Node image
  (`boot-test.sh`): a TLS client with SNI `n-<id>.<domain>` on 443 completes a TURN Allocate,
  while a WSS upgrade and an HTTPS request on 443 still reach Caddy. Core e2e:
  `tls_443_only_when_everything_else_blocked` (only the 443 URL reachable) -> `RelayTls`, >= 90%
  detection both ways.
- [ ] **Step 2: Implement** the 443 split on the node and the fourth URL; the core needs no change
  (`turns:` URLs with any port).
- [ ] **Step 3: Run** the `node image` and `core turn` jobs — PASS. Commit
  `feat(node): TURN over TLS on 443`. **Owner yes and an AMI roll before any deploy.**

  As built (PR `feat/p2-t3b-turn443`): Caddy keeps 443 and terminates TLS; the caddy-l4 listener
  wrapper sends a connection whose first decrypted byte is a STUN message (0x00-0x3f) to coturn's
  3478 TCP listener and lets the rest fall through to the HTTP server, so WSS, HTTPS and ACME
  TLS-ALPN-01 are unchanged (Caddy built with caddy-l4 v0.1.3 by `infra/node/caddy/Dockerfile`; the
  node image test proves a real TLS-ALPN-01 issuance from Pebble through the front). Guard: the image
  declares `caps: ["turns_443"]` in its bootstrap request (`node.conf`), the Worker records
  `nodes.turns_443` (migration 0008) and advertises the fourth URL only for such nodes. The core e2e
  runs the front on 8443 (443 needs root on a developer machine). connect-core adds relayed candidates in the
  Worker's URL order (a ready relay waits for those before it until one deadline 2 s after media
  start; holds never stack), so a late UDP Allocate still outranks TCP and TLS; on silently dropped
  UDP a TCP/TLS join costs those 2 s once. A failed `turns_443` read (migration not applied) falls back to three URLs. Deploy order: Worker and migration,
  then AMI build, launch template roll, node replacement.

### Task 4: connect-core panel model (port of the web reducer)

**Files:**
- Create: `crates/connect-core/src/panel/{mod.rs,snapshot.rs}`, `crates/connect-core/tests/panel.rs`, `web/src/state/parity.test.ts`, `tests/fixtures/panel-parity.json`
- Modify: `CLAUDE.md`

**Interfaces:**
- Produces: `PanelState` (fields of `web/src/state/panel.ts` `PanelState`, serde snake_case, maps as `BTreeMap`), `PanelEvent` (every panel.ts variant plus `RouteLost`), `PanelState::initial(w: &Welcome, mic: Mic)`, `reduce(prev: &PanelState, e: &PanelEvent) -> PanelState`, `outbound(prev, next) -> Vec<ClientMsg>`, `tx_enabled(&PanelState) -> bool`, constants `TAP_LATCH_MS = 260`, `MIN_LEVEL_DB = -60`, `MAX_LEVEL_DB = 6`, `RING_TIMEOUT_MS = 30_000`, `SIGNAL_FLASH_MS = 3_000`, `SIGNAL_EVERY_MS = 3_000`.
- Produces: `PanelInput` (UniFFI enum: the user-event subset without `at`), `PanelSnapshot` (UniFFI record: show name, role, link, mic, strips in show order with talk mode/listen/level/talker names/signal flash, calls, feeds (listen side), IFB keys, reply label, all-talk, crew with talking and mic-killed flags, controller, tally, killed_by name) from `snapshot(&PanelState)`.

- [ ] **Step 1: Write the generator and the failing Rust tests.** `parity.test.ts` drives the TS reducer through 12 named scripts (latch/tap-latch/momentary on 3 channels; listen and level clamps; call start/answer/end and node-ended calls; IFB press/latch; all-talk with and without grant; reply bound then target change then release; call signal twice within 3 s and `RateLimited`; mic kill then next press; feed listen set-once; tally program → no signal; config revoking talk while latched; `release_all`) and records after every event `{outbound, tx, state}` (`state` = the JSON-serialized `PanelState`); `REGENERATE=1` writes the fixture, otherwise the test fails when it differs. `tests/panel.rs`:
  - `parity_fixture_matches`: identical `outbound` JSON, `tx_enabled` and serialized state after every event.
  - Every test of `web/src/state/panel.test.ts`, same name in snake_case.
  - `route_lost_releases_every_key`: latched talk on 2 channels, latched IFB, all-talk, call key down → `RouteLost` → `tx_enabled == false`, matching `Up`/`Unlatch`/`CallKey{down:false}` in `outbound`; calls stay up.
  - `snapshot_orders_strips_by_show`.
- [ ] **Step 2: Run** `REGENERATE=1 npm test -w web -- parity` then `cargo test -p connect-core --test panel` — Rust FAIL.
- [ ] **Step 3: Implement** a line-for-line port; `RouteLost` = `release_all`.
- [ ] **Step 4: Run** `npm test -w web && cargo test -p connect-core --test panel` — PASS.
- [ ] **Step 5: Commit** `feat(core): panel model ported from the web reducer, parity fixture`; `CLAUDE.md`: change `panel.ts` and `connect-core/src/panel` together and regenerate the fixture.

### Task 5: Worker app sign-in and Apple app site association

**Files:**
- Create: `services/connect/migrations/0009_app_sessions.sql` (0008 is Task 3b's `node_turns_443`), `services/connect/src/web/{app.ts,aasa.ts}`, `services/connect/test/{appAuth.test.ts,aasa.test.ts}`
- Modify: `services/connect/src/web/{auth.ts,session.ts,me.ts}`, `src/join.ts`, `src/index.ts`, `wrangler.jsonc` (`APPLE_APP_ID: "42394L3353.io.corevideo.connect"`; vitest sets it empty for the 404 case; `run_worker_first` + `"/app/*"`), `worker-configuration.d.ts`, `CLAUDE.md`

**Interfaces:**
- Consumes: `createWebSession`, `loadWebSession`, `seal`, `randomId`, `sha256Hex`, `AUTH_HEADERS`, PlatformSso redeem/revoke.
- Produces: the Worker app endpoints and AASA (Shared interfaces). Migration: `web_logins.app TEXT` (JSON `{challenge, state}` or NULL), `web_sessions.kind TEXT NOT NULL DEFAULT 'web' CHECK (kind IN ('web','app'))`, `app_codes(code_hash TEXT PRIMARY KEY, challenge TEXT NOT NULL, sealed TEXT NOT NULL, expires_at INTEGER NOT NULL) STRICT` (60 s; the `SsoGranted` sealed under HKDF(code); swept by the minute cron). `loadAppSession(req, db, nowS) -> WebSession | null` (header only, `kind='app'`); `loadWebSession` loads only `kind='web'`. In `auth.ts` `callback`, the app branch returns before the block that loads, ends and revokes the request's web session (today lines ~174-181) and before `createWebSession`.

- [ ] **Step 1: Write the failing tests** (`appAuth.test.ts`, `FakePlatform`):
  - `app signin stores challenge and state`: valid C/S → 302 to Manage with the same `redirect_uri` and client `connect` as the web; C or S of 42 or 44 chars, or containing `+` → 400.
  - `app signin without app params is the plain web flow`: response and stored login row identical to today's (`app` NULL).
  - `app callback answers an app code, sets no session cookie`: 303 to `/app/signed-in?code=…&state=S`; no `__Host-cc_session` in `set-cookie`; one `app_codes` row; no `web_sessions` row.
  - `app callback leaves an existing web session untouched`: a request carrying a live `__Host-cc_session` → that row still exists and unchanged, `ssoRevoke` never called for its grant.
  - `token exchange needs the verifier`: wrong verifier → 400 `invalid_grant` and the code is spent; right verifier → 200 with a 43-char session and one `kind='app'` row.
  - `app code expires after 60 s`, `app code is single use`.
  - `ConnectApp joins without Origin`; `a web cookie never authorizes as ConnectApp`; `a ConnectApp id in the cookie is refused`; `unknown Authorization scheme is 401`; existing Bearer tests unchanged.
  - `ConnectApp /api/me updates last_seen_at` (after > 300 s; not within 300 s); `me with ConnectApp lists the same shows as the cookie path`.
  - `app signout revokes the grant and deletes the row; 204 when unknown`.
  - `app callback failure redirects with error and state`; `/app/signed-in is a static no-store page that never echoes the query`; `no code, verifier or session in any log line` (console spy over the whole flow).
  - `aasa.test.ts`: empty `APPLE_APP_ID` → 404; set → `application/json`, body exactly the Shared-interfaces JSON with `42394L3353.io.corevideo.connect`, no redirect; `wrangler_jsonc_app_id_is_the_owner_team` pins the committed value.
- [ ] **Step 2: Run** `npm test -w services/connect -- appAuth aasa` — FAIL.
- [ ] **Step 3: Implement** `app.ts`, `aasa.ts`; `join.ts` dispatches on the Authorization scheme (`Bearer` → token path, `ConnectApp` → app session path, absent → cookie path, other → 401); regenerate types.
- [ ] **Step 4: Run** `npm run typecheck -w services/connect && npm test -w services/connect` — PASS.
- [ ] **Step 5: Commit** `feat(worker): app sign-in (app code + PKCE), ConnectApp sessions, AASA`. Deploy only on the owner's yes (`APPLE_APP_ID` = `42394L3353.io.corevideo.connect` is already in `wrangler.jsonc`).

### Task 6: connect-core client facade, Worker client and reconnect

**Files:**
- Create: `crates/connect-core/src/{api.rs,client.rs}`, `crates/connect-core/tests/{api.rs,client_e2e.rs}`, `crates/connect-core/src/bin/uniffi-bindgen.rs`
- Modify: `crates/connect-core/Cargo.toml` (reqwest without a default provider, wiremock dev-dep), `CLAUDE.md`

**Interfaces:**
- Consumes: Tasks 2-3 `Session`, Task 4 panel, Task 5 endpoints.
- Produces: `place_guest(origin: &Url, code: &str, name: &str, rejoin: Option<&str>) -> Result<GuestPlacement { placement: Placement, rejoin: Option<String> }, PlaceError>`, `place_signed_in(origin: &Url, app_session: &str, show: &str) -> Result<Placement, PlaceError>`, `Placement { node: Url, token: String, ice: Vec<IceServer> }`, `PlaceError` → `StopReason`; the UniFFI surface (Shared interfaces).

- [ ] **Step 1: Write the failing tests.** `tests/api.rs` (wiremock), matching `web/src/net/join.ts`: `guest_202_retries_after_retry_after_up_to_180_s` (paused clock), `guest_503_at_capacity_never_loops`, `guest_429_waits_retry_after`, `guest_404_is_link_invalid`, `guest_rejoin_refused_falls_back_to_fresh_once`, `guest_body_carries_code_only_in_json`, `signed_in_sends_connectapp_header_and_no_cookie`, `signed_in_401_is_signed_out`, `403_not_on_show`, `409_not_open`, `503_platform_unavailable_is_server_error`, `redeem_app_code_maps_400_to_invalid_code`, `plain_http_refused_off_loopback`. `tests/client_e2e.rs` (in-process node + a wiremock Worker answering placements with fresh test tokens):
  - `join_reaches_live_and_publishes_snapshots`: `Placing → Connecting → Live{Direct}`; first `on_panel` has both strips.
  - `talk_key_gates_uplink`: press → node sees audio; release → none for 1 s.
  - `network_change_rejoins_and_restores_listens`: level −12 on 2, latch 1, `network_changed()` → `Reconnecting` then `Live` within 3 s; nothing latched after; node receives `Listen{2, on, -12}` after the new `Welcome`.
  - `network_change_burst_rejoins_once`: 5 `network_changed()` within 800 ms, then 3 more while `Reconnecting` → exactly one new placement request.
  - `set_network_switches_jitter_floor`: `set_network(Wired)` with route Headset → `JitterConfig::WIRED` on the next session; `WiFi` or route Bluetooth → `DEFAULT`.
  - `draining_replaces_once`, `signed_out_stops_reconnect` (after a WS drop the Worker answers 401 → `Stopped{SignedOut}`, no further requests), `bad_version_is_update_required`, `on_rejoin_fires_with_the_guest_credential`, `leave_releases_and_closes` (node sessions 0 within 1 s).
  - `media_blocked_is_final`: a `MediaTimeout` session error → `Stopped{MediaBlocked}` and zero further placement requests in the next 30 s.
  - `interruption_releases_keys`: `audio_interrupted(true)` → `Unlatch` sent, tx off; `(false)` → still Live, keys still released.
  - `audio_interrupted_during_reconnecting`: interruption begins while `Reconnecting` → after `Live` no key is down and tx stays off until the next press.
  - `callbacks_never_on_realtime_threads`: the test listener records `std::thread::current().name()` for every callback over a 20 s session with talk, reconnect and a probe → none is `cc-sock-rx`, `cc-net`, `cc-uplink`, `cc-playout` or a TURN reader.
- [ ] **Step 2: Run** `cargo test -p connect-core --test api --test client_e2e` — FAIL.
- [ ] **Step 3: Implement.** `client.rs` owns one tokio runtime (2 workers), the `AudioPipe` (decision 16) and one client task that holds `PanelState`, applies `PanelInput` and `SessionEvent`s through `reduce`, sends `outbound`, calls `set_tx(tx_enabled)`, and snapshots to the listener at most every 33 ms (listener calls only from this task). Reconnect: on `Closed(WsClosed|MediaLost)` or a debounced network change (1 s window, ignored while `Reconnecting`), re-place through the same path, backoff 0.5, 1, 2, 4, 5 s, give up after 180 s → `GaveUp`; `MediaTimeout` → `MediaBlocked`, never retried; after `Welcome` re-send the listen on/level and feed listens the panel held, never keys. Plain `http`/`ws` only for loopback origins and nodes. `bin/uniffi-bindgen.rs` = `uniffi::uniffi_bindgen_main()`.
- [ ] **Step 4: Run** `cargo test -p connect-core && cargo clippy --workspace --all-targets -- -D warnings` — PASS.
- [ ] **Step 4b (Task 3 review):** the CI step `core build has no test-roots feature` also checks every crate this task adds that depends on connect-core.
- [ ] **Step 5: Commit** `feat(core): ConnectClient facade, Worker client, reconnect`.

### Task 7: Apple packaging, ConnectKit, the required `iPhone app compiles` job

**Files:**
- Create: `apple/scripts/build-core.sh`, `apple/ConnectKit/Package.swift`, `apple/ConnectKit/Sources/ConnectAudioC/{io_callbacks.c,include/connect_audio.h,include/module.modulemap}`, `apple/ConnectKit/Sources/ConnectKit/{PanelStore,LinkPolicy,KeychainStore}.swift`, `apple/ConnectKit/Tests/ConnectKitTests/{FFITests,LinkPolicyTests,KeychainStoreTests}.swift`, `crates/connect-core/examples/core-testnode.rs`, `apple/.gitignore` (`build/`, `**/Local.xcconfig`)
- Modify: `.github/workflows/ci.yml` (jobs `changes`, `iPhone app compiles` (required), `apple` (advisory)), `CLAUDE.md` (Apple layout, build commands, **the CI rule change**: one required macOS job, path-filtered, everything else on macOS advisory), `README.md`

**Interfaces:**
- Consumes: Task 6 UniFFI surface, Task 1 C ABI.
- Produces: `apple/build/ConnectCoreFFI.xcframework` (slices `ios-arm64`, `ios-arm64-simulator`, `macos-arm64`; static `libconnect_core.a` + UniFFI header/modulemap), `apple/build/generated/connect_core.swift`; modules `ConnectCore`, `ConnectAudioC` (`cc_input_proc`, `cc_render_proc`: `AURenderCallback`s with refCon `CcIoContext { AudioUnit unit; CcAudio *audio; AudioBufferList *scratch; }`, scratch preallocated for 4096 frames), `ConnectKit`: `@MainActor final class PanelStore: ObservableObject { @Published var panel: PanelSnapshot?; @Published var state: ClientState }` implementing `ClientListener` (hops to the main actor); `LinkPolicy.parse(_ url: URL, allowAnyHTTPSOrigin: Bool) -> GuestLink?` (`GuestLink { origin: URL; code: String }`, code from the fragment only, 22+ chars `[A-Za-z0-9_-]`); `KeychainStore` (`set/get/delete(account:)`, service `io.corevideo.connect`, `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`, not synchronizable). `Package.swift` platforms `.iOS("17.4")`, `.macOS(.v14)`.

- [ ] **Step 1: Write the failing tests.**
  - `FFITests.testJoinsTestNodeAndPressesKey` (macOS host): launches `target/debug/examples/core-testnode` (starts `run_for_test` with a two-channel show and a loopback axum server answering `POST /api/guest` with `{node, token, ice: []}`, prints `{"origin":…,"code":…}`); `joinGuest` → `.live` with 2 strips; `input(.press(channel: 1))` → strip 1 momentary; `leave()` → `.stopped(.left)`.
  - `LinkPolicyTests`: production `/j#code` → code; query-string code rejected; other origin rejected unless `allowAnyHTTPSOrigin`; `http://` always rejected.
  - `KeychainStoreTests.testRoundTripAndAccessibility`: `kSecAttrAccessible` = `AfterFirstUnlockThisDeviceOnly`, not synchronizable; delete removes it.
- [ ] **Step 2: Run** `apple/scripts/build-core.sh && swift test --package-path apple/ConnectKit` on a Mac — FAIL.
- [ ] **Step 3: Implement.** `build-core.sh` (`set -euo pipefail`; sources `~/.cargo/env` so Xcode build phases find cargo): adds the three targets if missing; `cargo build -p connect-core --release --target <each>` with `IPHONEOS_DEPLOYMENT_TARGET=17.4`, `MACOSX_DEPLOYMENT_TARGET=14.0`; aws-lc-sys ships no pregenerated bindings for `aarch64-apple-ios-sim`, so for that target the script sets `AWS_LC_SYS_EXTERNAL_BINDGEN=1` with `LIBCLANG_PATH` from `xcrun --find clang`'s toolchain (or enables aws-lc-sys `bindgen`, whichever the pinned aws-lc-sys documents; the PR records which); generates Swift with the pinned `uniffi-bindgen`; `xcodebuild -create-xcframework`. `io_callbacks.c` calls `AudioUnitRender` into the scratch then `cc_audio_capture`, and `cc_audio_render` straight into `ioData`.
- [ ] **Step 4: CI.** `changes` (ubuntu): `git diff --name-only origin/main...HEAD` (push: `${{ github.event.before }}..HEAD` when not a new branch) → output `apple=true` when a path matches the Global Constraints list. `iPhone app compiles` (macos-latest, `needs: changes`, `if: needs.changes.outputs.apple == 'true'`, **not** `continue-on-error`): toolchain, `cargo build -p connect-core --target aarch64-apple-ios` and `--target aarch64-apple-ios-sim`, `apple/scripts/build-core.sh`, `swift build --package-path apple/ConnectKit`. `apple` (advisory): `cargo build -p connect-core --example core-testnode`, `swift test --package-path apple/ConnectKit`, upload the XCFramework artifact. Mark `iPhone app compiles` required in branch protection (owner step if the agent lacks admin). Run — PASS.
- [ ] **Step 4b (Task 3 review):** `build-core.sh` and the `iPhone app compiles` job fail if `cargo tree -p connect-core -e normal,build` for the Apple targets shows `test-roots`.
- [ ] **Step 5: Commit** `feat(apple): XCFramework build, ConnectKit, required iPhone compile job`.

### Task 8: iPhone panel mockup (owner gate)

> **Gate satisfied (owner 2026-12-26).** The owner approved all seven native screens on
> https://claude.ai/artifact/M3KfWcKX3aXcpMyH6X564d. iPhone: **Panel on air**; **Your shows**;
> **Sign in** (Google, Microsoft, Guest link + JOIN); **Incoming call** (sheet with DECLINE / ANSWER);
> **Mic killed** ("MIC OFF · <who>" bar; keys released; any key reopens). iPad (owner ruling: one
> app, a dedicated iPad layout): **landscape** (channel tile grid + sidebar with IFB, crew calls,
> REPLY, ALL-TALK) and **portrait** (two-column tiles, IFB + CALL strip, REPLY / ALL-TALK). No screen
> remains unmocked. What is left of this task is recording the approval and the artifact link in
> `docs/design/iphone-panel.md` (with the comms-domain check and the VoiceOver plan of Step 3 for
> both layouts), done in Task 9's PR; the PNG set below is no longer a gate.

**Files:**
- Create: `docs/design/iphone-panel.md`, `docs/design/mockups/iphone-panel.html`, `docs/design/mockups/iphone-*.png` (idle, talking, call, keys row + IFB, tally program, killed, reconnecting, media blocked, Your shows, sign-in; dark and light; 390×844 and 375×667)

- [ ] **Step 1:** Load `impeccable`; read `docs/design/web-panel.md` (Direction A tokens; red program, green preview/health only, blue private calls) and the web e2e screenshots.
- [ ] **Step 2:** Draw: channel strips as full-width rows (talk key ≥ 56 pt on the trailing side, listen toggle + level), Keys row (Reply, All talk, IFB keys) and calls docked at the foot within thumb reach, crew row, 6 pt tally edge + chip, Comms ear (Both · Left · Right) and sidetone in a settings sheet, status bars ("Audio interrupted", "Resume", "Reconnecting", "Media blocked", "Mic off · <name>", "Signed out"). Labels and status only.
- [ ] **Step 3:** Comms-domain check (one-handed with a headset on; latched vs momentary without colour; tally never colour-only) and a VoiceOver plan per control (label, value, traits, a latch action for momentary keys).
- [ ] **Step 4:** Commit `docs(design): iPhone panel mockup`, ask the owner to review the PNGs. **No SwiftUI panel work starts before the owner approves**; record the approval in `iphone-panel.md`.

### Task 9: iPhone and iPad app: shell, audio engine, background, guest join, channel panel, owner install guide

**Files:**
- Create: `apple/ConnectiPhone/{project.yml,ConnectiPhone.xcodeproj,Config/Base.xcconfig,Config/Local.xcconfig.example,Info.plist,ConnectiPhone.entitlements,PrivacyInfo.xcprivacy}`, `Sources/App/{ConnectApp,AppModel}.swift`, `Sources/Audio/{AudioEngine,AudioSessionController}.swift`, `Sources/Views/{JoinView,PanelView,StripRow,StatusBars}.swift`, `apple/ConnectKit/Sources/ConnectKit/AudioRoutePolicy.swift`, `apple/ConnectKit/Tests/ConnectKitTests/{RoutePolicyTests,InterruptionTests}.swift`, `apple/ConnectiPhone/Tests/AudioEngineSmokeTests.swift`, `apple/ConnectiPhone/UITests/PanelUITests.swift`, `docs/apple/iphone-build-sign-install.md`
- Modify: `.github/workflows/ci.yml` (`iPhone app compiles` adds `xcodebuild build -project apple/ConnectiPhone/ConnectiPhone.xcodeproj -scheme ConnectiPhone -destination generic/platform=iOS CODE_SIGNING_ALLOWED=NO`; `apple` adds the xcodegen diff check and simulator tests), `CLAUDE.md`, `README.md`

**Interfaces:**
- Consumes: Task 7 modules; Task 8 approved mockup (iPhone and iPad screens, owner 2026-12-26).
- **Both layouts (owner 2026-12-26):** universal app (`TARGETED_DEVICE_FAMILY = 1,2`), iPhone
  portrait; iPad all four orientations. `PanelView` picks the iPhone layout (full-width strips) or the
  iPad layout (landscape: channel tile grid + sidebar; portrait: two-column tiles + IFB/call strip) by
  `horizontalSizeClass`; the same `PanelStore` drives both. `PanelUITests` and the accessibility audit
  also run on an iPad simulator in landscape and portrait; the owner check includes an iPad if the
  owner has one (best effort, not a gate).
- Produces: `AudioRoutePolicy.decide(outputs: [AVAudioSession.Port], inputs: [AVAudioSession.Port]) -> RouteDecision { route: Route; voiceProcessing: Bool; mode: AVAudioSession.Mode }` (built-in receiver/speaker → `.speaker`, VPIO, `.voiceChat`; headphones/headsetMic/usbAudio/lineOut → `.headset`, no VPIO, `.default`; bluetoothHFP/LE → `.bluetooth`, no VPIO, `.default`); `AudioEngine.start(port: AudioPort) throws`, `.stop()`, `.rebuild(for: RouteDecision) throws` (tears down and recreates the unit, keeps the same `AudioPort`); `AudioSessionController` (activates the session, observes route change, interruption and media-services reset, calls `route_changed`/`audio_interrupted`/`set_mic`, exposes `resumeNeeded`, retries on `scenePhase == .active`); `AppModel` (one `ConnectClient`, the `GuestLink`, rejoin via `on_rejoin`, `NWPathMonitor` → `set_network` (`.wiredEthernet` → `Wired`, `.wifi` → `WiFi`, `.cellular` → `Cellular`)).
- Bundle id `io.corevideo.connect`, `DEVELOPMENT_TEAM = 42394L3353` in `Base.xcconfig` (CI builds with `CODE_SIGNING_ALLOWED=NO`, so the team is never used there); deployment 17.4; `UIBackgroundModes = [audio]`; `NSMicrophoneUsageDescription` "Talk on your intercom channels."; `NSLocalNetworkUsageDescription` "Connect to an intercom on this network."; associated domains `applinks:connect.corevideo.io`, `webcredentials:connect.corevideo.io`; `PrivacyInfo.xcprivacy` UserDefaults reason `CA92.1`, no tracking, no collected data. Session `.playAndRecord`, options per decision 13, `setPreferredSampleRate(48_000)`, `setPreferredIOBufferDuration(0.005)`; actual values go to `cc_audio_set_latency` after each activation and route change.

- [ ] **Step 1: Write the failing tests.**
  - `RoutePolicyTests`: one case per port type; `testUnpluggedHeadsetGoesToSpeakerWithVPIO`.
  - `InterruptionTests` (fake client + fake engine): `.began` → `audio_interrupted(true)` before the unit stops; `.ended` with or without `shouldResume` → reactivation tried, `audio_interrupted(false)`; reactivation throws in the background → `resumeNeeded`, retried once on foreground, then the "Resume" action; `routeChange` `.oldDeviceUnavailable` → `route_changed(.speaker, lostPrevious: true)` before `rebuild`; media-services reset → full rebuild.
  - `AudioEngineSmokeTests` (simulator, app test target): `testStartRendersAndStops` (start with a real `AudioPort`, 1 s, render callback count > 0, stop cleanly); `testRebuildKeepsAudioPort` (VPIO → Remote IO → VPIO rebuilds, `AudioPort.raw()` unchanged, render continues).
  - `MicDeniedJoinsListenOnly`: permission `.denied` → `set_mic(false)` before join; UI fixture `-fixture panel-nomic` shows talk keys disabled.
  - `PanelUITests.testStripsMatchFixture`, `testAccessibilityAudit` (`performAccessibilityAudit()` on `-fixture panel-busy`, idle and talking, dark and light) using a `PreviewClient` compiled only under `#if DEBUG`; `testUniversalLinkWhileLiveAsksBeforeLeaving` ("Leave <show>?"; Cancel keeps the session); `testMediaBlockedState` (`-fixture media-blocked` shows "Media blocked" and a Retry action).
- [ ] **Step 2: Run** `xcodebuild test -project apple/ConnectiPhone/ConnectiPhone.xcodeproj -scheme ConnectiPhone -destination "platform=iOS Simulator,name=<first available iPhone>" CODE_SIGNING_ALLOWED=NO` — FAIL.
- [ ] **Step 3: Implement** per the mockup: Join (paste + universal link via `onOpenURL`/`onContinueUserActivity`, name, Join), Panel (strips: press = momentary, tap < 260 ms latches (the core's rule), VoiceOver "Latch"/"Unlatch" action; listen toggle and level), status bars, Leave. The unit runs the whole show; the C callbacks do the IO work. Release accepts only `https://connect.corevideo.io` links; Debug any `https` origin.
- [ ] **Step 4: CI** as in Files; the simulator destination is picked from `xcrun simctl list devices available -j`. Run — required job PASS, advisory jobs PASS or flake-re-run.
- [ ] **Step 5: Owner guide** `docs/apple/iphone-build-sign-install.md`, numbered, one action per step: (1) install Xcode (the version CI prints), Rust via rustup, Homebrew + `brew install xcodegen` (only to regenerate); (2) clone, `apple/scripts/build-core.sh`; (3) Xcode → Settings → Accounts: sign in with the Apple ID of team 42394L3353 (John Wallace); the team is already set in `Base.xcconfig`; (4) open `ConnectiPhone.xcodeproj`, Signing & Capabilities → automatic signing (Xcode makes the certificate and profile on this Mac only; never export them into the repo or CI); (5) iPhone: cable, trust the Mac, Settings → Privacy & Security → Developer Mode on, restart; (6) select the iPhone, Run; (7) first launch: allow microphone and local network; (8) join with a guest link from Manage; (9) TestFlight: Product → Archive → Distribute App → App Store Connect → Upload (App Store Connect record `io.corevideo.connect`, export-compliance answer); (10) universal links right after the Worker's AASA deploy: Apple's CDN can take hours; for a Debug build copy `Config/Local.xcconfig.example` to `Local.xcconfig` and set `CONNECT_ASSOCIATED_DOMAIN_MODE = ?mode=developer` (appended to both associated-domain entries) and turn on Settings → Developer → Associated Domains Development; (11) signed-in sessions end after 12 h unused or 7 days, then sign in again; (12) troubleshooting: untrusted developer (Settings → General → VPN & Device Management), stale core (re-run `build-core.sh`).
- [ ] **Step 6: Owner checks on iPhone** (results recorded in the PR): join a cloud show by guest link with a wired headset, talk and hear a browser panel; lock 10 minutes and keep hearing; unplug the headset while latched (key releases, audio to the speaker); **phone call while locked, then hang up** (listening resumes, or "Resume" is shown on unlock — the known gap is then recorded in `iphone-panel.md` and `CLAUDE.md`); **reboot, unlock once, lock, toggle Wi-Fi off and on in Control Center while locked** (a guest rejoin reconnects with the Keychain rejoin), and after a reboot a guest link opens and joins on first unlock.
- [ ] **Step 7: Commit** `feat(iphone): app shell, audio engine, background audio, guest join, channel panel`.

### Task 10: iPhone and iPad pro panel: keys row, calls, feeds, tally, crew, comms ear

**Files:**
- Create: `apple/ConnectiPhone/Sources/Views/{KeysRow,CallBar,FeedsSection,TallyEdge,CrewRow,SettingsSheet}.swift`, `Sources/App/Torch.swift`, `UITests/ProPanelUITests.swift`
- Modify: `PanelView.swift`, `CLAUDE.md`

**Interfaces:**
- Consumes: `PanelSnapshot` fields, `PanelInput`, `set_ear`, `set_sidetone_db`.
- Produces: `Torch.flash(on: Bool)` (`AVCaptureDevice` torch, no camera permission, foreground only, off by default); `UserDefaults` keys `connect.ear` (`both|left|right`, default `both`, same key as the web), `connect.sidetone` (dB or absent = off), `connect.torch` (bool).

- [ ] **Step 1: Write the failing UI tests** (fixtures `panel-pro`, `panel-tally-program`, `panel-killed`, `panel-ringing`): `testReplyBindsAtPressAndReleasesSameKey`, `testAllTalkHoldOnlyAndLatchByLongPress`, `testIfbKeyNamedByTalent`, `testIncomingCallRingsAndAnswers`, `testCallSignalFlashThenHeldUntilTapped` (Reduce Motion → static highlight), `testFeedListenLevelAndNoSource`, `testTallyProgramEdgeAndChip` ("Program"; "No signal" dashed; never a colour on `NoSignal`), `testTorchOnlyWhenEnabled`, `testControllerMicKillFromCrewRow`, `testKilledBarClearsOnNextPress`, `testEarPersistsAndReachesCore` (Left survives relaunch, `set_ear(.left)` before join), `testAccessibilityAuditProPanel` (every fixture, dark and light, Dynamic Type XL).
- [ ] **Step 2: Run** the simulator `xcodebuild test` — FAIL.
- [ ] **Step 3: Implement** per the mockup, both layouts: on iPhone the keys row and calls dock at the foot; on iPad
  landscape they live in the sidebar (IFB, crew calls, REPLY, ALL-TALK), on iPad portrait in the IFB + CALL strip
  with REPLY / ALL-TALK; the incoming-call sheet and the mic-killed bar as approved. Views send `PanelInput` only; ring
  and call-signal tones are the core's. Every UI test above also runs on the iPad simulator (landscape and portrait).
- [ ] **Step 4: Run** — PASS. Owner check on iPhone: IFB from a browser producer with the feed ducked; tally program lights the edge; Left ear puts all Connect audio in the left earcup.
- [ ] **Step 5: Commit** `feat(iphone): keys row, calls, feeds, tally, crew and comms ear`.

### Task 11: iPhone and iPad sign-in and Your shows

**Files:**
- Create: `apple/ConnectKit/Sources/ConnectKit/AppSignIn.swift`, `apple/ConnectKit/Tests/ConnectKitTests/AppSignInTests.swift`, `apple/ConnectiPhone/Sources/Views/{SignInView,ShowsView}.swift`, `UITests/ShowsUITests.swift`
- Modify: `AppModel.swift`, `CLAUDE.md`

**Interfaces:**
- Consumes: Task 5 endpoints; `redeem_app_code`, `fetch_me`, `sign_out`, `join_signed_in`; `KeychainStore` account `app-session`.
- Produces: `AppSignIn.start(provider: Provider) async throws -> AppSession` (32-byte verifier and state from `SecRandomCopyBytes`, `app_challenge = base64url(SHA256(verifier))`, `ASWebAuthenticationSession(url:, callback: .https(host: "connect.corevideo.io", path: "/app/signed-in"))`, `prefersEphemeralWebBrowserSession = false`, state checked before redeem; `error=failed` → `.failed`; cancel → `.cancelled`).

- [ ] **Step 1: Write the failing tests.** `AppSignInTests`: `testChallengeIsS256OfVerifier`, `testStateMismatchNeverRedeems`, `testErrorCallbackFails`, `testSessionStoredInKeychainAfterRedeem`. `ShowsUITests` (`shows-mixed`): live first with the large Join, scheduled with time, org names only when multi-org, "No shows", refresh every 10 s while visible. `ExpiredSessionShowsSignIn`: `fetch_me` → `SignedOut` → Keychain item deleted, sign-in card; `Stopped{SignedOut}` mid-reconnect → "Signed out" bar with "Sign in". `testSignOutKeepsNothing`: `sign_out` called, Keychain session gone, guest rejoins kept.
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement** per the approved mockup, iPhone and iPad layouts: Sign-in card ("Google" / "Microsoft", Guest link + JOIN), Your shows (as web `Shows.tsx`), signed-in Join, the person's name in the top bar, Sign out in settings. `ShowsUITests` also run on the iPad simulator. Ignore any `/app/signed-in` URL that does not complete the app's own `ASWebAuthenticationSession` (state check); `/app/signed-in` is not an applink in the AASA (Task 5), so it reaches the app only through that session.
- [ ] **Step 4: Run** — PASS. Owner check (after Task 5 is deployed): sign in with Google and with Microsoft; live show first; join in one tap; lock 10 minutes and keep hearing; sign out of Manage in Safari and stay connected; **after signing in on the iPhone, the Safari Connect panel on the same phone is still signed in**.
- [ ] **Step 5: Commit** `feat(iphone): sign-in and Your shows`.

### Task 12: On-device latency probe, connect-probe and the LAN lab

**Files:**
- Create: `crates/connect-core/src/probe.rs`, `src/bin/connect-probe.rs`, `tests/probe_e2e.rs`, `apple/ConnectiPhone/Sources/Probe/ProbeView.swift`, `tools/lan-lab/{lan-lab.sh,Caddyfile.tmpl,seed.ts,README.md}`
- Modify: `crates/connect-core/src/{client.rs,audio/mod.rs}`, `CLAUDE.md`

**Interfaces:**
- Consumes: `NodeClock`, `SoftDevice`, `cc_audio_set_latency`, `chirp::{SignalParams, detect_onsets}` (40 ms bursts, 2000 ms period).
- Produces: `ProbeReport { emitted_node_ms: Vec<f64>, heard_node_ms: Vec<f64>, rtt_ms_p50: f64, input_latency_ms: f64, output_latency_ms: f64, io_buffer_ms: f64, route: String, network: String, media_path: String, jitter_target_ms_p95: f64, underruns: u64, seconds: f64 }` (UniFFI record, serde); emitted = capture host time of the onset − input latency; heard = render host time of the onset + output latency; both through `NodeClock` (decision 17's model); `pair(talker, listener) -> PairStats { n, missed, p50_ms, p95_ms, max_ms }` (first heard in `[E, E + 1000 ms)`); CLI `connect-probe run --link <url> --name <n> [--talk <ch>] --seconds <s> --out <json>` and `connect-probe pair <talker.json> <listener.json>`. Probe mode latches talk on the channel and replaces the capture with the probe (the mic is never sent); it keeps recording with the screen off; detection runs off the real-time threads.

- [ ] **Step 1: Write the failing tests.** Unit: `pair_matches_first_heard_in_window`, `pair_counts_missed`, `node_clock_mapping_subtracts_input_latency_adds_output_latency`. `probe_e2e.rs`: two cores with `SoftDevice`s (A probes on 1, B on 2 with a 1000 ms phase, each listening to the other), 60 s; both directions n ≥ 27, missed ≤ 10%, p95 ≤ `core_path_p95_ms`.
- [ ] **Step 2: Run** `cargo test -p connect-core --test probe_e2e -- --show-output` — FAIL.
- [ ] **Step 3: Implement** probe mode, the CLI, and `ProbeView` (from settings: talk channel, Start/Stop, the report's numbers, Share JSON via `ShareLink`).
- [ ] **Step 4: LAN lab** `lan-lab.sh` (macOS only): checks `caddy`, `node`, `cargo`; host `$(scutil --get LocalHostName).local`, LAN IP from the wired interface (`--ip` to override); starts wrangler dev (loopback 8787, `ALLOW_TEST_KEY=1`, `STATIC_NODE_URL=wss://<host>:8443/ws`, `PUBLIC_ORIGIN=https://<host>:8444`), the dev harness (8788), devnode (`CONNECT_HTTP_ADDR=127.0.0.1:8080`, `CONNECT_UDP_ADDR=0.0.0.0:3479`, `CONNECT_PUBLIC_IP=<LAN IP>`), Caddy (`tls internal`, `:8444 → 8787`, `:8443 → 8080`); `seed.ts` seeds a two-channel show and two one-use guest links (iPhone: talk 1, listen 2; Reference: talk 2, listen 1), prints them and the Caddy root path. `README.md`: install the root on the iPhone (AirDrop → install profile → General → About → Certificate Trust Settings → on) and remove it after; `caddy trust` on the Mac. Verify on a Mac that `connect-probe run` joins through the lab.
- [ ] **Step 5: Run** all tests — PASS. **Commit** `feat(probe): on-device latency probe, connect-probe, LAN lab`.

### Task 13: Acceptance on the owner's iPhone

**Files:**
- Create: `docs/proof/2026-12-iphone-latency.md`
- Modify: `CLAUDE.md`, `README.md`

- [ ] **Step 1: Wired, pass/fail.** Rig per decision 20 (USB-C hub with Gigabit Ethernet + Apple USB-C to 3.5 mm adapter + wired headset; iPhone Wi-Fi off; the Mac on wired Ethernet on the same switch). Mac: `tools/lan-lab/lan-lab.sh`, `connect-probe run --link <reference> --name Reference --talk 2 --seconds 300 --out ref.json`. iPhone: join its link, check `Live{Direct}` and route `usbAudio`, Probe → Talk 1 → Start, 300 s, Share JSON. `connect-probe pair iphone.json ref.json` and `pair ref.json iphone.json`. **Pass: both directions p95 ≤ 75 ms end to end (device-reported I/O included), missed ≤ 10%.** Record the hub's reported input and output latency and the IO buffer. *Amended 2026-12-30 (final review I3):* the paired p95 and the missed share are the **only** pass/fail figures. Each report's "Jitter p95 20.0 ms" on the wired run is the expected steady state (see Global Constraints), not a fault, and is never judged; record it with the underruns.
- [ ] **Step 2: Screen off.** Same rig, iPhone listening (reference talks), locked 15 minutes: ≥ 90% of bursts heard in every minute, `Live` throughout, p95 within 5 ms of the unlocked run. Repeat on Wi-Fi.
- [ ] **Step 3: Best effort, published:** Wi-Fi (same LAN), AirPods (HFP), a cloud show (same region, production, signed in), and one forced-TLS run (Wi-Fi with UDP blocked on the router or a hotel-style network): both directions, 300 s each.
- [ ] **Step 4:** Write the proof doc: device, iOS version, hub model and chip, route, IO buffer, device-reported latencies, media path, p50/p95/max/n/missed per run, underruns, the model (device-reported, far end without device I/O), and "no stability claim beyond these windows". If Step 1 fails, stop and bring the numbers to the owner (levers: IO buffer 2.5 ms, workgroup join per decision 7) before changing any default. *Amended 2026-12-30 (final review I3):* the first lever, ahead of those two, is "drop a quiet frame only when the next is buffered" in `crates/connect-core/src/audio/jitter.rs` / `playout.rs`, so a drain to the 10 ms WIRED floor no longer underruns on the next pop and the floor holds on a clean LAN (worth up to 10 ms).
- [ ] **Step 5: Commit** `docs(proof): iPhone latency and screen-off acceptance`.

---

## Execution

| Task | PR | Implementer | Review | Verified where |
|---|---|---|---|---|
| 1 connect-rt + core audio | `feat/core-audio` | subagent | spec + code reviewer | CI gating (ubuntu, windows); macOS advisory |
| 2 core session | `feat/core-session` | subagent | code reviewer + real-time check | CI gating; macOS advisory |
| 3 TURN in core | `feat/core-turn` | subagent | code reviewer + security reviewer (TLS, credentials) | CI gating (`core turn`, ubuntu + coturn) |
| 3b TURN TLS on 443 | `feat/node-turn-443` | subagent | code reviewer + security reviewer | CI gating (`node image`, `core turn`); **AMI roll + owner yes to deploy** |
| 4 panel port | `feat/core-panel` | subagent | code reviewer (parity) | CI gating (rust + web) |
| 5 Worker app sign-in | `feat/worker-app-signin` | subagent | **adversarial security reviewer** | CI gating (worker); deploy on owner's yes |
| 6 client facade | `feat/core-client` | subagent | code reviewer | CI gating |
| 7 Apple packaging | `feat/apple-packaging` | subagent | code reviewer | **required** `iPhone app compiles`; advisory `apple`; `build-core.sh` on owner's Mac |
| 8 iPhone + iPad mockup | — | done (artifact M3KfWcKX3aXcpMyH6X564d) | **owner approved 2026-12-26** (all 7 screens) | owner |
| 9 iPhone shell + audio | `feat/iphone-shell` | subagent | code reviewer + a11y audit | required compile job; advisory sim tests; **owner iPhone** |
| 10 iPhone pro panel | `feat/iphone-pro-panel` | subagent | code reviewer + comms-domain check | required compile job; advisory sim tests; **owner iPhone** |
| 11 iPhone sign-in | `feat/iphone-signin` | subagent | adversarial reviewer (sign-in) | required compile job; **owner iPhone** (needs Task 5 deployed) |
| 12 probe + lab | `feat/core-probe` | subagent | code reviewer | CI gating (probe e2e); **owner Mac** (lab) |
| 13 acceptance | `docs/iphone-proof` | owner runs, agent writes up | owner | **owner Mac + iPhone** |

Order: 1 → 2 → 3 → 4 → 5 → 6 → 7, with Task 3b (TURN TLS on 443) any time after 3 and merged and deployed before 13, with Task 8 drawn in parallel (doc-only) and approved before 9; then 9 → 10 → 11 → 12 → 13. Each PR merges before the next branches.

## Owner steps

- App ID `io.corevideo.connect` under team 42394L3353 (Xcode creates it with automatic signing), App Store Connect record before TestFlight, export-compliance answer.
- Yes to deploy Task 5 (universal links and sign-in on the device need its AASA).
  After that deploy, Apple's AASA CDN (`app-site-association.cdn-apple.com`) can take hours to pick the file
  up; until then universal links and the https sign-in callback do not reach a release build
  (`/app/signed-in` answers a minimal page meanwhile, never 404). For a Debug build on the owner's
  iPhone, `Local.xcconfig` sets `CONNECT_ASSOCIATED_DOMAIN_MODE = ?mode=developer` and Settings →
  Developer → Associated Domains Development is on: the device then fetches the AASA straight from
  `connect.corevideo.io`, bypassing the CDN. Signed-in app sessions end after 12 h unused or 7 days
  (as web sessions), then sign in again.
- Mark `iPhone app compiles` as a required check if the agent cannot.
- ~~Approve the Task 8 mockup.~~ Done 2026-12-26 (all seven iPhone and iPad screens).
- The Task 13 rig: a USB-C hub with Gigabit Ethernet (RTL8153 or AX88179), power pass-through and a USB-C data port; Apple's USB-C to 3.5 mm Headphone Jack Adapter; a wired TRRS headset (Lightning iPhone: Lightning to USB 3 Camera Adapter + USB Ethernet hub + USB headset). Install, and later remove, the lab's Caddy root on the iPhone.

## Self-review

- Spec coverage: goal 4 / done-when → Tasks 2, 12, 13; spec 5 transport (TURN fallback) → Task 3; spec 6 codec, jitter, sidetone, Apple voice processing → Tasks 1, 9; spec 7 channels, calls, call signal, reply, mic kill, all-talk, IFB, feeds, comms ear, tally (edge + torch) → Tasks 4, 10; spec 8 shared core, iPhone background audio, AirPods/wired → Tasks 1-7, 9; spec 10 signed-in joins → Tasks 5, 11; spec 11 encryption and the unweakened SSO → Tasks 2, 3, 5; spec 12 isolation and latency proof → Tasks 2, 12, 13. Deferred by decision 14 (owner to confirm): APNs paging, lock-screen talk.
- Types: `ClientState`, `MediaPath`, `StopReason` (incl. `MediaBlocked`), `NetworkKind`, `PanelInput`, `PanelSnapshot`, `Route`, `Ear`, `ProbeReport`, `AudioPort`, `Session::join`/`close` (pipe moved, returned on error) are defined once and used with the same names in Tasks 2-13; `core_path_p95_ms` (60, wired config) is defined in Task 2 and used in Task 12.
- Review Focus lines each have a named test (Tasks 3, 4, 6, 9, 11).
