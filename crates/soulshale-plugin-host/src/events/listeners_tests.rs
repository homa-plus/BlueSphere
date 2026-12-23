//! Who listens to the events plugins define: `events.has_handlers` and `HANDLERS_CHANGED`.

#![allow(clippy::expect_used, reason = "a test: a failed step fails it")]

use std::sync::Arc;

use soulshale_abi::events::{HandlersEvent, SubscribeSpec, event};
use soulshale_abi::{Ctx, EventHeader, Status, priority, size_of, status};

use crate::api::events::EventsHost as _;
use crate::api::route::tests::plugin_named;
use crate::children::tests::Hosted;
use crate::lockcheck::CheckedMutex;
use crate::{NoWorlds, Plugin, Settings};

/// What one plugin heard: `<event> <whether somebody listens>`.
type Heard = CheckedMutex<Vec<String>>;

#[allow(
    clippy::cast_ptr_alignment,
    reason = "the header is the start of a whole record of the kind"
)]
extern "C" fn note(user: *mut std::ffi::c_void, _: Ctx, header: *mut EventHeader) -> Status {
    // SAFETY: the test keeps the list, and the host lends the record of the kind with its name
    // for the call.
    let (heard, handled, name) = unsafe {
        let e = &*header.cast::<HandlersEvent>();
        (&*user.cast::<Heard>(), e.handled, e.name.to_str())
    };
    let mut heard = heard.lock().expect("no panic");
    heard.push(format!("{} {}", name.unwrap_or("?"), handled != 0));
    status::OK
}

extern "C" fn ignore(_: *mut std::ffi::c_void, _: Ctx, _: *mut EventHeader) -> Status {
    status::OK
}

struct Test {
    hosted: Hosted,
    tick: u64,
}

impl Test {
    fn subscribe(&self, plugin: &Arc<Plugin>, kind: u32, heard: Option<&Heard>) -> u64 {
        let user = heard.map_or(std::ptr::null(), std::ptr::from_ref);
        let spec = SubscribeSpec {
            size: size_of::<SubscribeSpec>(),
            kind,
            priority: priority::NORMAL,
            flags: 0,
            run: if heard.is_some() { note } else { ignore },
            drop: None,
            user: user.cast_mut().cast(),
        };
        let added = self.hosted.call(plugin).subscribe(&spec);
        added.map_err(|e| e.code).expect("the handler is added")
    }

    fn arm(&self, plugin: &Arc<Plugin>, handler: u64, armed: bool) {
        assert!(self.hosted.call(plugin).set_armed(handler, armed).is_ok());
    }

    fn kind(&self, plugin: &Arc<Plugin>, name: &str) -> u32 {
        let kind = self.hosted.call(plugin).kind_of(name);
        kind.map_err(|e| e.code).expect("a kind")
    }

    fn asks(&self, plugin: &Arc<Plugin>, kind: u32) -> Result<bool, Status> {
        let answer = self.hosted.call(plugin).has_handlers(kind);
        answer.map_err(|e| e.code)
    }

    /// What `heard` got in the next tick.
    fn tick(&mut self, heard: &Heard) -> Vec<String> {
        self.tick += 1;
        self.hosted.host.run_global_tasks(self.tick, &mut NoWorlds);
        std::mem::take(&mut heard.lock().expect("no panic"))
    }
}

const NONE: [&str; 0] = [];

#[test]
fn a_plugin_hears_who_listens_to_its_events() {
    let hosted = Hosted::with("listeners", Settings::default());
    let guard = plugin_named(&hosted.host, "guard", None);
    let shop = plugin_named(&hosted.host, "shop", None);
    let warps = plugin_named(&hosted.host, "warps", None);
    let mut test = Test { hosted, tick: 0 };
    let heard = Heard::default();
    // `shop` asks for the kind first and listens before `guard` knows it.
    let enter = test.kind(&shop, "guard:enter");
    let first = test.subscribe(&shop, enter, None);
    assert_eq!(test.kind(&guard, "guard:enter"), enter);
    test.subscribe(&guard, event::HANDLERS_CHANGED, Some(&heard));
    assert_eq!(test.asks(&guard, enter), Ok(true));
    assert_eq!(test.asks(&shop, enter), Ok(false), "only its own handler");
    assert_eq!(test.tick(&heard), ["guard:enter true"]);
    assert_eq!(test.tick(&heard), NONE);

    // The first and the last armed handler count, those between do not.
    let second = test.subscribe(&warps, enter, None);
    test.arm(&shop, first, false);
    assert_eq!(test.tick(&heard), NONE);
    test.arm(&warps, second, false);
    assert_eq!(test.asks(&guard, enter), Ok(false));
    assert_eq!(test.tick(&heard), ["guard:enter false"]);
    // Within one tick: nothing to tell.
    test.arm(&shop, first, true);
    test.arm(&shop, first, false);
    assert_eq!(test.tick(&heard), NONE);
    test.arm(&shop, first, true);
    assert_eq!(test.tick(&heard), ["guard:enter true"]);

    // Its own handlers do not count.
    let own = test.subscribe(&guard, enter, None);
    assert_eq!(test.tick(&heard), NONE);
    assert_eq!(test.asks(&shop, enter), Ok(true));
    // A plugin that goes takes its handlers along.
    test.hosted.host.inner.forget(shop.local);
    assert_eq!(test.asks(&guard, enter), Ok(false));
    assert_eq!(test.tick(&heard), ["guard:enter false"]);
    assert!(test.hosted.call(&guard).unsubscribe(own).is_ok());
    assert_eq!(test.tick(&heard), NONE);

    let invalid = Err(status::INVALID_ARGUMENT);
    assert_eq!(test.asks(&guard, event::PLAYER_JOIN), invalid);
    assert_eq!(test.asks(&guard, enter + 1), invalid);
}

#[test]
fn a_sandboxed_plugin_hears_only_of_its_own_events() {
    let hosted = Hosted::with("sandboxed-listeners", Settings::default());
    let guest = hosted.child("shop");
    let native = plugin_named(&hosted.host, "guard", None);
    let mut test = Test { hosted, tick: 0 };
    let heard = Heard::default();
    test.subscribe(&guest, event::HANDLERS_CHANGED, Some(&heard));
    let own = test.kind(&guest, "shop:sale");
    let foreign = ["guard:enter", "shopping:sale", "shop"].map(|name| test.kind(&guest, name));
    test.subscribe(&native, own, None);
    for kind in foreign {
        test.subscribe(&native, kind, None);
        assert_eq!(test.asks(&guest, kind), Err(status::DENIED));
    }
    assert_eq!(test.asks(&guest, own), Ok(true));
    assert_eq!(test.tick(&heard), ["shop:sale true"]);
}
