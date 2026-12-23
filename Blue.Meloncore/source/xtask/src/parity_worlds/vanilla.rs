//! Running the Vanilla server for the parity worlds.

use super::*;
use crate::Result;
use crate::vanilla::java_tool;
use std::io::BufRead;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Runs the Vanilla dedicated server in `run_dir` (libraries from `work_dir`), sends
/// `commands` once it is up (`place template` again while its area is not loaded yet), saves
/// and stops it.
pub(super) fn vanilla_session(
    work_dir: &Path,
    run_dir: &Path,
    upgrade: bool,
    commands: &[String],
    log: &Path,
) -> Result<()> {
    vanilla_server(work_dir, run_dir, upgrade, log, &mut |exchange| {
        for c in commands {
            if c.starts_with("place ") {
                let mut tries = 0;
                loop {
                    let answer = exchange(
                        Some(c),
                        &[
                            "Loaded template",
                            "not loaded",
                            "Unknown",
                            "Failed",
                            "no template",
                        ],
                        // The largest schematics (p16_cpu) take minutes to place.
                        Duration::from_secs(600),
                    )?;
                    if answer.contains("Loaded template") {
                        break;
                    }
                    tries += 1;
                    if !answer.contains("not loaded") || tries > 60 {
                        return Err(format!("`{c}`: {answer}; see {}", log.display()));
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            } else if c.starts_with("forceload") {
                exchange(
                    Some(c),
                    &["force loaded", "No chunks"],
                    Duration::from_secs(60),
                )?;
            } else {
                exchange(Some(c), &[], Duration::ZERO)?;
            }
        }
        Ok(())
    })
}

/// Sends a line to the server (if any) and waits up to the time for a line of its output that
/// holds one of the words (none: no wait); returns that line.
pub(crate) type Exchange<'a> = dyn FnMut(Option<&str>, &[&str], Duration) -> Result<String> + 'a;

/// Runs the Vanilla dedicated server in `run_dir` (libraries from `work_dir`), runs `script`
/// once it is up, then saves and stops it. Its output goes to `log`.
pub(crate) fn vanilla_server(
    work_dir: &Path,
    run_dir: &Path,
    upgrade: bool,
    log: &Path,
    script: &mut dyn FnMut(&mut Exchange<'_>) -> Result<()>,
) -> Result<()> {
    let mut cmd = Command::new(java_tool("java"));
    cmd.current_dir(run_dir)
        .arg(format!("-DbundlerRepoDir={}", work_dir.display()))
        .arg("-Xmx3G")
        .arg("-jar")
        .arg(work_dir.join("server.jar"))
        .arg("--nogui");
    if upgrade {
        cmd.arg("--forceUpgrade");
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("java: {e}"))?;
    let (tx, rx) = mpsc::channel::<String>();
    for stream in [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stream)
                .lines()
                .map_while(std::result::Result::ok)
            {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let mut stdin = child.stdin.take().ok_or("no server stdin")?;
    let mut log_file = std::fs::File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let deadline = Instant::now() + Duration::from_mins(30);
    let mut wait_for = |what: &[&str], limit: Duration| -> Result<String> {
        let until = (Instant::now() + limit).min(deadline);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(line) => {
                    let _ = writeln!(log_file, "{line}");
                    if what.iter().any(|w| line.contains(*w)) {
                        return Ok(line);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err(format!("the Vanilla server did not say {what:?} in time"));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(format!(
                        "the Vanilla server ended before {what:?}; see {}",
                        log.display()
                    ));
                }
            }
        }
    };
    let result = (|| -> Result<()> {
        wait_for(&["Done ("], Duration::from_mins(25))?;
        let send = |stdin: &mut std::process::ChildStdin, line: &str| -> Result<()> {
            writeln!(stdin, "{line}").map_err(|e| format!("server stdin: {e}"))
        };
        script(&mut |line, what, limit| {
            if let Some(line) = line {
                send(&mut stdin, line)?;
            }
            if what.is_empty() {
                return Ok(String::new());
            }
            wait_for(what, limit)
        })?;
        let mut send = |line: &str| send(&mut stdin, line);
        send("save-all flush")?;
        wait_for(&["Saved the game"], Duration::from_secs(600))?;
        send("stop")?;
        Ok(())
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| format!("java: {e}"))?;
    // The rest of the log.
    while let Ok(line) = rx.try_recv() {
        let _ = writeln!(log_file, "{line}");
    }
    result?;
    if !status.success() {
        return Err(format!(
            "the Vanilla server failed ({status}); see {}",
            log.display()
        ));
    }
    Ok(())
}
