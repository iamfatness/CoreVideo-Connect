//! `chirp gen --seconds N out.wav` writes a 48 kHz mono 16-bit probe.
//! `chirp detect [--channel N] in.wav` prints one detected onset (seconds) per line.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::process::ExitCode;

use chirp::{DetectorConfig, SignalParams, detect_onsets, make_probe, wav};

const RATE: u32 = 48_000;
const USAGE: &str = "usage:\n  chirp gen --seconds N out.wav\n  chirp detect [--channel N] in.wav";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("chirp: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let (cmd, rest) = args.split_first().ok_or(USAGE)?;
    match cmd.as_str() {
        "gen" => {
            let [flag, seconds, out] = rest else {
                return Err(USAGE.into());
            };
            if flag != "--seconds" {
                return Err(USAGE.into());
            }
            let seconds: f64 = seconds
                .parse()
                .ok()
                .filter(|s: &f64| s.is_finite() && *s > 0.0)
                .ok_or_else(|| format!("--seconds wants a positive number, got {seconds:?}"))?;
            let (samples, _) = make_probe(&SignalParams::default(), seconds, RATE);
            let file = File::create(out).map_err(|e| format!("{out}: {e}"))?;
            let mut w = BufWriter::new(file);
            wav::write_pcm16_mono(&mut w, &samples, RATE).map_err(|e| format!("{out}: {e}"))?;
            w.flush().map_err(|e| format!("{out}: {e}"))
        }
        "detect" => {
            let (channel, path) = match rest {
                [path] => (None, path),
                [flag, n, path] if flag == "--channel" => {
                    let n: u16 = n
                        .parse()
                        .map_err(|_| format!("--channel wants a channel index, got {n:?}"))?;
                    (Some(n), path)
                }
                _ => return Err(USAGE.into()),
            };
            let file = File::open(path).map_err(|e| format!("{path}: {e}"))?;
            let wav = wav::read(file).map_err(|e| format!("{path}: {e}"))?;
            let channel = match channel {
                Some(c) if c < wav.channels => c,
                Some(c) => {
                    return Err(format!(
                        "{path}: channel {c} out of range (file has {})",
                        wav.channels
                    ));
                }
                None if wav.channels == 1 => 0,
                None => {
                    return Err(format!(
                        "{path}: {} channels; pick one with --channel N",
                        wav.channels
                    ));
                }
            };
            let mono = wav.channel(channel);
            let onsets = detect_onsets(
                &mono,
                &SignalParams::default(),
                &DetectorConfig::default(),
                wav.rate,
            );
            let stdout = std::io::stdout();
            let mut out = stdout.lock();
            for t in onsets {
                writeln!(out, "{t:.6}").map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}
