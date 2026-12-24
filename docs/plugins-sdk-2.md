# Moving a plugin to SDK 2.0

[Plugin development](plugins.md) › SDK 2.0

**Do I have to do anything?** No, a plugin that is already built keeps running. The interface between
the server and plugins has not changed. This page is for you when you build your plugin again with
version 2.0 of the Rust SDK (`soulshale-plugin`).

**What is new?** Safe Rust code can no longer damage the server's memory. In SDK 1.x some functions of
`soulshale_plugin::raw` took records with pointers and counted as safe, although a wrong pointer
could crash the server. These functions are now `unsafe`.

Most plugins never use them and build without a change. In `Cargo.toml`:

```toml
[dependencies]
soulshale-plugin = "2"
```

As before, a plugin needs a server that is at least as new as the SDK it was built with.

## What the compiler may tell you

| Message | What to do |
|---|---|
| `call to unsafe function ... is unsafe` | Use the safe call from the table below. If there is none, put the call into `unsafe { }`. The documentation of the function says under *Safety* what you have to make sure of. |
| `expected &str, found &Str` in a list function such as `raw::strings` | You get a normal `&str` now. Remove the conversion: `raw::strings(raw::recipes::list)` needs none. |
| `call to unsafe function Value::from_raw` | Use `EntityMut::get`, `EntityMut::get_many` or the property functions of blocks and worlds. |

## Safe calls instead of raw ones

| Raw function | Safe call |
|---|---|
| `raw::players::play_sound`, `raw::worlds::play_sound` | `Player::play_sound`, `World::play_sound` with a `Sound` |
| `raw::players::spawn_particle`, `raw::worlds::particles` | `Player::show_particles`, `World::show_particles` with `Particles` |
| `raw::players::send_title`, `send_chat`, `push_resource_pack`, `send_sign` | `Player::title`, `Player::send_chat`, `Player::push_resource_pack`, `PlayerView::sign` |
| `raw::client::*` | `PlayerView`, `BossBar`, `FakeEntity`, `TabEntry`, `scoreboard::Board` |
| `raw::client::map_update` | `PlayerView::map` with a `MapCanvas` |
| `raw::chunks::read`, `write`, `read_queued`, `write_queued` | `WorldMut::read_chunk`, `write_chunk`, `World::read_chunk_queued`, `write_chunk_queued` ([Whole sections](plugins-worlds.md#reading-and-writing-whole-sections)) |
| `raw::entities::set`, `act`, `set_data`, `add_modifier` | The functions of `EntityMut`, `DataHolder::put_data` |
| `raw::entities::spawn`, `spawn_prepared`, `drop_slot` | `WorldMut::spawn`, `WorldMut::spawn_prepared`, `PlayerMut::drop_slot` |
| `raw::ai::add_goal`, `add_context_goal`, `spawn_npc`, `raw::fakeplayers::place` | `Goal`, `ContextGoal`, `Npc`, `FakePlayer` |
| `raw::worlds::create`, `open` | `NewWorld` |
| `raw::worlds::place_feature`, `plan_feature`, `locate_biome` | `Feature`, `WorldMut::place_feature`, `WorldMut::locate_biome` |
| `raw::worldgen::transform` | `transform_blocks` and `transform_entities` of the `StructureGenerate` event |
| `raw::recipes::add` | `Recipe` |
| `raw::events::subscribe`, `raw::commands::add`, `raw::data::modify_registry` | `Load::on`, `Load::command`, `Load::modify_registry` |
| `raw::scheduler::schedule`, `raw::chunks::request` | The functions of `scheduler` |
| `raw::network::subscribe`, `subscribe_transactions`, `subscribe_http` | The functions of `network` |
| `raw::interop::offer`, `call`, `call_later` | `Load::offer` and `calls::PluginApi` ([Functions other plugins call](plugins-calls.md)) |
| `raw::slots::*`, `raw::services::*`, `raw::audio::*` | The functions of `slots`, `services` and `audio` |

Names of worlds and commands without `unsafe`: `World::dimension`, `World::folder` and
`server_commands()`.

These have no safe call: in `raw::hosting` the functions `set_hosted`, `add_child`, `set_child_rights`,
`set_hang_report` and `wait_lock`, which only a plugin that runs other plugins needs.

## Good to know

- All other raw functions are safe with any argument. A record whose `size` says more than it holds is
  refused with `InvalidArgument`.
- With `#![forbid(unsafe_code)]` at the top of `src/lib.rs` the compiler makes sure that your plugin
  has no `unsafe` code.
- A `match` on `services::Action`, `GroupValue`, `Refusal`, `Sender`, `Owner`, `Value`,
  `audio::ChannelKind`, `audio::Frame` or `slots::PlayerRecord` needs a `_` arm, because later versions
  add new values. A protection provider best answers `Protection::Abstain` for an action it does not know.
- The version of the SDK counts changes for plugin authors. The version of the plugin API (`api` in
  `plugin.toml`) stays `1.0`.
