//! Plugins that call each other in a circle: a call ends with `BUSY` instead of waiting for
//! itself, and nothing hangs. Circles over the threads of worlds: `interop_world_tests.rs`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Barrier};

use soulshale_abi::interop::interop_status;
use soulshale_abi::status;

use super::*;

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
/// call that closes the circle ends busy without having run, and so may the others that are in
/// it at that moment. Functions that nest all run.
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
                    assert!((ran as usize) < n, "the circle ends");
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
