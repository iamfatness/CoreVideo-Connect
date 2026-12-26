//! Comms ear (spec 7, owner 2026-12-24): Both, Left or Right. Left and Right fold the whole
//! Connect output to mono ((L + R) / 2) in that ear only, the other ear silent; Both is the stereo
//! mix unchanged (bit for bit). Every change ramps linearly over 480 samples (10 ms, as the web
//! panel's `EAR_RAMP_S`), so it never clicks.

use super::FRAME;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, uniffi::Enum)]
#[repr(u32)]
pub enum Ear {
    #[default]
    Both = 0,
    Left = 1,
    Right = 2,
}

impl Ear {
    pub(crate) fn from_u32(v: u32) -> Ear {
        match v {
            1 => Ear::Left,
            2 => Ear::Right,
            _ => Ear::Both,
        }
    }

    /// `[ll, lr, rl, rr]`: out L = ll * L + lr * R, out R = rl * L + rr * R.
    fn matrix(self) -> [f32; 4] {
        match self {
            Ear::Both => [1.0, 0.0, 0.0, 1.0],
            Ear::Left => [0.5, 0.5, 0.0, 0.0],
            Ear::Right => [0.0, 0.0, 0.5, 0.5],
        }
    }
}

const IDENTITY: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

pub struct EarFold {
    from: [f32; 4],
    to: [f32; 4],
    /// Samples into the ramp; [`FRAME`] = done.
    pos: usize,
}

impl Default for EarFold {
    fn default() -> Self {
        Self::new()
    }
}

impl EarFold {
    /// Both, no ramp pending.
    pub fn new() -> Self {
        Self {
            from: IDENTITY,
            to: IDENTITY,
            pos: FRAME,
        }
    }

    fn current(&self) -> [f32; 4] {
        if self.pos >= FRAME {
            return self.to;
        }
        let t = self.pos as f32 / FRAME as f32;
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * t)
    }

    /// Moves to `ear` over the next 480 samples (from wherever a ramp in progress is).
    pub fn set(&mut self, ear: Ear) {
        let to = ear.matrix();
        if to == self.to {
            return;
        }
        self.from = self.current();
        self.to = to;
        self.pos = 0;
    }

    /// Folds interleaved stereo `lr` in place.
    pub fn apply(&mut self, lr: &mut [f32]) {
        for frame in lr.as_chunks_mut::<2>().0 {
            let m = if self.pos < FRAME {
                self.pos += 1;
                let t = self.pos as f32 / FRAME as f32;
                std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * t)
            } else if self.to == IDENTITY {
                // Both, settled: untouched.
                return;
            } else {
                self.to
            };
            let (l, r) = (frame[0], frame[1]);
            frame[0] = m[0] * l + m[1] * r;
            frame[1] = m[2] * l + m[3] * r;
        }
    }
}
