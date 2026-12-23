//! Structure files of Minecraft 1.10 to 1.15, and one without a data version, become exactly what
//! Vanilla's data fixers make of them.

mod common;

use soulshale_nbt::{Compound, Tag, snbt};

/// The differences of two values, one line per differing path.
fn diff(path: &str, ours: &Tag, vanilla: &Tag, out: &mut Vec<String>) {
    match (ours, vanilla) {
        (Tag::Compound(a), Tag::Compound(b)) => {
            for (name, value) in a.iter() {
                match b.get(name) {
                    Some(other) => diff(&format!("{path}.{name}"), value, other, out),
                    None => out.push(format!("{path}.{name}: only ours {value:?}")),
                }
            }
            for (name, value) in b.iter().filter(|(name, _)| a.get(name).is_none()) {
                out.push(format!("{path}.{name}: only Vanilla's {value:?}"));
            }
        }
        (Tag::List(a), Tag::List(b)) if a.0.len() == b.0.len() => {
            for (i, (a, b)) in a.0.iter().zip(&b.0).enumerate() {
                diff(&format!("{path}[{i}]"), a, b, out);
            }
        }
        _ if ours == vanilla => {}
        _ => out.push(format!("{path}: ours {ours:?}, Vanilla's {vanilla:?}")),
    }
}

#[test]
fn old_structure_files_match_vanilla() {
    let golden = common::golden("structure_upgrade");
    let files = golden.as_array().expect("files");
    assert_eq!(files.len(), 6);
    let mut out = Vec::new();
    for (i, file) in files.iter().enumerate() {
        // Vanilla's fixer leaves the `DataVersion` as it was.
        let read = |key: &str| -> Compound {
            snbt::parse_compound(file[key].as_str().expect("SNBT")).expect("valid SNBT")
        };
        let (mut ours, mut vanilla) = (read("file"), read("upgraded"));
        soulshale_datafix::upgrade_structure_template(&mut ours);
        ours.remove("DataVersion");
        vanilla.remove("DataVersion");
        let path = format!("file {i}");
        diff(
            &path,
            &Tag::Compound(ours),
            &Tag::Compound(vanilla),
            &mut out,
        );
    }
    assert!(out.is_empty(), "{}", out.join("\n"));
}
