//! The 10 ms tick: one personal mix-minus per listener, computed once per group of listeners whose
//! mixes are identical (spec section 6: same listen set, no own voice in it, same gains share one
//! encoder).

use std::collections::HashMap;

use connect_proto::{CallId, Reply, SessionId};

use crate::calls::MAX_CALLS;
use crate::feeds::{FEEDS, FeedMask};
use crate::ifb::IfbMask;
use crate::limiter::Limiter;
use crate::state::{CHANNELS, Mask, MemberTable, Session};
use crate::{FRAME, Mixer};

/// Which mix a session's downlink carries after the last [`Mixer::mix`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stream {
    /// Its own mix: its own voice, its own feed, a call, an IFB or a duck reaches it; it could not
    /// join a shared mix without a break in its stream; or sharing is off.
    Own,
    /// The shared mix with this id ([`Mixer::shared_mix`]): every session on it gets the same
    /// samples, so one encoder serves them all. Ids are never reused; a shared mix that had no
    /// session at the end of a tick is gone, so an id seen for the first time is a new mix.
    Shared(u64),
}

/// The stream a new shared mix continues ([`Mixer::shared_origin`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Nothing: its first session had no stream yet.
    New,
    /// That session's own stream.
    Own(SessionId),
    /// That shared mix's stream.
    Shared(u64),
}

/// Peak under -50 dBFS counts as silent for the stream-switch rule.
const QUIET: f32 = 0.003_162_278;
/// Ticks of silence (both sides) before a session may switch onto a shared mix already in use.
/// Measured (connect-server `codec::tests::switch_click_report`, speech-like signal): after 2
/// silent ticks the decoded switch still differs by -23 dBFS peak (the decoder's output lags the
/// input), after 3 by -41 dBFS, after 5 by -90 dBFS (nothing).
pub const QUIET_TICKS: u8 = 5;

/// Everything that decides a listener's mix when nothing of its own reaches it.
#[derive(Clone, PartialEq)]
pub(crate) struct Key {
    listen: Mask,
    /// Listen gain and pan per channel; only the `listen` bits are set (the rest are 0).
    gain: [f32; CHANNELS],
    pan: [f32; CHANNELS],
    feeds: FeedMask,
    feed_gain: [f32; FEEDS],
    feed_pan: [f32; FEEDS],
}

impl Key {
    fn of(
        listen: Mask,
        gains: &[f32; CHANNELS],
        pans: &[f32; CHANNELS],
        feeds: FeedMask,
        feed_gains: &[f32; FEEDS],
        feed_pans: &[f32; FEEDS],
    ) -> Key {
        let mut k = Key {
            listen,
            gain: [0.0; CHANNELS],
            pan: [0.0; CHANNELS],
            feeds,
            feed_gain: [0.0; FEEDS],
            feed_pan: [0.0; FEEDS],
        };
        let mut bits = listen;
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            k.gain[i] = gains[i];
            k.pan[i] = pans[i];
        }
        let mut bits = feeds;
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            k.feed_gain[i] = feed_gains[i];
            k.feed_pan[i] = feed_pans[i];
        }
        k
    }

    /// FNV-1a over the key's words.
    fn hash(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut eat = |w: u64| {
            h ^= w;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        };
        eat(self.listen as u64);
        eat((self.listen >> 64) as u64);
        let mut bits = self.listen;
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            eat(((self.gain[i].to_bits() as u64) << 32) | self.pan[i].to_bits() as u64);
        }
        eat(self.feeds);
        let mut bits = self.feeds;
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            eat(((self.feed_gain[i].to_bits() as u64) << 32) | self.feed_pan[i].to_bits() as u64);
        }
        h
    }
}

/// One shared mix.
pub(crate) struct Group {
    id: u64,
    hash: u64,
    key: Key,
    limiter: Limiter,
    buf: [f32; 2 * FRAME],
    /// Sessions on it this tick.
    members: usize,
    /// Created this tick.
    fresh: bool,
    /// The stream it continues (set by its first session).
    origin: Origin,
    /// Consecutive ticks its output was under -50 dBFS.
    quiet: u8,
}

/// The shared mixes, kept across ticks (their limiters carry state).
pub(crate) struct Groups {
    list: Vec<Group>,
    /// Key hash to index in `list`.
    by_hash: HashMap<u64, usize>,
    next_id: u64,
    /// Off: every session gets its own mix (tests compare both ways).
    pub(crate) enabled: bool,
}

impl Groups {
    pub fn new() -> Groups {
        Groups {
            list: Vec::new(),
            by_hash: HashMap::new(),
            next_id: 1,
            enabled: true,
        }
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        self.list.iter().position(|g| g.id == id)
    }

    /// Drops the mixes nobody is on after this tick; none is fresh any more.
    fn retire_unused(&mut self) {
        if self.list.iter().any(|g| g.members == 0) {
            self.list.retain(|g| g.members > 0);
            self.by_hash.clear();
            for (i, g) in self.list.iter().enumerate() {
                self.by_hash.insert(g.hash, i);
            }
        }
        for g in &mut self.list {
            g.fresh = false;
        }
    }
}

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
    ///
    /// Shared mixes: listeners whose mix is identical this tick (same listen set, gains and pans,
    /// same feed listens, levels and pans; no own voice or own feed, no call, no IFB keyed to their
    /// member, no duck) share one mix and one limiter: [`Mixer::stream`] says which and
    /// [`Mixer::shared_mix`] has its samples, the same as each of its sessions' `out`. A session
    /// joins a shared mix only where its downlink stays continuous (see the join rule in the code);
    /// a session leaving a shared mix takes its limiter state.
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
        let quiet_below = QUIET;

        // Which mix each listener gets, and every listener's reply target (whatever its stream).
        let groups = &mut self.groups;
        for g in &mut groups.list {
            g.members = 0;
        }
        for (slot, l) in self.sessions.iter_mut().enumerate() {
            let member = &self.show.members[l.member];
            let listen = l.listen & member.listen;
            if let Some(r) = reply_for(scratch, slot, l, member, listen) {
                l.reply = Some(r);
            }
            let feed_listen = l.feed_listen & member.feeds;
            let alone = !groups.enabled
                || l.duck != 1.0
                // An IFB to its member is keyed: an IFB route or the duck applies.
                || (member.talent_of != 0
                    && scratch.keyers.iter().any(|k| k.ifbs & member.talent_of != 0))
                || scratch.talkers.iter().any(|t| {
                    let me = t.slot == slot || (l.person.is_some() && l.person == t.person);
                    (me && t.channels & listen != 0) || t.partners[..t.n_partners].contains(&slot)
                })
                || scratch.feeds.iter().any(|f| {
                    f.bit & feed_listen != 0
                        && (f.slot == slot || (l.person.is_some() && l.person == f.person))
                });
            let target = if alone {
                None
            } else {
                let key = Key::of(
                    listen,
                    &l.gain,
                    &member.pan,
                    feed_listen,
                    &l.feed_gain,
                    &l.feed_pan,
                );
                let hash = key.hash();
                match groups.by_hash.get(&hash) {
                    // A hash collision with a different key: this listener mixes alone.
                    Some(&i) => (groups.list[i].key == key).then_some(i),
                    None => {
                        let i = groups.list.len();
                        let id = groups.next_id;
                        groups.next_id += 1;
                        groups.list.push(Group {
                            id,
                            hash,
                            key,
                            limiter: Limiter::new(),
                            buf: [0.0; 2 * FRAME],
                            members: 0,
                            fresh: true,
                            origin: Origin::New,
                            quiet: 0,
                        });
                        groups.by_hash.insert(hash, i);
                        Some(i)
                    }
                }
            };
            let prev = match l.stream {
                Stream::Shared(id) => groups.index_of(id),
                Stream::Own => None,
            };
            let from = match l.stream {
                Stream::Shared(id) => Origin::Shared(id),
                Stream::Own if l.mixed => Origin::Own(l.id),
                Stream::Own => Origin::New,
            };
            // Switching a listener's Opus stream to an encoder that coded different audio clicks,
            // so a session joins a shared mix only when that is seamless: it stays on its mix; it
            // starts a new mix (the node continues its encoder there); it comes from the stream a
            // new mix continues; it has had no stream yet; or both it and the mix were silent
            // (under -50 dBFS) for the last QUIET_TICKS ticks. Otherwise it mixes alone (cost only).
            let join = target.filter(|&i| {
                let g = &groups.list[i];
                Some(i) == prev
                    || (g.fresh && g.members == 0)
                    || (g.fresh && g.origin == from)
                    || from == Origin::New
                    || (!g.fresh && l.quiet >= QUIET_TICKS && g.quiet >= QUIET_TICKS)
            });
            match join {
                Some(i) => {
                    if groups.list[i].fresh && groups.list[i].members == 0 {
                        // It continues this session's stream: limiter state too.
                        let lim = match prev {
                            Some(p) => groups.list[p].limiter,
                            None => l.limiter,
                        };
                        groups.list[i].origin = from;
                        groups.list[i].limiter = lim;
                    }
                    groups.list[i].members += 1;
                    l.stream = Stream::Shared(groups.list[i].id);
                }
                None => {
                    if let Some(p) = prev {
                        l.limiter = groups.list[p].limiter;
                    }
                    l.stream = Stream::Own;
                }
            }
            l.mixed = true;
        }

        // The shared mixes: voice with no exclusion and no call or IFB route, then feeds at an
        // unducked 1.0, exactly as each member's own mix would sum them.
        for g in groups.list.iter_mut().filter(|g| g.members > 0) {
            let k = &g.key;
            let buf = &mut g.buf;
            buf.fill(0.0);
            let mut silent = true;
            for t in &scratch.talkers {
                let mut gain = 0.0f32;
                let mut pan = 0.0f32;
                let mut routed = false;
                let mut routes = t.channels & k.listen;
                while routes != 0 {
                    let i = routes.trailing_zeros() as usize;
                    routes &= routes - 1;
                    if !routed || k.gain[i] > gain {
                        gain = k.gain[i];
                        pan = k.pan[i];
                        routed = true;
                    }
                }
                if !routed {
                    continue;
                }
                silent = false;
                add_panned(buf, &scratch.frames[t.frame], gain, pan);
            }
            if k.feeds != 0 {
                let mut fed = false;
                let mix = &mut scratch.feed_mix;
                for f in &scratch.feeds {
                    if f.bit & k.feeds == 0 {
                        continue;
                    }
                    if !fed {
                        mix.fill(0.0);
                        fed = true;
                    }
                    add_panned(
                        mix,
                        &scratch.feed_frames[f.frame],
                        k.feed_gain[f.index],
                        k.feed_pan[f.index],
                    );
                }
                if fed {
                    silent = false;
                    for (o, m) in buf
                        .as_chunks_mut::<2>()
                        .0
                        .iter_mut()
                        .zip(mix.as_chunks::<2>().0.iter())
                    {
                        o[0] += m[0] * 1.0;
                        o[1] += m[1] * 1.0;
                    }
                }
            }
            g.limiter.process(buf, silent, release);
            g.quiet = if peak(buf) < quiet_below {
                g.quiet.saturating_add(1)
            } else {
                0
            };
        }

        for (slot, l) in self.sessions.iter_mut().enumerate() {
            let buf = out.entry(l.id).or_insert([0.0; 2 * FRAME]);
            if let Stream::Shared(id) = l.stream {
                match groups.list.iter().find(|g| g.id == id) {
                    Some(g) => {
                        buf.copy_from_slice(&g.buf);
                        // Its own history: a session newer than the mix has fewer quiet ticks.
                        l.quiet = if g.quiet > 0 {
                            l.quiet.saturating_add(1)
                        } else {
                            0
                        };
                    }
                    None => buf.fill(0.0),
                }
                continue;
            }
            buf.fill(0.0);
            let member = &self.show.members[l.member];
            let listen = l.listen & member.listen;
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
                        pan = member.pan[i];
                        routed = true;
                    }
                }
                let call = t.partners[..t.n_partners].contains(&slot);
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
            l.quiet = if peak(buf) < quiet_below {
                l.quiet.saturating_add(1)
            } else {
                0
            };
        }
        groups.retire_unused();
    }

    /// Which mix `s`'s downlink carries after the last [`Mixer::mix`] (`None` for an unknown
    /// session; [`Stream::Own`] before its first tick).
    pub fn stream(&self, s: SessionId) -> Option<Stream> {
        self.index.get(&s).map(|&slot| self.sessions[slot].stream)
    }

    /// The shared mixes of the last [`Mixer::mix`]: id, samples and how many sessions are on it.
    pub fn shared(&self) -> impl Iterator<Item = (u64, &[f32; 2 * FRAME], usize)> {
        self.groups
            .list
            .iter()
            .filter(|g| g.members > 0)
            .map(|g| (g.id, &g.buf, g.members))
    }

    /// The samples of shared mix `id` from the last [`Mixer::mix`].
    pub fn shared_mix(&self, id: u64) -> Option<&[f32; 2 * FRAME]> {
        self.groups
            .list
            .iter()
            .find(|g| g.id == id && g.members > 0)
            .map(|g| &g.buf)
    }

    /// The stream shared mix `id` continues: the node starts its encoder as a copy of that
    /// stream's encoder, so the session that started the mix hears no break.
    pub fn shared_origin(&self, id: u64) -> Option<Origin> {
        self.groups
            .list
            .iter()
            .find(|g| g.id == id && g.members > 0)
            .map(|g| g.origin)
    }

    /// Turns sharing off (every session mixes alone, [`Stream::Own`]) or back on. On by default;
    /// tests compare both.
    #[doc(hidden)]
    pub fn set_sharing(&mut self, on: bool) {
        self.groups.enabled = on;
    }
}

/// The reply candidate a listener gets this tick from the talkers (see [`Mixer::mix`]).
fn reply_for(
    scratch: &Scratch,
    slot: usize,
    l: &Session,
    member: &MemberTable,
    listen: Mask,
) -> Option<Reply> {
    let mut reply: Option<(f32, Reply)> = None;
    for t in &scratch.talkers {
        if t.slot == slot || (l.person.is_some() && l.person == t.person) {
            continue;
        }
        let mut routes = t.channels & listen & member.talk;
        while routes != 0 {
            let i = routes.trailing_zeros() as usize;
            routes &= routes - 1;
            let r = Reply::Channel {
                channel: i as u16 + 1,
                from: t.id,
            };
            if better_reply(l.gain[i], &r, &reply) {
                reply = Some((l.gain[i], r));
            }
        }
        if let Some(k) = t.partners[..t.n_partners].iter().position(|&p| p == slot) {
            let r = Reply::Call {
                call: t.calls[k],
                from: t.id,
            };
            if better_reply(1.0, &r, &reply) {
                reply = Some((1.0, r));
            }
        }
    }
    reply.map(|(_, r)| r)
}

fn peak(buf: &[f32; 2 * FRAME]) -> f32 {
    buf.iter().fold(0.0f32, |a, s| a.max(s.abs()))
}
