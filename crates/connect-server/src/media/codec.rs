//! Opus at 48 kHz, 10 ms frames: a mono decoder per transmitting session, a stereo encoder per
//! downlink stream (64 kbit/s, complexity 5, in-band FEC on, DTX off): one per shared mix and one
//! per session for when it mixes alone.
//!
//! The encoder is libopus through `opusic-sys` directly (the `opus` crate hides the state pointer):
//! [`Encoder::copy_from`] copies one encoder's whole state into another, which libopus documents as
//! valid ("position independent and can be freely copied", `opus.h`). A session that leaves a
//! shared mix continues from that mix's encoder, so its decoder sees one continuous stream.

use std::ptr::NonNull;

use anyhow::{Result, anyhow, bail};
use connect_mixer::FRAME;
use opusic_sys as ffi;

use super::jitter::Play;

pub const RATE: u32 = 48_000;
/// Downlink bitrate, bit/s.
pub const DOWN_BITRATE: i32 = 64_000;
pub const COMPLEXITY: i32 = 5;
/// Largest Opus packet.
pub const MAX_PACKET: usize = 1275;
/// Loss the downlink FEC is tuned for, percent.
const DOWN_LOSS_PERC: i32 = 5;

fn err(e: opus::Error) -> anyhow::Error {
    anyhow!("opus: {e}")
}

/// The downlink stereo encoder.
pub struct Encoder {
    ptr: NonNull<ffi::OpusEncoder>,
}

// SAFETY: the state is plain memory owned by this value; libopus keeps no thread affinity.
unsafe impl Send for Encoder {}
// SAFETY: through `&Encoder` the state is only read (`copy_from`'s source).
unsafe impl Sync for Encoder {}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: made by opus_encoder_create, destroyed once.
        unsafe { ffi::opus_encoder_destroy(self.ptr.as_ptr()) }
    }
}

impl Encoder {
    fn ctl_set(&mut self, request: i32, value: i32) -> Result<()> {
        // SAFETY: a valid encoder; every setter used takes one opus_int32.
        let r = unsafe { ffi::opus_encoder_ctl(self.ptr.as_ptr(), request, value) };
        if r != ffi::OPUS_OK {
            bail!("opus_encoder_ctl({request}) = {r}");
        }
        Ok(())
    }

    fn ctl_get(&mut self, request: i32) -> Result<i32> {
        let mut v: i32 = 0;
        // SAFETY: a valid encoder; every getter used writes one opus_int32.
        let r = unsafe { ffi::opus_encoder_ctl(self.ptr.as_ptr(), request, &mut v as *mut i32) };
        if r != ffi::OPUS_OK {
            bail!("opus_encoder_ctl({request}) = {r}");
        }
        Ok(v)
    }

    /// (bitrate, complexity, in-band FEC, packet loss %, DTX) as set.
    pub fn settings(&mut self) -> Result<(i32, i32, bool, i32, bool)> {
        Ok((
            self.ctl_get(ffi::OPUS_GET_BITRATE_REQUEST)?,
            self.ctl_get(ffi::OPUS_GET_COMPLEXITY_REQUEST)?,
            self.ctl_get(ffi::OPUS_GET_INBAND_FEC_REQUEST)? != 0,
            self.ctl_get(ffi::OPUS_GET_PACKET_LOSS_PERC_REQUEST)?,
            self.ctl_get(ffi::OPUS_GET_DTX_REQUEST)? != 0,
        ))
    }

    /// Back to a fresh stream (a reused encoder), settings kept.
    pub fn reset(&mut self) -> Result<()> {
        // SAFETY: a valid encoder; OPUS_RESET_STATE takes no argument.
        let r = unsafe { ffi::opus_encoder_ctl(self.ptr.as_ptr(), ffi::OPUS_RESET_STATE) };
        if r != ffi::OPUS_OK {
            bail!("OPUS_RESET_STATE = {r}");
        }
        Ok(())
    }

    /// Makes this encoder's state an exact copy of `other`'s: its next packet continues `other`'s
    /// stream.
    ///
    /// Valid only while libopus is built without DRED (`opusic-sys` feature `dred`, CMake
    /// `OPUS_DRED`; off here): the plain encoder state is position independent and pointer free
    /// apart from pointers to static tables, so a byte copy is a complete copy. DRED adds model
    /// state that this has not been checked against. `copy_from_continues_the_stream_exactly`
    /// would catch a broken copy.
    pub fn copy_from(&mut self, other: &Encoder) {
        if self.ptr == other.ptr {
            return;
        }
        // SAFETY: both were made by opus_encoder_create for 2 channels, which allocates
        // opus_encoder_get_size(2) bytes; the state holds no pointers into itself.
        unsafe {
            let n = ffi::opus_encoder_get_size(2) as usize;
            std::ptr::copy_nonoverlapping(
                other.ptr.as_ptr() as *const u8,
                self.ptr.as_ptr() as *mut u8,
                n,
            );
        }
    }
}

pub fn encoder() -> Result<Encoder> {
    let mut error = 0;
    // SAFETY: plain constructor; `error` outlives the call.
    let ptr =
        unsafe { ffi::opus_encoder_create(RATE as i32, 2, ffi::OPUS_APPLICATION_VOIP, &mut error) };
    let Some(ptr) = NonNull::new(ptr) else {
        bail!("opus_encoder_create: {error}");
    };
    let mut e = Encoder { ptr };
    e.ctl_set(ffi::OPUS_SET_BITRATE_REQUEST, DOWN_BITRATE)?;
    e.ctl_set(ffi::OPUS_SET_COMPLEXITY_REQUEST, COMPLEXITY)?;
    e.ctl_set(ffi::OPUS_SET_INBAND_FEC_REQUEST, 1)?;
    e.ctl_set(ffi::OPUS_SET_PACKET_LOSS_PERC_REQUEST, DOWN_LOSS_PERC)?;
    e.ctl_set(ffi::OPUS_SET_DTX_REQUEST, 0)?;
    Ok(e)
}

pub fn decoder() -> Result<opus::Decoder> {
    opus::Decoder::new(RATE, opus::Channels::Mono).map_err(err)
}

/// One stereo 10 ms frame into `out`; returns the packet length (0 on an encoder error).
pub fn encode(enc: &mut Encoder, pcm: &[f32; 2 * FRAME], out: &mut [u8]) -> usize {
    let max = out.len().min(i32::MAX as usize) as i32;
    // SAFETY: `pcm` holds FRAME stereo samples; `out` has `max` writable bytes.
    let n = unsafe {
        ffi::opus_encode_float(
            enc.ptr.as_ptr(),
            pcm.as_ptr(),
            FRAME as i32,
            out.as_mut_ptr(),
            max,
        )
    };
    usize::try_from(n).unwrap_or(0)
}

/// What the decoder did this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decoded {
    Packet,
    Fec,
    Plc,
    Silence,
}

/// Runs `play` through `dec` into `pcm` (exactly one 10 ms frame; silence on any error, so a bad
/// packet cannot leave stale audio behind).
pub fn decode(dec: &mut opus::Decoder, play: &Play, pcm: &mut [f32; FRAME]) -> Decoded {
    let (r, kind) = match play {
        Play::Packet(d) => (dec.decode_float(d, pcm, false), Decoded::Packet),
        Play::Fec(d) => (dec.decode_float(d, pcm, true), Decoded::Fec),
        Play::Plc => (dec.decode_float(&[], pcm, false), Decoded::Plc),
        Play::Silence => {
            pcm.fill(0.0);
            return Decoded::Silence;
        }
    };
    match r {
        Ok(n) if n == FRAME => kind,
        Ok(n) => {
            // A shorter packet (2.5 or 5 ms): pad with silence. A longer one (the answer asks for
            // 10 ms; a sender may ignore it) does not fit the buffer and fails below as silence.
            pcm[n.min(FRAME)..].fill(0.0);
            kind
        }
        Err(_) => {
            pcm.fill(0.0);
            Decoded::Silence
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn round_trip_plc_and_fec() {
        let mut up =
            opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
        up.set_inband_fec(true).unwrap();
        up.set_packet_loss_perc(10).unwrap();
        let mut dec = decoder().unwrap();
        let mut pcm = [0f32; FRAME];
        let mut buf = [0u8; MAX_PACKET];
        for f in 0..20 {
            let x: Vec<f32> = (0..FRAME)
                .map(|i| 0.3 * ((f * FRAME + i) as f32 * 0.05).sin())
                .collect();
            let n = up.encode_float(&x, &mut buf).unwrap();
            let p: Arc<[u8]> = Arc::from(&buf[..n]);
            let play = match f {
                10 => Play::Plc,
                11 => Play::Fec(p),
                _ => Play::Packet(p),
            };
            let d = decode(&mut dec, &play, &mut pcm);
            assert_ne!(d, Decoded::Silence, "frame {f}");
            assert!(pcm.iter().all(|s| s.is_finite() && s.abs() <= 1.5));
        }
        assert_eq!(
            decode(&mut dec, &Play::Packet(Arc::from(vec![0xff; 3])), &mut pcm),
            Decoded::Silence
        );
        assert!(pcm.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn encoder_settings() {
        let mut e = encoder().unwrap();
        assert_eq!(
            e.settings().unwrap(),
            (DOWN_BITRATE, COMPLEXITY, true, DOWN_LOSS_PERC, false)
        );
        let mut out = [0u8; MAX_PACKET];
        assert!(encode(&mut e, &[0.0; 2 * FRAME], &mut out) > 0);
    }

    fn frame(f: usize) -> [f32; 2 * FRAME] {
        let mut pcm = [0f32; 2 * FRAME];
        for (i, s) in pcm.chunks_mut(2).enumerate() {
            let t = (f * FRAME + i) as f32;
            s[0] = 0.3 * (t * 0.031).sin() + 0.1 * (t * 0.17).sin();
            s[1] = 0.2 * (t * 0.043).sin();
        }
        pcm
    }

    /// A copied encoder continues the source's stream bit for bit; a fresh one does not.
    #[test]
    fn copy_from_continues_the_stream_exactly() {
        let mut a = encoder().unwrap();
        let mut b = encoder().unwrap();
        let mut fresh = encoder().unwrap();
        let mut pa = [0u8; MAX_PACKET];
        let mut pb = [0u8; MAX_PACKET];
        let mut pf = [0u8; MAX_PACKET];
        for f in 0..50 {
            encode(&mut a, &frame(f), &mut pa);
            // b codes a different stream first.
            encode(&mut b, &frame(f + 1000), &mut pb);
        }
        b.copy_from(&a);
        let mut fresh_differs = false;
        for f in 50..150 {
            let na = encode(&mut a, &frame(f), &mut pa);
            let nb = encode(&mut b, &frame(f), &mut pb);
            let nf = encode(&mut fresh, &frame(f), &mut pf);
            assert!(na > 0);
            assert_eq!(pa[..na], pb[..nb], "frame {f}");
            fresh_differs |= pa[..na] != pf[..nf];
        }
        assert!(
            fresh_differs,
            "the check would catch a state that was not copied"
        );
        assert_eq!(
            b.settings().unwrap(),
            (DOWN_BITRATE, COMPLEXITY, true, DOWN_LOSS_PERC, false)
        );
    }

    /// Speech-like test signal: low-passed noise under a syllable-rate envelope, `on` while true.
    struct Speech {
        seed: u32,
        lp: f32,
        rate: f32,
        phase: f32,
    }

    impl Speech {
        fn new(seed: u32, rate: f32) -> Speech {
            Speech {
                seed,
                lp: 0.0,
                rate,
                phase: 0.0,
            }
        }
        fn next(&mut self) -> f32 {
            self.seed = self
                .seed
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            let noise = (self.seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
            self.lp += 0.15 * (noise - self.lp);
            self.phase += self.rate / RATE as f32;
            let env = (0.5 + 0.5 * (std::f32::consts::TAU * self.phase).sin()).powi(2);
            3.0 * self.lp * env
        }
    }

    fn dbfs(x: f32) -> f32 {
        20.0 * x.max(1e-9).log10()
    }

    /// What a stream switch does to a listener (controller ruling: switch only in silence). A
    /// talker stops; its own mix (everyone else) and the shared mix (everyone, it included) now
    /// carry the same samples, but the shared encoder coded its voice until 200 ms ago. The
    /// talker's decoder moves from its own stream to the shared one at the switch: printed is the
    /// error against staying on its own stream, over the 50 ms after the switch, for a switch
    /// after 0-20 silent ticks of both mixes (the mixer requires `QUIET_TICKS`).
    /// `cargo test -p connect-server --release --lib switch_click -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn switch_click_report() {
        for silent_ticks in [0usize, 2, 3, 5, 10, 20] {
            let mut own = encoder().unwrap();
            let mut shared = encoder().unwrap();
            let mut dec_stay = decoder_stereo();
            let mut dec_switch = decoder_stereo();
            let (mut me, mut them) = (Speech::new(1, 3.7), Speech::new(7, 4.3));
            let switch_at = 100usize;
            let (mut peak_err, mut sum_err, mut n_err, mut peak_sig) = (0f32, 0f64, 0usize, 0f32);
            let mut pkt = [0u8; MAX_PACKET];
            let mut pkt2 = [0u8; MAX_PACKET];
            for f in 0..switch_at + 5 {
                let mut own_pcm = [0f32; 2 * FRAME];
                let mut shared_pcm = [0f32; 2 * FRAME];
                for i in 0..FRAME {
                    let m = if f + 20 < switch_at { me.next() } else { 0.0 };
                    let silent_tail = f + silent_ticks >= switch_at;
                    let o = if silent_tail { 0.0 } else { them.next() };
                    own_pcm[2 * i] = o;
                    own_pcm[2 * i + 1] = o;
                    shared_pcm[2 * i] = o + m;
                    shared_pcm[2 * i + 1] = o + m;
                }
                let n_own = encode(&mut own, &own_pcm, &mut pkt);
                let n_sh = encode(&mut shared, &shared_pcm, &mut pkt2);
                let mut a = [0f32; 2 * FRAME];
                let mut b = [0f32; 2 * FRAME];
                dec_stay.decode_float(&pkt[..n_own], &mut a, false).unwrap();
                let p = if f >= switch_at {
                    &pkt2[..n_sh]
                } else {
                    &pkt[..n_own]
                };
                dec_switch.decode_float(p, &mut b, false).unwrap();
                if f >= switch_at {
                    for (x, y) in a.iter().zip(b.iter()) {
                        peak_err = peak_err.max((x - y).abs());
                        sum_err += ((x - y) * (x - y)) as f64;
                        n_err += 1;
                        peak_sig = peak_sig.max(x.abs());
                    }
                }
            }
            println!(
                "switch after {silent_ticks:>2} silent ticks: error peak {:.1} dBFS, RMS {:.1} dBFS over 50 ms (signal peak {:.1} dBFS)",
                dbfs(peak_err),
                dbfs((sum_err / n_err as f64).sqrt() as f32),
                dbfs(peak_sig)
            );
        }
    }

    fn decoder_stereo() -> opus::Decoder {
        opus::Decoder::new(RATE, opus::Channels::Stereo).unwrap()
    }
}
