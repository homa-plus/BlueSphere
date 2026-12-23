//! Hoppers next to containers that still have a loot table to roll.

use soulshale_base::BlockPos;
use soulshale_data::block::ids;
use soulshale_data::item::ids as items;

use crate::block::chest_loot::has_loot;
use crate::block::container::{self, items_mut};
use crate::item::ItemStack;
use crate::level::Level;
use crate::map::search::tests::world;

const HOPPER: BlockPos = BlockPos::new(4, -59, 4);
const BELOW: BlockPos = BlockPos::new(4, -60, 4);

/// A hopper with two stone above the container `block` with nine slots of dungeon loot.
fn over(block: &str) -> Level {
    let mut level = world(false);
    let id = if block == "crafter" {
        ids::CRAFTER
    } else {
        ids::DISPENSER
    };
    level.set_block_and_update(BELOW, id.default_state());
    level.set_block_and_update(HOPPER, ids::HOPPER.default_state());
    let nbt = soulshale_nbt::snbt::parse_compound(&format!(
        "{{id:\"minecraft:{block}\",x:4,y:-60,z:4,\
         LootTable:\"minecraft:chests/simple_dungeon\",LootTableSeed:7L}}"
    ))
    .expect("snbt");
    assert!(level.load_block_entity_nbt(BELOW, &nbt));
    if let Some(slot) = items_mut(&mut level, HOPPER).and_then(|s| s.first_mut()) {
        *slot = ItemStack::new(items::STONE.0, 2);
    }
    level
}

fn contents(level: &Level, pos: BlockPos) -> Vec<(u16, i32)> {
    let stacks = container::items(level, pos).expect("a container");
    let filled = stacks.iter().filter(|s| !s.is_empty());
    filled.map(|s| (s.item, s.count)).collect()
}

/// Recorded on Vanilla 26.4.1: a crafter is read without its loot, which `setItem` then rolls
/// before the stone takes the slot; other containers roll it when read and keep all of it.
#[test]
fn only_a_crafter_loses_the_loot_of_the_slot_a_hopper_fills() {
    let loot = [
        (items::ROTTEN_FLESH.0, 1),
        (items::ROTTEN_FLESH.0, 1),
        (items::MELON_SEEDS.0, 2),
        (items::GOLDEN_HORSE_ARMOR.0, 1),
        (items::BONE.0, 8),
        (items::GUNPOWDER.0, 6),
        (items::ENCHANTED_BOOK.0, 1),
        (items::COAL.0, 3),
        (items::ROTTEN_FLESH.0, 1),
    ];
    for block in ["crafter", "dispenser"] {
        let mut level = over(block);
        assert!(!container::has_pending_loot(&level, BELOW) || block == "dispenser");
        let state = level.block(HOPPER);
        let moved = super::transfer(&mut level, HOPPER, state);
        assert!(!has_loot(&level, BELOW));
        let mut expected = loot;
        if block == "crafter" {
            expected[0] = (items::STONE.0, 1);
        }
        assert_eq!(contents(&level, BELOW), expected, "{block}");
        let left = if moved { 1 } else { 2 };
        assert_eq!(contents(&level, HOPPER), [(items::STONE.0, left)]);
        assert_eq!(moved, block == "crafter");
    }
}

/// A hopper below reads a crafter's slots without rolling its loot, so it takes nothing.
#[test]
fn a_hopper_below_leaves_a_crafters_loot_alone() {
    let mut level = over("crafter");
    level.set_block_and_update(HOPPER, ids::AIR.default_state());
    let below = BlockPos::new(4, -61, 4);
    level.set_block_and_update(below, ids::HOPPER.default_state());
    let state = level.block(below);
    assert!(!super::transfer(&mut level, below, state));
    assert!(has_loot(&level, BELOW));
}
