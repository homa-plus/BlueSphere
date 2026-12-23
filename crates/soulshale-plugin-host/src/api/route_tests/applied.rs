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
