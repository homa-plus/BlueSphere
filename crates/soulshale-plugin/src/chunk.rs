//! Whole chunk sections read and written in one call, for world editors, terrain tools and
//! rollbacks: a reusable buffer ([`ChunkSections`]) with a palette, indices and biomes per
//! section and the chunk's block entities.
//!
//! [`WorldMut::read_chunk`] and [`WorldMut::write_chunk`] work in a task on the world (commands
//! and most events can only read), [`World::read_chunk_queued`] and [`World::write_chunk_queued`]
//! on the plugin's own threads, [`ChunkCapture::read`] reads a captured chunk on any thread.
//! One call covers one chunk, so the number of calls bounds the work in a tick.
//!
//! ```no_run
//! use soulshale_plugin::chunk::{ChunkRead, ChunkSections, ChunkWrite};
//! use soulshale_plugin::{BlockState, Ctx, Result, WorldHandle};
//!
//! /// Replaces a block in the sections -4 to 3 of a chunk, in a task on the world; `buf` is
//! /// reused for every chunk.
//! fn replace(
//!     ctx: &Ctx<'_>,
//!     world: WorldHandle,
//!     (x, z): (i32, i32),
//!     (from, to): (BlockState, BlockState),
//!     buf: &mut ChunkSections,
//! ) -> Result<u32> {
//!     let world = ctx.world(world);
//!     world.read_chunk(x, z, -4..=3, ChunkRead::new(), buf)?;
//!     for section in &mut *buf {
//!         let Some(old) = section.palette().iter().position(|s| *s == from) else {
//!             continue;
//!         };
//!         let new = section.palette_index(to)?;
//!         if let Some(indices) = section.indices_mut() {
//!             for i in indices.iter_mut().filter(|i| usize::from(**i) == old) {
//!                 *i = new;
//!             }
//!         }
//!     }
//!     world.write_chunk(x, z, buf, ChunkWrite::new())
//! }
//! ```
//!
//! # Numbers are valid for one server run
//!
//! Block states and biomes are numbers of the running server: a restart, an update or another
//! data pack may give them another meaning. An undo in memory may keep them; what goes to a file
//! or a database needs [`BlockState::text`] and the biomes' names instead. A biome's number is
//! its place in the list of names:
//!
//! ```no_run
//! # fn names(id: u32) -> soulshale_plugin::Result<()> {
//! let names = soulshale_plugin::registry_entries("minecraft:worldgen/biome")?;
//! let name = names.get(id as usize);
//! let plains = names.iter().position(|n| n == "minecraft:plains");
//! # Ok(())
//! # }
//! ```

use std::marker::PhantomData;

use soulshale_abi::chunks::{ChunkData, ChunkSection as Record, batch_flag};
use soulshale_abi::{self as abi, ByteSink, Bytes, ItemsMut};

use crate::error::{Error, ErrorCode, Result};
use crate::nbt::{Compound, Nbt};
use crate::raw;
use crate::world::{BlockState, ChunkCapture, World, WorldMut};

/// Blocks of a section.
pub const SECTION_BLOCKS: usize = 4096;
/// 4×4×4 biome cells of a section.
pub const SECTION_BIOME_CELLS: usize = 64;
/// In written biomes: keeps the biome that is there.
pub const KEEP_BIOME: u32 = u32::MAX;

/// The most sections a world has, and so one call covers.
const MAX_SECTIONS: usize = 254;

/// How finely a read gives biomes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BiomeDetail {
    /// No biomes.
    #[default]
    Skip,
    /// One per 4×4×4 cell: the biome of its first block.
    Cells,
    /// One per block.
    Blocks,
}

/// What a chunk read gives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChunkRead {
    load: bool,
    biomes: BiomeDetail,
    block_entities: bool,
}

impl ChunkRead {
    /// Blocks only, of a chunk that is loaded.
    pub const fn new() -> ChunkRead {
        ChunkRead {
            load: false,
            biomes: BiomeDetail::Skip,
            block_entities: false,
        }
    }

    /// Loads (or generates) the chunk first; its world waits.
    #[must_use]
    pub const fn load(mut self) -> ChunkRead {
        self.load = true;
        self
    }

    /// Reads biomes too.
    #[must_use]
    pub const fn biomes(mut self, detail: BiomeDetail) -> ChunkRead {
        self.biomes = detail;
        self
    }

    /// Reads the block entities too: those of the whole chunk, whatever sections are read.
    #[must_use]
    pub const fn block_entities(mut self) -> ChunkRead {
        self.block_entities = true;
        self
    }
}

/// How a chunk is written. The lifetime is that of what an option borrows; none does yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChunkWrite<'a> {
    flags: u32,
    _borrowed: PhantomData<&'a ()>,
}

impl<'a> ChunkWrite<'a> {
    /// Sets the blocks as they are, without updates, and merges block entity data, in a chunk
    /// that is loaded.
    pub const fn new() -> ChunkWrite<'a> {
        ChunkWrite {
            flags: 0,
            _borrowed: PhantomData,
        }
    }

    const fn with(mut self, flag: u32) -> ChunkWrite<'a> {
        self.flags |= flag;
        self
    }

    /// Loads (or generates) the chunk first; its world waits.
    #[must_use]
    pub const fn load(self) -> ChunkWrite<'a> {
        self.with(batch_flag::LOAD)
    }

    /// Runs Vanilla's updates for every changed block (neighbours, shapes, `onPlace`, drops).
    ///
    /// Containers this removes drop their contents. Writing an earlier read back afterwards,
    /// with its block entities, would give those items a second time.
    #[must_use]
    pub const fn updates(self) -> ChunkWrite<'a> {
        self.with(batch_flag::UPDATE)
    }

    /// Makes the given data the whole data of its block entity instead of merging it: what it
    /// leaves out gets its default, and what the old data held is gone, not dropped.
    ///
    /// A read gives the block entities of the whole chunk, whatever sections it read: to put
    /// only some sections back, leave out the block entities of the others by their `y`, or
    /// this resets them too.
    #[must_use]
    pub const fn replace_block_entities(self) -> ChunkWrite<'a> {
        self.with(batch_flag::REPLACE_BLOCK_ENTITIES)
    }
}

/// The biomes of a section, as numbers of this server run (see the [module](self)); in writes
/// [`KEEP_BIOME`] keeps the biome that is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Biomes<'a> {
    /// One per 4×4×4 cell, at `(y * 4 + z) * 4 + x`.
    Cells(&'a [u32; SECTION_BIOME_CELLS]),
    /// One per block, at [`ChunkSection::index`].
    Blocks(&'a [u32; SECTION_BLOCKS]),
}

/// One 16×16×16 section of [`ChunkSections`]. A new one has no blocks and no biomes and writes
/// nothing.
#[derive(Debug)]
pub struct ChunkSection {
    y: i32,
    /// Room of a read, kept for the next one; the first `palette_len` entries are the palette.
    palette: Vec<BlockState>,
    palette_len: usize,
    indices: Box<[u16; SECTION_BLOCKS]>,
    /// The indices are all 0.
    zeroed: bool,
    has_blocks: bool,
    biomes: Vec<u32>,
}

impl ChunkSection {
    fn new() -> ChunkSection {
        ChunkSection {
            y: 0,
            palette: Vec::new(),
            palette_len: 0,
            indices: Box::new([0; SECTION_BLOCKS]),
            zeroed: true,
            has_blocks: false,
            biomes: Vec::new(),
        }
    }

    fn reset(&mut self, y: i32) {
        self.y = y;
        self.palette_len = 0;
        self.has_blocks = false;
        self.biomes.clear();
    }

    /// The place of a block in a section: `(y * 16 + z) * 16 + x`, each coordinate modulo 16.
    pub const fn index(x: i32, y: i32, z: i32) -> usize {
        (((y & 15) << 8) | ((z & 15) << 4) | (x & 15)).unsigned_abs() as usize
    }

    /// Its section Y (block Y >> 4).
    pub fn y(&self) -> i32 {
        self.y
    }

    /// The palette. Its states are numbers of this server run: keep [`BlockState::text`]
    /// anywhere that outlives it (see the [module](self)).
    pub fn palette(&self) -> &[BlockState] {
        self.palette.get(..self.palette_len).unwrap_or_default()
    }

    /// An index into the palette per block; none without blocks.
    pub fn indices(&self) -> Option<&[u16; SECTION_BLOCKS]> {
        self.has_blocks.then_some(&*self.indices)
    }

    /// The indices to change; none without blocks ([`ChunkSection::fill`] starts them).
    pub fn indices_mut(&mut self) -> Option<&mut [u16; SECTION_BLOCKS]> {
        if !self.has_blocks {
            return None;
        }
        self.zeroed = false;
        Some(&mut self.indices)
    }

    /// The state at an index.
    pub fn block(&self, index: usize) -> Option<BlockState> {
        let entry = usize::from(*self.indices()?.get(index)?);
        self.palette().get(entry).copied()
    }

    /// Every block one state. `fill(BlockState::NONE)` starts a section that keeps every block
    /// that is there until an index says otherwise.
    pub fn fill(&mut self, state: BlockState) {
        self.palette_len = 0;
        self.push(state);
        if !self.zeroed {
            self.indices.fill(0);
            self.zeroed = true;
        }
        self.has_blocks = true;
    }

    fn push(&mut self, state: BlockState) {
        match self.palette.get_mut(self.palette_len) {
            Some(entry) => *entry = state,
            None => self.palette.push(state),
        }
        self.palette_len += 1;
    }

    /// The palette index of a state, added when it is new; [`ErrorCode::Limit`] beyond 4096
    /// entries. It searches the palette: ask once per state, not once per block.
    pub fn palette_index(&mut self, state: BlockState) -> Result<u16> {
        let found = self.palette().iter().position(|s| *s == state);
        let index = found.unwrap_or(self.palette_len);
        if index >= SECTION_BLOCKS {
            return Err(Error::new(ErrorCode::Limit, "a palette has 4096 entries"));
        }
        if found.is_none() {
            self.push(state);
        }
        u16::try_from(index).map_err(|_| ErrorCode::Limit.into())
    }

    /// Copies a palette (1 to 4096 entries) and an index into it per block. A write refuses an
    /// index outside the palette ([`ErrorCode::InvalidArgument`]).
    pub fn set_blocks(
        &mut self,
        palette: &[BlockState],
        indices: &[u16; SECTION_BLOCKS],
    ) -> Result<()> {
        if palette.is_empty() || palette.len() > SECTION_BLOCKS {
            return Err(Error::new(
                ErrorCode::InvalidArgument,
                "a palette has 1 to 4096 entries",
            ));
        }
        self.palette.clear();
        self.palette.extend_from_slice(palette);
        self.palette_len = palette.len();
        self.indices.copy_from_slice(indices);
        self.zeroed = false;
        self.has_blocks = true;
        Ok(())
    }

    /// Its biomes, when it has some: numbers of this server run, keep their names anywhere that
    /// outlives it (see the [module](self)).
    pub fn biomes(&self) -> Option<Biomes<'_>> {
        let all = self.biomes.as_slice();
        if let Ok(cells) = all.try_into() {
            return Some(Biomes::Cells(cells));
        }
        all.try_into().ok().map(Biomes::Blocks)
    }

    /// Sets its biomes.
    pub fn set_biomes(&mut self, biomes: Biomes<'_>) {
        self.biomes.clear();
        self.biomes.extend_from_slice(match biomes {
            Biomes::Cells(b) => b,
            Biomes::Blocks(b) => b,
        });
    }

    /// The record of this section for one call.
    fn record(&mut self) -> Record {
        let indices = if self.has_blocks { SECTION_BLOCKS } else { 0 };
        Record {
            size: abi::size_of::<Record>(),
            y: self.y,
            palette: ItemsMut {
                ptr: self.palette.as_mut_ptr().cast(),
                len: self.palette_len,
            },
            // A read sets it; a write leaves it.
            palette_len: u32::try_from(self.palette_len).unwrap_or(0),
            indices: ItemsMut {
                ptr: self.indices.as_mut_ptr(),
                len: indices,
            },
            biomes: ItemsMut {
                ptr: self.biomes.as_mut_ptr(),
                len: self.biomes.len(),
            },
        }
    }
}

/// Sections of one chunk and its block entities, to read into and to write from. Reuse one for
/// many chunks: it keeps its memory (24 KiB per section read, 8 KiB per section only written,
/// and 256 bytes or 16 KiB for its biomes).
#[derive(Debug, Default)]
pub struct ChunkSections {
    sections: Vec<ChunkSection>,
    used: usize,
    block_entities: Vec<u8>,
}

impl ChunkSections {
    /// No sections; allocates nothing.
    pub const fn new() -> ChunkSections {
        ChunkSections {
            sections: Vec::new(),
            used: 0,
            block_entities: Vec::new(),
        }
    }

    /// Removes every section and the block entities; keeps the memory.
    pub fn clear(&mut self) {
        self.used = 0;
        self.block_entities.clear();
    }

    /// The section `y`, added without blocks and biomes when it is not there.
    pub fn section(&mut self, y: i32) -> &mut ChunkSection {
        let at = self.iter().position(|s| s.y == y).unwrap_or_else(|| {
            if self.used == self.sections.len() {
                self.sections.push(ChunkSection::new());
            }
            self.sections[self.used].reset(y);
            self.used += 1;
            self.used - 1
        });
        &mut self.sections[at]
    }

    /// The section `y`.
    pub fn get(&self, y: i32) -> Option<&ChunkSection> {
        self.iter().find(|s| s.y == y)
    }

    /// The sections, in the order they were added (by a read: the order asked for).
    pub fn iter(&self) -> std::slice::Iter<'_, ChunkSection> {
        self.sections.get(..self.used).unwrap_or_default().iter()
    }

    /// The sections to change.
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, ChunkSection> {
        self.sections
            .get_mut(..self.used)
            .unwrap_or_default()
            .iter_mut()
    }

    /// The block entities as the ABI's binary NBT
    /// ([`ChunkData::block_entities_out`](abi::chunks::ChunkData::block_entities_out)); empty
    /// for none. What a read gave can go into a write as it is.
    pub fn block_entities_nbt(&self) -> &[u8] {
        &self.block_entities
    }

    /// Copies block entities as binary NBT; empty for none.
    pub fn set_block_entities_nbt(&mut self, nbt: &[u8]) {
        self.block_entities.clear();
        self.block_entities.extend_from_slice(nbt);
    }

    /// The block entities, decoded: each with its `id` and its absolute `x`, `y` and `z`.
    pub fn block_entities(&self) -> Result<Vec<Compound>> {
        if self.block_entities.is_empty() {
            return Ok(Vec::new());
        }
        let mut root = Compound::from_bytes(&self.block_entities)?;
        let Some(Nbt::List(list)) = root.remove("block_entities") else {
            return Ok(Vec::new());
        };
        Ok(list
            .into_iter()
            .filter_map(|e| match e {
                Nbt::Compound(c) => Some(c),
                _ => None,
            })
            .collect())
    }

    /// Sets the block entities, each with its absolute `x`, `y` and `z`.
    pub fn set_block_entities(&mut self, entities: Vec<Compound>) {
        let list = Nbt::List(entities.into_iter().map(Nbt::Compound).collect());
        self.block_entities = Compound::new().with("block_entities", list).to_bytes();
    }

    /// Calls `f` with one record per section and takes over the palette lengths a read set.
    fn records<R>(&mut self, f: impl FnOnce(&mut [Record]) -> R) -> R {
        /// Sections whose records need no allocation: a world 512 blocks high.
        const INLINE: usize = 32;
        let mut inline = [const { EMPTY }; INLINE];
        let mut heap = Vec::new();
        let records = if let Some(records) = inline.get_mut(..self.used) {
            for (record, section) in records.iter_mut().zip(self.iter_mut()) {
                *record = section.record();
            }
            records
        } else {
            heap.extend(self.iter_mut().map(ChunkSection::record));
            heap.as_mut_slice()
        };
        let result = f(records);
        for (record, section) in records.iter().zip(self.iter_mut()) {
            section.palette_len = (record.palette_len as usize).min(section.palette.len());
        }
        result
    }

    /// Makes room for `sections`, each once however often it is named, and lets `call` fill it;
    /// empty when that fails.
    fn read(
        &mut self,
        (x, z): (i32, i32),
        sections: impl IntoIterator<Item = i32>,
        read: ChunkRead,
        call: impl FnOnce(&mut ChunkData) -> Result<()>,
    ) -> Result<()> {
        self.clear();
        let biomes = match read.biomes {
            BiomeDetail::Skip => 0,
            BiomeDetail::Cells => SECTION_BIOME_CELLS,
            BiomeDetail::Blocks => SECTION_BLOCKS,
        };
        for y in sections {
            if self.get(y).is_some() {
                continue;
            }
            if self.used == MAX_SECTIONS {
                self.clear();
                return Err(Error::new(
                    ErrorCode::InvalidArgument,
                    "more sections than a world has",
                ));
            }
            let section = self.section(y);
            section.palette.resize(SECTION_BLOCKS, BlockState::NONE);
            section.palette_len = SECTION_BLOCKS;
            section.has_blocks = true;
            section.zeroed = false;
            section.biomes.resize(biomes, 0);
        }
        let mut entities = std::mem::take(&mut self.block_entities);
        let result = raw::with_sink(&mut entities, |sink| {
            self.records(|records| {
                let mut data = batch(x, z, records);
                if read.load {
                    data.flags = batch_flag::LOAD;
                }
                if read.block_entities {
                    data.block_entities_out = sink;
                }
                call(&mut data)
            })
        });
        self.block_entities = entities;
        if result.is_err() {
            self.clear();
        }
        result
    }

    /// Lets `call` write the sections; how many blocks changed. The contents stay as they are.
    fn write(
        &mut self,
        (x, z): (i32, i32),
        write: ChunkWrite<'_>,
        call: impl FnOnce(&mut ChunkData) -> Result<()>,
    ) -> Result<u32> {
        let entities = std::mem::take(&mut self.block_entities);
        let result = self.records(|records| {
            let mut data = batch(x, z, records);
            data.flags = write.flags;
            data.block_entities_in = Bytes::new(&entities);
            call(&mut data).map(|()| data.changed)
        });
        self.block_entities = entities;
        result
    }
}

impl<'a> IntoIterator for &'a ChunkSections {
    type Item = &'a ChunkSection;
    type IntoIter = std::slice::Iter<'a, ChunkSection>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut ChunkSections {
    type Item = &'a mut ChunkSection;
    type IntoIter = std::slice::IterMut<'a, ChunkSection>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

/// A record of no section.
const EMPTY: Record = Record {
    size: abi::size_of::<Record>(),
    y: 0,
    palette: no_items(),
    palette_len: 0,
    indices: no_items(),
    biomes: no_items(),
};

const fn no_items<T>() -> ItemsMut<T> {
    ItemsMut {
        ptr: std::ptr::null_mut(),
        len: 0,
    }
}

/// The record of a call without flags and block entities.
fn batch(x: i32, z: i32, records: &mut [Record]) -> ChunkData {
    ChunkData {
        size: abi::size_of::<ChunkData>(),
        x,
        z,
        flags: 0,
        sections: ItemsMut {
            ptr: records.as_mut_ptr(),
            len: records.len(),
        },
        block_entities_out: std::ptr::null::<ByteSink>(),
        block_entities_in: Bytes::new(&[]),
        changed: 0,
    }
}

impl WorldMut<'_> {
    /// Reads whole sections of a chunk into `out`, replacing what it held; a section named twice
    /// is read once.
    ///
    /// Block entities ([`ChunkRead::block_entities`]) are those of the whole chunk, whatever
    /// sections are read: an undo of some sections filters them by `y` before it writes them
    /// with [`ChunkWrite::replace_block_entities`]. Entities are not part of a chunk read.
    ///
    /// In a command and in an event fired while the world ticks this reads a chunk that is
    /// loaded; one that [`ChunkRead::load`] would have to load is [`ErrorCode::WrongOwner`] there.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotLoaded`] for a chunk that is not loaded (without [`ChunkRead::load`]),
    /// [`ErrorCode::InvalidArgument`] for a section outside the world's height. `out` is empty
    /// after an error.
    pub fn read_chunk(
        &self,
        x: i32,
        z: i32,
        sections: impl IntoIterator<Item = i32>,
        read: ChunkRead,
        out: &mut ChunkSections,
    ) -> Result<()> {
        out.read((x, z), sections, read, |data| {
            // SAFETY: `ChunkSections` built the record from buffers it lends for the call.
            unsafe { raw::chunks::read(self.ctx, self.world, data) }
        })
    }

    /// Writes the sections and block entities of `sections` to a chunk; how many blocks changed.
    /// It is mutable only for the call: its contents stay, so it can be written again.
    ///
    /// Light, heightmaps and points of interest follow the new blocks, and players get each
    /// changed section once. Without [`ChunkWrite::updates`] the contents of containers that
    /// are replaced by other blocks are lost, not dropped.
    ///
    /// In a command and in an event fired while the world ticks this is
    /// [`ErrorCode::WrongOwner`]: schedule a task on the world ([`crate::scheduler::run_on`]).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotLoaded`] for a chunk that is not loaded (without [`ChunkWrite::load`]),
    /// [`ErrorCode::InvalidArgument`] for a block state or biome this server does not have, an
    /// index outside its palette, a section outside the world's height or, with
    /// [`ChunkWrite::replace_block_entities`], data without a position inside the chunk; nothing
    /// is written then. Block entity data that cannot be merged ends the call after the blocks
    /// were written.
    pub fn write_chunk(
        &self,
        x: i32,
        z: i32,
        sections: &mut ChunkSections,
        write: ChunkWrite<'_>,
    ) -> Result<u32> {
        sections.write((x, z), write, |data| {
            // SAFETY: `ChunkSections` built the record from buffers it lends for the call.
            unsafe { raw::chunks::write(self.ctx, self.world, data) }
        })
    }
}

impl World {
    /// [`WorldMut::read_chunk`] from one of the plugin's own threads: it runs on the world's
    /// owner between its ticks while this call waits. [`ErrorCode::WrongOwner`] inside a
    /// callback, also in [`crate::scheduler::run_async`], so always in a WebAssembly plugin,
    /// which has no threads of its own.
    ///
    /// The world ticks on between two calls: a chunk that nothing keeps loaded may be unloaded
    /// before the next one, which then needs [`ChunkRead::load`] or [`ChunkWrite::load`] too.
    pub fn read_chunk_queued(
        &self,
        x: i32,
        z: i32,
        sections: impl IntoIterator<Item = i32>,
        read: ChunkRead,
        out: &mut ChunkSections,
    ) -> Result<()> {
        out.read((x, z), sections, read, |data| {
            // SAFETY: `ChunkSections` built the record from buffers it lends for the call.
            unsafe { raw::chunks::read_queued(self.0, data) }
        })
    }

    /// [`WorldMut::write_chunk`] from one of the plugin's own threads, as
    /// [`World::read_chunk_queued`].
    pub fn write_chunk_queued(
        &self,
        x: i32,
        z: i32,
        sections: &mut ChunkSections,
        write: ChunkWrite<'_>,
    ) -> Result<u32> {
        sections.write((x, z), write, |data| {
            // SAFETY: `ChunkSections` built the record from buffers it lends for the call.
            unsafe { raw::chunks::write_queued(self.0, data) }
        })
    }
}

impl ChunkCapture {
    /// Reads whole sections of the captured chunk into `out`, as [`WorldMut::read_chunk`] reads a
    /// loaded one, with the block entities as of the capture. The capture stays: it can be read
    /// again, also by several threads at once, each with a buffer of its own.
    ///
    /// A chunk that was in memory when it was captured reads on any thread, also in a callback.
    /// Any other is read from storage once, by the first call, which may wait.
    ///
    /// A capture is a copy. Written to a world it creates the items in its containers a second
    /// time, unless the containers it came from are gone together with what they held.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WrongOwner`] inside a callback for that first read from storage
    /// ([`crate::scheduler::run_async`] may wait for it), [`ErrorCode::NotFound`] for a chunk that
    /// was never generated to the end and for a capture freed by a reload of the plugin,
    /// [`ErrorCode::InvalidArgument`] for a section outside the world's height or
    /// [`ChunkRead::load`], which has no meaning here. `out` is empty after an error.
    pub fn read(
        &self,
        sections: impl IntoIterator<Item = i32>,
        read: ChunkRead,
        out: &mut ChunkSections,
    ) -> Result<()> {
        // The host sets the position: it is the capture's.
        out.read((0, 0), sections, read, |data| {
            // SAFETY: `ChunkSections` built the record from buffers it lends for the call.
            unsafe { raw::chunks::capture_read(self.handle(), data) }
        })
    }
}

#[cfg(test)]
mod tests;
