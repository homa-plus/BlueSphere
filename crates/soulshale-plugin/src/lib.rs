//! Plugin SDK for Soulshale: a safe Rust API over the plugin C ABI.
//!
//! Building a plugin with an AI agent? Start with
//! [Building plugins with an AI agent](https://github.com/hthoene/soulshale/blob/dev/docs/plugins-agents.md).
//!
//! A plugin is a `cdylib` with a `plugin.toml` next to it. Its main type implements [`Plugin`]
//! (or [`ConcurrentPlugin`]) and is exported with [`export_plugin!`]:
//!
//! ```no_run
//! use soulshale_plugin::prelude::*;
//!
//! struct Hello;
//!
//! impl Plugin for Hello {
//!     fn load(load: &mut Load<Self>) -> Result<Self> {
//!         load.on::<event::PlayerJoin>().handle(|_, _ctx, e| {
//!             Player::new(e.player()).send(text!("<gold>Welcome, {}!", e.name()))
//!         })?;
//!         load.command(Command::literal("hello").executes(|_, _ctx, inv| {
//!             inv.reply(&Text::plain("Hello!"))?;
//!             Ok(1)
//!         }))?;
//!         Ok(Hello)
//!     }
//! }
//!
//! soulshale_plugin::export_plugin!(Hello);
//! ```
//!
//! # Model
//!
//! - **Lifecycle**: [`Plugin::load`] registers handlers, commands and providers (most
//!   registrations work only there); [`Plugin::enable`] runs once the worlds exist,
//!   [`Plugin::disable`] at shutdown. In development mode a reload loads the new build next to
//!   the old one and moves the state with [`Plugin::save_state`] and [`Plugin::restore_state`].
//! - **Owners, no main thread**: handlers run on the owner of their subject (the world of a
//!   player, block or entity); their [`Ctx`] owns that subject. State of another owner is
//!   reached by scheduling a task there ([`scheduler::run_on`]). `enable` runs on the global
//!   owner, which owns no world.
//! - **Threading**: a [`Plugin`] (`threading = "serialized"`) is never called on two threads at
//!   once and its handlers get `&mut Self`; a [`ConcurrentPlugin`]
//!   (`threading = "concurrent"`) is called from every owner at once and its handlers get
//!   `&Self` (state in atomics, locks or [`OwnerLocal`]).
//! - **Values**: players and entities are [`Uuid`]s, worlds [`World`] handles, types of
//!   blocks, items and entities [`Key`]s, item stacks [`ItemStack`] handles; text is [`Text`].
//! - **Errors**: calls return [`Result`]; a failed host call carries the host's message.
//!   Handlers return `Result` too: an error is logged under the plugin's name. A panic in an
//!   event handler cancels the event, any other panic disables the plugin.
//! - **Boss bars and scoreboards**: [`bossbar`] and [`scoreboard`], global and per player.
//! - **Other plugins**: [`calls`], functions and events plugins of every kind offer each other.
//! - **Everything else**: [`raw`] has one function per function of the ABI.

pub mod audio;
mod block_entity;
pub mod bossbar;
pub mod calls;
pub mod chunk;
mod color;
mod command;
mod container;
mod context_goal;
mod ctx;
mod data;
mod data_holder;
mod data_nbt;
mod effects;
mod entity;
mod entity_view;
mod entry;
mod error;
pub mod event;
mod feature;
mod item;
mod key;
mod load;
mod map_canvas;
mod menu;
mod metadata;
pub mod nbt;
pub mod network;
mod new_world;
mod npc;
mod offline;
mod owner_local;
pub mod packets;
mod player;
mod props;
pub mod raw;
mod recipe;
pub mod scheduler;
pub mod scoreboard;
pub mod server;
pub mod services;
pub mod slots;
mod text;
pub mod translations;
mod value;
pub mod view;
mod world;

pub use block_entity::{BannerPattern, ProfileProperty, SignSide, SkullProfile, SpawnerSettings};
pub use color::Color;
pub use command::{
    ArgType, Command, Invocation, Sender, ServerCommand, SuggestRequest, TakenCommand,
    permissions_changed, run_console, server_commands, taken_commands, update,
};
pub use container::Container;
pub use context_goal::{ContextGoal, MobGoal};
pub use ctx::{Ctx, Owner};
pub use data::{
    Config, DataVersion, block_type, data_dir, find_service, in_tag, item_type, keep_awake,
    plugins, provide_service, registry_entries, registry_entry, registry_tags, server_rule,
    tag_entries, withdraw_service,
};
pub use data_holder::{BlockEntityMut, DataHolder, DataType, PluginData};
pub use effects::{Particles, Sound};
pub use entity::{Damage, EntityMut, Goal};
pub use entity_view::EntityView;
pub use entry::{Concurrent, Mode, Serialized};
pub use error::{Error, ErrorCode, Result};
pub use event::{Event, EventKind, ItemRef};
pub use feature::Feature;
pub use item::{
    AttributeModifier, Consumable, ConsumeEffect, CustomModelData, Effect, Equippable, Food,
    ItemMeta, ItemStack, Operation, Potion, Profile, Rarity, SlotGroup, UseAnimation,
};
pub use key::Key;
pub use load::{Load, On, PermissionDefault, Priority, Subscription, has_handlers};
pub use map_canvas::{MapCanvas, MapCursor};
pub use menu::{
    LockedSlots, Menu, MenuTarget, Offer, OpenMenu, merchant_offers, set_merchant_offers,
};
pub use metadata::{BlockMeta, EntityMeta};
pub use new_world::NewWorld;
pub use npc::{FakePlayer, Npc};
pub use offline::{OfflinePlayer, PlayTimes};
pub use owner_local::OwnerLocal;
pub use player::{Player, PlayerMut, ServerLink};
pub use props::{Action, BlockAction, PropValue};
pub use recipe::{Ingredient, Recipe};
pub use soulshale_abi as abi;
pub use soulshale_abi::entities::prop;
pub use soulshale_abi::size_of as record_size;
pub use soulshale_abi::{Aabb, BlockBox, BlockPos, Location, Uuid, Vec3, WorldHandle};
/// Vanilla's registry entry and tag names as typed constants (`keys::block::STONE`,
/// `keys::tag::block::LOGS`), for [`Key::named`].
pub use soulshale_keys as keys;
pub use text::{
    ClickEvent, Component, Decoration, Head, HoverEvent, NbtSource, Text, TextColor, click_callback,
};
pub use value::Value;
pub use view::{EquipmentSlot, FakeEntity, PlayerView, TabEntry};
pub use world::{BlockState, ChunkCapture, ChunkHold, World, WorldMut};

/// The usual imports of a plugin.
pub mod prelude {
    pub use crate::{
        ArgType, BlockPos, Color, Command, Component, ConcurrentPlugin, Container, Ctx, DataHolder,
        Error, ItemMeta, ItemStack, Key, Load, Location, LockedSlots, Menu, Owner,
        PermissionDefault, Player, PlayerView, Plugin, Priority, Result, Text, Uuid, Value, Vec3,
        World, WorldHandle, event, event::Event as _, prop, scheduler, text,
    };
}

/// The main type of a serialized plugin (`threading = "serialized"`, the default): the host
/// never calls it on two threads at once, so handlers get `&mut Self`.
pub trait Plugin: Send + Sized + 'static {
    /// Whether `enable` and `disable` run on the exclusive owner (every world, nothing ticks)
    /// instead of the global owner. Only for what needs it.
    const EXCLUSIVE_LIFECYCLE: bool = false;

    /// Whether every handler may run on several threads at once, each for one region of a
    /// world: it reads and changes only what its event names and changes anything else
    /// through tasks ([`soulshale_abi::plugin_flag::REGION_SAFE`]).
    const REGION_SAFE: bool = false;

    /// Creates the plugin and registers its handlers, commands and providers. Called once per
    /// loaded build, before the worlds exist.
    fn load(load: &mut Load<Self>) -> Result<Self>;

    /// Starts the plugin once the worlds exist.
    fn enable(&mut self, _ctx: &Ctx<'_>) -> Result<()> {
        Ok(())
    }

    /// Stops the plugin at shutdown or before a development reload.
    fn disable(&mut self, _ctx: &Ctx<'_>) -> Result<()> {
        Ok(())
    }

    /// Development reload: the state the next build takes over.
    fn save_state(&mut self) -> Vec<u8> {
        Vec::new()
    }

    /// Development reload: takes over the previous build's state, after `load`.
    fn restore_state(&mut self, _state: &[u8]) {}
}

/// The main type of a concurrent plugin (`threading = "concurrent"`): the host calls it from
/// every owner at once, so handlers get `&Self`.
pub trait ConcurrentPlugin: Send + Sync + Sized + 'static {
    /// As [`Plugin::EXCLUSIVE_LIFECYCLE`].
    const EXCLUSIVE_LIFECYCLE: bool = false;

    /// As [`Plugin::REGION_SAFE`].
    const REGION_SAFE: bool = false;

    /// As [`Plugin::load`].
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self>;

    /// As [`Plugin::enable`].
    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        Ok(())
    }

    /// As [`Plugin::disable`].
    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        Ok(())
    }

    /// As [`Plugin::save_state`].
    fn save_state(&self) -> Vec<u8> {
        Vec::new()
    }

    /// As [`Plugin::restore_state`].
    fn restore_state(&self, _state: &[u8]) {}
}

/// Exports a plugin type as the library's entry point: `export_plugin!(MyPlugin)` for a
/// [`Plugin`], `export_plugin!(concurrent MyPlugin)` for a [`ConcurrentPlugin`].
#[macro_export]
macro_rules! export_plugin {
    (concurrent $plugin:ty) => {
        /// The plugin's entry point.
        #[unsafe(no_mangle)]
        pub extern "C" fn soulshale_plugin_abi() -> *const $crate::abi::PluginInfo {
            $crate::__private::info::<$crate::__private::AsConcurrent<$plugin>>()
        }
    };
    ($plugin:ty) => {
        /// The plugin's entry point.
        #[unsafe(no_mangle)]
        pub extern "C" fn soulshale_plugin_abi() -> *const $crate::abi::PluginInfo {
            $crate::__private::info::<$crate::__private::AsSerialized<$plugin>>()
        }
    };
}

/// Logs at `info` level under the plugin's name (`format!` arguments).
#[macro_export]
macro_rules! info {
    ($($arg:tt)*) => { $crate::raw::log($crate::abi::log_level::INFO, &format!($($arg)*)) };
}

/// Logs at `warn` level under the plugin's name (`format!` arguments).
#[macro_export]
macro_rules! warn {
    ($($arg:tt)*) => { $crate::raw::log($crate::abi::log_level::WARN, &format!($($arg)*)) };
}

/// Logs at `error` level under the plugin's name (`format!` arguments).
#[macro_export]
macro_rules! error {
    ($($arg:tt)*) => { $crate::raw::log($crate::abi::log_level::ERROR, &format!($($arg)*)) };
}

/// Logs at `debug` level under the plugin's name (`format!` arguments).
#[macro_export]
macro_rules! debug {
    ($($arg:tt)*) => { $crate::raw::log($crate::abi::log_level::DEBUG, &format!($($arg)*)) };
}

#[doc(hidden)]
pub mod __private {
    pub use crate::entry::{AsConcurrent, AsSerialized, info};
}
