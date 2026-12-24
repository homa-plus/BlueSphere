# Plugin world access

Crates: `soulshale-plugin-host` (`api::route`, `api::write_behind`, `context`), `soulshale-plugin-bridge`
(`world_slots`, the views), `soulshale-handover`, `soulshale-server` (safe points, waits).

## 1. The problem it solves

Plugin code reaches worlds, entities and players on many paths. Before this design the host
answered a call only when the calling context owned the subject *and* the hook site lent it
writable. Everything else failed: `WRONG_OWNER` ("not allowed from this thread or task") or `WRONG_PHASE` (status 7,
"not possible in this phase"). Paper allows almost all of these calls, so plugins broke one by
one (#1829, #1832, #1833, #1836, Emotecraft `getTrackedBy`).

The hook sites before this design:

| How the site lends the world | Sites (about) | Writes before |
|---|---|---|
| Read-only `HookWorld` (block updates, redstone, scheduled ticks, explosions, pistons, entity tick events, many player actions, portals) | 180 | `WRONG_OWNER` |
| No world at all (`HookWorld::NONE`, detached events: world load/save, pre-login, pings) | 35 | `WRONG_OWNER` |
| Plugin data of chunks only (`LentWrites::PluginData`: grow, spread, fade, fluid flow) | 58 | blocks and entities `WRONG_OWNER` |
| Writable (`LentPlay`, `LentMenu`, `LentLevel::World` for hoppers, `DamageWorld::Level`/`Split`, `EventWorlds::All` in joint input) | 45 | OK at once (entities only partly) |

Three causes were behind every failure:

1. **Own world, read-only site.** The world thread owns the world, but the site holds borrows
   (`&Level`, an entity taken out, locals copied from the world), so it lends `&` only.
2. **Another world.** A callback of world A touches world B, which ticks on its own thread.
3. **No owner at all.** Network threads (Netty taps, plugin decoders, packet listeners), async
   events, plugin threads and executors, world generation threads, and phases without worlds
   (`onLoad`, start, stop).

## 2. Paper's model (the yardstick)

Paper runs every world one after another on one main thread. A synchronous listener, task or
command may read and write anything at once; game code after the event sees the change. Other
threads (Netty, async events, async tasks, world generation workers) read racy live state and
may write too. The only refusals are Paper's `AsyncCatcher` checks off the main thread (among
them adding and removing entities, chunk loads, world creation and unloading, firing a
synchronous event) and `IllegalStateException`s of specific calls. Before worlds exist
(`onLoad`, `STARTUP` plugins) world lookups answer `null` or empty lists; they do not throw.

Goal: **an error only where Paper throws.** Conditions: worlds keep ticking in parallel, no
global lock, no region threading, no slowdown or extra RAM in the normal case, no dupes, plugin
ABI v1 grows only backward-compatibly.

## 3. Design

### 3.1 One rule, three ways

> Every owner-bound plugin call is answered by the owner of its subject. The host picks the
> first way that applies; a call fails only where Paper's call fails.

| Way | When | Effect | Exactness vs Paper |
|---|---|---|---|
| **L: Lend** (exists) | The site lent the subject writable (`LentPlay`, `LentMenu`, `LentLevel`, `DamageWorld::Level`, `EventWorlds::All`, #1836) | Applied at once | Exact (the site re-validates afterwards) |
| **W: Write-behind** (new) | Own world, subject not lent writable | Queued on the world; applied at the end of the current step, before any other game code of that world runs; the caller reads its own writes | Exact unless the site's own rest of the step reads the changed state (then the site moves to L) |
| **H: Handover** (new) | The calling thread does not own the subject's world (other world, global phase, network, async, plugin threads, generation) | The world's current owner hands it to the caller at its next safe point; the caller runs the call itself, then hands it back | Exact in the `vanilla` profile; with parallel dimensions the call lands at a step boundary of the other world (§3.4) |
| **R: Refuse as Paper** | The Open Bukkit Layer, before it calls the host, for a call Paper refuses on that kind of thread (§3.5) | Same exception as Paper | Exact |

The host chooses between L, W and H in **one place**, the host gate (`soulshale-plugin-host`
`api::route`), and the views of the plugin bridge choose between L and W; the ~300 hook sites
choose nothing. A new event, function or hook site is covered automatically. The host refuses
nothing for Paper's reasons: native and WebAssembly plugins get no limits that are only Paper's
internals.

```mermaid
flowchart TD
    call["Owner-bound call on subject X (entity, block, world, player)"] --> exists{"Does X's world exist?"}
    exists -- no --> empty["Answer as Paper: null, empty list, not found"]
    exists -- yes --> own{"Does this thread own X's world now?"}
    own -- yes --> lent{"Did the site lend X writable?"}
    lent -- yes --> at_once["L: apply at once"]
    lent -- "no, read" --> read_view["Read from the hook view plus this world's queued writes"]
    lent -- "no, write" --> queue["W: queue on X's world, answer now, apply at the end of the step"]
    own -- no --> handover["H: wait until X's owner hands the world over, then do the call (L or W there)"]
```

### 3.2 W: write-behind for the own world

- **Queue.** Each world has one queue of plugin writes (`WriteBehind` in
  `soulshale-plugin-host` `api::write_behind`), held by the world's `WorldSlot`
  (`soulshale-plugin-bridge` `world_slots`, the register of per-world plugin state the world's
  `WorldHooks` own). A world built while no plugin runs has neither; the first plugin that is
  turned on brings them to every loaded world, before its `enable` (`LentWorlds::lend`), and a
  world still being built gets them with its owner (`attach_world`). A read-only hook view (`LevelView`) of the world's own step holds the queue.
  The host gate (`route::on_owner_or_queue`) tries the write on that view first (L). Only when
  the view answers `WRONG_OWNER`, which it does before changing anything, the gate queues the
  write: the generated shim copies its arguments into owned values (`write_behind::keep`:
  strings, bytes, records, own copies of item stacks) and boxes the world's own write function
  with them (`QueuedWrite`). The order is the call order across all callbacks of the step.
  `InOut` calls are never queued. An event that lends the world's entities
  (`GameHooks::event_entities`: interaction, attack, death, getting on or off a vehicle)
  applies its entity writes at once.
- **Removal of riding entities.** Every removal that destroys an entity (death, despawn, discard,
  a plugin's removal, inside or outside an event) runs Paper's order (`Entities::despawn_in`):
  the removal event, the exit event of the entity itself, then those of its passengers
  (`riding::leave_removed`), then it goes. The events lend the world's entities, with the blocks
  of the level where it is at hand. They get off also when a handler
  cancels the exit; a cancelled one is only not placed beside a removed vehicle. A handler that
  removes the entity again takes it out at once; its removal is counted once and no exit event
  fires twice. Passengers of a removed vehicle are placed as off a removed vehicle; one whose
  exit event is running stays where it is, as on Paper. A passenger that is removed gets off its
  vehicle as any other does (the happy ghast's and the cushion's sound, the ghast's home).
  Plugins hear the `entity_dismount` game event right after the exit event; the vibration and
  the sound wait until the world has its level again in the same tick
  (`Entities::left_behind`, `Level::post_dismounts`).
- **A riding player that leaves.** A quit first makes the passengers of the player get off and
  the player itself where it rides another player (`Level::disconnect_riders`), then fires the
  quit event. The saved vehicle stack is taken before the player gets off, so nothing its exit
  and teleport handlers do is saved with it or lost. Then the player gets off (exit event,
  `PlayerTeleportEvent` with cause `DISMOUNT`) and the stack goes with it
  (`entities::removal::unload_with_player`): it is in the player's data or in the world, never
  in both. A respawn and a teleport to another world run the exit events without that teleport
  event; unloading a chunk runs none.
- **Apply points.** The world's `due` flag (one relaxed atomic load, `Level::plugin_safe_point`)
  is checked where the world thread holds its level again and no locals of the step are alive:
  after each entity's tick, after each packet, after each entity action of a player, after each
  scheduled block or fluid tick with its update cascade, after each block event, after each
  random tick pick and precipitation, after each block entity, after each committed tile. There the queue applies on the level lent
  writable with its entities (`GameHooks::safe_point`). A write the level alone cannot make
  (`WRONG_OWNER`, e.g. a spawn other than an item), and every write after it, stays queued in
  order. So do the writes to the player whose packet is handled (its inventory is out of the
  level until the packet ends) and every write after them. At every phase boundary of the
  world's tick (`plugin_phase_end`) the queue applies on the whole world (`PluginWorld`); the
  boundary checks the `due` flag and the slot's `phase` flag (set while writes wait for the
  whole world) first, so without queued writes it costs two relaxed loads.
  The whole world also applies it between two entity actions of the players
  (`WorldMobs::player_actions`): a client clicks an entity with both hands in one tick, and the
  second click must find what plugins did in the event of the first (a seat spawned and mounted).
  A plugin callback that holds the whole world (a world's task, `PluginWorld`) keeps no queue: it
  applies before the callback begins and after each of its writes (`Owned::apply_waiting`; two
  relaxed loads while nothing waits). So what handlers write in the events of such a call is in
  the world when the call returns, before the callback, or a thread that gets the world while it
  waits, goes on, as on Paper.
  A plugin's command (`Hooks::command_view`) applies it at the same moments. It has the level
  only: a write that needs the world's ports waits for the phase, and every write after it waits
  too, in order. Behind a waiting explosion the command's own writes wait as well. While a write
  that moves what a player carries waits (`WriteBehind::moves_items`), its other calls on that
  player do not run at once: a menu would give the cursor back before the write takes it, and the
  items would exist twice. A call that gives an answer is refused then. In a command that runs
  while a player acts (a clicked sign), nothing applies before that step's next apply point: the
  player's data is out of the level.
  Events fired by the applied writes fire there, on the owner, as their own events. Writes the
  handlers of those events queue apply in the same apply point, at most 64 rounds; the rest is
  dropped with an error line.
- **The acting player's slots.** An event of a packet may lend the inventory of the player whose
  packet it is read-only, and the next one of the same packet writable. The game reads what the
  player holds right after such an event, so a write there cannot wait behind an older one, as a
  write to a chest does. Instead the older ones apply first: before the handlers of an event that
  lends the inventory writable run, and after each of their writes, whose own events may have queued
  some (`Owned::apply_waiting`, `WriteBehind::apply_to_player`; one relaxed load while nothing
  waits). Handlers then read and write what is there. A write that this event cannot make (a mob's
  spawn) stays queued with all after it, except the ones to the slots of this player.
- **Commands in a player's own event.** A command reads and changes whole players of a whole level,
  while the player whose packet is handled is out of it. So the site gives everything back for the
  command (`LentPlay::stand_in`): the pieces of every acting player (inventory with the open menu
  and the carried stack, health, statistics, recipes, advancements, options) move into a player of
  the level, the command runs, and they move out again. They move and are never copied, so no item
  exists twice, also when the command panics. The connection stays with the packet; another one to
  the same client stands for it, and the real one takes over what happened to that (teleports, game
  mode, camera). Every site reads its slot, stack and menu again afterwards
  (`Level::plugin_writes`), as after any plugin write. Older writes that wait apply first. A menu of
  the standing player neither opens nor closes meanwhile (`Entities::menu_in_use`): that waits for
  the event's end. A site that cannot let go of everything (an item that is being eaten, a bow shot,
  an armor hit, moves, read-only views) answers `false` before anything changed, and the line waits
  in the queue: its answer then tells only whether the command is known and parses
  (`Owned::command_ahead`).
- **Subjects that leave.** Writes that wait apply before their subject leaves the world with a copy
  of its data: before a player is saved at its quit (`WorldPlayers::leave_end`), and before a
  player or entity goes to another world (`ServerWorld::apply_waiting_writes`,
  `take_entity`). Of a vehicle stack they apply before its first entity is copied, so nothing can
  move out of a copy (no dupes). A write to an entity that is in no world any more (removed,
  unloaded, quit) is dropped with a debug line, as on Paper it changes only the object the plugin
  holds. Every other failed write is reported as a warning that names the call.
- **Subjects in another world.** A write whose player is in another world when it applies moves to
  that world's queue (`WriteBehind::hand_over`), with what reads see of it, and applies there: the
  player left meanwhile, or a click in a menu over slots of another world ran in the world of the
  slots, which lends only the player's inventory. That menu's tick applies both queues at once
  (`LentWorlds::tick_menus`). A taking write does not move: the later writes of its callback stay
  here and could not be dropped with it (no dupes).
- **Whose write it is.** A write applies when no callback of its plugin runs, so it carries its
  `context::Caller`: the plugin, its build and the callback. World functions ask for them with
  `api::calling_plugin_id`, never for the plugin whose code the thread runs. What a write registers
  for its plugin (a chunk ticket) it leaves out when `api::calling_build_stopped`: the plugin was
  turned off, restarted or reloaded in between, and the server dropped its registrations.
- **Why this is safe.** The step that fired the event finishes on the state it started with, as
  every entity's step does under Rule 1. No hook site needs re-validation code, and a write can
  never break the invariants of the code that is suspended in the event.
- **Read your own writes.** A queued write notes what reads see until it applies
  (`write_behind::overlay`, keyed by `Aspect`: entity property, location, removed, velocity,
  persistent data, block state, block data, named and numbered inventory slots). Reads on the
  owner consult it first. The check is skipped while nothing is queued. Text properties (names)
  read from the world until the write applies.
- **Calls that answer.** Setters answer `OK`. `blocks.set` answers whether the state differs from
  the one the view and the queued writes give; `blocks.destroy` whether it differs from the
  fluid the block leaves (`Owned::destroyed`), which reads see until it applies. Writes that add
  an entity answer its UUID at once: `entities.spawn` and `drop_slot` the one their data names
  or a new one drawn now as the world draws one and put into their data, `spawn_prepared` the
  one its data must name, `ai.spawn_npc` the one its spec names or a new one, `worlds.strike_lightning` a new one the bolt
  gets when it is added (`lightning::spawn_as`; a cancelled strike answers its bolt unadded, as
  Paper). The entity is a
  draft until its write applies: writes to it skip the view and queue behind it, and its spawn
  event fires at the apply point. Writes whose answer the Bukkit layer does not read
  (`entities.damage`, `ai.attack`, `raids.set_bad_omen`, `blocks.stop_jukebox`,
  `blocks.add_bee`: void Bukkit methods) answer `true`; `blocks.dispense` answers whether the
  block is a dispenser or dropper (`Owned::dispenses`). Reads that are `[write]` only for the ABI
  answer from the read-only view itself: `worlds.structure_at`, `locate_structure` (with the
  registry tags `/reload` replaces, `SharedTags`), `lightning_target` with
  `rod_only`, `respawn_position` while the chunks around are loaded. The other answering writes
  are not queued: their answer depends on state the view cannot tell before they run, or they
  change state to answer (a path search sets the mob's navigation target, the search for a
  lightning target draws from the level's random, a respawn search loads chunks).
- **The game's later change wins.** On Paper a write in an event comes before the rest of the
  step, which may change the same thing again (a piston moves the block, water flows in, the
  fire ticks count down). So a queued write keeps, for each aspect it changes, the stamp the
  aspect had when the plugin made it (`WriteBehind::queue`, `overlay::aspect_stamp`). If the
  game changed the aspect by the apply point, the write is dropped with a debug line, and so
  are the later queued writes of that aspect in the same apply point. Changes of the writes
  applied before in the same apply point do not count as the game's. A write whose aspects
  already have its values (in the view, or by a queued write; numbers compare by value, whether
  written as an integer or a float) is not queued at all, as on Paper
  it changes nothing. The removal of an entity applies also when the game moved the entity
  after it (a seat whose carrier gets off its own vehicle in the same step): on Paper it was
  gone by then. Only its transfer guard (below) stops it.
- **Transfer guard (no dupes).** A taking write (`entities.remove`, `inventories.set_slot`,
  `set_slots`, `set_slot_contents`, `entities.drop_slot`, `blocks.destroy`) records a stamp of what it takes
  when it is queued: the entity's id with its generation, the slots' contents, the block's state. A take of
  something an earlier queued write changed is covered by that write's stamp. At the apply point
  a changed stamp drops the write with an error line naming the plugin, and what else of the
  callback goes with it depends on what it takes (below). Without this guard a plugin could hand out a reward for a mob or an
  item the game had already used up. Sites where the rest of the step consumes subjects that
  plugins commonly take (item pickup, dispensing, death drops, entity interaction) move to L
  with re-validation. That keeps the guard a safety net that should rarely fire.
- **A slot the game changed.** Its write is dropped, and of the callback's other writes, before
  and after it, only those that move the same items (`write_behind::refused`): one that hands out
  what the slot held, as the game may have used it, and one that takes away what the dropped write
  was to put there, as it would be nowhere. Items count by name, whatever their data; a slot that
  gets back what it held moves nothing. So a menu drawn slot by slot loses one slot, and a move or
  a swap happens whole or not at all. What a plugin makes of an item (an ingot for its ore) is not
  recognised as that item. Of a block the drops are not known: after a dropped `blocks.destroy`
  no write of the callback hands out items or entities, the others apply. The plugin's call was
  answered before the game's change, so the refusal is only logged.
- **The item that wears in its own event.** On Paper the item of a damage event is the stack
  object of its slot. A handler that writes the slot (alone or with the whole inventory, also the
  same content) puts a new stack there, which keeps its durability, and the old one wears in no
  slot. Here the write waits, so the game wears the item in the slot first. `GameHooks::item_damage`
  therefore names the item before the event and, after it, exactly the stack the slot will hold
  (`WriteBehind::begin_wear`, `end_wear`): only that counts as unchanged for the writes that wait.
  Everything else the game does to the slot in the same step (the item dropped, thrown or moved)
  still drops the write, and a write of the same content to that slot is queued. So a handler that
  moves the item to another slot leaves one item, not two.
- **The item a player uses in the step.** On Paper a handler that clears or refills the slot of an
  item that is eaten, thrown, placed or shot leaves the game with a stack that lies in no slot: what
  the use takes off it is taken from nothing, and what the plugin put there stays. Here the write
  waits while the game uses up the stack in the slot. The game tells when a use starts and ends
  (`GameHooks::item_use`, `player::with_use`); meanwhile less of the same item in the slot, or
  nothing, counts as unchanged for the writes that wait (`WriteBehind::begin_use`, `end_use`), so
  the slot is cleared and the copy exists once. Another item in the slot still drops the write. An
  item that leaves its slot whole and goes on existing (a thrown trident, `ItemUse::Moves`) is no
  such use: a write that would keep a second one comes too late. Where a plugin writes the slot at
  once instead, `PlayerInventory` marks it as replaced, and the use takes nothing off the new
  stack: every use calls `start_use` where it reads its stack and takes from it by `used_mut`.
- **The item a dispenser dispenses.** While its behaviour runs, the slot holds only what stays
  (`dispenser/taken.rs`): a handler of the shot, drop or spawn that empties the slot does not get
  the item that is on its way. An item that did not go out returns to its slot, or drops in front
  when a write to the dispenser waits (`GameHooks::slots_wait`).
- **One callback, two places.** Items a callback moves from a player's slot to a place the view
  cannot write (another world, a chest while only the player is at hand) take two writes. Where
  waiting writes are applied early for one player, a write whose items another write of the callback
  puts elsewhere waits for that one (`refused::first_split`), so neither is made without the other.
- **Removed by the plugin and by the game.** A plugin removes the entity of its event, and the
  game takes the same entity out later in the step, as it does without plugins (an arrow that hit,
  TNT that exploded, sand that landed). On Paper the removal and everything the plugin did after it
  stay. So the changed stamp of a removal alone drops nothing: `write_behind::gone` asks the world
  what is left of the entity (`Owned::remains`, noted by `Entities` with each removal until the
  next phase boundary).
  - *Nothing is left*: it hit something or exploded, a projectile went otherwise than by a pickup,
    the landing was cancelled, or a plugin removed it. All writes of the callback apply.
  - *Something is elsewhere*: it was picked up, merged, landed, broke into its drops, or went for
    any other reason. The callback's writes, those before the removal as well, apply without copies
    of what the entity was or carried when the plugin removed it (`Owned::carried`, containers
    included). `TooLate::note` therefore looks at every removal before the first write applies. An
    item is a copy when its data is the same, and only as often as the entity had it; a block, a
    vehicle or its item counts by name. `Owned::copies` finds them: it runs the write on a world that
    takes none and only notes what it is asked to write. A spawn goes on with what is left of it (more
    items than the entity had, a box without the copied stack), any other write with a copy is dropped
    whole. Each copy logs an error line naming the plugin. Paper has both then; here it exists once.
  - *The entity stayed, but the game took a part of it* (an almost full hopper): the removal
    applies, and the part counts as elsewhere (`Taken::settle`).
  - *Removed at once, but taken all the same*: `EntityPickupItemEvent` lends the entities writable,
    and as on Paper the player still gets the stack of an item its handlers removed. The removal
    leaves a note in the queue (`WriteBehind::note_removed`), and the pickup notes how many the
    player got (`Entities::note_picked_up`): that many are copies.
  - *Not known*: the entity lives on (its chunk unloaded, it is in another world), or it is a mob,
    whose loot is not known. The callback's remaining writes are dropped, as for every other take.

  Every callback that removed the entity is checked, also at a later apply point. Where an event
  lends its level writable (`InventoryPickupItemEvent`), a removal waits but a drop could apply at
  once. A write that would copy what a waiting removal of the same callback took waits as well, and so
  does a copy of the item the hopper is about to take, as the callback may still remove it
  (`Owned::taking`, `WriteBehind::holds_back`). A write over a slot or block such a write waits for
  waits behind it; every other write still applies at once. The waiting writes apply right after the
  event when no handler removed the item, else after the hopper took what fits, before it goes on to
  the next item. The level's own apply point removes a lying item at once; the removal of any other
  entity, and every write after it, waits for the phase boundary. While the removal waits, no hopper
  and no player picks the entity up and no pickup event fires for it again
  (`GameHooks::removal_waits`): on Paper it is gone. Not covered: writes to the acting player's own
  inventory, which the game reads next.
- **Known limits.** A write that needs the mob's tick (a piglin's dance, a sniffer's state) or a
  player's connection (view and simulation distance) waits for the phase boundary. Made in an
  event of the entity phase, it lands after the mob may have ticked once more; Paper applies it
  at once (#1940).

### 3.3 H: handover between owners

- **Request.** A thread that needs world B but does not own it posts a request into B's request
  slot (one atomic flag plus a small queue) and parks.
- **Safe points.** Whoever owns B at the moment (its world thread, the server thread in
  sequential mode or joint input) checks the flag at every apply point of §3.2 (one relaxed
  atomic load) and between ticks. When it is set, the owner lends B to the waiting caller: the
  caller's thread runs its call against `&mut` B, including nested events, which keep the
  plugin's lock on the caller's thread. Then it hands B back. The owner parks meanwhile, so
  only one thread touches B at a time. This is the mid-tick form of today's `lent::lend`.
- **Lease.** The lend lasts while the caller keeps calling into B, until its callback returns
  or it has been idle for a few microseconds. A callback that touches B a thousand times pays the
  wait once. A lent world also serves every other waiting caller in turn.
- **Chunk loads of plugin threads.** A plugin's own thread (no callback, no world) that loads a
  chunk of B (`chunks.load`, a queued chunk batch with `LOAD`) first requests the chunk through
  the plugins' chunk requests and waits holding nothing; B's workers load or generate it while B
  ticks on, as Paper's off-main `getChunk` waits while its main thread ticks. Only then is B
  lent for the call itself, which finds the chunk loaded.
- **Searches on B's generator.** A biome search (`worlds.locate_biome`) reads only B's
  generator, build heights and registry tags, which B publishes in its slot: a caller outside B
  searches there without B being lent, as Paper searches on the calling thread.
- **Waiting always serves (deadlock freedom).** An owner never blocks without serving: every
  blocking wait of a world owner goes through one helper, `owner_wait`. That covers the
  serialized plugin lock, compute-pool joins, synchronous chunk loads, the phase barrier, H
  itself and channel receives. While it waits, the helper serves requests for its world. It
  lends what it can share at that moment: the read view plus its W queue (writes queue and apply
  at its next apply point). Every waiting owner keeps answering, so no cycle can hold:
  - A waits for B while B waits for A: each serves the other.
  - A chain A → B → C → A: every link is waiting and therefore serving.
  - A holds the Layer's serialized lock and waits for B while B waits for that lock: B's lock
    wait serves A.
  - An owner waits for a generation job, and the job's plugin generator reads that world: the
    load serves the job (see *Chunk loads that wait* below).
  - An owner runs plugin code at a safe point (a command, a scheduled task, a plugin's
    enable or disable) that blocks on the plugin's own threads, which wait for that world (a
    Java plugin's `awaitTermination` while its threads read players): the world is open (see
    *Open worlds* below), so those threads take it themselves.
- **Order of a cross-world write.** In the `vanilla` profile the dimensions tick one after
  another on the server thread. The other worlds are not ticking then, so H lends them at once
  and the result is exactly Paper's. With `parallel-dimensions` (balanced, performance), the
  write lands at B's next step boundary, inside B's tick. Paper lands it before or after B's
  whole tick. This extends the documented rule D2 (cross-dimension effects) and changes nothing
  for redstone or farms, because every step of B stays atomic.
- **Players without a client.** Placing and removing a plugin's player (`soulshale.fakeplayers`,
  Paper's `placeNewPlayer`) needs the whole world it joins or leaves: a callback that holds it
  does it at once, another world's thread or a plugin thread gets it through H. A listener in
  the middle of its own world's step cannot have it before it returns, so the world does it
  as a W write that needs the whole world (§3.2): it waits in the world's queue, in call
  order with the step's other writes, and applies at the next phase boundary of the same
  tick; the call answers `OK` at once. The player's UUID is a draft until then, so later
  writes to it (and a `remove`) wait behind the placement. The one deviation from Paper: the
  join (or quit) event comes at that boundary, not inside the call, and the player is not
  online until then; the Layer answers its reads and writes meanwhile from its spawn data
  (#1975). A view of its own world that keeps no writes leaves it to a world task after the
  tick, and a player whose saved data is in another world joins that world after its tick.
- **What stays as it is.** A teleport into another world keeps finishing at the end of the
  world phase (D2), and the caller sees the target location at once. Reads of another world's
  players keep using the published end-of-tick values (fast and Paper-plausible). Once a
  callback has written into B, its later reads of B use H so that it reads its own writes. A
  read that the view a waiting owner lends cannot answer is asked once more for the whole world.
- **Where it lives.** `soulshale-handover` holds the request slot (`Slot`, one per world in the
  world's `WorldSlot`), the lend and its lease, `owner_wait` and the chain report; its `lend`
  module holds every `unsafe` of the handover with the soundness argument, checked with loom
  and miri. The host gate knows only the trait `Handover` (`with_world`, `entity_world`, `worlds`,
  `hold`) of `ServerHost`. A call on an entity whose world the server does not know (not an
  online player) asks the worlds in turn, the one that last held it first. A callback's own world is held while it runs (`Handover::hold`), so a wait
  inside the callback can lend it.
- **Safe points of the build.** Every W apply point (`WorldSlot::safe_point`) serves after its
  writes applied, on the step's view; a step view serves only calls it can answer, a call that
  needs the whole world (`WRONG_OWNER` from a step view) is asked once more for the whole world
  and waits for the next phase boundary. Each phase boundary (`plugin_phase_end`) serves on the
  whole world, and so do the points after chunk work (light, chunk sending) and after entity
  tracking. Saving has no safe point: an entity moved between two chunk captures could be
  written twice. Between ticks the slot wakes its owner with a world task.
- **Turns.** An owner lends its world for one millisecond at most, then goes on itself, however
  many threads ask again at once (plugin threads that read blocks without a pause;
  `soulshale-handover`, module `turn`). A single call is never cut short; a lease between calls
  ends then too. Between ticks the requests left wake the owner again, once for all of them, so the
  next tick or the stop comes in between. Inside a tick the callers a safe point served rest for
  nine times as long as they had the world, so they get a tenth of the tick at most. For callers
  others wait for (threads that own worlds, the server's thread, chunk jobs, holders of a plugin's
  lock another thread waits for) it is as long as they had it. A caller not served yet in that time
  gets its call at the next safe point. In an owner's waits a turn is as long and nobody rests: the
  wait looks at its own condition after it. A host call that waits for its open worlds goes before
  the threads that take them.
- **Chunk loads that wait.** While a synchronous chunk load of the level waits for its chunk
  jobs, it lends the level as the view of its step (`GameHooks::while_loading`,
  `Slot::hold_for_generators`) to generator code only: generators, populators, structure events
  and their transformers, in jobs on worker threads and in those the waiting thread runs itself.
  Their reads answer from the level as far as it is loaded, their writes wait in the world's
  queue (W). It does so for the jobs of every world: two worlds may each wait for a chunk whose
  generator asks the other one. The worlds that wait for their turn (sequential dimensions) are
  lent whole the same way. Every other thread waits for the owner's next safe point, since the
  load is in the middle of a step. Before each turn the chunks that became live get their block
  entities; their `ChunkLoad` events come once, after the wait. The chunk system is out of the
  chunks meanwhile, so a load inside the load is refused. The entity whose step loads the chunk
  may be out of the level: a player is then read as its world published it at the end of its
  last tick; a mob is not found until its step ends, where Paper finds it. What is still
  declined: calls that need the whole world (its ports, a chunk load) from the jobs the load
  waits for. The waits of a full save for its chunks lend nothing; generator code that asks
  the world then waits for the next safe point if the save does not wait for its job, else it is
  declined.
- **Waits that cannot lend.** A wait whose world is in use by the waiting code itself (a part of
  a parallel tick phase, a wait inside a host function) keeps the request queued; the owner
  answers it at its next safe point. A write that the view of the owner's step cannot make
  waits in that world's queue (W there) when the view keeps it, so a callback holding the plugin
  lock writes into a world that waits for that lock. Two exceptions decline the call instead,
  because waiting would close a cycle, each when no free frame of the world can make it: a
  request from a thread that waits for the owner through a chain of waits of worlds alone
  (`cycle`), and a request of plugin code in a chunk job of the world to that world while it
  waits for a synchronous chunk load (`generator`); generator code of another world's job waits
  for the owner's next safe point, as the load does not wait for it. A `cycle` is one only while
  every thread of it sleeps in its wait and nothing woke it: a chain that passes a call about to
  end, or a world about to be lent, declines nothing. In a cycle with a call for a whole world
  that one is declined, not a write a step's view would queue. The gate counts
  declined calls by reason per plugin and warns at every power of two, with the reason, the
  plugin and the subject. A declined read is answered from what the world publishes for every
  thread when that answers it (its spawn, as Paper reads it from any thread); a callback that
  wrote into that world does not read it from there. A read of a player on the thread of its
  own world while that thread uses the world in a way it cannot lend (`reentrant`: a
  permission check while it sends a command tree, which Paper builds off its main thread) is
  answered from the player's values its world published at the end of its last tick, without
  a warning; a joining player's world publishes them as it spawns the player, before the join
  sends its tree. A part of a parallel tick phase never
  asks for its own world (debug assertion, refused in release).
- **Open worlds.** Plugin code can block on what other threads do (a Java plugin waiting for
  its own threads to end, or for a Java monitor one of them holds), and such a wait never
  serves. So a callback (a command, a scheduled task, a plugin's enable or disable, an event
  handler) runs with the worlds its thread holds open (`Slot::open`, `away`): while the plugin runs
  its own code outside host calls, a thread that waits for one of them takes it itself for its
  call, reads and writes as through H. Every host call of the holder takes the worlds back
  first (`back`, in the host gate's context check), waiting for a call that uses one, and
  opens them again when it returns; one atomic per host call, only on a thread with open
  worlds. An event handler's world is lent with two limits, since the step around the event is
  not over (`in_event_world`): a write never applies there at once, whose own events could wait
  for a lock the handler holds, but waits in the world's queue, or without one for the owner's
  next point with the whole world; and an entity the step has out of the level is not reported
  as not found (`Owned::may_lack`): a player answers as its last tick left it, anything else
  waits like such a write. Events open worlds only for a plugin that hosts plugins, is hosted
  or has used a context on a thread of its own, so handlers of other plugins cost nothing more. A callback
  inside a host call or a hold (the handler of an event the host call fires) opens the world it got
  and those its thread has around it and does not use, all with the limits of an event handler's:
  that call is a step of its world. It has a gate of its own, the one around the host call stays
  shut. After a thread used the world, the handler's next host call applies the writes that wait
  there first where its world can, so the handler finds them made. A join handler's world is
  whole but keeps the writes of other threads in its queue all the same. A host call that waits
  for the thread that uses its world names that thread in the wait chains (`Target::Taken`): when
  that thread waits for a plugin lock the caller holds, it hands its call over (*Lock holders help*
  below). What no open world can answer (it needs the whole world, or an entity the step has out)
  and what the plugin code waits for would wait forever: a plugin's thread gives such a call up
  (`Refused::Kept`, reason `kept`) after the same plugin code kept the world for 10 seconds,
  in no host call meanwhile. The call did nothing, a read then has the answers of a refused one. A
  host call that
  loads or unloads a world takes the open worlds off for the rest of the callback
  (`withdraw`), since that may move them. The other worlds a world's callback has idle
  meanwhile (a console command's Nether and End, sequential dimensions) are open with it; the
  holder then reaches them only through their slots, so its host calls use them there while
  its worlds are back (`Slot::own_open`), and a plugin lock wait inside one holds them through
  their slots and lends them as the idle worlds of a hold.
- **Lock holders help.** An owner that waits for a plugin's lock while the lock's holder waits
  for it (directly or through other threads' waits) and cannot serve the holder does not decline
  the holder's call (reason `lock_holder`, left for waits without help). It hands its own call
  into the plugin to the holder instead (`offer_help`): the holder runs it at its next wait,
  nested in its own callback, under
  the lock it holds, as Paper nests the events of an API call. Meanwhile the owner waits without
  serving, and its free frames and owned worlds are the holder's to lend and decline for; then
  the owner's step goes on and serves the holder's call at its next safe point. The handler's
  event state (taking the rest of the dispatch, its changes) goes along and back. A thread that
  would decline a request through such a lock wait, or through a thread running a handed call,
  waits instead and wakes the lock waiter. While a thread runs a handed call inside a wait for a
  world, nobody lends that world to the wait, which could not take it before the call ends. A
  thread that handed its own call over and is handed another one meanwhile takes its call back if
  nobody runs it yet, and its worlds as soon as it ended. Running the call on the holder rather than lending
  the lock to the owner keeps the plugin's own monitors reentrant, as on Paper. Only with
  contention: an uncontended lock runs no new code.
  The same way out ends every other cycle through a plugin's lock: two threads that each hold
  the lock the other waits for, and a thread that uses a world the lock's holder lent and enters
  the plugin there (the holder cannot go on before it has its world back). A call is refused only
  once every thread of the cycle has checked its wait again and still waits, so a thread that is
  about to go on never costs another one its call.
  A serialized plugin of the Rust SDK has its state borrowed by the call that waits, so it cannot
  run nested; its event is cancelled then (`events::failure::UNDECIDED`), never let through.
- **Locks of hosting plugins.** A plugin that hosts plugins has locks of its own around their
  calls (the WebAssembly layer: one for all shared plugins). It takes a free one itself, with the
  server's thread id as the holder (`soulshale.hosting` 1.4 `lock_token`), and waits for a held
  one in the server (`wait_lock`, `hosted_lock.rs`), which treats it like the lock of a
  serialized plugin. The hosted plugin may be unable to run nested in itself (a WebAssembly
  instance): then the wait ends as refused when nothing else can end the cycle
  (`owner_wait_or_refuse`), and the layer cancels the event instead of skipping its handler. A
  layer from before 1.4 waits on its own, unseen by the server: it can still hang.
- **Calls between plugins.** A function of another plugin (`soulshale.interop` `call`) runs on the
  caller's thread with what the caller's context owns, under the provider's lock when the provider
  is serialized. The wait for that lock lends the caller's world like every other one. A function
  that can run nested in its plugin (`NESTED`) is handed to the lock's holder as an event handler
  is; of the others in a cycle of waits one ends with `BUSY` (`owner_wait_or_refuse`), each time
  that of the thread whose last refusal is the longest ago. The lock its thread then releases is
  handed to the call that waits for it, so a thread that calls again at once cannot close the same
  cycle before that call ran (`serial_lock.rs`). A call that ended with `BUSY` did not run. `call_later` waits for nobody: it runs as a task of the provider, and its answer comes as
  a task of the caller.
- **Watchdog.** A wait over 1 ms is logged at debug level; a wait over 1 s logs the whole
  chain of waiting threads and the worlds they wait for, at debug level (a slow tick, which
  "Can't keep up!" shows, as on Paper) or as a warning if the chain is a cycle; a wait over
  10 s is a hang and warns with the chain. `cargo xtask lints` rejects a raw
  `Condvar`, `recv`, `join` or `listen` in world-thread crates outside `owner_wait` and a short
  list of waits that never run on a world owner.
- **Sequential mode.** The server thread ticks all worlds; while one ticks, the others wait for
  their turn (`IdleWorlds`, `world/idle.rs`). The tick's own code (travel, command blocks, data
  pack functions) and the server thread's plugin calls use a waiting world at once, whole, one
  use at a time, and a lock wait of the server thread lends the waiting worlds whole to the
  threads that wait for them. Commands, command blocks and functions borrow another world's
  level only for each access (`OtherLevels`, `LevelSlots` in `soulshale-command-exec`), from
  the same `IdleWorlds` cells: the events a command fires reach every level it does not use at
  that moment. Console and RCON commands and world tasks between the ticks run the same way.
  The level `execute in` left answers the plugin calls of the events its commands fire in the
  other world (`CommandFrame::lend_left_level`, a view of the whole level without its ports,
  as the commands it runs there use it) whenever no command uses it. A world already in use (a
  command's access, `execute in`'s level, a hand-off) is not handed out again; a call into it
  is refused at once (`Reentrant`), as the server thread owns all worlds there. Global phases
  do the same: a remote menu's tick (`LentWorlds::tick_menus`) leaves the worlds it does not
  use idle and its storage's world idle while the menu closes, and a world a global callback
  opens fires its first events while the server thread holds the lent worlds, and the travel
  step (`LentWorlds::travel`, [travel](travel.md)) borrows the pair of a change of world the
  same way. Other threads'
  calls are served at each phase boundary for every world and between ticks.

```mermaid
sequenceDiagram
    participant A as World A thread (listener running)
    participant B as World B thread (ticking)
    A->>B: request(B) and park
    Note over B: next apply point (after an entity's tick)
    B-->>A: lend B (B parks)
    A->>A: entity.remove() in B, nested events of B on A's thread
    A-->>B: hand back (lease ends)
    Note over B: tick goes on
    Note over A,B: If B is itself waiting (lock, join, load, H),<br/>it serves A from its wait with its view and W queue
```

### 3.4 Threads without an owner

Network threads, async event threads, plugin threads and executors, the Layer's async pool and
world generation workers have no world. Their owner-bound calls use H: they post a request and
wait. They no longer need a context, so status 7 disappears for them. Waiting there is safe,
because an owner never waits for such a thread without serving (§3.3). The Layer's per-call
`Ctx.asyncTask()`/`onWorldAndWait` branches then become unnecessary. Those branches wait up to
one tick per call through a world task. H waits until the next safe point instead, usually
microseconds.

### 3.5 Refuse only as Paper, and phases

- Refusals (`R`) belong to the Open Bukkit Layer: one table of every check Paper makes off its
  main thread (`AsyncCatcher.catchOp`, `TickThread.ensureTickThread` and the
  `isPrimaryThread` checks), each with Paper's message, checked at exactly Paper's places and only
  on threads Paper treats as asynchronous. The Layer's quick check scans its pinned Paper jar and
  fails when the table no longer matches it. One host function serves several Bukkit methods
  that Paper treats differently (`getChunkAt` and `loadChunk` both load a chunk), so a table by
  host function could not be exact.
- While plugins load (`onLoad`, `STARTUP` plugins) the server does not exist yet: the host
  answers `WRONG_PHASE`, and the Layer, which knows it is loading plugins, gives Paper's answers
  there (`null`, empty lists, `false`). Once the server stops (late threads), lookups of worlds
  and players answer `NOT_FOUND` and their lists are empty, as on Paper. `onEnable` and
  `onDisable` run on the exclusive owner with every world; shutdown disables plugins before the
  worlds unload, as Paper does.

## 4. Every path: Paper, before, solution

| Path | Paper | Soulshale before | Solution |
|---|---|---|---|
| Event listeners, own world | Main thread, everything at once | L at ~45 sites, `WRONG_OWNER` at ~270 | L where lent, W everywhere else |
| Event listeners, other world (also teleport) | At once | `WRONG_OWNER` (only player values readable); joint input lends all worlds | H; teleport as before (end of phase) with the target visible at once |
| Netty threads: plugin decoders, packet listeners (ProtocolLib, PacketEvents), Emotecraft `getTrackedBy` | Racy live reads and writes, `AsyncCatcher` refusals | Status 7 (no context) | H from the network thread; R as Paper |
| Bukkit plugin messages | Main thread | Joint input (all worlds) or own read view | All worlds: as before. Own view: W plus H |
| Async events (`AsyncChatEvent`, `AsyncPlayerChatEvent`, `AsyncPlayerPreLoginEvent`, tab complete) | Async thread, racy, `AsyncCatcher` refusals | Chat: joint input or own read view. Pre-login: login thread without a world | H (W on the own view); R as Paper |
| Scheduler `runTask`, `runTaskTimer`, entity and region tasks | Main thread, everything | Exclusive between ticks (all worlds) or the world's owner | Unchanged (already exact); a cross-world call from a world task uses H |
| `runTaskAsynchronously`, plugin threads and executors | Racy, `AsyncCatcher` refusals | `onWorldAndWait` for ~30 calls (up to 1 tick each), other calls refused | H for every call, R as Paper |
| Console, RCON, control socket | Main thread | Global phases; worlds not lent | H. The worlds are between ticks, so they are lent at once |
| Plugin commands: typed by players, command blocks, `/execute`, functions | Main thread inside the tick | Inside the world's tick, read-only for plugins | Own world L: the whole level as in a task (`Hooks::command_view`); a call that needs what the server keeps beside the level answers `WRONG_OWNER` before it changes anything and waits (W); others H |
| World generation (`ChunkGenerator`, `BlockPopulator`, `LimitedRegion`, `ChunkData`) | Worker threads; only the region API is safe, `World` access racy, chunk loads refused | Region API works, `World` calls refused | Region API unchanged; `World` reads and writes through H, served even while the owner waits for the job; chunk loads R as Paper |
| `createWorld`, `unloadWorld` | Main thread only | Exclusive (#1829) | Unchanged; from other threads R as Paper |
| `onLoad`, `STARTUP` plugins, start | No worlds yet: `null`/empty | Status 7 in places | Paper's empty answers |
| `onEnable`, `onDisable`, stop | Worlds loaded | Exclusive with every world | Unchanged; after unload, Paper's empty answers |

## 5. Hook kinds and their way

| Hook kind (sweep rows) | Examples | Way |
|---|---|---|
| Block updates and redstone (1) | BlockRedstone, BlockPhysics | L (`LentLevel`): the site goes on with the state it read, as Vanilla does, but leaves a block alone that was dropped in the event (measured on Paper 26.4.1: a lamp broken with its drops in its own physics event is placed again, so there are two). BlockPhysics also comes for the changed block itself, between its neighbour updates and its neighbours' shape updates, and for a plant that cannot stay; W for the changed block when a different block is set without neighbour updates outside `/setblock` and `/fill` (a part of a larger change may hold blocks it read before). A batch of physics events ends after a handler's write, so the write's own updates run first. While stacks are between two places (`Level::while_moving_items`: comparator updates of a container that changes, a dispenser's behaviour, a placed container before its contents, the blocks a piston moves, a jumping dragon egg, a golem's or wither's pattern) and for entities W |
| Scheduled ticks, pistons, explosions, game events (1, 2) | BlockPistonExtend, EntityExplode | W, applied after the scheduled tick or block event with its cascade; dispensing, pistons and explosions (EntityExplode before the damage, ExplosionBlocks after it) lend the level (L), and the blocks to move or destroy are read again after the event; the blocks an ender dragon flies through come as EntityExplode right after its tick, once the entities are back in the level |
| Growth, spread, fade, fluid flow (3) | BlockGrow, BlockSpread, BlockFromTo | Leaf decay and burning blocks L, the block is read again after the event; the others chunk plugin data L and everything else W: the game writes the same block right after the event, as on Paper |
| Chunk loads | ChunkLoad, ChunkPopulate | L (`LentWrites::World`) from the chunk runtime, between ticks and loads a plugin asks for (its task or a lent level), as on Paper; a synchronous load inside a running game action (block physics, fluids, travel) lends chunk plugin data only, everything else W |
| Chunk unloads | ChunkUnload, EntitiesUnload, PlayerChunkUnload | The chunk is hidden already and is opened for the event (`Level::with_hidden_chunk`), so its blocks, light and containers are readable. ChunkUnload: L (`LentWrites::World`); what its handlers change is written back and saved with the chunk, which waits for its light first and fires no second event |
| Loot of a container | LootGenerate | L for its plugin data, the slots of that container and the inventory of the player who opens it (`LentWrites::Slots`), which are read again after the event; everything else W |
| Hopper and container moves, item pickup of hoppers, clicks, drags, crafts (4, 14) | InventoryMoveItem, InventoryPickupItem, InventoryClick | L as before; the item pickup lends the entities too |
| Entity tick events (7, 8, 9, 11, 12) | EntityDamage, EntityTarget, ProjectileHit, EntityChangeBlock, EntityDeath, VehicleEnter, EntitySpawn | W after the entity's tick; L where entities are lent (`Split`, `event_entities`: deaths and their drops, vehicle enter and exit, destroyed vehicles, broken hanging entities, item pickup of mobs and players) |
| Player actions in packets (13, 15, 16) | PlayerInteract(Entity), BlockPlace, BlockBreak, PrepareAnvil, InventoryOpen | L where lent (interaction with an entity lends the whole level between two actions, an attack on one its entities; a lectern's book, the results of furnaces, merchants and anvils lend the open menu with its level); W after the packet everywhere else |
| Furnaces, brewing (6) | FurnaceSmelt, BrewingStand | L (`LentLevel`): the block entity is looked up again after the event |
| Beds (18) | PlayerBedEnter | W after the player step |
| Portals, orbs, save (19) | EntityPortal, PlayerTeleport, WorldSave | W; a change of world's own events (PortalCreate, the portal PlayerTeleport, PlayerChangedWorld) fire in its hand-over step with the other world of the pair held (H), while the player is still in its world (`travel.md`). No player is ever between worlds: the bridge's `between_worlds` is always false |
| Joint input, joins, chat, commands, plugin messages (20, 21, 22) | PlayerJoin, AsyncChatEvent, PlayerCommandPreprocess | L (all worlds) as before; own-view fallback W plus H |
| Detached and global events (17, 23) | WorldLoad, WeatherChange, ServerListPing, AsyncPlayerPreLogin | H (between ticks: immediate) |
| Tracking (PlayerTrackEntityEvent, untrack) | #1832 | W after the tracking step, others H |
| Network-thread plugin code (no event) | Emotecraft decoder, packet listeners | H |

## 6. Costs

| | Normal case (no plugin writes outside lends, no foreign calls) | When used |
|---|---|---|
| CPU | One relaxed atomic load per step (entity tick, packet, scheduled tick batch, block entity), plus one empty check of the queue at the existing Rule 1 apply points. About 5–20 µs per tick on a busy world, far below measurement noise | W: one boxed closure per write (~50–100 ns), applied at the same cost as a direct write. H: the caller waits until the owner's next safe point, typically 1–20 µs when the world ticks, 5–50 µs to wake an idle world. Further calls under the lease cost ~1–3 µs each |
| Latency | None | The other world pauses for the duration of the lent calls (microseconds); the caller's tick or network thread waits as long. Long stretches without a safe point (light, chunk sending, save round) get safe points; any wait over 1 ms is logged at debug level with its world and phase |
| RAM | One empty, reused queue and one request slot per world (< 1 KB) | The queued writes of one step, then reused |
| Parallel ticking | Unchanged | Only the worlds a plugin actually touches pause, and only for the call |

The build is judged with `cargo xtask ab` (`loadtest` plus `micro` on the tick loop) against
`dev`. It must show no loss.

## 7. Risks

| Risk | Mitigation |
|---|---|
| W changes the order where the step's own rest reads what the plugin changed (Paper: plugin first, game after) | The #1837 probe plugin writes in every event; the parity and behave tests compare the result with Paper. Such a site moves to L; the remaining differences are registered in `scenarios/divergences/` |
| Dupe through a take the step consumed first | Transfer guard (§3.2); the pickup, dispense, death-drop and interact sites go to L first; a dupe scenario per taking write kind |
| Deadlock through a blocking wait that does not serve | All owner waits go through `owner_wait`; a `cargo xtask lints` rule forbids raw `Condvar`/`recv`/`join` in world-thread code; the watchdog reports a world that waits for H in a cycle or for more than 10 s, with the chain |
| Unsafe lending of `&mut` B across threads | One small module with the soundness argument of a scoped borrow (the owner parks until it gets the world back), tested with loom and miri |
| Reads of own writes incomplete for rare aspects | Overlay per aspect, checked by the probe plugin (write, read back); any missing aspect is a visible test failure, not silent |
| Network thread blocked while waiting for H | Bounded by the next safe point; logged when over 1 ms; only plugins that make such calls pay |
| Nondeterministic landing point of cross-world writes with parallel dimensions | Documented under D2; the `vanilla` profile stays exact |
| A world's event nested in a callback of another world that waits for it (lock holders help, §3.3) | The kind of nesting Paper plugins know from API calls; only with parallel dimensions and lock contention; the `vanilla` profile ticks dimensions in turn and never hands a call over |

## 8. Alternatives considered

- **Fix every site (status quo, #1836).** Exact, but there are ~300 sites, every new event opens
  the gap again, and every site needs its own re-validation. L stays for the sites where exact
  order matters; it is no longer what makes a call work.
- **One main thread for plugins, or sequential worlds while Bukkit plugins are loaded.** Exact
  like Paper, but parallel ticking is lost. Rejected (condition).
- **Global lock or stop-the-world on a cross-world call.** Pauses every world and can deadlock
  with worlds that are inside a hook. Rejected.
- **Defer everything to a task or to the end of the tick (`same_tick_world_tasks`, outboxes).**
  No waiting, but up to one tick late, reads are stale, and a cross-world take has a dupe window
  (the mob dies in B before the remove arrives). Rejected as the general way; kept for
  teleports.
- **Fire listeners after the step.** Breaks cancelling and changing event results. Rejected.
- **Snapshots for every cross-world read instead of H.** Fast, but a callback does not read its
  own writes, and a snapshot of every property costs RAM in the normal case. Kept only for the
  existing player values.

## 9. Plugin ABI

`WRONG_OWNER` and `WRONG_PHASE` keep their meaning, but a host answers them far less often: a
call that used to fail now succeeds, which is backward-compatible for every v1 plugin, native and
WebAssembly alike. `soulshale.scheduler` 1.2 appends `thread_ctx(plugin)`: the context of plugin
code that runs on a thread outside every callback (its own threads and executors, network
threads, async events). It owns no world, so every owner-bound call through it goes the H way;
it stays valid on its thread until the thread ends. A null context stays `WRONG_PHASE`: the host
cannot tell the plugin. The Rust SDK and the plugin docs drop the advice to reschedule after
`WRONG_OWNER`.
