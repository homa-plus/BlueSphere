//! The handover with real threads: safe points, leases, and the wait cycles that must not
//! hang (A ↔ B, a chain, a lock wait, a generator join).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{Lend, Refused, Slot, Wait, as_generator, as_part, end_leases, owner_wait, waker};

/// A world of the tests: a list of what was done to it.
struct Log;

impl Lend for Log {
    type World<'a> = Vec<&'static str>;
}

/// A world borrowed from its owner, as a hook site's view is.
struct View;

trait Push {
    fn push(&mut self, entry: &'static str);
}

impl Push for Vec<&'static str> {
    fn push(&mut self, entry: &'static str) {
        Vec::push(self, entry);
    }
}

impl Lend for View {
    type World<'a> = dyn Push + 'a;
}

fn spawn<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> std::thread::JoinHandle<R> {
    soulshale_platform::thread::named("handover test".into())
        .spawn(f)
        .expect("spawn")
}

#[test]
fn a_caller_runs_at_the_owners_safe_point() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let done = Arc::new(AtomicBool::new(false));
    let caller = {
        let (slot, done) = (Arc::clone(&slot), Arc::clone(&done));
        spawn(move || {
            let len = slot.call(false, |w, _| {
                w.push("caller");
                w.len()
            });
            end_leases();
            done.store(true, Ordering::Release);
            len
        })
    };
    let mut world = vec!["owner"];
    // The owner ticks: a safe point after every step.
    while !done.load(Ordering::Acquire) {
        slot.serve(&mut world, true);
        std::thread::yield_now();
    }
    assert_eq!(caller.join().expect("caller"), Ok(2));
    assert_eq!(world, ["owner", "caller"]);
    assert!(!slot.pending());
}

#[test]
fn a_view_is_lent_like_an_owned_world() {
    let slot = Arc::new(Slot::<View>::new("view"));
    let done = Arc::new(AtomicBool::new(false));
    let caller = {
        let (slot, done) = (Arc::clone(&slot), Arc::clone(&done));
        spawn(move || {
            let result = slot.call(false, |w, _| w.push("caller"));
            done.store(true, Ordering::Release);
            result
        })
    };
    let mut world = Vec::new();
    while !done.load(Ordering::Acquire) {
        let view: &mut dyn Push = &mut world;
        slot.serve(view, false);
    }
    assert_eq!(caller.join().expect("caller"), Ok(()));
    assert_eq!(world, ["caller"]);
}

#[test]
fn a_lease_serves_later_calls_without_a_new_request() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let done = Arc::new(AtomicBool::new(false));
    let caller = {
        let (slot, done) = (Arc::clone(&slot), Arc::clone(&done));
        spawn(move || {
            for _ in 0..100 {
                slot.call(false, |w, _| w.push("call")).expect("lent");
            }
            end_leases();
            done.store(true, Ordering::Release);
        })
    };
    let mut world = Vec::new();
    let mut lends = 0;
    while !done.load(Ordering::Acquire) {
        if slot.pending() {
            lends += 1;
        }
        slot.serve(&mut world, true);
        std::thread::yield_now();
    }
    caller.join().expect("caller");
    assert_eq!(world.len(), 100);
    // Idle timeouts may end a lease between two calls; most calls reuse it.
    assert!(lends < 50, "{lends} lends for 100 calls");
}

#[test]
fn an_idle_lease_ends_without_the_caller() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let (lent, back) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let caller = {
        let (slot, lent, back) = (Arc::clone(&slot), Arc::clone(&lent), Arc::clone(&back));
        spawn(move || {
            slot.call(false, |w, _| w.push("once")).expect("lent");
            lent.store(true, Ordering::Release);
            // No end_leases: the owner takes the world back after the idle time.
            while !back.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            // The lease is gone: a new request.
            slot.call(false, |w, _| w.push("again"))
        })
    };
    let mut world = Vec::new();
    while !lent.load(Ordering::Acquire) {
        slot.serve(&mut world, true);
    }
    back.store(true, Ordering::Release);
    let mut world_again = world.clone();
    while !caller.is_finished() {
        slot.serve(&mut world_again, true);
    }
    assert_eq!(caller.join().expect("caller"), Ok(()));
    assert_eq!(world, ["once"]);
    assert_eq!(world_again, ["once", "again"]);
}

#[test]
fn two_owners_that_wait_for_each_other_both_finish() {
    let a = Arc::new(Slot::<Log>::new("a"));
    let b = Arc::new(Slot::<Log>::new("b"));
    let done = Arc::new([AtomicBool::new(false), AtomicBool::new(false)]);
    let owner =
        |me: Arc<Slot<Log>>, other: Arc<Slot<Log>>, index: usize, done: Arc<[AtomicBool; 2]>| {
            spawn(move || {
                let mut world = Vec::new();
                me.hold(&mut world, true, || {
                    other
                        .call(false, |w, _| w.push("from the other"))
                        .expect("lent");
                    end_leases();
                    done[index].store(true, Ordering::Release);
                    owner_wait(Wait::Receive, || {
                        done.iter().all(|d| d.load(Ordering::Acquire)).then_some(())
                    });
                });
                world
            })
        };
    let ta = owner(Arc::clone(&a), Arc::clone(&b), 0, Arc::clone(&done));
    let tb = owner(b, a, 1, done);
    assert_eq!(ta.join().expect("a"), ["from the other"]);
    assert_eq!(tb.join().expect("b"), ["from the other"]);
}

#[test]
fn a_chain_of_three_owners_finishes() {
    let slots: Vec<_> = ["a", "b", "c"]
        .into_iter()
        .map(|n| Arc::new(Slot::<Log>::new(n)))
        .collect();
    let done = Arc::new([const { AtomicBool::new(false) }; 3]);
    let threads: Vec<_> = (0..3)
        .map(|i| {
            let me = Arc::clone(&slots[i]);
            let next = Arc::clone(&slots[(i + 1) % 3]);
            let done = Arc::clone(&done);
            spawn(move || {
                let mut world = Vec::new();
                me.hold(&mut world, true, || {
                    next.call(false, |w, _| w.push("from the previous"))
                        .expect("lent");
                    end_leases();
                    done[i].store(true, Ordering::Release);
                    owner_wait(Wait::Receive, || {
                        done.iter().all(|d| d.load(Ordering::Acquire)).then_some(())
                    });
                });
                world
            })
        })
        .collect();
    for thread in threads {
        assert_eq!(thread.join().expect("owner"), ["from the previous"]);
    }
}

/// Owners in a ring, each holding only the view of a step, ask the next one for its view and
/// then for its whole world, over and over: lends nest in the waits, and a request that closes
/// a cycle is declined at once, also after a nested lend ended inside the wait. No call waits
/// until the wait is reported ([`crate::REPORT_AFTER`]).
#[test]
fn a_ring_of_owners_with_views_of_a_step_never_stalls() {
    const ROUNDS: usize = 32;
    let slots: Vec<_> = ["a", "b", "c"]
        .into_iter()
        .map(|n| Arc::new(Slot::<Log>::new(n)))
        .collect();
    let done = Arc::new([const { AtomicBool::new(false) }; 3]);
    let threads: Vec<_> = (0..3)
        .map(|i| {
            let me = Arc::clone(&slots[i]);
            let next = Arc::clone(&slots[(i + 1) % 3]);
            let done = Arc::clone(&done);
            spawn(move || {
                let _owned = me.own();
                let mut world = Vec::new();
                let mut longest = std::time::Duration::ZERO;
                me.hold(&mut world, false, || {
                    for _ in 0..ROUNDS {
                        for whole in [false, true] {
                            let at = std::time::Instant::now();
                            let result = next.call(whole, |w, _| w.push("call"));
                            longest = longest.max(at.elapsed());
                            assert!(matches!(result, Ok(()) | Err(Refused::Cycle)), "{result:?}");
                        }
                    }
                    end_leases();
                });
                done[i].store(true, Ordering::Release);
                while !done.iter().all(|d| d.load(Ordering::Acquire)) {
                    me.serve(&mut world, true);
                    std::thread::yield_now();
                }
                longest
            })
        })
        .collect();
    for thread in threads {
        let longest = thread.join().expect("owner");
        assert!(
            longest < crate::REPORT_AFTER / 2,
            "a call waited {longest:?}"
        );
    }
}

/// A thread that is between calls on one world asks for a second one whose owner waits for the
/// first: no cycle, as the first owner takes its world back from an idle caller. The request
/// waits instead of being declined.
#[test]
fn an_idle_lease_on_the_way_is_no_cycle() {
    const ROUNDS: usize = 100_000;
    let first = Arc::new(Slot::<Log>::new("first"));
    let second = Arc::new(Slot::<Log>::new("second"));
    let done = Arc::new(AtomicBool::new(false));
    // The lender stays until the owner is gone: the owner may be in a call on the first world
    // when `done` is set, and nobody would lend it to that call.
    let owner_gone = Arc::new(AtomicBool::new(false));
    let lender = {
        let (first, owner_gone) = (Arc::clone(&first), Arc::clone(&owner_gone));
        spawn(move || {
            let _owned = first.own();
            let mut world = Vec::new();
            first.hold(&mut world, true, || {
                owner_wait(Wait::Join, || {
                    owner_gone.load(Ordering::Acquire).then_some(())
                });
            });
        })
    };
    let owner = {
        let (first, second) = (Arc::clone(&first), Arc::clone(&second));
        let done = Arc::clone(&done);
        spawn(move || {
            let _owned = second.own();
            let mut world = Vec::new();
            while !done.load(Ordering::Acquire) {
                first.call(false, |_, _| ()).expect("the first world");
                end_leases();
                second.serve(&mut world, true);
            }
        })
    };
    let refused = (0..ROUNDS)
        .filter(|_| {
            first.call(false, |_, _| ()).expect("the first world");
            second.call(false, |_, _| ()).is_err()
        })
        .count();
    end_leases();
    done.store(true, Ordering::Release);
    let owner = owner.join();
    owner_gone.store(true, Ordering::Release);
    owner.expect("owner");
    lender.join().expect("lender");
    assert_eq!(refused, 0, "of {ROUNDS} calls");
}

/// Runs `calls` (its index, the slots) as the owners of three worlds, each holding only the view
/// of a step; how many calls were refused.
fn refused_in_a_ring(calls: fn(usize, &[Slot<Log>]) -> usize) -> usize {
    let slots: Arc<[_; 3]> = Arc::new(["a", "b", "c"].map(Slot::<Log>::new));
    let done = Arc::new([const { AtomicBool::new(false) }; 3]);
    let threads = [0, 1, 2].map(|i| {
        let (slots, done) = (Arc::clone(&slots), Arc::clone(&done));
        spawn(move || {
            let _owned = slots[i].own();
            let mut world = Vec::new();
            let refused = slots[i].hold(&mut world, false, || calls(i, &slots[..]));
            end_leases();
            done[i].store(true, Ordering::Release);
            while !done.iter().all(|d| d.load(Ordering::Acquire)) {
                slots[i].serve(&mut world, true);
                std::thread::yield_now();
            }
            refused
        })
    });
    threads.map(|t| t.join().expect("owner")).iter().sum()
}

/// Owners that each lend the view of their step while they wait for the next one: a borrower
/// that ends its call and asks for another world is on no cycle, however the lender's look at
/// the wait chain falls between the two. No call is declined.
#[test]
fn a_call_that_ended_while_its_lender_looked_is_no_cycle() {
    const ROUNDS: usize = if cfg!(miri) { 4 } else { 20_000 };
    let refused = refused_in_a_ring(|i, slots| {
        let calls = (0..ROUNDS).flat_map(|_| [(i + 1) % 3, (i + 2) % 3]);
        calls
            .filter(|&at| slots[at].call(false, |_, _| ()).is_err())
            .count()
    });
    assert_eq!(refused, 0);
}

/// A call that uses a lent world asks for another one (a listener of what the call fired), whose
/// owner waits for the lent one: that owner lends its view meanwhile, so the call ends and
/// nothing is declined.
#[test]
fn a_nested_call_whose_owner_can_lend_is_no_cycle() {
    const ROUNDS: usize = if cfg!(miri) { 4 } else { 20_000 };
    let refused = refused_in_a_ring(|i, slots| {
        let mut refused = 0;
        for _ in 0..ROUNDS {
            refused += match i {
                0 => usize::from(slots[1].call(false, |_, _| ()).is_err()),
                1 => usize::from(slots[2].call(false, |_, _| ()).is_err()),
                _ => slots[1]
                    .call(false, |_, _| slots[0].call(false, |_, _| ()).is_err())
                    .map_or(1, usize::from),
            };
            end_leases();
        }
        refused
    });
    assert_eq!(refused, 0);
}

/// The nested call needs the other owner's whole world, which has only the view of its step: a
/// real cycle. The call for the whole world is declined, never the one a view answers.
#[test]
fn a_cycle_declines_the_call_for_the_whole_world() {
    const ROUNDS: usize = if cfg!(miri) { 4 } else { 5_000 };
    let refused = refused_in_a_ring(|i, slots| {
        let mut refused = 0;
        for _ in 0..ROUNDS {
            let result = match i {
                0 => slots[1].call(false, |_, _| ()),
                1 => Ok(()),
                _ => slots[1].call(false, |_, _| {
                    let whole = slots[0].call(true, |_, _| ());
                    assert!(matches!(whole, Ok(()) | Err(Refused::Cycle)), "{whole:?}");
                }),
            };
            refused += usize::from(result.is_err());
            end_leases();
        }
        refused
    });
    assert_eq!(refused, 0);
}

/// A lock whose waiters keep serving, as the plugin lock is.
#[derive(Default)]
struct TestLock {
    held: AtomicBool,
    waiters: std::sync::Mutex<Vec<crate::Waker>>,
}

impl TestLock {
    fn lock(&self) {
        self.lock_for(None);
    }

    /// Locks it; `holder` is the thread that holds it now, if known.
    fn lock_for(&self, holder: Option<crate::ThreadToken>) {
        crate::owner_wait_for(Wait::PluginLock, holder, || {
            self.waiters.lock().expect("waiters").push(waker());
            self.held
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
                .then_some(())
        });
    }

    fn unlock(&self) {
        self.held.store(false, Ordering::Release);
        for waiter in self.waiters.lock().expect("waiters").drain(..) {
            waiter.wake();
        }
    }
}

#[test]
fn a_lock_wait_serves_the_lock_holder() {
    let world_slot = Arc::new(Slot::<Log>::new("b"));
    let lock = Arc::new(TestLock::default());
    lock.lock();
    let owner = {
        let (slot, lock) = (Arc::clone(&world_slot), Arc::clone(&lock));
        spawn(move || {
            let mut world = Vec::new();
            // The owner needs the lock the caller holds while the caller waits for its world.
            slot.hold(&mut world, true, || lock.lock());
            lock.unlock();
            world
        })
    };
    world_slot
        .call(false, |w, _| w.push("lock holder"))
        .expect("lent");
    end_leases();
    lock.unlock();
    assert_eq!(owner.join().expect("owner"), ["lock holder"]);
}

#[test]
fn a_join_serves_the_generator_it_waits_for() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let mut world = Vec::new();
    let job = {
        let slot = Arc::clone(&slot);
        spawn(move || {
            as_generator(|| {
                let result = slot.call(false, |w, _| w.push("generator"));
                end_leases();
                result
            })
        })
    };
    slot.hold(&mut world, true, || {
        owner_wait(Wait::ChunkLoad, || job.is_finished().then_some(()));
    });
    assert_eq!(job.join().expect("job"), Ok(()));
    assert_eq!(world, ["generator"]);
}

#[test]
fn a_chunk_load_that_cannot_lend_declines_its_generators() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let job = {
        let slot = Arc::clone(&slot);
        spawn(move || as_generator(|| slot.call(false, |w, _| w.push("generator"))))
    };
    let owned = slot.own();
    owner_wait(Wait::ChunkLoad, || job.is_finished().then_some(()));
    drop(owned);
    assert_eq!(job.join().expect("job"), Err(Refused::Generator));
}

#[test]
fn calls_inside_a_use_of_the_world_are_refused() {
    let slot = Slot::<Log>::new("a");
    let mut world = Vec::new();
    slot.hold(&mut world, true, || {
        let inner = slot.call(false, |w, _| {
            w.push("held");
            slot.call(false, |w, _| w.push("nested"))
        });
        assert_eq!(inner, Ok(Err(Refused::Reentrant)));
    });
    assert_eq!(world, ["held"]);
    let _owned = slot.own();
    assert_eq!(
        slot.call(false, |w, _| w.push("own")),
        Err(Refused::Reentrant)
    );
}

#[test]
fn closing_the_slot_refuses_its_waiting_callers() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let caller = {
        let slot = Arc::clone(&slot);
        spawn(move || slot.call(false, |w, _| w.push("never")))
    };
    while !slot.pending() {
        std::thread::yield_now();
    }
    slot.close();
    assert_eq!(caller.join().expect("caller"), Err(Refused::Closed));
    assert_eq!(
        slot.call(false, |w, _| w.push("late")),
        Err(Refused::Closed)
    );
}

#[test]
fn a_panicking_call_hands_the_world_back() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let caller = {
        let slot = Arc::clone(&slot);
        spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                slot.call(false, |w, _| {
                    w.push("before");
                    panic!("plugin call panics");
                })
            }));
            end_leases();
            result.is_err()
        })
    };
    let mut world = Vec::new();
    while !caller.is_finished() {
        slot.serve(&mut world, true);
    }
    assert!(caller.join().expect("caller"));
    assert_eq!(world, ["before"]);
}

#[test]
fn a_view_of_a_step_does_not_serve_a_call_for_the_whole_world() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let caller = {
        let slot = Arc::clone(&slot);
        spawn(move || {
            let result = slot.call(true, |w, whole| {
                assert!(whole);
                w.push("whole");
            });
            end_leases();
            result
        })
    };
    let mut world = Vec::new();
    while !slot.pending() {
        std::thread::yield_now();
    }
    // A step's view leaves it waiting; the next point with the whole world serves it.
    slot.serve(&mut world, false);
    assert!(world.is_empty() && slot.pending());
    while !caller.is_finished() {
        slot.serve(&mut world, true);
    }
    assert_eq!(caller.join().expect("caller"), Ok(()));
    assert_eq!(world, ["whole"]);
}

#[test]
fn a_lock_wait_declines_the_holder_when_it_cannot_lend() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let lock = Arc::new(TestLock::default());
    let holder = Arc::new(std::sync::Mutex::new(None));
    let caller = {
        let (slot, lock, holder) = (Arc::clone(&slot), Arc::clone(&lock), Arc::clone(&holder));
        spawn(move || {
            lock.lock();
            *holder.lock().expect("holder") = Some(crate::thread_token());
            let result = slot.call(false, |w, _| w.push("never"));
            lock.unlock();
            result
        })
    };
    let token = loop {
        if let Some(token) = *holder.lock().expect("holder") {
            break token;
        }
        std::thread::yield_now();
    };
    // The owner has its world, but not at a point where it may lend it.
    let owned = slot.own();
    lock.lock_for(Some(token));
    drop(owned);
    assert_eq!(caller.join().expect("caller"), Err(Refused::LockHolder));
}

#[test]
fn the_waker_wakes_the_owner_for_a_request_no_hold_serves() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let (wake, woken) = std::sync::mpsc::channel();
    let wake = std::sync::Mutex::new(wake);
    slot.wake_with(move || {
        let _ = wake.lock().expect("waker").send(());
    });
    let caller = {
        let slot = Arc::clone(&slot);
        spawn(move || {
            let result = slot.call(false, |w, _| w.push("woken"));
            end_leases();
            result
        })
    };
    // Between ticks the owner serves when its waker wakes it.
    woken.recv().expect("woken");
    let mut world = Vec::new();
    while !caller.is_finished() {
        slot.serve(&mut world, true);
    }
    assert_eq!(caller.join().expect("caller"), Ok(()));
    // A hold that ends before it served hands its request to the waker.
    let caller = {
        let slot = Arc::clone(&slot);
        spawn(move || {
            let result = slot.call(false, |w, _| w.push("left"));
            end_leases();
            result
        })
    };
    slot.hold(&mut world, true, || {
        while !slot.pending() {
            std::thread::yield_now();
        }
    });
    woken.recv().expect("woken");
    while !caller.is_finished() {
        slot.serve(&mut world, true);
    }
    assert_eq!(caller.join().expect("caller"), Ok(()));
    assert_eq!(world, ["woken", "left"]);
}

#[test]
#[cfg_attr(
    debug_assertions,
    should_panic(expected = "a part of a parallel tick phase asks for a")
)]
fn a_part_of_a_parallel_phase_never_waits_for_a_world() {
    let slot = Slot::<Log>::new("a");
    assert_eq!(
        as_part(|| slot.call(false, |w, _| w.push("never"))),
        Err(Refused::Reentrant)
    );
}

#[test]
fn a_world_being_built_serves_its_builders_calls_at_once() {
    // The thread that builds a world holds it whole while the world's load callbacks run:
    // their calls on it run at once, without waiting for a safe point.
    let slot = Slot::<Log>::new("new");
    let mut world = Vec::new();
    let result = slot.hold(&mut world, true, || {
        slot.call(true, |w, whole| {
            w.push("init");
            whole
        })
    });
    assert_eq!(result, Ok(true));
    assert_eq!(world, ["init"]);
}

/// A world thread waits for its lent world as long as the borrower's plugin code runs (an
/// `onEnable` at the start), and a plugin's thread for a chunk it requested as long as it
/// generates: no warning, unlike the waits that can be part of a stall.
#[test]
fn only_waits_that_can_stall_are_reported() {
    assert!(!Wait::Lent.reported());
    assert!(!Wait::ChunkRequest.reported());
    for wait in [
        Wait::Handover,
        Wait::PluginLock,
        Wait::Join,
        Wait::ChunkLoad,
        Wait::Barrier,
        Wait::Receive,
    ] {
        assert!(wait.reported(), "{wait:?}");
    }
}

/// The plugin lock as the host takes it: a wait its holder waits for hands the call to the
/// holder ([`crate::owner_wait_or_help`], [`crate::offer_help`]).
#[derive(Default)]
struct HelpLock {
    lock: TestLock,
    holder: std::sync::atomic::AtomicU64,
}

impl HelpLock {
    fn lock(&self) {
        self.lock.lock();
        self.holder
            .store(crate::thread_token().get(), Ordering::Release);
    }

    fn unlock(&self) {
        self.holder.store(0, Ordering::Release);
        self.lock.unlock();
    }

    fn try_lock(&self) -> Option<()> {
        self.lock.waiters.lock().expect("waiters").push(waker());
        self.lock
            .held
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
            .then_some(())
    }

    /// Runs `call` under the lock, on this thread or on the holder `holder`; the thread it ran
    /// on.
    fn run(&self, holder: &crate::Waker, mut call: impl FnMut()) -> crate::ThreadToken {
        loop {
            if let crate::LockWait::Ready(()) =
                crate::owner_wait_or_help(Wait::PluginLock, holder, || self.try_lock())
            {
                break;
            }
            let mut ran_on = None;
            let mut run = || {
                if self.holder.load(Ordering::Acquire) != crate::thread_token().get() {
                    return false;
                }
                call();
                ran_on = Some(crate::thread_token());
                true
            };
            let helped = crate::offer_help(holder, || self.try_lock(), &mut run);
            if helped.ran {
                assert!(helped.ready.is_none(), "ran while the lock was free");
                return ran_on.expect("ran");
            }
            if helped.ready.is_some() {
                break;
            }
        }
        self.holder
            .store(crate::thread_token().get(), Ordering::Release);
        call();
        self.unlock();
        crate::thread_token()
    }
}

/// A world owner B waits for the lock of A while A waits for B's world, which B cannot lend:
/// with no frame (`None`), with the view of a step (`Some(false)`) or with a frame its own call
/// uses (`Some(true)`). B's call runs on A, nested in A's wait; A's call then runs at B's next
/// point with the whole world. Nothing is declined.
fn a_lock_waiter_hands_its_call_to_the_holder(frame: Option<bool>) {
    let slot = Arc::new(Slot::<Log>::new("b"));
    let lock = Arc::new(HelpLock::default());
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    lock.lock();
    let holder = waker();
    let owner = {
        let (slot, lock, events) = (Arc::clone(&slot), Arc::clone(&lock), Arc::clone(&events));
        spawn(move || {
            let mut world = Vec::new();
            let event = || events.lock().expect("events").push("b's event");
            let ran_on = match frame {
                None => {
                    let _owned = slot.own();
                    lock.run(&holder, event)
                }
                Some(false) => {
                    let _owned = slot.own();
                    let view: &mut Vec<&'static str> = &mut world;
                    slot.hold(view, false, || lock.run(&holder, event))
                }
                Some(true) => slot.hold(&mut world, true, || {
                    slot.call(false, |w, _| {
                        w.push("own call");
                        lock.run(&holder, event)
                    })
                    .expect("own world")
                }),
            };
            // The step goes on to a point with the whole world.
            while slot.pending() || world.len() < usize::from(frame == Some(true)) + 1 {
                slot.serve(&mut world, true);
                std::thread::yield_now();
            }
            (ran_on, world)
        })
    };
    let result = slot.call(true, |w, _| w.push("holder's call"));
    end_leases();
    lock.unlock();
    assert_eq!(result, Ok(()));
    let (ran_on, world) = owner.join().expect("owner");
    assert_eq!(ran_on, crate::thread_token(), "b's event ran on the holder");
    assert_eq!(*events.lock().expect("events"), ["b's event"]);
    assert_eq!(world.last(), Some(&"holder's call"));
}

#[test]
fn a_lock_waiter_without_a_frame_hands_its_call_to_the_holder() {
    a_lock_waiter_hands_its_call_to_the_holder(None);
}

#[test]
fn a_lock_waiter_with_a_step_view_hands_its_call_to_the_holder() {
    a_lock_waiter_hands_its_call_to_the_holder(Some(false));
}

#[test]
fn a_lock_waiter_in_a_call_of_its_own_hands_its_call_to_the_holder() {
    a_lock_waiter_hands_its_call_to_the_holder(Some(true));
}

/// A chain A → C → B → lock(A): A holds the lock and waits for C's whole world, C waits for
/// B's whole world, B waits for the lock. B's call runs on A, and it reaches A's own world and
/// C's from there (nested, as Paper's events in a call); then every wait ends, none declined.
#[test]
fn a_chain_through_a_lock_wait_ends_by_a_help() {
    let (a, b, c) = (
        Arc::new(Slot::<Log>::new("a")),
        Arc::new(Slot::<Log>::new("b")),
        Arc::new(Slot::<Log>::new("c")),
    );
    let lock = Arc::new(HelpLock::default());
    let done = Arc::new(AtomicBool::new(false));
    lock.lock();
    let holder = waker();
    let c_thread = {
        let (b, c, done) = (Arc::clone(&b), Arc::clone(&c), Arc::clone(&done));
        spawn(move || {
            let mut world = Vec::new();
            let view: &mut Vec<&'static str> = &mut world;
            let result = c.hold(view, false, || b.call(true, |w, _| w.push("c's call")));
            end_leases();
            while !done.load(Ordering::Acquire) {
                c.serve(&mut world, true);
                std::thread::yield_now();
            }
            (result, world)
        })
    };
    let b_thread = {
        let (a, b, c, lock, done) = (
            Arc::clone(&a),
            Arc::clone(&b),
            Arc::clone(&c),
            Arc::clone(&lock),
            Arc::clone(&done),
        );
        spawn(move || {
            let mut world = Vec::new();
            let owned = b.own();
            while !b.pending() {
                std::thread::yield_now();
            }
            let mut nested = Vec::new();
            let ran_on = lock.run(&holder, || {
                nested.push(a.call(false, |w, _| w.push("b's event")));
                nested.push(c.call(false, |w, _| w.push("b's event")));
            });
            drop(owned);
            while !done.load(Ordering::Acquire) {
                b.serve(&mut world, true);
                std::thread::yield_now();
            }
            (ran_on, nested, world)
        })
    };
    let mut world = Vec::new();
    let view: &mut Vec<&'static str> = &mut world;
    let result = a.hold(view, false, || c.call(true, |w, _| w.push("a's call")));
    end_leases();
    lock.unlock();
    done.store(true, Ordering::Release);
    assert_eq!(result, Ok(()));
    let (ran_on, nested, b_world) = b_thread.join().expect("b");
    let (c_result, c_world) = c_thread.join().expect("c");
    assert_eq!(ran_on, crate::thread_token(), "b's event ran on the holder");
    assert_eq!(nested, [Ok(()), Ok(())]);
    assert_eq!(c_result, Ok(()));
    assert_eq!(world, ["b's event"]);
    assert_eq!(b_world, ["c's call"]);
    assert_eq!(c_world, ["b's event", "a's call"]);
}

/// A thread that waits for a world runs a call handed to it, which needs the same world: the
/// owner lends to that call and not to the wait around it, which cannot take the world before.
#[test]
fn a_call_handed_to_a_waiting_thread_gets_the_world_first() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let (inside, done) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let owner = {
        let (slot, inside, done) = (Arc::clone(&slot), Arc::clone(&inside), Arc::clone(&done));
        spawn(move || {
            let mut world = Vec::new();
            while !inside.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            while !done.load(Ordering::Acquire) {
                slot.serve(&mut world, true);
                std::thread::yield_now();
            }
            world
        })
    };
    let holder = waker();
    let helped = {
        let slot = Arc::clone(&slot);
        spawn(move || {
            while !slot.pending() {
                std::thread::yield_now();
            }
            let mut nested = None;
            let helped = crate::offer_help(&holder, || None::<()>, &mut || {
                inside.store(true, Ordering::Release);
                nested = Some(slot.call(false, |w, _| w.push("handed")));
                true
            });
            (helped.ran, nested)
        })
    };
    assert_eq!(slot.call(false, |w, _| w.push("own")), Ok(()));
    end_leases();
    done.store(true, Ordering::Release);
    assert_eq!(helped.join().expect("helped"), (true, Some(Ok(()))));
    assert_eq!(owner.join().expect("owner"), ["handed", "own"]);
}

/// When the thread B handed its call to is done with it, against the call another thread
/// handed to B meanwhile, which needs B's own world.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ends {
    /// It did not begin: B takes its call back first.
    Never,
    /// Before the other call asks for the world.
    Before,
    /// While the other call waits for it.
    During,
}

fn a_thread_that_handed_its_call_over_uses_its_own_world(ends: Ends) {
    fn until(flag: &AtomicBool) {
        while !flag.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
    }
    let slot = Arc::new(Slot::<Log>::new("b"));
    let flags: Arc<[AtomicBool; 4]> = Arc::default();
    let [ready, running, nested, done] = [0, 1, 2, 3];
    let me = waker();
    let (tell, holder) = std::sync::mpsc::channel();
    let a = {
        let flags = Arc::clone(&flags);
        spawn(move || {
            tell.send(waker()).expect("b listens");
            if ends == Ends::Never {
                until(&flags[done]);
            }
            owner_wait(Wait::PluginLock, || {
                if flags[running].load(Ordering::Acquire) {
                    // After B's call: its end is told.
                    flags[ready].store(true, Ordering::Release);
                }
                flags[done].load(Ordering::Acquire).then_some(())
            });
        })
    };
    let holder = holder.recv().expect("a");
    let c = {
        let (slot, flags) = (Arc::clone(&slot), Arc::clone(&flags));
        spawn(move || {
            if ends != Ends::Never {
                until(&flags[running]);
            }
            let mut result = None;
            let helped = crate::offer_help(&me, || None::<()>, &mut || {
                flags[nested].store(true, Ordering::Release);
                if ends == Ends::Before {
                    until(&flags[ready]);
                }
                result = Some(slot.call(true, |w, _| w.push("c's call")));
                true
            });
            flags[done].store(true, Ordering::Release);
            (helped.ran, result)
        })
    };
    let mut world = Vec::new();
    let ran = slot.hold(&mut world, true, || {
        let helped = crate::offer_help(&holder, || None::<()>, &mut || {
            flags[running].store(true, Ordering::Release);
            until(&flags[nested]);
            while ends == Ends::During && !slot.pending() {
                std::thread::yield_now();
            }
            true
        });
        helped.ran
    });
    assert_eq!(ran, ends != Ends::Never, "{ends:?}");
    assert_eq!(c.join().expect("c"), (true, Some(Ok(()))), "{ends:?}");
    a.join().expect("a");
    assert_eq!(world, ["c's call"], "{ends:?}");
    assert!(!slot.pending());
}

/// A thread that handed its call to another one runs a call handed to it meanwhile, which needs
/// the world lent with the first one: it gets it back, however far the first call is.
#[test]
fn a_call_handed_to_a_thread_that_handed_its_own_over_gets_its_world() {
    for ends in [Ends::Never, Ends::Before, Ends::During] {
        a_thread_that_handed_its_call_over_uses_its_own_world(ends);
    }
}

/// A synchronous chunk load declines only the generator threads that run one of its jobs; a
/// generator of another world's job waits and is served at the owner's next point.
#[test]
fn a_chunk_load_declines_only_the_generators_of_its_jobs() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let call = |jobs: u64| {
        let slot = Arc::clone(&slot);
        spawn(move || {
            crate::as_job(jobs, || {
                as_generator(|| {
                    let result = slot.call(false, |w, _| w.push("generator"));
                    end_leases();
                    result
                })
            })
        })
    };
    let (own, other) = (call(1), call(2));
    let owned = slot.own();
    let mut load = crate::PollingWait::for_jobs(Wait::ChunkLoad, 1);
    while !own.is_finished() || !slot.pending() {
        load.serve();
        std::thread::yield_now();
    }
    drop(load);
    drop(owned);
    let mut world = Vec::new();
    while !other.is_finished() {
        slot.serve(&mut world, true);
        std::thread::yield_now();
    }
    assert_eq!(own.join().expect("own"), Err(Refused::Generator));
    assert_eq!(other.join().expect("other"), Ok(()));
    assert_eq!(world, ["generator"]);
}

/// Runs a generator call on `slot` in a chunk job of `jobs` on another thread.
fn generator(
    slot: &Arc<Slot<Log>>,
    jobs: u64,
    whole: bool,
) -> std::thread::JoinHandle<Result<(), Refused>> {
    let slot = Arc::clone(slot);
    spawn(move || {
        crate::as_job(jobs, || {
            as_generator(|| {
                let result = slot.call(whole, |w, _| w.push("generator"));
                end_leases();
                result
            })
        })
    })
}

/// A chunk load that lends a view answers generator code, also on its own thread, declines the
/// calls of its jobs for the whole world and leaves everyone else to the owner's next safe
/// point: on the owner's thread and on one that borrowed the world.
#[test]
fn a_chunk_load_lends_a_view_to_generators_only() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let wakes = Arc::new(std::sync::atomic::AtomicU32::new(0));
    slot.wake_with({
        let wakes = Arc::clone(&wakes);
        move || {
            wakes.fetch_add(1, Ordering::Relaxed);
        }
    });
    for own in [true, false] {
        let owned = own.then(|| slot.own());
        let plugin = {
            let slot = Arc::clone(&slot);
            spawn(move || {
                let result = slot.call(false, |w, _| w.push("plugin"));
                end_leases();
                result
            })
        };
        while !slot.pending() {
            std::thread::yield_now();
        }
        let (view, whole) = (generator(&slot, 1, false), generator(&slot, 1, true));
        let mut world = Vec::new();
        let mut load = crate::PollingWait::for_jobs(Wait::ChunkLoad, 1);
        while !view.is_finished() || !whole.is_finished() {
            slot.hold_for_generators(&mut world, false, || load.serve());
            std::thread::yield_now();
        }
        slot.hold_for_generators(&mut world, false, || {
            assert_eq!(slot.call(false, |w, _| w.push("inline")), Ok(()));
            assert_eq!(slot.call(true, |_, _| ()), Err(Refused::Reentrant));
        });
        drop(load);
        assert_eq!(view.join().expect("view"), Ok(()));
        assert_eq!(whole.join().expect("whole"), Err(Refused::Generator));
        assert_eq!(world, ["generator", "inline"]);
        assert!(!plugin.is_finished(), "a chunk load served a plugin thread");
        // The requests woke the owner, not every turn of the load.
        assert!(wakes.load(Ordering::Relaxed) <= 3);
        while !plugin.is_finished() {
            slot.serve(&mut world, true);
            std::thread::yield_now();
        }
        assert_eq!(plugin.join().expect("plugin"), Ok(()));
        drop(owned);
        wakes.store(0, Ordering::Relaxed);
    }
}

/// Two worlds each load a chunk whose generator code reads the other world: both are answered.
#[test]
fn two_chunk_loads_whose_generators_ask_the_other_world_end() {
    let slots = [
        Arc::new(Slot::<Log>::new("a")),
        Arc::new(Slot::<Log>::new("b")),
    ];
    let loads = [(0, 1), (1, 2)].map(|(own, jobs)| {
        let (slot, other) = (Arc::clone(&slots[own]), Arc::clone(&slots[1 - own]));
        spawn(move || {
            let _owned = slot.own();
            let job = generator(&other, jobs, false);
            let mut world = Vec::new();
            let mut load = crate::PollingWait::for_jobs(Wait::ChunkLoad, jobs);
            while !job.is_finished() {
                slot.hold_for_generators(&mut world, false, || load.serve());
                std::thread::yield_now();
            }
            // Until both loads ended the other one may still wait for this world.
            let answer = job.join().expect("job");
            let end = soulshale_platform::time::now() + std::time::Duration::from_millis(200);
            while soulshale_platform::time::now() < end {
                slot.serve(&mut world, true);
                std::thread::yield_now();
            }
            answer
        })
    });
    for load in loads {
        assert_eq!(load.join().expect("load"), Ok(()));
    }
}

/// The loading thread runs a listener that waits for its plugin's lock, whose holder is
/// generator code on another thread that reads the world: the lock wait serves it.
#[test]
fn a_chunk_load_serves_the_generator_that_holds_the_lock_it_waits_for() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let released = Arc::new(AtomicBool::new(false));
    let (send, holder) = std::sync::mpsc::channel();
    let job = {
        let (slot, released) = (Arc::clone(&slot), Arc::clone(&released));
        spawn(move || {
            send.send(crate::thread_token()).expect("send");
            crate::as_job(1, || {
                as_generator(|| {
                    let result = slot.call(false, |w, _| w.push("holder"));
                    end_leases();
                    released.store(true, Ordering::Release);
                    result
                })
            })
        })
    };
    let holder = holder.recv().expect("holder");
    let _owned = slot.own();
    let mut world = Vec::new();
    slot.hold_for_generators(&mut world, false, || {
        crate::as_job(1, || {
            as_generator(|| {
                crate::owner_wait_for(Wait::PluginLock, Some(holder), || {
                    (released.load(Ordering::Acquire) || job.is_finished()).then_some(())
                });
            });
        });
    });
    assert_eq!(job.join().expect("job"), Ok(()));
    assert_eq!(world, ["holder"]);
}

/// Waits as plugin code does (a Java plugin's `awaitTermination`): without serving anything,
/// at most `limit`; whether `done` came.
fn plugin_wait(done: &AtomicBool, limit: std::time::Duration) -> bool {
    let start = std::time::Instant::now();
    while !done.load(Ordering::Acquire) {
        if start.elapsed() > limit {
            return false;
        }
        std::thread::yield_now();
    }
    true
}

#[test]
fn a_caller_takes_an_open_world_while_its_holder_blocks_in_plugin_code() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let done = Arc::new(AtomicBool::new(false));
    let caller = {
        let (slot, done) = (Arc::clone(&slot), Arc::clone(&done));
        spawn(move || {
            let result = slot.call(false, |w, _| w.push("caller"));
            done.store(true, Ordering::Release);
            result
        })
    };
    let mut world = vec!["holder"];
    let waited = slot.open(&mut world, true, || {
        crate::away(|| plugin_wait(&done, std::time::Duration::from_secs(20)))
    });
    assert!(waited, "the caller did not take the open world");
    assert_eq!(caller.join().expect("caller"), Ok(()));
    assert_eq!(world, ["holder", "caller"]);
}

#[test]
fn a_host_call_takes_the_open_worlds_back() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let done = Arc::new(AtomicBool::new(false));
    let mut world = Vec::new();
    let caller = slot.open(&mut world, true, || {
        crate::away(|| {
            let host_call = crate::back();
            let caller = {
                let (slot, done) = (Arc::clone(&slot), Arc::clone(&done));
                spawn(move || {
                    let result = slot.call(false, |w, _| w.push("caller"));
                    done.store(true, Ordering::Release);
                    result
                })
            };
            assert!(
                !plugin_wait(&done, std::time::Duration::from_millis(50)),
                "a caller took the world during the holder's host call"
            );
            drop(host_call);
            assert!(plugin_wait(&done, std::time::Duration::from_secs(20)));
            caller
        })
    });
    assert_eq!(caller.join().expect("caller"), Ok(()));
    assert_eq!(world, ["caller"]);
}

#[test]
fn a_world_opened_inside_a_hold_stays_with_its_holder() {
    // A hold is a wait of a step (a plugin lock wait of an event): what the step holds is no
    // safe point, so a world it opens there is not taken.
    let slot = Arc::new(Slot::<Log>::new("a"));
    let other = Slot::<Log>::new("b");
    let done = Arc::new(AtomicBool::new(false));
    let caller = {
        let (slot, done) = (Arc::clone(&slot), Arc::clone(&done));
        spawn(move || {
            let result = slot.call(false, |w, _| w.push("caller"));
            end_leases();
            done.store(true, Ordering::Release);
            result
        })
    };
    let mut step = Vec::new();
    let mut world = Vec::new();
    other.hold(&mut step, true, || {
        slot.open(&mut world, true, || {
            crate::away(|| {
                assert!(
                    !plugin_wait(&done, std::time::Duration::from_millis(100)),
                    "a caller took a world opened inside a hold"
                );
            });
        });
    });
    while !done.load(Ordering::Acquire) {
        slot.serve(&mut world, true);
        std::thread::yield_now();
    }
    assert_eq!(caller.join().expect("caller"), Ok(()));
    assert_eq!(world, ["caller"]);
}

#[test]
fn a_host_call_uses_and_lends_the_worlds_it_opened() {
    // A console command's other worlds (sequential dimensions, a player in the Nether): the
    // command opened them and reaches them only through their slots. Its host calls use them,
    // and a plugin lock wait inside one lends them to the threads that wait for them.
    let overworld_slot = Slot::<Log>::new("overworld");
    let nether_slot = Arc::new(Slot::<Log>::new("nether"));
    let done = Arc::new(AtomicBool::new(false));
    let mut overworld = Vec::new();
    let mut nether = Vec::new();
    overworld_slot.open(&mut overworld, true, || {
        nether_slot.open(&mut nether, true, || {
            crate::away(|| {
                let _host_call = crate::back();
                nether_slot
                    .call(true, |w, _| w.push("holder"))
                    .expect("its own open world");
                let caller = {
                    let (slot, done) = (Arc::clone(&nether_slot), Arc::clone(&done));
                    spawn(move || {
                        let result = slot.call(false, |w, _| w.push("caller"));
                        end_leases();
                        done.store(true, Ordering::Release);
                        result
                    })
                };
                assert!(nether_slot.opened_here());
                nether_slot
                    .call(true, |w, whole| {
                        nether_slot.hold(w, whole, || {
                            owner_wait(Wait::PluginLock, || {
                                done.load(Ordering::Acquire).then_some(())
                            });
                        });
                    })
                    .expect("held through its slot");
                assert_eq!(caller.join().expect("caller"), Ok(()));
            });
        });
    });
    assert_eq!(nether, ["holder", "caller"]);
}

/// A thread that holds a plugin's lock waits for world B and lends its own world A meanwhile
/// to a third thread, whose call on A calls into the same plugin (a block a plugin's thread
/// sets fires an event). The lender waits for the borrower to give A back, the borrower for the
/// lender's lock. `nests`: the borrower's call can run on the lender, which then runs it;
/// otherwise it ends without the lock. The borrower's answer, and what happened to A.
fn borrowing_from_the_lock_holder(nests: bool) -> (Option<crate::ThreadToken>, Vec<&'static str>) {
    let (a, b) = (
        Arc::new(Slot::<Log>::new("a")),
        Arc::new(Slot::<Log>::new("b")),
    );
    let lock = Arc::new(HelpLock::default());
    let borrowed = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    lock.lock();
    let holder = waker();
    let borrower = {
        let (a, lock, borrowed) = (Arc::clone(&a), Arc::clone(&lock), Arc::clone(&borrowed));
        spawn(move || {
            let ran_on = a.call(false, |w, _| {
                w.push("borrower's call");
                borrowed.store(true, Ordering::Release);
                if nests {
                    return Some(lock.run(&holder, || ()));
                }
                crate::owner_wait_or_refuse(Wait::PluginLock, &holder, || lock.try_lock())
                    .map(|()| crate::thread_token())
            });
            end_leases();
            ran_on.expect("world a")
        })
    };
    let owner = {
        let (b, borrowed, done) = (Arc::clone(&b), Arc::clone(&borrowed), Arc::clone(&done));
        spawn(move || {
            let mut world = Vec::new();
            while !borrowed.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            while !done.load(Ordering::Acquire) {
                b.serve(&mut world, true);
                std::thread::yield_now();
            }
        })
    };
    let mut world = Vec::new();
    let result = a.hold(&mut world, true, || {
        b.call(false, |w, _| w.push("holder's call"))
    });
    end_leases();
    done.store(true, Ordering::Release);
    lock.unlock();
    assert_eq!(result, Ok(()));
    owner.join().expect("owner");
    (borrower.join().expect("borrower"), world)
}

#[test]
fn a_borrower_hands_its_call_to_the_lender_whose_lock_it_waits_for() {
    let (ran_on, world) = borrowing_from_the_lock_holder(true);
    assert_eq!(ran_on, Some(crate::thread_token()));
    assert_eq!(world, ["borrower's call"]);
}

#[test]
fn a_borrower_whose_call_cannot_run_on_the_lender_ends_without_the_lock() {
    let (ran_on, world) = borrowing_from_the_lock_holder(false);
    assert_eq!(ran_on, None);
    assert_eq!(world, ["borrower's call"]);
}

/// Two threads each hold a lock and wait for the other one's: a call runs on the thread that
/// holds its lock, then both go on. `nests`: whether the second one's call can run elsewhere;
/// when it cannot, the first one's does, whichever waits last.
fn crossing_locks(nests: bool) {
    let locks = [Arc::new(HelpLock::default()), Arc::new(HelpLock::default())];
    let (wakers, meet) = (
        Arc::new(std::sync::Mutex::new([None, None])),
        Arc::new(std::sync::Barrier::new(2)),
    );
    let calls = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let threads = [0, 1].map(|me: usize| {
        let (locks, wakers, meet, calls) = (
            locks.clone(),
            Arc::clone(&wakers),
            Arc::clone(&meet),
            Arc::clone(&calls),
        );
        spawn(move || {
            locks[me].lock();
            wakers.lock().expect("wakers")[me] = Some(waker());
            meet.wait();
            let other = wakers.lock().expect("wakers")[1 - me]
                .clone()
                .expect("both");
            let lock = &locks[1 - me];
            if nests || me == 0 {
                lock.run(&other, || {
                    calls.fetch_add(1, Ordering::Relaxed);
                });
            } else {
                crate::owner_wait_or_refuse(Wait::PluginLock, &other, || lock.try_lock())
                    .expect("the other thread hands its call over");
                calls.fetch_add(1, Ordering::Relaxed);
                lock.unlock();
            }
            locks[me].unlock();
        })
    });
    for thread in threads {
        thread.join().expect("a thread");
    }
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

#[test]
fn two_threads_that_wait_for_each_others_locks_both_run_their_calls() {
    for _ in 0..if cfg!(miri) { 2 } else { 50 } {
        crossing_locks(true);
        crossing_locks(false);
    }
}

/// Two lock waiters hand their calls to the lock's holder at once, and each call needs the world
/// the other waiter handed over with its own: the holder runs the second one inside the wait of
/// the first.
#[test]
fn a_handed_call_that_needs_the_world_of_another_handed_call_runs() {
    let slots = [
        Arc::new(Slot::<Log>::new("a")),
        Arc::new(Slot::<Log>::new("b")),
    ];
    let done = Arc::new([const { AtomicBool::new(false) }; 2]);
    let holder = waker();
    let waiters = [0, 1].map(|me: usize| {
        let (slots, done, holder) = (slots.clone(), Arc::clone(&done), holder.clone());
        spawn(move || {
            let mut world = Vec::new();
            let helped = slots[me].hold(&mut world, true, || {
                crate::offer_help(&holder, || None::<()>, &mut || {
                    let wrote = slots[1 - me].call(true, |w, _| w.push("handed call"));
                    assert_eq!(wrote, Ok(()));
                    true
                })
            });
            done[me].store(true, Ordering::Release);
            holder.wake();
            while !done.iter().all(|d| d.load(Ordering::Acquire)) {
                slots[me].serve(&mut world, true);
                std::thread::yield_now();
            }
            (helped.ran, world)
        })
    });
    while crate::sync::lock(&crate::bell::bell().helps).len() < 2 {
        std::thread::yield_now();
    }
    owner_wait(Wait::PluginLock, || {
        done.iter().all(|d| d.load(Ordering::Acquire)).then_some(())
    });
    end_leases();
    for waiter in waiters {
        assert_eq!(waiter.join().expect("a waiter"), (true, vec!["handed call"]));
    }
}

/// A thread lends its world to a caller that is done with it but keeps the lease, and runs a call
/// of that caller inside the lend's wait. The call waits for a thread that wants the lent world:
/// the wait inside the call takes it back.
#[test]
fn a_call_handed_to_a_lender_takes_the_idle_lent_world_back() {
    let a = Arc::new(Slot::<Log>::new("a"));
    let (asks, done) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let holder = waker();
    let other = {
        let (a, asks, done) = (Arc::clone(&a), Arc::clone(&asks), Arc::clone(&done));
        let holder = holder.clone();
        spawn(move || {
            while !asks.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            let wrote = a.call(false, |w, _| w.push("other"));
            end_leases();
            done.store(true, Ordering::Release);
            holder.wake();
            wrote
        })
    };
    let borrower = {
        let (a, asks, done) = (Arc::clone(&a), Arc::clone(&asks), Arc::clone(&done));
        spawn(move || {
            let wrote = a.call(false, |w, _| w.push("borrower"));
            let helped = crate::offer_help(&holder, || None::<()>, &mut || {
                asks.store(true, Ordering::Release);
                owner_wait(Wait::PluginLock, || {
                    done.load(Ordering::Acquire).then_some(())
                });
                true
            });
            end_leases();
            (wrote, helped.ran)
        })
    };
    let mut world = Vec::new();
    a.hold(&mut world, true, || {
        owner_wait(Wait::PluginLock, || {
            done.load(Ordering::Acquire).then_some(())
        });
    });
    assert_eq!(borrower.join().expect("the borrower"), (Ok(()), true));
    assert_eq!(other.join().expect("the other thread"), Ok(()));
    assert_eq!(world, ["borrower", "other"]);
}
