//! The TOML error check, part of `cargo xtask lints`: no crate reads a TOML file past
//! `soulshale_toml` (`parse`, `document`).
//!
//! The errors of `toml` and `toml_edit` print the whole broken line, and a configuration file
//! holds passwords and keys, so such an error in the log gives them away. Scanned are the crates
//! of the server without their tests, like the identifier check ([`crate::ident_check`]).

use std::path::Path;
use std::process::Command;

use crate::Result;

const OWNER: &str = "crates/soulshale-toml/";
/// Names of the errors and of the functions that return them.
const DIRECT: [&str; 6] = [
    "toml::de::",
    "toml::from_str",
    "toml::from_slice",
    "toml_edit::de::",
    "TomlError",
    "Table::from_str",
];
/// The types that `str::parse` makes of a TOML text.
const PARSED: [&str; 3] = ["Table", "DocumentMut", "toml::Value"];

pub fn check(root: &Path) -> Result<()> {
    let out = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z", "--", "*.rs"])
        .output()
        .map_err(|e| format!("git ls-files: {e}"))?;
    if !out.status.success() {
        return Err(format!("git ls-files: {}", out.status));
    }
    let mut found = Vec::new();
    for file in out.stdout.split(|b| *b == 0).filter(|f| !f.is_empty()) {
        let file = String::from_utf8_lossy(file).into_owned();
        if !crate::ident_check::scanned(&file) || file.starts_with(OWNER) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(root.join(&file)) else {
            continue;
        };
        let code = text.split("\n#[cfg(test)]\nmod ").next().unwrap_or(&text);
        let lines = code.lines().enumerate();
        found.extend(
            lines
                .filter(|(_, line)| reads_directly(line))
                .map(|(i, _)| format!("{file}:{}", i + 1)),
        );
    }
    if found.is_empty() {
        println!("lints: every TOML file is read by soulshale_toml");
        return Ok(());
    }
    for place in &found {
        eprintln!(
            "{place}: this TOML error would print the file's content (passwords, keys): use \
             soulshale_toml::parse or soulshale_toml::document"
        );
    }
    Err(format!(
        "lints: {} TOML reads past soulshale_toml",
        found.len()
    ))
}

/// Whether the line parses TOML itself: by a name of [`DIRECT`], `parse::<..Table>()` or
/// `let table: ..Table = text.parse()`.
fn reads_directly(line: &str) -> bool {
    if line.trim_start().starts_with("//") {
        return false;
    }
    let turbofish = line
        .split("parse::<")
        .skip(1)
        .filter_map(|rest| rest.split('>').next())
        .any(|ty| PARSED.iter().any(|p| ty.ends_with(p)));
    let typed = line.contains(".parse()")
        && PARSED
            .iter()
            .any(|p| line.contains(&format!("{p} = ")) || line.contains(&format!("{p}> = ")));
    turbofish || typed || DIRECT.iter().any(|name| line.contains(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_direct_reads_are_reported() {
        for line in [
            "let table: toml::Table = text.parse().map_err(|e| format!(\"{e}\"))?;",
            "let mut t: Table = match text.parse() {",
            "    .parse::<soulshale_config::toml::Table>()",
            "let mut doc = text.parse::<DocumentMut>()?;",
            "match raw.parse::<toml::Value>() {",
            "text.parse().map_err(|e: toml::de::Error| e.to_string())",
            "let config: Config = toml::from_str(&text)?;",
        ] {
            assert!(reads_directly(line), "{line}");
        }
        for line in [
            "let table = soulshale_toml::parse(text)?;",
            "let port: u16 = text.parse().ok()?;",
            "/// Like `toml::from_str`.",
            "let mut table = toml::Table::new();",
        ] {
            assert!(!reads_directly(line), "{line}");
        }
    }
}
