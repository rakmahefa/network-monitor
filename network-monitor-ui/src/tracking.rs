//! Applis suivies : applications connues et exclusions.
//!
//! Le compagnon valide et écrit `config.json`, puis publie `tracking.json`.
//! Cette page ne modifie jamais la configuration elle-même : elle envoie la
//! liste des applis masquées à `network-monitor-companion tracking --save`.

use crate::companion;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TrackedApp {
    pub name: String,
    pub tracked: bool,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Tracking {
    pub apps: Vec<TrackedApp>,
    pub excluded: Vec<String>,
    pub total: usize,
    pub tracked: usize,
    pub hidden: usize,
    pub error: String,
}

impl Tracking {
    pub fn is_excluded(&self, name: &str) -> bool {
        self.excluded.iter().any(|item| item == name)
    }
}

/// Lit `tracking.json` (contrat du compagnon).
pub fn read() -> Tracking {
    let path = companion::state_dir().join("tracking.json");
    match companion::read_contract_cached(&path, "tracking") {
        Ok(value) => from_json(&value),
        Err(error) => Tracking { error, ..Default::default() },
    }
}

fn from_json(value: &Value) -> Tracking {
    let excluded: Vec<String> = value["excluded"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let apps: Vec<TrackedApp> = value["apps"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    let name = item["name"].as_str()?.to_string();
                    let tracked = item["tracked"].as_bool().unwrap_or(true);
                    Some(TrackedApp { name, tracked })
                })
                .collect()
        })
        .unwrap_or_default();
    let total = apps.len();
    let tracked = apps.iter().filter(|app| app.tracked).count();
    Tracking {
        hidden: total.saturating_sub(tracked),
        apps,
        excluded,
        total,
        tracked,
        error: String::new(),
    }
}

pub fn start_save(excluded: &[String]) -> bool {
    let payload = json!({ "excluded_apps": excluded }).to_string();
    companion::start_action(
        "tracking",
        "Enregistrement des applis suivies…",
        vec!["tracking".to_string(), "--save".to_string(), payload],
        Duration::from_secs(15),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tracked_and_hidden_apps() {
        let value = json!({
            "version": 1, "kind": "tracking",
            "apps": [
                {"name": "codex", "tracked": true},
                {"name": "steam", "tracked": false}
            ],
            "excluded": ["steam"], "total": 2, "tracked": 1, "hidden": 1
        });
        let tracking = from_json(&value);
        assert_eq!(tracking.total, 2);
        assert_eq!(tracking.tracked, 1);
        assert_eq!(tracking.hidden, 1);
        assert!(tracking.is_excluded("steam"));
        assert!(!tracking.is_excluded("codex"));
    }
}
