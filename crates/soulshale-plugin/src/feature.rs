//! [`Feature`]: trees and other growing features of the data packs, and the search for biomes.

use soulshale_abi::worlds::{BiomeSearch, FeatureBlock, FeatureSpec, feature_flag};
use soulshale_abi::{self as abi, BlockPos};

use crate::error::Result;
use crate::key::Key;
use crate::raw;
use crate::world::{BlockState, WorldMut};

/// A tree-like configured feature (`minecraft:fancy_oak`, a huge mushroom or fungus, a chorus
/// plant) to grow from a position as a sapling does.
///
/// ```no_run
/// # use soulshale_plugin::{Feature, prelude::*};
/// # fn f(ctx: &Ctx<'_>, world: World, pos: BlockPos, player: Player) -> Result<()> {
/// let oak = Feature::new("minecraft:fancy_oak").seed(7);
/// // Show the player what would grow, then let it grow.
/// player.view().blocks(&ctx.world(world.0).capture_feature(&oak, pos)?)?;
/// ctx.world(world.0).place_feature(&oak, pos)?;
/// # Ok(()) }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Feature<'a> {
    key: &'a str,
    seed: Option<i64>,
}

impl<'a> Feature<'a> {
    /// The configured feature of a key (`minecraft:worldgen/feature`), with the world's random.
    #[must_use]
    pub const fn new(key: &'a str) -> Feature<'a> {
        Feature { key, seed: None }
    }

    /// Grows the same way each time.
    #[must_use]
    pub const fn seed(mut self, seed: i64) -> Feature<'a> {
        self.seed = Some(seed);
        self
    }

    /// Plans it on blocks that are in no world yet, for chunk generators: `states` are the 3 by
    /// 3 chunks from the block corner `min`, x fastest, then z, then y. `origin` must lie in the
    /// middle one of these chunks, else this fails with
    /// [`ErrorCode::InvalidArgument`](crate::ErrorCode::InvalidArgument). It needs a
    /// [`Feature::seed`]. The blocks it sets; none when it does not grow there.
    pub fn plan(
        &self,
        origin: BlockPos,
        min: BlockPos,
        states: &[abi::BlockState],
    ) -> Result<Vec<(BlockPos, BlockState)>> {
        let spec = self.raw(origin, 0);
        // SAFETY: every pointer in the record is borrowed for the call.
        blocks(|out| unsafe { raw::worlds::plan_feature(&spec, min, states, out) })
    }

    fn raw(&self, origin: BlockPos, flags: u32) -> FeatureSpec {
        let seeded = self.seed.map_or(0, |_| feature_flag::SEEDED);
        FeatureSpec {
            size: abi::size_of::<FeatureSpec>(),
            feature: abi::Str::new(self.key),
            origin,
            flags: flags | seeded,
            seed: self.seed.unwrap_or(0),
        }
    }
}

fn blocks(
    call: impl FnOnce(&mut dyn FnMut(&FeatureBlock)) -> Result<()>,
) -> Result<Vec<(BlockPos, BlockState)>> {
    let mut out = Vec::new();
    call(&mut |b| out.push((b.pos, BlockState(b.state))))?;
    Ok(out)
}

impl WorldMut<'_> {
    /// Lets a feature grow from `origin`; the blocks it set, with their states after it. None
    /// when it did not grow: no soil, no room, or a chunk around it is not loaded.
    pub fn place_feature(
        &self,
        feature: &Feature<'_>,
        origin: BlockPos,
    ) -> Result<Vec<(BlockPos, BlockState)>> {
        let spec = feature.raw(origin, 0);
        // SAFETY: every pointer in the record is borrowed for the call.
        blocks(|out| unsafe { raw::worlds::place_feature(self.ctx(), self.world().0, &spec, out) })
    }

    /// The blocks [`WorldMut::place_feature`] would set, without changing the world. Give the
    /// feature a [`Feature::seed`] to place the same afterwards.
    pub fn capture_feature(
        &self,
        feature: &Feature<'_>,
        origin: BlockPos,
    ) -> Result<Vec<(BlockPos, BlockState)>> {
        let spec = feature.raw(origin, feature_flag::CAPTURE);
        // SAFETY: every pointer in the record is borrowed for the call.
        blocks(|out| unsafe { raw::worlds::place_feature(self.ctx(), self.world().0, &spec, out) })
    }

    /// The nearest of some biomes (ids or `#tag`s) within `radius` blocks (at most 6400), with
    /// the steps of `/locate biome`: where it is and which one. Fails with
    /// [`ErrorCode::NotFound`](crate::ErrorCode::NotFound) when none is in reach.
    pub fn locate_biome(
        &self,
        from: BlockPos,
        biomes: &[&str],
        radius: i32,
    ) -> Result<(BlockPos, Key)> {
        let biomes = biomes.join(" ");
        let search = BiomeSearch {
            size: abi::size_of::<BiomeSearch>(),
            from,
            biomes: abi::Str::new(&biomes),
            radius,
            horizontal_step: 32,
            vertical_step: 64,
        };
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::worlds::locate_biome(self.ctx(), self.world().0, &search) }
            .map(|hit| (hit.pos, Key::from_raw(hit.biome)))
    }
}
