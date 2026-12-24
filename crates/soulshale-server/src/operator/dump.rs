//! `/soulshale dump`: one zip for bug reports in `dumps/`, written in the background. It holds
//! the version, the system, the tick times, the worlds, the plugins and threads, the
//! configuration files with every secret (passwords, secrets, tokens, keys, seeds) replaced by
//! `<redacted>`, and the end of the log without IP addresses and seeds. Nothing is uploaded.

use soulshale_platform::time::UNIX_EPOCH;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::server::Server;

/// The folder of the dumps, in the server folder.
pub(crate) const DIR: &str = "dumps";

/// Lines of the log a dump keeps.
const LOG_LINES: usize = 5000;

/// The redacted value.
const REDACTED: &str = "<redacted>";

/// Whether a configuration key holds a secret, a seed (it gives away where everything is) or
/// the address of the resource pack (it often has an access token).
fn is_secret(key: &str, secrets: &[&str]) -> bool {
    let key = key.trim().trim_matches('"').to_ascii_lowercase();
    let last = key.rsplit('.').next().unwrap_or(&key);
    secrets.contains(&last)
        || last == "resource-pack"
        || ["password", "secret", "token", "key", "seed"]
            .iter()
            .any(|word| last.contains(word))
}

/// `key=value` lines with the values of secret keys redacted; a redacted multi-line array is
/// dropped up to its end.
fn redact_lines(text: &str, secrets: &[&str]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut skipping_array = false;
    for line in text.lines() {
        if skipping_array {
            if line.contains(']') {
                skipping_array = false;
            }
            continue;
        }
        let trimmed = line.trim_start();
        if !trimmed.starts_with('#')
            && let Some((key, value)) = line.split_once('=')
            && !value.trim().is_empty()
            // A nested table may hold a secret under any name.
            && (is_secret(key, secrets) || value.trim_start().starts_with('{'))
        {
            let value = value.trim();
            if value.starts_with('[') && !value.contains(']') {
                skipping_array = true;
            }
            let _ = writeln!(out, "{}= {REDACTED}", key.trim_end().to_owned() + " ");
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// `soulshale.toml` without its comments and with the values of secret keys redacted, in
/// nested and inline tables too; line by line when it is no valid TOML.
fn redact_toml(text: &str, secrets: &[&str]) -> String {
    use soulshale_config::toml::{Table, Value};
    fn redact(value: &mut Value, secrets: &[&str]) {
        match value {
            Value::Table(table) => redact_table(table, secrets),
            Value::Array(list) => list.iter_mut().for_each(|v| redact(v, secrets)),
            _ => {}
        }
    }
    fn redact_table(table: &mut Table, secrets: &[&str]) {
        for (key, value) in table.iter_mut() {
            if is_secret(key, secrets) {
                *value = Value::String(REDACTED.to_owned());
            } else {
                redact(value, secrets);
            }
        }
    }
    let Ok(mut table) = soulshale_config::parse_toml(text) else {
        return redact_lines(text, secrets);
    };
    redact_table(&mut table, secrets);
    table.to_string()
}

/// A log line without IP addresses and the numbers `seeds`.
fn redact_log(line: &str, seeds: &[String]) -> String {
    let mut line = crate::control::redact_ips(line).into_owned();
    for seed in seeds {
        if line.contains(seed.as_str()) {
            line = line.replace(seed.as_str(), REDACTED);
        }
    }
    line
}

/// What the server tells a dump; the rest is read in the background.
struct Facts {
    dir: PathBuf,
    summary: String,
    secrets: Vec<&'static str>,
    /// The seeds the log may show.
    seeds: Vec<String>,
}

/// The server's part, on the server thread.
fn facts(server: &Server) -> Facts {
    let frame = std::sync::Arc::clone(server.frame());
    let global = server.global();
    let mut s = String::new();
    let _ = writeln!(s, "Version: {}", global.edge.version);
    let _ = writeln!(s, "Profile: {:?}", server.config().profile);
    let limits = server.limits();
    let _ = writeln!(
        s,
        "Cores: {:.1}, memory limit: {}",
        limits.cpu,
        limits
            .memory
            .map_or_else(|| "none".to_owned(), crate::diagnostics::bytes)
    );
    let _ = writeln!(
        s,
        "Available parallelism: {}",
        soulshale_platform::thread::cores().map_or(0, std::num::NonZero::get)
    );
    {
        let times = global
            .ticking
            .tick_times
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (label, ticks) in [("5s", 100), ("1m", 1200), ("5m", 6000)] {
            if let Some(w) = times.window(ticks) {
                let _ = writeln!(
                    s,
                    "Ticks {label}: {:.2} TPS, mean {:.1} ms, p95 {:.1} ms, max {:.1} ms",
                    w.tps, w.mean, w.p95, w.max
                );
            }
        }
    }
    let _ = writeln!(s, "Players online: {}", global.roster.players.count());
    let _ = writeln!(s, "\nWorlds:");
    for (world, name, kind) in global.world.dimensions.iter() {
        let loaded = global.world.dimensions.is_loaded(world);
        let _ = writeln!(
            s,
            "  {name} ({kind}){}",
            if loaded { "" } else { ", not loaded" }
        );
    }
    let _ = writeln!(s, "\nPlugins:");
    for p in global.plugin.plugins.list() {
        let _ = writeln!(
            s,
            "  {}{} {} ({})",
            p.group.map(|g| format!("[{g}] ")).unwrap_or_default(),
            p.name,
            p.version,
            if p.enabled { "enabled" } else { "disabled" }
        );
    }
    let jobs = frame.operator.pregen.list();
    if !jobs.is_empty() {
        let _ = writeln!(s, "\nPregeneration:");
        for job in jobs {
            let _ = writeln!(s, "  {}", super::pregen::progress_text(&job));
        }
    }
    let dimensions = &global.world.dimensions;
    let mut seeds: Vec<String> = dimensions
        .iter()
        .flat_map(|(world, name, _)| {
            let feature = server.config().world_rules(name).generation.feature_seed;
            [dimensions.seed(world).unwrap_or(0), feature]
        })
        .map(|seed| seed.to_string())
        .collect();
    seeds.push(server.config().properties.level_seed.clone());
    // A short one is also part of times and counts, and guessed anyway.
    seeds.retain(|seed| seed.len() > 4);
    seeds.sort_unstable();
    seeds.dedup();
    Facts {
        dir: frame.operator.dir().to_owned(),
        summary: s,
        secrets: <soulshale_config::ServerRules as soulshale_config::RuleSet>::RULES
            .iter()
            .filter(|r| r.secret)
            .map(|r| r.key.rsplit('.').next().unwrap_or(r.key))
            .collect(),
        seeds,
    }
}

/// The threads of the process by name (Linux).
fn threads() -> String {
    let mut names: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    if let Ok(tasks) = soulshale_platform::fs::read_dir("/proc/self/task") {
        for task in tasks.flatten() {
            let name = soulshale_platform::fs::read_to_string(task.path().join("comm"))
                .unwrap_or_default();
            *names.entry(name.trim().to_owned()).or_default() += 1;
        }
    }
    let mut s = String::new();
    for (name, count) in names {
        let _ = writeln!(s, "{count:5}  {name}");
    }
    s
}

fn os_release() -> String {
    soulshale_platform::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                l.strip_prefix("PRETTY_NAME=")
                    .map(|v| v.trim_matches('"').to_owned())
            })
        })
        .unwrap_or_else(|| std::env::consts::OS.to_owned())
}

/// The last lines of `logs/latest.log` without IP addresses and `seeds`.
fn log_tail(dir: &Path, seeds: &[String]) -> Option<String> {
    let text = soulshale_platform::fs::read_to_string(dir.join("logs").join("latest.log")).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    let from = lines.len().saturating_sub(LOG_LINES);
    let mut out = String::new();
    for line in &lines[from..] {
        out.push_str(&redact_log(line, seeds));
        out.push('\n');
    }
    Some(out)
}

fn write_zip(path: &Path, files: &[(&str, String)]) -> std::io::Result<()> {
    let tmp = path.with_extension("zip.tmp");
    let result = (|| {
        let mut options = soulshale_platform::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        soulshale_platform::fs::owner_only(&mut options);
        let mut zip = ZipWriter::new(std::io::BufWriter::new(options.open(&tmp)?));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, text) in files {
            zip.start_file(*name, options)
                .map_err(std::io::Error::other)?;
            zip.write_all(text.as_bytes())?;
        }
        zip.finish().map_err(std::io::Error::other)?.flush()
    })();
    if let Err(e) = result {
        let _ = soulshale_platform::fs::remove_file(&tmp);
        return Err(e);
    }
    soulshale_platform::fs::rename(&tmp, path)
}

/// Writes a dump in the background; `then` gets its file or the error.
pub(crate) fn create(server: &Server, then: impl FnOnce(Result<PathBuf, String>) + Send + 'static) {
    let facts = facts(server);
    // Shared with the thread, so that the sender also hears when it cannot start.
    let then = std::sync::Arc::new(std::sync::Mutex::new(Some(then)));
    let in_thread = std::sync::Arc::clone(&then);
    let take = |slot: &std::sync::Mutex<Option<_>>| {
        slot.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    };
    let spawned = soulshale_platform::thread::named("Dump".to_owned()).spawn(move || {
        if let Some(then) = take(&in_thread) {
            then(write(&facts));
        }
    });
    if let Err(e) = spawned {
        log::error!("Cannot start the dump thread: {e}");
        if let Some(then) = take(&then) {
            then(Err(format!("cannot start the dump thread: {e}")));
        }
    }
}

fn write(facts: &Facts) -> Result<PathBuf, String> {
    let dir = &facts.dir;
    let now = soulshale_platform::time::wall()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (y, mo, d, h, mi, s) = soulshale_base::date::utc(now);
    let folder = dir.join(DIR);
    soulshale_platform::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let path = folder.join(format!(
        "dump-{y:04}-{mo:02}-{d:02}_{h:02}-{mi:02}-{s:02}.zip"
    ));
    let mut summary = facts.summary.clone();
    let _ = writeln!(
        summary,
        "\nSystem: {}, {}",
        os_release(),
        std::env::consts::ARCH
    );
    let mut files: Vec<(&str, String)> = vec![("summary.txt", summary), ("threads.txt", threads())];
    let read = |file: &str| soulshale_platform::fs::read_to_string(dir.join(file));
    if let Ok(text) = read(soulshale_config::SOULSHALE_FILE) {
        files.push(("soulshale.toml", redact_toml(&text, &facts.secrets)));
    }
    if let Ok(text) = read("server.properties") {
        files.push(("server.properties", redact_lines(&text, &facts.secrets)));
    }
    if let Some(log) = log_tail(dir, &facts.seeds) {
        files.push(("latest.log", log));
    }
    write_zip(&path, &files).map_err(|e| e.to_string())?;
    log::info!("Wrote the dump {}", path.display());
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dump_holds_no_secrets_seeds_and_addresses() {
        let toml = "[proxy]\nvelocity-secret = \"s1\" # s1\n[backup]\nkeep = 3\n\
                    remote = { bucket = \"b\", secret-key = \"s2\" }\n\
                    [worlds.\"minecraft:overworld\".generation]\nfeature-seed = 987654\n";
        for (text, kept) in [
            (toml.to_owned(), &["keep = 3", "bucket = \"b\""][..]),
            (format!("{toml}broken"), &["keep = 3"][..]),
        ] {
            let out = redact_toml(&text, &["velocity-secret"]);
            assert!(kept.iter().all(|k| out.contains(k)), "{out}");
            assert!(
                !["s1\"", "s2", "987654"].iter().any(|s| out.contains(s)),
                "{out}"
            );
        }
        let properties = redact_lines(
            "level-seed=12345\nmotd=Hi\nresource-pack=https\\://a/b?t=1\nrequire-resource-pack=true\n",
            &[],
        );
        assert_eq!(
            properties,
            "level-seed = <redacted>\nmotd=Hi\nresource-pack = <redacted>\nrequire-resource-pack=true\n"
        );
        let log = redact_log(
            "A[/[2001:db8::1]:50000] and B[/192.0.2.7:4000] joined, seed -987654",
            &["-987654".to_owned()],
        );
        assert!(
            !["2001", "192.0", "987654"].iter().any(|s| log.contains(s)),
            "{log}"
        );
    }
}
