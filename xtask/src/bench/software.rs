//! The exact software a run measured, read from the installed jars and the deployed binary.

use super::servers::target_of;
use super::{Ctx, java_heap};
use crate::loadtest::{self, Target};
use serde_json::{Value, json};
use std::process::Command;

/// Reads version and commit of the deployed Soulshale when one of `servers` runs it. A binary
/// that cannot tell them stays without: that is no reason to lose the measurement.
pub(super) fn read_soulshale(ctx: &mut Ctx, servers: &[&str]) {
    if !servers
        .iter()
        .any(|s| matches!(target_of(s), Ok((Target::Soulshale, _))))
    {
        return;
    }
    let told = loadtest::command_output(
        Command::new("ssh").args([&ctx.host, "/opt/soulshale/30901/soulshale --version"]),
    )
    .and_then(|text| parse_soulshale(&text).ok_or_else(|| format!("unexpected answer {text:?}")));
    match told {
        Ok(v) => ctx.soulshale = v,
        Err(e) => println!("the Soulshale version is not recorded: {e}"),
    }
}

/// `Soulshale <version> (Minecraft <id>, <commit>[, <dev build>])`.
fn parse_soulshale(text: &str) -> Option<Value> {
    let line = text.lines().next()?.strip_prefix("Soulshale ")?;
    let (version, rest) = line.split_once(" (Minecraft ")?;
    let mut parts = rest.strip_suffix(')')?.split(", ");
    let (minecraft, commit) = (parts.next()?, parts.next()?);
    Some(json!({ "version": version, "commit": commit, "minecraft": minecraft }))
}

/// The `software` of a server's result. It belongs to the result because the published file
/// keeps results of several runs side by side. `None` when the run did not read it.
pub(super) fn software(ctx: &Ctx, server: &str) -> Option<Value> {
    match target_of(server).ok()?.0 {
        Target::Soulshale => Some(ctx.soulshale.clone()).filter(Value::is_object),
        Target::Paper | Target::Vanilla => ctx.jars.get(server).map(jar_software),
        _ => None,
    }
}

/// Version, build number, release channel and file name of a reference server's jar
/// (`soulshale-bench jar`), without what the jar does not have.
fn jar_software(jar: &Value) -> Value {
    let mut v = json!({ "version": jar["version"] });
    if let Some(build) = build(jar) {
        v["build"] = json!(build);
    }
    if jar["channel"].is_string() {
        v["channel"] = jar["channel"].clone();
    }
    v["jar"] = jar["jar"].clone();
    v
}

/// The build number in `paper-<version>-<build>.jar`; Vanilla's jars have none.
fn build(jar: &Value) -> Option<u64> {
    let name = jar["jar"].as_str()?.strip_prefix("paper-")?;
    name.strip_suffix(".jar")?.rsplit_once('-')?.1.parse().ok()
}

/// The line on Paper in the published environment. `jar` is null when the run did not read it.
pub(super) fn paper_text(jar: &Value, version: Option<&str>, heap: &str) -> String {
    let what = if jar.is_object() {
        format!(
            "PaperMC {} build {} ({}{})",
            jar["version"].as_str().unwrap_or("?"),
            build(jar).map_or_else(|| "?".to_owned(), |b| b.to_string()),
            jar["jar"].as_str().unwrap_or("?"),
            jar["channel"]
                .as_str()
                .map(|c| format!(", {c} build"))
                .unwrap_or_default(),
        )
    } else {
        format!("{} (build not recorded)", version.unwrap_or("PaperMC"))
    };
    format!("{what}, default configuration (Paper's own optimisations on), Java 25, {heap}")
}

/// The line on Vanilla in the published environment.
pub(super) fn vanilla_text(jar: &Value, version: Option<&str>, heap: &str) -> String {
    let version = jar["version"]
        .as_str()
        .or(version)
        .unwrap_or("(version not recorded)");
    format!("Mojang's server.jar {version}, Java 25, {heap}")
}

/// A nightly run is merged from one run per scenario and server, so the environment's lines on
/// the references come from its last step, which may not have run them. Writes them again from
/// the jars, which the merge keeps.
pub(super) fn name_references(environment: &mut Value) {
    let small = environment["series"].is_string();
    let heap = java_heap(if small { "1c1g" } else { loadtest::LIMITS });
    for server in ["paper", "vanilla"] {
        let jar = environment["reference_jars"][server].clone();
        if jar.is_object() {
            let text = if server == "paper" {
                paper_text(&jar, None, heap)
            } else {
                vanilla_text(&jar, None, heap)
            };
            environment["servers"][server] = json!(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_name_the_software_that_ran() {
        let paper = json!({"jar": "paper-26.4.1-73.jar", "channel": "alpha",
            "version": "26.4.1", "protocol": 779});
        let vanilla = json!({"jar": "server-26.4.1.jar", "channel": null,
            "version": "26.4.1", "protocol": 779});
        assert_eq!(
            jar_software(&paper),
            json!({"version": "26.4.1", "build": 73, "channel": "alpha", "jar": "paper-26.4.1-73.jar"})
        );
        assert_eq!(
            jar_software(&vanilla),
            json!({"version": "26.4.1", "jar": "server-26.4.1.jar"})
        );
        let ours = json!({"version": "0.1.0-beta.38", "commit": "a5df91c", "minecraft": "26.4.1"});
        for line in [
            "Soulshale 0.1.0-beta.38 (Minecraft 26.4.1, a5df91c)\nby someone",
            "Soulshale 0.1.0-beta.38 (Minecraft 26.4.1, a5df91c, dev-12)",
        ] {
            assert_eq!(parse_soulshale(line), Some(ours.clone()));
        }
        assert_eq!(parse_soulshale("Usage: soulshale"), None);

        // A merged night whose last step ran only Soulshale.
        let mut env = json!({
            "servers": {"soulshale": "ours", "paper": paper_text(&Value::Null, None, "h"),
                "vanilla": vanilla_text(&Value::Null, None, "h")},
            "reference_jars": {"paper": paper, "vanilla": vanilla},
        });
        name_references(&mut env);
        assert_eq!(
            env["servers"]["paper"],
            "PaperMC 26.4.1 build 73 (paper-26.4.1-73.jar, alpha build), default configuration \
             (Paper's own optimisations on), Java 25, -Xms1G -Xmx6G"
        );
        assert_eq!(
            env["servers"]["vanilla"],
            "Mojang's server.jar 26.4.1, Java 25, -Xms1G -Xmx6G"
        );
        assert_eq!(env["servers"]["soulshale"], "ours");
    }
}
