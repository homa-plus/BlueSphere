//! The attribute map of a living entity as `/attribute` and the plugins see it
//! (`LivingEntity.getAttributes()`, `AttributeMap`, `AttributeInstance`).
//!
//! The values stay where the hot paths read them: a mob's `Attrs` (base values in
//! `base_attrs` while modifiers are active), every other base value in the modifiers' own base
//! values ([`Modifiers::set_base`], `None` for nearly every entity), the modifiers in the
//! effects' [`Modifiers`]. The instances a command or plugin touched (`getInstance`) with their
//! base values and permanent modifiers are kept for the save: a mob's in its
//! [`crate::state::entities::EntityExtra::attributes`], a player's in
//! [`crate::survival::player::Survival::attributes`]. Changes are marked dirty and reach the
//! entity's value fields and the clients with its next effect sync.

use crate::hooks::codes::attribute_change;
use soulshale_data::entity::EntityTypeId;
use soulshale_world::entity::EntityId;

use super::Operation;
use super::attribute::{Attribute, Modifier, Modifiers};
use crate::state::Entities;
use crate::state::mob::entity_nbt::NbtAttributes;

/// The most modifiers an entity keeps (SEC: a command loop cannot grow it without bound).
pub const MAX_MODIFIERS: usize = 256;

/// Why an attribute operation failed (`AttributeCommand`'s errors).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttributeError {
    /// `commands.attribute.failed.entity`: no living entity.
    NotLiving,
    /// `commands.attribute.failed.no_attribute`: the type has no such attribute.
    NoAttribute,
    /// `commands.attribute.failed.no_modifier`.
    NoModifier,
    /// `commands.attribute.failed.modifier_already_present`.
    ModifierPresent,
    /// Too many modifiers ([`MAX_MODIFIERS`]) or a plugin cancelled the change.
    Refused,
}

type Result<T> = std::result::Result<T, AttributeError>;

/// The type of a living entity that has `attribute` (`AttributeMap.hasAttribute`).
fn living_with(ents: &Entities, id: EntityId, attribute: Attribute) -> Result<EntityTypeId> {
    let kind = ents.store.get(id).ok_or(AttributeError::NotLiving)?.kind();
    if ents.player(id).is_none() && ents.mob(id).is_none() {
        return Err(AttributeError::NotLiving);
    }
    if has_attribute(kind, attribute) || registered(ents, id, attribute) {
        Ok(kind)
    } else {
        Err(AttributeError::NoAttribute)
    }
}

/// Whether a plugin gave the entity the attribute beyond its type's
/// (`Attributable.registerAttribute`).
pub fn registered(ents: &Entities, id: EntityId, attribute: Attribute) -> bool {
    !ents.kinds.registered_attributes.is_empty()
        && ents
            .kinds_of(id)
            .and_then(|p| p.registered_attributes.get(&id))
            .is_some_and(|list| list.contains(&attribute))
}

/// `Attributable.registerAttribute`: a living entity gets the attribute at its default
/// unless it has it already (not saved).
pub fn register(ents: &mut Entities, id: EntityId, attribute: Attribute) -> Result<()> {
    let kind = ents.store.get(id).ok_or(AttributeError::NotLiving)?.kind();
    if ents.player(id).is_none() && ents.mob(id).is_none() {
        return Err(AttributeError::NotLiving);
    }
    if has_attribute(kind, attribute) || registered(ents, id, attribute) {
        return Ok(());
    }
    if let Some(kinds) = ents.kinds_of_mut(id) {
        kinds
            .registered_attributes
            .entry(id)
            .or_default()
            .push(attribute);
    }
    Ok(())
}

/// `AttributeSupplier.hasAttribute`.
pub fn has_attribute(kind: EntityTypeId, attribute: Attribute) -> bool {
    kind.info()
        .attributes
        .iter()
        .any(|&(a, _)| a == u16::from(attribute.0))
}

/// The modifiers holding the entity's values.
fn modifiers(ents: &Entities, id: EntityId) -> Option<&Modifiers> {
    match ents.mob(id) {
        Some(m) => Some(&m.effects.modifiers),
        None => Some(&ents.player(id)?.survival.effects.modifiers),
    }
}

/// `getAttributeBaseValue`.
pub fn base(ents: &Entities, id: EntityId, attribute: Attribute) -> Result<f64> {
    let kind = living_with(ents, id, attribute)?;
    Ok(base_of(ents, id, kind, attribute))
}

fn base_of(ents: &Entities, id: EntityId, kind: EntityTypeId, attribute: Attribute) -> f64 {
    if let Some(m) = ents.mob(id)
        && let Some(v) = super::living::mob_attribute_base(m, attribute)
    {
        return v;
    }
    modifiers(ents, id)
        .and_then(|m| m.base(attribute))
        .unwrap_or_else(|| attribute.base_of(kind))
}

/// `getAttributeValue`: the base with every modifier (a player's equipment's too).
pub fn value(ents: &Entities, id: EntityId, attribute: Attribute) -> Result<f64> {
    let kind = living_with(ents, id, attribute)?;
    let base = base_of(ents, id, kind, attribute);
    if let Some(m) = ents.mob(id) {
        return Ok(m.effects.modifiers.value(attribute, base));
    }
    let Some(p) = ents.player(id) else {
        return Err(AttributeError::NotLiving);
    };
    let own = &p.survival.effects.modifiers;
    let equipment = &p.survival.equipment_modifiers;
    Ok(player_value(&p.survival, own, equipment, attribute, base))
}

/// The value of a player's attribute: its own modifiers with those of its equipment and its
/// state ([`super::living::state_modifier`]).
fn player_value(
    survival: &crate::survival::Survival,
    own: &Modifiers,
    equipment: &Modifiers,
    attribute: Attribute,
    base: f64,
) -> f64 {
    let Some((id, amount, operation)) = super::living::state_modifier(survival, attribute) else {
        return own.value_with(equipment, attribute, base);
    };
    let mut all = own.clone();
    all.set(attribute, id, amount, operation);
    all.value_with(equipment, attribute, base)
}

/// The modifiers of a player's attribute: its own, its equipment's, its state's.
fn player_modifiers(
    survival: &crate::survival::Survival,
    own: &Modifiers,
    equipment: &Modifiers,
    attribute: Attribute,
) -> Vec<Modifier> {
    let state = super::living::state_modifier(survival, attribute);
    own.of(attribute)
        .filter(|m| state.is_none_or(|(id, ..)| &*m.id != id))
        .chain(equipment.of(attribute))
        .cloned()
        .chain(state.map(|(id, amount, operation)| Modifier {
            attribute,
            id: id.into(),
            amount,
            operation,
        }))
        .collect()
}

/// [`base`] and [`value`] of a player whose data is lent to a hook (the acting player while its
/// own packets are handled, [`crate::hooks::LentAttributes`]).
pub fn lent(
    kind: EntityTypeId,
    lent: &crate::hooks::LentAttributes<'_>,
    attribute: Attribute,
) -> (f64, f64) {
    let base = lent
        .own
        .base(attribute)
        .unwrap_or_else(|| attribute.base_of(kind));
    let value = player_value(lent.survival, lent.own, lent.equipment, attribute, base);
    (base, value)
}

/// [`modifiers_of`] of a player whose data is lent to a hook.
pub fn lent_modifiers(
    lent: &crate::hooks::LentAttributes<'_>,
    attribute: Attribute,
) -> Vec<Modifier> {
    player_modifiers(lent.survival, lent.own, lent.equipment, attribute)
}

/// `AttributeMap.getModifierValue`: the amount of the modifier `modifier`.
pub fn modifier(
    ents: &Entities,
    id: EntityId,
    attribute: Attribute,
    modifier: &str,
) -> Result<f64> {
    modifiers_of(ents, id, attribute)?
        .into_iter()
        .find(|m| &*m.id == modifier)
        .map(|m| m.amount)
        .ok_or(AttributeError::NoModifier)
}

/// `AttributeInstance.getModifiers`: the modifiers of an attribute, the entity's own, then for
/// a player those of its equipment and its state.
pub fn modifiers_of(ents: &Entities, id: EntityId, attribute: Attribute) -> Result<Vec<Modifier>> {
    living_with(ents, id, attribute)?;
    if let Some(p) = ents.player(id) {
        let s = &p.survival;
        let (own, equipment) = (&s.effects.modifiers, &s.equipment_modifiers);
        return Ok(player_modifiers(s, own, equipment, attribute));
    }
    Ok(modifiers(ents, id)
        .map(|m| m.of(attribute).cloned().collect())
        .unwrap_or_default())
}

/// The modifier ids of an attribute (the suggestions of `modifier remove`).
pub fn modifier_ids(ents: &Entities, id: EntityId, attribute: Attribute) -> Vec<String> {
    modifiers_of(ents, id, attribute)
        .map(|all| all.into_iter().map(|m| m.id.into()).collect())
        .unwrap_or_default()
}

/// The plugins' [`crate::hooks::EventKind::EntityAttributeChange`]: whether the change may
/// happen. Without listeners one branch.
fn allowed(
    ents: &Entities,
    id: EntityId,
    attribute: Attribute,
    cause: u32,
    modifier: &str,
    amount: f64,
    operation: Option<Operation>,
) -> bool {
    let Some(hooks) = ents.hooks_for(crate::hooks::EventKind::EntityAttributeChange) else {
        return true;
    };
    let Some(e) = ents.store.get(id) else {
        return true;
    };
    let mut ev = crate::hooks::Event {
        entity: e.uuid(),
        entity_type: e.kind().name().to_owned(),
        key: attribute.name().to_owned(),
        cause,
        text: modifier.to_owned(),
        amount,
        value: operation.map_or(0, |o| o as i64),
        ..crate::hooks::Event::new(crate::hooks::EventKind::EntityAttributeChange)
    };
    hooks.event(crate::hooks::HookWorld::entities(ents), &mut ev);
    !ev.cancelled
}

/// The saved instances of the entity, changed by `f` (`getInstance` creates the instance of
/// `attribute` with its current base value first).
fn with_instances<R>(
    ents: &mut Entities,
    id: EntityId,
    attribute: Attribute,
    base: f64,
    f: impl FnOnce(&mut NbtAttributes) -> R,
) -> R {
    if let Some(p) = ents.player_mut(id) {
        let saved = &mut p.survival.attributes;
        saved.entry(attribute, base);
        return f(saved);
    }
    let mut extra = ents.extra(id).cloned().unwrap_or_default();
    extra.attributes.entry(attribute, base);
    let out = f(&mut extra.attributes);
    ents.set_extra(id, extra);
    out
}

/// `AttributeMap.getInstance` of an attribute the entity's type has: its instance exists from
/// now on (saved), at the current base. Nothing else changes. One a plugin registered exists
/// already and is not saved.
pub fn touch(ents: &mut Entities, id: EntityId, attribute: Attribute) -> Result<()> {
    let kind = ents.store.get(id).ok_or(AttributeError::NotLiving)?.kind();
    if ents.player(id).is_none() && ents.mob(id).is_none() {
        return Err(AttributeError::NotLiving);
    }
    if !has_attribute(kind, attribute) {
        return if registered(ents, id, attribute) {
            Ok(())
        } else {
            Err(AttributeError::NoAttribute)
        };
    }
    let base = base_of(ents, id, kind, attribute);
    with_instances(ents, id, attribute, base, |_| ());
    Ok(())
}

/// Sets the base value where the entity keeps it.
fn store_base(
    ents: &mut Entities,
    id: EntityId,
    kind: EntityTypeId,
    attribute: Attribute,
    value: f64,
) {
    if let Some(m) = ents.mob_mut(id) {
        if !super::living::set_mob_attribute_base(m, attribute, value) {
            set_own_base(&mut m.effects.modifiers, kind, attribute, value);
        }
    } else if let Some(p) = ents.player_mut(id) {
        set_own_base(&mut p.survival.effects.modifiers, kind, attribute, value);
    }
}

/// Set both the live base and its saved instance while the player is out of the store.
pub fn lent_base(
    survival: &mut crate::survival::Survival,
    kind: EntityTypeId,
    attribute: Attribute,
    value: f64,
) {
    set_own_base(&mut survival.effects.modifiers, kind, attribute, value);
    survival.attributes.entry(attribute, value).base = value;
}

fn set_own_base(m: &mut Modifiers, kind: EntityTypeId, attribute: Attribute, value: f64) {
    if value.to_bits() == attribute.base_of(kind).to_bits() {
        m.clear_base(attribute);
        m.touch(attribute);
    } else {
        m.set_base(attribute, value);
    }
}

/// `getInstance(attribute).setBaseValue(value)` (`/attribute ... base set`); `event` fires the
/// plugins' event (commands).
pub fn set_base(
    ents: &mut Entities,
    id: EntityId,
    attribute: Attribute,
    value: f64,
    event: bool,
) -> Result<()> {
    let kind = living_with(ents, id, attribute)?;
    let base = base_of(ents, id, kind, attribute);
    with_instances(ents, id, attribute, base, |_| ());
    if event && !allowed(ents, id, attribute, attribute_change::BASE, "", value, None) {
        return Err(AttributeError::Refused);
    }
    store_base(ents, id, kind, attribute, value);
    with_instances(ents, id, attribute, base, |s| {
        if let Some(e) = s.get_mut(attribute) {
            e.base = value;
        }
    });
    Ok(())
}

/// `AttributeMap.resetBaseValue` (`/attribute ... base reset`): an existing instance gets the
/// type's default base value. Returns the base value after.
pub fn reset_base(
    ents: &mut Entities,
    id: EntityId,
    attribute: Attribute,
    event: bool,
) -> Result<f64> {
    let kind = living_with(ents, id, attribute)?;
    let default = attribute.base_of(kind);
    let has_instance = match ents.player(id) {
        Some(p) => p
            .survival
            .attributes
            .0
            .iter()
            .any(|a| a.attribute == attribute),
        None => ents
            .extra(id)
            .is_some_and(|x| x.attributes.0.iter().any(|a| a.attribute == attribute)),
    };
    if has_instance {
        if event
            && !allowed(
                ents,
                id,
                attribute,
                attribute_change::BASE,
                "",
                default,
                None,
            )
        {
            return Err(AttributeError::Refused);
        }
        store_base(ents, id, kind, attribute, default);
        with_instances(ents, id, attribute, default, |s| {
            if let Some(e) = s.get_mut(attribute) {
                e.base = default;
            }
        });
    }
    Ok(base_of(ents, id, kind, attribute))
}

fn modifiers_mut(ents: &mut Entities, id: EntityId) -> Option<&mut Modifiers> {
    if ents.mob(id).is_some() {
        return ents.mob_mut(id).map(|m| &mut m.effects.modifiers);
    }
    ents.player_mut(id)
        .map(|p| &mut p.survival.effects.modifiers)
}

/// Whether the player's state gives `attribute` the modifier `modifier` now.
fn has_state_modifier(
    survival: &crate::survival::Survival,
    attribute: Attribute,
    modifier: &str,
) -> bool {
    super::living::state_modifier(survival, attribute).is_some_and(|(id, ..)| id == modifier)
}

fn check_add(list: &Modifiers, attribute: Attribute, modifier: &str) -> Result<()> {
    if list.of(attribute).any(|m| &*m.id == modifier) {
        return Err(AttributeError::ModifierPresent);
    }
    if list.iter().count() >= MAX_MODIFIERS {
        return Err(AttributeError::Refused);
    }
    Ok(())
}

/// `AttributeInstance.addModifier` on the modifiers of an entity that is in no level: fails when
/// the id is there already.
pub fn add_to(
    list: &mut Modifiers,
    attribute: Attribute,
    modifier: &str,
    amount: f64,
    operation: Operation,
) -> Result<()> {
    check_add(list, attribute, modifier)?;
    list.set(attribute, modifier, amount, operation);
    Ok(())
}

fn save_modifier(
    saved: &mut NbtAttributes,
    attribute: Attribute,
    base: f64,
    modifier: &str,
    change: Option<(f64, Operation)>,
) {
    let entry = saved.entry(attribute, base);
    entry.modifiers.retain(|m| &*m.id != modifier);
    if let Some((amount, operation)) = change {
        entry.modifiers.push(Modifier {
            attribute,
            id: modifier.into(),
            amount,
            operation,
        });
    }
}

/// Change a modifier while the packet handler owns the player's survival data. One added as
/// `transient` is not saved.
pub fn lent_modifier(
    survival: &mut crate::survival::Survival,
    kind: EntityTypeId,
    attribute: Attribute,
    modifier: &str,
    change: Option<(f64, Operation)>,
    transient: bool,
) -> Result<()> {
    let present = has_state_modifier(survival, attribute, modifier);
    let list = &mut survival.effects.modifiers;
    let base = list
        .base(attribute)
        .unwrap_or_else(|| attribute.base_of(kind));
    if let Some((amount, operation)) = change {
        if present {
            return Err(AttributeError::ModifierPresent);
        }
        add_to(list, attribute, modifier, amount, operation)?;
    } else if !list.remove(attribute, modifier) {
        return Err(AttributeError::NoModifier);
    }
    let saved = change.filter(|_| !transient);
    save_modifier(&mut survival.attributes, attribute, base, modifier, saved);
    Ok(())
}

/// Whether the entity's attribute takes a modifier with this id, which creates its instance;
/// returns the base value.
fn prepare_add(
    ents: &mut Entities,
    id: EntityId,
    attribute: Attribute,
    modifier: &str,
) -> Result<f64> {
    let kind = living_with(ents, id, attribute)?;
    let base = base_of(ents, id, kind, attribute);
    with_instances(ents, id, attribute, base, |_| ());
    let list = modifiers(ents, id).ok_or(AttributeError::NotLiving)?;
    check_add(list, attribute, modifier)?;
    if ents
        .player(id)
        .is_some_and(|p| has_state_modifier(&p.survival, attribute, modifier))
    {
        return Err(AttributeError::ModifierPresent);
    }
    Ok(base)
}

/// `getInstance(attribute).addTransientModifier`: counts like a permanent one, but no saved data
/// has it.
pub fn add_transient_modifier(
    ents: &mut Entities,
    id: EntityId,
    attribute: Attribute,
    modifier: &str,
    amount: f64,
    operation: Operation,
) -> Result<()> {
    prepare_add(ents, id, attribute, modifier)?;
    if let Some(list) = modifiers_mut(ents, id) {
        list.set(attribute, modifier, amount, operation);
    }
    Ok(())
}

/// `getInstance(attribute).addPermanentModifier` (`/attribute ... modifier add`): fails when
/// the id is there already.
pub fn add_modifier(
    ents: &mut Entities,
    id: EntityId,
    attribute: Attribute,
    modifier: &str,
    amount: f64,
    operation: Operation,
    event: bool,
) -> Result<()> {
    let base = prepare_add(ents, id, attribute, modifier)?;
    if event
        && !allowed(
            ents,
            id,
            attribute,
            attribute_change::MODIFIER_ADD,
            modifier,
            amount,
            Some(operation),
        )
    {
        return Err(AttributeError::Refused);
    }
    if let Some(list) = modifiers_mut(ents, id) {
        list.set(attribute, modifier, amount, operation);
    }
    with_instances(ents, id, attribute, base, |s| {
        save_modifier(s, attribute, base, modifier, Some((amount, operation)));
    });
    Ok(())
}

/// `getInstance(attribute).removeModifier(id)` (`/attribute ... modifier remove`): fails when
/// there is no such modifier.
pub fn remove_modifier(
    ents: &mut Entities,
    id: EntityId,
    attribute: Attribute,
    modifier: &str,
    event: bool,
) -> Result<()> {
    let kind = living_with(ents, id, attribute)?;
    let base = base_of(ents, id, kind, attribute);
    with_instances(ents, id, attribute, base, |_| ());
    let Some(amount) = modifiers(ents, id).and_then(|m| {
        m.of(attribute)
            .find(|x| &*x.id == modifier)
            .map(|x| x.amount)
    }) else {
        return Err(AttributeError::NoModifier);
    };
    if event
        && !allowed(
            ents,
            id,
            attribute,
            attribute_change::MODIFIER_REMOVE,
            modifier,
            amount,
            None,
        )
    {
        return Err(AttributeError::Refused);
    }
    if let Some(list) = modifiers_mut(ents, id) {
        list.remove(attribute, modifier);
    }
    with_instances(ents, id, attribute, base, |s| {
        save_modifier(s, attribute, base, modifier, None);
    });
    Ok(())
}

pub use crate::player_size::scale_of;

#[cfg(test)]
mod tests {
    use super::*;
    use soulshale_config::GameMode;

    /// Reading an attribute's instance also works for one a plugin registered, which the type
    /// does not have, and saves nothing of it.
    #[test]
    fn a_registered_attribute_has_an_instance() {
        let mut level = crate::level::tests::flat_level();
        let at = soulshale_base::Vec3::new(0.5, 1.0, 0.5);
        let id = crate::block::spawner_tests::add_player(&mut level, at, GameMode::Survival);
        let ents = &mut level.entities;
        let attribute = Attribute::FOLLOW_RANGE;
        assert_eq!(touch(ents, id, attribute), Err(AttributeError::NoAttribute));
        register(ents, id, attribute).unwrap();
        assert_eq!(touch(ents, id, attribute), Ok(()));
        let saved = &ents.player(id).unwrap().survival.attributes;
        assert!(saved.0.iter().all(|a| a.attribute != attribute));
    }

    /// A transient modifier counts like a permanent one with an id of its own, but only the
    /// permanent one is saved. Both go with a death, as in Vanilla, or stay as on Paper.
    #[test]
    fn transient_modifiers_count_but_are_not_saved() {
        let mut level = crate::level::tests::flat_level();
        let at = soulshale_base::Vec3::new(0.5, 1.0, 0.5);
        let player = crate::block::spawner_tests::add_player(&mut level, at, GameMode::Survival);
        let cow = r#"{id:"minecraft:cow",UUID:[I;0,0,0,7],Pos:[2.5d,1.0d,0.5d]}"#;
        assert!(level.load_entity(soulshale_nbt::snbt::parse_compound(cow).unwrap()));
        let cow = level.entities.store.by_uuid(7).unwrap();
        let (a, op) = (Attribute::MAX_HEALTH, Operation::AddValue);
        for id in [player, cow] {
            let ents = &mut level.entities;
            let before = value(ents, id, a).unwrap();
            add_transient_modifier(ents, id, a, "p:transient", 2.0, op).unwrap();
            add_modifier(ents, id, a, "p:saved", 4.0, op, false).unwrap();
            for there in ["p:transient", "p:saved"] {
                let again = add_modifier(ents, id, a, there, 1.0, op, false);
                assert_eq!(again, Err(AttributeError::ModifierPresent));
                let again = add_transient_modifier(ents, id, a, there, 1.0, op);
                assert_eq!(again, Err(AttributeError::ModifierPresent));
            }
            assert_eq!(value(ents, id, a), Ok(before + 6.0));
            // Its id is free again once it is removed, also for a saved one.
            remove_modifier(ents, id, a, "p:transient", false).unwrap();
            add_transient_modifier(ents, id, a, "p:transient", 2.0, op).unwrap();
        }
        let ids = |m: &Modifiers| m.of(a).map(|m| m.id.to_string()).collect::<Vec<_>>();
        let survival = &level.entities.player(player).unwrap().survival;
        let mut saved = soulshale_nbt::Compound::new();
        survival.save(&mut saved);
        let loaded = crate::survival::Survival::load(&saved);
        assert_eq!(ids(&loaded.effects.modifiers), ["p:saved"]);
        let vanilla = survival.respawned(false, false);
        assert_eq!(ids(&vanilla.effects.modifiers), [""; 0]);
        let paper = survival.respawned(false, true);
        assert_eq!(ids(&paper.effects.modifiers), ["p:saved", "p:transient"]);
        assert!(paper.effects.modifiers.is_dirty(), "the client gets them");
        let saved = level.save_entity(cow).unwrap();
        let saved = soulshale_nbt::snbt::to_string(&soulshale_nbt::Tag::Compound(saved));
        assert!(saved.contains("p:saved") && !saved.contains("p:transient"));
    }

    /// Creative mode's reach and sprinting show as modifiers and count in the value, as
    /// Vanilla's transient modifiers do; none of them is saved, and one added under the same id
    /// does not outlive the player's next tick.
    #[test]
    fn a_players_state_shows_as_modifiers() {
        let mut level = crate::level::tests::flat_level();
        let at = soulshale_base::Vec3::new(0.5, 1.0, 0.5);
        let id = crate::block::spawner_tests::add_player(&mut level, at, GameMode::Creative);
        let ents = &mut level.entities;
        let reach = Attribute::BLOCK_INTERACTION_RANGE;
        let list = |ents: &Entities, a| -> Vec<(String, f64)> {
            modifiers_of(ents, id, a)
                .unwrap()
                .into_iter()
                .map(|m| (m.id.into(), m.amount))
                .collect()
        };
        let tick = |ents: &mut Entities, mode| {
            let p = ents.player_mut(id).unwrap();
            p.game_mode = mode;
            let _ = super::super::living::player_range_update(1, p);
        };
        let creative = "minecraft:creative_mode_block_range";
        tick(ents, GameMode::Creative);
        assert_eq!(list(ents, reach), [(creative.to_owned(), 0.5)]);
        assert_eq!(value(ents, id, reach), Ok(5.0));
        assert_eq!(
            value(ents, id, Attribute::ENTITY_INTERACTION_RANGE),
            Ok(5.0)
        );
        let add = |ents: &mut Entities| {
            add_modifier(ents, id, reach, creative, 9.0, Operation::AddValue, false)
        };
        assert_eq!(add(ents), Err(AttributeError::ModifierPresent));
        tick(ents, GameMode::Survival);
        assert_eq!(list(ents, reach), []);
        assert_eq!(add(ents), Ok(()));
        tick(ents, GameMode::Survival);
        assert_eq!(list(ents, reach), []);
        let saved = &ents.player(id).unwrap().survival.attributes;
        assert!(saved.0.iter().all(|a| a.modifiers.is_empty()));

        let p = ents.player_mut(id).unwrap();
        let _ = super::super::living::player_sprint_update(1, p, true);
        let speed = Attribute::MOVEMENT_SPEED;
        let ids: Vec<_> = list(ents, speed).into_iter().map(|m| m.0).collect();
        assert_eq!(ids, ["minecraft:sprinting"]);
        let base = base(ents, id, speed).unwrap();
        assert!((value(ents, id, speed).unwrap() - base * 1.3).abs() < 1e-6);
    }
}
