//! The holds of plugins' chunk requests in the host.

use super::*;

/// A plugin has at most `MAX_HOLDS` chunk holds: a release, a request that ended without its chunk
/// and the unload of the world make room. A disabled plugin's holds end in the world.
#[test]
fn chunk_holds_are_bounded_and_end_with_their_plugin() {
    use soulshale_abi::chunks::{ChunkRequestSpec, chunk_limits::MAX_HOLDS, chunk_request_flag};
    extern "C" fn run(_: *mut std::ffi::c_void, _: abi::Ctx) -> abi::Status {
        status::OK
    }
    let server = Server {
        two_worlds: true,
        ..Server::default()
    };
    let (host, plugin, server) = host_with(server);
    let tasks = &host.inner.tasks;
    let request = |world| {
        let spec = ChunkRequestSpec {
            size: abi::size_of::<ChunkRequestSpec>(),
            run,
            drop: None,
            user: std::ptr::null_mut(),
        };
        let hold = chunk_request_flag::HOLD;
        let asked = tasks.request_chunk(&host.inner, &plugin, world, (0, 0), hold, &spec);
        asked.map_err(|e| e.code)
    };
    let released = || std::mem::take(&mut *server.released.lock().expect("released"));
    let ids: Vec<u64> = (0..MAX_HOLDS).map(|_| request(WORLD).unwrap()).collect();
    assert_eq!(request(WORLD), Err(status::LIMIT));
    tasks.release_chunk(&host.inner, plugin.local, ids[0], false);
    tasks.release_chunk(&host.inner, plugin.local, ids[0], false);
    tasks.release_chunk(&host.inner, plugin.local + 1, ids[1], false);
    assert_eq!(released(), [ids[0]], "once, and only by its plugin");
    request(WORLD).unwrap();
    let done = |token, held| {
        let done = [crate::ChunkRequestDone { token, held }];
        host.chunk_requests_done(&mut Lent { whole: true }, &done);
    };
    done(ids[1], true);
    assert_eq!(request(WORLD), Err(status::LIMIT), "it holds its chunk");
    done(ids[2], false);
    request(WORLD).unwrap();
    assert_eq!(request(OTHER), Err(status::LIMIT));
    server.unloaded.store(true, Ordering::Relaxed);
    let last = request(OTHER).unwrap();
    assert_eq!(released(), [0; 0]);
    tasks.drop_plugin(&host.inner, plugin.local);
    assert_eq!(released(), [last]);
}
