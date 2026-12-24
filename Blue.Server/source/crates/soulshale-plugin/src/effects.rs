//! [`Sound`] and [`Particles`]: what is played or shown, for one player or for the players of a
//! world in range.

use soulshale_abi::players::{ParticleSpec, SoundSpec, sound_source};
use soulshale_abi::worlds::Broadcast;
use soulshale_abi::{self as abi, Uuid, Vec3};

use crate::error::Result;
use crate::player::Player;
use crate::raw;
use crate::world::World;

/// A sound to play ([`Player::play_sound`], [`World::play_sound`]).
///
/// ```no_run
/// # use soulshale_plugin::{Sound, prelude::*};
/// # fn f(world: World, at: Vec3) -> Result<()> {
/// world.play_sound(&Sound::new("minecraft:block.note_block.pling").pitch(2.0), at)
/// # }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Sound<'a> {
    name: &'a str,
    source: u32,
    volume: f32,
    pitch: f32,
    seed: i64,
    range: f64,
    except: Uuid,
}

impl<'a> Sound<'a> {
    /// A sound event (also one of a resource pack) in the `master` category, at normal volume
    /// and pitch.
    #[must_use]
    pub const fn new(name: &'a str) -> Sound<'a> {
        Sound {
            name,
            source: sound_source::MASTER,
            volume: 1.0,
            pitch: 1.0,
            seed: 0,
            range: 0.0,
            except: Uuid::NIL,
        }
    }

    /// Its category ([`abi::players::sound_source`]).
    #[must_use]
    pub const fn source(mut self, source: u32) -> Sound<'a> {
        self.source = source;
        self
    }

    /// Its volume (1 is normal; above 1 widens its range).
    #[must_use]
    pub const fn volume(mut self, volume: f32) -> Sound<'a> {
        self.volume = volume;
        self
    }

    /// Its pitch, 0.5 to 2.
    #[must_use]
    pub const fn pitch(mut self, pitch: f32) -> Sound<'a> {
        self.pitch = pitch;
        self
    }

    /// The seed that chooses among the variants of the sound.
    #[must_use]
    pub const fn seed(mut self, seed: i64) -> Sound<'a> {
        self.seed = seed;
        self
    }

    /// For [`World::play_sound`]: the players within this many blocks hear it, instead of
    /// Vanilla's range (16 blocks, times the volume when above 1).
    #[must_use]
    pub const fn range(mut self, blocks: f64) -> Sound<'a> {
        self.range = blocks;
        self
    }

    /// For [`World::play_sound`]: a player who does not hear it.
    #[must_use]
    pub const fn except(mut self, player: Uuid) -> Sound<'a> {
        self.except = player;
        self
    }

    fn raw(&self, pos: Vec3) -> SoundSpec {
        SoundSpec {
            size: abi::size_of::<SoundSpec>(),
            sound: abi::Str::new(self.name),
            source: self.source,
            pos,
            volume: self.volume,
            pitch: self.pitch,
            seed: self.seed,
        }
    }
}

/// Particles to show ([`Player::show_particles`], [`World::show_particles`]).
///
/// ```no_run
/// # use soulshale_plugin::{Particles, prelude::*};
/// # fn f(world: World, at: Vec3) -> Result<()> {
/// let dust = Particles::new("minecraft:dust{color:[1.0,0.0,0.0],scale:1.0}");
/// world.show_particles(&dust.count(20).spread(Vec3 { x: 0.5, y: 0.5, z: 0.5 }), at)
/// # }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Particles<'a> {
    particle: &'a str,
    spread: Vec3,
    speed: f32,
    count: i32,
    force: bool,
    range: f64,
    except: Uuid,
}

impl<'a> Particles<'a> {
    /// One particle as `/particle` takes it: its id with options as SNBT
    /// (`minecraft:dust{color:[1.0,0.0,0.0],scale:1.0}`), without spread or speed.
    #[must_use]
    pub const fn new(particle: &'a str) -> Particles<'a> {
        Particles {
            particle,
            spread: Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            speed: 0.0,
            count: 1,
            force: false,
            range: 0.0,
            except: Uuid::NIL,
        }
    }

    /// How many (0: one particle that moves along [`Particles::spread`]).
    #[must_use]
    pub const fn count(mut self, count: i32) -> Particles<'a> {
        self.count = count;
        self
    }

    /// The spread on each axis (with a count of 0: the direction of motion).
    #[must_use]
    pub const fn spread(mut self, spread: Vec3) -> Particles<'a> {
        self.spread = spread;
        self
    }

    /// Their speed.
    #[must_use]
    pub const fn speed(mut self, speed: f32) -> Particles<'a> {
        self.speed = speed;
        self
    }

    /// Shows them up to 512 blocks away instead of 32, as `/particle … force`.
    #[must_use]
    pub const fn force(mut self) -> Particles<'a> {
        self.force = true;
        self
    }

    /// For [`World::show_particles`]: the players within this many blocks see them, instead of
    /// Vanilla's range (32 blocks, 512 with [`Particles::force`]).
    #[must_use]
    pub const fn range(mut self, blocks: f64) -> Particles<'a> {
        self.range = blocks;
        self
    }

    /// For [`World::show_particles`]: a player who does not see them.
    #[must_use]
    pub const fn except(mut self, player: Uuid) -> Particles<'a> {
        self.except = player;
        self
    }

    fn raw(&self, pos: Vec3) -> ParticleSpec {
        ParticleSpec {
            size: abi::size_of::<ParticleSpec>(),
            particle: abi::Str::new(self.particle),
            pos,
            delta: self.spread,
            speed: self.speed,
            count: self.count,
            force: abi::Bool::from(self.force),
        }
    }
}

fn broadcast(range: f64, except: Uuid) -> Broadcast {
    Broadcast {
        size: abi::size_of::<Broadcast>(),
        range,
        except,
    }
}

impl Player {
    /// Plays a sound at a position for this player only.
    pub fn play_sound(&self, sound: &Sound<'_>, pos: Vec3) -> Result<()> {
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::players::play_sound(self.uuid(), &sound.raw(pos)) }
    }

    /// Shows particles at a position to this player only.
    pub fn show_particles(&self, particles: &Particles<'_>, pos: Vec3) -> Result<()> {
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::players::spawn_particle(self.uuid(), &particles.raw(pos)) }
    }
}

impl World {
    /// Plays a sound at a position for the players of the world in range, in one call (Bukkit's
    /// `World.playSound`). Where players are is what the world published at the end of its last
    /// tick.
    pub fn play_sound(&self, sound: &Sound<'_>, pos: Vec3) -> Result<()> {
        let to = broadcast(sound.range, sound.except);
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::worlds::play_sound(self.0, &sound.raw(pos), &to) }
    }

    /// Shows particles at a position to the players of the world in range, in one call
    /// (Bukkit's `World.spawnParticle`), placed as for [`World::play_sound`].
    pub fn show_particles(&self, particles: &Particles<'_>, pos: Vec3) -> Result<()> {
        let to = broadcast(particles.range, particles.except);
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::worlds::particles(self.0, &particles.raw(pos), &to) }
    }
}
