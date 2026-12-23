//! The 10 ms tick: one personal mix-minus per listener.

use std::collections::HashMap;

use connect_proto::SessionId;

use crate::calls::MAX_CALLS;
use crate::state::Mask;
use crate::{FRAME, Mixer};

/// Largest input sample magnitude mixed; decoded Opus stays within +/-1, so this only bounds garbage.
const MAX_INPUT: f32 = 4.0;

/// A session whose input counts this tick, with its routes computed once.
#[derive(Clone, Copy)]
pub(crate) struct Talker {
    slot: usize,
    person: Option<usize>,
    /// Channels it talks on (keyed and permitted).
    channels: Mask,
    /// Session slots its call voice reaches (active call, own call key down).
    partners: [usize; MAX_CALLS],
    n_partners: usize,
    /// Index into `Scratch::frames`.
    frame: usize,
}

/// Buffers reused from tick to tick so the steady state allocates nothing.
pub(crate) struct Scratch {
    talkers: Vec<Talker>,
    frames: Vec<[f32; FRAME]>,
}

impl Scratch {
    pub fn new() -> Scratch {
        Scratch {
            talkers: Vec::new(),
            frames: Vec::new(),
        }
    }
}

impl Mixer {
    /// Mixes one tick. `inputs` holds each session's decoded mono frame (missing = silent); input from a
    /// session that is not keyed on a permitted channel or in an active call with its call key down is
    /// ignored. `out` ends up with exactly one interleaved stereo frame per live session; entries for
    /// sessions that have left are removed. Allocates only when a new session first appears in `out` or
    /// more sessions talk at once than ever before.
    ///
    /// Input samples that are not finite (NaN, infinity) are taken as 0.0 and the rest are clamped to
    /// +/-4.0, so one broken input cannot poison the sum for other talkers.
    ///
    /// Tie-breaks when a talker reaches a listener by several routes at the same gain: among channel
    /// routes the lowest channel id wins (its pan is used); a channel route beats an equal-gain (0 dB)
    /// call route, which replaces the channel route only when strictly louder.
    pub fn mix(
        &mut self,
        inputs: &HashMap<SessionId, [f32; FRAME]>,
        out: &mut HashMap<SessionId, [f32; 2 * FRAME]>,
    ) {
        let index = &self.index;
        out.retain(|s, _| index.contains_key(s));

        // Talkers and their route sets, once per tick.
        let scratch = &mut self.scratch;
        scratch.talkers.clear();
        for (slot, s) in self.sessions.iter().enumerate() {
            let Some(input) = inputs.get(&s.id) else {
                continue;
            };
            let channels = s.talk_mask(&self.show.members[s.member]);
            let mut partners = [0usize; MAX_CALLS];
            let mut n_partners = 0;
            for c in self.calls.list.iter().filter(|c| c.carries_from(s.id)) {
                if let Some(&p) = index.get(&c.peer(s.id))
                    && n_partners < MAX_CALLS
                {
                    partners[n_partners] = p;
                    n_partners += 1;
                }
            }
            if channels == 0 && n_partners == 0 {
                continue;
            }
            let frame = scratch.talkers.len();
            if frame == scratch.frames.len() {
                scratch.frames.push([0.0; FRAME]);
            }
            for (d, &x) in scratch.frames[frame].iter_mut().zip(input.iter()) {
                *d = if x.is_finite() {
                    x.clamp(-MAX_INPUT, MAX_INPUT)
                } else {
                    0.0
                };
            }
            scratch.talkers.push(Talker {
                slot,
                person: s.person,
                channels,
                partners,
                n_partners,
                frame,
            });
        }

        let release = self.release;
        for (slot, l) in self.sessions.iter_mut().enumerate() {
            let buf = out.entry(l.id).or_insert([0.0; 2 * FRAME]);
            buf.fill(0.0);
            let listen = l.listen & self.show.members[l.member].listen;
            let pans = &self.show.members[l.member].pan;
            let mut silent = true;
            for t in &scratch.talkers {
                // Never self: the same session, or another device of the same person.
                if t.slot == slot || (l.person.is_some() && l.person == t.person) {
                    continue;
                }
                // Loudest route wins; the talker is summed once.
                let mut gain = 0.0f32;
                let mut pan = 0.0f32;
                let mut routed = false;
                let mut routes = t.channels & listen;
                while routes != 0 {
                    let i = routes.trailing_zeros() as usize;
                    routes &= routes - 1;
                    if !routed || l.gain[i] > gain {
                        gain = l.gain[i];
                        pan = pans[i];
                        routed = true;
                    }
                }
                if t.partners[..t.n_partners].contains(&slot) && (!routed || 1.0 > gain) {
                    gain = 1.0;
                    pan = 0.0;
                    routed = true;
                }
                if !routed {
                    continue;
                }
                silent = false;
                let left = gain * (1.0 - pan).min(1.0);
                let right = gain * (1.0 + pan).min(1.0);
                for (o, &x) in buf
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(scratch.frames[t.frame].iter())
                {
                    o[0] += x * left;
                    o[1] += x * right;
                }
            }
            l.limiter.process(buf, silent, release);
        }
    }
}
