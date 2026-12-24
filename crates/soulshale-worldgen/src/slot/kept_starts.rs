//! The structure starts a generator keeps ([`KeptStarts`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use arc_swap::ArcSwapOption;
use rustc_hash::FxHashMap;
use soulshale_base::ChunkPos;

use crate::structure::start::ChunkStarts;

/// Chunks whose starts the generator keeps at most; beyond, it forgets them all and regenerates
/// them when they are needed again.
const MAX_KEPT: usize = 1 << 18;

/// Parts of the map: at most some hundred chunks each, so that copying one for an insertion is
/// cheap next to making the chunk.
const SHARDS: usize = 1 << 10;

/// The structure starts of chunks past `StructureStarts`, by chunk.
///
/// All jobs that place a structure must use the same start, as its pieces remember what they did
/// while they were placed. So a job can neither go on without this map nor wait for another
/// one: the worker it would wait for may have no core. Each part of the map is replaced as a
/// whole instead, without a lock.
pub(super) struct KeptStarts {
    shards: Box<[ArcSwapOption<Shard>]>,
    kept: AtomicUsize,
}

type Shard = FxHashMap<ChunkPos, Option<Arc<ChunkStarts>>>;

impl Default for KeptStarts {
    fn default() -> Self {
        Self {
            shards: (0..SHARDS).map(|_| ArcSwapOption::empty()).collect(),
            kept: AtomicUsize::new(0),
        }
    }
}

impl std::fmt::Debug for KeptStarts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptStarts")
            .field("kept", &self.kept)
            .finish_non_exhaustive()
    }
}

impl KeptStarts {
    fn shard(&self, pos: ChunkPos) -> &ArcSwapOption<Shard> {
        let (x, z) = (pos.x.cast_unsigned(), pos.z.cast_unsigned());
        &self.shards[((x & 31) << 5 | (z & 31)) as usize]
    }

    /// The starts kept for the chunk at `pos`.
    pub(super) fn get(&self, pos: ChunkPos) -> Option<ChunkStarts> {
        let shard = self.shard(pos).load();
        let starts = shard.as_ref()?.get(&pos)?;
        Some(starts.as_deref().cloned().unwrap_or_default())
    }

    /// Keeps the starts of a chunk; returns the kept ones (another job may have been first).
    pub(super) fn keep(&self, pos: ChunkPos, starts: ChunkStarts) -> ChunkStarts {
        if self.kept.load(Ordering::Relaxed) >= MAX_KEPT {
            self.clear();
        }
        let shared = (!starts.is_empty()).then(|| Arc::new(starts.clone()));
        let before = self.shard(pos).rcu(|shard| {
            if let Some(shard) = shard
                && shard.contains_key(&pos)
            {
                return Some(Arc::clone(shard));
            }
            let mut next = Shard::default();
            next.reserve(shard.as_ref().map_or(0, |s| s.len()) + 1);
            next.extend(
                shard
                    .iter()
                    .flat_map(|s| s.iter())
                    .map(|(&p, s)| (p, s.clone())),
            );
            next.insert(pos, shared.clone());
            Some(Arc::new(next))
        });
        if let Some(first) = before.as_ref().and_then(|shard| shard.get(&pos)) {
            return first.as_deref().cloned().unwrap_or_default();
        }
        self.kept.fetch_add(1, Ordering::Relaxed);
        starts
    }

    /// Forgets every start.
    pub(super) fn clear(&self) {
        self.kept.store(0, Ordering::Relaxed);
        for shard in &self.shards {
            shard.store(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    use serde_json::json;
    use soulshale_base::{BlockPos, ChunkPos};

    use super::{ChunkStarts, KeptStarts};
    use crate::generator::DimensionSpec;
    use crate::slot::lock;
    use crate::structure::StructureId;
    use crate::structure::kinds::buried_treasure::BuriedTreasurePiece;
    use crate::structure::start::StructureStart;
    use crate::test_support::packs;
    use crate::{SharedTerrain, TerrainGenerator};

    fn starts(pos: ChunkPos) -> ChunkStarts {
        let piece = BuriedTreasurePiece::new(BlockPos::new(0, 90, 0));
        let start =
            StructureStart::new(StructureId(0), pos, 0, vec![Box::new(piece)], |bb| bb).unwrap();
        vec![(StructureId(0), Arc::new(start))]
    }

    #[test]
    fn every_job_gets_the_first_start_of_a_chunk() {
        let kept = KeptStarts::default();
        // One part of the map holds both.
        let (a, b) = (ChunkPos::new(-1, 5), ChunkPos::new(31, 5));
        assert!(kept.get(a).is_none());
        let made: Vec<ChunkStarts> = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| kept.keep(a, starts(a))))
                .collect();
            jobs.into_iter().map(|job| job.join().unwrap()).collect()
        });
        assert!(kept.keep(b, ChunkStarts::new()).is_empty());
        let first = kept.get(a).unwrap();
        for starts in &made {
            assert!(Arc::ptr_eq(&starts[0].1, &first[0].1));
        }
        assert!(kept.get(b).is_some_and(|starts| starts.is_empty()));
        kept.clear();
        assert!(kept.get(a).is_none());
    }

    #[test]
    fn a_generator_another_thread_builds_is_not_waited_for() {
        let terrain = SharedTerrain::deferred(|| {
            let source = json!({"type": "minecraft:fixed", "biome": "minecraft:plains"});
            let spec = DimensionSpec {
                noise_settings: "minecraft:overworld",
                biome_source: &source,
                min_y: -64,
                height: 384,
                has_sky_light: true,
            };
            TerrainGenerator::new(packs(), spec, 42)
        });
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|scope| {
            let building = lock(&terrain.0.building);
            scope.spawn(|| tx.send(terrain.get()).unwrap());
            let built = rx.recv_timeout(Duration::from_secs(60));
            drop(building);
            let built = built.expect("the caller waited for the other build");
            assert!(Arc::ptr_eq(&built, &terrain.get()));
        });
    }
}
