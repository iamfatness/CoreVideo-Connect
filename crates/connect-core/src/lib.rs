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
//!
//! Control calls cross to Swift through UniFFI (proc-macro scaffolding below); the audio hot path
//! never does (no UniFFI buffer or panic shim on the IO thread).

pub mod audio;
pub mod net;
pub mod session;

uniffi::setup_scaffolding!();
