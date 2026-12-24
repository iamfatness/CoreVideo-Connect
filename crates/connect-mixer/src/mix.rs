//! The 10 ms tick: one personal mix-minus per listener.

use std::collections::HashMap;

use connect_proto::{CallId, Reply, SessionId};

use crate::calls::MAX_CALLS;
use crate::feeds::{FEEDS, FeedMask};
use crate::ifb::IfbMask;
use crate::state::Mask;
use crate::{FRAME, Mixer};

/// Largest input sample magnitude mixed; decoded Opus stays within +/-1, so this only bounds garbage.
const MAX_INPUT: f32 = 4.0;

/// A session whose voice counts this tick, with its routes computed once.
#[derive(Clone, Copy)]
pub(crate) struct Talker {
    slot: usize,
    id: SessionId,
    person: Option<usize>,
    /// Channels it talks on (keyed and permitted).
    channels: Mask,
    /// IFBs it keys (keyed and permitted).
    ifbs: IfbMask,
    /// Session slots its call voice reaches (active call, own call key down), and those calls.
    partners: [usize; MAX_CALLS],
    calls: [CallId; MAX_CALLS],
    n_partners: usize,
    /// Index into `Scratch::frames`.
    frame: usize,
}

/// A feed with a publishing session that sent input this tick.
#[derive(Clone, Copy)]
pub(crate) struct FeedSource {
    /// The feed's mask bit.
    bit: FeedMask,
    /// Index `id - 1`.
    index: usize,
    /// The publisher's session slot and person.
    slot: usize,
    person: Option<usize>,
    /// Index into `Scratch::feed_frames`.
    frame: usize,
}

/// A session keying at least one permitted IFB this tick (with or without voice input).
#[derive(Clone, Copy)]
pub(crate) struct Keyer {
    slot: usize,
    person: Option<usize>,
    ifbs: IfbMask,
}

/// Buffers reused from tick to tick so the steady state allocates nothing.
pub(crate) struct Scratch {
    talkers: Vec<Talker>,
    keyers: Vec<Keyer>,
    frames: Vec<[f32; FRAME]>,
    feeds: Vec<FeedSource>,
    feed_frames: Vec<[f32; FRAME]>,
    /// One listener's feeds, summed before the duck.
    feed_mix: [f32; 2 * FRAME],
}

impl Scratch {
    pub fn new() -> Scratch {
        Scratch {
            talkers: Vec::new(),
            keyers: Vec::new(),
            frames: Vec::new(),
            feeds: Vec::with_capacity(FEEDS),
            feed_frames: Vec::new(),
            feed_mix: [0.0; 2 * FRAME],
        }
    }
}

/// Copies `input` into `frame`: non-finite samples become 0.0, the rest are clamped to +/-4.0.
fn sanitize(frame: &mut [f32; FRAME], input: &[f32; FRAME]) {
    for (d, &x) in frame.iter_mut().zip(input.iter()) {
        *d = if x.is_finite() {
            x.clamp(-MAX_INPUT, MAX_INPUT)
        } else {
            0.0
        };
    }
}

/// Whether reply candidate `(gain, r)` beats the current best: louder; at equal gain a channel
/// before a call; then the lower channel (or call) id; then the lower talker session.
fn better_reply(gain: f32, r: &Reply, best: &Option<(f32, Reply)>) -> bool {
    let Some((best_gain, best)) = best else {
        return true;
    };
    if gain != *best_gain {
        return gain > *best_gain;
    }
    match (r, best) {
        (Reply::Channel { .. }, Reply::Call { .. }) => true,
        (Reply::Call { .. }, Reply::Channel { .. }) => false,
        (
            Reply::Channel { channel, from },
            Reply::Channel {
                channel: c,
                from: f,
            },
        ) => (channel, from) < (c, f),
        (Reply::Call { call, from }, Reply::Call { call: c, from: f }) => (call, from) < (c, f),
    }
}

/// Adds `x` into the interleaved stereo `out` at `gain` and `pan`.
fn add_panned(out: &mut [f32; 2 * FRAME], x: &[f32; FRAME], gain: f32, pan: f32) {
    let left = gain * (1.0 - pan).min(1.0);
    let right = gain * (1.0 + pan).min(1.0);
    for (o, &x) in out.as_chunks_mut::<2>().0.iter_mut().zip(x.iter()) {
        o[0] += x * left;
        o[1] += x * right;
    }
}

impl Mixer {
    /// Mixes one tick. `voice` holds each session's decoded mono mic frame and `feeds` each session's
    /// decoded feed-track frame (missing = silent). Voice from a session that is not keyed on a
    /// permitted channel or IFB or in an active call with its call key down is ignored, and so is feed
    /// input from a session that does not publish a feed. `out` ends up with exactly one interleaved
    /// stereo frame per live session; entries for sessions that have left are removed. Allocates only
    /// when a new session first appears in `out` or more sessions talk (or publish) at once than ever
    /// before.
    ///
    /// Input samples that are not finite (NaN, infinity) are taken as 0.0 and the rest are clamped to
    /// +/-4.0, so one broken input cannot poison the sum for other talkers.
    ///
    /// Tie-breaks when a talker reaches a listener by several routes at the same gain: among channel
    /// routes the lowest channel id wins (its pan is used); a channel route beats an equal-gain (0 dB)
    /// call or IFB route, which replaces the channel route only when strictly louder.
    ///
    /// Feeds are summed after voice, before the limiter. Each listener's duck gain moves linearly from
    /// its previous value to this tick's target (the show's duck while a session that is not the
    /// listener's self keys an IFB to its member, else 1.0) across the tick's samples, reaching the
    /// target on the last one.
    ///
    /// Reply target: for each listener, the candidates this tick are every channel route from a
    /// talker on a channel the listener's member may talk on (at the listener's gain for it) and
    /// every active call carrying a talker's voice to the listener (0 dB). The best becomes the
    /// listener's reply target: the loudest; at equal gain a channel beats a call (a call wins only
    /// when strictly louder); then the lower channel (or call) id; then the lower talker session.
    /// With no candidate the target stays. IFB routes and listen-only channels are never targets.
    /// A killed session's voice is never mixed.
    pub fn mix(
        &mut self,
        voice: &HashMap<SessionId, [f32; FRAME]>,
        feeds: &HashMap<SessionId, [f32; FRAME]>,
        out: &mut HashMap<SessionId, [f32; 2 * FRAME]>,
    ) {
        let index = &self.index;
        out.retain(|s, _| index.contains_key(s));

        // Talkers and their route sets, once per tick; and every session keying an IFB.
        let scratch = &mut self.scratch;
        scratch.talkers.clear();
        scratch.keyers.clear();
        for (slot, s) in self.sessions.iter().enumerate() {
            let t = &self.show.members[s.member];
            let ifbs = s.ifb_mask(t);
            if ifbs != 0 {
                scratch.keyers.push(Keyer {
                    slot,
                    person: s.person,
                    ifbs,
                });
            }
            let Some(input) = voice.get(&s.id) else {
                continue;
            };
            if s.killed {
                continue;
            }
            let channels = s.talk_mask(t);
            let mut partners = [0usize; MAX_CALLS];
            let mut calls = [0 as CallId; MAX_CALLS];
            let mut n_partners = 0;
            for c in self.calls.list.iter().filter(|c| c.carries_from(s.id)) {
                if let Some(&p) = index.get(&c.peer(s.id))
                    && n_partners < MAX_CALLS
                {
                    partners[n_partners] = p;
                    calls[n_partners] = c.id;
                    n_partners += 1;
                }
            }
            if channels == 0 && ifbs == 0 && n_partners == 0 {
                continue;
            }
            let frame = scratch.talkers.len();
            if frame == scratch.frames.len() {
                scratch.frames.push([0.0; FRAME]);
            }
            sanitize(&mut scratch.frames[frame], input);
            scratch.talkers.push(Talker {
                slot,
                id: s.id,
                person: s.person,
                channels,
                ifbs,
                partners,
                calls,
                n_partners,
                frame,
            });
        }

        // Published feeds that sent input this tick. The publisher's member is checked again here:
        // a stale publisher entry can never open a route.
        scratch.feeds.clear();
        for (i, publisher) in self.publishers.by_feed.iter().enumerate() {
            let Some(p) = *publisher else { continue };
            let Some(&slot) = index.get(&p) else { continue };
            let bit = 1u64 << i;
            let s = &self.sessions[slot];
            if self.show.members[s.member].publishes & bit == 0 {
                continue;
            }
            let Some(input) = feeds.get(&p) else { continue };
            let frame = scratch.feeds.len();
            if frame == scratch.feed_frames.len() {
                scratch.feed_frames.push([0.0; FRAME]);
            }
            sanitize(&mut scratch.feed_frames[frame], input);
            scratch.feeds.push(FeedSource {
                bit,
                index: i,
                slot,
                person: s.person,
                frame,
            });
        }

        let release = self.release;
        let duck_gain = self.show.duck_gain;
        for (slot, l) in self.sessions.iter_mut().enumerate() {
            let buf = out.entry(l.id).or_insert([0.0; 2 * FRAME]);
            buf.fill(0.0);
            let member = &self.show.members[l.member];
            let listen = l.listen & member.listen;
            let mut silent = true;
            let mut reply: Option<(f32, Reply)> = None;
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
                        pan = member.pan[i];
                        routed = true;
                    }
                    // Reply: only channels the listener's member may talk on.
                    if member.talk & (1u128 << i) != 0 {
                        let r = Reply::Channel {
                            channel: i as u16 + 1,
                            from: t.id,
                        };
                        if better_reply(l.gain[i], &r, &reply) {
                            reply = Some((l.gain[i], r));
                        }
                    }
                }
                let in_call = t.partners[..t.n_partners].iter().position(|&p| p == slot);
                if let Some(k) = in_call {
                    let r = Reply::Call {
                        call: t.calls[k],
                        from: t.id,
                    };
                    if better_reply(1.0, &r, &reply) {
                        reply = Some((1.0, r));
                    }
                }
                let call = in_call.is_some();
                let ifb = t.ifbs & member.talent_of != 0;
                if (call || ifb) && (!routed || 1.0 > gain) {
                    gain = 1.0;
                    pan = 0.0;
                    routed = true;
                }
                if !routed {
                    continue;
                }
                silent = false;
                add_panned(buf, &scratch.frames[t.frame], gain, pan);
            }
            if let Some((_, r)) = reply {
                l.reply = Some(r);
            }

            // Feeds, after voice: summed, then ducked on a one-tick ramp. The duck follows the
            // voice route's self rule: only a session that is not this listener's self (same
            // session, or same person) keying an IFB to its member ducks it.
            let from = l.duck;
            let ducked = member.talent_of != 0
                && scratch.keyers.iter().any(|k| {
                    k.ifbs & member.talent_of != 0
                        && k.slot != slot
                        && !(l.person.is_some() && l.person == k.person)
                });
            let to = if ducked { duck_gain } else { 1.0 };
            l.duck = to;
            let feed_listen = l.feed_listen & member.feeds;
            let mut fed = false;
            if feed_listen != 0 {
                let mix = &mut scratch.feed_mix;
                for f in &scratch.feeds {
                    if f.bit & feed_listen == 0
                        || f.slot == slot
                        || (l.person.is_some() && l.person == f.person)
                    {
                        continue;
                    }
                    if !fed {
                        mix.fill(0.0);
                        fed = true;
                    }
                    let frame = &scratch.feed_frames[f.frame];
                    add_panned(mix, frame, l.feed_gain[f.index], l.feed_pan[f.index]);
                }
                if fed {
                    silent = false;
                    let step = (to - from) / FRAME as f32;
                    for (n, (o, m)) in buf
                        .as_chunks_mut::<2>()
                        .0
                        .iter_mut()
                        .zip(mix.as_chunks::<2>().0.iter())
                        .enumerate()
                    {
                        let g = if n + 1 == FRAME {
                            to
                        } else {
                            from + step * (n + 1) as f32
                        };
                        o[0] += m[0] * g;
                        o[1] += m[1] * g;
                    }
                }
            }
            l.limiter.process(buf, silent, release);
        }
    }
}
