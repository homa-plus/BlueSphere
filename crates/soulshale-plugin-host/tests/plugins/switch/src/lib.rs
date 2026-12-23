//! The plugin of `tests/switch.rs`: every call it gets writes a line into the folder of
//! `SOULSHALE_SWITCH_OUT`, so the test sees which calls come before and after it is turned off.

#![forbid(unsafe_code)]
#![allow(
    clippy::panic,
    reason = "a test plugin: it crashes when it is asked to"
)]

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use soulshale_plugin::Owner;
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::{every, run_on};

/// How often this library was loaded: 1 in every fresh copy.
static LOADS: AtomicU32 = AtomicU32::new(0);

fn folder() -> PathBuf {
    std::env::var_os("SOULSHALE_SWITCH_OUT").map_or_else(PathBuf::new, PathBuf::from)
}

fn note(line: &str) {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder().join("calls.txt"));
    if let Ok(mut file) = file {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

struct Switchy;

impl ConcurrentPlugin for Switchy {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        note(&format!(
            "load {}",
            LOADS.fetch_add(1, Ordering::Relaxed) + 1
        ));
        load.on::<event::PlayerChat>().handle(|_, _, e| {
            let message = e.text().to_owned();
            note(&format!("chat {message}"));
            if message == "slow" {
                while !folder().join("go").exists() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                note("slow ended");
            }
            if message == "crash" {
                run_on(Owner::Global, 0, |_| panic!("asked to"))?;
            }
            Ok(())
        })?;
        load.command(Command::literal("switchy").executes(|_, _, _| Ok(1)))?;
        Ok(Switchy)
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        note("enable");
        every(Owner::Global, 0, 1, |_| {
            note("task");
            Ok(())
        })?;
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        note("disable");
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent Switchy);
