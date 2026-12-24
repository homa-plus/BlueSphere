//! `services.may_area`: the protection providers' answer for a whole box.
//!
//! The chain of providers runs once per action, `EDIT` as `BREAK` and then `PLACE`, by the rule
//! of `may`: each block goes to the next provider until one allows or denies it. Blocks are
//! bits in the order of block arrays over a [`BlockBox`].

use soulshale_abi::services::{
    ProtectionAreaAnswer, ProtectionAreaQuery, ProtectionQuery, protection_action,
    protection_answer, protection_limits,
};
use soulshale_abi::{BlockBox, BlockPos, ItemsMut, Uuid, size_of, status};

use crate::api::{Error, Result};
use crate::services::{AreaAnswers, Called, Protection};

/// Blocks per mask word.
const BITS: usize = u64::BITS as usize;

/// The blocks of the box while a chain of providers runs; only for boxes small enough to look
/// at each block.
struct Blocks<'a> {
    /// Those no provider of the chain decided yet.
    open: Vec<u64>,
    /// Those denied, by this chain or by the one before.
    denied: &'a mut [u64],
    /// What an area provider answers; empty when the caller wants no mask.
    allow: Vec<u64>,
    deny: Vec<u64>,
    volume: usize,
}

impl Blocks<'_> {
    /// All blocks of the box in mask word `word`.
    fn full(&self, word: usize) -> u64 {
        match self.volume - word * BITS {
            left if left >= BITS => u64::MAX,
            left => (1 << left) - 1,
        }
    }

    /// Starts a chain: every block that is not denied already is open.
    fn begin(&mut self) {
        for word in 0..self.denied.len() {
            self.open[word] = self.full(word) & !self.denied[word];
        }
    }

    fn any_open(&self) -> bool {
        self.open.iter().any(|&word| word != 0)
    }

    /// Denies every open block.
    fn deny_open(&mut self) {
        for (denied, open) in self.denied.iter_mut().zip(&mut self.open) {
            *denied |= std::mem::take(open);
        }
    }

    /// Takes over the masks of an area provider: denied where it denies (also where it allows
    /// too), decided where it does either.
    fn merge(&mut self) {
        let answers = self.allow.iter().zip(&self.deny);
        for ((denied, open), (allow, deny)) in
            self.denied.iter_mut().zip(&mut self.open).zip(answers)
        {
            *denied |= *open & deny;
            *open &= !(allow | deny);
        }
    }

    /// The answer for the whole box as of now, with every open block allowed.
    fn whole(&self) -> u32 {
        let denied: usize = self.denied.iter().map(|w| w.count_ones() as usize).sum();
        match denied {
            0 => protection_answer::ALLOW,
            n if n == self.volume => protection_answer::DENY,
            _ => protection_answer::MIXED,
        }
    }
}

/// The number of blocks of a box, `None` unless its corners are in order.
fn volume(area: &BlockBox) -> Option<u128> {
    let side = |min: i32, max: i32| {
        u128::try_from(i64::from(max) - i64::from(min) + 1)
            .ok()
            .filter(|&side| side > 0)
    };
    Some(
        side(area.min.x, area.max.x)?
            * side(area.min.y, area.max.y)?
            * side(area.min.z, area.max.z)?,
    )
}

/// `may_area` with the providers in the order they are asked.
pub(super) fn may_area(
    providers: &[Called<Protection>],
    query: &ProtectionAreaQuery,
    denied: &mut [u64],
) -> Result<u32> {
    let actions: &[u32] = match query.action {
        protection_action::PLACE => &[protection_action::PLACE],
        protection_action::BREAK => &[protection_action::BREAK],
        protection_action::EDIT => &[protection_action::BREAK, protection_action::PLACE],
        _ => return Err(Error::invalid("the action is not one for areas")),
    };
    let volume = volume(&query.area)
        .ok_or_else(|| Error::invalid("the corners of the box are not in order"))?;
    let within = |limit: u32| {
        usize::try_from(volume)
            .ok()
            .filter(|&v| v <= limit as usize)
    };
    let mask = !denied.is_empty();
    let volume = if mask {
        let volume = within(protection_limits::MAX_MASK_VOLUME)
            .ok_or_else(|| Error::new(status::LIMIT, "the box has too many blocks for one mask"))?;
        if denied.len() != volume.div_ceil(BITS) {
            return Err(Error::invalid("the mask needs one bit per block"));
        }
        denied.fill(0);
        Some(volume)
    } else {
        within(protection_limits::MAX_CHECKED_VOLUME)
    };
    if providers.is_empty() {
        return Ok(protection_answer::ALLOW);
    }

    let mut own = Vec::new();
    let mut blocks = volume.map(|volume| {
        let words = volume.div_ceil(BITS);
        // Only an area provider that gets masks fills them.
        let answers = if mask && providers.iter().any(|p| p.spec.area.is_some()) {
            words
        } else {
            0
        };
        Blocks {
            open: vec![0; words],
            denied: if mask {
                denied
            } else {
                own.resize(words, 0);
                &mut own
            },
            allow: vec![0; answers],
            deny: vec![0; answers],
            volume,
        }
    });
    let mut whole = protection_answer::ALLOW;
    for &action in actions {
        match chain(providers, query, action, blocks.as_mut()) {
            protection_answer::ALLOW => {}
            // Nowhere in the box: the other action changes nothing any more.
            protection_answer::DENY => return Ok(protection_answer::DENY),
            _ => whole = protection_answer::MIXED,
        }
    }
    Ok(whole)
}

/// Asks the providers for one action. Without `blocks` only answers for the whole box count.
fn chain(
    providers: &[Called<Protection>],
    query: &ProtectionAreaQuery,
    action: u32,
    mut blocks: Option<&mut Blocks<'_>>,
) -> u32 {
    let query = ProtectionAreaQuery {
        size: size_of::<ProtectionAreaQuery>(),
        action,
        ..*query
    };
    if let Some(blocks) = blocks.as_deref_mut() {
        blocks.begin();
    }
    for provider in providers {
        let answer = match &provider.spec.area {
            Some(area) => ask_area(provider, area, &query, blocks.as_deref_mut()),
            None => match blocks.as_deref_mut() {
                Some(blocks) => {
                    ask_blocks(provider, &query, blocks);
                    protection_answer::ABSTAIN
                }
                None => protection_answer::MIXED,
            },
        };
        match (answer, blocks.as_deref_mut()) {
            (protection_answer::ABSTAIN, None) => {}
            (protection_answer::ABSTAIN, Some(blocks)) => {
                if !blocks.any_open() {
                    break;
                }
            }
            (protection_answer::ALLOW, _) => break,
            (protection_answer::MIXED, _) => return protection_answer::MIXED,
            (_, None) => return protection_answer::DENY,
            (_, Some(blocks)) => {
                blocks.deny_open();
                break;
            }
        }
    }
    blocks.map_or(protection_answer::ALLOW, |blocks| blocks.whole())
}

/// Asks a provider for the whole box. Masks it fills are merged and count as `ABSTAIN`: what
/// they leave open goes to the next provider. `MIXED` is left when there are none; a failed
/// call and an unknown answer deny.
fn ask_area(
    provider: &Called<Protection>,
    area: &AreaAnswers,
    query: &ProtectionAreaQuery,
    blocks: Option<&mut Blocks<'_>>,
) -> u32 {
    let mut blocks = blocks.filter(|blocks| !blocks.allow.is_empty());
    let mask = |bits: &mut Vec<u64>| {
        bits.fill(0);
        ItemsMut {
            ptr: bits.as_mut_ptr(),
            len: bits.len(),
        }
    };
    let none = || ItemsMut {
        ptr: std::ptr::null_mut(),
        len: 0,
    };
    let (allow, deny) = match blocks.as_deref_mut() {
        Some(blocks) => (mask(&mut blocks.allow), mask(&mut blocks.deny)),
        None => (none(), none()),
    };
    let mut answer = ProtectionAreaAnswer {
        size: size_of::<ProtectionAreaAnswer>(),
        answer: protection_answer::ABSTAIN,
        allow,
        deny,
    };
    let s = provider.call(|_, _| {
        // SAFETY: the provider's function with its data; the query, the answer and its masks
        // are valid for the call.
        unsafe { (area.spec.check)(area.user.ptr(), query, &raw mut answer) }
    });
    match (s, answer.answer, blocks) {
        (status::OK, protection_answer::MIXED, Some(blocks)) => {
            blocks.merge();
            protection_answer::ABSTAIN
        }
        (
            status::OK,
            answer @ (protection_answer::ABSTAIN
            | protection_answer::ALLOW
            | protection_answer::MIXED),
            _,
        ) => answer,
        _ => protection_answer::DENY,
    }
}

/// Asks a provider without area answers for every open block, in one call of its plugin.
fn ask_blocks(provider: &Called<Protection>, query: &ProtectionAreaQuery, blocks: &mut Blocks<'_>) {
    let BlockBox { min, max } = query.area;
    let mut one = ProtectionQuery {
        size: size_of::<ProtectionQuery>(),
        action: query.action,
        player: query.player,
        world: query.world,
        pos: min,
        target: Uuid::from_u128(0),
    };
    let s = provider.call(|spec, user| {
        let mut index = 0;
        for y in min.y..=max.y {
            for z in min.z..=max.z {
                for x in min.x..=max.x {
                    let (word, bit) = (index / BITS, 1u64 << (index % BITS));
                    index += 1;
                    if blocks.open[word] & bit == 0 {
                        continue;
                    }
                    one.pos = BlockPos { x, y, z };
                    let mut answer = protection_answer::ABSTAIN;
                    // SAFETY: the provider's function with its data; arguments valid for the
                    // call.
                    let s = unsafe { (spec.spec.check)(user, &raw const one, &raw mut answer) };
                    match (s, answer) {
                        (status::OK, protection_answer::ABSTAIN) => continue,
                        (status::OK, protection_answer::ALLOW) => {}
                        _ => blocks.denied[word] |= bit,
                    }
                    blocks.open[word] &= !bit;
                }
            }
        }
        status::OK
    });
    if s != status::OK {
        blocks.deny_open();
    }
}

#[cfg(test)]
mod tests;
