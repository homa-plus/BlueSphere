# Functions other plugins call

[Plugin development](plugins.md) › Functions other plugins call

A plugin can offer functions to other plugins: a shop tells its prices, an economy moves money. It
does not matter how the other plugin is built. Native, WebAssembly and Paper plugins use the same
functions, and each of them can be turned off or reloaded at any time.

- **You write plugins:** [Offer a function](#offer-a-function), [Open or restricted?](#open-or-restricted),
  [Call a function](#call-a-function)
- **You run a server:** [For server owners](#for-server-owners)

```mermaid
flowchart LR
    menu["Plugin my-menu"] -- "price: diamond?" --> server["Server"]
    server -- "asks" --> shop["Plugin shop"]
    shop -- "12.5" --> server
    server -- "12.5" --> menu
```

## Offer a function

The same source works as a native and as a WebAssembly plugin:

```rust
use soulshale_plugin::{data, prelude::*};

load.offer("shop", (1, 0))
    .open("price", |shop, _ctx, call| {
        let item: String = call.get("item")?;
        Ok(data!({ "price": shop.prices.get(&item).copied() }))
    })
    .restricted("give_money", |shop, _ctx, call| {
        // Read and check everything first, then change something.
        let (to, amount): (String, i64) = (call.get("to")?, call.get("amount")?);
        if !(1..=1_000_000).contains(&amount) {
            return Ok(data!({ "given": false }));
        }
        shop.give(&to, amount);
        Ok(data!({ "given": true }))
    })
    .register()?;
```

- The name is your plugin's id (`shop`), or your id, `:` and a name of yours (`shop:orders`).
- `(1, 0)` is the version. Raise the second number when you add a function or a field. Raise the first
  one when a plugin that uses the old version would break.
- `call.caller()` is the id of the plugin that calls. The server says it, so nobody can lie about it.
- A "no" is not an error. Put it in the answer: `{ "given": false }`.
- Need time, for example for a database? `open_later` and `restricted_later` get an `Answer`, which
  you send when you are done, from any thread.

## Open or restricted?

You decide it for every function: `.open(..)` or `.restricted(..)`. There is no third way, so a
function without this decision does not compile.

| | Open | Restricted |
|---|---|---|
| Who may call it | Every plugin | Native and Paper plugins, and the WebAssembly plugins the server owner allows |
| Use it for | What gives the caller no power | Everything else |
| Examples | **Ask for a price**, a player's level that everyone can see, the name of a region | **Give money**, change a price, run a command, tell where a player lives |

Three questions help. One "yes" is enough for **restricted**:

1. Does it change something that belongs to players or to the server?
2. Does it tell something that not every player may know?
3. Does your plugin do something for the caller that the caller may not do itself?

Not sure? Take restricted. You can open a function later without breaking anybody.

Why does it matter? WebAssembly plugins run in a sandbox: they can do only what the server owner
allows. Your plugin has more power. An open function that gives money would hand that power to every
plugin in the sandbox. Native and Paper plugins have no sandbox, so nothing holds them back: also
check in a restricted function what you are asked to do.

## Call a function

```rust
use soulshale_plugin::calls::PluginApi;

static SHOP: PluginApi = PluginApi::new("shop", (1, 0));

let answer = SHOP.call(ctx, "price", data!({ "item": "diamond" }))?;
let price: Option<f64> = answer.get("price")?;
```

- Add the other plugin to `plugin.toml`: `depends = ["shop"]`, or `soft-depends = ["shop"]` when your
  plugin also works without it.
- `call` waits for the answer and may use the world you are in. `call_later` does not wait: the answer
  comes to a function of yours, exactly once, after 30 seconds at the latest.
- `SHOP.has("price")` says whether the function is there. After a reload of the other plugin the SDK
  finds the function again by itself.
- `calls::apis()` lists everything the plugins of the server offer.

### When a call fails

| Error | Did the function run? | What to do |
|---|---|---|
| `Busy` | No | Use `call_later`, or try again in a later tick |
| `Denied` | No | The server owner has to allow it; the console names the command |
| `NotFound`, `Disabled` | No | The other plugin is not there |
| `Limit`, `InvalidArgument`, `WrongPhase` | No | Change your call |
| `Unclear` | **Maybe** | **Do not call again.** Ask the other plugin what happened |
| `Other` | Yes | The function answered an error; the text says why |

`Busy` also comes when two plugins call each other in a circle: the first one is still in the middle
of its own work.

### Threads of your own

On a thread of your own, use `call_later`, or `call_from_thread` when you want to wait for the answer.

**Does one of your handlers wait for that thread** (`join`, a channel)? Then use
`try_call_from_thread`. The server cannot see that your handler waits, and the function may need
exactly the plugin that is waiting. Both would wait forever, and the server hangs.
`try_call_from_thread` never waits for another plugin: it answers `Busy`, and the function did not run.

```mermaid
flowchart LR
    main["Main thread, in plugin A"] -- "waits for" --> thread["Thread of plugin A"]
    thread -- "calls" --> b["Plugin B"]
    b -- "calls" --> a["Plugin A: Busy"]
```

This also holds for the calls the function makes itself, and for events it publishes. If your function
waits for something else, such as the main thread, look at `call.must_not_wait()` first and return an
error when it is `true`. Paper plugins always call this way outside the main thread.

**Money and items must never arrive twice.** The server never repeats a call, and after `Unclear` you
must not repeat it either. Send a number of your own with each order (`"order": "my-menu-1734"`). The
other plugin remembers it and ignores a number it already knows. Then you can ask what became of an
order.

**An item in a request is a copy.** Take the item away on your side first, then send it.

## What a call costs

A call is cheap: one tick (50 ms) has room for thousands. These are microseconds (millionths of a
second) for one `call` with a small request, from asking to reading the answer:

| Caller | Native function | Paper function | WebAssembly function |
|---|---|---|---|
| **Native plugin** | 0.35 | 0.9 | 1.9 |
| **Paper plugin** | 0.7 | 1.2 | 2.2 |
| **WebAssembly plugin** | 1.1 | 1.5 | not measured |

- The function only sends the request back. What your function does comes on top.
- 1,000 bytes more in the request and the answer add 0.1 to 0.6 microseconds.
- `call_later` is not faster: its answer comes in a later task. Use it when you must not wait.
- A server whose plugins call no functions of each other pays nothing for this.

Measured on an AMD EPYC 9655P (3 cores for the server) with Java 25 and plugins that had been running
for a while. The native function was a C plugin; right after the start, Paper plugins are slower.

## Tell other plugins that something happened

```rust
// In the shop. The name begins with your plugin's id.
ctx.publish("shop:sold", data!({ "item": "diamond", "count": 3 }))?;

// In another plugin:
load.on_plugin_event("shop:sold", |me, _ctx, e| me.count(&e.get::<String>("item")?))?;
```

Only events that `shop` really published arrive. Your own call does not come back to you as an event:
its answer already says what happened. `publish` answers `true` when a plugin cancelled the event.

## What you can send

`data!` builds a request or an answer: `null`, `true` and `false`, whole numbers (64 bits), numbers
with a fraction, text, bytes, lists and named fields. A field inside a field needs its own `data!`.
A request and an answer hold at most 1 MiB each. Send names and UUIDs, never handles of worlds, items
or entities: they mean nothing in another plugin.

A field that is new in your answer breaks nobody: the others do not read it. A new field in a request
must be optional: `call.get::<Option<i64>>("count")?`.

<details><summary>The format, for plugins without an SDK</summary>

The bytes of a request, an answer and an event are [CBOR](https://www.rfc-editor.org/rfc/rfc8949):

- Allowed: `null`, `false`, `true`, integers from -2^63 to 2^63 - 1, floats, text, bytes, arrays and
  maps whose keys are text. A request or an answer without fields is an empty map.
- Numbers and lengths take the shortest form. Floats are written with 64 bits; readers also accept
  shorter ones. A reader that wants a float accepts an integer.
- Not allowed: tags, `undefined`, indefinite lengths, the same key twice, more than 32 levels.
- Map keys are written in the order of their UTF-8 bytes (`amount` before `to`). Readers accept every
  order.
- A UUID is text with hyphens.

C plugins use `soulshale.interop` of [`soulshale.h`](../crates/soulshale-abi/include/soulshale.h)
directly. Its rules are in [Providers and services](plugins-providers.md#functions-other-plugins-call).

</details>

## Examples

[`examples/shop-api`](../examples/shop-api) offers an open function, a restricted one and one that
answers later. [`examples/shop-client`](../examples/shop-client) calls all three and handles every
error. The [WASM plugin layer](https://github.com/hthoene/soulshale-wasm) has the same for Go, C#, Java
and C.

## For server owners

You only have to do something when a **WebAssembly** plugin wants to use a **restricted** function of
another plugin. Then the console says so, with the command that allows it:

```
/wasm grant my-menu plugins.call.shop
```

It means: `my-menu` may call the restricted functions of `shop`. It works at once, and it stays after a
restart. Ask yourself before you allow it:

- **Do you know why it needs this?** A shop menu that wants to use your shop makes sense. A plugin for
  colourful chat that wants to use your economy does not.
- **Do you trust it with that?** With the right for an economy plugin it can give and take money.

The right counts only for this one plugin (`shop`), not for others. `/wasm info my-menu` shows what a
plugin may do. To take a right back, see
[Permissions](https://github.com/hthoene/soulshale-wasm/blob/main/docs/wasm-plugins.md#permissions).

Open functions need no approval: their author decided that everyone may use them. Native and Paper
plugins need none either. They have no sandbox and can do everything anyway, so install only those you
trust.
