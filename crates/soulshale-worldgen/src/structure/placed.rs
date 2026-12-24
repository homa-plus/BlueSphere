//! [`Placed`]: what placing a structure piece changes about it.

use std::fmt;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

/// Where a piece settled when it was placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settled {
    /// The lowest block of its box.
    pub min_y: i32,
    /// The height the piece keeps in its own data (`HPos`, `TPY`).
    pub height: i32,
}

/// The changes a piece makes to itself while it is placed, which the chunks placed later and the
/// start's NBT see (as in Vanilla): the height it settled at and what it placed only once.
///
/// Atomics and no lock: chunks far enough apart place one structure at the same time, on workers
/// at the idle priority and on a world thread that loads a chunk at once. The world thread must
/// not wait for a worker that has no core.
pub struct Placed {
    /// [`Settled`] as two halves; [`UNSETTLED`] before.
    settled: AtomicU64,
    /// One bit per chest, spawner or mob placed already; each piece type numbers its own.
    done: AtomicU8,
}

/// No [`Settled`] encodes to it: no height is `i32::MIN`.
const UNSETTLED: u64 = i32::MIN.cast_unsigned() as u64;

fn encode(at: Settled) -> u64 {
    (u64::from(at.min_y.cast_unsigned()) << 32) | u64::from(at.height.cast_unsigned())
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "takes the two halves apart again"
)]
fn decode(bits: u64) -> Option<Settled> {
    (bits != UNSETTLED).then_some(Settled {
        min_y: ((bits >> 32) as u32).cast_signed(),
        height: (bits as u32).cast_signed(),
    })
}

impl Placed {
    /// Where the piece settled last, if it did.
    pub fn settled(&self) -> Option<Settled> {
        decode(self.settled.load(Ordering::Relaxed))
    }

    /// The piece stands at `at` now, wherever it stood before.
    pub fn settle(&self, at: Settled) {
        self.settled.store(encode(at), Ordering::Relaxed);
    }

    /// Settles the piece at `at` unless it stands at a height that `keeps` already; returns
    /// where it stands, and whether that is `at` by this call. Of two chunks that ask at the
    /// same time both get the same answer.
    pub fn settle_once(&self, at: Settled, keeps: impl Fn(Settled) -> bool) -> (Settled, bool) {
        let settle = |bits| match decode(bits) {
            Some(before) if keeps(before) => None,
            _ => Some(encode(at)),
        };
        let before = self
            .settled
            .try_update(Ordering::Relaxed, Ordering::Relaxed, settle);
        match before.map_err(decode) {
            Err(Some(before)) => (before, false),
            _ => (at, true),
        }
    }

    /// Whether the part with this bit was placed.
    pub fn is_done(&self, bit: u8) -> bool {
        self.done.load(Ordering::Relaxed) & bit != 0
    }

    /// The part with this bit is placed now; whether it was not before.
    pub fn set_done(&self, bit: u8) -> bool {
        self.done.fetch_or(bit, Ordering::Relaxed) & bit == 0
    }

    /// Adds the parts `other`, a copy of this piece, placed.
    pub fn add_done(&self, other: &Self) {
        self.done
            .fetch_or(other.done.load(Ordering::Relaxed), Ordering::Relaxed);
    }
}

impl Default for Placed {
    fn default() -> Self {
        Self {
            settled: AtomicU64::new(UNSETTLED),
            done: AtomicU8::new(0),
        }
    }
}

impl Clone for Placed {
    fn clone(&self) -> Self {
        Self {
            settled: AtomicU64::new(self.settled.load(Ordering::Relaxed)),
            done: AtomicU8::new(self.done.load(Ordering::Relaxed)),
        }
    }
}

impl fmt::Debug for Placed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Placed")
            .field("settled", &self.settled())
            .field("done", &self.done.load(Ordering::Relaxed))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{Placed, Settled};

    #[test]
    fn the_first_height_stays_unless_it_does_not_count() {
        let placed = Placed::default();
        assert_eq!(placed.settled(), None);
        let at = |min_y, height| Settled { min_y, height };
        let keeps = |s: Settled| s.height >= 0;
        // Vanilla settles again after a negative height.
        assert_eq!(placed.settle_once(at(-9, -7), keeps), (at(-9, -7), true));
        assert_eq!(placed.settle_once(at(-1, 0), keeps), (at(-1, 0), true));
        assert_eq!(placed.settle_once(at(70, 71), keeps), (at(-1, 0), false));
        assert_eq!(placed.clone().settled(), Some(at(-1, 0)));
    }
}
