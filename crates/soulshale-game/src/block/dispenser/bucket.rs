//! The bucket behaviours of dispensers, shared with buckets used by players.

use soulshale_base::random::RandomSource;
use soulshale_base::{BlockPos, Direction, Vec3};
use soulshale_block::StateExt;
use soulshale_data::block::property::{LEVEL, WATERLOGGED};
use soulshale_data::block::{BlockId, BlockKind, BlockState, ids};
use soulshale_data::item::{ItemId, ids as items};
use soulshale_data::names;
use soulshale_world::entity::EntityId;

use super::DESTROY_BLOCK;
use crate::block::sound_id;
use crate::game_events::events;
use crate::item::{self, ItemStack};
use crate::output::SOUND_BLOCKS;
use crate::output::SOUND_NEUTRAL;
use crate::state::level::Level;
use crate::update;

/// `BucketItem.emptyContents(null, level, pos, null)` of a water or lava bucket (`fluid` is
/// the liquid block): whether the bucket emptied.
pub(super) fn empty_bucket_contents(level: &mut Level, fluid: BlockId, pos: BlockPos) -> bool {
    empty_bucket_contents_by(level, None, fluid, pos, None, false, None)
}

/// `clicked instanceof LiquidBlockContainer`: blocks that can hold water.
pub(crate) fn is_liquid_container(state: BlockState) -> bool {
    state.get(WATERLOGGED).is_some() || is_closed_container(state.block())
}

/// Whether `BucketItem.emptyContents` empties a bucket of `fluid` into the block at `pos`;
/// `aside` when a sneaking player's clicked block is passed over for the one next to it.
fn takes_fluid(
    level: &Level,
    user: Option<EntityId>,
    fluid: BlockId,
    pos: BlockPos,
    aside: bool,
) -> bool {
    let state = level.block(pos);
    let place_liquid = fluid_replaces(state)
        || (fluid == ids::WATER
            && waterloggable(level, user, state)
            && !crate::block::fluid::is_double_slab(state));
    state.is_air() || (place_liquid && !aside)
}

/// Where a player's bucket of `fluid` empties: `pos`, else beside the clicked block and face
/// `hit`; `None` when neither takes it.
pub(crate) fn emptying_target(
    level: &Level,
    user: Option<EntityId>,
    fluid: BlockId,
    pos: BlockPos,
    hit: (BlockPos, Direction),
    sneaking: bool,
) -> Option<BlockPos> {
    if takes_fluid(level, user, fluid, pos, sneaking) {
        return Some(pos);
    }
    let beside = hit.0.relative(hit.1);
    takes_fluid(level, user, fluid, beside, false).then_some(beside)
}

/// `LiquidBlockContainer.canPlaceLiquid`: any water for waterloggable blocks, also when they
/// hold water already (the bucket then empties without effect). `BarrierBlock.canPlaceLiquid`:
/// only creative players waterlog a barrier.
fn waterloggable(level: &Level, user: Option<EntityId>, state: BlockState) -> bool {
    state.get(WATERLOGGED).is_some()
        && (!state.is(ids::BARRIER)
            || user.is_some_and(|u| {
                level
                    .entities
                    .player(u)
                    .is_some_and(|p| p.game_mode == soulshale_config::GameMode::Creative)
            }))
}

/// `BucketItem.emptyContents(user, level, pos, hitResult)`: `hit` is the clicked block and
/// face of a player's use, `sneaking` whether the user sneaks; `mob_sound` is a mob bucket's
/// `emptySound` (`MobBucketItem.playEmptySound`).
pub(crate) fn empty_bucket_contents_by(
    level: &mut Level,
    user: Option<EntityId>,
    fluid: BlockId,
    pos: BlockPos,
    hit: Option<(BlockPos, Direction)>,
    sneaking: bool,
    mob_sound: Option<&str>,
) -> bool {
    let state = level.block(pos);
    let water = fluid == ids::WATER;
    if !takes_fluid(level, user, fluid, pos, sneaking && hit.is_some()) {
        return hit.is_some_and(|(clicked, face)| {
            empty_bucket_contents_by(
                level,
                user,
                fluid,
                clicked.relative(face),
                None,
                sneaking,
                mob_sound,
            )
        });
    }
    if level.settings.water_evaporates && water {
        let pitch = 2.6 + (level.random().next_float() - level.random().next_float()) * 0.8;
        level.play_block_sound(
            user,
            pos,
            sound_id("block.fire.extinguish"),
            SOUND_BLOCKS,
            0.5,
            pitch,
        );
        // `sendParticles(LARGE_SMOKE, x, y, z, 8, 1, 1, 1, 0, ALTERNATIVE)`.
        let mut smoke = crate::particles::packet(
            crate::particles::simple(names::particle_type::LARGE_SMOKE),
            Vec3::new(f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)),
            8,
            Vec3::new(1.0, 1.0, 1.0),
            0.0,
        );
        smoke.randomization = crate::particles::ALTERNATIVE;
        level.send_particles_packet(smoke);
        return true;
    }
    if water && (waterloggable(level, user, state) || is_closed_container(state.block())) {
        // `LiquidBlockContainer.placeLiquid` (kelp and seagrass take none).
        crate::block::fluid::place_liquid(
            level,
            pos,
            state,
            ids::WATER.default_state().fluid_state(),
        );
        play_empty_sound(level, user, fluid, pos, mob_sound);
        return true;
    }
    if fluid_replaces(state) && !crate::block::is_liquid(state) {
        level.destroy_block(pos, true, None);
    }
    if !level.set_block(pos, fluid.default_state(), update::ALL_IMMEDIATE)
        && !state.fluid_state().info().source
    {
        return false;
    }
    play_empty_sound(level, user, fluid, pos, mob_sound);
    true
}

/// `BlockState.canBeReplaced(fluid)`.
fn fluid_replaces(state: BlockState) -> bool {
    let kind = state.block().info().kind;
    !matches!(kind, BlockKind::EndGatewayBlock | BlockKind::EndPortalBlock)
        && (crate::block_types::can_be_replaced(state) || !crate::block_types::is_solid(state))
}

/// Whether a dispenser empties `bucket` into the block `state` ([`empty_bucket_contents_by`]).
pub(super) fn empties_into(bucket: &ItemStack, state: BlockState) -> bool {
    let id = item::item_id(bucket);
    let waterlogs = id != items::LAVA_BUCKET
        && state.get(WATERLOGGED).is_some()
        && !state.is(ids::BARRIER)
        && !crate::block::fluid::is_double_slab(state);
    id == items::SULFUR_CUBE_BUCKET || state.is_air() || fluid_replaces(state) || waterlogs
}

/// Whether a dispenser fills a bucket from the block `state` ([`pickup_block`]).
pub(super) fn fills_from(state: BlockState) -> bool {
    match state.block().info().kind {
        BlockKind::LiquidBlock => state.get(LEVEL) == Some(0),
        BlockKind::PowderSnowBlock | BlockKind::BubbleColumnBlock => true,
        _ => state.flag(WATERLOGGED) && !state.is(ids::BARRIER),
    }
}

/// Kelp and seagrass: `LiquidBlockContainer`s that hold water but take none.
fn is_closed_container(block: BlockId) -> bool {
    [
        ids::KELP,
        ids::KELP_PLANT,
        ids::SEAGRASS,
        ids::TALL_SEAGRASS,
    ]
    .contains(&block)
}

/// `BucketItem.playEmptySound` (`MobBucketItem.playEmptySound` with `mob_sound`).
pub(super) fn play_empty_sound(
    level: &mut Level,
    user: Option<EntityId>,
    fluid: BlockId,
    pos: BlockPos,
    mob_sound: Option<&str>,
) {
    if let Some(sound) = mob_sound {
        level.play_block_sound(user, pos, sound_id(sound), SOUND_NEUTRAL, 1.0, 1.0);
        return;
    }
    let sound = if fluid == ids::LAVA {
        "item.bucket.empty_lava"
    } else {
        "item.bucket.empty"
    };
    level.play_block_sound(user, pos, sound_id(sound), SOUND_BLOCKS, 1.0, 1.0);
    level.game_event_at(user, events().fluid_place, pos);
}

/// `SolidBucketItem.emptyContents` of the powder snow bucket.
pub(super) fn place_powder_snow(level: &mut Level, pos: BlockPos) -> bool {
    if !level.in_height(pos.y) || !level.block(pos).is_air() {
        return false;
    }
    level.set_block_and_update(pos, ids::POWDER_SNOW.default_state());
    level.game_event_at(None, events().fluid_place, pos);
    level.play_block_sound(
        None,
        pos,
        sound_id("item.bucket.empty_powder_snow"),
        SOUND_BLOCKS,
        1.0,
        1.0,
    );
    true
}

/// `BucketPickup.pickupBlock(null, level, pos, state)`: the filled bucket, `None` if the block
/// gives nothing (also for blocks that are no `BucketPickup`).
pub(crate) fn pickup_block(level: &mut Level, pos: BlockPos, creative: bool) -> Option<ItemId> {
    let state = level.block(pos);
    match state.block().info().kind {
        BlockKind::LiquidBlock => {
            if state.get(LEVEL) != Some(0) {
                return None;
            }
            level.set_block(pos, BlockState::AIR, update::ALL_IMMEDIATE);
            Some(if state.is(ids::LAVA) {
                items::LAVA_BUCKET
            } else {
                items::WATER_BUCKET
            })
        }
        BlockKind::PowderSnowBlock => {
            level.set_block(pos, BlockState::AIR, update::ALL_IMMEDIATE);
            level.level_event(None, DESTROY_BLOCK, pos, i32::from(state.0));
            Some(items::POWDER_SNOW_BUCKET)
        }
        BlockKind::BubbleColumnBlock => {
            level.set_block(pos, BlockState::AIR, update::ALL_IMMEDIATE);
            Some(items::WATER_BUCKET)
        }
        // `BarrierBlock.pickupBlock`: only for creative players.
        _ if state.is(ids::BARRIER) && !creative => None,
        _ if state.flag(WATERLOGGED) => {
            // `SimpleWaterloggedBlock.pickupBlock`.
            level.set_block(pos, state.set(WATERLOGGED, false), update::ALL);
            if !level.can_survive(state, pos) {
                level.destroy_block(pos, true, None);
            }
            Some(items::WATER_BUCKET)
        }
        _ => None,
    }
}
