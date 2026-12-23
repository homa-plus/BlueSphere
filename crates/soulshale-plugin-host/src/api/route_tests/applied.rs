//! What a world learns of the writes made on it ([`Owned::wrote`]).

use std::cell::Cell;

use soulshale_abi::Uuid;

use super::*;

/// The own world of a player, counting the writes it learns of ([`Owned::wrote`]).
struct Home(Cell<u32>);

impl Owned for Home {
    fn handle(&self) -> WorldHandle {
        OTHER
    }

    fn owns(&self, subject: &Subject) -> bool {
        is_player_in(subject, OTHER.index)
    }

    fn wrote(&self, _entity: Uuid) {
        self.0.set(self.0.get() + 1);
    }
}

no_functions!(Home);

/// The world learns of every write to an entity that applied, not of one it refused: what it
/// publishes for the other worlds then has the write.
#[test]
fn a_world_learns_of_the_writes_to_its_entities() {
    let (_host, plugin, _server) = host();
    let mut home = Home(Cell::new(0));
    let player = player_in(OTHER.index);
    let mut ctx = CallCtx::new(Some(&mut home), &plugin);
    assert!(on_owner(&mut ctx, &player, |_| Ok(())).is_ok());
    assert!(on_owner_or_queue(&mut ctx, &player, |_| Ok(()), queue_nothing).is_ok());
    assert!(on_owner(&mut ctx, &player, port_write).is_err());
    drop(ctx);
    assert_eq!(home.0.get(), 2);
}

/// Who a write that applies at the end of a step belongs to: the plugin that is asked for, its
/// key of persistent data, whether its build stopped, whether it runs for a child plugin.
type Belongs = (Option<String>, Option<String>, bool, bool);

fn belongs() -> Belongs {
    (
        api::calling_plugin_id(),
        api::persistent::key("coins").ok(),
        api::calling_build_stopped(),
        api::calling_sandboxed(),
    )
}

/// A queued write runs when no callback of its plugin does. It still is the plugin's, also when
/// that was turned off in between, and knows then that its build is gone.
#[test]
fn a_queued_write_keeps_its_plugin_and_its_build() {
    let (host, plugin, _server) = host();
    let other = plugin_named(&host, "other", None);
    let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
    let mut step = Step {
        handle: OTHER,
        behind: &behind,
    };
    let seen = Arc::new(CheckedMutex::new("test.belongs", Vec::<Belongs>::new()));
    let queue = |step: &mut Step<'_>, by: &Plugin| {
        let mut ctx = CallCtx::new(Some(step), by);
        let raw = ctx.as_raw();
        let seen = Arc::clone(&seen);
        let answer = api::write_or_queue(
            raw,
            Subject::World(OTHER),
            port_write,
            |_, _| {
                let write: write_behind::QueuedWrite = Box::new(move |_| {
                    seen.lock().expect("seen").push(belongs());
                    Ok(())
                });
                Ok(((), (None, Vec::new(), write)))
            },
            Ok,
        );
        assert!(answer.is_ok());
    };
    api::run_sandboxed(true, || queue(&mut step, &other));
    queue(&mut step, &plugin);
    host.inner.unload(&plugin);
    assert_eq!(belongs(), (None, None, false, false));
    behind.apply(&mut step, true, None);
    let of = |id: &str, stopped, sandboxed| {
        let key = Some(format!("{id}:coins"));
        (Some(id.to_owned()), key, stopped, sandboxed)
    };
    assert_eq!(
        *seen.lock().expect("seen"),
        [of("other", false, true), of("gate", true, false)]
    );
}
