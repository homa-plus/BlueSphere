//! Light after block changes (`LightEngine::relight`, which only recomputes the cells a change
//! reaches) against the reference, the recomputation of the whole area from its blocks
//! (`BfsLightEngine::relight_area`): random terrain with caves, overhangs, transparent, shaped
//! and glowing blocks, random batches of changes, and every light level must be the same.
//!
//! `SOULSHALE_LIGHT_ROUNDS` sets the number of random worlds (default 12).
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    reason = "test data: small values built for the test"
)]

mod common;

use soulshale_base::jcast;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::light::LightNibbles;
use soulshale_chunk::slots::{ChunkStatus, LightEngine, Neighbours, ProtoChunk, WorldInfo};
use soulshale_data::block::{BlockId, BlockState};
use soulshale_light::BfsLightEngine;

const HEIGHT: i32 = 80;
/// The world is 7 × 7 chunks; blocks change in the 3 × 3 in its middle, whose light reaches the
/// 5 × 5 around it.
const RADIUS: i32 = 3;

/// CPU time of this thread (Linux), so a busy machine does not blur the comparison.
fn cpu_time() -> Duration {
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap_or_default();
    let nanos = stat.split(' ').next().and_then(|v| v.parse().ok());
    Duration::from_nanos(nanos.unwrap_or(0))
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: i32) -> i32 {
        jcast::l2i((self.next() % bound as u64).cast_signed())
    }
}

fn state(name: &str, properties: &[(&str, &str)]) -> u16 {
    let mut state = BlockId::by_name(name)
        .unwrap_or_else(|| panic!("no block {name}"))
        .default_state();
    for (property, value) in properties {
        state = state
            .with_by_name(property, value)
            .unwrap_or_else(|| panic!("{name} has no {property}={value}"));
    }
    state.0
}

/// Blocks with every kind of light behaviour: opaque, clear, dampening, shaped, emitting.
fn palette() -> Vec<u16> {
    vec![
        BlockState::AIR.0,
        BlockState::AIR.0,
        state("minecraft:stone", &[]),
        state("minecraft:stone", &[]),
        state("minecraft:glass", &[]),
        state("minecraft:water", &[]),
        state("minecraft:oak_leaves", &[]),
        state("minecraft:oak_slab", &[]),
        state("minecraft:oak_slab", &[("type", "top")]),
        state("minecraft:stone_stairs", &[]),
        state("minecraft:oak_trapdoor", &[("half", "top")]),
        state("minecraft:torch", &[]),
        state("minecraft:glowstone", &[]),
        state("minecraft:lava", &[]),
        state("minecraft:magma_block", &[]),
        state("minecraft:oak_button", &[]),
    ]
}

fn world(random: &mut Random, info: &WorldInfo, palette: &[u16]) -> Vec<Arc<ProtoChunk>> {
    let stone = palette[2];
    let mut chunks = Vec::new();
    for cz in -RADIUS..=RADIUS {
        for cx in -RADIUS..=RADIUS {
            let mut chunk = ProtoChunk::empty(ChunkPos::new(cx, cz), info);
            chunk.status = ChunkStatus::Full;
            chunk.light_on = true;
            let base = 8 + random.below(30);
            for z in 0..16 {
                for x in 0..16 {
                    let top = base + random.below(4);
                    for y in 0..top {
                        // Caves and odd blocks inside the ground.
                        let block = match random.below(40) {
                            0..=5 => continue,
                            6 => palette[random.below(jcast::len(palette.len())) as usize],
                            _ => stone,
                        };
                        chunk.chunk.set_block(x, y, z, block);
                    }
                    // Things above the ground: overhangs, floating lights, sometimes up in the
                    // highest section.
                    if random.below(12) == 0 {
                        let y = top + random.below(HEIGHT - top);
                        let block = palette[random.below(jcast::len(palette.len())) as usize];
                        chunk.chunk.set_block(x, y, z, block);
                    }
                }
            }
            chunks.push(Arc::new(chunk));
        }
    }
    chunks
}

/// The reference light of the 5 × 5 in the middle.
fn reference(engine: &BfsLightEngine, chunks: &mut [Arc<ProtoChunk>]) {
    for cz in -1..=1 {
        for cx in -1..=1 {
            engine.relight_area(ChunkPos::new(cx, cz), &mut Neighbours::new(chunks));
        }
    }
}

/// [`reference`] of a world whose bottom blocks were all closed when it was first lit: every
/// column open to the bottom since then was opened by a change.
fn changed_reference(engine: &BfsLightEngine, chunks: &mut [Arc<ProtoChunk>]) {
    for cz in -1..=1 {
        for cx in -1..=1 {
            engine.relight_changed_area(ChunkPos::new(cx, cz), &mut Neighbours::new(chunks));
        }
    }
}

/// Compares the light layers from `lowest` (0: the one below the world) to the top of the world.
fn compare(lowest: usize, seed: u64, ours: &[Arc<ProtoChunk>], theirs: &[Arc<ProtoChunk>]) {
    for (a, b) in ours.iter().zip(theirs) {
        assert_eq!(a.pos, b.pos);
        if a.pos.x.abs() > 2 || a.pos.z.abs() > 2 {
            continue;
        }
        let (la, lb) = (a.chunk.light(), b.chunk.light());
        for layer in lowest..la.len() - 1 {
            for (kind, x, y) in [
                ("sky", &la.sky()[layer], &lb.sky()[layer]),
                ("block", &la.block()[layer], &lb.block()[layer]),
            ] {
                assert_eq!(
                    *x == LightNibbles::Absent,
                    *y == LightNibbles::Absent,
                    "seed {seed}: {kind} layer {layer} of {:?} absent: ours {x:?}",
                    a.pos
                );
                if x == y {
                    continue;
                }
                for cell in 0..4096u32 {
                    let (cx, cy, cz) = (cell & 15, cell >> 8, (cell >> 4) & 15);
                    assert_eq!(
                        x.get(cx, cy, cz),
                        y.get(cx, cy, cz),
                        "seed {seed}: {kind} light at {} {} {} (ours, reference), block {:?}",
                        a.pos.x * 16 + cx.cast_signed(),
                        (jcast::len(layer) - 1) * 16 + cy.cast_signed(),
                        a.pos.z * 16 + cz.cast_signed(),
                        layer.checked_sub(1).map(|section| {
                            BlockState(a.chunk.sections()[section].block(cx, cy, cz))
                                .block()
                                .name()
                        }),
                    );
                }
                // Same levels: both must also have chosen the same form.
                assert_eq!(
                    matches!(x, LightNibbles::Uniform(_)),
                    matches!(y, LightNibbles::Uniform(_)),
                    "seed {seed}: {kind} layer {layer} of {:?} uniform",
                    a.pos
                );
            }
        }
    }
}

#[test]
fn update_equals_recomputation() {
    common::install();
    let info = WorldInfo {
        min_y: 0,
        height: HEIGHT as u32,
        ..common::world_info(Path::new(""))
    };
    let palette = palette();
    let rounds: u64 = std::env::var("SOULSHALE_LIGHT_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(12);
    let mut reference_time = Duration::ZERO;
    // Update time and batches: one change, a few, many close together, many anywhere.
    let mut update_time = [(Duration::ZERO, 0u32); 4];
    for seed in 1..=rounds {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let engine = BfsLightEngine::new(&WorldInfo {
            has_sky_light: seed % 5 != 0,
            ..info.clone()
        });
        let mut ours = world(&mut random, &info, &palette);
        reference(&engine, &mut ours);
        // Several batches on the same world: each update starts from the light of the last.
        for _ in 0..4 {
            let count = match random.below(4) {
                0 => 1,
                1 => 1 + random.below(4),
                _ => 1 + random.below(40),
            };
            // Usually close together (one build site, one explosion), sometimes anywhere.
            let near = random.below(4) != 0;
            let origin = [
                random.below(48) - 16,
                random.below(HEIGHT),
                random.below(48) - 16,
            ];
            let mut changes = Vec::new();
            for _ in 0..count {
                let pos = if near {
                    BlockPos::new(
                        (origin[0] + random.below(9) - 4).clamp(-16, 31),
                        (origin[1] + random.below(9) - 4).clamp(0, HEIGHT - 1),
                        (origin[2] + random.below(9) - 4).clamp(-16, 31),
                    )
                } else {
                    BlockPos::new(
                        random.below(48) - 16,
                        random.below(HEIGHT),
                        random.below(48) - 16,
                    )
                };
                let block = palette[random.below(jcast::len(palette.len())) as usize];
                let chunk = ours
                    .iter_mut()
                    .find(|chunk| chunk.pos == pos.chunk())
                    .expect("chunk");
                Arc::make_mut(chunk).chunk.set_block(
                    (pos.x & 15).cast_unsigned(),
                    pos.y,
                    (pos.z & 15).cast_unsigned(),
                    block,
                );
                changes.push(pos);
            }
            let mut theirs = ours.clone();
            let start = cpu_time();
            reference(&engine, &mut theirs);
            reference_time += cpu_time().saturating_sub(start);

            let start = cpu_time();
            let light = engine.relight(&changes, &Neighbours::new(&mut ours));
            let kind = match (count, near) {
                (1, _) => 0,
                (2..=4, _) => 1,
                (_, true) => 2,
                (_, false) => 3,
            };
            update_time[kind].0 += cpu_time().saturating_sub(start);
            update_time[kind].1 += 1;
            for (pos, light) in light {
                let chunk = ours
                    .iter_mut()
                    .find(|chunk| chunk.pos == pos)
                    .expect("chunk");
                *Arc::make_mut(chunk).chunk.light_mut() = light;
            }
            compare(1, seed, &ours, &theirs);
        }
    }
    let batches: u32 = update_time.iter().map(|(_, count)| count).sum();
    let each =
        |(time, count): (Duration, u32)| time.as_secs_f64() * 1000.0 / f64::from(count.max(1));
    eprintln!(
        "{batches} batches. Update per batch: one change {:.3} ms, up to 4 changes {:.3} ms, up \
         to 40 close together {:.3} ms, up to 40 anywhere {:.3} ms. Recomputation of one 3 x 3 \
         area: {:.3} ms",
        each(update_time[0]),
        each(update_time[1]),
        each(update_time[2]),
        each(update_time[3]),
        each((reference_time, batches * 9)),
    );
}

/// Large edits whose light follows in parts, each part while the light of the others still waits:
/// the light is that of the blocks once all parts are done, whatever their order and size. Some
/// edits remove the ground down to the bottom of the world and put other blocks there.
#[test]
fn large_edits_lit_in_parts_equal_recomputation() {
    common::install();
    let info = WorldInfo {
        min_y: 0,
        height: HEIGHT as u32,
        ..common::world_info(Path::new(""))
    };
    let palette = palette();
    let rounds: u64 = std::env::var("SOULSHALE_LIGHT_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(16);
    for seed in 1..=rounds {
        let mut random = Random(seed.wrapping_mul(0xD6E8_FEB8_6659_FD93) | 1);
        let engine = BfsLightEngine::new(&WorldInfo {
            has_sky_light: seed % 3 != 2,
            ..info.clone()
        });
        let mut ours = world(&mut random, &info, &palette);
        // The ground starts closed: whether a column is open below the world depends on what
        // changed in it before (`Update::sky_columns`).
        for chunk in &mut ours {
            for cell in 0..256 {
                let chunk = &mut Arc::make_mut(chunk).chunk;
                chunk.set_block(cell & 15, 0, cell >> 4, palette[2]);
            }
        }
        reference(&engine, &mut ours);
        for _ in 0..3 {
            let mut waiting: Vec<(ChunkPos, Vec<BlockPos>)> = Vec::new();
            let floor_gone = random.below(3) == 0;
            for edit in 0..=random.below(4).max(i32::from(floor_gone)) {
                // A box of one block, or of mixed ones; now and then up to the borders.
                let mut corner = |low: i32, high: i32| {
                    let (a, b) = (random.below(high - low), random.below(high - low));
                    (low + a.min(b), low + a.max(b))
                };
                let (x, z) = (corner(-20, 36), corner(-20, 36));
                let mut y = corner(-10, HEIGHT + 10);
                let mut one = palette[random.below(jcast::len(palette.len())) as usize];
                let mut mixed = random.below(3) == 0;
                match edit {
                    0 if floor_gone => (y, one, mixed) = ((0, HEIGHT), BlockState::AIR.0, false),
                    1 if floor_gone => (y, mixed) = ((0, 0), true),
                    _ => {}
                }
                for chunk in &mut ours {
                    let pos = chunk.pos;
                    if pos.x.abs() > 1 || pos.z.abs() > 1 {
                        continue;
                    }
                    let mut changes = Vec::new();
                    for y in y.0.max(0)..=y.1.min(HEIGHT - 1) {
                        for z in z.0.max(pos.z * 16)..=z.1.min(pos.z * 16 + 15) {
                            for x in x.0.max(pos.x * 16)..=x.1.min(pos.x * 16 + 15) {
                                let block = if mixed {
                                    palette[random.below(jcast::len(palette.len())) as usize]
                                } else {
                                    one
                                };
                                let (cx, cz) = ((x & 15) as u32, (z & 15) as u32);
                                Arc::make_mut(chunk).chunk.set_block(cx, y, cz, block);
                                changes.push(BlockPos::new(x, y, z));
                            }
                        }
                    }
                    if !changes.is_empty() {
                        waiting.push((pos, changes));
                    }
                }
            }
            let mut theirs = ours.clone();
            changed_reference(&engine, &mut theirs);
            while !waiting.is_empty() {
                let mut part = Vec::new();
                for _ in 0..=random.below(3) {
                    if !waiting.is_empty() {
                        let next = random.below(jcast::len(waiting.len())) as usize;
                        part.extend(waiting.swap_remove(next).1);
                    }
                }
                // As the server does: the chunks up to two next to the changed ones.
                let mut read: Vec<Arc<ProtoChunk>> = ours
                    .iter()
                    .filter(|c| {
                        part.iter()
                            .any(|p: &BlockPos| p.chunk().chessboard_distance(c.pos) <= 2)
                    })
                    .cloned()
                    .collect();
                for (pos, light) in engine.relight_part(&part, &Neighbours::new(&mut read)) {
                    let chunk = ours
                        .iter_mut()
                        .find(|chunk| chunk.pos == pos)
                        .expect("chunk");
                    *Arc::make_mut(chunk).chunk.light_mut() = light;
                }
            }
            compare(0, seed, &ours, &theirs);
        }
    }
}

/// A block that fills an empty section adds the sky layers below it. Vanilla creates them before
/// the light propagates, from the data above as it was (`updateSectionStatus`,
/// `SkyLightSectionStorage.createDataLayer`): a column under a roof lit from the side keeps its
/// light below the new block instead of copying the block's dark cell (End light sweep).
#[test]
fn new_sky_layers_copy_the_light_before_the_change() {
    common::install();
    let info = WorldInfo {
        min_y: 0,
        height: HEIGHT as u32,
        ..common::world_info(Path::new(""))
    };
    let stone = palette()[2];
    let engine = BfsLightEngine::new(&info);
    let mut ours = Vec::new();
    for cz in -RADIUS..=RADIUS {
        for cx in -RADIUS..=RADIUS {
            let mut chunk = ProtoChunk::empty(ChunkPos::new(cx, cz), &info);
            chunk.status = ChunkStatus::Full;
            chunk.light_on = true;
            for z in 0..16 {
                for x in 0..16 {
                    chunk.chunk.set_block(x, 0, z, stone);
                    // A roof over the chunks up to z 0: the chunks at z 1 are open to the sky.
                    if cz <= 0 {
                        chunk.chunk.set_block(x, 72, z, stone);
                    }
                }
            }
            ours.push(Arc::new(chunk));
        }
    }
    reference(&engine, &mut ours);
    // The bottom of the empty section 3, in the last row under the roof.
    let pos = BlockPos::new(8, 48, 15);
    let chunk = ours
        .iter_mut()
        .find(|chunk| chunk.pos == pos.chunk())
        .expect("chunk");
    Arc::make_mut(chunk).chunk.set_block(8, 48, 15, stone);
    let light = engine.relight(&[pos], &Neighbours::new(&mut ours));
    let light = light
        .into_iter()
        .find(|(p, _)| *p == pos.chunk())
        .map(|(_, light)| light)
        .expect("light of the changed chunk");
    // Section 2 (layer 3) is new; below the block, the light from the open chunk next to it.
    for y in 32..48 {
        assert_eq!(light.sky()[3].get(8, (y & 15) as u32, 15), 14, "y {y}");
    }
}
