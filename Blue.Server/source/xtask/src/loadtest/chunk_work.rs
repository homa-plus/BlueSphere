//! What Soulshale says about its chunks at the start and the end of a load test step's hold
//! window: the work done for nothing (`soulshale status`), and the chunks loaded with the memory
//! of their data (`soulshale memory`).

use std::process::Command;

use serde_json::{Value, json};

use super::{COMMAND_TIMEOUT_S, Target, command_output, mean, round, sh_quote};

/// The phrases of the counters in Soulshale's `soulshale status` line `Chunk work since start:
/// ...`, in [`ChunkWork`] order.
const CHUNK_WORK: [&str; 6] = [
    "made full",
    "skipped or cancelled",
    "finished unneeded",
    "unloaded before full",
    "full unloaded unsent",
    "loaded again",
];

/// Soulshale's chunk work counters since its start (see [`CHUNK_WORK`]).
type ChunkWork = [u64; 6];

/// One reading of a step.
pub(super) struct Reading {
    /// When it was asked for, on the session's clock.
    at: f64,
    work: ChunkWork,
    loaded: Loaded,
}

/// The loaded chunks of all worlds: their number and the MiB of their data (`None`: the server
/// did not say).
#[derive(Debug, Default, PartialEq)]
struct Loaded {
    chunks: Option<f64>,
    data_mib: Option<f64>,
}

/// Soulshale's chunks `at` this moment: `soulshale memory` and `soulshale status` on its console,
/// their lines read back from the server's journal, all in one connection. `None` for the other
/// servers and when the status did not come.
pub(super) fn now(host: &str, target: Target, at: f64) -> Option<Reading> {
    if target != Target::Soulshale {
        return None;
    }
    let timed = |timeout: u32, line: &str, command: &str| {
        format!(
            "soulshale-bench timed {} {timeout} {} soulshale {command} > /dev/null",
            target.name(),
            sh_quote(line)
        )
    };
    // The console runs the commands in order: the status has come only after the memory, whose
    // own wait can be short (a server without that command).
    let out = command_output(Command::new("ssh").args([
        host,
        &format!(
            "{} 2>&1; {} && journalctl -q -u {} -o cat -n 2000 | \
             grep -E 'Chunks: |Total: |Chunk work since start' | tail -n 20",
            timed(1, "Soulshale memory", "memory"),
            timed(COMMAND_TIMEOUT_S, "Chunk work since start", "status"),
            target.unit()
        ),
    ]))
    .ok()?;
    let (work, loaded) = parse(&out)?;
    Some(Reading { at, work, loaded })
}

/// The last reading in the journal's lines: a status ends with its chunk work, and what was said
/// before an earlier status belongs to that one.
fn parse(lines: &str) -> Option<(ChunkWork, Loaded)> {
    let mut loaded = Loaded::default();
    let mut last = None;
    for line in lines.lines() {
        if let Some((_, size)) = line.split_once("Chunks: ") {
            loaded.data_mib = mib(size);
        } else if let Some((_, total)) = line.split_once("Total: ") {
            loaded.chunks = total
                .split_once(" chunks")
                .and_then(|(n, _)| number(n))
                .map(|n| n as f64);
        } else if let Some(work) = parse_chunk_work(line) {
            last = Some((work, std::mem::take(&mut loaded)));
        }
    }
    last
}

/// A size like `318.0 MiB` in MiB.
fn mib(size: &str) -> Option<f64> {
    let (value, unit) = size.trim().split_once(' ')?;
    let scale = match unit {
        "KiB" => 1.0 / 1024.0,
        "MiB" => 1.0,
        "GiB" => 1024.0,
        _ => return None,
    };
    Some(value.parse::<f64>().ok()? * scale)
}

/// A whole number with any thousands separators.
fn number(text: &str) -> Option<u64> {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The loaded chunks of a step, the mean of its readings, and the server's RSS at the same
/// moments (`rss_at`: at a time of the session's clock), which `xtask ab` compares at equal
/// chunks. Null when a reading lacks one of them.
pub(super) fn loaded(readings: [&Reading; 2], rss_at: impl Fn(f64) -> Option<f64>) -> Value {
    let of = |value: &dyn Fn(&Reading) -> Option<f64>| {
        let values: Option<Vec<f64>> = readings.iter().map(|r| value(r)).collect();
        values.and_then(|v| mean(&v))
    };
    let (Some(rss), Some(chunks), Some(data)) = (
        of(&|r| rss_at(r.at)),
        of(&|r| r.loaded.chunks),
        of(&|r| r.loaded.data_mib),
    ) else {
        return Value::Null;
    };
    json!({
        "rss_mib": round(Some(rss)),
        "chunks": round(Some(chunks)),
        "chunk_data_mib": round(Some(data)),
    })
}

/// The counters of a `Chunk work since start: 1 234 made full, 5 skipped or cancelled, ...`
/// line: the number (digits, any thousands separators) before each phrase of [`CHUNK_WORK`].
fn parse_chunk_work(line: &str) -> Option<ChunkWork> {
    let (_, rest) = line.split_once("Chunk work since start:")?;
    let mut work = [0; 6];
    let mut items = rest.split(", ");
    for (slot, phrase) in work.iter_mut().zip(CHUNK_WORK) {
        let (count, _) = items.next()?.split_once(phrase)?;
        *slot = number(count)?;
    }
    Some(work)
}

/// The chunk work of one step from the counters at its start and end: the counts, the share of
/// chunks made full whose work was for nothing (jobs finished unneeded, full chunks unloaded
/// unsent) and the share loaded again within seconds of their unload (churn).
pub(super) fn step(start: &Reading, end: &Reading) -> Value {
    let d: Vec<u64> = end
        .work
        .iter()
        .zip(start.work)
        .map(|(e, s)| e.saturating_sub(s))
        .collect();
    let made_full = d[0];
    let per_full = |n: u64| round((made_full > 0).then(|| n as f64 * 100.0 / made_full as f64));
    json!({
        "made_full": made_full,
        "skipped_or_cancelled": d[1],
        "finished_unneeded": d[2],
        "unloaded_before_full": d[3],
        "unloaded_unsent": d[4],
        "reloaded": d[5],
        "wasted_percent": per_full(d[2] + d[4]),
        "reloaded_percent": per_full(d[5]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_work_line_is_parsed() {
        let line = "[12:00:01 INFO]: Chunk work since start: 12,345 made full, 6 skipped or \
                    cancelled, 7 finished unneeded, 1,008 unloaded before full, 9 full unloaded \
                    unsent, 10 loaded again within 10 s";
        assert_eq!(parse_chunk_work(line), Some([12_345, 6, 7, 1008, 9, 10]));
        assert_eq!(parse_chunk_work("Soulshale status"), None);
    }

    #[test]
    fn a_reading_takes_nothing_from_an_earlier_one() {
        let work = "Chunk work since start: 1 made full, 2 skipped or cancelled, 3 finished \
                    unneeded, 4 unloaded before full, 5 full unloaded unsent, 6 loaded again";
        let first = format!(" • Chunks: 318.5 MiB\nTotal: 17,820 chunks, 838 entities\n{work}");
        let loaded = |text: &str| parse(text).map(|(_, loaded)| loaded);
        let both = Loaded {
            chunks: Some(17_820.0),
            data_mib: Some(318.5),
        };
        assert_eq!(loaded(&first), Some(both));
        assert_eq!(loaded(&format!("{first}\n{work}")), Some(Loaded::default()));
        assert_eq!(mib("1.5 GiB"), Some(1536.0));
    }
}
