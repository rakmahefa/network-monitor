//! Trafic par Wi-Fi (SSID), lu depuis `ssid.json`.
//!
//! Le compagnon attribue les octets mesurés à l'interface Wi-Fi au SSID
//! observé. Ici on lit seulement l'état publié.

use crate::companion;
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SsidUse {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SsidPeriod {
    pub label: String,
    pub start: String,
    pub end: String,
    pub rx: u64,
    pub tx: u64,
    pub ssids: Vec<SsidUse>,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CurrentSsid {
    pub ssid: String,
    pub interface: String,
    pub since: String,
    pub rx: u64,
    pub tx: u64,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SsidView {
    pub current: CurrentSsid,
    pub day: SsidPeriod,
    pub week: SsidPeriod,
    pub month: SsidPeriod,
    /// Message d'erreur explicite quand `ssid.json` ne peut pas être lu.
    pub error: String,
}

/// Lit le contrat `ssid.json` (écrit par le compagnon).
pub fn read() -> SsidView {
    let path = companion::state_dir().join("ssid.json");
    match companion::read_contract_cached(&path, "ssid-traffic") {
        Ok(value) => from_json(&value),
        Err(error) => SsidView { error, ..Default::default() },
    }
}

fn period(value: &Value) -> SsidPeriod {
    let mut view = SsidPeriod {
        label: value["label"].as_str().unwrap_or("").to_string(),
        start: value["start"].as_str().unwrap_or("").to_string(),
        end: value["end"].as_str().unwrap_or("").to_string(),
        rx: value["rx"].as_u64().unwrap_or(0),
        tx: value["tx"].as_u64().unwrap_or(0),
        ..Default::default()
    };
    if let Some(list) = value.get("ssids").and_then(Value::as_array) {
        for entry in list {
            let name = entry["name"].as_str().unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            view.ssids.push(SsidUse {
                name,
                rx: entry["rx"].as_u64().unwrap_or(0),
                tx: entry["tx"].as_u64().unwrap_or(0),
            });
        }
    }
    if view.rx == 0 && view.tx == 0 {
        view.rx = view.ssids.iter().map(|item| item.rx).sum();
        view.tx = view.ssids.iter().map(|item| item.tx).sum();
    }
    view
}

/// Analyse un document déjà validé. Séparé pour les tests.
pub fn from_json(value: &Value) -> SsidView {
    let mut view = SsidView::default();
    let Some(periods) = value["periods"].as_object() else {
        view.error = "ssid.json : « periods » n'est pas un objet".to_string();
        return view;
    };
    let current = value.get("current").cloned().unwrap_or(Value::Null);
    view.current = CurrentSsid {
        ssid: current["ssid"].as_str().unwrap_or("").to_string(),
        interface: current["interface"].as_str().unwrap_or("").to_string(),
        since: current["since"].as_str().unwrap_or("").to_string(),
        rx: current["rx"].as_u64().unwrap_or(0),
        tx: current["tx"].as_u64().unwrap_or(0),
    };
    view.day = periods.get("day").map(period).unwrap_or_default();
    view.week = periods.get("week").map(period).unwrap_or_default();
    view.month = periods.get("month").map(period).unwrap_or_default();
    view
}

impl SsidPeriod {
    pub fn total(&self) -> u64 {
        self.rx + self.tx
    }
}

impl SsidView {
    pub fn period(&self, key: &str) -> &SsidPeriod {
        match key {
            "week" => &self.week,
            "month" => &self.month,
            _ => &self.day,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_current_and_periods() {
        let doc = json!({
            "version": 1,
            "kind": "ssid-traffic",
            "current": {"ssid": "Maison", "interface": "wlp2s0", "since": "2026-12-18T10:00:00",
                        "rx": 1000, "tx": 200},
            "days": {},
            "periods": {
                "day": {"label": "aujourd'hui", "start": "2026-12-18", "end": "2026-12-18",
                        "rx": 1500, "tx": 300,
                        "ssids": [{"name": "Maison", "rx": 1000, "tx": 200},
                                  {"name": "Hors Wi-Fi", "rx": 500, "tx": 100}]},
                "week": {"label": "7 derniers jours",
                         "ssids": [{"name": "Atelier", "rx": 10, "tx": 5}]},
                "month": {"label": "30 derniers jours", "rx": 0, "tx": 0, "ssids": []}
            }
        });
        let view = from_json(&doc);
        assert!(view.error.is_empty());
        assert_eq!(view.current.ssid, "Maison");
        assert_eq!(view.current.interface, "wlp2s0");
        assert_eq!(view.day.ssids.len(), 2);
        assert_eq!(view.day.ssids[1].name, "Hors Wi-Fi");
        assert_eq!(view.day.total(), 1800);
        // Totaux recalculés si absents.
        assert_eq!(view.week.rx, 10);
        assert_eq!(view.week.tx, 5);
        assert_eq!(view.period("month").ssids.len(), 0);
    }

    #[test]
    fn rejects_bad_shape_with_a_message() {
        let view = from_json(&json!({"periods": "non"}));
        assert!(view.error.contains("periods"));
        let view = from_json(&json!({"periods": {}, "current": {"ssid": "Maison"}}));
        assert_eq!(view.current.ssid, "Maison");
        assert!(view.day.ssids.is_empty());
    }
}
