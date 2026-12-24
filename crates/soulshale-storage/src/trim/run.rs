//! Scanning, trimming and undoing on a dimension's store, one region (or undo file) per call.
//! A live world's [`Guard`] asks the world's owner which chunks are free; [`Offline`] lets
//! every chunk change (tests). Everything runs on the calling thread with background IO
//! priority.
//!
//! A trim of a region: claim its chunks ([`Watch::claim`]), read them, judge them again,
//! write the ones to remove into the undo store and sync it, remove them where the world did
//! not write them meanwhile, take those that stayed out of the undo store again, compact the
//! region files. A crash at any point leaves each chunk in the world, in the undo store or in
//! both; a note beside the undo file names the latter until it is settled, at the latest when
//! the world opens again ([`settle`]), so that no old copy comes back once the chunk is removed
//! another time. A resumed run redoes the region it was in.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use soulshale_base::ChunkPos;
use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_chunk::ProtoChunk;
use soulshale_chunk::slots::ChunkCodec;
use soulshale_chunk::store::{
    ChunkStore, Completion, CompletionTarget, DimensionId, Priority, RecordKey, StoreOp,
    StoreResult, Stream, Token,
};

use super::rules::{self, Rules};
use super::trash::{self, Entry, RunDir};
use super::watch::Unsettled;
use super::{Keep, Watch};

/// A dimension to trim.
pub struct Target {
    /// Its store, wrapped in a [`super::WatchedStore`].
    pub store: Arc<dyn ChunkStore>,
    /// The watch of that store.
    pub watch: Arc<Watch>,
    /// Its chunk codec.
    pub codec: Arc<dyn ChunkCodec>,
    /// Its id in the store.
    pub dimension: DimensionId,
    /// Its key, e.g. `minecraft:overworld`.
    pub name: String,
    /// Its folder.
    pub dir: PathBuf,
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Target")
            .field("name", &self.name)
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

/// What runs on the owner of the chunks: gets the positions that may change, returns those
/// it changed.
pub type Change = Box<dyn FnOnce(Vec<ChunkPos>) -> Vec<ChunkPos> + Send>;

/// What the owner of the chunks did with the candidates; one in neither list was written
/// meanwhile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owned {
    /// The chunks changed.
    pub changed: Vec<ChunkPos>,
    /// The chunks that may not change now, with the reason.
    pub held: Vec<(ChunkPos, Keep)>,
}

impl From<Vec<ChunkPos>> for Owned {
    fn from(changed: Vec<ChunkPos>) -> Self {
        Owned {
            changed,
            held: Vec::new(),
        }
    }
}

/// The owner of a dimension's chunks.
pub trait Guard {
    /// Runs `change` with those of `candidates` that may change now (not loaded, not being
    /// saved, no player near); `None` if the owner is gone.
    fn on_owner(&self, candidates: Vec<ChunkPos>, change: Change) -> Option<Owned>;

    /// Saves the world with everything changed so far; whether its files have it now. For a
    /// store that needs no more than its own commit there is nothing to do.
    fn publish(&self) -> bool {
        true
    }
}

/// The guard of a stopped server: every chunk may change.
#[derive(Clone, Copy, Debug, Default)]
pub struct Offline;

impl Guard for Offline {
    fn on_owner(&self, candidates: Vec<ChunkPos>, change: Change) -> Option<Owned> {
        Some(change(candidates).into())
    }
}

/// The regions of a dimension that have a file in `folder` (`region`, `entities`, `poi`),
/// sorted.
pub fn region_files(dir: &Path, folder: &str) -> Vec<(i32, i32)> {
    let Ok(entries) = soulshale_platform::fs::read_dir(dir.join(folder)) else {
        return Vec::new();
    };
    let mut out: Vec<(i32, i32)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_str()?;
            let rest = name
                .strip_suffix(".mca")
                .or_else(|| name.strip_suffix(".vwr"))?
                .strip_prefix("r.")?;
            let (x, z) = rest.split_once('.')?;
            Some((x.parse().ok()?, z.parse().ok()?))
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn ops(store: &dyn ChunkStore, ops: Vec<StoreOp>) -> Vec<StoreResult> {
    crate::blocking::run_with(store, ops, Priority::Background)
}

/// The chunks of a region that have a record in `stream`.
fn present(target: &Target, stream: Stream, region: (i32, i32)) -> io::Result<Vec<ChunkPos>> {
    let positions: Vec<ChunkPos> = (0..32 * 32)
        .map(|i| crate::region::chunk_at(region, i))
        .collect();
    let keys = positions.iter().map(|&pos| {
        StoreOp::Meta(RecordKey {
            dimension: target.dimension,
            pos,
            stream,
        })
    });
    let mut out = Vec::new();
    for (pos, result) in positions.iter().zip(ops(&*target.store, keys.collect())) {
        match result {
            StoreResult::Meta(_) | StoreResult::Record(..) => out.push(*pos),
            StoreResult::Failed(e) => return Err(e),
            _ => {}
        }
    }
    Ok(out)
}

/// The records of `positions` in the three streams.
fn read_streams(target: &Target, positions: &[ChunkPos]) -> Vec<[StoreResult; 3]> {
    let d = target.dimension;
    let list = positions
        .iter()
        .flat_map(|&p| {
            [
                StoreOp::Get(RecordKey::chunk(d, p)),
                StoreOp::Get(RecordKey::entities(d, p)),
                StoreOp::Get(RecordKey::poi(d, p)),
            ]
        })
        .collect();
    let mut results = ops(&*target.store, list).into_iter();
    let mut out = Vec::with_capacity(positions.len());
    while let (Some(a), Some(b), Some(c)) = (results.next(), results.next(), results.next()) {
        out.push([a, b, c]);
    }
    out
}

/// The chunk in the records of a position, `None` without a record of it, and the entities.
type Decoded = (Option<ProtoChunk>, Vec<Arc<[u8]>>);

/// Decodes the records of a position; an error when one of them cannot be read.
fn decode_records(
    target: &Target,
    pos: ChunkPos,
    records: &[StoreResult; 3],
) -> Result<Decoded, Keep> {
    let chunk = match &records[0] {
        StoreResult::Record(meta, bytes) => Some(
            target
                .codec
                .decode(pos, meta, bytes)
                .map_err(|_| Keep::Unreadable)?
                .value,
        ),
        StoreResult::Missing => None,
        _ => return Err(Keep::Unreadable),
    };
    let entities = match &records[1] {
        StoreResult::Record(meta, bytes) => {
            target
                .codec
                .decode_entities(pos, meta, bytes)
                .map_err(|_| Keep::Unreadable)?
                .value
        }
        StoreResult::Missing => Vec::new(),
        _ => return Err(Keep::Unreadable),
    };
    match &records[2] {
        StoreResult::Record(meta, bytes) => {
            target
                .codec
                .decode_poi(pos, meta, bytes)
                .map_err(|_| Keep::Unreadable)?;
        }
        StoreResult::Missing => {}
        _ => return Err(Keep::Unreadable),
    }
    Ok((chunk, entities))
}

/// Whether a stored chunk may be trimmed.
fn judge_one(
    target: &Target,
    rules: Rules,
    pos: ChunkPos,
    records: &[StoreResult; 3],
) -> Result<(), Keep> {
    let (chunk, entities) = decode_records(target, pos, records)?;
    let chunk = chunk.ok_or(Keep::Unreadable)?;
    rules::judge(&rules, &chunk, &entities)
}

fn record_len(result: &StoreResult) -> u64 {
    match result {
        StoreResult::Record(_, bytes) => bytes.len() as u64,
        _ => 0,
    }
}

/// A fingerprint of a chunk's records (chunk, entities, POI): FNV-1a over each stream's state
/// and bytes; never 0. A save of the chunk changes it (its `LastUpdate` at least).
pub fn stamp(records: &[StoreResult; 3]) -> u64 {
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for &b in bytes {
            hash = (hash ^ u64::from(b)).wrapping_mul(PRIME);
        }
    };
    for record in records {
        match record {
            StoreResult::Record(_, bytes) => {
                eat(&[1]);
                eat(&(bytes.len() as u64).to_le_bytes());
                eat(bytes);
            }
            StoreResult::Missing => eat(&[0]),
            _ => eat(&[2]),
        }
    }
    hash.max(1)
}

/// A stored chunk as [`scan_region`] found it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scanned {
    /// The chunk.
    pub pos: ChunkPos,
    /// Why the rules keep it; `None` when they do not.
    pub keep: Option<Keep>,
    /// The ticks players spent near it, 0 when unreadable.
    pub inhabited_ticks: i64,
    /// Bytes of its records.
    pub bytes: u64,
    /// [`stamp`] of its records.
    pub stamp: u64,
}

/// Every stored chunk of a region with what the rules say about it; changes nothing.
///
/// # Errors
/// When the store cannot be read.
pub fn scan_region(target: &Target, rules: Rules, region: (i32, i32)) -> io::Result<Vec<Scanned>> {
    let positions = present(target, Stream::Chunk, region)?;
    let mut out = Vec::with_capacity(positions.len());
    for (&pos, records) in positions.iter().zip(read_streams(target, &positions)) {
        if matches!(records[0], StoreResult::Missing) {
            continue;
        }
        let inhabited_ticks = match &records[0] {
            StoreResult::Record(meta, bytes) => target
                .codec
                .decode(pos, meta, bytes)
                .map_or(0, |c| c.value.inhabited_time),
            _ => 0,
        };
        out.push(Scanned {
            pos,
            keep: judge_one(target, rules, pos, &records).err(),
            inhabited_ticks,
            bytes: records.iter().map(record_len).sum(),
            stamp: stamp(&records),
        });
    }
    Ok(out)
}

/// The places of players in the POI records of one region (lit portals, lodestones), and the
/// POI chunks that cannot be read.
///
/// # Errors
/// When the store cannot be read.
pub fn poi_places(
    target: &Target,
    region: (i32, i32),
) -> io::Result<(Vec<[i32; 3]>, Vec<ChunkPos>)> {
    let positions = present(target, Stream::Poi, region)?;
    let gets = positions
        .iter()
        .map(|&p| StoreOp::Get(RecordKey::poi(target.dimension, p)))
        .collect();
    let (mut places, mut unreadable) = (Vec::new(), Vec::new());
    for (&pos, result) in positions.iter().zip(ops(&*target.store, gets)) {
        let StoreResult::Record(meta, bytes) = result else {
            continue;
        };
        match target
            .codec
            .decode_poi(pos, &meta, &bytes)
            .map(|poi| poi.value)
        {
            Ok(Some(poi)) => places.extend(rules::player_places(&poi)),
            Ok(None) => {}
            Err(_) => unreadable.push(pos),
        }
    }
    Ok((places, unreadable))
}

/// Waits for `n` results of a batch; returns how many failed.
fn wait(inbox: &Receiver<Completion>, n: usize) -> usize {
    let mut got = 0usize;
    let mut failed = 0usize;
    while got < n {
        match inbox.recv() {
            Ok(Completion::Op { result, .. }) => {
                got = got.saturating_add(1);
                if let StoreResult::Failed(e) = result {
                    if failed == 0 {
                        log::warn!("Trim: a record could not be changed: {e}");
                    }
                    failed = failed.saturating_add(1);
                }
            }
            Ok(Completion::Commit { .. }) => {}
            Err(_) => return failed.saturating_add(n.saturating_sub(got)),
        }
    }
    failed
}

/// What a removal did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    /// For each chunk asked for, in that order: why it stayed, `None` when it was removed.
    pub kept: Vec<Option<Keep>>,
    /// Bytes the record files shrank by.
    pub freed: u64,
}

impl Removed {
    /// The number of chunks removed.
    pub fn count(&self) -> u64 {
        self.kept.iter().filter(|keep| keep.is_none()).count() as u64
    }
}

/// Trims `chunks` of `region` with their [`stamp`] (0: any): claims them, reads them, keeps
/// those whose stamp differs or that the rules keep now, writes the others
/// into the undo store durably and removes them on the owner where they are free and nobody
/// wrote them since the claim; then compacts the region's files. `None` if the owner is gone.
///
/// # Errors
/// When the undo store cannot be written; nothing was removed then.
pub fn remove_region(
    target: &Target,
    rules: Rules,
    (region, chunks): ((i32, i32), &[(ChunkPos, u64)]),
    run: &RunDir,
    guard: &dyn Guard,
) -> io::Result<Option<Removed>> {
    let positions: Vec<ChunkPos> = chunks.iter().map(|&(pos, _)| pos).collect();
    let mut stamps = chunks.iter().map(|&(_, stamp)| stamp);
    let judge = &mut |pos, records: &[StoreResult; 3]| {
        // Changed since the scan (saved again, loaded and written, generated anew): it stays.
        if stamps.next().is_some_and(|s| s != 0 && s != stamp(records)) {
            return Err(Keep::Changed);
        }
        judge_one(target, rules, pos, records)
    };
    claimed(target, (region, &positions), judge, run, (guard, false))
}

/// Removes the chunks `positions` of `region` like [`remove_region`], whatever they hold:
/// only one with an unreadable record stays, which could not be put back. Entities and POI go
/// also where no chunk is stored with them.
///
/// The world is saved first: what the undo store gets must not be newer than what the world
/// falls back to after a crash, or items carried into one of the chunks just before would be in
/// the undo store and with their player again.
///
/// # Errors
/// When the world cannot be saved or the undo store not be written; nothing was removed then.
pub fn remove_chosen(
    target: &Target,
    (region, positions): ((i32, i32), &[ChunkPos]),
    run: &RunDir,
    guard: &dyn Guard,
) -> io::Result<Option<Removed>> {
    let judge = &mut |pos, records: &[StoreResult; 3]| {
        if records.iter().all(|r| matches!(r, StoreResult::Missing)) {
            return Err(Keep::Missing);
        }
        decode_records(target, pos, records).map(|_| ())
    };
    claimed(target, (region, positions), judge, run, (guard, true))
}

/// Whether the records of a chunk may go; called once for each chunk, in order.
type Judge<'a> = dyn FnMut(ChunkPos, &[StoreResult; 3]) -> Result<(), Keep> + 'a;

/// [`remove_judged`] with the chunks claimed, one removal at a time; `save_first`: the world is
/// saved between the claim and the read.
fn claimed(
    target: &Target,
    (region, positions): ((i32, i32), &[ChunkPos]),
    judge: &mut Judge<'_>,
    run: &RunDir,
    (guard, save_first): (&dyn Guard, bool),
) -> io::Result<Option<Removed>> {
    let mut unsettled = target.watch.alone();
    settle_known(target, &mut unsettled, guard)?;
    target.watch.claim(positions);
    let result = if save_first && !positions.is_empty() && !durable(target, guard) {
        match target.watch.files(|| ()) {
            Some(()) => Err(io::Error::other("the world cannot be saved now")),
            None => Ok(None),
        }
    } else {
        remove_judged(
            target,
            (region, positions),
            judge,
            run,
            (guard, &mut unsettled),
        )
    };
    target.watch.release(positions);
    result
}

/// Whether the files of the world have everything changed so far.
fn durable(target: &Target, guard: &dyn Guard) -> bool {
    guard.publish()
        && crate::blocking::commit(&*target.store)
            .inspect_err(|e| log::warn!("Trim: {} was not saved: {e}", target.name))
            .is_ok()
}

/// Settles the undo files whose chunks are known to be in the world or not, the world saved
/// before. Nothing else is removed or put back before that: a chunk both in the world and in an
/// undo file must not leave the world a second time.
fn settle_known(
    target: &Target,
    unsettled: &mut Vec<Unsettled>,
    guard: &dyn Guard,
) -> io::Result<()> {
    if unsettled.iter().any(|u| u.changed) && !durable(target, guard) {
        return Err(io::Error::other(
            "an earlier removal or undo in this world is not saved yet",
        ));
    }
    while let Some(next) = unsettled.last() {
        let settled = target
            .watch
            .files(|| trash::settle_batch(&next.file, &next.in_world));
        // Of a closed world: settled when it opens again.
        settled.unwrap_or(Ok(()))?;
        unsettled.pop();
    }
    Ok(())
}

/// [`settle_known`] at the end of a removal or undo, which was done anyway: whether it
/// worked; else the next one tries again.
fn settle_now(target: &Target, unsettled: &mut Vec<Unsettled>, guard: &dyn Guard) -> bool {
    settle_known(target, unsettled, guard)
        .inspect_err(|e| {
            log::warn!(
                "Trim: an undo file of {} still has to be brought in line with the world, tried \
                 again with the next trim or undo and when the world opens: {e}",
                target.name
            );
        })
        .is_ok()
}

/// What became of a change of chunks on their owner.
struct Changed {
    /// The chunks changed, all their records.
    done: FxHashSet<ChunkPos>,
    /// The chunks changed only in part: the store failed.
    torn: FxHashSet<ChunkPos>,
    /// Why the owner kept others.
    held: FxHashMap<ChunkPos, Keep>,
    /// The owner is gone; `done` is right all the same.
    gone: bool,
}

/// Where a change stands that its owner may still run.
enum Pending {
    Waiting,
    /// Nobody waits for it any more: it does nothing.
    GivenUp,
    Ran(Vec<ChunkPos>),
}

/// Submits the writes `ops_of` names for those of `candidates` that are free, on their owner,
/// and waits for them.
fn change_on_owner(
    target: &Target,
    candidates: Vec<ChunkPos>,
    mut ops_of: impl FnMut(ChunkPos) -> Vec<StoreOp> + Send + 'static,
    guard: &dyn Guard,
) -> Changed {
    let (to, inbox) = CompletionTarget::channel();
    let watch = Arc::clone(&target.watch);
    let pending = Arc::new(Mutex::new(Pending::Waiting));
    let ran = Arc::clone(&pending);
    let submitted = Arc::new(Mutex::new(FxHashMap::<ChunkPos, Vec<StoreOp>>::default()));
    let kept_ops = Arc::clone(&submitted);
    let change: Change = Box::new(move |free| {
        let mut ran = lock(&ran);
        if matches!(*ran, Pending::GivenUp) {
            return Vec::new();
        }
        let changed = watch.change_untouched(
            &free,
            &mut |pos| {
                let ops = ops_of(pos);
                lock(&kept_ops).insert(pos, ops.clone());
                ops
            },
            Token(0),
            to,
        );
        *ran = Pending::Ran(changed.clone());
        changed
    });
    let owned = guard.on_owner(candidates, change);
    let gone = owned.is_none();
    let held = owned.map(|o| o.held).unwrap_or_default();
    let changed = match std::mem::replace(&mut *lock(&pending), Pending::GivenUp) {
        Pending::Ran(changed) => changed,
        Pending::Waiting | Pending::GivenUp => Vec::new(),
    };
    let mut submitted = std::mem::take(&mut *lock(&submitted));
    let count = submitted.values().map(Vec::len).sum();
    let mut torn = FxHashSet::default();
    if wait(&inbox, count) > 0 {
        for &pos in &changed {
            let ops_of_chunk = submitted.remove(&pos).unwrap_or_default();
            if !took_effect(target, &ops_of_chunk) {
                torn.insert(pos);
            }
        }
    }
    Changed {
        done: changed.into_iter().filter(|p| !torn.contains(p)).collect(),
        torn,
        held: held.into_iter().collect(),
        gone,
    }
}

/// Whether the store holds what the writes `list` say.
fn took_effect(target: &Target, list: &[StoreOp]) -> bool {
    let metas = list.iter().map(|op| StoreOp::Meta(op.key())).collect();
    ops(&*target.store, metas)
        .iter()
        .zip(list)
        .all(|(now, op)| match op {
            StoreOp::Delete(_) => matches!(now, StoreResult::Missing),
            _ => matches!(now, StoreResult::Meta(_) | StoreResult::Record(..)),
        })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Removes those of the claimed chunks `judge` lets go.
fn remove_judged(
    target: &Target,
    (region, positions): ((i32, i32), &[ChunkPos]),
    judge: &mut Judge<'_>,
    run: &RunDir,
    (guard, unsettled): (&dyn Guard, &mut Vec<Unsettled>),
) -> io::Result<Option<Removed>> {
    let mut entries = Vec::new();
    let mut candidates = Vec::new();
    let mut kept = Vec::with_capacity(positions.len());
    for (&pos, records) in positions.iter().zip(read_streams(target, positions)) {
        let judged = judge(pos, &records);
        // A record that failed to load is lost without a copy: the chunk stays whole.
        if records.iter().any(|r| matches!(r, StoreResult::Failed(_))) {
            kept.push(Some(Keep::Unreadable));
            continue;
        }
        kept.push(judged.err());
        if judged.is_err() {
            continue;
        }
        candidates.push(pos);
        for (stream, record) in [Stream::Chunk, Stream::Entities, Stream::Poi]
            .into_iter()
            .zip(records)
        {
            if let StoreResult::Record(meta, bytes) = record {
                entries.push(Entry {
                    stream,
                    pos,
                    meta,
                    bytes,
                });
            }
        }
    }
    if candidates.is_empty() {
        return Ok(Some(Removed { kept, freed: 0 }));
    }
    // Durable before anything is removed.
    let file = run.next_batch(region);
    let written = target.watch.files(|| {
        trash::mark_doubt(&file, &candidates)?;
        trash::replace_batch(&file, &entries)
    });
    drop(entries);
    match written {
        None => return Ok(None),
        Some(Ok(())) => {}
        Some(Err(e)) => {
            // What was written of it holds chunks that are all in the world.
            unsettled.push(Unsettled {
                file,
                in_world: candidates.into_iter().collect(),
                changed: false,
            });
            settle_now(target, unsettled, guard);
            return Err(e);
        }
    }
    let d = target.dimension;
    let delete = move |pos| {
        vec![
            StoreOp::Delete(RecordKey::chunk(d, pos)),
            StoreOp::Delete(RecordKey::entities(d, pos)),
            StoreOp::Delete(RecordKey::poi(d, pos)),
        ]
    };
    let all: FxHashSet<ChunkPos> = candidates.iter().copied().collect();
    let Changed {
        done,
        torn,
        held,
        gone,
    } = change_on_owner(target, candidates, delete, guard);
    for (pos, keep) in positions.iter().zip(&mut kept) {
        if keep.is_none() && !done.contains(pos) {
            *keep = Some(if torn.contains(pos) {
                Keep::Unreadable
            } else {
                held.get(pos).copied().unwrap_or(Keep::Changed)
            });
        }
    }
    // What stayed in the world must not come back from the undo store later, with items taken
    // out of it meanwhile. Of a chunk removed in part the undo store has the only whole copy.
    unsettled.push(Unsettled {
        file,
        in_world: all
            .into_iter()
            .filter(|p| !done.contains(p) && !torn.contains(p))
            .collect(),
        changed: !done.is_empty() || !torn.is_empty(),
    });
    let settled = settle_now(target, unsettled, guard);
    if gone {
        return Ok(None);
    }
    // Compacted only once the world's files have the change.
    let freed = if settled && !done.is_empty() {
        compact(target, region)
    } else {
        0
    };
    Ok(Some(Removed { kept, freed }))
}

/// Compacts the files of a region; the bytes they shrank by.
fn compact(target: &Target, region: (i32, i32)) -> u64 {
    let mut freed = 0u64;
    for stream in [Stream::Chunk, Stream::Entities, Stream::Poi] {
        let compacted = target.watch.files(|| target.store.compact(stream, region));
        match compacted.unwrap_or(Ok(None)) {
            Ok(Some((before, after))) => {
                freed = freed.saturating_add(before.saturating_sub(after));
            }
            Ok(None) => {}
            Err(e) => log::warn!(
                "Trim: region {} {} of {} was not compacted: {e}",
                region.0,
                region.1,
                target.name
            ),
        }
    }
    freed
}

/// What [`restore_file`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileRestored {
    /// The undo file is damaged; nothing was put back.
    Damaged,
    /// The owner is gone; nothing was put back.
    Gone,
    /// Chunks put back, and chunks left as they are (generated again, loaded, players near).
    Done {
        /// Chunks put back.
        restored: u64,
        /// Chunks left as they are.
        present: u64,
    },
}

/// Puts back the chunks of one undo file where the world holds none now, saves the world and
/// takes them out of the file: put back again later, after a second removal, they would double
/// what players took out of them.
///
/// # Errors
/// When the store fails; the file still has what is not in the world then.
pub fn restore_file(target: &Target, file: &Path, guard: &dyn Guard) -> io::Result<FileRestored> {
    let mut unsettled = target.watch.alone();
    settle_known(target, &mut unsettled, guard)?;
    let entries = match trash::read_batch(file) {
        Ok(entries) => entries,
        Err(e) => {
            log::error!("Trim undo: {e}; its chunks cannot be put back");
            return Ok(FileRestored::Damaged);
        }
    };
    let mut by_pos: FxHashMap<ChunkPos, Vec<Entry>> = FxHashMap::default();
    for entry in entries {
        by_pos.entry(entry.pos).or_default().push(entry);
    }
    let mut positions: Vec<ChunkPos> = by_pos.keys().copied().collect();
    positions.sort_unstable();
    target.watch.claim(&positions);
    let result = restore(target, (file, &positions), by_pos, (guard, &mut unsettled));
    target.watch.release(&positions);
    let Some(restored) = result? else {
        return Ok(FileRestored::Gone);
    };
    Ok(FileRestored::Done {
        restored,
        present: (positions.len() as u64).saturating_sub(restored),
    })
}

/// Puts back the claimed chunks of one undo file that are missing: how many, `None` if the
/// owner is gone.
fn restore(
    target: &Target,
    (file, positions): (&Path, &[ChunkPos]),
    by_pos: FxHashMap<ChunkPos, Vec<Entry>>,
    (guard, unsettled): (&dyn Guard, &mut Vec<Unsettled>),
) -> io::Result<Option<u64>> {
    let d = target.dimension;
    let mut missing = Vec::new();
    for (&pos, present) in positions.iter().zip(stored(&*target.store, d, positions)?) {
        if present != [false; 3] {
            continue;
        }
        // The undo file may predate a format switch.
        for entry in &by_pos[&pos] {
            match entry.stream {
                Stream::Chunk => {
                    target.codec.decode(pos, &entry.meta, &entry.bytes)?;
                }
                Stream::Entities => {
                    target
                        .codec
                        .decode_entities(pos, &entry.meta, &entry.bytes)?;
                }
                Stream::Poi => {
                    target.codec.decode_poi(pos, &entry.meta, &entry.bytes)?;
                }
            }
        }
        missing.push(pos);
    }
    if missing.is_empty() {
        return Ok(Some(0));
    }
    match target.watch.files(|| trash::mark_doubt(file, &missing)) {
        None => return Ok(None),
        Some(Ok(())) => {}
        Some(Err(e)) => {
            unsettled.push(Unsettled {
                file: file.to_owned(),
                in_world: FxHashSet::default(),
                changed: false,
            });
            settle_now(target, unsettled, guard);
            return Err(e);
        }
    }
    let put = move |pos| {
        by_pos.get(&pos).map_or_else(Vec::new, |entries| {
            entries
                .iter()
                .map(|e| StoreOp::Put {
                    key: RecordKey {
                        dimension: d,
                        pos,
                        stream: e.stream,
                    },
                    meta: e.meta,
                    bytes: Arc::clone(&e.bytes),
                })
                .collect()
        })
    };
    let Changed {
        done, torn, gone, ..
    } = change_on_owner(target, missing, put, guard);
    let restored = done.len() as u64;
    unsettled.push(Unsettled {
        file: file.to_owned(),
        changed: !done.is_empty() || !torn.is_empty(),
        in_world: done,
    });
    settle_now(target, unsettled, guard);
    if gone {
        return Ok(None);
    }
    if !torn.is_empty() {
        return Err(io::Error::other(format!(
            "{} chunks could not be put back",
            torn.len()
        )));
    }
    Ok(Some(restored))
}

/// Which records (chunk, entities, POI) of `positions` the store has.
fn stored(
    store: &dyn ChunkStore,
    dimension: DimensionId,
    positions: &[ChunkPos],
) -> io::Result<Vec<[bool; 3]>> {
    let metas = positions
        .iter()
        .flat_map(|&p| keys(dimension, p).map(StoreOp::Meta))
        .collect();
    let mut results = ops(store, metas).into_iter();
    let mut out = Vec::with_capacity(positions.len());
    for _ in positions {
        let mut present = [false; 3];
        for present in &mut present {
            *present = match results.next() {
                Some(StoreResult::Missing) => false,
                Some(StoreResult::Failed(e)) => return Err(e),
                _ => true,
            };
        }
        out.push(present);
    }
    Ok(out)
}

/// The records of a chunk: chunk, entities, POI.
fn keys(dimension: DimensionId, pos: ChunkPos) -> [RecordKey; 3] {
    [
        RecordKey::chunk(dimension, pos),
        RecordKey::entities(dimension, pos),
        RecordKey::poi(dimension, pos),
    ]
}

/// Settles what a crash or a stop left of the trims of `dimension` (its runs are in the trim
/// folder `root` under `name`), before the world of `store` loads its first chunk: a chunk that
/// was on its way out of the world or back into it and is in the world leaves the undo file.
/// Later nobody could tell a chunk that was never removed from new terrain in its place.
///
/// # Errors
/// When a file cannot be read or written: no chunk may be removed or put back then.
pub fn settle(
    store: &dyn ChunkStore,
    dimension: DimensionId,
    root: &Path,
    name: &str,
) -> io::Result<()> {
    for run in RunDir::list(root, name) {
        for file in run.in_doubt()? {
            let positions: Vec<ChunkPos> = trash::doubted(&file)?.into_iter().collect();
            let with_chunk: FxHashSet<ChunkPos> = match trash::read_batch(&file) {
                Ok(entries) => entries
                    .iter()
                    .filter(|e| e.stream == Stream::Chunk)
                    .map(|e| e.pos)
                    .collect(),
                // The crash came before it was written, or nothing comes back from it.
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                    ) =>
                {
                    FxHashSet::default()
                }
                Err(e) => return Err(e),
            };
            let mut in_world = FxHashSet::default();
            let mut rest = Vec::new();
            for (&pos, present) in positions.iter().zip(stored(store, dimension, &positions)?) {
                // A store without joint saves may have deleted or written the chunk's records
                // only in part: the undo file has all of them.
                if with_chunk.contains(&pos) && !present[0] {
                    let left = keys(dimension, pos).into_iter().zip(present);
                    rest.extend(left.filter(|(_, p)| *p).map(|(k, _)| StoreOp::Delete(k)));
                } else if present != [false; 3] {
                    in_world.insert(pos);
                }
            }
            if !rest.is_empty() {
                for result in ops(store, rest) {
                    if let StoreResult::Failed(e) = result {
                        return Err(e);
                    }
                }
                crate::blocking::commit(store)?;
            }
            trash::settle_batch(&file, &in_world)?;
            log::info!(
                "Trim {} of {name} was interrupted: {} of its chunks are in the world, {} can be \
                 put back",
                run.id(),
                in_world.len(),
                positions.len().saturating_sub(in_world.len())
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
