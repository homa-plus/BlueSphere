//! What hurts item entities, with the plugins' damage event.

#![allow(
    clippy::cast_possible_truncation,
    reason = "Vanilla's numeric casts: `as` truncates and saturates like Java's primitive conversions"
)]

use soulshale_base::{BlockPos, Vec3};
use soulshale_world::entity::EntityId;

use super::ItemData;
use crate::state::damage::{DamageKind, DamageTypes};

/// The place and the motion of the item.
type Moving = (Vec3, Vec3);
/// The damage that is left; `None` when cancelled.
type Left = Option<f32>;

/// The damage plugins leave of an amount of a kind that a block (`None` for burning) deals to
/// the item at a place with a motion ([`super::FireWorld::harm`]); `None` when cancelled.
pub type DamageVeto<'a> = dyn Fn(Moving, DamageKind, f32, Option<BlockPos>) -> Left + 'a;

/// The plugins' `ENTITY_DAMAGE` of the item entity `id` of `entities` during its tick, which
/// keeps the item's data apart and its place and motion in locals until it ends: the handlers
/// read `level`'s blocks and `entities`, their writes wait. `None` when no plugin listens.
pub fn damage_veto<'a>(
    level: &'a crate::state::Level,
    entities: &'a crate::state::Entities,
    types: &'a DamageTypes,
    id: EntityId,
) -> Option<impl Fn(Moving, DamageKind, f32, Option<BlockPos>) -> Left + 'a> {
    let hooks = entities.hooks_for(crate::hooks::EventKind::EntityDamage)?;
    let uuid = entities.store.get(id)?.uuid();
    Some(move |(pos, velocity), kind, amount, block| {
        let held = crate::hooks::HeldEntity {
            uuid,
            pos,
            velocity,
        };
        crate::mob::combat::read_damage(
            crate::hooks::HookWorld::split(level, entities).with_held(&held),
            &*hooks,
            types,
            id,
            &crate::state::damage::DamageSource::of_block(kind, block),
            amount,
        )
    })
}

/// `ItemEntity.hurtServer(source, amount)` of the item entity `target` outside its own tick (a
/// bolt, an explosion), after the plugins' damage event. The caller checks what keeps the damage
/// off besides `damage_resistant`.
pub fn hurt_by(
    level: &crate::state::Level,
    ents: &mut crate::state::Entities,
    env: &mut crate::survival::player::Env<'_>,
    cx: &mut crate::mob::MobContext,
    target: EntityId,
    source: &crate::state::damage::DamageSource,
    amount: f32,
) {
    // One destroyed before in this round is still there.
    let hurts = |d: &mut ItemData| {
        d.health > 0 && crate::item::can_be_hurt_by(&d.stack, env.types, source.kind)
    };
    if !ents.item_mut(target).is_some_and(hurts) {
        return;
    }
    let Some(amount) =
        crate::mob::combat::plugin_damage(Some(level), ents, env, target, source, amount)
    else {
        return;
    };
    let Some(d) = ents.item_mut(target) else {
        return;
    };
    d.health = (f32::from(d.health) - amount) as i16;
    let destroyed = d.health <= 0;
    let contents = if destroyed {
        super::take_destroyed_contents(&mut d.stack)
    } else {
        Vec::new()
    };
    let Some(pos) = ents.store.get(target).map(|e| e.pos()) else {
        return;
    };
    let event = crate::game_events::events().entity_damage;
    crate::output::game_event(env.out, event, pos, source.cause);
    if destroyed {
        // `Item.onDestroyed`: a bundle's or a shulker box's contents drop.
        for stack in contents {
            let (uuid, y_rot, velocity, random) = crate::seeds::new_item_entity(env.seeds);
            env.out.push(crate::output::Effect::DropItem {
                dropper: None,
                random,
                uuid,
                pos,
                velocity,
                y_rot,
                pickup_delay: 0,
                stack,
            });
        }
        // `discard` of a destroyed item: Paper reports its death.
        cx.discard_for(target, crate::gameplay_actions::remove_cause::DEATH);
    }
}
