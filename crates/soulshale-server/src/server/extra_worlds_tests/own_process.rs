//! Tests with a linked plugin: the SDK connects one plugin per process, and `cargo test` runs
//! every test of this crate in the same one.

use soulshale_platform::env::var_os;
use soulshale_platform::process::{Command, program};

/// Set in the process of a single test.
const CHILD: &str = "SOULSHALE_LINKED_PLUGIN_TEST";

/// Whether this process runs only the calling test, `name` in `module` (its `module_path!()`).
/// If not, the test ran in a process of its own and passed there; a failure fails it here.
pub(super) fn is_own(module: &str, name: &str) -> bool {
    // `cargo nextest` starts a process for every test.
    if var_os(CHILD).is_some() || var_os("NEXTEST").is_some() {
        return true;
    }
    let (_, module) = module.split_once("::").expect("a module of this crate");
    let output = Command::new(program().expect("this test"))
        .args(["--exact", &format!("{module}::{name}"), "--nocapture"])
        .env(CHILD, "1")
        .output()
        .expect("the test runs again");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{text}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}
