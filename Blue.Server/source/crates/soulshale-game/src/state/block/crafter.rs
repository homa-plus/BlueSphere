use crate::item::ItemStack;

/// The data of a `CrafterBlockEntity`.
#[derive(Clone, Debug, PartialEq)]
pub struct Crafter {
    /// The grid.
    pub items: Box<[ItemStack]>,
    /// `containerData` slots 0–8: 1 for a disabled slot.
    pub disabled: [bool; 9],
    /// `containerData` slot 9.
    pub triggered: bool,
    /// `craftingTicksRemaining`.
    pub crafting_ticks: i32,
    /// `CustomName`.
    pub custom_name: Option<soulshale_protocol::text::Component>,
    /// The loot table that fills it.
    pub loot: Option<Box<super::loot::Loot>>,
    /// `lock` (`LockCode`).
    pub lock: Option<soulshale_nbt::Tag>,
}
