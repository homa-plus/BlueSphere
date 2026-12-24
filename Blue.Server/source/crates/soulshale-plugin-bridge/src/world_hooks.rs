//! The game hooks a level keeps: one world's plugin hooks and its slot of queued plugin writes.

use std::sync::Arc;

use soulshale_base::BlockPos;
use soulshale_data::block::BlockState;
use soulshale_game::entities::Entities;
use soulshale_game::hooks::{GameHooks, HookWorld, LentLevel, LentMenu, LentPlay, LentWrites};
use soulshale_game::level::Level;
use soulshale_plugin_host::PluginHost;
use soulshale_server_state::WorldId;
use soulshale_server_state::level::SpawnReader;
use soulshale_server_state::parts::WorldState;

use crate::{Hooks, PluginParts, Stacks, world_slots};

/// The game hooks a level keeps ([`soulshale_game::level::Level::set_hooks`]): the hooks of
/// one world, owning a handle of the plugin host.
#[derive(Debug)]
pub struct WorldHooks {
    host: PluginHost,
    world: u32,
    generation: u32,
    stacks: Arc<Stacks>,
    spawn: SpawnReader,
    /// The world's own spawn, shared with its level.
    own_spawn: soulshale_game::level::OwnSpawn,
    values: Arc<soulshale_game::level::WorldValues>,
    /// The world's slot: the world owns it through its hooks.
    slot: Arc<world_slots::WorldSlot>,
    tags: soulshale_command_exec::systems::SharedTags,
}

/// The world goes: the threads waiting for it get no world ([`soulshale_handover::Refused::Closed`],
/// `NOT_FOUND` for the plugin, as Paper answers for an unloaded world). Not left to the slot's
/// own drop: each waiting thread keeps the slot alive while it waits, so it would wait forever.
impl Drop for WorldHooks {
    fn drop(&mut self) {
        self.slot.handover.close();
    }
}

impl WorldHooks {
    /// With the level's own spawn ([`soulshale_game::level::Level::own_spawn`]): the views of
    /// events without the level read it.
    #[must_use]
    pub fn with_own_spawn(mut self, own_spawn: soulshale_game::level::OwnSpawn) -> Self {
        self.slot.share_spawn(own_spawn.clone());
        self.own_spawn = own_spawn;
        self
    }

    /// With the level's generator and build heights: threads search them without the world
    /// ([`world_slots::WorldSlot::published_terrain`]).
    #[must_use]
    pub fn with_terrain(
        self,
        generation: Option<soulshale_game::level::Generation>,
        heights: (i32, i32),
    ) -> Self {
        self.slot.share_terrain(world_slots::PublishedTerrain {
            generation,
            heights,
        });
        self
    }

    /// The hooks of the world `world`.
    pub fn new(plugin: &PluginParts, state: &WorldState, world: WorldId) -> Self {
        let generation = state.dimensions.generation(world).unwrap_or(0);
        WorldHooks {
            host: plugin.plugins.clone(),
            world: u32::from(world.0),
            generation,
            stacks: Arc::clone(&plugin.item_stacks),
            spawn: state.level.spawn_reader().clone(),
            own_spawn: soulshale_game::level::OwnSpawn::default(),
            values: Arc::clone(state.values(world)),
            slot: plugin.worlds.open(
                world,
                state.dimensions.name(world).unwrap_or("?"),
                generation,
            ),
            tags: plugin.tags.clone(),
        }
    }

    fn hooks(&self) -> Hooks<'_> {
        Hooks {
            packet_frame: None,
            host: &self.host,
            world: self.world,
            generation: self.generation,
            stacks: &self.stacks,
            spawn: &self.spawn,
            own_spawn: Some(&self.own_spawn),
            values: &self.values,
            slot: world_slots::SlotRef::Borrowed(&self.slot),
            tags: &self.tags,
        }
    }
}

impl GameHooks for WorldHooks {
    fn wants(&self, kind: soulshale_game::hooks::EventKind) -> bool {
        self.hooks().wants(kind)
    }

    fn watches_removal(&self, uuid: u128) -> bool {
        self.host.removal_watched(uuid)
    }

    fn plugin_writes(&self) -> Option<&dyn std::any::Any> {
        Some(&self.slot.writes)
    }

    fn safe_point_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        Some(Arc::clone(self.slot.due()))
    }

    fn phase_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        Some(Arc::clone(self.slot.phase()))
    }

    fn safe_point(&self, level: &mut Level, held: Option<u128>) {
        let hooks = self.hooks();
        let mut lent = LentLevel {
            level,
            writes: LentWrites::WorldAndEntities,
            player: None,
            attributes: None,
        };
        let mut view = hooks.lent_view(&mut lent);
        // Writes the view cannot make (they need the world's ports) wait for the phase.
        view.behind = None;
        self.slot.safe_point(&mut view, false, held);
    }

    fn while_loading(&self, level: &mut Level, run: &mut dyn FnMut()) {
        let hooks = self.hooks();
        let mut lent = LentLevel {
            level,
            writes: LentWrites::PluginData,
            player: None,
            attributes: None,
        };
        let mut view = hooks.lent_view(&mut lent);
        self.host.hold_for_generators(&mut view, run);
    }

    fn event(&self, world: HookWorld<'_>, event: &mut soulshale_game::hooks::Event) {
        GameHooks::event(&self.hooks(), world, event);
    }

    fn item_damage(
        &self,
        world: HookWorld<'_>,
        event: &mut soulshale_game::hooks::Event,
        stack: &soulshale_game::item::ItemStack,
    ) {
        self.hooks().item_damage(world, event, stack);
    }

    fn event_entities(
        &self,
        level: Option<&Level>,
        entities: &mut Entities,
        event: &mut soulshale_game::hooks::Event,
    ) {
        self.hooks().event_entities(level, entities, event);
    }

    fn advancement_done(
        &self,
        world: HookWorld<'_>,
        player: u128,
        advancement: &str,
        message: &str,
    ) -> Option<soulshale_game::hooks::NewText> {
        self.hooks()
            .advancement_done(world, player, advancement, message)
    }

    fn event_spawn(
        &self,
        world: HookWorld<'_>,
        event: &mut soulshale_game::hooks::Event,
        data: &mut soulshale_nbt::Compound,
    ) {
        self.hooks().event_spawn(world, event, data);
    }

    fn physics_batch(
        &self,
        level: &mut soulshale_game::level::Level,
        read_only: bool,
        source: BlockState,
        entries: &mut [soulshale_game::hooks::PhysicsEntry],
    ) -> Option<usize> {
        GameHooks::physics_batch(&self.hooks(), level, read_only, source, entries)
    }

    fn event_lent(
        &self,
        world: HookWorld<'_>,
        event: &mut soulshale_game::hooks::Event,
        player: u128,
        lent: &mut dyn LentMenu,
    ) {
        let frame = self.stacks.frame.get().and_then(std::sync::Weak::upgrade);
        let mut hooks = self.hooks();
        if let Some(frame) = &frame {
            hooks = hooks.with_frame(&**frame);
        }
        hooks.event_lent(world, event, player, lent);
    }

    fn event_level(&self, lent: &mut LentLevel<'_>, event: &mut soulshale_game::hooks::Event) {
        GameHooks::event_level(&self.hooks(), lent, event);
    }

    fn shared_inventory_changed(&self) {
        self.stacks.link_inventory(self.world);
    }

    fn queue_menu_click(&self, player: u128) -> bool {
        self.stacks
            .containers
            .clicks
            .get()
            .is_some_and(|tx| tx.send((self.world, player)).is_ok())
    }

    fn deferred_writes(&self) -> u64 {
        self.host.same_tick_world_tasks()
    }

    fn writes_wait(&self, player: u128) -> bool {
        self.slot.writes.waits_for(player)
    }

    fn item_use(&self, player: u128, step: soulshale_game::hooks::ItemUse<'_>) {
        self.hooks().item_use(player, step);
    }

    fn removal_waits(&self, entity: u128) -> bool {
        self.slot.writes.removal_waits(entity)
    }

    fn slots_wait(&self, pos: soulshale_base::BlockPos) -> bool {
        self.slot.writes.block_slots_wait(pos.x, pos.y, pos.z)
    }

    fn entity_damage(
        &self,
        world: soulshale_game::hooks::DamageWorld<'_>,
        entity: u128,
        entity_type: &str,
        damage_type: &str,
        amount: f32,
        reductions: &soulshale_game::hooks::DamageReductions,
        by: &soulshale_game::hooks::DamagedBy,
    ) -> Option<f32> {
        self.hooks().entity_damage(
            world,
            entity,
            entity_type,
            damage_type,
            amount,
            reductions,
            by,
        )
    }

    fn event_play(&self, lent: &mut dyn LentPlay, event: &mut soulshale_game::hooks::Event) {
        self.hooks().event_play(lent, event);
    }

    fn block_place(
        &self,
        play: &mut dyn LentPlay,
        player: u128,
        pos: BlockPos,
        state: BlockState,
        placed: &soulshale_game::hooks::BlockPlaced<'_>,
    ) -> bool {
        self.hooks().block_place(play, player, pos, state, placed)
    }

    fn bed_enter(
        &self,
        world: HookWorld<'_>,
        player: u128,
        pos: BlockPos,
        state: BlockState,
    ) -> bool {
        self.hooks().bed_enter(world, player, pos, state)
    }

    fn bed_leave(&self, world: HookWorld<'_>, player: u128, pos: BlockPos, state: BlockState) {
        self.hooks().bed_leave(world, player, pos, state);
    }

    fn spawn_change(
        &self,
        world: HookWorld<'_>,
        player: u128,
        pos: BlockPos,
        state: BlockState,
    ) -> bool {
        self.hooks().spawn_change(world, player, pos, state)
    }

    fn player_death(
        &self,
        world: soulshale_game::hooks::DamageWorld<'_>,
        player: u128,
        damage_type: &str,
        killer: Option<u128>,
        death: &mut soulshale_game::hooks::Death,
    ) {
        self.hooks()
            .player_death(world, player, damage_type, killer, death);
    }

    fn entity_dying(
        &self,
        level: Option<&Level>,
        entities: &mut Entities,
        dying: &mut soulshale_game::hooks::Dying,
    ) {
        self.hooks().entity_dying(level, entities, dying);
    }

    fn entity_death(
        &self,
        world: HookWorld<'_>,
        entity: u128,
        entity_type: &str,
        damage_type: &str,
        killer: Option<u128>,
    ) {
        self.hooks()
            .entity_death(world, entity, entity_type, damage_type, killer);
    }

    fn player_interact(
        &self,
        world: HookWorld<'_>,
        player: u128,
        action: u32,
        hand: u32,
        item: &soulshale_game::item::ItemStack,
        block: Option<soulshale_game::hooks::InteractBlock>,
        click: soulshale_game::hooks::Click,
    ) -> soulshale_game::hooks::Click {
        self.hooks()
            .player_interact(world, player, action, hand, item, block, click)
    }

    fn player_interact_level(
        &self,
        lent: &mut dyn LentPlay,
        player: u128,
        action: u32,
        hand: u32,
        item: &soulshale_game::item::ItemStack,
        block: Option<soulshale_game::hooks::InteractBlock>,
        click: soulshale_game::hooks::Click,
    ) -> soulshale_game::hooks::Click {
        self.hooks()
            .player_interact_level(lent, player, action, hand, item, block, click)
    }

    fn structures_locate(
        &self,
        world: HookWorld<'_>,
        locate: &mut soulshale_game::level::StructuresLocate,
    ) {
        self.hooks().structures_locate(world, locate);
    }
}
