//! The reductions the plugins' damage event reports ([`DamageReductions`], the inputs of
//! Bukkit's damage modifiers) are the ones the server applies: the modifiers over them give
//! the health the entity loses, for a player and for a mob, with a helmet, armour, Resistance
//! and absorption.

use std::sync::{Arc, Mutex};

use soulshale_base::Vec3;
use soulshale_config::GameMode;

use crate::effect::attribute::Attribute;
use crate::hooks::{DamageReductions, DamageWorld, EventKind, GameHooks};
use crate::item::ItemStack;
use crate::mob::fam::SpawnReason;
use crate::mob::{Kind, MobData};
use crate::survival::damage::{
    DamageSource, DamageType, DamageTypes, DeathMessageType, Effects, Scaling, tag,
};

const AT: Vec3 = Vec3::new(0.5, -60.0, 0.5);

/// Records each damage event's amount and reductions.
#[derive(Default)]
struct Reported(Mutex<Vec<(u128, f32, DamageReductions)>>);

impl GameHooks for Reported {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::EntityDamage
    }

    fn entity_damage(
        &self,
        _world: DamageWorld<'_>,
        entity: u128,
        _entity_type: &str,
        _damage_type: &str,
        amount: f32,
        reductions: &DamageReductions,
        _attacker: Option<u128>,
        _direct: Option<u128>,
    ) -> Option<f32> {
        self.0.lock().unwrap().push((entity, amount, *reductions));
        Some(amount)
    }
}

fn types() -> &'static DamageTypes {
    static TYPES: std::sync::OnceLock<DamageTypes> = std::sync::OnceLock::new();
    TYPES.get_or_init(|| {
        let t = |id: &str, tags: u64| DamageType {
            id: id.to_owned(),
            msg_id: id.to_owned(),
            scaling: Scaling::Never,
            exhaustion: 0.1,
            effects: Effects::Hurt,
            death_message_type: DeathMessageType::Default,
            tags,
        };
        DamageTypes::new(vec![
            t("minecraft:generic", tag::BYPASSES_ARMOR),
            t("minecraft:mob_attack", 0),
            t("minecraft:falling_anvil", tag::DAMAGES_HELMET),
        ])
    })
}

/// Bukkit's modifiers as the layer builds them from the event (`DamageModifiers`): `HARD_HAT`,
/// `ARMOR`, `RESISTANCE`, `MAGIC`, then `ABSORPTION`. The health that is left to lose.
fn modified(types: &DamageTypes, source: &DamageSource, amount: f32, r: &DamageReductions) -> f32 {
    let is = |t| types.is(source.kind, t);
    let mut d = amount;
    if is(tag::DAMAGES_HELMET) && r.helmet {
        d *= 0.75;
    }
    d -= r.last_hurt;
    if !is(tag::BYPASSES_ARMOR) {
        let f = 2.0 + r.toughness / 4.0;
        let g = (r.armor - d / f).clamp(r.armor * 0.2, 20.0);
        d *= 1.0 - g / 25.0;
    }
    if !is(tag::BYPASSES_EFFECTS) {
        if r.resistance >= 0 && !is(tag::BYPASSES_RESISTANCE) {
            let i = (r.resistance + 1) * 5;
            d = (d * (25 - i) as f32 / 25.0).max(0.0);
        }
        if r.protection > 0.0 && !is(tag::BYPASSES_ENCHANTMENTS) && d > 0.0 {
            d *= 1.0 - r.protection.clamp(0.0, 20.0) / 25.0;
        }
    }
    (d - r.absorption).max(0.0)
}

/// Hits a player (or a mob) wearing a helmet, with armour, Resistance II and Absorption, twice by
/// `kind`: the event reports them, and the modifiers over them give the health it loses.
fn hit(mob_target: bool, kind: fn(&DamageTypes) -> crate::survival::damage::DamageKind) {
    let mut level = crate::level::tests::flat_level();
    let player = crate::block::spawner_tests::add_player(&mut level, AT, GameMode::Survival);
    let zombie = crate::mob::spawn::add_mob(
        &mut level,
        MobData::new(Kind::Zombie, 1),
        AT + Vec3::new(1.0, 0.0, 0.0),
        0.0,
        SpawnReason::Natural,
    );
    let target = if mob_target { zombie } else { player };
    let helmet = soulshale_data::registry::ITEM
        .id("minecraft:iron_helmet")
        .map(|id| ItemStack::new(id, 1));
    if let Some(p) = level.entities.player_mut(player) {
        p.connection.movement.mark_client_loaded();
    }
    if let Some(helmet) = helmet {
        if mob_target {
            let head = crate::item::EquipmentSlot::Head;
            crate::equip::mob_set_item_slot(&mut level, zombie, head, helmet);
        } else if let Some(slot) = level
            .entities
            .player_mut(player)
            .and_then(|p| p.inventory.get_mut(39))
        {
            *slot = helmet;
        }
    }
    for (attribute, value) in [(Attribute::ARMOR, 7.0), (Attribute::ARMOR_TOUGHNESS, 3.0)] {
        crate::effect::attribute_map::set_base(
            &mut level.entities,
            target,
            attribute,
            value,
            false,
        )
        .expect("living target");
    }
    let uuid = level.entities.store.get(target).map(|e| e.uuid()).unwrap();
    let health = |level: &crate::level::Level| match level.entities.mob(target) {
        Some(m) => m.health,
        None => level
            .entities
            .player(target)
            .map_or(0.0, |p| p.survival.health),
    };
    let hooks = Arc::new(Reported::default());
    level.set_hooks(hooks.clone());
    let mut absorption = 4.0;
    let mut last_hurt = 0.0;
    // The second, stronger hit is within the first one's cool-down.
    for damage in [20.0, 24.0] {
        let before = health(&level);
        let mut source = None;
        crate::level::mob_env::with_mob_env(&mut level, |level, ents, env, cx| {
            env.types = types();
            if last_hurt == 0.0 {
                for (effect, amplifier) in [
                    (crate::effect::MobEffect::RESISTANCE, 1),
                    (crate::effect::MobEffect::ABSORPTION, 0),
                ] {
                    let effect = crate::effect::EffectInstance::new(effect, 100, amplifier);
                    crate::effect::living::add_to_entity(level, ents, env, cx, target, effect);
                }
            }
            let by = if mob_target { player } else { zombie };
            let s = DamageSource {
                cause: Some(by),
                direct: Some(by),
                ..DamageSource::of(kind(env.types))
            };
            source = Some(s);
            crate::mob::combat::hurt(level, ents, env, cx, target, s, damage);
        });
        let source = source.unwrap();
        let lost = before - health(&level);
        let reported = std::mem::take(&mut *hooks.0.lock().unwrap());
        let [(entity, amount, reductions)] = reported[..] else {
            panic!("one damage event: {reported:?}");
        };
        assert_eq!(entity, uuid);
        // The helmet's armour counts too.
        assert!(reductions.armor >= 7.0, "{reductions:?}");
        assert_eq!(
            (
                reductions.toughness,
                reductions.resistance,
                reductions.absorption,
                reductions.last_hurt
            ),
            (3.0, 1, absorption, last_hurt),
            "{reductions:?}"
        );
        assert!(reductions.helmet);
        let expected = modified(types(), &source, amount, &reductions);
        assert!(
            lost > 0.0 && (lost - expected).abs() < 1e-4,
            "lost {lost}, modifiers give {expected}"
        );
        absorption = 0.0;
        last_hurt = if types().is(source.kind, tag::DAMAGES_HELMET) {
            amount * 0.75
        } else {
            amount
        };
    }
}

/// A player and a mob hit by a mob's attack and by a falling anvil (helmet).
#[test]
fn damage_event_reductions_are_the_applied_ones() {
    for mob_target in [false, true] {
        hit(mob_target, |t| t.mob_attack);
        hit(mob_target, |t| t.falling_anvil);
    }
}
