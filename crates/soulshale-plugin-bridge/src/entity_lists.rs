//! Many entities with their whole data in one call: `read_box`, `spawn_list` and `remove_list` of
//! `soulshale.entities`. A list is `{DataVersion, entities: [...]}`, its entities as a chunk saves
//! them.
//!
//! Spawn and removal events run plugin code between two entities of a list, so nothing found before
//! an event is used after it without looking it up again.

use std::collections::{BTreeSet, HashMap};

use soulshale_abi::entities::{
    SpawnedEntity, entity_limits, remove_list_flag, spawn_list_flag, spawn_result,
};
use soulshale_abi::{Aabb, BlockPos, Uuid, status};
use soulshale_base::{ChunkPos, Vec3};
use soulshale_data::entity::{EntityTypeId, ids};
use soulshale_data::registry::qualify;
use soulshale_data::version::DATA_VERSION;
use soulshale_game::entities::Entities;
use soulshale_game::level::{Level, Listed};
use soulshale_game::mob::nbt_vec3;
use soulshale_nbt::read::MAX_DEPTH;
use soulshale_nbt::{Budget, Compound, List, Tag, TagType};
use soulshale_plugin_host::api::{Error, Result};
use soulshale_world::entity::EntityId;

use super::{PluginWorld, ReadWorld, entities};

const MAX_ENTITIES: usize = entity_limits::MAX_LIST_ENTITIES as usize;
const MAX_BYTES: usize = entity_limits::MAX_LIST_BYTES as usize;
/// The levels an entity may take: the root compound and the list are around it.
const ENTITY_DEPTH: u32 = MAX_DEPTH - 2;

fn limit(message: &'static str) -> Error {
    Error::new(status::LIMIT, message)
}

fn too_many() -> Error {
    limit("the list has too many entities")
}

fn too_large() -> Error {
    limit("the list is larger than 16 MiB")
}

/// Refuses flags outside `known`.
fn check_flags(flags: u32, known: u32) -> Result<()> {
    if flags & !known == 0 {
        Ok(())
    } else {
        Err(Error::invalid("unknown flags"))
    }
}

/// Whether the entities of the chunk at `pos` can be read and added to.
fn is_loaded(level: &Level, pos: ChunkPos) -> bool {
    level.chunks.is_accessible(pos) && level.entities_loaded(pos)
}

fn chunk_of(pos: Vec3) -> ChunkPos {
    soulshale_base::BlockPos::containing(pos.x, pos.y, pos.z).chunk()
}

/// The chunks that hold positions from `min` up to `max` (excluded) on one axis.
fn chunks_between(min: f64, max: f64) -> std::ops::Range<i32> {
    let chunk = soulshale_base::jcast::d2i;
    if min < max {
        chunk((min / 16.0).floor())..chunk((max / 16.0).ceil())
    } else {
        0..0
    }
}

/// `entities.read_box`.
pub(super) fn read_box(w: &PluginWorld<'_>, area: Aabb, max: u32) -> Result<Vec<u8>> {
    let (min, end) = entities::checked_box(area)?;
    let level = w.level().map_err(Error::code)?;
    let entities = ReadWorld::entities(w).map_err(Error::code)?;
    for x in chunks_between(min[0], end[0]) {
        for z in chunks_between(min[2], end[2]) {
            if !is_loaded(level, ChunkPos::new(x, z)) {
                return Err(Error::new(
                    status::NOT_LOADED,
                    format!("the chunk {x} {z} or its entities are not loaded"),
                ));
            }
        }
    }
    let max = usize::try_from(max).unwrap_or(MAX_ENTITIES);
    let mut writer = ListWriter::new()?;
    let mut count = 0;
    for root in roots_in(entities, min, end) {
        if stacked_too_high(entities, root) {
            return Err(limit("entities are stacked too high for a list"));
        }
        let Some(nbt) = level.save_with_passengers(root) else {
            continue;
        };
        count += count_of(&nbt);
        if count > max.min(MAX_ENTITIES) {
            return Err(limit("the box has more entities than asked for"));
        }
        writer.push(nbt)?;
    }
    Ok(writer.finish())
}

/// The entities that ride nothing and whose position lies in the box, in section order.
fn roots_in(entities: &Entities, min: [f64; 3], max: [f64; 3]) -> Vec<EntityId> {
    let store = &entities.store;
    // A bounding box without a size that lies on the border touches no box: search a bit wider.
    let area = soulshale_base::Aabb::new(
        min[0] - 1.0,
        min[1] - 1.0,
        min[2] - 1.0,
        max[0] + 1.0,
        max[1] + 1.0,
        max[2] + 1.0,
    );
    let mut roots = Vec::new();
    store.for_each_non_player_in(&area, |id| {
        let inside = store.get(id).is_some_and(|e| {
            let pos = e.pos();
            [pos.x, pos.y, pos.z]
                .iter()
                .zip(min.iter().zip(&max))
                .all(|(p, (min, max))| p >= min && p < max)
        });
        if inside
            && !store.detached(id)
            && !entities.unadded.contains(&id)
            && entities.vehicle_of(id).is_none()
        {
            roots.push(id);
        }
    });
    roots
}

/// Whether more entities ride on top of each other than a list can be nested: every rider is a
/// compound in a list.
fn stacked_too_high(entities: &Entities, root: EntityId) -> bool {
    let mut storey = vec![root];
    for _ in 0..=ENTITY_DEPTH / 2 {
        let riders = |&id: &EntityId| entities.passengers_of(id);
        storey = storey.iter().flat_map(riders).copied().collect();
        if storey.is_empty() {
            return false;
        }
    }
    true
}

/// How many entities the data of one holds with its passengers.
fn count_of(entity: &Compound) -> usize {
    let passengers = match entity.get("Passengers") {
        Some(Tag::List(List(passengers))) => passengers.as_slice(),
        _ => &[],
    };
    let riders = passengers.iter().filter_map(Tag::as_compound);
    1 + riders.map(count_of).sum::<usize>()
}

/// Whether `tag` is nested deeper than `left` levels.
fn deeper_than(tag: &Tag, left: u32) -> bool {
    match tag {
        Tag::Compound(c) => left == 0 || c.iter().any(|(_, inner)| deeper_than(inner, left - 1)),
        Tag::List(l) => left == 0 || l.0.iter().any(|inner| deeper_than(inner, left - 1)),
        _ => false,
    }
}

/// Writes a list entity by entity, so that it is never there a second time as tags.
struct ListWriter {
    out: Vec<u8>,
    /// Where the length of the list stands.
    len_at: usize,
    len: i32,
}

impl ListWriter {
    fn new() -> Result<ListWriter> {
        // The root compound with its empty name.
        let mut out = vec![TagType::Compound.id(), 0, 0];
        let name = |ty: TagType, name: &str, out: &mut Vec<u8>| {
            out.push(ty.id());
            soulshale_nbt::write::write_string(name, out).map_err(unwritable)
        };
        name(TagType::Int, "DataVersion", &mut out)?;
        out.extend_from_slice(&DATA_VERSION.to_be_bytes());
        name(TagType::List, "entities", &mut out)?;
        out.push(TagType::Compound.id());
        let len_at = out.len();
        out.extend_from_slice(&[0; 4]);
        Ok(ListWriter {
            out,
            len_at,
            len: 0,
        })
    }

    fn push(&mut self, entity: Compound) -> Result<()> {
        let entity = Tag::Compound(entity);
        if deeper_than(&entity, ENTITY_DEPTH) {
            return Err(limit("the data of an entity is nested too deep"));
        }
        soulshale_nbt::write::write_payload(&entity, &mut self.out).map_err(unwritable)?;
        self.len += 1;
        // One byte more ends the root.
        if self.out.len() >= MAX_BYTES {
            return Err(too_large());
        }
        Ok(())
    }

    fn finish(mut self) -> Vec<u8> {
        if let Some(len) = self.out.get_mut(self.len_at..self.len_at + 4) {
            len.copy_from_slice(&self.len.to_be_bytes());
        }
        self.out.push(TagType::End.id());
        self.out
    }
}

#[allow(clippy::needless_pass_by_value, reason = "a function for `map_err`")]
fn unwritable(e: soulshale_nbt::Error) -> Error {
    Error::new(status::ERROR, format!("the data of an entity: {e}"))
}

/// An entity of a list, without its passengers.
pub(super) struct Entry {
    /// The position of its lowest vehicle in the list.
    number: u32,
    /// The index of its vehicle among the entities, which is lower than its own.
    vehicle: Option<usize>,
    kind: String,
    pub(super) nbt: Compound,
}

/// The entities of a list in its order, each before its passengers. The passengers are taken out of
/// their vehicle, so that no level holds a copy of the levels above it.
pub(super) fn parse(list: &[u8]) -> Result<Vec<Entry>> {
    if list.len() > MAX_BYTES {
        return Err(too_large());
    }
    let mut budget = Budget::new(u64::from(entity_limits::MAX_LIST_MEMORY), MAX_DEPTH);
    let mut root =
        soulshale_nbt::read::read_named(&mut &*list, &mut budget).map_err(|e| match e {
            soulshale_nbt::Error::BudgetExceeded => limit("the list takes too much memory"),
            soulshale_nbt::Error::DepthExceeded => limit("the list is nested too deep"),
            e => Error::invalid(format!("NBT: {e}")),
        })?;
    if let Some(version) = root.get("DataVersion")
        && version.as_i64() != Some(i64::from(DATA_VERSION))
    {
        return Err(Error::invalid(
            "the list has another data version than the server",
        ));
    }
    let Some(Tag::List(List(list))) = root.remove("entities") else {
        return Err(Error::invalid("the list has no `entities`"));
    };
    if list.len() > MAX_ENTITIES {
        return Err(too_many());
    }
    let mut entities: Vec<Entry> = Vec::with_capacity(list.len());
    // What rides the entities so far, the next one last.
    let mut waiting = Vec::new();
    for (entry, tag) in (0..).zip(list) {
        waiting.push((None, tag));
        while let Some((vehicle, tag)) = waiting.pop() {
            let Tag::Compound(mut nbt) = tag else {
                return Err(Error::invalid(format!("entry {entry} is no compound")));
            };
            // Of two values of one name only the last counts, also once that is taken out: else
            // the first `Passengers` would come unchecked.
            nbt.settle();
            let Some(kind) = nbt.get("id").and_then(Tag::as_str) else {
                return Err(Error::invalid(format!(
                    "entry {entry}: an entity without `id`"
                )));
            };
            let kind = qualify(kind).into_owned();
            if vehicle.is_none() && nbt_vec3(nbt.get("Pos")).is_none() {
                return Err(Error::invalid(format!("entry {entry} has no `Pos`")));
            }
            let index = entities.len();
            if let Some(Tag::List(List(passengers))) = nbt.remove("Passengers") {
                waiting.extend(passengers.into_iter().rev().map(|tag| (Some(index), tag)));
            }
            if index + waiting.len() >= MAX_ENTITIES {
                return Err(too_many());
            }
            entities.push(Entry {
                number: entry,
                vehicle,
                kind,
                nbt,
            });
        }
    }
    Ok(entities)
}

/// Moves what of an entity's data names its place: `Pos`, the block a hanging entity or cushion is
/// attached to and the knot of its leash.
fn shift(nbt: &mut Compound, by: BlockPos) {
    if let Some(p) = nbt_vec3(nbt.get("Pos")) {
        let moved = [
            p.x + f64::from(by.x),
            p.y + f64::from(by.y),
            p.z + f64::from(by.z),
        ];
        nbt.insert("Pos", List(moved.map(Tag::Double).into()));
    }
    for key in ["block_pos", "leash"] {
        if let Some([x, y, z]) = nbt.get(key).and_then(block_of) {
            let moved = vec![
                x.saturating_add(by.x),
                y.saturating_add(by.y),
                z.saturating_add(by.z),
            ];
            nbt.insert(key, moved);
        }
    }
}

/// A block position in either form the game reads: three ints as an array or as a list.
fn block_of(tag: &Tag) -> Option<[i32; 3]> {
    match tag {
        Tag::IntArray(block) => block.as_slice().try_into().ok(),
        Tag::List(List(block)) => {
            let int = |tag: &Tag| tag.as_i64().and_then(|n| i32::try_from(n).ok());
            match block.as_slice() {
                [x, y, z] => Some([int(x)?, int(y)?, int(z)?]),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Gives every entity a new UUID. A leash to another one of the list holds on to its copy, any
/// other leash to an entity goes: what it names is not theirs.
fn rename(entities: &mut [Entry], mut new: impl FnMut() -> u128) {
    let mut copies = HashMap::with_capacity(entities.len());
    for e in &mut *entities {
        let copy = new();
        if let Some(old) = e.nbt.get_uuid("UUID") {
            copies.entry(old).or_insert(copy);
        }
        e.nbt.insert("UUID", Tag::uuid(copy));
    }
    for e in entities {
        let Some(Tag::Compound(leash)) = e.nbt.get_mut("leash") else {
            continue;
        };
        match leash.get_uuid("UUID").and_then(|old| copies.get(&old)) {
            Some(&copy) => leash.insert("UUID", Tag::uuid(copy)),
            None => {
                e.nbt.remove("leash");
            }
        }
    }
}

/// `entities.spawn_list`.
pub(super) fn spawn_list(
    w: &mut PluginWorld<'_>,
    list: &[u8],
    offset: BlockPos,
    flags: u32,
    out: &mut dyn FnMut(&SpawnedEntity),
) -> Result<()> {
    check_flags(flags, spawn_list_flag::KEEP_UUIDS)?;
    let mut entities = parse(list)?;
    let seeds = crate::seeds_of(&*w);
    let new = || soulshale_game::seeds::new_uuid(&seeds);
    if flags & spawn_list_flag::KEEP_UUIDS == 0 {
        rename(&mut entities, new);
    } else {
        for e in &mut entities {
            if e.nbt.get_uuid("UUID").is_none() {
                e.nbt.insert("UUID", Tag::uuid(new()));
            }
        }
    }
    let mut spawned: Vec<(SpawnedEntity, Option<EntityId>)> = Vec::with_capacity(entities.len());
    // Who carries someone, by the place in the list.
    let mut vehicles = BTreeSet::new();
    for mut e in entities {
        shift(&mut e.nbt, offset);
        let uuid = e.nbt.get_uuid("UUID").unwrap_or_default();
        let entry = e.number;
        let vehicle = e.vehicle.and_then(|v| spawned.get(v));
        vehicles.extend(e.vehicle);
        let became = match vehicle {
            None => spawn_one(w, e, uuid, None),
            Some((_, Some(vehicle))) => spawn_one(w, e, uuid, Some(*vehicle)),
            Some((vehicle, None)) => Err(vehicle.result),
        };
        let (result, id) = match became {
            Ok(id) => (spawn_result::SPAWNED, Some(id)),
            Err(result) => (result, None),
        };
        let uuid = Uuid::from_u128(uuid);
        spawned.push((
            SpawnedEntity {
                entry,
                result,
                uuid,
            },
            id,
        ));
    }
    let vehicles = vehicles.into_iter().filter_map(|v| spawned.get(v)?.1);
    let dimension = w.0.dimension().to_owned();
    let (level, frame) = w.0.level_and_frame();
    frame.with_entities(level, &dimension, |_, ents, env, _| {
        for vehicle in vehicles {
            soulshale_game::riding::send_passengers(ents, env, vehicle);
        }
    });
    for (entity, _) in &spawned {
        out(entity);
    }
    Ok(())
}

/// Spawns an entity of a list and lets it ride `vehicle`; a code of [`spawn_result`] when it is not
/// spawned.
fn spawn_one(
    w: &mut PluginWorld<'_>,
    e: Entry,
    uuid: u128,
    vehicle: Option<EntityId>,
) -> std::result::Result<EntityId, u32> {
    let Entry { kind, mut nbt, .. } = e;
    let level = w.0.level_mut();
    let own = nbt_vec3(nbt.get("Pos"));
    let pos = if let Some(vehicle) = vehicle {
        // A handler of its spawn or of another passenger's may have removed it.
        let store = &level.entities.store;
        let at = store.get(vehicle).filter(|_| !store.detached(vehicle));
        let at = at.ok_or(spawn_result::REFUSED)?.pos();
        own.filter(|&p| in_bounds(p) && is_loaded(level, chunk_of(p)))
            .unwrap_or(at)
    } else {
        own.ok_or(spawn_result::REFUSED)?
    };
    let known = EntityTypeId::by_name(&kind).filter(|k| k.info().summonable && *k != ids::PLAYER);
    let path = kind.strip_prefix("minecraft:").unwrap_or(&kind);
    let peaceful = level.values.difficulty() == soulshale_game::survival::Difficulty::Peaceful;
    if known.is_none()
        || !in_bounds(pos)
        || peaceful && !soulshale_game::mob::allowed_in_peaceful(path)
    {
        return Err(spawn_result::REFUSED);
    }
    if level.entities.store.by_uuid(uuid).is_some() {
        return Err(spawn_result::EXISTS);
    }
    if !is_loaded(level, chunk_of(pos)) {
        return Err(spawn_result::NOT_LOADED);
    }
    if own != Some(pos) {
        nbt.insert("Pos", List([pos.x, pos.y, pos.z].map(Tag::Double).into()));
    }
    let team = nbt.get("Team").cloned();
    let reason = soulshale_abi::events::spawn_reason::PLUGIN;
    let id = match level.add_listed(nbt, reason) {
        Listed::Added(id) => id,
        Listed::Cancelled => return Err(spawn_result::CANCELLED),
        Listed::Refused => return Err(spawn_result::REFUSED),
    };
    if let Some(team) = team {
        let data = Compound::new().with("Team", team);
        soulshale_command_exec::data::join_team(&w.1.parts(), uuid, &data);
    }
    if let Some(vehicle) = vehicle {
        // The handlers of its spawn may have removed the vehicle: it stays without one then.
        w.0.level_mut().seat_listed(id, vehicle);
    }
    Ok(id)
}

fn in_bounds(pos: Vec3) -> bool {
    pos.x.is_finite()
        && pos.y.is_finite()
        && pos.z.is_finite()
        && soulshale_command_exec::exec::in_spawnable_bounds(pos)
}

/// `entities.remove_list`.
pub(super) fn remove_list(w: &mut PluginWorld<'_>, entities: &[Uuid], flags: u32) -> Result<u32> {
    check_flags(flags, remove_list_flag::DISCARD_CONTENTS)?;
    if entities.len() > MAX_ENTITIES {
        return Err(too_many());
    }
    let level = w.0.level_mut();
    if flags & remove_list_flag::DISCARD_CONTENTS != 0 {
        // All before the first removal: a handler of it may remove another one of the list, which
        // then would drop what the caller already has.
        for uuid in entities {
            if let Some(id) = level.entities.store.by_uuid(uuid.to_u128()) {
                level.entities.discard_contents(id);
            }
        }
    }
    let mut removed = 0;
    for uuid in entities {
        if let Some(id) = level.entities.store.by_uuid(uuid.to_u128()) {
            removed += u32::from(level.remove_by_plugin(id));
        }
    }
    // Their scores and teams go at once: later it would be those of an entity that `spawn_list`
    // brought back with the same UUID.
    soulshale_command_exec::scoreboard::entities_destroyed(&w.1.parts(), w.0.entities_mut());
    Ok(removed)
}
