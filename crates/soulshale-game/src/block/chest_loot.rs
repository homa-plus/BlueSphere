//! Container loot (`RandomizableContainer`): the loot table of a chest, barrel, shulker box,
//! dispenser, dropper, hopper, crafter or decorated pot is rolled the first time the container
//! is opened, read or broken (`unpackLootTable`); brushable blocks roll their archaeology
//! table when brushed. Chest minecarts, hopper minecarts and chest boats (`ContainerEntity`)
//! roll theirs the same way ([`unpack_entity`]).
//!
//! The roll uses `RandomSource.create(seed)` for a non-zero `LootTableSeed`, else the level
//! random (Vanilla takes the table's random sequence there; there are no random sequences
//! yet). The opening player's luck is 0 (no `luck` attribute yet).

#![allow(
    clippy::cast_possible_truncation,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use std::cell::Cell;

use soulshale_base::random::LegacyRandom;
use soulshale_base::{BlockPos, Vec3};
use soulshale_nbt::{Compound, Tag};
use soulshale_world::entity::EntityId;

use crate::item::ItemStack;
use crate::loot::{LootContext, LootRandom};
use crate::map::search::{self, Asker, MapSearch};
use crate::state::block::container::access::ContainerRef;
use crate::state::block::loot::{Loot, RECORDS_KEY};
use crate::state::level::Level;
use crate::state::level::block_entity::BlockEntity;

impl Loot {
    /// A loot table that was never rolled.
    pub fn of(table: String, seed: i64) -> Option<Box<Loot>> {
        Some(Box::new(Loot {
            table: Some(table),
            seed,
            ..Loot::default()
        }))
    }

    /// `tryLoadLootTable`: `LootTable`, `LootTableSeed` (also without a table) and, next to a
    /// table, Paper's records. The stacks are read next to a table too, as Paper does ("table
    /// may still remain"): Paper keeps a table on filled containers
    /// (`lootables.auto-replenish`, plugins), and Vanilla never stores stacks next to one.
    pub fn load(nbt: &Compound) -> Option<Box<Loot>> {
        let long = |c: &Compound, key: &str, default: i64| {
            c.get(key).and_then(Tag::as_i64).unwrap_or(default)
        };
        let seed = long(nbt, "LootTableSeed", 0);
        let Some(Tag::String(table)) = nbt.get("LootTable") else {
            return (seed != 0).then(|| {
                Box::new(Loot {
                    seed,
                    ..Loot::default()
                })
            });
        };
        let mut loot = Loot::of(table.clone(), seed)?;
        if let Some(Tag::Compound(records)) = nbt.get(RECORDS_KEY) {
            loot.last_fill = long(records, "lastFill", -1);
            loot.next_refill = long(records, "nextRefill", -1);
            let rest = records.filtered(|key, _| !matches!(key, "lastFill" | "nextRefill"));
            loot.paper = (!rest.is_empty()).then(|| Box::new(rest));
        }
        Some(loot)
    }

    /// `trySaveLootTable`: whether there is a table (then only stacks that are there are saved,
    /// see [`Loot::load`]). Without one nothing is saved, neither the seed nor Paper's records.
    pub fn save(loot: Option<&Loot>, out: &mut Compound) -> bool {
        let Some((loot, table)) = loot.and_then(|l| Some((l, l.table.as_ref()?))) else {
            return false;
        };
        out.insert("LootTable", Tag::String(table.clone()));
        if loot.seed != 0 {
            out.insert("LootTableSeed", Tag::Long(loot.seed));
        }
        let mut records = loot.paper.as_deref().cloned().unwrap_or_default();
        for (key, at) in [
            ("lastFill", loot.last_fill),
            ("nextRefill", loot.next_refill),
        ] {
            if at != -1 {
                records.insert(key, Tag::Long(at));
            }
        }
        if !records.is_empty() {
            out.insert(RECORDS_KEY, Tag::Compound(records));
        }
        true
    }

    /// The table still to roll and its seed.
    pub fn unrolled(&self) -> Option<(&str, i64)> {
        Some((self.table.as_deref()?, self.seed))
    }

    /// [`Loot::unrolled`] of a container's loot.
    #[inline]
    pub fn unrolled_of(loot: &Option<Box<Loot>>) -> Option<(&str, i64)> {
        loot.as_deref()?.unrolled()
    }

    /// Takes the table out, so that it is rolled once; the seed stays.
    pub fn take(&mut self) -> Option<(String, i64)> {
        Some((self.table.take()?, self.seed))
    }

    /// Notes when its table was rolled (Paper's `lastFill`).
    fn filled_now(&mut self) {
        self.last_fill = soulshale_platform::time::wall()
            .duration_since(soulshale_platform::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    }

    /// Data without a loot table read into a live container keeps `live`'s records, as Paper
    /// reads them only next to a table.
    pub(crate) fn keep_records(live: Option<&Loot>, new: &mut Option<Box<Loot>>) {
        let Some(live) = live else {
            return;
        };
        if Loot::unrolled_of(new).is_some()
            || (live.last_fill, live.next_refill) == (-1, -1) && live.paper.is_none()
        {
            return;
        }
        let new = new.get_or_insert_default();
        new.last_fill = live.last_fill;
        new.next_refill = live.next_refill;
        new.paper.clone_from(&live.paper);
    }
}

impl Default for Loot {
    fn default() -> Self {
        Loot {
            table: None,
            seed: 0,
            last_fill: -1,
            next_refill: -1,
            paper: None,
        }
    }
}

/// Vanilla's `tryLoadLootTable` on a live load (commands, placed block entity data, templates):
/// the stacks next to a table are not read (`Items`, a decorated pot's or brushable block's
/// `item`). Only a stored world keeps them, like Paper ([`Loot::load`]).
pub fn without_stacks_next_to_table(nbt: &Compound) -> std::borrow::Cow<'_, Compound> {
    if !matches!(nbt.get("LootTable"), Some(Tag::String(_))) {
        return std::borrow::Cow::Borrowed(nbt);
    }
    let mut out = nbt.clone();
    out.remove("Items");
    out.remove("item");
    std::borrow::Cow::Owned(out)
}

/// A `container_loot` value (`SeededContainerLoot`; no stream codec, so one network NBT tag).
pub fn component(table: &str, seed: i64) -> Box<[u8]> {
    let mut c = Compound::new();
    c.insert("loot_table", Tag::String(table.to_owned()));
    if seed != 0 {
        c.insert("seed", Tag::Long(seed));
    }
    let mut out = Vec::new();
    // Writing a compound to a vector cannot fail.
    let _ = soulshale_nbt::write::write_network_compound(&c, &mut out);
    out.into_boxed_slice()
}

/// Reads a `container_loot` value: table and seed.
pub fn read_component(bytes: &[u8]) -> Option<(String, i64)> {
    let mut input = bytes;
    let tag = soulshale_nbt::read::read_network(&mut input, &mut soulshale_nbt::Budget::network())
        .ok()??;
    let c = tag.as_compound()?;
    let table = c.get("loot_table")?.as_str()?.to_owned();
    let seed = c.get("seed").and_then(Tag::as_i64).unwrap_or(0);
    Some((table, seed))
}

/// The loot of a block entity that can have one, `None` for the others.
pub fn loot_ref(entity: &BlockEntity) -> Option<Option<&Loot>> {
    match entity {
        BlockEntity::Container(c) => Some(c.loot.as_deref()),
        BlockEntity::Hopper(h) => Some(h.loot.as_deref()),
        BlockEntity::Crafter(c) => Some(c.loot.as_deref()),
        BlockEntity::DecoratedPot(p) => Some(p.loot.as_deref()),
        BlockEntity::Brushable(b) => Some(b.loot.as_deref()),
        _ => None,
    }
}

/// [`loot_ref`], mutably.
pub fn loot_mut(entity: &mut BlockEntity) -> Option<&mut Option<Box<Loot>>> {
    match entity {
        BlockEntity::Container(c) => Some(&mut c.loot),
        BlockEntity::Hopper(h) => Some(&mut h.loot),
        BlockEntity::Crafter(c) => Some(&mut c.loot),
        BlockEntity::DecoratedPot(p) => Some(&mut p.loot),
        BlockEntity::Brushable(b) => Some(&mut b.loot),
        _ => None,
    }
}

/// The stacks a loot table fills.
fn loot_slots(entity: &mut BlockEntity) -> Option<&mut [ItemStack]> {
    match entity {
        BlockEntity::Container(c) => Some(&mut c.items[..]),
        BlockEntity::Hopper(h) => Some(&mut h.items[..]),
        BlockEntity::Crafter(c) => Some(&mut c.items[..]),
        BlockEntity::DecoratedPot(p) => Some(std::slice::from_mut(&mut p.item)),
        _ => None,
    }
}

/// The loot table a block entity still has to roll: table, seed and stacks.
fn loot_of(entity: &BlockEntity) -> Option<(&str, i64, &[ItemStack])> {
    let (loot, items) = match entity {
        BlockEntity::Container(c) => (&c.loot, &c.items[..]),
        BlockEntity::Hopper(h) => (&h.loot, &h.items[..]),
        BlockEntity::Crafter(c) => (&c.loot, &c.items[..]),
        BlockEntity::DecoratedPot(p) => (&p.loot, std::slice::from_ref(&p.item)),
        _ => return None,
    };
    let (table, seed) = Loot::unrolled_of(loot)?;
    Some((table, seed, items))
}

/// Whether the block entity at `pos` still has a loot table to roll.
pub fn has_loot(level: &Level, pos: BlockPos) -> bool {
    level.block_entity(pos).and_then(loot_of).is_some()
}

/// Whether [`unpack`] at `pos` for `player` finds the structures its maps lead to already
/// searched ([`search`]). If not their searches start, and nothing else changes.
pub(crate) fn ready(level: &mut Level, pos: BlockPos, player: Option<EntityId>) -> bool {
    if !has_loot(level, pos) || !search::in_background(level) {
        return true;
    }
    let Some((table, seed, mut items)) = level
        .block_entity(pos)
        .and_then(loot_of)
        .map(|(table, seed, items)| (table.to_owned(), seed, items.to_vec()))
    else {
        return true;
    };
    let luck = player_luck(level, player);
    let missing = Cell::new(false);
    let maps = MapsOf::Ahead(Asker::Block(pos), &missing);
    let origin = super::furnace::center(pos);
    fill_with(level, &table, seed, origin, luck, player, &mut items, maps);
    !missing.get()
}

/// [`unpack`] for a hopper or comparator: `false` while the structures of its maps are searched.
/// The container keeps its loot table until then; [`unpack_waiting`] rolls it, and as every
/// change of a container that wakes hoppers and comparators.
pub(crate) fn unpack_when_ready(level: &mut Level, pos: BlockPos) -> bool {
    if !has_loot(level, pos) {
        return true;
    }
    if level.searches.waiting.contains(&pos) {
        return false;
    }
    if ready(level, pos, None) {
        unpack(level, pos, None);
        return true;
    }
    level.searches.waiting.push(pos);
    false
}

/// Whether reading the slots at `pos` leaves its loot table alone: `CrafterBlockEntity` overrides
/// `getItem` and `isEmpty` without `unpackLootTable`, so only `setItem`, `removeItem` and opening
/// its menu roll it.
pub(crate) fn reads_unrolled(level: &Level, pos: BlockPos) -> bool {
    matches!(level.block_entity(pos), Some(BlockEntity::Crafter(_)))
}

/// `getItem` and `isEmpty` of a hopper or comparator: [`unpack_when_ready`] for the containers
/// that roll their loot table when read.
pub(crate) fn read_when_ready(level: &mut Level, pos: BlockPos) -> bool {
    reads_unrolled(level, pos) || unpack_when_ready(level, pos)
}

/// Rolls the containers of [`unpack_when_ready`] whose searches ended (once per tick).
pub(crate) fn unpack_waiting(level: &mut Level) {
    if level.searches.waiting.is_empty() {
        return;
    }
    let ended = crate::state::level::searches::lock(&level.searches.shared).ended;
    if std::mem::replace(&mut level.searches.seen, ended) == ended {
        return;
    }
    for pos in std::mem::take(&mut level.searches.waiting) {
        // Without a loot table: rolled meanwhile, broken or unloaded.
        if ready(level, pos, None) {
            unpack(level, pos, None);
        } else {
            level.searches.waiting.push(pos);
        }
    }
}

/// `RandomizableContainer.unpackLootTable(player)`: fills the container at `pos` from its
/// loot table (once; the table is cleared first). `player` is the opening or breaking player
/// (`this_entity`); `None` for every other access.
pub fn unpack(level: &mut Level, pos: BlockPos, player: Option<EntityId>) {
    // Read first: a mutable access counts as a change of the block entity (sleeping hoppers).
    if !has_loot(level, pos) {
        return;
    }
    let Some((table, seed, items)) = level.block_entity_mut(pos).and_then(|e| {
        // Paper keeps no records of a decorated pot.
        let records = !matches!(e, BlockEntity::DecoratedPot(_));
        let loot = loot_mut(e)?.as_deref_mut()?;
        let (table, seed) = loot.take()?;
        if records {
            loot.filled_now();
        }
        Some((table, seed, loot_slots(e)?.to_vec()))
    }) else {
        return;
    };
    generated_loot(level, player, &table);
    let luck = player_luck(level, player);
    let roll = Roll {
        table: &table,
        seed,
        origin: super::furnace::center(pos),
        luck,
        player,
    };
    let asker = Some(Asker::Block(pos));
    let Some((before, items)) = roll.fill(level, ContainerRef::Block(pos), asker, items) else {
        return;
    };
    let changed = items != before;
    if let Some(BlockEntity::Crafter(crafter)) = level.block_entity_mut(pos) {
        // `CrafterBlockEntity.setItem`: loot in a disabled slot enables it.
        for (slot, stack) in items.into_iter().enumerate() {
            if before.get(slot) != Some(&stack) {
                crafter.set_item(slot, stack);
            }
        }
    } else if let Some(slots) = level.block_entity_mut(pos).and_then(loot_slots) {
        for (slot, stack) in slots.iter_mut().zip(items) {
            *slot = stack;
        }
    }
    level.block_entities.touch(pos.chunk());
    // `LootTable.fill` sets the stacks with `setItem`, which `setChanged`s: comparators next to
    // the container learn of the new contents.
    if changed {
        super::container::set_changed(level, pos);
    }
}

/// `ContainerEntity.unpackChestVehicleLootTable(player)`: fills the chest minecart, hopper
/// minecart or chest boat `id` from its loot table (once; the table is cleared first).
pub fn unpack_entity(level: &mut Level, id: EntityId, player: Option<EntityId>) {
    let Some((table, seed)) = level.entities.take_container_loot(id) else {
        return;
    };
    if let Some(Some(loot)) = level.entities.container_loot_mut(id) {
        loot.filled_now();
    }
    let Some(origin) = level.entities.store.get(id).map(|e| e.pos()) else {
        return;
    };
    let Some(items) = level
        .entities
        .container_items(id)
        .map(<[ItemStack]>::to_vec)
    else {
        return;
    };
    generated_loot(level, player, &table);
    let luck = player_luck(level, player);
    let roll = Roll {
        table: &table,
        seed,
        origin,
        luck,
        player,
    };
    let Some((_, items)) = roll.fill(level, ContainerRef::Entity(id), None, items) else {
        return;
    };
    if let Some(slots) = level.entities.container_items_mut(id) {
        for (slot, stack) in slots.iter_mut().zip(items) {
            *slot = stack;
        }
    }
}

/// One roll of a container's loot table.
struct Roll<'a> {
    table: &'a str,
    seed: i64,
    origin: Vec3,
    luck: f32,
    player: Option<EntityId>,
}

impl Roll<'_> {
    /// `LootTable.fill` of `container`, whose stacks are `items`: its stacks before and after.
    /// `None` when a plugin cancelled the loot or the container is gone: nothing changes.
    fn fill(
        &self,
        level: &mut Level,
        container: ContainerRef,
        asker: Option<Asker>,
        mut items: Vec<ItemStack>,
    ) -> Option<(Vec<ItemStack>, Vec<ItemStack>)> {
        let (table, origin, player) = (self.table, self.origin, self.player);
        let maps = MapsOf::Now(asker);
        let listened = (level.hooks_for(crate::hooks::EventKind::LootGenerate)).is_some();
        if !listened {
            let before = items.clone();
            let (seed, luck) = (self.seed, self.luck);
            fill_with(level, table, seed, origin, luck, player, &mut items, maps);
            return Some((before, items));
        }
        // The event comes between the roll and the choice of the slots, so what its handlers
        // put into the container stays and the loot goes next to it.
        let mut own = seeded(self.seed);
        let mut loot = Vec::new();
        let level_data = level.game_data_arc().cloned();
        let game = level_data.as_deref();
        with_context(
            level,
            table,
            &mut own,
            origin,
            self.luck,
            player,
            None,
            maps,
            |data, ctx, rng| data.loot.roll(game, table, ctx, rng, &mut loot),
        );
        loot.retain(|stack| !stack.is_empty());
        let loot = loot_event(level, container, origin, player, table, loot)?;
        let mut items = match container {
            ContainerRef::Entity(id) => level.entities.container_items(id)?.to_vec(),
            ContainerRef::Block(pos) => level.block_entity_mut(pos).and_then(loot_slots)?.to_vec(),
            _ => return None,
        };
        let before = items.clone();
        with_context(
            level,
            table,
            &mut own,
            origin,
            self.luck,
            player,
            None,
            maps,
            |_, _, rng| crate::loot::LootTables::spread(loot, rng, &mut items),
        );
        Some((before, items))
    }
}

/// `LOOT_GENERATE` (Bukkit's `LootGenerateEvent`) for what the table of `container` at `origin`
/// gave: the loot that goes into it, `None` when cancelled. Its handlers change the slots of
/// the container and the inventory of the player that opens it at once.
fn loot_event(
    level: &mut Level,
    container: ContainerRef,
    origin: Vec3,
    player: Option<EntityId>,
    table: &str,
    loot: Vec<ItemStack>,
) -> Option<Vec<ItemStack>> {
    let kind = crate::hooks::EventKind::LootGenerate;
    let Some(hooks) = level.hooks_for(kind) else {
        return Some(loot);
    };
    let entity = match container {
        ContainerRef::Entity(id) => super::hook_events::uuid(level, Some(id)),
        _ => 0,
    };
    let mut ev = crate::hooks::Event {
        pos: BlockPos::containing(origin.x, origin.y, origin.z),
        entity,
        player: super::hook_events::uuid(level, player),
        key: table.to_owned(),
        item: crate::hooks::items_snbt(&loot),
        ..crate::hooks::Event::new(kind)
    };
    let mut lent = crate::hooks::LentLevel::slots(level, container, player.is_some());
    hooks.event_level(&mut lent, &mut ev);
    if ev.cancelled {
        return None;
    }
    Some(crate::hooks::drops_out(&ev).unwrap_or(loot))
}

/// The random of a roll with a seed of its own (`withOptionalRandomSeed`).
fn seeded(seed: i64) -> Option<LegacyRandom> {
    (seed != 0).then(|| LegacyRandom::new(seed))
}

/// Whether the container entity `id` still has a loot table to roll.
pub fn entity_has_loot(level: &Level, id: EntityId) -> bool {
    level
        .entities
        .container_loot(id)
        .flatten()
        .is_some_and(|l| l.unrolled().is_some())
}

/// `CriteriaTriggers.GENERATE_LOOT` when a player unpacks the loot table `table`.
pub fn generated_loot(level: &mut Level, player: Option<EntityId>, table: &str) {
    let is_player = |p: &EntityId| {
        level
            .entities
            .store
            .get(*p)
            .is_some_and(|e| e.kind() == soulshale_data::entity::ids::PLAYER)
    };
    if let Some(player) = player.filter(is_player) {
        let event = crate::state::advancements::trigger::Event::GenerateLoot(table.to_owned());
        level.trigger(player, event);
    }
}

/// `withLuck(player.getLuck())`: the player's `luck` attribute (Luck and Bad Luck effects).
fn player_luck(level: &Level, player: Option<EntityId>) -> f32 {
    player
        .and_then(|p| level.entities.player(p))
        .map_or(0.0, |p| {
            p.survival
                .effects
                .attribute(crate::status::attribute::Attribute::LUCK, 0.0) as f32
        })
}

/// `LootTable.fill(container, params, seed)` of the table `table` for a container at `origin`.
pub fn fill(
    level: &mut Level,
    table: &str,
    seed: i64,
    origin: Vec3,
    luck: f32,
    player: Option<EntityId>,
    items: &mut [ItemStack],
) {
    let maps = MapsOf::Now(None);
    fill_with(level, table, seed, origin, luck, player, items, maps);
}

/// Where the exploration maps of a roll come from.
#[derive(Clone, Copy)]
enum MapsOf<'a> {
    /// Vanilla's roll, with what was searched ahead for the asker.
    Now(Option<Asker>),
    /// A roll of what the next one gives: it draws from copies of the randoms and makes no maps.
    /// It starts the searches the next one needs and tells whether one is missing.
    Ahead(Asker, &'a Cell<bool>),
}

#[allow(clippy::too_many_arguments, reason = "Vanilla's method parameters")]
fn fill_with(
    level: &mut Level,
    table: &str,
    seed: i64,
    origin: Vec3,
    luck: f32,
    player: Option<EntityId>,
    items: &mut [ItemStack],
    maps: MapsOf<'_>,
) {
    let level_data = level.game_data_arc().cloned();
    with_context(
        level,
        table,
        &mut seeded(seed),
        origin,
        luck,
        player,
        None,
        maps,
        |data, ctx, rng| {
            data.loot
                .fill(level_data.as_deref(), table, ctx, rng, items);
        },
    );
}

/// `LootTable.getRandomItems(params, seed)` of the table `table` for a container at `origin`
/// (brushable blocks; vaults with seed 0 and the key as `tool`).
pub fn roll(
    level: &mut Level,
    table: &str,
    seed: i64,
    origin: Vec3,
    luck: f32,
    player: Option<EntityId>,
    tool: Option<&ItemStack>,
) -> Vec<ItemStack> {
    let level_data = level.game_data_arc().cloned();
    let mut out = Vec::new();
    with_context(
        level,
        table,
        &mut seeded(seed),
        origin,
        luck,
        player,
        tool,
        MapsOf::Now(None),
        |data, ctx, rng| {
            data.loot
                .roll(level_data.as_deref(), table, ctx, rng, &mut out);
        },
    );
    out
}

/// Runs `f` with the loot context of a container at `origin` and the roll's random
/// (`own`, else the table's random sequence, else the level random).
#[allow(clippy::too_many_arguments, reason = "split borrows of world state")]
fn with_context(
    level: &mut Level,
    table: &str,
    own: &mut Option<LegacyRandom>,
    origin: Vec3,
    luck: f32,
    player: Option<EntityId>,
    tool: Option<&ItemStack>,
    maps: MapsOf<'_>,
    f: impl FnOnce(&soulshale_gamedata::GameData, &LootContext<'_>, &mut dyn LootRandom),
) {
    let level_data = level.game_data_arc().cloned();
    let Some(data) = level_data.as_deref() else {
        return;
    };
    // `BlockPos.containing(origin)`.
    let at = BlockPos::new(
        origin.x.floor() as i32,
        origin.y.floor() as i32,
        origin.z.floor() as i32,
    );
    let biome: Option<String> = level
        .climate()
        .map(|c| c.biomes.get(level.biome(at)).name.clone());
    let biome_matches = |entry: &str| biome.as_deref() == Some(entry);
    let item_in_tag = |item: u16, tag: &str| data.item_in_tag(item, tag);
    let holder_set = |registry: &str, entry: &str| data.holder_set(registry, entry);
    let asker = match maps {
        MapsOf::Now(asker) => asker,
        MapsOf::Ahead(asker, _) => Some(asker),
    };
    let search = MapSearch::of(level, asker, false);
    let explore = |request: &crate::loot::ExplorationMap, origin: Vec3| match maps {
        MapsOf::Now(_) => search.map(request, origin),
        MapsOf::Ahead(_, missing) => {
            if !search.prepared(request, origin) {
                missing.set(true);
            }
            None
        }
    };
    let ahead = matches!(maps, MapsOf::Ahead(..));
    let mut random = level.lend_random();
    {
        let level = &*level;
        let world = crate::loot::LevelLootWorld::of(level, &level.entities, player);
        let ctx = LootContext {
            origin: Some(origin),
            this_entity: player,
            tool,
            luck,
            item_in_tag: &item_in_tag,
            enchanting: Some(&data.enchanting),
            holder_set: &holder_set,
            biome: Some(&biome_matches),
            exploration_map: Some(&explore),
            world: world.as_ref().map(crate::loot::LevelLootWorld::as_dyn),
            ..LootContext::empty()
        };
        if let Some(own) = own {
            f(data, &ctx, own);
        } else if let Some(key) = data.loot.random_sequence(table) {
            level.with_random_sequence(key, |r| {
                if ahead {
                    f(data, &ctx, &mut r.clone());
                } else {
                    f(data, &ctx, r);
                }
            });
        } else if ahead {
            f(data, &ctx, &mut random.clone());
        } else {
            f(data, &ctx, &mut random);
        }
    }
    level.restore_random(random);
}

/// `ContainerEntity.chestVehicleDestroyed` of a container entity removed at `at`: every stack
/// of `items` drops, of `loot` rolled into them if it was not yet.
pub(crate) fn drop_removed(
    level: &mut Level,
    at: Vec3,
    mut items: Vec<ItemStack>,
    loot: Option<(String, i64)>,
) {
    if let Some((table, seed)) = loot {
        fill(level, &table, seed, at, 0.0, None, &mut items);
    }
    let base = BlockPos::containing(at.x, at.y, at.z);
    for stack in items {
        crate::block::container::drop_item_stack(level, base, stack);
    }
}
