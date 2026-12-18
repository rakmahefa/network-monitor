//! Magasin de trafic unifié : contrat `traffic.json`.
//!
//! Une mesure est une cellule (application, réseau, interface) avec `rx` et
//! `tx`. `hours` indexe les cellules par heure locale (`AAAA-MM-JJTHH`),
//! `days` par jour local (`AAAA-MM-JJ`). Le réseau est un libellé : un SSID,
//! « Hors Wi-Fi », « SSID masqué » ou « Données mobiles ».
//!
//! Le compagnon est le seul à écrire ce document ; l'interface le lit sans
//! appel système. Pas encore branché à l'écran (étape 1 du contrat).

use crate::companion;
use serde_json::Value;

pub const KIND: &str = "traffic-store";
pub const APP_OTHER: &str = "Non attribué";
pub const NET_OFF_WIFI: &str = "Hors Wi-Fi";
pub const NET_WIFI_HIDDEN: &str = "SSID masqué";
pub const NET_MOBILE: &str = "Données mobiles";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrafficFact {
    pub app: String,
    pub network: String,
    pub iface: String,
    pub rx: u64,
    pub tx: u64,
}

impl TrafficFact {
    pub fn total(&self) -> u64 {
        self.rx + self.tx
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrafficBucket {
    /// Clé de l'heure (`AAAA-MM-JJTHH`) ou du jour (`AAAA-MM-JJ`).
    pub key: String,
    pub facts: Vec<TrafficFact>,
}

impl TrafficBucket {
    pub fn total_rx(&self) -> u64 {
        self.facts.iter().map(|fact| fact.rx).sum()
    }

    pub fn total_tx(&self) -> u64 {
        self.facts.iter().map(|fact| fact.tx).sum()
    }

    pub fn total(&self) -> u64 {
        self.total_rx() + self.total_tx()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrafficStore {
    pub hours: Vec<TrafficBucket>,
    pub days: Vec<TrafficBucket>,
    /// Message d'erreur explicite quand `traffic.json` ne peut pas être lu.
    pub error: String,
}

impl TrafficStore {
    pub fn hour(&self, key: &str) -> Option<&TrafficBucket> {
        self.hours.iter().find(|bucket| bucket.key == key)
    }

    pub fn day(&self, key: &str) -> Option<&TrafficBucket> {
        self.days.iter().find(|bucket| bucket.key == key)
    }
}

/// Lit le contrat `traffic.json` (écrit par le compagnon).
pub fn read() -> TrafficStore {
    let path = companion::state_dir().join("traffic.json");
    match companion::read_contract(&path, KIND) {
        Ok(value) => from_json(&value),
        Err(error) => TrafficStore { error, ..Default::default() },
    }
}

fn digits(bytes: &[u8]) -> bool {
    bytes.iter().all(u8::is_ascii_digit)
}

fn number(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0u32, |acc, byte| acc * 10 + u32::from(byte - b'0'))
}

fn valid_day_bytes(bytes: &[u8]) -> bool {
    bytes.len() == 10
        && digits(&bytes[0..4])
        && bytes[4] == b'-'
        && digits(&bytes[5..7])
        && bytes[7] == b'-'
        && digits(&bytes[8..10])
        && (1..=12).contains(&number(&bytes[5..7]))
        && (1..=31).contains(&number(&bytes[8..10]))
}

fn valid_day_key(key: &str) -> bool {
    valid_day_bytes(key.as_bytes())
}

fn valid_hour_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    bytes.len() == 13
        && valid_day_bytes(&bytes[..10])
        && bytes[10] == b'T'
        && digits(&bytes[11..13])
        && number(&bytes[11..13]) <= 23
}

fn fact(value: &Value) -> Option<TrafficFact> {
    let app = value.get("app")?.as_str()?.trim();
    let network = value.get("network")?.as_str()?.trim();
    if app.is_empty() || network.is_empty() {
        return None;
    }
    let iface = value.get("iface").and_then(Value::as_str).unwrap_or("").trim();
    let rx = value.get("rx").and_then(Value::as_u64).unwrap_or(0);
    let tx = value.get("tx").and_then(Value::as_u64).unwrap_or(0);
    if rx == 0 && tx == 0 {
        return None;
    }
    Some(TrafficFact {
        app: app.to_string(),
        network: network.to_string(),
        iface: iface.to_string(),
        rx,
        tx,
    })
}

fn bucket(value: &Value, key: &str, hour: bool) -> Option<TrafficBucket> {
    if !(if hour { valid_hour_key(key) } else { valid_day_key(key) }) {
        return None;
    }
    let list = value.as_array()?;
    let mut facts: Vec<TrafficFact> = Vec::new();
    for item in list {
        let Some(next) = fact(item) else {
            continue;
        };
        if let Some(existing) = facts
            .iter_mut()
            .find(|cell| cell.app == next.app && cell.network == next.network && cell.iface == next.iface)
        {
            existing.rx = existing.rx.saturating_add(next.rx);
            existing.tx = existing.tx.saturating_add(next.tx);
        } else {
            facts.push(next);
        }
    }
    if facts.is_empty() {
        return None;
    }
    facts.sort_by(|a, b| (&a.app, &a.network, &a.iface).cmp(&(&b.app, &b.network, &b.iface)));
    Some(TrafficBucket { key: key.to_string(), facts })
}

fn buckets(value: Option<&Value>, hour: bool) -> Vec<TrafficBucket> {
    let mut out = Vec::new();
    if let Some(map) = value.and_then(Value::as_object) {
        for (key, entries) in map {
            if let Some(item) = bucket(entries, key, hour) {
                out.push(item);
            }
        }
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

/// Analyse un document déjà validé. Séparé pour les tests.
pub fn from_json(value: &Value) -> TrafficStore {
    let mut store = TrafficStore::default();
    for field in ["hours", "days"] {
        if let Some(node) = value.get(field) {
            if !node.is_object() {
                store.error = format!("traffic.json : « {field} » n'est pas un objet");
                return store;
            }
        }
    }
    store.hours = buckets(value.get("hours"), true);
    store.days = buckets(value.get("days"), false);
    store
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merges_sorts_and_drops_malformed() {
        let doc = json!({
            "version": 1,
            "kind": "traffic-store",
            "hours": {
                "2026-12-18T14": [
                    {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 10, "tx": 2},
                    {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 5, "tx": 1},
                    {"app": "spotify", "network": "Maison 5G", "iface": "wlan0", "rx": 0, "tx": 0},
                    {"app": "", "network": "Maison 5G", "iface": "wlan0", "rx": 7, "tx": 0},
                    {"app": "curl", "network": "Maison 5G", "iface": "wlan0", "rx": -4, "tx": 0},
                    {"app": "curl", "network": "Maison 5G", "iface": "wlan0", "rx": "9", "tx": 0},
                    "pas une cellule",
                    {"app": "Non attribué", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 3, "tx": 4}
                ],
                "2026-12-18T25": [{"app": "x", "network": "y", "iface": "z", "rx": 1, "tx": 0}],
                "n'importe quoi": [{"app": "x", "network": "y", "iface": "z", "rx": 1, "tx": 0}],
                "2026-12-17T09": [{"app": "curl", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 1, "tx": 1}]
            },
            "days": {
                "2026-12-18": [
                    {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 15, "tx": 3}
                ],
                "2026-13-01": [{"app": "x", "network": "y", "iface": "z", "rx": 1, "tx": 0}]
            }
        });
        let store = from_json(&doc);
        assert!(store.error.is_empty());
        assert_eq!(store.hours.len(), 2);
        let hour = store.hour("2026-12-18T14").unwrap();
        assert_eq!(
            hour.facts,
            vec![
                TrafficFact {
                    app: "Non attribué".to_string(),
                    network: "Hors Wi-Fi".to_string(),
                    iface: "eth0".to_string(),
                    rx: 3,
                    tx: 4
                },
                TrafficFact {
                    app: "firefox".to_string(),
                    network: "Maison 5G".to_string(),
                    iface: "wlan0".to_string(),
                    rx: 15,
                    tx: 3
                }
            ]
        );
        assert_eq!(hour.total_rx(), 18);
        assert_eq!(hour.total_tx(), 7);
        assert_eq!(hour.total(), 25);
        let day = store.day("2026-12-18").unwrap();
        assert_eq!(day.facts[0].rx, 15);
        assert!(store.day("2026-13-01").is_none());
        assert_eq!(store.hours[0].key, "2026-12-17T09");
        // Les libellés du contrat restent stables.
        assert_eq!(APP_OTHER, "Non attribué");
        assert_eq!(NET_OFF_WIFI, "Hors Wi-Fi");
        assert_eq!(NET_WIFI_HIDDEN, "SSID masqué");
        assert_eq!(NET_MOBILE, "Données mobiles");
    }

    #[test]
    fn rejects_non_object_buckets_with_a_message() {
        let store = from_json(&json!({"hours": []}));
        assert!(store.error.contains("hours"));
        let store = from_json(&json!({"days": "non"}));
        assert!(store.error.contains("days"));
        // Un document sans heures ni jours reste lisible et vide.
        let store = from_json(&json!({}));
        assert!(store.error.is_empty());
        assert!(store.hours.is_empty());
        assert!(store.days.is_empty());
    }
}
