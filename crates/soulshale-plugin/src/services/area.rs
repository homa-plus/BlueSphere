//! Protection of whole boxes (`soulshale.services` 1.2): what an editor asks before it changes
//! many blocks, and how a provider answers it.

use std::ffi::c_void;
use std::sync::Arc;

use soulshale_abi::services::{
    ProtectionAreaAnswer, ProtectionAreaQuery, ProtectionAreaSpec, protection_action,
    protection_answer, protection_limits,
};
use soulshale_abi::{self as abi, BlockBox, BlockPos, Status, Uuid, status};

use super::{
    Action, Protection, ProtectionProvider, ServicePriority, drop_box, register_protection,
    unregister_protection,
};
use crate::entry::guard;
use crate::error::{ErrorCode, Result};
use crate::raw;
use crate::world::World;

/// What [`may_area`] asks about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AreaAction {
    /// Placing blocks.
    Place,
    /// Breaking blocks.
    Break,
    /// Changing blocks: breaking what is there and placing something else. Allowed where both
    /// are.
    Edit,
}

/// The answer of [`may_area`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AreaAnswer {
    /// Allowed in the whole box.
    Allow,
    /// Allowed nowhere in the box.
    Deny,
    /// Allowed in parts, or, asked without [`DeniedBlocks`], not known.
    Mixed,
}

/// The blocks of a box [`may_area`] denied; reusable for the next box.
#[derive(Clone, Debug, Default)]
pub struct DeniedBlocks {
    area: Option<BlockBox>,
    words: Vec<u64>,
}

impl DeniedBlocks {
    /// None yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the block at `pos` is denied; `false` outside the box asked for.
    pub fn contains(&self, pos: BlockPos) -> bool {
        self.area
            .and_then(|area| index(area, pos))
            .and_then(|i| Some(self.words.get(i / 64)? >> (i % 64) & 1 != 0))
            .unwrap_or(false)
    }

    /// One bit per block of the box, the lowest of the first word first, in the order of block
    /// arrays over a [`BlockBox`] (as `WorldMut::blocks` reads them); a set bit is a denied
    /// block.
    pub fn words(&self) -> &[u64] {
        &self.words
    }
}

/// The blocks per side of a box, x, y and z; `None` unless its corners are in order.
fn sides(area: BlockBox) -> Option<[usize; 3]> {
    let side = |min: i32, max: i32| {
        usize::try_from(i64::from(max) - i64::from(min) + 1)
            .ok()
            .filter(|&side| side > 0)
    };
    Some([
        side(area.min.x, area.max.x)?,
        side(area.min.y, area.max.y)?,
        side(area.min.z, area.max.z)?,
    ])
}

/// The blocks of a box that can have a mask.
fn volume(area: BlockBox) -> Option<usize> {
    let [x, y, z] = sides(area)?;
    x.checked_mul(y)?
        .checked_mul(z)
        .filter(|&v| v <= protection_limits::MAX_MASK_VOLUME as usize)
}

/// The place of a block in the block array of a box.
fn index(area: BlockBox, pos: BlockPos) -> Option<usize> {
    let [size_x, _, size_z] = sides(area)?;
    let within = |min: i32, max: i32, v: i32| {
        (min..=max)
            .contains(&v)
            .then(|| usize::try_from(i64::from(v) - i64::from(min)).ok())
            .flatten()
    };
    let x = within(area.min.x, area.max.x, pos.x)?;
    let y = within(area.min.y, area.max.y, pos.y)?;
    let z = within(area.min.z, area.max.z, pos.z)?;
    Some((y * size_z + z) * size_x + x)
}

/// Whether `player` (`None`: no player) may do `action` in a box, asked at once for all of its
/// blocks. It is a question and enforces nothing. From any thread, several at once.
///
/// Ask it for tools that change many blocks at once for a player, also when an edit is small: a
/// provider may be stricter here than in [`may`](super::may), so a player can be allowed to
/// build by hand but not to use editing tools.
///
/// With `denied` it also tells which blocks are denied, for a box of up to 131,072 blocks (a
/// chunk column 512 blocks high). Ask that from a background thread, never on a tick: a
/// provider without area answers is asked for each block. Without it such a provider is asked
/// for boxes of up to 4096 blocks; above, the answer is [`AreaAnswer::Mixed`].
///
/// An error with [`ErrorCode::Unsupported`] on a server before `soulshale.services` 1.2: ask
/// [`may`](super::may).
pub fn may_area(
    player: Option<Uuid>,
    action: AreaAction,
    world: World,
    area: BlockBox,
    denied: Option<&mut DeniedBlocks>,
) -> Result<AreaAnswer> {
    let query = ProtectionAreaQuery {
        size: abi::size_of::<ProtectionAreaQuery>(),
        action: match action {
            AreaAction::Place => protection_action::PLACE,
            AreaAction::Break => protection_action::BREAK,
            AreaAction::Edit => protection_action::EDIT,
        },
        player: player.unwrap_or(Uuid::from_u128(0)),
        world: world.0,
        area,
    };
    let answer = match denied {
        Some(denied) => {
            denied.area = None;
            denied.words.clear();
            // One word for a box that cannot have a mask: the host says why.
            let words = volume(area).map_or(1, |volume| volume.div_ceil(64));
            denied.words.resize(words, 0);
            let answer = raw::services::may_area(&query, &mut denied.words)?;
            denied.area = Some(area);
            answer
        }
        None => raw::services::may_area(&query, &mut [])?,
    };
    Ok(match answer {
        protection_answer::ALLOW => AreaAnswer::Allow,
        protection_answer::DENY => AreaAnswer::Deny,
        _ => AreaAnswer::Mixed,
    })
}

/// A protection provider's answer for a box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AreaProtection {
    /// The provider decides nowhere in the box; the next one is asked.
    Abstain,
    /// Allowed in the whole box.
    Allow,
    /// Denied in the whole box.
    Deny,
    /// Not the same everywhere: as the [`AreaBlocks`] say, which abstain where neither
    /// [`AreaBlocks::allow`] nor [`AreaBlocks::deny`] was called. Without them it is enough to
    /// say so.
    Mixed,
}

/// What a provider answers for the parts of a box ([`AreaProtection::Mixed`]). A later call
/// counts over an earlier one, so go from the lowest to the highest region.
#[derive(Debug)]
pub struct AreaBlocks<'a> {
    area: BlockBox,
    allow: &'a mut [u64],
    deny: &'a mut [u64],
}

impl AreaBlocks<'_> {
    /// Allows the blocks of `part` inside the box.
    pub fn allow(&mut self, part: BlockBox) {
        self.set(part, true, false);
    }

    /// Denies the blocks of `part` inside the box.
    pub fn deny(&mut self, part: BlockBox) {
        self.set(part, false, true);
    }

    /// Abstains for the blocks of `part` inside the box, as at the start.
    pub fn abstain(&mut self, part: BlockBox) {
        self.set(part, false, false);
    }

    fn set(&mut self, part: BlockBox, allow: bool, deny: bool) {
        let (min, max) = (self.area.min, self.area.max);
        let from = BlockPos {
            x: part.min.x.max(min.x),
            y: part.min.y.max(min.y),
            z: part.min.z.max(min.z),
        };
        let to = BlockPos {
            x: part.max.x.min(max.x),
            y: part.max.y.min(max.y),
            z: part.max.z.min(max.z),
        };
        let Some([len, ..]) = sides(BlockBox { min: from, max: to }) else {
            return;
        };
        for y in from.y..=to.y {
            for z in from.z..=to.z {
                if let Some(at) = index(self.area, BlockPos { x: from.x, y, z }) {
                    fill(self.allow, at, len, allow);
                    fill(self.deny, at, len, deny);
                }
            }
        }
    }
}

/// Sets or clears `len` bits from bit `from` on.
fn fill(bits: &mut [u64], mut from: usize, mut len: usize, on: bool) {
    while len > 0 {
        let bit = from % 64;
        let n = len.min(64 - bit);
        let mask = (u64::MAX >> (64 - n)) << bit;
        let Some(word) = bits.get_mut(from / 64) else {
            return;
        };
        *word = if on { *word | mask } else { *word & !mask };
        from += n;
        len -= n;
    }
}

/// A protection provider that also answers for whole boxes, which editors ask about: much
/// faster than [`ProtectionProvider::check`] for each block, which stays the answer for one.
pub trait AreaProtectionProvider: ProtectionProvider {
    /// Whether `player` (`None`: no player) may do `action`, always [`Action::Place`] or
    /// [`Action::Break`], in `area`. The question comes from tools that change many blocks at
    /// once for a player, so it may be stricter than [`ProtectionProvider::check`], never more
    /// lenient: deny every block `check` denies (to abstain leaves it to the next provider, which
    /// may allow it) and allow only blocks `check` allows. `blocks` takes the parts of a mixed
    /// answer, `None` when nobody wants them.
    /// Called from any thread, also several at once.
    fn check_area(
        &self,
        player: Option<Uuid>,
        action: Action,
        world: World,
        area: BlockBox,
        blocks: Option<&mut AreaBlocks<'_>>,
    ) -> AreaProtection;
}

type AreaBox = Arc<dyn AreaProtectionProvider>;

/// The per-block side of an [`AreaProtectionProvider`].
struct PerBlock(AreaBox);

impl ProtectionProvider for PerBlock {
    fn check(
        &self,
        player: Option<Uuid>,
        action: Action,
        world: World,
        pos: BlockPos,
    ) -> Protection {
        self.0.check(player, action, world, pos)
    }
}

/// Becomes a protection provider with answers for whole boxes; replaces this plugin's earlier
/// provider. [`unregister_protection`] removes both. On a server before `soulshale.services`
/// 1.2, which never asks for boxes, it only answers per block.
pub fn register_area_protection(
    priority: ServicePriority,
    provider: impl AreaProtectionProvider,
) -> Result<()> {
    let provider: AreaBox = Arc::new(provider);
    register_protection(priority, PerBlock(Arc::clone(&provider)))?;
    let user: *mut AreaBox = Box::into_raw(Box::new(provider));
    let spec = ProtectionAreaSpec {
        size: abi::size_of::<ProtectionAreaSpec>(),
        user: user.cast(),
        drop: Some(drop_box::<AreaBox>),
        check,
    };
    // SAFETY: `user` is the box `check` and `drop` expect, and it stays until the host drops it.
    let result = unsafe { raw::services::protection_area_register(&spec) };
    if result.is_err() {
        // SAFETY: refused: the host never frees it, so it is still this call's.
        drop(unsafe { Box::from_raw(user) });
    }
    match result {
        Err(e) if e.code() == ErrorCode::Unsupported => Ok(()),
        Err(e) => {
            let _ = unregister_protection();
            Err(e)
        }
        Ok(()) => Ok(()),
    }
}

unsafe extern "C" fn check(
    user: *mut c_void,
    query: *const ProtectionAreaQuery,
    answer: *mut ProtectionAreaAnswer,
) -> Status {
    guard(|| {
        // SAFETY: `user` is the provider; the arguments are valid for the call.
        let (provider, query, out) =
            unsafe { (&**user.cast::<AreaBox>(), query.as_ref(), answer.as_mut()) };
        let (Some(q), Some(out)) = (query, out) else {
            return status::INVALID_ARGUMENT;
        };
        let action = match q.action {
            protection_action::PLACE => Action::Place,
            protection_action::BREAK => Action::Break,
            _ => return status::UNSUPPORTED,
        };
        let player = (q.player.to_u128() != 0).then_some(q.player);
        // SAFETY: the host's masks are valid for the call and no others point to them.
        let (allow, deny) = unsafe { (out.allow.as_mut_slice(), out.deny.as_mut_slice()) };
        let mut blocks = (!allow.is_empty()).then_some(AreaBlocks {
            area: q.area,
            allow,
            deny,
        });
        out.answer =
            match provider.check_area(player, action, World(q.world), q.area, blocks.as_mut()) {
                AreaProtection::Abstain => protection_answer::ABSTAIN,
                AreaProtection::Allow => protection_answer::ALLOW,
                AreaProtection::Deny => protection_answer::DENY,
                AreaProtection::Mixed => protection_answer::MIXED,
            };
        status::OK
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(min: [i32; 3], max: [i32; 3]) -> BlockBox {
        let pos = |[x, y, z]: [i32; 3]| BlockPos { x, y, z };
        BlockBox {
            min: pos(min),
            max: pos(max),
        }
    }

    /// The parts of a box end up at the bits of their blocks, the last call on top, cut at the
    /// box.
    #[test]
    fn parts_of_a_box_are_its_blocks() {
        let whole = area([-20, 3, 5], [50, 6, 9]);
        let words = volume(whole).map_or(0, |v| v.div_ceil(64));
        let (mut allow, mut deny) = (vec![0; words], vec![0; words]);
        let mut blocks = AreaBlocks {
            area: whole,
            allow: &mut allow,
            deny: &mut deny,
        };
        let denied = area([i32::MIN, 4, 6], [i32::MAX, 5, 7]);
        let allowed = area([0, 5, 7], [70, 9, 9]);
        let open = area([10, 5, 7], [11, 5, 7]);
        blocks.deny(denied);
        blocks.allow(allowed);
        blocks.abstain(open);
        blocks.deny(area([60, 3, 5], [70, 6, 9]));

        let denied_blocks = DeniedBlocks {
            area: Some(whole),
            words: deny,
        };
        let allowed_blocks = DeniedBlocks {
            area: Some(whole),
            words: allow,
        };
        for y in 2..=7 {
            for z in 4..=10 {
                for x in -21..=51 {
                    let pos = BlockPos { x, y, z };
                    let inside = |part| index(whole, pos).and(index(part, pos)).is_some();
                    let allow = inside(allowed) && !inside(open);
                    let deny = inside(denied) && !inside(allowed);
                    assert_eq!(allowed_blocks.contains(pos), allow, "{pos:?}");
                    assert_eq!(denied_blocks.contains(pos), deny, "{pos:?}");
                }
            }
        }
    }

    #[test]
    fn boxes_without_a_mask_have_no_volume() {
        assert_eq!(volume(area([0; 3], [15, 511, 15])), Some(131_072));
        assert_eq!(volume(area([0; 3], [15, 512, 15])), None);
        assert_eq!(volume(area([i32::MIN; 3], [i32::MAX; 3])), None);
        assert_eq!(volume(area([1, 0, 0], [0; 3])), None);
    }
}
