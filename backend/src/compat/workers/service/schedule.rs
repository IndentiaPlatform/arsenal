//! The scheduler of `SCHEDULED_EVENT` workers (REQ-WORKERS-029): a tokio
//! loop that, while the service is enabled, fires every enabled scheduled
//! worker whose 5-field cron expression came due since the last tick.
//! Fixed `UTC`/`Z` offsets and IANA names are stored as given; the cron is
//! evaluated in UTC (no time-zone database in the fork).

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::json;

use super::exec::{self, Trigger};
use super::{model, store};
use crate::api::SharedState;
use crate::compat::later::settings;

/// Tick interval.
pub const TICK: Duration = Duration::from_secs(10);

/// The first due time in `(since, now]` of `cron`, if any.
pub fn due(cron: &str, since: DateTime<Utc>, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let schedule = model::parse_cron(cron)?;
    schedule.after(&since).next().filter(|t| *t <= now)
}

/// Start the scheduler once per process (no-op outside a tokio runtime).
pub fn start(state: &SharedState) {
    static STARTED: OnceLock<()> = OnceLock::new();
    if tokio::runtime::Handle::try_current().is_err() || STARTED.set(()).is_err() {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        let mut last: HashMap<String, DateTime<Utc>> = HashMap::new();
        loop {
            tokio::time::sleep(TICK).await;
            tick(&state, &mut last).await;
        }
    });
}

async fn tick(state: &SharedState, last: &mut HashMap<String, DateTime<Utc>>) {
    if !settings::workers_enabled(&state.db).await {
        last.clear();
        return;
    }
    let now = Utc::now();
    let workers = store::enabled_of(&state.db, model::SCHEDULED_EVENT)
        .await
        .unwrap_or_default();
    last.retain(|k, _| workers.iter().any(|w| &w.key == k));
    for w in workers {
        let since = *last
            .entry(w.key.clone())
            .or_insert(now - chrono::Duration::seconds(TICK.as_secs() as i64));
        let cron = w.stored["filterCriteria"]["schedule"]["cron"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let Some(at) = due(&cron, since, now) else {
            continue;
        };
        last.insert(w.key.clone(), now);
        if exec::in_backoff(&w.key, std::time::Instant::now()) {
            continue;
        }
        let trigger_id = at.to_rfc3339();
        let state = state.clone();
        tokio::spawn(async move {
            let mut t = Trigger::user("worker", None);
            t.extra.insert("triggerID".into(), json!(trigger_id));
            let _ = exec::execute(&state, &w, json!({"triggerID": trigger_id}), &t).await;
        });
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn every_minute_is_due_once_a_minute() {
        let t0 = Utc.with_ymd_and_hms(2026, 12, 8, 10, 0, 30).unwrap();
        let t1 = Utc.with_ymd_and_hms(2026, 12, 8, 10, 0, 50).unwrap();
        let t2 = Utc.with_ymd_and_hms(2026, 12, 8, 10, 1, 5).unwrap();
        assert_eq!(due("* * * * *", t0, t1), None);
        assert_eq!(
            due("* * * * *", t1, t2),
            Some(Utc.with_ymd_and_hms(2026, 12, 8, 10, 1, 0).unwrap())
        );
        assert_eq!(due("0 4 * * *", t1, t2), None);
        assert_eq!(due("bad", t1, t2), None);
    }
}
