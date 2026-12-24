//! The publish gate of the nightly series (#762): whether a finished run is normal enough to be
//! published without anyone looking at it. Thresholds in `benchmarks/gate.toml`.

use super::earlier::{Earlier, SpanLimits, keyed, method_change, step_value};
use super::{
    BASE_RUNS, Better, RESULTS, SCENARIOS, baseline, comparison_base, judged, metrics_of,
    storm_invalid,
};
use super::{noise_floor, unreliable};
use crate::Result;
use crate::loadtest;
use serde_json::Value;
use std::fmt::Write as _;
use std::path::Path;

/// The thresholds of the gate.
struct Limits {
    /// Largest allowed change of a headline against the last published run, in percent.
    band_percent: f64,
    /// Largest allowed spread of repeated runs (their deviation from the median), in percent.
    max_spread_percent: f64,
    /// Per scenario: another band (scenarios whose reference servers scatter more).
    scenario_band: toml::Table,
    /// Largest allowed worsening of a Soulshale server's MSPT or headline against its last
    /// published runs, in percent.
    regression_percent: f64,
    /// Per scenario: another regression limit (scenarios whose own values scatter more).
    scenario_regression: toml::Table,
    /// Per scenario and metric (`headline` or a key of [`metrics_of`]): a regression limit of
    /// its own; such metrics are gated whatever their unit.
    metric_regression: toml::Table,
    /// Per scenario: the longest single tick a Soulshale server may have in any repeated run, in
    /// ms ([`long_ticks`]).
    long_tick: toml::Table,
    /// Chunk delivery of Soulshale's servers in [`CHUNK_SCENARIOS`]: per step metric (a path
    /// into the step, dots between the keys), how far it may rise beyond the band.
    chunk_slack: Vec<(String, f64)>,
    /// The step metrics judged against the span of several earlier runs (`span`).
    span: SpanLimits,
    /// Findings of single results that are known limits (`known_limit`): reported, not red.
    known: Vec<KnownLimit>,
}

/// A known limit of one server in one scenario and hardware profile: its finding is printed as
/// [`EXCEPTED`] with the reason instead of making the run red.
struct KnownLimit {
    scenario: String,
    server: String,
    profile: String,
    finding: KnownFinding,
    reason: String,
}

/// The one finding a [`KnownLimit`] excepts.
#[derive(Clone, Copy, PartialEq)]
enum KnownFinding {
    /// The repeated runs spread more than `max_spread_percent`.
    Spread,
    /// The ramp failed at the same step as in the published run.
    FailedAsPublished,
}

/// The prefix of an excepted finding: printed, but the run stays normal.
const EXCEPTED: &str = "known limit, excepted: ";

/// The scenarios whose steps the chunk delivery gate checks ([`chunk_steps`]).
const CHUNK_SCENARIOS: [&str; 2] = ["flight", "paths"];

/// A threshold of the file: a float or a (small) integer.
pub(super) fn number(v: &toml::Value) -> Option<f64> {
    v.as_float().or_else(|| {
        v.as_integer()
            .and_then(|i| i32::try_from(i).ok())
            .map(f64::from)
    })
}

fn limits(root: &Path) -> Result<Limits> {
    let path = root.join("benchmarks/gate.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let table: toml::Table = text
        .parse()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let num = |key: &str| {
        table
            .get(key)
            .and_then(number)
            .ok_or_else(|| format!("{}: `{key}` (a number) is missing", path.display()))
    };
    let by_scenario = |key: &str| {
        table
            .get(key)
            .and_then(toml::Value::as_table)
            .cloned()
            .unwrap_or_default()
    };
    Ok(Limits {
        band_percent: num("band_percent")?,
        max_spread_percent: num("max_spread_percent")?,
        scenario_band: by_scenario("band_percent_by_scenario"),
        regression_percent: num("regression_percent")?,
        scenario_regression: by_scenario("regression_percent_by_scenario"),
        metric_regression: by_scenario("regression_percent_by_metric"),
        long_tick: by_scenario("long_tick_ms"),
        chunk_slack: table
            .get("chunk_delivery_slack")
            .and_then(toml::Value::as_table)
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), number(v)?)))
            .collect(),
        span: SpanLimits::read(&table).map_err(|e| format!("{}: {e}", path.display()))?,
        known: known_limits(&table).map_err(|e| format!("{}: {e}", path.display()))?,
    })
}

/// The `known_limit` entries of the gate file; each names a scenario, a server, a hardware
/// profile, the finding and a reason.
fn known_limits(table: &toml::Table) -> Result<Vec<KnownLimit>> {
    let Some(entries) = table.get("known_limit") else {
        return Ok(Vec::new());
    };
    let entries = entries
        .as_array()
        .ok_or("`known_limit` must be an array of tables")?;
    entries
        .iter()
        .map(|entry| {
            let text = |key: &str| {
                entry
                    .get(key)
                    .and_then(toml::Value::as_str)
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| format!("known_limit: `{key}` (a text) is missing"))
            };
            let scenario = text("scenario")?;
            let server = text("server")?;
            if !SCENARIOS
                .iter()
                .any(|s| s.name == scenario && s.servers.contains(&server.as_str()))
            {
                return Err(format!(
                    "known_limit: no server `{server}` in scenario `{scenario}`"
                ));
            }
            let finding = match text("finding")?.as_str() {
                "spread" => KnownFinding::Spread,
                "failed-as-published" => KnownFinding::FailedAsPublished,
                other => return Err(format!("known_limit: unknown finding `{other}`")),
            };
            Ok(KnownLimit {
                scenario,
                server,
                profile: text("profile")?,
                finding,
                reason: text("reason")?,
            })
        })
        .collect()
}

impl Limits {
    fn band(&self, scenario: &str) -> f64 {
        self.scenario_band
            .get(scenario)
            .and_then(number)
            .unwrap_or(self.band_percent)
    }

    fn regression(&self, scenario: &str) -> f64 {
        self.scenario_regression
            .get(scenario)
            .and_then(number)
            .unwrap_or(self.regression_percent)
    }

    /// The reason of the known limit that excepts `finding` of `server`'s result `r` in
    /// `scenario`, if one does.
    fn known(
        &self,
        scenario: &str,
        server: &str,
        r: &Value,
        finding: KnownFinding,
    ) -> Option<&str> {
        self.known
            .iter()
            .find(|k| {
                k.scenario == scenario
                    && k.server == server
                    && r["limits"]["profile"] == k.profile.as_str()
                    && k.finding == finding
            })
            .map(|k| k.reason.as_str())
    }

    /// The regression limit of one metric of a scenario, when it has its own.
    fn metric_regression(&self, scenario: &str, key: &str) -> Option<f64> {
        self.metric_regression
            .get(scenario)?
            .as_table()?
            .get(key)
            .and_then(number)
    }
}

/// Older summaries contain even timed-out or bot-limited waves. Recheck their archived
/// steps before they can enter either median. The archive used to omit the CPU count,
/// so use the same hardware profile's bot allocation for those entries.
fn check_storm_history(path: &Path, history: &mut [Value], run: &Value) -> Result<()> {
    let hardware = run["hardware"]["baseline"].as_str().unwrap_or("");
    for h in history
        .iter_mut()
        .rev()
        .take_while(|h| baseline(h) == hardware)
    {
        if !h["headline"]["join-storm"].is_object() && !h["metrics"]["join-storm"].is_object() {
            continue;
        }
        let stamp = h["date"]
            .as_str()
            .filter(|s| s.len() == 16 && !s.contains('/'))
            .ok_or("invalid benchmark date")?;
        let file = path.with_file_name("runs").join(format!("{stamp}.json"));
        let archived = crate::read_json(&file)?;
        let results = &archived["scenarios"]["join-storm"]["results"];
        let cpus = run["hardware"]["bots"]["cpus"].as_f64();
        for key in ["headline", "metrics"] {
            if let Some(values) = h[key]["join-storm"].as_object_mut() {
                values.retain(|server, _| storm_invalid(&results[server], cpus).is_none());
            }
        }
    }
    Ok(())
}

/// `cargo xtask bench gate <results.json> [--baseline <latest.json>] [--history <history.json>]
/// [--earlier <steps.json>] [--steps <done.txt>] [--present-only | --scenarios <a,b,..>]`: checks a finished run against
/// the last published one (and Soulshale's MSPT against the published history, see
/// [`regressions`]) and prints the verdict; fails when the run is not normal. `--scenarios`: the run measured
/// only these (one night's sections of the series, #896); each of them must be in it and is
/// judged against its own last published values, the others are not judged. `--earlier`: an array
/// of result files of earlier steps of the series ([`Earlier`]); without it every value is judged
/// against the published results alone.
pub(super) fn gate(root: &Path, args: &[&str]) -> Result<()> {
    let mut run_path = None;
    let mut baseline_path = root.join(RESULTS).join("latest.json");
    let mut history_path = root.join(RESULTS).join("history.json");
    let mut steps_path = None;
    let mut earlier_path = None;
    let mut present_only = false;
    let mut only: Option<Vec<&str>> = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match *arg {
            "--baseline" => baseline_path = it.next().ok_or("--baseline needs a file")?.into(),
            "--history" => history_path = it.next().ok_or("--history needs a file")?.into(),
            "--steps" => steps_path = Some(*it.next().ok_or("--steps needs a file")?),
            "--earlier" => earlier_path = Some(*it.next().ok_or("--earlier needs a file")?),
            "--present-only" => present_only = true,
            "--scenarios" => {
                let list = it.next().ok_or("--scenarios needs a list")?;
                only = Some(list.split(',').filter(|s| !s.is_empty()).collect());
            }
            file if run_path.is_none() && !file.starts_with("--") => run_path = Some(file),
            _ => return Err(crate::USAGE.to_owned()),
        }
    }
    let run = crate::read_json(Path::new(run_path.ok_or(crate::USAGE)?))?;
    let baseline = crate::read_json(&baseline_path)?;
    // No history yet (a new hardware profile): nothing to compare with.
    let mut history = match crate::read_json(&history_path) {
        Ok(history) => history.as_array().cloned().unwrap_or_default(),
        Err(_) if !history_path.exists() => Vec::new(),
        Err(e) => return Err(e),
    };
    let earlier = match earlier_path {
        Some(p) => match crate::read_json(Path::new(p))? {
            Value::Array(files) => files,
            _ => return Err(format!("{p}: not a list of results")),
        },
        None => Vec::new(),
    };
    let earlier = Earlier::new(earlier, &run);
    let steps = match steps_path {
        Some(p) => std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?,
        None => String::new(),
    };
    if let Some(only) = &only
        && let Some(unknown) = only
            .iter()
            .find(|n| !SCENARIOS.iter().any(|s| s.name == **n))
    {
        return Err(format!("--scenarios: unknown scenario `{unknown}`"));
    }
    let limits = limits(root)?;
    let mut findings = check(
        &limits,
        &run,
        &baseline,
        &earlier,
        &steps,
        present_only,
        only.as_deref(),
    );
    if run["scenarios"]["join-storm"].is_object()
        && only
            .as_ref()
            .is_none_or(|names| names.contains(&"join-storm"))
    {
        check_storm_history(&history_path, &mut history, &run)?;
    }
    regressions(
        &limits,
        &run,
        (&history, &earlier),
        only.as_deref(),
        &mut findings,
    );
    let (excepted, findings): (Vec<_>, Vec<_>) =
        findings.into_iter().partition(|f| f.starts_with(EXCEPTED));
    for e in &excepted {
        println!("gate: {e}");
    }
    if findings.is_empty() {
        println!(
            "gate: normal (run {} against the published run {}, {} known limits excepted)",
            run["date"].as_str().unwrap_or("?"),
            baseline["date"].as_str().unwrap_or("?"),
            excepted.len(),
        );
        return Ok(());
    }
    let mut text = format!(
        "gate: not normal, run {} not published ({} findings, against the published run {}):\n",
        run["date"].as_str().unwrap_or("?"),
        findings.len(),
        baseline["date"].as_str().unwrap_or("?"),
    );
    for f in &findings {
        let _ = writeln!(text, "- {f}");
    }
    print!("{text}");
    Err(format!("gate: {} findings", findings.len()))
}

/// Everything that makes the run not normal; empty when it is.
fn check(
    limits: &Limits,
    run: &Value,
    baseline: &Value,
    earlier: &Earlier,
    steps: &str,
    present_only: bool,
    only: Option<&[&str]>,
) -> Vec<String> {
    let mut findings = Vec::new();
    if run["dirty"] == true {
        findings.push("the run was made from a checkout with local changes".to_owned());
    }
    if let (Some(new), Some(old)) = (run["date"].as_str(), baseline["date"].as_str())
        && new <= old
    {
        findings.push(format!(
            "the run ({new}) is not newer than the published one ({old})"
        ));
    }
    // Steps of the series that did not finish (a crash or a timeout of `cargo xtask bench`);
    // the load test is not part of the published results.
    for line in steps.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if let [step, rc, ..] = cols[..]
            && rc != "0"
            && !step.starts_with("loadtest")
        {
            findings.push(format!("step `{step}` exited with {rc}"));
        }
    }
    for scenario in SCENARIOS {
        let name = scenario.name;
        if only.is_some_and(|o| !o.contains(&name)) {
            continue;
        }
        let Some(results) = run["scenarios"][name]["results"].as_object() else {
            if !present_only || run["scenarios"].get(name).is_some() {
                findings.push(format!("{name}: not in the run"));
            }
            continue;
        };
        let bots = (
            run["hardware"]["bots"]["cpus"].as_f64(),
            baseline["hardware"]["bots"]["cpus"].as_f64(),
        );
        for server in scenario.servers {
            let mut old = &baseline["scenarios"][name]["results"][*server];
            // Paper and Vanilla of another Java heap series (`environment.series`) are no base:
            // the publication starts their new series with this run.
            if matches!(*server, "paper" | "vanilla")
                && old.is_object()
                && run["environment"]["series"] != baseline["environment"]["series"]
            {
                println!(
                    "gate: {name}/{server}: Java heap series {} instead of the published {}, not \
                     compared",
                    run["environment"]["series"], baseline["environment"]["series"]
                );
                old = &Value::Null;
            }
            let Some(r) = results.get(*server) else {
                findings.push(format!("{name}/{server}: not measured"));
                continue;
            };
            let date = run["date"].as_str().unwrap_or("");
            let published = old["measured"]["date"]
                .as_str()
                .or(baseline["scenarios"][name]["date"].as_str())
                .unwrap_or("");
            let base = other_method(
                (name, server),
                (r, old),
                (date, published),
                earlier,
                &mut findings,
            );
            let old = base.as_ref().unwrap_or(old);
            result(limits, scenario, server, (r, old), bots, &mut findings);
            findings.extend(long_ticks(limits, name, server, r));
            if CHUNK_SCENARIOS.contains(&name) && server.starts_with("soulshale") {
                chunk_steps(
                    limits,
                    (name, server),
                    (r, old),
                    (date, published, earlier),
                    &mut findings,
                );
            }
        }
    }
    findings
}

/// The base of a result whose published values (`old`) were measured with another method: `old`
/// with the headline of the earlier runs with the method of this one, `None` when the method is
/// the same. Without enough of them the first run of the method is decided by hand.
fn other_method(
    at: (&str, &str),
    (r, old): (&Value, &Value),
    (date, published): (&str, &str),
    earlier: &Earlier,
    findings: &mut Vec<String>,
) -> Option<Value> {
    if !old.is_object() {
        return None;
    }
    let change = method_change(at.0, at.1, published, date)?;
    let headline = earlier.base(at, &r["limits"]["profile"], date, |r| {
        r["headline"].as_f64()
    });
    let why = format!(
        "{}/{}: the measuring method changed on {}, not compared with the published run {published} \
         from before it",
        at.0, at.1, change.since
    );
    if headline.is_some() {
        println!(
            "gate: {why}; compared with the median of the last {BASE_RUNS} runs of the series \
             with the new method"
        );
    } else {
        findings.push(format!(
            "{why}, and fewer than {BASE_RUNS} earlier runs have the new method: no regression, \
             publish the first run of the new method by hand with a note"
        ));
    }
    let mut base = old.clone();
    base["headline"] = headline.into();
    Some(base)
}

/// A published result of a Soulshale profile variant other than vanilla whose rule profile was
/// not checked at its start: such runs may have measured the vanilla profile under the variant's
/// name (a leftover `SOULSHALE_PROFILE` of a load test overrode the profile), so their values
/// are no base for the band.
fn unchecked_profile(server: &str, old: &Value) -> bool {
    match super::servers::target_of(server) {
        Ok((crate::loadtest::Target::Soulshale, Some(profile))) if profile != "vanilla" => {
            // Results published before a rename name the profile's retired name.
            old["profile"]
                .as_str()
                .and_then(soulshale_config::Profile::parse_or_retired)
                != soulshale_config::Profile::parse(profile)
        }
        _ => false,
    }
}

/// The findings of one server's result in one scenario (`r` against the published `old`;
/// `bots`: the load bots' CPUs of both runs).
fn result(
    limits: &Limits,
    scenario: &super::Scenario,
    server: &str,
    (r, old): (&Value, &Value),
    bots: (Option<f64>, Option<f64>),
    findings: &mut Vec<String>,
) {
    let name = scenario.name;
    let at = format!("{name}/{server}");
    let small = r["limits"]["profile"] == "1c1g";
    let note = r["note"].as_str().unwrap_or("");
    let status = r["status"].as_str().unwrap_or("?");
    let old_status = old["status"].as_str();
    // A reference JVM that ended under the load of a 1c1g ramp reached its capacity at that
    // step (`reference_stopped`, oom-kill or watchdog); only the steps before it are measured.
    let reference = small && matches!(server, "paper" | "vanilla");
    let stopped = &r["reference_stopped"];
    let stopped = (reference && status == "failed")
        .then(|| stopped.as_object().map(|_| stopped))
        .flatten();
    // A built scenario (redstone, farm) is load without steps: a reference stopped there was
    // recorded as an error with the stop's reason before `reference_stopped` covered it.
    let built = matches!(scenario.kind, super::Kind::Built { .. });
    let built_stop = built
        && reference
        && (stopped.is_some() || status == "error" && super::measure::stop_reason(note).is_some());
    let known_stop = known_stop(limits, name, server, (r, old));
    match status {
        "ok" => {}
        "failed" if stopped.is_some() => {
            println!("gate: {at}: {note}");
        }
        "error" if built_stop => {
            println!("gate: {at}: stopped under the scenario's load ({note})");
        }
        // A capacity scenario's limit (`failed at N players`) or an unsupported command is
        // normal outside 1c1g when the published run had the same.
        "failed" | "unsupported" if !small && old_status == Some(status) => {}
        "failed" if let Some((step, why)) = known_stop => findings.push(format!(
            "{EXCEPTED}{at}: failed at {} players like the published run ({note}): {why}",
            step["target"]
        )),
        "error" => findings.push(format!("{at}: crashed or timed out ({note})")),
        _ => findings.push(format!(
            "{at}: {status} ({note}), the published run had {}",
            old_status.unwrap_or("no result")
        )),
    }
    if built_stop && let Some(old) = old["headline"].as_f64() {
        findings.push(format!(
            "{at}: stopped under the scenario's load ({note}), the published run measured {old}"
        ));
    }
    if r["load"]["unreliable"] == true {
        findings.push(format!(
            "{at}: host overloaded (load {} per CPU, steal {} %)",
            r["load"]["host_load_per_cpu"], r["load"]["steal_percent"]
        ));
    }
    findings.extend(spread(limits, (name, server), r));
    let failed_bots = |r: &Value| -> u64 {
        r["steps"]
            .as_array()
            .map_or(0, |s| s.iter().filter_map(|s| s["failed"].as_u64()).sum())
    };
    if failed_bots(r) > 0 && failed_bots(old) == 0 && status != "failed" {
        findings.push(format!("{at}: {} bot logins failed", failed_bots(r)));
    }
    let mut measured = r["steps"].as_array().map_or(&[][..], Vec::as_slice);
    if let Some(stopped) = stopped.or(known_stop.map(|(step, _)| step)) {
        let at = measured
            .iter()
            .position(|s| s["target"] == stopped["target"] && s["movement"] == stopped["movement"]);
        measured = &measured[..at.unwrap_or(measured.len())];
    }
    if small
        && let super::Kind::Players { steps, .. } | super::Kind::Weak { steps, .. } = &scenario.kind
        && (measured.len() > steps.len()
            || (stopped.is_none() && known_stop.is_none() && measured.len() != steps.len())
            || measured
                .iter()
                .zip(*steps)
                .any(|(s, &(n, movement, _))| s["target"] != n || s["movement"] != movement))
    {
        findings.push(format!("{at}: incomplete or unexpected 1c1g ramp"));
    }
    for step in measured {
        if let Some(why) = loadtest::step_invalid(step, bots.0) {
            let message = format!(
                "{at}: step {} players is no measurement of the server and not \
                 compared: {why}",
                step["target"]
            );
            if small {
                findings.push(message);
            } else {
                println!("gate: WARNING {message}");
            }
        }
    }
    if name == "join-storm" {
        if let Some(why) = storm_invalid(r, bots.0) {
            if status == "ok"
                && (server.starts_with("soulshale")
                    || r["headline"].is_number()
                    || old["headline"].is_number())
            {
                findings.push(format!("{at}: invalid join time ({why})"));
            }
            return;
        }
        if old["headline"].is_number()
            && let Some(why) = storm_invalid(old, bots.1)
        {
            findings.push(format!("{at}: published join time is not comparable ({why}), review the new baseline by hand"));
            return;
        }
    }
    if name == "weak" {
        println!(
            "gate: {at}: slowest tick of each run {} ms, MSPT p99 {} ms",
            r["repeats"].get("headlines").unwrap_or(&r["headline"]),
            judged(scenario, r)
        );
    }
    let new = judged(scenario, r).as_f64();
    let base = judged(scenario, old)
        .as_f64()
        .filter(|_| !unchecked_profile(server, old));
    let band = limits.band(name);
    match (new, base) {
        (None, Some(old)) if status == "ok" => {
            findings.push(format!("{at}: no value (published: {old})"));
        }
        (None, None) if small && status == "ok" => {
            findings.push(format!("{at}: no 1c1g value"));
        }
        // A ramp's capacity (`most players with ...`) is one of its steps (100, 500, 1 000, ...):
        // a small change of the MSPT at the step next to the limit moves it by a whole step
        // (+100 % or more), so the band applies to the MSPT p95 of every step both runs measured.
        (_, Some(_)) if capacity(name) => {
            for (target, old, new) in common_steps(old, r, bots) {
                let change = (new - old) / old.abs() * 100.0;
                if change.abs() > band {
                    findings.push(format!(
                        "{at}: MSPT p95 at {target} players {old} -> {new} ({change:+.0} %, band \
                         ±{band} %): publish by hand with a note"
                    ));
                }
            }
        }
        (Some(new), Some(old)) if old != 0.0 => {
            let change = (new - old) / old.abs() * 100.0;
            if change.abs() > band {
                findings.push(format!(
                    "{at}: {old} -> {new} ({change:+.0} %, band ±{band} %): publish by hand with a note"
                ));
            }
        }
        _ => {}
    }
}

/// Repeated runs that spread beyond `max_spread_percent`; excepted for a known limit (`spread`).
fn spread(limits: &Limits, (name, server): (&str, &str), r: &Value) -> Option<String> {
    let spread = r["repeats"]["deviation_percent"].as_f64()?;
    if spread <= limits.max_spread_percent {
        return None;
    }
    let finding = format!(
        "{name}/{server}: repeated runs spread {spread} % (limit {} %)",
        limits.max_spread_percent
    );
    Some(match limits.known(name, server, r, KnownFinding::Spread) {
        Some(why) => format!("{EXCEPTED}{finding}: {why}"),
        None => finding,
    })
}

/// The repeated runs of a Soulshale server with a tick over the scenario's `long_tick_ms`. The
/// medians the other rules judge hide a long tick of a single run. Scenarios without samples of
/// every run (`weak_runs`) are judged by the recorded one.
fn long_ticks(limits: &Limits, name: &str, server: &str, r: &Value) -> Option<String> {
    let limit = limits.long_tick.get(name).and_then(number)?;
    if !server.starts_with("soulshale") {
        return None;
    }
    let slowest = |steps: &Value| {
        steps
            .as_array()?
            .iter()
            .filter_map(|s| s["mspt"]["max"].as_f64())
            .reduce(f64::max)
    };
    let runs: Vec<(String, Option<f64>)> = if let Some(runs) = r["weak_runs"].as_array() {
        runs.iter()
            .map(|run| {
                let overloaded = if run["load"]["unreliable"] == true {
                    " (host overloaded)"
                } else {
                    ""
                };
                let label = format!("run {} of {}{overloaded}", run["run"], runs.len());
                (label, slowest(&run["phases"]))
            })
            .collect()
    } else {
        let max = slowest(&r["steps"]).or(r["mspt"]["max"].as_f64());
        vec![("the recorded run".to_owned(), max)]
    };
    let long: Vec<String> = runs
        .into_iter()
        .filter_map(|(run, max)| Some((run, max.filter(|max| *max > limit)?)))
        .map(|(run, max)| format!("{max} ms in {run}"))
        .collect();
    (!long.is_empty()).then(|| {
        format!(
            "{name}/{server}: a tick over {limit} ms: {}",
            long.join(", ")
        )
    })
}

/// A failed ramp that is a known limit (`failed-as-published`): the step where the server stopped
/// and the reason, when the published result stopped at the same step (players and movement).
/// A ramp that fails earlier than the published one is no known limit.
fn known_stop<'a>(
    limits: &'a Limits,
    name: &str,
    server: &str,
    (r, old): (&'a Value, &Value),
) -> Option<(&'a Value, &'a str)> {
    fn stop(r: &Value) -> Option<&Value> {
        r["steps"]
            .as_array()?
            .iter()
            .find(|s| s["server_stopped"] == true)
    }
    let (step, was) = (stop(r)?, stop(old)?);
    if r["status"] != "failed"
        || old["status"] != "failed"
        || step["target"] != was["target"]
        || step["movement"] != was["movement"]
    {
        return None;
    }
    let why = limits.known(name, server, r, KnownFinding::FailedAsPublished)?;
    Some((step, why))
}

/// Chunk delivery of every step (same players and movement). The metrics of [`SpanLimits`] are
/// judged against the span of the earlier runs; without enough of them, and for every other
/// metric of [`Limits::chunk_slack`], the published step counts: a value may rise by the band plus
/// its slack (the values are small shares and times near zero, where the band alone would flag
/// noise). Lower is better for all of them: holes, full view, wasted sends, work for nothing,
/// reloads.
fn chunk_steps(
    limits: &Limits,
    (name, server): (&str, &str),
    (r, old): (&Value, &Value),
    (date, published, earlier): (&str, &str, &Earlier),
    findings: &mut Vec<String>,
) {
    let band = limits.band(name);
    let steps = |r: &Value| r["steps"].as_array().cloned().unwrap_or_default();
    let old_steps = steps(old);
    for step in steps(r) {
        let old_step = old_steps
            .iter()
            .find(|s| s["target"] == step["target"] && s["movement"] == step["movement"]);
        for (path, slack) in &limits.chunk_slack {
            let Some(now) = step_value(&step, path) else {
                continue;
            };
            let was = old_step.and_then(|s| step_value(s, path));
            let span = if limits.span.metrics.contains(path) {
                let profile = &r["limits"]["profile"];
                let past = earlier.step_values((name, server), profile, date, &step, path);
                limits.span.of(&past, was.map(|v| (published, v)))
            } else {
                None
            };
            let (limit, why) = match (span, was) {
                (Some(s), _) => (
                    s.limit,
                    format!(
                        "{now} (limit {:.2}: the last {} runs had a median of {} and at most {})",
                        s.limit,
                        s.runs,
                        super::num(&s.median.into()),
                        s.highest
                    ),
                ),
                (None, Some(was)) => {
                    let limit = was * (1.0 + band / 100.0) + slack;
                    let text =
                        format!("{was} -> {now} (limit {limit:.2}: band ±{band} % plus {slack})");
                    (limit, text)
                }
                (None, None) => continue,
            };
            if now > limit {
                findings.push(format!(
                    "{name}/{server}: {path} at {} players ({}) {why}",
                    step["target"],
                    step["movement"].as_str().unwrap_or("?"),
                ));
            }
        }
    }
}

/// Whether a scenario's headline is a ramp's capacity in players (a step of the ramp).
fn capacity(name: &str) -> bool {
    SCENARIOS
        .iter()
        .any(|s| s.name == name && s.headline.1 == "players")
}

/// The MSPT p95 of the ramp steps both results measured validly ([`loadtest::step_invalid`],
/// `bots`: the load bots' CPUs of the new and the published run): (players, published, new).
fn common_steps(
    old: &Value,
    new: &Value,
    bots: (Option<f64>, Option<f64>),
) -> Vec<(u64, f64, f64)> {
    let p95 = |r: &Value, target: u64, cpus: Option<f64>| {
        r["steps"].as_array()?.iter().find_map(|s| {
            (s["target"].as_u64() == Some(target) && loadtest::step_invalid(s, cpus).is_none())
                .then(|| s["mspt"]["p95"].as_f64())
                .flatten()
        })
    };
    new["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["target"].as_u64())
        .filter_map(|t| Some((t, p95(old, t, bots.1)?, p95(new, t, bots.0)?)))
        .filter(|(_, old, _)| *old != 0.0)
        .collect()
}

/// Soulshale's own servers getting slower: their headline, MSPT metrics and the metrics with a
/// limit of their own (`regression_percent_by_metric`) against the median
/// of their last [`BASE_RUNS`] published runs on the same hardware (one outlying night does not
/// move the base), one-sided, beyond `regression_percent` and the unit's noise floor. The band
/// of [`result`] is two-sided against one run and wide enough for the reference servers'
/// scatter; this catches a regression of Soulshale that stays inside it. Published runs of another
/// measuring method do not count; when no other is left, the `earlier` runs are the base.
fn regressions(
    limits: &Limits,
    run: &Value,
    (history, earlier): (&[Value], &Earlier),
    only: Option<&[&str]>,
    findings: &mut Vec<String>,
) {
    let hardware = run["hardware"]["baseline"].as_str().unwrap_or("");
    let date = run["date"].as_str().unwrap_or("");
    let same_hardware: Vec<&Value> = history
        .iter()
        .rev()
        .take_while(|h| baseline(h) == hardware)
        .collect();
    for scenario in SCENARIOS {
        let name = scenario.name;
        if only.is_some_and(|o| !o.contains(&name)) || capacity(name) {
            continue;
        }
        let metrics: Vec<_> = metrics_of(name)
            .into_iter()
            .filter(|m| {
                m.unit == "ms" && m.key.contains("mspt")
                    || limits.metric_regression(name, m.key).is_some()
            })
            .collect();
        let all_metrics = metrics_of(name);
        let limit = limits.regression(name);
        for server in scenario
            .servers
            .iter()
            .filter(|s| s.starts_with("soulshale"))
        {
            let r = &run["scenarios"][name]["results"][*server];
            if r["status"] != "ok" || r["load"]["unreliable"] == true {
                continue;
            }
            if name == "join-storm"
                && storm_invalid(r, run["hardware"]["bots"]["cpus"].as_f64()).is_some()
            {
                continue;
            }
            let (label, unit, better) = scenario.headline;
            let mut values = vec![("headline", label, unit, better, r["headline"].as_f64())];
            values.extend(
                metrics
                    .iter()
                    .map(|m| (m.key, m.label, m.unit, m.better, m.value(r).as_f64())),
            );
            for (key, label, unit, better, now) in values {
                let value = |h: &Value| -> Option<f64> {
                    if key == "headline" {
                        h["headline"][name][*server].as_f64()
                    } else {
                        h["metrics"][name][*server][key].as_f64()
                    }
                };
                let other = |h: &Value| {
                    method_change(name, server, h["date"].as_str().unwrap_or(""), date).is_some()
                };
                let (other_method, same_method): (Vec<&Value>, Vec<&Value>) = same_hardware
                    .iter()
                    .copied()
                    .filter(|h| !unreliable(h, name, server) && value(h).is_some())
                    .partition(|h| other(h));
                let past: Vec<f64> = same_method
                    .into_iter()
                    .filter_map(value)
                    .take(BASE_RUNS)
                    .collect();
                let (base, runs) = if past.is_empty() && !other_method.is_empty() {
                    let base = earlier.base((name, server), &r["limits"]["profile"], date, |r| {
                        keyed(r, key, &all_metrics)
                    });
                    (base, format!("{BASE_RUNS} runs with this measuring method"))
                } else {
                    (
                        comparison_base(&past),
                        format!("{} published runs", past.len()),
                    )
                };
                let (Some(now), Some(base)) = (now, base) else {
                    continue;
                };
                let worse = match better {
                    Better::Lower => now - base,
                    Better::Higher => base - now,
                };
                if base == 0.0 || worse < noise_floor(unit) {
                    continue;
                }
                let percent = worse / base.abs() * 100.0;
                let limit = limits.metric_regression(name, key).unwrap_or(limit);
                if percent > limit {
                    findings.push(format!(
                        "{name}/{server}: {label} {base} -> {now} {unit} ({percent:.0} % worse than \
                         the median of its last {runs}, limit {limit} %): publish by hand with a \
                         note"
                    ));
                }
            }
        }
    }
}

#[test]
fn incomplete_small_comparisons_block_publication() {
    use serde_json::json;

    let limits = limits(&crate::repo_root()).unwrap();
    let check_result = |name: &str, r: &Value| {
        let scenario = SCENARIOS.iter().find(|s| s.name == name).unwrap();
        let mut findings = Vec::new();
        result(
            &limits,
            scenario,
            "paper",
            (r, r),
            (None, None),
            &mut findings,
        );
        findings
    };
    let mut r = json!({"limits": {"profile": "1c1g"}, "status": "error"});
    for name in ["farm", "redstone"] {
        assert_eq!(check_result(name, &r).len(), 1);
    }
    // A reference stopped under a built scenario's load reached its capacity; a crash did not.
    let stop = "\"ssh\" \"local\" \"soulshale-bench 'stop' 'paper' 'require-active'\" failed: \
                paper-loadtest.service stopped during measurement: oom-kill";
    let mut built = json!({"limits": {"profile": "1c1g"}, "status": "error", "note": stop});
    assert_eq!(check_result("redstone", &built), Vec::<String>::new());
    built["status"] = json!("failed");
    built["reference_stopped"] = json!({"reason": "oom-kill"});
    assert_eq!(check_result("farm", &built), Vec::<String>::new());
    built["headline"] = json!(20.0);
    assert_eq!(check_result("redstone", &built).len(), 1);
    built["note"] = json!("cmds: EOF while parsing a value at line 1 column 0");
    built["status"] = json!("error");
    assert_eq!(check_result("redstone", &built).len(), 1);
    for (name, steps, count) in [("startup", false, 1), ("flight", true, 2)] {
        let mut not_built = json!({"limits": {"profile": "1c1g"}, "status": "error", "note": stop});
        if steps {
            not_built["steps"] = json!([]);
        }
        assert_eq!(check_result(name, &not_built).len(), count);
    }
    r["status"] = json!("ok");
    r["headline"] = json!(1.0);
    r["steps"] = json!([
        {"target": 50, "players": 50, "movement": "straight:21.6"},
        {"target": 50, "players": 50, "movement": "straight:elytra"},
        {"target": 100, "players": 100, "movement": "straight:boat"}
    ]);
    assert_eq!(check_result("flight", &r), Vec::<String>::new());
    r["steps"][1]["players"] = json!(0);
    assert_eq!(check_result("flight", &r).len(), 1);
    r["steps"].as_array_mut().unwrap().remove(1);
    assert_eq!(check_result("flight", &r).len(), 1);
    // A reference killed under load is a capacity limit at its step, not a broken comparison.
    r["status"] = json!("failed");
    r["steps"] = json!([
        {"target": 50, "players": 50, "movement": "straight:21.6"},
        {"target": 50, "players": 0, "movement": "straight:elytra", "server_stopped": true}
    ]);
    assert_eq!(check_result("flight", &r).len(), 3);
    r["reference_stopped"] =
        json!({"reason": "oom-kill", "target": 50, "movement": "straight:elytra"});
    assert_eq!(check_result("flight", &r), Vec::<String>::new());
    r["steps"][0]["movement"] = json!("random");
    assert_eq!(check_result("flight", &r).len(), 1);
    let scenario = SCENARIOS.iter().find(|s| s.name == "flight").unwrap();
    let mut findings = Vec::new();
    result(
        &limits,
        scenario,
        "soulshale",
        (&r, &r),
        (None, None),
        &mut findings,
    );
    assert_eq!(findings.len(), 3);
}

#[test]
fn reference_servers_of_another_heap_series_are_not_compared() {
    use serde_json::json;

    let limits = limits(&crate::repo_root()).unwrap();
    let small = json!({"profile": "1c1g"});
    let run_of = |series: Value, paper: f64, soulshale: f64| {
        json!({"date": "20261218T194840Z", "environment": {"series": series}, "scenarios": {
            "startup": {"results": {
                "paper": {"status": "ok", "limits": small, "headline": paper},
                "vanilla": {"status": "ok", "limits": small, "headline": 600.0},
                "soulshale": {"status": "ok", "limits": small, "headline": soulshale},
                "soulshale-paper": {"status": "ok", "limits": small, "headline": 60.0}
            }}
        }})
    };
    let baseline = run_of(Value::Null, 845.0, 57.6);
    let mut run = run_of(json!("1c1g-java-640m"), 553.75, 58.5);
    run["scenarios"]["startup"]["results"]["vanilla"]["headline"] = json!(441.56);
    let check = |run: &Value, baseline: &Value| {
        let mut baseline = baseline.clone();
        baseline["date"] = json!("20261208T134600Z");
        let earlier = Earlier::new(Vec::new(), run);
        check(&limits, run, &baseline, &earlier, "", true, None)
    };
    assert_eq!(check(&run, &baseline), Vec::<String>::new());
    // Soulshale's own values are still compared, and so are references of the same series.
    run["scenarios"]["startup"]["results"]["soulshale"]["headline"] = json!(90.0);
    assert_eq!(check(&run, &baseline).len(), 1);
    let same = run_of(json!("1c1g-java-640m"), 845.0, 90.0);
    assert_eq!(check(&run, &same).len(), 2);
}

#[test]
fn storm_needs_two_complete_waves_with_bot_headroom() {
    use serde_json::json;

    let wave = |n: u64| {
        json!({
            "target": n, "players": n, "ramp_s": 56.03,
            "ramp_bots_cpu_percent": 149.54, "bots_cpu_percent": 165.5
        })
    };
    let mut r = json!({"bot_cpus": 2, "steps": [wave(1000), wave(2000)]});
    let storm = SCENARIOS.iter().find(|s| s.name == "join-storm").unwrap();
    assert_eq!(super::headline(storm, &r), 56.03);
    r["steps"][1]["players"] = json!(1949);
    assert!(super::headline(storm, &r).is_null());
    r["steps"][1] = wave(2000);
    r["steps"][1]["ramp_complete"] = json!(false);
    assert!(super::headline(storm, &r).is_null());
    r["steps"][1] = wave(2000);
    r["steps"][0]["ramp_bots_cpu_percent"] = json!(180);
    assert!(super::headline(storm, &r).is_null());
    r["steps"][0] = wave(1000);
    r["steps"][1]["bots_cpu_percent"] = json!(199.88);
    assert!(super::headline(storm, &r).is_null());
}

#[test]
fn known_limits_are_reported_but_only_their_own_finding_is_excepted() {
    use serde_json::json;

    let limits = limits(&crate::repo_root()).unwrap();
    let findings = |name: &str, server: &str, r: &Value, old: &Value| {
        let scenario = SCENARIOS.iter().find(|s| s.name == name).unwrap();
        let mut findings = Vec::new();
        result(
            &limits,
            scenario,
            server,
            (r, old),
            (None, None),
            &mut findings,
        );
        let (excepted, red): (Vec<_>, Vec<_>) =
            findings.into_iter().partition(|f| f.starts_with(EXCEPTED));
        (excepted.len(), red.len())
    };
    let small = json!({"profile": "1c1g"});
    let spread = json!({"status": "ok", "limits": small, "headline": 8.52, "profile": "balanced",
    "repeats": {"deviation_percent": 36.74}, "steps": [
        {"target": 1, "players": 1, "movement": "straight:sprint", "mspt": {"p99": 5.2}},
        {"target": 1, "players": 1, "movement": "straight:10", "mspt": {"p99": 5.9}}
    ]});
    assert_eq!(
        findings("weak", "soulshale-paper", &spread, &spread),
        (1, 0)
    );
    assert_eq!(findings("weak", "soulshale", &spread, &spread), (0, 1));
    let mut other = spread.clone();
    other["limits"]["profile"] = json!("4c8g");
    assert_eq!(findings("weak", "soulshale-paper", &other, &other), (0, 1));
    // The spread is excepted, a change of the p99 beyond the band is not. The slowest tick has
    // no band, `regressions` judges it.
    let mut moved = spread.clone();
    moved["headline"] = json!(20.0);
    assert_eq!(findings("weak", "soulshale-paper", &moved, &spread), (1, 0));
    moved["steps"][1]["mspt"]["p99"] = json!(9.0);
    assert_eq!(findings("weak", "soulshale-paper", &moved, &spread), (1, 1));

    let step = |target: u64, stopped: bool| {
        json!({"target": target, "players": if stopped { 0 } else { target }, "movement": "random",
            "failed": 0, "server_stopped": stopped, "mspt": {"p95": if stopped { Value::Null } else { json!(10.0) }}})
    };
    let ramp = |stop_at: u64| {
        let steps: Vec<Value> = [100, 500, 1000, 2000, 2500]
            .into_iter()
            .take_while(|&t| t <= stop_at)
            .map(|t| step(t, t == stop_at))
            .collect();
        json!({"status": "failed", "limits": small, "headline": 100, "steps": steps,
            "note": format!("failed at {stop_at} players")})
    };
    assert_eq!(
        findings("dense", "soulshale", &ramp(2500), &ramp(2500)),
        (1, 0)
    );
    assert_eq!(
        findings("dense", "soulshale-paper", &ramp(2500), &ramp(2500)).0,
        0
    );
    // Failing earlier than the published run, or slower before the stop, stays red.
    assert_eq!(
        findings("dense", "soulshale", &ramp(2000), &ramp(2500)).0,
        0
    );
    let mut slower = ramp(2500);
    slower["steps"][1]["mspt"]["p95"] = json!(20.0);
    assert_eq!(findings("dense", "soulshale", &slower, &ramp(2500)), (1, 1));
}

#[test]
fn reloads_are_judged_by_the_span_and_other_methods_are_not_compared() {
    use serde_json::json;

    let limits = limits(&crate::repo_root()).unwrap();
    let small = json!({"profile": "1c1g"});
    let file = |date: &str, reloaded: f64, farm: f64| {
        let ok = |mut r: Value| {
            r["status"] = json!("ok");
            r["limits"] = small.clone();
            r
        };
        let step = |players: u64, movement: &str| {
            json!({"target": players, "players": players, "movement": movement,
                "chunk_work": {"reloaded_percent": reloaded, "wasted_percent": 1.0}})
        };
        let flight = ok(json!({"headline": 1.0, "steps": [step(50, "straight:21.6"),
            step(50, "straight:elytra"), step(100, "straight:boat")]}));
        let farm = ok(json!({"headline": farm, "mspt": {"p95": farm}}));
        json!({"date": date, "scenarios": {
            "flight": {"date": date, "results": {"soulshale": flight}},
            "farm": {"date": date, "results": {"soulshale": farm}}
        }})
    };
    let nights = |first: u32, reloads: &[f64]| -> Vec<Value> {
        reloads
            .iter()
            .zip(first..)
            .map(|(r, day)| file(&format!("202612{day}T020000Z"), *r, 30.0))
            .collect()
    };
    let published = file("20261218T171640Z", 1.0, 20.0);
    let history = [
        json!({"date": "20261218T171640Z", "headline": {"farm": {"soulshale": 20.0}},
        "metrics": {"farm": {"soulshale": {"mspt_p95": 20.0}}}}),
    ];
    let findings = |run: &Value, earlier: Vec<Value>| -> Vec<String> {
        let earlier = Earlier::new(earlier, run);
        let mut found = check(&limits, run, &published, &earlier, "", true, None);
        regressions(&limits, run, (&history, &earlier), None, &mut found);
        found.retain(|f| !f.ends_with("not measured"));
        found
    };
    let six = nights(20, &[1.0, 20.0, 3.0, 9.0, 0.0, 2.0]);
    // Scatter inside the span and the new method's level are normal.
    let run = file("20261227T020000Z", 25.0, 30.5);
    assert_eq!(findings(&run, six.clone()), Vec::<String>::new());
    // More reloads than any run before and a slower farm are found.
    let worse = findings(&file("20261227T020000Z", 60.0, 40.0), six);
    let count = |text: &str| worse.iter().filter(|f| f.contains(text)).count();
    assert_eq!(
        (count("reloaded_percent"), count("farm/soulshale: ")),
        (3, 3),
        "{worse:?}"
    );
    // Too few earlier runs: reloads against the published run, the new method by hand.
    let few = findings(&run, nights(21, &[1.0, 20.0]));
    assert_eq!(few.len(), 4, "{few:?}");
    assert!(
        few.iter()
            .any(|f| f.contains("the measuring method changed on")),
        "{few:?}"
    );
}

#[test]
fn weak_is_red_for_a_tick_that_comes_back_and_for_slower_ticks() {
    use serde_json::json;

    let limits = limits(&crate::repo_root()).unwrap();
    let findings = |slowest: f64, p99: f64| {
        let history: Vec<Value> = [8.5, 8.0, 9.0]
            .map(|max| {
                json!({"date": "20261223T020005Z", "baseline": "b",
                    "headline": {"weak": {"soulshale": max}},
                    "metrics": {"weak": {"soulshale": {"mspt_p99": 6.0}}}})
            })
            .to_vec();
        let run = json!({"date": "20261224T020005Z", "hardware": {"baseline": "b"},
            "scenarios": {"weak": {"results": {"soulshale": {"status": "ok", "headline": slowest,
                "repeats": {"p99": [p99, p99, p99]}}}}}});
        let mut findings = Vec::new();
        let earlier = Earlier::new(Vec::new(), &run);
        regressions(&limits, &run, (&history, &earlier), None, &mut findings);
        findings.len()
    };
    assert_eq!(findings(11.0, 6.4), 0);
    assert_eq!(findings(20.0, 6.0), 1);
    assert_eq!(findings(9.0, 7.0), 1);
}

#[test]
fn one_long_tick_in_any_repeated_run_is_red() {
    use serde_json::json;

    let limits = limits(&crate::repo_root()).unwrap();
    let run = |n: u64, max: f64| {
        json!({"run": n, "status": "ok", "load": {"unreliable": false}, "max_mspt": max, "phases": [
            {"movement": "straight:sprint", "mspt": {"p99": 5.2, "max": max}},
            {"movement": "straight:10", "mspt": {"p99": 5.9, "max": 7.4}}
        ]})
    };
    let result = |long: f64| {
        json!({"status": "ok", "limits": {"profile": "1c1g"}, "headline": 8.4,
            "repeats": {"runs": 3, "headlines": [8.1, long, 8.4], "deviation_percent": 1.5},
            "steps": [{"mspt": {"max": 8.4}}, {"mspt": {"max": 7.4}}],
            "weak_runs": [run(1, 8.1), run(2, long), run(3, 8.4)]})
    };
    for server in ["soulshale", "soulshale-paper"] {
        assert_eq!(
            long_ticks(&limits, "weak", server, &result(290.5)),
            Some(format!(
                "weak/{server}: a tick over 50 ms: 290.5 ms in run 2 of 3"
            ))
        );
        assert_eq!(long_ticks(&limits, "weak", server, &result(50.0)), None);
    }
    assert_eq!(long_ticks(&limits, "weak", "paper", &result(290.5)), None);
    // One recorded run without samples; a scenario without a limit is not judged.
    let built = json!({"status": "ok", "mspt": {"max": 61.0}});
    assert!(long_ticks(&limits, "light", "soulshale", &built).is_some());
    assert_eq!(long_ticks(&limits, "tnt", "soulshale", &built), None);
    // `paths` is red for a stall in any pattern, not for the ticks its chunk load causes.
    let paths = |look: f64| {
        json!({"status": "ok", "steps": [
            {"movement": "hop:3000:15", "mspt": {"max": 157.4}},
            {"movement": "look", "mspt": {"max": look}},
            {"movement": "mix", "mspt": {"max": 232.1}}
        ]})
    };
    assert!(long_ticks(&limits, "paths", "soulshale-paper", &paths(2528.8)).is_some());
    assert_eq!(
        long_ticks(&limits, "paths", "soulshale-paper", &paths(510.6)),
        None
    );
}
