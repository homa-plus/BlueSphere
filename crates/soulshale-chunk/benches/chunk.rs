//! Benchmarks for block access and chunk packet encoding.

use std::hint::black_box;

use microbench::{BatchSize, Bench, bench_group, bench_main};
use soulshale_chunk::facts::{self, Tables};
use soulshale_chunk::packet::encode_chunk_with_light;
use soulshale_chunk::{Chunk, LightNibbles, Section, SectionWrite};

const STATE_COUNT: usize = 35_723;
static FLAGS: [u8; STATE_COUNT] = {
    let mut flags = [facts::BLOCKS_MOTION | facts::BLOCKS_MOTION_NO_LEAVES; STATE_COUNT];
    flags[0] = facts::AIR;
    flags
};

fn install() {
    facts::install(Tables {
        block_flags: &FLAGS,
        biome_count: 65,
    });
}

/// Xorshift, so the benchmark needs no RNG crate.
fn positions(count: usize) -> Vec<(u32, u32, u32)> {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    (0..count)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let v = u32::try_from(state & 0xFFFF_FFFF).unwrap_or_default();
            (v & 15, (v >> 4) & 15, (v >> 8) & 15)
        })
        .collect()
}

fn section_with(states: u16) -> Section {
    let mut section = Section::new(1, 0);
    for (i, (x, y, z)) in (0u16..).zip(positions(4096)) {
        section.set_block(x, y, z, 1 + (i % states));
    }
    section
}

/// Typical overworld terrain: 9 varied sections below the surface, empty sky above.
fn terrain_chunk() -> Chunk {
    let mut chunk = Chunk::new(-64, 384, 1, 0);
    for index in 0..9 {
        *chunk.section_mut(index) = section_with(12);
    }
    chunk.prime_heightmaps();
    let light = chunk.light_mut();
    for index in 0..26 {
        light.block_mut()[index] = LightNibbles::Uniform(0);
        light.sky_mut()[index] = if index < 9 {
            LightNibbles::Uniform(0)
        } else if index < 12 {
            let mut layer = LightNibbles::Uniform(15);
            layer.set(1, 1, 1, 3);
            layer
        } else {
            LightNibbles::Absent
        };
    }
    chunk
}

fn access(c: &mut Bench) {
    install();
    let positions = positions(4096);
    for (name, states) in [("indirect4", 12u16), ("indirect8", 200), ("direct", 1000)] {
        let section = section_with(states);
        c.bench_function(format!("section/get_4096/{name}"), |b| {
            b.iter(|| {
                let mut sum = 0u32;
                for &(x, y, z) in &positions {
                    sum += u32::from(section.block(x, y, z));
                }
                black_box(sum)
            });
        });
        c.bench_function(format!("section/set_4096/{name}"), |b| {
            b.iter_batched_ref(
                || section.clone(),
                |section| {
                    for (i, &(x, y, z)) in (0u16..).zip(positions.iter()) {
                        section.set_block(x, y, z, 1 + (i % states));
                    }
                },
                BatchSize::SmallInput,
            );
        });
    }
    c.bench_function("chunk/set_block_4096", |b| {
        b.iter_batched_ref(
            terrain_chunk,
            |chunk| {
                for (i, &(x, y, z)) in (0u16..).zip(positions.iter()) {
                    chunk.set_block(x, y.cast_signed() * 4 - 64 + z.cast_signed(), z, i % 13);
                }
            },
            BatchSize::SmallInput,
        );
    });
    // What a loaded chunk of a world with plugin generators costs more.
    let mut chunk = terrain_chunk();
    c.bench_function("chunk/prime_live_heightmaps", |b| {
        b.iter(|| {
            black_box(&mut chunk).prime_live_heightmaps();
        });
    });
}

/// One section with some blocks replaced, at the surface and deep below it: block by block and
/// as one write.
fn section_writes(c: &mut Bench) {
    install();
    for (place, index) in [("surface", 8usize), ("deep", 1)] {
        for changed in [0u16, 3, 128, 255, 256, 512, 4096] {
            let chunk = terrain_chunk();
            let bottom = i32::try_from(index).unwrap_or_default() * 16 - 64;
            let mut states = [0u16; 4096];
            chunk.section_blocks(index).copy_to(&mut states);
            // Spread over the section, every state another one of the palette.
            for i in 0..usize::from(changed) {
                let state = &mut states[i * (4096 / usize::from(changed))];
                *state = *state % 12 + 1;
            }
            c.bench_function(format!("chunk/section_by_block/{place}/{changed}"), |b| {
                b.iter_batched_ref(
                    || chunk.clone(),
                    |chunk| {
                        let mut count = 0;
                        for (i, &state) in (0u32..).zip(&states) {
                            let y = bottom + (i >> 8).cast_signed();
                            let old = chunk.set_block(i & 15, y, (i >> 4) & 15, state);
                            count += u32::from(old.is_some());
                        }
                        black_box(count)
                    },
                    BatchSize::SmallInput,
                );
            });
            c.bench_function(format!("chunk/section_write/{place}/{changed}"), |b| {
                b.iter_batched_ref(
                    || chunk.clone(),
                    |chunk| {
                        let mut write = SectionWrite::default();
                        let count = chunk.compare_section(index, |i| Some(states[i]), &mut write);
                        if count > 0 {
                            chunk.apply_section(&write);
                        }
                        black_box(count)
                    },
                    BatchSize::SmallInput,
                );
            });
        }
    }
}

fn encode(c: &mut Bench) {
    install();
    let chunk = terrain_chunk();
    let mut out = Vec::new();
    c.bench_function("packet/encode_chunk_with_light", |b| {
        b.iter(|| {
            out.clear();
            encode_chunk_with_light(&mut out, 3, -7, black_box(&chunk), &[]);
            black_box(out.len())
        });
    });
}

bench_group!(benches, access, section_writes, encode);
bench_main!(benches);
