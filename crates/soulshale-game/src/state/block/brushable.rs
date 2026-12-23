use crate::item::ItemStack;
use soulshale_base::Direction;

/// The data of a `BrushableBlockEntity`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Brushable {
    /// `brushCount`.
    pub brush_count: i32,
    /// `brushCountResetsAtTick`.
    pub resets_at: i64,
    /// `coolDownEndsAtTick`.
    pub cooldown_ends_at: i64,
    /// The uncovered item.
    pub item: ItemStack,
    /// `hit_direction`.
    pub hit_direction: Option<Direction>,
    /// The loot table that fills it.
    pub loot: Option<Box<super::loot::Loot>>,
}
