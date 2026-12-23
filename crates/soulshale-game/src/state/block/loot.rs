/// The key Paper saves its records of a container's loot under, only next to a loot table.
pub const RECORDS_KEY: &str = "Paper.LootableData";

/// The loot of a container that has, or had, a loot table (`RandomizableContainer` and
/// `ContainerEntity`). Containers hold it boxed and only while there is something in it, so one
/// that never had a table costs a null pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct Loot {
    /// `LootTable`: what fills the container when it is first opened, `None` once it did.
    pub table: Option<String>,
    /// `LootTableSeed`: stays when the table is rolled or removed, saved only next to one.
    pub seed: i64,
    /// Paper's `lastFill`: when a table was rolled last (milliseconds since 1970), -1 never.
    /// Like the next ones saved only next to a table.
    pub last_fill: i64,
    /// Paper's `nextRefill`, which plugins set; -1 none.
    pub next_refill: i64,
    /// What else Paper keeps in its `Paper.LootableData` (who looted, how often it was filled).
    pub paper: Option<Box<soulshale_nbt::Compound>>,
}
