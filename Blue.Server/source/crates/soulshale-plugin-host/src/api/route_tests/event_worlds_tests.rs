//! Event handlers that wait for threads of their plugin ([`crate::context::open_event`]): what
//! those threads get of the handler's world meanwhile.

use std::cell::RefCell;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use soulshale_abi::events::{SubscribeSpec, event};
use soulshale_abi::{Ctx, EventHeader, Status, priority, size_of};

use super::*;
use crate::GameEvent;
use crate::api::events::EventsHost as _;

/// How long a handler waits for its plugin's thread: longer when the thread should end within
/// the event, short when it has to wait for the step's end.
const ENDS: Duration = Duration::from_secs(20);
const WAITS: Duration = Duration::from_millis(200);

/// A mob that is in no world.
const GONE: u128 = 0x77;

/// The world of a step that fires an event.
struct Stepping<'a> {
    behind: &'a WriteBehind,
    /// It is whole, as a join handler's: it keeps writes only for other threads.
    joins: bool,
    /// The step has the entities out of the world.
    out: bool,
    whole: bool,
}

impl Owned for Stepping<'_> {
    fn handle(&self) -> WorldHandle {
        OTHER
    }

    fn owns(&self, subject: &Subject) -> bool {
        match *subject {
            Subject::World(w) | Subject::Block(w, _) => w.index == OTHER.index,
            _ => is_player_in(subject, OTHER.index) && !self.out,
        }
    }

    fn may_lack(&self, _: &Subject) -> bool {
        self.out
    }

    fn missing_write(&self) -> Error {
        Error::wrong_owner()
    }

    fn write_behind(&self) -> Option<&WriteBehind> {
        let keeps = !self.whole && (!self.joins || soulshale_handover::in_event_world());
        keeps.then_some(self.behind)
    }
}

no_functions!(Stepping<'_>);

/// A plugin's lock, as a Java plugin's monitor, that its thread holds during an event.
struct Shared {
    limit: Duration,
    /// The plugin's thread holds the lock.
    locked: AtomicBool,
    /// The handler waits for the lock.
    waits: AtomicBool,
    /// The handler got it.
    entered: AtomicBool,
}

thread_local! {
    /// The lock of the test on this thread, which fires the event.
    static LOCK: RefCell<Option<Arc<Shared>>> = const { RefCell::new(None) };
}

extern "C" fn enter_lock(_: *mut c_void, _: Ctx, _: *mut EventHeader) -> Status {
    let Some(shared) = LOCK.with_borrow(Clone::clone) else {
        return status::NOT_FOUND;
    };
    shared.waits.store(true, Ordering::Release);
    let start = Instant::now();
    while shared.locked.load(Ordering::Acquire) && start.elapsed() < shared.limit {
        std::thread::yield_now();
    }
    let entered = !shared.locked.load(Ordering::Acquire);
    shared.entered.store(entered, Ordering::Release);
    status::OK
}

/// Where an event is fired.
#[derive(Clone, Copy, PartialEq)]
enum Fired {
    /// By the game.
    ByTheGame,
    /// By a host call of a plugin's callback (a command that spawns an entity).
    InAHostCall,
}

/// [`during_event_fired`] by the game.
fn during_event<R: Send>(
    world: Stepping<'_>,
    limit: Duration,
    call: impl FnOnce(&mut CallCtx<'_, '_>) -> R + Send,
) -> (R, bool) {
    during_event_fired(Fired::ByTheGame, world, limit, call)
}

/// Fires an event on `world` whose handler waits at most `limit` for the plugin's lock, while
/// the plugin's thread holds it and runs `call`; then the world's owner reaches its next points
/// with the whole world. What `call` gave, and whether it ended within the event.
fn during_event_fired<R: Send>(
    fired: Fired,
    mut world: Stepping<'_>,
    limit: Duration,
    call: impl FnOnce(&mut CallCtx<'_, '_>) -> R + Send,
) -> (R, bool) {
    let mut server = Server::default();
    server.slots.push((OTHER.index, Slot::new("other")));
    let (host, plugin, server) = host_with(server);
    let shared = Arc::new(Shared {
        limit,
        locked: AtomicBool::new(true),
        waits: AtomicBool::new(false),
        entered: AtomicBool::new(false),
    });
    LOCK.set(Some(Arc::clone(&shared)));
    let spec = SubscribeSpec {
        size: size_of::<SubscribeSpec>(),
        kind: event::ENTITY_SPAWN,
        priority: priority::NORMAL,
        flags: 0,
        run: enter_lock,
        drop: None,
        user: std::ptr::null_mut(),
    };
    let api = crate::api::HostCall {
        inner: &host.inner,
        plugin: &plugin,
    };
    assert!(api.subscribe(&spec).is_ok());
    // It hosts plugins, so its worlds open before its first thread asks for one.
    host.inner.set_hosted(plugin.local, Vec::new());
    std::thread::scope(|scope| {
        let holder = scope.spawn(|| {
            while !shared.waits.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            let result = call(&mut CallCtx::thread(&plugin));
            shared.locked.store(false, Ordering::Release);
            result
        });
        let mut spawn = GameEvent {
            kind: event::ENTITY_SPAWN,
            world: OTHER.index,
            ..GameEvent::default()
        };
        let host_call = (fired == Fired::InAHostCall).then(soulshale_handover::back);
        assert!(host.game_event(Some(&mut world), &mut spawn));
        drop(host_call);
        world.whole = true;
        world.out = false;
        while shared.locked.load(Ordering::Acquire) {
            server.slot(OTHER).serve(&mut world, true);
            std::thread::yield_now();
        }
        let result = holder.join().expect("the plugin's thread");
        (result, shared.entered.load(Ordering::Acquire))
    })
}

fn queue() -> WriteBehind {
    WriteBehind::new(Arc::new(AtomicBool::new(false)))
}

fn step(behind: &WriteBehind, out: bool) -> Stepping<'_> {
    Stepping {
        behind,
        joins: false,
        out,
        whole: false,
    }
}

/// A handler waits for a lock whose holder, a thread of the plugin, reads the handler's world
/// (`LevelledMobs` in the spawn event): the thread reads in the step's view and gives the lock
/// back, so the event goes on, as on Paper. A mob that is gone is not found at once either.
#[test]
fn an_event_handler_waiting_for_a_lock_lends_its_step_to_the_holder() {
    let behind = queue();
    let (read, ended) = during_event(step(&behind, false), ENDS, |ctx| {
        read_on_owner(ctx, &player_in(OTHER.index), |_| Ok(()))
    });
    assert!(read.is_ok() && ended, "{read:?}, ended {ended}");
    let gone = Subject::Entity(abi::Uuid::from_u128(GONE));
    let (read, ended) = during_event(step(&behind, false), ENDS, |ctx| {
        read_on_owner(ctx, &gone, |_| Ok(())).map_err(|e| e.code)
    });
    assert_eq!((read, ended), (Err(status::NOT_FOUND), true));
}

/// While the step has the entities out of the world, no living entity is not found: a player
/// answers as its last tick left it, what that does not have waits for the end of the step.
#[test]
fn an_entity_the_step_has_out_of_the_world_is_still_found() {
    let behind = queue();
    let (seen, ended) = during_event(step(&behind, true), ENDS, |ctx| {
        let mut seen = 0;
        let read = read_on_owner(ctx, &player_in(OTHER.index), |w| {
            seen = w.handle().generation;
            Ok(())
        });
        read.map(|()| seen).map_err(|e| e.code)
    });
    assert_eq!((seen, ended), (Ok(PUBLISHED), true));
    let (read, ended) = during_event(step(&behind, true), WAITS, |ctx| {
        read_on_owner(ctx, &player_in(OTHER.index), |w| {
            if w.handle().generation == PUBLISHED {
                return Err(Error::unsupported());
            }
            Ok(())
        })
        .map_err(|e| e.code)
    });
    assert_eq!((read, ended), (Ok(()), false), "it waits for the world");
}

/// A thread that writes into the world of a running event leaves the write in the world's
/// queue, also one the step's view could make at once: its events could wait for a lock the
/// handler holds. A write that has no queue waits for the owner.
#[test]
fn a_write_into_the_world_of_an_event_is_queued() {
    let block = Subject::Block(OTHER, abi::BlockPos { x: 1, y: 2, z: 3 });
    let behind = queue();
    let made = AtomicBool::new(false);
    let (write, ended) = during_event(step(&behind, false), ENDS, |ctx| {
        on_owner_or_queue(
            ctx,
            &block,
            |_| {
                made.store(true, Ordering::Release);
                Ok(())
            },
            queue_nothing,
        )
        .map_err(|e| e.code)
    });
    assert_eq!((write, ended), (Ok(()), true));
    assert!(behind.is_pending() && !made.load(Ordering::Acquire));
    let behind = queue();
    let (whole, ended) = during_event(step(&behind, false), WAITS, |ctx| {
        on_owner(ctx, &block, |w| Ok(w.write_behind().is_none())).map_err(|e| e.code)
    });
    assert_eq!((whole, ended), (Ok(true), false));
}

/// The handler of an event that a host call of its plugin fires lends the step too.
#[test]
fn a_handler_inside_a_host_call_lends_its_step() {
    let behind = queue();
    let (read, ended) = during_event_fired(Fired::InAHostCall, step(&behind, false), ENDS, |ctx| {
        read_on_owner(ctx, &player_in(OTHER.index), |_| Ok(()))
    });
    assert!(read.is_ok() && ended, "{read:?}, ended {ended}");
}

/// A join handler's world is whole and makes its own writes at once; a write of the thread it
/// waits for is queued there too.
#[test]
fn a_write_into_the_world_of_a_join_handler_is_queued() {
    let block = Subject::Block(OTHER, abi::BlockPos { x: 1, y: 2, z: 3 });
    let behind = queue();
    let mut world = step(&behind, false);
    world.joins = true;
    let (write, ended) = during_event(world, ENDS, |ctx| {
        on_owner_or_queue(ctx, &block, |_| Ok(()), queue_nothing).map_err(|e| e.code)
    });
    assert_eq!((write, ended), (Ok(()), true));
    assert!(behind.is_pending());
}
