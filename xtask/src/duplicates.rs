//! The check for duplicate code, part of `cargo xtask lints`: no long stretch of Rust code stands
//! in the sources twice.
//!
//! A copy is [`MIN_LINES`] or more equal lines in a row in two places, compared without
//! indentation, blank lines, line comments and `use` lines. Test code is not scanned (as in
//! [`crate::ident_check`]): fixtures repeat on purpose. The way out is one shared function or
//! table. Where two copies are right (each Minecraft version has a file of its own, a table that
//! follows two different ones of Vanilla), [`ACCEPTED`] names the two places and the reason.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::process::Command;

use serde::Deserialize;

use crate::Result;

/// The length of a copy that is reported, in lines that count.
const MIN_LINES: usize = 30;
/// The copies that stay, each with its reason.
const ACCEPTED: &str = "xtask/accepted-duplicates.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Accepted {
    #[serde(default)]
    copy: Vec<Pair>,
}

/// Two places that may hold the same code: files, or the start of the paths of several.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    between: [String; 2],
    reason: String,
}

impl Pair {
    fn covers(&self, copy: &Copied<'_>) -> bool {
        let [a, b] = &self.between;
        let (x, y) = (copy.first.file, copy.second.file);
        (x.starts_with(a) && y.starts_with(b)) || (x.starts_with(b) && y.starts_with(a))
    }
}

/// A source file: its lines that count, as (line number, hash).
struct Source {
    file: String,
    lines: Vec<(usize, u64)>,
}

impl Source {
    fn new(file: String, text: &str, hasher: &impl BuildHasher) -> Self {
        let lines = counted(text)
            .map(|(number, line)| (number, hasher.hash_one(line)))
            .collect();
        Self { file, lines }
    }

    /// The place of `lines` counted lines from the counted line `at` on.
    fn place(&self, at: usize, lines: usize) -> Place<'_> {
        Place {
            file: &self.file,
            from: self.lines[at].0,
            to: self.lines[at + lines - 1].0,
        }
    }
}

/// One of the two places of a copy, with its first and last line.
#[derive(Debug, PartialEq, Eq)]
struct Place<'a> {
    file: &'a str,
    from: usize,
    to: usize,
}

impl std::fmt::Display for Place<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}-{}", self.file, self.from, self.to)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Copied<'a> {
    first: Place<'a>,
    second: Place<'a>,
    lines: usize,
}

pub fn check(root: &Path) -> Result<()> {
    let text = std::fs::read_to_string(root.join(ACCEPTED))
        .map_err(|e| format!("cannot read {ACCEPTED}: {e}"))?;
    let accepted: Accepted = toml::from_str(&text).map_err(|e| format!("{ACCEPTED}: {e}"))?;
    let sources = sources(root)?;
    let copies = copies(&sources);
    let mut problems = Vec::new();
    for copy in &copies {
        if !accepted.copy.iter().any(|pair| pair.covers(copy)) {
            problems.push(format!(
                "{} and {}: the same {} lines: share them, or name both places with a reason in \
                 {ACCEPTED}",
                copy.first, copy.second, copy.lines,
            ));
        }
    }
    for pair in &accepted.copy {
        let [a, b] = &pair.between;
        if pair.reason.trim().is_empty() {
            problems.push(format!("{ACCEPTED}: {a} and {b}: the reason is missing"));
        }
        if !copies.iter().any(|copy| pair.covers(copy)) {
            problems.push(format!(
                "{ACCEPTED}: {a} and {b} have no code in common any more: remove the entry"
            ));
        }
    }
    if problems.is_empty() {
        println!("lints: no new duplicate code");
        return Ok(());
    }
    Err(format!(
        "lints: duplicate code:\n  {}",
        problems.join("\n  ")
    ))
}

fn sources(root: &Path) -> Result<Vec<Source>> {
    let out = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z", "--", "*.rs"])
        .output()
        .map_err(|e| format!("git ls-files: {e}"))?;
    if !out.status.success() {
        return Err(format!("git ls-files: {}", out.status));
    }
    let hasher = RandomState::new();
    let mut sources = Vec::new();
    for file in out.stdout.split(|b| *b == 0).filter(|f| !f.is_empty()) {
        let file = String::from_utf8_lossy(file).into_owned();
        if !scanned(&file) {
            continue;
        }
        // A file deleted in the work tree but still in the index is simply skipped.
        if let Ok(text) = std::fs::read_to_string(root.join(&file)) {
            sources.push(Source::new(file, &text, &hasher));
        }
    }
    Ok(sources)
}

fn scanned(file: &str) -> bool {
    !file.split('/').any(|part| {
        matches!(
            part,
            "tests" | "benches" | "examples" | "fuzz" | "tests.rs" | "test_support.rs"
        )
    }) && !file.ends_with("_tests.rs")
}

/// The lines of `text` that count, before a trailing test module: line number and content.
fn counted(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut lines = text.lines().enumerate();
    let mut cfg_test = false;
    std::iter::from_fn(move || {
        for (i, line) in lines.by_ref() {
            if line.starts_with("#[cfg(test)]") {
                cfg_test = true;
            } else if cfg_test && line.starts_with("mod ") && line.ends_with('{') {
                return None;
            } else if !line.starts_with("#[") {
                cfg_test = false;
            }
            let line = line.trim();
            if !line.is_empty() && !line.starts_with("//") && !line.starts_with("use ") {
                return Some((i + 1, line));
            }
        }
        None
    })
}

/// Every copy in the sources, each against the first place that has the code.
fn copies(sources: &[Source]) -> Vec<Copied<'_>> {
    // Every MIN_LINES lines in a row by their hash, with the first place they stand at.
    let mut first: HashMap<u64, (usize, usize)> = HashMap::new();
    let mut copies = Vec::new();
    for (s, source) in sources.iter().enumerate() {
        // The pairs of places the copies found so far go on at: they start none of their own.
        let mut goes_on: HashSet<(usize, usize)> = HashSet::new();
        for (at, hash) in windows(&source.lines).into_iter().enumerate() {
            let (f, start) = *first.entry(hash).or_insert((s, at));
            // Not the place itself, nor one that overlaps it (a table of equal rows).
            if f == s && at - start < MIN_LINES {
                continue;
            }
            let new = !goes_on.remove(&(f, start));
            goes_on.clear();
            goes_on.insert((f, start + 1));
            if !new {
                continue;
            }
            let other = &sources[f];
            let lines = other.lines[start..]
                .iter()
                .zip(&source.lines[at..])
                .take_while(|((_, a), (_, b))| a == b)
                .count();
            // Fewer: another content with the same hash.
            if lines >= MIN_LINES {
                copies.push(Copied {
                    first: other.place(start, lines),
                    second: source.place(at, lines),
                    lines,
                });
            }
        }
    }
    copies
}

/// The hash of the [`MIN_LINES`] lines from each line on, rolled from one line to the next.
fn windows(lines: &[(usize, u64)]) -> Vec<u64> {
    const BASE: u64 = 0x9e37_79b9_7f4a_7c15;
    let Some(rest) = lines.get(MIN_LINES..) else {
        return Vec::new();
    };
    let top = (1..MIN_LINES).fold(1u64, |power, _| power.wrapping_mul(BASE));
    let add = |hash: u64, line: u64| hash.wrapping_mul(BASE).wrapping_add(line);
    let mut hash = lines
        .iter()
        .take(MIN_LINES)
        .fold(0, |hash, &(_, line)| add(hash, line));
    let mut out = vec![hash];
    for (&(_, old), &(_, new)) in lines.iter().zip(rest) {
        hash = add(hash.wrapping_sub(old.wrapping_mul(top)), new);
        out.push(hash);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(rows: std::ops::Range<usize>, indent: &str) -> String {
        rows.map(|i| format!("{indent}row({i});"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    }

    #[test]
    fn a_long_copy_is_found_once_whatever_its_indentation() {
        let hasher = RandomState::new();
        let a = format!("fn a() {{\n{}}}\n", block(0..40, "    "));
        let b = format!(
            "// b\nuse x;\nfn b() {{\n\n{}    end();\n}}\n",
            block(5..40, "\t")
        );
        let sources = [
            Source::new("a.rs".to_owned(), &a, &hasher),
            Source::new("b.rs".to_owned(), &b, &hasher),
        ];
        let place = |file, from, to| Place { file, from, to };
        assert_eq!(
            copies(&sources),
            [Copied {
                first: place("a.rs", 7, 41),
                second: place("b.rs", 5, 39),
                lines: 35
            }]
        );
    }

    #[test]
    fn short_copies_equal_rows_and_tests_are_none() {
        let hasher = RandomState::new();
        let short = block(0..MIN_LINES - 1, "");
        let rows = "None,\n".repeat(MIN_LINES + 5);
        let tests = format!("#[cfg(test)]\nmod tests {{\n{}}}\n", block(50..99, ""));
        let a = format!("{short}a();\n{rows}{tests}");
        let b = format!("{short}b();\n{tests}");
        let sources = [
            Source::new("a.rs".to_owned(), &a, &hasher),
            Source::new("b.rs".to_owned(), &b, &hasher),
        ];
        assert_eq!(copies(&sources), []);
        assert!(!scanned("crates/x/src/a/tests/b.rs"));
        assert!(scanned("crates/x/src/testing.rs"));
    }
}
