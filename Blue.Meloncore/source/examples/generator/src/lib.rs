//! A flat world: a chunk generator named `flat-example` with bedrock, dirt and grass layers.
//! Worlds use it with `generator = "plugin:flat-example"`; the server's own steps (noise, caves,
//! decorations) are off, its biomes and mobs stay.

#![forbid(unsafe_code)]

use soulshale_plugin::BlockState;
use soulshale_plugin::abi::slots::{GenStepMask, gen_step};
use soulshale_plugin::prelude::*;
use soulshale_plugin::slots::{self, ChunkGenerator, GenChunkView};

struct Flat {
    /// Block state ids from the bottom up: one per layer.
    layers: Vec<u32>,
}

impl ChunkGenerator for Flat {
    fn steps(&self) -> GenStepMask {
        GenStepMask {
            size: soulshale_plugin::record_size::<GenStepMask>(),
            built_in: gen_step::BIOMES | gen_step::MOBS,
            plugin: gen_step::NOISE,
        }
    }

    fn step(&self, _step: u32, chunks: &mut [GenChunkView<'_>]) -> Result<()> {
        for chunk in chunks {
            let (width, min_y) = (chunk.width(), chunk.min_y());
            for (dy, &state) in (0..).zip(&self.layers) {
                for z in 0..width {
                    for x in 0..width {
                        chunk.set(x, min_y + dy, z, state);
                    }
                }
            }
        }
        Ok(())
    }
}

struct FlatPlugin;

impl Plugin for FlatPlugin {
    fn load(_load: &mut Load<Self>) -> Result<Self> {
        slots::generator("flat-example", false, |_world| {
            let id = |s: &str| BlockState::parse(s).map(|b| b.0);
            Ok(Box::new(Flat {
                layers: vec![id("bedrock")?, id("dirt")?, id("dirt")?, id("grass_block")?],
            }) as Box<dyn ChunkGenerator>)
        })?;
        Ok(FlatPlugin)
    }
}

soulshale_plugin::export_plugin!(FlatPlugin);
