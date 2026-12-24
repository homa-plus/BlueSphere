//! How much of the running tick plugins may still use (`soulshale.worlds` `tick_time_left`).
//!
//! The tick loop ([`TickClock`]) and each world ([`WorldClock`], in its slot of
//! [`Dimensions`](crate::dimensions::Dimensions)) publish a few times per tick; a plugin's call
//! reads them without a lock. Each value has one writing thread, and a reader that sees one
//! value of the last step and one of this gets a slightly older answer: it is advice.

use std::cell::Cell;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

/// Ticks a [`Lately`] looks back.
const TICKS: usize = 20;

/// How long a part of the tick lately takes: the mean of its last [`TICKS`] runs, but at least
/// the last one, so a slow tick counts at once.
#[derive(Debug, Default)]
struct Lately {
    runs: [AtomicU64; TICKS],
    count: AtomicU64,
    nanos: AtomicU64,
}

impl Lately {
    /// Records a run; only the owner of the measured part calls it.
    fn record(&self, nanos: u64) {
        let count = self.count.load(Relaxed);
        let index = usize::try_from(count % TICKS as u64).unwrap_or(0);
        if let Some(slot) = self.runs.get(index) {
            slot.store(nanos, Relaxed);
        }
        self.count.store(count + 1, Relaxed);
        let sum: u64 = self.runs.iter().map(|r| r.load(Relaxed)).sum();
        let mean = sum / (count + 1).min(TICKS as u64);
        self.nanos.store(mean.max(nanos), Relaxed);
    }

    fn get(&self) -> u64 {
        self.nanos.load(Relaxed)
    }
}

/// No tick runs (or only a held one, without worlds).
const BETWEEN: u8 = 0;
/// A tick runs, its worlds have not started.
const BEFORE_WORLDS: u8 = 1;
/// The worlds tick.
const WORLDS: u8 = 2;
/// The server's work after the worlds.
const AFTER_WORLDS: u8 = 3;

/// What the tick loop publishes. Times are nanoseconds of the server's
/// [`Clock`](crate::clock::Clock), and every method takes the current one.
#[derive(Debug, Default)]
pub struct TickClock {
    phase: AtomicU8,
    /// The number of the running or last tick.
    tick: AtomicU64,
    /// When the next tick is due.
    due: AtomicU64,
    /// When plugins should stop in this tick; 0: they get no time in it.
    stop: AtomicU64,
    /// When the running phase began.
    began: AtomicU64,
    /// Worlds that tick one after another: how long the ones still to come take.
    to_come: AtomicU64,
    /// The world phase: the slowest world, or all of them one after another.
    worlds: Lately,
    /// The server's work after the worlds.
    after: Lately,
}

/// What a world publishes about its ticks ([`TickClock`]).
#[derive(Debug, Default)]
pub struct WorldClock {
    /// The number of its running or last tick, times two; plus one while it runs.
    tick: AtomicU64,
    began: AtomicU64,
    /// When the plugins' tasks of the running tick were done; 0 before.
    tasks_done: AtomicU64,
    /// A tick from the end of the plugins' tasks on.
    rest: Lately,
    /// A whole tick.
    whole: Lately,
}

thread_local! {
    /// Whether this thread runs a server's ticks ([`enter_server_thread`]).
    static SERVER_THREAD: Cell<bool> = const { Cell::new(false) };
}

/// The calling thread runs a server's ticks from now on, or starts the server that will.
pub fn enter_server_thread() {
    SERVER_THREAD.set(true);
}

/// Whether the calling thread runs a server's ticks.
pub fn on_server_thread() -> bool {
    SERVER_THREAD.get()
}

impl TickClock {
    /// The next tick of `length` nanoseconds (0 while sprinting) runs now; the one after it is
    /// due at `due`. Plugins get 80 % of its length: the server sheds load when ticks take
    /// more. A tick that starts late gets none, so the server catches up; 2 % are the
    /// inaccuracy of the wait for it.
    pub fn schedule(&self, due: u64, length: u64, now: u64) {
        let start = due.saturating_sub(length);
        let late = length == 0 || now.saturating_sub(start) > length / 50;
        let stop = if late { 0 } else { start + length / 5 * 4 };
        self.due.store(due, Relaxed);
        self.stop.store(stop, Relaxed);
    }

    /// Tick number `tick` begins on this thread.
    pub fn tick_began(&self, tick: u64) {
        enter_server_thread();
        self.tick.store(tick, Relaxed);
        self.phase.store(BEFORE_WORLDS, Relaxed);
    }

    /// The worlds start to tick.
    pub fn worlds_began(&self, now: u64) {
        self.to_come.store(0, Relaxed);
        self.began.store(now, Relaxed);
        self.phase.store(WORLDS, Relaxed);
    }

    /// Worlds that tick one after another: how long the ones after the next one take.
    pub fn set_to_come(&self, nanos: u64) {
        self.to_come.store(nanos, Relaxed);
    }

    /// Every world ticked.
    pub fn worlds_ended(&self, now: u64) {
        self.worlds
            .record(now.saturating_sub(self.began.load(Relaxed)));
        self.began.store(now, Relaxed);
        self.phase.store(AFTER_WORLDS, Relaxed);
    }

    /// The tick is over, also one that was held before its worlds.
    pub fn tick_ended(&self, now: u64) {
        if self.phase.swap(BETWEEN, Relaxed) == AFTER_WORLDS {
            self.after
                .record(now.saturating_sub(self.began.load(Relaxed)));
        }
    }

    /// The nanoseconds a callback of `world`, or one of the global owner, should use at most
    /// from `now` on. `server`: it runs on the thread of the server's ticks.
    pub fn left(&self, world: &WorldClock, server: bool, now: u64) -> u64 {
        let until_due = || self.due.load(Relaxed).saturating_sub(now);
        // The time until `stop` when the tick goes on for `rest` after `from`.
        let until_stop = |from: u64, rest: u64| {
            let end = from.saturating_add(rest).max(now);
            self.stop.load(Relaxed).saturating_sub(end)
        };
        let after = self.after.get();
        match self.phase.load(Relaxed) {
            BEFORE_WORLDS if server => until_stop(now, self.worlds.get().saturating_add(after)),
            WORLDS if world.ticking() => {
                let later = self.to_come.load(Relaxed).saturating_add(after);
                let from = match world.tasks_done.load(Relaxed) {
                    0 => now,
                    done => done,
                };
                let end = from.saturating_add(world.rest.get()).max(now);
                until_stop(end, later)
            }
            // Another world's turn.
            WORLDS if server => 0,
            AFTER_WORLDS if server => until_stop(self.began.load(Relaxed), after),
            // On the world's own thread, before its tick.
            BEFORE_WORLDS | WORLDS if !world.ticked(self.tick.load(Relaxed)) => {
                until_stop(now, world.whole.get().saturating_add(after))
            }
            _ => until_due(),
        }
    }
}

impl WorldClock {
    /// The world begins tick number `tick`; `tasks_done`: the plugins' tasks of this tick ran
    /// before it (the joint input phase).
    pub fn began(&self, tick: u64, tasks_done: bool, now: u64) {
        self.began.store(now, Relaxed);
        self.tasks_done
            .store(if tasks_done { now } else { 0 }, Relaxed);
        self.tick.store(tick * 2 + 1, Relaxed);
    }

    /// The plugins' tasks ran; nothing outside of the world's tick (the joint input phase).
    pub fn tasks_done(&self, now: u64) {
        if self.ticking() {
            self.tasks_done.store(now, Relaxed);
        }
    }

    /// The world's tick is over.
    pub fn ended(&self, now: u64) {
        self.rest
            .record(now.saturating_sub(self.tasks_done.load(Relaxed)));
        self.whole
            .record(now.saturating_sub(self.began.load(Relaxed)));
        self.tick.store(self.tick.load(Relaxed) & !1, Relaxed);
    }

    /// How long a tick of the world lately takes.
    pub fn whole(&self) -> u64 {
        self.whole.get()
    }

    fn ticking(&self) -> bool {
        self.tick.load(Relaxed) & 1 == 1
    }

    /// Whether its tick number `tick` is over.
    fn ticked(&self, tick: u64) -> bool {
        self.tick.load(Relaxed) == tick * 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;
    const TICK: u64 = 50 * MS;

    /// Runs tick number `tick` from `start` on: 1 ms before the worlds, `worlds` one after
    /// another or at once (each 1 ms of plugin tasks, then its rest), 2 ms after them.
    fn run(clock: &TickClock, worlds: &[(&WorldClock, u64)], parallel: bool, tick: u64) {
        let start = tick * TICK;
        clock.schedule(start + TICK, TICK, start);
        clock.tick_began(tick);
        let mut now = start + MS;
        clock.worlds_began(now);
        let mut end = now;
        for (world, rest) in worlds {
            world.began(tick, false, now);
            world.tasks_done(now + MS);
            world.ended(now + MS + rest);
            end = end.max(now + MS + rest);
            if !parallel {
                now = end;
            }
        }
        clock.worlds_ended(end);
        clock.tick_ended(end + 2 * MS);
    }

    #[test]
    fn a_world_gets_what_its_rest_and_the_work_after_the_worlds_leave() {
        let (clock, a, b) = <(TickClock, WorldClock, WorldClock)>::default();
        run(&clock, &[(&a, 5 * MS), (&b, 20 * MS)], true, 1);
        let start = 2 * TICK;
        clock.schedule(start + TICK, TICK, start);
        clock.tick_began(2);
        // A global task: less the slowest world (1 + 20 ms) and the 2 ms after the worlds.
        assert_eq!(clock.left(&a, true, start + MS), (40 - 1 - 21 - 2) * MS);
        // A task of a world whose thread did not start its tick yet: less that whole tick.
        assert_eq!(clock.left(&a, false, start + MS), (40 - 1 - 6 - 2) * MS);
        clock.worlds_began(start + MS);
        assert_eq!(clock.left(&a, false, start + MS), (40 - 1 - 6 - 2) * MS);
        a.began(2, false, start + MS);
        b.began(2, false, start + MS);
        // Tasks in the worlds: the other world takes nothing.
        assert_eq!(clock.left(&a, false, start + 2 * MS), (40 - 2 - 5 - 2) * MS);
        assert_eq!(
            clock.left(&b, false, start + 2 * MS),
            (40 - 2 - 20 - 2) * MS
        );
        // Events after the tasks: the rest passes meanwhile, and takes longer than lately.
        a.tasks_done(start + 10 * MS);
        assert_eq!(clock.left(&a, false, start + 12 * MS), (40 - 15 - 2) * MS);
        assert_eq!(clock.left(&a, false, start + 20 * MS), (40 - 20 - 2) * MS);
        assert_eq!(clock.left(&a, false, start + 39 * MS), 0);
        // World `a` is done while `b` still ticks: until the next tick is due.
        a.ended(start + 20 * MS);
        assert_eq!(clock.left(&a, false, start + 21 * MS), 29 * MS);
        b.ended(start + 30 * MS);
        clock.worlds_ended(start + 30 * MS);
        assert_eq!(clock.left(&a, true, start + 31 * MS), (40 - 32) * MS);
        assert_eq!(clock.left(&a, false, start + 31 * MS), 19 * MS);
        clock.tick_ended(start + 32 * MS);
        assert_eq!(clock.left(&a, true, start + 33 * MS), 17 * MS);
        assert_eq!(clock.left(&a, true, start + 60 * MS), 0);
    }

    #[test]
    fn worlds_that_tick_one_after_another_leave_time_for_the_ones_to_come() {
        let (clock, a, b) = <(TickClock, WorldClock, WorldClock)>::default();
        run(&clock, &[(&a, 4 * MS), (&b, 9 * MS)], false, 1);
        let start = 2 * TICK;
        clock.schedule(start + TICK, TICK, start);
        clock.tick_began(2);
        assert_eq!(clock.left(&a, true, start), (40 - 15 - 2) * MS);
        clock.worlds_began(start);
        clock.set_to_come(b.whole());
        a.began(2, false, start);
        assert_eq!(clock.left(&a, true, start), (40 - 4 - 10 - 2) * MS);
        assert_eq!(clock.left(&b, true, start), 0, "not its turn");
        a.tasks_done(start);
        a.ended(start + 4 * MS);
        clock.set_to_come(0);
        b.began(2, false, start + 4 * MS);
        assert_eq!(clock.left(&b, true, start + 4 * MS), (40 - 4 - 9 - 2) * MS);
    }

    #[test]
    fn tasks_of_the_joint_input_phase_leave_time_for_the_worlds() {
        let (clock, a) = <(TickClock, WorldClock)>::default();
        run(&clock, &[(&a, 5 * MS)], true, 1);
        let start = 2 * TICK;
        clock.schedule(start + TICK, TICK, start);
        clock.tick_began(2);
        a.tasks_done(start + MS);
        assert_eq!(clock.left(&a, true, start + MS), (40 - 1 - 6 - 2) * MS);
        clock.worlds_began(start + 2 * MS);
        a.began(2, true, start + 2 * MS);
        assert_eq!(clock.left(&a, false, start + 2 * MS), (40 - 7 - 2) * MS);
    }

    #[test]
    fn late_and_sprinting_ticks_leave_nothing_and_the_rate_changes_the_length() {
        let (clock, a) = <(TickClock, WorldClock)>::default();
        let at = |due, length, now| {
            clock.schedule(due, length, now);
            clock.tick_began(1);
            let in_tick = clock.left(&a, true, now);
            clock.tick_ended(now);
            (in_tick, clock.left(&a, true, now))
        };
        // On time, within the inaccuracy of the wait, late, sprinting (due at once).
        assert_eq!(at(2 * TICK, TICK, TICK), (40 * MS, 50 * MS));
        assert_eq!(at(2 * TICK, TICK, TICK + MS), (39 * MS, 49 * MS));
        assert_eq!(at(2 * TICK, TICK, TICK + 2 * MS), (0, 48 * MS));
        assert_eq!(at(2 * TICK, TICK, 2 * TICK + MS), (0, 0));
        assert_eq!(at(TICK, 0, TICK), (0, 0));
        // `/tick rate 10`.
        assert_eq!(at(200 * MS, 100 * MS, 100 * MS), (80 * MS, 100 * MS));
    }

    #[test]
    fn a_held_tick_and_the_paused_server_wait_for_the_next_tick() {
        let (clock, a) = <(TickClock, WorldClock)>::default();
        clock.schedule(2 * TICK, TICK, TICK);
        assert_eq!(clock.left(&a, true, TICK + 3 * MS), 47 * MS);
        clock.tick_began(1);
        clock.tick_ended(TICK + 5 * MS);
        assert_eq!(clock.after.get(), 0, "nothing ran after the worlds");
        assert_eq!(clock.left(&a, true, TICK + 5 * MS), 45 * MS);
    }

    #[test]
    fn lately_is_the_mean_of_20_ticks_but_at_least_the_last() {
        let lately = Lately::default();
        for _ in 0..30 {
            lately.record(2 * MS);
        }
        lately.record(22 * MS);
        assert_eq!(lately.get(), 22 * MS, "a slow tick counts at once");
        lately.record(2 * MS);
        assert_eq!(lately.get(), 3 * MS);
        for _ in 0..19 {
            lately.record(2 * MS);
        }
        assert_eq!(lately.get(), 2 * MS);
    }
}
