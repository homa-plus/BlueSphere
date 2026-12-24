# Providers and services

[Plugin development](plugins.md) › Providers and services

## Chunk generators

`slots::generator(name, replace, create)` registers a generator; worlds choose it with
`generator = "plugin:<name>[:<id>]"` ([Worlds](worlds.md#world-generators)), and `replace`
makes it the generator of worlds that name none. `create` makes one `ChunkGenerator` per world
from its `GenWorldView` (name, seed, height, biomes, and the `<id>` as `generator_id()`);
its `steps` say which of the server's own steps still run (biomes, caves, decorations,
structures, mobs) and which the plugin does. Generators run on many threads at once and get
whole chunks as arrays of numeric block state ids (`BlockState::parse(..).0`).

```rust
slots::generator("flat", false, |_world| {
    Ok(Box::new(Flat { layers: vec![BlockState::parse("bedrock")?.0] }) as Box<dyn ChunkGenerator>)
})?;
```

`slots::Generator::named(name)` registers one with optional calls, which its `ChunkGenerator`
answers through default methods; each is made only when chosen:

- `.replace()`: as `replace` above.
- `.biomes_at()`: a generator with its own biome step answers `biomes_at` for single 4×4×4
  cells. The server's structures (villages, monuments, strongholds), carvers and
  `/locate biome` then follow the plugin's biomes instead of the built-in biome source. It is
  called from many threads at once; an error stops the world's generation.
- `.population()`: `populate` gets the 3×3 areas of the populate step (blocks as in `step`) and
  a `Population` that adds entities as SNBT with `id` and an absolute `Pos` inside an area.
  Without it, `populate` runs `step(gen_step::POPULATE, ..)`.
- `.block_entities()`: `Population::block_entity(cx, cz, snbt)` also adds block entities (with
  `id` and absolute `x`, `y`, `z`) to the area of chunk `cx`, `cz`; the block there must have
  that type.
- `.existing_block_entities()`: `Population::existing()` lists the block entities the areas hold
  (type, position, network NBT); the server copies them out for every call.
- `.spawn()`: `spawn` names the column where the spawn search of a new world starts (Vanilla's
  generator origin, the role of Bukkit's `getFixedSpawnLocation`), for example dry land the
  generator knows of. The server searches that chunk first, then the chunks around it, for a
  column a player can spawn on. Without it, or when `spawn` returns `None`, the search starts
  at chunk 0, 0.

In the populate step, `GenChunkView::structures()` lists the boxes (lowest and highest block) of
the structure pieces that reach the area, also in its chunks whose structures the server
places later, so a generator can keep its trees and rocks out of villages and outposts
(`soulshale.slots` 1.12). A piece that settles on the ground only when it is placed (a temple,
an igloo, a shipwreck, a buried treasure) reaches over the world's whole height until then. In
the terrain steps (noise, surface, bedrock, caves) it lists the pieces that reach the chunk, so
a generator shaping caves or riverbeds there can keep its distance too (`soulshale.slots` 1.13).
It is empty in the biome step and without the built-in structures.

```rust
slots::Generator::named("lands").biomes_at().population().register(|world| {
    Ok(Box::new(Lands::new(world)?) as Box<dyn ChunkGenerator>)
})?;
```

A record the server cannot place (outside the call's areas, a block entity on the wrong block)
stops the world's generation.

### Density functions

A generator that keeps the server's terrain steps can still shape the terrain and the climate:
`slots::density_function(name, create)` registers the density function type
`<plugin>:<name>`, and a generator registered with `.densities()` names in
`ChunkGenerator::densities` which density functions of the world's noise settings its types
replace, as (target, type) pairs. A target is a noise router field (`final_density`, `depth`,
`continents`, `erosion`, `ridges`, `temperature`, `vegetation`, `chunk_surface_level`), a field
of the aquifers (`barrier`, `fluid_level_floodedness`, `fluid_level_spread`, `lava`,
`exclusion`, `surface_level`: where caves fill with water or lava and how high;
`soulshale.slots` 1.13) or a
`worldgen/density_function` entry (`minecraft:overworld/sloped_cheese`, the caves'
`minecraft:overworld/caves/noodle`, the ore veins' `minecraft:overworld/ore_vein/toggle`), which
is then replaced wherever the settings use it. Everything else of the built-in generator follows: biomes, noise
caves, aquifers, ore veins, surface rules, carvers, structure heights and their terrain
adaptation, `/locate` and the spawn search.

`create` makes one `DensityFunction` per world, with the least and greatest value it can have
(`Density::new(f, min, max)`; the server skips sampling where these bounds show the result
cannot change, so values outside them generate wrong terrain) and, with `.columns()`, that it
does not depend on Y. `sample(grid, out)` gets regular grids of block positions (the corners of
the interpolation cells, one point per column for column functions; single points where the
server looks values up one by one) and writes one value per point, Y fastest, then X, then Z.
It runs on many threads at once, must give the same value for the same position every time,
and an error stops the world's generation.

```rust
slots::density_function("height", |world| {
    Ok(Density::new(Height::new(world.seed()), -1.0, 1.0).columns())
})?;
slots::Generator::named("lands").densities().register(|world| {
    Ok(Box::new(Lands::new(world)?) as Box<dyn ChunkGenerator>)
})?;
// In Lands: fn densities(&self) -> Vec<(String, String)> {
//     vec![("minecraft:overworld/continents".into(), "lands:height".into())]
// }
```

Where strongholds lie depends on the climate, and the server searches it once per world, in the
background: with an expensive density function that takes minutes. It keeps the result for the
next start if every density function of the world names what its values depend on besides the
plugin's library and the world (`soulshale.slots` 1.14):

```rust
Ok(Density::new(f, min, max).keyed(config.to_string()))
```

Pass everything that changes a value: the configuration in effect, the content of other files the
function reads; an empty text if there is nothing. The server adds the seed, the data packs, its
own version and the plugin's version and library, so a new build searches again by itself.
Without `keyed` the server searches at every start. While it searches, `/locate structure
minecraft:stronghold` says so, eyes of ender find nothing and chunks generate as always.

A density function can also wrap the function it replaces instead of computing it anew
(`Density::new(f, min, max).wrapping()`, `soulshale.slots` 1.13): `sample` then finds the
replaced function's values at the grid's points in `out` and writes its own in their place.
Returning them unchanged keeps the built-in terrain block for block; taking the minimum with
its own value carves (`minecraft:overworld/caves/entrances`), the maximum fills
(`minecraft:overworld/caves/pillars`), a factor scales noodle or spaghetti caves where the
generator wants more or fewer of them. `min` and `max` then bound only the values it writes in
place of its input: the server widens them by the replaced function's bounds and adds that
function's axes to its own.

```rust
slots::density_function("caverns", |world| {
    Ok(Density::new(Caverns::new(world.seed()), -1.0, -1.0).wrapping())
})?;
// In Caverns::sample: out[i] = out[i].min(self.carve(point)) where a cavern lies.
// In Lands::densities: ("minecraft:overworld/caves/entrances".into(), "lands:caverns".into())
```

### Feature rules

A generator that keeps the server's features step can change how often it places single
placed features: registered with `.feature_rules()`, it returns from
`ChunkGenerator::feature_rules` (feature, scale) rules for its world. The feature is a
`worldgen/placed_feature` key as the biomes list it (`minecraft:ore_diamond`,
`minecraft:trees_plains`) or `#` and a tag of them; the scale is 0 (skipped) to 64: 1 keeps
Vanilla's placements, 0.5 places each with probability one half, 2.5 runs the placement twice
and a third time at half the positions. A later rule overrides an earlier one, so a tag can be
scaled and single features of it set apart. Every other feature keeps its Vanilla random, and an
unknown key or tag or a scale out of range stops the world from starting (`soulshale.slots`
1.9).

```rust
slots::Generator::named("lands").feature_rules().register(|world| {
    Ok(Box::new(Lands::new(world)?) as Box<dyn ChunkGenerator>)
})?;
// In Lands: fn feature_rules(&self) -> Vec<(String, f32)> {
//     vec![("minecraft:ore_diamond".into(), 0.5), ("minecraft:trees_plains".into(), 0.0)]
// }
```

A rule can also change from chunk to chunk, for regions richer in some features than others:
`ChunkGenerator::regional_feature_rules` returns (feature, scale, factor) rules, applied after
the others, whose scale is multiplied in each decorated chunk by the factor at that index (below
64) that `ChunkGenerator::feature_factors` writes for the chunk. Factors must be a pure function
of the chunk; the call comes once per decorated chunk from many threads at once, and an error
stops the world's generation like a failed step (`soulshale.slots` 1.11).

```rust
// In Lands: richer in coal where the ground is low, poorer elsewhere.
fn regional_feature_rules(&self) -> Vec<(String, f32, u32)> {
    vec![("minecraft:ore_coal_upper".into(), 1.0, 0)]
}
fn feature_factors(&self, chunk_x: i32, chunk_z: i32, out: &mut [f32]) -> Result<()> {
    out[0] = if self.lowland(chunk_x, chunk_z) { 2.0 } else { 0.5 };
    Ok(())
}
```

### Carver rules

A generator that keeps the server's carvers step can change how often its carvers start
(`soulshale.slots` 1.13): registered with `.carver_rules()`, it returns from
`ChunkGenerator::carver_rules` (carver, scale, factor) rules for its world. The carver is a
`worldgen/carver` key as the biomes list it (`minecraft:cave`, `minecraft:canyon`) or `#` and
a tag of them; its start probability in a chunk is multiplied by the scale, 0 to 64 (0 never,
1 keeps Vanilla's carving block for block, 2 twice as often). With a factor index, the scale is
also multiplied by that factor of `ChunkGenerator::feature_factors` for the chunk the carver
starts in, so a whole tunnel or ravine follows the region it starts in; the factors are asked
once per such chunk. A later rule overrides an earlier one; an unknown key or tag or a scale
out of range stops the world from starting.

```rust
// In Lands: no ravines, and caves only where the region wants them.
fn carver_rules(&self) -> Vec<(String, f32, Option<u32>)> {
    vec![
        ("minecraft:canyon".into(), 0.0, None),
        ("minecraft:cave".into(), 1.0, Some(1)),
    ]
}
```

`slots::populator(stage, f)` adds blocks after a stage of every world's generation:
`gen_stage::AFTER_SURFACE` after the terrain, surface, bedrock and caves, `gen_stage::AFTER_FEATURES`
after the decorations. In the world of a plugin generator it runs after the generator's own steps of
that stage (its populate step too), also when the generator uses none of the server's steps, as a
Bukkit `BlockPopulator` does. Which of the server's steps run stays the generator's choice.
Populators run in the order they were registered.
Declare `provides = ["chunk-generator"]` in `plugin.toml`.

Blocks a generator writes are stored as they are. Water or lava it places next to air would
stay still, and fences, walls or vines would keep the shape they were written with, so
`GenChunkView::mark_post_processing(&positions)` marks them, as Vanilla's generation does: when
the chunk becomes full, a marked fluid flows and a marked block takes its shape from its
neighbours. It accepts absolute positions in the view's area, in its terrain steps and in
population, not in the biome step (`soulshale.slots` 1.7).

## Permission provider

`slots::permission_provider(|player, node| Permission::Allow)` answers every permission check
of the server; `Permission::Undefined` leaves the decision to the node's default. One plugin
provides it. Answer `Allow` and `Deny` only for what somebody set (also through a wildcard or a
group) and `Undefined` for everything else, also when you cannot tell: other plugins ask with
`Player::permission_state` whether a node was set. A provider that keeps defaults of its own
answers `ALLOW_BY_DEFAULT` or `DENY_BY_DEFAULT` (`raw::slots::permissions`, commands 1.10; an older
server takes both as a denial).
`slots::permission_provider_at` also gets where the player runs the checked command.
After its own data changed, the provider calls `soulshale_plugin::permissions_changed`
([Permissions](plugins-commands.md#permissions)), so that other plugins and the command trees follow.

## Player data store

`slots::player_data(store)` makes the server keep its players' records in the plugin's store
instead of the world's files in `players/`, e.g. in a database shared by several servers.
Declare `provides = ["player-data"]` in `plugin.toml`; one plugin provides it. A
`PlayerDataStore` reads and writes whole records per player: `PlayerRecord::Data` (named NBT,
uncompressed, in Vanilla's player file layout; the server upgrades old versions) and the
statistics and advancements (UTF-8 JSON).

- `open` comes once at startup with the world's name and folder; an error stops the start.
- Writes come one after another, in the server's order, from one thread that is never a tick's.
  Reads come from any thread, also while a write runs, and see every write made before them.
- `Ok(None)` is "no such record"; every failure is an `Err`: the player's join is refused and
  nothing is written over its record. A join waits for `read`, so answer fast or from a cache.
- At shutdown the plugins' `disable` comes first, then the players are saved; the store keeps
  answering until `close`, which comes once after the last write.

## Standard contracts

`soulshale.services` 1.0 has four contracts plugins provide and use without knowing each other:
placeholders, an economy, groups with their meta, and protection. The SDK's
`soulshale_plugin::services` wraps them. Each provider registers with a `ServicePriority`
(`Lowest` to `Highest`); a consumer asks the host, which asks the provider of the highest
priority, of equal priorities the later registration (as Bukkit's services manager). A provider
registered in `load` answers from then on, so plugins can use it in their `enable` whatever the
order; a plugin's providers and listeners go away when it is disabled. The contracts are passive: nothing runs
until a plugin asks, and they never keep a sleeping server awake.

Providers answer from their own data, from any thread and several at once, and read no world:
a provider that is slow to answer slows the caller, which may be a tick. Every consumer call
answers `NotFound` when no plugin provides the contract.

| Contract | Provide | Use |
|---|---|---|
| Placeholders | `register_placeholders(namespace, priority, \|player, params\| ...)` | `resolve_placeholders(player, text)`, `placeholder(namespace, params, player)` |
| Economy | `register_economy(priority, impl EconomyProvider)` | `Economy::balance`, `deposit`, `withdraw`, `transfer`, `format`, `currency_name`, `has_account`, `create_account` |
| Groups | `register_groups(priority, impl GroupsProvider)`, `groups_changed(holder)` | `Groups::of`, `all`, `primary`, `prefix`, `suffix`, `meta`, `value`; `on_groups_changed` |
| Protection | `register_protection(priority, impl ProtectionProvider)`, with answers for boxes `register_area_protection(priority, impl AreaProtectionProvider)` | `may(player, action, world, pos)`, for a box `may_area(player, action, world, area, denied)` |

```rust
use soulshale_plugin::services::{self, Action, Economy, ServicePriority};

services::register_placeholders("coins", ServicePriority::Normal, |player, params| {
    if params != "balance" {
        return None;
    }
    Economy::balance(player?, "").ok().map(|b| b.to_string())
})?;
let line = services::resolve_placeholders(Some(player), "You have %coins_balance% coins")?;
if services::may(Some(player), Action::Break, world, pos)? { /* ... */ }
```

- **Placeholders** are written `%<namespace>_<params>%` (or `%<namespace>%`; with
  `resolve_bracket_placeholders`, `{<namespace>_<params>}`). The namespace has ASCII letters,
  digits, `-` and `.` and is compared without case. A placeholder nobody resolves stays in the
  text as it is.
- **Economy**: accounts by player UUID, amounts as `f64`, the default currency is the empty
  name. A change answers an `Outcome`: done, or refused with a `Refusal` (insufficient funds,
  no account, invalid amount, limit, failed), with the balance afterwards when known. Negative
  and non-finite amounts are refused before the provider is asked. A provider without its own
  `transfer` gets a withdrawal and a deposit; when the deposit fails, the withdrawal is paid
  back.
- **Groups**: a player's groups (primary first), every group, and prefix, suffix and meta values
  of players and groups, per world (empty: everywhere). It adds to the
  [permission provider](#permission-provider), which still answers permission checks. A groups
  provider reports changes with `groups_changed`; listeners registered with
  `on_groups_changed` hear them on the reporting thread.
- **Protection**: `may` asks the providers by priority until one allows or denies; without an
  answer (and without providers) the action is allowed, and a provider that fails denies. The
  actions are placing, breaking, using a block, damaging an entity and entering a position.
  Providers only answer; protecting the blocks (cancelling events) stays their own work. For
  boxes of blocks see [Protection of areas](#protection-of-areas).

With the Open Bukkit Layer, the contracts connect to Paper plugins in both directions: a native
economy, groups provider and placeholders serve Vault and PlaceholderAPI users, and Vault
economies and groups, PlaceholderAPI expansions and WorldGuard regions answer native plugins.
Without a native provider, Paper plugins behave exactly as on Paper.

### Protection of areas

A plugin that changes many blocks asks for a whole box instead of each block: `may_area`
(`soulshale.services` 1.2) answers `Allow` (everywhere in the box), `Deny` (nowhere) or `Mixed`.
`AreaAction::Edit` asks for breaking and placing at once: a block is allowed when both are. Like
`may` it is a question, it enforces nothing, and the asking plugin decides for whom it asks (not
for the console, for example). It reads no world and works on any thread, several at once.

The question comes from tools that change many blocks at once for a player, and a provider may be
stricter here than in `may`: it can let a player build by hand and still refuse editing tools. So an
editor asks `may_area` for small edits too, not `may`.

Ask for the whole selection first, without a mask; mostly that settles it. On `Mixed` ask again for
each chunk column while you compute that chunk, and only where that is `Mixed` too with a mask of
the denied blocks:

```rust
use soulshale_plugin::services::{AreaAction, AreaAnswer, DeniedBlocks, may_area};

// On one of the plugin's own threads or in a background task, `denied` is reused:
let mut denied = DeniedBlocks::new();
if may_area(Some(player), AreaAction::Edit, world, column, None)? == AreaAnswer::Mixed {
    may_area(Some(player), AreaAction::Edit, world, column, Some(&mut denied))?;
    // then leave out each block with denied.contains(pos)
}
```

**Never ask for a mask on a tick.** A provider without area answers is asked for every block: with a
mask of the largest size (131,072 blocks, a chunk column 512 blocks high) and `Edit` that is up to
262,144 calls of the provider. Without a mask it is asked for boxes of up to 4096 blocks, above that
the answer is `Mixed`. WorldGuard through the Open Bukkit Layer answers this way.

A provider answers for boxes with `register_area_protection`: `check_area` gets the box, always for
`Place` or `Break`, and says `Abstain`, `Allow` or `Deny` for all of it, or `Mixed` with the parts in
`blocks`, which is `None` when nobody wants them:

```rust
impl AreaProtectionProvider for Claims {
    fn check_area(
        &self,
        player: Option<Uuid>,
        _action: Action,
        world: World,
        area: BlockBox,
        blocks: Option<&mut AreaBlocks<'_>>,
    ) -> AreaProtection {
        // The claims of others that reach into the box, from your own index:
        let foreign = self.foreign_claims(player, world, area);
        if foreign.is_empty() {
            return AreaProtection::Abstain;
        }
        if let Some(blocks) = blocks {
            for claim in foreign {
                blocks.deny(claim); // only the part inside the box counts
            }
        }
        AreaProtection::Mixed
    }
}
```

It may be stricter than `check`, which `may` still asks, but never more lenient: it denies every
block that `check` denies (to abstain is not enough, the next provider may allow it) and allows only
blocks that `check` allows. A provider without rules of its own for editing tools gives the same
answers as `check`.

Per block the rule is that of `may`: by priority until a provider allows or denies, allowed when none
does. A provider that fails or answers nonsense denies the blocks that were still open. In the ABI a
mask has one bit per block, the lowest bit of the first word first, in the order of block arrays over a box:
`((y - min.y) * size_z + (z - min.z)) * size_x + (x - min.x)`.

## Audio

`soulshale.audio` 1.0 lets plugins play audio to the players of the
[voice chat](voice.md): music from a jukebox, a voice line of an NPC, an announcement. The voice
chat plugin provides it (`soulshale_plugin::audio::register_provider`); every other plugin opens
channels with `soulshale_plugin::audio`. Without the voice chat plugin every call answers
`NotFound`; while no channel is open nothing runs.

A channel is heard by the players with a voice chat mod (Simple Voice Chat or Plasmo Voice) who
did not turn it off, quieter with distance, like a player's voice:

| Channel | Heard | Open with |
|---|---|---|
| Locational | around a fixed point | `ChannelSpec::locational(world, [x, y, z])` |
| Entity | around an entity; a player is followed by the voice chat, any other entity is moved with `update` | `ChannelSpec::entity(world, entity, [x, y, z])` |
| Static | by its targets only, at full volume | `ChannelSpec::targets()`, then `add_target(player)` |

`.distance(blocks)` sets how far it is heard (default: the voice chat's `max-distance`,
`audio::distance()`), `.category(id)` puts it into a volume category that players turn up or
down in their voice chat settings (`audio::add_category`; ids are 1 to 16 of `a`-`z` and `_`).

Frames are 20 ms of 48 kHz mono audio: one Opus packet (`send_opus`, `queue_opus`) or 960
samples of 16-bit PCM (`send_pcm`, `queue_pcm`), which the voice chat encodes on the calling
thread. `send_*` sends at once (call it every 20 ms from your own thread); `queue_*` hands the
frame to the voice chat, which plays queued frames one every 20 ms, so a plugin can queue up to a
minute at once from a scheduler task and top it up later (`Limit` when the queue is full).
`end()` ends a sound. Dropping a `Channel` stops it; the host closes the channels, codecs and
categories of a disabled plugin. `Encoder` and `Decoder` are the voice chat's Opus codecs, for
plugins that keep Opus themselves; `voice_state(player)` says whether a player has the mod, is
connected, turned the voice chat off, and its group. Every call works from any thread; encode
PCM off the world's tick (a scheduler task off the main thread or your own thread).

```rust
use soulshale_plugin::audio::{self, Category, Channel, ChannelSpec};

audio::add_category(&Category {
    id: "music_discs".into(),
    name: "Music Discs".into(),
    ..Category::default()
})?;
let channel = Channel::open(
    &ChannelSpec::locational(world, [10.5, 64.5, 20.5]).distance(64.0).category("music_discs"),
)?;
for frame in song.chunks_exact(audio::FRAME_SAMPLES) {
    channel.queue_pcm(frame)?; // a minute at most; `Limit`: try again later
}
// keep `channel` until the song has played
```

Plugins of other languages use the same functions through the C ABI (the `SoulAudio` table of
`soulshale.h`) and WASM plugins through their generated bindings. With the Open Bukkit
Layer, Paper plugins written for Simple Voice Chat's API (custom music discs, audio players)
play through it when the Simple Voice Chat plugin is not installed.

## Services

Besides the standard contracts, plugins offer each other their own C tables:

```rust
#[repr(C)]
pub struct Greeter { pub greet: unsafe extern "C" fn(name: Str, out: *mut u8, len: usize) -> usize }
static GREETER: Greeter = Greeter { greet };

soulshale_plugin::provide_service("greeter", 1, &GREETER)?;
// in another plugin:
if let Some((greeter, 1)) = unsafe { soulshale_plugin::find_service::<Greeter>("greeter") }? { /* ... */ }
```

A service has a name and a version its provider chooses; consumers check the version before
they use the table. List `depends` or `soft-depends` in `plugin.toml` so the provider loads first.

### Functions other plugins call

A C table only works between native plugins, and only as long as its provider stays loaded.
`soulshale.interop` connects plugins of every kind, native, WebAssembly and Java, and either
side can be turned off or reloaded at any time. With an SDK, use its safe API:
[Functions other plugins call](plugins-calls.md). This is the C ABI all of them build on; its rules:

- A plugin **offers** an API under its own id (`shop` or `shop:orders`) with a version and named
  functions (`offer`). Others **find** a function by name and version (`find`) and get a number
  for it. When the API goes away the number answers `NOT_FOUND`: find it again. `apis` lists what
  is there, and the events `PLUGIN_API_ADDED` and `PLUGIN_API_REMOVED` tell of changes.
- `call` runs the function at once, on the caller's thread, and it may use the world the caller's
  callback has. `call_later` runs it as a task of its plugin and hands the answer to a callback,
  exactly once, after 30 seconds at the latest.
- Requests and answers are bytes, at most 1 MiB. **No handles** go across: an item travels as data,
  so as a copy. Whoever hands one over removes it on its side first.
- **What an error means:** `BUSY`, `DENIED`, `DISABLED`, `NOT_FOUND` and `LIMIT` say that the
  function did not run. `BUSY` is the answer to two plugins that wait for each other. `UNCLEAR` says
  that the function failed in the middle or its plugin went away: what it was asked to do may have
  happened, so do not simply try again. The server never repeats a call.
- **`NO_WAIT`** (interop 1.1, `CallRequest.flags`) is for a thread that a callback of your plugin
  waits for. The server cannot see that wait. With the flag, a `call` ends with `BUSY` when a plugin
  it needs is at work on another thread. The calls and published events the function makes on this
  thread follow the same rule, and the function sees the flag in `FunctionCall.flags`.
- The provider learns from the server who calls; no plugin can pretend to be another one.
- Each function is **open** or **restricted**. It matters for plugins in a sandbox (WebAssembly):
  a restricted function needs the right `plugins.call.<id>`, and so does every function of
  another sandboxed plugin that has rights the caller lacks. A refusal and the console name the
  command that gives the right. A function whose plugin does not say what it is, is restricted.

`events.publish` (events 1.65) fires a plugin event whose name begins with the plugin's own id
(`shop:sold`). A handler with the flag `GENUINE` hears only events the named plugin really fired.
The header `soulshale.h` describes every function and record.
