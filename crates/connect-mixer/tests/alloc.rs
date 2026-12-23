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
        .map(|i| person(&format!("m{i}"), vec![both(1), both(2), listen_only(3)]))
        .collect();
    let mut m = Mixer::new(&show(&[1, 2, 3], members));
    for i in 0..20u32 {
        m.add_session(i, &format!("m{i}")).unwrap();
    }
    for t in 0..5u32 {
        m.key(t, 1 + (t % 2) as u16, KeyAction::Down).unwrap();
    }
    let c = m.call_start(10, 11).unwrap();
    m.call_answer(11, c).unwrap();
    m.call_key(10, c, true).unwrap();

    let inputs: HashMap<SessionId, [f32; FRAME]> = (0..20u32).map(|s| (s, [0.3; FRAME])).collect();
    let mut out: HashMap<SessionId, [f32; 2 * FRAME]> = HashMap::new();
    m.mix(&inputs, &mut out);
    m.mix(&inputs, &mut out);

    let before = ALLOCS.load(Ordering::Relaxed);
    for _ in 0..100 {
        m.mix(&inputs, &mut out);
    }
    let allocs = ALLOCS.load(Ordering::Relaxed) - before;
    assert_eq!(allocs, 0, "mix allocated {allocs} times in 100 warm ticks");
    assert_eq!(out.len(), 20);
}
