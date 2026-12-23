//! Entities of the world a plugin call runs on: where they are, spawning (`/summon`), removing,
//! teleporting (`/tp`), box queries, NBT (`/data`) and effects (`/effect`).

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use super::ReadWorld;
use super::entities::PersistentData;

use soulshale_abi::{entities::effect_flag, status};
use soulshale_data::entity::EntityTypeId;
use soulshale_data::registry::qualify;
use soulshale_game::effect::{EffectInstance, MobEffect};
use soulshale_game::entities::PERSISTENT_DATA;
use soulshale_game::survival::RespawnConfig;
use soulshale_nbt::Compound;
use soulshale_plugin_host::Location;
use soulshale_plugin_host::api::Error;
use soulshale_world::entity::EntityFlags;

use super::PluginWorld;
use super::player_props::{any_entity, env, position, server_source};
use soulshale_command_exec::exec;

type Result<T> = std::result::Result<T, i32>;

pub(super) fn entity_location(w: &impl ReadWorld, entity: u128) -> Result<Location> {
    let entities = w.entities()?;
    let e = entities
        .store
        .get(any_entity(entities, entity)?)
        .ok_or(status::NOT_FOUND)?;
    let pos = w.held(entity).map_or_else(|| e.pos(), |h| h.pos);
    let rot = e.rot();
    Ok(Location {
        world: w.world_id(),
        pos: [pos.x, pos.y, pos.z],
        yaw: rot.y_rot,
        pitch: rot.x_rot,
    })
}

pub(super) fn entity_velocity(w: &impl ReadWorld, entity: u128) -> Result<[f64; 3]> {
    let entities = w.entities()?;
    let e = entities
        .store
        .get(any_entity(entities, entity)?)
        .ok_or(status::NOT_FOUND)?;
    let v = w.held(entity).map_or_else(|| e.velocity(), |h| h.velocity);
    Ok([v.x, v.y, v.z])
}

pub(super) fn entity_type(w: &impl ReadWorld, entity: u128) -> Result<String> {
    let entities = w.entities()?;
    let e = entities
        .store
        .get(any_entity(entities, entity)?)
        .ok_or(status::NOT_FOUND)?;
    Ok(e.kind().name().to_owned())
}

/// `Entity.teleport`: within this world at once, with the packet's relative bits `relatives`,
/// off its vehicle unless `keep_vehicle`;
/// players to another world between ticks, as `/tp` moves targets of another world (like
/// through a portal).
pub(super) fn teleport(
    w: &mut PluginWorld<'_>,
    entity: u128,
    to: Location,
    (relatives, keep_vehicle): (i32, bool),
) -> Result<()> {
    let pos = position(to.pos)?;
    if !to.yaw.is_finite() || !to.pitch.is_finite() || !exec::in_spawnable_bounds(pos) {
        return Err(status::INVALID_ARGUMENT);
    }
    let world = w.0.id();
    let id = any_entity(w.0.entities(), entity)?;
    let target =
        soulshale_command_exec::local_target(w.0.entities(), world, id).ok_or(status::NOT_FOUND)?;
    if to.world == u32::from(world.0) {
        let level = w.0.level_mut();
        let moved = if target.is_player() {
            exec::teleport_local_player(level, id, pos, to.yaw, to.pitch, relatives, keep_vehicle)
        } else {
            exec::teleport_entity(level, id, pos, to.yaw, to.pitch, relatives, keep_vehicle)
        };
        return moved.then_some(()).ok_or(status::ERROR);
    }
    let destination = exec::plugin_world(&w.1.parts(), to.world).ok_or(status::INVALID_ARGUMENT)?;
    if !target.is_player() {
        return Err(status::UNSUPPORTED);
    }
    exec::move_to_world(
        &w.1.parts(),
        w.0.frame(),
        &target,
        destination,
        pos,
        Some((to.yaw, to.pitch)),
        Some(soulshale_abi::events::teleport_cause::PLUGIN),
    );
    Ok(())
}

/// `setDeltaMovement` with `hurtMarked`: the tracker sends the motion to everyone, the entity
/// itself too.
pub(super) fn set_velocity(w: &mut PluginWorld<'_>, entity: u128, v: [f64; 3]) -> Result<()> {
    set_entity_velocity(w.0.entities_mut(), entity, v)
}

/// [`set_velocity`] on the live entities an event lends.
pub(super) fn set_entity_velocity(
    entities: &mut soulshale_game::entities::Entities,
    entity: u128,
    v: [f64; 3],
) -> Result<()> {
    let velocity = position(v)?;
    let id = any_entity(entities, entity)?;
    let mut e = entities.store.get_mut(id).ok_or(status::NOT_FOUND)?;
    e.set_velocity(velocity);
    e.set_flags(EntityFlags::HURT_MARKED, true);
    Ok(())
}

/// A plugin's spawn of `kind` with the summon data `nbt`; `finalize` runs `finalizeSpawn` on a
/// mob (a random baby, jockey, equipment and spawn bonus), as `/summon` without data does.
pub(super) fn spawn_entity(
    w: &mut PluginWorld<'_>,
    kind: &str,
    pos: [f64; 3],
    nbt: &Compound,
    finalize: bool,
) -> std::result::Result<u128, Error> {
    let pos = position(pos)?;
    let source = server_source(w, pos);
    let parts = w.1.parts();
    soulshale_command_exec::summon_for(
        &mut env(w, &parts),
        &source,
        &qualify(kind),
        pos,
        nbt,
        finalize,
        soulshale_abi::events::spawn_reason::PLUGIN,
    )
    .map(|target| target.uuid)
    .map_err(|e| spawn_error(&e, "the entity could not be spawned"))
}

/// The answer to a plugin whose spawn failed: apart from one a listener cancelled, for `why`.
pub(super) fn spawn_error(e: &soulshale_command::CommandError, why: &'static str) -> Error {
    if e.key == soulshale_command_exec::SPAWN_CANCELLED {
        Error::cancelled("a listener cancelled the spawn")
    } else {
        Error::invalid(why)
    }
}

/// `Entity.discard`; players cannot be removed.
pub(super) fn remove_entity(level: &mut soulshale_game::level::Level, entity: u128) -> Result<()> {
    let id = any_entity(&level.entities, entity)?;
    level
        .remove_by_plugin(id)
        .then_some(())
        .ok_or(status::INVALID_ARGUMENT)
}

/// [`remove_entity`] in an event that lends the world's entities and the blocks of `level`.
pub(super) fn remove_in_event(
    entities: &mut soulshale_game::entities::Entities,
    level: Option<&soulshale_game::level::Level>,
    entity: u128,
) -> Result<()> {
    let id = any_entity(entities, entity)?;
    entities
        .remove_by_plugin_in(level, id)
        .then_some(())
        .ok_or(status::INVALID_ARGUMENT)
}

/// What a query reports of an entity.
fn entity_info(e: soulshale_world::entity::EntityRef<'_>) -> EntityInfo {
    let (pos, rot) = (e.pos(), e.rot());
    EntityInfo {
        uuid: e.uuid(),
        pos: [pos.x, pos.y, pos.z],
        yaw: rot.y_rot,
        pitch: rot.x_rot,
        kind: u32::from(e.kind().0),
    }
}

/// Every entity of the world in row order (`getAllEntities`), of type `kind` if given;
/// nothing for an unknown type. Of entities sharing a UUID only the one the UUID index
/// holds, as Paper's entity lookup keeps only that one.
pub(super) fn all_entities(
    entities: &soulshale_game::entities::Entities,
    kind: Option<&str>,
    found: &mut dyn FnMut(EntityInfo),
) {
    let kind = match kind {
        Some(name) => match EntityTypeId::by_name(name) {
            Some(kind) => Some(kind),
            None => return,
        },
        None => None,
    };
    let store = &entities.store;
    for id in store.ids() {
        if let Some(e) = store.get(id)
            && kind.is_none_or(|k| e.kind() == k)
            && store.by_uuid(e.uuid()) == Some(id)
            && !entities.unadded.contains(&id)
        {
            found(entity_info(e));
        }
    }
}

/// The entities whose bounding box intersects the box from `min` to `max`, in section order.
pub(super) fn entities_in_box(
    entities: &soulshale_game::entities::Entities,
    min: [f64; 3],
    max: [f64; 3],
    kind: Option<&str>,
    found: &mut dyn FnMut(EntityInfo),
) {
    let kind = match kind {
        Some(name) => match EntityTypeId::by_name(name) {
            Some(kind) => Some(kind),
            None => return,
        },
        None => None,
    };
    let store = &entities.store;
    let area = soulshale_base::Aabb::new(min[0], min[1], min[2], max[0], max[1], max[2]);
    store.for_each_in(&area, false, |id| {
        if !store.detached(id)
            && !entities.unadded.contains(&id)
            && let Some(e) = store.get(id)
            && kind.is_none_or(|k| e.kind() == k)
        {
            found(entity_info(e));
        }
    });
}

/// The entities whose position lies within `radius` of `center`, nearest first, through the
/// section index; nothing for an unknown type or a radius that is no distance.
pub(super) fn entities_near(
    entities: &soulshale_game::entities::Entities,
    center: [f64; 3],
    radius: f64,
    kind: Option<&str>,
) -> Vec<u128> {
    let Ok(center) = position(center) else {
        return Vec::new();
    };
    if !radius.is_finite() || radius < 0.0 {
        return Vec::new();
    }
    let kind = match kind {
        Some(name) => match EntityTypeId::by_name(name) {
            Some(kind) => Some(kind),
            None => return Vec::new(),
        },
        None => None,
    };
    let store = &entities.store;
    let area = soulshale_base::Aabb::new(
        center.x - radius,
        center.y - radius,
        center.z - radius,
        center.x + radius,
        center.y + radius,
        center.z + radius,
    );
    let mut found = Vec::new();
    store.for_each_in(&area, false, |id| {
        if !store.detached(id)
            && !entities.unadded.contains(&id)
            && let Some(e) = store.get(id)
            && kind.is_none_or(|k| e.kind() == k)
        {
            let distance = e.pos().distance_to_sqr(center);
            if distance <= radius * radius {
                found.push((distance, e.uuid()));
            }
        }
    });
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().map(|(_, uuid)| uuid).collect()
}

fn plugin_data(world: &impl PersistentData, uuid: u128, nbt: &mut Compound) -> Result<()> {
    use soulshale_nbt::Tag;
    if let Some(data) = world.persistent(uuid).map_err(|e| e.code)? {
        nbt.insert(PERSISTENT_DATA, data.clone());
    }
    if let Some(Tag::List(passengers)) = nbt.get_mut("Passengers") {
        for tag in &mut passengers.0 {
            let Tag::Compound(rider) = tag else {
                return Err(status::INVALID_ARGUMENT);
            };
            let uuid = rider.get_uuid("UUID").ok_or(status::NOT_FOUND)?;
            plugin_data(world, uuid, rider)?;
        }
    }
    Ok(())
}

pub(super) fn entity_nbt(w: &(impl ReadWorld + PersistentData), entity: u128) -> Result<Compound> {
    let entities = w.entities()?;
    let id = any_entity(entities, entity)?;
    let mut nbt =
        soulshale_command_exec::entity_nbt(crate::game_data_of(w).as_deref(), entities, id)
            .ok_or(status::NOT_FOUND)?;
    if let Some(foreign) = entities.foreign_data(id) {
        nbt.insert_all(foreign);
    }
    if let Some(lent) = w.lent_attributes(entity) {
        lent.survival.save(&mut nbt);
    }
    plugin_data(w, entity, &mut nbt)?;
    if let Some(global) = w.global() {
        soulshale_command_exec::command_state::WaypointIcon::save_into(
            &global.parts(),
            entity,
            &mut nbt,
        );
        // Paper's player data (`ServerPlayer.saveWithoutId`): the dimension and data version.
        if entities.player(id).is_some()
            && let Ok(world) = u16::try_from(w.world_id())
        {
            let dimension = global
                .parts()
                .world
                .dimensions
                .name_or_overworld(soulshale_server_state::WorldId(world));
            nbt.insert(
                "Dimension",
                soulshale_nbt::Tag::String(dimension.to_owned()),
            );
            nbt.insert(
                "DataVersion",
                soulshale_nbt::Tag::Int(soulshale_data::version::DATA_VERSION),
            );
        }
    }
    Ok(nbt)
}

/// `/data merge entity`; players refuse it as in Vanilla.
pub(super) fn merge_entity_nbt(
    w: &mut PluginWorld<'_>,
    entity: u128,
    nbt: &Compound,
) -> Result<()> {
    let seeds = crate::seeds_of(&*w);
    let w_data = crate::game_data_of(&*w);
    let entities = w.0.entities_mut();
    let id = any_entity(entities, entity)?;
    if entities.player(id).is_some() {
        return merge_player_data(entities, id, nbt);
    }
    merge_nbt_into(entities, id, &seeds, w_data.as_deref(), nbt)
}

/// [`merge_entity_nbt`] of the entity `id`, not a player.
pub(super) fn merge_nbt_into(
    entities: &mut soulshale_game::entities::Entities,
    id: soulshale_world::entity::EntityId,
    seeds: &soulshale_game::seeds::Seeds,
    data: Option<&soulshale_gamedata::GameData>,
    nbt: &Compound,
) -> Result<()> {
    if empties_item(entities, id, nbt) {
        return Ok(());
    }
    let old = soulshale_command_exec::entity_nbt(data, entities, id).ok_or(status::NOT_FOUND)?;
    let mut merged = old.clone();
    merged.merge(nbt);
    if merged == old {
        return Ok(());
    }
    let unsaved = super::vehicle_props::Unsaved::of(entities, id, nbt);
    soulshale_command_exec::apply_entity_nbt(seeds, data, entities, id, &merged)
        .map_err(|_| status::INVALID_ARGUMENT)?;
    unsaved.restore(entities, id, &merged);
    if nbt.get("ConversionTime").is_some() {
        soulshale_game::mob::cure_effects(data, entities, id);
    }
    // Keys Vanilla never reads (`Paper.…`, `Bukkit.…`) stay on the entity, each as it was given.
    for (key, value) in nbt.iter() {
        if soulshale_game::entities::foreign_entity_key(key) {
            entities.set_foreign_key(id, key, Some(value.clone()));
        }
    }
    Ok(())
}

/// `Entity.load` of a plugin's whole data for a live entity (not a player): the entity keeps its
/// UUID and riders, a position outside Vanilla's limits is clamped to them.
pub(super) fn load_entity_nbt(
    seeds: &soulshale_game::seeds::Seeds,
    data: Option<&soulshale_gamedata::GameData>,
    entities: &mut soulshale_game::entities::Entities,
    entity: u128,
    nbt: &Compound,
) -> Result<()> {
    let id = any_entity(entities, entity)?;
    let kind = entities.store.get(id).ok_or(status::NOT_FOUND)?.kind();
    let named = nbt.get("id").and_then(soulshale_nbt::Tag::as_str);
    if named.is_some_and(|n| soulshale_data::entity::EntityTypeId::by_name(n) != Some(kind)) {
        return Err(status::INVALID_ARGUMENT);
    }
    let clamped = soulshale_game::mob::nbt_vec3(nbt.get("Pos")).map(|p| {
        // `Entity.load`: 30000512 blocks sideways, 20 million up and down.
        let (side, up) = (3.000_051_2e7, 2.0e7);
        [
            p.x.clamp(-side, side),
            p.y.clamp(-up, up),
            p.z.clamp(-side, side),
        ]
    });
    let mut nbt = nbt.clone();
    if let Some(pos) = clamped {
        let list = pos.map(soulshale_nbt::Tag::Double).into();
        nbt.insert("Pos", soulshale_nbt::Tag::List(soulshale_nbt::List(list)));
    }
    soulshale_command_exec::apply_entity_nbt(seeds, data, entities, id, &nbt)
        .map_err(|_| status::INVALID_ARGUMENT)
}

/// Paper's `Item.setItemStack` with no item (`ItemEntity.setItem(EMPTY)`), an `Item` that is an
/// empty compound: the item entity keeps no stack and goes with its next tick, where a load
/// without an item would discard it at once. Whether it was such an item entity.
pub(super) fn empties_item(
    entities: &mut soulshale_game::entities::Entities,
    id: soulshale_world::entity::EntityId,
    nbt: &Compound,
) -> bool {
    let empty = nbt.len() == 1
        && matches!(nbt.get("Item"), Some(soulshale_nbt::Tag::Compound(c)) if c.is_empty());
    let Some(item) = entities.item_mut(id).filter(|_| empty) else {
        return false;
    };
    *item.stack = soulshale_game::item::ItemStack::EMPTY;
    if let Some(mut e) = entities.store.get_mut(id) {
        e.mark_data_dirty();
    }
    true
}

pub(super) fn respawn_config(tag: &soulshale_nbt::Tag) -> Result<Option<RespawnConfig>> {
    let soulshale_nbt::Tag::Compound(data) = tag else {
        return Err(status::INVALID_ARGUMENT);
    };
    if data.is_empty() {
        return Ok(None);
    }
    RespawnConfig::load(data)
        .map(Some)
        .ok_or(status::INVALID_ARGUMENT)
}

/// A player's data is not merged (as `/data` refuses players), but plugins set the fields Paper
/// sets on players: its `Tags` as `/tag` changes them (a plugin's `addScoreboardTag`),
/// `HasVisualFire` and its `respawn` point (an empty compound clears it); any other key is
/// `INVALID_ARGUMENT`.
fn merge_player_data(
    entities: &mut soulshale_game::entities::Entities,
    id: soulshale_world::entity::EntityId,
    nbt: &Compound,
) -> Result<()> {
    use soulshale_nbt::Tag;
    let fire = match nbt.get("HasVisualFire") {
        Some(t) => Some(t.as_bool().ok_or(status::INVALID_ARGUMENT)?),
        None => None,
    };
    let tags = match nbt.get("Tags") {
        Some(Tag::List(list)) => Some(list),
        Some(_) => return Err(status::INVALID_ARGUMENT),
        None => None,
    };
    let respawn = nbt.get("respawn").map(respawn_config).transpose()?;
    let known = [fire.is_some(), tags.is_some(), respawn.is_some()];
    if nbt.len() != known.iter().filter(|k| **k).count() {
        return Err(status::INVALID_ARGUMENT);
    }
    if let Some(on) = fire {
        let mut e = entities.store.get_mut(id).ok_or(status::NOT_FOUND)?;
        if e.as_ref().flags().contains(EntityFlags::VISUAL_FIRE) != on {
            e.set_flags(EntityFlags::VISUAL_FIRE, on);
            e.mark_data_dirty();
        }
    }
    if let Some(respawn) = respawn {
        entities
            .player_mut(id)
            .ok_or(status::NOT_FOUND)?
            .survival
            .respawn = respawn;
    }
    if let Some(list) = tags {
        set_tags(entities, id, list)?;
    }
    Ok(())
}

/// An entity's tags as `/tag` changes them: the stale ones go, the wanted ones come.
pub(super) fn set_tags(
    entities: &mut soulshale_game::entities::Entities,
    id: soulshale_world::entity::EntityId,
    list: &soulshale_nbt::List,
) -> Result<()> {
    let wanted = list
        .0
        .iter()
        .map(|t| {
            t.as_str()
                .map(str::to_owned)
                .ok_or(status::INVALID_ARGUMENT)
        })
        .collect::<Result<Vec<_>>>()?;
    let stale: Vec<String> = entities
        .tags_of(id)
        .iter()
        .filter(|t| !wanted.contains(t))
        .cloned()
        .collect();
    for tag in &stale {
        entities.remove_tag(id, tag);
    }
    for tag in &wanted {
        entities.add_tag(id, tag);
    }
    Ok(())
}

/// A `minecraft:mob_effect` by id.
fn mob_effect(name: &str) -> Result<MobEffect> {
    soulshale_data::registry::MOB_EFFECT
        .id(name)
        .and_then(|id| MobEffect::from_id(i32::from(id)))
        .ok_or(status::INVALID_ARGUMENT)
}

pub(super) fn effect_instance(
    effect: &str,
    duration: i32,
    amplifier: i32,
    flags: u32,
) -> Result<EffectInstance> {
    use soulshale_game::effect::instance::INFINITE;
    let known = effect_flag::AMBIENT | effect_flag::HIDE_PARTICLES | effect_flag::HIDE_ICON;
    if (duration <= 0 && duration != INFINITE)
        || !(0..=255).contains(&amplifier)
        || flags & !known != 0
    {
        return Err(status::INVALID_ARGUMENT);
    }
    let effect = mob_effect(effect)?;
    Ok(EffectInstance::with_flags(
        effect,
        duration,
        amplifier,
        flags & effect_flag::AMBIENT != 0,
        flags & effect_flag::HIDE_PARTICLES == 0,
        flags & effect_flag::HIDE_ICON == 0,
    ))
}

/// `/effect give`: `INVALID_ARGUMENT` for an entity that cannot have the effect. A weaker
/// effect than the one it has changes nothing, as in Vanilla.
pub(super) fn effect_target(
    entities: &soulshale_game::entities::Entities,
    data: Option<&soulshale_gamedata::GameData>,
    entity: u128,
    instance: &EffectInstance,
) -> Result<soulshale_world::entity::EntityId> {
    let id = any_entity(entities, entity)?;
    let kind = entities.store.get(id).ok_or(status::NOT_FOUND)?.kind();
    if entities.effects(id).is_none()
        || !soulshale_game::effect::can_be_affected(data, kind, instance.effect)
        || soulshale_game::effect::refuses_all_effects(kind)
    {
        return Err(status::INVALID_ARGUMENT);
    }
    Ok(id)
}

/// `/effect clear`: one effect or all of them; removing what the entity does not have is no
/// error.
pub(super) fn remove_effect(
    effects: &mut soulshale_game::effect::ActiveEffects,
    effect: Option<&str>,
) -> Result<()> {
    let only = effect.map(mob_effect).transpose()?;
    match only {
        Some(effect) => effects.remove(effect),
        None => effects.clear(),
    };
    Ok(())
}

/// An entity as a box query reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EntityInfo {
    /// Its UUID.
    pub uuid: u128,
    /// Its position.
    pub pos: [f64; 3],
    /// Yaw in degrees.
    pub yaw: f32,
    /// Pitch in degrees.
    pub pitch: f32,
    /// The numeric id of its type.
    pub kind: u32,
}
