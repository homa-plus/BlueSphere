//! [`NewWorld`]: an extra world to create or open.

use soulshale_abi::worlds::{WorldCreate, environment, world_create_flag};
use soulshale_abi::{self as abi, Vec3};

use crate::ctx::Ctx;
use crate::error::Result;
use crate::raw;
use crate::world::World;

/// An extra world to create, or to load when its folder holds one (which keeps its seed,
/// generator, dimension type and spawn).
///
/// ```no_run
/// # use soulshale_plugin::{NewWorld, prelude::*};
/// # fn f() -> Result<()> {
/// let arena = NewWorld::new("arena").generator("void").create()?;
/// # Ok(()) }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct NewWorld<'a> {
    name: &'a str,
    environment: u32,
    generator: &'a str,
    seed: i64,
    flags: u32,
    dimension_type: &'a str,
    spawn: Vec3,
    spawn_yaw: f32,
}

impl<'a> NewWorld<'a> {
    /// An overworld with Vanilla's generator and a random seed. `name` is its folder (letters,
    /// digits, `_`, `-`, `.`), or the key of a dimension in another namespace (`myplugin:sky`).
    #[must_use]
    pub const fn new(name: &'a str) -> NewWorld<'a> {
        NewWorld {
            name,
            environment: environment::NORMAL,
            generator: "",
            seed: 0,
            flags: 0,
            dimension_type: "",
            spawn: Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            spawn_yaw: 0.0,
        }
    }

    /// Its environment ([`abi::worlds::environment`]).
    #[must_use]
    pub const fn environment(mut self, environment: u32) -> NewWorld<'a> {
        self.environment = environment;
        self
    }

    /// Its generator: `normal`, `flat`, `void`, `amplified`, `large_biomes`, the key of a
    /// dimension whose generator it takes, or a plugin's (`plugin:<name>[:<id>]`).
    #[must_use]
    pub const fn generator(mut self, generator: &'a str) -> NewWorld<'a> {
        self.generator = generator;
        self
    }

    /// Its seed.
    #[must_use]
    pub const fn seed(mut self, seed: i64) -> NewWorld<'a> {
        self.seed = seed;
        self.flags |= world_create_flag::SEED;
        self
    }

    /// Its dimension type, a data pack's key, instead of its environment's.
    #[must_use]
    pub const fn dimension_type(mut self, dimension_type: &'a str) -> NewWorld<'a> {
        self.dimension_type = dimension_type;
        self
    }

    /// Its spawn point, instead of searching one: creating it then generates no chunks.
    #[must_use]
    pub const fn spawn(mut self, pos: Vec3, yaw: f32) -> NewWorld<'a> {
        self.spawn = pos;
        self.spawn_yaw = yaw;
        self.flags |= world_create_flag::SPAWN;
        self
    }

    /// Further flags of [`abi::worlds::world_create_flag`] (`NO_STRUCTURES`, `EXISTING`, …).
    #[must_use]
    pub const fn flags(mut self, flags: u32) -> NewWorld<'a> {
        self.flags |= flags;
        self
    }

    /// Creates or loads it; it is ready in the next tick
    /// ([`event::WorldLoad`](crate::event::WorldLoad)).
    pub fn create(&self) -> Result<World> {
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::worlds::create(&self.raw()) }.map(World)
    }

    /// [`NewWorld::create`] that opens the world before it returns, so an exclusive context can
    /// use it at once. In another context it is `create`.
    pub fn open(&self, ctx: &Ctx<'_>) -> Result<World> {
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::worlds::open(ctx, &self.raw()) }.map(World)
    }

    fn raw(&self) -> WorldCreate {
        WorldCreate {
            size: abi::size_of::<WorldCreate>(),
            name: abi::Str::new(self.name),
            environment: self.environment,
            generator: abi::Str::new(self.generator),
            seed: self.seed,
            flags: self.flags,
            dimension_type: abi::Str::new(self.dimension_type),
            spawn: self.spawn,
            spawn_yaw: self.spawn_yaw,
        }
    }
}
