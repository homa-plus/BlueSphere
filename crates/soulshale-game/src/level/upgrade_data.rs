//! `UpgradeData`: what the 1.13 flattening left for the game to do. States that depend on the
//! blocks around (panes, fences, redstone wire, stairs, double chests, …) are worked out when
//! the chunk starts ticking, as its eight neighbours are full then.

use soulshale_base::{BlockPos, ChunkPos, Direction};
use soulshale_block::{self as shared, Class, StateExt};
use soulshale_data::block::property::{AGE, CHEST_TYPE, FACING};
use soulshale_data::block::values::ChestType;
use soulshale_data::block::{BlockId, BlockState, ids};
use soulshale_data::registry::{BLOCK, FLUID, Registry};
use soulshale_nbt::{Budget, Compound, List, Tag};
use soulshale_world::ticks::TickPriority;

use super::{BlockEntity, Level, UPDATE_LIMIT, update};

/// The x and z ranges of the chunk's border by `Direction8` ordinal (the bits of `Sides`):
/// north, north-east, east, south-east, south, south-west, west, north-west.
const SIDES: [([i32; 2], [i32; 2]); 8] = [
    ([1, 14], [0, 0]),
    ([15, 15], [0, 0]),
    ([15, 15], [1, 14]),
    ([15, 15], [15, 15]),
    ([1, 14], [15, 15]),
    ([0, 0], [15, 15]),
    ([0, 0], [1, 14]),
    ([0, 0], [0, 0]),
];

const FLAGS: u32 = update::CLIENTS | update::KNOWN_SHAPE;

impl Level {
    /// `UpgradeData.upgrade(chunk)` of a chunk that starts ticking, which has the tag at most
    /// once: it is dropped before its blocks change, and both are saved together.
    pub(super) fn apply_upgrade_data(&mut self, chunk: ChunkPos) {
        let Some(extra) = self.chunks.take_upgrade_pending(chunk) else {
            return;
        };
        let Ok(Some(Tag::Compound(mut tags))) =
            soulshale_nbt::read::read_network(&mut &extra[..], &mut Budget::record(extra.len()))
        else {
            return;
        };
        let Some(Tag::Compound(data)) = tags.remove("UpgradeData") else {
            return;
        };
        let mut rest = Vec::new();
        if soulshale_nbt::write::write_stored_compound(&tags, &mut rest).is_err() {
            return;
        }
        let rest = (!tags.is_empty()).then(|| rest.into());
        self.chunks.set_stored_extra(chunk, rest);
        self.upgrade_inside(chunk, &data);
        let sides = data.get("Sides").and_then(Tag::as_i64).unwrap_or(0);
        for (bit, side) in SIDES.into_iter().enumerate() {
            if sides >> bit & 1 != 0 {
                self.upgrade_side(chunk, side);
            }
        }
        for (pos, kind, delay, priority) in ticks(&data, "neighbor_block_ticks", &BLOCK) {
            let block = kind.map_or_else(|| self.block(pos).block(), BlockId);
            self.schedule_block_tick_with(pos, block, delay, priority);
        }
        for (pos, kind, delay, priority) in ticks(&data, "neighbor_fluid_ticks", &FLUID) {
            let fluid = kind.unwrap_or_else(|| self.fluid(pos).info().fluid);
            self.chunks.schedule_fluid_tick(pos, fluid, delay, priority);
        }
    }

    /// `upgradeInside`: the blocks `Indices` lists per section.
    fn upgrade_inside(&mut self, chunk: ChunkPos, data: &Compound) {
        let Some(indices) = data.get("Indices").and_then(Tag::as_compound) else {
            return;
        };
        for (section, bottom) in (self.min_y..=self.max_y).step_by(16).enumerate() {
            let Some(Tag::IntArray(indices)) = indices.get(&section.to_string()) else {
                continue;
            };
            for &index in indices {
                self.upgrade_block(BlockPos::new(
                    chunk.x * 16 + (index & 15),
                    bottom + (index >> 8 & 15),
                    chunk.z * 16 + (index >> 4 & 15),
                ));
            }
        }
    }

    /// `upgradeSides`: every block of one side of the chunk's border.
    fn upgrade_side(&mut self, chunk: ChunkPos, ([x0, x1], [z0, z1]): ([i32; 2], [i32; 2])) {
        for z in z0..=z1 {
            for y in self.min_y..=self.max_y {
                for x in x0..=x1 {
                    self.upgrade_block(BlockPos::new(chunk.x * 16 + x, y, chunk.z * 16 + z));
                }
            }
        }
    }

    /// The shape of the block at `pos` by its six neighbours, without neighbour updates.
    fn upgrade_block(&mut self, pos: BlockPos) {
        let old = self.block(pos);
        // Most blocks keep their state whatever is around. Those with a block entity may do more
        // than `shared` knows (beehives, jukeboxes).
        if shared::class_of(old) == Class::Plain && old.block().info().block_entity == u16::MAX {
            return;
        }
        let mut new = old;
        for direction in Direction::ALL {
            let neighbour_pos = pos.relative(direction);
            let neighbour = self.block(neighbour_pos);
            new = match fixer(new.block()) {
                Fixer::Keep => new,
                Fixer::Default => self.update_shape(new, pos, direction, neighbour_pos, neighbour),
                Fixer::Chest => self.join_chest(new, pos, direction, neighbour_pos, neighbour),
                Fixer::Stem(fruit, attached) => {
                    if new.get(AGE) == Some(7) && neighbour.is(fruit) {
                        attached.default_state().set(FACING, direction)
                    } else {
                        new
                    }
                }
            };
        }
        self.update_or_destroy(old, new, pos, FLAGS, UPDATE_LIMIT);
    }

    /// `BlockFixers.CHEST`: two single chests side by side become a double chest. 1.12 put the
    /// half to the north or west on top, today the right half is: chests that face north or east
    /// exchange their stacks, so the menu shows them as it did.
    fn join_chest(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        direction: Direction,
        neighbour_pos: BlockPos,
        neighbour: BlockState,
    ) -> BlockState {
        let single = |state: BlockState| state.get(CHEST_TYPE) == Some(ChestType::Single);
        let Some(facing) = state.get(FACING) else {
            return state;
        };
        if !neighbour.is(state.block())
            || !shared::is_horizontal(direction)
            || !single(state)
            || !single(neighbour)
            || shared::axis(direction) == shared::axis(facing)
            || neighbour.get(FACING) != Some(facing)
        {
            return state;
        }
        let (own, other) = if direction == shared::clockwise(facing) {
            (ChestType::Left, ChestType::Right)
        } else {
            (ChestType::Right, ChestType::Left)
        };
        self.set_block(neighbour_pos, neighbour.set(CHEST_TYPE, other), FLAGS);
        if matches!(facing, Direction::North | Direction::East) {
            self.swap_chest_contents(pos, neighbour_pos);
        }
        state.set(CHEST_TYPE, own)
    }

    /// `ChestBlockEntity.swapContents`. A loot table moves with the stacks if only one chest has
    /// one: Vanilla leaves it, and stacks beside a loot table are not saved.
    fn swap_chest_contents(&mut self, a: BlockPos, b: BlockPos) {
        let (Some(BlockEntity::Container(one)), Some(BlockEntity::Container(two))) =
            (self.block_entity(a), self.block_entity(b))
        else {
            return;
        };
        let with_loot = one.loot.is_some() != two.loot.is_some();
        let (mut items, mut loot) = (two.items.clone(), two.loot.clone());
        if let Some(BlockEntity::Container(one)) = self.block_entity_mut(a) {
            std::mem::swap(&mut one.items, &mut items);
            if with_loot {
                std::mem::swap(&mut one.loot, &mut loot);
            }
        }
        if let Some(BlockEntity::Container(two)) = self.block_entity_mut(b) {
            two.items = items;
            if with_loot {
                two.loot = loot;
            }
        }
    }
}

/// The ticks of the list `name`: positions, kinds (`None`: whatever is there), delays and
/// priorities.
fn ticks(
    data: &Compound,
    name: &str,
    registry: &Registry,
) -> Vec<(BlockPos, Option<u16>, i32, TickPriority)> {
    let Some(Tag::List(List(list))) = data.get(name) else {
        return Vec::new();
    };
    let tick = |tag: &Tag| {
        let tag = tag.as_compound()?;
        let int = |name| i32::try_from(tag.get(name)?.as_i64()?).ok();
        let pos = BlockPos::new(int("x")?, int("y")?, int("z")?);
        let kind = match tag.get("i") {
            Some(Tag::String(name)) => registry.id(name).filter(|&id| id != 0),
            _ => None,
        };
        // `TickPriority.byValue` clamps unknown values.
        let priority = i8::try_from(int("p").unwrap_or(0).clamp(-3, 3)).unwrap_or(0);
        Some((pos, kind, int("t")?, TickPriority(priority)))
    };
    list.iter().filter_map(tick).collect()
}

/// `UpgradeData.BlockFixer`. Vanilla's `LEAVES` is [`Fixer::Default`]: it collects leaves whose
/// `updateShape` changes their state, which none does.
enum Fixer {
    /// `BLACKLIST`: stays as it is.
    Keep,
    /// `DEFAULT`: `updateShape`.
    Default,
    /// `CHEST`.
    Chest,
    /// `STEM_BLOCK`: a grown stem beside its fruit (the first block) becomes the second.
    Stem(BlockId, BlockId),
}

fn fixer(block: BlockId) -> Fixer {
    match block {
        ids::CHEST | ids::TRAPPED_CHEST => Fixer::Chest,
        ids::MELON_STEM => Fixer::Stem(ids::MELON, ids::ATTACHED_MELON_STEM),
        ids::PUMPKIN_STEM => Fixer::Stem(ids::PUMPKIN, ids::ATTACHED_PUMPKIN_STEM),
        // As in Vanilla without the cherry wall sign and the signs of bamboo, mangrove, crimson
        // and warped wood.
        ids::OBSERVER
        | ids::NETHER_PORTAL
        | ids::WHITE_CONCRETE_POWDER
        | ids::ORANGE_CONCRETE_POWDER
        | ids::MAGENTA_CONCRETE_POWDER
        | ids::LIGHT_BLUE_CONCRETE_POWDER
        | ids::YELLOW_CONCRETE_POWDER
        | ids::LIME_CONCRETE_POWDER
        | ids::PINK_CONCRETE_POWDER
        | ids::GRAY_CONCRETE_POWDER
        | ids::LIGHT_GRAY_CONCRETE_POWDER
        | ids::CYAN_CONCRETE_POWDER
        | ids::PURPLE_CONCRETE_POWDER
        | ids::BLUE_CONCRETE_POWDER
        | ids::BROWN_CONCRETE_POWDER
        | ids::GREEN_CONCRETE_POWDER
        | ids::RED_CONCRETE_POWDER
        | ids::BLACK_CONCRETE_POWDER
        | ids::ANVIL
        | ids::CHIPPED_ANVIL
        | ids::DAMAGED_ANVIL
        | ids::DRAGON_EGG
        | ids::GRAVEL
        | ids::SAND
        | ids::RED_SAND
        | ids::OAK_SIGN
        | ids::SPRUCE_SIGN
        | ids::BIRCH_SIGN
        | ids::ACACIA_SIGN
        | ids::CHERRY_SIGN
        | ids::JUNGLE_SIGN
        | ids::DARK_OAK_SIGN
        | ids::PALE_OAK_SIGN
        | ids::POPLAR_SIGN
        | ids::OAK_WALL_SIGN
        | ids::SPRUCE_WALL_SIGN
        | ids::BIRCH_WALL_SIGN
        | ids::ACACIA_WALL_SIGN
        | ids::JUNGLE_WALL_SIGN
        | ids::DARK_OAK_WALL_SIGN
        | ids::PALE_OAK_WALL_SIGN
        | ids::POPLAR_WALL_SIGN
        | ids::OAK_HANGING_SIGN
        | ids::SPRUCE_HANGING_SIGN
        | ids::BIRCH_HANGING_SIGN
        | ids::ACACIA_HANGING_SIGN
        | ids::JUNGLE_HANGING_SIGN
        | ids::DARK_OAK_HANGING_SIGN
        | ids::PALE_OAK_HANGING_SIGN
        | ids::POPLAR_HANGING_SIGN
        | ids::OAK_WALL_HANGING_SIGN
        | ids::SPRUCE_WALL_HANGING_SIGN
        | ids::BIRCH_WALL_HANGING_SIGN
        | ids::ACACIA_WALL_HANGING_SIGN
        | ids::JUNGLE_WALL_HANGING_SIGN
        | ids::DARK_OAK_WALL_HANGING_SIGN
        | ids::PALE_OAK_WALL_HANGING_SIGN
        | ids::POPLAR_WALL_HANGING_SIGN => Fixer::Keep,
        _ => Fixer::Default,
    }
}
