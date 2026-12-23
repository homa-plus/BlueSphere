//! What a run may be compared with besides the published results: changes of the measuring method
//! ([`METHOD_CHANGES`]), and the earlier runs of the series on the benchmark machine
//! ([`Earlier`]), which the gate reads for values one published run cannot judge.

use super::gate::number;
use super::{BASE_RUNS, Metric, comparison_base, median};
use crate::Result;
use serde_json::Value;

/// A change of how the benchmark machine measures. Values from before and after it are never
/// compared with each other.
pub(super) struct MethodChange {
    /// Runs from this time on use the new method.
    pub(super) since: &'static str,
    scenarios: &'static [&'static str],
    servers: &'static [&'static str],
    /// What changed, for the published report.
    pub(super) note: &'static str,
}

/// Every change of the method, oldest first.
const METHOD_CHANGES: &[MethodChange] = &[MethodChange {
    since: "20261220T091532Z",
    scenarios: &[
        "redstone",
        "mobs",
        "farm",
        "monsters",
        "cramming",
        "villagers",
        "mobs-far",
        "items",
        "hoppers",
        "smelters",
        "tnt",
        "fluids",
        "light",
    ],
    servers: &["soulshale", "soulshale-paper"],
    note: "Before, Soulshale was measured about five minutes after the test area was built. Now \
           it is measured right after it, like Vanilla and PaperMC. This changes above all the \
           slowest ticks (p95). Soulshale's numbers from before and after this date cannot be \
           compared directly",
}];

/// The newest change of the method for this scenario and server between two runs (their dates,
/// in any order).
pub(super) fn method_change(
    scenario: &str,
    server: &str,
    a: &str,
    b: &str,
) -> Option<&'static MethodChange> {
    let (first, last) = if a <= b { (a, b) } else { (b, a) };
    METHOD_CHANGES.iter().rev().find(|c| {
        c.scenarios.contains(&scenario)
            && c.servers.contains(&server)
            && first < c.since
            && c.since <= last
    })
}

/// The change of the method that results of this scenario measured at `date` already contain.
pub(super) fn method_of(scenario: &str, date: &str) -> Option<&'static MethodChange> {
    METHOD_CHANGES
        .iter()
        .rev()
        .find(|c| c.scenarios.contains(&scenario) && c.since <= date)
}

/// The earlier runs of the series, published or not (`bench gate --earlier`): the result files
/// of single steps, oldest first, only those from before the judged run on the same hardware.
pub(super) struct Earlier(Vec<Value>);

impl Earlier {
    pub(super) fn new(files: Vec<Value>, run: &Value) -> Earlier {
        let hardware = &run["hardware"]["baseline"];
        let mut files: Vec<Value> = files
            .into_iter()
            .filter(|f| {
                f["dirty"] != true
                    && f["hardware"]["baseline"] == *hardware
                    && matches!((f["date"].as_str(), run["date"].as_str()), (Some(f), Some(r)) if f < r)
            })
            .collect();
        files.sort_by(|a, b| a["date"].as_str().cmp(&b["date"].as_str()));
        Earlier(files)
    }

    /// The reliable results of a server in a scenario under a hardware profile, measured with the
    /// method in use at `date`: (time, result), oldest first.
    fn results<'a>(
        &'a self,
        (scenario, server): (&'a str, &'a str),
        profile: &'a Value,
        date: &'a str,
    ) -> impl DoubleEndedIterator<Item = (&'a str, &'a Value)> {
        self.0.iter().filter_map(move |f| {
            let at = f["date"].as_str()?;
            let r = &f["scenarios"][scenario]["results"][server];
            (r["status"] == "ok"
                && r["load"]["unreliable"] != true
                && r["repeats"]["noisy"] != true
                && r["limits"]["profile"] == *profile
                && method_change(scenario, server, at, date).is_none())
            .then_some((at, r))
        })
    }

    /// The base after a change of the method, while nothing is published yet: the median of the
    /// last [`BASE_RUNS`] earlier runs with the new method. `None` with fewer runs.
    pub(super) fn base(
        &self,
        at: (&str, &str),
        profile: &Value,
        date: &str,
        value: impl Fn(&Value) -> Option<f64>,
    ) -> Option<f64> {
        let past: Vec<f64> = self
            .results(at, profile, date)
            .rev()
            .filter_map(|(_, r)| value(r))
            .take(BASE_RUNS)
            .collect();
        (past.len() == BASE_RUNS)
            .then(|| comparison_base(&past))
            .flatten()
    }

    /// `path` of the ramp step with the players and movement of `step` in every earlier run:
    /// (time, value), oldest first.
    pub(super) fn step_values<'a>(
        &'a self,
        at: (&'a str, &'a str),
        profile: &'a Value,
        date: &'a str,
        step: &Value,
        path: &str,
    ) -> Vec<(&'a str, f64)> {
        self.results(at, profile, date)
            .filter_map(|(date, r)| {
                let same = r["steps"]
                    .as_array()?
                    .iter()
                    .find(|s| s["target"] == step["target"] && s["movement"] == step["movement"])?;
                Some((date, step_value(same, path)?))
            })
            .collect()
    }
}

/// A metric of a ramp step: a path into it, dots between the keys.
pub(super) fn step_value(step: &Value, path: &str) -> Option<f64> {
    path.split('.').try_fold(step, |v, k| Some(&v[k]))?.as_f64()
}

/// The value of a history key (`headline` or a key of the scenario's metrics) in a result.
pub(super) fn keyed(r: &Value, key: &str, metrics: &[Metric]) -> Option<f64> {
    if key == "headline" {
        return r["headline"].as_f64();
    }
    metrics.iter().find(|m| m.key == key)?.value(r).as_f64()
}

/// The span of a value over several earlier runs (`[span]` in the gate file).
pub(super) struct SpanLimits {
    /// The step metrics judged this way.
    pub(super) metrics: Vec<String>,
    /// How many earlier runs count.
    runs: usize,
    /// Fewer earlier runs than this are no span.
    min_runs: usize,
    /// Upper bound of the margin above the highest run.
    max_margin: f64,
    slack: f64,
}

/// The highest value that is still inside the span, and what it is made of.
#[derive(Debug, PartialEq)]
pub(super) struct Span {
    pub(super) limit: f64,
    pub(super) runs: usize,
    pub(super) median: f64,
    pub(super) highest: f64,
}

impl SpanLimits {
    pub(super) fn read(table: &toml::Table) -> Result<SpanLimits> {
        let span = table.get("span").ok_or("`[span]` is missing")?;
        let num = |key: &str| {
            span.get(key)
                .and_then(number)
                .ok_or_else(|| format!("span: `{key}` (a number) is missing"))
        };
        let count = |key: &str| {
            span.get(key)
                .and_then(toml::Value::as_integer)
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| *n > 0)
                .ok_or_else(|| format!("span: `{key}` (a count) is missing"))
        };
        Ok(SpanLimits {
            metrics: span
                .get("metrics")
                .and_then(toml::Value::as_array)
                .ok_or("span: `metrics` (a list) is missing")?
                .iter()
                .filter_map(|m| m.as_str().map(str::to_owned))
                .collect(),
            runs: count("runs")?,
            min_runs: count("min_runs")?,
            max_margin: num("max_margin")?,
            slack: num("slack")?,
        })
    }

    /// The span of `earlier` (time and value, oldest first) and the published run. A run outside
    /// the span of the runs before it never widens the span, so a regression stays outside it
    /// every night until it is fixed or published by hand.
    pub(super) fn of(
        &self,
        earlier: &[(&str, f64)],
        published: Option<(&str, f64)>,
    ) -> Option<Span> {
        let mut inside: Vec<(&str, f64)> = Vec::new();
        for &(date, value) in earlier {
            let known = published.filter(|(p, _)| *p < date);
            if self.span(&inside, known).is_none_or(|s| value <= s.limit) {
                inside.push((date, value));
            }
        }
        self.span(&inside, published)
    }

    fn span(&self, inside: &[(&str, f64)], published: Option<(&str, f64)>) -> Option<Span> {
        let last = &inside[inside.len().saturating_sub(self.runs)..];
        let mut values: Vec<f64> = last.iter().map(|(_, v)| *v).collect();
        values.extend(
            published
                .filter(|(p, _)| last.iter().all(|(date, _)| date != p))
                .map(|(_, v)| v),
        );
        if values.len() < self.min_runs {
            return None;
        }
        let highest = values.iter().copied().fold(f64::MIN, f64::max);
        let runs = values.len();
        let median = median(values)?;
        Some(Span {
            limit: highest + (highest - median).min(self.max_margin) + self.slack,
            runs,
            median,
            highest,
        })
    }
}

#[test]
fn runs_of_another_method_are_no_base() {
    let (old, new) = ("20261218T171640Z", "20261221T213659Z");
    for (a, b) in [(old, new), (new, old)] {
        assert!(method_change("farm", "soulshale", a, b).is_some());
    }
    // The references were always measured this way, and ramps build nothing.
    assert!(method_change("farm", "paper", old, new).is_none());
    assert!(method_change("flight", "soulshale", old, new).is_none());
    assert!(method_change("farm", "soulshale", new, "20261223T020005Z").is_none());
    for c in METHOD_CHANGES {
        for name in c.scenarios {
            assert!(super::SCENARIOS.iter().any(|s| s.name == *name), "{name}");
        }
    }
}

#[test]
fn a_regression_does_not_widen_the_span() {
    let limits = SpanLimits {
        metrics: Vec::new(),
        runs: 15,
        min_runs: 5,
        max_margin: 25.0,
        slack: 5.0,
    };
    let dates: Vec<String> = (10..30).map(|d| format!("202611{d}T020000Z")).collect();
    let runs = |values: &[f64]| -> Vec<(&str, f64)> {
        dates
            .iter()
            .map(String::as_str)
            .zip(values.iter().copied())
            .collect()
    };
    assert_eq!(limits.of(&runs(&[1.0, 2.0, 3.0, 4.0]), None), None);
    let normal = [10.0, 20.0, 12.0, 14.0, 11.0];
    let span = limits.of(&runs(&normal), None).unwrap();
    assert_eq!(
        (span.runs, span.median, span.highest, span.limit),
        (5, 12.0, 20.0, 33.0)
    );
    // The same regression every night stays outside; one published by hand is the new level.
    let lasting = [&normal[..], &[60.0; 6]].concat();
    assert_eq!(limits.of(&runs(&lasting), None), Some(span));
    let published = limits.of(&runs(&lasting), Some((&dates[5], 60.0))).unwrap();
    assert!(published.limit >= 65.0, "{published:?}");
    // One far outlier widens the margin only up to its bound.
    let wide = limits
        .of(&runs(&[0.0, 0.0, 0.0, 0.0, 0.0]), Some((&dates[9], 70.0)))
        .unwrap();
    assert_eq!(wide.limit, 100.0);
}
