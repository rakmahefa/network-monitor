//! Partage Wi-Fi (point d'accès) : état et volume du jour.
//!
//! Le compagnon écrit `sharing.json` (`kind: "wifi-sharing"`). Le trafic des
//! appareils connectés au point d'accès est purement informatif : il est exclu
//! du quota de données.

use crate::companion;
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WifiSharing {
    pub active: bool,
    pub interface: String,
    pub interfaces: Vec<String>,
    pub today: String,
    pub today_rx: u64,
    pub today_tx: u64,
    pub today_total: u64,
    pub error: String,
}

impl WifiSharing {
    /// Vrai quand le partage est actif et qu'une interface AP est connue.
    pub fn is_active(&self) -> bool {
        self.active && !self.interface.is_empty()
    }
}

fn from_json(value: &Value, today: &str) -> WifiSharing {
    let doc_today = value["today"].as_str().unwrap_or("");
    let same_day = doc_today.is_empty() || doc_today == today;
    let rx = if same_day { value["today_rx"].as_u64().unwrap_or(0) } else { 0 };
    let tx = if same_day { value["today_tx"].as_u64().unwrap_or(0) } else { 0 };
    let total = if same_day {
        value["today_total"].as_u64().unwrap_or(rx + tx)
    } else {
        0
    };
    let interfaces = value["interfaces"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .filter(|name| !name.trim().is_empty())
                .map(|name| name.trim().to_string())
                .collect()
        })
        .unwrap_or_default();
    WifiSharing {
        active: value["active"].as_bool().unwrap_or(false),
        interface: value["interface"].as_str().unwrap_or("").to_string(),
        interfaces,
        today: doc_today.to_string(),
        today_rx: rx,
        today_tx: tx,
        today_total: total,
        error: value["error"].as_str().unwrap_or("").to_string(),
    }
}

/// Lit `sharing.json`. Un fichier absent signifie « partage inactif ».
pub fn read() -> WifiSharing {
    let path = companion::state_dir().join("sharing.json");
    match companion::read_contract_cached(&path, "wifi-sharing") {
        Ok(value) => from_json(&value, &crate::data::today()),
        Err(error) => {
            if path.exists() {
                WifiSharing { error, ..Default::default() }
            } else {
                WifiSharing::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_today_sharing_volume() {
        let value = json!({
            "version": 1, "kind": "wifi-sharing", "active": true,
            "interface": "ap0", "interfaces": ["ap0"], "today": "2026-12-21",
            "today_rx": 300, "today_tx": 700, "today_total": 1000, "error": ""
        });
        let view = from_json(&value, "2026-12-21");
        assert!(view.is_active());
        assert_eq!(view.interface, "ap0");
        assert_eq!(view.today_rx, 300);
        assert_eq!(view.today_tx, 700);
        assert_eq!(view.today_total, 1000);
    }

    #[test]
    fn stale_day_is_shown_as_zero_but_keeps_state() {
        let value = json!({
            "version": 1, "kind": "wifi-sharing", "active": true,
            "interface": "ap0", "interfaces": ["ap0"], "today": "2026-12-20",
            "today_rx": 300, "today_tx": 700, "today_total": 1000, "error": ""
        });
        let view = from_json(&value, "2026-12-21");
        assert!(view.is_active());
        assert_eq!(view.today_rx, 0);
        assert_eq!(view.today_tx, 0);
        assert_eq!(view.today_total, 0);
        assert_eq!(view.error, "");
    }

    #[test]
    fn day_without_traffic_is_zero_without_error() {
        let value = json!({
            "version": 1, "kind": "wifi-sharing", "active": true,
            "interface": "ap0", "interfaces": ["ap0"], "today": "2026-12-21",
            "today_rx": 0, "today_tx": 0, "today_total": 0, "error": ""
        });
        let view = from_json(&value, "2026-12-21");
        assert!(view.is_active());
        assert_eq!(view.today_rx, 0);
        assert_eq!(view.today_tx, 0);
        assert_eq!(view.today_total, 0);
        assert_eq!(view.error, "");
    }

    #[test]
    fn inactive_default_has_no_error() {
        let view = from_json(&json!({"version": 1, "kind": "wifi-sharing"}), "2026-12-21");
        assert!(!view.is_active());
        assert_eq!(view.today_total, 0);
        assert_eq!(view.error, "");
    }

    #[test]
    fn error_is_kept_for_unavailable_sharing() {
        let value = json!({
            "version": 1, "kind": "wifi-sharing", "active": false,
            "interface": "", "interfaces": [], "today": "2026-12-21",
            "today_rx": 0, "today_tx": 0, "today_total": 0,
            "error": "détection du partage indisponible"
        });
        let view = from_json(&value, "2026-12-21");
        assert!(!view.is_active());
        assert_eq!(view.error, "détection du partage indisponible");
    }

    #[test]
    fn inactive_default_is_empty() {
        let view = WifiSharing::default();
        assert!(!view.is_active());
        assert_eq!(view.today_total, 0);
    }
}
