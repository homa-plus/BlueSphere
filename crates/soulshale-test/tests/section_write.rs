//! Whole sections written at once (`Level::set_section_blocks`, the plugins' `chunks.write`) in
//! a world with light and storage: the light settles as after small writes, and a write while
//! the chunk is being saved is there after an unload.

#![allow(
    clippy::unwrap_used,
    reason = "tests may unwrap, index and do unchecked arithmetic on the values they build"
)]

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_data::block::{BlockId, BlockState};
use soulshale_test::game_world::GameWorld;
use soulshale_test::scenario::Scenario;
use soulshale_test::world::ScenarioWorld;

fn world() -> GameWorld {
    let scenario = Scenario::parse(
        "section_write",
        r#"{"region": [[0, -61, 0], [15, -55, 15]], "light": true, "ticks": 1}"#,
    )
    .unwrap();
    GameWorld::new(&scenario.world).unwrap()
}

fn state(name: &str) -> BlockState {
    BlockId::by_name(name).unwrap().default_state()
}

/// Writes `new` to a section of `chunk`, `at_once` blocks per call.
fn write(
    world: &mut GameWorld,
    chunk: ChunkPos,
    y: i32,
    at_once: usize,
    new: impl Fn(usize) -> BlockState,
) {
    for from in (0..4096usize).step_by(at_once) {
        let part = from..from + at_once;
        world
            .level()
            .set_section_blocks(chunk, y, |i| part.contains(&i).then(|| new(i).0))
            .unwrap();
    }
}

#[test]
fn light_settles_as_after_small_writes() {
    let blocks = [
        state("minecraft:air"),
        state("minecraft:stone"),
        state("minecraft:glowstone"),
        state("minecraft:oak_leaves"),
        state("minecraft:water"),
    ];
    let chunk = ChunkPos::new(0, 0);
    let [actual, expected] = [4096, 128].map(|at_once| {
        let mut world = world();
        let mut after = Vec::new();
        // A lid over the chunk, a mixed section, the lid dug away again.
        for step in 0..3 {
            match step {
                0 => write(&mut world, chunk, 2, at_once, |_| blocks[1]),
                1 => write(&mut world, chunk, -3, at_once, |i| {
                    blocks[(i * 7 + (i >> 8) * 3) % 5]
                }),
                _ => write(&mut world, chunk, 2, at_once, |_| blocks[0]),
            }
            world.settle_light();
            for z in -1..=1 {
                for x in -1..=1 {
                    let around = world.level().chunks.chunk(ChunkPos::new(x, z)).unwrap();
                    after.push(around.chunk.light().clone());
                }
            }
        }
        after
    });
    assert!(actual[4] != actual[13] && actual[13] != actual[22]);
    assert_eq!(actual, expected);
}

#[test]
fn a_write_during_a_save_is_there_after_an_unload() {
    let mut world = world();
    let chunk = ChunkPos::new(40, 40);
    let ticket_level = world.level().chunks.player_ticket_level();
    let load = |world: &mut GameWorld| {
        let ticket = world.level().chunks.add_ticket(chunk, ticket_level);
        for _ in 0..200 {
            if world.level().chunks.is_loaded_full(chunk) {
                return ticket;
            }
            world.step();
        }
        panic!("the chunk does not load");
    };
    let ticket = load(&mut world);
    let (stone, chest) = (state("minecraft:stone"), state("minecraft:chest"));
    write(&mut world, chunk, 0, 4096, |_| stone);
    // A save holds the chunk with the first write.
    world.level().chunks.start_save_round(None);
    let captured = std::sync::Arc::clone(world.level().chunks.chunk(chunk).unwrap());
    world
        .level()
        .chunks
        .autosave_step(std::time::Duration::from_secs(1));
    let new = |i: usize| {
        if i.is_multiple_of(5) {
            chest
        } else {
            BlockState([1, 2, 3, 4][i % 4])
        }
    };
    write(&mut world, chunk, 0, 4096, new);
    let index = usize::try_from(-captured.chunk.min_section()).unwrap();
    assert_eq!(
        captured.chunk.sections()[index].blocks().single(),
        Some(stone.0)
    );
    let pos = BlockPos::new(chunk.x * 16, 0, chunk.z * 16);
    let nbt = soulshale_nbt::snbt::parse_compound(&format!(
        "{{id:\"minecraft:chest\",x:{},y:0,z:{},Items:[{{id:\"minecraft:diamond\",count:3,Slot:0b}}]}}",
        pos.x, pos.z
    ))
    .unwrap();
    assert!(world.level().load_block_entity_nbt(pos, &nbt));
    drop(captured);

    world.level().chunks.remove_ticket(ticket);
    for _ in 0..2000 {
        if world.level().chunks.chunk(chunk).is_none() {
            break;
        }
        world.step();
        world
            .level()
            .chunks
            .autosave_step(std::time::Duration::from_secs(1));
    }
    assert!(world.level().chunks.chunk(chunk).is_none(), "not unloaded");
    assert!(world.level().block_entity_nbt(pos).is_none());
    load(&mut world);
    let loaded = world.level().chunks.chunk(chunk).unwrap();
    let mut blocks = [0; 4096];
    loaded.chunk.section_blocks(index).copy_to(&mut blocks);
    for (i, &block) in blocks.iter().enumerate() {
        assert_eq!(block, new(i).0, "{i}");
    }
    let saved = world.level().block_entity_nbt(pos).unwrap();
    assert_eq!(saved.get("Items"), nbt.get("Items"));
}
