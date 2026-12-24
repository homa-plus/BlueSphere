//! Worlds of Minecraft 1.12.2, 1.16.5 and 1.17.1 on the real server: their old chunks load, are
//! saved and load again after a restart, and nothing that was in them is lost.
//!
//! `soulshale-storage`'s `matches_vanilla_force_upgrade` compares the upgraded records; this test
//! compares what is left of them after the server has loaded them, which for an overworld chunk
//! from before 1.18 includes the generation of its depth below Y 0. Vanilla's side is the pinned
//! server that loaded the same chunks (`loaded/world/` of `scripts/reference-worlds.sh`).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use soulshale_base::ChunkPos;
use soulshale_data::entity::{ATTRIBUTES, EntityTypeId};
use soulshale_nbt::{Budget, Compound, List, Tag};
use soulshale_storage::region::RegionFile;

const BINARY: &str = env!("CARGO_BIN_EXE_soulshale");
const DIMENSIONS: [&str; 3] = ["overworld", "the_nether", "the_end"];
/// The chunks the old release generated and both servers load: -4 to 3 on both axes.
const AREA: std::ops::Range<i32> = -4..4;
/// The area with the two rings of chunks that become full around it. A chunk's `UpgradeData`
/// (fences, panes, double chests) is worked out once its neighbours are full, and the entities of
/// a ring are upgraded when it loads: a session that ends earlier leaves both to the next one.
const FULL: std::ops::Range<i32> = -6..6;
/// Blocks of features below Y 0 that may differ from Vanilla, of the 1048576 in the area. Features
/// write into the neighbouring chunks, so where two overlap the order of the chunks decides, and
/// Vanilla's follows the timing of its threads: its own runs differ in 2 to 123 blocks when the
/// area loads at once (in up to 1201 when it loads chunk by chunk). This server, in the order of
/// `vanilla-feature-order`, differs in 85 to 239, and in none in the order a run of Vanilla had.
const MAX_FEATURES_BELOW: u32 = 500;
/// What the features of the area place below Y 0 (and every `*_ore`, `sculk*`). A difference
/// without one of them is one of the terrain, which no order changes.
const FEATURE_BLOCKS: [&str; 6] = [
    "andesite",
    "diorite",
    "glow_lichen",
    "granite",
    "gravel",
    "tuff",
];

#[test]
#[ignore = "needs SOULSHALE_DATAFIX_REFERENCE (scripts/reference-worlds.sh)"]
fn old_chunks_of_1_12_2_survive_the_server() {
    release("1.12.2");
}

#[test]
#[ignore = "needs SOULSHALE_DATAFIX_REFERENCE (scripts/reference-worlds.sh)"]
fn old_chunks_of_1_16_5_survive_the_server() {
    release("1.16.5");
}

#[test]
#[ignore = "needs SOULSHALE_DATAFIX_REFERENCE (scripts/reference-worlds.sh)"]
fn old_chunks_of_1_17_1_survive_the_server() {
    release("1.17.1");
}

/// The three ways an old world comes to the server, each compared with Vanilla.
fn release(version: &str) {
    let references = std::env::var_os("SOULSHALE_DATAFIX_REFERENCE")
        .expect("SOULSHALE_DATAFIX_REFERENCE: make the worlds with scripts/reference-worlds.sh");
    let reference = std::env::split_paths(&references)
        .find(|p| p.file_name().is_some_and(|n| n == version))
        .unwrap_or_else(|| panic!("no {version} in SOULSHALE_DATAFIX_REFERENCE"));
    let before = World::read(&reference.join("run/world"));
    let vanilla = World::read(&reference.join("loaded/world"));
    let gaps = known_gaps();
    let mut failures = Vec::new();
    for (name, source, own_format) in [
        ("upgraded by Soulshale", "original", false),
        ("upgraded by Vanilla", "run/world", false),
        ("upgraded by Vanilla, own format", "run/world", true),
    ] {
        let mut found = Vec::new();
        let dir = reference.join("server").join(name.replace([' ', ','], "-"));
        let _ = std::fs::remove_dir_all(&dir);
        copy_dir(&reference.join(source), &dir.join("world"));
        // The old release kept the area loaded: its chunks would tick before the game is frozen.
        for place in ["", "DIM-1", "DIM1"] {
            let _ = std::fs::remove_file(dir.join("world").join(place).join("data/chunks.dat"));
        }
        std::fs::write(
            dir.join("server.properties"),
            format!(
                "online-mode=false\nserver-ip=127.0.0.1\nserver-port={}\nlevel-name=world\n\
                 view-distance=2\nsimulation-distance=2\nmax-tick-time=-1\n\
                 pause-when-empty-seconds=-1\n",
                free_port()
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("soulshale.toml"),
            "[performance.chunks]\nvanilla-feature-order = true\n",
        )
        .unwrap();
        if own_format {
            soulshale(&dir, &["convert", "--to", "soulshale"]);
        }
        let first = load_and_save(&dir, 1, own_format);
        compare(&before, &vanilla, &first, &mut found);
        let second = load_and_save(&dir, 2, own_format);
        for (at, chunk) in &first.chunks {
            if second.chunks.get(at) != Some(chunk) {
                found.push(format!("{at:?}: changed by the restart"));
            }
        }
        for (uuid, (at, entity)) in &first.entities {
            match second.entities.get(uuid) {
                None => found.push(format!("{at:?}: lost by the restart: {}", entity.text)),
                Some((_, e)) if e.text != entity.text || e.attributes != entity.attributes => {
                    found.push(format!(
                        "{at:?}: changed by the restart: {} {:?}, before {} {:?}",
                        e.text, e.attributes, entity.text, entity.attributes
                    ));
                }
                Some(_) => {}
            }
        }
        found.retain(|line| {
            let known = |(r, path): &(String, String)| matches(r, version) && matches(path, line);
            !gaps.iter().any(known)
        });
        if found.is_empty() {
            std::fs::remove_dir_all(&dir).unwrap();
        } else {
            let file = dir.join("diff.txt");
            std::fs::write(&file, found.join("\n")).unwrap();
            let shown = found.len().min(10);
            failures.push(format!(
                "{version} {name}: {} differences, see {}:\n  {}",
                found.len(),
                file.display(),
                found[..shown].join("\n  ")
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Release and difference (`*` matches any text) of every entry of `world-upgrade.toml`.
fn known_gaps() -> Vec<(String, String)> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../soulshale-test/scenarios/divergences/world-upgrade.toml");
    let table: toml::Table = toml::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let gaps = table["gap"].as_array().unwrap().iter();
    let field = |gap: &toml::Value, key| gap[key].as_str().unwrap().to_owned();
    gaps.map(|gap| (field(gap, "release"), field(gap, "path")))
        .collect()
}

fn matches(pattern: &str, text: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == text,
        Some((start, rest)) => text.strip_prefix(start).is_some_and(|text| {
            rest.is_empty()
                || (0..=text.len()).any(|i| text.is_char_boundary(i) && matches(rest, &text[i..]))
        }),
    }
}

/// What `ours` lost or changed: `before` is the world as it came, `vanilla` what Vanilla made of it.
fn compare(before: &World, vanilla: &World, ours: &World, found: &mut Vec<String>) {
    let (mut old_overworld, mut below, mut different_below) = (0, 0_u32, 0_u32);
    for (at, old) in &before.chunks {
        let Some(theirs) = vanilla.chunks.get(at) else {
            found.push(format!("{at:?}: not in Vanilla's world"));
            continue;
        };
        let Some(chunk) = ours.chunks.get(at) else {
            found.push(format!("{at:?}: lost"));
            continue;
        };
        if chunk.status != theirs.status {
            found.push(format!("{at:?}: {} not {}", chunk.status, theirs.status));
        }
        if chunk.unjoined {
            found.push(format!(
                "{at:?}: saved before its UpgradeData was worked out"
            ));
        }
        if at.0 == "overworld" && old.without_depth {
            old_overworld += 1;
        } else if old.status != "minecraft:full" {
            // The old release had not finished it: its features come from this run.
            continue;
        }
        let sections: BTreeSet<i32> = chunk
            .blocks
            .keys()
            .chain(theirs.blocks.keys())
            .copied()
            .collect();
        for y in sections {
            for i in 0..4096 {
                let (a, b) = (chunk.block(y, i), theirs.block(y, i));
                if y < 0 {
                    below += 1;
                    different_below += u32::from(a != b);
                }
                if a != b && (y >= 0 || !(of_feature(a) || of_feature(b))) {
                    let i = i32::try_from(i).unwrap();
                    found.push(format!(
                        "{at:?} at {} {} {}: {a}, Vanilla has {b}",
                        i & 15,
                        y * 16 + (i >> 8),
                        i >> 4 & 15
                    ));
                }
            }
        }
        for (pos, value) in chunk.block_entities.iter().filter(|(p, _)| p[1] >= 0) {
            match theirs.block_entities.get(pos) {
                None => found.push(format!("{at:?} {pos:?}: only here {value}")),
                Some(v) if v != value => {
                    found.push(format!("{at:?} {pos:?}: {value}, Vanilla has {v}"));
                }
                Some(_) => {}
            }
        }
        for (pos, value) in theirs.block_entities.iter().filter(|(p, _)| p[1] >= 0) {
            if !chunk.block_entities.contains_key(pos) {
                found.push(format!("{at:?} {pos:?}: lost {value}"));
            }
        }
    }
    if old_overworld != AREA.len() * AREA.len() {
        found.push(format!(
            "only {old_overworld} old overworld chunks: the test checks too little"
        ));
    }
    eprintln!("{different_below} of {below} blocks below Y 0 differ from Vanilla");
    if different_below > MAX_FEATURES_BELOW {
        found.push(format!(
            "depth: {different_below} blocks differ, more than {MAX_FEATURES_BELOW}"
        ));
    }
    for (uuid, (at, entity)) in &before.entities {
        if !in_area(at.1) {
            continue;
        }
        let Some((_, a)) = ours.entities.get(uuid) else {
            found.push(format!("{at:?}: lost the entity {}", entity.text));
            continue;
        };
        let Some((_, b)) = vanilla.entities.get(uuid) else {
            continue;
        };
        if a.text != b.text {
            let (a, b) = (&a.text, &b.text);
            found.push(format!("{at:?}: the entity {a}, Vanilla has {b}"));
        }
        for name in a.attributes.keys().chain(b.attributes.keys()) {
            let (x, y) = (a.attribute(name), b.attribute(name));
            if x != y {
                let kind = &a.kind;
                found.push(format!(
                    "{at:?}: {name} of the {kind} {uuid:032x}: {x}, Vanilla has {y}"
                ));
            }
        }
    }
    found.extend(ours.twice.iter().map(|e| format!("twice: {e}")));
}

fn of_feature(state: &str) -> bool {
    let name = state.split(',').next().unwrap_or(state);
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    name.ends_with("_ore") || name.starts_with("sculk") || FEATURE_BLOCKS.contains(&name)
}

fn in_area(pos: ChunkPos) -> bool {
    AREA.contains(&pos.x) && AREA.contains(&pos.z)
}

/// The value as text with the keys of every compound in order.
fn text(value: &Compound) -> String {
    soulshale_nbt::snbt::to_string(&sorted(&Tag::Compound(value.clone())))
}

fn sorted(tag: &Tag) -> Tag {
    match tag {
        Tag::Compound(c) => {
            let entries: BTreeMap<&str, &Tag> = c.iter().collect();
            // A text component of only a text is the same as that text.
            if let (1, Some(text @ Tag::String(_))) = (entries.len(), entries.get("text")) {
                return (*text).clone();
            }
            let mut out = Compound::new();
            for (name, value) in entries {
                out.insert(name, sorted(value));
            }
            Tag::Compound(out)
        }
        Tag::List(l) => Tag::List(List(l.0.iter().map(sorted).collect())),
        other => other.clone(),
    }
}

struct Entity {
    kind: String,
    text: String,
    /// The saved attributes by name, each as `base modifiers`.
    attributes: BTreeMap<String, String>,
}

impl Entity {
    fn read(entity: &Compound) -> Self {
        let string = |c: &Compound, key| c.get(key).and_then(Tag::as_str).unwrap().to_owned();
        let attributes = list(entity, "attributes")
            .iter()
            .filter_map(Tag::as_compound)
            .map(|a| {
                let modifiers = Tag::List(List(list(a, "modifiers").to_vec()));
                let modifiers = soulshale_nbt::snbt::to_string(&sorted(&modifiers));
                let base = a.get("base").and_then(Tag::as_f64).unwrap();
                (string(a, "id"), format!("{base} {modifiers}"))
            })
            .collect();
        Entity {
            kind: string(entity, "id"),
            text: entity_text(entity),
            attributes,
        }
    }

    /// Which attributes at their default are saved depends on what the server asked the entity
    /// for, so a missing one is the default of the entity's type.
    fn attribute(&self, name: &str) -> String {
        self.attributes.get(name).cloned().unwrap_or_else(|| {
            let id = ATTRIBUTES.iter().position(|a| a.name == name).unwrap();
            let of_type = EntityTypeId::by_name(&self.kind).unwrap().info().attributes;
            let own = of_type.iter().find(|(a, _)| usize::from(*a) == id);
            format!("{} []", own.map_or(ATTRIBUTES[id].default, |(_, v)| *v))
        })
    }
}

/// An entity as text without its attributes and what no player can lose: `Dimension`, `Block` and
/// `LeftOwner` are left over from the old format, the others are counters and defaults a server
/// writes when it saves an entity that never ticked.
fn entity_text(entity: &Compound) -> String {
    fn plain(entity: &Compound) -> Compound {
        let mut out = entity.clone();
        for key in [
            "Dimension",
            "Block",
            "LeftOwner",
            "inBlockState",
            "Air",
            "Fire",
            "fall_distance",
            "anger_end_time",
            "attributes",
            "Passengers",
        ] {
            out.remove(key);
        }
        let riders: Vec<Tag> = list(entity, "Passengers")
            .iter()
            .filter_map(Tag::as_compound)
            .map(|c| Tag::Compound(plain(c)))
            .collect();
        if !riders.is_empty() {
            out.insert("Passengers", Tag::List(List(riders)));
        }
        out
    }
    text(&plain(entity))
}

/// The dimension's name and the chunk.
type At = (&'static str, ChunkPos);

/// The chunks of the area and all entities of a stopped world in Vanilla's format.
struct World {
    chunks: BTreeMap<At, Chunk>,
    entities: BTreeMap<u128, (At, Entity)>,
    twice: Vec<String>,
}

#[derive(PartialEq)]
struct Chunk {
    status: String,
    /// An overworld chunk from before 1.18 that has no depth below Y 0 yet.
    without_depth: bool,
    /// Its fences, panes and chests still wait to be joined.
    unjoined: bool,
    /// The block states of every section that is not all air.
    blocks: BTreeMap<i32, Section>,
    block_entities: BTreeMap<[i64; 3], String>,
}

/// The block states of a section, each as `name,property=value,…`.
struct Section {
    palette: Vec<String>,
    states: Vec<u16>,
}

impl Section {
    fn state(&self, index: usize) -> &str {
        &self.palette[usize::from(self.states[index])]
    }
}

impl PartialEq for Section {
    fn eq(&self, other: &Self) -> bool {
        (0..4096).all(|i| self.state(i) == other.state(i))
    }
}

impl Chunk {
    fn block(&self, section: i32, index: usize) -> &str {
        self.blocks
            .get(&section)
            .map_or("minecraft:air", |s| s.state(index))
    }

    fn read(root: &Compound) -> Self {
        let blocks = list(root, "sections")
            .iter()
            .filter_map(|s| {
                let s = s.as_compound()?;
                let states = block_states(s.get("block_states")?.as_compound()?);
                let y = i32::try_from(s.get("Y")?.as_i64()?).ok()?;
                (0..4096)
                    .any(|i| states.state(i) != "minecraft:air")
                    .then_some((y, states))
            })
            .collect();
        let block_entities = list(root, "block_entities")
            .iter()
            .filter_map(Tag::as_compound)
            .map(|e| {
                let mut e = e.clone();
                e.remove("keepPacked");
                let at = ["x", "y", "z"].map(|k| e.get(k).and_then(Tag::as_i64).unwrap());
                (at, text(&e))
            })
            .collect();
        Chunk {
            status: any(root, ["status", "Status"])
                .and_then(Tag::as_str)
                .unwrap_or("")
                .to_owned(),
            without_depth: any(root, ["retrogen", "below_zero_retrogen"]).is_some(),
            unjoined: root.get("UpgradeData").is_some(),
            blocks,
            block_entities,
        }
    }
}

impl World {
    fn read(world: &Path) -> Self {
        let mut out = World {
            chunks: BTreeMap::new(),
            entities: BTreeMap::new(),
            twice: Vec::new(),
        };
        for dimension in DIMENSIONS {
            let dir = world.join("dimensions/minecraft").join(dimension);
            for (pos, root) in records(&dir.join("region")) {
                out.add_entities((dimension, pos), list(&root, "entities"));
                if in_area(pos) {
                    out.chunks.insert((dimension, pos), Chunk::read(&root));
                }
            }
            for (pos, root) in records(&dir.join("entities")) {
                out.add_entities((dimension, pos), list(&root, "Entities"));
            }
        }
        out
    }

    fn add_entities(&mut self, at: At, entities: &[Tag]) {
        for entity in entities.iter().filter_map(Tag::as_compound) {
            let uuid = entity.get("UUID").and_then(Tag::as_uuid).unwrap();
            if self
                .entities
                .insert(uuid, (at, Entity::read(entity)))
                .is_some()
            {
                self.twice.push(text(entity));
            }
            self.add_entities(at, list(entity, "Passengers"));
        }
    }
}

fn any<'a>(c: &'a Compound, keys: [&str; 2]) -> Option<&'a Tag> {
    keys.iter().find_map(|k| c.get(k))
}

fn list<'a>(c: &'a Compound, key: &str) -> &'a [Tag] {
    match c.get(key) {
        Some(Tag::List(list)) => &list.0,
        _ => &[],
    }
}

fn block_states(states: &Compound) -> Section {
    let palette: Vec<String> = list(states, "palette")
        .iter()
        .map(|entry| {
            // An entry of a list of mixed types is wrapped into a compound with an empty name.
            let entry = entry.as_compound().and_then(|c| c.get("")).unwrap_or(entry);
            let Some(c) = entry.as_compound() else {
                return entry.as_str().unwrap().to_owned();
            };
            let mut name = any(c, ["id", "Name"])
                .and_then(Tag::as_str)
                .unwrap()
                .to_owned();
            if let Some(Tag::Compound(p)) = any(c, ["properties", "Properties"]) {
                let sorted: BTreeMap<&str, &Tag> = p.iter().collect();
                for (key, value) in sorted {
                    name.extend([",", key, "=", value.as_str().unwrap()]);
                }
            }
            name
        })
        .collect();
    let Some(Tag::LongArray(data)) = states.get("data") else {
        return Section {
            palette,
            states: vec![0; 4096],
        };
    };
    let bits = (palette.len() - 1).bit_width();
    let bits = bits.max(4) as usize;
    let per_long = 64 / bits;
    let states = (0..4096)
        .map(|i| {
            let long = data[i / per_long].cast_unsigned() >> (i % per_long * bits);
            u16::try_from(long & ((1 << bits) - 1)).unwrap()
        })
        .collect();
    Section { palette, states }
}

fn records(dir: &Path) -> Vec<(ChunkPos, Compound)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for path in entries.flatten().map(|e| e.path()) {
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let [_, x, z, "mca"] = name.split('.').collect::<Vec<_>>()[..] else {
            continue;
        };
        let region = (x.parse().unwrap(), z.parse().unwrap());
        let Some(mut file) = RegionFile::open_read_only(&path).unwrap() else {
            continue;
        };
        for slot in 0..1024 {
            let pos = soulshale_storage::region::chunk_at(region, slot);
            if let Some((compression, data)) = file.read(pos).unwrap() {
                let bytes = compression.decompress(&data).unwrap();
                let root =
                    soulshale_nbt::read::read_named(&mut bytes.as_slice(), &mut Budget::file())
                        .unwrap();
                out.push((pos, root));
            }
        }
    }
    out
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn free_port() -> u16 {
    let socket = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    socket.local_addr().unwrap().port()
}

fn command(dir: &Path) -> Command {
    let mut command = Command::new(BINARY);
    command
        .current_dir(dir)
        .env("SOULSHALE_EULA", "true")
        .env("SOULSHALE_PLUGINS__OPENBUKKIT__AUTO_SETUP", "false");
    command
}

/// Runs a subcommand of the server to its end.
fn soulshale(dir: &Path, args: &[&str]) {
    let out = command(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?} in {}: {}{}",
        dir.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Starts the server, loads the old chunks without a tick, saves, stops and reads the world.
fn load_and_save(dir: &Path, run: u32, own_format: bool) -> World {
    let mut server = Server::start(dir, run);
    server.wait_for("Done (");
    server.send("tick freeze");
    let (from, to) = (AREA.start * 16, AREA.end * 16 - 1);
    let mut left = Vec::new();
    for dimension in DIMENSIONS {
        server.send(&format!(
            "execute in minecraft:{dimension} run forceload add {from} {from} {to} {to}"
        ));
        for x in FULL {
            for z in FULL {
                // Only entity ticking chunks are `loaded`, and a block of a chunk that is not full
                // is an error.
                let what = if in_area(ChunkPos::new(x, z)) {
                    ("loaded", "")
                } else {
                    ("block", " minecraft:air")
                };
                left.push(format!(
                    "execute in minecraft:{dimension} if {} {} 64 {}{}",
                    what.0,
                    x * 16,
                    z * 16,
                    what.1
                ));
            }
        }
    }
    // Each question is asked until its chunk is there.
    let until = Instant::now() + Duration::from_secs(300);
    loop {
        for question in &left {
            server.send(question);
        }
        left.retain(|question| {
            let answer = server.wait_for_any(&["Test ", "That position is not loaded"]);
            let failed = question.contains(" if loaded ") && answer.contains("failed");
            failed || answer.contains("not loaded")
        });
        if left.is_empty() {
            break;
        }
        assert!(
            Instant::now() < until,
            "{}: not loaded: {left:?}",
            dir.display()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // What waited for the last of them is worked out in the next ticks; an answer after a pause
    // comes from a later tick.
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(100));
        server.send("execute in minecraft:overworld if loaded 0 64 0");
        server.wait_for("Test ");
    }
    for dimension in DIMENSIONS {
        server.send(&format!(
            "execute in minecraft:{dimension} run forceload remove all"
        ));
    }
    server.send("save-all flush");
    server.wait_for("Saved the game");
    server.stop();
    if !own_format {
        return World::read(&dir.join("world"));
    }
    let export = dir.join(format!("export{run}"));
    soulshale(dir, &["export", export.to_str().unwrap()]);
    World::read(&export.join("world"))
}

struct Server {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
    log: PathBuf,
}

impl Server {
    fn start(dir: &Path, run: u32) -> Self {
        let log = dir.join(format!("run{run}.log"));
        // Without a terminal the log lines go to the standard error.
        let mut child = command(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stderr.take().unwrap());
        let mut copy = std::fs::File::create(&log).unwrap();
        let (send, lines) = channel();
        soulshale_platform::thread::named("server-output".to_owned())
            .spawn(move || {
                for line in output.lines().map_while(Result::ok) {
                    let _ = writeln!(copy, "{line}");
                    let _ = send.send(line);
                }
            })
            .unwrap();
        Server {
            child,
            input,
            lines,
            log,
        }
    }

    fn send(&mut self, command: &str) {
        writeln!(self.input, "{command}").unwrap();
    }

    /// The next line of the console that holds `text`.
    fn wait_for(&mut self, text: &str) -> String {
        self.wait_for_any(&[text])
    }

    /// The next line of the console that holds one of `texts`.
    fn wait_for_any(&mut self, texts: &[&str]) -> String {
        let until = Instant::now() + Duration::from_secs(600);
        loop {
            match self
                .lines
                .recv_timeout(until.saturating_duration_since(Instant::now()))
            {
                Ok(line) if line.contains("ERROR") => panic!("{}: {line}", self.log.display()),
                Ok(line) if texts.iter().any(|t| line.contains(t)) => return line,
                Ok(_) => {}
                Err(e) => {
                    let why = match e {
                        RecvTimeoutError::Timeout => "in time",
                        RecvTimeoutError::Disconnected => "before its end",
                    };
                    panic!("{}: no {texts:?} {why}", self.log.display());
                }
            }
        }
    }

    fn stop(mut self) {
        self.send("stop");
        let status = self.child.wait().unwrap();
        assert!(status.success(), "{}: {status}", self.log.display());
        for line in &self.lines {
            assert!(!line.contains("ERROR"), "{}: {line}", self.log.display());
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
