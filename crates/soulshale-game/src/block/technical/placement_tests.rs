//! A template placed in parts against the same template placed in one go.

use soulshale_base::{BlockPos, Direction, Vec3};
use soulshale_block::StateExt;
use soulshale_data::block::property::{EAST, FACING, STAIRS_SHAPE, WATERLOGGED};
use soulshale_data::block::values::StairsShape;
use soulshale_data::block::{BlockState, ids};
use soulshale_nbt::{Compound, List, Tag};
use soulshale_worldgen::template::structure::{
    StructureBlockInfo, StructureEntityInfo, StructureTemplate,
};
use soulshale_worldgen::template::transform::{Mirror, Rotation};

use super::placement::Placement;
use super::templates::PlaceSettings;
use crate::level::tests::flat_level;
use crate::level::{Level, update};

/// Around a chunk border.
const ORIGIN: BlockPos = BlockPos::new(11, -60, 12);
/// A fence beside the template that connects to it.
const BESIDE: BlockPos = BlockPos::new(10, -60, 14);

fn compound(entries: &[(&str, Tag)]) -> Compound {
    let mut c = Compound::new();
    for (name, value) in entries {
        c.insert(*name, value.clone());
    }
    c
}

fn text(s: &str) -> Tag {
    Tag::String(s.into())
}

/// Fences without their connections (some in the world's water), a wired lamp, water, sand,
/// chests with items and loot tables, and entities on both sides of the border.
fn template() -> StructureTemplate {
    let mut blocks = Vec::new();
    let mut put = |x: i32, y: i32, z: i32, state: BlockState, nbt: Option<Compound>| {
        blocks.push(StructureBlockInfo {
            pos: BlockPos::new(x, y, z),
            state,
            nbt,
        });
    };
    let item = compound(&[
        ("Slot", Tag::Byte(3)),
        ("id", text("minecraft:diamond")),
        ("count", Tag::Int(5)),
    ]);
    for x in 0..10 {
        for z in 0..8 {
            let nbt = match (x % 4, z) {
                (1, 5) => Some(compound(&[
                    ("id", text("minecraft:chest")),
                    ("Items", Tag::List(List(vec![Tag::Compound(item.clone())]))),
                ])),
                (3, 5) => Some(compound(&[
                    ("id", text("minecraft:chest")),
                    ("LootTable", text("minecraft:chests/simple_dungeon")),
                ])),
                _ => None,
            };
            let state = match z {
                0 => ids::STONE.default_state(),
                1 => ids::REDSTONE_WIRE.default_state(),
                2 | 3 => ids::OAK_FENCE.default_state(),
                4 if x == 0 => ids::REDSTONE_BLOCK.default_state(),
                4 => ids::REDSTONE_WIRE.default_state(),
                5 if nbt.is_some() => ids::CHEST.default_state(),
                6 if x % 3 == 0 => ids::WATER.default_state(),
                6 => ids::OAK_SLAB.default_state(),
                _ => ids::GLASS_PANE.default_state(),
            };
            put(x, 0, z, state, nbt);
            put(x, 1, z, ids::SAND.default_state(), None);
        }
    }
    let entities = [0.5, 3.5, 4.5, 5.0, 9.5]
        .into_iter()
        .map(|x| {
            let pos = Vec3::new(x, 2.0, 3.5);
            StructureEntityInfo {
                pos,
                block_pos: BlockPos::containing(pos.x, pos.y, pos.z),
                nbt: compound(&[("id", text("minecraft:armor_stand"))]),
            }
        })
        .collect();
    StructureTemplate::filled(BlockPos::new(10, 2, 8), blocks, entities)
}

/// The world a template goes into: water and fences where it will stand and beside it.
fn world() -> Level {
    let mut level = flat_level();
    for x in 0..5 {
        let at = ORIGIN.offset(x, 0, 2);
        level.set_block(at, ids::WATER.default_state(), update::CLIENTS);
    }
    level.set_block(BESIDE, ids::OAK_FENCE.default_state(), update::ALL);
    level
}

/// Every block, block entity and entity around the template, without the entities' UUIDs.
fn seen(level: &Level) -> Compound {
    let from = ORIGIN.offset(-10, -2, -10);
    let around = level.capture_structure(from, BlockPos::new(24, 8, 24), true, &[]);
    let mut nbt = around.save();
    if let Some(Tag::List(List(entities))) = nbt.get_mut("entities") {
        for entity in entities {
            if let Tag::Compound(entity) = entity
                && let Some(Tag::Compound(data)) = entity.get_mut("nbt")
            {
                data.remove("UUID");
            }
        }
    }
    nbt
}

fn planned(level: &Level, settings: &PlaceSettings) -> Placement {
    let template = template();
    level
        .draft_placement(&template, ORIGIN, settings)
        .plan(&template)
}

fn settings(strict: bool) -> PlaceSettings {
    PlaceSettings {
        ignore_entities: false,
        seed: 42,
        strict,
        ..PlaceSettings::default()
    }
}

#[test]
fn parts_place_what_one_go_places() {
    let turned = PlaceSettings {
        rotation: Rotation::Clockwise180,
        mirror: Mirror::LeftRight,
        integrity: 0.7,
        ..settings(false)
    };
    for settings in [settings(false), settings(true), turned] {
        let mut whole = world();
        assert!(whole.place_structure(&template(), ORIGIN, &settings));
        let whole = seen(&whole);
        for max in [1, 7, 60] {
            let mut level = world();
            let mut placement = planned(&level, &settings);
            let mut parts = 1;
            while !placement.place_part(&mut level, max) {
                parts += 1;
            }
            assert!(parts > 2, "{max} blocks a part");
            assert_eq!(seen(&level), whole, "{max} blocks a part, {settings:?}");
        }
    }
    // The template meets what the test is about.
    let mut level = world();
    level.place_structure(&template(), ORIGIN, &settings(false));
    assert_eq!(level.block(BESIDE).get(EAST), Some(true));
    let fence = level.block(ORIGIN.offset(1, 0, 2));
    assert_eq!(fence.get(WATERLOGGED), Some(true));
    let Some(Tag::List(List(entities))) = seen(&level).get("entities").cloned() else {
        panic!("entities");
    };
    assert_eq!(entities.len(), 5);
}

/// What players take between two parts neither comes back nor is filled again.
#[test]
fn blocks_taken_between_two_parts_stay_away() {
    let mut level = world();
    let mut placement = planned(&level, &settings(false));
    let chest = ORIGIN.offset(1, 0, 5);
    let fence = ORIGIN.offset(4, 0, 3);
    level.set_block(BESIDE, BlockState::AIR, update::ALL);
    let mut emptied = false;
    while !placement.place_part(&mut level, 1) {
        if !emptied && level.block(chest).is(ids::CHEST) {
            assert!(
                level.block(fence).is(ids::OAK_FENCE),
                "block entities come after the other blocks"
            );
            let nbt = level.block_entity_nbt(chest).expect("chest");
            assert!(
                matches!(nbt.get("Items"), Some(Tag::List(List(l))) if l.len() == 1),
                "the chest is filled as soon as it stands"
            );
            level
                .load_block_entity_nbt(chest, &compound(&[("Items", Tag::List(List(Vec::new())))]));
            level.set_block(fence, BlockState::AIR, update::CLIENTS);
            emptied = true;
        }
    }
    assert!(emptied);
    assert_eq!(level.block(BESIDE), BlockState::AIR);
    assert_eq!(level.block(fence), BlockState::AIR);
    let nbt = level.block_entity_nbt(chest).expect("chest");
    assert!(!matches!(nbt.get("Items"), Some(Tag::List(List(l))) if !l.is_empty()));
}

/// Stairs beside a template take their shape from the block behind them, two blocks away from
/// the template and here in the next chunk.
#[test]
fn stairs_beside_a_template_look_into_the_next_chunk() {
    let mut level = flat_level();
    let stairs = BlockPos::new(15, -60, 8);
    let east = ids::OAK_STAIRS.default_state().set(FACING, Direction::East);
    level.set_block(stairs, east, update::CLIENTS);
    let behind = ids::OAK_STAIRS
        .default_state()
        .set(FACING, Direction::North);
    level.set_block(stairs.offset(1, 0, 0), behind, update::CLIENTS);
    let stone = StructureBlockInfo {
        pos: BlockPos::ZERO,
        state: ids::STONE.default_state(),
        nbt: None,
    };
    let template = StructureTemplate::filled(BlockPos::new(1, 1, 1), vec![stone], Vec::new());
    assert!(level.place_structure(&template, stairs.offset(-1, 0, 0), &settings(false)));
    assert_eq!(
        level.block(stairs).get(STAIRS_SHAPE),
        Some(StairsShape::OuterLeft)
    );
}

/// `updateNeighborsAt` of the placed blocks: a rail whose ground the template takes away breaks
/// and drops itself once, in one go and in parts.
#[test]
fn a_rail_the_template_breaks_drops_once() {
    let blocks = [
        (BlockPos::ZERO, BlockState::AIR),
        (BlockPos::new(1, 0, 0), ids::STONE.default_state()),
    ];
    let blocks = blocks.map(|(pos, state)| StructureBlockInfo {
        pos,
        state,
        nbt: None,
    });
    let template = StructureTemplate::filled(BlockPos::new(2, 1, 1), blocks.into(), Vec::new());
    let rail = ORIGIN.offset(0, 1, 0);
    for max in [None, Some(1)] {
        let mut level = flat_level();
        level.set_game_data(Some(soulshale_gamedata::test_support::vanilla_data()));
        level.set_block(ORIGIN, ids::STONE.default_state(), update::CLIENTS);
        level.set_block(rail, ids::RAIL.default_state(), update::CLIENTS);
        match max {
            None => assert!(level.place_structure(&template, ORIGIN, &settings(false))),
            Some(max) => {
                let mut placement = level
                    .draft_placement(&template, ORIGIN, &settings(false))
                    .plan(&template);
                while !placement.place_part(&mut level, max) {}
            }
        }
        assert_eq!(level.block(rail), BlockState::AIR);
        assert_eq!(level.blocks_dropped, 1, "{max:?}");
    }
}
