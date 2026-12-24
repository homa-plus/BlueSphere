//! What the plugins' damage event names as the damager where Vanilla's source has no entity
//! (Paper's `eventEntityDamager`), and the fire that is asked for with `BlockIgniteEvent`.

use super::*;
use crate::hooks::codes::ignite_cause;
use crate::hooks::{
    DamageReductions, DamageWorld, DamagedBy, Event, EventKind, GameHooks, HookWorld,
};
use crate::level::mob_env::with_mob_env;
use soulshale_base::Vec3;
use soulshale_world::entity::EntityId;

type StateAt = (BlockPos, Option<BlockState>);

/// Records the damage and ignite events; cancels all with `cancel`.
#[derive(Default)]
struct Seen {
    cancel: bool,
    /// Victim, attacker, direct entity.
    damage: Mutex<Vec<(u128, u128, u128)>>,
    /// The block that hurts and its state.
    blocks: Mutex<Vec<Option<StateAt>>>,
    /// Block, cause, entity.
    fire: Mutex<Vec<(BlockPos, u32, u128)>>,
}

impl GameHooks for Seen {
    fn wants(&self, kind: EventKind) -> bool {
        matches!(
            kind,
            EventKind::EntityDamage | EventKind::VehicleDamage | EventKind::BlockIgnite
        )
    }

    fn event(&self, world: HookWorld<'_>, event: &mut Event) {
        event.cancelled = self.cancel;
        if event.kind == EventKind::BlockIgnite {
            let entities = world.entities.or(world.level.map(|l| &*l.entities));
            let there = entities.is_some_and(|e| e.store.by_uuid(event.entity).is_some());
            assert!(there || event.entity == 0, "the igniter is in the world");
            let seen = (event.pos, event.cause, event.entity);
            self.fire.lock().unwrap().push(seen);
        } else {
            let seen = (event.entity, event.other, event.source);
            self.damage.lock().unwrap().push(seen);
        }
    }

    fn entity_damage(
        &self,
        _world: DamageWorld<'_>,
        entity: u128,
        _entity_type: &str,
        _damage_type: &str,
        amount: f32,
        _reductions: &DamageReductions,
        by: &DamagedBy,
    ) -> Option<f32> {
        let seen = (entity, by.attacker.unwrap_or(0), by.direct.unwrap_or(0));
        self.damage.lock().unwrap().push(seen);
        self.blocks.lock().unwrap().push(by.block);
        (!self.cancel).then_some(amount)
    }
}

/// A flat level with `kinds` loaded from their NBT, UUIDs from 1 on, and a player of UUID 0x50.
fn level_of(kinds: &[&str], hooks: &Arc<Seen>) -> (Level, Vec<EntityId>, EntityId) {
    let mut level = flat_level();
    let mode = soulshale_config::GameMode::Survival;
    let at = Vec3::new(0.5, -60.0, 0.5);
    let player = crate::block::spawner_tests::add_player(&mut level, at, mode);
    if let Some(p) = level.entities.player_mut(player) {
        p.connection.movement.mark_client_loaded();
    }
    let mut ids = Vec::new();
    for (i, kind) in kinds.iter().enumerate() {
        let n = i + 1;
        let nbt = format!("{{{kind},Pos:[{n}.5d,-60.0d,2.5d],UUID:[I;0,0,0,{n}]}}");
        let nbt = soulshale_nbt::snbt::parse_compound(&nbt).expect("snbt");
        assert!(level.load_entity(nbt), "{kind}");
        ids.push(level.entities.store.by_uuid(n as u128).expect("loaded"));
    }
    level.set_hooks(hooks.clone());
    (level, ids, player)
}

#[test]
fn lightning_is_the_damager_of_everything_it_hits() {
    let hooks = Arc::new(Seen::default());
    let kinds = [
        "id:\"minecraft:cow\"",
        "id:\"minecraft:turtle\"",
        "id:\"minecraft:item\",Item:{id:\"minecraft:stone\",count:1}",
        "id:\"minecraft:minecart\"",
        "id:\"minecraft:oak_boat\"",
    ];
    let (mut level, mut ids, player) = level_of(&kinds, &hooks);
    ids.push(player);
    let uuid = 0xb017;
    let bolt = crate::lightning::strike_at(
        &mut level,
        Vec3::new(0.5, -60.0, 0.5),
        crate::lightning::Bolt {
            uuid: Some(uuid),
            ..crate::lightning::Bolt::of(true, 0)
        },
    )
    .unwrap();
    with_mob_env(&mut level, |level, ents, env, cx| {
        for &id in &ids {
            crate::lightning::thunder_hit(level, ents, env, cx, id, bolt);
        }
    });
    let of = |id: EntityId| level.entities.store.get(id).map_or(0, |e| e.uuid());
    let victims = [1, 2, 3, 4, 5, of(player)];
    assert_eq!(
        *hooks.damage.lock().unwrap(),
        victims.map(|v| (v, 0, uuid)),
        "victim, attacker, direct"
    );
}

#[test]
fn an_ender_pearl_is_the_damager_of_its_thrower() {
    let hooks = Arc::new(Seen::default());
    let (mut level, ids, player) = level_of(&["id:\"minecraft:ender_pearl\""], &hooks);
    with_mob_env(&mut level, |_, ents, env, _| {
        crate::mob::ender_pearl_land(ents, env, player, Some(ids[0]));
    });
    let of = level.entities.store.get(player).map_or(0, |e| e.uuid());
    assert_eq!(*hooks.damage.lock().unwrap(), [(of, 0, 1)]);
}

/// The damage event names the block that hurts: with its state now, or as it was before it
/// exploded.
#[test]
fn the_damage_event_names_the_block() {
    use crate::state::damage::DamageSource;
    let hooks = Arc::new(Seen::default());
    let (mut level, ids, player) = level_of(&["id:\"minecraft:cow\""], &hooks);
    let pos = BlockPos::new(3, -60, 2);
    let (conduit, bed) = (ids::CONDUIT.default_state(), ids::RED_BED.default_state());
    level.set_block(pos, conduit, crate::update::CLIENTS);
    with_mob_env(&mut level, |level, ents, env, cx| {
        let magic = DamageSource::of_block(env.types.magic, pos);
        let exploded = DamageSource::of_exploded(env.types.bad_respawn_point, Some((pos, bed)));
        for (id, source) in [(ids[0], magic), (player, exploded)] {
            crate::mob::combat::hurt(level, ents, env, cx, id, source, 1.0);
        }
    });
    assert_eq!(
        *hooks.blocks.lock().unwrap(),
        [Some((pos, Some(conduit))), Some((pos, Some(bed)))]
    );
}

/// The attack of an interaction entity asks the plugins; cancelled, it keeps no attacker.
#[test]
fn a_player_is_the_damager_of_an_interaction_entity() {
    for cancel in [false, true] {
        let hooks = Arc::new(Seen {
            cancel,
            ..Seen::default()
        });
        let (mut level, ids, player) = level_of(&["id:\"minecraft:interaction\""], &hooks);
        with_mob_env(&mut level, |level, ents, env, cx| {
            assert!(crate::decoration::attack(
                level, ents, env, cx, player, ids[0]
            ));
        });
        let of = level.entities.store.get(player).map_or(0, |e| e.uuid());
        assert_eq!(*hooks.damage.lock().unwrap(), [(1, 0, of)]);
        let decor = level.entities.decor(ids[0]).map(|d| &d.data);
        let Some(crate::decoration::DecorData::Interaction(i)) = decor else {
            panic!("no interaction");
        };
        assert_eq!(i.attack.is_none(), cancel);
    }
}

/// The fire an end crystal keeps below it in a dragon fight, `BlockIgniteEvent` of the crystal.
#[test]
fn plugins_decide_about_the_fire_of_an_end_crystal() {
    for cancel in [false, true] {
        let hooks = Arc::new(Seen {
            cancel,
            ..Seen::default()
        });
        let (mut level, ids, _) = level_of(&["id:\"minecraft:end_crystal\""], &hooks);
        let actions = with_mob_env(&mut level, |level, ents, env, cx| {
            crate::mob::boss::special::tick(level, ents, env, cx, ids[0]);
            assert!(cx.actions.is_empty(), "no dragon fight, no fire");
            cx.dragon_fight = Some(crate::mob::boss::dragon::FightView {
                dragon_uuid: None,
                alive_crystals: 1,
                previously_killed: true,
            });
            crate::mob::boss::special::tick(level, ents, env, cx, ids[0]);
            std::mem::take(&mut cx.actions)
        });
        for action in actions {
            action.apply_to_level(&mut level);
        }
        let at = BlockPos::new(1, -60, 2);
        let seen = hooks.fire.lock().unwrap();
        assert_eq!(*seen, [(at, ignite_cause::ENDER_CRYSTAL, 1)]);
        assert_eq!(level.block(at).is(ids::FIRE), !cancel);
    }
}

#[test]
fn plugins_decide_about_the_fire_of_an_explosion() {
    for cancel in [false, true] {
        let hooks = Arc::new(Seen {
            cancel,
            ..Seen::default()
        });
        let (mut level, ids, _) = level_of(&["id:\"minecraft:fireball\""], &hooks);
        let style = crate::level::explosion::ExplosionStyle {
            fire: true,
            damages_entities: false,
            ..Default::default()
        };
        let center = Vec3::new(8.5, -59.0, 8.5);
        let keep = crate::level::explosion::BlockInteraction::Keep;
        level.explode_with(Some(ids[0]), None, center, 3.0, keep, style);
        let seen = hooks.fire.lock().unwrap();
        assert!(!seen.is_empty());
        for &(at, cause, entity) in &*seen {
            assert_eq!((cause, entity), (ignite_cause::EXPLOSION, 1));
            assert_eq!(level.block(at).is(ids::FIRE), !cancel);
        }
    }
}

/// A respawn anchor that explodes names itself, as it was, to everything it hurts.
#[test]
fn an_exploding_anchor_names_itself() {
    let hooks = Arc::new(Seen::default());
    let (mut level, _, _) = level_of(&["id:\"minecraft:cow\""], &hooks);
    let pos = BlockPos::new(2, -60, 0);
    let anchor = ids::RESPAWN_ANCHOR.default_state();
    level.set_block(pos, anchor, crate::update::CLIENTS);
    crate::block::bed::explode_anchor(&mut level, pos);
    assert!(level.block(pos).is_air());
    let hurts = &level.output.explosion_hurts;
    assert_ne!(hurts.len(), 0);
    assert!(
        hurts
            .iter()
            .all(|h| h.bad_respawn_point && h.block == Some((pos, anchor)))
    );
    level.finish_explosion();
    assert!(!level.block(BlockPos::new(2, -61, 0)).is(ids::GRASS_BLOCK));
}
