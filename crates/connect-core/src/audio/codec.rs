//! Opus for the client (spec 6): the uplink encoder (mono voice, 10 ms, ~32 kbit/s, in-band FEC
//! on, DTX off) and the downlink decoder (the node's stereo personal mix, 10 ms).

use super::{FRAME, RATE};

/// Uplink bitrate (spec 6, as the web panel and the test client send).
pub const UP_BITRATE: i32 = 32_000;
/// Expected loss the encoder's in-band FEC is tuned for.
pub const UP_LOSS_PERC: i32 = 5;

/// What the uplink encoder is set to, read back from libopus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncoderSettings {
    pub channels: u32,
    pub sample_rate: u32,
    pub bitrate: i32,
    /// Application VOIP.
    pub voip: bool,
    pub inband_fec: bool,
    pub packet_loss_perc: i32,
    pub dtx: bool,
}

/// The uplink encoder: one 10 ms mono frame in, one Opus packet out.
pub struct UpEncoder {
    enc: opus::Encoder,
}

impl Default for UpEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl UpEncoder {
    pub fn new() -> Self {
        let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip)
            .expect("Opus encoder at 48 kHz mono");
        enc.set_bitrate(opus::Bitrate::Bits(UP_BITRATE))
            .expect("Opus bitrate");
        enc.set_inband_fec(true).expect("Opus in-band FEC");
        enc.set_packet_loss_perc(UP_LOSS_PERC)
            .expect("Opus packet loss");
        enc.set_dtx(false).expect("Opus DTX");
        Self { enc }
    }

    /// Encodes one frame into `out`; returns the packet length (0 when libopus refused).
    pub fn encode(&mut self, pcm: &[f32; FRAME], out: &mut [u8]) -> usize {
        self.enc.encode_float(pcm, out).unwrap_or(0)
    }

    pub fn settings(&mut self) -> EncoderSettings {
        let e = &mut self.enc;
        EncoderSettings {
            channels: 1,
            sample_rate: e.get_sample_rate().unwrap_or(0),
            bitrate: match e.get_bitrate() {
                Ok(opus::Bitrate::Bits(b)) => b,
                _ => 0,
            },
            voip: matches!(e.get_application(), Ok(opus::Application::Voip)),
            inband_fec: e.get_inband_fec().unwrap_or(false),
            packet_loss_perc: e.get_packet_loss_perc().unwrap_or(-1),
            dtx: e.get_dtx().unwrap_or(true),
        }
    }
}

/// The downlink decoder: the node's stereo mix, 10 ms per packet.
pub struct DownDecoder {
    dec: opus::Decoder,
}

impl Default for DownDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl DownDecoder {
    pub fn new() -> Self {
        Self {
            dec: opus::Decoder::new(RATE, opus::Channels::Stereo).expect("Opus decoder"),
        }
    }

    /// Decodes one 10 ms stereo frame into `out` (interleaved). `payload` None conceals a lost
    /// frame (PLC); `Some(next)` with `fec` recovers the lost frame from the next packet's
    /// in-band FEC. Returns the frames decoded per channel (480), 0 on a decode error.
    pub fn decode(
        &mut self,
        payload: Option<&[u8]>,
        fec: bool,
        out: &mut [f32; 2 * FRAME],
    ) -> usize {
        let input = payload.unwrap_or(&[]);
        self.dec
            .decode_float(input, out, fec && !input.is_empty())
            .unwrap_or(0)
    }

    /// Back to a fresh decoder (between sessions).
    pub fn reset(&mut self) {
        let _ = self.dec.reset_state();
    }
}
