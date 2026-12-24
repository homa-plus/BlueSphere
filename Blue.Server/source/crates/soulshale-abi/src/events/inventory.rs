//! Event records of menus, crafting and containers.

use crate::prelude::*;

decl! {
    types {}
    consts {
        /// Click types of menus ([`ClickEvent::click`]), Vanilla's ids.
        pub mod click: u32 {
            /// Picks up or puts down (left or right click).
            PICKUP = 0,
            /// Shift click.
            QUICK_MOVE = 1,
            /// A number key or the off-hand key (`button` the hotbar slot, 40 the off hand).
            SWAP = 2,
            /// Middle click (creative).
            CLONE = 3,
            /// Drops (Q, with control the stack).
            THROW = 4,
            /// A drag step.
            QUICK_CRAFT = 5,
            /// Double click: collects the stack.
            PICKUP_ALL = 6,
        }
        /// Since 1.65. What a click does ([`ClickEvent::action`]). Later versions may add numbers.
        pub mod click_action: u32 {
            /// None of these; readers treat a number they do not know as this one.
            UNKNOWN = 0,
            /// Nothing.
            NOTHING = 1,
            /// The slot's stack goes on the cursor.
            PICKUP_ALL = 2,
            /// The slot holds more than it may, by more than one item.
            PICKUP_SOME = 3,
            /// Half of the slot's stack goes on the cursor.
            PICKUP_HALF = 4,
            /// The slot holds one item more than it may.
            PICKUP_ONE = 5,
            /// The cursor's stack goes into the slot.
            PLACE_ALL = 6,
            /// Some of the cursor's stack goes into the slot.
            PLACE_SOME = 7,
            /// One item of the cursor goes into the slot.
            PLACE_ONE = 8,
            /// The slot's stack and the cursor's change places.
            SWAP_WITH_CURSOR = 9,
            /// The cursor's stack drops.
            DROP_ALL_CURSOR = 10,
            /// One item of the cursor drops.
            DROP_ONE_CURSOR = 11,
            /// The slot's stack drops.
            DROP_ALL_SLOT = 12,
            /// One item of the slot drops.
            DROP_ONE_SLOT = 13,
            /// The stack goes to the other part of the menu.
            MOVE_TO_OTHER_INVENTORY = 14,
            /// The slot's stack and the key's change places.
            HOTBAR_SWAP = 15,
            /// A copy of the stack goes on the cursor (creative).
            CLONE_STACK = 16,
            /// The cursor collects items of its kind.
            COLLECT_TO_CURSOR = 17,
            /// A stack of the slot's bundle goes on the cursor.
            PICKUP_FROM_BUNDLE = 18,
            /// The slot's stack goes into the cursor's bundle.
            PICKUP_ALL_INTO_BUNDLE = 19,
            /// Some of the slot's stack goes into the cursor's bundle.
            PICKUP_SOME_INTO_BUNDLE = 20,
            /// A stack of the cursor's bundle goes into the slot.
            PLACE_FROM_BUNDLE = 21,
            /// The cursor's stack goes into the slot's bundle.
            PLACE_ALL_INTO_BUNDLE = 22,
            /// Some of the cursor's stack goes into the slot's bundle.
            PLACE_SOME_INTO_BUNDLE = 23,
        }
        /// Drag types ([`DragEvent::drag`]).
        pub mod drag_type: u32 {
            /// The stack is split evenly.
            SPLIT = 0,
            /// One item each.
            ONE_EACH = 1,
            /// A full stack each (creative).
            CLONE = 2,
        }
        /// Flags of menu events.
        pub mod menu_flag: u32 {
            /// The menu was opened by a plugin (`inventories.open_menu`).
            PLUGIN = 1,
            /// Since 1.11. `INVENTORY_CLOSE`: the player closed it itself (its client); without
            /// it the server closed it.
            CLIENT = 2,
            /// Since 1.48. `INVENTORY_CLOSE`: another menu opens for the player.
            REPLACED = 4,
            /// Since 1.48. `INVENTORY_CLOSE`: the player goes to another world.
            WORLD_LEFT = 8,
            /// Since 1.48. `INVENTORY_CLOSE`: the player leaves the server or respawns.
            PLAYER_LEFT = 16,
            /// Since 1.48. `INVENTORY_CLOSE`: the menu cannot stay open: its block, entity or world is
            /// gone or out of reach, or the player is dead.
            UNUSABLE = 32,
        }
        /// Recipe books, Vanilla's `RecipeBookType` ids.
        pub mod recipe_book: u32 {
            /// The crafting table and the inventory.
            CRAFTING = 0,
            /// The furnace.
            FURNACE = 1,
            /// The blast furnace.
            BLAST_FURNACE = 2,
            /// The smoker.
            SMOKER = 3,
        }
        /// Since 1.43. Which menu prepares its result ([`CraftPrepareEvent::flags`]).
        pub mod craft_prepare: u32 {
            /// A crafter's: one event for every slot that changed, its result in slot 45.
            CRAFTER = 1,
            /// The crafter's menu is being built, ahead of its `INVENTORY_OPEN`: the player
            /// does not have it open yet.
            OPENING = 2,
        }
        /// Which container a hopper looks for ([`HopperSearchEvent::flags`]).
        pub mod hopper_search: u32 {
            /// The container it pushes into (else the one it pulls from).
            DESTINATION = 1,
            /// A container was found; a handler clears it for none.
            FOUND = 2,
        }
        /// Special slots.
        pub mod slot: i32 {
            /// A click outside the menu.
            OUTSIDE = -999,
        }
    }
    structs {
        /// Since 1.43. `MENU_LOCK`.
        pub struct MenuLockEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The world.
            pub world: WorldHandle,
            /// The block.
            pub pos: BlockPos,
            /// Whether the menu opens: the block has no lock, the main-hand item unlocks it or
            /// the player is a spectator; changeable.
            pub allowed: Bool,
            /// Whether a menu that stays shut sends the player the locked message and sound;
            /// changeable, for handlers that tell the player themselves.
            pub notify: Bool,
        }
        /// `INVENTORY_OPEN` and `INVENTORY_CLOSE`.
        pub struct MenuEvent {
            /// Header; cancellable for opening.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The menu type, e.g. `minecraft:generic_9x3`.
            pub menu_type: Str,
            /// The container id.
            pub container: u32,
            /// The title as a JSON text component.
            pub title: Str,
            /// The block that opened it.
            pub pos: BlockPos,
            /// Whether a block opened it.
            pub has_pos: Bool,
            /// Bits of [`menu_flag`].
            pub flags: u32,
        }
        /// `INVENTORY_CLICK`.
        pub struct ClickEvent {
            /// Header; cancellable: nothing changes and the client is corrected.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The menu type (`minecraft:inventory` for its own).
            pub menu_type: Str,
            /// The slot ([`slot::OUTSIDE`] outside).
            pub slot: i32,
            /// The button.
            pub button: i32,
            /// One of [`click`].
            pub click: u32,
            /// The slot's stack.
            pub item: ItemStack,
            /// The cursor's stack.
            pub cursor: ItemStack,
            /// Bits of [`menu_flag`].
            pub flags: u32,
            /// Since 1.65. One of [`click_action`]: what the click does to the slot and the cursor
            /// as they are before the handlers run; it stays when a handler changes them.
            pub action: u32,
        }
        /// `INVENTORY_DRAG`: the end of a drag over two slots or more. Since 1.53 a drag over one
        /// slot is the click it is run as (`INVENTORY_CLICK`).
        pub struct DragEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The menu type.
            pub menu_type: Str,
            /// The slots; since 1.53 only those that take some of the cursor's stack.
            pub slots: Items<i32>,
            /// One of [`drag_type`].
            pub drag: u32,
            /// The cursor's stack before the drag.
            pub cursor: ItemStack,
            /// Bits of [`menu_flag`].
            pub flags: u32,
            /// Since 1.53. The stack of each of `slots` after the drag.
            pub results: Items<ItemStack>,
            /// Since 1.53. What is left on the cursor after the drag; changeable (write another
            /// stack, which the host copies, or change this one).
            pub rest: ItemStack,
        }
        /// `CRAFT_PREPARE`.
        pub struct CraftPrepareEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The recipe, empty for none.
            pub recipe: Str,
            /// The result; changeable (write another stack, which the host copies, or change
            /// this one).
            pub result: ItemStack,
            /// Since 1.43. Bits of [`craft_prepare`].
            pub flags: u32,
        }
        /// `CRAFT_ITEM`.
        pub struct CraftEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The recipe.
            pub recipe: Str,
            /// The result.
            pub result: ItemStack,
            /// The click that takes it.
            pub click: u32,
            /// The click's button.
            pub button: i32,
            /// Since 1.65. One of [`click_action`], see [`ClickEvent::action`].
            pub action: u32,
        }
        /// `ANVIL_PREPARE`.
        pub struct AnvilPrepareEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The result; changeable.
            pub result: ItemStack,
            /// The level cost; changeable.
            pub cost: i32,
            /// The new name.
            pub name: Str,
        }
        /// `FURNACE_SMELT`.
        pub struct SmeltEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The furnace.
            pub pos: BlockPos,
            /// Its state.
            pub state: BlockState,
            /// The input.
            pub input: ItemStack,
            /// The result; changeable.
            pub result: ItemStack,
            /// Since 1.58. The recipe; empty for a campfire's item without one.
            pub recipe: Str,
        }
        /// `FURNACE_BURN`.
        pub struct FuelBurnEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The furnace.
            pub pos: BlockPos,
            /// Its state.
            pub state: BlockState,
            /// The fuel.
            pub fuel: ItemStack,
            /// The burn time in ticks; changeable.
            pub burn_ticks: i32,
        }
        /// `FURNACE_EXTRACT`.
        pub struct FurnaceExtractEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The furnace.
            pub pos: BlockPos,
            /// The stack taken.
            pub item: ItemStack,
            /// The experience; changeable.
            pub experience: i32,
        }
        /// `BLOCK_EXP`. Since 1.65.
        pub struct BlockExpEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The block.
            pub pos: BlockPos,
            /// The player who takes the result ([`Uuid::NIL`] when the block goes).
            pub player: Uuid,
            /// The experience; changeable.
            pub experience: i32,
        }
        /// `INVENTORY_MOVE_ITEM`: a hopper, hopper minecart or dropper moves one item. Since 1.72
        /// also a crafter that puts a stack it crafted (the result, then each remainder) into the
        /// container in front: cancelled, the stack drops there; its ingredients are used up either
        /// way.
        pub struct ItemMoveEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The source container's centre.
            pub from: Vec3,
            /// The target container's centre.
            pub to: Vec3,
            /// The hopper minecart ([`Uuid::NIL`] for a hopper).
            pub minecart: Uuid,
            /// The stack moved. Since 1.53 changeable: write another stack, which the host
            /// copies and puts into the target. A hopper gives one item for it; a dropper keeps
            /// its item then.
            pub item: ItemStack,
            /// Since 1.72. Whether the source moves it (a hopper, dropper or crafter that puts it
            /// into the target), not a hopper that takes it out of the source.
            pub pushed: Bool,
        }
        /// `ENCHANT_ITEM`.
        pub struct EnchantEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The enchanting table; in a menu a plugin opened without one, the player's block.
            pub pos: BlockPos,
            /// The item. Since 1.53 changeable (write another stack, which the host copies, or
            /// change this one); a changed item is put into its slot even when the event is
            /// cancelled.
            pub item: ItemStack,
            /// The level cost: the levels the player must have (the button takes 1 to 3 of them).
            /// Since 1.53 changeable; above the player's level nothing is enchanted.
            pub cost: i32,
            /// The enchantments as SNBT.
            pub enchantments: Str,
            /// Since 1.53. The button (0 to 2).
            pub button: i32,
            /// Since 1.53. Replaces the enchantments, as SNBT like `enchantments`; with none
            /// nothing is enchanted. Since 1.53 the event also fires with no `enchantments`
            /// (plugins changed the offers), so that handlers can add some.
            pub enchantments_out: *const TextOut,
        }
        /// `BREW`.
        pub struct BrewEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The brewing stand.
            pub pos: BlockPos,
            /// The results.
            pub results: Items<ItemStack>,
            /// Replaces the results.
            pub results_out: *const ItemsOut,
        }
        /// Since 1.5. `PREPARE_RESULT`, since 1.39 `TRADE_RESULT_UPDATE`.
        pub struct ResultPrepareEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The menu type, e.g. `minecraft:smithing`.
            pub menu_type: Str,
            /// The result; changeable (write another stack, which the host copies, or change
            /// this one).
            pub result: ItemStack,
        }
        /// One offer of an enchanting table ([`EnchantPrepareEvent::offers`]).
        pub struct EnchantOffer {
            /// The enchantment shown as a hint ([`key::NONE`] for no offer).
            pub enchantment: Key,
            /// Its level.
            pub level: i32,
            /// The level cost (0 for no offer).
            pub cost: i32,
        }
        /// Since 1.5. `ENCHANT_PREPARE`.
        pub struct EnchantPrepareEvent {
            /// Header; cancellable: no offers.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The enchanting table; in a menu a plugin opened without one, the player's block.
            pub pos: BlockPos,
            /// The item.
            pub item: ItemStack,
            /// The bookshelves around the table (at most 15).
            pub bonus: i32,
            /// The three offers; changeable in place.
            pub offers: ItemsMut<EnchantOffer>,
        }
        /// Since 1.5. `FURNACE_START_SMELT`, `CAMPFIRE_START` and `BREWING_START`.
        pub struct CookStartEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The block.
            pub pos: BlockPos,
            /// Its state.
            pub state: BlockState,
            /// The item it starts on (a brewing stand's ingredient).
            pub input: ItemStack,
            /// The recipe, empty for brewing.
            pub recipe: Str,
            /// The ticks it takes; changeable.
            pub ticks: i32,
        }
        /// Since 1.5. `BREWING_FUEL`.
        pub struct BrewFuelEvent {
            /// Header; cancellable: the fuel stays.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The brewing stand.
            pub pos: BlockPos,
            /// The fuel.
            pub fuel: ItemStack,
            /// The brews it gives; changeable.
            pub power: i32,
            /// Whether the fuel is used up; changeable.
            pub consume: Bool,
        }
        /// Since 1.5. `INVENTORY_PICKUP_ITEM`.
        pub struct ContainerPickupEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The hopper's centre or the hopper minecart's position.
            pub pos: Vec3,
            /// The hopper minecart ([`Uuid::NIL`] for a hopper).
            pub minecart: Uuid,
            /// The item entity.
            pub entity: Uuid,
            /// Its stack.
            pub item: ItemStack,
        }
        /// Since 1.5. `HOPPER_SEARCH`.
        pub struct HopperSearchEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The hopper.
            pub pos: BlockPos,
            /// The block searched; changeable: the container of another block is used.
            pub search: BlockPos,
            /// Bits of [`hopper_search`]; [`hopper_search::FOUND`] is changeable.
            pub flags: u32,
        }
        /// Since 1.5. `CRAFTER_CRAFT`.
        pub struct CrafterCraftEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The crafter.
            pub pos: BlockPos,
            /// The recipe.
            pub recipe: Str,
            /// The result; changeable.
            pub result: ItemStack,
        }
        /// Since 1.5. `INVENTORY_CREATIVE`.
        pub struct CreativeSlotEvent {
            /// Header; cancellable: the client is corrected.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The slot of the inventory menu (-1 drops the stack).
            pub slot: i32,
            /// The stack; changeable.
            pub item: ItemStack,
        }
        /// Since 1.5. `TRADE_SELECT`.
        pub struct TradeSelectEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The merchant ([`Uuid::NIL`] for a plugin's merchant).
            pub merchant: Uuid,
            /// The trade's index.
            pub index: i32,
        }
        /// Since 1.5. `PLAYER_TRADE`.
        pub struct PlayerTradeEvent {
            /// Header; cancellable: nothing is traded.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The merchant ([`Uuid::NIL`] for a plugin's merchant).
            pub merchant: Uuid,
            /// The trade's index.
            pub index: i32,
            /// The trade as Vanilla's offer SNBT (`buy`, `buyB`, `sell`, `uses`, `maxUses`,
            /// `rewardExp`, `xp`, `priceMultiplier`, `specialPrice`, `demand`).
            pub trade: Str,
            /// Whether the trade gives experience (at first not with a plugin's merchant);
            /// changeable.
            pub reward_exp: Bool,
            /// Whether the trade counts as a use; changeable.
            pub increase_uses: Bool,
        }
        /// Since 1.5. `VILLAGER_ACQUIRE_TRADE` and `VILLAGER_REPLENISH_TRADE`.
        pub struct TradeEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The merchant.
            pub merchant: Uuid,
            /// Its type.
            pub kind: Key,
            /// The trade's index (the next one for a new trade).
            pub index: i32,
            /// The trade as Vanilla's offer SNBT ([`PlayerTradeEvent::trade`]).
            pub trade: Str,
            /// Replaces the trade (offer SNBT).
            pub trade_out: *const TextOut,
        }
        /// Since 1.5. `INVENTORY_SLOT_CHANGE` and `ARMOR_CHANGE`.
        pub struct SlotChangeEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The slot of the inventory menu (armour: 5 head to 8 feet).
            pub slot: i32,
            /// The stack before.
            pub old_item: ItemStack,
            /// The stack now.
            pub new_item: ItemStack,
            /// Whether the change triggers advancements (`INVENTORY_SLOT_CHANGE`); changeable.
            pub advancements: Bool,
        }
        /// Since 1.5. `RECIPE_DISCOVER`.
        pub struct RecipeDiscoverEvent {
            /// Header; cancellable: the recipe stays locked.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The recipe.
            pub recipe: Str,
            /// Whether the client shows a toast; changeable.
            pub notify: Bool,
        }
        /// Since 1.5. `MENU_SELECT`.
        pub struct MenuSelectEvent {
            /// Header; cancellable: the selection stays.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The menu type (`minecraft:stonecutter` or `minecraft:loom`).
            pub menu_type: Str,
            /// The index selected.
            pub index: i32,
            /// The recipe or banner pattern selected.
            pub key: Str,
            /// Replaces the selection with another recipe or pattern of the menu's list.
            pub key_out: *const TextOut,
        }
        /// Since 1.5. `BEACON_EFFECT`.
        pub struct BeaconEffectEvent {
            /// Header; cancellable: nothing changes and the payment stays.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The beacon; in a menu a plugin opened without one, the player's block.
            pub pos: BlockPos,
            /// The primary effect ([`key::NONE`] for none); changeable.
            pub primary: Key,
            /// The secondary effect; changeable.
            pub secondary: Key,
            /// Whether the payment item is used up; changeable.
            pub consume: Bool,
        }
        /// Since 1.5. `BUNDLE_SELECT`.
        pub struct BundleSelectEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The slot of the open menu holding the bundle.
            pub slot: i32,
            /// The bundle.
            pub bundle: ItemStack,
            /// The index selected before (-1 for none).
            pub previous: i32,
            /// The index selected (-1 for none); changeable.
            pub selected: i32,
        }
        /// Since 1.5. `ANVIL_DAMAGE`.
        pub struct AnvilDamageEvent {
            /// Header; cancellable: the anvil stays as it is.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The anvil.
            pub pos: BlockPos,
            /// Its state.
            pub state: BlockState,
            /// The state it gets: 0 undamaged, 1 chipped, 2 damaged, 3 breaks; changeable.
            pub damage: i32,
        }
        /// Since 1.5. `LECTERN_TAKE`, `LECTERN_INSERT` and `LECTERN_PAGE`.
        pub struct LecternEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The lectern; in a menu a plugin opened over its own container, the player's block.
            pub pos: BlockPos,
            /// The book; changeable for `LECTERN_INSERT`.
            pub book: ItemStack,
            /// The page shown.
            pub page: i32,
            /// The page turned to (`LECTERN_PAGE`); changeable.
            pub new_page: i32,
        }
    }
}
