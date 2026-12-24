//! The RAM part of a loadtest pair's summary: RSS as measured and at equal loaded chunks.
//!
//! How many chunks a run has loaded differs by chance (how far the bots get), and with it the
//! RSS, by more than most changes do. An analysis of covariance takes that out: one line
//! `RSS = side + slope * chunks` is fitted through the runs of both sides, with the same slope
//! for both, and the distance of the two sides' lines is B against A at equal chunks. Over 104
//! runs with 100 flying bots, the fit on the MiB of chunk data halved the error or better on a
//! four-core machine from three rounds on; the fit on their number took out little, because a
//! chunk still being generated counts like a finished one.

use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

use super::{Run, interval, mean, step_name, t95};

/// What a run says about one step: RSS in MiB, loaded chunks, MiB of chunk data.
type Reading = [f64; 3];

/// Whether the server binary allocates with jemalloc, like the released x86-64 builds (its
/// messages start with this word). `None` when the file cannot be searched.
pub(super) fn jemalloc(binary: &Path) -> Option<bool> {
    let status = Command::new("grep")
        .args(["-q", "-a", "-F", "<jemalloc>"])
        .arg(binary)
        .status()
        .ok()?;
    match status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// The summary's line about the allocators of A and B.
pub(super) fn allocators(sides: [Option<bool>; 2]) -> String {
    let name = |s| match s {
        Some(true) => "jemalloc",
        Some(false) => "not jemalloc",
        None => "unknown",
    };
    let [a, b] = sides;
    let hint = if a != b {
        ": **the RAM of A and B is not comparable**"
    } else if a == Some(true) {
        ", as in the releases"
    } else {
        ": RAM differs from the releases"
    };
    format!("- allocator: A {}, B {}{hint}\n", name(a), name(b))
}

/// The section of the summary; empty when no run read its loaded chunks.
pub(super) fn section(runs: &[Run]) -> String {
    let mut names: Vec<String> = Vec::new();
    for s in runs.iter().flat_map(steps) {
        let name = step_name(s);
        if reading(s).is_some() && !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return String::new();
    }
    let mut md = "\n## RAM at equal loaded chunks\n\n\
         RSS and loaded chunks are read together at the start and the end of the hold window \
         (mean of both; `RSS MiB` above is the highest RSS in the window). The runs load \
         different amounts of chunks by chance, which moves the RSS. *At equal ...* takes that \
         out: a least squares fit over the runs of both sides (RSS = side + slope x chunks, one \
         slope for both sides; analysis of covariance). ± is the half width of the 95 % \
         confidence interval (Student's t, runs - 3 degrees of freedom): `n/a` below 4 runs, \
         wide below 6 (`--rounds 3`).\n\n\
         From three rounds on *at equal chunk data* is usually the most exact. When *KiB per chunk* differs, the \
         build stores chunks in another size, which that column leaves out: then read *as \
         measured* and *at equal chunk count*.\n\n\
         | step | runs A, B | A MiB | B MiB | as measured | at equal chunk data | at equal chunk \
         count | loaded chunks | KiB per chunk |\n|---|---|---|---|---|---|---|---|---|\n"
        .to_owned();
    for name in &names {
        let [a, b] = [0, 1].map(|side| readings(runs, side, name));
        let of = |v: &[Reading], f: fn(&Reading) -> f64| v.iter().map(f).collect::<Vec<_>>();
        let versus = |f: fn(&Reading) -> f64| shown(interval(&of(&a, f), &of(&b, f)));
        let equal = |x: fn(&Reading) -> f64| {
            let points = |v: &[Reading]| v.iter().map(|r| (x(r), r[0])).collect::<Vec<_>>();
            shown(at_equal(&points(&a), &points(&b)))
        };
        let rss =
            |v: &[Reading]| mean(&of(v, |r| r[0])).map_or("n/a".to_owned(), |m| format!("{m:.1}"));
        let _ = writeln!(
            md,
            "| {name} | {}, {} | {} | {} | {} | {} | {} | {} | {} |",
            a.len(),
            b.len(),
            rss(&a),
            rss(&b),
            versus(|r| r[0]),
            equal(|r| r[2]),
            equal(|r| r[1]),
            versus(|r| r[1]),
            versus(|r| r[2] * 1024.0 / r[1]),
        );
    }
    md
}

fn shown(change: Option<(f64, f64)>) -> String {
    change.map_or("n/a".to_owned(), |(d, w)| format!("{d:+.1} % ± {w:.1} %"))
}

fn steps(run: &Run) -> impl Iterator<Item = &serde_json::Value> {
    run.result["steps"].as_array().into_iter().flatten()
}

fn reading(step: &serde_json::Value) -> Option<Reading> {
    let loaded = &step["server"]["loaded"];
    let value = |key: &str| loaded[key].as_f64().filter(|v| *v > 0.0);
    Some([
        value("rss_mib")?,
        value("chunks")?,
        value("chunk_data_mib")?,
    ])
}

/// The readings of step `name` of one side, run by run.
fn readings(runs: &[Run], side: usize, name: &str) -> Vec<Reading> {
    runs.iter()
        .filter(|r| r.side == side)
        .filter_map(|r| steps(r).find(|s| step_name(s) == name).and_then(reading))
        .collect()
}

/// B against A at equal `x`, for runs `(x, y)`: percent of A's mean `y` with the half width of
/// its 95 % confidence interval. `None` below 4 runs, without a run of one side, and when `x`
/// is the same in all runs of each side.
#[allow(clippy::cast_precision_loss, reason = "a handful of runs")]
fn at_equal(a: &[(f64, f64)], b: &[(f64, f64)]) -> Option<(f64, f64)> {
    let df = (a.len() + b.len()).checked_sub(3).filter(|d| *d >= 1)?;
    let means = |v: &[(f64, f64)]| {
        let (x, y): (Vec<f64>, Vec<f64>) = v.iter().copied().unzip();
        Some((mean(&x)?, mean(&y)?))
    };
    let (ma, mb) = (means(a)?, means(b)?);
    // Every run as its distance from the mean of its side.
    let from_mean: Vec<(f64, f64)> = a
        .iter()
        .map(|(x, y)| (x - ma.0, y - ma.1))
        .chain(b.iter().map(|(x, y)| (x - mb.0, y - mb.1)))
        .collect();
    let sxx: f64 = from_mean.iter().map(|(x, _)| x * x).sum();
    let sxy: f64 = from_mean.iter().map(|(x, y)| x * y).sum();
    if sxx <= 0.0 || ma.1 == 0.0 {
        return None;
    }
    let slope = sxy / sxx;
    let rest: f64 = from_mean
        .iter()
        .map(|(x, y)| (y - slope * x).powi(2))
        .sum::<f64>()
        / df as f64;
    let dx = mb.0 - ma.0;
    let se = (rest * (1.0 / a.len() as f64 + 1.0 / b.len() as f64 + dx * dx / sxx)).sqrt();
    let change = mb.1 - ma.1 - slope * dx;
    Some((change / ma.1 * 100.0, t95(df) * se / ma.1 * 100.0))
}

#[cfg(test)]
mod tests {
    use super::{at_equal, interval};

    /// B loaded more chunks and so holds more memory; at equal chunks it holds 2 % less.
    #[test]
    fn more_loaded_chunks_are_not_a_larger_build() {
        let run = |x: f64, rest: f64| (x, 400.0 + 1.5 * x + rest);
        let a = [run(290.0, 1.0), run(300.0, -1.0), run(310.0, 0.0)];
        let b = [run(330.0, -17.0), run(340.0, -16.0), run(350.0, -18.0)];
        let ys = |v: &[(f64, f64)]| v.iter().map(|r| r.1).collect::<Vec<_>>();
        let (direct, _) = interval(&ys(&a), &ys(&b)).unwrap_or_default();
        assert!(direct > 4.0, "{direct}");
        let (equal, error) = at_equal(&a, &b).unwrap_or_default();
        assert!(
            (equal + 2.0).abs() < error && error < 2.0,
            "{equal} ± {error}"
        );
        assert!(at_equal(&a[..1], &b[..2]).is_none());
        assert!(at_equal(&[(1.0, 2.0); 3], &[(1.0, 3.0); 3]).is_none());
    }
}
