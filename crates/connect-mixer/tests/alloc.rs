//! `mix` allocates nothing once warm: the media thread calls it every 10 ms.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use connect_mixer::{FRAME, Mixer};
use connect_proto::{KeyAction, SessionId};

struct Counting;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn mix_is_allocation_free_in_steady_state() {
    let members = (0..20)
        .map(|i| {
            let mut p = person(&format!("m{i}"), vec![both(1), both(2), listen_only(3)]);
            p.feeds = vec![feed_assign(1, -3.0, -0.5), feed_assign(2, 0.0, 0.5)];
            p.ifb_talk = vec![1];
            p.all_talk = i == 5;
            p
        })
        .collect();
    let mut cfg = show(&[1, 2, 3], members);
    cfg.feeds = vec![feed(1, "m15"), feed(2, "m16")];
    cfg.ifbs = vec![ifb(1, "m12")];
    let mut m = Mixer::new(&cfg);
    for i in 0..20u32 {
        m.add_session(i, &format!("m{i}")).unwrap();
    }
    for t in 0..5u32 {
        m.key(t, 1 + (t % 2) as u16, KeyAction::Down).unwrap();
    }
    let c = m.call_start(10, 11).unwrap();
    m.call_answer(11, c).unwrap();
    m.call_key(10, c, true).unwrap();
    // Two feeds published, an IFB keyed (ducking its talent's feeds).
    m.feed_publish(15, 1, true).unwrap();
    m.feed_publish(16, 2, true).unwrap();
    m.ifb_key(13, 1, KeyAction::Latch).unwrap();
    // All-talk latched; every listener's reply target is recomputed each tick.
    m.all_talk(5, KeyAction::Latch).unwrap();

    let inputs: HashMap<SessionId, [f32; FRAME]> = (0..20u32).map(|s| (s, [0.3; FRAME])).collect();
    let feeds: HashMap<SessionId, [f32; FRAME]> =
        [15u32, 16].iter().map(|&s| (s, [0.2; FRAME])).collect();
    let mut out: HashMap<SessionId, [f32; 2 * FRAME]> = HashMap::new();
    m.mix(&inputs, &feeds, &mut out);
    m.mix(&inputs, &feeds, &mut out);

    let before = ALLOCS.load(Ordering::Relaxed);
    for i in 0..100 {
        // The duck ramps both ways inside the measured window.
        if i == 50 {
            m.ifb_key(13, 1, KeyAction::Unlatch).unwrap();
        }
        m.mix(&inputs, &feeds, &mut out);
    }
    let allocs = ALLOCS.load(Ordering::Relaxed) - before;
    assert_eq!(allocs, 0, "mix allocated {allocs} times in 100 warm ticks");
    assert_eq!(out.len(), 20);
}
