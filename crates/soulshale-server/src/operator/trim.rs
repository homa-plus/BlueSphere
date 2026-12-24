//! The world storage of trims for plugins (`soulshale.trim`, [`TrimPorts`]): a plugin (the
//! first-party `soulshale-trim`) finds barely visited chunks and decides; the server reads
//! the records ([`soulshale_storage::trim`]) and removes chunks only on the world's owner,
//! only when they are not loaded, no player is near, their records are the ones the plugin
//! looked at and the undo store (`trim/` in the server folder) has them durably.

mod work;

use soulshale_data::names;
pub(crate) use work::free_space;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};

use soulshale_abi::status;
use soulshale_abi::trim::{
    TrimArea, TrimChunk, TrimRemoved, TrimRestored, TrimWorld, trim_format, trim_keep,
};
use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashMap;
use soulshale_plugin_bridge::{StoredRun, TrimPorts};
use soulshale_plugin_host::api::{Error, Result};
use soulshale_storage::WorldFormat;
use soulshale_storage::trim::run::{self as trim_run, FileRestored};
use soulshale_storage::trim::trash::RunDir;
use soulshale_storage::trim::{self, Keep, Rules, Target, Watch};

use super::lock;
use crate::frame::Frame;
use crate::world::WorldId;
use soulshale_chunk::store::{ChunkStore, DimensionId};

/// How long a call waits for the world's owner or another trim before it gives up; a plugin may
/// call from the owner itself by mistake.
const OWNER_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The trims' state of the server: the watch of each world's store, the default world's
/// folder, whether the server stops.
#[derive(Debug, Default)]
pub(crate) struct Trims {
    /// The watch and the format of each world's store.
    watches: Mutex<FxHashMap<WorldId, (Arc<Watch>, WorldFormat)>>,
    /// The default world's folder (player files).
    level_dir: OnceLock<PathBuf>,
    /// The server stops: calls waiting for a world's owner give up.
    stopping: AtomicBool,
    /// Backups are set up (`backup.interval`), as of the start or the last backup asked for.
    backups: AtomicBool,
}

impl Trims {
    /// Keeps the watch of a world's store and its format.
    fn register(&self, world: WorldId, watch: Arc<Watch>, format: WorldFormat) {
        lock(&self.watches).insert(world, (watch, format));
    }

    fn watch(&self, world: WorldId) -> Option<Arc<Watch>> {
        lock(&self.watches).get(&world).map(|(w, _)| Arc::clone(w))
    }

    /// The format of a loaded world, also of one without a file yet.
    fn format(&self, world: WorldId) -> Result<WorldFormat> {
        let format = lock(&self.watches).get(&world).map(|&(_, format)| format);
        format.ok_or_else(|| Error::not_found("the world is not loaded"))
    }

    /// The world goes: its trims end, and no call touches its files after this.
    pub(crate) fn close(&self, world: WorldId) {
        let closed = lock(&self.watches).remove(&world);
        if let Some((watch, _)) = closed {
            watch.close();
        }
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }
}

/// At the start: the default world's folder, for the player files.
pub(crate) fn start(server: &crate::server::Server) {
    let dir = server
        .frame()
        .operator
        .dir()
        .join(&server.config().properties.level_name);
    let trims = &server.frame().operator.trim;
    let _ = trims.level_dir.set(dir);
    let backups = server.config().server.backup.interval.get().is_some();
    trims.backups.store(backups, Ordering::Relaxed);
}

/// When the server stops, before the plugins: calls waiting for a world's owner give up, and
/// none changes a world any more. What they left is settled when the world opens again.
pub(crate) fn stop(frame: &Frame) {
    let trims = &frame.operator.trim;
    trims.stopping.store(true, Ordering::Relaxed);
    let watches: Vec<_> = lock(&trims.watches)
        .values()
        .map(|(watch, _)| Arc::clone(watch))
        .collect();
    for watch in watches {
        watch.close();
    }
}

/// When a world opens, before its first chunk: settles its undo stores and lets trims work on
/// it. When that fails the world opens all the same, but nothing is removed from it or put back.
pub(crate) fn open(
    frame: &Frame,
    (world, dimension): (WorldId, &str),
    store: &dyn ChunkStore,
    watch: Arc<Watch>,
    format: WorldFormat,
) {
    let root = frame.operator.dir().join(trim::DIR);
    if let Err(e) = trim_run::settle(store, DimensionId(world.0), &root, dimension) {
        log::error!(
            "The undo stores of {dimension} could not be brought in line with the world after an \
             interrupted trim; nothing can be trimmed or undone there until the next start: {e}"
        );
        watch.close();
    }
    frame.operator.trim.register(world, watch, format);
}

fn io_error(e: &std::io::Error) -> Error {
    Error::new(status::ERROR, e.to_string())
}

/// The `trim_keep` of a reason of the rules.
fn keep_code(keep: Keep) -> u32 {
    match keep {
        Keep::Inhabited => trim_keep::INHABITED,
        Keep::BlockEntity => trim_keep::BLOCK_ENTITY,
        Keep::Entity => trim_keep::ENTITY,
        Keep::UnknownData => trim_keep::UNKNOWN_DATA,
        Keep::Unreadable => trim_keep::UNREADABLE,
        Keep::Player => trim_keep::PLAYER,
        Keep::Loaded => trim_keep::LOADED,
        Keep::Changed => trim_keep::CHANGED,
        Keep::Missing => trim_keep::MISSING,
    }
}

/// An area of `radius` chunks around block `pos`.
fn area(pos: [i32; 3], radius: i32, keep: u32) -> TrimArea {
    TrimArea {
        size: soulshale_abi::size_of::<TrimArea>(),
        x: pos[0] >> 4,
        z: pos[2] >> 4,
        radius: radius.clamp(0, 64),
        keep,
    }
}

impl Frame {
    /// The undo stores (`trim/` in the server folder).
    fn trim_root(&self) -> PathBuf {
        self.operator.dir().join(trim::DIR)
    }

    fn dimension(&self, world: WorldId) -> String {
        self.global
            .world
            .dimensions
            .name_or_overworld(world)
            .to_owned()
    }

    /// The world's store and facts from its owner.
    fn trim_target(&self, world: WorldId) -> Result<(Target, work::Facts)> {
        work::target(self, world).ok_or_else(|| Error::not_found("the world is not loaded"))
    }

    /// [`Self::trim_target`] of a world a trim may change: none a plugin generator makes.
    fn trim_target_changeable(&self, world: WorldId) -> Result<(Target, work::Facts)> {
        let generator = self.trim_generator(world);
        if !generator.is_empty() {
            return Err(Error::new(
                status::UNSUPPORTED,
                format!(
                    "the world is generated by {generator}, which may not generate removed chunks the same way again"
                ),
            ));
        }
        self.trim_target(world)
    }

    fn trim_generator(&self, world: WorldId) -> String {
        let dimension = self.global.world.dimensions.name_or_overworld(world);
        self.global
            .world
            .level
            .generator(dimension)
            .map(|r| r.generator)
            .unwrap_or_default()
    }

    /// Trim `run` of a world, if `plugin` may use it.
    fn run_dir(&self, plugin: &str, world: WorldId, run: &str) -> Result<RunDir> {
        RunDir::list(&self.trim_root(), &self.dimension(world))
            .into_iter()
            .find(|r| r.id() == run && owns(plugin, r))
            .ok_or_else(|| Error::not_found("no trim with that id"))
    }

    /// Refuses a trim of another world than `target`: the world of its handle was unloaded and
    /// another one took its place meanwhile.
    fn same_world(&self, run: &RunDir, target: &Target) -> Result<()> {
        let folder = trim::trash::dimension_dir(&self.trim_root(), &target.name);
        if run.path.parent() == Some(&folder) {
            Ok(())
        } else {
            Err(Error::not_found("no trim with that id"))
        }
    }

    fn guard(&self, world: WorldId) -> work::Online {
        work::Online {
            frame: self.shared(),
            world,
        }
    }
}

/// The world format of a trim's records (its `run.json`'s `format`); empty when unknown.
fn run_format(run: &RunDir) -> String {
    run.read_meta()
        .ok()
        .and_then(|v| v.get("format")?.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Whether `plugin` made the trim, or nobody knows who did (trims of older servers).
fn owns(plugin: &str, run: &RunDir) -> bool {
    let meta = run.read_meta().unwrap_or_default();
    meta.get("plugin")
        .and_then(serde_json::Value::as_str)
        .is_none_or(|owner| owner == plugin)
}

fn stored_run(run: &RunDir) -> StoredRun {
    StoredRun {
        id: run.id(),
        created: run.created(),
        bytes: run.size(),
    }
}

/// What a removal did, for the plugin; `None`: the world's owner is gone.
fn removed_record(done: Option<&trim_run::Removed>) -> TrimRemoved {
    TrimRemoved {
        size: soulshale_abi::size_of::<TrimRemoved>(),
        removed: done.map_or(0, trim_run::Removed::count),
        freed: done.map_or(0, |d| d.freed),
        gone: u32::from(done.is_none()),
    }
}

/// Refuses to mix the records of two world formats in one world.
fn same_format(run: &RunDir, now: WorldFormat) -> Result<()> {
    let stored = run_format(run);
    let now = now.name();
    if stored.is_empty() || stored == now {
        Ok(())
    } else {
        Err(Error::new(
            status::ERROR,
            format!(
                "the world was converted to the {now} format since the trim; its chunks were stored in the {stored} format"
            ),
        ))
    }
}

impl TrimPorts for Frame {
    /// Not from the world's owner: `/trim confirm` of the trim plugin asks on it, and would wait
    /// for itself.
    fn world(&self, world: WorldId) -> Result<TrimWorld> {
        let format = self.operator.trim.format(world)?;
        let distances = self.global.world.dimensions.distances(world);
        let (view_distance, _) =
            distances.ok_or_else(|| Error::not_found("the world is not loaded"))?;
        Ok(TrimWorld {
            size: soulshale_abi::size_of::<TrimWorld>(),
            format: match format {
                WorldFormat::Anvil => trim_format::ANVIL,
                WorldFormat::Soulshale => trim_format::SOULSHALE,
            },
            view_distance: i32::from(view_distance),
            plugin_generator: u32::from(!self.trim_generator(world).is_empty()),
            backups: u32::from(self.operator.trim.backups.load(Ordering::Relaxed)),
            free_bytes: free_space(&self.trim_root())
                .or_else(|| free_space(self.operator.dir()))
                .unwrap_or(u64::MAX),
        })
    }

    fn generator(&self, world: WorldId) -> Result<String> {
        Ok(self.trim_generator(world))
    }

    fn regions(&self, world: WorldId, folder: &str) -> Result<Vec<(i32, i32)>> {
        let (target, _) = self.trim_target(world)?;
        Ok(trim_run::region_files(&target.dir, folder))
    }

    fn scan_region(
        &self,
        world: WorldId,
        region: (i32, i32),
        max_inhabited_ticks: i64,
    ) -> Result<Vec<TrimChunk>> {
        let (target, _) = self.trim_target(world)?;
        let rules = Rules {
            max_inhabited_ticks,
        };
        let scanned = trim_run::scan_region(&target, rules, region).map_err(|e| io_error(&e))?;
        Ok(scanned
            .into_iter()
            .map(|c| TrimChunk {
                size: soulshale_abi::size_of::<TrimChunk>(),
                x: c.pos.x,
                z: c.pos.z,
                keep: c.keep.map_or(trim_keep::NONE, keep_code),
                inhabited_ticks: c.inhabited_ticks,
                bytes: c.bytes,
                stamp: c.stamp,
            })
            .collect())
    }

    fn places(
        &self,
        world: WorldId,
        protect_radius: i32,
        spawn_radius: i32,
    ) -> Result<Vec<TrimArea>> {
        let (target, facts) = self.trim_target(world)?;
        let mut out = Vec::new();
        if let Some(level_dir) = self.operator.trim.level_dir.get() {
            for place in trim::player_places(level_dir, &target.name) {
                out.push(area(place, protect_radius, trim_keep::PROTECTED));
            }
        }
        let spawn = match target.name.as_str() {
            names::dimension::OVERWORLD => {
                let spawn = self.global.systems.game.spawn();
                Some([
                    soulshale_base::math::floor(spawn.x),
                    0,
                    soulshale_base::math::floor(spawn.z),
                ])
            }
            names::dimension::THE_END => Some([0, 0, 0]),
            name => self
                .global
                .world
                .level
                .spawn()
                .filter(|s| s.dimension == name)
                .map(|s| s.pos),
        };
        if let Some(spawn) = spawn {
            out.push(area(spawn, spawn_radius, trim_keep::SPAWN));
        }
        for pos in facts.players {
            out.push(TrimArea {
                size: soulshale_abi::size_of::<TrimArea>(),
                x: pos.x,
                z: pos.z,
                radius: (facts.view_distance + 2).clamp(0, 64),
                keep: trim_keep::PLAYER,
            });
        }
        Ok(out)
    }

    fn poi_places(
        &self,
        world: WorldId,
        region: (i32, i32),
        protect_radius: i32,
    ) -> Result<Vec<TrimArea>> {
        let (target, _) = self.trim_target(world)?;
        let (places, unreadable) =
            trim_run::poi_places(&target, region).map_err(|e| io_error(&e))?;
        let mut out: Vec<TrimArea> = places
            .into_iter()
            .map(|p| area(p, protect_radius, trim_keep::PROTECTED))
            .collect();
        out.extend(unreadable.into_iter().map(|pos| TrimArea {
            size: soulshale_abi::size_of::<TrimArea>(),
            x: pos.x,
            z: pos.z,
            radius: 0,
            keep: trim_keep::UNREADABLE,
        }));
        Ok(out)
    }

    fn run_create(&self, plugin: &str, world: WorldId) -> Result<String> {
        let (target, _) = self.trim_target_changeable(world)?;
        let run = RunDir::create(&self.trim_root(), &target.name).map_err(|e| io_error(&e))?;
        let meta = serde_json::json!({
            "dimension": target.name,
            "format": self.operator.trim.format(world)?.name(),
            "plugin": plugin,
        });
        if let Err(e) = run.write_meta(&meta) {
            let _ = run.remove();
            return Err(io_error(&e));
        }
        Ok(run.id())
    }

    fn dimension_of(&self, world: WorldId) -> Result<String> {
        Ok(self.dimension(world))
    }

    fn runs(&self, plugin: &str, world: WorldId) -> Result<Vec<String>> {
        Ok(RunDir::list(&self.trim_root(), &self.dimension(world))
            .iter()
            .filter(|run| owns(plugin, run))
            .map(RunDir::id)
            .collect())
    }

    fn run_info(&self, plugin: &str, world: WorldId, run: &str) -> Result<StoredRun> {
        Ok(stored_run(&self.run_dir(plugin, world, run)?))
    }

    fn run_read(&self, plugin: &str, world: WorldId, run: &str) -> Result<Vec<u8>> {
        let run = self.run_dir(plugin, world, run)?;
        soulshale_platform::fs::read(run.path.join(trim::trash::RUN_FILE)).map_err(|e| io_error(&e))
    }

    fn run_write(
        &self,
        plugin: &str,
        world: WorldId,
        run: &str,
        mut json: serde_json::Value,
    ) -> Result<()> {
        let run = self.run_dir(plugin, world, run)?;
        // The format of the records and the owner are the server's to say.
        let stored = run.read_meta().map_err(|e| io_error(&e))?;
        if let Some(json) = json.as_object_mut() {
            for key in trim::trash::SERVER_KEYS {
                match stored.get(key) {
                    Some(value) => json.insert(key.to_owned(), value.clone()),
                    None => json.remove(key),
                };
            }
        }
        run.write_meta(&json).map_err(|e| io_error(&e))
    }

    fn run_remove(&self, plugin: &str, world: WorldId, run: &str) -> Result<()> {
        let run = self.run_dir(plugin, world, run)?;
        match self.operator.trim.watch(world) {
            Some(watch) => watch.remove_run(&run, OWNER_WAIT),
            None => run.remove(),
        }
        .map_err(|e| io_error(&e))
    }

    fn remove(
        &self,
        plugin: &str,
        world: WorldId,
        run: &str,
        region: (i32, i32),
        chunks: Vec<(ChunkPos, u64)>,
        max_inhabited_ticks: i64,
    ) -> Result<TrimRemoved> {
        let run = self.run_dir(plugin, world, run)?;
        let (target, _) = self.trim_target_changeable(world)?;
        self.same_world(&run, &target)?;
        same_format(&run, self.operator.trim.format(world)?)?;
        let rules = Rules {
            max_inhabited_ticks,
        };
        let done =
            trim_run::remove_region(&target, rules, (region, &chunks), &run, &self.guard(world))
                .map_err(|e| io_error(&e))?;
        Ok(removed_record(done.as_ref()))
    }

    fn remove_chosen(
        &self,
        plugin: &str,
        world: WorldId,
        run: &str,
        region: (i32, i32),
        chunks: &[ChunkPos],
        results: &mut [u32],
    ) -> Result<TrimRemoved> {
        let id = run;
        let run = self.run_dir(plugin, world, id)?;
        let (target, _) = self.trim_target_changeable(world)?;
        self.same_world(&run, &target)?;
        same_format(&run, self.operator.trim.format(world)?)?;
        let Some(mut kept) = work::unload(self, world, chunks) else {
            return Ok(removed_record(None));
        };
        let stored: Vec<ChunkPos> = chunks
            .iter()
            .zip(&kept)
            .filter(|(_, keep)| keep.is_none())
            .map(|(&pos, _)| pos)
            .collect();
        let done = trim_run::remove_chosen(&target, (region, &stored), &run, &self.guard(world))
            .map_err(|e| io_error(&e))?;
        let Some(removed) = done else {
            log::warn!(
                "{plugin} was removing chosen chunks of {} when the world went away; what it removed is in trim {id}",
                target.name
            );
            return Ok(removed_record(None));
        };
        for (keep, &why) in kept.iter_mut().filter(|k| k.is_none()).zip(&removed.kept) {
            *keep = why;
        }
        for (result, keep) in results.iter_mut().zip(kept) {
            *result = keep.map_or(trim_keep::NONE, keep_code);
        }
        log::info!(
            "{plugin} removed {} of {} chosen chunks of {} in region {} {}, kept in trim {id}",
            removed.count(),
            chunks.len(),
            target.name,
            region.0,
            region.1
        );
        Ok(removed_record(Some(&removed)))
    }

    fn undo_files(&self, plugin: &str, world: WorldId, run: &str) -> Result<u32> {
        let run = self.run_dir(plugin, world, run)?;
        let files = run.batches().map_err(|e| io_error(&e))?;
        Ok(u32::try_from(files.len()).unwrap_or(u32::MAX))
    }

    fn restore(&self, plugin: &str, world: WorldId, run: &str, index: u32) -> Result<TrimRestored> {
        let run = self.run_dir(plugin, world, run)?;
        let (target, _) = self.trim_target(world)?;
        self.same_world(&run, &target)?;
        same_format(&run, self.operator.trim.format(world)?)?;
        let files = run.batches().map_err(|e| io_error(&e))?;
        let file = files
            .get(index as usize)
            .ok_or_else(|| Error::not_found("no undo file with that index"))?;
        let done =
            trim_run::restore_file(&target, file, &self.guard(world)).map_err(|e| io_error(&e))?;
        let mut out = TrimRestored {
            size: soulshale_abi::size_of::<TrimRestored>(),
            restored: 0,
            present: 0,
            damaged: 0,
            gone: 0,
        };
        match done {
            FileRestored::Damaged => out.damaged = 1,
            FileRestored::Gone => out.gone = 1,
            FileRestored::Done { restored, present } => {
                out.restored = restored;
                out.present = present;
            }
        }
        Ok(out)
    }

    fn backup(&self, label: &str) -> Result<()> {
        let (tx, rx) = mpsc::channel::<Result<()>>();
        let label = label.to_owned();
        let started = self.handle.get().is_some_and(|handle| {
            handle.run_global(move |server| {
                let set_up = server.config().server.backup.interval.get().is_some();
                let trims = &server.frame().operator.trim;
                trims.backups.store(set_up, Ordering::Relaxed);
                if !set_up {
                    let _ = tx.send(Err(Error::new(
                        status::UNSUPPORTED,
                        "backups are not set up (backup.interval)",
                    )));
                    return;
                }
                let done = |r: std::result::Result<PathBuf, String>| {
                    r.map(|_| ()).map_err(|e| Error::new(status::ERROR, e))
                };
                if server.backup_running() {
                    server
                        .frame()
                        .operator
                        .backups
                        .wait(Box::new(move |result| {
                            let _ = tx.send(done(result.archive.clone()));
                        }));
                } else {
                    // A refused backup answers through `then` as well.
                    server.start_backup_then(
                        Some(label),
                        Some(Box::new(move |result| {
                            let _ = tx.send(done(result));
                        })),
                    );
                }
            });
            true
        });
        if !started {
            return Err(Error::wrong_phase());
        }
        loop {
            match rx.recv_timeout(std::time::Duration::from_millis(500)) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Error::new(status::ERROR, "the backup did not report back"));
                }
                Err(mpsc::RecvTimeoutError::Timeout) if self.operator.trim.stopping() => {
                    return Err(Error::wrong_phase());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn busy(&self) -> bool {
        !work::ticks_have_room(&self.global)
    }
}
