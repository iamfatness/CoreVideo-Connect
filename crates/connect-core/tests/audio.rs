//! connect-core audio path (plan Task 1): uplink encoder settings, the client jitter buffer, ear
//! fold, key tones, sidetone, the C audio ABI at odd device frame counts, allocation-free IO
//! callbacks, and the software device playing a probe through the playout path.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::f64::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chirp::{DetectorConfig, SignalParams, make_probe};
use connect_core::audio::{
    AudioPipe, CC_ROUTE_HEADSET, CC_ROUTE_SPEAKER, CcAudio, Ear, EarFold, FRAME, Jitter,
    JitterConfig, PROBE_QUIET_DBFS, Pop, QUIET_DBFS, RATE, SoftDevice, Tones, UpEncoder,
    cc_audio_capture, cc_audio_render, cc_audio_set_latency, cc_audio_set_route,
};

// ---------------------------------------------------------------------------------------------
// Counting allocator: counts allocations made on a thread while that thread has counting on.

struct Counting;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<u64> = const { Cell::new(0) };
}

fn note_alloc() {
    let on = COUNTING.try_with(Cell::get).unwrap_or(false);
    if on {
        let _ = COUNT.try_with(|c| c.set(c.get() + 1));
    }
}

// SAFETY: forwards every call to the system allocator unchanged; only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note_alloc();
        // SAFETY: same contract as the caller's.
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note_alloc();
        // SAFETY: same contract as the caller's.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note_alloc();
        // SAFETY: same contract as the caller's.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: same contract as the caller's.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// Allocations made on this thread while `f` runs.
fn allocations_in(f: impl FnOnce()) -> u64 {
    COUNT.with(|c| c.set(0));
    COUNTING.with(|c| c.set(true));
    f();
    COUNTING.with(|c| c.set(false));
    COUNT.with(Cell::get)
}

// ---------------------------------------------------------------------------------------------
// Helpers

fn rms(x: &[f32]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&v| f64::from(v) * f64::from(v)).sum::<f64>() / x.len() as f64).sqrt()
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}

fn left(lr: &[f32]) -> Vec<f32> {
    lr.iter().step_by(2).copied().collect()
}

fn right(lr: &[f32]) -> Vec<f32> {
    lr.iter().skip(1).step_by(2).copied().collect()
}

/// Frequency of a steady tone from its interpolated upward zero crossings.
fn tone_hz(x: &[f32]) -> f64 {
    let mut crossings = Vec::new();
    for i in 1..x.len() {
        let (a, b) = (f64::from(x[i - 1]), f64::from(x[i]));
        if a < 0.0 && b >= 0.0 {
            crossings.push((i - 1) as f64 + a / (a - b));
        }
    }
    assert!(crossings.len() > 10, "no tone");
    let span = crossings[crossings.len() - 1] - crossings[0];
    (crossings.len() - 1) as f64 * f64::from(RATE) / span
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0f32, |m, v| m.max(v.abs()))
}

fn at(s: f64) -> usize {
    (s * f64::from(RATE)).round() as usize
}

/// The node's downlink encoder: stereo, 10 ms, 64 kbit/s.
fn down_encoder() -> opus::Encoder {
    let mut e = opus::Encoder::new(RATE, opus::Channels::Stereo, opus::Application::Audio).unwrap();
    e.set_bitrate(opus::Bitrate::Bits(64_000)).unwrap();
    e
}

fn encode_stereo(e: &mut opus::Encoder, mono: &[f32]) -> Vec<u8> {
    assert_eq!(mono.len(), FRAME);
    let mut lr = [0.0f32; 2 * FRAME];
    for (i, &v) in mono.iter().enumerate() {
        lr[2 * i] = v;
        lr[2 * i + 1] = v;
    }
    let mut out = vec![0u8; 1500];
    let n = e.encode_float(&lr, &mut out).unwrap();
    out.truncate(n);
    out
}

/// A thread that parks until told to stop (a stand-in for the uplink and playout threads).
struct Parked {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Parked {
    fn new() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let handle = std::thread::spawn(move || {
            while !s.load(Ordering::SeqCst) {
                std::thread::park();
            }
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }
    fn thread(&self) -> std::thread::Thread {
        self.handle.as_ref().unwrap().thread().clone()
    }
}

impl Drop for Parked {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            h.thread().unpark();
            let _ = h.join();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Encoder

#[test]
fn encoder_settings_match_spec() {
    let mut enc = UpEncoder::new();
    let s = enc.settings();
    assert_eq!(s.channels, 1);
    assert_eq!(s.sample_rate, 48_000);
    assert_eq!(s.bitrate, 32_000);
    assert!(s.voip, "application VOIP");
    assert!(s.inband_fec, "in-band FEC on");
    assert_eq!(s.packet_loss_perc, 5);
    assert!(!s.dtx, "DTX off");

    let (probe, _) = make_probe(&SignalParams::default(), 1.0, RATE);
    let mut out = [0u8; 1500];
    let mut packets = 0;
    for pcm in probe.as_chunks::<FRAME>().0 {
        let n = enc.encode(pcm, &mut out);
        assert!(n > 0);
        assert_eq!(
            opus::packet::get_samples_per_frame(&out[..n], RATE).unwrap(),
            480
        );
        assert_eq!(
            opus::packet::get_nb_channels(&out[..n]).unwrap(),
            opus::Channels::Mono
        );
        packets += 1;
    }
    assert_eq!(packets, 100);
}

// ---------------------------------------------------------------------------------------------
// Jitter buffer

fn frame_payload(k: u8) -> [u8; 3] {
    [0xF8, k, k]
}

#[test]
fn jitter_starts_at_min_and_grows_on_underrun() {
    assert_eq!(Jitter::new(JitterConfig::WIRED).target_ms(), 10);
    assert_eq!(
        JitterConfig::WIRED,
        JitterConfig {
            min_ms: 10,
            max_ms: 60
        }
    );
    assert_eq!(
        JitterConfig::DEFAULT,
        JitterConfig {
            min_ms: 20,
            max_ms: 60
        }
    );

    let mut j = Jitter::new(JitterConfig::DEFAULT);
    assert_eq!(j.target_ms(), 20);
    // Nothing received yet: waiting, not an underrun.
    assert!(matches!(j.pop(), Pop::Empty));
    assert_eq!((j.target_ms(), j.underruns()), (20, 0));

    // Two frames prime 20 ms; both play.
    j.push(100, 4800, &frame_payload(0));
    j.push(101, 4800 + 480, &frame_payload(1));
    assert!(matches!(j.pop(), Pop::Frame(p) if p == frame_payload(0)));
    assert!(matches!(j.pop(), Pop::Frame(p) if p == frame_payload(1)));

    assert!(matches!(j.pop(), Pop::Empty));
    assert_eq!((j.target_ms(), j.underruns()), (30, 1));
    for _ in 0..3 {
        assert!(matches!(j.pop(), Pop::Empty));
    }
    assert_eq!((j.target_ms(), j.underruns()), (60, 4));
    assert!(matches!(j.pop(), Pop::Empty));
    assert_eq!(j.target_ms(), 60, "never above max_ms");

    // The late frame still plays (the underruns added depth, they did not skip it).
    j.push(102, 4800 + 960, &frame_payload(2));
    assert!(matches!(j.pop(), Pop::Frame(p) if p == frame_payload(2)));
}

/// Jitter at `target` 40 from DEFAULT: primed, played, then two underruns.
fn jitter_at_40() -> (Jitter, u16, u32) {
    let mut j = Jitter::new(JitterConfig::DEFAULT);
    let (mut seq, mut ts) = (7u16, 123_456u32);
    for _ in 0..2 {
        j.push(seq, ts, &frame_payload(1));
        seq = seq.wrapping_add(1);
        ts = ts.wrapping_add(480);
    }
    assert!(matches!(j.pop(), Pop::Frame(_)));
    assert!(matches!(j.pop(), Pop::Frame(_)));
    assert!(matches!(j.pop(), Pop::Empty));
    assert!(matches!(j.pop(), Pop::Empty));
    assert_eq!(j.target_ms(), 40);
    (j, seq, ts)
}

/// Pushes and plays `n` frames at `dbfs`; returns how many the jitter dropped.
fn play(j: &mut Jitter, seq: &mut u16, ts: &mut u32, n: usize, dbfs: f32) -> usize {
    let mut dropped = 0;
    for _ in 0..n {
        j.push(*seq, *ts, &frame_payload(2));
        *seq = seq.wrapping_add(1);
        *ts = ts.wrapping_add(480);
        assert!(matches!(j.pop(), Pop::Frame(_)));
        if j.drain_quiet(dbfs) {
            dropped += 1;
        }
    }
    dropped
}

#[test]
fn jitter_drains_only_quiet_frames() {
    let (mut j, mut seq, mut ts) = jitter_at_40();
    // Quiet frames within 2 s of the underrun never drain.
    assert_eq!(play(&mut j, &mut seq, &mut ts, 150, -70.0), 0);
    assert_eq!(j.target_ms(), 40);
    // Loud frames never drain, however long.
    assert_eq!(play(&mut j, &mut seq, &mut ts, 300, -20.0), 0);
    assert_eq!(j.target_ms(), 40, "depth stays while frames are loud");
    // The first frame under -50 dBFS after 2 s is dropped; the target falls one frame.
    assert_eq!(play(&mut j, &mut seq, &mut ts, 1, -49.0), 0);
    assert_eq!(play(&mut j, &mut seq, &mut ts, 1, -51.0), 1);
    assert_eq!(j.target_ms(), 30);
    // The next drain waits another 2 s.
    assert_eq!(play(&mut j, &mut seq, &mut ts, 199, -70.0), 0);
    assert_eq!(play(&mut j, &mut seq, &mut ts, 1, -70.0), 1);
    assert_eq!(j.target_ms(), 20);
    // Never below min_ms.
    assert_eq!(play(&mut j, &mut seq, &mut ts, 1000, -70.0), 0);
    assert_eq!(j.target_ms(), 20);

    // WIRED drains to 10 and stops there.
    let mut w = Jitter::new(JitterConfig::WIRED);
    let (mut seq, mut ts) = (1u16, 0u32);
    w.push(seq, ts, &frame_payload(0));
    assert!(matches!(w.pop(), Pop::Frame(_)));
    assert!(matches!(w.pop(), Pop::Empty));
    assert_eq!(w.target_ms(), 20);
    seq += 1;
    ts += 480;
    assert_eq!(play(&mut w, &mut seq, &mut ts, 200, -70.0), 1);
    assert_eq!(w.target_ms(), 10);
    assert_eq!(play(&mut w, &mut seq, &mut ts, 1000, -70.0), 0);
    assert_eq!(w.target_ms(), 10);
}

/// Task 12 review I1: a probe listener drains at the probe's quiet level (-40 dBFS, between the
/// probe's -45 dBFS bed and its -12 dBFS bursts); everything else keeps -50 dBFS.
#[test]
fn jitter_drains_below_a_given_level() {
    assert_eq!(QUIET_DBFS, -50.0);
    let p = SignalParams::default();
    assert_eq!(f64::from(PROBE_QUIET_DBFS), p.bed_dbfs + 5.0);
    assert!(f64::from(PROBE_QUIET_DBFS) < p.burst_dbfs - 20.0);

    let (mut j, mut seq, mut ts) = jitter_at_40();
    assert_eq!(play(&mut j, &mut seq, &mut ts, 200, -45.0), 0);
    assert_eq!(j.target_ms(), 40, "a -45 dBFS frame is not quiet at -50");
    j.push(seq, ts, &frame_payload(2));
    assert!(matches!(j.pop(), Pop::Frame(_)));
    assert!(!j.drain_below(-39.0, PROBE_QUIET_DBFS));
    assert!(j.drain_below(-45.0, PROBE_QUIET_DBFS));
    assert_eq!(j.target_ms(), 30);
}

#[test]
fn jitter_skips_padding_sequence_numbers() {
    let mut j = Jitter::new(JitterConfig::DEFAULT);
    j.push(10, 9_600, &frame_payload(10));
    // A padding-only packet takes a sequence number but carries no audio.
    j.push(11, 9_600, &[]);
    j.push(12, 9_600 + 480, &frame_payload(12));
    assert!(matches!(j.pop(), Pop::Frame(p) if p == frame_payload(10)));
    assert!(matches!(j.pop(), Pop::Frame(p) if p == frame_payload(12)));

    // Padding taken by the node before it reaches the buffer: the missing number is skipped too.
    let mut j = Jitter::new(JitterConfig::DEFAULT);
    j.push(10, 9_600, &frame_payload(10));
    j.push(12, 9_600 + 480, &frame_payload(12));
    assert!(matches!(j.pop(), Pop::Frame(p) if p == frame_payload(10)));
    assert!(matches!(j.pop(), Pop::Frame(p) if p == frame_payload(12)));
    assert_eq!(j.underruns(), 0);
}

#[test]
fn jitter_reports_lost_with_next_for_fec() {
    let mut j = Jitter::new(JitterConfig::DEFAULT);
    j.push(10, 48_000, &frame_payload(10));
    j.push(12, 48_000 + 960, &frame_payload(12));
    assert!(matches!(j.pop(), Pop::Frame(p) if p == frame_payload(10)));
    assert!(matches!(j.pop(), Pop::Lost { next: Some(p) } if p == frame_payload(12)));
    assert!(matches!(j.pop(), Pop::Frame(p) if p == frame_payload(12)));

    // Two lost in a row: the first has no next frame for FEC.
    let mut j = Jitter::new(JitterConfig::DEFAULT);
    j.push(10, 48_000, &frame_payload(10));
    j.push(13, 48_000 + 1_440, &frame_payload(13));
    assert!(matches!(j.pop(), Pop::Frame(_)));
    assert!(matches!(j.pop(), Pop::Lost { next: None }));
    assert!(matches!(j.pop(), Pop::Lost { next: Some(p) } if p == frame_payload(13)));
    assert!(matches!(j.pop(), Pop::Frame(p) if p == frame_payload(13)));
}

#[test]
fn jitter_survives_seq_and_timestamp_wrap() {
    let mut j = Jitter::new(JitterConfig::DEFAULT);
    let seqs = [65_534u16, 65_535, 0, 1];
    let mut ts = u32::MAX - 959;
    for (k, &s) in seqs.iter().enumerate() {
        j.push(s, ts, &frame_payload(k as u8));
        ts = ts.wrapping_add(480);
    }
    for k in 0..4u8 {
        match j.pop() {
            Pop::Frame(p) => assert_eq!(p, frame_payload(k)),
            Pop::Lost { .. } => panic!("frame {k} reported lost across the wrap"),
            Pop::Empty => panic!("frame {k} missing across the wrap"),
        }
    }
    // Out of order across the wrap: still in order out.
    let mut j = Jitter::new(JitterConfig::DEFAULT);
    let ts0 = u32::MAX - 479;
    j.push(65_535, ts0, &frame_payload(0));
    j.push(1, ts0.wrapping_add(960), &frame_payload(2));
    j.push(0, ts0.wrapping_add(480), &frame_payload(1));
    for k in 0..3u8 {
        assert!(matches!(j.pop(), Pop::Frame(p) if p == frame_payload(k)));
    }
}

// ---------------------------------------------------------------------------------------------
// Ear fold and tones

#[test]
fn ear_left_folds_mono_into_left() {
    let frames = 4 * FRAME;
    let input: Vec<f32> = (0..frames).flat_map(|_| [0.5f32, 0.1]).collect();

    let check = |ear: Ear, want: (f32, f32)| {
        let mut fold = EarFold::new();
        fold.set(ear);
        let mut buf = input.clone();
        fold.apply(&mut buf);
        // Linear over exactly 480 samples: sample i (0-based) is (i + 1) / 480 of the way.
        for i in 0..FRAME {
            let t = (i + 1) as f32 / FRAME as f32;
            let (l, r) = (buf[2 * i], buf[2 * i + 1]);
            assert!(
                (l - (0.5 + (want.0 - 0.5) * t)).abs() < 1e-5,
                "{ear:?} L at {i}: {l}"
            );
            assert!(
                (r - (0.1 + (want.1 - 0.1) * t)).abs() < 1e-5,
                "{ear:?} R at {i}: {r}"
            );
        }
        for i in FRAME..frames {
            assert!((buf[2 * i] - want.0).abs() < 1e-6);
            assert!((buf[2 * i + 1] - want.1).abs() < 1e-6);
        }
    };
    check(Ear::Left, (0.3, 0.0));
    check(Ear::Right, (0.0, 0.3));
    check(Ear::Both, (0.5, 0.1));

    // Both is the identity, bit for bit, and a ramp started mid-buffer continues in the next one.
    let mut fold = EarFold::new();
    let mut buf = input.clone();
    fold.apply(&mut buf);
    assert_eq!(buf, input);
    fold.set(Ear::Left);
    let mut a = input[..2 * 100].to_vec();
    fold.apply(&mut a);
    let mut b = input[..2 * 400].to_vec();
    fold.apply(&mut b);
    let t = 400.0 / FRAME as f32;
    assert!((b[2 * 299] - (0.5 + (0.3 - 0.5) * t)).abs() < 1e-5);
}

#[test]
fn tones_match_web() {
    // Ring (web/src/ui/ring.ts): 1046.5 Hz at 0 s and 1318.5 Hz at 0.18 s, 0.14 s each, peak
    // 0.18, 10 ms linear ramps, every 2 s.
    let mut t = Tones::new();
    t.ring(true);
    let mut lr = vec![0.0f32; 2 * at(4.5)];
    for chunk in lr.chunks_mut(2 * FRAME) {
        t.mix(chunk);
    }
    let l = left(&lr);
    assert_eq!(l, right(&lr), "tones are centred before the ear fold");
    for base in [0.0, 2.0, 4.0] {
        let seg = |a: f64, b: f64| &l[at(base + a)..at(base + b)];
        assert!((tone_hz(seg(0.0, 0.14)) - 1046.5).abs() < 0.5);
        assert!((tone_hz(seg(0.18, 0.32)) - 1318.5).abs() < 0.5);
        assert!((peak(seg(0.01, 0.13)) - 0.18).abs() < 0.002);
        assert!((peak(seg(0.19, 0.31)) - 0.18).abs() < 0.002);
        // 10 ms ramps: under half the peak in the first 5 ms, silent between and after.
        assert!(peak(seg(0.0, 0.005)) <= 0.09 + 1e-4);
        assert!(peak(seg(0.135, 0.14)) <= 0.09 + 1e-4);
        assert_eq!(peak(seg(0.1405, 0.18)), 0.0);
        if base < 4.0 {
            assert_eq!(peak(seg(0.3205, 2.0)), 0.0);
        }
    }
    // Ring off: the current burst ends, no more.
    t.ring(false);
    let mut tail = vec![0.0f32; 2 * at(2.5)];
    for chunk in tail.chunks_mut(2 * FRAME) {
        t.mix(chunk);
    }
    assert_eq!(peak(&tail[2 * at(0.5)..]), 0.0);

    // Call signal (web/src/ui/signal.ts): three 1760 Hz beeps, 0.07 s, gaps 0.06 s, peak 0.16,
    // 8 ms linear ramps, once per signal.
    let mut t = Tones::new();
    t.signal();
    let mut lr = vec![0.0f32; 2 * at(1.0)];
    for chunk in lr.chunks_mut(2 * 256) {
        t.mix(chunk);
    }
    let l = left(&lr);
    for k in 0..3 {
        let s = k as f64 * 0.13;
        let seg = |a: f64, b: f64| &l[at(s + a)..at(s + b)];
        assert!((tone_hz(seg(0.0, 0.07)) - 1760.0).abs() < 0.5);
        assert!((peak(seg(0.008, 0.062)) - 0.16).abs() < 0.002);
        assert!(peak(seg(0.0, 0.004)) <= 0.08 + 1e-4);
        assert_eq!(peak(seg(0.0705, 0.13)), 0.0);
    }
    assert_eq!(peak(&l[at(0.3305)..]), 0.0);

    // Through the playout path the tones follow the Comms ear: Left puts them in the left ear only.
    let (mut pipe, cap, ren) = AudioPipe::new(JitterConfig::DEFAULT);
    let mut cc = CcAudio::new(cap, ren);
    let a: *mut CcAudio = &mut *cc;
    pipe.set_ear(Ear::Left);
    pipe.ring(true);
    let mut enc = down_encoder();
    let silence = [0.0f32; FRAME];
    let mut out = vec![0.0f32; 2 * 240];
    let mut rendered = Vec::new();
    for k in 0..60u32 {
        let p = encode_stereo(&mut enc, &silence);
        pipe.push_packet(k as u16, k * 480, &p);
        pipe.fill();
        for _ in 0..2 {
            // SAFETY: `a` points at the live CcAudio; this thread is its only caller.
            unsafe { cc_audio_render(a, out.as_mut_ptr(), 240, 0) };
            rendered.extend_from_slice(&out);
            pipe.fill();
        }
    }
    let l = left(&rendered);
    let r = right(&rendered);
    // The fold ramp takes the first 10 ms the playout produced; after it the ring is in the
    // left ear only.
    let first = l.iter().position(|v| *v != 0.0).expect("ring rendered");
    assert!(
        peak(&l[first + FRAME..]) > 0.15,
        "ring audible in the left ear"
    );
    assert_eq!(peak(&r[first + FRAME..]), 0.0, "right ear silent");
}

// ---------------------------------------------------------------------------------------------
// Device ends through the C ABI

#[test]
fn sidetone_only_on_headset_routes() {
    let (mut pipe, cap, ren) = AudioPipe::new(JitterConfig::DEFAULT);
    let mut cc = CcAudio::new(cap, ren);
    let a: *mut CcAudio = &mut *cc;
    pipe.set_sidetone_db(Some(-12.0));
    let mic: Vec<f32> = (0..240)
        .map(|i| (0.5 * (TAU * 1000.0 * i as f64 / f64::from(RATE)).sin()) as f32)
        .collect();
    let mut out = vec![0.0f32; 2 * 240];

    for route in [CC_ROUTE_SPEAKER, 2 /* Bluetooth */] {
        // SAFETY: `a` points at the live CcAudio; this thread is its only caller.
        unsafe {
            cc_audio_set_route(a, route);
            cc_audio_capture(a, mic.as_ptr(), 240, 0);
            cc_audio_render(a, out.as_mut_ptr(), 240, 0);
        }
        assert_eq!(peak(&out), 0.0, "route {route}: no sidetone");
    }

    // SAFETY: as above.
    unsafe {
        cc_audio_set_route(a, CC_ROUTE_HEADSET);
        cc_audio_capture(a, mic.as_ptr(), 240, 0);
        cc_audio_render(a, out.as_mut_ptr(), 240, 0);
    }
    for ch in [left(&out), right(&out)] {
        let gain = db(rms(&ch) / rms(&mic));
        assert!((gain + 12.0).abs() <= 0.1, "sidetone at {gain:.2} dB");
    }
    // The same samples, within the one callback.
    for i in 0..240 {
        let want = mic[i] * 10f32.powf(-12.0 / 20.0);
        assert!((out[2 * i] - want).abs() < 1e-6);
    }

    // Off is off.
    pipe.set_sidetone_db(None);
    // SAFETY: as above.
    unsafe {
        cc_audio_capture(a, mic.as_ptr(), 240, 0);
        cc_audio_render(a, out.as_mut_ptr(), 240, 0);
    }
    assert_eq!(peak(&out), 0.0);
}

/// One run of [`odd_frame_counts_capture_and_render`] at `n` frames per IO callback.
fn odd_run(n: usize) {
    let (mut pipe, cap, ren) = AudioPipe::new(JitterConfig::DEFAULT);
    let mut cc = CcAudio::new(cap, ren);
    let a: *mut CcAudio = &mut *cc;
    // SAFETY: `a` points at the live CcAudio; this thread is its only caller.
    unsafe {
        cc_audio_set_route(a, CC_ROUTE_SPEAKER);
        cc_audio_set_latency(a, 1_000_000, 2_000_000, 5_000_000);
    }
    let lat = pipe.latency();
    assert_eq!(
        (lat.input_ns, lat.output_ns, lat.io_buffer_ns),
        (1_000_000, 2_000_000, 5_000_000)
    );

    // Downlink: a 220 Hz sine at 0.3 from the node, one packet per 10 ms of device time, its RTP
    // sequence number and time wrapping on the way.
    const HZ: f64 = 220.0;
    const AMP: f64 = 0.3;
    let mut enc = down_encoder();
    let (mut seq, mut ts) = (65_000u16, u32::MAX - 480 * 300);
    let mut src_pos = 0usize;
    let mut next_pkt = 0usize;

    let host0 = 5_000_000_000u64;
    let host = |sample: usize| host0 + (sample as u64 * 1_000_000_000) / u64::from(RATE);
    let total = 10 * RATE as usize;
    let warm = 2 * RATE as usize;

    let mut mic = vec![0.0f32; n];
    let mut out = vec![0.0f32; 2 * n];
    let mut heard = Vec::with_capacity(total + n);
    let mut uplink_next = 0usize; // sample counter of the next captured frame
    let mut underruns_at_warm = None;

    let mut t = 0usize;
    while t < total {
        // The node's packets that exist by now.
        while next_pkt <= t {
            let pcm: Vec<f32> = (0..FRAME)
                .map(|i| (AMP * (TAU * HZ * (src_pos + i) as f64 / f64::from(RATE)).sin()) as f32)
                .collect();
            src_pos += FRAME;
            let p = encode_stereo(&mut enc, &pcm);
            pipe.push_packet(seq, ts, &p);
            seq = seq.wrapping_add(1);
            ts = ts.wrapping_add(480);
            next_pkt += FRAME;
            pipe.fill();
        }
        if underruns_at_warm.is_none() && t >= warm {
            underruns_at_warm = Some(pipe.stats().render_underruns);
        }
        // One IO cycle: capture a sample counter, render.
        for (i, m) in mic.iter_mut().enumerate() {
            *m = ((t + i) % 1_000_000) as f32;
        }
        // SAFETY: as above; the buffers hold `n` and `2 * n` samples.
        unsafe {
            cc_audio_capture(a, mic.as_ptr(), n as u32, host(t));
            cc_audio_render(a, out.as_mut_ptr(), n as u32, host(t));
        }
        heard.extend_from_slice(&left(&out));
        // The uplink thread: exactly 480 samples per frame, no gap, no repeat.
        while let Some(f) = pipe.take_frame() {
            for (i, &v) in f.pcm.iter().enumerate() {
                assert_eq!(
                    v,
                    ((uplink_next + i) % 1_000_000) as f32,
                    "n={n} frame at {uplink_next}"
                );
            }
            // The first sample's time, to the nanosecond (two integer divisions may round apart).
            assert!(
                f.host_ns.abs_diff(host(uplink_next)) <= 1,
                "n={n} frame time {} at {uplink_next}, want {}",
                f.host_ns,
                host(uplink_next)
            );
            uplink_next += FRAME;
        }
        // The playout thread, woken by the render callback.
        pipe.fill();
        t += n;
    }
    assert!(
        uplink_next + FRAME > total,
        "n={n}: uplink stopped at {uplink_next}"
    );

    let stats = pipe.stats();
    assert_eq!(
        stats.render_underruns,
        underruns_at_warm.unwrap(),
        "n={n}: render underruns after warm-up"
    );
    // Continuous after warm-up: no step above a few times the source's own largest step, and the
    // level of every 10 ms within 1 dB of the source's.
    let max_step = AMP * TAU * HZ / f64::from(RATE);
    let after = &heard[warm..total];
    let worst = after
        .windows(2)
        .map(|w| f64::from((w[1] - w[0]).abs()))
        .fold(0.0, f64::max);
    assert!(
        worst < 3.0 * max_step,
        "n={n}: discontinuity {worst:.4} (source step {max_step:.4})"
    );
    let want = db(AMP / 2f64.sqrt());
    for (k, block) in after.as_chunks::<FRAME>().0.iter().enumerate() {
        let got = db(rms(block));
        assert!(
            (got - want).abs() < 1.0,
            "n={n}: block {k} at {got:.2} dB, want {want:.2}"
        );
    }
    println!(
        "n={n}: jitter target {} ms, jitter underruns {}, render underruns {} (all before warm-up)",
        stats.jitter_target_ms, stats.jitter_underruns, stats.render_underruns
    );
}

#[test]
fn odd_frame_counts_capture_and_render() {
    for n in [256, 1024, 441] {
        odd_run(n);
    }
}

#[test]
fn one_large_callback_does_not_deepen_the_ring_for_good() {
    let (mut pipe, cap, ren) = AudioPipe::new(JitterConfig::DEFAULT);
    let mut cc = CcAudio::new(cap, ren);
    let a: *mut CcAudio = &mut *cc;
    let mut enc = down_encoder();
    let tone: Vec<f32> = (0..FRAME)
        .map(|i| (0.2 * (TAU * 440.0 * i as f64 / f64::from(RATE)).sin()) as f32)
        .collect();
    let packet = encode_stereo(&mut enc, &tone);
    let mut out = vec![0.0f32; 2 * 4096];
    let (mut t, mut next_pkt, mut k) = (0usize, 0usize, 0u32);
    // Device time advances by each callback; the node's packets arrive on their 10 ms grid.
    let mut cycle =
        |n: usize, t: &mut usize, next_pkt: &mut usize, k: &mut u32, pipe: &mut AudioPipe| {
            while *next_pkt <= *t {
                pipe.push_packet(*k as u16, *k * 480, &packet);
                *k += 1;
                *next_pkt += FRAME;
                pipe.fill();
            }
            // SAFETY: `a` points at the live CcAudio; `out` holds 2 * 4096 samples.
            unsafe { cc_audio_render(a, out.as_mut_ptr(), n as u32, 0) };
            pipe.fill();
            *t += n;
        };
    for _ in 0..200 {
        cycle(240, &mut t, &mut next_pkt, &mut k, &mut pipe);
    }
    let before = pipe.queued_frames();
    // One 85 ms callback (a route change or a stall)...
    cycle(4096, &mut t, &mut next_pkt, &mut k, &mut pipe);
    assert!(
        pipe.queued_frames() >= 4096,
        "covers the large callback while it lasts"
    );
    // ...then 3 s of 5 ms callbacks: the ring settles back to one period.
    for _ in 0..600 {
        cycle(240, &mut t, &mut next_pkt, &mut k, &mut pipe);
    }
    let after = pipe.queued_frames();
    println!(
        "queued after fill: {before} frames before, {after} frames 3 s after one 4096-frame callback"
    );
    assert!(after < 240 + FRAME, "ring still {after} frames deep");
}

#[test]
fn render_callback_never_allocates() {
    let uplink = Parked::new();
    let playout = Parked::new();
    let (mut pipe, cap, ren) = AudioPipe::new(JitterConfig::DEFAULT);
    pipe.register_uplink(Some(uplink.thread()));
    pipe.register_playout(Some(playout.thread()));
    pipe.set_sidetone_db(Some(-12.0));
    let mut cc = CcAudio::new(cap, ren);
    let a: *mut CcAudio = &mut *cc;
    // SAFETY: `a` points at the live CcAudio; this thread is its only caller.
    unsafe { cc_audio_set_route(a, CC_ROUTE_HEADSET) };

    let mut enc = down_encoder();
    let tone: Vec<f32> = (0..FRAME)
        .map(|i| (0.2 * (TAU * 440.0 * i as f64 / f64::from(RATE)).sin()) as f32)
        .collect();
    let packet = encode_stereo(&mut enc, &tone);
    let mic = vec![0.1f32; 240];
    let mut out = vec![0.0f32; 2 * 240];
    let mut allocs = 0;
    let mut k = 0u32;
    // 10 s of 240-frame IO cycles; the network and playout work runs between them, uncounted.
    for cycle in 0..2000u32 {
        if cycle % 2 == 0 {
            pipe.push_packet(k as u16, k * 480, &packet);
            k += 1;
        }
        pipe.fill();
        let host = u64::from(cycle) * 5_000_000;
        allocs += allocations_in(|| {
            // SAFETY: as above; the buffers hold 240 and 480 samples.
            unsafe {
                cc_audio_capture(a, mic.as_ptr(), 240, host);
                cc_audio_render(a, out.as_mut_ptr(), 240, host);
            }
        });
        while pipe.take_frame().is_some() {}
    }
    assert!(peak(&out) > 0.1, "the render path carried audio");
    assert_eq!(allocs, 0, "allocations on the IO thread");
}

/// Probe mode (Task 12) on the IO callbacks: the generator replacing the capture and the render
/// tap recording the output allocate nothing either (60 s, so a burst and a tap of every callback).
#[test]
fn probe_mode_never_allocates_on_the_io_callbacks() {
    let (mut pipe, cap, ren, mut tap) = AudioPipe::with_tap(JitterConfig::DEFAULT);
    let sw = tap.switch();
    let generation = sw.arm();
    let mut cc = CcAudio::new(cap, ren);
    let a: *mut CcAudio = &mut *cc;
    let mut enc = down_encoder();
    let tone: Vec<f32> = (0..FRAME)
        .map(|i| (0.2 * (TAU * 440.0 * i as f64 / f64::from(RATE)).sin()) as f32)
        .collect();
    let packet = encode_stereo(&mut enc, &tone);
    let mic = vec![0.1f32; 240];
    let mut out = vec![0.0f32; 2 * 240];
    let mut block = Vec::with_capacity(4 * RATE as usize);
    let (mut allocs, mut k, mut emits, mut marks) = (0, 0u32, 0, 0);
    for cycle in 0..12_000u32 {
        if cycle % 2 == 0 {
            pipe.push_packet(k as u16, k * 480, &packet);
            k += 1;
        }
        pipe.fill();
        let host = u64::from(cycle) * 5_000_000;
        allocs += allocations_in(|| {
            // SAFETY: `a` points at the live CcAudio; this thread is its only caller; the buffers
            // hold 240 and 480 samples.
            unsafe {
                cc_audio_capture(a, mic.as_ptr(), 240, host);
                cc_audio_render(a, out.as_mut_ptr(), 240, host);
            }
        });
        while let Some(f) = pipe.take_frame() {
            assert!(f.probe, "a mic frame in probe mode");
        }
        while tap.pop_emit().is_some() {
            emits += 1;
        }
        while tap.pop_block(&mut block).is_some() {
            marks += 1;
            block.clear();
        }
    }
    assert!(sw.generating(generation));
    assert_eq!(emits, 30, "a burst every 2 s from 0.5 s");
    assert_eq!(marks, 12_000, "every render callback tapped");
    assert_eq!(tap.drops(), 0);
    assert_eq!(allocs, 0, "allocations on the IO thread in probe mode");
}

/// 8 s of a steady -45 dBFS tone (the probe bed's level) into a WIRED pipe in lockstep, packet 100
/// held back 20 ms (underruns at 1 s). The highest jitter target seen and the target at the end.
fn jitter_over_bed_level(probing: bool) -> (u32, u32) {
    let amp = 10f64.powf(-45.0 / 20.0) * std::f64::consts::SQRT_2;
    let tone: Vec<f32> = (0..8 * RATE as usize)
        .map(|i| (amp * (TAU * 1000.0 * i as f64 / f64::from(RATE)).sin()) as f32)
        .collect();
    let mut enc = down_encoder();
    let packets: Vec<Vec<u8>> = tone
        .as_chunks::<FRAME>()
        .0
        .iter()
        .map(|c| encode_stereo(&mut enc, c))
        .collect();
    let (mut pipe, cap, ren, tap) = AudioPipe::with_tap(JitterConfig::WIRED);
    if probing {
        // This device records its output: probe mode.
        tap.switch().arm();
    }
    let mut dev = SoftDevice::lockstep(cap, ren, 240, Box::new(|mic: &mut [f32]| mic.fill(0.0)));
    let release = |k: usize| if k == 100 { 102 } else { k };
    let (mut k, mut max) = (0usize, 0u32);
    // Stop before the stream ends (its end would underrun).
    while dev.clock_frames() < 8 * u64::from(RATE) - 4 * FRAME as u64 {
        while k < packets.len() && (release(k) * FRAME) as u64 <= dev.clock_frames() {
            pipe.push_packet(k as u16, (k * FRAME) as u32, &packets[k]);
            k += 1;
            pipe.fill();
        }
        dev.step();
        pipe.fill();
        max = max.max(pipe.stats().jitter_target_ms);
    }
    dev.stop();
    (max, pipe.stats().jitter_target_ms)
}

/// Task 12 review I1: the probe's -45 dBFS bed sits at the -50 dBFS drain level, so on a path
/// that keeps it over -50 one underrun held the target high for a whole probe. A device recording
/// a probe drains at -40 dBFS, as speech drains in its pauses; outside probe mode nothing changes.
#[test]
fn probe_listener_drains_its_jitter_over_the_bed() {
    let (max, end) = jitter_over_bed_level(true);
    println!("probing: jitter target max {max} ms, end {end} ms");
    assert!(max >= 30, "the held packet made no underrun (max {max} ms)");
    assert!(end < max, "probe mode: the target never fell");

    let (max, end) = jitter_over_bed_level(false);
    println!("not probing: jitter target max {max} ms, end {end} ms");
    assert!(max >= 30, "the held packet made no underrun (max {max} ms)");
    assert_eq!(end, max, "outside probe mode a -45 dBFS frame never drains");
}

#[test]
fn softdevice_plays_through_playout() {
    let p = SignalParams {
        period_ms: 400.0,
        ..SignalParams::default()
    };
    let (probe, onsets) = make_probe(&p, 2.0, RATE);
    let mut enc = down_encoder();
    let packets: Vec<Vec<u8>> = probe
        .as_chunks::<FRAME>()
        .0
        .iter()
        .map(|c| encode_stereo(&mut enc, c))
        .collect();
    assert_eq!(packets.len(), 200);

    // Lockstep: the device runs one cycle at a time on this thread; packet k is released when
    // the device clock reaches k x 10 ms, and the playout fills after every cycle, as the
    // render callback's wake would make it. No wall clock: the same on any CI host.
    let (mut pipe, cap, ren) = AudioPipe::new(JitterConfig::DEFAULT);
    let mut dev = SoftDevice::lockstep(cap, ren, 240, Box::new(|mic: &mut [f32]| mic.fill(0.0)));
    let mut k = 0usize;
    while dev.clock_frames() < 5 * u64::from(RATE) / 2 {
        while k < packets.len() && (k * FRAME) as u64 <= dev.clock_frames() {
            pipe.push_packet(k as u16, (k * FRAME) as u32, &packets[k]);
            k += 1;
            pipe.fill();
        }
        dev.step();
        pipe.fill();
    }
    let rec = dev.stop();
    assert_eq!(rec.period_frames, 240);
    assert_eq!(rec.callbacks.len(), 500);
    for w in rec.callbacks.windows(2) {
        assert_eq!(w[1] - w[0], 5_000_000);
    }

    let heard = left(&rec.rendered);
    let found = chirp::detect_onsets(&heard, &p, &DetectorConfig::default(), RATE);
    let stats = pipe.stats();
    println!(
        "softdevice: {} of {} bursts at {found:?} s; jitter target {} ms; render underruns {}",
        found.len(),
        onsets.len(),
        stats.jitter_target_ms,
        stats.render_underruns
    );
    assert_eq!(found.len(), onsets.len(), "every burst heard");
    // Bursts come out on the source's 400 ms cadence, exactly: no gap, no repeat.
    for w in found.windows(2) {
        let gap = w[1] - w[0];
        assert!((gap - 0.4).abs() < 0.001, "burst spacing {gap:.4} s");
    }
    assert_eq!(stats.faults, 0);
}

/// Loose real-time smoke for the threaded device: it runs its cycles on its own deadlines and
/// faults nothing. Timing is not asserted (CI hosts are loaded).
#[test]
fn softdevice_runs_in_real_time() {
    let (pipe, cap, ren) = AudioPipe::new(JitterConfig::DEFAULT);
    let dev = SoftDevice::start(cap, ren, 240, Box::new(|mic: &mut [f32]| mic.fill(0.0)));
    std::thread::sleep(Duration::from_millis(500));
    let rec = dev.stop();
    assert!(
        rec.callbacks.len() > 20,
        "{} callbacks",
        rec.callbacks.len()
    );
    assert_eq!(rec.rendered.len(), 2 * 240 * rec.callbacks.len());
    for w in rec.callbacks.windows(2) {
        assert_eq!(
            w[1] - w[0],
            5_000_000,
            "device clock steps one period per cycle"
        );
    }
    assert_eq!(pipe.stats().faults, 0);
}
