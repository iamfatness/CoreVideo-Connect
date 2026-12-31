//! connect-core: the shared native client core of CoreVideo Connect (spec section 8), used by the
//! iPhone app (phase 2), the Mac app (phase 3) and the Windows app (phase 4).
//!
//! The core owns everything except the audio device, the UI and OS integration. This crate holds
//! so far:
//!
//! - [`audio`]: the client audio path. The device's IO callbacks cross into Rust through the
//!   four-function C ABI (`cc_audio_capture`, `cc_audio_render`, `cc_audio_set_latency`,
//!   `cc_audio_set_route`, [`audio::ffi`]); wait-free SPSC rings carry 10 ms uplink frames to the
//!   uplink thread and stereo PCM from the playout thread; the playout decodes from an
//!   encoded-packet jitter buffer, adds the ring and call-signal tones and folds to the Comms ear.
//! - [`panel`]: the panel model, a line-for-line port of the web panel's reducer
//!   (`web/src/state/panel.ts`), pinned to it by `tests/fixtures/panel-parity.json`.
//! - [`session`] and [`net`]: one join (WSS control, str0m media on real-time threads, TURN).
//! - [`api`]: the Connect Worker client (placements, the app's account calls).
//! - [`client`]: `ConnectClient`, the object the apps drive: placement, session, panel, reconnect.
//! - [`probe`]: the on-device latency probe (probe mode, `ProbeReport`, `pair`; Task 12).
//!
//! Control calls cross to Swift through UniFFI (proc-macro scaffolding below); the audio hot path
//! never does (no UniFFI buffer or panic shim on the IO thread).

pub mod api;
pub mod audio;
pub mod client;
pub mod net;
pub mod panel;
pub mod probe;
pub mod session;

uniffi::setup_scaffolding!();
