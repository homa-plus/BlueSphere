//! Guards of the pool's priority rule: what tick threads call never waits for a lock that the
//! workers (at the lowered priority) or the plugin threads take.

use std::sync::mpsc;
use std::time::Duration;

use super::*;

/// Holds the locks of the workers' and the plugin threads' queues, as a worker preempted while
/// it holds them would, and checks that every call of a tick thread still returns.
#[test]
fn tick_side_calls_never_wait_for_a_worker_lock() {
    let pool = Arc::new(ComputePool::new(2).expect("pool"));
    let (ran, runs) = mpsc::channel::<()>();
    let background = pool
        .shared
        .background
        .sorted
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let plugin = pool
        .shared
        .plugin
        .sorted
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (done, finished) = mpsc::channel();
    let tick = Arc::clone(&pool);
    let tick_thread = soulshale_platform::thread::named("tick side".into())
        .spawn(move || {
            for priority in 0..100 {
                let ran = ran.clone();
                tick.spawn_background(
                    priority,
                    Box::new(move || {
                        let _ = ran.send(());
                    }),
                );
            }
            let ran2 = ran.clone();
            tick.spawn_plugin(
                0,
                Box::new(move || {
                    let _ = ran2.send(());
                }),
            );
            tick.spawn_urgent(Box::new(move || {
                let _ = ran.send(());
            }));
            while tick.help() {}
            let reserved = tick.reserve_gang(1);
            tick.spawn_gang(Vec::new(), reserved);
            done.send(()).expect("send");
        })
        .expect("thread");
    finished
        .recv_timeout(Duration::from_secs(30))
        .expect("a tick-side call waited for a worker's lock");
    drop((background, plugin));
    tick_thread.join().expect("join");
    for _ in 0..102 {
        runs.recv_timeout(Duration::from_secs(30)).expect("job ran");
    }
    pool.shutdown();
}

/// Jobs still run in priority order once the workers get them.
#[test]
fn background_jobs_run_lowest_priority_first() {
    let pool = ComputePool::new(1).expect("pool");
    let (gate_tx, gate_rx) = mpsc::channel::<()>();
    // Keeps the one worker busy until all jobs are queued.
    pool.spawn_background(
        0,
        Box::new(move || {
            let _ = gate_rx.recv();
        }),
    );
    let (tx, rx) = mpsc::channel();
    for priority in [5_u32, 1, 3, 2, 4] {
        let tx = tx.clone();
        pool.spawn_background(
            priority,
            Box::new(move || {
                let _ = tx.send(priority);
            }),
        );
    }
    gate_tx.send(()).expect("send");
    let order: Vec<u32> = (0..5)
        .map(|_| rx.recv_timeout(Duration::from_secs(30)).expect("job ran"))
        .collect();
    assert_eq!(order, [1, 2, 3, 4, 5]);
    pool.shutdown();
}

/// A worker at the lowered priority may not get a core for minutes on a busy host: the shutdown
/// runs what is queued itself and leaves such a worker's job to the end of the process.
#[test]
fn shutdown_does_not_wait_for_a_starved_worker() {
    let limits = crate::budget::Limits {
        cpu: 4.0,
        cpu_source: "test",
        allowed_cpus: 4.0,
        memory: None,
        memory_source: "test",
    };
    let budget = Arc::new(Budget::new(limits, 0, true));
    assert!(budget.lowers_workers());
    let pool = ComputePool::with_budget(1, 1, budget).expect("pool");
    let (started, starts) = mpsc::channel();
    let (gate, gated) = mpsc::channel::<()>();
    pool.spawn_background(
        0,
        Box::new(move || {
            let _ = started.send(());
            let _ = gated.recv();
        }),
    );
    starts
        .recv_timeout(Duration::from_secs(30))
        .expect("the worker started");
    let (ran, runs) = mpsc::channel();
    pool.spawn_background(
        1,
        Box::new(move || {
            let _ = ran.send(());
        }),
    );
    let (done, finished) = mpsc::channel();
    let stopping = soulshale_platform::thread::named("stop".to_owned())
        .spawn(move || {
            pool.shutdown();
            let _ = done.send(());
        })
        .expect("thread");
    let ended = finished.recv_timeout(Duration::from_secs(30));
    drop(gate);
    ended.expect("the shutdown waited for a job that gets no core");
    runs.try_recv().expect("the queued job ran");
    stopping.join().expect("join");
}
