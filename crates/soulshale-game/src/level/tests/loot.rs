use super::*;

/// A container Paper saved with its loot table still set (`lootables.auto-replenish`, plugins)
/// keeps its stacks through load and save, as on Paper.
#[test]
fn loot_table_container_keeps_its_items() {
    let mut level = flat_level();
    let pos = BlockPos::new(5, -60, 5);
    let index: usize = (4 * 16 + 5) * 16 + 5;
    let barrel = ids::BARREL.default_state();
    let placed = level.set_section_blocks(ChunkPos::new(0, 0), -4, |i| {
        (i == index).then_some(barrel.0)
    });
    assert_eq!(placed, Some(1));
    let nbt = soulshale_nbt::snbt::parse_compound(
        "{id:\"minecraft:barrel\",x:5,y:-60,z:5,LootTable:\"minecraft:chests/simple_dungeon\",\
         LootTableSeed:7L,Items:[{id:\"minecraft:diamond\",count:3,Slot:0b}]}",
    )
    .expect("snbt");
    assert!(level.load_block_entity_nbt_paper(pos, &nbt));
    let saved = level.block_entity_nbt(pos).expect("saved");
    assert_eq!(saved.get("Items"), nbt.get("Items"));
    // A command's load (`/data merge`) drops them, as Vanilla's `tryLoadLootTable` does.
    assert!(level.load_block_entity_nbt(pos, &nbt));
    let saved = level.block_entity_nbt(pos).expect("saved");
    assert_eq!(saved.get("Items"), None);
    assert_eq!(saved.get("LootTable"), nbt.get("LootTable"));
    assert_eq!(saved.get("LootTableSeed"), nbt.get("LootTableSeed"));
}

/// A rolled loot table leaves its seed and when that was, only in memory: neither is saved, and
/// the table is not rolled again. Paper's records are saved next to a table.
#[test]
fn rolled_loot_leaves_its_seed_and_time() {
    use crate::block::chest_loot::{loot_ref, unpack, unpack_entity};
    use crate::state::block::loot::RECORDS_KEY;
    let mut level = flat_level();
    let pos = BlockPos::new(5, -60, 5);
    level.set_block(pos, ids::BARREL.default_state(), update::CLIENTS);
    let nbt = soulshale_nbt::snbt::parse_compound(
        "{LootTable:\"minecraft:chests/simple_dungeon\",LootTableSeed:7L,\"Paper.LootableData\":\
         {numRefills:2,lastFill:5L,nextRefill:6L}}",
    )
    .expect("snbt");
    assert!(level.load_block_entity_nbt_paper(pos, &nbt));
    let saved = level.block_entity_nbt(pos).expect("saved");
    assert_eq!(saved.get(RECORDS_KEY), nbt.get(RECORDS_KEY));
    let now = crate::player::now_millis();
    unpack(&mut level, pos, None);
    let of = |level: &Level| {
        let loot = level.block_entity(pos).and_then(loot_ref).flatten();
        loot.cloned().expect("loot")
    };
    let loot = of(&level);
    assert_eq!((loot.table, loot.seed, loot.next_refill), (None, 7, 6));
    assert!(loot.last_fill >= now);
    let saved = level.block_entity_nbt(pos).expect("saved");
    for key in ["LootTable", "LootTableSeed", RECORDS_KEY] {
        assert_eq!(saved.get(key), None, "{key}");
    }
    // Data without a table read into it (`/data merge`) keeps the records, not the seed.
    assert!(level.load_block_entity_nbt(pos, &saved));
    let kept = of(&level);
    assert_eq!((kept.seed, kept.last_fill), (0, loot.last_fill));
    unpack(&mut level, pos, None);
    assert_eq!(level.block_entity_nbt(pos), Some(saved));

    let cart = soulshale_nbt::snbt::parse_compound(
        "{id:\"minecraft:chest_minecart\",Pos:[4.5d,-60.0d,4.5d],UUID:[I;1,2,3,4],\
         LootTable:\"minecraft:chests/simple_dungeon\",LootTableSeed:7L}",
    )
    .expect("snbt");
    assert!(level.load_entity(cart));
    let uuid = 0x0000_0001_0000_0002_0000_0003_0000_0004;
    let id = level.entities.store.by_uuid(uuid).expect("cart");
    unpack_entity(&mut level, id, None);
    let loot = level.entities.container_loot(id).flatten().expect("loot");
    assert_eq!((loot.unrolled(), loot.seed), (None, 7));
    assert!(loot.last_fill >= now);
    let saved = level.save_entity(id).expect("saved");
    assert_eq!(saved.get("LootTableSeed"), None);
    assert_eq!(saved.get(RECORDS_KEY), None);
}
