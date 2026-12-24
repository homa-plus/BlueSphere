//! Event handlers that wait for threads of their plugin ([`crate::context::open_event`]).

use std::ffi::c_void;
use std::time::{Duration, Instant};

use soulshale_abi::events::{SubscribeSpec, event};
use soulshale_abi::{Ctx, EventHeader, Status, priority, size_of};

use super::*;
use crate::GameEvent;
use crate::api::events::EventsHost as _;

/// A plugin's lock and what its handler saw, as a Java plugin's monitor.
#[derive(Default)]
struct Shared {
    /// The plugin's thread holds the lock.
    locked: AtomicBool,
    /// The handler waits for the lock.
    waits: AtomicBool,
    /// The handler got it.
    entered: AtomicBool,
}

extern "C" fn enter_lock(user: *mut c_void, _: Ctx, _: *mut EventHeader) -> Status {
    // SAFETY: the test keeps the state while the handler is subscribed.
    let shared = unsafe { &*user.cast::<Shared>() };
    shared.waits.store(true, Ordering::Release);
    let start = Instant::now();
    while shared.locked.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(20) {
        std::thread::yield_now();
    }
    let entered = !shared.locked.load(Ordering::Acquire);
    shared.entered.store(entered, Ordering::Release);
    status::OK
}

/// A handler inside a step waits for a lock whose holder, a thread of the plugin, reads the
/// handler's world (LevelledMobs in the spawn event): the thread takes the step's view for its
/// read and gives the lock back, so the event goes on, as on Paper.
#[test]
fn an_event_handler_waiting_for_a_lock_lends_its_step_to_the_holder() {
    let mut server = Server::default();
    server.slots.push((OTHER.index, Slot::new("other")));
    let (host, plugin, _server) = host_with(server);
    let shared = Shared {
        locked: AtomicBool::new(true),
        ..Shared::default()
    };
    let spec = SubscribeSpec {
        size: size_of::<SubscribeSpec>(),
        kind: event::ENTITY_SPAWN,
        priority: priority::NORMAL,
        flags: 0,
        run: enter_lock,
        drop: None,
        user: std::ptr::from_ref(&shared).cast_mut().cast(),
    };
    let api = crate::api::HostCall {
        inner: &host.inner,
        plugin: &plugin,
    };
    assert!(api.subscribe(&spec).is_ok());
    let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
    let mut world = Turn::step(OTHER, &behind);
    std::thread::scope(|scope| {
        let holder = scope.spawn(|| {
            crate::context::thread_ctx(&plugin);
            while !shared.waits.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            let mut ctx = CallCtx::thread(&plugin);
            let read = read_on_owner(&mut ctx, &player_in(OTHER.index), |_| Ok(()));
            shared.locked.store(false, Ordering::Release);
            read
        });
        while !plugin.threads.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        let mut spawn = GameEvent {
            kind: event::ENTITY_SPAWN,
            world: OTHER.index,
            ..GameEvent::default()
        };
        assert!(host.game_event(Some(&mut world), &mut spawn));
        assert!(shared.entered.load(Ordering::Acquire), "the handler hung");
        assert!(matches!(holder.join().expect("holder"), Ok(())));
    });
}
