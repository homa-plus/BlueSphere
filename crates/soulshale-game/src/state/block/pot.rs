use crate::item::ItemStack;

/// The data of a `DecoratedPotBlockEntity`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DecoratedPot {
    /// `sherds` (a `minecraft:pot_decorations` value; `None` for no decorations).
    pub sherds: Option<Box<[u8]>>,
    /// The stack inside.
    pub item: ItemStack,
    /// The loot table that fills it.
    pub loot: Option<Box<super::loot::Loot>>,
}
