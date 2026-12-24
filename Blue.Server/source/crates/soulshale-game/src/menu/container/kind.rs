//! The kinds of container menus (`MenuType`): their slots, titles and wire ids.

use crate::recipe::CookingKind;
use soulshale_data::names;

pub use crate::state::menu::container::kind::{MenuKind, Screen};

impl Screen {
    /// The menu whose screen it is.
    pub fn kind(self) -> MenuKind {
        match self {
            Screen::Crafting => MenuKind::Crafting,
            Screen::Anvil => MenuKind::Anvil,
            Screen::Smithing => MenuKind::Smithing,
            Screen::Stonecutter => MenuKind::Stonecutter,
            Screen::Enchantment => MenuKind::Enchantment,
            Screen::Loom => MenuKind::Loom,
            Screen::CartographyTable => MenuKind::CartographyTable,
            Screen::Grindstone => MenuKind::Grindstone,
            Screen::Beacon => MenuKind::Beacon,
        }
    }

    /// Whether every slot takes every stack, as Paper's `CraftContainer` sets these up itself;
    /// the slots of the others take what the workstation's do.
    pub fn takes_all(self) -> bool {
        matches!(
            self,
            Screen::Crafting | Screen::Anvil | Screen::Smithing | Screen::Stonecutter
        )
    }
}

impl MenuKind {
    /// The menu over a plugin container: a workstation's is only its screen.
    #[must_use]
    pub fn over_container(self) -> MenuKind {
        MenuKind::Screen(match self {
            MenuKind::Crafting => Screen::Crafting,
            MenuKind::Anvil => Screen::Anvil,
            MenuKind::Smithing => Screen::Smithing,
            MenuKind::Stonecutter => Screen::Stonecutter,
            MenuKind::Enchantment => Screen::Enchantment,
            MenuKind::Loom => Screen::Loom,
            MenuKind::CartographyTable => Screen::CartographyTable,
            MenuKind::Grindstone => Screen::Grindstone,
            MenuKind::Beacon => Screen::Beacon,
            other => return other,
        })
    }

    /// The menu the client shows: for a [`MenuKind::Screen`] its workstation's.
    #[must_use]
    pub fn shown(self) -> MenuKind {
        match self {
            MenuKind::Screen(screen) => screen.kind(),
            other => other,
        }
    }

    /// The `minecraft:menu` registry id.
    pub fn type_id(self) -> i32 {
        if let MenuKind::Mount { .. } = self {
            return -1;
        }
        soulshale_data::registry::MENU
            .id(self.name())
            .map_or(0, i32::from)
    }

    /// The `minecraft:menu` key (`minecraft:mount` for mount inventories, which have none).
    pub fn name(self) -> &'static str {
        match self {
            MenuKind::Generic { rows } => match rows {
                1 => names::menu::GENERIC_9X1,
                2 => names::menu::GENERIC_9X2,
                3 => names::menu::GENERIC_9X3,
                4 => names::menu::GENERIC_9X4,
                5 => names::menu::GENERIC_9X5,
                _ => names::menu::GENERIC_9X6,
            },
            MenuKind::Jukebox => names::menu::JUKEBOX,
            MenuKind::Dispenser => names::menu::GENERIC_3X3,
            MenuKind::Hopper => names::menu::HOPPER,
            MenuKind::ShulkerBox => names::menu::SHULKER_BOX,
            MenuKind::Crafting => names::menu::CRAFTING,
            MenuKind::Furnace(CookingKind::Blasting) => names::menu::BLAST_FURNACE,
            MenuKind::Furnace(CookingKind::Smoking) => names::menu::SMOKER,
            MenuKind::Furnace(_) => names::menu::FURNACE,
            MenuKind::Stonecutter => names::menu::STONECUTTER,
            MenuKind::Anvil => names::menu::ANVIL,
            MenuKind::Grindstone => names::menu::GRINDSTONE,
            MenuKind::Smithing => names::menu::SMITHING,
            MenuKind::BrewingStand => names::menu::BREWING_STAND,
            MenuKind::Enchantment => names::menu::ENCHANTMENT,
            MenuKind::Loom => names::menu::LOOM,
            MenuKind::CartographyTable => names::menu::CARTOGRAPHY_TABLE,
            MenuKind::Crafter => names::menu::CRAFTER_3X3,
            MenuKind::Lectern => names::menu::LECTERN,
            MenuKind::Beacon => names::menu::BEACON,
            MenuKind::Merchant => names::menu::MERCHANT,
            MenuKind::Mount { .. } => "minecraft:mount",
            MenuKind::Screen(screen) => screen.kind().name(),
        }
    }

    /// Slots before the player's inventory.
    pub fn container_slots(self) -> usize {
        match self {
            MenuKind::Generic { rows } => usize::from(rows) * 9,
            MenuKind::Jukebox => 27,
            MenuKind::Dispenser => 9,
            MenuKind::Hopper => 5,
            MenuKind::ShulkerBox => 27,
            MenuKind::Crafting => 10,
            MenuKind::Furnace(_) | MenuKind::Anvil | MenuKind::Grindstone => 3,
            MenuKind::Merchant => 3,
            MenuKind::Stonecutter | MenuKind::Enchantment => 2,
            MenuKind::Smithing | MenuKind::Loom => 4,
            MenuKind::BrewingStand => 5,
            MenuKind::CartographyTable => 3,
            MenuKind::Crafter => 9,
            MenuKind::Lectern | MenuKind::Beacon => 1,
            MenuKind::Mount { columns } => 2 + usize::from(columns) * 3,
            MenuKind::Screen(screen) => screen.kind().container_slots(),
        }
    }

    /// Whether the menu's own slots are a workstation's inputs and result.
    pub fn is_workstation(self) -> bool {
        matches!(
            self,
            MenuKind::Stonecutter
                | MenuKind::Anvil
                | MenuKind::Grindstone
                | MenuKind::Smithing
                | MenuKind::Enchantment
                | MenuKind::Loom
                | MenuKind::CartographyTable
        )
    }

    /// Number of data slots.
    pub fn data_count(self) -> usize {
        match self.shown() {
            MenuKind::Furnace(_) | MenuKind::BrewingStand => 4,
            MenuKind::Stonecutter
            | MenuKind::Anvil
            | MenuKind::Smithing
            | MenuKind::Loom
            | MenuKind::Lectern
            | MenuKind::Jukebox => 1,
            MenuKind::Enchantment | MenuKind::Crafter => 10,
            MenuKind::Beacon => 3,
            _ => 0,
        }
    }
}
