# Connect Phase 2: connect-core + iPhone Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A shared Rust client core (`connect-core`) that joins a Connect show like the web panel does
(placement, WebSocket control, str0m WebRTC, Opus, jitter buffer, panel state, reconnect), bound to
Swift, and a SwiftUI iPhone app on it that a crew member wears with a headset, screen off, at the LAN
latency target.

**Architecture:** `connect-core` owns everything except the audio device, the UI and OS integration:
the Worker API (guest, signed-in, app sign-in), the session (WSS + str0m peer on real-time threads),
the uplink encoder, the client jitter buffer and playout (ear fold, sidetone, ring and call-signal
tones), and a Rust port of the web panel reducer, so the Mac (phase 3) and Windows (phase 4) apps
reuse all of it. Control calls cross to Swift through UniFFI; the audio hot path crosses through a
four-function C ABI called from C AudioUnit callbacks, so nothing on the IO thread allocates or locks.
The iPhone app (SwiftUI, iOS 17.4+) owns the AVAudioSession and the AudioUnit (Voice-Processing IO on
the built-in speaker, plain Remote IO on headsets), background audio, Keychain, sign-in through
`ASWebAuthenticationSession` against Connect's own `/auth/signin` (Manage's SSO is untouched), and
universal links for `/j#code`.

**Tech Stack:** Rust 1.100.1 (str0m 0.26 with aws-lc-rs, `opus` 0.4, tokio, tokio-tungstenite,
reqwest, rustls + rustls-platform-verifier, rtrb, UniFFI), Swift 6 / SwiftUI / AudioToolbox /
AVFAudio / AuthenticationServices / Security, XcodeGen, Cloudflare Worker (TypeScript, D1, vitest),
GitHub Actions (`macos-latest`, advisory).

**Spec:** `docs/superpowers/specs/2026-12-19-corevideo-connect-design.md` (sections 2, 3, 6, 7, 8,
10, 11, 12, 13 phase 2). Latency evidence: `docs/spikes/2026-12-latency-budget.md`. SSO design:
`docs/superpowers/plans/2026-12-24-connect-signed-in-joins.md` and CoreVideoPro
`docs/superpowers/specs/2026-12-24-platform-sso-connect-addendum.md`.

## Global Constraints

- Everything in `CLAUDE.md` "Global constraints" holds (Opus 48 kHz; uplink mono 10 ms ~32 kbit/s,
  FEC on, DTX off; downlink stereo 10 ms ~64 kbit/s; client jitter 20-60 ms; DTLS-SRTP + WSS only,
  no unencrypted mode; channel access from show config only; talk gating twice).
- **Done when (spec 13, phase 2):** "iPhone member with headset meets latency target, keeps working
  with the screen off". Target: **LAN 75 ms p95** mouth to ear (spec 2 goal 4), measured with the
  chirp probe; the gate applies to a wired native client (iPhone on wired Ethernet with a wired
  headset); iPhone on Wi-Fi and with AirPods is measured and published, not gated.
- Owner 2026-12-25: builds run on GitHub macOS runners (compile + tests, unsigned:
  `CODE_SIGNING_ALLOWED=NO`); the owner validates and signs on their own Mac with their Apple
  developer account (direct install and/or TestFlight). **No signing key, certificate, provisioning
  profile or Apple ID ever goes into CI or the repo.** `DEVELOPMENT_TEAM` lives only in the
  git-ignored `apple/ConnectiPhone/Config/Local.xcconfig`.
- macOS runner jobs are advisory (`continue-on-error: true`); ubuntu, windows, worker and web gate
  merges. Everything Rust in `connect-core` also builds and tests on ubuntu and windows.
- Phase 3 (Mac app) is a separate plan. `connect-core`, the XCFramework and `ConnectKit` carry a
  macOS slice so it reuses them; no Mac UI here.
- Real-time rules (merged PR #30, server PR #19): no timed UDP reads on any platform (one blocking
  reader thread per socket, no `SO_RCVTIMEO`); network, socket-reader, uplink and playout threads at
  real-time priority (Apple: Mach time-constraint policy; Windows: time critical); the device IO
  callbacks never allocate, lock, log or call Swift.
- Sign-in never weakens the SSO design: Manage's client `connect` and its one redirect URI
  `https://connect.corevideo.io/auth/callback` are unchanged; the SSO grant and person tokens never
  leave the Connect Worker; the app holds only a Connect app session (256-bit, same 12 h idle /
  7 day absolute life as a web session). No Manage change is needed.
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
| 3 | Audio device in Swift + C: one AudioUnit, **Voice-Processing IO only when the output is the built-in receiver or speaker**, plain Remote IO on every headset route; 48 kHz float, preferred IO buffer 5 ms | VPIO on every route (adds processing delay and ducks other audio where no echo path exists); AVAudioEngine (extra graph latency, IO block not real-time-safe in Swift) |
| 4 | Decode on the `playout` thread from an encoded-packet jitter buffer (FEC from the next packet, PLC otherwise); the render callback only copies from a PCM ring and adds sidetone | Decode in the render callback (Opus PLC/FEC work on the IO thread); fixed 20 ms buffer like the test client (no growth on Wi-Fi) |
| 5 | Client jitter target 20 ms start, +10 ms per underrun to 60 ms, −10 ms after 2 s without one by dropping one quiet frame (< −50 dBFS); configurable `JitterConfig` for the Mac low-latency mode later | Time-stretching (codec-quality risk for 10 ms of gain); NetEq port (size) |
| 6 | One rustls provider (aws-lc-rs) installed process-wide; TLS verified by `rustls-platform-verifier` (iOS trust store: user-installed roots for the LAN lab, enterprise roots) | webpki-roots (ignores roots the owner installs; breaks the lab and managed networks) |
| 7 | Minimum **iOS 17.4** (spec said 17+): `ASWebAuthenticationSession.Callback.https` (callback bound to the associated domain, not a hijackable URL scheme) | iOS 17.0 with a custom URL scheme (any app can register it) |
| 8 | App sign-in = Connect's own `/auth/signin?app=1&app_challenge&app_state` in `ASWebAuthenticationSession` (non-ephemeral, so a Safari Manage session signs in with one tap); Connect redeems with Manage exactly as for the web, then 303s to `https://connect.corevideo.io/app/signed-in?code&state` with a 60 s single-use **app code** that the app exchanges with its PKCE verifier at `POST /api/app/token` for an app session | Register a native client in Manage (needs a public token endpoint the addendum rejected; the grant would leave Workers); device-code flow (extra screen and typing for crew) |
| 9 | App session in Keychain, `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` (reconnect works while locked; never synced or backed up); sent as `Authorization: ConnectApp <id>`; a guest `rejoin` per code in Keychain too | UserDefaults (plaintext in backups); `WhenUnlocked` (reconnect with the screen off fails) |
| 10 | Guest links: universal link `https://connect.corevideo.io/j#code` (AASA served by the Worker from `APPLE_APP_ID`), plus paste; Debug builds also accept any `https` origin (LAN lab) | Custom scheme links (not shareable, hijackable) |
| 11 | Background: `UIBackgroundModes = audio`, session `.playAndRecord`, options `[.allowBluetooth, .defaultToSpeaker]`, the unit runs the whole time the member is in a show (silence keeps the app alive) | `.mixWithOthers` (a second call app interrupts us anyway; music under comms on a phone is not a crew need); CallKit (shows a phone call UI for a party line) |
| 12 | Bluetooth: HFP only (`.allowBluetooth`) so AirPods mics work; latency published, not gated | A2DP (phone mic while earbuds play: unusable on a set) |
| 13 | **Out of phase 2:** iOS Push-to-Talk framework, lock-screen talk, APNs paging (spec 8), TURN client in the core (UDP-blocked networks), feed publishing from the phone, low-latency mode (Mac/Windows only). Latched keys stay latched with the screen off; listen always works | PushToTalk framework now (half-duplex, push-woken; conflicts with an always-connected full-duplex listen) |
| 14 | Panel model = Rust port of `web/src/state/panel.ts` (`panel.rs`), held in step by a parity fixture generated from the TS reducer | Re-implement the panel in Swift (three panel models by phase 4) |
| 15 | On-device latency: the core's probe mode swaps the mic for the chirp probe and records its own output; capture/render times are AudioTimeStamp host times corrected by `AVAudioSession.inputLatency`/`outputLatency` (device-reported, as the spike), mapped to the node's clock with `Ping`/`Pong` (`server_t`); `connect-probe` on the owner's wired Mac is the far end; `connect-probe pair` gives each direction's p50/p95 | Acoustic loop rig (needs hardware the owner does not have); round trip through a reflector (adds a second server path to every sample) |
| 16 | LAN lab on the owner's Mac (`tools/lan-lab/`): wrangler dev + dev harness + devnode on loopback behind Caddy `tls internal` on `<mac>.local`, Caddy's root installed on the iPhone | Plain `ws://` on the LAN (breaks "no unencrypted mode"); waiting for the phase 5 box |
| 17 | Xcode project generated by XcodeGen from `project.yml`, the `.xcodeproj` committed (owner opens it with Xcode only); CI regenerates and fails on a diff | Hand-kept `.xcodeproj` (unreviewable diffs); SwiftPM-only app (no iOS app target) |

## Review Focus

1. **Microphone permission denied** (or revoked in Settings mid-show). The member joins listen-only,
   talk keys disabled, still hears (web `no_mic`). Test in Task 8 (`MicDeniedJoinsListenOnly`).
2. **Headset unplugged or Bluetooth drops while a key is latched.** Every key releases, the route
   moves to the speaker with VPIO, nothing is transmitted until the next press. Tests in Task 8
   (`RoutePolicyTests`) and Task 3 (`route_lost_releases_every_key`).
3. **Phone call, Siri or alarm interruption while talking.** Keys release at `.began`; after `.ended`
   the unit restarts and listening resumes with no rejoin; a failed restart shows "Resume". Test in
   Task 8 (`InterruptionTests`).
4. **Network change with the screen off** (Wi-Fi to cellular, Wi-Fi sleep). The core rejoins through
   the Worker within 3 s of `network_changed()`, keys dropped, listen levels restored. Test in
   Task 2 (`network_change_rejoins_and_restores_listens`).
5. **App relaunched with an expired or revoked app session, or a used guest link.** "Signed out"
   with a Sign in action (Keychain entry deleted) or the link's stopped state; never a spinner loop.
   Tests in Task 5 (`signed_out_stops_reconnect`) and Task 10 (`ExpiredSessionShowsSignIn`).

---

## File structure

```
crates/connect-rt/                      real-time thread policy + absolute-deadline sleep (shared by core and test client)
  src/lib.rs                            realtime_thread, sleep_until (moved from connect-testclient)
crates/connect-core/                    the shared native client core (lib: rlib + staticlib)
  Cargo.toml                            crate-type ["lib", "staticlib"]; uniffi; features: none
  src/lib.rs                            uniffi::setup_scaffolding!(), module wiring
  src/audio/mod.rs                      RATE, FRAME, AudioPipe, CaptureEnd, RenderEnd
  src/audio/ffi.rs                      extern "C" cc_audio_capture / cc_audio_render / cc_audio_set_latency / cc_audio_set_route
  src/audio/codec.rs                    UpEncoder (mono 32k VOIP FEC), DownDecoder (stereo, FEC/PLC)
  src/audio/jitter.rs                   JitterConfig, Jitter (encoded packets, adaptive 20-60 ms)
  src/audio/playout.rs                  Playout: jitter -> decode -> tones -> ear fold -> PCM ring
  src/audio/ear.rs                      Ear, EarFold
  src/audio/tones.rs                    Tones (ring, call signal)
  src/audio/softdev.rs                  SoftDevice: software IO clock for tests and connect-probe
  src/net/peer.rs                       str0m peer: offer, answer, host candidates (if-addrs)
  src/net/threads.rs                    socket-reader, net, uplink threads (real-time)
  src/net/control.rs                    WSS control: Hello/Welcome, reader task, pings, NodeClock
  src/net/clock.rs                      NodeClock (Pong -> node-clock offset, min-RTT filter)
  src/session.rs                        Session: one join (control + media + audio), close reasons
  src/panel/mod.rs                      PanelState, PanelEvent, reduce, outbound, tx_enabled (port of panel.ts)
  src/panel/snapshot.rs                 PanelSnapshot (UniFFI records for the UI)
  src/api.rs                            Worker client: place_guest, place_signed_in, fetch_me, redeem_app_code, sign_out
  src/client.rs                         ConnectClient (UniFFI object), ClientListener, ClientState, reconnect loop
  src/probe.rs                          probe mode: ProbeReport, pairing
  src/bin/connect-probe.rs              far-end probe client and `pair`
  src/bin/uniffi-bindgen.rs             uniffi bindgen at the pinned version
  examples/core-testnode.rs             in-process node + test tokens for the Swift FFI e2e (dev only)
  tests/{audio,session_e2e,panel,api,client_e2e,probe_e2e}.rs
tests/fixtures/panel-parity.json        event sequences + expected outbound/tx from the TS reducer
tests/latency-budget.toml               + core_path_p95_ms
web/src/state/parity.test.ts            writes/checks tests/fixtures/panel-parity.json
services/connect/
  migrations/0008_app_sessions.sql      web_logins.app, web_sessions.kind, app_codes
  src/web/app.ts                        app sign-in branch, POST /api/app/token, /api/app/signout, ConnectApp auth
  src/web/aasa.ts                       GET /.well-known/apple-app-site-association
  test/appAuth.test.ts, test/aasa.test.ts
apple/
  scripts/build-core.sh                 cargo builds -> build/ConnectCoreFFI.xcframework + generated Swift
  ConnectKit/Package.swift              ConnectCoreFFI (binary), ConnectCore (bindings), ConnectAudioC (C callbacks), ConnectKit
  ConnectKit/Sources/ConnectAudioC/     io_callbacks.c, include/connect_audio.h
  ConnectKit/Sources/ConnectKit/        PanelStore, AudioRoutePolicy, LinkPolicy, KeychainStore, AppSignIn
  ConnectKit/Tests/ConnectKitTests/
  ConnectiPhone/project.yml             XcodeGen spec; ConnectiPhone.xcodeproj (generated, committed)
  ConnectiPhone/Config/Base.xcconfig    includes optional Local.xcconfig (git-ignored)
  ConnectiPhone/Sources/{App,Audio,Views,Probe}/
  ConnectiPhone/{Info.plist,ConnectiPhone.entitlements,PrivacyInfo.xcprivacy}
  ConnectiPhone/UITests/
tools/lan-lab/                          lan-lab.sh, Caddyfile.tmpl, seed.ts (owner's Mac only)
docs/apple/iphone-build-sign-install.md owner-facing step by step
docs/design/iphone-panel.md, docs/design/mockups/iphone-*.html|png
docs/proof/2026-12-iphone-latency.md    acceptance numbers
.github/workflows/ci.yml                + job `apple` (macos-latest, advisory)
```

## Shared interfaces (referenced by tasks)

**C audio ABI** (`apple/ConnectKit/Sources/ConnectAudioC/include/connect_audio.h`, implemented in
`crates/connect-core/src/audio/ffi.rs`). All four are wait-free, allocation-free, never panic across
the boundary (an internal fault writes silence and counts it):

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
    pub fn network_changed(&self);
    pub fn audio_interrupted(&self, began: bool);
    pub fn route_changed(&self, route: Route, lost_previous: bool);
    pub fn audio_port(&self) -> Arc<AudioPort>;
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
#[derive(uniffi::Enum)] pub enum ClientState {
    Placing, Starting { retry_after_s: u32 }, Connecting, Live, Reconnecting { attempt: u32 },
    Stopped { reason: StopReason },
}
#[derive(uniffi::Enum)] pub enum StopReason {
    Left, SignedOut, NotOnShow, NotOpen, AtCapacity, LinkInvalid, UpdateRequired, ServerError, GaveUp,
}
// api.rs (async, tokio runtime owned by the core)
pub async fn redeem_app_code(origin: String, code: String, verifier: String) -> Result<AppSession, AccountError>;
pub async fn fetch_me(origin: String, app_session: String) -> Result<Me, AccountError>;
pub async fn sign_out(origin: String, app_session: String) -> Result<(), AccountError>;
#[derive(uniffi::Record)] pub struct AppSession { pub session: String, pub person_name: String, pub expires_at: u64 }
#[derive(uniffi::Error)] pub enum AccountError { SignedOut, InvalidCode, Unavailable, Network }
// Me / MeShow mirror web/src/net/me.ts (shows with name, org name when multi_org, live, joinable, starts_at).
```

**Worker app endpoints** (Task 4; all `no-store`, `no-referrer`, `AUTH_LIMIT` per IP):

| Route | Request | Answer |
|---|---|---|
| `GET /auth/signin?app=1&app_challenge=C&app_state=S[&provider=]` | C, S: exactly 43 chars `[A-Za-z0-9_-]` | as today (302 to Manage), login row carries `{C,S}` |
| `GET /auth/callback` (app login) | unchanged checks | 303 `/app/signed-in?code=<256-bit>&state=S`; failure 303 `/app/signed-in?error=failed&state=S` |
| `POST /api/app/token` | `{code, verifier}` | 200 `{session, person:{id,name}, expires_at}`; 400 `invalid_grant` |
| `GET /api/me`, `POST /api/join {show}` | `Authorization: ConnectApp <session>` | as the session path, no Origin check, app rows only |
| `POST /api/app/signout` | `Authorization: ConnectApp <session>` | 204 always; grant revoked best effort |
| `GET /app/signed-in` | — | 404, empty body |
| `GET /.well-known/apple-app-site-association` | — | JSON (below); 404 when `APPLE_APP_ID` is empty |

```json
{"applinks":{"details":[{"appIDs":["<APPLE_APP_ID>"],"components":[{"/":"/j","#":"?*"}]}]},
 "webcredentials":{"apps":["<APPLE_APP_ID>"]}}
```

---

### Task 1: connect-rt and the connect-core audio path

**Files:**
- Create: `crates/connect-rt/{Cargo.toml,src/lib.rs}`, `crates/connect-core/Cargo.toml`, `crates/connect-core/src/{lib.rs,audio/*.rs}`, `crates/connect-core/tests/audio.rs`
- Modify: `Cargo.toml` (members, workspace deps `rtrb`, `uniffi`), `crates/connect-testclient/src/lib.rs` (use `connect_rt`, delete its `realtime_thread`/`sleep_until`), `CLAUDE.md`, `README.md`

**Interfaces:**
- Produces: `connect_rt::realtime_thread() -> bool` (true when the policy was applied; Apple = `target_vendor = "apple"`, so iOS too), `connect_rt::sleep_until(deadline: Instant, spin_us: u64)`.
- Produces: `audio::{RATE = 48_000, FRAME = 480}`, `AudioPipe::new(cfg: JitterConfig) -> (AudioPipe, CaptureEnd, RenderEnd)`; `CaptureEnd::push(&mut self, mono: &[f32], first_sample_host_ns: u64)`; `RenderEnd::pull(&mut self, lr: &mut [f32], first_sample_host_ns: u64)`; `AudioPipe::take_frame(&mut self) -> Option<CapturedFrame { pcm: [f32; 480], host_ns: u64 }>` (uplink side); `AudioPipe::uplink_waker(&self, t: std::thread::Thread)` (capture unparks it per 480 samples).
- Produces: `UpEncoder::new() -> UpEncoder`, `encode(&mut self, pcm: &[f32; 480], out: &mut [u8]) -> usize`; `DownDecoder::new() -> DownDecoder`, `decode(&mut self, payload: Option<&[u8]>, fec: bool, out: &mut [f32; 960]) -> usize`.
- Produces: `JitterConfig { min_ms: u32, max_ms: u32 }` (`Default` = 20/60); `Jitter::push(&mut self, seq: u64, rtp_ts: u32, payload: &[u8])`, `Jitter::pop(&mut self) -> Pop` with `enum Pop<'a> { Frame(&'a [u8]), Lost { next: Option<&'a [u8]> }, Empty }`, `Jitter::target_ms(&self) -> u32`, `Jitter::underruns(&self) -> u64`.
- Produces: `Playout::fill(&mut self, ring: &mut rtrb::Producer<f32>)` (keeps `target_ms + 5 ms` of stereo PCM in the ring); `EarFold::set(&mut self, ear: Ear)`, `EarFold::apply(&mut self, lr: &mut [f32])`; `Tones::ring(&mut self, on: bool)`, `Tones::signal(&mut self)`, `Tones::mix(&mut self, lr: &mut [f32])`; `SoftDevice::start(capture: CaptureEnd, render: RenderEnd, period_frames: u32, source: Box<dyn FnMut(&mut [f32]) + Send>) -> SoftDevice` (real-time thread, absolute deadlines, records what it rendered with times).
- Produces: the four `cc_audio_*` functions (Shared interfaces).

- [ ] **Step 1: Write the failing tests** in `crates/connect-core/tests/audio.rs`:
  - `encoder_settings_match_spec`: `UpEncoder` reports mono, 48000, bitrate 32000, VOIP, inband FEC 1, packet loss 5, DTX 0, and every frame of 1 s of the chirp probe encodes to a 10 ms packet (`opus_packet_get_samples_per_frame == 480`).
  - `jitter_starts_at_20_and_grows_on_underrun`: target 20; one `pop` with nothing due → `Pop::Empty`, target 30; three more underruns → 60 and no higher.
  - `jitter_drains_only_quiet_frames`: at target 40 after 2 s of no underrun with loud frames the depth stays; with a frame under −50 dBFS one frame is dropped and target is 30; never below `min_ms`.
  - `jitter_skips_padding_sequence_numbers`: seq 10, 11 empty payload, 12 with RTP time continuing from 10 → pops `Frame, Frame` (no `Lost`).
  - `jitter_reports_lost_with_next_for_fec`: seq 10, 12 → `Frame`, `Lost { next: Some(12's payload) }`, `Frame`.
  - `ear_left_folds_mono_into_left`: input L=0.5 R=0.1 after the 480-sample ramp → L=0.3, R=0.0; Right mirrors; Both is identity; the ramp is linear over exactly 480 samples (no step above 1/480 of the change per sample).
  - `tones_match_web`: `ring` = 1046.5 Hz at 0 s and 1318.5 Hz at 0.18 s, 0.14 s each, peak 0.18, every 2 s; `signal` = 3 beeps of 1760 Hz, 0.07 s, gaps 0.06 s, peak 0.16; 10 ms ramps (values from `web/src/ui/ring.ts`, `signal.ts`); tones pass through `EarFold` like the mix.
  - `sidetone_only_on_headset_routes`: `cc_audio_set_route(SPEAKER)` with sidetone −12 dB → render output has no capture energy; `HEADSET` → capture appears at −12 dB ± 0.1 within one callback.
  - `render_callback_never_allocates`: with a counting global allocator, 10 s of `cc_audio_capture` + `cc_audio_render` at 240 frames allocate 0 times on the calling thread.
  - `softdevice_plays_through_playout`: a `SoftDevice` at 240 frames rendering a `Jitter` fed with 2 s of encoded probe from a 10 ms producer → `chirp::detect_onsets` finds every burst, none missing.
- [ ] **Step 2: Run** `cargo test -p connect-core --test audio` — FAIL (crate does not exist).
- [ ] **Step 3: Implement** `connect-rt` (moved code, unchanged behaviour; `#[cfg(target_vendor = "apple")]` for the Mach policy), then `connect-core` `audio/*`. Rings are `rtrb` SPSC (capture mono 200 ms, render stereo 200 ms, sidetone 20 ms). `cc_audio_render` copies from the render ring, writes silence on underrun (counted), adds sidetone from the sidetone ring, and unparks the playout thread. `crate-type = ["lib", "staticlib"]`. Workspace adds `rtrb` and `uniffi` (exact version pinned).
- [ ] **Step 4: Run** `cargo test -p connect-core --test audio && cargo test -p connect-testclient && cargo clippy --workspace --all-targets -- -D warnings` — PASS.
- [ ] **Step 5: Commit** `feat(core): connect-rt and the connect-core audio path` and update `CLAUDE.md` Documents (this plan) and Layout (connect-rt, connect-core audio).

### Task 2: connect-core session over the real node

**Files:**
- Create: `crates/connect-core/src/net/{peer,threads,control,clock}.rs`, `src/session.rs`, `tests/session_e2e.rs`
- Modify: `crates/connect-core/Cargo.toml` (str0m, tokio, tokio-tungstenite, rustls, rustls-platform-verifier, if-addrs; dev: connect-server, connect-testclient, chirp), `tests/latency-budget.toml`, `CLAUDE.md`

**Interfaces:**
- Consumes: Task 1 `AudioPipe`, `UpEncoder`, `Jitter`, `Playout`, `SoftDevice`, `connect_rt`.
- Produces: `Session::join(node_ws: Url, token: &str, ice: &[IceServer], pipe: AudioPipe, events: Sender<SessionEvent>) -> Result<Session, JoinError>` (blocks until `Welcome` and media connected, 10 s); `Session::send(&self, m: ClientMsg)`; `Session::set_tx(&self, on: bool)` (Gate 1: the uplink thread sends nothing while false); `Session::close(self)`; `enum SessionEvent { Msg(ServerMsg), Closed(CloseReason) }`; `enum CloseReason { WsClosed, MediaLost, Refused(ErrorCode) }`; `enum JoinError { Refused(ErrorCode), Timeout, Network(String) }`.
- Produces: `NodeClock::on_pong(&mut self, t_sent_ms: f64, server_t: f64, t_recv_ms: f64)`, `NodeClock::to_node_ms(&self, host: Instant) -> Option<f64>`, `NodeClock::rtt_ms(&self) -> Option<f64>` (offset from the minimum-RTT pong of the last 10 s; pings every 2 s).
- Produces: `latency-budget.toml` key `core_path_p95_ms = 70` (server path gate 44 + client jitter floor 20 + one 5 ms IO period, rounded up).

- [ ] **Step 1: Write the failing tests** in `tests/session_e2e.rs` (node from `connect_server::run_for_test`, show and tokens from `#[path = "../../connect-server/tests/common/mod.rs"] mod common;`, a two-channel show; core listeners use `SoftDevice` at 240 frames):
  - `core_hears_testclient_on_its_channel`: test client latches 1 and sends the probe 30 s; core member listening on 1 detects ≥ 90% of bursts in what its `SoftDevice` rendered.
  - `core_isolated_from_other_channel`: core member on channel 2 only: zero detections and render RMS below −60 dBFS while the talker is on 1; positive control on 2 heard.
  - `core_sends_nothing_without_key`: core with `set_tx(false)` for 5 s: the node's `Stats` count 0 audio packets from that session; `set_tx(true)` → the test client on its channel detects the core's probe source.
  - `core_path_latency_within_budget`: 60 bursts, talker phase swept across the tick; emit = test client capture time of the onset; receive = the core's `SoftDevice` render time of the onset sample; prints p50/p95; p95 ≤ `core_path_p95_ms`.
  - `uplink_loss_survives`: 5% seeded loss on the core's uplink → test client detects ≥ 90%.
  - `node_clock_offset_is_small_on_loopback`: after 3 pongs, `|to_node_ms(now) − node now_ms| < 2`.
  - `socket_reader_has_no_timeout`: `threads.rs` reader socket `read_timeout()` is `None` (asserted through a `#[cfg(test)]` accessor).
  - `close_reasons`: node shutdown → `Closed(WsClosed)`; media blocked by dropping the socket reader's datagrams for 3 s → `Closed(MediaLost)`; bad token → `JoinError::Refused(BadToken)`.
- [ ] **Step 2: Run** `cargo test -p connect-core --test session_e2e -- --show-output` — FAIL.
- [ ] **Step 3: Implement.** `peer.rs`: one `SendRecv` audio m-line (no feed m-line), one UDP socket bound `0.0.0.0:0`, host candidates from `if-addrs` (IPv4, non-loopback; loopback only when the node is loopback). `threads.rs` mirrors the test client: `cc-sock-rx` (blocking `recv_from`, no timeout) → channel → `cc-net` (owns `Rtc`, woken by a 1-byte waker datagram); `cc-uplink` waits on unpark from capture, encodes 480-sample frames while tx is on, hands RTP to `cc-net`; `cc-playout` fills the render ring. All four call `connect_rt::realtime_thread()` first. `control.rs`: tokio-tungstenite over rustls (aws-lc-rs provider, `rustls-platform-verifier`), reader task reads the whole time, `Ping` every 2 s. MediaLost = no downlink RTP for 3 s after connect.
- [ ] **Step 4: Run** `cargo test -p connect-core --test session_e2e -- --show-output` — PASS on ubuntu, windows (CI gates) and macOS (advisory); record the printed p50/p95 in the PR description.
- [ ] **Step 5: Commit** `feat(core): session over WSS + str0m with real-time threads` with `CLAUDE.md` updated (connect-core session, the new budget key, the real-time thread list).

### Task 3: connect-core panel model (port of the web reducer)

**Files:**
- Create: `crates/connect-core/src/panel/{mod.rs,snapshot.rs}`, `crates/connect-core/tests/panel.rs`, `web/src/state/parity.test.ts`, `tests/fixtures/panel-parity.json`
- Modify: `CLAUDE.md`

**Interfaces:**
- Consumes: `connect_proto::{ServerMsg, ClientMsg, ShowView, ...}`.
- Produces: `PanelState` (fields of `web/src/state/panel.ts` `PanelState`, snake_case, maps as `BTreeMap`), `PanelEvent` (every `PanelEvent` variant of panel.ts, plus `RouteLost`), `PanelState::initial(w: &Welcome, mic: Mic) -> PanelState`, `reduce(prev: &PanelState, e: &PanelEvent) -> PanelState`, `outbound(prev: &PanelState, next: &PanelState) -> Vec<ClientMsg>`, `tx_enabled(s: &PanelState) -> bool`, constants `TAP_LATCH_MS = 260`, `MIN_LEVEL_DB = -60`, `MAX_LEVEL_DB = 6`, `RING_TIMEOUT_MS = 30_000`, `SIGNAL_FLASH_MS = 3_000`, `SIGNAL_EVERY_MS = 3_000`.
- Produces: `PanelInput` (UniFFI enum: the user-event subset of `PanelEvent` without `at`), `PanelSnapshot` (UniFFI record: show name, role, link, mic, strips in show order with talk mode/listen/level/talkers' names/signal flash, calls, feeds (listen side), IFB keys, reply target label, all-talk, crew with talking and mic-killed flags, controller, tally, killed_by name) built by `snapshot(&PanelState) -> PanelSnapshot`.

- [ ] **Step 1: Write the parity generator and the failing Rust tests.** `web/src/state/parity.test.ts` drives the TS reducer through 12 named scripts (welcome + latch/tap-latch/momentary on 3 channels; listen and level clamps; call start/answer/end and node-ended calls; IFB press/latch; all-talk press/latch without grant; reply press bound then target change then release; call signal send twice within 3 s and `RateLimited`; mic kill received then next press; feed listen level/pan set-only-once; tally program→no signal; config change revoking talk while latched; `release_all`) and records after every event `{outbound, tx}`; with `REGENERATE=1` it writes `tests/fixtures/panel-parity.json`, otherwise it fails when the file differs. `crates/connect-core/tests/panel.rs`:
  - `parity_fixture_matches` replays every script and asserts identical `outbound` JSON and `tx_enabled` after each event.
  - Port every test in `web/src/state/panel.test.ts` with the same name in snake_case.
  - `route_lost_releases_every_key`: latched talk on 2 channels, latched IFB, all-talk, call key down → `RouteLost` → `tx_enabled == false` and `outbound` has the matching `Up`/`Unlatch`/`CallKey{down:false}` messages; calls stay up.
  - `snapshot_orders_strips_by_show`: strips follow `channels` order and carry the roster names of `talking`.
- [ ] **Step 2: Run** `REGENERATE=1 npm test -w web -- parity` then `cargo test -p connect-core --test panel` — Rust FAIL.
- [ ] **Step 3: Implement** `panel/mod.rs` as a line-for-line port (same event semantics, same clamps); `RouteLost` = `release_all`. `snapshot.rs` maps state to records.
- [ ] **Step 4: Run** `npm test -w web && cargo test -p connect-core --test panel` — PASS.
- [ ] **Step 5: Commit** `feat(core): panel model ported from the web reducer, parity fixture`; `CLAUDE.md`: "change `web/src/state/panel.ts` and `crates/connect-core/src/panel` together; regenerate the parity fixture".

### Task 4: Worker app sign-in and Apple app site association

**Files:**
- Create: `services/connect/migrations/0008_app_sessions.sql`, `services/connect/src/web/{app.ts,aasa.ts}`, `services/connect/test/{appAuth.test.ts,aasa.test.ts}`
- Modify: `services/connect/src/web/{auth.ts,session.ts,me.ts}`, `services/connect/src/join.ts`, `services/connect/src/index.ts`, `services/connect/wrangler.jsonc` (`APPLE_APP_ID: ""`, `run_worker_first` + `"/app/*"`), `worker-configuration.d.ts`, `CLAUDE.md`

**Interfaces:**
- Consumes: existing `createWebSession`, `loadWebSession`, `seal`, `randomId`, `sha256Hex`, `AUTH_HEADERS`, PlatformSso redeem/revoke.
- Produces: the Worker app endpoints and AASA (Shared interfaces). Migration: `web_logins.app TEXT` (JSON `{challenge, state}` or NULL), `web_sessions.kind TEXT NOT NULL DEFAULT 'web' CHECK (kind IN ('web','app'))`, table `app_codes(code_hash TEXT PRIMARY KEY, challenge TEXT NOT NULL, sealed TEXT NOT NULL, expires_at INTEGER NOT NULL) STRICT` (60 s; `sealed` = the `SsoGranted` sealed under HKDF(code); swept by the minute cron). `loadAppSession(req, db, nowS) -> WebSession | null` (header only, `kind = 'app'`); `loadWebSession` loads only `kind = 'web'`.

- [ ] **Step 1: Write the failing tests** (`appAuth.test.ts`, `FakePlatform`):
  - `app signin stores challenge and state`: valid C/S → 302 to Manage with the same `redirect_uri` `${PUBLIC_ORIGIN}/auth/callback` and client `connect` as the web; C or S of 42 or 44 chars, or with `+` → 400.
  - `app callback answers an app code, sets no session cookie`: 303 to `/app/signed-in?code=…&state=S`; no `__Host-cc_session` in `set-cookie`; one `app_codes` row; no `web_sessions` row yet.
  - `token exchange needs the verifier`: wrong verifier → 400 `invalid_grant` and the code is spent (a second try with the right verifier also 400); right verifier → 200 with a 43-char session, one `kind='app'` row.
  - `app code expires after 60 s` and `is single use`.
  - `ConnectApp joins without Origin`; `a web cookie never authorizes as ConnectApp` and `a ConnectApp id in the cookie is refused`; `unknown Authorization scheme is 401`; `Bearer path unchanged` (existing tests still pass).
  - `me with ConnectApp lists the same shows as the cookie path` (same person, same seed).
  - `app signout revokes the grant and deletes the row; 204 when unknown`.
  - `app callback failure redirects with error and state`, `/app/signed-in is 404 no-store`, `no code, verifier or session in any log line` (console spy over the whole flow).
  - `aasa.test.ts`: empty `APPLE_APP_ID` → 404; set → `content-type: application/json`, body exactly the Shared-interfaces JSON, no redirect.
- [ ] **Step 2: Run** `npm test -w services/connect -- appAuth aasa` — FAIL.
- [ ] **Step 3: Implement** `app.ts` and `aasa.ts`; `join.ts` dispatches on the Authorization scheme (`Bearer` → token path, `ConnectApp` → app session path, absent → cookie path, other → 401); `me.ts` accepts either session kind via the matching loader; regenerate types (`npm run types -w services/connect`).
- [ ] **Step 4: Run** `npm run typecheck -w services/connect && npm test -w services/connect` — PASS.
- [ ] **Step 5: Commit** `feat(worker): app sign-in (app code + PKCE), ConnectApp sessions, AASA`. Deploy only on the owner's yes, together with `APPLE_APP_ID` = `<TEAM_ID>.io.corevideo.connect` (owner supplies the Team ID).

### Task 5: connect-core client facade, Worker client and reconnect

**Files:**
- Create: `crates/connect-core/src/{api.rs,client.rs}`, `crates/connect-core/tests/{api.rs,client_e2e.rs}`, `crates/connect-core/src/bin/uniffi-bindgen.rs`
- Modify: `crates/connect-core/Cargo.toml` (reqwest without default provider, wiremock dev-dep), `CLAUDE.md`

**Interfaces:**
- Consumes: Task 2 `Session`, Task 3 `PanelState`/`reduce`/`outbound`/`tx_enabled`/`snapshot`, Task 4 endpoints.
- Produces: `place_guest(origin: &Url, code: &str, name: &str, rejoin: Option<&str>) -> Result<GuestPlacement { placement: Placement, rejoin: Option<String> }, PlaceError>`, `place_signed_in(origin: &Url, app_session: &str, show: &str) -> Result<Placement, PlaceError>`, `Placement { node: Url, token: String, ice: Vec<IceServer> }`, `PlaceError` ↔ `StopReason`; the UniFFI surface (Shared interfaces).

- [ ] **Step 1: Write the failing tests.** `tests/api.rs` (wiremock), the same answers as `web/src/net/join.ts`:
  - `guest_202_retries_after_retry_after_up_to_180_s` (paused tokio clock), `guest_503_at_capacity_never_loops`, `guest_429_waits_retry_after`, `guest_404_is_link_invalid`, `guest_rejoin_refused_falls_back_to_fresh_once`, `guest_body_carries_code_only_in_json` (no code in the URL).
  - `signed_in_sends_connectapp_header_and_no_cookie`, `signed_in_401_is_signed_out`, `403_not_on_show`, `409_not_open`, `503_platform_unavailable_is_server_error`.
  - `redeem_app_code_maps_400_to_invalid_code`.
  `tests/client_e2e.rs` (in-process node + a wiremock "Worker" whose `/api/guest` answers the node and fresh test tokens):
  - `join_reaches_live_and_publishes_snapshots`: `Placing → Connecting → Live`; first `on_panel` has both strips.
  - `talk_key_gates_uplink`: `input(Press{1})` → node sees audio; release → none for 1 s (node `Stats`).
  - `network_change_rejoins_and_restores_listens`: listen level −12 on channel 2, latch 1, `network_changed()` → `Reconnecting` then `Live` within 3 s; no key latched afterwards; node receives `Listen{2, on, -12}` after the new `Welcome`.
  - `draining_replaces_once`: node answers `Draining` → one new placement, then `Live`.
  - `signed_out_stops_reconnect`: after a WS drop the Worker answers 401 → `Stopped{SignedOut}`, no further requests.
  - `bad_version_is_update_required`, `on_rejoin_fires_with_the_guest_credential`, `leave_releases_and_closes` (node session count back to 0 within 1 s).
  - `interruption_releases_keys`: `audio_interrupted(true)` → `tx_enabled` false and the latched key's `Unlatch` sent; `audio_interrupted(false)` → still Live, keys still released.
- [ ] **Step 2: Run** `cargo test -p connect-core --test api --test client_e2e` — FAIL.
- [ ] **Step 3: Implement.** `client.rs` runs one tokio runtime (2 workers) owned by `ConnectClient`; a client task owns `PanelState`, applies `PanelInput` and `SessionEvent`s through `reduce`, sends `outbound` and `set_tx(tx_enabled)`, snapshots to the listener at most every 33 ms. Reconnect: on `Closed(WsClosed|MediaLost)` or `network_changed()`, re-place through the same path (guest with the stored rejoin), backoff 0.5, 1, 2, 4, 5 s, give up after 180 s → `Stopped{GaveUp}`; after `Welcome` re-send listen on/level and feed listens the panel held, never keys. Callbacks to Swift are made from the client task, never from a real-time thread. `bin/uniffi-bindgen.rs` = `uniffi::uniffi_bindgen_main()`. Plain `http`/`ws` is accepted only for loopback origins and nodes (tests, `core-testnode`); anything else must be `https`/`wss` (`PlaceError::Insecure` → `StopReason::LinkInvalid`), pinned by `plain_http_refused_off_loopback`.
- [ ] **Step 4: Run** `cargo test -p connect-core && cargo clippy --workspace --all-targets -- -D warnings` — PASS.
- [ ] **Step 5: Commit** `feat(core): ConnectClient facade, Worker client, reconnect`.

### Task 6: Apple packaging, ConnectKit and the `apple` CI job

**Files:**
- Create: `apple/scripts/build-core.sh`, `apple/ConnectKit/Package.swift`, `apple/ConnectKit/Sources/ConnectAudioC/{io_callbacks.c,include/connect_audio.h,include/module.modulemap}`, `apple/ConnectKit/Sources/ConnectKit/{PanelStore.swift,LinkPolicy.swift,KeychainStore.swift}`, `apple/ConnectKit/Tests/ConnectKitTests/{FFITests.swift,LinkPolicyTests.swift,KeychainStoreTests.swift}`, `crates/connect-core/examples/core-testnode.rs`, `apple/.gitignore` (`build/`, `**/Local.xcconfig`)
- Modify: `.github/workflows/ci.yml` (job `apple`), `CLAUDE.md`, `README.md`

**Interfaces:**
- Consumes: Task 5 UniFFI surface, Task 1 C ABI.
- Produces: `apple/build/ConnectCoreFFI.xcframework` (slices `ios-arm64`, `ios-arm64-simulator`, `macos-arm64`; static `libconnect_core.a` + UniFFI header/modulemap) and `apple/build/generated/connect_core.swift`; Swift module `ConnectCore` (bindings), `ConnectAudioC` (`cc_input_proc`, `cc_render_proc`: `AURenderCallback`s whose refCon is a `CcIoContext { AudioUnit unit; CcAudio *audio; AudioBufferList *scratch; }` preallocated for 4096 frames), `ConnectKit`: `@MainActor final class PanelStore: ObservableObject { @Published var panel: PanelSnapshot?; @Published var state: ClientState }` implementing `ClientListener` (hops to the main actor), `LinkPolicy.parse(_ url: URL, allowAnyHTTPSOrigin: Bool) -> GuestLink?` (`GuestLink { origin: URL; code: String }`, code from the fragment only, 22+ chars `[A-Za-z0-9_-]`), `KeychainStore` (`set/get/delete(account:)`, service `io.corevideo.connect`, `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`, `kSecAttrSynchronizable = false`).
- Platforms in `Package.swift`: `.iOS("17.4")`, `.macOS(.v14)`.

- [ ] **Step 1: Write the failing tests.**
  - `FFITests.testJoinsTestNodeAndPressesKey` (macOS host only): launches `target/debug/examples/core-testnode` (starts `run_for_test` with a two-channel show and a loopback axum server answering `POST /api/guest` with `{node, token, ice: []}`, then prints `{"origin":…,"code":…}`), `ConnectClient(origin:listener:)`, `joinGuest`, waits for `.live` and a panel with 2 strips, `input(.press(channel: 1))` → snapshot strip 1 talk is momentary; `leave()` → `.stopped(.left)`.
  - `LinkPolicyTests`: `https://connect.corevideo.io/j#abc…` → code; query-string code rejected; another origin rejected unless `allowAnyHTTPSOrigin`; `http://` always rejected.
  - `KeychainStoreTests.testRoundTripAndAccessibility`: stored item's `kSecAttrAccessible` equals `AfterFirstUnlockThisDeviceOnly`, not synchronizable; delete removes it.
- [ ] **Step 2: Run** `apple/scripts/build-core.sh && (cd apple/ConnectKit && swift test)` on a Mac — FAIL (no package).
- [ ] **Step 3: Implement.** `build-core.sh` (bash, `set -euo pipefail`): `rustup target add aarch64-apple-ios aarch64-apple-ios-sim aarch64-apple-darwin` if missing; `cargo build -p connect-core --release --target <each>`; `cargo run -p connect-core --bin uniffi-bindgen -- generate --library <darwin .a> --language swift --out-dir apple/build/generated`; `xcodebuild -create-xcframework`; sources `~/.cargo/env` so Xcode build phases find cargo; `IPHONEOS_DEPLOYMENT_TARGET=17.4`, `MACOSX_DEPLOYMENT_TARGET=14.0`. `io_callbacks.c` calls `AudioUnitRender` into the preallocated scratch then `cc_audio_capture`, and `cc_audio_render` straight into `ioData`; no Objective-C, no allocation.
- [ ] **Step 4: CI job `apple`** (`runs-on: macos-latest`, `continue-on-error: true`, after the Rust toolchain step): `apple/scripts/build-core.sh`; `cargo build -p connect-core --example core-testnode`; `swift test --package-path apple/ConnectKit`; upload `apple/build/ConnectCoreFFI.xcframework` as artifact `connect-core-xcframework`. Run it on the PR — PASS expected; a runner flake is re-run, never a merge blocker.
- [ ] **Step 5: Commit** `feat(apple): XCFramework build, ConnectKit, advisory apple CI job`; `CLAUDE.md` gains an "Apple" layout block and the build commands.

### Task 7: iPhone panel mockup (owner gate)

**Files:**
- Create: `docs/design/iphone-panel.md`, `docs/design/mockups/iphone-panel.html`, `docs/design/mockups/iphone-*.png` (idle, talking, call, keys row + IFB, tally program, killed, reconnecting, Your shows, sign-in; dark and light; 390×844 and 375×667)

- [ ] **Step 1:** Load `impeccable`; read `docs/design/web-panel.md` (Direction A tokens, colour roles: red program, green preview/health only, blue private calls) and the web panel screenshots in `target/e2e-browser/shots/` from a local e2e run.
- [ ] **Step 2:** Draw the screens: channel strips as full-width rows (talk key ≥ 56 pt tall on the trailing side, listen toggle + level), the Keys row (Reply, All talk, IFB keys) and calls docked at the foot within thumb reach, crew row, tally as a 6 pt edge + chip, Comms ear (Both · Left · Right) and sidetone in a settings sheet, "Audio interrupted"/"Reconnecting"/"Mic off · <name>" bars. Labels and status only.
- [ ] **Step 3:** Comms-domain check (every key reachable one-handed with a headset on; latched vs momentary distinguishable without colour; tally never colour-only) and VoiceOver plan per control (label, value, traits, a latch action for momentary keys).
- [ ] **Step 4:** Commit `docs(design): iPhone panel mockup`, push, ask the owner to review the PNGs. **No SwiftUI panel work (Tasks 8-10 UI) starts before the owner approves**; record the approval and any changes in `iphone-panel.md`.

### Task 8: iPhone app: shell, audio engine, background, guest join, channel panel, owner install doc

**Files:**
- Create: `apple/ConnectiPhone/project.yml`, generated `apple/ConnectiPhone/ConnectiPhone.xcodeproj`, `Config/{Base.xcconfig,Local.xcconfig.example}`, `Info.plist`, `ConnectiPhone.entitlements`, `PrivacyInfo.xcprivacy`, `Sources/App/{ConnectApp.swift,AppModel.swift}`, `Sources/Audio/{AudioEngine.swift,AudioSessionController.swift}`, `Sources/Views/{JoinView.swift,PanelView.swift,StripRow.swift,StatusBars.swift}`, `apple/ConnectKit/Sources/ConnectKit/AudioRoutePolicy.swift`, `apple/ConnectKit/Tests/ConnectKitTests/{RoutePolicyTests.swift,InterruptionTests.swift}`, `apple/ConnectiPhone/UITests/{PanelUITests.swift}`, `docs/apple/iphone-build-sign-install.md`
- Modify: `.github/workflows/ci.yml` (`apple` job: xcodegen check, simulator build/test, device build), `CLAUDE.md`, `README.md`

**Interfaces:**
- Consumes: Task 6 `ConnectKit`, `ConnectAudioC`, `ConnectCore`; Task 7 approved mockup.
- Produces: `AudioRoutePolicy.decide(outputs: [AVAudioSession.Port], inputs: [AVAudioSession.Port]) -> RouteDecision { route: Route; voiceProcessing: Bool; mode: AVAudioSession.Mode }` (built-in receiver/speaker → `.speaker`, VPIO, `.voiceChat`; headphones/headsetMic/usbAudio/lineOut → `.headset`, no VPIO, `.default`; bluetoothHFP/LE → `.bluetooth`, no VPIO, `.default`); `AudioEngine.start(port: AudioPort) throws`, `.stop()`, `.rebuild(for: RouteDecision) throws`; `AudioSessionController` (activates the session, observes `routeChangeNotification`, `interruptionNotification`, `mediaServicesWereResetNotification`, calls `route_changed`/`audio_interrupted`, `set_mic`); `AppModel` (one `ConnectClient`, the current `GuestLink`, rejoin in Keychain via `on_rejoin`, `NWPathMonitor` → `network_changed()`).
- Bundle id `io.corevideo.connect`; deployment target 17.4; `UIBackgroundModes = [audio]`; `NSMicrophoneUsageDescription` = "Talk on your intercom channels."; `NSLocalNetworkUsageDescription` = "Connect to an intercom on this network."; entitlements `com.apple.developer.associated-domains = [applinks:connect.corevideo.io, webcredentials:connect.corevideo.io]`; `PrivacyInfo.xcprivacy` declares UserDefaults reason `CA92.1`, no tracking, no collected data. Session: `.playAndRecord`, options `[.allowBluetooth, .defaultToSpeaker]`, `setPreferredSampleRate(48_000)`, `setPreferredIOBufferDuration(0.005)`; the actual values go to `cc_audio_set_latency` after each activation and route change.

- [ ] **Step 1: Write the failing tests.**
  - `RoutePolicyTests`: one case per port type above; `testUnpluggedHeadsetGoesToSpeakerWithVPIO`.
  - `InterruptionTests` (fake `ConnectClient` protocol + fake engine): `.began` → `audio_interrupted(true)` before the unit stops; `.ended` with or without `shouldResume` → reactivation tried, `audio_interrupted(false)`; reactivation throws → state `resumeNeeded` (the "Resume" action); `routeChange` with reason `.oldDeviceUnavailable` → `route_changed(.speaker, lostPrevious: true)` before `rebuild`; `mediaServicesWereReset` → full rebuild.
  - `MicDeniedJoinsListenOnly`: permission `.denied` → `set_mic(false)` before join; UI test with fixture launch argument `-fixture panel-nomic` shows talk keys disabled.
  - `PanelUITests.testStripsMatchFixture` and `testAccessibilityAudit` (`XCUIApplication.performAccessibilityAudit()` on the fixture panel, idle and talking, dark and light, no issues) using `-fixture panel-busy` (a `PreviewClient` that feeds snapshots; never shipped in Release, compiled under `#if DEBUG`).
  - `testUniversalLinkWhileLiveAsksBeforeLeaving`: a second link while `Live` shows a "Leave <show>?" confirm; Cancel keeps the session.
- [ ] **Step 2: Run** `xcodebuild test -project apple/ConnectiPhone/ConnectiPhone.xcodeproj -scheme ConnectiPhone -destination "platform=iOS Simulator,name=<first available iPhone>" CODE_SIGNING_ALLOWED=NO` — FAIL.
- [ ] **Step 3: Implement** the app per the mockup: Join (paste field + universal link through `onOpenURL`/`onContinueUserActivity`, name field, Join), Panel (channel strips: press = momentary, tap < 260 ms latches (the core's rule), VoiceOver custom action "Latch"/"Unlatch"; listen toggle and level), status bars, Leave. The engine keeps the unit running for the whole show; `AudioEngine` never calls Swift from the IO thread (the C callbacks do the work). Release builds accept only `https://connect.corevideo.io` links; Debug also any `https` origin (`LinkPolicy` flag).
- [ ] **Step 4: CI** `apple` job adds: `brew install xcodegen`; `xcodegen generate --spec apple/ConnectiPhone/project.yml && git diff --exit-code apple/ConnectiPhone`; the simulator `xcodebuild test` above (destination picked with `xcrun simctl list devices available -j`); `xcodebuild build -destination generic/platform=iOS CODE_SIGNING_ALLOWED=NO` (device slice links). Advisory.
- [ ] **Step 5: Owner doc** `docs/apple/iphone-build-sign-install.md`, numbered, one action per step: (1) install Xcode (version the CI job prints), Rust via rustup, Homebrew + `brew install xcodegen` (only to regenerate); (2) `git clone`, `apple/scripts/build-core.sh`; (3) copy `Config/Local.xcconfig.example` to `Local.xcconfig`, set `DEVELOPMENT_TEAM` (Xcode → Settings → Accounts → team id), never commit it; (4) open `ConnectiPhone.xcodeproj`, Signing & Capabilities → Automatically manage signing, team; Associated Domains already listed; (5) iPhone: USB-C cable, trust the Mac, Settings → Privacy & Security → Developer Mode on, restart; (6) select the iPhone, Run; (7) first launch: allow microphone and local network; (8) join with a guest link from Manage; (9) TestFlight: Product → Archive → Distribute App → App Store Connect → Upload (needs the App Store Connect app record `io.corevideo.connect`; export compliance question answered by the owner); (10) troubleshooting: "untrusted developer" (Settings → General → VPN & Device Management), stale core (re-run `build-core.sh`).
- [ ] **Step 6: Owner check on iPhone** (written in the PR): build from Xcode, join a cloud show by guest link with a wired headset, talk and hear a browser panel on one channel, lock the screen for 10 minutes and keep hearing it, unplug the headset while latched (key releases, audio moves to the speaker). Merge after CI (gating jobs) passes; the owner's check result is recorded in the PR.
- [ ] **Step 7: Commit** `feat(iphone): app shell, audio engine, background audio, guest join, channel panel`.

### Task 9: iPhone pro panel: keys row, calls, feeds, tally, crew, comms ear

**Files:**
- Create: `apple/ConnectiPhone/Sources/Views/{KeysRow.swift,CallBar.swift,FeedsSection.swift,TallyEdge.swift,CrewRow.swift,SettingsSheet.swift}`, `apple/ConnectiPhone/Sources/App/Torch.swift`, `apple/ConnectiPhone/UITests/ProPanelUITests.swift`
- Modify: `PanelView.swift`, `CLAUDE.md`

**Interfaces:**
- Consumes: `PanelSnapshot` fields (calls, feeds, IFB keys, reply, all-talk, crew, controller, tally, killed_by), `PanelInput` variants, `set_ear`, `set_sidetone_db`.
- Produces: `Torch.flash(on: Bool)` (`AVCaptureDevice` torch, no camera permission, foreground only, off by default), settings in `UserDefaults`: `connect.ear` (`both|left|right`, default `both`, same key as the web), `connect.sidetone` (dB or absent = off), `connect.torch` (bool).

- [ ] **Step 1: Write the failing UI tests** (fixtures `panel-pro`, `panel-tally-program`, `panel-killed`, `panel-ringing`):
  - `testReplyBindsAtPressAndReleasesSameKey`, `testAllTalkHoldOnlyAndLatchByLongPress` (mirrors web: tap does not latch all-talk), `testIfbKeyNamedByTalent`.
  - `testIncomingCallRingsAndAnswers` (fake client records `CallAnswer`), `testCallSignalFlashThenHeldUntilTapped` (Reduce Motion on → no flash animation, static highlight).
  - `testFeedListenLevelAndNoSource`.
  - `testTallyProgramEdgeAndChip` (chip text "Program"; "No signal" dashed; never a colour on `NoSignal`), `testTorchOnlyWhenEnabled`.
  - `testControllerMicKillFromCrewRow` and `testKilledBarClearsOnNextPress`.
  - `testEarPersistsAndReachesCore`: choose Left, relaunch → Left selected and `set_ear(.left)` called before join.
  - `testAccessibilityAuditProPanel` on every fixture above, dark and light, Dynamic Type XL.
- [ ] **Step 2: Run** the simulator `xcodebuild test` — FAIL.
- [ ] **Step 3: Implement** per the approved mockup; every control sends `PanelInput` only (no state in the views beyond the snapshot); ring and call-signal tones are the core's (they follow the ear).
- [ ] **Step 4: Run** tests — PASS; owner check on iPhone: IFB from a browser producer reaches the phone with the feed ducked; tally program lights the edge; Left ear puts all Connect audio in the left earcup.
- [ ] **Step 5: Commit** `feat(iphone): keys row, calls, feeds, tally, crew and comms ear`.

### Task 10: iPhone sign-in and Your shows

**Files:**
- Create: `apple/ConnectKit/Sources/ConnectKit/AppSignIn.swift`, `apple/ConnectKit/Tests/ConnectKitTests/AppSignInTests.swift`, `apple/ConnectiPhone/Sources/Views/{SignInView.swift,ShowsView.swift}`, `apple/ConnectiPhone/UITests/ShowsUITests.swift`
- Modify: `AppModel.swift`, `CLAUDE.md`

**Interfaces:**
- Consumes: Task 4 endpoints, Task 5 `redeem_app_code`, `fetch_me`, `sign_out`, `join_signed_in`, `KeychainStore` (account `app-session`).
- Produces: `AppSignIn.start(provider: Provider) async throws -> AppSession` (makes a 32-byte verifier and state with `SecRandomCopyBytes`, `app_challenge = base64url(SHA256(verifier))`, opens `ASWebAuthenticationSession(url:, callback: .https(host: "connect.corevideo.io", path: "/app/signed-in"))`, `prefersEphemeralWebBrowserSession = false`, checks `state` before redeeming; `error=failed` → `SignInError.failed`; cancel → `.cancelled`).

- [ ] **Step 1: Write the failing tests.**
  - `AppSignInTests` (fake web session): `testChallengeIsS256OfVerifier`, `testStateMismatchNeverRedeems`, `testErrorCallbackFails`, `testSessionStoredInKeychainAfterRedeem`.
  - `ShowsUITests` (fixture `shows-mixed`): live show first with the large Join, scheduled shows show their time, org names only when multi-org, empty state "No shows", refresh every 10 s while visible.
  - `ExpiredSessionShowsSignIn`: `fetch_me` → `SignedOut` → Keychain item deleted, sign-in card shown; `Stopped{SignedOut}` during a show → "Signed out" bar with "Sign in", audio stops only because the session ended.
  - `testSignOutKeepsNothing`: Sign out → `sign_out` called, Keychain empty, guest rejoins kept.
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement** Sign-in card ("Google" / "Microsoft"), Your shows (rows as the web `Shows.tsx`), signed-in Join → `join_signed_in`, the person's name in the top bar, Sign out in settings.
- [ ] **Step 4: Run** — PASS. Owner check (after Task 4 is deployed with `APPLE_APP_ID`): sign in with Google and with Microsoft on the iPhone, live show first, join in one tap, lock the phone 10 minutes and keep hearing, sign out of Manage in Safari and stay connected.
- [ ] **Step 5: Commit** `feat(iphone): sign-in and Your shows`.

### Task 11: On-device latency probe, connect-probe and the LAN lab

**Files:**
- Create: `crates/connect-core/src/probe.rs`, `crates/connect-core/src/bin/connect-probe.rs`, `crates/connect-core/tests/probe_e2e.rs`, `apple/ConnectiPhone/Sources/Probe/ProbeView.swift`, `tools/lan-lab/{lan-lab.sh,Caddyfile.tmpl,seed.ts,README.md}`
- Modify: `crates/connect-core/src/{client.rs,audio/mod.rs}`, `CLAUDE.md`

**Interfaces:**
- Consumes: Task 2 `NodeClock`, Task 1 `SoftDevice`/`cc_audio_set_latency`, `chirp::{SignalParams, detect_onsets, make_probe}` (spec parameters: 40 ms bursts, 2000 ms period).
- Produces: `#[derive(uniffi::Record, Serialize, Deserialize)] ProbeReport { emitted_node_ms: Vec<f64>, heard_node_ms: Vec<f64>, rtt_ms_p50: f64, input_latency_ms: f64, output_latency_ms: f64, io_buffer_ms: f64, route: String, jitter_target_ms_p95: f64, underruns: u64, seconds: f64 }`; emitted = capture host time of the onset sample − input latency, heard = render host time of the onset sample + output latency, both through `NodeClock`; `pair(talker: &ProbeReport, listener: &ProbeReport) -> PairStats { n, missed, p50_ms, p95_ms, max_ms }` (each emitted matched to the first heard in `[E, E + 1000 ms)`); CLI `connect-probe run --link <url> --name <n> [--talk <ch>] --seconds <s> --out <json>` (core + `SoftDevice`, zero device latency) and `connect-probe pair <talker.json> <listener.json>`.
- Probe mode: `probe_start(Some(ch))` latches talk on `ch` and replaces the capture with the probe stream (the mic is not sent), recording continues with the screen off; `probe_stop` runs detection off the real-time threads.

- [ ] **Step 1: Write the failing tests.**
  - `probe.rs` unit: `pair_matches_first_heard_in_window`, `pair_counts_missed`, `node_clock_mapping_subtracts_input_latency_adds_output_latency` (synthetic host times, latencies 5 and 12 ms).
  - `probe_e2e.rs`: two cores with `SoftDevice`s on the in-process node (A talks probe on 1, B talks probe on 2 with a 1000 ms phase, each listens to the other's channel), 60 s; `pair(A,B)` and `pair(B,A)` each n ≥ 27, missed ≤ 10%, p95 ≤ `core_path_p95_ms`.
- [ ] **Step 2: Run** `cargo test -p connect-core --test probe_e2e -- --show-output` — FAIL.
- [ ] **Step 3: Implement** probe mode, the CLI, and `ProbeView` (Debug and Release, reached from settings: Talk channel picker, Start/Stop, the report's numbers, Share JSON via `ShareLink`).
- [ ] **Step 4: LAN lab** `tools/lan-lab/lan-lab.sh` (macOS, refuses elsewhere): checks `caddy`, `node`, `cargo`; host = `$(scutil --get LocalHostName).local`, LAN IP from `ipconfig getifaddr en0` (or `--ip`); starts wrangler dev (loopback 8787, `ALLOW_TEST_KEY=1`, `STATIC_NODE_URL=wss://<host>:8443/ws`, `PUBLIC_ORIGIN=https://<host>:8444`), the dev harness (8788), devnode (`CONNECT_HTTP_ADDR=127.0.0.1:8080`, `CONNECT_UDP_ADDR=0.0.0.0:3479`, `CONNECT_PUBLIC_IP=<LAN IP>`), Caddy from `Caddyfile.tmpl` (`tls internal`, `:8444 → 127.0.0.1:8787`, `:8443 → 127.0.0.1:8080`); `seed.ts` seeds a two-channel show and two one-use guest links through the harness (iPhone: talk 1, listen 2; Reference: talk 2, listen 1) and prints both links and the path of Caddy's root certificate. `README.md`: install the root on the iPhone (AirDrop → install profile → Settings → General → About → Certificate Trust Settings → on), remove it after. Verify on a Mac: `lan-lab.sh`, then `connect-probe run --link <reference link> …` joins (Caddy root trusted on the Mac too via `caddy trust`).
- [ ] **Step 5: Run** all tests — PASS. **Commit** `feat(probe): on-device latency probe, connect-probe, LAN lab`.

### Task 12: Acceptance: latency and screen-off on the owner's iPhone

**Files:**
- Create: `docs/proof/2026-12-iphone-latency.md`
- Modify: `docs/superpowers/specs/2026-12-19-corevideo-connect-design.md` (spec 8 iPhone line: iOS 17.4+, out-of-phase-2 list from decision 13, with the owner's approval), `CLAUDE.md`, `README.md`

- [ ] **Step 1: LAN, gated.** Mac on wired Ethernet runs `tools/lan-lab/lan-lab.sh` and `connect-probe run --link <reference> --name Reference --talk 2 --seconds 300 --out ref.json`; iPhone on a USB-C (or Lightning) Ethernet adapter, Wi-Fi off, wired headset, joins the iPhone link, Probe → Talk 1 → Start for 300 s → Share JSON to the Mac. `connect-probe pair iphone.json ref.json` (iPhone → native) and `pair ref.json iphone.json` (native → iPhone). **Pass: both p95 ≤ 75 ms, missed ≤ 10%.**
- [ ] **Step 2: Screen off.** Same setup, iPhone listens (Probe listening only, reference talks), screen locked for 15 minutes: heard ≥ 90% of bursts in every minute, no reconnect (`Live` throughout), p95 within 5 ms of the unlocked run. Repeat on Wi-Fi.
- [ ] **Step 3: Published, not gated:** iPhone on Wi-Fi (same LAN), AirPods (HFP), and a cloud show (same region, production, signed in) — same two-direction runs, 300 s each.
- [ ] **Step 4:** Write `docs/proof/2026-12-iphone-latency.md`: device, iOS version, route, IO buffer and device-reported latencies, p50/p95/max/n/missed per run, the method (device-reported, as the spike; far end has no device I/O), and "no stability claim beyond these windows". If Step 1 fails, stop and bring the numbers to the owner with the levers (IO buffer 2.5 ms, jitter floor) before changing any default.
- [ ] **Step 5: Commit** `docs(proof): iPhone latency and screen-off acceptance`.

---

## Execution

| Task | PR | Implementer | Review | Verified where |
|---|---|---|---|---|
| 1 connect-rt + core audio | `feat/core-audio` | subagent | spec + code reviewer | CI gating (ubuntu, windows); macOS advisory |
| 2 core session | `feat/core-session` | subagent | code reviewer + real-time check (no timed reads, thread priorities) | CI gating; macOS advisory |
| 3 panel port | `feat/core-panel` | subagent | code reviewer (parity) | CI gating (rust + web) |
| 4 Worker app sign-in | `feat/worker-app-signin` | subagent | **adversarial security reviewer** (as platform tokens) | CI gating (worker); deploy on owner's yes |
| 5 client facade | `feat/core-client` | subagent | code reviewer | CI gating |
| 6 Apple packaging | `feat/apple-packaging` | subagent | code reviewer | CI macOS advisory + `build-core.sh` on owner's Mac |
| 7 iPhone mockup | `docs/iphone-mockup` | subagent (`impeccable`) | **owner approval** | owner |
| 8 iPhone shell + audio | `feat/iphone-shell` | subagent | code reviewer + a11y audit | CI macOS advisory (sim tests, device build); **owner iPhone** |
| 9 iPhone pro panel | `feat/iphone-pro-panel` | subagent | code reviewer + comms-domain check | CI macOS advisory; **owner iPhone** |
| 10 iPhone sign-in | `feat/iphone-signin` | subagent | adversarial reviewer (sign-in) | CI macOS advisory; **owner iPhone** (needs Task 4 deployed) |
| 11 probe + lab | `feat/core-probe` | subagent | code reviewer | CI gating (probe e2e); **owner Mac** (lab) |
| 12 acceptance | `docs/iphone-proof` | owner runs, agent writes up | owner | **owner Mac + iPhone** |

Order: 1 → 2 → 3 → 4 → 5 → 6, with Task 7 drawn in parallel (doc-only) and approved before 8; then 8 → 9 → 10 → 11 → 12. Each PR merges before the next branches.

## Owner steps

- Apple Team ID (for `APPLE_APP_ID` and `Local.xcconfig`), App ID `io.corevideo.connect` (Xcode creates it with automatic signing), App Store Connect record before TestFlight, export-compliance answer.
- Yes to deploy Task 4 with `APPLE_APP_ID` set (universal links and sign-in on the device need it).
- Approve the Task 7 mockup.
- A USB-C (or Lightning) Ethernet adapter and a wired headset for the gated run; install and later remove the lab's Caddy root on the iPhone.

## Self-review

- Spec coverage: goal 4 / done-when → Tasks 2, 11, 12; spec 6 codec, jitter, sidetone, Apple voice processing → Tasks 1, 8; spec 7 channels, calls, call signal, reply, mic kill, all-talk, IFB, feeds, comms ear, tally (edge + torch) → Tasks 3, 9; spec 8 shared core (UniFFI), iPhone background audio, AirPods/wired → Tasks 1-6, 8; spec 10 signed-in joins → Tasks 4, 10; spec 11 encryption and never-weakened SSO → Tasks 2 (TLS, DTLS-SRTP), 4; spec 12 isolation and latency proof → Tasks 2, 11, 12. Not covered by design (decision 13, owner to confirm): APNs paging, lock-screen talk, TURN in the core.
- Types: `ClientState`, `StopReason`, `PanelInput`, `PanelSnapshot`, `Route`, `Ear`, `ProbeReport`, `AudioPort` are defined once in Shared interfaces / Task 3 / Task 11 and used with the same names in Tasks 5-12. `core_path_p95_ms` defined in Task 2, used in Task 11.
- Review Focus lines each have a named test (Tasks 2, 3, 5, 8, 10).
