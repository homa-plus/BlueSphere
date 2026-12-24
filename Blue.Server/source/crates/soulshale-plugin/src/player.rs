//! Players: [`Player`] for what any thread may do, [`PlayerMut`] on the player's owner.

use soulshale_abi::advancements::ToastSpec;
use soulshale_abi::client::server_link;
use soulshale_abi::players::{
    ChatSpec, ClientInfo, ClientMod, ParticleSpec, PlayerInfo, PlayerPosition, PlayerState,
    ResourcePackSpec, SoundSpec, TitleSpec,
};
use soulshale_abi::{self as abi, Location, Uuid, Vec3};

use crate::ctx::Ctx;
use crate::entity::EntityMut;
use crate::entity_view::EntityView;
use crate::error::Result;
use crate::event::ResourcePack;
use crate::item::ItemStack;
use crate::key::Key;
use crate::props::Props;
use crate::raw;
use crate::slots::Permission;
use crate::text::Text;
use crate::world::spawn_spec;

/// An online player by UUID: messages, titles, sounds, kicks; usable from any thread and
/// cheap to keep. What it does on the player's owner is on [`PlayerMut`].
#[derive(Clone, Copy, Debug)]
pub struct Player(Uuid);

impl PartialEq for Player {
    fn eq(&self, other: &Player) -> bool {
        self.0.to_u128() == other.0.to_u128()
    }
}

impl Eq for Player {}

impl std::hash::Hash for Player {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.to_u128().hash(state);
    }
}

impl Player {
    /// The player of a UUID.
    pub const fn new(uuid: Uuid) -> Player {
        Player(uuid)
    }

    /// Every online player.
    pub fn online() -> Result<Vec<Player>> {
        Ok(raw::values(raw::players::online)?
            .into_iter()
            .map(Player)
            .collect())
    }

    /// The online player with a name.
    pub fn find(name: &str) -> Result<Player> {
        raw::players::find(name).map(Player)
    }

    /// Its UUID.
    pub fn uuid(&self) -> Uuid {
        self.0
    }

    /// Its name.
    pub fn name(&self) -> Result<String> {
        raw::players::name(self.0)
    }

    /// Its world, game mode, operator level and ping.
    pub fn info(&self) -> Result<PlayerInfo> {
        raw::players::info(self.0)
    }

    /// The hand currently using an item (one of `hand`), or none while idle.
    pub fn item_use_hand(&self) -> Result<Option<u32>> {
        raw::players::item_use_hand(self.0).map(|hand| u32::try_from(hand).ok())
    }

    /// The mods its client says it has (`minecraft:mod_list`), by id with their properties (each
    /// copied out by `f`); `NOT_FOUND` when it sent no list.
    pub fn client_mods(&self, mut f: impl FnMut(&ClientMod)) -> Result<()> {
        raw::players::client_mods(self.0, &mut |m| f(m))
    }

    /// Its client: edition, protocol, version, brand, address (copied out).
    pub fn client(&self, f: impl FnOnce(&ClientInfo)) -> Result<()> {
        let mut f = Some(f);
        raw::players::client(self.0, &mut |info| {
            if let Some(f) = f.take() {
                f(info);
            }
        })
    }

    /// Sends a chat message.
    pub fn send(&self, message: impl Into<Text>) -> Result<()> {
        raw::players::send_message(self.0, &message.into())
    }

    /// Shows a text above the hotbar.
    pub fn action_bar(&self, text: impl Into<Text>) -> Result<()> {
        raw::players::send_action_bar(self.0, &text.into())
    }

    /// Shows a title (fades in ticks).
    pub fn title(
        &self,
        title: &Text,
        subtitle: &Text,
        fade_in: i32,
        stay: i32,
        fade_out: i32,
    ) -> Result<()> {
        let spec = TitleSpec {
            size: soulshale_abi::size_of::<TitleSpec>(),
            title: title.raw(),
            subtitle: subtitle.raw(),
            fade_in_ticks: fade_in,
            stay_ticks: stay,
            fade_out_ticks: fade_out,
        };
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::players::send_title(self.0, &spec) }
    }

    /// Sets the header and footer of its tab list.
    pub fn tab_list(&self, header: &Text, footer: &Text) -> Result<()> {
        raw::players::set_tab_list(self.0, header, footer)
    }

    /// Plays a sound for it (`source` from [`abi::players::sound_source`]);
    /// [`Player::play_sound`] takes a [`Sound`](crate::Sound).
    pub fn sound(
        &self,
        sound: &str,
        source: u32,
        pos: Vec3,
        volume: f32,
        pitch: f32,
    ) -> Result<()> {
        let spec = SoundSpec {
            size: soulshale_abi::size_of::<SoundSpec>(),
            sound: abi::Str::new(sound),
            source,
            pos,
            volume,
            pitch,
            seed: 0,
        };
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::players::play_sound(self.0, &spec) }
    }

    /// Stops sounds (empty name: all of the source).
    pub fn stop_sound(&self, sound: &str, source: u32) -> Result<()> {
        raw::players::stop_sound(self.0, sound, source)
    }

    /// Shows particles to it; [`Player::show_particles`] takes [`Particles`](crate::Particles).
    pub fn particles(
        &self,
        particle: &str,
        pos: Vec3,
        delta: Vec3,
        speed: f32,
        count: i32,
    ) -> Result<()> {
        let spec = ParticleSpec {
            size: soulshale_abi::size_of::<ParticleSpec>(),
            particle: abi::Str::new(particle),
            pos,
            delta,
            speed,
            count,
            force: 0,
        };
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::players::spawn_particle(self.0, &spec) }
    }

    /// Shows it a toast like a completed advancement's, without an advancement (`frame` from
    /// [`abi::advancements::advancement_frame`]).
    pub fn toast(&self, icon: &ItemStack, title: &Text, frame: u32) -> Result<()> {
        let spec = ToastSpec {
            size: abi::size_of::<ToastSpec>(),
            icon: icon.handle(),
            title: title.raw(),
            frame,
        };
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::advancements::toast(self.0, &spec) }
    }

    /// Sends an unsigned chat message its client shows as chat of a chat type
    /// (`minecraft:chat`, a data pack's), with the sender's name and, for types that show one
    /// (`minecraft:msg_command_incoming`), the target's.
    pub fn send_chat(
        &self,
        chat_type: &str,
        message: &Text,
        sender: &Text,
        target: Option<&Text>,
    ) -> Result<()> {
        let none = Text::default();
        let spec = ChatSpec {
            size: abi::size_of::<ChatSpec>(),
            chat_type: abi::Str::new(chat_type),
            message: message.raw(),
            sender: sender.raw(),
            target: target.unwrap_or(&none).raw(),
        };
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::players::send_chat(self.0, &spec) }
    }

    /// Asks its client to load a resource pack; the answers come as
    /// [`PlayerResourcePack`](crate::event::PlayerResourcePack).
    pub fn push_resource_pack(&self, pack: &ResourcePack<'_>) -> Result<()> {
        let none = Text::default();
        let spec = ResourcePackSpec {
            size: abi::size_of::<ResourcePackSpec>(),
            id: pack.id,
            url: abi::Str::new(pack.url),
            hash: abi::Str::new(pack.hash),
            prompt: pack.prompt.unwrap_or(&none).raw(),
            required: abi::Bool::from(pack.required),
        };
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::players::push_resource_pack(self.0, &spec) }
    }

    /// Unloads a resource pack by its id from its client; `None` unloads all.
    pub fn pop_resource_pack(&self, id: Option<Uuid>) -> Result<()> {
        raw::players::pop_resource_pack(self.0, id.unwrap_or(Uuid::NIL), id.is_none())
    }

    /// Sets the links of its pause menu.
    pub fn server_links(&self, links: &[ServerLink<'_>]) -> Result<()> {
        let none = Text::default();
        let links: Vec<abi::client::ServerLink> = links
            .iter()
            .map(|link| {
                let (kind, label) = match link.label {
                    LinkLabel::Known(kind) => (kind, &none),
                    LinkLabel::Custom(label) => (server_link::CUSTOM, label),
                };
                abi::client::ServerLink {
                    kind,
                    label: label.raw(),
                    url: abi::Str::new(link.url),
                }
            })
            .collect();
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::client::server_links(self.0, &links) }
    }

    /// Adds, removes or replaces the extra words its client completes in chat (`action` from
    /// [`abi::client::completion_action`]).
    pub fn chat_completions(&self, action: u32, words: &[&str]) -> Result<()> {
        let words: Vec<abi::Str> = words.iter().map(|word| abi::Str::new(word)).collect();
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::client::chat_completions(self.0, action, &words) }
    }

    /// Kicks it.
    pub fn kick(&self, reason: impl Into<Text>) -> Result<()> {
        raw::players::kick(self.0, &reason.into())
    }

    /// Sends it to another server.
    pub fn transfer(&self, host: &str, port: u32) -> Result<()> {
        raw::players::transfer(self.0, host, port)
    }

    /// Moves it to a location, in any world (it changes owner).
    pub fn move_to(&self, to: &Location) -> Result<()> {
        raw::players::move_to(self.0, to)
    }

    /// Whether it has a permission node.
    pub fn has_permission(&self, node: &str) -> Result<bool> {
        raw::commands::has_permission(self.0, node)
    }

    /// Whether a permission node was allowed or denied to it on purpose, also through a wildcard,
    /// a group or a parent node; [`Permission::Undefined`] when nobody set it and
    /// [`Player::has_permission`] answers by a default (operator status and the defaults of
    /// nodes never count as set). An error when the permission plugin fails: do not take it as
    /// undefined.
    pub fn permission_state(&self, node: &str) -> Result<Permission> {
        use soulshale_abi::commands::permission;
        Ok(match raw::commands::permission_state(self.0, node)? {
            permission::ALLOW => Permission::Allow,
            permission::DENY => Permission::Deny,
            _ => Permission::Undefined,
        })
    }

    /// Sends it a message on a plugin channel.
    pub fn plugin_message(&self, channel: &str, data: &[u8]) -> Result<()> {
        raw::network::send_plugin_message(self.0, channel, data)
    }

    /// Tells its client the channels the plugin receives on (a `minecraft:register` plugin
    /// message), as Bukkit servers do when a player joins: mod clients such as Fabric's send
    /// on a channel only once the server announced it. Call it in
    /// [`PlayerJoin`](crate::event::PlayerJoin) with the channels of
    /// [`Load::channel`](crate::Load::channel).
    pub fn announce_channels(&self, channels: &[&str]) -> Result<()> {
        let names = channels.join("\0");
        raw::network::send_plugin_message(self.0, "minecraft:register", names.as_bytes())
    }

    /// Where it is (world, position, eye, rotation, alive, spectator): what its world
    /// published at the end of its last tick. From any thread and without waiting for the
    /// world, so cheap enough for a voice chat's audio threads.
    pub fn position(&self) -> Result<PlayerPosition> {
        raw::players::position(self.0)
    }

    /// [`Player::position`] of every online player in a world, in one call.
    pub fn positions() -> Result<Vec<PlayerPosition>> {
        raw::values(raw::players::positions)
    }

    /// Sends it a packet body (id as `VarInt`, then the fields).
    pub fn send_packet(&self, body: &[u8]) -> Result<()> {
        raw::network::send(self.0, body, 0)
    }

    /// Shows it the real entity with network id `entity` ([`crate::prop::NETWORK_ID`]) as
    /// `view` says; [`EntityView::default`] shows it as it is again. A new view of this plugin
    /// replaces its old one.
    pub fn entity_view(&self, entity: i32, view: &EntityView) -> Result<()> {
        raw::client::entity_view(self.0, entity, &view.nbt()?)
    }
}

/// A link of the pause menu ([`Player::server_links`]).
#[derive(Clone, Copy, Debug)]
pub struct ServerLink<'a> {
    label: LinkLabel<'a>,
    url: &'a str,
}

#[derive(Clone, Copy, Debug)]
enum LinkLabel<'a> {
    Known(u32),
    Custom(&'a Text),
}

impl<'a> ServerLink<'a> {
    /// A link with one of the client's own labels ([`abi::client::server_link`]).
    pub const fn known(kind: u32, url: &'a str) -> ServerLink<'a> {
        ServerLink {
            label: LinkLabel::Known(kind),
            url,
        }
    }

    /// A link with a label of its own.
    pub const fn custom(label: &'a Text, url: &'a str) -> ServerLink<'a> {
        ServerLink {
            label: LinkLabel::Custom(label),
            url,
        }
    }
}

/// A player on the owner of the context: its movement state, statistics, advancements,
/// inventory and menus; as an entity through [`PlayerMut::entity`], whose methods it has too
/// (`ctx.player(p).health()`).
#[derive(Clone, Copy, Debug)]
pub struct PlayerMut<'c> {
    ctx: &'c Ctx<'c>,
    uuid: Uuid,
    entity: EntityMut<'c>,
}

impl<'c> std::ops::Deref for PlayerMut<'c> {
    type Target = EntityMut<'c>;

    fn deref(&self) -> &EntityMut<'c> {
        &self.entity
    }
}

impl Props for PlayerMut<'_> {
    fn prop(&self, prop: u32) -> Result<crate::Value> {
        self.entity.get(prop)
    }

    fn set_prop(&self, prop: u32, value: &crate::Value) -> Result<()> {
        self.entity.set(prop, value)
    }
}

impl<'c> PlayerMut<'c> {
    pub(crate) fn new(ctx: &'c Ctx<'c>, uuid: Uuid) -> Self {
        PlayerMut {
            ctx,
            uuid,
            entity: EntityMut::new(ctx, uuid),
        }
    }

    /// The player for calls from any thread.
    pub fn player(&self) -> Player {
        Player(self.uuid)
    }

    /// The player as an entity.
    pub fn entity(&self) -> EntityMut<'c> {
        self.entity
    }

    /// Its movement state as the server sees it.
    pub fn state(&self) -> Result<PlayerState> {
        raw::players::state(self.ctx, self.uuid)
    }

    /// Resends the player's current menu to its client.
    pub fn resend_inventory(&self) -> Result<()> {
        raw::players::resend_inventory(self.ctx, self.uuid)
    }

    /// Drops `count` items from an inventory slot (0 to 42) as one item entity at `at`; its
    /// UUID. The slot must still hold `expected`, else nothing happens. `nbt` is the entity's data
    /// as `/summon` takes it, with the dropped stack as its `Item`.
    pub fn drop_slot(
        &self,
        slot: u32,
        expected: &ItemStack,
        count: u32,
        at: Vec3,
        nbt: &str,
    ) -> Result<Uuid> {
        let kind = Key::named(crate::keys::entity_type::ITEM)?;
        let spec = spawn_spec(kind, at, (0.0, 0.0), nbt);
        let expected = expected.handle();
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::entities::drop_slot(self.ctx, self.uuid, slot, expected, count, &spec) }
    }

    /// Requests a respawn as the client would after death.
    pub fn request_respawn(&self) -> Result<()> {
        raw::players::request_respawn(self.ctx, self.uuid)
    }

    /// Moves to another loaded world synchronously in an exclusive task.
    pub fn move_now(&self, to: &Location) -> Result<()> {
        raw::players::move_now(self.ctx, self.uuid, to)
    }

    /// The entity the player spectates; `NotFound` for the player's own view.
    pub fn spectator_target(&self) -> Result<Uuid> {
        raw::players::spectator_target(self.ctx, self.uuid)
    }

    /// A statistic (`minecraft:custom:minecraft:jump`).
    pub fn statistic(&self, name: &str) -> Result<i32> {
        raw::players::statistic(self.ctx, self.uuid, name)
    }

    /// Sets a statistic.
    pub fn set_statistic(&self, name: &str, value: i32) -> Result<()> {
        raw::players::set_statistic(self.ctx, self.uuid, name, value)
    }

    /// Every statistic and obtained advancement criterion in one call, as a JSON object:
    /// `{"stats": {"minecraft.custom:minecraft.jump": 12}, "advancements":
    /// {"minecraft:story/root": {"crafting_table": 1766456000000}}}` (epoch milliseconds).
    pub fn records(&self) -> Result<String> {
        raw::players::records(self.ctx, self.uuid)
    }

    /// Whether it has an advancement.
    pub fn advancement_done(&self, advancement: &str) -> Result<bool> {
        raw::players::advancement_done(self.ctx, self.uuid, advancement)
    }

    /// Grants or revokes a criterion of an advancement (empty: all).
    pub fn set_advancement(&self, advancement: &str, criterion: &str, granted: bool) -> Result<()> {
        raw::players::set_advancement(self.ctx, self.uuid, advancement, criterion, granted)
    }

    /// Gives it a copy of a stack (dropped when the inventory is full).
    pub fn give(&self, stack: &ItemStack) -> Result<()> {
        raw::inventories::give(self.ctx, self.uuid, stack.handle())
    }

    /// Opens a menu ([`crate::Menu`]); its container id.
    pub fn open(&self, menu: &crate::Menu) -> Result<u32> {
        menu.open(self.ctx, self.uuid)
    }

    /// The stack in a slot of its open menu.
    pub fn menu_slot(&self, slot: u32) -> Result<ItemStack> {
        raw::inventories::menu_slot(self.ctx, self.uuid, slot).map(ItemStack::from_handle)
    }

    /// Puts a copy of a stack into a slot of its open menu.
    pub fn set_menu_slot(&self, slot: u32, stack: &ItemStack) -> Result<()> {
        raw::inventories::set_menu_slot(self.ctx, self.uuid, slot, stack.handle())
    }

    /// Closes its menu.
    pub fn close_menu(&self) -> Result<()> {
        raw::inventories::close_menu(self.ctx, self.uuid)
    }

    /// Its open menu: cursor, title, data slots, anvil and merchant.
    pub fn menu(&self) -> crate::menu::OpenMenu<'c> {
        crate::menu::OpenMenu::new(self.ctx, self.uuid)
    }
}
