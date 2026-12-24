//! Threads that ask for a world again and again: the owner goes on after each turn.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use super::{Rests, TURN, Window, lock};
use crate::{Lend, Slot, away, back};

/// A world of the tests: how often it was read.
struct Reads;

impl Lend for Reads {
    type World<'a> = u64;
}

/// Threads that read the world of a slot without a pause until they are dropped.
struct Readers {
    stop: Arc<AtomicBool>,
    /// The most lends of the owner that waited nested in each other.
    nested: Arc<AtomicU32>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Readers {
    fn start(slot: &Arc<Slot<Reads>>, count: usize) -> Readers {
        let stop = Arc::new(AtomicBool::new(false));
        let nested = Arc::new(AtomicU32::new(0));
        let read = |_| {
            let (slot, stop, nested) = (Arc::clone(slot), Arc::clone(&stop), Arc::clone(&nested));
            soulshale_platform::thread::named("endless reader".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let read = slot.call(false, |w, _| {
                            *w += 1;
                            let lender = slot.lease().and_then(|lease| lease.lender());
                            let depth = lender.map_or(0, |l| l.lending.load(Ordering::SeqCst));
                            nested.fetch_max(depth, Ordering::Relaxed);
                        });
                        if read.is_err() {
                            break;
                        }
                    }
                })
                .expect("spawn")
        };
        let threads = (0..count).map(read).collect();
        Readers {
            stop,
            nested,
            threads,
        }
    }

    /// Ends them; the slot must be closed or served no more.
    fn end(self, slot: &Slot<Reads>) -> u32 {
        self.stop.store(true, Ordering::Relaxed);
        slot.close();
        for thread in self.threads {
            thread.join().expect("a reader");
        }
        self.nested.load(Ordering::Relaxed)
    }
}

/// The mailbox of a world's thread: its waker's tasks and what else it is sent, in order.
#[test]
fn an_owner_gets_to_its_other_work_while_threads_read_without_a_pause() {
    for count in [1, 4] {
        let slot = Arc::new(Slot::<Reads>::new("a"));
        let (mailbox, messages) = mpsc::channel();
        let wake = std::sync::Mutex::new(mailbox.clone());
        slot.wake_with(move || {
            let _ = wake.lock().expect("mailbox").send("serve");
        });
        let readers = Readers::start(&slot, count);
        let (mut world, mut ticks, mut turns) = (0, 0, 0);
        mailbox.send("tick").expect("the mailbox");
        while ticks < 100 || turns < 100 {
            let message = messages.recv_timeout(Duration::from_secs(20));
            match message.expect("the readers wake the owner") {
                "tick" => {
                    ticks += 1;
                    slot.serve_in_tick(&mut world, true);
                    mailbox.send("tick").expect("the mailbox");
                }
                _ => {
                    turns += 1;
                    slot.serve(&mut world, true);
                }
            }
        }
        // One wake-up of the owner waits at most, so a tick comes after each turn.
        assert!(turns <= ticks + 1, "{turns} turns in {ticks} ticks");
        assert!(world >= turns, "{world} reads in {turns} turns");
        // Each lend ends before the next begins, however many threads wait.
        assert_eq!(readers.end(&slot), 1);
    }
}

#[test]
fn a_caller_not_served_yet_gets_its_call_while_others_rest() {
    let slot = Arc::new(Slot::<Reads>::new("a"));
    let mut world = 0;
    let call = |slot: &Arc<Slot<Reads>>| {
        let slot = Arc::clone(slot);
        soulshale_platform::thread::named("reader".into())
            .spawn(move || slot.call(false, |w, _| *w += 1))
            .expect("spawn")
    };
    let first = call(&slot);
    while !first.is_finished() {
        slot.serve_in_tick(&mut world, false);
        std::thread::yield_now();
    }
    // Whoever was served rests for a long time now.
    lock(&slot.core.state).rests.plain.until = u64::MAX - 1;
    let second = call(&slot);
    while !second.is_finished() {
        slot.serve_in_tick(&mut world, false);
        std::thread::yield_now();
    }
    assert_eq!(world, 2);
}

#[test]
fn callers_rest_for_a_multiple_of_the_time_they_had() {
    let mut window = Window::default();
    window.served(1, [100, 110], 9);
    assert_eq!(window.ready_at(1, 150), 200);
    assert_eq!(window.ready_at(2, 150), 0);
    // The rests of one window add up, so many callers get no more of the tick than one.
    window.served(2, [150, 160], 9);
    assert_eq!(window.ready_at(1, 200), 290);
    assert_eq!(window.ready_at(2, 200), 290);
    assert_eq!(window.ready_at(1, 290), 0);
    window.served(1, [300, 310], 9);
    assert_eq!(window.ready_at(2, 320), 0);
    assert_eq!(window.ready_at(1, 320), 400);
}

#[test]
fn a_new_turn_between_ticks_ends_the_rests() {
    let slot = Slot::<Reads>::new("a");
    lock(&slot.core.state).rests = Rests {
        plain: Window {
            until: u64::MAX,
            served: vec![1],
        },
        awaited: Window::default(),
    };
    let reader = Arc::new(slot);
    let caller = {
        let slot = Arc::clone(&reader);
        soulshale_platform::thread::named("reader".into())
            .spawn(move || slot.call(false, |w, _| *w += 1))
            .expect("spawn")
    };
    let mut world = 0;
    while !caller.is_finished() {
        reader.serve(&mut world, true);
        std::thread::yield_now();
    }
    assert_eq!(lock(&reader.core.state).rests.plain.until, 0);
}

#[test]
fn a_host_call_gets_its_open_world_back_from_threads_that_read_without_a_pause() {
    let slot = Arc::new(Slot::<Reads>::new("a"));
    let readers = Readers::start(&slot, 4);
    let mut world = 0;
    slot.open(&mut world, true, || {
        away(|| {
            for _ in 0..200 {
                let _host_call = back();
            }
            std::thread::sleep(TURN);
            let _host_call = back();
        });
    });
    readers.end(&slot);
    assert!(world > 0);
}
