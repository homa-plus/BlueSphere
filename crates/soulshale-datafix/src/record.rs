//! Single records whose data version the caller names: the entry points for data plugins keep in
//! files of their own (schematics, kits, shops, undo history).
//!
//! Such a record may come from a player, so more is checked here than for the server's own
//! files, and for data of every version alike: a plugin sees with current data already what an
//! update would refuse. The fixes are those everything else takes ([`upgrade_entity`],
//! [`upgrade_block_entity`], [`upgrade_item`]).

use std::borrow::Cow;
use std::fmt;
use std::panic::resume_unwind;

use soulshale_data::version::DATA_VERSION;
use soulshale_nbt::read::{Cursor, MAX_DEPTH, read_named};
use soulshale_nbt::write::write_payload;
use soulshale_nbt::{Budget, Compound, Error, Tag, TagType};

use super::{
    Ctx, ensure_namespaced, get_str, is_old, number, pre120, upgrade_block_entity, upgrade_entity,
    upgrade_item, valid_path,
};

/// The largest record in bytes.
pub const MAX_NBT: usize = 1 << 21;
/// What a record may take in memory (estimated like Vanilla's `NbtAccounter`).
const MAX_MEMORY: u64 = 32 << 20;
/// What the copies some fixes leave behind may take on top of it, before the later fixes make
/// more of them. Far above what a game has in the slots they are of.
const MAX_COPIES: u64 = 8 << 20;

/// What a record holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordKind {
    /// An entity with its passengers.
    Entity,
    /// A block entity.
    BlockEntity,
    /// An item stack.
    Item,
}

/// Why a record is not upgraded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordError {
    /// The data version is not between [`pre120::OLDEST`] and the server's.
    Version(i32),
    /// It does not have the form of its kind.
    Invalid(Cow<'static, str>),
    /// It, or what the fixes would make of it, is too large or nested too deep.
    Limit(&'static str),
    /// The system starts no thread for a deep record now; nothing is wrong with the record.
    Thread(String),
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Version(version) => write!(
                f,
                "data version {version} is not between {} and {DATA_VERSION}",
                pre120::OLDEST
            ),
            Self::Invalid(why) => f.write_str(why),
            Self::Limit(what) => f.write_str(what),
            Self::Thread(why) => write!(f, "no thread for a deeply nested record: {why}"),
        }
    }
}

impl std::error::Error for RecordError {}

/// Whether a record of `data_version` can be upgraded: Minecraft 1.12 up to the server's.
pub fn check_version(data_version: i32) -> Result<(), RecordError> {
    if (pre120::OLDEST..=DATA_VERSION).contains(&data_version) {
        Ok(())
    } else {
        Err(RecordError::Version(data_version))
    }
}

/// Upgrades a record of `data_version` (an uncompressed NBT compound with a root name) to this
/// server's version; a record of that version comes back as it is.
///
/// Fits a stack of 128 KiB whatever the record is: a deep one is upgraded on a thread of its own.
pub fn upgrade_record(
    kind: RecordKind,
    data_version: i32,
    nbt: &[u8],
) -> Result<Cow<'_, [u8]>, RecordError> {
    check_version(data_version)?;
    if nbt.len() > MAX_NBT {
        return Err(RecordError::Limit("the record is larger than 2 MiB"));
    }
    if !is_deeper(nbt, SHALLOW) {
        return upgrade(kind, data_version, nbt);
    }
    let thread = soulshale_platform::thread::named("Record upgrade".to_owned());
    std::thread::scope(|scope| {
        let upgraded = thread
            .spawn_scoped(scope, || upgrade(kind, data_version, nbt))
            .map_err(|e| RecordError::Thread(e.to_string()))?;
        upgraded.join().unwrap_or_else(|panic| resume_unwind(panic))
    })
}

/// The levels of NBT up to which a record is upgraded on the caller's stack. Walking a level
/// takes up to 600 bytes of it, and plugins may call from any thread (a C library's may have
/// 128 KiB): the 512 levels a record can have do not fit.
const SHALLOW: u32 = 64;

/// Whether `nbt` has more than `levels` levels.
fn is_deeper(nbt: &[u8], levels: u32) -> bool {
    let mut budget = Budget::new(u64::MAX, levels);
    let mut cursor = Cursor::new(nbt, &mut budget);
    let mut skip = || {
        cursor.named_root()?;
        while let Some((ty, _)) = cursor.entry()? {
            cursor.skip(ty)?;
        }
        Ok(())
    };
    skip() == Err(Error::DepthExceeded)
}

fn upgrade(kind: RecordKind, data_version: i32, nbt: &[u8]) -> Result<Cow<'_, [u8]>, RecordError> {
    let version = i64::from(data_version);
    let mut record = read(nbt)?;
    if get_str(&record, "id").is_none_or(str::is_empty) {
        return Err(RecordError::Invalid("the record has no id".into()));
    }
    // The fix that turns the tag into components passes over a stack without a count.
    if kind == RecordKind::Item
        && Ctx::new(version).runs(3818_5)
        && record.get("Count").and_then(number).is_none()
    {
        return Err(RecordError::Invalid("the item stack has no Count".into()));
    }
    let mut left = MAX_COPIES;
    if !charge_copies(&record, [0; COPIED.len()], &mut left) {
        return Err(RecordError::Limit(
            "the record nests entities and items so that upgrading it takes too much memory",
        ));
    }
    if !is_old(version) {
        return Ok(Cow::Borrowed(nbt));
    }
    let record = match kind {
        RecordKind::Entity => {
            let mut entity = Tag::Compound(record);
            upgrade_entity(&mut entity, version);
            entity
        }
        RecordKind::BlockEntity => {
            upgrade_block_entity(&mut record, version);
            Tag::Compound(record)
        }
        RecordKind::Item => {
            upgrade_item(&mut record, version);
            Tag::Compound(record)
        }
    };
    write(&record).map(Cow::Owned)
}

/// Reads a record within the limits.
fn read(nbt: &[u8]) -> Result<Compound, RecordError> {
    let mut input = nbt;
    let record =
        read_named(&mut input, &mut Budget::new(MAX_MEMORY, MAX_DEPTH)).map_err(|e| match e {
            Error::BudgetExceeded => RecordError::Limit("the record takes too much memory"),
            Error::DepthExceeded => RecordError::Limit("the record is nested too deep"),
            e => RecordError::Invalid(format!("NBT: {e}").into()),
        })?;
    if input.is_empty() {
        Ok(record)
    } else {
        Err(RecordError::Invalid(
            format!("NBT: {}", Error::TrailingBytes).into(),
        ))
    }
}

/// Writes an upgraded record. The fixes add fields, levels and text: what a reader would refuse
/// or lose is refused here.
fn write(record: &Tag) -> Result<Vec<u8>, RecordError> {
    let mut out = vec![TagType::Compound.id(), 0, 0];
    write_payload(record, &mut out).map_err(|e| match e {
        Error::StringTooLong => {
            RecordError::Limit("a text of the upgraded record is longer than NBT can hold")
        }
        _ => RecordError::Limit("a list of the upgraded record is longer than NBT can hold"),
    })?;
    if is_deeper(&out, MAX_DEPTH) {
        return Err(RecordError::Limit("the upgraded record is nested too deep"));
    }
    Ok(out)
}

/// The fields a fix copies into their new place while the old one stays as Vanilla leaves it,
/// grouped by the fix. A walker that also upgrades the old copy stops before that fix, so in
/// what is nested below it the fields of the same group are copied no more, those of the others
/// are: below `n` fields of one group and `m` of another a value ends up `(n + 1) * (m + 1)`
/// times in the result.
const COPIED: [&[&str]; 4] = [
    // `SplashPotionItemFieldRenameFix` (2511).
    &["Potion"],
    // `FixProjectileStoredItem` (3685).
    &["Trident"],
    // `EquipmentFormatFix` (4301), and the names the fields had before.
    &[
        "ArmorItems",
        "HandItems",
        "ArmorItem",
        "DecorItem",
        "SaddleItem",
        "saddle",
        "body_armor_item",
    ],
    // The particle of clouds (3818, 4420) and `SwingAnimationComponentSplitFix` (5007).
    &["Particle", "minecraft:swing_animation"],
];

/// Takes the memory the copies of [`COPIED`] need at most from `left`; `false` if that is not
/// enough. `nested` counts the fields of each group around `record`.
fn charge_copies(record: &Compound, nested: [u64; COPIED.len()], left: &mut u64) -> bool {
    record.iter().all(|(name, value)| {
        let mut nested = nested;
        for (count, fields) in nested.iter_mut().zip(COPIED) {
            if fields.contains(&name) {
                *count = count.saturating_add(1);
            }
        }
        charge(name.len().saturating_add(ENTRY), copies(nested), left)
            && charge_value(value, nested, left)
    })
}

fn charge_value(value: &Tag, nested: [u64; COPIED.len()], left: &mut u64) -> bool {
    let size = match value {
        Tag::Compound(c) => return charge_copies(c, nested, left),
        Tag::List(list) => {
            return charge(
                list.0.len().saturating_mul(size_of::<Tag>()),
                copies(nested),
                left,
            ) && list.0.iter().all(|value| charge_value(value, nested, left));
        }
        // A text may be JSON, which takes far more memory as a component.
        Tag::String(text) => text.len().saturating_mul(16),
        Tag::ByteArray(v) => v.len(),
        Tag::IntArray(v) => v.len().saturating_mul(4),
        Tag::LongArray(v) => v.len().saturating_mul(8),
        _ => 0,
    };
    charge(size, copies(nested), left)
}

/// The memory of a compound's entry besides its name and what its value holds.
const ENTRY: usize = size_of::<(String, Tag)>();

/// How often a value is copied that is nested in so many fields of each group.
fn copies(nested: [u64; COPIED.len()]) -> u64 {
    nested
        .iter()
        .fold(1u64, |all, n| all.saturating_mul(n.saturating_add(1)))
        .saturating_sub(1)
}

fn charge(size: usize, copies: u64, left: &mut u64) -> bool {
    let size = u64::try_from(size).unwrap_or(u64::MAX);
    match left.checked_sub(size.saturating_mul(copies)) {
        Some(rest) => {
            *left = rest;
            true
        }
        None => false,
    }
}

/// `name` with its namespace (`minecraft` without one); `None` if it is no valid identifier.
pub fn qualified_name(name: &str) -> Option<String> {
    let (namespace, path) = name.split_once(':').unwrap_or(("", name));
    let valid = valid_path(path)
        && namespace
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'));
    valid.then(|| ensure_namespaced(name).into_owned())
}

/// The name the biome `name` of `data_version` has now, always with its namespace. One no version
/// renamed keeps its name, also one Vanilla does not know.
pub fn upgrade_biome(data_version: i32, name: &str) -> Result<String, RecordError> {
    check_version(data_version)?;
    let mut biome =
        qualified_name(name).ok_or(RecordError::Invalid("the biome is no valid name".into()))?;
    pre120::biome(&mut biome, i64::from(data_version));
    Ok(biome)
}
