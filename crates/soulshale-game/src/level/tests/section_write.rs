//! Section writes ([`Level::set_section_blocks`]): many blocks at once end as the same blocks
//! written a few at a time.

use std::sync::{Arc, Mutex};

use soulshale_base::{BlockMask, BlockPos, ChunkPos, SectionPos};
use soulshale_block::StateExt;
use soulshale_chunk::HeightmapKind;
use soulshale_data::block::{BlockState, ids};

use super::{flat_level, update};
use crate::hooks::{Event, EventKind, GameHooks, HookWorld};
use crate::level::{Level, SectionChanges};
use crate::poi::Occupancy;

const CHUNK: ChunkPos = ChunkPos::new(0, 0);

/// Fewer blocks than make a write replace the section.
const FEW: usize = 200;

fn write(level: &mut Level, y: i32, new: &[Option<BlockState>]) -> usize {
    level
        .set_section_blocks(CHUNK, y, |i| new[i].map(|state| state.0))
        .expect("a loaded chunk")
}

/// `new` in index order, a few blocks per call.
fn write_slowly(level: &mut Level, y: i32, new: &[Option<BlockState>]) -> usize {
    (0..4096usize)
        .step_by(FEW)
        .map(|from| {
            let part = from..from + FEW;
            level
                .set_section_blocks(CHUNK, y, |i| {
                    new[i].filter(|_| part.contains(&i)).map(|state| state.0)
                })
                .expect("a loaded chunk")
        })
        .sum()
}

fn assert_same(actual: &Level, expected: &Level, y: i32) {
    let section = SectionPos::new(CHUNK.x, y, CHUNK.z);
    for index in 0..4096 {
        let pos = BlockMask::position(section, index);
        assert_eq!(actual.block(pos), expected.block(pos), "{pos:?}");
        assert_eq!(
            actual.block_entity_nbt(pos),
            expected.block_entity_nbt(pos),
            "{pos:?}"
        );
    }
    let maps = |level: &Level| {
        let chunk = level.chunks.chunk(CHUNK).expect("chunk");
        chunk.chunk.heightmaps().clone()
    };
    assert_eq!(maps(actual), maps(expected));
    let poi = |level: &Level| {
        let center = BlockPos::new(8, 0, 8);
        let poi = &level.entities.poi;
        let mut found: Vec<_> = poi
            .in_square(|_| true, center, 16, Occupancy::Any)
            .iter()
            .map(|r| (r.pos, r.ty, r.free_tickets))
            .collect();
        found.sort_by_key(|r| r.0);
        found
    };
    assert_eq!(poi(actual), poi(expected));
    // The records packets are made of, in their order.
    let sent = |level: &Level| {
        let changes = level.output.changed.get(&section);
        changes.map(|c| c.positions().collect::<Vec<_>>())
    };
    assert_eq!(sent(actual), sent(expected));
    let changes = |level: &Level| -> Vec<BlockPos> {
        level
            .chunks
            .block_changes_since(soulshale_world::chunks::BlockChangeMark::default())
            .collect()
    };
    assert_eq!(changes(actual), changes(expected));
    assert_eq!(
        actual.output.block_entity_updates,
        expected.output.block_entity_updates
    );
}

#[test]
fn many_blocks_at_once_end_as_a_few_at_a_time() {
    let states = [
        BlockState::AIR,
        ids::STONE.default_state(),
        ids::WATER.default_state(),
        ids::CHEST.default_state(),
        ids::OAK_SIGN.default_state(),
        ids::COMPOSTER.default_state(),
        ids::LECTERN.default_state(),
        ids::CAVE_AIR.default_state(),
        ids::BARREL.default_state(),
    ];
    let (mut actual, mut expected) = (flat_level(), flat_level());
    let mut seed = 0x9E37_79B9_u32;
    let mut random = |bound: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % bound
    };
    for round in 0..8 {
        // The ground, the section above it twice in a row, the top.
        let y = [-4, -3, -3, 19][round % 4];
        // Without and with the blocks that carry more than their state.
        let kinds = if round < 2 { 3 } else { states.len() };
        let new: Vec<_> = (0..4096)
            .map(|_| (random(8) > 0).then(|| states[random(kinds)]))
            .collect();
        let count = write(&mut actual, y, &new);
        assert_eq!(count, write_slowly(&mut expected, y, &new));
        assert!(count > 2000);
        assert_same(&actual, &expected, y);
        assert_eq!(write(&mut actual, y, &new), 0, "nothing left to change");
    }
}

#[test]
fn containers_keep_or_lose_their_items() {
    use soulshale_data::block::property::FACING;
    let chest = ids::CHEST.default_state();
    let turned = chest.set(FACING, soulshale_base::Direction::East);
    assert_ne!(chest, turned);
    let pos = BlockPos::new(5, -44, 5);
    let index = BlockMask::index(pos);
    let items = soulshale_nbt::snbt::parse_compound(
        "{id:\"minecraft:chest\",x:5,y:-44,z:5,Items:[{id:\"minecraft:diamond\",count:3,Slot:0b}]}",
    )
    .expect("snbt");
    let stone = ids::STONE.default_state();
    for (new, keeps) in [
        (chest, true),
        (turned, true),
        (stone, false),
        (ids::BARREL.default_state(), false),
    ] {
        let mut level = flat_level();
        level.set_block(pos, chest, update::CLIENTS);
        assert!(level.load_block_entity_nbt(pos, &items));
        let mut blocks = vec![Some(stone); 4096];
        blocks[index] = Some(new);
        let count = write(&mut level, pos.y >> 4, &blocks);
        assert_eq!(count, 4096 - usize::from(new == chest));
        let saved = level.block_entity_nbt(pos);
        assert_eq!(saved.is_some(), new != stone);
        let kept = saved.is_some_and(|nbt| nbt.get("Items") == items.get("Items"));
        assert_eq!(kept, keeps, "{new:?}");
        // Nothing drops.
        assert_eq!(level.entities.store.ids().count(), 0);
    }
}

/// What a handler of a removed beacon reads.
#[derive(Default)]
struct BeaconGone(Mutex<Vec<(usize, i32, usize)>>);

impl GameHooks for BeaconGone {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::BeaconDeactivate
    }

    fn event(&self, world: HookWorld<'_>, event: &mut Event) {
        let level = world.level.expect("the level");
        let section = event.pos.section();
        let stones = (0..4096)
            .filter(|&i| level.block(BlockMask::position(section, i)).is(ids::STONE))
            .count();
        let height = level.heightmap_y(HeightmapKind::WorldSurface, event.pos);
        let mark = soulshale_world::chunks::BlockChangeMark::default();
        let recorded = level.chunks.block_changes_since(mark).count();
        self.0.lock().unwrap().push((stones, height, recorded));
    }
}

#[test]
fn a_removed_beacon_shows_the_finished_section() {
    let mut level = flat_level();
    let pos = BlockPos::new(3, -48, 3);
    level.set_block(pos, ids::BEACON.default_state(), update::CLIENTS);
    let hooks = Arc::new(BeaconGone::default());
    level.set_hooks(hooks.clone());
    let stone = vec![Some(ids::STONE.default_state()); 4096];
    assert_eq!(write(&mut level, -3, &stone), 4096);
    // The beacon's own change came before.
    assert_eq!(*hooks.0.lock().unwrap(), [(4096, -32, 4097)]);
}

#[test]
fn section_changes_keep_their_order() {
    let section = SectionPos::new(-1, 2, 3);
    let mut many = BlockMask::EMPTY;
    for index in (0..4096).step_by(3) {
        many.insert(index);
    }
    let at = |index| BlockMask::position(section, index);
    let before = [4000, 9, 7];
    let after = [4001, 6, 5];
    for earlier in [&before[..], &[]] {
        let (mut actual, mut expected) = (SectionChanges::default(), SectionChanges::default());
        for &index in earlier {
            actual.insert(at(index));
            expected.insert(at(index));
        }
        // Twice in one tick, then single blocks.
        for _ in 0..2 {
            actual.insert_all(section, &many);
            for pos in many.positions(section) {
                expected.insert(pos);
            }
        }
        for index in after {
            actual.insert(at(index));
            expected.insert(at(index));
        }
        let order = |changes: &SectionChanges| changes.positions().collect::<Vec<_>>();
        assert_eq!(order(&actual), order(&expected));
        for index in 0..4096 {
            assert_eq!(actual.contains(at(index)), expected.contains(at(index)));
        }
    }
}
