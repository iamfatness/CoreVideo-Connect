//! Server jitter buffer (Task 1 spike, decision 1): 0 extra frames at the floor, +1 frame per underrun,
//! -1 frame after 0.5 s without one, capped at 3 frames; FEC from the next packet for a single loss;
//! PLC otherwise; standing depth above target + 2 is dropped back to target.

use std::sync::Arc;

use connect_server::media::jitter::{DRAIN_TICKS, FRAME, JitterBuffer, MAX_EXTRA, Play};

/// A payload that names its sequence number.
fn p(seq: u16) -> Arc<[u8]> {
    let [a, b] = seq.to_be_bytes();
    Arc::from(vec![0xfc, a, b])
}

/// RTP time of the packet with this sequence number in a stream without padding: one 10 ms frame
/// (480 samples) per number, continuous across the 16-bit wrap.
fn t(seq: u16) -> u32 {
    (i32::from(seq as i16) * FRAME as i32) as u32
}

fn seq_of(payload: &[u8]) -> u16 {
    u16::from_be_bytes([payload[1], payload[2]])
}

/// Sequence number a `Play::Packet` carries, else `None`.
fn packet(play: &Play) -> Option<u16> {
    match play {
        Play::Packet(d) => Some(seq_of(d)),
        _ => None,
    }
}

#[test]
fn in_order_stream_plays_every_frame() {
    let mut j = JitterBuffer::new();
    for i in 0..300u16 {
        assert!(j.push(i, t(i), p(i)));
        assert_eq!(packet(&j.tick()), Some(i), "tick {i}");
    }
    assert_eq!(j.underruns(), 0);
    assert_eq!(j.extra(), 0);
}

#[test]
fn reordered_pair_plays_in_order() {
    let mut j = JitterBuffer::new();
    j.push(0, t(0), p(0));
    assert_eq!(packet(&j.tick()), Some(0));
    // 2 overtakes 1 inside one tick interval.
    j.push(2, t(2), p(2));
    j.push(1, t(1), p(1));
    assert_eq!(packet(&j.tick()), Some(1));
    j.push(3, t(3), p(3));
    assert_eq!(packet(&j.tick()), Some(2));
    assert_eq!(packet(&j.tick()), Some(3));
    assert_eq!(j.underruns(), 0);
}

#[test]
fn single_loss_uses_fec_from_next() {
    let mut j = JitterBuffer::new();
    j.push(0, t(0), p(0));
    assert_eq!(packet(&j.tick()), Some(0));
    j.push(1, t(1), p(1));
    assert_eq!(packet(&j.tick()), Some(1));
    // 2 is lost; 3 is already here when 2 is due.
    j.push(3, t(3), p(3));
    match j.tick() {
        Play::Fec(d) => assert_eq!(seq_of(&d), 3, "FEC must come from the next packet"),
        other => panic!("expected FEC from 3, got {other:?}"),
    }
    j.push(4, t(4), p(4));
    assert_eq!(packet(&j.tick()), Some(3));
    assert_eq!(packet(&j.tick()), Some(4));
}

#[test]
fn burst_loss_of_5_uses_plc_no_panic() {
    let mut j = JitterBuffer::new();
    let mut plays = Vec::new();
    for i in 0..40u16 {
        // 10..=14 never arrive.
        if !(10..15).contains(&i) {
            j.push(i, t(i), p(i));
        }
        plays.push(j.tick());
        assert!(j.extra() <= MAX_EXTRA);
    }
    for _ in 0..5 {
        plays.push(j.tick());
    }
    let played: Vec<u16> = plays.iter().filter_map(packet).collect();
    let expected: Vec<u16> = (0..40u16).filter(|i| !(10..15).contains(i)).collect();
    assert_eq!(
        played, expected,
        "every packet that arrived plays once, in order"
    );
    // The 5 lost ticks are concealed, not silent.
    assert!(
        plays[10..15].iter().all(|x| *x == Play::Plc),
        "{:?}",
        &plays[10..15]
    );
}

#[test]
fn sequence_wraps_at_65535() {
    let mut j = JitterBuffer::new();
    let mut seq = 65_530u16;
    for _ in 0..20 {
        j.push(seq, t(seq), p(seq));
        assert_eq!(packet(&j.tick()), Some(seq));
        seq = seq.wrapping_add(1);
    }
    assert_eq!(seq, 14);
    // Reordering across the wrap.
    let mut j = JitterBuffer::new();
    j.push(65_535, t(65_535), p(65_535));
    assert_eq!(packet(&j.tick()), Some(65_535));
    j.push(1, t(1), p(1));
    j.push(0, t(0), p(0));
    assert_eq!(packet(&j.tick()), Some(0));
    assert_eq!(packet(&j.tick()), Some(1));
    // A packet from before the wrap arriving after it is late and refused.
    assert!(!j.push(65_534, t(65_534), p(65_534)));
}

#[test]
fn depth_never_exceeds_target_plus_2_under_bursty_arrival() {
    let mut j = JitterBuffer::new();
    let mut seq = 0u16;
    let check = |j: &mut JitterBuffer| {
        j.tick();
        assert!(
            j.depth() <= j.extra() + 2,
            "depth {} above target {} + 2",
            j.depth(),
            j.extra()
        );
    };
    for _ in 0..50 {
        j.push(seq, t(seq), p(seq));
        seq += 1;
        check(&mut j);
    }
    // 300 ms of nothing, then all 30 frames at once.
    for _ in 0..30 {
        check(&mut j);
    }
    for _ in 0..30 {
        j.push(seq, t(seq), p(seq));
        seq += 1;
    }
    check(&mut j);
    for _ in 0..100 {
        j.push(seq, t(seq), p(seq));
        seq += 1;
        check(&mut j);
    }
    assert!(j.extra() <= MAX_EXTRA);
}

#[test]
fn steady_arrival_plays_at_first_tick_with_zero_extra() {
    let mut j = JitterBuffer::new();
    assert_eq!(j.extra(), 0);
    // Nothing yet: silence, not concealment.
    assert_eq!(j.tick(), Play::Silence);
    for i in 100..200u16 {
        j.push(i, t(i), p(i));
        // Consumed at the first tick after it arrives.
        assert_eq!(packet(&j.tick()), Some(i));
        assert_eq!(j.depth(), 0);
        assert_eq!(j.extra(), 0);
    }
}

#[test]
fn underrun_grows_one_frame_then_drains_after_500ms() {
    let mut j = JitterBuffer::new();
    let mut seq = 0u16;
    for _ in 0..20 {
        j.push(seq, t(seq), p(seq));
        assert_eq!(packet(&j.tick()), Some(seq));
        seq += 1;
    }
    // `seq` is late by one tick: underrun, concealed.
    assert_eq!(j.tick(), Play::Plc);
    assert_eq!(j.underruns(), 1);
    assert_eq!(j.extra(), 1);
    // It arrives with the next one; both play, one tick behind.
    j.push(seq, t(seq), p(seq));
    j.push(seq + 1, t(seq + 1), p(seq + 1));
    assert_eq!(packet(&j.tick()), Some(seq));
    seq += 2;
    let mut ticks = 1u32;
    while ticks < DRAIN_TICKS - 1 {
        j.push(seq, t(seq), p(seq));
        seq += 1;
        assert!(packet(&j.tick()).is_some());
        ticks += 1;
        assert_eq!(j.extra(), 1, "after {ticks} ticks");
    }
    j.push(seq, t(seq), p(seq));
    seq += 1;
    j.tick();
    assert_eq!(j.extra(), 0, "drained after {} ticks (0.5 s)", DRAIN_TICKS);
    // The standing frame is gone: back to playing at the first tick after arrival.
    for _ in 0..5 {
        j.push(seq, t(seq), p(seq));
        assert_eq!(packet(&j.tick()), Some(seq));
        assert_eq!(j.depth(), 0);
        seq += 1;
    }
    assert_eq!(j.underruns(), 1);
}

#[test]
fn extra_delay_capped_at_3_frames() {
    let mut j = JitterBuffer::new();
    // One packet every other tick: an underrun as soon as each refill plays out.
    for seq in 0..400u16 {
        j.push(seq, t(seq), p(seq));
        j.tick();
        assert!(j.extra() <= MAX_EXTRA);
        j.tick();
        assert!(j.extra() <= MAX_EXTRA);
    }
    assert_eq!(j.extra(), MAX_EXTRA);
    assert!(j.underruns() >= MAX_EXTRA as u64);
}

#[test]
fn empty_payload_is_refused() {
    let mut j = JitterBuffer::new();
    assert!(!j.push(0, t(0), Arc::from(Vec::new())));
    assert_eq!(j.depth(), 0);
    assert_eq!(j.tick(), Play::Silence);
}

#[test]
fn duplicate_is_refused() {
    let mut j = JitterBuffer::new();
    assert!(j.push(5, t(5), p(5)));
    assert!(!j.push(5, t(5), p(5)));
    assert_eq!(j.depth(), 1);
}

/// Chrome with transport-cc probes with padding-only packets on the audio SSRC: each takes a
/// sequence number and repeats the previous packet's RTP time, interleaved with the frames at a
/// talk onset (browser e2e capture, 2026-12-24: pad, frame, pad, frame, pad, frame). The node drops
/// padding before the buffer, so those numbers are gaps; they hold no audio and must never be
/// concealed (FEC or PLC frames inserted into a burst onset smear it).
#[test]
fn padding_sequence_numbers_are_not_lost_frames() {
    // (sequence number, frame index): frames 20, 21, 22 each follow one padding number.
    let mut stream: Vec<(u16, u32)> = (0..20u16).map(|i| (i, u32::from(i))).collect();
    stream.extend([(21, 20), (23, 21), (25, 22)]);
    stream.extend((26..60u16).map(|s| (s, u32::from(s) - 3)));
    let mut j = JitterBuffer::new();
    let mut plays = Vec::new();
    for &(seq, frame) in &stream {
        assert!(j.push(seq, frame * FRAME as u32, p(seq)));
        plays.push(j.tick());
    }
    let played: Vec<u16> = plays.iter().filter_map(packet).collect();
    let sent: Vec<u16> = stream.iter().map(|&(s, _)| s).collect();
    assert_eq!(
        played, sent,
        "one packet per tick, nothing concealed: {plays:?}"
    );
    assert_eq!(j.underruns(), 0);
    assert_eq!(j.extra(), 0);
}

/// The same padding when the frames around it arrive together (Chrome's pacer sends the probe
/// cluster in a few ms): the gap is still skipped, and the bunch plays out one frame per tick.
#[test]
fn padding_gap_skipped_when_frames_arrive_bunched() {
    let mut j = JitterBuffer::new();
    for i in 0..10u16 {
        j.push(i, t(i), p(i));
        assert_eq!(packet(&j.tick()), Some(i));
    }
    // 10 and 12 are padding; frames 11 and 13 (RTP frames 10 and 11) arrive in one bunch.
    j.push(11, 10 * FRAME as u32, p(11));
    j.push(13, 11 * FRAME as u32, p(13));
    assert_eq!(packet(&j.tick()), Some(11));
    assert_eq!(packet(&j.tick()), Some(13));
    for s in 14..30u16 {
        j.push(s, (u32::from(s) - 2) * FRAME as u32, p(s));
        assert_eq!(packet(&j.tick()), Some(s));
    }
    assert_eq!(j.underruns(), 0);
}

/// A real loss (the RTP time skips a frame too) is still rebuilt from the next packet's FEC.
#[test]
fn lost_frame_with_time_gap_still_uses_fec() {
    let mut j = JitterBuffer::new();
    for i in 0..10u16 {
        j.push(i, t(i), p(i));
        j.tick();
    }
    // 10 never arrives; 11 carries frame 11.
    j.push(11, t(11), p(11));
    j.push(12, t(12), p(12));
    assert!(matches!(j.tick(), Play::Fec(d) if seq_of(&d) == 11));
    assert_eq!(packet(&j.tick()), Some(11));
}

/// A padding number then a lost frame (N played, N+1 padding, N+2 lost, N+3 the frame after the
/// lost one): the lost frame is rebuilt from N+3's FEC, then N+3 plays.
#[test]
fn padding_then_loss_rebuilds_from_fec() {
    let mut j = JitterBuffer::new();
    for i in 0..10u16 {
        j.push(i, t(i), p(i));
        assert_eq!(packet(&j.tick()), Some(i));
    }
    // 10: padding (RTP time of 9); 11: lost (frame 10); 12: frame 11.
    j.push(12, t(11), p(12));
    j.push(13, t(12), p(13));
    assert!(matches!(j.tick(), Play::Fec(d) if seq_of(&d) == 12));
    assert_eq!(packet(&j.tick()), Some(12));
    assert_eq!(packet(&j.tick()), Some(13));
}

/// A lost frame then a padding number (N played, N+1 lost, N+2 padding, N+3 the frame after the
/// lost one): the lost frame is rebuilt from N+3's FEC, then N+3 plays.
#[test]
fn loss_then_padding_rebuilds_from_fec() {
    let mut j = JitterBuffer::new();
    for i in 0..10u16 {
        j.push(i, t(i), p(i));
        assert_eq!(packet(&j.tick()), Some(i));
    }
    // 10: lost (frame 10); 11: padding (RTP time of frame 10); 12: frame 11.
    j.push(12, t(11), p(12));
    j.push(13, t(12), p(13));
    assert!(matches!(j.tick(), Play::Fec(d) if seq_of(&d) == 12));
    assert_eq!(packet(&j.tick()), Some(12));
    assert_eq!(packet(&j.tick()), Some(13));
}

/// The drain drops the oldest standing frame even when the number due is a padding number: the
/// delay really comes back down to "play at the first tick after arrival".
#[test]
fn drain_drops_a_frame_when_next_is_padding() {
    let mut j = JitterBuffer::new();
    // Every frame is followed by a padding number: frame k has sequence number 2k.
    let seq = |k: u16| 2 * k;
    let time = |k: u16| u32::from(k) * FRAME as u32;
    for k in 0..5u16 {
        j.push(seq(k), time(k), p(seq(k)));
        assert_eq!(packet(&j.tick()), Some(seq(k)));
    }
    // One frame late: an underrun, one frame of extra delay.
    assert_eq!(j.tick(), Play::Plc);
    assert_eq!(j.extra(), 1);
    let mut k = 5u16;
    j.push(seq(k), time(k), p(seq(k)));
    k += 1;
    for _ in 0..DRAIN_TICKS + 5 {
        j.push(seq(k), time(k), p(seq(k)));
        k += 1;
        j.tick();
    }
    assert_eq!(j.extra(), 0, "drained");
    // The standing frame is gone: each frame plays at the first tick after it arrives.
    for _ in 0..5 {
        j.push(seq(k), time(k), p(seq(k)));
        assert_eq!(packet(&j.tick()), Some(seq(k)));
        assert_eq!(j.depth(), 0);
        k += 1;
    }
}

/// A stream that stops (key up, a feed stopped) is not a late packet: once the buffer has concealed
/// it out and gone idle, the extra delay is what it was before the stream ended. Otherwise the next
/// stream starts a frame late and, 0.5 s after the end, the drain cuts a frame of real audio out of
/// it (the e2e feed gate lost the onset of the first burst after a restarted feed that way, 4 of 8
/// runs under CPU load).
#[test]
fn stream_end_is_not_an_underrun_for_the_next_stream() {
    let mut j = JitterBuffer::new();
    for seq in 0..20u16 {
        j.push(seq, t(seq), p(seq));
        assert_eq!(packet(&j.tick()), Some(seq));
    }
    // The stream stops: concealed, then idle.
    let mut ticks = 0u32;
    while j.tick() != Play::Silence {
        ticks += 1;
        assert!(ticks <= 20, "goes idle");
    }
    assert_eq!(j.extra(), 0, "the end of a stream adds no delay");
    // A new stream 30 ticks after the end (well inside the 0.5 s drain): every frame plays at the
    // first tick after it arrives, and none is dropped when the drain would have run.
    for seq in 1_000..1_000 + 2 * DRAIN_TICKS as u16 {
        j.push(seq, t(seq), p(seq));
        assert_eq!(packet(&j.tick()), Some(seq), "seq {seq}");
    }
    assert_eq!(j.dropped(), 0);
}

/// A real underrun before the end still holds its extra delay through the stream's end.
#[test]
fn stream_end_keeps_the_delay_a_real_underrun_added() {
    let mut j = JitterBuffer::new();
    for seq in 0..10u16 {
        j.push(seq, t(seq), p(seq));
        assert_eq!(packet(&j.tick()), Some(seq));
    }
    // One frame late: a real underrun, one frame of extra delay.
    assert_eq!(j.tick(), Play::Plc);
    assert_eq!(j.extra(), 1);
    for seq in 10..20u16 {
        j.push(seq, t(seq), p(seq));
        j.tick();
    }
    while j.tick() != Play::Silence {}
    assert_eq!(j.extra(), 1);
}

/// The stream's end also gives back the drain clock: the 0.5 s drain of a frame a real underrun
/// added counts from that underrun, not from the end of the stream.
#[test]
fn stream_end_keeps_the_drain_clock_of_the_real_underrun() {
    let mut j = JitterBuffer::new();
    let mut seq = 0u16;
    for _ in 0..10 {
        j.push(seq, t(seq), p(seq));
        assert_eq!(packet(&j.tick()), Some(seq));
        seq += 1;
    }
    // A real underrun: one frame of extra delay. Ticks are counted from it.
    assert_eq!(j.tick(), Play::Plc);
    assert_eq!(j.extra(), 1);
    let mut since = 0u32;
    // The stream runs on for 20 ticks, then stops and goes idle.
    for _ in 0..20 {
        j.push(seq, t(seq), p(seq));
        seq += 1;
        j.tick();
        since += 1;
    }
    loop {
        since += 1;
        if j.tick() == Play::Silence {
            break;
        }
    }
    assert_eq!(j.extra(), 1, "the real underrun's frame stays");
    // A new stream: the drain comes DRAIN_TICKS after the real underrun.
    let mut seq = 5_000u16;
    while j.extra() == 1 {
        assert!(since < DRAIN_TICKS, "not drained by tick {since}");
        j.push(seq, t(seq), p(seq));
        seq += 1;
        j.tick();
        since += 1;
    }
    assert_eq!(
        since, DRAIN_TICKS,
        "drained {DRAIN_TICKS} ticks after the real underrun"
    );
}
