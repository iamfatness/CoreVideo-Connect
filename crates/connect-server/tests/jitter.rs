//! Server jitter buffer (Task 1 spike, decision 1): 0 extra frames at the floor, +1 frame per underrun,
//! -1 frame after 0.5 s without one, capped at 3 frames; FEC from the next packet for a single loss;
//! PLC otherwise; standing depth above target + 2 is dropped back to target.

use std::sync::Arc;

use connect_server::media::jitter::{DRAIN_TICKS, JitterBuffer, MAX_EXTRA, Play};

/// A payload that names its sequence number.
fn p(seq: u16) -> Arc<[u8]> {
    let [a, b] = seq.to_be_bytes();
    Arc::from(vec![0xfc, a, b])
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
        assert!(j.push(i, p(i)));
        assert_eq!(packet(&j.tick()), Some(i), "tick {i}");
    }
    assert_eq!(j.underruns(), 0);
    assert_eq!(j.extra(), 0);
}

#[test]
fn reordered_pair_plays_in_order() {
    let mut j = JitterBuffer::new();
    j.push(0, p(0));
    assert_eq!(packet(&j.tick()), Some(0));
    // 2 overtakes 1 inside one tick interval.
    j.push(2, p(2));
    j.push(1, p(1));
    assert_eq!(packet(&j.tick()), Some(1));
    j.push(3, p(3));
    assert_eq!(packet(&j.tick()), Some(2));
    assert_eq!(packet(&j.tick()), Some(3));
    assert_eq!(j.underruns(), 0);
}

#[test]
fn single_loss_uses_fec_from_next() {
    let mut j = JitterBuffer::new();
    j.push(0, p(0));
    assert_eq!(packet(&j.tick()), Some(0));
    j.push(1, p(1));
    assert_eq!(packet(&j.tick()), Some(1));
    // 2 is lost; 3 is already here when 2 is due.
    j.push(3, p(3));
    match j.tick() {
        Play::Fec(d) => assert_eq!(seq_of(&d), 3, "FEC must come from the next packet"),
        other => panic!("expected FEC from 3, got {other:?}"),
    }
    j.push(4, p(4));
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
            j.push(i, p(i));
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
        j.push(seq, p(seq));
        assert_eq!(packet(&j.tick()), Some(seq));
        seq = seq.wrapping_add(1);
    }
    assert_eq!(seq, 14);
    // Reordering across the wrap.
    let mut j = JitterBuffer::new();
    j.push(65_535, p(65_535));
    assert_eq!(packet(&j.tick()), Some(65_535));
    j.push(1, p(1));
    j.push(0, p(0));
    assert_eq!(packet(&j.tick()), Some(0));
    assert_eq!(packet(&j.tick()), Some(1));
    // A packet from before the wrap arriving after it is late and refused.
    assert!(!j.push(65_534, p(65_534)));
}

#[test]
fn depth_never_exceeds_target_plus_2_under_bursty_arrival() {
    let mut j = JitterBuffer::new();
    let mut seq = 0u16;
    let mut check = |j: &mut JitterBuffer| {
        j.tick();
        assert!(
            j.depth() <= j.extra() + 2,
            "depth {} above target {} + 2",
            j.depth(),
            j.extra()
        );
    };
    for _ in 0..50 {
        j.push(seq, p(seq));
        seq += 1;
        check(&mut j);
    }
    // 300 ms of nothing, then all 30 frames at once.
    for _ in 0..30 {
        check(&mut j);
    }
    for _ in 0..30 {
        j.push(seq, p(seq));
        seq += 1;
    }
    check(&mut j);
    for _ in 0..100 {
        j.push(seq, p(seq));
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
        j.push(i, p(i));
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
        j.push(seq, p(seq));
        assert_eq!(packet(&j.tick()), Some(seq));
        seq += 1;
    }
    // `seq` is late by one tick: underrun, concealed.
    assert_eq!(j.tick(), Play::Plc);
    assert_eq!(j.underruns(), 1);
    assert_eq!(j.extra(), 1);
    // It arrives with the next one; both play, one tick behind.
    j.push(seq, p(seq));
    j.push(seq + 1, p(seq + 1));
    assert_eq!(packet(&j.tick()), Some(seq));
    seq += 2;
    let mut ticks = 1u32;
    while ticks < DRAIN_TICKS - 1 {
        j.push(seq, p(seq));
        seq += 1;
        assert!(packet(&j.tick()).is_some());
        ticks += 1;
        assert_eq!(j.extra(), 1, "after {ticks} ticks");
    }
    j.push(seq, p(seq));
    seq += 1;
    j.tick();
    assert_eq!(j.extra(), 0, "drained after {} ticks (0.5 s)", DRAIN_TICKS);
    // The standing frame is gone: back to playing at the first tick after arrival.
    for _ in 0..5 {
        j.push(seq, p(seq));
        assert_eq!(packet(&j.tick()), Some(seq));
        assert_eq!(j.depth(), 0);
        seq += 1;
    }
    assert_eq!(j.underruns(), 1);
}

#[test]
fn extra_delay_capped_at_3_frames() {
    let mut j = JitterBuffer::new();
    let mut seq = 0u16;
    // One packet every other tick: an underrun as soon as each refill plays out.
    for _ in 0..400 {
        j.push(seq, p(seq));
        seq += 1;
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
    assert!(!j.push(0, Arc::from(Vec::new())));
    assert_eq!(j.depth(), 0);
    assert_eq!(j.tick(), Play::Silence);
}

#[test]
fn duplicate_is_refused() {
    let mut j = JitterBuffer::new();
    assert!(j.push(5, p(5)));
    assert!(!j.push(5, p(5)));
    assert_eq!(j.depth(), 1);
}
