//! Plugins that call each other in a circle: a call ends with `BUSY` instead of waiting for
//! itself, and nothing hangs. Circles over the threads of worlds: `interop_world_tests.rs`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Barrier, mpsc};

use soulshale_abi::interop::{call_flag, interop_status};
use soulshale_abi::status;

use super::*;
use crate::api::events::EventsHost as _;

const NAMES: [&str; 3] = ["first", "second", "third"];
const ROUNDS: usize = if cfg!(miri) { 2 } else { 50 };

/// Each plugin's function calls the next one's, the last one the first one's, on one thread.
#[test]
fn a_circle_on_one_thread_ends_busy_unless_the_function_nests() {
    for locked in [true, false] {
        for n in [2, 3] {
            for flags in [0, NESTED] {
                let host = running();
                let plugins: Vec<_> = NAMES[..n]
                    .iter()
                    .map(|id| plugin_named(&host, id, locked.then(SerialLock::default)))
                    .collect();
                let runs = Arc::new(AtomicU32::new(0));
                for (i, plugin) in plugins.iter().enumerate() {
                    let (runs, own, next) =
                        (Arc::clone(&runs), weak(&host, plugin), NAMES[(i + 1) % n]);
                    offer_run(&host, plugin, flags, move |ctx, _| {
                        if runs.fetch_add(1, Ordering::Relaxed) as usize == n {
                            return ok(b"around");
                        }
                        let (host, plugin) = own();
                        let next = find(&host, next, "run").expect("it is there");
                        match call(&host, &plugin, ctx, next) {
                            Ok(answer) => (status::OK, answer),
                            Err(code) => (code, Vec::new()),
                        }
                    });
                }
                let first = find(&host, NAMES[0], "run").expect("it is there");
                let gui = serialized(&host, "gui");
                let answer = call(&host, &gui, NO_CTX, first);
                let runs = runs.load(Ordering::Relaxed) as usize;
                if flags == NESTED {
                    assert_eq!((answer, runs), (Ok(b"around".to_vec()), n + 1));
                } else {
                    assert_eq!((answer, runs), (Err(interop_status::BUSY), n));
                }
            }
        }
    }
}

/// Serialized plugins on threads of their own, each in a callback that calls the next one: the
/// circle ends with one call that is busy without having run, and all the others run. Functions
/// that nest all run.
#[test]
fn a_circle_over_threads_ends_and_every_answer_tells_whether_it_ran() {
    for n in [2, 3] {
        for flags in [0, NESTED] {
            for _ in 0..ROUNDS {
                let host = running();
                let plugins: Vec<_> = NAMES[..n].iter().map(|id| serialized(&host, id)).collect();
                let ran = Arc::new(AtomicU32::new(0));
                let numbers: Vec<u64> = plugins
                    .iter()
                    .map(|plugin| {
                        let ran = Arc::clone(&ran);
                        offer_run(&host, plugin, flags, move |_, _| {
                            ran.fetch_add(1, Ordering::Relaxed);
                            ok(b"")
                        })
                    })
                    .collect();
                let (inside, answered) = (Barrier::new(n), AtomicU32::new(0));
                std::thread::scope(|scope| {
                    for (i, plugin) in plugins.iter().enumerate() {
                        let (host, inside, answered) = (&host, &inside, &answered);
                        let next = numbers[(i + 1) % n];
                        scope.spawn(move || {
                            let ended = plugin.call("a handler", || {
                                inside.wait();
                                match call(host, plugin, NO_CTX, next) {
                                    Ok(_) => {
                                        answered.fetch_add(1, Ordering::Relaxed);
                                    }
                                    Err(code) => assert_eq!(code, interop_status::BUSY),
                                }
                                status::OK
                            });
                            assert_eq!(ended, status::OK);
                        });
                    }
                });
                let (ran, answered) = (ran.load(Ordering::Relaxed), answered.into_inner());
                assert_eq!(ran, answered, "a call that ended busy did not run");
                if flags == NESTED {
                    assert_eq!(ran as usize, n);
                } else {
                    assert_eq!(ran as usize, n - 1, "one call makes way for the others");
                }
            }
        }
    }
}

/// A call to a plugin that is only at work waits for it.
#[test]
fn a_call_waits_for_a_provider_at_work() {
    let host = running();
    let (shop, gui) = (serialized(&host, "shop"), serialized(&host, "gui"));
    let number = offer_run(&host, &shop, 0, |_, _| ok(b"done"));
    let inside = Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            shop.call("a handler", || {
                inside.wait();
                soulshale_platform::thread::sleep(soulshale_platform::time::Duration::from_millis(
                    5,
                ));
                status::OK
            })
        });
        inside.wait();
        assert_eq!(call(&host, &gui, NO_CTX, number), Ok(b"done".to_vec()));
    });
}

/// The main thread is in a serialized plugin (a layer that hosts others) and waits for a thread
/// of that plugin where the host does not see it. The thread calls a concurrent plugin, whose
/// function calls the layer's or publishes an event the layer hears: this waits for the main
/// thread. With `NO_WAIT` it ends busy, else only once the main thread gives up. Whatever the
/// answer says happened, happened once.
#[test]
fn a_thread_the_lock_holder_waits_for_is_refused_when_it_must_not_wait() {
    for (publishes, flags) in [(false, 0), (false, NESTED), (true, 0)] {
        for asks in [call_flag::NO_WAIT, 0] {
            let host = running();
            let layer = serialized(&host, "layer");
            let bridge = plugin_named(&host, "bridge", None);
            let ran = Arc::new(AtomicU32::new(0));
            let inner = {
                let ran = Arc::clone(&ran);
                offer_run(&host, &layer, flags, move |_, _| {
                    ran.fetch_add(1, Ordering::Relaxed);
                    ok(b"")
                })
            };
            let kind = on(&host, &layer).kind_of("bridge:sold").expect("a kind");
            let heard = events::listen(&host, &layer, kind, 0);
            let told = Arc::new(AtomicU32::new(u32::MAX));
            let outer = {
                let (own, told) = (weak(&host, &bridge), Arc::clone(&told));
                offer_run(&host, &bridge, 0, move |ctx, seen| {
                    told.store(seen.flags, Ordering::Relaxed);
                    let (host, bridge) = own();
                    // It passes no flag: it knows nothing of the thread that waits.
                    let ended = if publishes {
                        let published = on(&host, &bridge).publish(ctx, 0, kind, b"");
                        published.map(drop).map_err(|e| e.code)
                    } else {
                        call(&host, &bridge, ctx, inner).map(drop)
                    };
                    (ended.err().unwrap_or(status::OK), Vec::new())
                })
            };
            let ask = || {
                let who = (&layer, 0);
                call_with(&host, who, NO_CTX, (outer, asks), b"").map_err(|(code, _)| code)
            };
            let happened = || taken(&heard).len() + ran.swap(0, Ordering::Relaxed) as usize;
            let (send, answers) = mpsc::channel();
            std::thread::scope(|scope| {
                layer.call("a command", || {
                    scope.spawn(|| send.send(ask()).expect("it is awaited"));
                    if asks == 0 {
                        let wait = soulshale_platform::time::Duration::from_millis(50);
                        assert!(
                            answers.recv_timeout(wait).is_err(),
                            "it waits for this thread"
                        );
                    } else {
                        assert_eq!(answers.recv(), Ok(Err(interop_status::BUSY)));
                    }
                    assert_eq!(happened(), 0);
                    status::OK
                });
                if asks == 0 {
                    assert_eq!(answers.recv(), Ok(Ok(Vec::new())));
                    assert_eq!(happened(), 1);
                }
            });
            assert_eq!(told.load(Ordering::Relaxed), asks);
            // Nobody holds the lock now, and nothing of the flag stays on the thread.
            assert_eq!((ask(), happened()), (Ok(Vec::new()), 1));
            assert!(!crate::no_wait::active());
        }
    }
}

/// A plugin built against interop 1.0 has no flags in its request.
#[test]
fn a_request_without_flags_waits() {
    let host = running();
    let (shop, gui) = (serialized(&host, "shop"), serialized(&host, "gui"));
    let request = CallRequest {
        size: u32::try_from(std::mem::offset_of!(CallRequest, flags)).expect("small"),
        identity: 0,
        function: offer_run(&host, &shop, 0, |_, seen| {
            (status::OK, vec![seen.flags as u8])
        }),
        data: Bytes::new(b""),
        flags: call_flag::NO_WAIT,
    };
    assert_eq!(on(&host, &gui).call(NO_CTX, &request).ok(), Some(vec![0]));
}
