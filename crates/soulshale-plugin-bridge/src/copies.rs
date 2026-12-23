//! What an entity is and carries, and whether a plugin's write hands that out: the transfer guard
//! of removals in events (`docs/architecture/plugin-world-access.md`, "Transfer guard"). Compared
//! are names of items, blocks and entity types, also of what containers hold.

use soulshale_abi::blocks::BlockUpdate;
use soulshale_abi::entities::SpawnSpec;
use soulshale_abi::inventories::{Holder, SlotContent};
use soulshale_abi::{BlockBox, BlockPos, BlockState, ItemStack, Uuid, WorldHandle, item_stack};
use soulshale_data::block::BlockId;
use soulshale_data::entity::ids;
use soulshale_data::item::ItemId;
use soulshale_data::names;
use soulshale_nbt::{Compound, Tag};
use soulshale_plugin_host::api::write_behind::{QueuedWrite, Remains};
use soulshale_plugin_host::api::{self, Error, Owned, Result, Subject};

use super::ReadWorld;
use crate::Stacks;

/// The names of what `entity` is and carries, for [`hands_out`]; `None` for a mob or player (what
/// it drops is not known before) and an entity that cannot be read.
pub(super) fn carried<W: ReadWorld + ?Sized>(w: &W, entity: Uuid) -> Option<Vec<String>> {
    let entities = w.entities().ok()?;
    let id = entities.store.by_uuid(entity.to_u128())?;
    let kind = entities.store.get(id)?.kind();
    if kind == ids::PLAYER || kind == ids::LEASH_KNOT || entities.mob(id).is_some() {
        return None;
    }
    let data = crate::game_data_of(w);
    let nbt = soulshale_command_exec::entity_nbt(data.as_deref(), entities, id)?;
    let mut carried = Vec::new();
    // An item entity and a falling block are only what they carry.
    if kind != ids::ITEM && kind != ids::FALLING_BLOCK {
        carried.push(kind.name().to_owned());
        // A command block and a spawner minecart break into a plain one.
        if kind.name().ends_with("_minecart") {
            carried.push(names::item::MINECART.to_owned());
        }
    }
    names_in(&nbt, &mut |name| {
        let name = soulshale_data::ident::qualify(name);
        if ItemId::by_name(&name).is_some() || BlockId::by_name(&name).is_some() {
            carried.push(name.into_owned());
        }
        false
    });
    Some(carried)
}

/// What the game left of `entity` ([`Owned::remains`]).
pub(super) fn remains<W: ReadWorld + ?Sized>(w: &W, entity: Uuid) -> Option<Remains> {
    let elsewhere = w.entities().ok()?.remains(entity.to_u128())?;
    Some(if elsewhere {
        Remains::Elsewhere
    } else {
        Remains::Nothing
    })
}

/// Whether `write` hands out something named in `carried`: it runs on a world that takes no write.
pub(super) fn hands_out(stacks: &Stacks, write: &mut QueuedWrite, carried: &[String]) -> bool {
    let mut probe = Probe {
        stacks,
        carried,
        found: false,
    };
    // Every write of the probe is refused; what it was asked to write is what counts.
    let _ = write(&mut probe);
    probe.found
}

/// Calls `found` with the item and block names in `nbt` until it answers `true`; whether it did. A
/// block state is only its name when it is the block's default one.
fn names_in(nbt: &Compound, found: &mut dyn FnMut(&str) -> bool) -> bool {
    nbt.iter().any(|(key, tag)| match tag {
        Tag::String(name) => {
            matches!(key, "id" | "Name" | "BlockState" | "block_state") && found(name)
        }
        Tag::Compound(inner) => names_in(inner, found),
        Tag::List(list) => list.0.iter().any(|tag| match tag {
            Tag::Compound(inner) => names_in(inner, found),
            _ => false,
        }),
        _ => false,
    })
}

/// A world that takes no write and notes whether one hands out something of `carried`.
struct Probe<'a> {
    stacks: &'a Stacks,
    carried: &'a [String],
    found: bool,
}

impl Probe<'_> {
    fn name(&mut self, name: &str) {
        let name = soulshale_data::ident::qualify(name);
        self.found |= self.carried.iter().any(|c| *c == *name);
    }

    fn nbt(&mut self, nbt: &Compound) {
        let carried = self.carried;
        self.found |= names_in(nbt, &mut |name| {
            let name = soulshale_data::ident::qualify(name);
            carried.iter().any(|c| *c == *name)
        });
    }

    /// Data a plugin wrote; what does not read is refused by the world as well.
    fn data(&mut self, nbt: Result<Compound>) {
        if let Ok(nbt) = nbt {
            self.nbt(&nbt);
        }
    }

    fn stack(&mut self, stack: ItemStack) {
        if stack != item_stack::EMPTY
            && let Ok(nbt) = self
                .stacks
                .with(stack, |stack| crate::items::compound_of(stack))
        {
            self.nbt(&nbt);
        }
    }

    fn block(&mut self, state: BlockState) {
        if let Some(state) = crate::blocks::plugin_state(state) {
            self.name(state.block().name());
        }
    }

    fn spawned(&mut self, spec: &SpawnSpec) {
        if let Ok((kind, _, nbt)) = crate::entities::spawn_data(spec) {
            self.name(kind);
            self.nbt(&nbt);
        }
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
    fn spawn(&mut self, _world: WorldHandle, spec: &SpawnSpec) -> Result<Uuid> {
        self.spawned(spec);
        self.refused()
    }

    fn spawn_prepared(
        &mut self,
        _world: WorldHandle,
        _draft: u64,
        spec: &SpawnSpec,
    ) -> Result<Uuid> {
        self.spawned(spec);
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
    fn set(&mut self, _: WorldHandle, _: BlockPos, state: BlockState, _: u32) -> Result<bool> {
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
    fn set_slot(&mut self, _holder: Uuid, _slot: &str, stack: ItemStack) -> Result<()> {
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

    fn set_slots(&mut self, _holder: &Holder, _first: u32, stacks: &[ItemStack]) -> Result<()> {
        for &stack in stacks {
            self.stack(stack);
        }
        self.refused()
    }

    fn set_slot_contents(
        &mut self,
        _holder: &Holder,
        _first: u32,
        contents: &[SlotContent],
    ) -> Result<()> {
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
