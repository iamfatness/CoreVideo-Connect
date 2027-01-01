# Connect Phase 4: Windows desktop app Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A WinUI 3 Windows app on `connect-core` that an operator at a shared show PC keeps floating
beside CVP and OBS: global push-to-talk that passes through to the focused app, separate WASAPI
microphone and headphones with WebRTC echo removal, tray presence, the approved floating key panel and
pop-ups, sign-in, a tally bridge (ATEM, vMix, OBS), and the 75 ms p95 wired LAN gate.

**Architecture:** Everything that is not a WinUI view is Rust. A new crate, `connect-desk` (rlib +
cdylib), sits on `connect-core` and holds the desktop logic the Mac app (phase 3, after this) reuses:
the hotkey model and the controller that turns hotkeys into panel inputs, the panel size / key face /
talk light / tray / pop-up rules, theme tokens, window placement math, the settings schema and the tally
bridge clients. Behind `cfg(windows)` it also owns the WASAPI engine (own MMCSS threads calling the
core's `cc_audio_*` ends), the WebRTC APM and the Raw Input key source, so the audio hot path and the
push-to-talk path never enter .NET. The C# app binds to both crates' UniFFI surface through one
`connect_desk.dll` and owns only windows, the tray icon, DPAPI secrets, the loopback sign-in listener
and OS network events.

**Tech Stack:** Rust 1.100.1 (`connect-core`, UniFFI 0.33.0, `windows` crate, `webrtc-audio-processing`
bundled, `tungstenite`, `sha2`, `quick-xml`), C# / .NET 10 / WinUI 3 (Windows App SDK) / CsWin32,
`uniffi-bindgen-cs`, xUnit, FlaUI (UIA3), Axe.Windows, NSIS, Cloudflare Worker (TypeScript, D1,
vitest), GitHub Actions `windows-latest`.

**Spec:** `docs/superpowers/specs/2026-12-19-corevideo-connect-design.md` (sections 2 goal 4, 6, 7
Tally, 8 Windows, 11, 12, 13 phases 3 and 4). Design: `docs/design/desktop-panel.md` and
`docs/design/mockups/desktop/*.dc.html` (owner-approved 2027-01-01), `PRODUCT.md`,
`docs/design/web-panel.md` (keyboard rules, tokens). Structure and the shared core:
`docs/superpowers/plans/2026-12-25-connect-phase2-core-iphone.md`.

## Global Constraints

- Everything in `CLAUDE.md` "Global constraints" and the phase 2 plan's Global Constraints holds: Opus
  48 kHz, uplink mono 10 ms ~32 kbit/s FEC on DTX off, downlink stereo 10 ms; DTLS-SRTP + WSS only;
  channel access from show config only; talk gated on the client and in the mixer.
- **Done when (spec 13, phase 4):** "Same as Mac, PTT works while CVP has focus"; phase 3's row is
  "Global PTT hotkey, device choice, tally bridge (ATEM/vMix/OBS)". Windows goes first (owner
  2027-01-01, `desktop-panel.md`).
- **Latency gate (spec 2 goal 4, phase 2 Task 13 rule):** wired Windows PC, wired headset, default
  (shared-mode) audio: `connect-probe pair` **p95 ≤ 75 ms both directions, missed ≤ 10%**, end to end
  with device-reported I/O. Low-latency mode (exclusive WASAPI) aims at 50 ms, is measured and
  published separately, and is not a gate.
- Client jitter floor as phase 2: `JitterConfig::WIRED` (10..60) only when the network is wired
  **and** the output route is wired; `DEFAULT` (20..60) otherwise.
- **Push-to-talk keys pass through to the focused app (owner 2027-01-01): no low-level keyboard hook**
  (`WH_KEYBOARD_LL`), no `RegisterHotKey` for PTT, no input injection on the owner's PC (tests that
  inject input run only in CI, `CONNECT_INPUT_TEST=1`).
- Design rulings (owner 2027-01-01): floating movable panel, sizes 3 × 4 (default, 392 px wide),
  Column 2 × 6, Row 6 × 2, Talk light (44 px pill); no full screen; Keep on top pin (default on);
  close hides to the tray and stays connected; in-app always-on-top pop-ups, never OS notifications;
  3 px tally edge; hotkey defaults F13-F24 for strips 1-12, Call talk Num 0, IFB Num 1, Reply Num .,
  All talk Num +, All off Pause, Show panel Ctrl+Shift+C.
- Key rules as the web (`web-panel.md`): hold talks, a tap under 260 ms latches, pressing a latched
  key unlatches, IFB and All talk are hold only, All off drops every talk, IFB, all-talk, reply and
  call key. Desktop difference: focus changes never release global hotkeys; lock, secure desktop,
  suspend and session disconnect release momentary keys; latches stay.
- Look: Direction A "Running lights", the OKLCH tokens of `web/src/ui/styles.css`, **dark by
  default**; red only for on air, green preview and health, blue (hue 250) private call, violet
  (hue 300) IFB, dashed ink edge = tally No signal. Type: Segoe UI, Bahnschrift SemiCondensed where
  the web uses Barlow Semi Condensed. **No explanatory UI copy** (labels, values, states only).
- Real-time rules (phase 2): no timed socket reads on any platform (one blocking reader thread per
  socket; liveness from protocol traffic, never `SO_RCVTIMEO`); audio and network threads at real-time
  priority (WASAPI threads: MMCSS "Pro Audio"; core threads: `THREAD_PRIORITY_TIME_CRITICAL`);
  callbacks to C# never run on a real-time thread.
- Never on air: nothing here may cut a live session (sign-out, device loss, bridge failure, settings
  changes, an update check: none disconnects). Production deploys, DNS and AWS changes need the
  owner's explicit yes; Tasks 10 and 13 are flagged.
- Windows 10 22H2 (build 19045) or later, x64 only. The installer refuses older builds.
- **Signing keys never in CI or the repo.** CI builds unsigned artifacts named `UNSIGNED`; the owner
  signs on their own PC.
- **CI (owner rule):** the only required check stays `iPhone app compiles`; this plan adds no required
  check and no branch-protection rule. The new `windows app` job gates by normal review practice (a
  red run blocks merge by convention, like `worker` and `web`). macOS jobs stay advisory; Cargo and
  `connect-core` changes trigger the required iPhone job, which must stay green.
- The repo is public: no secrets, tokens, owner email or `D:\dev\secrets` content in it.
- Merge as we go: each task is one PR from fresh `origin/main`, merged before the next starts. Keep
  `CLAUDE.md` and `README.md` current in the same PR. Commits end with
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. UI tasks load `impeccable` and end with
  the comms-domain check.

## Decisions (calls; rejected alternatives per line)

| # | Decision | Rejected |
|---|---|---|
| 1 | **C# binding = `uniffi-bindgen-cs` (NordSecurity), pinned exactly.** Checked 2027-01-01: the workspace pins `uniffi = "=0.33.0"`; the newest released generator is `v0.12.1+v0.32.2` (uniffi 0.32.2), which **cannot load a 0.33 library** (contract version moved 30 → 33). uniffi 0.33 support is open PR NordSecurity/uniffi-bindgen-cs#198 (head `dennisameling/uniffi-bindgen-cs@87f91dd4dd1a62768233e34a099bd40a35c39aca`, 187/187 binding tests reported). Task 1 pins a released `v*+v0.33.0` tag if one exists at execution, else that exact commit (`cargo install --git --rev --locked`); the generated C# is reviewable source. Async functions and foreign traits (`ClientListener`) are supported by the generator. This is still "to C# through a C ABI" in spec 8's sense (generated P/Invoke over UniFFI's C ABI) | Downgrade the workspace to uniffi 0.32.2 (re-churns the shipped Swift bindings and the required iPhone job for a Windows tool); hand C ABI + P/Invoke for the whole surface (hand-kept marshalling of ~40 records and enums; kept only as the fallback in Task 1) |
| 2 | New crate `crates/connect-desk` (`lib` + `cdylib` `connect_desk.dll`) on `connect-core`; its platform-neutral modules (keys model, controller, panel rules, theme, placement, settings, tally bridge) build and test on all three OSes; `win::*` (WASAPI, APM, Raw Input) is `cfg(windows)` | Desktop code inside `connect-core` behind a feature (every desktop change re-runs the required iPhone job and grows the iOS library); in C# (the Mac would rewrite it) |
| 3 | **WASAPI in Rust** (`win::audio`, `windows` crate pinned exactly): event-driven shared mode, 48 kHz float32 (capture mono, render stereo) through `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM`; `IAudioClient3::InitializeSharedAudioStream` at the engine's minimum period when the mix format is already 48 kHz; render fills one device period per event (spec 2: "render buffer of one device period"). Threads `cc-wasapi-in` / `cc-wasapi-out` join MMCSS "Pro Audio" (`AvSetMmThreadCharacteristicsW`) and wait on the stream event and a stop event with `INFINITE` | NAudio / C# (GC pauses and a P/Invoke per buffer on the audio path); `cpal` (the spike's default cost: full-buffer render, no `IAudioClient3`, no category or ducking control) |
| 4 | Separate input and output devices, each its own `IAudioClient` and thread: the capture clock drives the uplink (480-sample frames), the render clock pulls the playout; no resampler (the core already takes capture and render on different threads) | One duplex device only (spec 8 and the design ask for separate choice) |
| 5 | Streams use `AudioCategory_Other` and opt out of Windows communications ducking (`IAudioSessionControl2::SetDuckingPreference(TRUE)`); "Default" follows the **eConsole** default endpoint | `AudioCategory_Communications` / eCommunications (Windows ducks other apps by 80% by default: CVP and OBS monitoring would drop whenever Connect opens) |
| 6 | Device identity = endpoint ID; hot-plug through `IMMNotificationClient`; a lost chosen device releases every key (`route_changed(.., lost_previous: true)`), the engine reopens on the default and reports `InputLost` / `OutputLost`; route from the output endpoint: Headset / Headphones / LineLevel / SPDIF / USB → `Route::Headset`, Speakers → `Route::Speaker`, enumerator `BTHENUM` / `BTHHFENUM` / `BTHLEDevice` → `Route::Bluetooth` | Silent fallback that keeps keys down (the node removes a keyed session whose frames stall: phase 2 Review Focus 6) |
| 7 | **WebRTC APM:** `webrtc-audio-processing` with `bundled`. Released 2.1.0 does **not** build on MSVC (upstream #34, open since 2023); open PR tonarino/webrtc-audio-processing#102 fixes it (head `5060-Solutions/webrtc-audio-processing@79d84c8028de1143a8b2e30506e0b6875bf2a8a9`). Fork that commit into the `iamfatness` org (so a force-push cannot break the build) and pin it by `rev`; switch to crates.io when a release carries it. Feature `apm` of `connect-desk` (off by default, so the Rust matrix needs no meson); `meson` and `ninja` pinned through pip in the `windows app` job. AEC3 on, noise suppression Moderate, AGC2 adaptive digital, high-pass on; runs on `cc-wasapi-in` in 10 ms frames with the render reference from a wait-free ring. **Stop rule:** if the pin does not build or misses the ERLE gate (Task 3), stop and bring the options to the owner: vendor the C++ under `third_party/`, port ZComms' speexdsp (40.6 dB ERLE), or the Windows voice capture DSP | speexdsp now (the spec replaces it); Windows' own AEC through the Communications category (ducks other apps; quality depends on each driver's APO) |
| 8 | **Push-to-talk = Raw Input** (`RegisterRawInputDevices`, usage page 1 usage 6, `RIDEV_INPUTSINK`) on a hidden, never-shown top-level window owned by the Rust thread `cc-keys`: WM_INPUT arrives while any app has focus and the key is not consumed, so it passes through. Key up is guaranteed by: (a) raw input key-up events (focus changes do not stop them); (b) release of momentary keys on `WTS_SESSION_LOCK`, `WTS_CONSOLE_DISCONNECT`, `WTS_REMOTE_DISCONNECT` (`WTSRegisterSessionNotification`), `PBT_APMSUSPEND`, and `EVENT_SYSTEM_DESKTOPSWITCH` (`SetWinEventHook`, `WINEVENT_OUTOFCONTEXT`: UAC and Ctrl+Alt+Del secure desktops); (c) a watchdog that, while any momentary hotkey is held, reads `GetAsyncKeyState` every 20 ms and releases a key that reads up (covers a key up swallowed by UIPI when an elevated window has focus). Known limit, recorded: while an **elevated** app has focus, raw input does not reach a normal-integrity app, so a press there is not seen | `RegisterHotKey` (consumes the key, no key up); `WH_KEYBOARD_LL` (owner ruling; Windows also drops slow hooks); `GetAsyncKeyState` polling alone (misses taps shorter than the poll) |
| 9 | Key identity = USB HID keyboard usage (`KeyId(u16)`), platform neutral (the Mac maps its key codes to the same ids); Windows maps set-1 scan code + E0/E1 through a fixed table (numpad 0 = 0x52 is `0x62`, Insert = E0 0x52 is `0x49`; Pause = E1 1D 45 is `0x48`); display names from a fixed table matching the mockup ("F13", "Num 0", "Num .", "Num +", "Pause", "Ctrl+Shift+C") | Virtual-key codes (numpad keys change VK with Num Lock; F13-F24 differ per layout driver); `GetKeyNameTextW` (localized, inconsistent names) |
| 10 | The PTT path never touches C#: `cc-keys` → `HotkeyEngine` → `DeskController` → `ConnectClient::input`; the target (channel, IFB, call) is resolved at press from `ConnectClient::current_panel()` and the same target is released | A C# key handler (GC pause or a busy UI dispatcher delays key up) |
| 11 | App: WinUI 3 on **.NET 10 (LTS)**, Windows App SDK pinned exactly to the line CVP main uses at execution (today `Microsoft.WindowsAppSDK.WinUI 2.3.6` / `Runtime 2.4.0`), **unpackaged and self-contained** (.NET and WASDK in the app folder), x64, CsWin32 for Win32 calls | .NET 9 (CVP's; out of support since November 2026); framework-dependent (Windows App Runtime and .NET installers, admin rights, version skew with CVP's runtime on the same PC) |
| 12 | Panel, Talk light and pop-ups: borderless `OverlappedPresenter` (`SetBorderAndTitleBar(false, false)`), drag region through `InputNonClientPointerSource`, `WS_EX_TOOLWINDOW` (no taskbar button or Alt+Tab entry) and **`WS_EX_NOACTIVATE`: clicking a key never takes focus from CVP**; `IsAlwaysOnTop` = Keep on top (pop-ups always on top); snap to work-area edges within 12 px on move; size and place remembered per monitor layout. If Task 6's spike shows WinUI pointer input failing under `WS_EX_NOACTIVATE`, fall back to handing the foreground back to the previously active window on pointer release, and record it | A standard title bar (height, OS snap layouts are meaningless for a 392 px tool window); activating on click (steals CVP's keyboard focus mid-show) |
| 13 | Tray icon: own `Shell_NotifyIconW` on a hidden message window (CsWin32), icon per `TrayIcon` state; the menu is a borderless WinUI window at the cursor (the approved header: show, ON AIR, link time), closed on deactivation | H.NotifyIcon.WinUI (extra dependency; its menu is its own window anyway); `TrackPopupMenu` (cannot draw the approved header and badge) |
| 14 | Theme tokens computed in Rust from the same OKLCH values as `styles.css` (parity test parses the CSS), channel colours from the show colour's hue at the theme's L and C (as `Theme.swift`) | Hand-copied hex in XAML (drifts from the web) |
| 15 | **Sign-in = system browser + loopback redirect (RFC 8252 7.3).** Worker: `/auth/signin?app=1&app_challenge&app_state&app_port=<1024-65535>`; the callback 303s to `http://127.0.0.1:<port>/app/signed-in?code&state` (failure `?error=failed&state`); the app listens with a `TcpListener` on `127.0.0.1:0` for one request, checks `state`, answers `303 Location: https://connect.corevideo.io/app/signed-in`, then redeems with its PKCE verifier at `POST /api/app/token` (unchanged). Manage's client and its one redirect URI are unchanged | Custom URI scheme (any app can register it); WebView2 sign-in (Google refuses embedded sign-in; the user's browser Manage session is not reused); device code (extra typing) |
| 16 | Secrets (app session, guest rejoins, OBS password): DPAPI `CurrentUser` with fixed entropy in `%LOCALAPPDATA%\CoreVideo\Connect\secrets.dat` (CVP precedent); settings JSON beside it | Credential Manager (visible and editable in Control Panel; enterprise persistence roams); plaintext |
| 17 | Tally bridge protocol clients in Rust (`connect-desk::tally`), one blocking reader thread per socket, liveness from protocol polls: **ATEM** UDP 9910 (session handshake, ACK of every reliable packet, `InPr` names, `TlSr` tally by source; 5 s without a packet = No signal and reconnect), **vMix** TCP 8099 (`SUBSCRIBE TALLY`, `XML` for titles, `TALLY` poll every 2 s, 6 s without a `TALLY OK` line = No signal), **OBS** obs-websocket v5 on 4455 (Hello / Identify with the v5 auth string, scenes as inputs, program and studio-mode preview events, `GetVersion` every 2 s). Each switcher input maps to a crew member's panelist number (PIN) in settings | C# clients (the Mac would redo them); publishing to tally.corevideo.io (needs the shared `PUBLISH_KEYS` in a client) |
| 18 | **Bridge to the show (PROPOSAL, pending owner answers Q1-Q3):** additive client message `TallyBridge { program, preview, known }` (PINs, sent on change and every 1 s while on) and `TallyBridgeStop` over the member's own control WebSocket; the node treats it as a second tally source for the show (stale after 3 s); member grant `tally_bridge` in the resolved show view; roster entries carry `tally_pin` so the setup picker can name crew. No `PROTOCOL_VERSION` bump: a client sends it only when its show view grants it, which an old node never does | A bump to v3 (the node refuses every v2 iPhone build until updated); a new Worker endpoint the bridge posts to (the node already holds a live, authenticated socket per member) |
| 19 | Low-latency mode: WASAPI **exclusive** event-driven at the device minimum period (float32, then 24-in-32, then int16; `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED` retried aligned) + core `set_low_latency(true)` (Opus `RESTRICTED_LOWDELAY`, in-band FEC off, jitter pinned at its floor). Refused (device in use, format) → stays shared, state `ExclusiveRefused`. **ASIO deferred** (Steinberg SDK licensing; phase 5's box needs it for hardware ports and decides it there). Render alignment to packet arrival is not in this phase | ASIO now; a low-latency shared mode only (misses the 50 ms aim) |
| 20 | Packaging: NSIS per-user installer (CVP's tool), `%LOCALAPPDATA%\Programs\CoreVideo Connect`, no admin, Start menu entry, refuses builds below 19045; CI uploads `CoreVideoConnect-Setup-<id>-UNSIGNED.exe`; the owner signs app exe, DLL and installer on their PC with `windows/scripts/sign-release.ps1` (signtool routes as CVP's `sign-native-msix.ps1`: Trusted Signing dlib, pfx or thumbprint; RFC 3161 timestamp required) | MSIX (an unsigned MSIX will not install outside developer mode; package identity buys nothing here); per-machine install (UAC, and an elevated installer's "launch" starts the app elevated) |
| 21 | One instance: named mutex `Local\CoreVideoConnect`; a second launch sends "show panel" (and its command line) over the named pipe `\\.\pipe\CoreVideoConnect-<user SID>` and exits | Two instances (two sessions, two raw-input registrations) |
| 22 | **Latency model** = phase 2 decision 17 on Windows: capture and render times are WASAPI QPC positions (`IAudioCaptureClient::GetBuffer` `pu64QPCPosition`, `IAudioClock::GetPosition`) on the core host clock (`connect-rt` gains a QPC base like the Mach one); device-reported latency = `GetStreamLatency` + one period per side; USB hardware latency is not reported by Windows and is named in the proof as outside the model. Probe on Windows = the app's `--probe` command line (no UI); the far end is `connect-probe` on a second wired machine running `tools/lan-lab/lan-lab.ps1` | A probe page in the app (UI copy for a lab tool); the acoustic rig (hardware the owner lacks) |
| 23 | Tests that need devices or input: WASAPI device tests only with `CONNECT_WASAPI_TEST=1` on a Windows dev PC, silence only (runners have no audio endpoints); input-injection tests only with `CONNECT_INPUT_TEST=1`, set only in CI. Everything else runs on a fake backend on all OSes | Virtual audio drivers on the runner (driver install prompts, flaky); injecting input on the owner's PC (owner rule) |
| 24 | **Out of phase 4:** feed publishing from the desktop (spec 7 lists it for the first release; not in the approved design: Q5), ASIO, autostart with Windows, ARM64, opening guest links from the browser (paste only), Stream Deck / Bluetooth buttons (spec non-goal) | — |

## Review Focus

1. **A key up the app never sees.** PTT held when Win+L, a UAC prompt, Ctrl+Alt+Del, sleep or an RDP
   disconnect arrives, or while focus moves to an elevated window: the momentary key releases within
   50 ms, latches stay, nothing re-keys until the next press. Tests in Task 4
   (`system_events_release_momentary_keep_latches`, `watchdog_releases_key_not_held`,
   `key_up_after_focus_change_is_seen`); owner check in Task 16.
2. **Headset unplugged or the default device changes while latched.** Every key releases, the engine
   reopens on the default, the route and jitter floor follow, no transmit until the next press. Task 2
   (`selected_device_removed_releases_keys_and_falls_back`,
   `default_change_followed_only_when_default_selected`).
3. **Connect must not take the show PC's audio.** Opening Connect never ducks CVP or OBS and never
   holds a device exclusively unless the operator turned exclusive mode on; exclusive refused keeps
   shared. Task 2 (`category_other_and_ducking_opt_out`), Task 14
   (`exclusive_refused_falls_back_to_shared`).
4. **The panel and pop-ups never take focus** from the app the operator is typing in, and hotkeys
   still reach that app. Task 4 (`injected_f13_reaches_sink_and_passes_through`), Task 6
   (`PanelClickKeepsForeground`), Task 9 (`PopupNeverTakesFocus`).
5. **Monitor unplugged, resolution or DPI changed between shows.** A panel saved on a missing
   monitor reappears fully visible on a present one; each layout keeps its own place. Task 5
   (`restore_offscreen_goes_to_primary_top_right`, `layout_key_is_order_independent`).
6. **Switcher unreachable or dropping mid-show.** The bridge shows No signal within 6 s and
   reconnects; a stale ON AIR is never shown or sent. Task 12 (`atem_silence_5s_is_no_signal`,
   `vmix_poll_gap_6s_no_signal`), Task 13 (`bridge_stale_after_3s_is_no_signal`).

---

## File structure

```
crates/connect-rt/src/lib.rs               + Windows QPC host clock, MMCSS guard
crates/connect-core/src/audio/mod.rs       epoch on the OS host clock on Windows too
crates/connect-core/src/client.rs          + current_panel(), link_stats(), set_low_latency()
crates/connect-core/src/panel/snapshot.rs  + ifb_duck_db
crates/connect-desk/                       desktop shared core (lib + cdylib connect_desk.dll)
  Cargo.toml, uniffi.toml
  src/lib.rs                               uniffi::setup_scaffolding!(), modules
  src/keys/{mod,engine,controller}.rs      KeyId, bindings, HotkeyEngine, DeskController, Hotkeys object
  src/panel/{layout,popups,theme}.rs       sizes, key faces, talk light, tray icon, pop-up diff, tokens
  src/placement.rs, src/settings.rs        monitor-layout memory, snap; DeskSettings JSON
  src/audio/{mod,fake,echo}.rs             AudioEngine over a Backend trait; fake backend; EchoProcessor
  src/tally/{mod,atem,vmix,obs}.rs         TallyBridge object and the three protocol clients
  src/win/{audio,apm,keys}.rs              cfg(windows): WASAPI, APM, Raw Input
  tests/{keys,layout,popups,theme,placement,settings,audio_engine,apm,tally,win_wasapi,win_keys}.rs
windows/
  global.json, Directory.Packages.props, ConnectWindows.sln
  scripts/{build-core.ps1,sign-release.ps1}
  ConnectWindows/ (App, Windows/{Panel,TalkLight,Join,Setup,Popup,TrayMenu}Window, Shell/{TrayIcon,
    WindowStyles,SingleInstance,Placement}, Services/{SecretStore,LoopbackSignIn,NetworkWatch,
    Settings}, ViewModels/, Theme/, Preview/ (DEBUG fixtures), app.manifest)
  ConnectWindows.Tests/ (xUnit), ConnectWindows.UITests/ (FlaUI + Axe.Windows)
  installer/connect.nsi
services/connect/src/web/auth.ts           + app_port loopback (Task 10)
crates/connect-proto, connect-server       + TallyBridge (Task 13, owner-gated)
tools/lan-lab/lan-lab.ps1                  Windows LAN lab (Task 15)
docs/windows/windows-build-sign-install.md owner guide; docs/design/desktop-panel.md (+ addendum)
docs/proof/2027-01-windows-latency.md      acceptance numbers
.github/workflows/ci.yml                   `changes` + `windows` output; job `windows app`
```

## Shared interfaces (referenced by tasks)

`connect-desk` UniFFI surface (C# namespace `CoreVideo.Connect.Desk`; `connect-core`'s is
`CoreVideo.Connect.Core`, unchanged from phase 2 plus the Task 2/4/5/14 additions):

```rust
// keys (Task 4)
#[derive(uniffi::Record)] pub struct KeyId { pub usage: u16 }              // USB HID keyboard usage
#[derive(uniffi::Record)] pub struct Mods { pub ctrl: bool, pub shift: bool, pub alt: bool, pub win: bool }
#[derive(uniffi::Enum)] pub enum DeskAction { Strip { n: u8 /*1..=12*/ }, CallTalk, Ifb, Reply, AllTalk, AllOff, ShowPanel }
#[derive(uniffi::Record)] pub struct Binding { pub action: DeskAction, pub key: KeyId, pub mods: Mods }
#[uniffi::export] pub fn default_bindings() -> Vec<Binding>;
#[uniffi::export] pub fn key_name(key: KeyId, mods: Mods) -> String;
#[derive(uniffi::Object)] pub struct Hotkeys;   // new(client: Arc<ConnectClient>, listener: Arc<dyn HotkeyListener>)
  // set_bindings(Vec<Binding>) -> Result<(), BindingError { DuplicateKey { key: KeyId } }>; record(); cancel_record(); source_ok() -> bool
#[uniffi::export(with_foreign)] pub trait HotkeyListener: Send + Sync { fn on_show_panel(&self); fn on_recorded(&self, key: KeyId, mods: Mods); }
// audio (Task 2)
#[derive(uniffi::Record)] pub struct AudioDevice { pub id: String, pub name: String, pub form: DeviceForm, pub bluetooth: bool, pub is_default: bool }
#[derive(uniffi::Enum)] pub enum DeviceForm { Headset, Headphones, Speakers, Microphone, LineLevel, Digital, Other }
#[derive(uniffi::Record)] pub struct AudioConfig { pub input: Option<String>, pub output: Option<String>, pub exclusive: bool, pub echo_removal: bool } // None = Default
#[derive(uniffi::Enum)] pub enum EngineState { Stopped, Running { period_us: u32, exclusive: bool }, InputLost, OutputLost, ExclusiveRefused, Failed { hresult: i32 } }
#[derive(uniffi::Object)] pub struct AudioEngine; // new(client, listener: Arc<dyn AudioListener>); inputs(); outputs(); start(AudioConfig); stop(); input_level_dbfs() -> f32
#[uniffi::export(with_foreign)] pub trait AudioListener: Send + Sync { fn on_engine(&self, s: EngineState); fn on_devices_changed(&self); }
// panel rules (Task 5)
#[derive(uniffi::Enum)] pub enum PanelSize { Grid3x4, Column2x6, Row6x2, TalkLight }
#[derive(uniffi::Enum)] pub enum KeyLine { Talk { latched: bool }, Talker { name: String }, Level { percent: u8 }, Off }
#[derive(uniffi::Record)] pub struct KeyFace { pub n: u32, pub channel: u16, pub name: String, pub color: u32, pub cap: Option<String>, pub line: KeyLine, pub signal: bool, pub talk_allowed: bool }
#[derive(uniffi::Enum)] pub enum TalkLight { OnAir { channel: Option<String> }, Talking { channel: String, who: String }, Idle { show: String } }
#[derive(uniffi::Enum)] pub enum TrayIcon { Connected, Talking { color: u32 }, OnAir, Offline }
#[derive(uniffi::Enum)] pub enum Popup { IncomingCall { call: u32, from: String }, CallSignal { channel: u16, from: String }, IfbInEar { from: String, duck_db: f32 }, MicOff { by: String } }
// tally (Task 12)
#[derive(uniffi::Enum)] pub enum BridgeKind { Atem, Vmix, Obs }
#[derive(uniffi::Record)] pub struct BridgeInput { pub id: u32, pub name: String, pub program: bool, pub preview: bool }
#[derive(uniffi::Enum)] pub enum BridgeState { Off, Connecting, Connected { device: String, inputs: Vec<BridgeInput> }, NoSignal, AuthFailed }
#[derive(uniffi::Record)] pub struct TallyReport { pub program: Vec<u32>, pub preview: Vec<u32>, pub known: Vec<u32> } // PINs
```

---

### Task 1: connect-desk, the C# binding, the app skeleton and the `windows app` job

**Files:**
- Create: `crates/connect-desk/{Cargo.toml,uniffi.toml,src/lib.rs}`, `windows/{global.json,Directory.Packages.props,ConnectWindows.sln}`, `windows/scripts/build-core.ps1`, `windows/ConnectWindows/{ConnectWindows.csproj,App.xaml,App.xaml.cs,app.manifest}`, `windows/ConnectWindows.Tests/{ConnectWindows.Tests.csproj,BindingTests.cs}`, `windows/.gitignore` (`build/`, `bin/`, `obj/`)
- Modify: `Cargo.toml` (member, `windows` crate in workspace deps, exact), `.github/workflows/ci.yml`, `CLAUDE.md` (Documents: this plan; Layout; Build and test; CI), `README.md`

**Interfaces:**
- Consumes: phase 2 UniFFI surface (`ConnectClient`, `ClientListener`, `redeem_app_code`, `fetch_me`), `examples/core-testnode`.
- Produces: `windows/build/connect_desk.dll` + `windows/build/generated/{connect_core,connect_desk}.cs` from `build-core.ps1 [-Release] [-Features apm]` (`cargo build -p connect-desk --target x86_64-pc-windows-msvc`, then the pinned `uniffi-bindgen-cs --library`, namespaces set in `uniffi.toml`); `Desk::new(client: Arc<ConnectClient>) -> Arc<Desk>` with `client_state() -> ClientState` (proves an object and an enum crossing crates; later tasks hang their objects beside it); `connect_desk::version() -> String`. `ConnectWindows.csproj`: `net10.0-windows10.0.19041.0`, `UseWinUI`, `WindowsPackageType=None`, `SelfContained=true`, `WindowsAppSDKSelfContained=true`, `RuntimeIdentifier=win-x64`, `AllowUnsafeBlocks`, the generated `.cs` and the DLL included from `windows/build`.

- [ ] **Step 1: Pin the generator.** If a `v*+v0.33.0` tag of NordSecurity/uniffi-bindgen-cs exists, pin it; else PR #198's head commit (decision 1). Record the pin and its source in the PR and in `build-core.ps1`.
- [ ] **Step 2: Write the failing tests** (`BindingTests.cs`, xUnit, x64):
  - `JoinsTestNodeAndPressesKey`: start `target/debug/examples/core-testnode.exe`, read its `{"origin","code"}` line; `new ConnectClient(origin, listener)`, `JoinGuest(code, "win", null)` → listener sees `Live` within 10 s and a panel with 2 strips; `Input(Press{1})` → strip 1 `talk` momentary; `Leave()` → `Stopped(Left)`.
  - `ListenerCallsAreOffRealtimeThreads`: every callback's `Thread.CurrentThread.Name` is not a `cc-*` real-time name.
  - `AsyncAccountCallMapsErrors`: `FetchMeAsync("http://127.0.0.1:1", "x")` throws `AccountException.Network`.
  - `DeskCrossesCrates`: `new Desk(client).ClientState()` is `Stopped` before a join.
- [ ] **Step 3: Run** `pwsh windows/scripts/build-core.ps1; cargo build -p connect-core --example core-testnode; dotnet test windows/ConnectWindows.Tests -p:Platform=x64` — FAIL.
- [ ] **Step 4: Implement** the crate, the script and a WinUI `App` that starts with no window yet (Task 6 adds them). **If the generator fails on `ClientListener`, the async functions or the cross-crate types, stop**: record the failure, amend decision 1 to the fallback (a hand C ABI `cd_*` over the subset the app calls, P/Invoke in `Native.cs`) and bring it to the owner before going on.
- [ ] **Step 5: CI.** `changes` gains output `windows=true` for `windows/`, `crates/(connect-desk|connect-core|connect-rt|connect-proto|chirp)/`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `ci.yml`. New job `windows app` (windows-latest, `needs: changes`, skipped when `windows=false`, **not** a required check): toolchain 1.100.1, `actions/setup-dotnet` (SHA-pinned) from `windows/global.json`, the generator installed from the pin (cached by pin), `build-core.ps1`, `cargo build -p connect-core --example core-testnode`, `dotnet build -c Release -p:Platform=x64`, `dotnet test`. Run — PASS. `iPhone app compiles` still PASS (Cargo.lock changed).
- [ ] **Step 6: Commit** `feat(windows): connect-desk, C# bindings, app skeleton, windows app job`.

### Task 2: WASAPI engine

**Files:**
- Create: `crates/connect-desk/src/audio/{mod.rs,fake.rs}`, `src/win/audio.rs` (+ `devices`, `notify` submodules if it grows past ~600 lines), `tests/{audio_engine.rs,win_wasapi.rs}`
- Modify: `crates/connect-rt/src/lib.rs`, `crates/connect-core/src/audio/mod.rs` (epoch), `crates/connect-core/src/client.rs` (`link_stats`), `CLAUDE.md`

**Interfaces:**
- Consumes: `ConnectClient::audio_port()` (`raw()` = `*mut CcAudio`, the ends live as long as the `Arc<AudioPort>`), `cc_audio_capture/render/set_latency/set_route`, `route_changed`, `set_network` semantics (phase 2).
- Produces: `AudioEngine`, `AudioDevice`, `DeviceForm`, `AudioConfig`, `EngineState`, `AudioListener` (Shared interfaces). `connect_rt::os_host_ns() -> Option<u64>` (Mach on Apple, QPC in ns on Windows, `None` elsewhere; `mach_host_ns` stays as an alias) and `connect_rt::mmcss_pro_audio() -> Option<MmcssGuard>` (reverts on drop). `ConnectClient::link_stats() -> LinkStats { rtt_ms: Option<f64>, path: Option<MediaPath>, network: NetworkKind }` (UniFFI record; `NodeClock` min-RTT). Crate-private `trait Backend { fn open_input(&self, id: Option<&str>) -> Result<Box<dyn Stream>>; fn open_output(..); fn devices(..) }` so `fake.rs` drives the same engine on every OS.
- Values: shared mode event-driven, 48 000 Hz float32, capture 1 channel, render 2, `AUTOCONVERTPCM | SRC_DEFAULT_QUALITY` unless `IAudioClient3` applies (decision 3); one silent period pre-rolled on render start; `cc_audio_set_latency(input_ns = stream latency + period, output_ns = stream latency + period, io_buffer_ns = period)` after every open.

- [ ] **Step 1: Write the failing tests.** `tests/audio_engine.rs` (fake backend, all OSes; a live `ConnectClient` on the in-process node as in `client_e2e.rs`):
  - `engine_feeds_capture_and_pulls_render`: fake devices at 480-frame periods for 5 s → uplink frames continuous (sample-counter source, no gap or repeat), every render event served, 0 underruns after warm-up.
  - `odd_periods_441_and_1056`: same with those periods.
  - `latency_reported_to_core`: period 10 ms, stream latency 3 ms → `DeviceLatency { input_ns: 13_000_000, output_ns: 13_000_000, io_buffer_ns: 10_000_000 }`.
  - `route_follows_output_form`: Headset, Headphones, LineLevel, Digital → `Headset`; Speakers → `Speaker`; `bluetooth: true` → `Bluetooth` (sidetone off there, as phase 2).
  - `selected_device_removed_releases_keys_and_falls_back`: latch channel 1, remove the chosen input → `InputLost` reported, outbound carries `Unlatch`, `tx == false`, engine `Running` on the default, nothing transmitted until the next press.
  - `default_change_followed_only_when_default_selected`: with `input: None` a default change reopens; with an explicit id it does not.
  - `restart_keeps_audio_port`: `start` twice → `audio_port().raw()` unchanged, render continues.
  `tests/win_wasapi.rs` (`CONNECT_WASAPI_TEST=1`, silence only): `opens_default_shared_48k_float`, `category_other_and_ducking_opt_out` (`AudioClientProperties.eCategory == AudioCategory_Other`, the wrapper recorded `SetDuckingPreference(TRUE)` succeeding), `threads_join_mmcss_pro_audio`, `qpc_positions_map_to_host_ns` (first capture `host_ns` within 50 ms of `host_ns(Instant::now())`), `reader_waits_infinite_with_stop_event` (stop returns within 100 ms).
- [ ] **Step 2: Run** `cargo test -p connect-desk --test audio_engine` — FAIL.
- [ ] **Step 3: Implement** `connect-rt`, the epoch change (`os_host_ns` replaces `mach_host_ns` in `epoch()`; Apple behaviour unchanged, so the required iPhone job must stay green), the engine and the WASAPI backend; `IMMNotificationClient` callbacks only post to the engine's control thread.
- [ ] **Step 4: Run** `cargo test -p connect-desk && cargo test -p connect-core && cargo clippy --workspace --all-targets -- -D warnings` — PASS; on a Windows dev PC `CONNECT_WASAPI_TEST=1 cargo test -p connect-desk --test win_wasapi` — PASS (output in the PR).
- [ ] **Step 5: Commit** `feat(desk): WASAPI engine, QPC host clock, MMCSS`.

### Task 3: Echo removal (WebRTC APM on MSVC)

**Files:**
- Create: `crates/connect-desk/src/audio/echo.rs`, `src/win/apm.rs`, `tests/apm.rs`
- Modify: `crates/connect-desk/Cargo.toml` (feature `apm`; `[target.'cfg(windows)'.dependencies] webrtc-audio-processing = { git = "https://github.com/iamfatness/webrtc-audio-processing", rev = "79d84c8028de1143a8b2e30506e0b6875bf2a8a9", features = ["bundled"], optional = true }`), `src/win/audio.rs`, `windows/scripts/build-core.ps1` (`-Features apm` default for app builds), `.github/workflows/ci.yml` (`windows app`: `pip install meson==<exact> ninja==<exact>`, `cargo test -p connect-desk --features apm --test apm`), `CLAUDE.md`

**Interfaces:**
- Produces: `EchoProcessor` (crate-private trait; `NoEcho` when `apm` is off or `echo_removal == false`): `analyze_render(&mut self, lr: &[f32; 960])`, `process_capture(&mut self, mono: &mut [f32; 480])`, `set_delay_ms(&mut self, ms: u32)` (= input + output reported latency), `set_enabled(&mut self, on: bool)`. Render frames reach the capture thread through an `rtrb` ring of 200 ms; an empty ring feeds silence (counted).

- [ ] **Step 0 (owner or agent with org rights):** fork `5060-Solutions/webrtc-audio-processing` into `iamfatness` with its submodule at the pinned commit. If that is not possible, pin the PR head directly and record the risk.
- [ ] **Step 1: Write the failing tests** (`tests/apm.rs`, `#[cfg(all(windows, feature = "apm"))]`):
  - `erle_at_least_20_db_after_2_s`: far end = chirp probe + pink noise at −20 dBFS; mic = far end delayed 40 ms × 0.5 plus −60 dBFS noise; ERLE (echo power in / out, 2-10 s) ≥ 20 dB.
  - `double_talk_keeps_near_end`: near-end chirp during far-end speech-like noise → `chirp::detect_onsets` finds ≥ 90% of near bursts after processing.
  - `disabled_is_bit_exact`: `set_enabled(false)` → output equals input.
  - `ten_ms_frames_only`: 480 in, 480 out; process time p99 printed, ≤ 2 ms in release.
  - In `audio_engine.rs` (fake): `echo_off_uses_no_echo`, `render_reference_reaches_capture_side`.
- [ ] **Step 2: Run** `cargo test -p connect-desk --features apm --test apm` on windows — FAIL.
- [ ] **Step 3: Implement.** AEC3 on, NS Moderate, AGC2 adaptive digital on, high-pass on. **If the build fails on windows-latest or ERLE < 20 dB, stop (decision 7's stop rule).**
- [ ] **Step 4: Run** — PASS in the `windows app` job; ERLE and p99 in the PR.
- [ ] **Step 5: Commit** `feat(desk): WebRTC APM echo removal on Windows`.

### Task 4: Global push-to-talk (hotkey model, controller, Raw Input)

**Files:**
- Create: `crates/connect-desk/src/keys/{mod.rs,engine.rs,controller.rs}`, `src/win/keys.rs`, `tests/{keys.rs,win_keys.rs}`
- Modify: `crates/connect-core/src/client.rs` (`current_panel`), `.github/workflows/ci.yml` (`windows app`: `CONNECT_INPUT_TEST=1 cargo test -p connect-desk --test win_keys`), `CLAUDE.md`

**Interfaces:**
- Consumes: `PanelInput` (`Press/Release`, `IfbPress/IfbRelease`, `CallAnswer`, `CallPress/CallRelease`, `ReplyPress/ReplyRelease`, `AllPress/AllRelease`, `ReleaseMomentary`, `ReleaseAll`), `StripSnapshot.strip/talk_allowed`, `PanelSnapshot.{ifbs, calls, ringing_from}`.
- Produces: keys types and `Hotkeys` (Shared interfaces); `ConnectClient::current_panel(&self) -> Option<PanelSnapshot>` (the last snapshot the client task built; exported). Crate-private: `HotkeyEngine::on_key(&mut self, key: KeyId, down: bool) -> Vec<DeskEvent>`, `on_system(&mut self, e: SystemEvent) -> Vec<DeskEvent>`, `enum SystemEvent { Locked, DesktopSwitched, Suspended, SessionDisconnected, KeyNotHeld(KeyId) }`, `enum DeskEvent { Down(DeskAction), Up(DeskAction), ReleaseMomentary, ShowPanel, Recorded(KeyId, Mods) }`; `DeskController::apply(&mut self, e: DeskEvent, panel: Option<&PanelSnapshot>) -> Vec<PanelInput>` (pure, remembers each held action's resolved target); `win_scan_to_hid(scan: u16, e0: bool, e1: bool) -> Option<KeyId>`.
- Resolution: `Strip{n}` → the strip with `strip == n` if `talk_allowed`, else nothing; `Ifb` → the first IFB key in show order; `CallTalk` → `CallAnswer` when ringing, else `CallPress/Release` on the active call, else nothing; `AllOff` → `ReleaseAll`; `ShowPanel` → listener only. Autorepeat downs are dropped. A binding with no
  modifiers matches whatever modifiers are held (an operator holding Shift in CVP still talks); a
  chord needs exactly its modifiers; releasing a modifier never releases a held key.

- [ ] **Step 1: Write the failing tests.** `tests/keys.rs` (all OSes):
  - `defaults_match_design`: strips 1-12 = HID 0x68-0x73 (F13-F24), CallTalk 0x62, Ifb 0x59, Reply 0x63, AllTalk 0x57, AllOff 0x48, ShowPanel 0x06 + Ctrl+Shift; `key_name` gives "F13", "Num 0", "Num 1", "Num .", "Num +", "Pause", "Ctrl+Shift+C".
  - `win_scan_table_matches_hid`: F13-F23 scan 0x64-0x6E → 0x68-0x72, F24 0x76 → 0x73; 0x52 → 0x62, E0 0x52 → 0x49; 0x53 → 0x63; 0x4E → 0x57; 0x4F → 0x59; E1 1D 45 → 0x48; 0x2E → 0x06.
  - `hold_then_release_is_press_release`, `autorepeat_down_is_ignored`, `release_targets_channel_resolved_at_press` (strips reorder mid-hold), `listen_only_strip_key_does_nothing`, `ifb_tap_never_latches` (through `connect_core::panel::reduce`: a 100 ms tap leaves the IFB off), `call_talk_answers_ringing_then_talks`, `all_off_releases_everything`, `show_panel_fires_listener_not_client`, `chord_requires_exact_mods`, `duplicate_binding_refused`.
  - `system_events_release_momentary_keep_latches`: F13 held, F14 latched; each `SystemEvent` except `KeyNotHeld` → `ReleaseMomentary`; a later F13 up emits nothing; F14 stays latched.
  - `watchdog_releases_key_not_held`: `KeyNotHeld(F13)` while held → `Up(Strip{1})`.
  - `record_returns_next_key_and_does_not_fire`.
  `tests/win_keys.rs` (`CONNECT_INPUT_TEST=1`, CI only, a test-owned foreground window):
  - `raw_input_registered_on_hidden_window`: `GetRegisteredRawInputDevices` has usage 1/6 with `RIDEV_INPUTSINK` and our window.
  - `injected_f13_reaches_sink_and_passes_through`: `SendInput` F13 (scan code) down/up → the engine saw `Down/Up` **and** the foreground window received `WM_KEYDOWN`/`WM_KEYUP` for `VK_F13`.
  - `key_up_after_focus_change_is_seen`: down, second window takes the foreground, up → `Up`.
  - `lock_message_releases`: `WM_WTSSESSION_CHANGE(WTS_SESSION_LOCK)` posted to the hidden window while F13 is held → `ReleaseMomentary`.
  - `watchdog_polls_only_while_held`: no `GetAsyncKeyState` calls with nothing held (counter).
- [ ] **Step 2: Run** `cargo test -p connect-desk --test keys` — FAIL.
- [ ] **Step 3: Implement** the model, the controller (inputs go to `ConnectClient::input` on the `cc-keys` thread) and the Windows source (decision 8: hidden window, raw input, WTS and power notifications, `SetWinEventHook(EVENT_SYSTEM_DESKTOPSWITCH)`, 20 ms watchdog while held). `cc-keys` is not a real-time thread (it only forwards).
- [ ] **Step 4: Run** all tests; `windows app` job — PASS.
- [ ] **Step 5: Commit** `feat(desk): global push-to-talk by raw input, pass-through, guaranteed release`.

### Task 5: Desktop panel rules, theme, placement and settings (shared with the Mac)

**Files:**
- Create: `crates/connect-desk/src/panel/{mod.rs,layout.rs,popups.rs,theme.rs}`, `src/{placement.rs,settings.rs}`, `tests/{layout,popups,theme,placement,settings}.rs`
- Modify: `crates/connect-core/src/panel/snapshot.rs` (`ifb_duck_db: f32` on `PanelSnapshot`, from the show view), the Apple `PreviewClient` fixtures that build `PanelSnapshot` (required iPhone job), `CLAUDE.md`

**Interfaces:**
- Produces: `PanelSize`, `KeyLine`, `KeyFace`, `TalkLight`, `TrayIcon`, `Popup` (Shared interfaces) and: `grid_dims(size: PanelSize) -> GridDims { cols: u8, rows: u8 }` (3 × 4, 2 × 6, 6 × 2; TalkLight 0 × 0); `key_faces(p: &PanelSnapshot, bindings: &[Binding], dark: bool) -> Vec<KeyFace>` (show order; line priority Talk > Talker > Level (listening) > Off; `cap` = the strip's hotkey name); `level_percent(db: f64) -> u8` = round((clamp(db, −60, 6) + 60) / 66 × 100) (as `Theme.swift`); `talk_light(p: &PanelSnapshot) -> TalkLight` (on air: `OnAir { channel: the channel I talk on }`; off air with a talker: `Talking`; else `Idle`); `tray_icon(p: Option<&PanelSnapshot>, s: &ClientState) -> TrayIcon` (not `Live` → Offline; tally Program → OnAir; tx → Talking in the first talking channel's colour; else Connected); `popups(prev: Option<&PanelSnapshot>, next: &PanelSnapshot) -> PopupDiff { show: Vec<Popup>, hide: Vec<PopupKind> }` (IncomingCall while `ringing_from`; CallSignal while a strip's `signal_flashing`; IfbInEar while `ifb_to_me` is non-empty, `duck_db = ifb_duck_db`; MicOff while `killed_by`); `theme(dark: bool) -> Vec<Token { name: String, argb: u32 }>`, `channel_color(hex: String, dark: bool) -> u32`; `Monitor { id: String, work: Rect, dpi: u32, primary: bool }`, `Rect { x: i32, y: i32, w: i32, h: i32 }`, `layout_key(m: Vec<Monitor>) -> String`, `snap(r: Rect, m: Vec<Monitor>, threshold_px: i32) -> Rect` (12 px), `restore(saved: Option<Rect>, size: Rect, m: Vec<Monitor>) -> Rect` (less than 50% visible → primary work area top-right, 16 px margin); `DeskSettings` (schema `v: 1`: bindings, input, output, ear, sidetone_db, echo_removal = true, exclusive = false, size = Grid3x4, keep_on_top = true, dark = true, placements `{layout_key: {size: Rect}}`, tally `{kind, address, pins: {input id: PIN}}`), `load_settings(path: String) -> DeskSettings` (missing → defaults; unreadable → defaults and the file renamed `.bad`), `save_settings(path: String, s: DeskSettings) -> Result<(), SettingsError>` (temp file + rename).

- [ ] **Step 1: Write the failing tests:** `grid_dims_match_design`; `key_faces_follow_show_order_with_caps` (12 strips, caps F13-F24); `key_line_priority` (talking beats a talker beats level; not listening → Off); `level_percent_matches_apple` (−60 → 0, 6 → 100, −12 → 73); `talk_light_three_states` (the Sizes artboard's three cases); `tray_icon_priority`; `popups_show_and_hide` (ring → show, answered → hide; signal flash on then off; IFB to me on/off with `duck_db = -12`; kill then next press); `theme_matches_styles_css` (parses `web/src/ui/styles.css` light and dark blocks, every token within 1/255 per channel); `channel_color_keeps_hue` (`#e5484d` dark → L 76%, C 0.15, hue of the input); `layout_key_is_order_independent`; `snap_to_edges_within_12px`; `restore_offscreen_goes_to_primary_top_right`; `settings_round_trip`, `corrupt_settings_fall_back_and_keep_bad_file`, `save_is_atomic` (a failed write leaves the old file).
- [ ] **Step 2: Run** `cargo test -p connect-desk` — FAIL.
- [ ] **Step 3: Implement.** Pure functions; no Windows code.
- [ ] **Step 4: Run** `cargo test --workspace`, the required iPhone job and `windows app` — PASS.
- [ ] **Step 5: Commit** `feat(desk): panel rules, theme tokens, placement and settings`.

### Task 6: Windows app shell: join, floating panel, sizes, tray, hotkeys and audio wired

**Files:**
- Create: `windows/ConnectWindows/Windows/{PanelWindow,TalkLightWindow,JoinWindow,TrayMenuWindow}.xaml(.cs)`, `Shell/{TrayIcon,WindowStyles,SingleInstance,Placement}.cs`, `Services/{Settings,NetworkWatch}.cs`, `ViewModels/{PanelViewModel,JoinViewModel,AppModel}.cs`, `Theme/Tokens.cs`, `Preview/PreviewClient.cs` (`#if DEBUG`, fixtures `panel-busy`, `panel-idle`, `panel-talking`, `panel-tally-program`, `panel-tally-nosignal`, `panel-reconnecting`, `panel-nomic`, `panel-16`), `windows/ConnectWindows.UITests/{ConnectWindows.UITests.csproj,PanelUiTests.cs}`, `windows/ConnectWindows.Tests/{PanelViewModelTests,SettingsTests}.cs`
- Modify: `ci.yml` (`windows app`: UI tests), `CLAUDE.md`, `README.md`

**Interfaces:**
- Consumes: Tasks 1-5 (`ConnectClient`, `AudioEngine`, `Hotkeys`, panel rules, `theme`, placement, settings).
- Produces: `AppModel` (one `ConnectClient`, one `AudioEngine`, one `Hotkeys`; listener callbacks hop to the UI `DispatcherQueue`); `NetworkWatch` (`NetworkInformation.NetworkStatusChanged` → `NetworkChanged()`; kind from the internet profile: WLAN → `WiFi`, WWAN → `Cellular`, `IanaInterfaceType == 6` → `Wired`, else `Other` → `SetNetwork`); settings at `%LOCALAPPDATA%\CoreVideo\Connect\settings.json`.
- Behaviour: launch with no show → Join window (guest link + name + JOIN; Google and Microsoft arrive in Task 11). Joined → panel at its saved place or `restore`'s default. Title bar: show name, ON AIR / PREVIEW badge, link ms, pin (Keep on top), Setup (opens Task 9's window; hidden until then), hide. Mic row (meter from `input_level_dbfs` at 30 Hz, member name · role). Keys from `key_faces`; pointer press/release → `Press/Release` (the core's tap rule); more than 12 keys scroll inside the grid. IFB and Call keys row. 3 px tally edge (dashed ink on No signal). One status line at most. Close / hide → panel hidden, session untouched. Tray: icon from `tray_icon`, left click toggles the panel, right click opens the menu (show name, ON AIR, link; Show panel, Size ›, Keep on top; Reply, All off, Mic off; Setup…, Leave show, Quit Connect). Mic off = `set_mic(false)` toggle. Quit = `leave()` then exit.

- [ ] **Step 1: Spike `WS_EX_NOACTIVATE`** (decision 12): a WinUI window with the style; a FlaUI click on a button raises its `Click` and `GetForegroundWindow()` is unchanged. Record the result; take the fallback if it fails.
- [ ] **Step 2: Write the failing tests.** `PanelViewModelTests`: fixture snapshots → 12 keys with caps, lines, colours; `panel-16` scrolls with keys at size; status line priority. `SettingsTests`: DPAPI not involved; a missing file gives the design defaults. `PanelUiTests` (FlaUI, `--fixture`): `PanelShowsTwelveKeysWithCaps`; `PanelClickKeepsForeground`; `SizesSwitchFromTrayMenu` (all four, each remembers its own place); `CloseHidesAndStaysConnected` (fixture client still `Live`; tray Show panel brings it back); `KeepOnTopToggles` (`WS_EX_TOPMOST` follows the pin and the tray item); `PanelIsToolWindow` (no taskbar button); `TallyEdgeProgramPreviewNoSignal` (edge and badge; No signal never a colour); `StatusReconnecting`; `SecondInstanceShowsPanel`; `TalkLightShowsOnAir`; `AxeScanPanel` (Axe.Windows: no errors, dark and light, every size). Every key's UIA name reads "<channel>, <state>, <hotkey>".
- [ ] **Step 3: Run** `dotnet test windows/ConnectWindows.Tests windows/ConnectWindows.UITests -p:Platform=x64` — FAIL.
- [ ] **Step 4: Implement** per the approved artboards (Main, Sizes, Scene, Tray, Join); load `impeccable`; comms-domain check in the PR (glanceable at arm's length; latched vs momentary without colour; on air never colour-only).
- [ ] **Step 5: Owner check** (portable build artifact from CI, unsigned): join a cloud show by guest link with a USB headset; F13 talks while CVP has focus and CVP still receives F13; close the panel and keep hearing; move the panel to a second monitor, restart, it comes back there.
- [ ] **Step 6: Commit** `feat(windows): app shell, floating panel, sizes, tray, hotkeys and audio`.

### Task 7: Installer, unsigned CI artifact, owner signing and install guide

**Files:**
- Create: `windows/installer/connect.nsi`, `windows/scripts/{package.ps1,sign-release.ps1}`, `docs/windows/windows-build-sign-install.md`
- Modify: `ci.yml` (`windows app`: `package.ps1`, upload `CoreVideoConnect-Setup-<id>-UNSIGNED.exe` and the portable zip), `CLAUDE.md`, `README.md`

**Interfaces:**
- Produces: `package.ps1 -ReleaseId <beta-YYYY-MM-DD-sha7|vX.Y.Z>` (publish self-contained Release, stage, `makensis`; refuses an existing output, as CVP); installer: per-user `%LOCALAPPDATA%\Programs\CoreVideo Connect`, Start menu shortcut, uninstaller in HKCU, refuses Windows builds below 19045, closes a running instance through the single-instance pipe before replacing files, never runs elevated; `sign-release.ps1 -Route trusted-signing|pfx|thumbprint -Path <folder>` signs `ConnectWindows.exe`, `connect_desk.dll` and the installer with SHA-256 + RFC 3161 timestamp, then `Get-AuthenticodeSignature` must be `Valid` for each (exit codes as CVP's script).

- [ ] **Step 1: Write the failing checks** (Pester, `windows/scripts/tests/package.Tests.ps1`): `package_refuses_existing_output`, `installer_has_min_build_19045`, `installer_is_per_user` (no `RequestExecutionLevel admin`), `sign_script_refuses_without_route`, `sign_script_never_reads_repo_secrets` (no path under the repo besides the target folder).
- [ ] **Step 2: Run** `Invoke-Pester windows/scripts/tests` — FAIL.
- [ ] **Step 3: Implement**; NSIS from the runner image (install pinned through Chocolatey if absent, step logs which).
- [ ] **Step 4: Owner guide**, numbered, one action per step: install from the CI artifact (SmartScreen "More info → Run anyway" while unsigned); sign with the owner's route; where settings and secrets live; uninstall; troubleshooting (headset not listed: Windows Sound settings privacy → microphone access for desktop apps).
- [ ] **Step 5: Run** the job — PASS; install, launch, uninstall on a clean Windows 10 22H2 VM or the owner's PC.
- [ ] **Step 6: Commit** `feat(windows): per-user installer, unsigned CI artifact, owner signing`.

### Task 8: Desktop mockup addendum (owner gate, doc only; in parallel with Tasks 6-7)

The approved artboards do not draw: listen on/off and level on a key; starting a private call from
the Call key ("CALL · Crew"); a controller's mic kill; feeds listen and level; more than one IFB; the
Setup **Show** and **Account** pages; Reply and All talk on the panel (hotkeys and tray only today).

**Files:** Modify `docs/design/desktop-panel.md`; create `docs/design/mockups/desktop/Addendum.dc.html`.

- [ ] **Step 1:** Load `impeccable`; draw in the approved language. Proposal to put to the owner: right-click (or long press) on a key opens a flyout with Listen, level slider and Call signal; mouse wheel over a key steps the level 3 dB; the Call key with no call opens a crew flyout (Call, Mic off for controllers); a second IFB appears as a second key in the IFB and Call row; Setup › Show lists feeds with listen and level; Setup › Account shows the person and Sign out.
- [ ] **Step 2:** Comms-domain check; publish as an artifact; record the owner's ruling in `desktop-panel.md`. **Task 9 does not start before this is approved.**
- [ ] **Step 3: Commit** `docs(design): desktop panel addendum`.

### Task 9: Pop-ups, pro keys, crew and the Setup window

**Files:**
- Create: `windows/ConnectWindows/Windows/{PopupWindow,SetupWindow}.xaml(.cs)`, `Views/Setup/{ShowPage,AudioPage,HotkeysPage,AccountPage}.xaml(.cs)`, `Views/{KeyFlyout,CrewFlyout}.xaml(.cs)`, `ViewModels/{PopupsViewModel,SetupViewModel}.cs`, `windows/ConnectWindows.UITests/{PopupUiTests,SetupUiTests}.cs`
- Modify: `PanelWindow`, `AppModel`, `CLAUDE.md`

**Interfaces:**
- Consumes: `popups`, `PanelInput` (calls, signal, mic kill, listen, level, feeds), `AudioEngine.inputs/outputs/start`, `Hotkeys.record/set_bindings`, `set_ear`, `set_sidetone_db`, `link_stats`, Task 8's approved addendum.
- Produces: pop-up cards (`WS_EX_NOACTIVATE`, topmost) stacked beside the panel on the side with room, or at the primary work area's bottom-right corner when the panel is hidden; Incoming call (Decline, Answer with the Call talk hotkey's cap), Call signal (Reply), IFB in your ear (with "Program ducked <n> dB"), Mic off · <who>. Setup window: normal window, left navigation Show, Audio, Hotkeys, Tally bridge (Task 12), Account (Task 11). Audio: Microphone, Headphones, Level meter, Comms ear Both / Left / Right, Sidetone, Echo removal (on), Exclusive mode (Task 14 wires it; shown disabled until then), Link "<rtt> ms <network> · <path>". Hotkeys: 12 strip rows + Call talk, IFB, Reply, All talk, All off, Show panel; click a row → "Press a key" → `record`; a duplicate moves the key (the old row reads "None").

- [ ] **Step 1: Write the failing UI tests:** `IncomingCallPopupAnswersWithCallTalk` (fixture `panel-ringing`; the Call talk action answers); `PopupNeverTakesFocus`; `PopupsGoToCornerWhenPanelHidden`; `CallSignalFlashesKeyAndReplyAnswers`; `IfbInEarShowsDuck`; `MicOffShowsWhoAndClearsOnNextPress`; `KeyFlyoutListenAndLevel`; `CrewFlyoutStartsCallAndControllerMicOff`; `SetupAudioAppliesDevices` (fake engine records `AudioConfig`); `EarPersistsAndReachesCore` (Left survives restart; `set_ear(Left)` before join); `SetupHotkeysRecordsAndMoves`; `AxeScanSetupAndPopups` (dark and light).
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement** per the artboards (Alerts, SetupAudio, SetupHotkeys) and the addendum; views send `PanelInput` only; tones are the core's.
- [ ] **Step 4: Run** — PASS. Owner check: answer a browser producer's call with Num 0 while CVP has focus; IFB from the producer ducks the program feed and shows the card; Left ear puts all Connect audio in the left cup.
- [ ] **Step 5: Commit** `feat(windows): pop-ups, pro keys, crew and setup`.

### Task 10: Worker loopback redirect for desktop sign-in (deploy needs the owner's yes)

**Files:**
- Modify: `services/connect/src/web/auth.ts` (`appParams` accepts `app_port`; `web_logins.app` JSON gains `port`), `services/connect/test/appAuth.test.ts`, `CLAUDE.md`

**Interfaces:**
- Consumes: phase 2 Task 5 app endpoints (unchanged for the iPhone).
- Produces: `GET /auth/signin?app=1&app_challenge=C&app_state=S&app_port=P` (P: decimal 1024-65535, no sign, no leading zero, once); the app login's callback redirects to `http://127.0.0.1:P/app/signed-in?code=<code>&state=S` (failure `?error=failed&state=S`); without `app_port` the https `/app/signed-in` as today. No migration (the JSON column carries the port).

- [ ] **Step 1: Write the failing tests:** `app signin with app_port stores the port`; `app_port out of range, repeated, signed or with leading zeros is 400`; `app_port without app=1 is 400`; `loopback app callback redirects to 127.0.0.1 with code and state`; `loopback failure redirects with error and state`; `no app_port keeps the https landing (iPhone unchanged)`; `Location host is always 127.0.0.1`; `no code or port in any log line`.
- [ ] **Step 2: Run** `npm test -w services/connect -- appAuth` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `npm run typecheck -w services/connect && npm test -w services/connect` — PASS.
- [ ] **Step 5: Commit** `feat(worker): loopback redirect for desktop app sign-in`. **Deploy only on the owner's yes** (Task 11's owner check needs it).

### Task 11: Windows sign-in, Your shows, Account

**Files:**
- Create: `windows/ConnectWindows/Services/{LoopbackSignIn,SecretStore}.cs`, `windows/ConnectWindows.Tests/{LoopbackSignInTests,SecretStoreTests}.cs`, `windows/ConnectWindows.UITests/ShowsUiTests.cs`
- Modify: `JoinWindow`, `AccountPage`, `AppModel`, `CLAUDE.md`

**Interfaces:**
- Consumes: Task 10; `redeem_app_code`, `fetch_me`, `sign_out`, `join_signed_in`.
- Produces: `LoopbackSignIn.StartAsync(Provider p, CancellationToken ct) -> Task<AppSession>` (32-byte verifier and state from `RandomNumberGenerator`, `app_challenge = base64url(SHA256(verifier))`, `TcpListener(IPAddress.Loopback, 0)`, system browser via `Launcher.LaunchUriAsync`, one request accepted, state checked before redeem, answers `303` to `https://connect.corevideo.io/app/signed-in`, listener closed after 5 minutes or on cancel); `SecretStore.Set/Get/Delete(string account)` (DPAPI `CurrentUser`, entropy `"CoreVideoConnect.v1"`, file decision 16; accounts `app-session`, `rejoin:<code hash>`, `obs-password`).

- [ ] **Step 1: Write the failing tests:** `ChallengeIsS256OfVerifier`; `StateMismatchNeverRedeems`; `ErrorCallbackFails`; `ListenerBindsLoopbackOnlyAndAcceptsOneRequest`; `AnswersRedirectToStaticPage`; `ListenerClosesAfterTimeout`; `SecretStoreUsesCurrentUserDpapi` (another user's scope cannot decrypt: `ProtectedData.Unprotect` with `LocalMachine` fails); `ExpiredSessionShowsSignIn` (`SignedOut` → secret deleted, sign-in buttons); `SignOutKeepsNothing` (session gone, guest rejoins kept); `ShowsUiTests`: live first with the large Join, scheduled with time, org names only when multi-org, refresh every 10 s while visible.
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement** per the Join artboard (signed out: Google and Microsoft take the Your shows column); Account page per the addendum.
- [ ] **Step 4: Run** — PASS. Owner check (after Task 10's deploy): sign in with Google and with Microsoft, the live show first, join in one click, sign out of Manage in the browser and stay connected.
- [ ] **Step 5: Commit** `feat(windows): sign-in by loopback, Your shows, account`.

### Task 12: Tally bridge clients and the Tally bridge page (local)

**Files:**
- Create: `crates/connect-desk/src/tally/{mod.rs,atem.rs,vmix.rs,obs.rs}`, `tests/tally.rs` (fake ATEM, vMix and OBS servers on loopback), `windows/ConnectWindows/Views/Setup/TallyPage.xaml(.cs)`, `windows/ConnectWindows.UITests/TallyUiTests.cs`
- Modify: `crates/connect-desk/Cargo.toml` (`tungstenite` exact, `sha2`, `base64`, `quick-xml` exact), `CLAUDE.md`

**Interfaces:**
- Produces: `TallyBridge::new(listener: Arc<dyn BridgeListener>) -> Arc<TallyBridge>`; `start(kind: BridgeKind, address: String, password: Option<String>)`; `stop()`; `set_pins(pins: HashMap<u32, u32>)` (input id → PIN); `report() -> Option<TallyReport>`; `BridgeListener { fn on_state(&self, s: BridgeState); }` (on change, at most every 100 ms). `report_from(inputs: &[BridgeInput], pins: &HashMap<u32, u32>) -> TallyReport` (unmapped inputs left out; a PIN on several inputs is program if any is, else preview if any is; `known` = every mapped PIN while connected). Default ports 9910 / 8099 / 4455 when the address has none.

- [ ] **Step 1: Write the failing tests** (`tests/tally.rs`, all OSes): `atem_handshake_and_acks` (client hello answered; every packet with the ack-request flag acked with its id); `atem_tlsr_maps_program_preview`; `atem_inpr_names`; `atem_silence_5s_is_no_signal_and_reconnects`; `vmix_subscribe_and_parse_tally_line` (`TALLY OK 0121` → 1 off, 2 program, 3 preview, 4 program); `vmix_xml_titles`; `vmix_poll_gap_6s_no_signal`; `obs_identify_auth_matches_v5_vector` (the obs-websocket v5 documentation's password, salt and challenge → its auth string); `obs_program_and_preview_scene_events`; `obs_without_studio_mode_has_no_preview`; `obs_bad_password_is_auth_failed`; `report_from_mapping_rules`; `readers_have_no_timeout` (every bridge socket's read timeout is `None`).
- [ ] **Step 2: Run** `cargo test -p connect-desk --test tally` — FAIL.
- [ ] **Step 3: Implement** (decision 17); the page per the SetupTally artboard: ATEM / vMix / OBS, Address (password for OBS, stored by `SecretStore`), the switcher's name once connected, input rows with a crew picker (PIN · name from the roster once Task 13 lands; a PIN field until then), live ON AIR / PREVIEW per input.
- [ ] **Step 4: Run** — PASS. Owner check with the owner's switcher(s) (Q4): inputs named, ON AIR and PREVIEW follow cuts within 100 ms, unplugging the switcher shows No signal.
- [ ] **Step 5: Commit** `feat(desk): ATEM, vMix and OBS tally bridge clients`.

### Task 13: Bridge tally to the show (starts only after the owner answers Q1-Q3; deploys need the owner's yes and an AMI roll)

The spec says the bridge "relays to the show's mixer" but defines no server side: today a node has
one tally source per show (the CVP tally service through the Worker, keyed by PIN). Decision 18 is the
proposal; the owner's answers may change it, and then this task is re-planned before it starts.

**Files:**
- Modify: `crates/connect-proto/src/{msg.rs,config.rs}` (+ `web/src/protocol/` regenerated), `crates/connect-server/src/{control.rs,tally.rs}`, `crates/connect-server/tests/tally.rs`, `services/connect/src/roles.ts` (grant `tally_bridge`, default per Q1) and tests, `crates/connect-core/src/client.rs` (`set_bridge_tally(report: Option<TallyReport>)`), `crates/connect-desk/src/tally/mod.rs` (feeds the client), the Tally page's crew picker, `CLAUDE.md`

**Interfaces:**
- Produces (proposal): `ClientMsg::TallyBridge { program: Vec<u32>, preview: Vec<u32>, known: Vec<u32> }`, `ClientMsg::TallyBridgeStop`; `ShowView` member field `tally_bridge: bool` (absent = false); `RosterEntry.tally_pin: Option<u32>`; node: accepted only from a session whose member has the grant, one bridging session per show (another gets `Error { code: Busy }`), stale 3 s after the last message, ends when that session leaves; merged with the CVP source per Q2; `ConnectClient::set_bridge_tally` sends on change and every 1 s while `Some`.

- [ ] **Step 1: Write the failing tests:** node: `bridge_tally_reaches_pin_members`; `bridge_refused_without_grant`; `second_bridge_is_busy`; `bridge_stale_after_3s_is_no_signal`; `bridge_session_leaving_ends_source`; `bridge_and_cvp_merge_per_owner_rule`; `old_client_never_sends_bridge` (no grant in the view → nothing sent); Worker: `tally_bridge grant resolved from role and override`; core: `set_bridge_tally_resends_every_second_and_stops`.
- [ ] **Step 2: Run** `cargo test -p connect-server --test tally && cargo test -p connect-core && npm test -w services/connect` — FAIL.
- [ ] **Step 3: Implement**; regenerate ts-rs bindings.
- [ ] **Step 4: Run** all gating jobs — PASS.
- [ ] **Step 5: Commit** `feat(tally): tally bridge from a desktop member to the show`. **Deploy order (protocol change): AMI build, launch template roll and node replacement before the Worker; each on the owner's yes.**

### Task 14: Low-latency mode (exclusive WASAPI, low-delay Opus)

**Files:**
- Modify: `crates/connect-core/src/{audio/codec.rs,client.rs}` (`set_low_latency`), `crates/connect-core/tests/audio.rs`, `crates/connect-desk/src/{audio/mod.rs,win/audio.rs}`, `tests/{audio_engine,win_wasapi}.rs`, `AudioPage` (Exclusive mode toggle live), the Apple `PreviewClient` if any generated type changes, `CLAUDE.md`

**Interfaces:**
- Produces: `ConnectClient::set_low_latency(&self, on: bool)` (applies at the next session: `UpEncoder::low_delay()` = `RESTRICTED_LOWDELAY`, in-band FEC 0, 480-sample frames; jitter `{min, min}` of the current floor); exclusive open per decision 19; `EngineState::Running { exclusive: true }` or `ExclusiveRefused`.

- [ ] **Step 1: Write the failing tests:** `low_delay_encoder_settings`; `low_latency_pins_jitter` (wired → `{10, 10}`); `exclusive_refused_falls_back_to_shared` (fake returns `AUDCLNT_E_DEVICE_IN_USE` → shared `Running`, `ExclusiveRefused` reported once, toggle reads off); `exclusive_off_by_default`; win (`CONNECT_WASAPI_TEST=1`): `exclusive_opens_at_minimum_period`.
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** `feat(windows): low-latency mode, exclusive WASAPI and low-delay Opus`.

### Task 15: Probe on Windows and the Windows LAN lab

**Files:**
- Create: `tools/lan-lab/lan-lab.ps1`, `windows/ConnectWindows/Services/ProbeRun.cs`, `windows/ConnectWindows.Tests/ProbeArgsTests.cs`
- Modify: `tools/lan-lab/README.md`, `crates/connect-core/src/probe.rs` (route and network names for Windows), `CLAUDE.md`

**Interfaces:**
- Consumes: `probe_start`, `probe_stop`, `probe_report_json`, `connect-probe pair`.
- Produces: `ConnectWindows.exe --probe --link <url> --name <n> [--talk <ch>] --seconds <s> --out <json>` (joins through the real engine and the user's chosen devices, no UI, exits with the report written); `lan-lab.ps1 [-Ip <lan ip>]` on a second wired Windows machine: checks `caddy`, `node`, `cargo`; host `$env:COMPUTERNAME.local`; the same processes and ports as `lan-lab.sh` (wrangler dev 8787, harness 8788, devnode 8080 / UDP 3479, Caddy `tls internal` on 8443 and 8444); seeds the two-channel show and two one-use links (Windows PC: talk 1 listen 2; Reference: talk 2 listen 1); prints the Caddy root path (the client PC installs it with `certutil -addstore -user Root`, and removes it after).

- [ ] **Step 1: Write the failing tests:** `ProbeArgsTests` (required flags, defaults, refused combinations); `probe_report_names_windows_route_and_network` (`headset`, `wired`, `direct`); `probe_through_engine_fake_backend` (two cores, one through `AudioEngine` on the fake backend at 10 ms periods, 60 s: both directions n ≥ 27, missed ≤ 10%, p95 ≤ `core_path_p95_ms` + 10).
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement**; verify on two Windows machines that `connect-probe run` and the app's `--probe` join through the lab.
- [ ] **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** `feat(probe): Windows probe run and LAN lab`.

### Task 16: Acceptance on the owner's Windows PC

**Files:** Create `docs/proof/2027-01-windows-latency.md`; modify `CLAUDE.md`, `README.md`, `docs/design/desktop-panel.md` (known limits).

- [ ] **Step 1: Wired, pass/fail.** The owner's Windows PC on wired Ethernet with a USB or wired headset, shared mode, echo removal on; the second machine on the same switch running `lan-lab.ps1` and `connect-probe run --link <reference> --name Reference --talk 2 --seconds 300 --out ref.json`; the PC runs `ConnectWindows.exe --probe --link <pc link> --name PC --talk 1 --seconds 300 --out pc.json`. `connect-probe pair pc.json ref.json` and `pair ref.json pc.json`. **Pass: both directions p95 ≤ 75 ms, missed ≤ 10%** (the only pass/fail figures; jitter p95 and underruns recorded). Record periods, stream latencies, device names and the path. If it fails, stop and bring the numbers to the owner; levers in order: the phase 2 "drop a quiet frame only when the next is buffered" fix, `IAudioClient3` smaller shared periods on a device that offers them, echo removal off on headset routes.
- [ ] **Step 2: PTT while CVP has focus** (owner, no injection): with CVP focused, then OBS, then a text field: hold F13 talks and CVP still receives F13; Win+L while holding (releases); a UAC prompt while holding (releases); an elevated app focused (record: presses not seen, a held key released by the watchdog); latched key survives all of these; keys still pass through in every case.
- [ ] **Step 3: Tally bridge** with the owner's switcher(s): the camera member's panel shows ON AIR within 200 ms of a cut (after Task 13's deploy).
- [ ] **Step 4: Best effort, published:** low-latency mode (exclusive) on the same rig; a cloud show in the same region, signed in; Wi-Fi; 300 s each, both directions.
- [ ] **Step 5:** Write the proof doc: hardware, Windows build, devices, periods, the model (device-reported, USB hardware latency outside it, far end without device I/O), p50/p95/max/n/missed per run, underruns, "no stability claim beyond these windows". Commit `docs(proof): Windows latency and PTT acceptance`.

---

## Execution

| Task | PR | Implementer | Review | Verified where |
|---|---|---|---|---|
| 1 binding + skeleton | `feat/win-binding` | subagent | code reviewer | `windows app`; required iPhone job |
| 2 WASAPI | `feat/desk-wasapi` | subagent | code reviewer + real-time check | CI (fake); **Windows dev PC** (`CONNECT_WASAPI_TEST`) |
| 3 APM | `feat/desk-apm` | subagent | code reviewer | `windows app` (ERLE) |
| 4 PTT | `feat/desk-keys` | subagent | code reviewer + adversarial (stuck keys) | CI incl. injected tests |
| 5 panel rules | `feat/desk-panel` | subagent | code reviewer | CI all OSes; required iPhone job |
| 6 app shell | `feat/win-shell` | subagent | code reviewer + a11y + comms-domain | `windows app`; **owner PC** |
| 7 installer | `feat/win-installer` | subagent | code reviewer | `windows app`; **owner signs** |
| 8 addendum | `docs/desktop-addendum` | subagent (design) | **owner approval** | owner |
| 9 pro + setup | `feat/win-pro-setup` | subagent | code reviewer + comms-domain | `windows app`; **owner PC** |
| 10 Worker loopback | `feat/worker-loopback` | subagent | **adversarial security reviewer** | `worker`; **deploy on owner's yes** |
| 11 sign-in | `feat/win-signin` | subagent | adversarial (sign-in, DPAPI) | `windows app`; **owner PC** after 10 |
| 12 bridge clients | `feat/desk-tally` | subagent | code reviewer | CI; **owner's switcher** |
| 13 bridge to show | `feat/tally-bridge` | subagent | code reviewer + security reviewer | CI; **owner answers first; AMI roll + Worker deploy on owner's yes** |
| 14 low latency | `feat/win-low-latency` | subagent | code reviewer | CI; Windows dev PC |
| 15 probe + lab | `feat/win-probe` | subagent | code reviewer | CI; two Windows machines |
| 16 acceptance | `docs/windows-proof` | owner runs, agent writes up | owner | **owner PC + second machine** |

Order: 1 → 2 → 3 → 4 → 5 → 6 → 7 → 9 → 11 → 12 → 13 → 14 → 15 → 16, with Task 8 drawn during 6-7
and approved before 9, and Task 10 any time before 11 (deployed before 11's owner check). Each PR
merges before the next branches.

## Owner questions (answers change what gets built)

1. **Q1 Tally bridge permission:** who may run a bridge into a show: any signed-in crew member, the
   controller roles (Producer, Director, TD), or a per-member grant set in Manage?
2. **Q2 Precedence:** when CVP's tally (tally.corevideo.io) and a bridge both report for one show,
   which wins for a PIN both know? (Proposal: CVP while it is live and knows the PIN, else the bridge.)
3. **Q3 How many bridges:** one per show, or several at once (an ATEM and a vMix)? Should bridge
   tally also go to tally.corevideo.io so panelist tally pages see it?
4. **Q4 Test hardware:** a second wired machine for the LAN lab (no Mac is to hand); which switchers
   the owner can test with (ATEM model, vMix, OBS version); the USB headset for the gate.
5. **Q5 Feed publishing from the desktop:** spec 7 puts "a desktop client publishing an audio input
   as a feed" in the first release, but the approved desktop design has no feed publishing. In
   phase 4, or later?
6. **Q6 Code signing:** which route and certificate (Azure Trusted Signing, OV or EV pfx)? CVP's
   release guide still says "not yet code-signed"; until one exists the installer is unsigned and
   SmartScreen warns.
7. **Q7 Elevated apps:** is CVP (or OBS) ever run as administrator on show PCs? Raw input cannot see
   a press while an elevated app has focus; if yes, the owner decides between "run Connect elevated
   too" (installer change) and accepting the limit.
8. **Q8 Undrawn controls (Task 8):** approve or change the addendum proposal (key flyout, crew
   flyout, second IFB key, Setup › Show and Account).
9. **Q9 ASIO:** confirm ASIO waits for phase 5 (low-latency mode uses WASAPI exclusive here).

## Owner steps

- Answer Q1-Q9; approve Task 8's addendum.
- Fork `5060-Solutions/webrtc-audio-processing` into `iamfatness` if the agent cannot (Task 3).
- Yes to deploy Task 10 (Worker); yes to Task 13's AMI roll, launch template roll and Worker deploy.
- Sign releases on the owner's PC (`sign-release.ps1`) once a certificate route exists.
- Task 16 rig: wired Windows PC, USB or wired headset, a second wired machine on the same switch.

## Spec notes found while planning

- Spec 13's phase table still lists Mac (3) before Windows (4); the owner's 2027-01-01 reorder is
  recorded only in `desktop-panel.md`.
- Spec 6 names the `webrtc-audio-processing` crate for Windows; its released versions do not build
  on MSVC (decision 7).
- Spec 8 says C# binds "through a C ABI"; no released C# generator matches the pinned UniFFI 0.33.0
  (decision 1).
- Spec 7 Tally: "relays to the show's mixer" has no protocol, permission or precedence rule (Q1-Q3).
- Spec 2 low-latency mode names ASIO and "render scheduling aligned to packet arrival"; this phase
  does neither (decision 19).
- Spec 7 Feeds and the desktop design disagree on feed publishing (Q5).

## Self-review

- Spec coverage: spec 8 Windows (global PTT while CVP/OBS focused → Tasks 4, 16; WASAPI device choice
  → 2, 9; tray → 6; mini panel → 6; tally bridge → 12, 13); spec 6 APM → 3; spec 2 goal 4 gate and
  low-latency mode → 14-16; spec 7 comms ear, calls, signal, IFB, mic kill, reply, all-talk, tally →
  Tasks 4, 5, 6, 9, 13; spec 10 sign-in → 10, 11; spec 11 (no new unencrypted path; loopback redirect
  carries only a PKCE-bound code) → 10, 11; spec 12 latency proof → 15, 16; distribution → 7. Gaps
  left to the owner: Q5 feeds, Q9 ASIO, decision 24 list.
- Types: `KeyId`, `Mods`, `Binding`, `DeskAction`, `AudioConfig`, `EngineState`, `PanelSize`,
  `KeyFace`, `KeyLine`, `TalkLight`, `TrayIcon`, `Popup`, `BridgeState`, `TallyReport` are defined once
  (Shared interfaces) and used with the same names in Tasks 2-16; `current_panel` (Task 4),
  `link_stats` (Task 2), `ifb_duck_db` (Task 5), `set_low_latency` (Task 14), `set_bridge_tally`
  (Task 13) are each added once.
- Review Focus lines each have named tests (Tasks 2, 4, 5, 6, 9, 12, 13, 14) and owner checks (16).
