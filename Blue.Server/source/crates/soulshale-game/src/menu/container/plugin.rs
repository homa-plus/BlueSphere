//! Plugin menus (`inventories.open_menu`): menus whose container slots belong to no block, either
//! the menu's own or those of a plugin container ([`SharedContainer`]) that the menus of all its
//! viewers show and change together, like the `SimpleContainer` behind a plugin's inventory on
//! Paper.

use soulshale_data::names;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use soulshale_base::BlockPos;
use soulshale_protocol::packets::play::clientbound::OpenScreen;
use soulshale_protocol::packets::play::serverbound::ContainerInput;
use soulshale_protocol::text::Component;
use soulshale_world::entity::EntityId;

use super::{
    ContainerMenu, ContainerView, MenuKind, MenuRequest, PluginSlots, Storage, close, open_with,
    slot_item, with_player, with_view,
};
use crate::inventory::Drop;
use crate::item::ItemStack;
use crate::menu::{ClickContext, MenuSlots};
use crate::sink::PacketSink;
use crate::state::{Entities, Level};

pub use crate::state::menu::container::plugin::{SharedContainer, SharedItems};

impl SharedContainer {
    /// A container of `size` empty slots.
    pub fn new(size: usize) -> Arc<SharedContainer> {
        Arc::new(SharedContainer {
            items: Mutex::new(SharedItems {
                items: vec![ItemStack::EMPTY; size],
                version: 1,
                contributions: None,
            }),
            max_stack: AtomicU32::new(crate::menu::CONTAINER_MAX.unsigned_abs()),
        })
    }

    /// Bukkit's `Inventory.getMaxStackSize`: what a plugin set, else 99.
    pub fn max_stack(&self) -> u32 {
        self.max_stack.load(Ordering::Relaxed)
    }

    /// Bukkit's `Inventory.setMaxStackSize`: the slots of the menus over it take no more.
    /// Lowering it shortens no stack.
    pub fn set_max_stack(&self, max: u32) {
        self.max_stack.store(max, Ordering::Relaxed);
    }

    /// The most items of `stack` one slot takes.
    pub fn room_for(&self, stack: &ItemStack) -> i32 {
        i32::try_from(self.max_stack())
            .unwrap_or(i32::MAX)
            .min(crate::item::max_stack_size(stack))
    }

    /// Its slots, locked.
    pub fn lock(&self) -> MutexGuard<'_, SharedItems> {
        self.items.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The number of slots.
    pub fn size(&self) -> usize {
        self.lock().items.len()
    }

    /// The version of its slots.
    pub fn version(&self) -> u64 {
        self.lock().version
    }

    /// A copy of the stack in a slot; `None` outside the container.
    pub fn get(&self, slot: usize) -> Option<ItemStack> {
        self.lock().items.get(slot).cloned()
    }

    /// Puts a stack into a slot; `false` outside the container. Writing the stack the slot
    /// already holds changes nothing, not even the version (open menus keep their click).
    pub fn set(&self, slot: usize, stack: ItemStack) -> bool {
        let mut items = self.lock();
        let Some(old) = items.items.get(slot) else {
            return false;
        };
        if *old == stack {
            return true;
        }
        items.replace(slot, stack, None);
        items.version += 1;
        true
    }
}

/// Takes the plugin container's slots over into a menu that shows one, when they changed.
pub(crate) fn pull(menu: &mut ContainerMenu) {
    if let Some(shared) = &menu.shared {
        let items = shared.lock();
        if items.version != menu.shared_version {
            menu.local.clone_from(&items.items);
            menu.shared_version = items.version;
        }
    }
}

/// After handlers had the menu lent, whose container slots were `before`: what they wrote into
/// them goes into the shared container, whose stacks as they are now the menu then shows.
pub(crate) fn settle(menu: &mut ContainerMenu, before: &[ItemStack]) {
    let Some(shared) = menu.shared.clone() else {
        return;
    };
    let mut items = shared.lock();
    let mut changed = false;
    for (i, (now, old)) in menu.local.iter().zip(before).enumerate() {
        if now != old && i < items.items.len() {
            items.replace(i, now.clone(), None);
            changed = true;
        }
    }
    items.version += u64::from(changed);
    menu.local.clone_from(&items.items);
    menu.shared_version = items.version;
}

/// Runs `f` on a menu with its plugin container locked: the menu starts from the container's
/// slots and what `f` changes goes back. `f` must not call plugins.
pub(crate) fn locked<R>(
    view: &mut ContainerView<'_>,
    player_action: bool,
    f: impl FnOnce(&mut ContainerView<'_>) -> R,
) -> R {
    update(view, player_action, |view| (f(view), None))
}

fn update<R>(
    view: &mut ContainerView<'_>,
    player_action: bool,
    f: impl FnOnce(&mut ContainerView<'_>) -> (R, Option<usize>),
) -> R {
    let Some(shared) = view.menu.shared.clone() else {
        return super::detached::with_halves(view, player_action, f);
    };
    let mut items = shared.lock();
    if items.version != view.menu.shared_version {
        view.menu.local.clone_from(&items.items);
        view.menu.shared_version = items.version;
    }
    let (result, swap) = f(view);
    if view.menu.local != items.items || swap.is_some() {
        items.commit(
            view.level,
            &view.menu.local,
            player_action.then_some(view.menu.player),
            swap,
        );
    }
    view.menu.shared_version = items.version;
    result
}

/// [`crate::menu::click`] on an open container menu; on a plugin container's menu with the
/// container locked.
pub fn click(
    data: Option<&soulshale_gamedata::GameData>,
    view: &mut ContainerView<'_>,
    slot: i16,
    button: i8,
    input: ContainerInput,
    ctx: ClickContext,
    drops: &mut Vec<Drop>,
) {
    if input == ContainerInput::Swap
        && matches!(view.menu.storage,Storage::Player(id,false) if Some(id)==view.menu.opener)
        && (0..9).contains(&button)
        && slot == i16::from(button)
    {
        return;
    }
    // Both parts of the menu show the player's own slots: a drag fills each of them once.
    if input == ContainerInput::QuickCraft
        && matches!(view.menu.storage, Storage::Player(id, false) if Some(id) == view.menu.opener)
        && let Some(source) = usize::try_from(slot).ok().and_then(|s| view.menu.source(s))
        && view
            .menu
            .state
            .quickcraft_slots
            .iter()
            .any(|&s| view.menu.source(s) == Some(source))
    {
        return;
    }
    let version = view.menu.shared_version;
    let halves = super::detached::versions(view.menu);
    let deposit = input != ContainerInput::QuickCraft || view.menu.state.quickcraft_type != 2;
    update(view, deposit, |view| {
        if view.menu.shared_version != version || super::detached::versions(view.menu) != halves {
            return ((), None);
        }
        // A hotbar swap replaces the whole stack even when both stacks compare equal.
        let swap = if input == ContainerInput::Swap
            && (version != 0 || halves != [0; 2])
            && view.menu.state.quickcraft_status == 0
            && matches!(button, 0..=8 | 40)
            && let (Ok(i), Ok(hotbar)) = (usize::try_from(slot), usize::try_from(button))
            && i < view.menu.kind.container_slots()
            && !view.inv.get(hotbar).is_empty()
            && view.item(i).same_item_same_components(view.inv.get(hotbar))
            && view.may_place(data, i, view.inv.get(hotbar))
            && view.may_pickup(data, i)
        {
            Some(i)
        } else {
            None
        };
        crate::menu::click(data, view, slot, button, input, ctx, drops);
        ((), swap)
    });
}

/// The menu type of a plugin menu (`menu_open`) by its `minecraft:menu` name.
pub fn plugin_kind(name: &str) -> Option<MenuKind> {
    Some(match name {
        names::menu::GENERIC_9X1 => MenuKind::Generic { rows: 1 },
        names::menu::GENERIC_9X2 => MenuKind::Generic { rows: 2 },
        names::menu::GENERIC_9X3 => MenuKind::Generic { rows: 3 },
        names::menu::GENERIC_9X4 => MenuKind::Generic { rows: 4 },
        names::menu::GENERIC_9X5 => MenuKind::Generic { rows: 5 },
        names::menu::GENERIC_9X6 => MenuKind::Generic { rows: 6 },
        names::menu::JUKEBOX => MenuKind::Jukebox,
        names::menu::GENERIC_3X3 => MenuKind::Dispenser,
        names::menu::CRAFTER_3X3 => MenuKind::Crafter,
        names::recipe::FURNACE => MenuKind::Furnace(crate::recipe::CookingKind::Smelting),
        names::recipe::SMOKER => MenuKind::Furnace(crate::recipe::CookingKind::Smoking),
        names::recipe::BLAST_FURNACE => MenuKind::Furnace(crate::recipe::CookingKind::Blasting),
        names::menu::BREWING_STAND => MenuKind::BrewingStand,
        names::menu::LECTERN => MenuKind::Lectern,
        names::menu::BEACON => MenuKind::Beacon,
        names::menu::ENCHANTMENT => MenuKind::Enchantment,
        names::menu::HOPPER => MenuKind::Hopper,
        names::menu::SHULKER_BOX => MenuKind::ShulkerBox,
        // Workstations that need no block (Paper's `MenuType.create`): they work as at a block
        // and give their inputs back when they close.
        names::menu::ANVIL => MenuKind::Anvil,
        names::menu::CRAFTING => MenuKind::Crafting,
        names::menu::GRINDSTONE => MenuKind::Grindstone,
        names::menu::STONECUTTER => MenuKind::Stonecutter,
        names::menu::SMITHING => MenuKind::Smithing,
        names::menu::LOOM => MenuKind::Loom,
        names::menu::CARTOGRAPHY_TABLE => MenuKind::CartographyTable,
        _ => return None,
    })
}

/// Opens a plugin menu (`menu_open`) like `ServerPlayer.openMenu`: the open menu closes, the
/// screen opens with `title` and the contents are sent. Its container slots are the menu's own
/// (`items`, padded or cut to the menu's size); nothing is saved and they are gone when it
/// closes. Returns the container id; `None` when the player is not in the level.
pub fn open_plugin(
    level: &mut Level,
    player: EntityId,
    kind: MenuKind,
    title: Component,
    mut items: Vec<ItemStack>,
) -> Option<i32> {
    items.resize(kind.container_slots(), ItemStack::EMPTY);
    open_plugin_menu(level, player, kind, title, PluginSlots::Own(items))
}

/// [`open_plugin`] of a grindstone or loom that belongs to no place
/// ([`ContainerMenu::placeless`]).
pub fn open_placeless(
    level: &mut Level,
    player: EntityId,
    kind: MenuKind,
    title: Component,
    items: Vec<ItemStack>,
) -> Option<i32> {
    let id = open_plugin(level, player, kind, title, items)?;
    with_player(level, player, |inv, _, _, _, _, _| {
        inv.container.as_mut()?.placeless = true;
        Some(id)
    })
    .flatten()
}

/// Opens a plugin menu over a plugin container (as [`open_plugin`]); `None` also when the
/// container has fewer slots than the menu, which shows the first of them. A workstation's menu
/// is only its screen ([`MenuKind::Screen`]).
pub fn open_shared(
    level: &mut Level,
    player: EntityId,
    kind: MenuKind,
    title: Component,
    container: &Arc<SharedContainer>,
) -> Option<i32> {
    let kind = kind.over_container();
    if kind == MenuKind::Merchant || container.size() < kind.container_slots() {
        return None;
    }
    open_plugin_menu(level, player, kind, title, PluginSlots::Shared(container))
}

fn open_plugin_menu(
    level: &mut Level,
    player: EntityId,
    kind: MenuKind,
    title: Component,
    slots: PluginSlots<'_>,
) -> Option<i32> {
    // Where Paper's menu types without a location work: the bookshelves, sounds and experience
    // of a workstation are those of the player's block.
    let pos = level.entities.store.get(player)?.pos();
    let request = MenuRequest {
        player: Some(player),
        menu: kind,
        storage: Storage::Local,
        title,
        pos: BlockPos::containing(pos.x, pos.y, pos.z),
        block: soulshale_data::block::ids::AIR,
    };
    with_player(level, player, |inv, level, who, _, drops, sink| {
        open_with(inv, level, request, who, drops, sink, Some(slots));
        let menu = inv.container.as_mut().filter(|m| m.plugin)?;
        Some(menu.state.container_id)
    })
    .flatten()
}

/// What a block's menu does before a player sees it, for the [`open_bound`] of the same
/// `session` (not 0) that follows: its lock, its loot table and a crafter's first results, with
/// their events.
/// Whether the block may open; `None` when it or the player is gone.
pub fn prepare_bound(
    level: &mut Level,
    player: EntityId,
    name: &str,
    pos: BlockPos,
    session: u64,
) -> Option<bool> {
    let mut request = bound_request(level, Some(player), name, Component::text(""), pos)?;
    // The locked message names the block, not the plugin's title.
    if let Some(own) = level
        .loaded_block(pos)
        .and_then(|state| crate::block::container::menu_provider(level, state, pos))
    {
        request.title = own.title;
    }
    with_player(level, player, |inv, level, who, _, _, sink| {
        super::prepare_with(inv, level, &request, who, session, sink)
    })
}

/// Bind a plugin view to live slots. Resolve the block again after the plugin's open event:
/// the container may have gone away or a chest may have acquired a second half. What
/// [`prepare_bound`] did for the `session` is not done again.
pub fn open_bound(
    level: &mut Level,
    player: EntityId,
    name: &str,
    title: Component,
    pos: BlockPos,
    session: u64,
) -> Option<i32> {
    let request = bound_request(level, Some(player), name, title, pos)?;
    let ender = name == names::block::ENDER_CHEST;
    let kind = request.menu;
    with_player(level, player, |inv, level, who, _, drops, sink| {
        inv.prepared.take_if(|p| p.session != session);
        open_with(
            inv,
            level,
            request,
            who,
            drops,
            sink,
            ender.then(|| PluginSlots::Own(Vec::new())),
        );
        let menu = inv.container.as_ref()?;
        (menu.kind == kind && menu.pos == pos).then_some(menu.state.container_id)
    })
    .flatten()
}

pub(super) fn bound_request(
    level: &Level,
    player: Option<EntityId>,
    name: &str,
    title: Component,
    pos: BlockPos,
) -> Option<MenuRequest> {
    let ender = name == names::block::ENDER_CHEST;
    let request = if ender {
        MenuRequest {
            player,
            menu: MenuKind::Generic { rows: 3 },
            storage: Storage::Ender(pos),
            title,
            pos,
            block: soulshale_data::block::ids::AIR,
        }
    } else {
        let state = level.loaded_block(pos)?;
        let kind = match name {
            names::menu::ENCHANTMENT => Some(MenuKind::Enchantment),
            _ => plugin_kind(name),
        };
        let special = match (name, level.block_entity(pos)) {
            (names::menu::GENERIC_9X3, Some(crate::level::BlockEntity::Container(c)))
                if c.items.len() == 27 =>
            {
                Some(MenuKind::Generic { rows: 3 })
            }
            (names::menu::CRAFTER_3X3, Some(crate::level::BlockEntity::Crafter(_))) => {
                Some(MenuKind::Crafter)
            }
            (names::block_entity_type::LECTERN, Some(crate::level::BlockEntity::Lectern(l)))
                if !l.book.is_empty() =>
            {
                Some(MenuKind::Lectern)
            }
            _ => None,
        };
        if let Some(menu) =
            special.or_else(|| kind.filter(|k| k.is_workstation() || *k == MenuKind::Crafting))
        {
            MenuRequest {
                player,
                menu,
                storage: if special.is_some() {
                    Storage::Block(pos)
                } else {
                    Storage::Local
                },
                title,
                pos,
                block: state.block(),
            }
        } else {
            let mut request = crate::block::container::menu_provider(level, state, pos)?;
            if request.menu.name() != name
                || !matches!(request.storage, Storage::Block(_) | Storage::Double(_, _))
            {
                return None;
            }
            request.player = player;
            request.title = title;
            request
        }
    };
    Some(request)
}

/// Opens a plugin's merchant menu over `offers` (Bukkit's `openMerchant` of a merchant of
/// `Server.createMerchant`): trades work as Vanilla's and count the offers' uses, without
/// levels or experience of a villager. Returns the container id as [`open_plugin`].
pub fn open_merchant(
    level: &mut Level,
    player: EntityId,
    title: Component,
    offers: soulshale_gamedata::trading::MerchantOffers,
) -> Option<i32> {
    let id = open_plugin(level, player, MenuKind::Merchant, title, Vec::new())?;
    with_player(level, player, |inv, _, _, _, _, _| {
        let menu = inv
            .container
            .as_mut()
            .filter(|m| m.kind == MenuKind::Merchant)?;
        menu.merchant.own = Some(Box::new(offers));
        menu.merchant.send_offers = true;
        Some(id)
    })
    .flatten()
}

/// Replaces the offers of the player's open plugin merchant menu: it makes its result again
/// and sends them. `None` without one.
pub fn set_own_offers(
    level: &mut Level,
    player: EntityId,
    offers: soulshale_gamedata::trading::MerchantOffers,
) -> Option<()> {
    with_player(level, player, |inv, _, _, _, _, _| {
        let menu = inv
            .container
            .as_mut()
            .filter(|m| m.kind == MenuKind::Merchant && m.merchant.own.is_some())?;
        menu.merchant.own = Some(Box::new(offers));
        crate::menu::merchant::offers_replaced(menu);
        Some(())
    })
    .flatten()
}

/// The offers of the player's open plugin merchant menu with their uses; `None` without one.
pub fn own_offers(
    ents: &Entities,
    player: EntityId,
) -> Option<soulshale_gamedata::trading::MerchantOffers> {
    let menu = super::open_container(ents, player)?;
    menu.merchant.own.as_deref().cloned()
}

/// Runs `f` on the slots of a player's open menu (its inventory menu when no container is
/// open) with its packet sink. `None` when the player is not in the level.
pub fn with_open_menu<R>(
    level: &mut Level,
    player: EntityId,
    f: impl FnOnce(&mut dyn MenuSlots, &dyn PacketSink) -> R,
) -> Option<R> {
    with_player(level, player, |inv, level, _, pos, _, sink| {
        if inv.container.is_some() {
            // A parked trade's payments and a beacon's single payment belong to the
            // viewer. Editing them must never resolve an entity id in the home world.
            let parked = inv.container.as_mut().and_then(|menu| {
                if matches!(menu.kind, MenuKind::Merchant | MenuKind::Beacon) {
                    menu.remote.take()
                } else {
                    None
                }
            });
            let result = with_view(inv, level, pos, None, None, |view| {
                locked(view, false, |view| f(view, sink))
            });
            if let Some(queue) = parked
                && let Some(menu) = inv.container.as_mut()
            {
                menu.remote = Some(queue);
                if menu.kind == MenuKind::Merchant {
                    crate::menu::merchant::offers_replaced(menu);
                }
            }
            result
        } else {
            Some(f(inv, sink))
        }
    })
    .flatten()
}

/// `CRAFT_PREPARE` of the crafting result a plugin's change to the grid of the player's open
/// menu computed (its 2 × 2 grid without a container), at once as `slotsChanged` does.
pub fn craft_prepare_now(
    level: &mut Level,
    player: EntityId,
    hooks: &dyn crate::hooks::GameHooks,
    uuid: u128,
) {
    let Some(container) = level
        .entities
        .player(player)
        .map(|p| p.inventory.container.is_some())
    else {
        return;
    };
    // The result goes out with it, so the player's tick does not ask the plugins again.
    if container {
        with_player(level, player, |inv, level, _, pos, _, sink| {
            // The crafting table's handlers ran when the plugin's change computed the result.
            with_view(inv, level, pos, None, None, |view| {
                if view.menu.kind == MenuKind::Crafting {
                    view.flush_result_updates(sink);
                }
            });
        });
        return;
    }
    // The handlers of the 2 × 2 grid read the level with the player in it, as in its tick.
    let world = crate::hooks::HookWorld::of(level);
    let prepared = level.entities.player(player).and_then(|p| {
        p.inventory
            .craft_prepared(level.game_data(), hooks, world, uuid)
    });
    if let Some(p) = level.entities.player_mut(player) {
        if let Some(new) = prepared {
            p.inventory.set_craft_prepared(new);
        }
        let sink = Arc::clone(&p.connection.sink);
        p.inventory.flush_result_updates(sink.as_ref());
    }
}

/// The stack in a slot of a player's open menu (its inventory menu when no container is
/// open); `None` when the player is not in the level or the menu has no such slot. `ents` are
/// the entities of `level`, which an event may lend apart from it.
pub fn open_menu_item(
    level: &Level,
    ents: &Entities,
    player: EntityId,
    slot: usize,
) -> Option<ItemStack> {
    let inv = &ents.player(player)?.inventory;
    match inv.container.as_deref() {
        Some(menu) if slot < menu.kind.container_slots() && menu.shared.is_some() => {
            menu.shared.as_ref().and_then(|s| s.get(slot))
        }
        Some(menu) => {
            (slot < menu.slot_count()).then(|| slot_item(menu, inv, (level, ents), slot).clone())
        }
        None => (slot < inv.slot_count()).then(|| MenuSlots::item(inv, slot).clone()),
    }
}

/// The number of slots of a player's open menu (its inventory menu when no container is
/// open); `None` when the player is not in the level.
pub fn open_menu_size(ents: &Entities, player: EntityId) -> Option<usize> {
    let inv = &ents.player(player)?.inventory;
    Some(match inv.container.as_deref() {
        Some(menu) => menu.slot_count(),
        None => inv.slot_count(),
    })
}

/// `ServerPlayer.closeContainer`: the server closes a player's open container menu and tells
/// the client. Returns whether the player is in the level.
pub fn close_for(level: &mut Level, player: EntityId) -> bool {
    close_for_as(level, player, 0)
}

/// [`close_for`] for the reason `why` ([`super::close_as`]).
pub fn close_for_as(level: &mut Level, player: EntityId, why: u32) -> bool {
    with_player(level, player, |inv, level, who, _, drops, sink| {
        super::close_as(inv, level, who, drops, Some(sink), why);
    })
    .is_some()
}

/// `ServerPlayer.closeContainer` as a plugin calls it: the open container menu closes, or with
/// none the player's own inventory menu (`InventoryMenu.removed`: the carried stack and the
/// crafting grid go back). Returns whether the player is in the level.
pub fn close_any_for(level: &mut Level, player: EntityId) -> bool {
    with_player(level, player, |inv, level, who, _, drops, sink| {
        if inv.container.is_some() {
            close(inv, level, who, drops, Some(sink));
            return;
        }
        sink.send(
            &soulshale_protocol::packets::play::clientbound::ContainerCloseClientbound {
                container_id: 0,
            },
        );
        if who.dead {
            super::leave::drop_inventory_menu(inv, who, drops);
        } else {
            inv.close(who.infinite, drops);
        }
    })
    .is_some()
}

/// `InventoryView.setTitle` (Paper's `sendInventoryTitleChange`): the open container menu's
/// screen opens again with `title` under the same container id and its contents are sent.
/// `None` when the player is not in the level or has no container open.
pub fn set_title(level: &mut Level, player: EntityId, title: Component) -> Option<()> {
    with_player(level, player, |inv, level, _, pos, _, sink| {
        let menu = inv.container.as_deref()?;
        if matches!(menu.storage, Storage::Mount(_)) {
            return None;
        }
        sink.send(&OpenScreen {
            container_id: menu.state.container_id,
            menu: menu.kind.type_id(),
            title,
        });
        with_view(inv, level, pos, None, None, |view| {
            crate::menu::send_all(view, sink);
        })
    })
    .flatten()
}

/// The stack on a player's cursor (its open menu's carried stack); `None` when the player is
/// not in the level.
pub fn cursor(ents: &Entities, player: EntityId) -> Option<ItemStack> {
    Some(ents.player(player)?.inventory.carried().clone())
}

/// `HumanEntity.setItemOnCursor`: the open menu's carried stack, sent at once
/// (`broadcastCarriedItem`). `None` when the player is not in the level.
pub fn set_cursor(level: &mut Level, player: EntityId, stack: ItemStack) -> Option<()> {
    if let Some(p) = level.entities.player_mut(player)
        && let Some(m) = p
            .inventory
            .container
            .as_mut()
            .filter(|m| m.remote.is_some())
    {
        m.state.carried = stack;
        return Some(());
    }
    with_player(level, player, |inv, level, _, pos, _, sink| {
        if inv.container.is_none() {
            inv.state().carried = stack;
            crate::menu::broadcast_changes(inv, sink);
            return Some(());
        }
        // Without the lock of a shared container: the listeners of a crafter's result read it.
        with_view(inv, level, pos, None, None, |view| {
            view.state().carried = stack;
            crate::menu::broadcast_changes(view, sink);
        })
    })
    .flatten()
}

/// Opens the menu of a container entity (its `createMenu`) or a mount's inventory
/// (`openHorseInventory`) for a plugin, on the entity's live slots, with the plugin's title.
pub fn open_entity(
    level: &mut Level,
    player: EntityId,
    owner: EntityId,
    mount: bool,
    title: Component,
) -> Option<i32> {
    let mut request = if mount {
        crate::menu::mount::menu_of(&level.entities, owner, player)?
    } else {
        crate::minecart::menu_request(&level.entities, owner, Some(player))?
    };
    request.title = title;
    let storage = request.storage;
    with_player(level, player, |inv, level, who, _, drops, sink| {
        open_with(inv, level, request, who, drops, sink, None);
        let menu = inv.container.as_ref()?;
        (menu.storage == storage).then_some(menu.state.container_id)
    })
    .flatten()
}

/// Rolls the loot table of a container entity ahead of [`open_entity`], so that the plugin's
/// open event shows the loot. Whether it may open; `None` when the player is gone.
pub fn prepare_entity(level: &mut Level, player: EntityId, owner: EntityId) -> Option<bool> {
    with_player(level, player, |inv, level, who, _, _, sink| {
        let storage = Storage::Entity(owner);
        super::unpack_loot(inv, level, storage, Some(player), who, sink)
    })
}

/// Opens storage directly on its owner. No slot is copied on open or close.
pub fn open_player_storage(
    level: &mut Level,
    player: EntityId,
    owner: EntityId,
    ender: bool,
    title: Component,
) -> Option<i32> {
    level.entities.player(owner)?;
    if ender && player == owner {
        return open_bound(
            level,
            player,
            names::block::ENDER_CHEST,
            title,
            BlockPos::default(),
            0,
        );
    }
    let storage = Storage::Player(owner, ender);
    let request = MenuRequest {
        player: Some(player),
        menu: MenuKind::Generic {
            rows: if ender { 3 } else { 4 },
        },
        storage,
        title,
        pos: BlockPos::default(),
        block: soulshale_data::block::ids::AIR,
    };
    with_player(level, player, |inv, level, who, _, drops, sink| {
        open_with(inv, level, request, who, drops, sink, None);
        let menu = inv.container.as_ref()?;
        (menu.storage == storage).then_some(menu.state.container_id)
    })
    .flatten()
}

/// While the player rows are lent to packet handling, move the actual target slots into
/// the level for exactly one viewer's turn. No other player can act during this borrow.
pub fn with_menu_owner<R>(
    level: &mut Level,
    players: &mut soulshale_world::entity::Dense<crate::state::PlayerData>,
    row: u32,
    f: impl FnOnce(&mut crate::state::PlayerData, &mut Level) -> R,
) -> Option<R> {
    fn slots(p: &mut crate::state::PlayerData, ender: bool) -> &mut [ItemStack] {
        if ender {
            &mut p.inventory.ender_chest
        } else {
            &mut p.inventory.items
        }
    }
    let target = players
        .get(row)?
        .inventory
        .container
        .as_ref()
        .map(|m| m.storage);
    let owner = match target {
        Some(Storage::Player(id, ender)) => level
            .entities
            .player_row(id)
            .filter(|&r| r != row)
            .map(|r| (r, id, ender)),
        _ => None,
    };
    let Some((r, id, ender)) = owner else {
        return Some(f(players.get_mut(row)?, level));
    };
    let buffer = &mut level.entities.menu_slots;
    buffer.0 = Some((id, ender));
    buffer.1.extend(
        slots(players.get_mut(r)?, ender)
            .iter_mut()
            .map(std::mem::take),
    );
    let result = f(players.get_mut(row)?, level);
    let buffer = &mut level.entities.menu_slots;
    for (slot, stack) in slots(players.get_mut(r)?, ender)
        .iter_mut()
        .zip(buffer.1.drain(..))
    {
        *slot = stack;
    }
    buffer.0 = None;
    Some(result)
}
