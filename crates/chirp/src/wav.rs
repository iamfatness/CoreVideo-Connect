//! Minimal RIFF/WAVE reader and writer: 16-bit PCM and 32-bit float, any channel count.

use std::io::{self, Read, Write};

use crate::signal::float_to_pcm16;

/// Decoded WAV contents.
#[derive(Debug, Clone, PartialEq)]
pub struct Wav {
    /// Sample rate in Hz.
    pub rate: u32,
    /// Interleaved channel count.
    pub channels: u16,
    /// Interleaved samples in `[-1, 1]`.
    pub samples: Vec<f32>,
}

impl Wav {
    /// Samples of one channel (`0`-based).
    pub fn channel(&self, index: u16) -> Vec<f32> {
        self.samples
            .iter()
            .skip(usize::from(index))
            .step_by(usize::from(self.channels))
            .copied()
            .collect()
    }
}

/// Why a WAV file could not be read.
#[derive(Debug, thiserror::Error)]
pub enum WavError {
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("not a RIFF/WAVE file")]
    NotWave,
    #[error("missing {0} chunk")]
    MissingChunk(&'static str),
    #[error("unsupported sample format (tag {tag}, {bits} bits); need 16-bit PCM or 32-bit float")]
    Unsupported { tag: u16, bits: u16 },
    #[error("malformed fmt chunk")]
    BadFormat,
}

const TAG_PCM: u16 = 1;
const TAG_FLOAT: u16 = 3;
const TAG_EXTENSIBLE: u16 = 0xFFFE;

/// Writes mono 16-bit PCM.
pub fn write_pcm16_mono(mut w: impl Write, samples: &[f32], rate: u32) -> io::Result<()> {
    let data_len = u32::try_from(samples.len() * 2)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too long for WAV"))?;
    w.write_all(b"RIFF")?;
    w.write_all(&(36 + data_len).to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&TAG_PCM.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?; // channels
    w.write_all(&rate.to_le_bytes())?;
    w.write_all(&(rate * 2).to_le_bytes())?; // byte rate
    w.write_all(&2u16.to_le_bytes())?; // block align
    w.write_all(&16u16.to_le_bytes())?; // bits
    w.write_all(b"data")?;
    w.write_all(&data_len.to_le_bytes())?;
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        bytes.extend_from_slice(&float_to_pcm16(s).to_le_bytes());
    }
    w.write_all(&bytes)
}

/// Reads a whole WAV file.
pub fn read(mut r: impl Read) -> Result<Wav, WavError> {
    let mut bytes = Vec::new();
    r.read_to_end(&mut bytes)?;
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(WavError::NotWave);
    }
    let le16 = |b: &[u8]| u16::from_le_bytes([b[0], b[1]]);
    let le32 = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);

    let mut fmt: Option<(u16, u16, u32, u16)> = None; // tag, channels, rate, bits
    let mut data: Option<&[u8]> = None;
    let mut pos = 12;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = le32(&bytes[pos + 4..]) as usize;
        let body_start = pos + 8;
        // A truncated final data chunk (a recorder killed mid-write) still yields what exists.
        let body = &bytes[body_start..(body_start + len).min(bytes.len())];
        match id {
            b"fmt " => {
                if body.len() < 16 {
                    return Err(WavError::BadFormat);
                }
                let mut tag = le16(body);
                let bits = le16(&body[14..]);
                if tag == TAG_EXTENSIBLE {
                    if body.len() < 26 {
                        return Err(WavError::BadFormat);
                    }
                    tag = le16(&body[24..]); // first two bytes of the sub-format GUID
                }
                fmt = Some((tag, le16(&body[2..]), le32(&body[4..]), bits));
            }
            b"data" => data = Some(body),
            _ => {}
        }
        pos = body_start + len + (len & 1); // chunks are word-aligned
    }
    let (tag, channels, rate, bits) = fmt.ok_or(WavError::MissingChunk("fmt"))?;
    let data = data.ok_or(WavError::MissingChunk("data"))?;
    if channels == 0 || rate == 0 {
        return Err(WavError::BadFormat);
    }
    let samples = match (tag, bits) {
        (TAG_PCM, 16) => data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&b| f32::from(i16::from_le_bytes(b)) / 32768.0)
            .collect(),
        (TAG_FLOAT, 32) => data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&b| f32::from_le_bytes(b))
            .collect(),
        _ => return Err(WavError::Unsupported { tag, bits }),
    };
    Ok(Wav {
        rate,
        channels,
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm16_roundtrip() {
        let samples = [0.0, 0.5, -0.5, 1.0, -1.0, 0.25];
        let mut buf = Vec::new();
        write_pcm16_mono(&mut buf, &samples, 48_000).unwrap();
        assert_eq!(buf.len(), 44 + samples.len() * 2);
        let wav = read(buf.as_slice()).unwrap();
        assert_eq!((wav.rate, wav.channels), (48_000, 1));
        for (a, b) in wav.samples.iter().zip(&samples) {
            assert!((a - b).abs() < 1.0 / 16_000.0, "{a} vs {b}");
        }
    }

    #[test]
    fn rejects_non_wave() {
        assert!(matches!(read(&b"hello world!"[..]), Err(WavError::NotWave)));
    }

    #[test]
    fn float_stereo_channel_split() {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"RIFF\0\0\0\0WAVEfmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&TAG_FLOAT.to_le_bytes());
        buf.extend_from_slice(&2u16.to_le_bytes());
        buf.extend_from_slice(&48_000u32.to_le_bytes());
        buf.extend_from_slice(&(48_000u32 * 8).to_le_bytes());
        buf.extend_from_slice(&8u16.to_le_bytes());
        buf.extend_from_slice(&32u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&16u32.to_le_bytes());
        for v in [0.1f32, -0.1, 0.2, -0.2] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        let wav = read(buf.as_slice()).unwrap();
        assert_eq!(wav.channel(0), vec![0.1, 0.2]);
        assert_eq!(wav.channel(1), vec![-0.1, -0.2]);
    }
}
