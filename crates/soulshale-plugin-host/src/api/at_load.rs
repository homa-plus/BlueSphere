//! Which `[global]` functions answer before the server runs, so in a plugin's `load` too: those
//! whose answer needs no world, player or data pack. The server gives them with the settings
//! ([`crate::Settings::constants`]); every other `[global]` function answers `WRONG_PHASE` until
//! [`crate::PluginHost::set_server`].

use super::effects::listed;

/// The functions by interface table that [`crate::Settings::constants`] answers in every phase.
const AT_LOAD: &[(&str, &[&str])] = &[
    (
        "Blocks",
        &[
            "parse_state",
            "state_text",
            "state_type",
            "face_sturdy",
            "state_shape",
            "state_outline",
            "upgrade_state",
        ],
    ),
    (
        "Data",
        &[
            "server_rule",
            "block_type",
            "item_type",
            "block_state_info",
            "entity_type",
            "attribute",
            "upgrade_nbt",
            "upgrade_biome",
        ],
    ),
    ("Server", &["version", "resources"]),
];

/// Whether `function` of the interface table `table` answers before the server runs.
pub(crate) const fn at_load(table: &str, function: &str) -> bool {
    listed(AT_LOAD, table, function)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_function_is_global() {
        for (table, functions) in AT_LOAD {
            for name in *functions {
                let global = soulshale_abi::UNITS
                    .iter()
                    .flat_map(|(_, unit)| unit.interfaces)
                    .filter(|i| i.table == *table)
                    .flat_map(|i| i.functions)
                    .any(|f| f.name == *name && f.owner == "global");
                assert!(global, "{table}::{name} is no [global] function");
            }
        }
    }
}
