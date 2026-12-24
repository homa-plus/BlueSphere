//! Calls functions of another plugin (`examples/shop-api`): `/price <item>` asks for a price,
//! `/price <item> <price>` sets it, `/pricelog` asks for the last changes and gets them later.

#![forbid(unsafe_code)]

use soulshale_plugin::calls::{Data, PluginApi};
use soulshale_plugin::{ErrorCode, data, info, prelude::*};

/// Found at the first call, and found again after `shop-api` was reloaded.
static SHOP: PluginApi = PluginApi::new("shop-api", (1, 0));

struct Client;

/// What to tell the player about a failed call.
fn explain(e: &Error) -> &'static str {
    match e.code() {
        ErrorCode::NotFound | ErrorCode::Disabled => "The shop is closed.",
        // The console shows the command that allows it.
        ErrorCode::Denied => "This server does not allow that.",
        ErrorCode::Busy => "The shop is busy, try again.",
        // It may have happened: never call again by yourself.
        ErrorCode::Unclear => "Something went wrong. Look at the price before you try again.",
        _ => "The shop could not do that.",
    }
}

impl Plugin for Client {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        load.command(
            Command::literal("price").then(
                Command::<Self>::argument("item", ArgType::Word)
                    .executes(|_, ctx, inv| {
                        let item = inv.string("item").unwrap_or_default();
                        let answer = SHOP.call(ctx, "price", data!({ "item": item }));
                        let (result, text) = match answer.and_then(|a| a.get("price")) {
                            Ok(Some(price)) => {
                                (1, format!("{item} costs {}.", f64::to_string(&price)))
                            }
                            Ok(None) => (0, format!("The shop has no {item}.")),
                            Err(e) => (0, explain(&e).to_owned()),
                        };
                        inv.reply(&Text::plain(text))?;
                        Ok(result)
                    })
                    .then(
                        Command::<Self>::argument(
                            "price",
                            ArgType::Double {
                                min: Some(0.0),
                                max: None,
                            },
                        )
                        .requires_level(2)
                        .executes(|_, ctx, inv| {
                            let item = inv.string("item").unwrap_or_default();
                            let price = inv.float("price").unwrap_or_default();
                            let request = data!({ "item": item, "price": price });
                            let answer = SHOP.call(ctx, "set_price", request);
                            let (result, text) = match answer.and_then(|a| a.get("set")) {
                                Ok(true) => (1, "The price is set."),
                                Ok(false) => (0, "The shop does not take that price."),
                                Err(e) => (0, explain(&e)),
                            };
                            inv.reply(&Text::plain(text))?;
                            Ok(result)
                        }),
                    ),
            ),
        )?;
        load.command(
            Command::<Self>::literal("pricelog")
                .requires_level(2)
                .executes(|_, _ctx, _inv| {
                    // Nobody waits: the answer comes to the closure.
                    SHOP.call_later(Owner::Global, "changes", data!({}), |_ctx, answer| {
                        for change in answer?.get::<Vec<Data>>("changes")? {
                            let (item, price) =
                                (change.get::<String>("item")?, change.get::<f64>("price")?);
                            info!("{item}: {price}, set by {}", change.get::<String>("by")?);
                        }
                        Ok(())
                    })?;
                    Ok(1)
                }),
        )?;
        load.on_plugin_event("shop-api:changed", |_, _ctx, e| {
            info!(
                "{} costs {} now",
                e.get::<String>("item")?,
                e.get::<f64>("price")?
            );
            Ok(())
        })?;
        Ok(Client)
    }
}

soulshale_plugin::export_plugin!(Client);
