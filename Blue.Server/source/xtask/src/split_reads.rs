//! The split read check, part of `cargo xtask lints`: a plugin read finds the entities of an event
//! that lends them apart from their level.
//!
//! In such an event (`HookWorld::split`: an item wears, an entity is hurt) `level.entities` is an
//! empty stand-in, and a read there answers that the player does not exist. The plugin bridge reads
//! entities through `ReadWorld::entities`: a function that gets its level with `.level()` or as
//! `&Level` names no `entities` of it. Writes have the level as `&mut Level`, with its entities.

use std::path::Path;

use crate::Result;

/// The sources of the plugin bridge.
const BRIDGE: &str = "crates/soulshale-plugin-bridge/src";

/// Whether `file` is test code.
fn test_file(file: &str) -> bool {
    file.ends_with("tests.rs") || file.contains("/tests/")
}

/// The name of the function `line` starts, if it does.
fn starts_function(line: &str) -> bool {
    let line = line.trim_start();
    line.split_once("fn ").is_some_and(|(before, _)| {
        before
            .split_whitespace()
            .all(|word| word.starts_with("pub") || matches!(word, "const" | "unsafe" | "in"))
    })
}

/// Whether the function `code` (without white space) reads a level it cannot change.
fn reads_level(code: &str) -> bool {
    code.contains(".level()")
        || code.contains(":&Level")
        || code.contains(":&soulshale_game::level::Level")
}

/// The first place in `code` (without white space) that names the `entities` field of a level.
fn level_entities(code: &str) -> bool {
    ["level", ".level()", ".level()?"].iter().any(|level| {
        let field = format!("{level}.entities");
        code.match_indices(&field).any(|(at, _)| {
            let end = code[at + field.len()..].chars().next();
            let start = code[..at].chars().next_back();
            let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
            !word(end) && end != Some('(') && (level.starts_with('.') || !word(start))
        })
    })
}

/// The functions of `text` (`file`) that read the entities of a level, outside its tests.
fn problems(file: &str, text: &str) -> Vec<String> {
    let mut functions: Vec<(usize, &str, String)> = Vec::new();
    let mut test = false;
    for (i, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed == "#[cfg(test)]" || trimmed == "#[test]" {
            // Tests stand at the end of a file, or are single functions.
            test = true;
        }
        if starts_function(line) {
            if test {
                functions.push((i + 1, "", String::new()));
                test = false;
            } else {
                functions.push((i + 1, trimmed, String::new()));
            }
        }
        if test && trimmed.starts_with("mod ") && trimmed.ends_with('{') {
            break;
        }
        if let Some((_, name, code)) = functions.last_mut()
            && !name.is_empty()
        {
            let line = line.split("//").next().unwrap_or("");
            code.extend(line.chars().filter(|c| !c.is_whitespace()));
        }
    }
    functions
        .into_iter()
        .filter(|(_, _, code)| reads_level(code) && level_entities(code))
        .map(|(line, name, _)| format!("{file}:{line}: {name}"))
        .collect()
}

/// Fails on a function of the plugin bridge that reads the entities of a level.
pub fn check(root: &Path) -> Result<()> {
    let mut found = Vec::new();
    let mut dirs = vec![root.join(BRIDGE)];
    while let Some(dir) = dirs.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let file = path.strip_prefix(root).unwrap_or(&path).to_string_lossy();
            if !file.ends_with(".rs") || test_file(&file) {
                continue;
            }
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{file}: {e}"))?;
            found.extend(problems(&file, &text));
        }
    }
    if found.is_empty() {
        println!("lints: plugin reads take entities from the view, not from the level");
        return Ok(());
    }
    found.sort();
    Err(format!(
        "lints: these reads miss entities an event lends apart from their level (take them from \
         ReadWorld::entities):\n  {}",
        found.join("\n  ")
    ))
}

#[cfg(test)]
mod tests {
    use super::problems;

    #[test]
    fn reads_of_a_levels_entities_are_found() {
        let text = "fn a(w: &impl ReadWorld) {\n    let level = w.level()?;\n    let id = level\n        \
                    .entities\n        .player_by_uuid(1);\n}\n\
                    pub(super) fn b(level: &Level) {\n    level.entities.store.get(1);\n}\n\
                    fn c(w: &impl ReadWorld) {\n    w.level()?.entities.poi.count();\n}\n\
                    fn d(w: &mut PluginWorld<'_>) {\n    let level = w.0.level_mut();\n    \
                    level.entities.player_mut(1);\n}\n\
                    fn e(w: &impl ReadWorld) {\n    let (l, e) = (w.level()?, w.entities()?);\n    \
                    // not level.entities\n    let n = l.block_entities.len();\n}\n\
                    #[test]\nfn f() {\n    view.level().entities.store.len();\n}\n";
        assert_eq!(
            problems("x.rs", text),
            [
                "x.rs:1: fn a(w: &impl ReadWorld) {",
                "x.rs:7: pub(super) fn b(level: &Level) {",
                "x.rs:10: fn c(w: &impl ReadWorld) {",
            ]
        );
    }
}
