//! The load of the benchmark host around a measurement.

use serde_json::{Value, json};

use super::{MAX_STEAL_PERCENT, OVERLOAD_PER_CPU, bench_json, mean, round};

/// Host load averages and the test server's CPU pressure counter now (`Null` when unknown).
pub(crate) fn load_sample(host: &str) -> Value {
    bench_json(host, &["load"]).unwrap_or(Value::Null)
}

/// The load between two samples: the host's load (mean of the 1-minute averages at both ends
/// and the 5-minute one at the end), the share of time the test server's tasks waited for a
/// CPU, the share of CPU time the hypervisor gave to other machines (steal), and whether the
/// host was overloaded (load per host CPU above 1, or more than 5 % steal).
pub(crate) fn load_window(before: &Value, after: &Value, hw: &Value) -> Value {
    let (Some(t0), Some(t1)) = (before["t"].as_f64(), after["t"].as_f64()) else {
        return Value::Null;
    };
    let loads: Vec<f64> = [&before["load1"], &after["load1"], &after["load5"]]
        .iter()
        .filter_map(|v| v.as_f64())
        .collect();
    let host_load = mean(&loads);
    let pressure = match (
        before["cpu_pressure_some_us"].as_f64(),
        after["cpu_pressure_some_us"].as_f64(),
    ) {
        (Some(a), Some(b)) if t1 > t0 => Some((b - a) / ((t1 - t0) * 1e6) * 100.0),
        _ => None,
    };
    let per_cpu = host_load
        .zip(hw["host_cpus"].as_f64().filter(|n| *n > 0.0))
        .map(|(l, n)| l / n);
    let steal = match (
        before["steal_s"].as_f64(),
        after["steal_s"].as_f64(),
        hw["cpus"].as_f64().filter(|n| *n > 0.0),
    ) {
        (Some(a), Some(b), Some(n)) if t1 > t0 => Some((b - a) / ((t1 - t0) * n) * 100.0),
        _ => None,
    };
    json!({
        "seconds": round(Some(t1 - t0)),
        "host_load": round(host_load),
        "host_load_per_cpu": round(per_cpu),
        "cpu_pressure_percent": round(pressure),
        "steal_percent": round(steal),
        "unreliable": per_cpu.is_some_and(|l| l > OVERLOAD_PER_CPU)
            || steal.is_some_and(|s| s > MAX_STEAL_PERCENT),
    })
}
