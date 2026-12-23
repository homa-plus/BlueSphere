//! [`Level::apply_upgrade_data`]: blocks of chunks from before 1.13 join their neighbours.

use soulshale_base::{BlockPos, ChunkPos, Direction};
use soulshale_data::block::ids;
use soulshale_data::block::property::{CHEST_TYPE, EAST, FACING, WEST};
use soulshale_data::block::values::ChestType;
use soulshale_data::item::ids as items;
use soulshale_nbt::{Compound, Tag};

use super::tests::flat_level;
use super::{BlockEntity, Level, update};
use crate::block::container::ContainerRef;
use crate::item::ItemStack;

const PLACE: u32 = update::CLIENTS | update::KNOWN_SHAPE;

/// Gives a live chunk the tag with every side to work out, beside another tag.
fn mark(level: &mut Level, chunk: ChunkPos) {
    let data = Compound::new()
        .with("Sides", Tag::Byte(-1))
        .with("Indices", Compound::new());
    let tags = Compound::new()
        .with("Other", Tag::Byte(1))
        .with("UpgradeData", data);
    let mut bytes = Vec::new();
    soulshale_nbt::write::write_stored_compound(&tags, &mut bytes).expect("tags");
    level
        .chunks
        .modify_chunk(chunk, |c| {
            c.extra = Some(bytes.into());
            c.upgrade_pending = true;
        })
        .expect("a full chunk");
}

/// Two single chests on both sides of a chunk border become one double chest whichever chunk
/// comes first, also if the other one follows only after a restart. Its menu starts with the
/// chest to the north or west as in 1.12, and no stack is lost or doubled.
#[test]
fn chests_join_across_chunks_with_their_contents() {
    let mut level = flat_level();
    let mut y = -60;
    for facing in [
        Direction::North,
        Direction::South,
        Direction::West,
        Direction::East,
    ] {
        for swapped in [false, true] {
            for loot in [false, true] {
                y += 2;
                // The chest to the north or west, then the other one.
                let (first, second) = if matches!(facing, Direction::North | Direction::South) {
                    (BlockPos::new(-1, y, 5), BlockPos::new(0, y, 5))
                } else {
                    (BlockPos::new(5, y, -1), BlockPos::new(5, y, 0))
                };
                let chest = ids::CHEST.default_state().set(FACING, facing);
                for (pos, item) in [(first, items::DIAMOND), (second, items::STONE)] {
                    assert!(level.set_block(pos, chest, PLACE));
                    if loot && pos == first {
                        let nbt = Compound::new()
                            .with("LootTable", "minecraft:chests/simple_dungeon")
                            .with("LootTableSeed", Tag::Long(7));
                        let Some(BlockEntity::Container(c)) = level.block_entity_mut(pos) else {
                            panic!("a chest");
                        };
                        c.load(&nbt);
                        assert!(c.loot.is_some());
                        continue;
                    }
                    let stack = ItemStack::new(item.0, 3);
                    assert!(ContainerRef::Block(pos).set_slots(&mut level, 4, vec![stack]));
                }
                let mut chunks = [first.chunk(), second.chunk()];
                if swapped {
                    chunks.reverse();
                }
                for chunk in chunks {
                    mark(&mut level, chunk);
                }
                for chunk in chunks {
                    level.apply_upgrade_data(chunk);
                    let holder = ContainerRef::at(&level, second).expect("a chest");
                    let ContainerRef::Double(top, bottom) = holder else {
                        panic!("{facing:?} {swapped}: still single");
                    };
                    let case = format!("{facing:?} {swapped} {loot} {top:?} {bottom:?}");
                    assert_eq!(
                        level.block(top).get(CHEST_TYPE),
                        Some(ChestType::Right),
                        "{case}"
                    );
                    let halves = [top, bottom].map(|pos| match level.block_entity(pos) {
                        Some(BlockEntity::Container(c)) => (
                            c.loot.is_some(),
                            c.items[4].item,
                            c.items.iter().map(|s| s.count).sum::<i32>(),
                        ),
                        _ => panic!("{case}: no chest"),
                    });
                    assert_eq!(halves[1], (false, items::STONE.0, 3), "{case}");
                    if loot {
                        assert!(halves[0].0 && halves[0].2 == 0, "{case}");
                    } else {
                        assert_eq!(halves[0], (false, items::DIAMOND.0, 3), "{case}");
                    }
                    let kept = level.chunks.chunk(chunk).and_then(|c| c.extra.clone());
                    let kept = kept.expect("the other tag");
                    assert!(kept.windows(5).any(|w| w == b"Other"));
                    assert!(!kept.windows(11).any(|w| w == b"UpgradeData"));
                }
            }
        }
    }
}

/// Panes join across the border, a block the tag does not cover stays, and no neighbour update
/// runs: sand that hangs in the air stays there.
#[test]
fn panes_join_and_sand_stays() {
    let mut level = flat_level();
    let y = -50;
    let pane = ids::GLASS_PANE.default_state();
    let (west, east) = (BlockPos::new(-1, y, 5), BlockPos::new(0, y, 5));
    let inner = [BlockPos::new(4, y, 5), BlockPos::new(5, y, 5)];
    for pos in [west, east].into_iter().chain(inner) {
        level.set_block(pos, pane, PLACE);
    }
    let sand = east.relative(Direction::Up);
    level
        .chunks
        .set_block(sand, ids::SAND.default_state().0)
        .expect("a full chunk");
    mark(&mut level, east.chunk());
    level.apply_upgrade_data(east.chunk());
    assert!(level.block(east).flag(WEST));
    assert!(!level.block(west).flag(EAST), "its own chunk joins it");
    assert!(!level.block(inner[0]).flag(EAST), "not listed");
    assert!(!level.chunks.has_block_tick(sand, ids::SAND.0));
    mark(&mut level, west.chunk());
    level.apply_upgrade_data(west.chunk());
    assert!(level.block(west).flag(EAST));
}
