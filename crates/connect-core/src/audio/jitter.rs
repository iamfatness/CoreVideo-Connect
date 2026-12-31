//! The client jitter buffer (plan decision 6, spec 6): encoded downlink packets in, one 10 ms
//! frame out per pop.
//!
//! - Frames are placed by RTP time (sequence number and timestamp are both extended across their
//!   wrap), so a sequence number taken by a padding-only packet is never a gap: a missing number
//!   whose next packet continues the RTP time held no audio (spec 6).
//! - A stream primes to `target_ms` of frames before its first frame plays.
//! - Underrun (a pop with nothing buffered once playing): `target_ms` grows by 10 ms, to
//!   `max_ms`. The caller conceals that 10 ms, so the late frame plays 10 ms later and the depth
//!   really grows by what the target says.
//! - After 2 s (200 frames) without an underrun, the first quiet frame (under -50 dBFS, measured
//!   by the caller after decoding, [`Jitter::drain_quiet`]) is dropped and the target falls by
//!   10 ms, never below `min_ms`: the depth shrinks without cutting audible audio.
//! - A missing frame whose successor is buffered is [`Pop::Lost`] with the successor's payload,
//!   for Opus in-band FEC.

/// Jitter floor and ceiling in ms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JitterConfig {
    pub min_ms: u32,
    pub max_ms: u32,
}

impl JitterConfig {
    /// Wired network and wired audio route (owner 2026-12-25).
    pub const WIRED: JitterConfig = JitterConfig {
        min_ms: 10,
        max_ms: 60,
    };
    /// Wi-Fi, cellular or Bluetooth.
    pub const DEFAULT: JitterConfig = JitterConfig {
        min_ms: 20,
        max_ms: 60,
    };

    fn sane(self) -> JitterConfig {
        let min_ms = self.min_ms.clamp(FRAME_MS, MAX_DEPTH_MS) / FRAME_MS * FRAME_MS;
        let max_ms = (self.max_ms.clamp(min_ms, MAX_DEPTH_MS)) / FRAME_MS * FRAME_MS;
        JitterConfig { min_ms, max_ms }
    }
}

/// One pop.
#[derive(Debug, PartialEq, Eq)]
pub enum Pop<'a> {
    /// The next frame's payload.
    Frame(&'a [u8]),
    /// The next frame is missing; `next` is the frame after it when buffered (decode it with FEC
    /// for the missing one), else conceal.
    Lost { next: Option<&'a [u8]> },
    /// Nothing to play: before the stream has primed (not counted), or an underrun once playing
    /// (counted; the target grew; conceal 10 ms).
    Empty,
}

const FRAME_MS: u32 = 10;
/// RTP clock ticks per 10 ms frame.
const FRAME_TICKS: i64 = 480;
/// Slots: 640 ms of frames, beyond `max_ms` plus a burst.
const SLOTS: usize = 64;
const MAX_DEPTH_MS: u32 = 300;
/// Largest Opus packet (RFC 6716: 1275 bytes per frame).
const MAX_PAYLOAD: usize = 1275;
/// Frames without an underrun before a quiet frame may be dropped (2 s).
const DRAIN_AFTER: u32 = 200;
/// A frame under this level may be dropped to drain.
pub const QUIET_DBFS: f32 = -50.0;
/// A burst that leaves more than `target_ms` + this buffered is trimmed back to `target_ms`.
const TRIM_SLACK_MS: u32 = 40;
/// A sequence number this far from the last one starts a new stream.
const SEQ_RESTART: i64 = 3_000;

const EMPTY: i64 = i64::MIN;

struct Slot {
    /// Frame index held, or [`EMPTY`].
    idx: i64,
    len: usize,
    data: [u8; MAX_PAYLOAD],
}

/// Wrap extension of a u16/u32 counter: the extended value nearest the last one.
#[derive(Clone, Copy, Default)]
struct Ext {
    last: Option<(u32, i64)>,
}

impl Ext {
    fn extend(&mut self, raw: u32, bits: u32) -> i64 {
        let ext = match self.last {
            None => i64::from(raw),
            Some((r, e)) => {
                let shift = 32 - bits;
                // Signed distance in the counter's own width.
                let d = (raw.wrapping_sub(r) << shift) as i32 >> shift;
                e + i64::from(d)
            }
        };
        self.last = Some((raw, ext));
        ext
    }
}

pub struct Jitter {
    cfg: JitterConfig,
    target_ms: u32,
    underruns: u64,
    late: u64,
    slots: Vec<Slot>,
    seq: Ext,
    ts: Ext,
    /// Extended RTP time of frame index 0.
    base_ts: i64,
    /// Extended sequence number of the last packet.
    last_seq: i64,
    /// Next frame index to play; None before the first packet.
    next: Option<i64>,
    newest: i64,
    started: bool,
    /// Frames played since the last underrun or drain.
    since: u32,
}

impl Jitter {
    /// Allocates its slots once; push and pop never allocate.
    pub fn new(cfg: JitterConfig) -> Jitter {
        let cfg = cfg.sane();
        let slots = (0..SLOTS)
            .map(|_| Slot {
                idx: EMPTY,
                len: 0,
                data: [0; MAX_PAYLOAD],
            })
            .collect();
        Jitter {
            cfg,
            target_ms: cfg.min_ms,
            underruns: 0,
            late: 0,
            slots,
            seq: Ext::default(),
            ts: Ext::default(),
            base_ts: 0,
            last_seq: 0,
            next: None,
            newest: 0,
            started: false,
            since: 0,
        }
    }

    pub fn target_ms(&self) -> u32 {
        self.target_ms
    }

    pub fn underruns(&self) -> u64 {
        self.underruns
    }

    /// Packets dropped because their frame had already played.
    pub fn late(&self) -> u64 {
        self.late
    }

    /// The stream has primed and is playing.
    pub fn started(&self) -> bool {
        self.started
    }

    pub fn config(&self) -> JitterConfig {
        self.cfg
    }

    /// New floor and ceiling; the target is moved into them.
    pub fn set_config(&mut self, cfg: JitterConfig) {
        self.cfg = cfg.sane();
        self.target_ms = self.target_ms.clamp(self.cfg.min_ms, self.cfg.max_ms);
    }

    /// Empty, target back to `min_ms`, counters zeroed (a new session).
    pub fn reset(&mut self) {
        for s in &mut self.slots {
            s.idx = EMPTY;
        }
        self.target_ms = self.cfg.min_ms;
        self.underruns = 0;
        self.late = 0;
        self.seq = Ext::default();
        self.ts = Ext::default();
        self.next = None;
        self.started = false;
        self.since = 0;
    }

    /// Starts a new stream at this packet (first packet, or a jump the buffer cannot span).
    fn restart(&mut self, ext_ts: i64) {
        for s in &mut self.slots {
            s.idx = EMPTY;
        }
        self.base_ts = ext_ts;
        self.next = Some(0);
        self.newest = 0;
        self.started = false;
        self.since = 0;
    }

    fn buffered(&self) -> i64 {
        self.next.map_or(0, |n| (self.newest - n + 1).max(0))
    }

    /// One downlink packet. An empty payload is padding: it takes a sequence number, no frame.
    pub fn push(&mut self, seq: u16, rtp_ts: u32, payload: &[u8]) {
        let ext_seq = self.seq.extend(u32::from(seq), 16);
        if payload.is_empty() || payload.len() > MAX_PAYLOAD {
            self.last_seq = ext_seq;
            return;
        }
        let ext_ts = self.ts.extend(rtp_ts, 32);
        let jumped = (ext_seq - self.last_seq).abs() > SEQ_RESTART;
        self.last_seq = ext_seq;
        let Some(next) = self.next else {
            self.restart(ext_ts);
            self.store(0, payload);
            return;
        };
        let idx = (ext_ts - self.base_ts + FRAME_TICKS / 2).div_euclid(FRAME_TICKS);
        if jumped || idx >= next + SLOTS as i64 || idx < next - SLOTS as i64 {
            self.restart(ext_ts);
            self.store(0, payload);
            return;
        }
        if idx < next {
            self.late += 1;
            return;
        }
        self.store(idx, payload);
        self.newest = self.newest.max(idx);
        // A burst after a stall: back to the target, oldest frames first.
        if self.started {
            let target = i64::from(self.target_ms / FRAME_MS);
            if self.buffered() * i64::from(FRAME_MS) > i64::from(self.target_ms + TRIM_SLACK_MS) {
                self.next = Some(self.newest - target + 1);
            }
        }
    }

    fn store(&mut self, idx: i64, payload: &[u8]) {
        let s = &mut self.slots[idx.rem_euclid(SLOTS as i64) as usize];
        s.idx = idx;
        s.len = payload.len();
        s.data[..payload.len()].copy_from_slice(payload);
    }

    fn slot(&self, idx: i64) -> Option<&[u8]> {
        let s = &self.slots[idx.rem_euclid(SLOTS as i64) as usize];
        (s.idx == idx).then(|| &s.data[..s.len])
    }

    /// The next 10 ms.
    pub fn pop(&mut self) -> Pop<'_> {
        let Some(next) = self.next else {
            return Pop::Empty;
        };
        let buffered = self.buffered();
        if !self.started {
            if buffered * i64::from(FRAME_MS) < i64::from(self.target_ms) {
                return Pop::Empty;
            }
            self.started = true;
        }
        if buffered == 0 {
            self.underruns += 1;
            self.target_ms = (self.target_ms + FRAME_MS).min(self.cfg.max_ms);
            self.since = 0;
            return Pop::Empty;
        }
        self.next = Some(next + 1);
        self.since = self.since.saturating_add(1);
        match self.slot(next) {
            Some(p) => Pop::Frame(p),
            None => Pop::Lost {
                next: self.slot(next + 1),
            },
        }
    }

    /// Called with the level of the frame the last pop returned, after decoding. True: drop that
    /// frame (2 s without an underrun, the frame is quiet, the target is above `min_ms`); the
    /// target has fallen 10 ms.
    pub fn drain_quiet(&mut self, frame_dbfs: f32) -> bool {
        self.drain_below(frame_dbfs, QUIET_DBFS)
    }

    /// [`Jitter::drain_quiet`] with the quiet level given: a frame under `quiet_dbfs` is quiet.
    /// The playout passes [`QUIET_DBFS`], or `PROBE_QUIET_DBFS` while its device records a probe.
    pub fn drain_below(&mut self, frame_dbfs: f32, quiet_dbfs: f32) -> bool {
        if self.since >= DRAIN_AFTER && frame_dbfs < quiet_dbfs && self.target_ms > self.cfg.min_ms
        {
            self.target_ms -= FRAME_MS;
            self.since = 0;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_follows_both_widths() {
        let mut e = Ext::default();
        assert_eq!(e.extend(65_535, 16), 65_535);
        assert_eq!(e.extend(0, 16), 65_536);
        assert_eq!(e.extend(65_535, 16), 65_535);
        let mut t = Ext::default();
        let a = t.extend(u32::MAX, 32);
        assert_eq!(t.extend(479, 32), a + 480);
    }

    #[test]
    fn burst_after_stall_is_trimmed_to_target() {
        let mut j = Jitter::new(JitterConfig::DEFAULT);
        for k in 0..2u32 {
            j.push(k as u16, k * 480, &[1]);
        }
        assert!(matches!(j.pop(), Pop::Frame(_)));
        // 100 ms of frames at once.
        for k in 2..12u32 {
            j.push(k as u16, k * 480, &[k as u8]);
        }
        assert!(j.buffered() * 10 <= i64::from(j.target_ms() + TRIM_SLACK_MS));
        assert_eq!(j.late(), 0);
        // The newest frames survive.
        let mut last = 0;
        while let Pop::Frame(p) = j.pop() {
            last = p[0];
        }
        assert_eq!(last, 11);
    }

    #[test]
    fn far_jump_restarts_and_primes() {
        let mut j = Jitter::new(JitterConfig::DEFAULT);
        j.push(1, 0, &[1]);
        j.push(2, 480, &[2]);
        assert!(matches!(j.pop(), Pop::Frame(_)));
        // A new stream 10 s later: primes again, nothing counted as lost.
        j.push(3, 480_000, &[3]);
        assert!(matches!(j.pop(), Pop::Empty));
        assert_eq!(j.underruns(), 0);
        j.push(4, 480_480, &[4]);
        assert!(matches!(j.pop(), Pop::Frame(&[3])));
    }
}
