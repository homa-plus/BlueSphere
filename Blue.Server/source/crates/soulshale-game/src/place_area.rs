//! `/place` on the live world: the live chunks around a placement are copied into generation
//! chunks, the generation runs there with its block writes recorded, and the record is
//! replayed on the level (every write in call order with its flags), followed by the block
//! entity data, the entities and the scheduled ticks the generation left. Chunks of the area
//! that are not loaded take part as empty chunks and keep nothing.

use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_data::block::{BlockId, BlockState};
use soulshale_nbt::{Compound, Tag};
use soulshale_worldgen::feature::WorldGenRegion;
use soulshale_worldgen::feature::region::{FarBlocks, NewEntity, Write};
use soulshale_worldgen::generator::TerrainGenerator;
use soulshale_worldgen::proto::ProtoChunk;

use crate::{state::Level, update};

/// What the placement of a template did on its copy ([`PlaceArea::into_recorded`]).
#[derive(Debug, Default)]
pub(crate) struct Recorded {
    /// Every `setBlock` in call order.
    pub writes: Vec<Write>,
    /// How many of them placed the template's own blocks (the first ones).
    pub template_writes: usize,
    /// The template's data of the block entities it placed.
    pub block_entities: FxHashMap<BlockPos, Compound>,
    /// The scheduled ticks.
    pub ticks: Vec<(BlockPos, RecordedTick)>,
    /// The entities in placement order.
    pub entities: Vec<NewEntity>,
}

/// A scheduled tick of a placement.
#[derive(Clone, Copy, Debug)]
pub(crate) enum RecordedTick {
    /// Of a block.
    Block(BlockId),
    /// Of a fluid, by its id.
    Fluid(u16),
}

/// How many chunks around its pieces a placement copies. A feature piece is one block wide: its
/// placement moves up to a chunk away (`in_square`) and the feature reaches a chunk from there.
const PIECE_MARGIN: i32 = 2;

/// The level's blocks, for reads beyond the copied chunks.
struct Beyond<'l>(&'l Level);

impl FarBlocks for Beyond<'_> {
    fn far_block(&self, pos: BlockPos) -> Option<BlockState> {
        Some(self.0.block(pos))
    }
}

/// A square of chunks copied from a level for one placement.
#[derive(Debug)]
pub struct PlaceArea {
    radius: i32,
    /// Row-major (`dz` outer, `dx` inner) over `-radius..=radius` around the centre.
    chunks: Vec<ProtoChunk>,
    /// Which chunks are live in the level.
    live: Vec<bool>,
    writes: Vec<Write>,
    /// How many of the writes placed a template's own blocks (the first ones).
    template_writes: usize,
    entities: Vec<NewEntity>,
}

impl PlaceArea {
    /// Copies the chunks of the square around `min..=max` (chunk corners).
    pub fn copy(level: &Level, generator: &TerrainGenerator, min: ChunkPos, max: ChunkPos) -> Self {
        Self::copy_with(level, min, max, |pos| generator.new_chunk(pos))
    }

    /// [`Self::copy`] for pieces in `min..=max`, with the chunks around them that their features
    /// may write to.
    pub fn copy_pieces(
        level: &Level,
        generator: &TerrainGenerator,
        min: ChunkPos,
        max: ChunkPos,
    ) -> Self {
        let min = ChunkPos::new(min.x - PIECE_MARGIN, min.z - PIECE_MARGIN);
        let max = ChunkPos::new(max.x + PIECE_MARGIN, max.z + PIECE_MARGIN);
        Self::copy(level, generator, min, max)
    }

    /// Like [`Self::copy`] without a generator: chunks that are not loaded are empty.
    pub fn copy_plain(level: &Level, min: ChunkPos, max: ChunkPos) -> Self {
        let height = level.max_y() - level.min_y() + 1;
        Self::copy_with(level, min, max, |pos| {
            ProtoChunk::new(pos, level.min_y(), height, 0)
        })
    }

    fn copy_with(
        level: &Level,
        min: ChunkPos,
        max: ChunkPos,
        empty: impl Fn(ChunkPos) -> ProtoChunk,
    ) -> Self {
        let center = ChunkPos::new(min.x + (max.x - min.x) / 2, min.z + (max.z - min.z) / 2);
        let radius = (center.x - min.x)
            .max(max.x - center.x)
            .max(center.z - min.z)
            .max(max.z - center.z)
            .max(0);
        let mut chunks = Vec::new();
        let mut live = Vec::new();
        for dz in -radius..=radius {
            for dx in -radius..=radius {
                let pos = ChunkPos::new(center.x + dx, center.z + dz);
                if let Some(stored) = level.chunks.chunk(pos) {
                    let sections = stored.chunk.sections().to_vec();
                    chunks.push(ProtoChunk::from_sections(
                        pos,
                        level.min_y(),
                        sections,
                        true,
                    ));
                    live.push(true);
                } else {
                    chunks.push(empty(pos));
                    live.push(false);
                }
            }
        }
        Self {
            radius,
            chunks,
            live,
            writes: Vec::new(),
            template_writes: 0,
            entities: Vec::new(),
        }
    }

    /// Runs generation on the copy, recording its writes.
    pub fn run<R>(
        &mut self,
        generator: &TerrainGenerator,
        f: impl FnOnce(&mut WorldGenRegion<'_>) -> R,
    ) -> R {
        self.run_in(generator, None, f)
    }

    /// [`Self::run`] with the blocks of `level`, the one copied, beyond the copy: a feature of a
    /// data pack may read anywhere.
    pub fn run_pieces<R>(
        &mut self,
        level: &Level,
        generator: &TerrainGenerator,
        f: impl FnOnce(&mut WorldGenRegion<'_>) -> R,
    ) -> R {
        self.run_in(generator, Some(&Beyond(level)), f)
    }

    fn run_in<R>(
        &mut self,
        generator: &TerrainGenerator,
        beyond: Option<&dyn FarBlocks>,
        f: impl FnOnce(&mut WorldGenRegion<'_>) -> R,
    ) -> R {
        let mut region = generator.region(self.chunks.iter_mut().collect(), self.radius);
        region.set_far_blocks(beyond);
        region.record_writes();
        let result = f(&mut region);
        self.writes.extend(region.take_writes());
        self.entities.extend(region.take_entities());
        result
    }

    /// Runs `f` on the copy as a plain region of the level's seed (no generator: template
    /// placement), recording its writes.
    pub fn run_plain<R>(&mut self, seed: i64, f: impl FnOnce(&mut WorldGenRegion<'_>) -> R) -> R {
        let random_state =
            soulshale_worldgen::random_state::RandomState::without_noises(seed, false);
        let mut region = WorldGenRegion::new(
            self.chunks.iter_mut().collect(),
            self.radius,
            self.radius,
            &random_state,
            63,
        );
        region.record_writes();
        let result = f(&mut region);
        self.template_writes = self.writes.len() + region.template_writes();
        self.writes.extend(region.take_writes());
        self.entities.extend(region.take_entities());
        result
    }

    /// What a template's placement did, for the chunks that are live: the rest of the copy goes.
    pub(crate) fn into_recorded(self) -> Recorded {
        let live: FxHashSet<ChunkPos> = self
            .chunks
            .iter()
            .zip(&self.live)
            .filter(|(_, live)| **live)
            .map(|(c, _)| c.pos())
            .collect();
        let mut writes = self.writes;
        let mut template_writes = self.template_writes;
        if live.len() < self.chunks.len() {
            let kept = |w: &Write| live.contains(&w.pos.chunk());
            template_writes = writes[..template_writes].iter().filter(|w| kept(w)).count();
            writes.retain(kept);
        }
        let mut block_entities = FxHashMap::default();
        let mut ticks = Vec::new();
        for (chunk, _) in self.chunks.iter().zip(&self.live).filter(|(_, l)| **l) {
            for (&pos, nbt) in chunk.block_entities() {
                if !matches!(nbt.get("id"), Some(Tag::String(id)) if id == "DUMMY") {
                    block_entities.insert(pos, nbt.clone());
                }
            }
            let blocks = chunk.block_ticks().ticks().iter();
            ticks.extend(blocks.map(|t| (t.pos, RecordedTick::Block(t.kind))));
            let fluids = chunk.fluid_ticks().ticks().iter();
            ticks.extend(fluids.map(|t| (t.pos, RecordedTick::Fluid(t.kind))));
        }
        Recorded {
            writes,
            template_writes,
            block_entities,
            ticks,
            entities: self.entities,
        }
    }

    /// Replays what generation did on the level; returns whether anything was written.
    pub fn apply(self, level: &mut Level) -> bool {
        let live: FxHashSet<ChunkPos> = self
            .chunks
            .iter()
            .zip(&self.live)
            .filter(|(_, live)| **live)
            .map(|(c, _)| c.pos())
            .collect();
        let mut data: FxHashMap<BlockPos, &Compound> = FxHashMap::default();
        for (chunk, _) in self.chunks.iter().zip(&self.live).filter(|(_, l)| **l) {
            let real =
                |nbt: &Compound| !matches!(nbt.get("id"), Some(Tag::String(id)) if id == "DUMMY");
            data.extend(
                chunk
                    .block_entities()
                    .iter()
                    .filter(|(_, nbt)| real(nbt))
                    .map(|(&pos, nbt)| (pos, nbt)),
            );
        }
        let mut any = false;
        // Block entities the writes made that have no data yet, and those that got it.
        let mut fresh: Vec<BlockPos> = Vec::new();
        let mut filled: FxHashSet<BlockPos> = FxHashSet::default();
        // The updates of a template's blocks may have broken blocks the copy still has.
        let mut settled = false;
        for write in self.writes {
            let (pos, state) = (write.pos, write.state);
            if !live.contains(&pos.chunk()) {
                continue;
            }
            any = true;
            let flags = u32::try_from(write.flags).unwrap_or(update::ALL);
            if write.settles {
                for pos in fresh.drain(..) {
                    if let Some(nbt) = data.get(&pos)
                        && fill_same_block_entity(level, pos, nbt)
                    {
                        filled.insert(pos);
                    }
                }
                settled = true;
                level.settle_template_block(pos, flags);
                continue;
            }
            if settled && state.block() == write.old.block() {
                let now = level.block_loading(pos);
                if now.block() != state.block() {
                    let shaped = level.shape_from_neighbours(now, pos);
                    if shaped != now {
                        level.set_block(pos, shaped, flags);
                    }
                    continue;
                }
            }
            level.set_block(pos, state, flags);
            if state.block() != write.old.block() && data.contains_key(&pos) {
                fresh.push(pos);
                filled.remove(&pos);
            }
        }
        for (pos, nbt) in data {
            if !filled.contains(&pos) && level.block_entity_nbt(pos).is_some() {
                level.load_block_entity_nbt(pos, nbt);
            }
        }
        for (chunk, _) in self.chunks.iter().zip(&self.live).filter(|(_, l)| **l) {
            for tick in chunk.block_ticks().ticks() {
                level.schedule_block_tick(tick.pos, tick.kind, 0);
            }
            for tick in chunk.fluid_ticks().ticks() {
                level.schedule_fluid_tick(tick.pos, tick.kind, 0);
            }
        }
        for entity in self.entities {
            level.place_entity(entity.nbt, entity.finalize);
        }
        any
    }
}

/// Gives the block entity at `pos` its data if it is of the same type, so that the updates of a
/// template's blocks find it as it will be: a later part of the structure may replace it with
/// another one.
fn fill_same_block_entity(level: &mut Level, pos: BlockPos, nbt: &Compound) -> bool {
    level
        .block_entity_nbt(pos)
        .is_some_and(|now| now.get("id") == nbt.get("id"))
        && level.load_block_entity_nbt(pos, nbt)
}
