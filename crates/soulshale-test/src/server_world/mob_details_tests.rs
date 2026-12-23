//! Why entities leave the world by themselves, and the effects of a zombie villager's cure, as
//! plugins hear of them (Paper 26.4.1).

#![allow(
    clippy::unwrap_used,
    reason = "tests may unwrap, index and do unchecked arithmetic on the values they build"
)]

use std::sync::{Arc, Mutex};

use soulshale_game::gameplay_actions::action;
use soulshale_game::hooks::codes::remove_cause;
use soulshale_game::hooks::{Event, EventKind, GameHooks, HookWorld};

use super::ServerWorld;
use crate::scenario::Scenario;
use crate::world::ScenarioWorld;

/// The types and causes of the entities that left, and the causes of the effect changes.
#[derive(Default)]
struct Heard {
    left: Mutex<Vec<(String, u32)>>,
    effects: Mutex<Vec<(String, u32)>>,
}

impl GameHooks for Heard {
    fn wants(&self, kind: EventKind) -> bool {
        matches!(
            kind,
            EventKind::EntityWorldChange | EventKind::EntityPotionEffect
        )
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        let entry = |name: &str| (name.replace("minecraft:", ""), event.cause);
        if event.kind == EventKind::EntityPotionEffect {
            self.effects.lock().unwrap().push(entry(&event.key));
        } else if event.flags >> 24 == action::REMOVE_FROM_WORLD {
            self.left.lock().unwrap().push(entry(&event.entity_type));
        }
    }
}

fn world(name: &str) -> (ServerWorld, Arc<Heard>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("soulshale-{name}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("region")).unwrap();
    let json = serde_json::json!({
        "world": {"seed": 1, "snapshot": dir},
        "region": [[0, 200, 0], [15, 215, 15]], "ticks": 1
    });
    let scenario = Scenario::parse(name, &json.to_string()).unwrap();
    let mut world = ServerWorld::new(&scenario.world).unwrap();
    world.step();
    let heard = Arc::new(Heard::default());
    let selected = world.selected;
    let level = world.server.world(selected).level_mut();
    level.set_hooks(heard.clone());
    (world, heard, dir)
}

#[test]
fn entities_leave_the_world_for_papers_causes() {
    let (mut world, heard, dir) = world("remove-causes");
    let mut left = |summon: &str, then: &str| {
        heard.left.lock().unwrap().clear();
        world.server.command(&format!("summon minecraft:{summon}"));
        world.step();
        world.server.command(then);
        world.step();
        world.step();
        std::mem::take(&mut *heard.left.lock().unwrap())
    };
    let wait = "time query gametime";
    for kind in [
        "arrow",
        "trident",
        "snowball",
        "fireball",
        "wither_skull",
        "wind_charge",
        "shulker_bullet",
        "llama_spit",
        "firework_rocket",
        "eye_of_ender",
        "splash_potion",
        "evoker_fangs",
        "area_effect_cloud",
        "leash_knot",
        "oak_boat",
        "minecart",
        "item_frame",
    ] {
        assert_eq!(
            left(&format!("{kind} 8 -150 8"), wait),
            [(kind.to_owned(), remove_cause::OUT_OF_WORLD)]
        );
    }
    let old = [
        (
            "falling_block",
            "{BlockState:\"stone\",Time:599,NoGravity:1b}",
            remove_cause::DROP,
        ),
        (
            "item",
            "{Item:{id:stone},Age:5999s,NoGravity:1b}",
            remove_cause::DESPAWN,
        ),
        (
            "experience_orb",
            "{Age:5999s,NoGravity:1b}",
            remove_cause::DESPAWN,
        ),
        (
            "endermite",
            "{Lifetime:2399,NoGravity:1b}",
            remove_cause::DESPAWN,
        ),
        ("zombie", "{NoAI:1b,NoGravity:1b}", remove_cause::DESPAWN),
    ];
    for (kind, data, cause) in old {
        let then = if kind == "zombie" {
            "difficulty peaceful"
        } else {
            wait
        };
        let gone = left(&format!("{kind} 8 230 8 {data}"), then);
        assert_eq!(gone.first(), Some(&(kind.to_owned(), cause)), "{gone:?}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_loaded_cure_has_its_effects() {
    use soulshale_game::hooks::codes::effect_cause::CONVERSION;

    let (mut world, heard, dir) = world("loaded-cure");
    let mut run = |line: &str| {
        heard.effects.lock().unwrap().clear();
        let answer = world.server.command_at(line, soulshale_base::Vec3::ZERO);
        let passed = answer.iter().any(|line| line.starts_with("result true"));
        (passed, std::mem::take(&mut *heard.effects.lock().unwrap()))
    };
    let effect = |name: &str| (name.to_owned(), CONVERSION);
    let test = |effect: &str| {
        format!(
            "execute if entity @e[type=zombie_villager,nbt={{active_effects:[{{id:\"minecraft:{effect}\"}}]}}]"
        )
    };
    // A new one has the strength from the start: no plugin hears of it.
    let weak = "active_effects:[{id:\"minecraft:weakness\",duration:900}]";
    let (_, events) = run(&format!(
        "summon zombie_villager 8 230 8 {{NoAI:1b,NoGravity:1b,ConversionTime:9000,{weak}}}"
    ));
    assert_eq!(events, []);
    assert!(run(&test("strength")).0);
    assert!(!run(&test("weakness")).0);
    run("kill @e[type=zombie_villager]");
    run(&format!(
        "summon zombie_villager 8 230 8 {{NoAI:1b,NoGravity:1b,{weak}}}"
    ));
    let one = "@e[type=zombie_villager,nbt={Health:20.0f},limit=1]";
    let (_, events) = run(&format!("data merge entity {one} {{ConversionTime:8000}}"));
    assert_eq!(events, [effect("weakness"), effect("strength")]);
    assert!(run(&test("strength")).0);
    std::fs::remove_dir_all(dir).unwrap();
}
