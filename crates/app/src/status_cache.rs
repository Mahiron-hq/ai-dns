//! The last status, so that opening the window does not repeat a check made moments ago.

use std::path::Path;

use aidns_core::flow::status::Status;
use aidns_core::platform::Platform;
use serde::{Deserialize, Serialize};

const FILE: &str = "last-status.json";

#[derive(Serialize, Deserialize)]
struct Saved {
    taken: u64,
    stamp: String,
    status: Status,
}

/// Differs after AI-DNS was applied or restored.
pub fn stamp(platform: &dyn Platform) -> String {
    aidns_core::flow::load_ledger(platform)
        .map(|l| {
            let applied = l.applied.map(|a| a.time).unwrap_or_default();
            format!("{applied}|{}", l.records.len())
        })
        .unwrap_or_default()
}

/// Saves a status under the current user data folder.
pub fn remember(platform: &dyn Platform, status: &Status) {
    if let Some(dir) = crate::config::user_dir() {
        save(&dir, aidns_system::unix_now(), &stamp(platform), status);
    }
}

pub fn save(dir: &Path, now: u64, stamp: &str, status: &Status) {
    let saved = Saved {
        taken: now,
        stamp: stamp.to_string(),
        status: status.clone(),
    };
    if let Ok(text) = serde_json::to_string(&saved) {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(dir.join(FILE), text);
    }
}

/// The saved status if it is younger than `max_age` seconds and the ledger has not changed since.
pub fn fresh(dir: &Path, now: u64, stamp: &str, max_age: u64) -> Option<Status> {
    let text = std::fs::read_to_string(dir.join(FILE)).ok()?;
    let saved: Saved = serde_json::from_str(&text).ok()?;
    (saved.stamp == stamp && now >= saved.taken && now - saved.taken <= max_age)
        .then_some(saved.status)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> Status {
        Status {
            applied: None,
            owned_changes: 0,
            ledger_problem: None,
            adapters: Vec::new(),
            routes: Vec::new(),
            environment: aidns_core::environment::Environment::default(),
            intercepted: false,
            services: Vec::new(),
            required_failing: 0,
            legacy: false,
            in_place: true,
        }
    }

    #[test]
    fn a_young_status_with_the_same_ledger_is_reused() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), 1000, "a|1", &status());
        assert_eq!(fresh(dir.path(), 1060, "a|1", 120), Some(status()));
    }

    #[test]
    fn an_old_changed_or_damaged_status_is_not_reused() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(fresh(dir.path(), 5, "a|1", 120), None);
        save(dir.path(), 1000, "a|1", &status());
        assert_eq!(fresh(dir.path(), 1500, "a|1", 120), None);
        assert_eq!(fresh(dir.path(), 1010, "b|2", 120), None);
        assert_eq!(fresh(dir.path(), 900, "a|1", 120), None);
        std::fs::write(dir.path().join(FILE), "{").unwrap();
        assert_eq!(fresh(dir.path(), 1010, "a|1", 120), None);
    }
}
