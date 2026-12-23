//! The unsafe-code ratchet, part of `cargo xtask lints`: the `unsafe` keywords in the code of
//! each crate (blocks, functions, impls, function pointer types, `#[unsafe(...)]` attributes;
//! not in comments or strings), held against `unsafe-baseline.toml`. A crate may not gain any;
//! one that lost some records its lower count in the same change. A crate the file does not
//! name has none.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use crate::Result;

/// The baseline file, relative to the repository root.
const BASELINE: &str = "unsafe-baseline.toml";

/// Compares the count of every crate with the baseline.
pub fn check(root: &Path) -> Result<()> {
    let found = count(root)?;
    let text =
        std::fs::read_to_string(root.join(BASELINE)).map_err(|e| format!("{BASELINE}: {e}"))?;
    let baseline = parse(&text)?;
    let mut problems = Vec::new();
    for (krate, &n) in &found {
        let allowed = baseline.get(krate).copied().unwrap_or(0);
        if n > allowed {
            problems.push(format!(
                "{krate}: {n} × unsafe, at most {allowed}: use a safe way or one of the crate's \
                 existing safe wrappers"
            ));
        }
    }
    for (krate, &allowed) in &baseline {
        let n = found.get(krate).copied().unwrap_or(0);
        if n < allowed {
            problems.push(format!(
                "{krate}: {n} × unsafe, {BASELINE} still allows {allowed}: lower it to {n}"
            ));
        }
    }
    if problems.is_empty() {
        println!(
            "lints: unsafe code as recorded ({} in total)",
            found.values().sum::<usize>()
        );
        return Ok(());
    }
    Err(format!(
        "lints: unsafe code changed:\n  {}",
        problems.join("\n  ")
    ))
}

/// The `unsafe` keywords per crate (the directory of the nearest `Cargo.toml`) in the tracked
/// Rust sources.
fn count(root: &Path) -> Result<BTreeMap<String, usize>> {
    let out = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z", "--", "*.rs"])
        .output()
        .map_err(|e| format!("git ls-files: {e}"))?;
    if !out.status.success() {
        return Err(format!("git ls-files: {}", out.status));
    }
    let mut found = BTreeMap::new();
    for file in out.stdout.split(|b| *b == 0).filter(|f| !f.is_empty()) {
        let file = String::from_utf8_lossy(file).into_owned();
        // A file deleted in the work tree but still in the index is simply skipped.
        let Ok(text) = std::fs::read_to_string(root.join(&file)) else {
            continue;
        };
        let n = keywords(&text);
        if n > 0 {
            *found.entry(crate_of(root, &file)).or_default() += n;
        }
    }
    Ok(found)
}

/// The directory of the nearest `Cargo.toml` above `file`, relative to the root.
fn crate_of(root: &Path, file: &str) -> String {
    let mut dir = Path::new(file).parent();
    while let Some(d) = dir {
        if root.join(d).join("Cargo.toml").is_file() {
            return d.to_string_lossy().into_owned();
        }
        dir = d.parent();
    }
    String::new()
}

/// The `unsafe` keywords in Rust source, outside comments, strings and character literals.
fn keywords(text: &str) -> usize {
    let s = text.as_bytes();
    let mut n = 0;
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'/' if s.get(i + 1) == Some(&b'/') => {
                i = s[i..]
                    .iter()
                    .position(|&c| c == b'\n')
                    .map_or(s.len(), |p| i + p);
            }
            b'/' if s.get(i + 1) == Some(&b'*') => i = block_comment_end(s, i),
            b'"' => i = string_end(s, i + 1),
            b'r' | b'b' if raw_string_start(s, i).is_some() => {
                i = raw_string_start(s, i)
                    .map_or(s.len(), |(at, hashes)| raw_string_end(s, at, hashes));
            }
            b'\'' => i = char_end(s, i),
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let end = s[i..]
                    .iter()
                    .position(|&c| !(c.is_ascii_alphanumeric() || c == b'_'))
                    .map_or(s.len(), |p| i + p);
                if &s[i..end] == b"unsafe" {
                    n += 1;
                }
                i = end;
            }
            _ => i += 1,
        }
    }
    n
}

/// Past a block comment starting at `i` (they nest).
fn block_comment_end(s: &[u8], mut i: usize) -> usize {
    let mut depth = 0usize;
    while i < s.len() {
        if s[i..].starts_with(b"/*") {
            depth += 1;
            i += 2;
        } else if s[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    i
}

/// Past a string whose contents start at `i`.
fn string_end(s: &[u8], mut i: usize) -> usize {
    while i < s.len() {
        match s[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    i
}

/// A raw string (`r"`, `r#"`, `br"`, ...) at `i`: where its contents start and its `#` count.
fn raw_string_start(s: &[u8], i: usize) -> Option<(usize, usize)> {
    let prefix_ok = i == 0 || !(s[i - 1].is_ascii_alphanumeric() || s[i - 1] == b'_');
    let mut j = i + usize::from(s[i] == b'b');
    if !prefix_ok || s.get(j) != Some(&b'r') {
        return None;
    }
    j += 1;
    let hashes = s[j..].iter().take_while(|&&c| c == b'#').count();
    (s.get(j + hashes) == Some(&b'"')).then_some((j + hashes + 1, hashes))
}

/// Past a raw string whose contents start at `i`, closed by `"` and `hashes` times `#`.
fn raw_string_end(s: &[u8], mut i: usize, hashes: usize) -> usize {
    while i < s.len() {
        if s[i] == b'"'
            && s[i + 1..]
                .iter()
                .take(hashes)
                .filter(|&&c| c == b'#')
                .count()
                == hashes
        {
            return i + 1 + hashes;
        }
        i += 1;
    }
    i
}

/// Past a character literal at `i`, or just past the `'` of a lifetime or label.
fn char_end(s: &[u8], i: usize) -> usize {
    match s.get(i + 1) {
        Some(b'\\') => s[i + 2..]
            .iter()
            .position(|&c| c == b'\'')
            .map_or(s.len(), |p| i + 3 + p),
        Some(_) => {
            // One character (up to four bytes of UTF-8), then the closing quote.
            let len = std::str::from_utf8(&s[i + 1..(i + 5).min(s.len())])
                .or_else(|e| std::str::from_utf8(&s[i + 1..i + 1 + e.valid_up_to()]))
                .ok()
                .and_then(|t| t.chars().next())
                .map_or(1, char::len_utf8);
            if s.get(i + 1 + len) == Some(&b'\'') {
                i + 2 + len
            } else {
                i + 1
            }
        }
        None => i + 1,
    }
}

/// `"<crate dir>" = <count>` lines.
fn parse(text: &str) -> Result<BTreeMap<String, usize>> {
    let table: toml::Table = text.parse().map_err(|e| format!("{BASELINE}: {e}"))?;
    table
        .into_iter()
        .map(|(krate, n)| {
            n.as_integer()
                .and_then(|n| usize::try_from(n).ok())
                .map(|n| (krate.clone(), n))
                .ok_or_else(|| format!("{BASELINE}: {krate}: expected a count"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::keywords;

    #[test]
    fn counts_code_only() {
        let src = r##"
            // unsafe in a comment
            /* unsafe /* nested unsafe */ unsafe */
            let s = "unsafe \" unsafe";
            let r = r#"unsafe "# ;
            let c = '"'; let l: &'static str = "x";
            unsafe fn f<'a>(x: &'a u8) {}
            let unsafe_code = 1;
            unsafe { f(&0) };
        "##;
        assert_eq!(keywords(src), 2);
    }
}
