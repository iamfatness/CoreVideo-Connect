//! The session's network side (plan Task 2): the str0m peer, the real-time threads, the WSS
//! control channel and the node clock.

pub mod clock;
pub(crate) mod control;
pub(crate) mod peer;
pub(crate) mod threads;

pub use clock::NodeClock;
