# Example plugins

Each example is a complete native plugin about one topic. The Rust ones build with the workspace
(`cargo build --release -p soulshale-example-<name>`); `c-plugin` names its compiler command in its
source. See [Plugin development](../docs/plugins.md).

| Example | Shows |
|---|---|
| [`hello`](hello) | The smallest plugin: a configurable join message and a `/hello` command answering in the player's language (`lang/`) |
| [`commands`](commands) | A command tree with arguments, suggestions and permissions |
| [`protect`](protect) | Protected regions through block and entity events, and as answers to other plugins |
| [`shop-menu`](shop-menu) | A shop menu with item stacks and persistent data |
| [`world-edit`](world-edit) | Copying and filling boxes of blocks |
| [`npc`](npc) | A guard NPC with an AI goal |
| [`generator`](generator) | A flat chunk generator |
| [`packets`](packets) | A packet listener that tags system messages |
| [`anticheat`](anticheat) | A concurrent plugin: a speed check on the server's movement state |
| [`service`](service) | A greeting service other native plugins call |
| [`shop-api`](shop-api) | Functions for plugins of every kind, open and restricted, and an event of its own |
| [`shop-client`](shop-client) | Calling the functions of `shop-api`, now and with a later answer, and handling every error |
| [`c-plugin`](c-plugin) | A plugin in C against `soulshale.h` |

To start a plugin of your own, native and WebAssembly from one project, see
[A first plugin](../docs/plugins.md#a-first-plugin). WebAssembly examples (Rust, C, Go, C#, Java) are in
[soulshale-wasm](https://github.com/hthoene/soulshale-wasm/tree/main/examples).

**Building a plugin with an AI agent?** Read
[Building plugins with an AI agent](../docs/plugins-agents.md) and copy the
[AGENTS.md template](../docs/plugin-agents-template.md) into your plugin's repository:

```sh
curl -o AGENTS.md https://raw.githubusercontent.com/hthoene/soulshale/dev/docs/plugin-agents-template.md
```
