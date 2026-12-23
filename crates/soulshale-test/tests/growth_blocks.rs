//! `GROWTH_BLOCKS` on Vanilla's trees, huge plants and bone meal: a listener that changes nothing
//! changes nothing, and blocks taken out stay as they are without wrong states next to them.

#![allow(
    clippy::unwrap_used,
    reason = "tests may unwrap, index and do unchecked arithmetic on the values they build"
)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_base::{BlockPos, Direction};
use soulshale_block::{PosExt, StateExt};
use soulshale_data::block::property::{AGE, DISTANCE, DOUBLE_BLOCK_HALF, STAGE, WATERLOGGED};
use soulshale_data::block::values::{DoubleBlockHalf, WallSide};
use soulshale_data::block::{BlockId, BlockState, ids};
use soulshale_game::block::bonemeal_apply;
use soulshale_game::hooks::{Event, EventKind, GameHooks, HookWorld, NewText};
use soulshale_game::level::Level;
use soulshale_test::game_world::GameWorld;
use soulshale_test::scenario::Scenario;
use soulshale_test::world::ScenarioWorld;

/// The block that grows; the ground is one below.
const POS: BlockPos = BlockPos::new(8, 100, 8);

/// What a listener does with the blocks of `GROWTH_BLOCKS`.
#[derive(Clone, Copy)]
enum Keep {
    All,
    /// Blocks outside a region: `false` leaves the block out.
    Where(fn(BlockPos) -> bool),
    Cancel,
}

type Blocks = Vec<(BlockPos, u16)>;

struct Listener {
    keep: Keep,
    /// The blocks of each event with their states.
    seen: Arc<Mutex<Vec<Blocks>>>,
}

impl GameHooks for Listener {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::GrowthBlocks
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        let blocks: Blocks = event
            .text
            .split(';')
            .map(|b| {
                let n: Vec<i32> = b.split(',').map(|n| n.parse().unwrap()).collect();
                (
                    BlockPos::new(n[0], n[1], n[2]),
                    u16::try_from(n[3]).unwrap(),
                )
            })
            .collect();
        match self.keep {
            Keep::All => {}
            Keep::Cancel => event.cancelled = true,
            Keep::Where(keep) => {
                let kept: Vec<_> = blocks.iter().map(|b| b.0).filter(|&p| keep(p)).collect();
                let text = soulshale_game::hooks::positions_text(kept.iter());
                event.text_out = Some(NewText::Plain(text));
            }
        }
        self.seen.lock().unwrap().push(blocks);
    }
}

fn all() -> impl Iterator<Item = BlockPos> {
    (0..32 * 32).flat_map(|i| {
        let (x, z) = (i % 32 - 8, i / 32 - 8);
        (98..142).map(move |y| BlockPos::new(x, y, z))
    })
}

type Snapshot = Vec<BlockState>;

fn snapshot(level: &Level) -> Snapshot {
    all().map(|p| level.block(p)).collect()
}

fn fill(level: &mut Level, from: (i32, i32, i32), to: (i32, i32, i32), state: BlockState) {
    for x in from.0..=to.0 {
        for y in from.1..=to.1 {
            for z in from.2..=to.2 {
                level.set_block(BlockPos::new(x, y, z), state, 2 | 16);
            }
        }
    }
}

/// A case: its ground (layers up to y 99) and what stands on it.
struct Case {
    name: &'static str,
    build: fn(&mut Level),
}

fn ground(level: &mut Level, block: BlockId) {
    fill(
        level,
        (-16, 96, -16),
        (31, 98, 31),
        ids::DIRT.default_state(),
    );
    fill(level, (-16, 99, -16), (31, 99, 31), block.default_state());
}

fn sapling(level: &mut Level, block: BlockId, two_by_two: bool) {
    ground(level, ids::GRASS_BLOCK);
    let state = block.default_state();
    let state = if state.get(STAGE).is_some() {
        state.set(STAGE, 1)
    } else {
        state
    };
    let end = if two_by_two { 9 } else { 8 };
    fill(level, (8, 100, 8), (end, 100, end), state);
}

macro_rules! saplings {
    ($($name:literal: $block:ident $two:literal,)*) => {
        [$(Case { name: $name, build: |l| sapling(l, ids::$block, $two) },)*]
    };
}

const TREES: [Case; 14] = saplings![
    "oak": OAK_SAPLING false,
    "spruce": SPRUCE_SAPLING false,
    "mega spruce": SPRUCE_SAPLING true,
    "birch": BIRCH_SAPLING false,
    "jungle": JUNGLE_SAPLING false,
    "mega jungle": JUNGLE_SAPLING true,
    "acacia": ACACIA_SAPLING false,
    "cherry": CHERRY_SAPLING false,
    "dark oak": DARK_OAK_SAPLING true,
    "pale oak": PALE_OAK_SAPLING true,
    "mangrove": MANGROVE_PROPAGULE false,
    "poplar": POPLAR_SAPLING false,
    "azalea": AZALEA false,
    "flowering azalea": FLOWERING_AZALEA false,
];

fn on(level: &mut Level, ground_block: BlockId, state: BlockState) {
    ground(level, ground_block);
    level.set_block(POS, state, 2 | 16);
}

const PLANTS: [Case; 24] = [
    Case {
        name: "oak with flowers (bees)",
        build: |l| {
            sapling(l, ids::OAK_SAPLING, false);
            l.set_block(POS.offset(2, 0, 0), ids::DANDELION.default_state(), 18);
        },
    },
    Case {
        name: "brown mushroom",
        build: |l| on(l, ids::MYCELIUM, ids::BROWN_MUSHROOM.default_state()),
    },
    Case {
        name: "red mushroom",
        build: |l| on(l, ids::MYCELIUM, ids::RED_MUSHROOM.default_state()),
    },
    Case {
        name: "crimson fungus",
        build: |l| on(l, ids::CRIMSON_NYLIUM, ids::CRIMSON_FUNGUS.default_state()),
    },
    Case {
        name: "warped fungus",
        build: |l| on(l, ids::WARPED_NYLIUM, ids::WARPED_FUNGUS.default_state()),
    },
    Case {
        name: "moss",
        build: |l| on(l, ids::STONE, ids::MOSS_BLOCK.default_state()),
    },
    Case {
        name: "pale moss",
        build: |l| on(l, ids::STONE, ids::PALE_MOSS_BLOCK.default_state()),
    },
    Case {
        name: "crimson nylium",
        build: |l| on(l, ids::CRIMSON_NYLIUM, ids::CRIMSON_NYLIUM.default_state()),
    },
    Case {
        name: "netherrack",
        build: |l| on(l, ids::CRIMSON_NYLIUM, ids::NETHERRACK.default_state()),
    },
    Case {
        name: "grass",
        build: |l| {
            ground(l, ids::GRASS_BLOCK);
            l.set_block(POS.below(), ids::DIRT.default_state(), 18);
            l.set_block(POS, ids::GRASS_BLOCK.default_state(), 18);
            fill(
                l,
                (4, 100, 4),
                (7, 100, 12),
                ids::SHORT_GRASS.default_state(),
            );
        },
    },
    Case {
        name: "water",
        build: |l| {
            ground(l, ids::SAND);
            fill(l, (2, 100, 2), (14, 104, 14), ids::WATER.default_state());
        },
    },
    Case {
        name: "tall seagrass",
        build: |l| {
            ground(l, ids::SAND);
            fill(l, (2, 100, 2), (14, 104, 14), ids::WATER.default_state());
            l.set_block(POS, ids::SEAGRASS.default_state(), 18);
        },
    },
    Case {
        name: "wheat",
        build: |l| on(l, ids::FARMLAND, ids::WHEAT.default_state()),
    },
    Case {
        name: "pumpkin stem",
        build: |l| {
            on(
                l,
                ids::FARMLAND,
                ids::PUMPKIN_STEM.default_state().set(AGE, 6),
            );
        },
    },
    Case {
        name: "pitcher crop",
        build: |l| {
            on(
                l,
                ids::FARMLAND,
                ids::PITCHER_CROP.default_state().set(AGE, 2),
            );
        },
    },
    Case {
        name: "tall grass",
        build: |l| on(l, ids::GRASS_BLOCK, ids::SHORT_GRASS.default_state()),
    },
    Case {
        name: "bamboo",
        build: |l| {
            on(l, ids::DIRT, ids::BAMBOO.default_state());
            fill(l, (8, 101, 8), (8, 103, 8), ids::BAMBOO.default_state());
        },
    },
    Case {
        name: "kelp",
        build: |l| {
            ground(l, ids::SAND);
            fill(l, (6, 100, 6), (10, 108, 10), ids::WATER.default_state());
            l.set_block(POS, ids::KELP.default_state(), 18);
        },
    },
    Case {
        name: "twisting vines",
        build: |l| on(l, ids::STONE, ids::TWISTING_VINES.default_state()),
    },
    Case {
        name: "weeping vines",
        build: |l| {
            l.set_block(POS.above(), ids::STONE.default_state(), 18);
            l.set_block(POS, ids::WEEPING_VINES.default_state(), 18);
        },
    },
    Case {
        name: "small dripleaf",
        build: |l| {
            on(l, ids::CLAY, ids::SMALL_DRIPLEAF.default_state());
            let upper = ids::SMALL_DRIPLEAF
                .default_state()
                .set(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper);
            l.set_block(POS.above(), upper, 18);
        },
    },
    Case {
        name: "big dripleaf",
        build: |l| on(l, ids::CLAY, ids::BIG_DRIPLEAF.default_state()),
    },
    Case {
        name: "sea pickle",
        build: |l| {
            ground(l, ids::BRAIN_CORAL_BLOCK);
            fill(l, (2, 100, 2), (14, 104, 14), ids::WATER.default_state());
            let pickle = ids::SEA_PICKLE.default_state().set(WATERLOGGED, true);
            l.set_block(POS, pickle, 18);
        },
    },
    Case {
        name: "pale moss carpet",
        build: |l| {
            let side = soulshale_block::wall_side_property(Direction::East);
            let carpet = ids::PALE_MOSS_CARPET.default_state();
            on(l, ids::STONE, carpet.set(side, WallSide::Low));
            fill(l, (9, 100, 8), (9, 102, 8), ids::STONE.default_state());
        },
    },
];

/// The parts of growing plants that change with the block above or below them.
const FOLLOW: [BlockId; 3] = [
    ids::BAMBOO,
    ids::TWISTING_VINES_PLANT,
    ids::WEEPING_VINES_PLANT,
];

struct Grown {
    world: GameWorld,
    before: Snapshot,
    after: Snapshot,
    /// The next number of the level random.
    random: i32,
    used: usize,
    seen: Vec<Blocks>,
}

fn grow(case: &Case, seed: i64, keep: Option<Keep>) -> Grown {
    let json = serde_json::json!({
        "world": {"seed": 1, "layers": [["minecraft:bedrock", 1]]},
        "region": [[0, 100, 0], [15, 115, 15]], "ticks": 1
    });
    let scenario = Scenario::parse("growth_blocks", &json.to_string()).unwrap();
    let mut world = GameWorld::new(&scenario.world).unwrap();
    let level = world.level();
    (case.build)(level);
    let seen = Arc::default();
    if let Some(keep) = keep {
        level.set_hooks(Arc::new(Listener {
            keep,
            seen: Arc::clone(&seen),
        }));
    }
    *level.random() = LegacyRandom::new(seed);
    let before = snapshot(level);
    // Water is not clicked itself: the block below is, on its top.
    let clicked = if level.block(POS).is(ids::WATER) {
        POS.below()
    } else {
        POS
    };
    // A sapling grows in 45 of 100 tries.
    let mut used = 0;
    let writes = level.chunks.block_change_mark();
    for _ in 0..12 {
        used += usize::from(bonemeal_apply(level, clicked, Direction::Up));
        if level.chunks.block_change_mark() != writes {
            break;
        }
    }
    let after = snapshot(level);
    let random = level.random().next_int();
    let seen = std::mem::take(&mut *seen.lock().unwrap());
    Grown {
        world,
        before,
        after,
        random,
        used,
        seen,
    }
}

/// Runs `check` for each of `cases` and every seed, a few at a time.
fn each(cases: &[Case], seeds: std::ops::Range<i64>, check: impl Fn(&Case, i64) + Sync) {
    let work: Vec<_> = cases
        .iter()
        .flat_map(|case| seeds.clone().map(move |seed| (case, seed)))
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(&(case, seed)) =
                    work.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    check(case, seed);
                }
            });
        }
    });
}

fn keep_all(cases: &[Case]) {
    let grew = Mutex::new(BTreeMap::<&str, usize>::new());
    each(cases, 0..2, |case, seed| {
        let plain = grow(case, seed, None);
        let heard = grow(case, seed, Some(Keep::All));
        let name = case.name;
        for ((pos, a), b) in all().zip(&plain.after).zip(&heard.after) {
            assert_eq!(a, b, "{name}, seed {seed}: {pos:?}");
        }
        assert_eq!(plain.random, heard.random, "{name}, seed {seed}: random");
        assert_eq!(plain.used, heard.used, "{name}, seed {seed}: bone meal");
        let changed = heard.before != heard.after;
        assert_eq!(
            heard.seen.len(),
            usize::from(changed),
            "{name}, seed {seed}"
        );
        *grew.lock().unwrap().entry(case.name).or_default() += usize::from(changed);
        let Some(seen) = heard.seen.first() else {
            return;
        };
        let listed: BTreeMap<_, _> = seen
            .iter()
            .map(|&(p, state)| ((p.x, p.y, p.z), state))
            .collect();
        assert_eq!(listed.len(), seen.len(), "{name}: a block twice");
        for ((pos, old), new) in all().zip(&heard.before).zip(&heard.after) {
            match listed.get(&(pos.x, pos.y, pos.z)) {
                // The rest of a plant follows its new blocks by neighbour updates.
                Some(&state) => assert!(
                    state == new.0 || FOLLOW.contains(&new.block()),
                    "{name}, seed {seed}: {pos:?}"
                ),
                None => assert!(
                    old.block() == new.block() || pos == POS,
                    "{name}, seed {seed}: {pos:?} was not listed"
                ),
            }
        }
    });
    for case in cases {
        assert!(
            grew.lock().unwrap()[case.name] > 0,
            "{} never grew",
            case.name
        );
    }
}

fn cancel(cases: &[Case]) {
    each(cases, 0..1, |case, seed| {
        let grown = grow(case, seed, Some(Keep::Cancel));
        assert!(grown.before == grown.after, "{}", case.name);
        assert!(!grown.seen.is_empty(), "{} was not asked", case.name);
        assert!(grown.used + grown.seen.len() <= 12, "{}", case.name);
    });
}

fn leave_out(cases: &[Case]) {
    let regions: [fn(BlockPos) -> bool; 5] = [
        |p| p.x <= 8,
        |p| p.x > 8,
        |p| p.y <= 102,
        |p| p.y != 101,
        |p| (p.x + p.y + p.z) % 3 != 0,
    ];
    each(cases, 0..5, |case, seed| {
        let keep = regions[usize::try_from(seed).unwrap()];
        let mut grown = grow(case, seed, Some(Keep::Where(keep)));
        let context = format!("{}, seed {seed}", case.name);
        for ((pos, old), new) in all().zip(&grown.before).zip(&grown.after) {
            assert!(
                old == new || keep(pos) || !grown.seen.iter().flatten().any(|b| b.0 == pos),
                "{context}: {pos:?} changed from {old:?} to {new:?}"
            );
        }
        // Leaves learn their distance to a log by scheduled ticks.
        let settle = |grown: &mut Grown| (0..12).for_each(|_| grown.world.step());
        settle(&mut grown);
        let mut whole = None;
        let level = grown.world.level();
        for (pos, old) in all().zip(&grown.before) {
            let state = level.block(pos);
            if state == *old {
                continue;
            }
            assert!(
                level.can_survive(state, pos),
                "{context}: {pos:?} {state:?}"
            );
            let half = match state.get(DOUBLE_BLOCK_HALF) {
                Some(DoubleBlockHalf::Lower) if !state.is(ids::PITCHER_CROP) => Some(pos.above()),
                Some(DoubleBlockHalf::Upper) => Some(pos.below()),
                _ => None,
            };
            if let Some(half) = half {
                assert!(
                    level.block(half).is(state.block()),
                    "{context}: {pos:?} is half"
                );
            }
            // A few leaves of whole trees are wrong until their neighbours change, as in Vanilla.
            if !distance_fits(level, pos) {
                let whole = whole.get_or_insert_with(|| {
                    let mut whole = grow(case, seed, None);
                    settle(&mut whole);
                    whole
                });
                assert!(
                    !distance_fits(whole.world.level(), pos),
                    "{context}: {pos:?} {state:?}"
                );
            }
            assert!(
                !state.is(ids::ATTACHED_PUMPKIN_STEM)
                    || Direction::ALL
                        .iter()
                        .any(|&d| level.block(pos.relative(d)).is(ids::PUMPKIN)),
                "{context}: a stem without its fruit"
            );
        }
    });
}

/// Whether the block at `pos` is no leaves or knows its distance to the nearest log.
fn distance_fits(level: &Level, pos: BlockPos) -> bool {
    let Some(distance) = level.block(pos).get(DISTANCE) else {
        return true;
    };
    let nearest = Direction::ALL.map(|d| leaf_distance(level.block(pos.relative(d))));
    distance == (nearest.into_iter().min().unwrap() + 1).min(7)
}

/// `LeavesBlock.getDistanceAt`.
fn leaf_distance(state: BlockState) -> i32 {
    if soulshale_block::tags()
        .blocks
        .prevents_nearby_leaf_decay
        .contains(state)
    {
        0
    } else {
        state.get(DISTANCE).unwrap_or(7)
    }
}

#[test]
fn trees_grow_the_same_when_a_listener_keeps_all_blocks() {
    keep_all(&TREES);
}

#[test]
fn plants_grow_the_same_when_a_listener_keeps_all_blocks() {
    keep_all(&PLANTS);
}

#[test]
fn a_cancelled_growth_changes_nothing_and_takes_no_bone_meal() {
    cancel(&TREES);
    cancel(&PLANTS);
}

#[test]
fn blocks_left_out_of_trees_stay_and_leave_no_wrong_states() {
    leave_out(&TREES);
}

#[test]
fn blocks_left_out_of_plants_stay_and_leave_no_wrong_states() {
    leave_out(&PLANTS);
}
