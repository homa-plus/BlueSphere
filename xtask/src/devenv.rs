//! Local development tasks and optional remote benchmark hosts.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::Result;

pub(crate) fn ab_hosts() -> Vec<String> {
    let mut hosts = Vec::new();
    for key in ["SOULSHALE_AB_HOST", "SOULSHALE_NIGHTLY_HOST"] {
        if let Ok(host) = std::env::var(key)
            && !host.is_empty()
            && !hosts.contains(&host)
        {
            hosts.push(host);
        }
    }
    hosts
}

pub(crate) fn runs_nightly(host: &str) -> bool {
    std::env::var("SOULSHALE_NIGHTLY_HOST").is_ok_and(|h| h == host)
}

/// A nested `cargo` without the variables `cargo run` set for xtask itself (`CARGO_PKG_*`,
/// `CARGO_MANIFEST_DIR`, ...). Build scripts that watch them (ring's `rerun-if-env-changed`)
/// would otherwise see other values than a plain `cargo build` of the same commit and rebuild
/// everything above them, overwriting binaries such a build made before.
pub fn cargo(root: &Path) -> Command {
    let mut cmd = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned()));
    for (key, _) in std::env::vars_os() {
        if key.to_str().is_some_and(|k| {
            k.starts_with("CARGO_PKG_")
                || matches!(
                    k,
                    "CARGO_MANIFEST_DIR"
                        | "CARGO_MANIFEST_PATH"
                        | "CARGO_MANIFEST_LINKS"
                        | "CARGO_CRATE_NAME"
                        | "CARGO_BIN_NAME"
                        | "CARGO_PRIMARY_PACKAGE"
                )
        }) {
            cmd.env_remove(key);
        }
    }
    cmd.current_dir(root);
    cmd
}

/// Runs a command and fails if it does not succeed.
pub fn run(cmd: &mut Command) -> Result<()> {
    let status = cmd.status().map_err(|e| format!("{cmd:?}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{cmd:?} failed: {status}"))
    }
}

/// Runs this command again through the program `HEAVY_RUN_GATE` names (`<gate> run <command>`)
/// and returns its status; `None` without one. For machines shared with other heavy work: the
/// gate starts a command that runs servers once there is room for them.
pub fn through_gate(args: &[&str]) -> Option<ExitCode> {
    let gate = std::env::var_os("HEAVY_RUN_GATE").filter(|gate| !gate.is_empty())?;
    let status = std::env::current_exe().and_then(|xtask| {
        Command::new(&gate)
            .arg("run")
            .arg(xtask)
            .args(args)
            .env_remove("HEAVY_RUN_GATE")
            .status()
    });
    Some(match status {
        Ok(status) => ExitCode::from(
            status
                .code()
                .and_then(|c| u8::try_from(c).ok())
                .unwrap_or(1),
        ),
        Err(e) => {
            eprintln!("error: {}: {e}", gate.display());
            ExitCode::FAILURE
        }
    })
}

/// Builds programs to run on this machine: `cargo build --profile <profile> <args>`, which has to
/// leave the files `programs` in the returned output directory of the profile. A shared build
/// machine does the work where the command `buildbox-run` exists: it builds this checkout there,
/// puts the programs where a build here would, and builds here itself when that machine is not
/// available. Checks (`SOULSHALE_CHECK=1`) build where they run, in the target directory they
/// keep warm.
pub fn build_programs(
    root: &Path,
    profile: &str,
    args: &[&str],
    programs: &[&str],
) -> Result<PathBuf> {
    let dir = if profile == "dev" { "debug" } else { profile };
    let args = [&["build", "--locked", "--profile", profile], args].concat();
    let out = crate::target_dir(root).join(dir);
    if std::env::var("SOULSHALE_CHECK").is_ok_and(|v| v == "1") {
        run(cargo(root).args(&args))?;
        return Ok(out);
    }
    let mut remote = cargo(root);
    let mut boxed = Command::new("buildbox-run");
    boxed.current_dir(root);
    for (key, value) in remote.get_envs() {
        if value.is_none() {
            boxed.env_remove(key);
        }
    }
    for program in programs {
        boxed.args(["--fetch", &format!("target/{dir}/{program}")]);
    }
    match boxed.arg("cargo").args(&args).status() {
        Ok(status) if status.success() => {}
        Ok(status) => return Err(format!("{boxed:?} failed: {status}")),
        Err(_) => run(remote.args(&args))?,
    }
    Ok(out)
}

/// Runs a program of `soulshale-test` built by [`build_programs`]: it finds its scenarios and
/// goldens in this checkout, wherever it was compiled.
pub fn test_program(root: &Path, profile: &str, name: &str) -> Result<Command> {
    let dir = build_programs(
        root,
        profile,
        &["-q", "-p", "soulshale-test", "--bin", name],
        &[name],
    )?;
    let mut cmd = Command::new(dir.join(name));
    cmd.current_dir(root).env(
        "SOULSHALE_TEST_CRATE",
        root.join("crates").join("soulshale-test"),
    );
    Ok(cmd)
}

/// `cargo xtask dev [--release] [-- <server args>]`: builds and runs the server in `./run`.
pub fn dev(root: &Path, args: &[&str]) -> Result<()> {
    let (own, server_args) = match args.iter().position(|a| *a == "--") {
        Some(i) => (&args[..i], &args[i + 1..]),
        None => (args, &[][..]),
    };
    let profile = match own {
        [] => "dev",
        ["--release"] => "release-fast",
        _ => return Err(crate::USAGE.to_owned()),
    };
    let binary =
        build_programs(root, profile, &["-p", "soulshale"], &["soulshale"])?.join("soulshale");
    let run_dir = root.join("run");
    std::fs::create_dir_all(&run_dir).map_err(|e| format!("{}: {e}", run_dir.display()))?;
    run(Command::new(binary).current_dir(run_dir).args(server_args))
}

#[test]
fn nested_cargo_drops_the_variables_of_cargo_run() {
    // `cargo test` sets them for the test binary like `cargo run` does for xtask.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    let cmd = cargo(Path::new("."));
    let removed: Vec<_> = cmd
        .get_envs()
        .filter(|(_, v)| v.is_none())
        .filter_map(|(k, _)| k.to_str())
        .collect();
    assert!(removed.contains(&"CARGO_MANIFEST_DIR"));
    assert!(removed.contains(&"CARGO_PKG_NAME"));
    assert!(
        !removed
            .iter()
            .any(|k| *k == "CARGO_HOME" || *k == "CARGO_TARGET_DIR")
    );
}
