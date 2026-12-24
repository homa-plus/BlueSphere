//! What an entity is and carries, and what a plugin's write hands out of that: the transfer guard
//! of removals in events (`docs/architecture/plugin-world-access.md`, "Transfer guard"). An item
//! is a copy when its data is the same, a block or entity by its name; containers count with what
//! they hold.

use std::hash::BuildHasher;

use soulshale_abi::blocks::BlockUpdate;
use soulshale_abi::entities::{SpawnSpec, SpawnedEntity};
use soulshale_abi::inventories::{Holder, SlotContent};
use soulshale_abi::{
    BlockBox, BlockPos, BlockState, ItemStack, Str, Uuid, WorldHandle, item_stack,
};
use soulshale_data::block::BlockId;
use soulshale_data::entity::ids;
use soulshale_data::item::ItemId;
use soulshale_data::names;
use soulshale_game::item::ItemStack as Stack;
use soulshale_nbt::{Compound, Tag};
use soulshale_plugin_host::api::write_behind::{Aspect, Carried, Copies, Remains, Take, WriteCall};
use soulshale_plugin_host::api::{
    self, EntitiesWrite, Error, InventoriesRead, Owned, Result, Subject, WorldRead,
};

use super::ReadWorld;
use crate::Stacks;

/// What `entity` is and carries, for [`copies`]; `None` for a mob or player (what it drops is not
/// known before) and an entity that cannot be read.
pub(super) fn carried<W: ReadWorld + ?Sized>(w: &W, entity: Uuid) -> Option<Vec<Carried>> {
    let entities = w.entities().ok()?;
    let id = entities.store.by_uuid(entity.to_u128())?;
    let kind = entities.store.get(id)?.kind();
    if kind == ids::PLAYER || kind == ids::LEASH_KNOT || entities.mob(id).is_some() {
        return None;
    }
    let data = crate::game_data_of(w);
    let mut nbt = soulshale_command_exec::entity_nbt(data.as_deref(), entities, id)?;
    nbt.remove("id");
    let mut carried = Vec::new();
    // An item entity and a falling block are only what they carry, and so is a projectile that is
    // its item.
    let own = ["item", "Item"].iter().any(|key| {
        let item = nbt.get(key).and_then(Tag::as_compound);
        item.and_then(|i| i.get("id")).and_then(Tag::as_str) == Some(kind.name())
    });
    if kind != ids::ITEM && kind != ids::FALLING_BLOCK && !own {
        add(&mut carried, kind.name(), None, 1);
        // A command block and a spawner minecart break into a plain one.
        if kind.name().ends_with("_minecart") {
            add(&mut carried, names::item::MINECART, None, 1);
        }
    }
    collect(&nbt, &mut carried);
    Some(carried)
}

/// What a write takes with `take`, for [`copies`] ([`Owned::carried`]).
pub(super) fn taken<W: ReadWorld + WorldRead + ?Sized>(
    w: &W,
    stacks: &Stacks,
    take: &Take,
) -> Option<Vec<Carried>> {
    let handles = match take {
        Take::Entity(entity) => return carried(w, *entity),
        Take::Block(..) => return None,
        Take::Slot(holder, name) => vec![InventoriesRead::slot(w, *holder, name).ok()?],
        Take::Slots(holder, first, count) => {
            let mut handles = vec![item_stack::EMPTY; usize::try_from(*count).ok()?];
            InventoriesRead::slots(w, holder, *first, &mut handles).ok()?;
            handles
        }
    };
    let mut carried = Vec::new();
    for stack in handles.into_iter().filter(|&h| h != item_stack::EMPTY) {
        let _ = stacks.with(stack, |s| add_named(&mut carried, s));
        let _ = stacks.release(stack);
    }
    Some(carried)
}

/// The items of a slot of this content by name ([`Owned::carried_by`]).
pub(super) fn content(stacks: &Stacks, content: &SlotContent) -> Vec<Carried> {
    let mut carried = Vec::new();
    if content.stack != item_stack::EMPTY {
        let _ = stacks.with(content.stack, |s| add_named(&mut carried, s));
    } else if content.count > 0
        && let Ok(item) = u16::try_from(content.item)
    {
        add(&mut carried, ItemId(item).name(), None, content.count);
    }
    carried
}

/// Adds `stack` and what it holds by their names, whatever their data.
fn add_named(carried: &mut Vec<Carried>, stack: &Stack) {
    if stack.is_empty() {
        return;
    }
    add(carried, ItemId(stack.item).name(), None, stack.count);
    let nbt = crate::items::compound_of(stack);
    let Some(components) = nbt.get("components").and_then(Tag::as_compound) else {
        return;
    };
    let mut inside = Vec::new();
    collect(components, &mut inside);
    for item in inside {
        add(carried, &item.name, None, item.count);
    }
}

fn add(carried: &mut Vec<Carried>, name: &str, data: Option<u64>, count: i32) {
    match carried
        .iter_mut()
        .find(|c| c.name == name && c.data == data)
    {
        Some(same) => same.count = same.count.saturating_add(count),
        None => carried.push(Carried {
            name: name.to_owned(),
            data,
            count,
        }),
    }
}

/// Adds the items and blocks saved in `nbt` to `carried`, also what the items hold.
fn collect(nbt: &Compound, carried: &mut Vec<Carried>) {
    if let Some(stack) = saved_stack(nbt) {
        let name = ItemId(stack.item).name();
        add(carried, name, Some(data_stamp(&stack)), stack.count);
        if let Some(components) = nbt.get("components").and_then(Tag::as_compound) {
            collect(components, carried);
        }
        return;
    }
    for (key, tag) in nbt.iter() {
        match tag {
            Tag::String(name) if names_a_thing(key) => {
                let name = soulshale_data::ident::qualify(name);
                if ItemId::by_name(&name).is_some() || BlockId::by_name(&name).is_some() {
                    add(carried, &name, None, 1);
                }
            }
            Tag::Compound(inner) => collect(inner, carried),
            Tag::List(list) => {
                for inner in list.0.iter().filter_map(Tag::as_compound) {
                    collect(inner, carried);
                }
            }
            _ => {}
        }
    }
}

/// The keys an item, block or entity type is saved under. A block state is only its name when it
/// is the block's default one.
fn names_a_thing(key: &str) -> bool {
    matches!(key, "id" | "Name" | "BlockState" | "block_state")
}

/// The item stack `nbt` is the saved form of (in a container with its slot).
fn saved_stack(nbt: &Compound) -> Option<Stack> {
    let stack = nbt.get("id").is_some()
        && nbt
            .iter()
            .all(|(key, _)| matches!(key, "id" | "count" | "components" | "Slot"));
    let stack = stack.then(|| crate::items::stack_of(nbt).ok()).flatten()?;
    (!stack.is_empty()).then_some(stack)
}

/// The stamp of a stack's item and data, without its count.
fn data_stamp(stack: &Stack) -> u64 {
    soulshale_base::hash::FxBuildHasher.hash_one(stack.with_count(1))
}

/// What the game left of `entity` ([`Owned::remains`]).
pub(super) fn remains<W: ReadWorld + ?Sized>(w: &W, entity: Uuid) -> Option<Remains> {
    Some(match w.entities().ok()?.remains(entity.to_u128())? {
        0 => Remains::Nothing,
        i32::MAX => Remains::Elsewhere,
        count => Remains::Count(count),
    })
}

/// What `write` hands out of `carried`, which loses it: the write runs on a world that takes none.
/// Of a spawn the rest stays; any other write counts as a whole.
pub(super) fn copies(
    stacks: &Stacks,
    write: &mut WriteCall<'_>,
    carried: &mut [Carried],
) -> Copies {
    let mut probe = Probe {
        stacks,
        carried,
        copies: Copies::default(),
    };
    // Every write of the probe is refused; what it was asked to write is what counts.
    let _ = write(&mut probe);
    probe.copies
}

/// A world that takes no write and notes what one hands out of `carried`.
struct Probe<'a> {
    stacks: &'a Stacks,
    carried: &'a mut [Carried],
    copies: Copies,
}

impl Probe<'_> {
    /// Takes up to `count` of `name` from what is carried, of any data without `data`; how many.
    fn take(&mut self, name: &str, data: Option<u64>, count: i32) -> i32 {
        let name = soulshale_data::ident::qualify(name);
        let mut taken = 0;
        for c in self.carried.iter_mut().filter(|c| {
            // Without a name it stands for everything.
            (c.name.is_empty() || c.name == *name)
                && (c.data.is_none() || data.is_none() || c.data == data)
        }) {
            let n = c.count.min(count - taken);
            c.count -= n;
            taken += n;
        }
        if taken > 0 && !self.copies.names.iter().any(|n| *n == *name) {
            self.copies.names.push(name.into_owned());
        }
        taken
    }

    fn name(&mut self, name: &str) -> bool {
        self.take(name, None, 1) > 0
    }

    /// Takes the copies out of saved data; whether `nbt` itself is one.
    fn strip(&mut self, nbt: &mut Compound) -> bool {
        if let Some(stack) = saved_stack(nbt) {
            let name = ItemId(stack.item).name();
            let taken = self.take(name, Some(data_stamp(&stack)), stack.count);
            let Some(Tag::Compound(components)) = nbt.get_mut("components") else {
                nbt.insert("count", Tag::Int(stack.count - taken));
                return taken == stack.count;
            };
            if taken == 0 {
                self.strip(components);
                return false;
            }
            // What the copy holds went with it.
            self.strip(&mut components.clone());
            nbt.insert("count", Tag::Int(stack.count - taken));
            return taken == stack.count;
        }
        let mut copy = false;
        let entries = std::mem::take(nbt)
            .into_entries()
            .filter_map(|(key, mut tag)| {
                let gone = match &mut tag {
                    Tag::String(name) => {
                        copy |= names_a_thing(&key) && self.name(name);
                        false
                    }
                    Tag::Compound(inner) => self.strip(inner),
                    Tag::List(list) => {
                        list.0.retain_mut(|tag| match tag {
                            Tag::Compound(inner) => !self.strip(inner),
                            _ => true,
                        });
                        false
                    }
                    _ => false,
                };
                // The slot of a container, a projectile that is its item.
                copy |= gone && key == "item";
                (!gone).then_some((key, tag))
            });
        let left = entries.collect();
        *nbt = Compound::from_unique(left);
        copy
    }

    /// Data a plugin wrote; what does not read is refused by the world as well.
    fn data(&mut self, nbt: Result<Compound>) {
        if let Ok(mut nbt) = nbt {
            self.strip(&mut nbt);
        }
    }

    fn stack(&mut self, stack: ItemStack) {
        if stack != item_stack::EMPTY {
            self.data(self.stacks.with(stack, |s| crate::items::compound_of(s)));
        }
    }

    fn block(&mut self, state: BlockState) {
        if let Some(state) = crate::blocks::plugin_state(state) {
            self.name(state.block().name());
        }
    }

    fn slots(&mut self, holder: &Holder, first: u32, count: usize) {
        let slots = (first..).take(count);
        let touched = slots.map(|slot| Aspect::HolderSlot(holder.into(), slot));
        self.copies.touched.extend(touched);
    }

    /// A spawn (of the prepared mob `draft`): it goes on without the copies its entity carries,
    /// unless the entity is one itself.
    fn spawned(&mut self, world: WorldHandle, draft: Option<u64>, spec: &SpawnSpec) {
        let Ok((kind, _, mut nbt)) = crate::entities::spawn_data(spec) else {
            return;
        };
        let item = nbt.get("Item").is_some();
        let copy = self.name(kind) | self.strip(&mut nbt);
        let emptied = item && nbt.get("Item").is_none() && !kind.ends_with("item_frame");
        if copy || emptied || self.copies.names.is_empty() {
            return;
        }
        let (kind, pos, yaw, pitch) = (spec.kind, spec.pos, spec.yaw, spec.pitch);
        let nbt = soulshale_nbt::snbt::to_string(&Tag::Compound(nbt));
        self.copies.rest = Some(Box::new(move |w| {
            let spec = SpawnSpec {
                size: soulshale_abi::size_of::<SpawnSpec>(),
                kind,
                pos,
                yaw,
                pitch,
                nbt: Str::new(&nbt),
            };
            match draft {
                Some(draft) => w.spawn_prepared(world, draft, &spec),
                None => EntitiesWrite::spawn(w, world, &spec),
            }
            .map(drop)
        }));
    }

    fn refused<T>(&self) -> Result<T> {
        Err(self.missing_write())
    }
}

impl Owned for Probe<'_> {
    fn handle(&self) -> WorldHandle {
        WorldHandle {
            index: 0,
            generation: 0,
        }
    }

    fn owns(&self, _subject: &Subject) -> bool {
        true
    }

    fn missing_write(&self) -> Error {
        Error::wrong_owner()
    }
}

impl api::EntitiesWrite for Probe<'_> {
    fn spawn(&mut self, world: WorldHandle, spec: &SpawnSpec) -> Result<Uuid> {
        self.spawned(world, None, spec);
        self.refused()
    }

    fn spawn_prepared(&mut self, world: WorldHandle, draft: u64, spec: &SpawnSpec) -> Result<Uuid> {
        self.spawned(world, Some(draft), spec);
        self.refused()
    }

    fn spawn_list(
        &mut self,
        _world: WorldHandle,
        entities: &[u8],
        _offset: BlockPos,
        _flags: u32,
        _out: &mut dyn FnMut(&SpawnedEntity),
    ) -> Result<()> {
        for mut entity in crate::entity_lists::parse(entities).unwrap_or_default() {
            // The type is the `id` of the data.
            self.strip(&mut entity.nbt);
        }
        self.refused()
    }

    fn merge_nbt(&mut self, _entity: Uuid, snbt: &str) -> Result<()> {
        self.data(crate::items::snbt_compound(snbt));
        self.refused()
    }

    fn merge_nbt_bytes(&mut self, _entity: Uuid, nbt: &[u8]) -> Result<()> {
        self.data(crate::items::read_nbt(nbt));
        self.refused()
    }

    fn load_nbt_bytes(&mut self, _entity: Uuid, nbt: &[u8]) -> Result<()> {
        self.data(crate::items::read_nbt(nbt));
        self.refused()
    }
}

impl api::BlocksWrite for Probe<'_> {
    fn set(&mut self, _: WorldHandle, pos: BlockPos, state: BlockState, _: u32) -> Result<bool> {
        self.copies.touched.push(Aspect::block(pos));
        self.block(state);
        self.refused()
    }

    fn set_box(
        &mut self,
        _world: WorldHandle,
        _area: BlockBox,
        states: &[BlockState],
        _mode: u32,
    ) -> Result<u64> {
        for &state in states {
            self.block(state);
        }
        self.refused()
    }

    fn update_state(&mut self, _: WorldHandle, _: BlockPos, spec: &BlockUpdate) -> Result<bool> {
        self.block(spec.state);
        self.refused()
    }

    fn merge_entity_nbt(&mut self, _: WorldHandle, _: BlockPos, snbt: &str) -> Result<()> {
        self.data(crate::items::snbt_compound(snbt));
        self.refused()
    }

    fn merge_entity_nbt_bytes(&mut self, _: WorldHandle, _: BlockPos, nbt: &[u8]) -> Result<()> {
        self.data(crate::items::read_nbt(nbt));
        self.refused()
    }
}

impl api::InventoriesWrite for Probe<'_> {
    fn set_slot(&mut self, holder: Uuid, slot: &str, stack: ItemStack) -> Result<()> {
        let aspect = Aspect::Slot(holder.to_u128(), slot.to_owned());
        self.copies.touched.push(aspect);
        self.stack(stack);
        self.refused()
    }

    fn give(&mut self, _player: Uuid, stack: ItemStack) -> Result<()> {
        self.stack(stack);
        self.refused()
    }

    fn set_menu_slot(&mut self, _player: Uuid, _slot: u32, stack: ItemStack) -> Result<()> {
        self.stack(stack);
        self.refused()
    }

    fn set_menu_cursor(&mut self, _player: Uuid, stack: ItemStack) -> Result<()> {
        self.stack(stack);
        self.refused()
    }

    fn set_slots(&mut self, holder: &Holder, first: u32, stacks: &[ItemStack]) -> Result<()> {
        self.slots(holder, first, stacks.len());
        for &stack in stacks {
            self.stack(stack);
        }
        self.refused()
    }

    fn set_slot_contents(
        &mut self,
        holder: &Holder,
        first: u32,
        contents: &[SlotContent],
    ) -> Result<()> {
        self.slots(holder, first, contents.len());
        for content in contents {
            self.stack(content.stack);
            if content.count > 0
                && let Ok(item) = u16::try_from(content.item)
            {
                self.name(ItemId(item).name());
            }
        }
        self.refused()
    }
}

impl api::AdvancementsRead for Probe<'_> {}
impl api::AiRead for Probe<'_> {}
impl api::AiWrite for Probe<'_> {}
impl api::BlocksRead for Probe<'_> {}
impl api::BossBarsRead for Probe<'_> {}
impl api::BossBarsWrite for Probe<'_> {}
impl api::ChunksRead for Probe<'_> {}
impl api::ChunksWrite for Probe<'_> {}
impl api::CommandsWrite for Probe<'_> {}
impl api::EntitiesRead for Probe<'_> {}
impl api::InventoriesRead for Probe<'_> {}
impl api::MenuTargetsRead for Probe<'_> {}
impl api::MenuTargetsWrite for Probe<'_> {}
impl api::MenuStorageWrite for Probe<'_> {}
impl api::LootRead for Probe<'_> {}
impl api::PlayersRead for Probe<'_> {}
impl api::PlayersWrite for Probe<'_> {}
impl api::RaidsRead for Probe<'_> {}
impl api::RaidsWrite for Probe<'_> {}
impl api::FakePlayersWorld for Probe<'_> {}
impl api::RecipesRead for Probe<'_> {}
impl api::RecipesWrite for Probe<'_> {}
impl api::StructuresRead for Probe<'_> {}
impl api::StructuresWrite for Probe<'_> {}
impl api::WorldsRead for Probe<'_> {}
impl api::WorldsWrite for Probe<'_> {}
