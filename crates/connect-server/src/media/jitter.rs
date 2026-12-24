//! Server jitter buffer, one per transmitting session (Task 1 spike, decision 1).
//!
//! Packets are ordered by RTP sequence number (16-bit, wrap-safe). The extra delay (`target`) starts
//! at 0 frames: a packet is consumed at the first tick after it arrives. Each underrun (nothing to
//! play while a stream is playing) adds one frame, up to [`MAX_EXTRA`] (30 ms); after
//! [`DRAIN_TICKS`] (0.5 s) without an underrun it drains back one frame, dropping one standing frame
//! so the latency really comes down. A stream that stops (concealed for [`IDLE_AFTER_TICKS`], then
//! idle) gives back the frame its final underrun added: its end was no late packet, and keeping
//! that frame would start the next stream a frame late and have the drain cut a frame of its audio
//! (a burst onset, in the e2e feed gate); the drain clock goes back to the earlier underrun too.
//! The buffer cannot tell a stopped stream from an outage of [`IDLE_AFTER_TICKS`] (100 ms) or more,
//! so such an outage no longer grows the delay either: intended, as no 30 ms buffer bridges it.
//! Per tick: the next packet present is played; missing but the
//! one after present, the lost frame is rebuilt from that packet's in-band FEC; otherwise packet
//! loss concealment. A sequence number that never arrives while the next packet present continues
//! the RTP time without a gap (RTP padding: Chrome probes with padding-only packets on the audio
//! SSRC when transport-cc is negotiated, and the node drops them before the buffer) held no audio:
//! it is skipped, never concealed. A lost frame next to padding numbers is still rebuilt from the
//! FEC of the packet that follows it in RTP time. A padding run is only skipped while the packet
//! after it is within the ring ([`SLOTS`], 64 sequence numbers) of the play point; a longer run
//! makes that packet "too far ahead" and the stream re-anchors after about 100 ms of concealment
//! (Chrome sends 3 per probe on audio). A standing depth above `target + 2` is cut back to `target` by
//! dropping the oldest frames, so a burst never builds lasting delay.
//!
//! The buffer never decodes; [`JitterBuffer::tick`] says what to decode. It allocates nothing once
//! warm: payloads are the `Arc`s str0m hands over, kept in a fixed ring.

use std::sync::Arc;

/// Most extra delay, frames (30 ms).
pub const MAX_EXTRA: usize = 3;
/// Ticks without an underrun before the extra delay drains back one frame (0.5 s).
pub const DRAIN_TICKS: u32 = 50;
/// Ticks of concealment after a stream stops before the buffer forgets it and goes idle (100 ms).
pub const IDLE_AFTER_TICKS: u32 = 10;
/// Samples (RTP time units at 48 kHz) in one 10 ms frame. Every input is assumed to send 10 ms
/// frames (the answer carries `a=ptime:10`): a sender of 20 ms frames steps its RTP time by 960, so
/// its padding gaps are not recognised and are concealed as before.
pub const FRAME: usize = 480;
/// Ring size. Sequence numbers further ahead than this of the play point are refused.
const SLOTS: usize = 64;

/// What to decode this tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Play {
    /// Decode this packet.
    Packet(Arc<[u8]>),
    /// The due packet is lost: decode this (the next) packet's in-band FEC for it.
    Fec(Arc<[u8]>),
    /// Conceal one frame (Opus PLC).
    Plc,
    /// No stream: nothing to decode, the input is silent.
    Silence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// No stream. The first packet to arrive anchors the next one; packets within half a ring of
    /// the anchor join it.
    Idle { anchor: Option<u16> },
    /// Playing; `next` is the sequence number due at the next tick.
    Playing { next: u16 },
    /// Underrun: waiting for `1 + target` frames, concealing meanwhile. Packets up to `last` are late.
    /// `before` is the extra delay before this underrun and `since_before` the ticks since the
    /// underrun before it: both restored if the stream turns out to have stopped rather than run
    /// late (the drain then counts from the earlier, real underrun).
    Rebuffering {
        last: u16,
        ticks: u32,
        before: usize,
        since_before: u32,
    },
}

/// `a` comes after `b` in 16-bit sequence space.
fn after(a: u16, b: u16) -> bool {
    (a.wrapping_sub(b) as i16) > 0
}

/// A held packet: sequence number, RTP time, payload.
type Entry = (u16, u32, Arc<[u8]>);

pub struct JitterBuffer {
    ring: [Option<Entry>; SLOTS],
    len: usize,
    state: State,
    /// RTP time of the last frame played (a concealed frame counts one frame on).
    played: Option<u32>,
    target: usize,
    since_underrun: u32,
    underruns: u64,
    dropped: u64,
}

impl Default for JitterBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl JitterBuffer {
    pub fn new() -> Self {
        JitterBuffer {
            ring: std::array::from_fn(|_| None),
            len: 0,
            state: State::Idle { anchor: None },
            played: None,
            target: 0,
            since_underrun: 0,
            underruns: 0,
            dropped: 0,
        }
    }

    fn slot(seq: u16) -> usize {
        seq as usize % SLOTS
    }

    fn has(&self, seq: u16) -> bool {
        matches!(&self.ring[Self::slot(seq)], Some((s, ..)) if *s == seq)
    }

    /// Takes the packet `seq` out; the last played time becomes its RTP time.
    fn take(&mut self, seq: u16) -> Option<Arc<[u8]>> {
        let slot = &mut self.ring[Self::slot(seq)];
        if matches!(slot, Some((s, ..)) if *s == seq) {
            self.len -= 1;
            slot.take().map(|(_, t, d)| {
                self.played = Some(t);
                d
            })
        } else {
            None
        }
    }

    fn peek(&self, seq: u16) -> Option<Arc<[u8]>> {
        match &self.ring[Self::slot(seq)] {
            Some((s, _, d)) if *s == seq => Some(d.clone()),
            _ => None,
        }
    }

    fn time_of(&self, seq: u16) -> Option<u32> {
        match &self.ring[Self::slot(seq)] {
            Some((s, t, _)) if *s == seq => Some(*t),
            _ => None,
        }
    }

    /// Oldest buffered sequence number (relative to `from`, which is at or before every entry).
    fn oldest_from(&self, from: u16) -> Option<u16> {
        if self.len == 0 {
            return None;
        }
        (0..SLOTS as u16)
            .map(|d| from.wrapping_add(d))
            .find(|&s| self.has(s))
    }

    /// Oldest buffered sequence number (entries span less than half the sequence space).
    fn oldest(&self) -> Option<u16> {
        let mut best: Option<u16> = None;
        for (s, ..) in self.ring.iter().flatten() {
            if best.is_none_or(|b| after(b, *s)) {
                best = Some(*s);
            }
        }
        best
    }

    fn clear(&mut self) {
        self.ring.fill(None);
        self.len = 0;
        self.played = None;
    }

    /// Adds a received packet: its sequence number, RTP time and payload. Refused (false): an
    /// empty payload (RTP padding, never audio), a duplicate, a packet already due or played
    /// (late), or one too far ahead of the play point.
    pub fn push(&mut self, seq: u16, time: u32, payload: Arc<[u8]>) -> bool {
        if payload.is_empty() {
            return false;
        }
        match self.state {
            State::Playing { next } => {
                if after(next, seq) || seq.wrapping_sub(next) as usize >= SLOTS {
                    return false;
                }
            }
            State::Rebuffering { last, .. } => {
                if !after(seq, last) || seq.wrapping_sub(last) as usize > SLOTS {
                    return false;
                }
            }
            State::Idle { anchor } => match anchor {
                Some(a) if (seq.wrapping_sub(a) as i16).unsigned_abs() as usize >= SLOTS / 2 => {
                    // Not the stream the held packets belong to (a new SSRC): it replaces them.
                    self.clear();
                    self.state = State::Idle { anchor: Some(seq) };
                }
                Some(_) => {}
                None => self.state = State::Idle { anchor: Some(seq) },
            },
        }
        let slot = &mut self.ring[Self::slot(seq)];
        match slot {
            Some((s, ..)) if *s == seq => false,
            Some(_) => {
                // A stale entry a whole ring behind: replace it.
                *slot = Some((seq, time, payload));
                true
            }
            None => {
                *slot = Some((seq, time, payload));
                self.len += 1;
                true
            }
        }
    }

    /// One 10 ms tick: what to decode for this session's input.
    pub fn tick(&mut self) -> Play {
        let underruns = self.underruns;
        let play = self.step();
        if self.underruns == underruns {
            self.since_underrun = self.since_underrun.saturating_add(1);
        }
        if self.since_underrun >= DRAIN_TICKS && self.target > 0 {
            self.target -= 1;
            self.since_underrun = 0;
            // Drop one standing frame so the lower target is the real delay.
            // The oldest held packet goes, even when `next` itself is a padding number or lost.
            if let State::Playing { next } = self.state
                && self.len > self.target
                && let Some(oldest) = self.oldest_from(next)
                && self.take(oldest).is_some()
            {
                self.dropped += 1;
                self.state = State::Playing {
                    next: oldest.wrapping_add(1),
                };
            }
        }
        play
    }

    fn step(&mut self) -> Play {
        match self.state {
            State::Idle { .. } => match self.oldest() {
                Some(first) if self.len > self.target => {
                    self.state = State::Playing { next: first };
                    self.play()
                }
                _ => Play::Silence,
            },
            State::Rebuffering {
                last,
                ticks,
                before,
                since_before,
            } => {
                if self.len > self.target {
                    let first = self
                        .oldest_from(last.wrapping_add(1))
                        .expect("len > 0 has an oldest entry");
                    self.state = State::Playing { next: first };
                    return self.play();
                }
                if ticks >= IDLE_AFTER_TICKS {
                    // The stream has stopped (key up, a feed stopped): forget it. Its end was not a
                    // late packet, so the frame that underrun added goes too; kept, the next stream
                    // would start a frame late and the drain would cut a frame of its audio.
                    self.state = State::Idle { anchor: None };
                    self.target = before;
                    self.since_underrun = since_before.saturating_add(ticks);
                    self.clear();
                    return Play::Silence;
                }
                self.state = State::Rebuffering {
                    last,
                    ticks: ticks + 1,
                    before,
                    since_before,
                };
                Play::Plc
            }
            State::Playing { .. } => self.play(),
        }
    }

    fn play(&mut self) -> Play {
        let State::Playing { mut next } = self.state else {
            unreachable!("play() only while playing");
        };
        // Standing depth above target + 2: cut back to target (oldest frames go).
        if self.len > 0 && self.len - 1 > self.target + 2 {
            // Every held entry is within one ring ahead of `next`, so this ends within SLOTS steps.
            for _ in 0..SLOTS {
                if self.len <= self.target + 1 {
                    break;
                }
                if self.take(next).is_some() {
                    self.dropped += 1;
                }
                next = next.wrapping_add(1);
            }
        }
        if self.len == 0 {
            // Underrun: conceal, grow the delay by one frame and wait for the stream to refill.
            self.underruns += 1;
            let since_before = self.since_underrun;
            self.since_underrun = 0;
            let before = self.target;
            self.target = (self.target + 1).min(MAX_EXTRA);
            // The underrun tick is the first of IDLE_AFTER_TICKS concealed ticks.
            self.state = State::Rebuffering {
                last: next.wrapping_sub(1),
                ticks: 1,
                before,
                since_before,
            };
            return Play::Plc;
        }
        // `next` missing: frames of RTP time between the last played frame and the next packet held.
        let ahead = match (self.has(next), self.played) {
            (false, Some(last)) => self
                .oldest_from(next)
                .and_then(|present| Some((present, self.time_of(present)?)))
                .map(|(present, t)| (present, t.wrapping_sub(last) as i32)),
            _ => None,
        };
        if let Some((present, gap)) = ahead
            && gap <= FRAME as i32
        {
            // The missing numbers carried no audio (padding): the RTP time runs on without a gap.
            next = present;
        }
        self.state = State::Playing {
            next: next.wrapping_add(1),
        };
        if let Some(d) = self.take(next) {
            return Play::Packet(d);
        }
        // A lost frame: concealed, one frame on in RTP time.
        self.played = self.played.map(|t| t.wrapping_add(FRAME as u32));
        let fec_from = match ahead {
            // The next packet held is the frame right after the lost one (padding numbers may sit
            // between them, before or after the loss): its FEC rebuilds it.
            Some((present, gap)) if gap == 2 * FRAME as i32 => Some(present),
            Some(_) => None,
            // No RTP time to go by: the packet with the next sequence number.
            None => Some(next.wrapping_add(1)),
        };
        match fec_from.and_then(|s| self.peek(s)) {
            Some(d) => Play::Fec(d),
            None => Play::Plc,
        }
    }

    /// Current extra delay, frames.
    pub fn extra(&self) -> usize {
        self.target
    }

    /// Packets held.
    pub fn depth(&self) -> usize {
        self.len
    }

    /// Underruns so far.
    pub fn underruns(&self) -> u64 {
        self.underruns
    }

    /// Frames dropped to cut standing delay.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_is_wrap_safe() {
        assert!(after(1, 0));
        assert!(after(0, 65_535));
        assert!(!after(65_535, 0));
        assert!(!after(7, 7));
        assert!(after(10, 65_530));
    }

    #[test]
    fn idle_after_stream_stops_forgets_sequence() {
        let mut j = JitterBuffer::new();
        j.push(100, 0, Arc::from(vec![1u8]));
        assert!(matches!(j.tick(), Play::Packet(_)));
        // Key up: concealment for a few ticks, then silence and idle.
        let plays: Vec<Play> = (0..IDLE_AFTER_TICKS + 5).map(|_| j.tick()).collect();
        assert!(
            plays
                .iter()
                .take(IDLE_AFTER_TICKS as usize)
                .all(|p| *p == Play::Plc)
        );
        assert!(
            plays
                .iter()
                .skip(IDLE_AFTER_TICKS as usize)
                .all(|p| *p == Play::Silence)
        );
        // A new stream with an unrelated sequence number (new SSRC) is taken.
        assert!(j.push(40_000, 0, Arc::from(vec![1u8])));
    }

    #[test]
    fn far_ahead_packet_is_refused_while_playing() {
        let mut j = JitterBuffer::new();
        j.push(0, 0, Arc::from(vec![1u8]));
        j.tick();
        assert!(!j.push(SLOTS as u16 + 1, 0, Arc::from(vec![1u8])));
        assert!(j.push(5, 0, Arc::from(vec![1u8])));
    }
}
