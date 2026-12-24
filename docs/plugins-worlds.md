# Worlds, blocks and entities

[Plugin development](plugins.md) › Worlds, blocks and entities

## Worlds

`World` handles work from any thread: `World::all()`, `World::find("minecraft:the_nether")`,
`time`, `set_time`, `weather`, `set_weather`, `game_rule`, `set_game_rule`, `info`. `find` takes a
dimension key or the name of a world's folder (`world`, an extra world's folder). The Nether and the
End of the default world also have Bukkit's names, `<level-name>_nether` and `<level-name>_the_end`
(`world_nether`), unless another world is really called so. `World::folder` answers the default
world's folder (`world`) for all three. `World::create`
creates or loads an extra world with its own folder; `unload` unloads it.

On the world's owner, `ctx.world(world)` reaches its blocks, entities and chunks.

## Blocks

```rust
let stone = BlockState::parse("minecraft:stone")?;     // once, in load
let w = ctx.world(world);
if w.block(pos)? == BlockState::parse("minecraft:dirt")? {
    w.set_block(pos, stone)?;                           // with Vanilla's updates
}
```

- `set_block_quietly` sets a block without updating its neighbours.
- `blocks(area)` and `set_blocks(area, states)` read and write a whole box in one call (x
  fastest, then z, then y); positions outside loaded chunks read as `BlockState::NONE` and are
  skipped when written. Keep boxes moderate and split [large edits](#large-edits) into slices.
- `block_entity` and `merge_block_entity` read and change a block entity's data as SNBT.
  Since `soulshale.blocks` 1.10 `entity_nbt_bytes` and `merge_entity_nbt_bytes` do the same with
  binary NBT, without formatting and parsing text.
- Since `soulshale.blocks` 1.10 block entities have persistent data as entities and items do,
  saved in `PublicBukkitValues` as Bukkit servers save it: `block_entity_at(pos)` gives the
  block entity as a `DataHolder`.
- Persistent data is the same everywhere: entities, item stacks, block entities
  (`block_entity_at(pos)`), the world (`world_data()`) and loaded chunks (`chunk_data(x, z)`)
  are each a `DataHolder` (in the prelude) with typed values: `get_data::<i32>("kills")`,
  `put_data("kills", 3)`, `has_data`, `remove_data`, `data_keys`, for `i8` to `i64`, `f32`,
  `f64`, `bool`, `String` and `Vec<u8>`/`Vec<i32>`/`Vec<i64>`. Keys without a namespace are the
  plugin's. The world's and chunks' data is Paper's `BukkitValues` and `ChunkBukkitValues`,
  shared with every plugin; its lists and compounds are reached through
  `raw::worlds::plugin_data`.
- `block_entity_at(pos)` also has typed views of the common block entities: `sign_side(front)`
  and `set_sign_side` (lines as `Text`, colour, glow), `sign_waxed`, `contents` and
  `set_contents` of containers (one half of a double chest), `spawner`/`set_spawner` and
  `set_spawned_type` of monster spawners, `skull_profile`/`set_skull_profile` of player heads,
  `banner_patterns`/`set_banner_patterns` and `custom_name`. Each property of
  `abi::blocks::block_prop` is a method (`lid_open`, `set_furnace_cook_speed`, ...) and each
  action of `abi::blocks::block_action` a `BlockAction` for `act`
  (`act(&BlockAction::jukebox_start())`).
- A `BlockState`'s properties: `properties()`, `property("axis")` and
  `with_property("axis", "x")` for the same block with one value changed.
- Since `soulshale.blocks` 1.10 `heights` reads one of Vanilla's four heightmaps
  (`heightmap::WORLD_SURFACE`, `OCEAN_FLOOR`, `MOTION_BLOCKING`, `MOTION_BLOCKING_NO_LEAVES`)
  of a loaded chunk in one call: 256 heights, the first Y above the highest matching block.
- `biome`, `set_biome`, `light`.
- Explosions (`explode`), ray traces (`raytrace`), the border (`border`, `set_border`) and the
  spawn point (`spawn_point`, `set_spawn_point`).

## Chunks

`chunk_state`, `is_chunk_loaded`, `load_chunk` (loads or generates a chunk now),
`set_force_loaded`. Whole chunk sections are read and written in bulk with `read_chunk` and
`write_chunk` ([Reading and writing whole sections](#reading-and-writing-whole-sections)).

`World::request_chunk(x, z, generate, f)` loads a chunk without waiting, from any thread: the
world's parallel chunk pipeline loads it (with `generate` also generates and later saves one that
never was, as Vanilla does) after the chunks its players need, and `f` runs once on the chunk's
owner while the chunk is held loaded (`chunk_state` tells whether it could be loaded).

### Keeping a chunk loaded

A chunk that no player is near unloads soon after `request_chunk` called `f`. An edit that reads a
chunk, computes on other threads and writes some ticks later keeps it with
`World::hold_chunk(x, z, generate, f)` (since `soulshale.chunks` 1.8). It works like
`request_chunk` and returns a `ChunkHold`: the chunk stays loaded until the hold is dropped.

```rust
// From any thread. `edits` is the plugin's own list.
let hold = world.hold_chunk(x, z, false, move |ctx| {
    // Read the chunk here and give the content to your threads.
    read(ctx, world, x, z)
})?;
edits.insert((x, z), hold);

// Some ticks later, in a task on the world:
write(ctx, world, x, z)?;
if let Some(hold) = edits.remove(&(x, z)) {
    hold.unload()?; // or drop it: the chunk then unloads after the usual delay
}
```

| | `hold_chunk` | `set_ticket` |
|---|---|---|
| Blocks and entities tick | No | Yes |
| Chunks around it | Only as far as its light needs them; none ticks | Two rings are loaded |
| Ends | The hold is dropped | `set_ticket` with `false` |

- **A hold never makes a chunk tick.** Near players, or with a ticket or `/forceload`, the chunk ticks
  as it would without the hold.
- **Every call is a hold of its own.** A chunk with several holds, of one plugin or of many, stays
  until the last one is dropped.
- **No chunk, no hold.** When the request ends without the chunk (it was never generated, or it cannot
  be read), nothing is held. `chunk_state` in `f` tells. Dropping the hold then does nothing.
- **Dropped early:** when the hold is dropped before `f` ran, the request goes on and `f` runs, but
  the chunk does not stay.
- **At most 512 holds per plugin**, in all worlds together (`chunk_limits::MAX_HOLDS`). Beyond that
  the call fails with `ErrorCode::Limit`: drop some holds first. Held chunks take memory like any
  loaded chunk, so hold only what you work on. 512 chunks next to each other take about 35 MiB; far
  apart they take up to 230 MiB, because each brings the chunks around it.
- **Saving:** autosave, `/save-all` and backups save held chunks like all others.
- **Nothing waits for a hold.** The server stops, an empty server pauses and a world unloads as without
  it. The hold ends with the world.
- **Disabling or reloading the plugin** ends its holds.
- `raw::chunks::unload` answers `false` for a held chunk: use `ChunkHold::unload`.

Other languages set `chunk_request_flag::HOLD` in `chunks.request` and end the hold with
`chunks.release` and the id that `request` wrote.

### Large edits

Which call fits depends on how many blocks you change. The costs are a rough order, from one
plugin's measurement with 0.1.0-beta.37; they depend on the hardware and on the blocks.

| Blocks | Read | Write | Cost per block |
|---|---|---|---|
| A few | `block` | `set_block`, `set_block_quietly` | One call each |
| Up to a few thousand | `blocks` (`raw::blocks::get_box`) | `set_blocks`, or `raw::blocks::set_box` with `NO_PHYSICS` | Read: about 10 ns. Write: about 100 ns with `NO_PHYSICS`, several times that with updates |
| Whole 16×16×16 sections | `read_chunk` | `write_chunk` | Read: a few ns. Write: about half of `set_box` with `NO_PHYSICS` |

`write_chunk` sets the blocks without updates unless the write has `updates()`. An entry of
`BlockState::NONE` keeps the block that is there, so it also fits edits that are not whole sections
([below](#reading-and-writing-whole-sections)).

**Split a large edit over ticks.** Run a task on the world's owner that works until its time budget
is used up and goes on in the next tick. `tick_time_left` (since `soulshale.worlds` 1.22) tells how
much of the tick is free:

```rust
const MOST: Duration = Duration::from_millis(25);

fn edit(world: World, mut chunks: Vec<ChunkEdit>) -> Result<()> {
    scheduler::run_on(Owner::World(world.0), 1, move |ctx| {
        let start = Instant::now();
        let budget = (ctx.world(world.0).tick_time_left()? / 2).min(MOST);
        // Always one step, also without time left.
        while let Some(chunk) = chunks.pop() {
            chunk.write(ctx, world)?; // WorldMut::write_chunk
            if start.elapsed() >= budget {
                return edit(world, chunks);
            }
        }
        Ok(())
    })?;
    Ok(())
}
```

`tick_time_left` is advice:

- **What it counts.** 80 % of the tick (its length follows `/tick rate`), less the time used, the
  rest of the world's tick and the server's work after the worlds. Worlds that tick one after another
  (`parallel-dimensions = false`) also leave time for the worlds still to come, and a global task for
  all of them. What is still to come counts as the mean of the last 20 ticks, but at least as the
  last one. Between ticks and while the empty server is paused, it is the time until the next tick is
  due.
- **0 does not mean to do nothing.** The server is late, catches up, sprints or has not ticked yet, or
  another world ticks before this one. Do one small step per tick all the same, or the work never
  ends.
- **Take at most half.** The first plugin sees all the time, the next one only what is left.
- **Keep an upper limit of about 25 ms.** The light, sending and saving of what you change follow in
  later ticks, and the mean sees them late.
- **Only slice work with it.** It depends on the machine, so game logic must not.
- It answers in callbacks of the world and of the global owner, `WRONG_OWNER` everywhere else, and
  never waits.

Prepare the sections before, on a background task.

**From a thread the plugin started itself**, `World::read_chunk_queued` and `write_chunk_queued` do
the same as `read_chunk` and `write_chunk`: the call waits until the world's owner has run it
between two ticks.

- They work only on such a thread. A callback gets `WRONG_OWNER`, and a task of
  `scheduler::run_async` counts as a callback.
- The owner runs queued calls in slices of 20 ms: after that it starts no further one until the
  world's next tick has run. The 20 ms are fixed and come on top of the tick, so many queued calls
  can make the ticks of a busy server too long. For large edits use a task with your own budget, as
  above.

**What players get.** Each changed section goes to the players who see it. When a write replaces most
of a chunk, you can call `raw::chunks::refresh` right after it, in the same task: players then get the
chunk once as a whole, which is much less data. You do not have to: a player whose connection falls
behind gets the changed chunks as a whole anyway.

### Reading and writing whole sections

World editors, terrain tools and rollbacks read whole 16×16×16 sections, change them and write
them back. `soulshale_plugin::chunk::ChunkSections` is the buffer for it: a palette and 4096
indices per section, optionally biomes (per 4×4×4 cell or per block), and the block entities of
the chunk. Reuse one buffer for many chunks, it keeps its memory.

```rust
use soulshale_plugin::chunk::{ChunkRead, ChunkSections, ChunkWrite};

// In a task on the world (`scheduler::run_on`): replaces stone with air in the sections -4 to 3.
// `buf` is a ChunkSections.
let w = ctx.world(world);
w.read_chunk(x, z, -4..=3, ChunkRead::new().block_entities(), &mut buf)?;
undo.store(x, z, &buf); // the plugin's own: palette(), indices(), block_entities_nbt()
buf.set_block_entities_nbt(&[]); // block entities that stay keep their data
for section in &mut buf {
    let old = section.palette().iter().position(|s| *s == stone);
    let new = section.palette_index(air)?;
    if let (Some(old), Some(indices)) = (old, section.indices_mut()) {
        for i in indices.iter_mut().filter(|i| usize::from(**i) == old) {
            *i = new;
        }
    }
}
let changed = w.write_chunk(x, z, &mut buf, ChunkWrite::new())?;
```

**Block states and biomes are numbers of the running server.** They may mean something else after
a restart, an update or a change of data packs. An undo in memory may keep them; for a file or a
database store `BlockState::text` and the names of the biomes. A biome's number is its place in
the list of names:

```rust
let names = soulshale_plugin::registry_entries("minecraft:worldgen/biome")?;
let name = names.get(id as usize);
let plains = names.iter().position(|n| n == "minecraft:plains");
```

- **Writing part of a section:** `section(y).fill(BlockState::NONE)` keeps every block that is
  there until an index points to another state; `KEEP_BIOME` does the same for biomes. A section
  without blocks writes only its biomes.
- **Updates:** blocks are set as they are, without neighbour updates or drops, unless the write
  has `updates()`. Light and heightmaps follow either way. Without updates the contents of a
  container that is replaced are lost; with them they drop, so writing an earlier read back would
  duplicate them.
- **Block entities** are those of the whole chunk, whatever sections were read. A write merges the
  data it is given; `replace_block_entities()` makes it the whole data, for an undo. An undo of
  some sections leaves out the block entities of the others.
- **Loading:** a chunk that is not loaded is `NotLoaded` unless the read or write has `load()`.
- One call covers one chunk: [spread large edits over ticks](#large-edits) by the number of calls.

| Where | `read_chunk`, `write_chunk` | `World::read_chunk_queued`, `write_chunk_queued` |
|---|---|---|
| Task on the world | at once | `WrongOwner` |
| Command, or event while its world ticks (read-only) | reads a loaded chunk, else `WrongOwner`: write in a task on the world | `WrongOwner` |
| Task of another owner | waits until the world is handed over | `WrongOwner` |
| The plugin's own thread | no `Ctx` there | runs between the world's ticks, the call waits |

Between two queued calls the world ticks on: a chunk that nothing keeps loaded may be unloaded
before the write, which then needs `load()` too. [`hold_chunk`](#keeping-a-chunk-loaded) keeps it.

WebAssembly plugins have no threads of their own, so the queued calls are of no use to them.

### Reading chunks on other threads

Work that reads many chunks (rendering, indexing, exports) belongs on the plugin's own threads,
not on a world's owner. A capture is a loaded chunk as it is now, with the current contents of its
chests and other block entities, or the last save of one that is not loaded. The blocks are a cheap
shared copy; only the block entities are copied on the owner. Entities are not part of it. It is
completed into Vanilla's chunk NBT (blocks, biomes, block entities, heightmaps, light) on any
thread:

```rust
// On a thread the plugin started itself, not in a callback or a `run_async` task:
let captures = world.capture_chunks(&[(0, 0), (0, 1), (1, 0)])?; // one hop to the owner
for capture in captures {
    let nbt = capture.nbt()?; // reads storage when needed; may run in parallel
    // decode with any NBT library
}
```

`ChunkCapture::read` (`soulshale.chunks` 1.7) reads whole sections of a capture instead, into the
`ChunkSections` that `read_chunk` fills: blocks as palette and indices, biomes and block entities.
That is much cheaper than NBT, works several times and on several threads at once, and keeps the
capture:

```rust
let capture = ctx.world(world).capture_chunk(x, z)?; // the chunk as it is now
// Later, on any thread, as often as needed:
let mut buf = ChunkSections::new();
capture.read(-4..=19, ChunkRead::new().block_entities(), &mut buf)?;
```

A chunk that was in memory when it was captured reads everywhere, also inside a callback. Any
other is read from storage at the first `read`, which answers `WRONG_OWNER` inside a callback (a
background task may wait for it), and is then as it was last saved at that moment. A capture keeps
the blocks it shares in memory once the world changes them, up to 8 KiB per section, so free it
when you are done. A plugin reads only its own captures, and those it still holds are freed when it
is disabled.

A capture is a copy, no items move. Writing it to a world creates the items in its containers (and
the bees in its hives) a second time wherever the first ones still exist:

- a player or a hopper took them out after the capture,
- they were dropped, by an edit with `updates()` or because someone broke the container,
- the container was picked up with its contents (a shulker box),
- the original is still there, because the capture is written to another place, or the same capture
  is written more than once.

An undo should therefore only put contents back into containers that its own edit emptied or
removed without dropping them.

`World::capture_chunks` captures up to 4096 chunks per call in one task on the world's owner;
`ctx.world(world).capture_chunk(x, z)` captures one inside a callback. A capture that
is dropped is freed. Chunks that were never generated end with `NOT_FOUND`. The region files of a
world lie in its folder (`World::info`), which tells which regions exist.

`event::ChunksSaved` reports, once per tick and world, the chunks that were handed to storage
with changed blocks (autosave, `/save-all`, unloading): what a map or an index needs to bring
up to date. Without a handler the world does not track them.

## Entities

`ctx.entity(uuid)` on the entity's owner: `location`, `kind`, `teleport`, `set_velocity`,
`remove`, properties, names, passengers, attributes and modifiers, effects, persistent data,
equipment slots, and SNBT for import and export.

An attribute modifier of `add_modifier` is saved with the entity. For one that your plugin gives anew
each time, for example at every join, use `add_transient_modifier` (plugin ABI `soulshale.entities`
1.32): it counts the same and is never saved. It ends when a player leaves, when a mob's chunk unloads
or a mob moves to another world, and with the server. A death takes both kinds from a player, as in
Vanilla; with the Open Bukkit Layer installed the player keeps both, as on Paper. A second modifier
with the same id on the same attribute is refused.

Every property of `entities::prop` has a named, typed method (`health()`, `set_glowing(true)`,
`set_fire_ticks(100)`): `bool` for flags, `i64` for counts and ticks, `f64` for other numbers,
`Option<Uuid>` and `Option<Vec3>` for entities and positions. The `PLAYER_*` properties are on
`ctx.player(uuid)` without the prefix (`food()`, `set_may_fly(true)`, `set_walk_speed(0.2)`),
which has every entity method too. The world properties of `worlds::world_prop` are on
`ctx.world(world)` (`set_void_damage(false)`, `difficulty()`). The methods are generated from
the ABI's definition, so each new property gets one; `get(prop::X)` and `set(prop::X, &value)`
stay for codes the SDK does not know yet. Entity actions take an `Action` named after the
action, with what it takes: `ctx.entity(goat).act(&Action::goat_ram().target(victim))`.
`damage(amount, &Damage::of(kind).by(attacker))` hurts an entity as any damage does. `ctx.world(world).spawn(kind, pos, yaw, pitch, nbt)` spawns one;
`entities_near` and `entities_in` find them.

Since `soulshale.entities` 1.17 `get_many` reads several properties in one call, and
`nbt_bytes` and `merge_nbt_bytes` read and merge an entity's data as binary NBT. Since 1.25
`load_nbt_bytes` replaces the data as Vanilla's `Entity.load` does: what the NBT leaves out gets
its default, only the UUID and the passengers stay.

### Many entities at once

Since 1.30 three calls read, spawn and remove a whole list of entities, for editors, schematics and
rollbacks. A list is binary NBT: `{DataVersion, entities: [...]}`, each entity as a chunk saves it
with `id`, `Pos`, `UUID`, plugin data and `Passengers`.

```rust
use soulshale_plugin::abi::entities::{remove_list_flag, spawn_list_flag, spawn_result};

// In a task of the world. Moves what stands in the box ten blocks east.
// `uuids_in` is the plugin's own: the `UUID` of every entity of the list and its passengers.
let world = ctx.world(world);
let list = world.read_entity_list(area, 4096)?;
world.remove_entity_list(&uuids_in(&list), remove_list_flag::DISCARD_CONTENTS)?;
let by = BlockPos { x: 10, y: 0, z: 0 };
for entity in world.spawn_entity_list(&list, by, spawn_list_flag::KEEP_UUIDS)? {
    if entity.result != spawn_result::SPAWNED {
        // Keep entry `entity.entry` of the list: it is not in the world.
    }
}
```

- **Boxes.** An entity belongs to the box that holds the position of its lowest vehicle (`min`
  included, `max` excluded), with everything that rides it. Slices side by side give every entity
  once if they are read in the same tick. Over several ticks an entity can walk from one slice into
  the next: compare the UUIDs.
- **Limits.** A list has at most 4096 entities, passengers included, and 16 MiB
  (`entities::entity_limits`). A box with more answers `LIMIT` and is never cut short: read it in
  smaller slices. A call runs to its end inside the tick and costs a few microseconds per entity
  (filled chest minecarts about 15 to spawn), so split long lists over ticks.
  `NOT_LOADED` means that a chunk of the box or its entities are not there yet. Entities can come a
  little after the blocks of their chunk.
- **Moving.** Read, remove and spawn in the same callback, otherwise the entities change in between.
  `remove_list` drops what chest minecarts, hopper minecarts and chest boats hold, as `remove` does.
  A list has that already, so pass `DISCARD_CONTENTS` or the items are there twice.
- **Copying.** Without `KEEP_UUIDS` every entity gets a new UUID, and leashes between entities of the
  list hold on to the copies. A copy has a copy of every item its original carries, so a command that
  copies entities belongs to administrators.
- **`KEEP_UUIDS`** is for bringing back what the plugin removed itself. The server finds a UUID in use
  only among the loaded entities of this world. An entity that walked into an unloaded chunk or
  another world is there twice afterwards.
- **Blocks first.** Item frames, paintings and leash knots need the block they hang on: place the
  blocks before the entities.
- **What does not move.** The offset moves the position, the block a hanging entity is attached to and
  the knot of a leash. Homes, beds, hives and what villagers remember stay where they were.
- **Riders** sit on their vehicle as after a chunk loaded: each entity has its spawn event, getting on
  has none.
- **What became of them.** A list with a mistake spawns nothing. After that each entity has its own
  result: `SPAWNED`, `EXISTS`, `CANCELLED` by a plugin, `NOT_LOADED` or `REFUSED`. The
  passengers of a vehicle that was not spawned have its result. To try again, send only the entries
  whose lowest vehicle was not spawned. Never send an entry again whose vehicle is in the world: take
  a passenger that is missing out of its `Passengers` and send it as an entry of its own.
- **Scores and teams** are not part of the data, and an entity that is removed loses them, also when
  it comes back with its old UUID. A `Team` the plugin writes into the data is joined.
- **Commands.** A list can hold command block minecarts. Check the entities of a file you did not
  write yourself.
- **Data version.** A list with the `DataVersion` of another Minecraft version is refused.

In an event of a world that ticks, the three calls answer `WRONG_OWNER`. Run a task of the world.

`World::play_sound` and `World::show_particles` (`soulshale.worlds` 1.17) play a `Sound` or show
`Particles` to the players of a world in range (Vanilla's range, or the plugin's with `range`) in
one call from any thread, as Bukkit's `World.playSound` and `spawnParticle` do. The same values go
to one player with `Player::play_sound` and `Player::show_particles`:

```rust
let ding = Sound::new("minecraft:block.note_block.pling").pitch(2.0);
World::find("world")?.play_sound(&ding, pos)?;
player.show_particles(&Particles::new("minecraft:flame").count(20).speed(0.1), pos)?;
```

Players are entities too: `ctx.player(uuid)` adds their movement state, statistics,
advancements, inventories and menus; `Player::new(uuid)` works from any thread for messages,
titles, sounds, particles, kicks, transfers and moves to other worlds (`move_to`).
`records` (since `soulshale.players` 1.26) reads every statistic and obtained advancement
criterion in one call, as JSON.

### Players without a client

`FakePlayer::new(uuid, "Bot").place(ctx, &at)` (`soulshale.fakeplayers` 1.0) joins a player that has no client, as
bot plugins do with `PlayerList.placeNewPlayer` on Paper: a real player in every respect (saved
data, join and quit events, tab list, player count, chunk loading and ticking, mobs and
redstone see them) without the login checks. It works from every context: global events and
tasks, world tasks and other threads place the player before it returns (`OK`: it is in its
world; another world's owner hands it over). An event in the middle of its world's step (a
player's interaction, a block event) cannot have the whole world before it returns: there `OK`
means the world places the player at the next phase boundary of the same tick, in order with
the event's other writes, and its join event comes then; until then the player is not online,
and writes to it wait behind its placement. On Paper the join event comes inside the call
(known deviation, #1975). It returns
`DENIED` while a player with that id is online and `NOT_LOADED` if the spawn chunks cannot
load. A later real login with the same
id takes the normal duplicate path (the placed player leaves first).

The player's input is client packets: `network::receive` handles them with the same checks as
a real client's (movement, interactions, chat). The only thing the server answers on its own is
a teleport confirmation, so a teleport of the server (or a plugin) lands at once. The plugin
moves the player itself, so the server keeps the motion it gives the player's own entity (the
`set_entity_motion` of a hit, knockback or `setVelocity`, the `add_entity_motion` of an
explosion) for it: `raw::fakeplayers::take_packet` (1.1, from any context) returns the
oldest of these packet bodies, nothing when none is left (at most 64 are kept).
`raw::fakeplayers::remove` lets the player quit (saved, quit event, out of the tab list), in a
world's step at the next phase boundary of its tick, and returns `NOT_FOUND` for players that were not placed this way.

## Loot and raids

`raw::loot::roll` rolls a loot table of the loaded data packs in a world: a chest-like context
at an origin with luck, or an entity's with the looted entity and its killer; a seed makes the
roll reproducible. The stacks are item stack handles of the plugin. `raw::raids` lists a
world's raids (center, state, waves, bad omen level, health of the raiders), their raiders
and heroes, and sets a raid's bad omen level.

## Structure templates

`raw::structures` (`soulshale.structures` 1.1) works with structure templates, the format of
structure blocks and Vanilla's `.nbt` files, each step in one call: `load` reads template NBT
(gzip or not), `capture` copies an area of a world (up to 512×384×512 blocks, with its
entities on request), `find` takes one of the data packs or the world's `generated` folder,
`store` registers one under a key (and saves it with `store_flag::SAVE`), `forget` drops it
again. `place` puts a template into a world like a structure block does: rotation, mirror,
integrity with a seed, a palette and the entities. Block entities placed get the template's
data, entities a new UUID each; what stood there before is replaced without dropping its
contents. `info` tells the size, palettes, blocks and entities, `save` the template's NBT.
A template handle belongs to the plugin until `release`.

`capture` and `place` stop their world until they are done: roughly 0.2 µs per block to capture
and 0.3 to 0.6 µs to place, so 64×64×64 blocks can take longer than a tick. Two ways around that:

- `place_begin` plans the placement on a thread of the server, then `place_part` places about as
  many blocks per call as you say, e.g. once per tick until it returns true. All parts together
  give the same result as one `place`, however you cut them.
- [`read_chunk` and `write_chunk`](#reading-and-writing-whole-sections) move plain blocks of large
  areas faster and chunk by chunk.

```rust
let placement = raw::structures::place_begin(ctx, world, template, &spec)?;
// Then once per tick:
if raw::structures::place_part(ctx, world, placement, 20_000)? {
    raw::structures::place_release(placement)?;
}
```

The world goes on between two parts: water flows and sand falls. Place with `place_flag::STRICT`
where that matters. `place_release` before the end leaves out the
rest; what was placed stays. A placement that
is not complete when the server stops is not continued.

To turn block states without a template (clipboards, palettes), use
`raw::blocks::transform_states(states, rotation, mirror, &mut out)` (`soulshale.blocks` 1.17) for
a list or `BlockState::transformed(rotation, mirror)` for one state, with the constants of
`abi::structures::rotation` and `mirror`. It is the logic templates are placed with: mirrored
first, then rotated clockwise as seen from above. It works on any thread and needs no world.
`BlockState::NONE` stays as it is; an unknown state is an error and nothing is written. Only the
states turn: move the positions, block entity data (such as a jigsaw's) and entities yourself.

## Data of older versions

What a plugin saves itself (schematics, kits, shops, an undo history) is not upgraded with the
world. Save the server's data version with it (`DataVersion::current()`), and on reading let the
server bring the data to its version: the fixes are the ones worlds get.

```rust
let saved = DataVersion(file.data_version);            // e.g. 2586, Minecraft 1.16.5
let state = saved.block_state("minecraft:grass_path")?; // Some(dirt_path); None: block is gone
let biome = saved.biome("minecraft:mountains")?;       // minecraft:windswept_hills
let chest = saved.block_entity(&nbt)?;                 // binary NBT with its `id`
let zombie = saved.entity(&nbt)?;                      // with its passengers
let stack = saved.item(&nbt)?;                         // an ItemStack
```

In other languages: `blocks.upgrade_state` (`soulshale.blocks` 1.18), `data.upgrade_nbt` and
`data.upgrade_biome` (`soulshale.data` 1.9). They work on any thread, also in `load`; only the
`ItemStack` of `item` needs the running server.

- **Versions**: from 1.12 (data version 1139) to the server's. Numeric block and item ids (1.12
  schematics) are not covered; block states have the names 1.12 gave them
  (`minecraft:stone[variant=granite]`).
- **Data of the server's own version** goes through the same checks and comes back as it was, so
  call these functions for every file and you find a mistake before the next Minecraft update does.
- **Success** means that every fix the server knows was applied, not that it knows the content.
  Block entities, items and fields of mods come back unchanged. Only `block_state` tells that
  a block does not exist.
- **Errors**: `UNSUPPORTED` for a version outside the range or an unknown kind, `INVALID_ARGUMENT`
  for data that is not what it should be (no NBT, no `id`, an item stack from before 1.20.5
  without `Count`, a text that is no block state), `LIMIT` for a record that is too large, `ERROR`
  when the system starts no thread for a deeply nested record (try again later). Keep the
  original on every error, and whenever something is missing from the result.
- **Limits**: a record has at most 2 MiB, takes at most 32 MiB in memory when it is read and is
  nested at most 512 levels deep; the result may be larger than 2 MiB, but not deeper. The upgrade
  itself needs more memory than that, see **Time and memory**.
- **Save the text of a block state, never its number**: a `BlockState` is valid until the server
  stops.
- **Newer data** is refused. A plugin may pass the server's version for it instead: then nothing
  is changed, and what the older server does not know is lost when the data is used.
- **What a single record cannot know**: some fixes of 1.13 look at the block and its block entity
  together. The colour of a 1.12 bed is in its block entity, so its state gives a red bed; a
  trapped chest from before 1.13.1 has the id of a normal one.
- **Time and memory**: tens of microseconds for a common record, but one to two seconds and 200 MiB of memory
  for the worst one within the limits, several seconds on a slow or busy machine. A few small
  records are fine in a callback; whatever comes from players or in bulk belongs into
  `scheduler::run_async`. A WebAssembly plugin's record and result count towards its memory limit
  (64 MiB by default); the time inside the server does not count towards its deadline, but a
  callback on a world thread ends after 10 seconds in all, and a plugin that holds up ticks for too
  long is stopped.

## Maps

`raw::maps` reads and changes a map by its id (scale, centre, dimension, tracking, lock),
creates maps, reads their colours and the players their updates go to. A plugin that draws a
map itself (Bukkit's `MapRenderer`s) sets `set_plugin_drawn`: the server then sends no
colours of its own for that map, and the plugin sends its pixels and cursors with
`player.view().map(id, &MapCanvas::new().pixels(x, z, width, &colors))` ([Client views](plugins-packets.md#client-views)).

## Trimming chunks

`raw::trim` (`soulshale.trim` 1.1) is the world storage side of removing barely visited
chunks; the trim plugin (`soulshale-trim`) is its user. A plugin never writes region
files: `scan_region` judges the stored chunks of a region (time players spent near them, block
entities and entities of players, unknown or unreadable data) and gives each a fingerprint of
its records; `places` and `poi_places` name the chunks that stay around places of players, the
spawn and online players. `remove` takes the chunks of one region with their fingerprints:
the server reads them again, keeps every chunk whose records changed since the scan or that
the rules keep now, writes the others into the undo store (`trim/` in the server folder) and
syncs it, and only then deletes, on the world's thread, those that are not loaded, have no
player near and were not saved meanwhile. `restore` puts an undo file back where the world
holds no chunk now, each chunk once; `run_create`, `runs`, `run_read`, `run_write` and
`run_remove` keep a trim's state (`run.json`), `backup` makes a named backup, `busy` tells when
ticks are slow. A trim belongs to the plugin that made it: no other plugin sees, restores or
deletes it. Worlds of plugin generators are refused.

### Removing chosen chunks

`remove_chosen` (since 1.1) removes exactly the chunks an operator chose, so that new terrain is
generated there (`//delchunks` of a world editor): up to 1024 chunks of one region per call, with
everything in them, buildings and full containers too. It saves and unloads those that are still
loaded, puts the chunk, entity and POI records into the undo store and then deletes them.
`results` says for each chunk what happened:

| `trim_keep` | The chunk |
| --- | --- |
| `NONE` | was removed |
| `PLAYER` | stays: a player is within the view distance and two chunks |
| `LOADED` | stays: a ticket keeps it loaded (`/forceload`, a portal, a plugin; also the ring of chunks around it), or it did not unload within some seconds, e.g. with `/save-off` or while the server does not tick |
| `CHANGED` | stays: it was saved in between, try again |
| `UNREADABLE` | stays: a record of it cannot be read, so it could not be put back |
| `MISSING` | was not stored: nothing to do |

- **The server asks nobody.** Give the command a permission of its own and a confirmation that
  shows the number of chunks.
- **Call it from a thread of the plugin's own.** It waits for the world and the disk, some seconds
  for a region of loaded chunks, which unload in small groups. It needs a server that ticks.
- **Use one trim per command**, `run_remove` it when nobody will undo the command any more, and
  compare `world().free_bytes` with the size of the chunks (`scan_region`) first: the undo store is
  a full copy.
- **Beds, last positions of offline players, lit portals and lodestones are not protected.**
  `places` and `poi_places` name them; warn before removing them.
- **New terrain does not match its old neighbours exactly:** trees, double chests and portals can
  be cut at the border, and generated chests have new loot.
- **The End's exit portal does not come back.** Its chunks (around 0 0) are generated without it, and
  the dragon fight places it only when a dragon dies or is summoned again. Keep those chunks.
- **A crash or a stop in the middle (`gone`) loses and doubles nothing.** The world is saved before
  the undo store is written. A chunk that is in both afterwards is taken out of the undo store when
  the world opens again, before anybody can change it.

## AI

Mobs follow goals: `ctx.entity(mob).add_goal(Goal::new(priority, flags, can_use, tick))` adds
one that reads the mob's state each tick and answers with actions (move, look, jump, target).
`set_target`, `navigate`, `move_to`, `attack` and `clear_goals` steer a mob directly;
A goal that has to ask the API implements `MobGoal`: its functions get a context that reads the
world and steers the mob (`add_context_goal(ContextGoal::new(key, priority, flags, goal))`).

`ctx.world(world).spawn_npc(&Npc::player("Guard").ai(true), pos, yaw, pitch)` spawns an NPC that
clients see as a player (with a `skin`), `Npc::mob(kind)` one of another type. See the example
`npc`.
