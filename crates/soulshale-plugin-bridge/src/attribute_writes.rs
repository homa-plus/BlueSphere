//! Writing attributes: base values, modifiers and instances of an entity in its level, or of the
//! acting player while its survival data is lent out.

use soulshale_abi::status;
use soulshale_game::effect::Operation;
use soulshale_game::entities::Entities;

use super::ReadWorld;
use super::entity_props::{attribute_named, attribute_of, lent_kind};
use super::player_props::any_entity;

type Result<T> = std::result::Result<T, i32>;

/// `/attribute ... base set`; a base outside the attribute's range is `INVALID_ARGUMENT`.
pub(super) fn set_attribute_base(
    entities: &mut Entities,
    entity: u128,
    name: &str,
    value: f64,
) -> Result<()> {
    let id = any_entity(entities, entity)?;
    let a = attribute_of(entities, id, name, false)?;
    // `setBaseValue` keeps any value (the attribute's value is clamped to its range); one that
    // is not finite is stored clamped, so the entity's saved data stays a number.
    let value = if value.is_finite() {
        value
    } else {
        a.sanitize(value)
    };
    soulshale_game::effect::attribute_map::set_base(entities, id, a, value, false)
        .map_err(|_| status::INVALID_ARGUMENT)
}

/// `AttributeMap.getInstance` of an attribute the entity's type has (`NOT_FOUND` for one it
/// does not have): its instance is saved from now on.
pub(super) fn touch_attribute(entities: &mut Entities, entity: u128, name: &str) -> Result<()> {
    let id = any_entity(entities, entity)?;
    let a = attribute_named(name)?;
    soulshale_game::effect::attribute_map::touch(entities, id, a).map_err(|e| match e {
        soulshale_game::effect::attribute_map::AttributeError::NoAttribute => status::NOT_FOUND,
        _ => status::INVALID_ARGUMENT,
    })
}

/// What to do with an attribute's modifier.
#[derive(Clone, Copy)]
pub(super) enum ModifierChange {
    /// `addPermanentModifier`.
    Add(f64, Operation),
    /// `addTransientModifier`: never saved.
    AddTransient(f64, Operation),
    Remove,
}

/// `/attribute ... modifier add` (`INVALID_ARGUMENT` when the id is already there) and
/// `... modifier remove` (`NOT_FOUND` when it is not); the value and the trackers follow
/// with the entity's next effect sync.
pub(super) fn attribute_modifier(
    entities: &mut Entities,
    entity: u128,
    name: &str,
    modifier: &str,
    change: ModifierChange,
) -> Result<()> {
    use soulshale_game::effect::attribute_map as map;
    let id = any_entity(entities, entity)?;
    let a = attribute_of(entities, id, name, false)?;
    match change {
        ModifierChange::Add(amount, operation) => {
            map::add_modifier(entities, id, a, modifier, amount, operation, false)
                .map_err(|_| status::INVALID_ARGUMENT)
        }
        ModifierChange::AddTransient(amount, operation) => {
            map::add_transient_modifier(entities, id, a, modifier, amount, operation)
                .map_err(|_| status::INVALID_ARGUMENT)
        }
        ModifierChange::Remove => {
            map::remove_modifier(entities, id, a, modifier, false).map_err(|_| status::NOT_FOUND)
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum AttributeWrite<'a> {
    Touch,
    Base(f64),
    Modifier(&'a str, ModifierChange),
}

pub(super) fn write_lent_attribute(
    w: &mut super::LevelView<'_>,
    entity: u128,
    name: &str,
    write: AttributeWrite<'_>,
) -> soulshale_plugin_host::api::Result<()> {
    use soulshale_plugin_host::api::Error;
    if w.lent_play(entity).is_none() {
        let entities = w.event_entities()?;
        return match write {
            AttributeWrite::Touch => touch_attribute(entities, entity, name),
            AttributeWrite::Base(value) => set_attribute_base(entities, entity, name, value),
            AttributeWrite::Modifier(id, change) => {
                attribute_modifier(entities, entity, name, id, change)
            }
        }
        .map_err(Error::code);
    }
    let mut done = Err(Error::wrong_owner());
    w.acting_player(entity)?
        .with_survival(&mut |entities, survival| {
            done = write_attribute(entities, survival, entity, name, write);
        });
    done
}

/// [`write_lent_attribute`] on the survival data of the acting player.
fn write_attribute(
    entities: &Entities,
    survival: &mut soulshale_game::survival::Survival,
    entity: u128,
    name: &str,
    write: AttributeWrite<'_>,
) -> soulshale_plugin_host::api::Result<()> {
    use soulshale_game::effect::attribute_map as map;
    use soulshale_plugin_host::api::Error;
    let id = any_entity(entities, entity).map_err(Error::code)?;
    let kind = lent_kind(entities, id).map_err(Error::code)?;
    let attribute = attribute_named(name).map_err(Error::code)?;
    let has = map::has_attribute(kind, attribute);
    match write {
        AttributeWrite::Touch => {
            if !has {
                return if map::registered(entities, id, attribute) {
                    Ok(())
                } else {
                    Err(Error::code(status::NOT_FOUND))
                };
            }
            let base = survival
                .effects
                .modifiers
                .base(attribute)
                .unwrap_or_else(|| attribute.base_of(kind));
            survival.attributes.entry(attribute, base);
            Ok(())
        }
        AttributeWrite::Base(value) => {
            if !has && !map::registered(entities, id, attribute) {
                return Err(Error::code(status::INVALID_ARGUMENT));
            }
            let value = if value.is_finite() {
                value
            } else {
                attribute.sanitize(value)
            };
            map::lent_base(survival, kind, attribute, value);
            Ok(())
        }
        AttributeWrite::Modifier(modifier, change) => {
            if !has && !map::registered(entities, id, attribute) {
                return Err(Error::code(status::INVALID_ARGUMENT));
            }
            let (change, transient) = match change {
                ModifierChange::Add(amount, operation) => (Some((amount, operation)), false),
                ModifierChange::AddTransient(amount, operation) => {
                    (Some((amount, operation)), true)
                }
                ModifierChange::Remove => (None, false),
            };
            let done = map::lent_modifier(survival, kind, attribute, modifier, change, transient);
            done.map_err(|e| {
                Error::code(match e {
                    map::AttributeError::NoModifier => status::NOT_FOUND,
                    _ => status::INVALID_ARGUMENT,
                })
            })
        }
    }
}
