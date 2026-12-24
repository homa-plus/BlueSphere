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
use crate::state::mob::world_action::WallPart;

/// `checkWalls(box)` of the `parts` of a dragon, one after the other: whether something
/// dragon-immune (or any block without `mobGriefing`) is in the way of one. The other blocks go
/// with [`break_walls`] right after the dragon's tick, where plugins can be asked with the whole
/// level.
pub(super) fn check_walls(t: &mut Tick<'_, '_>, parts: [Aabb; 3]) -> bool {
    let floor = soulshale_base::math::floor;
    let tags = crate::block::block_tags();
    let griefing = t.env.rules.bool(Rule::MOB_GRIEFING);
    let mut hit_wall = false;
    let touched = parts.map(|b| {
        let from = BlockPos::new(floor(b.min_x), floor(b.min_y), floor(b.min_z));
        let to = BlockPos::new(floor(b.max_x), floor(b.max_y), floor(b.max_z));
        let mut blocks = Vec::new();
        for x in from.x..=to.x {
            for y in from.y..=to.y {
                for z in from.z..=to.z {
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
        WallPart { from, to, blocks }
    });
    if touched.iter().any(|p| !p.blocks.is_empty()) {
        let action = WorldAction::DragonWalls(t.id, Box::new(touched));
        t.cx.actions.push(action);
    }
    hit_wall
}

/// [`WorldAction::DragonWalls`]: takes the blocks each part of the dragon touches out of the
/// level, unless plugins keep them. The dragon's random picks the place of a part's level event
/// here, once it is known what the parts before left: only for a part that has a block to
/// destroy (a water source stays water), and whatever plugins decide, so its flight does not
/// depend on them.
pub(crate) fn break_walls(level: &mut Level, dragon: EntityId, parts: &[WallPart; 3]) {
    let tags = crate::block::block_tags();
    // Blocks a part before had to destroy, which plugins kept.
    let mut offered = FxHashSet::default();
    for WallPart { from, to, blocks } in parts {
        let mut blocks = blocks.clone();
        // The part before this one, or a handler of its event, may have changed them.
        blocks.retain(|&pos| {
            let state = level.block(pos);
            !state.is_air()
                && !tags.dragon_transparent.contains(state)
                && !tags.dragon_immune.contains(state)
        });
        let mut destroys = false;
        for &pos in &blocks {
            let state = level.block(pos);
            // `removeBlock` leaves the fluid of the block.
            if state.fluid_state().block_state() != state {
                destroys |= offered.insert(pos);
            }
        }
        let mut effect = *from;
        if destroys {
            let Some(mob) = level.entities.mob_mut(dragon) else {
                return;
            };
            let r = &mut mob.random;
            effect = BlockPos::new(
                from.x + r.next_int_bounded(to.x - from.x + 1),
                from.y + r.next_int_bounded(to.y - from.y + 1),
                from.z + r.next_int_bounded(to.z - from.z + 1),
            );
        }
        if !blocks.is_empty() {
            break_part(level, dragon, blocks, effect);
        }
    }
}

/// Destroys the `blocks` one part of the dragon touches as far as plugins let it
/// (`ENTITY_EXPLODE` with a radius of 0, then `EXPLOSION_BLOCKS`). They drop nothing but what is
/// in them; with a radius or drop chance a plugin sets, each drops with a chance of 1 / radius.
fn break_part(level: &mut Level, dragon: EntityId, mut blocks: Vec<BlockPos>, effect: BlockPos) {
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
