# Commands and permissions

[Plugin development](plugins.md) › Commands and permissions

Commands are Brigadier trees: literal words and typed arguments, each node with optional
requirements, an action and suggestions. They run on the owner of their sender.

```rust
load.command(
    Command::<Self>::literal("warp")
        .requires("warps.use")
        .then(
            Command::<Self>::argument("name", ArgType::Word)
                .suggests(|this, _ctx, _req| Ok(this.warps.keys().cloned().collect()))
                .executes(|this, ctx, inv| {
                    let to = this.warps.get(inv.string("name").unwrap_or_default());
                    // ...
                    Ok(1)
                }),
        ),
)?;
```

- Callbacks that use the plugin's state name the plugin type on their node
  (`Command::<Self>::literal`), so the compiler knows what `this` is.
- `executes` returns the command's result; an error's message is sent to the sender.
- An action works on its sender's world at once, as a task of that world does: it opens and closes
  menus, moves items, places blocks and spawns entities, and it gets the answer of every call. A
  few writes apply right after the step the command runs in: `World` settings, explosions, and the
  calls that change how a player is shown to others (`set_profile`, hiding).
- A few calls still answer `WRONG_OWNER` in a command, for example breaking a block as a player,
  actions of the dragon fight and `restore_saved`, or opening a menu after an explosion and a
  change of the player's items in the same command. Run a task of the world for them. The console
  names the plugin, the command and the call when a call is refused.
- Arguments: `inv.string`, `int`, `float`, `bool`, `players`, `entities`, `block_pos`, `vec3`;
  `inv.sender()` tells who runs it (console, player, command block, entity), `inv.player()`
  fails for anything but a player.
- Argument types follow Paper's and parse exactly like Vanilla's: besides words, strings,
  numbers, players, entities, positions, rotations, identifiers, block states, items, text,
  SNBT, game modes, durations and UUIDs there are `World`, `FinePosition`, `Resource(registry)`
  (an entry that must exist, e.g. `Resource("minecraft:enchantment")`), `ResourceKey(registry)`,
  `NamedColor`, `HexColor`, `ItemPredicate`, `BlockPredicate`, `IntegerRange`, `DoubleRange`,
  `SignedMessage`, `ScoreboardDisplaySlot`, `ObjectiveCriteria`, `Angle`, `Axes`,
  `ColumnBlockPos`, `ColumnFinePosition`, `PlayerProfiles`, `TemplateMirror`,
  `TemplateRotation`, `Heightmap`, `EntityAnchor` and `Style` (commands 1.8). `inv.world_arg`
  reads a world, `inv.range` the bounds of a range; the `ArgType` docs say which accessor
  reads the others. Predicates and styles arrive as typed.
- `requires_level(2)` asks for an operator level, `requires("node")` for a permission node.
- `soulshale_plugin::run_console("say hi")` runs any command as the console in the next
  global phase. `WorldMut::run_command(Sender::Console, "say hi")` runs it now, in the
  callback's context, and tells whether it parsed, its successes and its result value (Paper's
  `dispatchCommand`), also inside a player's own event (a click, an interaction, a block
  break): what it gives or clears is there when the call returns. In events in the middle of the
  world's tick the line waits until the end of that step, and its result only tells whether the
  command exists and parses. A world the context does not own answers `WRONG_OWNER`.

## Commands while the plugin runs

`load.command` registers a command at the start. `ctx.command` adds one later, for example when a
setting turns an alias on, and `ctx.remove_command` takes one away:

```rust
if this.short_names {
    ctx.command(Command::<Self>::literal("w").executes(|this, ctx, inv| this.warp(ctx, inv)))?;
} else {
    ctx.remove_command("w")?; // whether there was one
}
```

- Both work in every callback that has a context, on every owner: `enable`, events, tasks, also
  inside the command itself. The server changes its commands at its next tick and sends every
  player the new command tree.
- The command always names the plugin's type: `Command::<Self>::literal(..)`, in a concurrent
  plugin `Command::<Self, Concurrent>::literal(..)`. Another type is refused
  (`InvalidArgument`).
- A name may be [taken already](#when-a-name-is-taken).
- `ctx.remove_command` removes only commands of this plugin. A server command it replaced comes
  back.
- All commands of a plugin go away when it is turned off or reloaded. A removed command leaves
  nothing in memory, so a plugin may add and remove commands as often as it likes.
- Functions of data packs are read before a later command exists: they know it after `/reload`.

## When a name is taken

The first word of a command belongs to one plugin, or to the server. `load.command` and
`ctx.command` give no error for a name that somebody else has:

| Who has it | What happens |
|---|---|
| This plugin (also from `load.command`) | `ctx.command` replaces the old command. In `load` the first one stays. |
| The server | The plugin's command gets the name, and the server's stays as `minecraft:<name>`: with a plugin's `/tp`, Vanilla's is `/minecraft:tp`. The server gets its name back when the plugin is removed. |
| The server, and the plugin is a WebAssembly plugin | The plugin's command becomes `<plugin id>:<name>`. |
| Another plugin | The other plugin keeps it, and this command has no name. It gets the name once the other one is removed. |

After a plugin took the name of a server command:

- Players, the console and command blocks run the plugin's command, as on Paper.
- This is so for every name, also `/stop`, `/op` and `/ban`. Hosting panels often send `stop` to the
  console, so take such a name only on purpose ([what panels send then](commands.md#names-plugins-take)).
- Functions of data packs still run the server's command, as on Paper. Nobody has to change a data
  pack because of a plugin.
- `commands.blocked` blocks both commands.
- Paper's `/version` stays as `/bukkit:version`, because `/minecraft:version` is Vanilla's.

The plugin that loads first gets a name. `depends` and `soft-depends` in `plugin.toml` change the
order.

The console shows one line per plugin with the names it did not get, each name once:

```text
[edit] Command names that were taken already: /br (builder has it), /tool (warps has it)
```

A plugin can ask for them too, with `taken_commands` (commands 1.11), for example to tell the admin
or to answer `event::TabComplete` only for its own commands:

```rust
for taken in soulshale_plugin::taken_commands()? {
    let owner = taken.owner.as_deref().unwrap_or("the server");
    // `taken.given`: the name the command has instead, such as `shop:tp`
    this.missing.push(format!("/{} belongs to {owner}", taken.name));
}
```

- It works everywhere, from any thread. In `load` it knows the server's commands and those of the
  plugins loaded before. Ask in `enable` to hear of all.
- `server_commands()` lists all commands of the server with the plugin each belongs to (`owner`,
  commands 1.11; `None` for the server's own ones). It works once the server runs, so not in `load`.
- The commands of Java plugins belong to `openbukkit`, the Open Bukkit Layer, because the layer adds
  them. The server does not know which Java plugin is behind one. When the server keeps a name that
  a Java plugin has too, the layer still runs the Java plugin's command, so there is no line.

## Permissions

`load.permission("myplugin.use", PermissionDefault::True)` registers a node with its default
(`False`, `True`, `Op`, `NotOp`). `Player::has_permission(node)` checks it; a permission plugin
answers checks as the server's permission provider ([Providers](plugins-providers.md)).

`Player::permission_state(node)` (commands 1.10) tells whether somebody decided the node on
purpose, for example so that a bundle of permissions does not override a denial:

| Answer | Meaning |
|---|---|
| `Permission::Allow` | Given to the player: by a grant or by the permission plugin, also through a wildcard, a group or a parent node |
| `Permission::Deny` | Taken from the player in the same ways |
| `Permission::Undefined` | Nobody set it: `has_permission` answers by the node's default |

Being an operator and the defaults of nodes never count as set. When the permission plugin fails,
`permission_state` returns an error and `has_permission` denies; do not take the error as
`Undefined`. Open Bukkit Layers older than this call report the default of a registered Bukkit
permission as `Allow` or `Deny`.

After a player's permissions change, `soulshale_plugin::update(player)` sends the player its
command tree again.

`raw::commands::grant(player, node, value, ticks)` gives (or denies) an online player a node
for a while (0 ticks: until it is revoked, the player leaves or the plugin is disabled);
grants answer before the permission provider, the latest grant of a node wins.
`revoke(grant)` ends one early. Each change sends the player its command tree again and fires
`event::PermissionsChanged` (granted, revoked, expired).

A permission plugin (the server's permission provider) calls
`soulshale_plugin::permissions_changed(Some(player))` after it changed what it answers for a
player, or `permissions_changed(None)` when it may concern everybody, for example after a group
changed (commands 1.12, from any thread). Only the registered provider may do so; other plugins get
`DENIED`. All calls up to the next tick count as one:

- Each online player concerned gets one `event::PermissionsChanged` with the change `ANNOUNCED` and
  an **empty node**: any node may have changed.
- Each gets its command tree again once. When many players are concerned, the trees go out over
  several ticks.

The server announces a changed operator level itself, in the same way (events 1.72): after `/op` and
`/deop` from any source, `OfflinePlayer::set_op` and an `ops.json` that `/whitelist reload` read
again. A permission provider that keeps answers of its own per operator renews them in a handler of
the event with the priority `LOWEST`, so that the plugins after it already get the new ones.

A plugin that remembers answers of `has_permission` forgets those of the player when the node is
empty, and else only the one of the node:

```rust
load.on::<event::PermissionsChanged>().handle(|plugin, _, e| {
    match e.node() {
        "" => plugin.answers.forget_player(e.player()),
        node => plugin.answers.forget(e.player(), node),
    }
    Ok(())
})?;
```

A plugin another plugin hosts in a sandbox (a WebAssembly plugin) registers and grants only nodes
that do not belong to somebody else: the server's (`minecraft.…`, `bukkit.…`, `soulshale.…`),
those of another loaded plugin and wildcards answer `DENIED`. It has at most 4096 nodes with a
default, 4096 grants at once and 1024 commands at once.

The command storage (what `/data ... storage` reads and writes) is open to plugins too:
`raw::commands::storage(id)` returns the compound of an id as NBT, `set_storage(id, nbt)`
replaces it (an empty compound removes it) and `storage_keys()` lists the ids. The server
saves it with the world.

## Suggestions

`suggests` on an argument gives the values the client offers. The server leaves out those that do
not continue what is typed. They replace the whole argument, unless the provider says where they
begin: `req.set_start(offset)` takes a byte offset into `req.remaining()`. An argument that holds a
whole line can so complete its last word:

```rust
Command::<Self>::literal("place").then(
    Command::<Self>::argument("line", ArgType::GreedyString).suggests(|this, _ctx, req| {
        let typed = req.remaining();
        req.set_start(typed.rfind(' ').map_or(0, |at| at + 1))?;
        Ok(this.words_after(typed))
    }),
)
```

- For `/place max n` this offers `north`, not `max north`.
- An offset behind the text or inside a character (`é` has two bytes) is refused with
  `InvalidArgument`, and the start stays as it was. `typed.len()` is allowed: the suggestions are
  added at the end.
- The start counts for all suggestions of one answer; the last call wins.
- When several arguments are possible at the same place, each provider has its own start. The
  client knows only one, so the server takes the earliest and puts the typed text before the
  suggestions that begin later.
- A provider that returns an error gives no suggestions.

Suggestions are found on the tick, so a provider should answer at once from the plugin's state. One
that takes longer runs off the tick:

- `suggests_async(|this, req| ..)` is `suggests` off the tick. It gets no context, so it cannot
  reach a world. Collect what it needs before, for example in a task, and keep it in the plugin.
- `async_suggestions()` on the first literal does the same for all `suggests` providers of a
  command. Their context owns no world, on the tick or off it: calls on blocks and entities fail
  with `WrongOwner`.
- While one plugin has such a command, the suggestions of all commands are answered on a background
  thread.
- A serialized plugin still runs one callback at a time: while its provider waits, its events and
  commands wait too, and the worlds with them. Wait for a file or a database only in a concurrent
  plugin ([Threading](plugins-concepts.md#threading)).

All this works for WebAssembly plugins too, without a capability. In one with
`threading = "per-owner"`, register commands in `load`: a command added later belongs to the world
whose instance added it.

`event::TabComplete` sees every command line a player asks suggestions for, with the suggestions the
server found, and may replace them (with tooltips). Its handlers run off the tick. A plugin does not
need it for its own commands; for a WebAssembly plugin it takes the capability `commands.watch`.
