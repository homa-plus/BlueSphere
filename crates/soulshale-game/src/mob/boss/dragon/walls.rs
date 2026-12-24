//! The blocks an ender dragon flies through (`EnderDragon.checkWalls`).

use soulshale_base::hash::FxHashSet;
use soulshale_base::random::RandomSource;
use soulshale_base::{Aabb, BlockPos};
use soulshale_block::StateExt;
use soulshale_data::block::ids;
use soulshale_world::entity::EntityId;

use crate::block::{break_hooks, drops, tnt};
use crate::hooks::codes::{explode_flag, explosion_effect};
use crate::hooks::{Event, EventKind, LentLevel, MAX_EXPLOSION_RADIUS, Place};
use crate::item::ItemStack;
use crate::level::explosion::BlastBlocks;
use crate::mob::{Tick, WorldAction};
use crate::rules::Rule;
use crate::state::Level;

/// `checkWalls(box)`: whether something dragon-immune (or any block without `mobGriefing`) is
/// in the way. The other blocks go with [`break_walls`] right after the dragon's tick, where
/// plugins can be asked with the whole level.
pub(super) fn check_walls(t: &mut Tick<'_, '_>, b: Aabb) -> bool {
    let floor = soulshale_base::math::floor;
    let (x0, y0, z0) = (floor(b.min_x), floor(b.min_y), floor(b.min_z));
    let (x1, y1, z1) = (floor(b.max_x), floor(b.max_y), floor(b.max_z));
    let tags = crate::block::block_tags();
    let griefing = t.env.rules.bool(Rule::MOB_GRIEFING);
    let mut hit_wall = false;
    let mut blocks = Vec::new();
    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                let pos = BlockPos::new(x, y, z);
                let state = t.level.block(pos);
                if state.is_air() || tags.dragon_transparent.contains(state) {
                    continue;
                }
                if griefing && !tags.dragon_immune.contains(state) {
                    blocks.push(pos);
                } else {
                    hit_wall = true;
                }
            }
        }
    }
    if !blocks.is_empty() {
        let r = &mut t.mob().random;
        let effect = BlockPos::new(
            x0 + r.next_int_bounded(x1 - x0 + 1),
            y0 + r.next_int_bounded(y1 - y0 + 1),
            z0 + r.next_int_bounded(z1 - z0 + 1),
        );
        let dragon = t.id;
        t.cx.actions.push(WorldAction::DragonWalls {
            dragon,
            blocks,
            effect,
        });
    }
    hit_wall
}

/// [`WorldAction::DragonWalls`]: takes the blocks one part of the dragon touches out of the
/// level, unless plugins keep them (`ENTITY_EXPLODE` with a radius of 0, then
/// `EXPLOSION_BLOCKS`). They drop nothing but what is in them; with a radius or drop chance a
/// plugin sets, each drops with a chance of 1 / radius.
pub(crate) fn break_walls(
    level: &mut Level,
    dragon: EntityId,
    mut blocks: Vec<BlockPos>,
    effect: BlockPos,
) {
    let tags = crate::block::block_tags();
    // The part before this one, or a handler of its event, may have changed them.
    blocks.retain(|&pos| {
        let state = level.block(pos);
        !state.is_air()
            && !tags.dragon_transparent.contains(state)
            && !tags.dragon_immune.contains(state)
    });
    if blocks.is_empty() {
        return;
    }
    let mut radius = 0.0;
    if let Some(hooks) = level.hooks_for(EventKind::EntityExplode) {
        let Some(e) = level.entities.store.get(dragon) else {
            return;
        };
        let at = e.pos();
        let mut ev = Event {
            entity: e.uuid(),
            entity_type: e.kind().name().to_owned(),
            pos: BlockPos::containing(at.x, at.y, at.z),
            to: Place::at(at),
            flags: explode_flag::BREAK_BLOCKS,
            text: crate::hooks::positions_text(blocks.iter()),
            ..Event::new(EventKind::EntityExplode)
        };
        hooks.event_level(&mut LentLevel::of(level), &mut ev);
        if ev.cancelled || ev.flags & explode_flag::BREAK_BLOCKS == 0 {
            return;
        }
        if let Some(text) = &ev.text_out {
            let left: FxHashSet<BlockPos> = crate::hooks::parse_positions(text.as_str()).collect();
            blocks.retain(|p| left.contains(p));
        }
        if ev.amount.is_finite() {
            #[allow(clippy::cast_possible_truncation, reason = "an explosion radius")]
            let set = ev.amount.clamp(0.0, MAX_EXPLOSION_RADIUS) as f32;
            radius = set;
        }
    }
    if !blocks.is_empty()
        && let Some(hooks) = level.hooks_for(EventKind::ExplosionBlocks)
    {
        let Some(center) = level.entities.store.get(dragon).map(|e| e.pos()) else {
            return;
        };
        let ask = BlastBlocks {
            source: Some(dragon),
            block: None,
            center,
            effect: explosion_effect::DESTROY,
            drop_chance: if radius > 0.0 {
                (1.0 / radius).min(1.0)
            } else {
                0.0
            },
        };
        let Some((left, chance)) = ask.fire(level, &*hooks, blocks.clone()) else {
            return;
        };
        blocks.retain(|p| left.contains(p));
        if chance.to_bits() != ask.drop_chance.to_bits() {
            radius = if chance > 0.0 { 1.0 / chance } else { 0.0 };
        }
    }
    let mut destroyed = false;
    for pos in blocks {
        destroyed |= if radius > 0.0 {
            remove_with_drops(level, pos, radius)
        } else {
            level.remove_block(pos, false)
        };
    }
    if destroyed {
        level.level_event(None, 2008, effect, 0);
    }
}

/// `removeBlock` with the drops of a block a plugin gave a radius for; TNT is primed instead.
fn remove_with_drops(level: &mut Level, pos: BlockPos, radius: f32) -> bool {
    let state = level.block(pos);
    if state.is(ids::TNT) {
        let removed = level.remove_block(pos, false);
        tnt::was_exploded(level, pos, None);
        return removed;
    }
    let mut loot = Vec::new();
    break_hooks::spawn_after_break(level, state, pos, &ItemStack::EMPTY, false);
    drops::explosion_loot(level, pos, state, Some(radius), None, &mut loot);
    let removed = level.remove_block(pos, false);
    if removed {
        for stack in loot {
            drops::pop_resource(level, pos, stack);
        }
    }
    removed
}
