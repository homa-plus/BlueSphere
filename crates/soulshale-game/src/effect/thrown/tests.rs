//! What a breaking potion asks the plugins and does then.

use std::sync::{Arc, Mutex};

use soulshale_base::{BlockPos, Direction, Vec3};
use soulshale_data::block::{BlockState, ids as blocks};
use soulshale_world::entity::EntityId;

use super::on_hit;
use crate::hooks::codes::gameplay_action::LINGERING_SPLASH;
use crate::hooks::{Event, EventKind, GameHooks, HookWorld};
use crate::level::tests::flat_level;
use crate::level::{Level, update};
use crate::state::context::SpecialTick;

/// Records the events of breaking potions and answers them.
#[derive(Default)]
struct Answer {
    seen: Mutex<Vec<(EventKind, BlockPos, u32, String)>>,
    cancel: Vec<EventKind>,
    /// Keeps a cloud without effects.
    keep_empty: bool,
}

impl GameHooks for Answer {
    fn wants(&self, kind: EventKind) -> bool {
        matches!(
            kind,
            EventKind::PotionWaterSplash | EventKind::PotionSplash | EventKind::GameplayAction
        )
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        if event.kind == EventKind::GameplayAction && event.flags >> 24 != LINGERING_SPLASH {
            return;
        }
        let seen = (event.kind, event.pos, event.cause, event.text.clone());
        self.seen.lock().expect("no panic").push(seen);
        event.cancelled = self.cancel.contains(&event.kind);
        if self.keep_empty && event.kind == EventKind::GameplayAction {
            event.flags |= 2;
        }
    }
}

/// The ground the potion hits from above, the fire on it and the potion's item.
const GROUND: BlockPos = BlockPos::new(4, -61, 4);
const FIRE: BlockPos = BlockPos::new(4, -60, 4);
const WATER: &str = "{\"minecraft:potion_contents\":{potion:\"minecraft:water\"}}";

/// Breaks a potion of `item` with `components` on the ground next to a blaze: the level after it.
fn broken(item: &str, components: &str, plugin: Option<Arc<Answer>>) -> Level {
    let mut level = flat_level();
    level.set_game_data(Some(soulshale_gamedata::test_support::vanilla_data()));
    level.set_block(FIRE, blocks::FIRE.default_state(), update::CLIENTS);
    let load = |level: &mut Level, nbt: &str| -> EntityId {
        let nbt = soulshale_nbt::snbt::parse_compound(nbt).expect("snbt");
        let before: Vec<EntityId> = level.entities.store.ids().collect();
        assert!(level.load_entity(nbt));
        let mut ids = level.entities.store.ids();
        ids.find(|id| !before.contains(id)).expect("loaded")
    };
    load(&mut level, "{id:blaze,Pos:[5.5d,-60d,4.5d]}");
    let id = load(
        &mut level,
        &format!(
            "{{id:\"{item}\",Pos:[4.5d,-60d,4.5d],Item:{{id:\"{item}\",count:1,components:{components}}}}}"
        ),
    );
    if let Some(plugin) = plugin {
        level.set_hooks(plugin);
    }
    level.output().level_events.clear();
    let at = Vec3::new(4.5, -60.0, 4.5);
    crate::level::mob_env::with_mob_env(&mut level, |level, ents, env, cx| {
        let aabb = ents.store.get(id).expect("the potion").aabb();
        let mut t = SpecialTick {
            level,
            ents,
            env,
            cx,
            id,
        };
        on_hit(&mut t, aabb, 0.0, None, Some((GROUND, Direction::Up)), at);
    });
    level
}

fn kinds(plugin: &Answer) -> Vec<EventKind> {
    let seen = plugin.seen.lock().expect("no panic");
    seen.iter().map(|s| s.0).collect()
}

fn effects(level: &mut Level) -> Vec<i32> {
    let events = &level.output().level_events;
    let mut kinds: Vec<i32> = events.iter().map(|e| e.event).collect();
    kinds.retain(|e| [1053, 1054, 2002, 2007].contains(e));
    kinds
}

fn clouds(level: &Level) -> usize {
    let all = level.entities.store.ids();
    all.filter(|&id| level.entities.cloud(id).is_some()).count()
}

#[test]
fn plugins_hear_of_every_potion_and_its_block() {
    use EventKind::{GameplayAction, PotionSplash, PotionWaterSplash};
    for (item, last) in [
        ("splash_potion", PotionSplash),
        ("lingering_potion", GameplayAction),
    ] {
        for components in ["{}", WATER] {
            let plugin = Arc::new(Answer::default());
            let mut level = broken(item, components, Some(Arc::clone(&plugin)));
            assert_eq!(
                kinds(&plugin),
                [PotionWaterSplash, last],
                "{item} {components}"
            );
            let seen = plugin.seen.lock().expect("no panic");
            assert!(seen.iter().all(|s| (s.1, s.2) == (GROUND, 1)), "{seen:?}");
            // The water hurts the blaze, which is what a potion without it does not.
            assert_eq!(seen[0].3.ends_with("=1,0"), components == WATER, "{seen:?}");
            assert_eq!(effects(&mut level), [2002, 1053]);
            assert_eq!(clouds(&level), 0);
        }
    }
}

#[test]
fn a_cancelled_water_splash_puts_out_no_fire() {
    use EventKind::{PotionSplash, PotionWaterSplash};
    let run = |cancel: &[EventKind]| {
        let plugin = Arc::new(Answer {
            cancel: cancel.to_vec(),
            ..Answer::default()
        });
        let mut level = broken("splash_potion", WATER, Some(plugin));
        let burns = level.block(FIRE) != BlockState::AIR;
        (burns, effects(&mut level).len())
    };
    assert_eq!(run(&[]), (false, 2));
    assert_eq!(run(&[PotionSplash]), (false, 2));
    assert_eq!(run(&[PotionWaterSplash]), (true, 2));
    assert_eq!(run(&[PotionWaterSplash, PotionSplash]), (true, 0));
    let mut plain = broken("splash_potion", WATER, None);
    assert_eq!(plain.block(FIRE), BlockState::AIR);
    assert_eq!(effects(&mut plain), [2002, 1053]);
}

#[test]
fn a_cloud_without_effects_stays_when_the_plugin_wants_it() {
    let run = |keep_empty, cancel: &[EventKind]| {
        let plugin = Arc::new(Answer {
            keep_empty,
            cancel: cancel.to_vec(),
            ..Answer::default()
        });
        clouds(&broken("lingering_potion", "{}", Some(plugin)))
    };
    assert_eq!(run(true, &[]), 1);
    assert_eq!(run(false, &[]), 0);
    assert_eq!(run(true, &[EventKind::GameplayAction]), 0);
    assert_eq!(clouds(&broken("lingering_potion", "{}", None)), 0);
}
