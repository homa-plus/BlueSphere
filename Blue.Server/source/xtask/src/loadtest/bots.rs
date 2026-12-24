//! The load bots during a ramp: how many are online, whether their process ended and whether
//! they are at their CPU limit.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::{Collected, Result, Session};

impl Collected {
    /// Bots online in the newest report and bots that joined or failed so far.
    pub(crate) fn bots_online(&self) -> (u64, u64) {
        let last = self.bots.last().map(|(_, v)| v.clone()).unwrap_or_default();
        let field = |k: &str| last.get(k).and_then(Value::as_u64).unwrap_or(0);
        (field("online"), field("joined") + field("failed"))
    }

    /// Whether the load bots are at their CPU limit and the ramp that started at `since`
    /// crawls: over its last 30 s they used at least 90 % of each of their CPUs and fewer than
    /// 5 bots per second joined or failed. More players would measure the load generator, not
    /// the server.
    pub(crate) fn bots_saturated(&self, since: f64) -> Option<String> {
        let (t, last) = self.bots.last()?;
        let (t0, first) = self
            .bots
            .iter()
            .find(|(t0, _)| *t0 >= since.max(t - 30.0))?;
        let dt = t - t0;
        let cpus = last["cpus"].as_f64().filter(|c| *c > 0.0)?;
        let delta = |k: &str| last[k].as_f64().unwrap_or(0.0) - first[k].as_f64().unwrap_or(0.0);
        let ticks = f64::from(u32::try_from(self.clock_ticks).unwrap_or(100).max(1));
        let cpu = delta("cpu_ticks") * 100.0 / ticks / dt.max(1.0);
        let settled = delta("joined") + delta("failed");
        (dt >= 25.0 && cpu >= 90.0 * cpus && settled < 5.0 * dt)
            .then(|| format!("the load bots used {cpu:.0} % of their {cpus} CPUs"))
    }
}

impl Session {
    /// Waits until `n` bots are online; gives up after 30 s without join progress or when the
    /// load bot ended. Returns whether all are online.
    pub(crate) fn wait_online(&mut self, n: u64) -> Result<bool> {
        let mut last_progress = (0u64, Instant::now());
        let since = self.now();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let (online, settled) = self.data.lock().map_err(|_| "poisoned")?.bots_online();
            if online >= n {
                return Ok(true);
            }
            if let Some(status) = self.bots_ended() {
                println!("   the load bot ended ({status}) at {online}/{n} players");
                return Ok(false);
            }
            if let Some(why) = self
                .data
                .lock()
                .map_err(|_| "poisoned")?
                .bots_saturated(since)
            {
                println!("   {why} at {online}/{n} players");
                self.bots_saturated = Some(why);
                return Ok(false);
            }
            if settled != last_progress.0 {
                last_progress = (settled, Instant::now());
            } else if last_progress.1.elapsed() > Duration::from_secs(30) {
                println!("   no join progress for 30 s at {online}/{n} players");
                return Ok(false);
            }
        }
    }

    /// The load bot's exit status once it has ended (killed by the OOM killer, crashed): its
    /// bots are gone, which says nothing about the server.
    pub(crate) fn bots_ended(&mut self) -> Option<String> {
        match self.bot.try_wait() {
            Ok(Some(status)) => Some(status.to_string()),
            _ => None,
        }
    }
}
