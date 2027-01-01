# Connect Phase 4: Windows desktop app Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (owner's choice, 2027-01-01: an agent per task, a task review, then a final whole-branch review, as phase 2). Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A WinUI 3 Windows app on `connect-core` that an operator at a shared show PC keeps floating
beside CVP and OBS: global push-to-talk that passes through to the focused app, separate WASAPI
microphone and headphones or an ASIO interface, WebRTC echo removal, program feed publishing, tray
presence, the approved floating key panel and pop-ups, sign-in, a tally bridge (ATEM, vMix, OBS) into
the show, and the 75 ms p95 wired LAN gate.

**Architecture:** Everything that is not a WinUI view is Rust. A new crate, `connect-desk` (rlib +
cdylib), sits on `connect-core` and holds the desktop logic the Mac app (phase 3, after this) reuses:
the hotkey model and the controller that turns hotkeys into panel inputs, the panel size / key face /
talk light / tray / pop-up rules, theme tokens, window placement math, the settings schema and the tally
bridge clients. Behind `cfg(windows)` it also owns the audio engine (WASAPI and ASIO backends behind one
interface, own real-time threads calling the core's `cc_audio_*` ends), the WebRTC APM and the Raw
Input key source, so the audio hot path and the push-to-talk path never enter .NET. `connect-core`
gains the feed uplink (second m-line) the web panel already has. The C# app binds to both crates'
UniFFI surface through one `connect_desk.dll` and owns only windows, the tray icon, DPAPI secrets, the
loopback sign-in listener and OS network events.

**Tech Stack:** Rust 1.100.1 (`connect-core`, UniFFI 0.33.0, `windows` crate, `webrtc-audio-processing`
bundled, `asio-sys` + Steinberg ASIO SDK 2.3.5, `tungstenite`, `sha2`, `quick-xml`), C# / .NET 10 /
WinUI 3 (Windows App SDK) / CsWin32, `uniffi-bindgen-cs`, xUnit, FlaUI (UIA3), Axe.Windows, NSIS,
Cloudflare Worker (TypeScript, D1, vitest), GitHub Actions `windows-latest`.

**Spec:** `docs/superpowers/specs/2026-12-19-corevideo-connect-design.md` (sections 2 goal 4, 6, 7
Feeds and Tally, 8 Windows, 11, 12, 13 phases 3 and 4; phase order, desktop ASIO and desktop feed
publishing amended 2027-01-01 on this branch). Design: `docs/design/desktop-panel.md` and
`docs/design/mockups/desktop/*.dc.html` (owner-approved 2027-01-01), `PRODUCT.md`,
`docs/design/web-panel.md`. Structure and the shared core:
`docs/superpowers/plans/2026-12-25-connect-phase2-core-iphone.md`.

## Global Constraints

- Everything in `CLAUDE.md` "Global constraints" and the phase 2 plan's Global Constraints holds: Opus
  48 kHz, uplink mono 10 ms ~32 kbit/s FEC on DTX off, downlink stereo 10 ms; DTLS-SRTP + WSS only;
  channel access from show config only; talk gated on the client and in the mixer. Feed uplink (phase
  1 call): mono, 64 kbit/s, 10 ms, FEC on; one feed track per session; a publisher never hears its
  own feed.
- **Done when (spec 13, phase 4):** "Same as Mac, PTT works while CVP has focus" (phase 3's row:
  global PTT hotkey, device choice, tally bridge), plus ASIO devices and feed publishing from the
  desktop (owner 2027-01-01). Windows runs before the Mac (owner 2027-01-01).
- **Latency gate (spec 2 goal 4, phase 2 Task 13 rule):** wired Windows PC, the owner's audio
  interface on default audio settings (WASAPI shared): `connect-probe pair` **p95 ≤ 75 ms both
  directions, missed ≤ 10%**, end to end with device-reported I/O. Low-latency mode (WASAPI
  exclusive) and ASIO are measured and published, never gates.
- Client jitter floor as phase 2: `JitterConfig::WIRED` (10..60) when the network is wired and the
  output route is wired (on Windows every non-Bluetooth endpoint is a wired route); `DEFAULT` (20..60)
  otherwise.
- **Sidetone is off by default on the desktop (owner 2027-01-01):** operators monitor through their
  interface's hardware direct monitoring; Setup › Audio can turn it on.
- **Push-to-talk keys pass through to the focused app (owner 2027-01-01): no low-level keyboard hook**
  (`WH_KEYBOARD_LL`), no `RegisterHotKey` for PTT, no input injection on the owner's PC (tests that
  inject input run only in CI, `CONNECT_INPUT_TEST=1`). CVP and OBS never run as administrator (owner
  2027-01-01): no elevation handling beyond the key-release rules.
- Design rulings (owner 2027-01-01): floating movable panel, sizes 3 × 4 (default, 392 px wide),
  Column 2 × 6, Row 6 × 2, Talk light (44 px pill); no full screen; Keep on top pin (default on);
  close hides to the tray and stays connected; in-app always-on-top pop-ups, never OS notifications;
  3 px tally edge; hotkey defaults F13-F24 for strips 1-12, Call talk Num 0, IFB Num 1, Reply Num .,
  All talk Num +, All off Pause, Show panel Ctrl+Shift+C.
- Key rules as the web (`web-panel.md`): hold talks, a tap under 260 ms latches, pressing a latched
  key unlatches, IFB and All talk are hold only, All off drops every talk, IFB, all-talk, reply and
  call key. Desktop difference: focus changes never release global hotkeys; lock, secure desktop,
  suspend and session disconnect release momentary keys; latches stay.
- Tally bridge (owner 2027-01-01): only members with `controller` may bridge; several bridges per
  show, each owning its own panelist numbers; CVP tally wins over a bridge for the same panelist
  number; bridge tally stays in Connect (never published to tally.corevideo.io).
- Look: Direction A "Running lights", the OKLCH tokens of `web/src/ui/styles.css`, **dark by
  default**; red only for on air, green preview and health, blue (hue 250) private call, violet
  (hue 300) IFB, dashed ink edge = tally No signal. Type: Segoe UI, Bahnschrift SemiCondensed where
  the web uses Barlow Semi Condensed. **No explanatory UI copy** (labels, values, states only).
- Real-time rules (phase 2): no timed socket reads on any platform (one blocking reader thread per
  socket; liveness from protocol traffic, never `SO_RCVTIMEO`); audio and network threads at real-time
  priority (WASAPI threads: MMCSS "Pro Audio"; ASIO: the driver's own thread; core threads:
  `THREAD_PRIORITY_TIME_CRITICAL`); device callbacks never allocate or lock; callbacks to C# never run
  on a real-time thread.
- Never on air: nothing here may cut a live session (sign-out, device loss, feed loss, bridge failure,
  settings changes: none disconnects). Production deploys, DNS and AWS changes need the owner's
  explicit yes; Tasks 11 and 14 are flagged.
- Windows 10 22H2 (build 19045) or later, x64 only. The installer refuses older builds.
- **Unsigned for now (owner 2027-01-01):** CI builds unsigned artifacts named `UNSIGNED`; the
  SmartScreen warning is accepted for test builds; the certificate is chosen at release (phase 6). No
  signing key or script in CI or the repo.
- **ASIO SDK:** never committed or redistributed; CI fetches the pinned zip and checks its SHA-256; an
  installer built with ASIO is not uploaded until the owner has the signed Steinberg licence agreement
  (decision 20).
- **CI (owner rule):** the only required check stays `iPhone app compiles`; this plan adds no required
  check and no branch-protection rule. The new `windows app` job gates by normal review practice (a
  red run blocks merge by convention, like `worker` and `web`). macOS jobs stay advisory; Cargo and
  `connect-core` changes trigger the required iPhone job, which must stay green.
- The repo is public: no secrets, tokens, owner email or `D:\dev\secrets` content in it.
- Merge as we go: each task is one PR from fresh `origin/main`, merged before the next starts. Keep
  `CLAUDE.md` and `README.md` current in the same PR. Commits end with
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. UI tasks load `impeccable` and end with
  the comms-domain check.

## Decisions (calls unless marked owner; rejected alternatives per line)

| # | Decision | Rejected |
|---|---|---|
| 1 | **C# binding = `uniffi-bindgen-cs` (NordSecurity), pinned exactly.** Checked 2027-01-01: the workspace pins `uniffi = "=0.33.0"`; the newest released generator is `v0.12.1+v0.32.2` (uniffi 0.32.2), which **cannot load a 0.33 library** (contract version moved 30 → 33). uniffi 0.33 support is open PR NordSecurity/uniffi-bindgen-cs#198 (head `dennisameling/uniffi-bindgen-cs@87f91dd4dd1a62768233e34a099bd40a35c39aca`, 187/187 binding tests reported). Task 1 pins a released `v*+v0.33.0` tag if one exists at execution, else that exact commit (`cargo install --git --rev --locked`); the generated C# is reviewable source. Async functions and foreign traits (`ClientListener`) are supported. This is still "to C# through a C ABI" in spec 8's sense (generated P/Invoke over UniFFI's C ABI) | Downgrade the workspace to uniffi 0.32.2 (re-churns the shipped Swift bindings and the required iPhone job for a Windows tool); hand C ABI + P/Invoke for the whole surface (hand-kept marshalling of ~40 records and enums; kept only as the fallback in Task 1) |
| 2 | New crate `crates/connect-desk` (`lib` + `cdylib` `connect_desk.dll`) on `connect-core`; its platform-neutral modules (keys model, controller, panel rules, theme, placement, settings, tally bridge) build and test on all three OSes; `win::*` (WASAPI, ASIO, APM, Raw Input) is `cfg(windows)` | Desktop code inside `connect-core` behind a feature (every desktop change re-runs the required iPhone job and grows the iOS library); in C# (the Mac would rewrite it) |
| 3 | **Audio engine in Rust** over a crate-private `Backend` trait with three implementations: `fake` (all OSes, tests), `wasapi`, `asio` (decision 20). WASAPI: event-driven shared mode, 48 kHz float32 (capture mono, render stereo) through `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM`; `IAudioClient3::InitializeSharedAudioStream` at the engine's minimum period when the mix format is already 48 kHz; render fills one device period per event (spec 2). Threads `cc-wasapi-in` / `cc-wasapi-out` join MMCSS "Pro Audio" and wait on the stream event and a stop event with `INFINITE` | NAudio / C# (GC pauses, a P/Invoke per buffer); `cpal` (full-buffer render, no `IAudioClient3`, no category or ducking control) |
| 4 | WASAPI: separate input and output devices, each its own `IAudioClient` and thread; the capture clock drives the uplink, the render clock pulls the playout; no resampler. ASIO: one driver for input and output (one clock), channels chosen within it | One duplex device only on WASAPI (spec 8 asks for separate choice) |
| 5 | Streams use `AudioCategory_Other` and opt out of Windows communications ducking (`IAudioSessionControl2::SetDuckingPreference(TRUE)`); "Default" follows the **eConsole** default endpoint | `AudioCategory_Communications` / eCommunications (Windows ducks other apps by 80% by default: CVP and OBS monitoring would drop) |
| 6 | Device identity = endpoint ID (ASIO: `asio:<driver name>`); hot-plug through `IMMNotificationClient` (ASIO: `kAsioResetRequest`); a lost chosen device releases every key (`route_changed(.., lost_previous: true)`), the engine reopens on the WASAPI default and reports `InputLost` / `OutputLost`. Route: every non-Bluetooth output → `Route::Headset` (a desktop output is a wired route: WIRED jitter floor, sidetone allowed when turned on); enumerator `BTHENUM` / `BTHHFENUM` / `BTHLEDevice` → `Route::Bluetooth`; `Route::Speaker` (the iPhone's built-in speaker) is never reported on Windows, where echo removal is its own setting | Mapping the "Speakers" form factor to `Route::Speaker` (most audio interfaces report it: they would lose the WIRED floor and sidetone) |
| 7 | **WebRTC APM:** `webrtc-audio-processing` with `bundled`. Released 2.1.0 does **not** build on MSVC (upstream #34, open since 2023); open PR tonarino/webrtc-audio-processing#102 fixes it (head `5060-Solutions/webrtc-audio-processing@79d84c8028de1143a8b2e30506e0b6875bf2a8a9`). Fork that commit into the `iamfatness` org and pin it by `rev`; switch to crates.io when a release carries it. Feature `apm` of `connect-desk` (off by default, so the Rust matrix needs no meson); `meson` and `ninja` pinned through pip in the `windows app` job. AEC3 on, noise suppression Moderate, AGC2 adaptive digital, high-pass on; runs in the capture callback in 10 ms frames with the render reference from a wait-free ring; never on the feed. **Stop rule:** if the pin does not build or misses the ERLE gate, stop and bring the options to the owner (vendor the C++ under `third_party/`; port ZComms' speexdsp; the Windows voice capture DSP) | speexdsp now (the spec replaces it); Windows' own AEC through the Communications category (ducks other apps; quality depends on each driver's APO) |
| 8 | **Push-to-talk = Raw Input** (`RegisterRawInputDevices`, usage page 1 usage 6, `RIDEV_INPUTSINK`) on a hidden, never-shown top-level window owned by the Rust thread `cc-keys`: WM_INPUT arrives while any app has focus and the key is not consumed, so it passes through. Key release is guaranteed by raw key-up events (focus changes do not stop them), by releasing momentary keys on `WTS_SESSION_LOCK`, `WTS_CONSOLE_DISCONNECT`, `WTS_REMOTE_DISCONNECT`, `PBT_APMSUSPEND` and `EVENT_SYSTEM_DESKTOPSWITCH` (`SetWinEventHook`, `WINEVENT_OUTOFCONTEXT`: UAC and Ctrl+Alt+Del secure desktops), and by a watchdog that, while any momentary hotkey is held, reads `GetAsyncKeyState` every 20 ms and releases a key that reads up (any key-up lost on the way) | `RegisterHotKey` (consumes the key, no key up); `WH_KEYBOARD_LL` (owner ruling); `GetAsyncKeyState` polling alone (misses taps shorter than the poll) |
| 9 | Key identity = USB HID keyboard usage (`KeyId`), platform neutral (the Mac maps its key codes to the same ids); Windows maps set-1 scan code + E0/E1 through a fixed table (numpad 0 = 0x52 is `0x62`, Insert = E0 0x52 is `0x49`; Pause = E1 1D 45 is `0x48`); display names from a fixed table matching the mockup | Virtual-key codes (numpad keys change VK with Num Lock); `GetKeyNameTextW` (localized, inconsistent names) |
| 10 | The PTT path never touches C#: `cc-keys` → `HotkeyEngine` → `DeskController` → `ConnectClient::input`; the target is resolved at press from `ConnectClient::current_panel()` and the same target is released | A C# key handler (GC pause or a busy UI dispatcher delays key up) |
| 11 | App: WinUI 3 on **.NET 10 (LTS)**, Windows App SDK pinned exactly to the line CVP main uses at execution (today `Microsoft.WindowsAppSDK.WinUI 2.3.6` / `Runtime 2.4.0`), **unpackaged and self-contained**, x64, CsWin32 for Win32 calls | .NET 9 (CVP's; out of support since November 2026); framework-dependent (runtime installers, admin rights, version skew with CVP's runtime) |
| 12 | Panel, Talk light and pop-ups: borderless `OverlappedPresenter` (`SetBorderAndTitleBar(false, false)`), drag region through `InputNonClientPointerSource`, `WS_EX_TOOLWINDOW` and **`WS_EX_NOACTIVATE`: clicking a key never takes focus from CVP**; `IsAlwaysOnTop` = Keep on top (pop-ups always on top); snap to work-area edges within 12 px on move; size and place remembered per monitor layout. If Task 6's spike shows WinUI pointer input failing under `WS_EX_NOACTIVATE`, hand the foreground back to the previously active window on pointer release, and record it | A standard title bar; activating on click (steals CVP's keyboard focus mid-show) |
| 13 | Tray icon: own `Shell_NotifyIconW` on a hidden message window (CsWin32); the menu is a borderless WinUI window at the cursor (the approved header), closed on deactivation | H.NotifyIcon.WinUI (extra dependency, its menu is its own window anyway); `TrackPopupMenu` (cannot draw the approved header and badge) |
| 14 | Theme tokens computed in Rust from the same OKLCH values as `styles.css` (parity test parses the CSS); channel colours from the show colour's hue at the theme's L and C (as `Theme.swift`) | Hand-copied hex in XAML (drifts) |
| 15 | **Sign-in = system browser + loopback redirect (RFC 8252 7.3).** Worker: `/auth/signin?app=1&app_challenge&app_state&app_port=<1024-65535>`; the callback 303s to `http://127.0.0.1:<port>/app/signed-in?code&state`; the app listens with a `TcpListener` on `127.0.0.1:0` for one request, checks `state`, answers `303 Location: https://connect.corevideo.io/app/signed-in`, then redeems with its PKCE verifier at `POST /api/app/token` (unchanged). Manage is unchanged | Custom URI scheme (any app can register it); WebView2 sign-in (Google refuses embedded sign-in); device code (extra typing) |
| 16 | Secrets (app session, guest rejoins, OBS password): DPAPI `CurrentUser` with fixed entropy in `%LOCALAPPDATA%\CoreVideo\Connect\secrets.dat` (CVP precedent); settings JSON beside it | Credential Manager (visible and editable in Control Panel; enterprise persistence roams); plaintext |
| 17 | Tally bridge clients in Rust (`connect-desk::tally`), one blocking reader thread per socket, liveness from protocol polls: **ATEM** UDP 9910 (session handshake, ACK of every reliable packet, `InPr` names, `TlSr` tally by source; 5 s without a packet = No signal and reconnect), **vMix** TCP 8099 (`SUBSCRIBE TALLY`, `XML` for titles, `TALLY` poll every 2 s, 6 s without a `TALLY OK` line = No signal), **OBS** obs-websocket v5 on 4455 (Hello / Identify with the v5 auth string, scenes as inputs, program and studio-mode preview events, `GetVersion` every 2 s). **The owner has OBS only (2027-01-01):** ATEM and vMix are verified against recorded-protocol fixtures and in-test simulators; owner acceptance is with OBS | C# clients (the Mac would redo them) |
| 18 | **Bridge to the show (owner rules 2027-01-01):** client messages `TallyBridge { program, preview, known }` (PINs; sent on change and every 1 s while on) and `TallyBridgeStop` on the member's own control WebSocket, accepted only from a session whose member is a `controller`. Several bridging sessions per show; each **owns** the PINs in its `known` (first claim wins while that bridge is live); PINs another bridge owns are refused back with `ServerMsg::TallyBridgeRefused { pins }`. A bridge report is stale 3 s after its last message and ends when its session leaves. Per PIN the node takes CVP's state while the CVP source is live and knows the PIN, else the owning bridge's, else today's rule. Roster entries carry `tally_pin` for the setup picker. Nothing is published to tally.corevideo.io. Additive, no `PROTOCOL_VERSION` bump: the client sends only when its own member is a controller and the node's `Welcome` lists the `tally_bridge` capability, which an old node never does | A bump to v3 (the node refuses every v2 iPhone build until updated); a Worker endpoint the bridge posts to (the node already holds a live, authenticated socket per member); publishing to the tally service (owner: Connect only) |
| 19 | **Feed publishing (owner 2027-01-01):** the desktop core offers the second, `sendonly` feed m-line as the web does (the iPhone keeps one m-line); a `cc-feed-up` thread encodes the feed (mono 64 kbit/s, 10 ms, FEC on, DTX off) only while the node has confirmed the publish (`PanelSnapshot.publishing`); the source is a WASAPI input, a **WASAPI loopback of an output device** (`AUDCLNT_STREAMFLAGS_LOOPBACK`, downmixed to mono), or input channels of the open ASIO driver; no APM on the feed; loopback of Connect's own output device is refused (it would send the intercom mix back into the show); after a reconnect the feed re-publishes, `Busy` retried once after 1 s (web rule); a lost source stops publishing | A feed from a second process or app (two sessions, two seats); processing the feed (echo removal and AGC damage programme audio) |
| 20 | **ASIO (owner 2027-01-01) in Rust beside WASAPI, the same engine interface.** Licence checked 2027-01-01 from the SDK itself (ASIO SDK 2.3.5, `https://download.steinberg.net/sdk_downloads/ASIO-SDK_2.3.5_2026-12-10.zip`, SHA-256 `ef5c3d2d6ce0ee83adfd90dad9fc1c77a7e0e82e46218312ff610919503d8da6`; dual licence since 2.3.4): **proprietary Steinberg ASIO License or GPLv3**. GPLv3 would require the whole desktop app under GPLv3, which this repo's `UNLICENSED` (all rights reserved) product is not: **incompatible**. Route: the proprietary licence, which forbids distributing the SDK in part or whole and requires a copy of the **licence agreement signed by Steinberg before publishing** software that uses it (owner step), no use of Steinberg's name to promote, ASIO logo use per its guidelines. So: the SDK is never in the repo; CI and `build-core.ps1` fetch the pinned zip outside the checkout, verify the SHA-256, and point `CPAL_ASIO_DIR` at it; `asio-sys =0.4.0` (Apache-2.0, bindgen: LLVM / `LIBCLANG_PATH` from the runner's LLVM) under feature `asio`; until the owner records the signed agreement (repository variable `ASIO_AGREEMENT_SIGNED`, a date), CI builds and tests with `asio` but uploads installers built without it. Driver at 48 kHz or refused (`RateRefused`); buffer size from the driver's preferred size; `ASIOGetLatencies` feeds `cc_audio_set_latency`; `bufferSwitchTimeInfo` converts Int16/Int24/Int32/Float32/Float64 LSB to f32 with no allocation; `kAsioResetRequest` and `kAsioBufferSizeChange` release keys and reopen; one ASIO driver per process. If `asio-sys` does not build on the pinned toolchain, bind the SDK's C-compatible `asio.h` with bindgen in `connect-desk`'s own `build.rs` and compile its `host` sources with `cc` (same licence route) | GPLv3 route (incompatible, above); cpal's ASIO host (its stream model hides the buffer-switch timing and latency queries we need); ASIO only in low-latency mode (owner: pro interfaces and Dante Virtual Soundcard use it day to day) |
| 21 | Low-latency mode: WASAPI **exclusive** event-driven at the device minimum period (float32, then 24-in-32, then int16; `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED` retried aligned) + core `set_low_latency(true)` (Opus `RESTRICTED_LOWDELAY`, in-band FEC off, jitter pinned at its floor; also applied on ASIO). Refused → stays shared, state `ExclusiveRefused`. Render alignment to packet arrival is not in this phase | A low-latency shared mode only (misses the 50 ms aim) |
| 22 | Packaging: NSIS per-user installer (CVP's tool), `%LOCALAPPDATA%\Programs\CoreVideo Connect`, no admin, Start menu entry, refuses builds below 19045; CI uploads `CoreVideoConnect-Setup-<id>-UNSIGNED.exe`. **No signing script in this phase** (owner: certificate at release; a script written now would be rewritten for whatever route phase 6 picks) | MSIX (an unsigned MSIX will not install outside developer mode); per-machine install (UAC) |
| 23 | One instance: named mutex `Local\CoreVideoConnect`; a second launch sends "show panel" (and its command line) over `\\.\pipe\CoreVideoConnect-<user SID>` and exits | Two instances (two sessions, two raw-input registrations) |
| 24 | **Latency model** = phase 2 decision 17 on Windows: capture and render times are WASAPI QPC positions (`pu64QPCPosition`, `IAudioClock::GetPosition`; ASIO: QPC at `bufferSwitch` entry) on the core host clock (`connect-rt` gains a QPC base like the Mach one); device-reported latency = `GetStreamLatency` + one period per side (ASIO: `ASIOGetLatencies`); USB hardware latency Windows does not report is named in the proof as outside the model. **Far end on the same PC (owner has no second computer):** `tools/lan-lab/lan-lab.ps1` runs the dev Worker, devnode and `connect-probe` (no device I/O) on the owner's wired PC; the app joins the node through the PC's own LAN address. Valid because the far end adds no device I/O (as phase 2) and the omitted wire hop is a gigabit switch's few microseconds each way; node and probe load is recorded (CPU under 30% or the run is repeated). A cloud run is published beside it as same-region internet, never as the LAN gate | A cloud node as the gate (measures the internet path, spec's 120 ms target); waiting for a second machine |
| 25 | Tests that need devices or input: WASAPI and ASIO device tests only with `CONNECT_WASAPI_TEST=1` / `CONNECT_ASIO_TEST=1` on a Windows dev PC, silence only (runners have no audio endpoints); input injection only with `CONNECT_INPUT_TEST=1`, set only in CI. Everything else runs on the fake backend on all OSes | Virtual audio drivers on the runner (driver installs, flaky); injecting input on the owner's PC (owner rule) |
| 26 | **Out of phase 4:** autostart with Windows, ARM64, opening guest links from the browser (paste only), Stream Deck / Bluetooth buttons (spec non-goal), code signing (phase 6) | — |

## Review Focus

1. **A key up the app never sees.** PTT held when Win+L, a UAC prompt, Ctrl+Alt+Del, sleep or an RDP
   disconnect arrives: the momentary key releases within 50 ms, latches stay, nothing re-keys until
   the next press. Task 4 (`system_events_release_momentary_keep_latches`,
   `watchdog_releases_key_not_held`, `key_up_after_focus_change_is_seen`); owner check in Task 18.
2. **A device disappears while latched** (headset unplugged, default changed, ASIO driver reset, feed
   source gone). Every key releases, the engine reopens, no transmit until the next press; a lost
   feed source stops publishing. Task 2 (`selected_device_removed_releases_keys_and_falls_back`),
   Task 10 (`feed_source_lost_stops_publishing`), Task 16 (`asio_reset_request_releases_keys_and_reopens`).
3. **Connect must not take the show PC's audio, or send the intercom into the show.** No ducking of
   CVP or OBS; no exclusive hold unless chosen; exclusive refused keeps shared; a feed loopback of
   Connect's own output is refused. Task 2 (`category_other_and_ducking_opt_out`), Task 10
   (`loopback_of_own_output_refused`), Task 15 (`exclusive_refused_falls_back_to_shared`).
4. **The panel and pop-ups never take focus** from the app the operator is typing in, and hotkeys
   still reach that app. Task 4 (`injected_f13_reaches_sink_and_passes_through`), Task 6
   (`PanelClickKeepsForeground`), Task 9 (`PopupNeverTakesFocus`).
5. **Monitor unplugged, resolution or DPI changed between shows.** A panel saved on a missing monitor
   reappears fully visible. Task 5 (`restore_offscreen_goes_to_primary_top_right`,
   `layout_key_is_order_independent`).
6. **Switcher unreachable or dropping mid-show, or two bridges claiming one camera.** No signal within
   6 s and reconnect; a stale ON AIR is never shown or sent; the second claimant is refused for that
   PIN. Task 13 (`atem_silence_5s_is_no_signal_and_reconnects`, `vmix_poll_gap_6s_no_signal`), Task 14
   (`bridge_stale_after_3s_falls_back`, `second_bridge_refused_for_owned_pin`).

---

## File structure

```
crates/connect-rt/src/lib.rs               + Windows QPC host clock, MMCSS guard
crates/connect-core/src/audio/mod.rs       epoch on the OS host clock; FeedPipe
crates/connect-core/src/audio/codec.rs     + FeedEncoder, low-delay UpEncoder
crates/connect-core/src/net/{peer,threads}.rs  + optional feed m-line, cc-feed-up
crates/connect-core/src/client.rs          + current_panel, link_stats, feed_port, set_low_latency, set_bridge_tally
crates/connect-core/src/panel/snapshot.rs  + ifb_duck_db
crates/connect-desk/                       desktop shared core (lib + cdylib connect_desk.dll)
  src/keys/{mod,engine,controller}.rs      KeyId, bindings, HotkeyEngine, DeskController, Hotkeys
  src/panel/{layout,popups,theme}.rs       sizes, key faces, talk light, tray icon, pop-ups, tokens
  src/placement.rs, src/settings.rs        monitor-layout memory, snap; DeskSettings JSON
  src/audio/{mod,fake,echo,feed}.rs        AudioEngine over Backend; fake; EchoProcessor; feed source
  src/tally/{mod,atem,vmix,obs}.rs         TallyBridge and the three protocol clients
  src/win/{wasapi,asio,apm,keys}.rs        cfg(windows)
  tests/{keys,layout,popups,theme,placement,settings,audio_engine,feed,apm,asio,tally,win_wasapi,win_keys}.rs
  tests/fixtures/{atem,vmix}/              recorded protocol exchanges
windows/
  global.json, Directory.Packages.props, ConnectWindows.sln, scripts/{build-core.ps1,package.ps1}
  ConnectWindows/ (App, Windows/{Panel,TalkLight,Join,Setup,Popup,TrayMenu}Window, Views/Setup/*,
    Shell/{TrayIcon,WindowStyles,SingleInstance,Placement}, Services/{SecretStore,LoopbackSignIn,
    NetworkWatch,Settings,ProbeRun}, ViewModels/, Preview/ (DEBUG fixtures), app.manifest)
  ConnectWindows.Tests/ (xUnit), ConnectWindows.UITests/ (FlaUI + Axe.Windows)
  installer/connect.nsi, THIRD_PARTY_NOTICES.md
services/connect/src/web/auth.ts           + app_port loopback (Task 11)
crates/connect-proto, crates/connect-server  + TallyBridge (Task 14)
tools/lan-lab/lan-lab.ps1                  single-PC Windows LAN lab (Task 17)
docs/windows/windows-build-install.md      owner guide; docs/design/desktop-panel.md (+ addendum)
docs/proof/2027-01-windows-latency.md      acceptance numbers
.github/workflows/ci.yml                   `changes` + `windows` output; job `windows app`
```

## Shared interfaces (referenced by tasks)

`connect-desk` UniFFI surface (C# namespace `CoreVideo.Connect.Desk`; `connect-core`'s is
`CoreVideo.Connect.Core`, the phase 2 surface plus the additions named in Tasks 2, 4, 5, 10, 14, 15):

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
// audio (Tasks 2, 10, 16)
#[derive(uniffi::Enum)] pub enum AudioApi { Wasapi, Asio }
#[derive(uniffi::Record)] pub struct AudioDevice { pub id: String, pub name: String, pub api: AudioApi, pub form: DeviceForm, pub bluetooth: bool, pub is_default: bool, pub channels_in: u32, pub channels_out: u32 }
#[derive(uniffi::Enum)] pub enum DeviceForm { Headset, Headphones, Speakers, Microphone, LineLevel, Digital, Other }
#[derive(uniffi::Record)] pub struct AudioConfig { pub api: AudioApi, pub input: Option<String>, pub output: Option<String>, // None = Default (WASAPI)
    pub input_channel: u32, pub output_channels: [u32; 2], // ASIO only (0-based)
    pub exclusive: bool, pub echo_removal: bool }
#[derive(uniffi::Enum)] pub enum FeedSource { Input { id: String }, Loopback { output_id: String }, AsioChannels { left: u32, right: Option<u32> } }
#[derive(uniffi::Enum)] pub enum EngineState { Stopped, Running { api: AudioApi, period_us: u32, exclusive: bool }, InputLost, OutputLost, FeedLost, ExclusiveRefused, RateRefused, Failed { code: i32 } }
#[derive(uniffi::Object)] pub struct AudioEngine; // new(client, listener: Arc<dyn AudioListener>); inputs(); outputs(); start(AudioConfig); stop();
  // start_feed(FeedSource) -> Result<(), FeedError { OwnOutput, Unavailable }>; stop_feed(); input_level_dbfs() -> f32; feed_level_dbfs() -> f32
#[uniffi::export(with_foreign)] pub trait AudioListener: Send + Sync { fn on_engine(&self, s: EngineState); fn on_devices_changed(&self); }
// panel rules (Task 5)
#[derive(uniffi::Enum)] pub enum PanelSize { Grid3x4, Column2x6, Row6x2, TalkLight }
#[derive(uniffi::Enum)] pub enum KeyLine { Talk { latched: bool }, Talker { name: String }, Level { percent: u8 }, Off }
#[derive(uniffi::Record)] pub struct KeyFace { pub n: u32, pub channel: u16, pub name: String, pub color: u32, pub cap: Option<String>, pub line: KeyLine, pub signal: bool, pub talk_allowed: bool }
#[derive(uniffi::Enum)] pub enum TalkLight { OnAir { channel: Option<String> }, Talking { channel: String, who: String }, Idle { show: String } }
#[derive(uniffi::Enum)] pub enum TrayIcon { Connected, Talking { color: u32 }, OnAir, Offline }
#[derive(uniffi::Enum)] pub enum Popup { IncomingCall { call: u32, from: String }, CallSignal { channel: u16, from: String }, IfbInEar { from: String, duck_db: f32 }, MicOff { by: String } }
// tally (Tasks 13, 14)
#[derive(uniffi::Enum)] pub enum BridgeKind { Atem, Vmix, Obs }
#[derive(uniffi::Record)] pub struct BridgeInput { pub id: u32, pub name: String, pub program: bool, pub preview: bool }
#[derive(uniffi::Enum)] pub enum BridgeState { Off, Connecting, Connected { device: String, inputs: Vec<BridgeInput> }, NoSignal, AuthFailed }
#[derive(uniffi::Record)] pub struct TallyReport { pub program: Vec<u32>, pub preview: Vec<u32>, pub known: Vec<u32> } // PINs
```

---

### Task 1: connect-desk, the C# binding, the app skeleton and the `windows app` job

**Files:**
- Create: `crates/connect-desk/{Cargo.toml,uniffi.toml,src/lib.rs}`, `windows/{global.json,Directory.Packages.props,ConnectWindows.sln,.gitignore}`, `windows/scripts/build-core.ps1`, `windows/ConnectWindows/{ConnectWindows.csproj,App.xaml,App.xaml.cs,app.manifest}`, `windows/ConnectWindows.Tests/{ConnectWindows.Tests.csproj,BindingTests.cs}`
- Modify: `Cargo.toml` (member; `windows` crate exact in workspace deps), `.github/workflows/ci.yml`, `CLAUDE.md` (Layout; Build and test; CI), `README.md`

**Interfaces:**
- Consumes: phase 2 UniFFI surface (`ConnectClient`, `ClientListener`, `redeem_app_code`, `fetch_me`), `examples/core-testnode`.
- Produces: `windows/build/connect_desk.dll` + `windows/build/generated/{connect_core,connect_desk}.cs` from `build-core.ps1 [-Release] [-Features apm,asio]` (`cargo build -p connect-desk --target x86_64-pc-windows-msvc`, then the pinned `uniffi-bindgen-cs --library`, namespaces from `uniffi.toml`); `Desk::new(client: Arc<ConnectClient>) -> Arc<Desk>` with `client_state() -> ClientState` (an object and an enum crossing crates); `connect_desk::version() -> String`. `ConnectWindows.csproj`: `net10.0-windows10.0.19041.0`, `UseWinUI`, `WindowsPackageType=None`, `SelfContained=true`, `WindowsAppSDKSelfContained=true`, `RuntimeIdentifier=win-x64`, `AllowUnsafeBlocks`.

- [ ] **Step 1: Pin the generator** (decision 1); record the pin and its source in the PR and in `build-core.ps1`.
- [ ] **Step 2: Write the failing tests** (`BindingTests.cs`, xUnit, x64):
  - `JoinsTestNodeAndPressesKey`: start `core-testnode.exe`, read its `{"origin","code"}` line; `new ConnectClient(origin, listener)`, `JoinGuest(code, "win", null)` → `Live` within 10 s, 2 strips; `Input(Press{1})` → strip 1 momentary; `Leave()` → `Stopped(Left)`.
  - `ListenerCallsAreOffRealtimeThreads`: no callback runs on a `cc-*` real-time thread.
  - `AsyncAccountCallMapsErrors`: `FetchMeAsync("http://127.0.0.1:1", "x")` throws `AccountException.Network`.
  - `DeskCrossesCrates`: `new Desk(client).ClientState()` is `Stopped` before a join.
- [ ] **Step 3: Run** `pwsh windows/scripts/build-core.ps1; cargo build -p connect-core --example core-testnode; dotnet test windows/ConnectWindows.Tests -p:Platform=x64` — FAIL.
- [ ] **Step 4: Implement.** **If the generator fails on `ClientListener`, the async functions or the cross-crate types, stop**, record it, amend decision 1 to the fallback (hand C ABI `cd_*` over the subset the app calls, P/Invoke in `Native.cs`) and bring it to the owner.
- [ ] **Step 5: CI.** `changes` gains output `windows=true` for `windows/`, `crates/(connect-desk|connect-core|connect-rt|connect-proto|chirp)/`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `ci.yml`. New job `windows app` (windows-latest, `needs: changes`, skipped when `windows=false`, **not** required): toolchain 1.100.1, `actions/setup-dotnet` (SHA-pinned) from `windows/global.json`, the generator from the pin (cached), `build-core.ps1`, `cargo build -p connect-core --example core-testnode`, `dotnet build -c Release -p:Platform=x64`, `dotnet test`. Run — PASS; `iPhone app compiles` still PASS.
- [ ] **Step 6: Commit** `feat(windows): connect-desk, C# bindings, app skeleton, windows app job`.

### Task 2: WASAPI engine

**Files:**
- Create: `crates/connect-desk/src/audio/{mod.rs,fake.rs}`, `src/win/wasapi.rs`, `tests/{audio_engine.rs,win_wasapi.rs}`
- Modify: `crates/connect-rt/src/lib.rs`, `crates/connect-core/src/audio/mod.rs` (epoch), `crates/connect-core/src/client.rs` (`link_stats`), `CLAUDE.md`

**Interfaces:**
- Consumes: `ConnectClient::audio_port()` (`raw()` = `*mut CcAudio`, alive as long as the `Arc<AudioPort>`), `cc_audio_*`, `route_changed`, `set_sidetone_db`.
- Produces: `AudioEngine` with the WASAPI backend (Shared interfaces; `AudioApi::Asio` answers `Failed` until Task 16). `connect_rt::os_host_ns() -> Option<u64>` (Mach on Apple, QPC in ns on Windows, `None` elsewhere; `mach_host_ns` stays as an alias) and `connect_rt::mmcss_pro_audio() -> Option<MmcssGuard>` (reverts on drop). `ConnectClient::link_stats() -> LinkStats { rtt_ms: Option<f64>, path: Option<MediaPath>, network: NetworkKind }` (UniFFI record; `NodeClock` min-RTT). Crate-private `trait Backend { fn open_input(..) -> Result<Box<dyn Stream>>; fn open_output(..); fn open_loopback(..); fn devices(..) }`.
- Values: decision 3; one silent period pre-rolled on render start; `cc_audio_set_latency(input_ns = stream latency + period, output_ns = stream latency + period, io_buffer_ns = period)` after every open; route per decision 6; `set_sidetone_db(None)` at start unless the settings turn it on.

- [ ] **Step 1: Write the failing tests.** `tests/audio_engine.rs` (fake backend, all OSes; a live `ConnectClient` on the in-process node as `client_e2e.rs`):
  - `engine_feeds_capture_and_pulls_render`: 480-frame periods for 5 s → uplink frames continuous (sample-counter source), every render event served, 0 underruns after warm-up.
  - `odd_periods_441_and_1056`.
  - `latency_reported_to_core`: period 10 ms, stream latency 3 ms → `DeviceLatency { input_ns: 13_000_000, output_ns: 13_000_000, io_buffer_ns: 10_000_000 }`.
  - `route_follows_output`: Headset, Headphones, Speakers, LineLevel, Digital → `Headset`; `bluetooth: true` → `Bluetooth`; `Speaker` never.
  - `sidetone_off_by_default`: no capture energy in the render output with default settings on a Headset route; on at −12 dB → present.
  - `selected_device_removed_releases_keys_and_falls_back`: latch channel 1, remove the chosen input → `InputLost`, outbound `Unlatch`, `tx == false`, `Running` on the default, no transmit until the next press.
  - `default_change_followed_only_when_default_selected`.
  - `restart_keeps_audio_port`.
  `tests/win_wasapi.rs` (`CONNECT_WASAPI_TEST=1`, silence only): `opens_default_shared_48k_float`, `category_other_and_ducking_opt_out`, `threads_join_mmcss_pro_audio`, `qpc_positions_map_to_host_ns` (first capture `host_ns` within 50 ms of now), `reader_waits_infinite_with_stop_event` (stop returns within 100 ms).
- [ ] **Step 2: Run** `cargo test -p connect-desk --test audio_engine` — FAIL.
- [ ] **Step 3: Implement** `connect-rt`, the epoch change (Apple behaviour unchanged; the required iPhone job must stay green), the engine and the WASAPI backend; `IMMNotificationClient` callbacks only post to the engine's control thread.
- [ ] **Step 4: Run** `cargo test -p connect-desk && cargo test -p connect-core && cargo clippy --workspace --all-targets -- -D warnings` — PASS; on a Windows dev PC the `win_wasapi` tests — PASS (output in the PR).
- [ ] **Step 5: Commit** `feat(desk): WASAPI engine, QPC host clock, MMCSS`.

### Task 3: Echo removal (WebRTC APM on MSVC)

**Files:**
- Create: `crates/connect-desk/src/audio/echo.rs`, `src/win/apm.rs`, `tests/apm.rs`
- Modify: `crates/connect-desk/Cargo.toml` (feature `apm`; `[target.'cfg(windows)'.dependencies] webrtc-audio-processing = { git = "https://github.com/iamfatness/webrtc-audio-processing", rev = "79d84c8028de1143a8b2e30506e0b6875bf2a8a9", features = ["bundled"], optional = true }`), `src/win/wasapi.rs`, `build-core.ps1` (app builds enable `apm`), `ci.yml` (`windows app`: `pip install meson==<exact> ninja==<exact>`, `cargo test -p connect-desk --features apm --test apm`), `CLAUDE.md`

**Interfaces:**
- Produces: crate-private `EchoProcessor` (`NoEcho` when `apm` is off or `echo_removal == false`): `analyze_render(&mut self, lr: &[f32; 960])`, `process_capture(&mut self, mono: &mut [f32; 480])`, `set_delay_ms(&mut self, ms: u32)` (input + output reported latency), `set_enabled(&mut self, on: bool)`. Render frames reach the capture side through an `rtrb` ring of 200 ms; an empty ring feeds silence (counted).

- [ ] **Step 0:** fork `5060-Solutions/webrtc-audio-processing` with its submodule into `iamfatness` at the pinned commit (owner if the agent lacks org rights; otherwise pin the PR head directly and record the risk).
- [ ] **Step 1: Write the failing tests** (`#[cfg(all(windows, feature = "apm"))]`): `erle_at_least_20_db_after_2_s` (far end = chirp probe + pink noise at −20 dBFS; mic = far end delayed 40 ms × 0.5 plus −60 dBFS noise; ERLE over 2-10 s ≥ 20 dB); `double_talk_keeps_near_end` (≥ 90% of near-end bursts detected after processing); `disabled_is_bit_exact`; `ten_ms_frames_only` (p99 process time printed, ≤ 2 ms in release). In `audio_engine.rs` (fake): `echo_off_uses_no_echo`, `render_reference_reaches_capture_side`.
- [ ] **Step 2: Run** on windows — FAIL.
- [ ] **Step 3: Implement** (decision 7). **Build failure on windows-latest or ERLE < 20 dB: stop (decision 7's stop rule).**
- [ ] **Step 4: Run** — PASS in `windows app`; ERLE and p99 in the PR.
- [ ] **Step 5: Commit** `feat(desk): WebRTC APM echo removal on Windows`.

### Task 4: Global push-to-talk (hotkey model, controller, Raw Input)

**Files:**
- Create: `crates/connect-desk/src/keys/{mod.rs,engine.rs,controller.rs}`, `src/win/keys.rs`, `tests/{keys.rs,win_keys.rs}`
- Modify: `crates/connect-core/src/client.rs` (`current_panel`), `ci.yml` (`windows app`: `CONNECT_INPUT_TEST=1 cargo test -p connect-desk --test win_keys`), `CLAUDE.md`

**Interfaces:**
- Consumes: `PanelInput` (`Press/Release`, `IfbPress/IfbRelease`, `CallAnswer`, `CallPress/CallRelease`, `ReplyPress/ReplyRelease`, `AllPress/AllRelease`, `ReleaseMomentary`, `ReleaseAll`), `StripSnapshot.strip/talk_allowed`, `PanelSnapshot.{ifbs, calls, ringing_from}`.
- Produces: keys types and `Hotkeys` (Shared interfaces); `ConnectClient::current_panel(&self) -> Option<PanelSnapshot>` (exported). Crate-private: `HotkeyEngine::on_key(&mut self, key: KeyId, down: bool) -> Vec<DeskEvent>`, `on_system(&mut self, e: SystemEvent) -> Vec<DeskEvent>`, `enum SystemEvent { Locked, DesktopSwitched, Suspended, SessionDisconnected, KeyNotHeld(KeyId) }`, `enum DeskEvent { Down(DeskAction), Up(DeskAction), ReleaseMomentary, ShowPanel, Recorded(KeyId, Mods) }`; `DeskController::apply(&mut self, e: DeskEvent, panel: Option<&PanelSnapshot>) -> Vec<PanelInput>` (pure; remembers each held action's resolved target); `win_scan_to_hid(scan: u16, e0: bool, e1: bool) -> Option<KeyId>`.
- Resolution: `Strip{n}` → the strip with `strip == n` if `talk_allowed`, else nothing; `Ifb` → the first IFB key in show order; `CallTalk` → `CallAnswer` when ringing, else `CallPress/Release` on the active call, else nothing; `AllOff` → `ReleaseAll`; `ShowPanel` → listener only. Autorepeat downs are dropped. A binding with no modifiers matches whatever modifiers are held; a chord needs exactly its modifiers; releasing a modifier never releases a held key.

- [ ] **Step 1: Write the failing tests.** `tests/keys.rs` (all OSes): `defaults_match_design` (strips 1-12 = HID 0x68-0x73, CallTalk 0x62, Ifb 0x59, Reply 0x63, AllTalk 0x57, AllOff 0x48, ShowPanel 0x06 + Ctrl+Shift; names "F13", "Num 0", "Num 1", "Num .", "Num +", "Pause", "Ctrl+Shift+C"); `win_scan_table_matches_hid` (F13-F23 scan 0x64-0x6E → 0x68-0x72, F24 0x76 → 0x73; 0x52 → 0x62, E0 0x52 → 0x49; 0x53 → 0x63; 0x4E → 0x57; 0x4F → 0x59; E1 1D 45 → 0x48; 0x2E → 0x06); `hold_then_release_is_press_release`; `autorepeat_down_is_ignored`; `release_targets_channel_resolved_at_press`; `listen_only_strip_key_does_nothing`; `ifb_tap_never_latches` (through `connect_core::panel::reduce`); `call_talk_answers_ringing_then_talks`; `all_off_releases_everything`; `show_panel_fires_listener_not_client`; `chord_requires_exact_mods`; `unmodified_binding_ignores_held_shift`; `duplicate_binding_refused`; `system_events_release_momentary_keep_latches` (F13 held, F14 latched; each `SystemEvent` except `KeyNotHeld` → `ReleaseMomentary`; a later F13 up emits nothing; F14 stays latched); `watchdog_releases_key_not_held`; `record_returns_next_key_and_does_not_fire`.
  `tests/win_keys.rs` (`CONNECT_INPUT_TEST=1`, CI only, a test-owned foreground window): `raw_input_registered_on_hidden_window` (`GetRegisteredRawInputDevices`: usage 1/6, `RIDEV_INPUTSINK`, our window); `injected_f13_reaches_sink_and_passes_through` (`SendInput` F13 by scan code → engine `Down/Up` **and** the foreground window got `WM_KEYDOWN`/`WM_KEYUP` `VK_F13`); `key_up_after_focus_change_is_seen`; `lock_message_releases` (`WM_WTSSESSION_CHANGE(WTS_SESSION_LOCK)` posted while F13 is held → `ReleaseMomentary`); `watchdog_polls_only_while_held`.
- [ ] **Step 2: Run** `cargo test -p connect-desk --test keys` — FAIL.
- [ ] **Step 3: Implement** (decision 8); inputs go to `ConnectClient::input` on `cc-keys` (not a real-time thread; it only forwards).
- [ ] **Step 4: Run** all tests and `windows app` — PASS.
- [ ] **Step 5: Commit** `feat(desk): global push-to-talk by raw input, pass-through, guaranteed release`.

### Task 5: Desktop panel rules, theme, placement and settings (shared with the Mac)

**Files:**
- Create: `crates/connect-desk/src/panel/{mod.rs,layout.rs,popups.rs,theme.rs}`, `src/{placement.rs,settings.rs}`, `tests/{layout,popups,theme,placement,settings}.rs`
- Modify: `crates/connect-core/src/panel/snapshot.rs` (`ifb_duck_db: f32` on `PanelSnapshot`, from the show view), the Apple `PreviewClient` fixtures that build `PanelSnapshot` (required iPhone job), `CLAUDE.md`

**Interfaces:**
- Produces: `PanelSize`, `KeyLine`, `KeyFace`, `TalkLight`, `TrayIcon`, `Popup` (Shared interfaces) and: `grid_dims(size) -> GridDims { cols: u8, rows: u8 }` (3 × 4, 2 × 6, 6 × 2; TalkLight 0 × 0); `key_faces(p: &PanelSnapshot, bindings: &[Binding], dark: bool) -> Vec<KeyFace>` (show order; line priority Talk > Talker > Level (listening) > Off; `cap` = the strip's hotkey name); `level_percent(db: f64) -> u8` = round((clamp(db, −60, 6) + 60) / 66 × 100) (as `Theme.swift`); `talk_light(p) -> TalkLight` (the Sizes artboard's three states); `tray_icon(p: Option<&PanelSnapshot>, s: &ClientState) -> TrayIcon` (not `Live` → Offline; tally Program → OnAir; tx → Talking in the first talking channel's colour; else Connected); `popups(prev: Option<&PanelSnapshot>, next: &PanelSnapshot) -> PopupDiff { show: Vec<Popup>, hide: Vec<PopupKind> }` (IncomingCall while `ringing_from`; CallSignal while a strip's `signal_flashing`; IfbInEar while `ifb_to_me` is non-empty with `ifb_duck_db`; MicOff while `killed_by`); `theme(dark: bool) -> Vec<Token { name: String, argb: u32 }>`, `channel_color(hex: String, dark: bool) -> u32`; `Monitor { id: String, work: Rect, dpi: u32, primary: bool }`, `Rect { x, y, w, h: i32 }`, `layout_key(m: Vec<Monitor>) -> String`, `snap(r: Rect, m: Vec<Monitor>, threshold_px: i32) -> Rect` (12 px), `restore(saved: Option<Rect>, size: Rect, m: Vec<Monitor>) -> Rect` (under 50% visible → primary work area top-right, 16 px margin); `DeskSettings` (schema `v: 1`: bindings, api, input, output, ASIO channels, ear, **sidetone_db = None (off)**, echo_removal = true, exclusive = false, feed source = None, size = Grid3x4, keep_on_top = true, dark = true, placements `{layout_key: {size: Rect}}`, bridges `[{kind, address, pins: {input id: PIN}}]`), `load_settings(path: String) -> DeskSettings` (missing → defaults; unreadable → defaults and the file renamed `.bad`), `save_settings(path: String, s: DeskSettings) -> Result<(), SettingsError>` (temp file + rename).

- [ ] **Step 1: Write the failing tests:** `grid_dims_match_design`; `key_faces_follow_show_order_with_caps`; `key_line_priority`; `level_percent_matches_apple` (−60 → 0, 6 → 100, −12 → 73); `talk_light_three_states`; `tray_icon_priority`; `popups_show_and_hide`; `theme_matches_styles_css` (parses `web/src/ui/styles.css` light and dark, every token within 1/255 per channel); `channel_color_keeps_hue`; `layout_key_is_order_independent`; `snap_to_edges_within_12px`; `restore_offscreen_goes_to_primary_top_right`; `settings_defaults_match_design` (sidetone off, echo on, exclusive off, 3 × 4, keep on top, dark); `settings_round_trip`; `corrupt_settings_fall_back_and_keep_bad_file`; `save_is_atomic`.
- [ ] **Step 2: Run** `cargo test -p connect-desk` — FAIL.
- [ ] **Step 3: Implement.** Pure functions; no Windows code.
- [ ] **Step 4: Run** `cargo test --workspace`, the required iPhone job and `windows app` — PASS.
- [ ] **Step 5: Commit** `feat(desk): panel rules, theme tokens, placement and settings`.

### Task 6: Windows app shell: join, floating panel, sizes, tray, hotkeys and audio wired

**Files:**
- Create: `windows/ConnectWindows/Windows/{PanelWindow,TalkLightWindow,JoinWindow,TrayMenuWindow}.xaml(.cs)`, `Shell/{TrayIcon,WindowStyles,SingleInstance,Placement}.cs`, `Services/{Settings,NetworkWatch}.cs`, `ViewModels/{PanelViewModel,JoinViewModel,AppModel}.cs`, `Theme/Tokens.cs`, `Preview/PreviewClient.cs` (`#if DEBUG`; fixtures `panel-busy`, `panel-idle`, `panel-talking`, `panel-tally-program`, `panel-tally-nosignal`, `panel-reconnecting`, `panel-nomic`, `panel-16`), `windows/ConnectWindows.UITests/{ConnectWindows.UITests.csproj,PanelUiTests.cs}`, `windows/ConnectWindows.Tests/{PanelViewModelTests,SettingsTests}.cs`
- Modify: `ci.yml` (`windows app`: UI tests), `CLAUDE.md`, `README.md`

**Interfaces:**
- Consumes: Tasks 1-5.
- Produces: `AppModel` (one `ConnectClient`, `AudioEngine`, `Hotkeys`; listener callbacks hop to the UI `DispatcherQueue`); `NetworkWatch` (`NetworkInformation.NetworkStatusChanged` → `NetworkChanged()`; WLAN → `WiFi`, WWAN → `Cellular`, `IanaInterfaceType == 6` → `Wired`, else `Other` → `SetNetwork`); settings at `%LOCALAPPDATA%\CoreVideo\Connect\settings.json`.
- Behaviour: no show → Join window (guest link + name + JOIN). Joined → panel at its saved place or `restore`'s default. Title bar: show name, ON AIR / PREVIEW badge, link ms, pin (Keep on top), Setup (Task 9), hide. Mic row (meter at 30 Hz, member name · role). Keys from `key_faces`; pointer press/release → `Press/Release` (the core's tap rule); more than 12 keys scroll inside the grid. IFB and Call keys row. 3 px tally edge (dashed ink on No signal). One status line at most. Close / hide → panel hidden, session untouched. Tray: icon from `tray_icon`, left click toggles the panel, right click opens the menu (show name, ON AIR, link; Show panel, Size ›, Keep on top; Reply, All off, Mic off; Setup…, Leave show, Quit Connect). Mic off = `set_mic(false)` toggle. Quit = `leave()` then exit.

- [ ] **Step 1: Spike `WS_EX_NOACTIVATE`** (decision 12): a FlaUI click on a button in such a WinUI window raises `Click` and leaves `GetForegroundWindow()` unchanged. Record; take the fallback if it fails.
- [ ] **Step 2: Write the failing tests.** `PanelViewModelTests` (12 keys with caps, lines, colours; `panel-16` scrolls at key size; status priority); `SettingsTests` (missing file → design defaults); `PanelUiTests` (FlaUI, `--fixture`): `PanelShowsTwelveKeysWithCaps`, `PanelClickKeepsForeground`, `SizesSwitchFromTrayMenu` (each size keeps its own place), `CloseHidesAndStaysConnected`, `KeepOnTopToggles` (`WS_EX_TOPMOST` follows pin and tray item), `PanelIsToolWindow`, `TallyEdgeProgramPreviewNoSignal`, `StatusReconnecting`, `SecondInstanceShowsPanel`, `TalkLightShowsOnAir`, `AxeScanPanel` (no errors, dark and light, every size). Every key's UIA name reads "<channel>, <state>, <hotkey>".
- [ ] **Step 3: Run** `dotnet test windows/ConnectWindows.Tests windows/ConnectWindows.UITests -p:Platform=x64` — FAIL.
- [ ] **Step 4: Implement** per the approved artboards (Main, Sizes, Scene, Tray, Join); load `impeccable`; comms-domain check in the PR.
- [ ] **Step 5: Owner check** (CI portable build, unsigned): join a cloud show by guest link through the audio interface; F13 talks while CVP has focus and CVP still receives F13; close the panel and keep hearing; move the panel to a second monitor, restart, it comes back there.
- [ ] **Step 6: Commit** `feat(windows): app shell, floating panel, sizes, tray, hotkeys and audio`.

### Task 7: Installer, unsigned CI artifact and owner install guide

**Files:**
- Create: `windows/installer/connect.nsi`, `windows/scripts/package.ps1`, `windows/scripts/tests/package.Tests.ps1`, `windows/THIRD_PARTY_NOTICES.md`, `docs/windows/windows-build-install.md`
- Modify: `ci.yml` (`windows app`: `package.ps1`, upload `CoreVideoConnect-Setup-<id>-UNSIGNED.exe` and the portable zip), `CLAUDE.md`, `README.md`

**Interfaces:**
- Produces: `package.ps1 -ReleaseId <beta-YYYY-MM-DD-sha7|vX.Y.Z> [-Asio]` (publish self-contained Release, stage, `makensis`; refuses an existing output; `-Asio` refused unless `ASIO_AGREEMENT_SIGNED` is set, decision 20); the installer per decision 22, closes a running instance through the single-instance pipe before replacing files, never runs elevated; third-party notices (Opus, WebRTC APM, Windows App SDK, and the ASIO trademark line when built with ASIO).

- [ ] **Step 1: Write the failing checks** (Pester): `package_refuses_existing_output`, `installer_has_min_build_19045`, `installer_is_per_user` (no `RequestExecutionLevel admin`), `asio_package_refused_without_agreement`, `artifact_name_says_unsigned`.
- [ ] **Step 2: Run** `Invoke-Pester windows/scripts/tests` — FAIL.
- [ ] **Step 3: Implement**; NSIS from the runner image (pinned through Chocolatey if absent; the step logs which).
- [ ] **Step 4: Owner guide**, numbered, one action per step: download the CI artifact; SmartScreen "More info → Run anyway" (unsigned test builds); first launch (microphone access for desktop apps in Windows privacy settings); where settings and secrets live; uninstall.
- [ ] **Step 5: Run** the job — PASS; install, launch and uninstall on the owner's PC.
- [ ] **Step 6: Commit** `feat(windows): per-user installer and unsigned CI artifact`.

### Task 8: Desktop mockup addendum (owner gate, doc only; in parallel with Tasks 6-7)

The approved artboards do not draw: listen on/off and level on a key; starting a private call from
the Call key ("CALL · Crew"); a controller's mic kill; feeds listen and level; **feed publishing**
(source: an input, an output loopback or ASIO channels; Publish; Sending / No audio / Busy); more than
one IFB; the audio API choice (WASAPI / ASIO) with ASIO channel pickers; the Setup **Show** and
**Account** pages; Reply and All talk on the panel; a bridge row refused because another bridge owns
the PIN.

**Files:** Modify `docs/design/desktop-panel.md`; create `docs/design/mockups/desktop/Addendum.dc.html`.

- [ ] **Step 1:** Load `impeccable`; draw in the approved language. Proposal: right-click on a key opens a flyout with Listen, level and Call signal; the mouse wheel over a key steps the level 3 dB; the Call key with no call opens a crew flyout (Call; Mic off for controllers); a second IFB is a second key in the IFB and Call row; Setup › Show lists feeds (listen, level) and, for a feed this member may publish, source picker, level meter and Publish; Setup › Audio gains "Audio system: Windows / ASIO" and, on ASIO, the driver with input and output channel pickers; Setup › Account shows the person and Sign out; a refused bridge row reads "Another bridge".
- [ ] **Step 2:** Comms-domain check; publish as an artifact; record the owner's ruling in `desktop-panel.md`. **Tasks 9, 10 and 16's UI do not start before this is approved.**
- [ ] **Step 3: Commit** `docs(design): desktop panel addendum`.

### Task 9: Pop-ups, pro keys, crew and the Setup window

**Files:**
- Create: `windows/ConnectWindows/Windows/{PopupWindow,SetupWindow}.xaml(.cs)`, `Views/Setup/{ShowPage,AudioPage,HotkeysPage,AccountPage}.xaml(.cs)`, `Views/{KeyFlyout,CrewFlyout}.xaml(.cs)`, `ViewModels/{PopupsViewModel,SetupViewModel}.cs`, `windows/ConnectWindows.UITests/{PopupUiTests,SetupUiTests}.cs`
- Modify: `PanelWindow`, `AppModel`, `CLAUDE.md`

**Interfaces:**
- Consumes: `popups`, `PanelInput` (calls, signal, mic kill, listen, level, feed listen), `AudioEngine.inputs/outputs/start`, `Hotkeys.record/set_bindings`, `set_ear`, `set_sidetone_db`, `link_stats`, Task 8's addendum.
- Produces: pop-up cards (`WS_EX_NOACTIVATE`, topmost) beside the panel on the side with room, or at the primary work area's bottom-right when the panel is hidden: Incoming call (Decline, Answer with the Call talk cap), Call signal (Reply), IFB in your ear ("Program ducked <n> dB"), Mic off · <who>. Setup window (normal window; Show, Audio, Hotkeys, Tally bridge (Task 13), Account (Task 12)). Audio: Microphone, Headphones, Level, Comms ear Both / Left / Right, **Sidetone (off by default)**, Echo removal (on), Exclusive mode (Task 15 wires it; disabled until then), Link "<rtt> ms <network> · <path>". Hotkeys: 12 strip rows + Call talk, IFB, Reply, All talk, All off, Show panel; click → "Press a key" → `record`; a duplicate moves the key (the old row reads "None").

- [ ] **Step 1: Write the failing UI tests:** `IncomingCallPopupAnswersWithCallTalk`; `PopupNeverTakesFocus`; `PopupsGoToCornerWhenPanelHidden`; `CallSignalFlashesKeyAndReplyAnswers`; `IfbInEarShowsDuck`; `MicOffShowsWhoAndClearsOnNextPress`; `KeyFlyoutListenAndLevel`; `CrewFlyoutStartsCallAndControllerMicOff`; `SetupAudioAppliesDevices` (fake engine records `AudioConfig`); `SidetoneOffUntilTurnedOn` (`set_sidetone_db(None)` at start; the control sends the chosen dB); `EarPersistsAndReachesCore`; `SetupHotkeysRecordsAndMoves`; `AxeScanSetupAndPopups`.
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement** per the artboards (Alerts, SetupAudio, SetupHotkeys) and the addendum; views send `PanelInput` only; tones are the core's.
- [ ] **Step 4: Run** — PASS. Owner check: answer a browser producer's call with Num 0 while CVP has focus; IFB ducks the program feed and shows the card; Left ear puts all Connect audio in the left cup.
- [ ] **Step 5: Commit** `feat(windows): pop-ups, pro keys, crew and setup`.

### Task 10: Feed publishing from the desktop

**Files:**
- Modify: `crates/connect-core/src/net/{peer,threads}.rs`, `src/session.rs` (`MediaOptions.feed_uplink`), `src/audio/{mod,codec}.rs`, `src/client.rs`, `crates/connect-core/tests/session_e2e.rs`, `crates/connect-desk/src/audio/{mod,feed}.rs`, `src/win/wasapi.rs`, `tests/{feed,win_wasapi}.rs`, `windows/ConnectWindows/Views/Setup/ShowPage.xaml(.cs)`, `windows/ConnectWindows.UITests/FeedUiTests.cs`, `CLAUDE.md`
- Create: `crates/connect-desk/src/audio/feed.rs`, `tests/feed.rs`

**Interfaces:**
- Consumes: node feed rules (CLAUDE.md `connect-server`: feed m-line by SDP order, `sendonly` answered `recvonly`, `FeedPublish`, `Busy`, 3 s without feed audio stops publishing), `PanelInput::FeedPublish`, `PanelSnapshot.{publishing, feed_busy}`, Task 8's addendum.
- Produces: `ClientOptions.feed_uplink: bool` (desktop true; iPhone default false, SDP unchanged); `FeedEncoder::new()` (mono, 48 kHz, 64 000 bit/s, AUDIO application, in-band FEC 1, DTX 0, 480-sample frames); `FeedPipe::new() -> (FeedPipe, FeedCaptureEnd)` (mono ring 200 ms; `FeedCaptureEnd::push(&mut self, mono: &[f32], first_sample_host_ns: u64)`, wait-free); `ConnectClient::feed_port() -> Arc<FeedPort>` (same life as the client); `cc-feed-up` sends only while `publishing == Some(feed)`. Desk: `FeedSource`, `AudioEngine::start_feed/stop_feed/feed_level_dbfs`, `FeedError`, `EngineState::FeedLost` (Shared interfaces); a lost source sends `FeedPublish { on: false }`; after a reconnect the feed re-publishes, `Busy` retried once after 1 s.

- [ ] **Step 1: Write the failing tests.** Core `session_e2e.rs`: `feed_publish_is_heard_by_feed_listeners` (desktop core publishes a chirp feed; a test client listening to the feed detects ≥ 90%; the publisher's own render carries none of it); `feed_frames_only_while_publishing` (node stats: 0 feed packets before the publish is confirmed and after `FeedPublish { on: false }`); `one_mline_unless_feed_uplink` (iPhone-default SDP has one audio m-line); unit `feed_encoder_settings`. Desk `tests/feed.rs` (fake): `loopback_of_own_output_refused` (`FeedError::OwnOutput`); `stereo_loopback_downmixed_to_mono`; `feed_never_processed_by_apm`; `feed_source_lost_stops_publishing`; `feed_republishes_after_reconnect_and_retries_busy_once`. `win_wasapi.rs`: `loopback_capture_opens_on_render_endpoint`. `FeedUiTests`: pick a source, Publish → "Sending"; another publisher → "Busy"; silent source → "No audio".
- [ ] **Step 2: Run** `cargo test -p connect-core --test session_e2e && cargo test -p connect-desk --test feed` — FAIL.
- [ ] **Step 3: Implement** (decision 19); Setup › Show per the addendum.
- [ ] **Step 4: Run** all gating jobs, the required iPhone job and `windows app` — PASS. Owner check: publish a loopback of CVP's program output as the show's Program feed; a browser panel hears it; the feed stops cleanly when its device is unplugged.
- [ ] **Step 5: Commit** `feat(desk): program feed publishing from an input or an output loopback`.

### Task 11: Worker loopback redirect for desktop sign-in (deploy needs the owner's yes)

**Files:**
- Modify: `services/connect/src/web/auth.ts` (`appParams` accepts `app_port`; `web_logins.app` JSON gains `port`), `services/connect/test/appAuth.test.ts`, `CLAUDE.md`

**Interfaces:**
- Produces: `GET /auth/signin?app=1&app_challenge=C&app_state=S&app_port=P` (P decimal 1024-65535, no sign, no leading zero, once); the app login's callback redirects to `http://127.0.0.1:P/app/signed-in?code=<code>&state=S` (failure `?error=failed&state=S`); without `app_port`, the https `/app/signed-in` as today. No migration.

- [ ] **Step 1: Write the failing tests:** `app signin with app_port stores the port`; `app_port out of range, repeated, signed or with leading zeros is 400`; `app_port without app=1 is 400`; `loopback app callback redirects to 127.0.0.1 with code and state`; `loopback failure redirects with error and state`; `no app_port keeps the https landing (iPhone unchanged)`; `Location host is always 127.0.0.1`; `no code or port in any log line`.
- [ ] **Step 2: Run** `npm test -w services/connect -- appAuth` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `npm run typecheck -w services/connect && npm test -w services/connect` — PASS.
- [ ] **Step 5: Commit** `feat(worker): loopback redirect for desktop app sign-in`. **Deploy only on the owner's yes** (Task 12's owner check needs it).

### Task 12: Windows sign-in, Your shows, Account

**Files:**
- Create: `windows/ConnectWindows/Services/{LoopbackSignIn,SecretStore}.cs`, `windows/ConnectWindows.Tests/{LoopbackSignInTests,SecretStoreTests}.cs`, `windows/ConnectWindows.UITests/ShowsUiTests.cs`
- Modify: `JoinWindow`, `AccountPage`, `AppModel`, `CLAUDE.md`

**Interfaces:**
- Consumes: Task 11; `redeem_app_code`, `fetch_me`, `sign_out`, `join_signed_in`.
- Produces: `LoopbackSignIn.StartAsync(Provider p, CancellationToken ct) -> Task<AppSession>` (32-byte verifier and state from `RandomNumberGenerator`, `app_challenge = base64url(SHA256(verifier))`, `TcpListener(IPAddress.Loopback, 0)`, system browser via `Launcher.LaunchUriAsync`, one request accepted, state checked before redeem, `303` to `https://connect.corevideo.io/app/signed-in`, listener closed after 5 minutes or on cancel); `SecretStore.Set/Get/Delete(string account)` (DPAPI `CurrentUser`, entropy `"CoreVideoConnect.v1"`; accounts `app-session`, `rejoin:<code hash>`, `obs-password`).

- [ ] **Step 1: Write the failing tests:** `ChallengeIsS256OfVerifier`; `StateMismatchNeverRedeems`; `ErrorCallbackFails`; `ListenerBindsLoopbackOnlyAndAcceptsOneRequest`; `AnswersRedirectToStaticPage`; `ListenerClosesAfterTimeout`; `SecretStoreUsesCurrentUserDpapi`; `ExpiredSessionShowsSignIn`; `SignOutKeepsNothing` (session gone, guest rejoins kept); `ShowsUiTests` (live first with the large Join, scheduled with time, org names only when multi-org, refresh every 10 s while visible).
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement** per the Join artboard and the addendum's Account page.
- [ ] **Step 4: Run** — PASS. Owner check (after Task 11's deploy): sign in with Google and with Microsoft, the live show first, join in one click, sign out of Manage in the browser and stay connected.
- [ ] **Step 5: Commit** `feat(windows): sign-in by loopback, Your shows, account`.

### Task 13: Tally bridge clients and the Tally bridge page (local)

**Files:**
- Create: `crates/connect-desk/src/tally/{mod.rs,atem.rs,vmix.rs,obs.rs}`, `tests/tally.rs`, `tests/fixtures/{atem,vmix}/*` (recorded exchanges: ATEM handshake, `InPr`, `TlSr` and keepalive packets; vMix `SUBSCRIBE TALLY`, `TALLY OK` and `XML` replies; each with its source named in the file), `windows/ConnectWindows/Views/Setup/TallyPage.xaml(.cs)`, `windows/ConnectWindows.UITests/TallyUiTests.cs`
- Modify: `crates/connect-desk/Cargo.toml` (`tungstenite`, `sha2`, `base64`, `quick-xml`, exact), `CLAUDE.md`

**Interfaces:**
- Produces: `TallyBridge::new(listener: Arc<dyn BridgeListener>) -> Arc<TallyBridge>`; `start(kind: BridgeKind, address: String, password: Option<String>)`; `stop()`; `set_pins(pins: HashMap<u32, u32>)` (input id → PIN); `report() -> Option<TallyReport>`; `BridgeListener { fn on_state(&self, s: BridgeState); }` (on change, at most every 100 ms); `report_from(inputs: &[BridgeInput], pins: &HashMap<u32, u32>) -> TallyReport` (unmapped inputs left out; a PIN on several inputs is program if any is, else preview if any is; `known` = every mapped PIN while connected). Default ports 9910 / 8099 / 4455. The app runs one `TallyBridge` per configured bridge.

- [ ] **Step 1: Write the failing tests** (all OSes; simulators on loopback replay the fixtures): `atem_handshake_and_acks`; `atem_tlsr_maps_program_preview`; `atem_inpr_names`; `atem_silence_5s_is_no_signal_and_reconnects`; `vmix_subscribe_and_parse_tally_line` (`TALLY OK 0121` → 1 off, 2 program, 3 preview, 4 program); `vmix_xml_titles`; `vmix_poll_gap_6s_no_signal`; `obs_identify_auth_matches_v5_vector` (the obs-websocket v5 documentation's password, salt and challenge → its auth string); `obs_program_and_preview_scene_events`; `obs_without_studio_mode_has_no_preview`; `obs_bad_password_is_auth_failed`; `report_from_mapping_rules`; `readers_have_no_timeout`.
- [ ] **Step 2: Run** `cargo test -p connect-desk --test tally` — FAIL.
- [ ] **Step 3: Implement** (decision 17); the page per the SetupTally artboard: ATEM / vMix / OBS, Address (OBS password through `SecretStore`), the switcher's name once connected, input rows with a crew picker (PIN · name from the roster once Task 14 lands; a PIN field until then), live ON AIR / PREVIEW per input; shown only to controllers.
- [ ] **Step 4: Run** — PASS. Owner check with OBS: scenes listed, program and studio-mode preview follow within 100 ms, closing OBS shows No signal.
- [ ] **Step 5: Commit** `feat(desk): ATEM, vMix and OBS tally bridge clients`.

### Task 14: Bridge tally into the show (AMI roll needs the owner's yes)

**Files:**
- Modify: `crates/connect-proto/src/msg.rs` (+ `web/src/protocol/` regenerated), `crates/connect-server/src/{control.rs,tally.rs}`, `crates/connect-server/tests/tally.rs`, `crates/connect-core/src/{client.rs,panel/snapshot.rs}`, `crates/connect-desk/src/tally/mod.rs`, `TallyPage` (crew picker, refused rows), `CLAUDE.md`

**Interfaces:**
- Produces (decision 18): `ClientMsg::TallyBridge { program: Vec<u32>, preview: Vec<u32>, known: Vec<u32> }`, `ClientMsg::TallyBridgeStop`, `ServerMsg::TallyBridgeRefused { pins: Vec<u32> }`, `Welcome.caps: Vec<String>` (absent = empty; the node lists `"tally_bridge"`), `RosterEntry.tally_pin: Option<u32>`; node: accepted only from a `controller` member's session (else `Error { NotPermitted }`); per-PIN ownership, first claim wins while the owning bridge is live; stale 3 s after a bridge's last message; ends when its session leaves; per PIN: CVP's state while the CVP source is live and knows the PIN, else the owning bridge's, else today's rule. `ConnectClient::set_bridge_tally(bridge: u32, report: Option<TallyReport>)` (one client may run several local bridges: the core merges them into one `TallyBridge` message, the same ownership rule locally) sends on change and every 1 s while `Some`; `PanelSnapshot.bridge_refused: Vec<u32>`. No Worker change (the controller flag and `tally_pin` are already in the served config).

- [ ] **Step 1: Write the failing tests:** node `tests/tally.rs`: `bridge_tally_reaches_pin_members`; `bridge_refused_without_controller`; `two_bridges_own_their_pins`; `second_bridge_refused_for_owned_pin` (gets `TallyBridgeRefused`, owner unaffected); `cvp_wins_for_a_pin_it_knows`; `bridge_used_when_cvp_not_live_or_unknown_pin`; `bridge_stale_after_3s_falls_back`; `bridge_session_leaving_releases_pins`; `nothing_published_to_tally_service` (the fake tally relay receives no message); `v2_client_without_caps_unaffected`. Core: `bridge_sent_only_with_caps_and_controller`; `set_bridge_tally_resends_every_second_and_stops`; `local_bridges_merge_with_ownership`.
- [ ] **Step 2: Run** `cargo test -p connect-server --test tally && cargo test -p connect-core` — FAIL.
- [ ] **Step 3: Implement**; regenerate ts-rs bindings (`cargo test -p connect-proto --features export-ts`); update the Apple `PreviewClient` if generated records change.
- [ ] **Step 4: Run** all gating jobs and the required iPhone job — PASS.
- [ ] **Step 5: Commit** `feat(tally): tally bridge from desktop controllers into the show`. **Deploy: AMI build, launch template roll and node replacement on the owner's yes, then a Worker deploy (regenerated web types only) on the owner's yes, in that order.** Owner check with OBS: a camera member's panel shows ON AIR within 200 ms of a scene cut.

### Task 15: Low-latency mode (exclusive WASAPI, low-delay Opus)

**Files:**
- Modify: `crates/connect-core/src/{audio/codec.rs,client.rs}`, `crates/connect-core/tests/audio.rs`, `crates/connect-desk/src/{audio/mod.rs,win/wasapi.rs}`, `tests/{audio_engine,win_wasapi}.rs`, `AudioPage`, `CLAUDE.md`

**Interfaces:**
- Produces: `ConnectClient::set_low_latency(&self, on: bool)` (next session: `UpEncoder::low_delay()` = `RESTRICTED_LOWDELAY`, in-band FEC 0, 480-sample frames; jitter `{min, min}` of the current floor); exclusive open per decision 21; `EngineState::Running { exclusive: true }` or `ExclusiveRefused`.

- [ ] **Step 1: Write the failing tests:** `low_delay_encoder_settings`; `low_latency_pins_jitter` (wired → `{10, 10}`); `exclusive_refused_falls_back_to_shared` (fake returns `AUDCLNT_E_DEVICE_IN_USE` → shared `Running`, `ExclusiveRefused` once, toggle reads off); `exclusive_off_by_default`; win (`CONNECT_WASAPI_TEST=1`): `exclusive_opens_at_minimum_period`.
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** `feat(windows): low-latency mode, exclusive WASAPI and low-delay Opus`.

### Task 16: ASIO backend

**Files:**
- Create: `crates/connect-desk/src/win/asio.rs`, `tests/asio.rs`
- Modify: `crates/connect-desk/Cargo.toml` (feature `asio` = `asio-sys =0.4.0`, Windows only), `src/audio/mod.rs`, `windows/scripts/build-core.ps1` (`-Features asio`: fetch the pinned SDK zip to `%LOCALAPPDATA%\CoreVideo\build\asiosdk-2.3.5`, verify SHA-256, set `CPAL_ASIO_DIR` and `LIBCLANG_PATH`), `ci.yml` (`windows app`: same fetch and check, `cargo test -p connect-desk --features asio --test asio`, `ASIO_AGREEMENT_SIGNED` gate on uploads), `AudioPage` (Audio system, driver, channels per the addendum), `windows/THIRD_PARTY_NOTICES.md`, `CLAUDE.md`

**Interfaces:**
- Consumes: the `Backend` trait, `EchoProcessor`, feed sources (Task 10: `FeedSource::AsioChannels`).
- Produces: the ASIO backend per decision 20: `inputs()/outputs()` list each installed driver once (`asio:<name>`, channel counts); `AudioConfig { api: Asio, input_channel, output_channels }`; `EngineState::RateRefused` when the driver cannot run at 48 kHz; latencies from `ASIOGetLatencies`; a driver reset or buffer-size change releases keys and reopens; the control panel button opens `ASIOControlPanel()`.

- [ ] **Step 1: Write the failing tests** (`tests/asio.rs`, `#[cfg(all(windows, feature = "asio"))]`, a fake driver behind the same adapter): `asio_sample_formats_convert` (Int16LSB, Int24LSB, Int32LSB, Float32LSB, Float64LSB round trip within 1 LSB; MSB formats refused); `asio_buffer_switch_never_allocates` (counting allocator over 10 s of switches at 64, 128 and 480 frames); `asio_sets_48k_or_refuses`; `asio_latencies_reported` (in 96 + out 160 samples at 128-frame buffers → input_ns 2_000_000 + buffer, output_ns 3_333_333 + buffer); `asio_reset_request_releases_keys_and_reopens`; `asio_channels_route_mic_and_headphones`; `asio_feed_channels_feed_the_feed_pipe`. Env-gated `CONNECT_ASIO_TEST=1`: `asio_opens_installed_driver` (the owner's interface driver; silence).
- [ ] **Step 2: Run** on windows with the SDK fetched — FAIL.
- [ ] **Step 3: Implement**; if `asio-sys` does not build on the pinned toolchain, take decision 20's own-bindings route and record it.
- [ ] **Step 4: Run** — PASS; owner check on the owner's interface through ASIO (talk, listen, publish a feed from an input pair).
- [ ] **Step 5: Commit** `feat(desk): ASIO backend (Steinberg SDK fetched at build, never in the repo)`.

### Task 17: Probe on Windows and the single-PC LAN lab

**Files:**
- Create: `tools/lan-lab/lan-lab.ps1`, `windows/ConnectWindows/Services/ProbeRun.cs`, `windows/ConnectWindows.Tests/ProbeArgsTests.cs`
- Modify: `tools/lan-lab/README.md`, `crates/connect-core/src/probe.rs` (Windows route and network names), `CLAUDE.md`

**Interfaces:**
- Consumes: `probe_start`, `probe_stop`, `probe_report_json`, `connect-probe run|pair`.
- Produces: `ConnectWindows.exe --probe --link <url> --name <n> [--talk <ch>] --seconds <s> --out <json>` (joins through the real engine and the chosen devices, no UI, writes the report and exits); `lan-lab.ps1 [-Ip <lan ip>]` on the owner's PC (decision 24): checks `caddy`, `node`, `cargo`; host `$env:COMPUTERNAME.local`; wrangler dev 8787 (`ALLOW_TEST_KEY=1`), harness 8788, devnode `CONNECT_HTTP_ADDR=127.0.0.1:8080`, `CONNECT_UDP_ADDR=0.0.0.0:3479`, `CONNECT_PUBLIC_IP=<LAN IP>`, Caddy `tls internal` on 8443 and 8444; seeds a two-channel show and two one-use links (App: talk 1 listen 2; Reference: talk 2 listen 1); trusts Caddy's root for the current user (`certutil -addstore -user Root`) and prints the command that removes it; records node and probe CPU every 5 s to `lab-cpu.csv`.

- [ ] **Step 1: Write the failing tests:** `ProbeArgsTests` (required flags, defaults, refused combinations); `probe_report_names_windows_route_and_network` (`headset`, `wired`, `direct`); `probe_through_engine_fake_backend` (two cores, one through `AudioEngine` on the fake backend at 10 ms periods, 60 s: both directions n ≥ 27, missed ≤ 10%, p95 ≤ `core_path_p95_ms` + 10).
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement**; verify that `connect-probe run` and the app's `--probe` join through the lab on one PC via its LAN address (not loopback).
- [ ] **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** `feat(probe): Windows probe run and single-PC LAN lab`.

### Task 18: Acceptance on the owner's Windows PC

**Files:** Create `docs/proof/2027-01-windows-latency.md`; modify `CLAUDE.md`, `README.md`, `docs/design/desktop-panel.md` (known limits).

- [ ] **Step 1: Wired, pass/fail.** The owner's PC on wired Ethernet, the owner's audio interface with a headset, WASAPI shared, echo removal on, sidetone off; `lan-lab.ps1`; `connect-probe run --link <reference> --name Reference --talk 2 --seconds 300 --out ref.json`; `ConnectWindows.exe --probe --link <app link> --name PC --talk 1 --seconds 300 --out pc.json`; `connect-probe pair pc.json ref.json` and `pair ref.json pc.json`. **Pass: both directions p95 ≤ 75 ms, missed ≤ 10%** (the only pass/fail figures). Record periods, stream latencies, interface, CPU (`lab-cpu.csv`; over 30% → repeat). If it fails, stop and bring the numbers to the owner; levers in order: the phase 2 "drop a quiet frame only when the next is buffered" fix, `IAudioClient3` smaller shared periods, echo removal off on a headset.
- [ ] **Step 2: PTT while CVP has focus** (owner, no injection): CVP focused, then OBS, then a text field: hold F13 talks and the focused app still receives F13; Win+L while holding and a UAC prompt while holding release; a latched key survives both.
- [ ] **Step 3: Feed and tally:** publish a loopback of CVP's program output, a browser panel hears it; the OBS bridge drives a camera member's ON AIR (after Task 14's deploy).
- [ ] **Step 4: Best effort, published:** low-latency mode (exclusive); ASIO on the interface; a cloud show in the same region, signed in (same-region internet, not the LAN gate); 300 s each, both directions.
- [ ] **Step 5:** Write the proof doc: hardware, Windows build, interface and driver, API, periods, the model (device-reported; USB hardware latency and the omitted switch hop outside it; far end without device I/O on the same PC), p50/p95/max/n/missed per run, underruns, "no stability claim beyond these windows". Commit `docs(proof): Windows latency and PTT acceptance`.

---

## Execution

Subagent-driven (owner 2027-01-01): a fresh implementer per task, its task review, then one final
whole-branch review across all of phase 4.

| Task | PR | Review | Verified where |
|---|---|---|---|
| 1 binding + skeleton | `feat/win-binding` | code | `windows app`; required iPhone job |
| 2 WASAPI | `feat/desk-wasapi` | code + real-time | CI (fake); Windows dev PC (`CONNECT_WASAPI_TEST`) |
| 3 APM | `feat/desk-apm` | code | `windows app` (ERLE) |
| 4 PTT | `feat/desk-keys` | code + adversarial (stuck keys) | CI incl. injected tests |
| 5 panel rules | `feat/desk-panel` | code | CI all OSes; required iPhone job |
| 6 app shell | `feat/win-shell` | code + a11y + comms-domain | `windows app`; **owner PC** |
| 7 installer | `feat/win-installer` | code | `windows app`; owner PC |
| 8 addendum | `docs/desktop-addendum` | **owner approval** | owner |
| 9 pro + setup | `feat/win-pro-setup` | code + comms-domain | `windows app`; **owner PC** |
| 10 feeds | `feat/desk-feed` | code + real-time | CI (node e2e); **owner PC** |
| 11 Worker loopback | `feat/worker-loopback` | **adversarial security** | `worker`; **deploy on owner's yes** |
| 12 sign-in | `feat/win-signin` | adversarial (sign-in, DPAPI) | `windows app`; owner PC after 11 |
| 13 bridge clients | `feat/desk-tally` | code | CI (fixtures); **owner's OBS** |
| 14 bridge into show | `feat/tally-bridge` | code + security | CI; **AMI roll then Worker deploy, each on owner's yes** |
| 15 low latency | `feat/win-low-latency` | code | CI; Windows dev PC |
| 16 ASIO | `feat/desk-asio` | code + licence check | `windows app` (`asio` feature); **owner's interface** |
| 17 probe + lab | `feat/win-probe` | code | CI; owner PC |
| 18 acceptance | `docs/windows-proof` | owner | **owner PC** |

Order: 1 → 2 → 3 → 4 → 5 → 6 → 7 → 9 → 10 → 12 → 13 → 14 → 15 → 16 → 17 → 18, with Task 8 drawn
during 6-7 and approved before 9, and Task 11 any time before 12 (deployed before 12's owner check).
Each PR merges before the next branches.

## Owner rulings recorded (2027-01-01)

Admin: CVP and OBS never run elevated. Feeds: in phase 4. Signing: unsigned until phase 6. ASIO: in
phase 4. Bridge: controllers only; CVP wins per PIN; several bridges per show, each owning its PINs;
Connect only. Gear: OBS only, no second computer; sidetone off by default; acceptance with an
interface. Execution: subagent-driven. Spec amended on this branch (phase order, desktop ASIO,
desktop feed publishing).

## Owner steps

- Approve Task 8's addendum (it now also covers feed publishing, the audio system choice and ASIO
  channels).
- **Sign the Steinberg ASIO licence agreement** (the proprietary route; decision 20) before any
  ASIO-enabled build leaves CI, then set the repository variable `ASIO_AGREEMENT_SIGNED` to its date.
- Fork `5060-Solutions/webrtc-audio-processing` into `iamfatness` if the agent cannot (Task 3).
- Yes to deploy Task 11 (Worker); yes to Task 14's AMI roll, launch template roll and Worker deploy.

## Spec notes found while planning

- Spec 6 names the `webrtc-audio-processing` crate for Windows; its released versions do not build
  on MSVC (decision 7).
- Spec 8 says C# binds "through a C ABI"; no released C# generator matches the pinned UniFFI 0.33.0
  (decision 1).
- Spec 2 low-latency mode names "render scheduling aligned to packet arrival"; not in this phase
  (decision 21).

## Self-review

- Spec coverage: spec 8 Windows (global PTT while CVP/OBS focused → Tasks 4, 18; device choice → 2,
  9, 16; tray and mini panel → 6; tally bridge → 13, 14); spec 6 APM → 3; spec 2 goal 4 gate and
  low-latency mode → 15, 17, 18; spec 7 feeds (publish from the desktop) → 10; comms ear, calls,
  signal, IFB, mic kill, reply, all-talk, tally → 4, 5, 6, 9, 14; spec 10 sign-in → 11, 12; spec 11
  (no new unencrypted path; loopback carries only a PKCE-bound code) → 11, 12; spec 12 latency proof →
  17, 18; distribution → 7.
- Types: `KeyId`, `Mods`, `Binding`, `DeskAction`, `AudioApi`, `AudioConfig`, `FeedSource`,
  `EngineState`, `PanelSize`, `KeyFace`, `KeyLine`, `TalkLight`, `TrayIcon`, `Popup`, `BridgeState`,
  `TallyReport` are defined once (Shared interfaces) and used with the same names in Tasks 2-18;
  `current_panel` (4), `link_stats` (2), `ifb_duck_db` (5), `feed_port` (10), `set_bridge_tally` and
  `bridge_refused` (14), `set_low_latency` (15) are each added once.
- Review Focus lines each have named tests (Tasks 2, 4, 5, 6, 9, 10, 13, 14, 15, 16) and owner checks
  (18).
