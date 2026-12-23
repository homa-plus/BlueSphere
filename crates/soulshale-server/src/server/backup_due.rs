//! When the next automatic backup (`backup.interval`) is due, across restarts, sleep and pauses.
//!
//! The interval counts from the newest automatic backup, and before the first one from the
//! moment the server first ran with an interval, kept in `cache/backup.json`. A paused or
//! sleeping world does not change: it gets the due backup only if it was used since the last
//! one, so copies of the same world never push older ones out of `backup.keep`.

use std::path::{Path, PathBuf};

use soulshale_platform::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::Server;

/// The file of [`Kept`], in the server folder.
const STATE_FILE: &str = "cache/backup.json";

/// What survives a restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kept {
    /// Unix seconds the interval counts from while there is no automatic backup.
    since: u64,
    /// The worlds were used (players, pregeneration) since the last automatic backup.
    used: bool,
}

/// The state of `backup.interval`.
#[derive(Debug)]
pub(super) struct BackupDue {
    /// When the next automatic backup is due.
    next: Instant,
    kept: Kept,
    /// The worlds were used since the running automatic backup started.
    used_meanwhile: bool,
    path: PathBuf,
}

/// Unix seconds of `at`.
fn unix(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// How long after `now` the next backup is due: one `interval` after the newest automatic
/// backup, without one after `since`. A time in the future (a changed clock) counts as now.
fn remaining(
    interval: Duration,
    newest: Option<SystemTime>,
    since: u64,
    now: SystemTime,
) -> Duration {
    let from = newest.unwrap_or(UNIX_EPOCH + Duration::from_secs(since));
    interval.saturating_sub(now.duration_since(from).unwrap_or_default())
}

impl Kept {
    fn load(path: &Path) -> Option<Self> {
        let text = soulshale_platform::fs::read_to_string(path).ok()?;
        let value: serde_json::Value = serde_json::from_str(&text).ok()?;
        Some(Self {
            since: value.get("since")?.as_u64()?,
            used: value.get("used")?.as_bool()?,
        })
    }

    fn save(self, path: &Path) {
        let text = serde_json::json!({ "since": self.since, "used": self.used }).to_string();
        let written = path
            .parent()
            .map_or(Ok(()), soulshale_platform::fs::create_dir_all)
            .and_then(|()| soulshale_platform::fs::write(path, text));
        if let Err(e) = written {
            log::warn!("Cannot write {}: {e}", path.display());
        }
    }
}

impl BackupDue {
    /// Before [`Server::init_backups`] ran.
    pub(super) fn new(dir: &Path) -> Self {
        Self {
            next: soulshale_platform::time::now(),
            kept: Kept {
                since: unix(soulshale_platform::time::wall()),
                used: true,
            },
            used_meanwhile: true,
            path: dir.join(STATE_FILE),
        }
    }

    /// At the start: reads what was kept and plans the first backup of this run, `newest` being
    /// the time of the newest automatic one.
    pub(super) fn plan(&mut self, interval: Duration, newest: Option<SystemTime>) {
        let wall = soulshale_platform::time::wall();
        match Kept::load(&self.path) {
            Some(kept) if kept.since <= unix(wall) => self.kept = kept,
            // The first run with an interval: whether the worlds were used is not known.
            _ => self.kept.save(&self.path),
        }
        self.next =
            soulshale_platform::time::now() + remaining(interval, newest, self.kept.since, wall);
    }

    fn set_used(&mut self, used: bool) {
        if self.kept.used != used {
            self.kept.used = used;
            self.kept.save(&self.path);
        }
    }

    /// Time until the next automatic backup.
    fn left(&self) -> Duration {
        self.next
            .saturating_duration_since(soulshale_platform::time::now())
    }
}

impl Server {
    fn backup_interval(&self) -> Option<Duration> {
        let minutes = self.config.server.backup.interval.get()?;
        Some(Duration::from_secs(u64::from(minutes) * 60))
    }

    /// When the next automatic backup is due (`backup.interval`); `None` without.
    pub(crate) fn next_backup_in(&self) -> Option<Duration> {
        self.backup_interval().map(|_| self.backup_due.left())
    }

    /// Players or plugins' chunk work use the worlds: they differ from the last backup.
    pub(super) fn worlds_used(&mut self) {
        self.backup_due.used_meanwhile = true;
        if self.backup_interval().is_some() {
            self.backup_due.set_used(true);
        }
    }

    /// An automatic backup starts: what happens in the worlds from now on is not in it.
    pub(super) fn backing_up_worlds(&mut self) {
        self.backup_due.used_meanwhile = false;
    }

    /// The automatic backup is complete.
    pub(super) fn worlds_backed_up(&mut self) {
        if self.backup_interval().is_some() {
            self.backup_due.set_used(self.backup_due.used_meanwhile);
        }
    }

    /// Starts the automatic backup once it is due; while the server is `paused` only if the
    /// worlds were used since the last one.
    pub(super) fn tick_backups(&mut self, paused: bool) {
        let Some(interval) = self.backup_interval() else {
            return;
        };
        if (paused && !self.backup_due.kept.used) || !self.backup_due.left().is_zero() {
            return;
        }
        self.backup_due.next = soulshale_platform::time::now() + interval;
        self.start_backup(None);
    }

    /// The Unix second a server that goes to sleep now wakes at for its automatic backup; `None`
    /// when its worlds were not used since the last one.
    pub(super) fn backup_wake_at(&self) -> Option<i64> {
        let left = self
            .next_backup_in()
            .filter(|_| self.backup_due.kept.used)?;
        // Rounded up, so that the backup is due when the server is awake again.
        let at = unix(soulshale_platform::time::wall()) + left.as_secs() + 1;
        i64::try_from(at).ok()
    }
}

#[cfg(test)]
#[path = "backup_due_tests.rs"]
mod backup_due_tests;
