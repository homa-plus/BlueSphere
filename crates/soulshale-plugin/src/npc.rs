//! [`Npc`], an entity the plugin controls, and [`FakePlayer`], a player without a client.

use soulshale_abi::ai::{NpcSpec, npc_flag};
use soulshale_abi::fakeplayers::FakePlayerSpec;
use soulshale_abi::{self as abi, Location, Uuid, Vec3};

use crate::ctx::Ctx;
use crate::error::Result;
use crate::key::Key;
use crate::raw;
use crate::view::textures_json;
use crate::world::WorldMut;

/// An NPC to spawn ([`WorldMut::spawn_npc`]): an entity the plugin controls, which is never
/// saved and never despawns. [`EntityMut`](crate::EntityMut) steers it: goals, `navigate`,
/// `attack` and its properties.
///
/// ```no_run
/// # use soulshale_plugin::{Npc, prelude::*};
/// # fn f(ctx: &Ctx<'_>, at: Location) -> Result<()> {
/// let guard = Npc::player("Guard").ai(true);
/// let uuid = ctx.world(at.world).spawn_npc(&guard, at.pos, at.yaw, 0.0)?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
pub struct Npc {
    /// `None`: a player.
    kind: Option<Key>,
    uuid: Uuid,
    name: String,
    properties: String,
    flags: u32,
}

impl Npc {
    fn new(kind: Option<Key>, name: String) -> Npc {
        Npc {
            kind,
            uuid: Uuid::NIL,
            name,
            properties: String::new(),
            flags: 0,
        }
    }

    /// An NPC clients see as a player with a profile name (1 to 16 characters).
    #[must_use]
    pub fn player(name: impl Into<String>) -> Npc {
        Npc::new(None, name.into())
    }

    /// An NPC of another living entity's type (`minecraft:villager`).
    #[must_use]
    pub fn mob(kind: Key) -> Npc {
        Npc::new(Some(kind), String::new())
    }

    /// Its UUID (random by default).
    #[must_use]
    pub fn uuid(mut self, uuid: Uuid) -> Npc {
        self.uuid = uuid;
        self
    }

    /// A player NPC's skin: the `textures` property's value and signature, as a profile lookup
    /// gives them.
    #[must_use]
    pub fn skin(mut self, value: &str, signature: Option<&str>) -> Npc {
        self.properties = textures_json(value, signature);
        self
    }

    /// A player NPC's profile properties as a JSON array of `{"name", "value", "signature"}`.
    #[must_use]
    pub fn properties(mut self, json: impl Into<String>) -> Npc {
        self.properties = json.into();
        self
    }

    /// Whether the tab list shows a player NPC (not by default).
    #[must_use]
    pub fn listed(self, listed: bool) -> Npc {
        self.flag(npc_flag::LISTED, listed)
    }

    /// Whether its Vanilla AI runs (goals, target selection; not by default). Without it only
    /// its navigation and movement do.
    #[must_use]
    pub fn ai(self, ai: bool) -> Npc {
        self.flag(npc_flag::AI, ai)
    }

    fn flag(mut self, flag: u32, on: bool) -> Npc {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
        self
    }
}

impl WorldMut<'_> {
    /// Spawns an NPC; its UUID. Fails with
    /// [`ErrorCode::InvalidArgument`](crate::ErrorCode::InvalidArgument) for a type that is no
    /// living entity's, a bad name or bad properties, or a UUID in use.
    pub fn spawn_npc(&self, npc: &Npc, at: Vec3, yaw: f32, pitch: f32) -> Result<Uuid> {
        let kind = match npc.kind {
            Some(kind) => kind,
            None => Key::of("minecraft:player")?,
        };
        let spec = NpcSpec {
            size: abi::size_of::<NpcSpec>(),
            kind: kind.raw(),
            pos: at,
            yaw,
            pitch,
            uuid: npc.uuid,
            name: abi::Str::new(&npc.name),
            properties: abi::Str::new(&npc.properties),
            flags: npc.flags,
        };
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::ai::spawn_npc(self.ctx(), self.world().0, &spec) }
    }
}

/// A player without a client ([`FakePlayer::place`]), as bot plugins place them: a real player
/// in every respect (saved data, join and quit events, tab list, chunk loading), without the
/// login checks. [`network::receive`](crate::network::receive) is its input and
/// [`raw::fakeplayers::remove`] lets it quit.
#[derive(Clone, Debug)]
pub struct FakePlayer {
    uuid: Uuid,
    name: String,
    properties: String,
    view_distance: i32,
}

impl FakePlayer {
    /// A player with a UUID nobody online has and a name (1 to 16 characters), without a skin
    /// and with the server's view distance.
    #[must_use]
    pub fn new(uuid: Uuid, name: impl Into<String>) -> FakePlayer {
        FakePlayer {
            uuid,
            name: name.into(),
            properties: String::new(),
            view_distance: 0,
        }
    }

    /// Its skin, as [`Npc::skin`].
    #[must_use]
    pub fn skin(mut self, value: &str, signature: Option<&str>) -> FakePlayer {
        self.properties = textures_json(value, signature);
        self
    }

    /// Its profile properties, as [`Npc::properties`].
    #[must_use]
    pub fn properties(mut self, json: impl Into<String>) -> FakePlayer {
        self.properties = json.into();
        self
    }

    /// Its client's view distance in chunks (0: the server's).
    #[must_use]
    pub fn view_distance(mut self, chunks: i32) -> FakePlayer {
        self.view_distance = chunks;
        self
    }

    /// Joins it: at `at`, or where it left when it has saved data. When this returns it is
    /// online; only in an event in the middle of its world's step it joins at the next phase
    /// boundary of the tick. Fails with [`ErrorCode::Denied`](crate::ErrorCode::Denied) while a
    /// player with its UUID is online and with
    /// [`ErrorCode::NotLoaded`](crate::ErrorCode::NotLoaded) when its chunks cannot be loaded.
    pub fn place(&self, ctx: &Ctx<'_>, at: &Location) -> Result<()> {
        let spec = FakePlayerSpec {
            size: abi::size_of::<FakePlayerSpec>(),
            id: self.uuid,
            name: abi::Str::new(&self.name),
            properties: abi::Str::new(&self.properties),
            at: *at,
            view_distance: self.view_distance,
        };
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::fakeplayers::place(ctx, &spec) }
    }
}
