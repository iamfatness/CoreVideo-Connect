//! Times one downlink encode (the node's stereo encoder settings) on a voice-like mix, the cost
//! every listener pays per 10 ms tick. `cargo run --release -p connect-server --example encbench`
//! prints p50/p95/mean in microseconds.

use std::time::Instant;

use connect_mixer::FRAME;
use connect_server::media::codec;

fn main() {
    let mut enc = codec::encoder().expect("encoder");
    let mut out = [0u8; codec::MAX_PACKET];
    let mut pcm = [0f32; 2 * FRAME];
    let mut seed = 1u32;
    let mut times = Vec::new();
    for f in 0..6_000usize {
        for (i, s) in pcm.chunks_mut(2).enumerate() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
            let t = (f * FRAME + i) as f32 / 48_000.0;
            let v = 0.2 * (t * 2.0 * std::f32::consts::PI * 180.0).sin()
                + 0.1 * (t * 2.0 * std::f32::consts::PI * 1_250.0).sin()
                + 0.05 * noise;
            s[0] = v;
            s[1] = v * 0.8;
        }
        let t0 = Instant::now();
        let n = codec::encode(&mut enc, &pcm, &mut out);
        let dt = t0.elapsed();
        assert!(n > 0);
        if f >= 1_000 {
            times.push(dt.as_nanos() as f64 / 1_000.0);
        }
    }
    times.sort_by(f64::total_cmp);
    let mean = times.iter().sum::<f64>() / times.len() as f64;
    println!(
        "stereo encode us: p50 {:.1} p95 {:.1} mean {:.1}",
        times[times.len() / 2],
        times[times.len() * 95 / 100],
        mean
    );
}
