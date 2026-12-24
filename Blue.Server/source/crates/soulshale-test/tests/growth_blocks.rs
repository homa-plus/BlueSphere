//! `GROWTH_BLOCKS` on Vanilla's trees, huge plants and bone meal: a listener that changes nothing
//! changes nothing, blocks taken out stay as they are and all others are placed.

#![allow(
    clippy::unwrap_used,
    reason = "tests may unwrap, index and do unchecked arithmetic on the values they build"
)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_base::{BlockPos, Direction};
use soulshale_block::{PosExt, StateExt};
use soulshale_data::block::property::{AGE, DOUBLE_BLOCK_HALF, STAGE, WATERLOGGED};
use soulshale_data::block::values::{DoubleBlockHalf, WallSide};
use soulshale_data::block::{BlockId, BlockState, ids};
use soulshale_game::block::bonemeal_apply;
use soulshale_game::hooks::codes::grow_cause;
use soulshale_game::hooks::{Event, EventKind, GameHooks, HookWorld, PlannedBlock};
use soulshale_game::level::Level;
use soulshale_test::game_world::GameWorld;
use soulshale_test::scenario::Scenario;

/// The block that grows; the ground is one below.
const POS: BlockPos = BlockPos::new(8, 100, 8);

/// What a listener does with the blocks of `GROWTH_BLOCKS`.
#[derive(Clone, Copy)]
enum Keep {
    All,
    /// Blocks outside a region: `false` leaves the block out.
    Where(fn(BlockPos) -> bool),
    /// Another state for one block.
    Becomes(BlockId, BlockState),
    Cancel,
}

type Blocks = Vec<PlannedBlock>;

struct Listener {
    keep: Keep,
    /// The blocks and the feature of each event.
    seen: Arc<Mutex<Vec<(Blocks, String)>>>,
}

impl GameHooks for Listener {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::GrowthBlocks
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        assert_eq!(event.cause, grow_cause::PLUGIN);
        let seen = (event.blocks.clone(), event.key.clone());
        self.seen.lock().unwrap().push(seen);
        for block in &mut event.blocks {
            match self.keep {
                Keep::All => {}
                Keep::Cancel => event.cancelled = true,
                Keep::Where(keep) => block.keep = keep(block.pos),
                Keep::Becomes(from, to) if block.state.is(from) => block.state = to,
                Keep::Becomes(..) => {}
            }
        }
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
const FOLLOW: [BlockId; 4] = [
    ids::BAMBOO,
    ids::BIG_DRIPLEAF_STEM,
    ids::TWISTING_VINES_PLANT,
    ids::WEEPING_VINES_PLANT,
];

/// What only trees, huge mushrooms and huge fungi are made of; bone meal on moss places azaleas
/// at most.
const HUGE: [BlockId; 14] = [
    ids::OAK_LOG,
    ids::SPRUCE_LOG,
    ids::BIRCH_LOG,
    ids::JUNGLE_LOG,
    ids::ACACIA_LOG,
    ids::CHERRY_LOG,
    ids::DARK_OAK_LOG,
    ids::PALE_OAK_LOG,
    ids::MANGROVE_LOG,
    ids::POPLAR_LOG,
    ids::MUSHROOM_STEM,
    ids::CRIMSON_STEM,
    ids::WARPED_STEM,
    ids::AZALEA_LEAVES,
];

struct Grown {
    world: GameWorld,
    before: Snapshot,
    after: Snapshot,
    /// The next number of the level random.
    random: i32,
    used: usize,
    seen: Vec<Blocks>,
    /// The feature of the first event.
    feature: Option<String>,
}

fn flat_world() -> GameWorld {
    let json = serde_json::json!({
        "world": {"seed": 1, "layers": [["minecraft:bedrock", 1]]},
        "region": [[0, 100, 0], [15, 115, 15]], "ticks": 1
    });
    let scenario = Scenario::parse("growth_blocks", &json.to_string()).unwrap();
    GameWorld::new(&scenario.world).unwrap()
}

fn grow(case: &Case, seed: i64, keep: Option<Keep>) -> Grown {
    let mut world = flat_world();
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
    let seen: Vec<(Blocks, String)> = std::mem::take(&mut *seen.lock().unwrap());
    let feature = seen.first().map(|s| s.1.clone());
    let seen = seen.into_iter().map(|s| s.0).collect();
    Grown {
        world,
        before,
        after,
        random,
        used,
        seen,
        feature,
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
        assert!(
            heard.seen.len() >= usize::from(changed),
            "{name}, seed {seed}"
        );
        *grew.lock().unwrap().entry(case.name).or_default() += usize::from(changed);
        let Some(seen) = heard.seen.first() else {
            return;
        };
        let grows = heard.feature.unwrap();
        let plants = seen.iter().any(|b| HUGE.iter().any(|&h| b.state.is(h)));
        assert_eq!(!grows.is_empty(), plants, "{name}, seed {seed}: {grows}");
        let listed: BTreeMap<_, _> = seen
            .iter()
            .map(|b| ((b.pos.x, b.pos.y, b.pos.z), b.state))
            .collect();
        assert_eq!(listed.len(), seen.len(), "{name}: a block twice");
        for ((pos, old), new) in all().zip(&heard.before).zip(&heard.after) {
            match listed.get(&(pos.x, pos.y, pos.z)) {
                // The rest of a plant follows its new blocks by neighbour updates.
                Some(&state) => assert!(
                    state == *new || FOLLOW.contains(&new.block()),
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

/// Every block stands alone: one left out stays, all others are placed. Neighbour updates may
/// break what cannot stand then.
fn leave_out(cases: &[Case]) {
    let regions: [fn(BlockPos) -> bool; 6] = [
        |p| p.x <= 8,
        |p| p.y <= 102,
        |p| p.y != 101,
        |p| (p.x + p.y + p.z) % 3 != 0,
        |p| p != POS,
        |_| false,
    ];
    each(cases, 0..6, |case, seed| {
        let keep = regions[usize::try_from(seed).unwrap()];
        let mut grown = grow(case, seed, Some(Keep::Where(keep)));
        let context = format!("{}, seed {seed}", case.name);
        let level = grown.world.level();
        let listed: BTreeMap<_, _> = grown
            .seen
            .iter()
            .flatten()
            .map(|b| ((b.pos.x, b.pos.y, b.pos.z), b.state))
            .collect();
        for ((pos, old), new) in all().zip(&grown.before).zip(&grown.after) {
            let Some(planned) = listed.get(&(pos.x, pos.y, pos.z)) else {
                continue;
            };
            let expected = if keep(pos) { planned } else { old };
            let halved = expected.get(DOUBLE_BLOCK_HALF).is_some();
            let broke = new.is_air() || new.is(ids::WATER);
            let follows = [*expected, *new]
                .iter()
                .any(|s| FOLLOW.contains(&s.block()))
                && !broke;
            assert!(
                expected.block() == new.block()
                    || follows
                    || broke && (halved || !level.can_survive(*expected, pos)),
                "{context}: {pos:?} is {new:?}, not {expected:?}"
            );
        }
    });
}

/// A tree that grows on its own names no player and may be refused; the sapling tries again.
#[test]
fn a_tree_that_grows_on_its_own_is_asked_about() {
    struct Grows(Mutex<Vec<(u32, u128, String)>>);
    impl GameHooks for Grows {
        fn wants(&self, kind: EventKind) -> bool {
            kind == EventKind::GrowthBlocks
        }

        fn event(&self, _: HookWorld<'_>, event: &mut Event) {
            let mut seen = self.0.lock().unwrap();
            event.cancelled = seen.is_empty();
            seen.push((event.cause, event.player, event.key.clone()));
        }
    }
    let mut world = flat_world();
    let level = world.level();
    sapling(level, ids::BIRCH_SAPLING, false);
    let hooks = Arc::new(Grows(Mutex::default()));
    level.set_hooks(hooks.clone());
    for _ in 0..1000 {
        level.block_random_tick_now(POS);
        if !level.block(POS).is(ids::BIRCH_SAPLING) {
            break;
        }
    }
    assert!(level.block(POS).is(ids::BIRCH_LOG));
    let birch = || (grow_cause::RANDOM_TICK, 0, "minecraft:birch".to_owned());
    assert_eq!(*hooks.0.lock().unwrap(), [birch(), birch()]);
}

/// A tree without room is asked about too: its list is the sapling, which stays or becomes what
/// a listener says.
#[test]
fn a_tree_without_room_lists_its_sapling() {
    const LOW: Case = Case {
        name: "birch below a stone",
        build: |l| {
            sapling(l, ids::BIRCH_SAPLING, false);
            fill(l, (4, 102, 4), (12, 102, 12), ids::STONE.default_state());
        },
    };
    let gold = ids::GOLD_BLOCK.default_state();
    for (keep, after) in [
        (Keep::All, ids::BIRCH_SAPLING),
        (Keep::Cancel, ids::BIRCH_SAPLING),
        (Keep::Becomes(ids::BIRCH_SAPLING, gold), ids::GOLD_BLOCK),
    ] {
        let mut grown = grow(&LOW, 1, Some(keep));
        let sapling = PlannedBlock::new(POS, ids::BIRCH_SAPLING.default_state().set(STAGE, 1));
        assert_eq!(grown.seen.first(), Some(&vec![sapling]));
        assert_eq!(grown.feature.as_deref(), Some("minecraft:birch"));
        assert!(grown.world.level().block(POS).is(after));
    }
}

/// How many bees the block at `pos` holds.
fn stored(level: &Level, pos: BlockPos) -> usize {
    let nbt = level.block_entity_nbt(pos);
    match nbt.as_ref().and_then(|nbt| nbt.get("bees")) {
        Some(soulshale_nbt::Tag::List(bees)) => bees.0.len(),
        _ => 0,
    }
}

/// The bees in the nest of a tree, `None` without a nest, and how many are outside.
fn bees(grown: &mut Grown) -> (Option<usize>, usize) {
    let level = grown.world.level();
    let nests = all().filter(|&p| level.block(p).is(ids::BEE_NEST));
    let inside = nests.map(|p| stored(level, p)).max();
    let store = &level.entities.store;
    let kinds = store.ids().filter_map(|id| Some(store.get(id)?.kind()));
    let outside = kinds.filter(|&k| k == soulshale_data::entity::ids::BEE);
    (inside, outside.count())
}

/// The bees belong to the nest: they come with it and with nothing else.
#[test]
fn bees_need_a_placed_nest() {
    let case = &PLANTS[0];
    let nest = |g: &Grown| {
        let mut blocks = g.seen.iter().flatten();
        blocks.any(|b| b.state.is(ids::BEE_NEST))
    };
    let seed = (0..600).find(|&seed| nest(&grow(case, seed, Some(Keep::All))));
    let seed = seed.expect("a tree with a nest");
    let plain = bees(&mut grow(case, seed, None));
    assert!(matches!(plain, (Some(2 | 3), 0)), "{plain:?}");
    let mut kept = grow(case, seed, Some(Keep::All));
    assert_eq!(bees(&mut kept), plain);
    let refused = Keep::Becomes(ids::BEE_NEST, BlockState::AIR);
    assert_eq!(bees(&mut grow(case, seed, Some(refused))), (None, 0));
    let mut none = grow(case, seed, Some(Keep::Where(|_| false)));
    assert_eq!(bees(&mut none), (None, 0));
    // A nest made from another block of the plan has none.
    let other = Keep::Becomes(ids::OAK_LOG, ids::BEE_NEST.default_state());
    let mut more = grow(case, seed, Some(other));
    let level = more.world.level();
    let total: usize = all().map(|p| stored(level, p)).sum();
    assert_eq!(Some(total), plain.0);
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
fn blocks_left_out_of_trees_stay_and_all_others_grow() {
    leave_out(&TREES);
}

#[test]
fn blocks_left_out_of_plants_stay_and_all_others_grow() {
    leave_out(&PLANTS);
}
