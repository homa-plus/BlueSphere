//! Calls as a task of the provider: one reply, at most one run, whoever goes away.

use std::sync::atomic::{AtomicU32, Ordering};

use soulshale_abi::interop::{CallReply, ReplySpec, call_flag, interop_limits, interop_status};
use soulshale_abi::status;
use soulshale_platform::time::{Duration, Instant};

use super::super::later::expire_now;
use super::*;

/// The replies a caller got: the call, its status, its bytes and its text.
type Replies = Shared<(u64, Status, Vec<u8>, String)>;

unsafe extern "C" fn replied(user: *mut c_void, _ctx: abi::Ctx, reply: *const CallReply) -> Status {
    // SAFETY: the list `ask` handed over, and the record of the running reply.
    let (list, reply) = unsafe { (&*user.cast::<Replies>(), &*reply) };
    // SAFETY: valid for the reply.
    let (data, error) = unsafe { (reply.data.as_slice(), reply.error.to_str()) };
    list.lock().expect("the list").push((
        reply.call,
        reply.status,
        data.to_vec(),
        error.expect("UTF-8").to_owned(),
    ));
    status::OK
}

unsafe extern "C" fn dropped(user: *mut c_void) {
    // SAFETY: the box of `ask`, handed back once.
    drop(unsafe { Box::from_raw(user.cast::<Replies>()) });
}

struct Game {
    host: PluginHost,
    shop: Arc<Plugin>,
    gui: Arc<Plugin>,
    replies: Replies,
    /// How often the function ran.
    runs: Arc<AtomicU32>,
    number: u64,
}

impl Game {
    /// `shop` offers a function that ends with `result`.
    fn new(result: Status) -> Game {
        let host = running();
        let (shop, gui) = (serialized(&host, "shop"), serialized(&host, "gui"));
        let runs = Arc::new(AtomicU32::new(0));
        let counts = Arc::clone(&runs);
        let number = offer_run(&host, &shop, 0, move |ctx, call| {
            assert!(!ctx.is_null());
            assert_eq!(call.flags, call_flag::LATER);
            counts.fetch_add(1, Ordering::Relaxed);
            (result, call.data.clone())
        });
        Game {
            host,
            shop,
            gui,
            replies: Replies::default(),
            runs,
            number,
        }
    }

    fn ask(&self, data: &[u8]) -> Result<u64, Status> {
        let request = CallRequest {
            size: size_of::<CallRequest>(),
            identity: 0,
            function: self.number,
            data: Bytes::new(data),
            flags: 0,
        };
        let user = Box::into_raw(Box::new(Arc::clone(&self.replies))).cast::<c_void>();
        let reply = ReplySpec {
            size: size_of::<ReplySpec>(),
            owner: abi::Owner {
                kind: owner::GLOBAL,
                world: abi::WorldHandle::NONE,
                pos: abi::BlockPos { x: 0, y: 0, z: 0 },
                entity: abi::Uuid::NIL,
            },
            run: replied,
            drop: Some(dropped),
            user,
        };
        on(&self.host, &self.gui)
            .call_later(&request, &reply)
            .map_err(|e| {
                // SAFETY: a refused call leaves its data to the caller.
                unsafe { dropped(user) };
                e.code
            })
    }

    fn answer(&self, call: u64, data: &[u8]) -> Result<(), Status> {
        let answered = on(&self.host, &self.shop).answer(call, status::OK, data);
        answered.map_err(|e| e.code)
    }

    /// The statuses of the replies that came since the last look.
    fn statuses(&self) -> Vec<Status> {
        taken(&self.replies).into_iter().map(|r| r.1).collect()
    }

    fn runs(&self) -> u32 {
        self.runs.load(Ordering::Relaxed)
    }

    /// Nothing of a call is left.
    fn is_clean(&self) {
        assert_eq!(Arc::strong_count(&self.replies), 1, "the data is freed");
        assert!(!self.host.inner.interop.later.any());
    }
}

fn after_the_time_limit() -> Instant {
    soulshale_platform::time::now()
        + Duration::from_secs(u64::from(interop_limits::TIMEOUT_SECONDS))
}

#[test]
fn a_later_call_is_answered_once() {
    let game = Game::new(status::OK);
    let call = game.ask(b"stone").expect("it is taken");
    assert_eq!(game.runs(), 0, "not on the caller's thread");
    ticks(&game.host, 1);
    let reply = (call, status::OK, b"stone".to_vec(), String::new());
    assert_eq!(taken(&game.replies), [reply]);
    assert_eq!(game.answer(call, b"again"), Err(status::NOT_FOUND));
    expire_now(&game.host.inner, after_the_time_limit());
    ticks(&game.host, 9);
    assert_eq!((game.statuses(), game.runs()), (vec![], 1));
    game.is_clean();
}

#[test]
fn a_function_that_panics_in_a_later_call_is_unclear() {
    let game = Game::new(status::PANICKED);
    assert!(game.ask(b"").is_ok());
    ticks(&game.host, 1);
    assert_eq!(game.statuses(), [interop_status::UNCLEAR]);
    assert_eq!(game.runs(), 1);
    game.is_clean();
}

#[test]
fn a_function_may_answer_after_it_returned() {
    let game = Game::new(interop_status::PENDING);
    let call = game.ask(b"").expect("it is taken");
    assert_eq!(
        game.answer(call, b"early"),
        Err(status::NOT_FOUND),
        "before it was asked"
    );
    ticks(&game.host, 1);
    assert_eq!(game.statuses(), [] as [Status; 0]);
    // Only the provider answers.
    let forged = on(&game.host, &game.gui).answer(call, status::OK, b"");
    assert_eq!(forged.map_err(|e| e.code), Err(status::NOT_FOUND));
    assert_eq!(game.answer(call, b"12"), Ok(()));
    assert_eq!(game.answer(call, b"13"), Err(status::NOT_FOUND));
    ticks(&game.host, 9);
    let reply = (call, status::OK, b"12".to_vec(), String::new());
    assert_eq!(taken(&game.replies), [reply]);
    game.is_clean();
}

/// An immediate call cannot be answered later.
#[test]
fn a_function_that_owes_a_call_at_once_is_unclear() {
    let host = running();
    let (shop, gui) = (serialized(&host, "shop"), serialized(&host, "gui"));
    let number = offer_run(&host, &shop, 0, |_, _| {
        (interop_status::PENDING, Vec::new())
    });
    assert_eq!(
        call(&host, &gui, NO_CTX, number),
        Err(interop_status::UNCLEAR)
    );
}

#[test]
fn a_caller_that_went_away_gets_no_reply() {
    let game = Game::new(interop_status::PENDING);
    let owed = game.ask(b"").expect("it is taken");
    ticks(&game.host, 1);
    assert_eq!(game.runs(), 1);
    assert!(game.ask(b"").is_ok());
    game.host.inner.drop_interop(game.gui.local);
    assert_eq!(game.answer(owed, b"late"), Err(status::NOT_FOUND));
    ticks(&game.host, 9);
    assert_eq!((game.statuses(), game.runs()), (vec![], 1));
    game.is_clean();
}

/// The time limit: a call that did not begin never runs, one that began has an unclear end.
#[test]
fn a_call_that_waits_too_long_is_given_up() {
    let game = Game::new(interop_status::PENDING);
    assert!(game.ask(b"").is_ok());
    expire_now(&game.host.inner, soulshale_platform::time::now());
    ticks(&game.host, 1);
    assert_eq!((game.statuses(), game.runs()), (vec![], 1), "in time");
    let waiting = game.ask(b"").expect("it is taken");
    expire_now(&game.host.inner, after_the_time_limit());
    ticks(&game.host, 9);
    let mut statuses = game.statuses();
    statuses.sort_unstable();
    assert_eq!(statuses, [interop_status::BUSY, interop_status::UNCLEAR]);
    assert_eq!(game.runs(), 1, "the one given up never runs");
    assert_eq!(game.answer(waiting, b""), Err(status::NOT_FOUND));
    game.is_clean();
}

#[test]
fn a_provider_that_goes_away_ends_its_calls() {
    let game = Game::new(interop_status::PENDING);
    assert!(game.ask(b"").is_ok());
    ticks(&game.host, 1);
    assert!(game.ask(b"").is_ok());
    game.host.inner.drop_interop(game.shop.local);
    ticks(&game.host, 9);
    let mut statuses = game.statuses();
    statuses.sort_unstable();
    assert_eq!(statuses, [status::DISABLED, interop_status::UNCLEAR]);
    assert_eq!(game.runs(), 1);
    game.is_clean();
}

#[test]
fn a_caller_has_only_so_many_calls_open() {
    let game = Game::new(status::OK);
    let mib = vec![0; interop_limits::MAX_DATA as usize];
    for _ in 0..interop_limits::MAX_PENDING_BYTES / interop_limits::MAX_DATA {
        assert!(game.ask(&mib).is_ok());
    }
    assert_eq!(game.ask(b"more"), Err(status::LIMIT));
    ticks(&game.host, 1);
    assert!(game.statuses().iter().all(|s| *s == status::OK));
    game.is_clean();
    if cfg!(miri) {
        return;
    }
    for _ in 0..interop_limits::MAX_PENDING {
        assert!(game.ask(b"").is_ok());
    }
    assert_eq!(game.ask(b""), Err(status::LIMIT));
    ticks(&game.host, 9);
    assert_eq!(game.statuses().len(), interop_limits::MAX_PENDING as usize);
    game.is_clean();
}
