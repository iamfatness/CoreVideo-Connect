//! Opus at 48 kHz, 10 ms frames: a mono decoder per transmitting session, a stereo encoder per
//! listener (64 kbit/s, complexity 5, in-band FEC on, DTX off).

use anyhow::{Result, anyhow};
use connect_mixer::FRAME;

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

pub fn encoder() -> Result<opus::Encoder> {
    let mut e =
        opus::Encoder::new(RATE, opus::Channels::Stereo, opus::Application::Voip).map_err(err)?;
    e.set_bitrate(opus::Bitrate::Bits(DOWN_BITRATE))
        .map_err(err)?;
    e.set_complexity(COMPLEXITY).map_err(err)?;
    e.set_inband_fec(true).map_err(err)?;
    e.set_packet_loss_perc(DOWN_LOSS_PERC).map_err(err)?;
    e.set_dtx(false).map_err(err)?;
    Ok(e)
}

pub fn decoder() -> Result<opus::Decoder> {
    opus::Decoder::new(RATE, opus::Channels::Mono).map_err(err)
}

/// One stereo 10 ms frame into `out`; returns the packet length (0 on an encoder error).
pub fn encode(enc: &mut opus::Encoder, pcm: &[f32; 2 * FRAME], out: &mut [u8]) -> usize {
    enc.encode_float(pcm, out).unwrap_or(0)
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
        assert_eq!(e.get_bitrate().unwrap(), opus::Bitrate::Bits(DOWN_BITRATE));
        assert_eq!(e.get_complexity().unwrap(), COMPLEXITY);
        assert!(e.get_inband_fec().unwrap());
        assert!(!e.get_dtx().unwrap());
        let mut out = [0u8; MAX_PACKET];
        assert!(encode(&mut e, &[0.0; 2 * FRAME], &mut out) > 0);
    }
}
