//! The properties of container vehicles and command block minecarts (entities 1.28): the seed
//! and Paper's records of their loot, and the name of the command block.

use soulshale_abi::entities::{ActionSpec, prop};
use soulshale_abi::{Value, status, value_tag};
use soulshale_game::block::Loot;
use soulshale_game::entities::Entities;
use soulshale_nbt::Compound;
use soulshale_plugin_host::Text;
use soulshale_protocol::text::Component;
use soulshale_world::entity::EntityId;

use super::entity_gaps::{flag, int};
use super::player_props::any_entity;
use super::{PluginWorld, ReadWorld};

type Result<T> = std::result::Result<T, i32>;

/// An integer of any size.
pub(super) fn long(v: &Value) -> Result<i64> {
    (v.tag == value_tag::INT)
        .then_some(v.i)
        .ok_or(status::INVALID_ARGUMENT)
}

/// Sets the seed or the next refill of a container's loot.
pub(super) fn set_loot(loot: &mut Option<Box<Loot>>, seed: bool, v: i64) {
    if loot.is_none() && v == if seed { 0 } else { -1 } {
        return;
    }
    let loot = loot.get_or_insert_default();
    if seed {
        loot.seed = v;
    } else {
        loot.next_refill = v.max(-1);
    }
}

/// One of this module's properties, `None` for the others.
pub(super) fn get(w: &impl ReadWorld, entity: u128, p: u32) -> Option<Result<Value>> {
    let read: fn(&Loot) -> i64 = match p {
        prop::LOOT_SEED => |l| l.seed,
        prop::LOOT_LAST_FILLED => |l| l.last_fill,
        prop::LOOT_NEXT_REFILL => |l| l.next_refill,
        _ => return None,
    };
    Some(w.entities().and_then(|ents| {
        let loot = ents
            .container_loot(any_entity(ents, entity)?)
            .ok_or(status::INVALID_ARGUMENT)?;
        Ok(int(loot.map_or_else(|| read(&Loot::default()), read)))
    }))
}

/// Sets one of this module's properties, `None` for the others.
pub(super) fn set(ents: &mut Entities, entity: u128, p: u32, v: &Value) -> Option<Result<()>> {
    if !matches!(p, prop::LOOT_SEED | prop::LOOT_NEXT_REFILL) {
        return (p == prop::LOOT_LAST_FILLED).then_some(Err(status::INVALID_ARGUMENT));
    }
    Some(long(v).and_then(|v| {
        let id = any_entity(ents, entity)?;
        let loot = ents
            .container_loot_mut(id)
            .ok_or(status::INVALID_ARGUMENT)?;
        set_loot(loot, p == prop::LOOT_SEED, v);
        Ok(())
    }))
}

/// The command block's name of a command block minecart, `INVALID_ARGUMENT` for the others.
fn name_slot(ents: &mut Entities, id: EntityId) -> Option<&mut Option<Component>> {
    ents.minecart_mut(id)
        .filter(|m| m.kind == soulshale_game::minecart::MinecartKind::CommandBlock)
        .map(|m| &mut m.command.custom_name)
}

/// `act_text` of `COMMAND_BLOCK_NAME`.
pub(super) fn command_name(w: &mut PluginWorld<'_>, entity: u128) -> Result<String> {
    let ents = w.0.entities_mut();
    let id = any_entity(ents, entity)?;
    let name = name_slot(ents, id).ok_or(status::INVALID_ARGUMENT)?;
    Ok(name
        .as_ref()
        .map_or_else(String::new, Component::to_json_string))
}

/// `act` of `COMMAND_BLOCK_NAME`.
pub(super) fn set_command_name(
    w: &mut PluginWorld<'_>,
    entity: u128,
    spec: &ActionSpec,
) -> Result<Value> {
    let text = super::combat_props::data(spec)?;
    let name = (!text.is_empty()).then(|| super::component(Text::Json(text)));
    let ents = w.0.entities_mut();
    let id = any_entity(ents, entity)?;
    *name_slot(ents, id).ok_or(status::INVALID_ARGUMENT)? = name;
    Ok(flag(true))
}

/// What a vehicle's data does not say, so a merge into it must not lose it: the seed left of a
/// loot table, and which of the two names of a command block minecart is which (it saves both
/// as `CustomName`).
pub(super) struct Unsaved {
    seed: i64,
    names: Option<CartNames>,
}

/// A command block minecart's own name (encoded) and its command block's.
struct CartNames {
    cart: Option<Box<[u8]>>,
    command: Option<Component>,
}

impl Unsaved {
    /// Of the entity `id` before `nbt` is merged into its data.
    pub(super) fn of(ents: &mut Entities, id: EntityId, nbt: &Compound) -> Unsaved {
        let seed = ents.container_loot(id).flatten().map_or(0, |l| l.seed);
        let command = name_slot(ents, id).map(|n| n.clone());
        let names = command
            .filter(|_| nbt.get("CustomName").is_none())
            .and_then(|command| {
                Some(CartNames {
                    cart: ents.minecart(id)?.custom_name.clone(),
                    command,
                })
            });
        Unsaved { seed, names }
    }

    /// Into the entity `id`, which read `merged`.
    pub(super) fn restore(self, ents: &mut Entities, id: EntityId, merged: &Compound) {
        if self.seed != 0
            && merged.get("LootTableSeed").is_none()
            && let Some(loot) = ents.container_loot_mut(id)
        {
            set_loot(loot, true, self.seed);
        }
        if let Some(names) = self.names
            && let Some(m) = ents.minecart_mut(id)
        {
            m.custom_name = names.cart;
            m.command.custom_name = names.command;
        }
    }
}
