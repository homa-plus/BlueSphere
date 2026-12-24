//! Who may ask how much of a tick is left: callbacks of the world and of the global owner,
//! everybody else is refused at once, without asking the world's owner.

use super::*;
use crate::api::worlds::WorldsHost;

#[test]
fn only_the_world_and_the_global_owner_learn_the_time_left_in_a_tick() {
    let (host, plugin, server) = host();
    let ask = |ctx: &mut CallCtx<'_, '_>, world| {
        let call = crate::api::HostCall {
            inner: &host.inner,
            plugin: &plugin,
        };
        call.tick_time_left(ctx, world).map_err(|e| e.code)
    };
    let mut world = Lent { whole: true };
    let mut own = CallCtx::new(Some(&mut world), &plugin);
    // The test server answers 1 for a callback of the world and 2 for one without a world.
    assert_eq!(ask(&mut own, WORLD), Ok(1));
    assert_eq!(ask(&mut own, OTHER), Err(status::WRONG_OWNER));
    assert_eq!(ask(&mut CallCtx::new(None, &plugin), WORLD), Ok(2));
    let mut thread = CallCtx::thread(&plugin);
    assert_eq!(ask(&mut thread, WORLD), Err(status::WRONG_OWNER));
    assert!(server.asked.lock().expect("asked").is_empty());
}
