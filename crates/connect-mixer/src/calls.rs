//! Private calls: member to member, off the party lines.

use connect_proto::{CallId, CallState, SessionId};

/// Most calls one session may be in (ringing or active).
pub const MAX_CALLS: usize = 4;

pub(crate) struct Call {
    pub id: CallId,
    pub from: SessionId,
    pub to: SessionId,
    pub active: bool,
    pub from_key: bool,
    pub to_key: bool,
}

impl Call {
    pub fn has(&self, s: SessionId) -> bool {
        self.from == s || self.to == s
    }

    pub fn peer(&self, s: SessionId) -> SessionId {
        if self.from == s { self.to } else { self.from }
    }

    /// Whether `s`'s voice reaches the other side: the call is active and `s`'s call key is down.
    pub fn carries_from(&self, s: SessionId) -> bool {
        self.active && ((self.from == s && self.from_key) || (self.to == s && self.to_key))
    }

    pub fn state(&self) -> CallState {
        if self.active {
            CallState::Active
        } else {
            CallState::Ringing
        }
    }
}

/// Live calls, in the order they started.
pub(crate) struct Calls {
    pub list: Vec<Call>,
    next: CallId,
}

impl Calls {
    pub fn new() -> Calls {
        Calls {
            list: Vec::new(),
            next: 1,
        }
    }

    pub fn count(&self, s: SessionId) -> usize {
        self.list.iter().filter(|c| c.has(s)).count()
    }

    pub fn between(&self, a: SessionId, b: SessionId) -> bool {
        self.list.iter().any(|c| c.has(a) && c.has(b))
    }

    pub fn contains(&self, id: CallId) -> bool {
        self.list.iter().any(|c| c.id == id)
    }

    pub fn get_mut(&mut self, id: CallId) -> Option<&mut Call> {
        self.list.iter_mut().find(|c| c.id == id)
    }

    /// Starts a ringing call and returns its id: never 0, never one already live.
    pub fn start(&mut self, from: SessionId, to: SessionId) -> CallId {
        while self.next == 0 || self.list.iter().any(|c| c.id == self.next) {
            self.next = self.next.wrapping_add(1);
        }
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        self.list.push(Call {
            id,
            from,
            to,
            active: false,
            from_key: false,
            to_key: false,
        });
        id
    }

    pub fn end(&mut self, id: CallId) {
        self.list.retain(|c| c.id != id);
    }

    pub fn end_all(&mut self, s: SessionId) {
        self.list.retain(|c| !c.has(s));
    }
}
