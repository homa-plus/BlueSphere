//! Automatic backups of servers that never run for a whole interval at a stretch.

use super::*;
use crate::VanillaPack;
use crate::server::ServerBuilder;

const HOUR: u64 = 3600;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("soulshale-backup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
        std::fs::write(
            dir.join("server.properties"),
            "view-distance=2\nsimulation-distance=2\npause-when-empty-seconds=1\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(soulshale_config::SOULSHALE_FILE),
            "profile = \"vanilla\"\nbackup.interval = 1440\n",
        )
        .unwrap();
        Self(dir)
    }

    fn start(&self) -> Server {
        let mut builder = ServerBuilder::new(&self.0);
        builder.vanilla_pack(VanillaPack::None).network(false);
        builder.harness = true;
        builder.start().expect("server starts")
    }

    fn kept(&self) -> Kept {
        Kept::load(&self.0.join(STATE_FILE)).expect("the state is kept")
    }

    /// Moves the start of the interval `hours` back, as if that time had passed.
    fn pass(&self, hours: u64) {
        let mut kept = self.kept();
        kept.since -= hours * HOUR;
        kept.save(&self.0.join(STATE_FILE));
    }

    fn backups(&self) -> usize {
        soulshale_storage::backup::list(&self.0.join("backups"), "world").len()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Ticks `server`, until its backup is complete if one runs. The end of a backup reaches the
/// server in one of the ticks after it.
fn run(server: &mut Server, ticks: usize) {
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut left = ticks;
    while left > 0 {
        assert!(Instant::now() < deadline, "the backup does not end");
        server.wait_until_next_tick(0, true);
        server.tick_server();
        left = if server.backup_running() { 3 } else { left - 1 };
    }
}

/// Starts the server, ticks it a moment and stops it.
fn short_run(folder: &Folder) {
    let mut server = folder.start();
    run(&mut server, 3);
    server.shutdown();
}

#[test]
fn the_first_backup_comes_despite_short_runs() {
    let folder = Folder::new("short-runs");
    // Three runs of a moment, ten hours apart: no backup of the new world yet.
    for _ in 0..3 {
        short_run(&folder);
        assert_eq!(folder.backups(), 0);
        folder.pass(10);
    }
    // The fourth run starts a day after the first.
    short_run(&folder);
    assert_eq!(folder.backups(), 1);
    // The next starts wait an interval again.
    for _ in 0..2 {
        short_run(&folder);
        assert_eq!(folder.backups(), 1);
    }
}

#[test]
fn a_paused_server_backs_up_a_used_world_once() {
    let folder = Folder::new("paused");
    let mut server = folder.start();
    run(&mut server, 40);
    let paused_at = server.tick_count;
    run(&mut server, 2);
    assert_eq!(server.tick_count, paused_at, "an empty server pauses");

    server.worlds_used();
    let wake = server.backup_wake_at().expect("wakes for the backup");
    let day = i64::try_from(unix(soulshale_platform::time::wall()) + 24 * HOUR).unwrap();
    assert!((wake - day).abs() < 120, "{wake} is not a day away");
    server.backup_due.next = Instant::now();
    run(&mut server, 2);
    assert_eq!(folder.backups(), 1);
    assert!(!folder.kept().used);

    // Nobody used the world since: no second copy, and no wake for one.
    assert_eq!(server.backup_wake_at(), None);
    server.backup_due.next = Instant::now();
    run(&mut server, 2);
    assert_eq!(folder.backups(), 1);
    server.shutdown();
}

#[test]
fn the_interval_counts_from_the_newest_backup() {
    let hours = |h: u64| Duration::from_secs(h * HOUR);
    let now = UNIX_EPOCH + hours(1000);
    let left = |newest: Option<u64>, since| {
        remaining(
            hours(24),
            newest.map(|h| UNIX_EPOCH + hours(h)),
            since * HOUR,
            now,
        )
    };
    assert_eq!(left(Some(990), 10), hours(14));
    assert_eq!(left(Some(900), 999), Duration::ZERO);
    assert_eq!(left(None, 980), hours(4));
    assert_eq!(left(None, 1000), hours(24));
    // A clock that was set back.
    assert_eq!(left(Some(1010), 10), hours(24));
}
