//! IFB: a key that talks into one talent member's ear (a 0 dB centre route under the loudest-route
//! rule) and, while keyed, ducks every feed that talent hears by the show's `ifb_duck_db`.

use connect_proto::{IfbId, KeyAction, MAX_IFBS, SessionId};

use crate::{MixError, Mixer};

/// One bit per IFB id: bit `id - 1`.
pub(crate) type IfbMask = u32;

/// The mask bit for an IFB id, or `None` outside `1..=32`.
pub(crate) fn ifb_bit(i: IfbId) -> Option<IfbMask> {
    (1..=MAX_IFBS as IfbId)
        .contains(&i)
        .then(|| 1u32 << (i - 1))
}

impl Mixer {
    /// IFB key. `NotPermitted` (state unchanged) unless `ifb` is in the member's `ifb_talk` and the
    /// show has it.
    pub fn ifb_key(&mut self, s: SessionId, ifb: IfbId, a: KeyAction) -> Result<(), MixError> {
        let slot = self.slot(s)?;
        let session = &mut self.sessions[slot];
        let talk = self.show.members[session.member].ifb_talk;
        let b = ifb_bit(ifb)
            .filter(|b| talk & b != 0)
            .ok_or(MixError::NotPermitted)?;
        match a {
            KeyAction::Down => session.ifb_down |= b,
            KeyAction::Up => session.ifb_down &= !b,
            KeyAction::Latch => session.ifb_latched |= b,
            KeyAction::Unlatch => session.ifb_latched &= !b,
        }
        session.unkill(a);
        Ok(())
    }
}
