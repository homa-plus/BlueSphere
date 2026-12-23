/// The readings start with the first call and need no tick, so they go on in a paused server.
#[test]
#[cfg(target_os = "linux")]
fn plugins_read_the_memory_and_cpu_use() {
    use soulshale_plugin_host::api::{Caller, ServerGlobal as _};
    let dir = std::env::temp_dir().join("soulshale-no-server-folder");
    let constants =
        super::Constants::new(&soulshale_config::Config::peek(&dir).expect("the defaults"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let read = loop {
        let read = constants.resources(&Caller::server()).unwrap();
        if read.cpu_used >= 0.0 {
            break read;
        }
        assert!(std::time::Instant::now() < deadline, "{read:?}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(read.memory_used > 1 << 20, "{read:?}");
    assert!(
        read.memory_limit == -1 || read.memory_limit > 1 << 20,
        "{read:?}"
    );
    assert!(read.cpu_cores > 0.0, "{read:?}");
}
