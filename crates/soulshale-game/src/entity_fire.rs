//! The fire of entities (`Entity.remainingFireTicks`): what burning blocks on their way, rain and
//! a tick do to a count, and the counts of the kinds without a field for one: falling blocks,
//! primed TNT, projectiles besides arrows, area effect clouds, bolts and the other special
//! entities. These rarely burn, so their counts lie in a side map
//! ([`crate::state::entities::kinds::KindData`]) that holds only those unlike the kind's usual
//! one ([`usual`]); without any, a tick asks one empty map.

use soulshale_base::Vec3;
use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_data::entity::ids;
use soulshale_data::names;
use soulshale_protocol::packets::play::clientbound::SoundSource;
use soulshale_world::entity::{EntityFlags, EntityId};

use crate::state::context::Env;
use crate::state::mob::boss::special::SpecialData;
use crate::state::mob::missile::MissileKind;
use crate::state::survival::blocks::StepEffects;
use crate::state::{Entities, Level};

/// A burning block on the way.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Ignite {
    /// `BaseFireBlock.fireIgnite`.
    Fire,
    /// `lavaIgnite`.
    Lava,
}

/// `BaseFireBlock.fireIgnite` and `lavaIgnite` (`igniteForTicks`): a negative count rises
/// toward 0 in fire; else at least 8 seconds in fire, 15 in lava.
pub(crate) fn ignite(fire_ticks: &mut i32, by: Ignite) {
    match by {
        Ignite::Fire => {
            if *fire_ticks < 0 {
                *fire_ticks += 1;
            }
            if *fire_ticks >= 0 {
                *fire_ticks = (*fire_ticks).max(160);
            }
        }
        Ignite::Lava => *fire_ticks = (*fire_ticks).max(300),
    }
}

/// The fire part at the end of `applyEffectsFromBlocks`, `previous` being the count before the
/// way: rain puts it out (`clearFire`); an entity not burning and not
/// ignited on the way has no count left (`-getFireImmuneTicks()`). Whether it went out
/// (`playEntityOnFireExtinguishedSound`).
pub(crate) fn settle(fire_ticks: &mut i32, previous: i32, rain: bool) -> bool {
    if rain {
        *fire_ticks = (*fire_ticks).min(0);
    }
    if *fire_ticks <= 0 && *fire_ticks <= previous {
        *fire_ticks = 0;
    }
    previous > 0 && *fire_ticks <= 0
}

/// `Entity.baseTick`'s fire on a boat: one fire damage every second outside lava, then a tick
/// less. Whether it hurts now.
pub(crate) fn burn(fire_ticks: &mut i32, in_lava: bool) -> bool {
    if *fire_ticks <= 0 {
        return false;
    }
    let hurt = *fire_ticks % 20 == 0 && !in_lava;
    *fire_ticks -= 1;
    hurt
}

/// `Entity.isInRain`: rain falls on the block at `pos` or the one at the top of the box.
pub(crate) fn in_rain(level: &Level, pos: Vec3, top: f64) -> bool {
    use soulshale_base::math::floor;
    let feet = soulshale_base::BlockPos::new(floor(pos.x), floor(pos.y), floor(pos.z));
    level.is_raining_at(feet)
        || level.is_raining_at(soulshale_base::BlockPos::new(feet.x, floor(top), feet.z))
}

/// `playEntityOnFireExtinguishedSound`, its pitch from the entity's own random.
pub(crate) fn extinguished_sound(env: &mut Env<'_>, random: &mut LegacyRandom, pos: Vec3) {
    let pitch = 1.6 + (random.next_float() - random.next_float()) * 0.4;
    crate::output::play_sound(
        env.out,
        None,
        pos,
        names::sound_event::ENTITY_GENERIC_EXTINGUISH_FIRE,
        SoundSource::Neutral,
        0.7,
        pitch,
        crate::output::sound_seed(env.seeds),
    );
}

/// The steps of a way on the count; `goes_out` before a burning entity goes out.
pub(crate) fn steps(
    count: &mut i32,
    steps: &[StepEffects],
    mut goes_out: impl FnMut(&StepEffects),
) {
    for step in steps {
        if step.fire.is_some() {
            ignite(count, Ignite::Fire);
        }
        if step.lava_blocks > 0 {
            ignite(count, Ignite::Lava);
        }
        if step.extinguish {
            if *count > 0 {
                goes_out(step);
            }
            *count = (*count).min(0);
        }
    }
}

/// Whether the fire of `id` is kept here.
fn kept_here(ents: &Entities, id: EntityId) -> bool {
    let own = [
        ids::FALLING_BLOCK,
        ids::TNT,
        ids::AREA_EFFECT_CLOUD,
        ids::LEASH_KNOT,
        ids::LIGHTNING_BOLT,
    ];
    ents.missile(id).is_some()
        || ents.special(id).is_some()
        || ents.store.get(id).is_some_and(|e| own.contains(&e.kind()))
}

/// `AbstractHurtingProjectile.shouldBurn`: a ghast's or blaze's fireball ignites itself for a
/// second every tick.
pub(crate) fn burns_itself(kind: MissileKind) -> bool {
    matches!(kind, MissileKind::Fireball | MissileKind::SmallFireball)
}

/// The count of an entity no one changed: 20 for a fireball that ticked, else 0.
fn usual(ents: &Entities, id: EntityId) -> i32 {
    ents.missile(id)
        .map_or(0, |d| i32::from(burns_itself(d.kind) && d.life > 0) * 20)
}

/// `Entity.getRemainingFireTicks` of an entity whose fire is kept here; `None` for others.
pub fn ticks(ents: &Entities, id: EntityId) -> Option<i32> {
    kept_here(ents, id).then(|| changed(ents, id).unwrap_or_else(|| usual(ents, id)))
}

/// The count of `id` where it is not the usual one.
#[inline]
pub(crate) fn changed(ents: &Entities, id: EntityId) -> Option<i32> {
    let fires = &ents.kinds.fires;
    if fires.is_empty() {
        return None;
    }
    fires.get(&id).copied()
}

/// `Entity.setRemainingFireTicks` of an entity whose fire is kept here; whether it is one.
pub fn set_ticks(ents: &mut Entities, id: EntityId, ticks: i32) -> bool {
    if !kept_here(ents, id) {
        return false;
    }
    if ticks != usual(ents, id) {
        ents.kinds.fires.insert(id, ticks);
    } else if !ents.kinds.fires.is_empty() {
        ents.kinds.fires.remove(&id);
    }
    true
}

/// `Entity.isOnFire` by the count of an entity whose fire is kept here: never for the fire
/// immune kinds, wither skulls and shulker bullets.
pub fn burning(ents: &Entities, id: EntityId) -> bool {
    changed(ents, id).is_some_and(|ticks| ticks > 0) && can_burn(ents, id)
}

/// Whether `isOnFire` of the kind of `id` looks at the count.
pub(crate) fn can_burn(ents: &Entities, id: EntityId) -> bool {
    ents.store
        .get(id)
        .is_some_and(|e| !e.kind().info().fire_immune)
        && !matches!(ents.special(id), Some(SpecialData::WitherSkull(_)))
        && ents
            .missile(id)
            .is_none_or(|d| d.kind != MissileKind::ShulkerBullet)
}

/// The count and the flame of `Entity.baseTick`.
pub(crate) fn burn_down(ents: &mut Entities, id: EntityId, count: &mut i32) {
    let Some(mut e) = ents.store.get_mut(id) else {
        return;
    };
    if *count > 0 {
        *count = if e.as_ref().kind().info().fire_immune {
            0
        } else {
            *count - 1
        };
    }
    e.set_flags(EntityFlags::ON_FIRE, *count > 0);
}

/// The fire of a kind whose tick runs `baseTick` but meets no blocks and works on the level:
/// lightning bolts, area effect clouds and ominous item spawners.
#[inline]
pub(crate) fn tick_base_only(ents: &mut Entities, id: EntityId) {
    if let Some(mut count) = changed(ents, id) {
        burn_down(ents, id, &mut count);
        set_ticks(ents, id, count);
    }
}

/// The fire of a primed TNT after the blocks on its way: it is fire immune and has no
/// `baseTick`, so any count is gone.
#[inline]
pub(crate) fn tick_tnt(ents: &mut Entities, id: EntityId) {
    if !ents.kinds.fires.is_empty() {
        ents.kinds.fires.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fire_follows_entity_rules() {
        let mut t = -3;
        ignite(&mut t, Ignite::Fire);
        assert_eq!(t, -2);
        let mut t = 0;
        ignite(&mut t, Ignite::Fire);
        assert_eq!(t, 160);
        ignite(&mut t, Ignite::Lava);
        assert_eq!(t, 300);
        // Rain puts it out; a count set below 0 without fire is gone after the way.
        assert!(settle(&mut t, 300, true));
        assert_eq!(t, 0);
        let mut t = -50;
        assert!(!settle(&mut t, -50, false));
        assert_eq!(t, 0);
        // Burning on: kept, and a boat hurts every 20th tick outside lava.
        let mut t = 40;
        assert!(!settle(&mut t, 40, false));
        assert!(burn(&mut t, false));
        assert_eq!(t, 39);
        let mut t = 40;
        assert!(!burn(&mut t, true));
    }
}
