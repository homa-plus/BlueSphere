//! What plugins read before the server runs, in their `load`
//! ([`soulshale_plugin_host::Settings::constants`]): the version, the memory and CPU use, the
//! rules of `soulshale.toml`, and the static facts of blocks (`blocks.rs`), items, entity types
//! and attributes (`data.rs`). Nothing here needs a world, a player or the data packs.

use std::collections::HashMap;

use soulshale_abi::server::{ServerResources, ServerVersion};
use soulshale_abi::{Str, WorldHandle};
use soulshale_config::{Config, RuleSet as _};
use soulshale_plugin_host::api::{self, Caller, Result, ServerGlobal};

/// The answers that need no running server.
#[derive(Debug)]
pub struct Constants {
    /// `soulshale.toml` rules as TOML text, by key (server rules and the overworld's).
    pub(crate) rules: HashMap<String, String>,
    /// The memory and CPU use of the process, read once a plugin asks.
    resources: crate::resources::ResourceUse,
}

impl Constants {
    /// The answers of a server with this configuration.
    pub fn new(config: &Config) -> Self {
        let mut rules = HashMap::new();
        let server = &config.server;
        for info in soulshale_config::ServerRules::RULES {
            if let Some(v) = server.get(info.key) {
                rules.insert(info.key.to_owned(), v.to_string());
            }
        }
        let world = config.world_rules(soulshale_server_state::VANILLA_DIMENSIONS[0]);
        for info in soulshale_config::WorldRules::RULES {
            if let Some(v) = world.get(info.key) {
                rules.insert(info.key.to_owned(), v.to_string());
            }
        }
        Self {
            rules,
            resources: crate::resources::ResourceUse::default(),
        }
    }
}

impl ServerGlobal for Constants {
    fn version(&self, _caller: &Caller<'_>, out: &mut dyn FnMut(&ServerVersion)) -> Result<()> {
        out(&ServerVersion {
            size: soulshale_abi::size_of::<ServerVersion>(),
            protocol: soulshale_data::version::PROTOCOL_VERSION,
            game: Str::new(soulshale_data::version::VERSION_ID),
            software: Str::new("Soulshale"),
            software_version: Str::new(env!("CARGO_PKG_VERSION")),
        });
        Ok(())
    }

    fn resources(&self, _caller: &Caller<'_>) -> Result<ServerResources> {
        Ok(self.resources.latest().record())
    }
}

impl api::WorldHandles for Constants {
    fn current_handle(&self, _index: u32) -> Option<WorldHandle> {
        None
    }
}

/// The interfaces without a function that answers before the server runs.
macro_rules! need_the_server {
    ($($interface:ident)*) => { $( impl api::$interface for Constants {} )* };
}

need_the_server! {
    AdvancementsGlobal BedrockGlobal BossBarsGlobal ChunksGlobal ClientGlobal CommandsGlobal EntitiesGlobal HostingGlobal InventoriesGlobal ItemsGlobal MenuStorageGlobal MapsGlobal NetworkGlobal PlayersGlobal RecipesGlobal SchedulerGlobal ScoreboardGlobal StructuresGlobal TrimGlobal WorldsGlobal
}

#[cfg(test)]
#[path = "constants_tests.rs"]
mod tests;
