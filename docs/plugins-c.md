# C and C++ plugins

[Plugin development](plugins.md) › C and C++ plugins

The header [`soulshale.h`](../crates/soulshale-abi/include/soulshale.h) declares the whole API
for C and C++: every record, constant and interface table with its documentation (types `Soul*`,
constants `SOUL_*`). A plugin is a shared library that exports `soulshale_plugin_abi`, returning
its `SoulPluginInfo`:

- `abi_major` 1 and the `abi_minor` it was built against, `panic_strategy` `UNWIND`, the target
  triple of the server, and its `load`, `enable` and `disable` functions.
- `load` receives the `SoulHostRoot`: `interface(plugin, name, major, min_minor, &minor)` returns
  each interface table (`SOUL_PLAYERS_NAME`, `SOUL_PLAYERS_MAJOR`, `SOUL_PLAYERS_MINOR`), `log` logs,
  `last_error` gives the message of the last failed call.
- Every function returns an `SoulStatus`; results go to a last `out` parameter (a pointer, an
  `SoulStrBuf` for strings, an `SoulByteSink` for bytes, an `SoulListSink_*` for lists).

The example [`examples/c-plugin`](../examples/c-plugin) greets players when they join; its
source names the compiler command. Any language with a C interface works the same way.

## C++

The same header works in C++ (C++17 or newer is checked). Two things differ from C:

- A record field whose C name is a C++ keyword gets a `_` at its end. Today that is one field:
  `namespace` of `SoulPlaceholderSpec` is `namespace_` in C++.
- Export the entry point with C linkage: `extern "C" const SoulPluginInfo *soulshale_plugin_abi()`.
  No exception may leave a function the server calls.
