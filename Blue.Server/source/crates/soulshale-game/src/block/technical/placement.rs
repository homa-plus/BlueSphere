//! The placement of a structure template on the live level, in one go
//! ([`Level::place_structure`]) or in parts between which the world goes on.
//!
//! A placement runs on a copy of the area first ([`PlacementDraft::plan`], on any thread) and is
//! then replayed on the level write by write. A part is a stretch of that record, so parts do
//! exactly what one go does, in the same order: random draws, fluids and shapes never depend on
//! where a part ends.
//!
//! Loss and dupes between two parts: a block entity gets the template's data together with its
//! block, once, so nobody finds it empty and nothing put into it later is replaced. The writes
//! after the template's own blocks (fluids and shapes, also of blocks beside the template) were
//! planned for the state the block had; if something else changed the block since, or it broke by
//! the updates of the placement itself, it keeps its new state and only its shape is updated, so
//! a block taken in between does not come back. The last step of every block of the template, its
//! shape and `updateNeighborsAt`, is not planned but done on the level as it is then.

use soulshale_base::BlockPos;
use soulshale_base::hash::FxHashMap;
use soulshale_base::random::LegacyRandom;
use soulshale_data::block::{BlockState, flags::HAS_BLOCK_ENTITY};
use soulshale_world::chunks::BlockChangeMark;
use soulshale_worldgen::feature::region::Write;
use soulshale_worldgen::template::StructureProcessor;
use soulshale_worldgen::template::settings::StructurePlaceSettings;
use soulshale_worldgen::template::structure::StructureTemplate;

use super::templates::{PlaceSettings, random_seed};
use crate::place_area::{PlaceArea, Recorded, RecordedTick};
use crate::state::Level;

/// A placement before it is planned: a copy of the chunks around it.
#[derive(Debug)]
pub struct PlacementDraft {
    area: PlaceArea,
    pos: BlockPos,
    settings: PlaceSettings,
    random: LegacyRandom,
    seed: i64,
}

impl Level {
    /// Copies the area `template` goes to; [`PlacementDraft::plan`] takes the same template.
    pub fn draft_placement(
        &self,
        template: &StructureTemplate,
        pos: BlockPos,
        settings: &PlaceSettings,
    ) -> PlacementDraft {
        let bounds =
            template.bounding_box_with(pos, settings.rotation, BlockPos::ZERO, settings.mirror);
        // Two blocks around the box: the placed blocks update their neighbours, whose shape may
        // depend on the block behind them (stairs, redstone wire).
        let min = BlockPos::new(bounds.min_x() - 2, bounds.min_y(), bounds.min_z() - 2).chunk();
        let max = BlockPos::new(bounds.max_x() + 2, bounds.max_y(), bounds.max_z() + 2).chunk();
        PlacementDraft {
            area: PlaceArea::copy_plain(self, min, max),
            pos,
            settings: settings.clone(),
            random: LegacyRandom::new(random_seed(settings.seed)),
            seed: self.seed(),
        }
    }
}

impl PlacementDraft {
    /// Places the template on the copy.
    pub fn plan(mut self, template: &StructureTemplate) -> Placement {
        let settings = &self.settings;
        let mut place = StructurePlaceSettings::new()
            .with_mirror(settings.mirror)
            .with_rotation(settings.rotation);
        place.ignore_entities = settings.ignore_entities;
        place.known_shape = settings.strict;
        place.palette = settings.palette;
        let rot = [StructureProcessor::BlockRot {
            rottable_blocks: None,
            integrity: settings.integrity.clamp(0.0, 1.0),
        }];
        if settings.integrity < 1.0 {
            place.clear_processors();
            place.add_processors(&rot);
            place = place.with_placement_random();
        }
        let flags = 2 | if settings.strict { 816 } else { 0 };
        let (pos, random) = (self.pos, &mut self.random);
        let placed = self.area.run_plain(self.seed, |region| {
            template.place_in_world(region, pos, pos, &place, random, flags)
        });
        let Recorded {
            writes,
            template_writes,
            block_entities,
            ticks,
            entities,
        } = self.area.into_recorded();
        // What was there before the first write of the block, of whichever kind.
        let later = writes[template_writes..].iter().filter(|w| !w.settles);
        let mut expected: FxHashMap<_, _> = later.map(|w| (w.pos, w.old)).collect();
        if !expected.is_empty() {
            for write in writes.iter().rev() {
                if let Some(old) = expected.get_mut(&write.pos) {
                    *old = write.old;
                }
            }
        }
        Placement {
            placed,
            writes,
            template_writes,
            next: 0,
            block_entities,
            ticks: ticks.into_iter(),
            entities: entities.into_iter(),
            expected,
        }
    }
}

/// A planned placement with what is left of it.
#[derive(Debug)]
pub struct Placement {
    placed: bool,
    writes: Vec<Write>,
    /// The writes before this one place the template's own blocks.
    template_writes: usize,
    /// The first write that is left.
    next: usize,
    block_entities: FxHashMap<BlockPos, soulshale_nbt::Compound>,
    ticks: std::vec::IntoIter<(BlockPos, RecordedTick)>,
    entities: std::vec::IntoIter<soulshale_worldgen::feature::region::NewEntity>,
    /// The blocks written after the template's own ones, with the state this placement left (or
    /// found) them in. One something else changed or that broke is taken out.
    expected: FxHashMap<BlockPos, BlockState>,
}

impl Placement {
    /// Whether the template places anything (`placeInWorld`'s result).
    pub fn placed(&self) -> bool {
        self.placed
    }

    /// Whether nothing is left.
    pub fn is_done(&self) -> bool {
        self.next == self.writes.len()
            && self.ticks.as_slice().is_empty()
            && self.entities.as_slice().is_empty()
    }

    /// Places everything, right after the area was copied.
    pub fn place_all(&mut self, level: &mut Level) {
        self.run(level, usize::MAX);
    }

    /// Places the next part, up to `max` block writes, scheduled ticks and entities (a little
    /// more where a block takes several writes); whether nothing is left. The chunks that were
    /// loaded when the area was copied load again if they are not.
    pub fn place_part(&mut self, level: &mut Level, max: usize) -> bool {
        self.run(level, max);
        let done = self.is_done();
        if done {
            // A plugin may keep the placement after that: its record need not stay.
            self.writes = Vec::new();
            (self.template_writes, self.next) = (0, 0);
            self.block_entities = FxHashMap::default();
            self.expected = FxHashMap::default();
        }
        done
    }

    fn run(&mut self, level: &mut Level, max: usize) {
        let mut left = max;
        let mut seen = level.chunks.block_change_mark();
        while left > 0 && self.next < self.writes.len() {
            if self.next < self.template_writes {
                left = left.saturating_sub(self.template_block(level));
            } else {
                self.follow_changes(level, &mut seen);
                self.later_write(level);
                left -= 1;
            }
        }
        self.follow_changes(level, &mut seen);
        while left > 0 {
            let Some((pos, tick)) = self.ticks.next() else {
                break;
            };
            level.load_chunk(pos.chunk());
            match tick {
                RecordedTick::Block(kind) => level.schedule_block_tick(pos, kind, 0),
                RecordedTick::Fluid(kind) => level.schedule_fluid_tick(pos, kind, 0),
            }
            left -= 1;
        }
        while left > 0 {
            let Some(entity) = self.entities.next() else {
                break;
            };
            if let Some(pos) = crate::entity_nbt::position(&entity.nbt) {
                level.load_chunk(BlockPos::containing(pos.x, pos.y, pos.z).chunk());
            }
            level.place_entity(entity.nbt, entity.finalize);
            left -= 1;
        }
    }

    /// Writes the next block of the template with its block entity's data; how many writes that
    /// took.
    fn template_block(&mut self, level: &mut Level) -> usize {
        let rest = &self.writes[self.next..self.template_writes];
        let pos = rest[0].pos;
        let count = rest.iter().take_while(|w| w.pos == pos).count();
        for write in &rest[..count] {
            level.set_block(pos, write.state, write.flags.cast_unsigned());
        }
        if rest[count - 1].state.has(HAS_BLOCK_ENTITY)
            && let Some(nbt) = self.block_entities.get(&pos)
            && level.block_entity_nbt(pos).is_some()
        {
            level.load_block_entity_nbt(pos, nbt);
        }
        if let Some(expected) = self.expected.get_mut(&pos) {
            *expected = level.block(pos);
        }
        self.next += count;
        count
    }

    /// The next write of a fluid or a shape, or the last step of a block.
    fn later_write(&mut self, level: &mut Level) {
        let write = self.writes[self.next];
        self.next += 1;
        let (pos, flags) = (write.pos, write.flags.cast_unsigned());
        if write.settles {
            level.settle_template_block(pos, flags);
            return;
        }
        let now = level.block_loading(pos);
        if self.expected.get(&pos) == Some(&now) {
            level.set_block(pos, write.state, flags);
            return;
        }
        self.expected.remove(&pos);
        let state = level.shape_from_neighbours(now, pos);
        if state != now {
            level.set_block(pos, state, flags);
        }
    }

    /// Takes over what this part itself changed on the level since `seen`, also by the side
    /// effects of its writes.
    fn follow_changes(&mut self, level: &Level, seen: &mut BlockChangeMark) {
        if self.expected.is_empty() {
            return;
        }
        for pos in level.chunks.block_changes_since(*seen) {
            if let Some(state) = self.expected.get_mut(&pos) {
                let now = level.block(pos);
                if now.block() == state.block() {
                    *state = now;
                } else {
                    self.expected.remove(&pos);
                }
            }
        }
        *seen = level.chunks.block_change_mark();
    }
}
