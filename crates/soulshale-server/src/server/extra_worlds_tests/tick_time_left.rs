//! The time plugins have left in the tick, over real ticks in both tick modes.

use super::*;
use soulshale_plugin_host::ServerHost;

fn asks_over_ticks(name: &str, toml: &str) {
    let (dir, mut server) = start(name, toml);
    let services = server.services();
    let world = services.current_handle(0).expect("the overworld");
    let clock = server.global.ticking.clock;
    // Plugins that are enabled at the start ask before the first tick.
    assert_eq!(services.tick_time_left(world, false), Ok(0));
    let length = 50_000_000;
    for _ in 0..3 {
        let now = clock.now();
        server.next_tick = now + length;
        let ticking = &server.global.ticking;
        ticking.tick_left.schedule(server.next_tick, length, now);
        server.tick_server();
    }
    // The world phase and the overworld's own tick were measured.
    let overworld = server.global.world.dimensions.tick_left(WorldId(0));
    assert!(overworld.expect("the overworld").whole() > 0);
    // Between ticks: until the next one is due.
    server.global.ticking.tick_left.schedule(u64::MAX, 0, 0);
    let left = services.tick_time_left(world, false).expect("an answer");
    assert!(left > u64::MAX / 2, "{left}");
    server.global.ticking.tick_left.schedule(clock.now(), 0, 0);
    assert_eq!(services.tick_time_left(world, false), Ok(0));
    // A callback without a world on another thread is not the global owner's.
    let elsewhere = std::sync::OnceLock::new();
    std::thread::scope(|s| {
        s.spawn(|| elsewhere.set(services.tick_time_left(world, false)));
    });
    assert_eq!(elsewhere.get(), Some(&Err(status::WRONG_OWNER)));
    let gone = WorldHandle {
        generation: world.generation + 1,
        ..world
    };
    assert_eq!(services.tick_time_left(gone, true), Err(status::NOT_FOUND));
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn plugins_ask_for_the_time_left_with_sequential_worlds() {
    asks_over_ticks("time-left", "");
}

#[test]
fn plugins_ask_for_the_time_left_with_parallel_worlds() {
    asks_over_ticks(
        "time-left-parallel",
        "[performance.tick]\nparallel-dimensions = true\n",
    );
}
