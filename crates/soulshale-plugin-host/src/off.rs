//! The plugins an operator turned off (`soulshale plugins disable`): the file
//! `disabled-plugins.txt` in the plugins folder, one `<kind>:<id>` per line (`native:hello`,
//! `wasm:chat`). They stay off, also after a restart, until they are turned on again. Entries
//! no plugin has are kept: the plugin may come back.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;

use soulshale_platform::fs;

use crate::lockcheck::CheckedMutex;

/// The list in the plugins folder.
pub(crate) const FILE: &str = "disabled-plugins.txt";

/// The kind of the native plugins.
pub(crate) const NATIVE: &str = "native";

const HEADER: &str = "# The plugins turned off with /soulshale plugins disable, one <kind>:<id> per line.\n\
     # /soulshale plugins enable <plugin> turns one on again.\n";

/// `<kind>:<id>` of a plugin: native, or run by another plugin that lists it as `group`.
pub(crate) fn key(group: Option<&str>, id: &str) -> String {
    match group {
        None => format!("{NATIVE}:{id}"),
        Some(group) => format!("{}:{id}", group.to_ascii_lowercase()),
    }
}

/// The plugins that are turned off; the state is owned here, the file follows it.
pub(crate) struct Off {
    /// `None`: a host without a plugins folder.
    file: Option<PathBuf>,
    keys: CheckedMutex<BTreeSet<String>>,
}

impl Off {
    pub(crate) fn new(dir: &Path) -> Off {
        Off {
            file: (!dir.as_os_str().is_empty()).then(|| dir.join(FILE)),
            keys: CheckedMutex::new("host.off", BTreeSet::new()),
        }
    }

    /// Reads the file. One that cannot be read turns nothing off.
    pub(crate) fn load(&self) -> Result<(), String> {
        let keys = entries(&self.read()?).map(str::to_owned).collect();
        *self.keys.lock().unwrap_or_else(PoisonError::into_inner) = keys;
        Ok(())
    }

    fn read(&self) -> Result<String, String> {
        let Some(file) = &self.file else {
            return Ok(String::new());
        };
        match fs::read_to_string(file) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        self.keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(key)
    }

    pub(crate) fn all(&self) -> Vec<String> {
        let keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        keys.iter().cloned().collect()
    }

    /// Turns `key` off or on again. An error says why the file could not follow: the change
    /// holds until the next start then.
    pub(crate) fn set(&self, key: &str, off: bool) -> Result<(), String> {
        let mut keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        if off {
            keys.insert(key.to_owned());
        } else {
            keys.remove(key);
        }
        let Some(file) = &self.file else {
            return Ok(());
        };
        // What somebody wrote into the file meanwhile stays.
        let mut text = self.read()?;
        if entries(&text).any(|k| k == key) == off {
            return Ok(());
        }
        if off {
            if text.is_empty() {
                text.push_str(HEADER);
            } else if !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(key);
            text.push('\n');
        } else {
            let kept = text.lines().filter(|l| l.trim() != key);
            text = kept.flat_map(|l| [l, "\n"]).collect();
        }
        let temp = file.with_extension("txt.tmp");
        fs::write(&temp, text)
            .and_then(|()| fs::rename(&temp, file))
            .map_err(|e| {
                let _ = fs::remove_file(&temp);
                format!("{}: {e}", file.display())
            })
    }
}

fn entries(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "a test: a failed step fails it")]

    use super::*;

    #[test]
    fn the_list_keeps_foreign_lines_and_an_unreadable_one_is_left_alone() {
        let dir = soulshale_platform::env::temp_dir().join(format!(
            "soulshale-off-{}",
            soulshale_platform::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("the folder");
        let file = dir.join(FILE);
        let off = Off::new(&dir);
        assert_eq!(off.load(), Ok(()));
        assert_eq!(off.set("native:hello", true), Ok(()));
        let text = fs::read_to_string(&file).expect("the list");
        fs::write(&file, format!("{text}wasm:gone # why\n")).expect("an edit");
        assert_eq!(off.set("wasm:chat", true), Ok(()));
        assert_eq!(off.set("native:hello", false), Ok(()));
        let again = Off::new(&dir);
        assert_eq!(again.load(), Ok(()));
        assert_eq!(again.all(), ["wasm:chat", "wasm:gone # why"]);

        let bad = [0xff_u8, 0xfe, b'\n'];
        fs::write(&file, bad).expect("a broken list");
        let broken = Off::new(&dir);
        assert!(broken.load().is_err());
        assert!(broken.set("native:hello", true).is_err());
        assert!(broken.contains("native:hello"));
        assert_eq!(fs::read(&file).expect("the list"), bad);
        let _ = fs::remove_dir_all(&dir);
    }
}
