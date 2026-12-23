//! Offering, finding, answering, the limits, and providers that go away or fail.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Barrier};

use soulshale_abi::hosting::child_state;
use soulshale_abi::interop::{ApiInfo, interop_limits, interop_status, plugin_kind};
use soulshale_abi::{limits, status};

use super::*;
use crate::api::hosting::HostingHost as _;

#[test]
fn a_function_gets_the_request_and_learns_who_calls_from_the_host() {
    let host = running();
    let shop = plugin_named(&host, "shop", None);
    let gui = plugin_named(&host, "gui", None);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sees = Arc::clone(&seen);
    offer(
        &host,
        &shop,
        &[open("price"), open("buy")],
        move |_, call| {
            sees.lock().expect("the list").push(call.clone());
            match call.function {
                0 => ok(b"12"),
                _ => (status::ERROR, b"sold out".to_vec()),
            }
        },
    );
    let price = find(&host, "shop", "price").expect("it is there");
    let buy = find(&host, "shop", "buy").expect("it is there");
    assert_eq!(
        call_as(&host, (&gui, 0), NO_CTX, price, b"stone"),
        Ok(b"12".to_vec())
    );
    assert_eq!(
        call_as(&host, (&gui, 0), NO_CTX, buy, b""),
        Err((status::ERROR, "sold out".to_owned()))
    );
    let first = Seen {
        caller: "gui".to_owned(),
        kind: plugin_kind::NATIVE,
        function: 0,
        flags: 0,
        call: 0,
        data: b"stone".to_vec(),
    };
    assert_eq!(taken(&seen)[0], first);
}

#[test]
fn what_is_missing_is_told() {
    let host = running();
    let shop = plugin_named(&host, "shop", None);
    offer(&host, &shop, &[open("price")], |_, _| ok(b""));
    let text = |api, major, minor, function| {
        let missing = host.inner.interop.find(api, major, minor, function);
        let e = missing.expect_err("it is missing");
        assert_eq!(e.code, status::NOT_FOUND);
        e.message().to_owned()
    };
    assert!(text("bank", 1, 0, "price").contains("no plugin offers"));
    assert!(text("shop", 2, 0, "price").contains("as 1.0, not as 2.x"));
    assert!(text("shop", 1, 3, "price").contains("older than 1.3"));
    assert!(text("shop", 1, 0, "sell").contains("no function sell"));
    shop.enabled.store(false, Ordering::Release);
    assert_eq!(find(&host, "shop", "price"), Err(status::DISABLED));
}

#[test]
fn a_plugin_offers_only_under_its_own_id() {
    let host = running();
    let shop = plugin_named(&host, "shop", None);
    let offers = |name: &str| offer_as(&host, (&shop, 0), name, &[open("run")], |_, _| ok(b""));
    for name in ["bank", "shopping", "shop:", "shop:A", "bank:shop", ""] {
        assert_eq!(offers(name), Err(status::INVALID_ARGUMENT), "{name}");
    }
    assert!(offers("shop:orders").is_ok());
}

/// A provider that is replaced while its function runs: the call ends with its answer, the old
/// data is freed after it, and the old number never reaches the new API.
#[test]
fn a_reload_during_a_call_lets_it_finish() {
    let host = running();
    let shop = plugin_named(&host, "shop", None);
    let gui = plugin_named(&host, "gui", None);
    let (inside, go_on) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    let data = Arc::new(());
    let old = offer_run(&host, &shop, 0, {
        let (inside, go_on, data) = (Arc::clone(&inside), Arc::clone(&go_on), Arc::clone(&data));
        move |_, _| {
            inside.wait();
            go_on.wait();
            let _ = &data;
            ok(b"old")
        }
    });
    std::thread::scope(|scope| {
        let calls = scope.spawn(|| call(&host, &gui, NO_CTX, old));
        inside.wait();
        host.inner.drop_interop(shop.local);
        assert_eq!(find(&host, "shop", "run"), Err(status::NOT_FOUND));
        let new = offer_run(&host, &shop, 0, |_, _| ok(b"new"));
        assert_eq!(call(&host, &gui, NO_CTX, new), Ok(b"new".to_vec()));
        assert_eq!(call(&host, &gui, NO_CTX, old), Err(status::NOT_FOUND));
        assert_eq!(Arc::strong_count(&data), 2, "the running call keeps it");
        go_on.wait();
        assert_eq!(calls.join().expect("the call"), Ok(b"old".to_vec()));
    });
    assert_eq!(Arc::strong_count(&data), 1);
    assert_eq!(call(&host, &gui, NO_CTX, old), Err(status::NOT_FOUND));
}

/// A native provider that panics leaves its caller with an unclear outcome, and other plugins'
/// requests cannot turn it off.
#[test]
fn a_provider_that_panics_is_unclear_and_goes_on() {
    let host = running();
    let shop = serialized(&host, "shop");
    let gui = serialized(&host, "gui");
    let calls = Arc::new(AtomicU32::new(0));
    let counts = Arc::clone(&calls);
    let number = offer_run(&host, &shop, 0, move |_, _| {
        match counts.fetch_add(1, Ordering::Relaxed) {
            0 => (status::PANICKED, Vec::new()),
            _ => ok(b"fine"),
        }
    });
    assert_eq!(
        call(&host, &gui, NO_CTX, number),
        Err(interop_status::UNCLEAR)
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1, "it is not called again");
    assert_eq!(call(&host, &gui, NO_CTX, number), Ok(b"fine".to_vec()));
}

#[test]
fn a_child_that_crashes_leaves_nothing_to_call() {
    let hosted = super::access::Sandbox::new("crash");
    let (host, shop) = (&hosted.host, hosted.child("shop"));
    let gui = plugin_named(host, "gui", None);
    let number = offer_run(host, &shop, 0, |_, _| (status::PANICKED, Vec::new()));
    assert_eq!(
        call(host, &gui, NO_CTX, number),
        Err(interop_status::UNCLEAR)
    );
    let crashed = on(host, &hosted.layer).set_child_state(shop.abi_id, child_state::CRASHED);
    assert!(crashed.is_ok());
    assert_eq!(call(host, &gui, NO_CTX, number), Err(status::NOT_FOUND));
}

#[test]
fn requests_answers_and_apis_have_limits() {
    const MAX: usize = interop_limits::MAX_DATA as usize;
    let host = running();
    let shop = plugin_named(&host, "shop", None);
    let gui = plugin_named(&host, "gui", None);
    let number = offer_run(&host, &shop, 0, |_, call| {
        ok(&vec![7; MAX + usize::from(!call.data.is_empty())])
    });
    let answers = |data: &[u8]| {
        let answer = call_as(&host, (&gui, 0), NO_CTX, number, data);
        answer.map(|a| a.len()).map_err(|(code, _)| code)
    };
    assert_eq!(answers(b""), Ok(MAX));
    assert_eq!(answers(b"more"), Err(interop_status::UNCLEAR));
    assert_eq!(answers(&vec![0; MAX + 1]), Err(status::LIMIT));

    let many: Vec<_> = (0..=interop_limits::MAX_FUNCTIONS)
        .map(|_| open("run"))
        .collect();
    let offers = |name: &str, functions: &[_]| {
        offer_as(&host, (&shop, 0), name, functions, |_, _| ok(b"")).map(|_| ())
    };
    assert_eq!(offers("shop:many", &many), Err(status::LIMIT));
    assert_eq!(offers("shop:none", &[]), Err(status::LIMIT));
    let twice = [open("run"), open("run")];
    assert_eq!(offers("shop:twice", &twice), Err(status::INVALID_ARGUMENT));
    for i in 1..interop_limits::MAX_APIS {
        assert_eq!(offers(&format!("shop:{i}"), &[open("run")]), Ok(()));
    }
    assert_eq!(offers("shop:last", &[open("run")]), Err(status::LIMIT));
    assert_eq!(offers("shop:1", &[open("run")]), Ok(()), "it replaces one");
}

#[test]
fn calls_nest_only_so_deep() {
    let host = running();
    let shop = plugin_named(&host, "shop", None);
    let depth = Arc::new(AtomicU32::new(0));
    let (counts, own) = (Arc::clone(&depth), weak(&host, &shop));
    let number = offer_run(&host, &shop, NESTED, move |ctx, _| {
        counts.fetch_add(1, Ordering::Relaxed);
        let (host, shop) = own();
        let number = find(&host, "shop", "run").expect("it is there");
        match call(&host, &shop, ctx, number) {
            Ok(answer) => (status::OK, answer),
            Err(code) => (status::OK, code.to_string().into_bytes()),
        }
    });
    let gui = plugin_named(&host, "gui", None);
    let deepest = status::LIMIT.to_string().into_bytes();
    assert_eq!(call(&host, &gui, NO_CTX, number), Ok(deepest));
    let depth = depth.load(Ordering::Relaxed);
    assert!((2..=limits::MAX_CALL_DEPTH).contains(&depth), "{depth}");
}

#[test]
fn a_plugin_calls_from_enable_on() {
    let host = running();
    let shop = plugin_named(&host, "shop", None);
    let gui = plugin_named(&host, "gui", None);
    let number = offer_run(&host, &shop, 0, |_, _| ok(b""));
    gui.loading.store(true, Ordering::Release);
    assert_eq!(call(&host, &gui, NO_CTX, number), Err(status::WRONG_PHASE));
    gui.loading.store(false, Ordering::Release);
    assert_eq!(call(&host, &gui, NO_CTX, number), Ok(Vec::new()));
    // A context no callback of this thread has.
    let stale = std::ptr::without_provenance_mut(8);
    assert_eq!(call(&host, &gui, stale, number), Err(status::WRONG_PHASE));
}

/// The plugins a plugin hosts offer and call under ids of their own, which nobody else has.
#[test]
fn hosted_plugins_have_identities_of_their_own() {
    let host = running();
    let layer = plugin_named(&host, "layer", None);
    let other = plugin_named(&host, "other", None);
    let shop = on(&host, &layer).open_identity("Shop Plus").expect("free");
    for taken in ["shop_plus", "SHOP PLUS", "other", "layer", ""] {
        let refused = on(&host, &other).open_identity(taken);
        assert_eq!(refused.map_err(|e| e.code), Err(status::INVALID_ARGUMENT));
    }
    assert!(host.inner.is_hosted_id("shop_plus"));
    let functions = [function("run", 0, NESTED)];
    let offered = offer_as(&host, (&layer, shop), "shop_plus", &functions, |_, call| {
        ok(call.caller.as_bytes())
    });
    assert!(offered.is_ok());
    let mut listed = Vec::new();
    let mut list = |api: &ApiInfo| {
        // SAFETY: the strings are valid for the callback.
        let plugin = unsafe { api.plugin.to_str() }.expect("UTF-8").to_owned();
        listed.push((plugin, api.kind));
    };
    assert!(on(&host, &layer).apis(&mut list).is_ok());
    assert_eq!(listed, [("shop_plus".to_owned(), plugin_kind::HOSTED)]);

    let gui = on(&host, &layer).open_identity("Gui").expect("free");
    let number = find(&host, "shop_plus", "run").expect("it is there");
    assert_eq!(
        call_as(&host, (&layer, gui), NO_CTX, number, b""),
        Ok(b"gui".to_vec())
    );
    // Another plugin cannot use the identity.
    let forged = call_as(&host, (&other, gui), NO_CTX, number, b"");
    assert_eq!(forged.map_err(|(code, _)| code), Err(status::NOT_FOUND));
    assert!(on(&host, &other).close_identity(shop).is_err());

    assert!(on(&host, &layer).close_identity(shop).is_ok());
    assert_eq!(call(&host, &other, NO_CTX, number), Err(status::NOT_FOUND));
    assert!(!host.inner.is_hosted_id("shop_plus"));
    host.inner.drop_interop(layer.local);
    assert!(!host.inner.is_hosted_id("gui"));
}
