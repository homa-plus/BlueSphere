use super::*;
use crate::item::ItemStack;
use soulshale_base::Vec3;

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

const BARREL_AT: BlockPos = BlockPos::new(5, -60, 5);

/// A plugin that adds an emerald to the container and to the opening player's inventory while
/// the loot of a container is made.
struct OnLoot;

impl crate::hooks::GameHooks for OnLoot {
    fn wants(&self, kind: crate::hooks::EventKind) -> bool {
        kind == crate::hooks::EventKind::LootGenerate
    }

    fn event_level(&self, lent: &mut crate::hooks::LentLevel<'_>, event: &mut crate::hooks::Event) {
        let level = &mut *lent.level;
        let container = crate::block::ContainerRef::Block(BARREL_AT);
        assert!(container.is_empty(level));
        assert!(!container.read_rolls(level, &(0..27)), "rolled once");
        container.set_slots(
            level,
            0,
            vec![ItemStack::new(soulshale_data::item::ids::EMERALD.0, 1)],
        );
        if event.player != 0 {
            let inventory = level.entities.acting_inventory_mut(event.player);
            let inventory = inventory.expect("the opening player's inventory");
            assert!(inventory.container.is_none(), "it opens after its loot");
            inventory.items[3] = ItemStack::new(soulshale_data::item::ids::EMERALD.0, 1);
        }
    }
}

/// The loot goes next to what a handler puts into the container, whether a player opens it or a
/// plugin reads it; none of it is lost or made twice.
#[test]
fn loot_goes_next_to_what_its_handlers_put_into_the_container() {
    use crate::block::spawner_tests::add_player;
    use soulshale_config::GameMode;
    let table = "{LootTable:\"minecraft:chests/simple_dungeon\",LootTableSeed:7L}";
    let nbt = soulshale_nbt::snbt::parse_compound(table).expect("snbt");
    let container = crate::block::ContainerRef::Block(BARREL_AT);
    let count = |level: &Level| -> i32 { (0..27).map(|i| container.get(level, i).count).sum() };
    let barrel = || {
        let mut level = crate::map::search::tests::world(false);
        level.set_block_and_update(BARREL_AT, ids::BARREL.default_state());
        assert!(level.load_block_entity_nbt(BARREL_AT, &nbt));
        level
    };
    let mut plain = barrel();
    container.roll_read(&mut plain, &(0..1));
    let loot = count(&plain);
    assert!(loot > 0);
    for opened in [false, true] {
        let mut level = barrel();
        level.set_hooks(std::sync::Arc::new(OnLoot));
        assert!(container.read_rolls(&level, &(0..1)));
        if opened {
            let viewer = add_player(&mut level, Vec3::new(0.5, -60.0, 0.5), GameMode::Survival);
            let name = soulshale_data::names::menu::GENERIC_9X3;
            let ready = crate::menu::prepare_bound(&mut level, viewer, name, BARREL_AT, 1);
            assert_eq!(ready, Some(true));
            let player = level.entities.player(viewer).expect("player");
            assert_eq!(
                player.inventory.items[3],
                ItemStack::new(soulshale_data::item::ids::EMERALD.0, 1)
            );
        } else {
            container.roll_read(&mut level, &(0..1));
        }
        assert_eq!(
            container.get(&level, 0),
            ItemStack::new(soulshale_data::item::ids::EMERALD.0, 1)
        );
        assert_eq!(count(&level), loot + 1);
        container.roll_read(&mut level, &(0..27));
        assert_eq!(count(&level), loot + 1, "a second read rolls nothing");
    }
}
