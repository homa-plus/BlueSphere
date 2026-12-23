//! The fire parts of the tick of projectiles and special entities. What a tick does to the count
//! follows the kind's own `tick`: [`Order`] names which of `applyEffectsFromBlocks` and
//! `baseTick` it runs, and in which order.

use soulshale_base::random::LegacyRandom;
use soulshale_base::{BlockPos, Vec3};
use soulshale_data::block::BlockState;
use soulshale_world::entity::EntityId;

use super::{MobContext, WorldAction};
use crate::contact_inside::Movement;
use crate::entity_fire::{self as fire, burn_down, burns_itself, can_burn, changed, set_ticks};
use crate::rules::Rule;
use crate::state::context::Env;
use crate::state::mob::boss::special::SpecialData;
use crate::state::mob::missile::MissileKind;
use crate::state::{Entities, Level};

/// The fire parts of a kind's tick.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Order {
    /// `applyEffectsFromBlocks`, then `baseTick`.
    BlocksBase,
    /// `baseTick`, then `applyEffectsFromBlocks`.
    BaseBlocks,
    /// `baseTick` only.
    Base,
    /// `applyEffectsFromBlocks` only.
    Blocks,
}

/// Where `id` stands before its tick, if [`tick`] has something to do after it.
#[inline]
pub(crate) fn before_tick(ents: &Entities, id: EntityId) -> Option<Vec3> {
    changed(ents, id)?;
    ents.store.get(id).map(|e| e.pos())
}

/// The fire of the tick of a projectile or special entity that stood at `from` before it.
pub(crate) fn tick(
    level: &Level,
    ents: &mut Entities,
    env: &mut Env<'_>,
    cx: &mut MobContext,
    id: EntityId,
    from: Vec3,
) {
    let (Some(count), Some(order)) = (changed(ents, id), order(ents, id)) else {
        return;
    };
    let mut count = count;
    if order == Order::BaseBlocks || order == Order::Base {
        base_tick(level, ents, env, cx, id, &mut count);
    }
    if order != Order::Base {
        blocks_tick(level, ents, env, cx, id, from, &mut count);
    }
    if order == Order::BlocksBase {
        base_tick(level, ents, env, cx, id, &mut count);
    }
    if ents.missile(id).is_some_and(|d| burns_itself(d.kind)) {
        count = count.max(20);
    }
    set_ticks(ents, id, count);
}

/// The fire parts of the tick of `id`, a projectile or special entity; `None`: none.
fn order(ents: &Entities, id: EntityId) -> Option<Order> {
    if let Some(special) = ents.special(id) {
        return Some(match special {
            SpecialData::EndCrystal(_) => Order::Blocks,
            SpecialData::OminousItemSpawner(_) => Order::Base,
            _ => Order::BlocksBase,
        });
    }
    let d = ents.missile(id)?;
    Some(match d.kind {
        MissileKind::EvokerFangs | MissileKind::EyeOfEnder | MissileKind::LlamaSpit => Order::Base,
        MissileKind::FireworkRocket if d.target.is_some() => Order::Base,
        MissileKind::FishingBobber
            if d.bobber
                .as_ref()
                .is_some_and(|b| b.state == crate::state::fishing::HookState::HookedInEntity) =>
        {
            Order::Base
        }
        MissileKind::ShulkerBullet | MissileKind::FireworkRocket | MissileKind::FishingBobber => {
            Order::BaseBlocks
        }
        // `AbstractArrow.tick` in the ground ends without `super.tick()`.
        MissileKind::Trident if d.in_ground => Order::Blocks,
        _ => Order::BlocksBase,
    })
}

/// The fire of `Entity.baseTick`: a tick less and the flame clients see. A shulker bullet
/// breaks at the damage of every 20th tick outside lava; the other kinds take none.
fn base_tick(
    level: &Level,
    ents: &mut Entities,
    env: &mut Env<'_>,
    cx: &mut MobContext,
    id: EntityId,
    count: &mut i32,
) {
    let bullet = ents
        .missile(id)
        .is_some_and(|d| d.kind == MissileKind::ShulkerBullet && !d.removed);
    if bullet && *count > 0 && *count % 20 == 0 && !in_lava(level, ents, id) {
        super::fam::illager::missiles::hurt_bullet(ents, env, cx, id);
    }
    burn_down(ents, id, count);
}

fn in_lava(level: &Level, ents: &Entities, id: EntityId) -> bool {
    ents.store.get(id).is_some_and(|e| {
        crate::contact_blocks::fluid_contact(
            &level.view(),
            crate::contact_blocks::fluid_facts(),
            e.aabb(),
            e.pos(),
        )
        .in_lava()
    })
}

/// The fire of `applyEffectsFromBlocks` on the way from `from`, behind Paper's
/// `EntityInsideBlockEvent`.
fn blocks_tick(
    level: &Level,
    ents: &mut Entities,
    env: &mut Env<'_>,
    cx: &mut MobContext,
    id: EntityId,
    from: Vec3,
    count: &mut i32,
) {
    let Some(e) = ents.store.get(id) else {
        return;
    };
    if !can_burn(ents, id) {
        *count = 0;
        return;
    }
    let (pos, top, dims) = (e.pos(), e.aabb().max_y, e.dims());
    let inside = crate::contact_blocks::inside_walk(
        &level.view(),
        env.facts,
        (dims, false),
        &[Movement::plain(from, pos)],
        None,
        crate::gameplay_actions::inside_veto_of(level, ents, id),
        |_| {},
    );
    let griefing = env.rules.bool(Rule::MOB_GRIEFING);
    let owner = ents
        .missile(id)
        .and_then(|d| d.owner)
        .or_else(|| match ents.special(id) {
            Some(SpecialData::ThrownPotion(p)) => p.owner,
            _ => None,
        });
    // `Projectile.mayInteract`.
    let may_interact = |pos: BlockPos| match owner {
        Some(o) if ents.player(o).is_some() => level.may_interact(o, pos),
        Some(_) => griefing,
        None => true,
    };
    let previous = *count;
    fire::steps(count, inside.steps(), |step| {
        if let Some(snow) = step.melt_snow
            && griefing
            && may_interact(snow)
            && crate::hook_events::change_block_of(level, ents, id, snow, BlockState::AIR)
        {
            cx.actions.push(WorldAction::DestroyBlock(snow, false));
        }
        if let Some(cauldron) = step.cauldron
            && may_interact(cauldron)
        {
            cx.actions.push(WorldAction::BurningInCauldron(cauldron));
        }
    });
    let rain = *count > 0 && fire::in_rain(level, pos, top);
    if fire::settle(count, previous, rain) {
        let mut random = LegacyRandom::new(crate::seeds::new_entity_seed(env.seeds));
        fire::extinguished_sound(env, &mut random, pos);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity_fire::{burning, ticks};
    use soulshale_nbt::Tag;
    use soulshale_world::entity::EntityFlags;

    fn load(level: &mut Level, uuid: u128, snbt: &str) -> EntityId {
        let nbt = soulshale_nbt::snbt::parse_compound(snbt)
            .expect("snbt")
            .with("UUID", Tag::uuid(uuid));
        assert!(level.load_entity(nbt), "{snbt}");
        level.entities.store.by_uuid(uuid).expect("loaded")
    }

    fn missile_tick(level: &mut Level, id: EntityId) {
        crate::level::mob_env::with_mob_env(level, |level, ents, env, cx| {
            crate::mob::missile::tick(level, ents, env, cx, id);
        });
    }

    fn flame(level: &Level, id: EntityId) -> bool {
        let e = level.entities.store.get(id).expect("entity");
        e.flags().contains(EntityFlags::ON_FIRE)
    }

    #[test]
    fn each_kind_burns_like_its_tick() {
        let mut level = crate::level::tests::flat_level();
        let at = "Pos:[0.5d,100.0d,0.5d],NoGravity:1b,Fire:50s";
        let ball = load(&mut level, 1, &format!("{{id:snowball,{at}}}"));
        missile_tick(&mut level, ball);
        assert_eq!(ticks(&level.entities, ball), Some(49));
        assert!(flame(&level, ball));
        let saved = level.save_entity(ball).expect("saved");
        assert_eq!(saved.get("Fire").and_then(Tag::as_i64), Some(49));
        level.set_block_and_update(
            BlockPos::new(0, 100, 0),
            soulshale_data::block::ids::WATER.default_state(),
        );
        missile_tick(&mut level, ball);
        assert_eq!(ticks(&level.entities, ball), Some(0));
        assert!(!flame(&level, ball));

        // A fireball burns down to the second it ignites itself for.
        let fireball = load(
            &mut level,
            2,
            "{id:fireball,Pos:[0.5d,110.0d,0.5d],acceleration_power:0d,Fire:21s}",
        );
        missile_tick(&mut level, fireball);
        missile_tick(&mut level, fireball);
        assert_eq!(ticks(&level.entities, fireball), Some(20));
        // `ShulkerBullet.isOnFire` is false: the blocks part ends any fire.
        let bullet = load(
            &mut level,
            3,
            "{id:shulker_bullet,Pos:[0.5d,120.0d,0.5d],Fire:50s}",
        );
        missile_tick(&mut level, bullet);
        assert_eq!(ticks(&level.entities, bullet), Some(0));

        // Fire immune, without a `baseTick`.
        let tnt = load(
            &mut level,
            4,
            "{id:tnt,Pos:[0.5d,130.0d,0.5d],fuse:80s,Fire:50s}",
        );
        assert!(!burning(&level.entities, tnt));
        crate::block::tnt::tick_entity(&mut level, tnt);
        assert_eq!(ticks(&level.entities, tnt), Some(0));
        // A falling block has no `baseTick` either: its fire stays until water.
        let sand = load(
            &mut level,
            5,
            "{id:falling_block,BlockState:{Name:\"minecraft:sand\"},Time:1,Pos:[0.5d,140.0d,0.5d],NoGravity:1b,Fire:50s}",
        );
        crate::block::falling::tick_entity(&mut level, sand);
        assert_eq!(ticks(&level.entities, sand), Some(50));
        assert!(!flame(&level, sand));
        level.set_block_and_update(
            BlockPos::new(0, 140, 0),
            soulshale_data::block::ids::WATER.default_state(),
        );
        crate::block::falling::tick_entity(&mut level, sand);
        assert_eq!(ticks(&level.entities, sand), Some(0));
        // Nothing is kept for entities that no longer burn or are gone.
        set_ticks(&mut level.entities, sand, 30);
        level.despawn(sand);
        assert!(level.entities.kinds.fires.is_empty());
    }
}
