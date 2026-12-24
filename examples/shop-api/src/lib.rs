//! Functions for other plugins: this one keeps prices. Native, WebAssembly and Paper plugins can
//! ask for them; `examples/shop-client` does. `/setprice <item> <price>` sets a price by hand.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use soulshale_plugin::{data, prelude::*};

struct Shop {
    prices: BTreeMap<String, f64>,
    /// The last changes: the item, its new price and the plugin that set it.
    changes: Vec<(String, f64, String)>,
}

impl Shop {
    fn set(&mut self, ctx: &Ctx<'_>, item: String, price: f64, by: &str) -> Result<()> {
        self.prices.insert(item.clone(), price);
        self.changes.push((item.clone(), price, by.to_owned()));
        // Tells every plugin that listens.
        ctx.publish("shop-api:changed", data!({ "item": item, "price": price }))?;
        Ok(())
    }
}

impl Plugin for Shop {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        // Each function is open or restricted. It does not compile without one of the two.
        load.offer("shop-api", (1, 0))
            // Open: everyone may know a price.
            .open("price", |shop, _ctx, call| {
                let item: String = call.get("item")?;
                // An unknown item is no error: the answer says so.
                Ok(data!({ "price": shop.prices.get(&item).copied() }))
            })
            // Restricted: it changes the shop for everyone. A WebAssembly plugin needs
            // `/wasm grant <plugin> plugins.call.shop-api` for it.
            .restricted("set_price", |shop, ctx, call| {
                // First read and check everything, then change something.
                let item: String = call.get("item")?;
                let price: f64 = call.get("price")?;
                if !(price.is_finite() && price >= 0.0) {
                    return Ok(data!({ "set": false }));
                }
                shop.set(ctx, item, price, call.caller())?;
                Ok(data!({ "set": true }))
            })
            // Answers later. A real shop would ask its database in `scheduler::run_async` and send
            // the answer from there. Restricted, because it tells which plugins this server has.
            .restricted_later("changes", |shop, _ctx, _call, answer| {
                let changes = shop
                    .changes
                    .iter()
                    .map(|(item, price, by)| data!({ "item": item, "price": *price, "by": by }));
                answer.send(Ok(data!({ "changes": changes.collect::<Vec<_>>() })))
            })
            .register()?;
        load.command(
            Command::literal("setprice").requires_level(2).then(
                Command::<Self>::argument("item", ArgType::Word).then(
                    Command::<Self>::argument(
                        "price",
                        ArgType::Double {
                            min: Some(0.0),
                            max: None,
                        },
                    )
                    .executes(|shop, ctx, inv| {
                        let item = inv.string("item").unwrap_or_default().to_owned();
                        shop.set(
                            ctx,
                            item,
                            inv.float("price").unwrap_or_default(),
                            "a command",
                        )?;
                        Ok(1)
                    }),
                ),
            ),
        )?;
        Ok(Shop {
            prices: BTreeMap::from([("diamond".to_owned(), 12.5)]),
            changes: Vec::new(),
        })
    }
}

soulshale_plugin::export_plugin!(Shop);
