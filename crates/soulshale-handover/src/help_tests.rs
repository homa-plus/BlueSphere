//! Lock waiters whose lock's holder waits for them: the calls they hand to it, and the waits
//! that end without the lock.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{HelpLock, Log, spawn};
use crate::{
    Refused, Slot, Wait, end_leases, offer_help, owner_wait, owner_wait_or_refuse, thread_token,
    waker,
};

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
                owner_wait_or_refuse(Wait::PluginLock, &holder, || lock.try_lock())
                    .map(|()| thread_token())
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
    assert_eq!(ran_on, Some(thread_token()));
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
                owner_wait_or_refuse(Wait::PluginLock, &other, || lock.try_lock())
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
                offer_help(&holder, || None::<()>, &mut || {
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
        assert_eq!(
            waiter.join().expect("a waiter"),
            (true, vec!["handed call"])
        );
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
            let helped = offer_help(&holder, || None::<()>, &mut || {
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

/// As above, but the call handed to the lender uses the lent world itself: it gets it, as its
/// caller only keeps the lease. A caller in the middle of a call on that world keeps it.
#[test]
fn a_call_handed_to_a_lender_uses_the_idle_lent_world() {
    for in_call in [false, true] {
        let a = Arc::new(Slot::<Log>::new("a"));
        let done = Arc::new(AtomicBool::new(false));
        let holder = waker();
        let borrower = {
            let (a, done) = (Arc::clone(&a), Arc::clone(&done));
            spawn(move || {
                let mut handed = None;
                let mut hand_over = || {
                    offer_help(&holder, || None::<()>, &mut || {
                        handed = Some(a.call(false, |w, _| w.push("handed call")));
                        true
                    })
                    .ran
                };
                let ran = a.call(false, |w, _| {
                    w.push("borrower");
                    in_call && hand_over()
                });
                let ran = ran.map(|ran| ran || hand_over());
                let after = a.call(false, |w, _| w.push("borrower again"));
                end_leases();
                done.store(true, Ordering::Release);
                holder.wake();
                (ran, handed, after)
            })
        };
        let mut world = Vec::new();
        a.hold(&mut world, true, || {
            owner_wait(Wait::PluginLock, || {
                done.load(Ordering::Acquire).then_some(())
            });
        });
        let answers = borrower.join().expect("the borrower");
        if in_call {
            assert_eq!(answers, (Ok(true), Some(Err(Refused::Reentrant)), Ok(())));
            assert_eq!(world, ["borrower", "borrower again"]);
        } else {
            assert_eq!(answers, (Ok(true), Some(Ok(())), Ok(())));
            assert_eq!(world, ["borrower", "handed call", "borrower again"]);
        }
    }
}

/// A plugin's command holds the plugin's lock and has its world open; a thread that took the
/// world waits for that lock (a block it sets fires an event of the plugin) when the command
/// makes its next host call: that one waits for the world, and runs the thread's call meanwhile.
#[test]
fn a_host_call_that_waits_for_its_open_world_runs_the_takers_call() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let lock = Arc::new(HelpLock::default());
    let took = Arc::new(AtomicBool::new(false));
    lock.lock();
    let holder = waker();
    let taker = {
        let (slot, lock, took) = (Arc::clone(&slot), Arc::clone(&lock), Arc::clone(&took));
        spawn(move || {
            slot.call(false, |w, _| {
                w.push("taker's call");
                took.store(true, Ordering::Release);
                lock.run(&holder, || ())
            })
        })
    };
    let mut world = Vec::new();
    slot.open(&mut world, true, || {
        crate::away(|| {
            while !took.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            let host_call = crate::back();
            slot.call(false, |w, _| w.push("host call"))
                .expect("its own world");
            drop(host_call);
        });
    });
    lock.unlock();
    assert_eq!(taker.join().expect("taker"), Ok(thread_token()));
    assert_eq!(world, ["taker's call", "host call"]);
}
