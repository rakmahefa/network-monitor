//! Magasin de trafic unifié : contrat `traffic.json`.
//!
//! Une mesure est une cellule (application, réseau, interface) avec `rx` et
//! `tx`. `hours` indexe les cellules par heure locale (`AAAA-MM-JJTHH`),
//! `days` par jour local (`AAAA-MM-JJ`). Le réseau est un libellé : un SSID,
//! « Hors Wi-Fi », « SSID masqué » ou « Données mobiles ».
//!
//! Le compagnon est le seul à écrire ce document ; l'interface le lit sans
//! appel système.

use crate::companion;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

pub const KIND: &str = "traffic-store";
#[allow(dead_code)]
pub const APP_OTHER: &str = "Non attribué";
#[allow(dead_code)]
pub const NET_OFF_WIFI: &str = "Hors Wi-Fi";
#[allow(dead_code)]
pub const NET_WIFI_HIDDEN: &str = "SSID masqué";
#[allow(dead_code)]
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

#[allow(dead_code)]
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

#[allow(dead_code)]
impl TrafficStore {
    pub fn hour(&self, key: &str) -> Option<&TrafficBucket> {
        self.hours.iter().find(|bucket| bucket.key == key)
    }

    pub fn day(&self, key: &str) -> Option<&TrafficBucket> {
        self.days.iter().find(|bucket| bucket.key == key)
    }

    /// Libellés de réseau de l'archive, du plus utilisé au moins utilisé.
    pub fn network_labels(&self) -> Vec<String> {
        let mut totals: BTreeMap<String, u64> = BTreeMap::new();
        for bucket in &self.days {
            for fact in &bucket.facts {
                *totals.entry(fact.network.clone()).or_insert(0) += fact.total();
            }
        }
        let mut list: Vec<(String, u64)> = totals.into_iter().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        list.into_iter().map(|(name, _)| name).collect()
    }

    /// SSID observés, hors libellés réservés aux autres types de réseau.
    pub fn wifi_ssid_labels(&self) -> Vec<String> {
        self.network_labels()
            .into_iter()
            .filter(|name| {
                !matches!(name.as_str(), NET_OFF_WIFI | NET_WIFI_HIDDEN | NET_MOBILE)
            })
            .collect()
    }

    /// Totaux (rx, tx) par jour d'un réseau, bornés à `[start, end]` inclus.
    pub fn totals_by_day(&self, network: &str, start: &str, end: &str) -> BTreeMap<String, (u64, u64)> {
        let mut out: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for bucket in &self.days {
            if bucket.key.as_str() < start || bucket.key.as_str() > end {
                continue;
            }
            for fact in &bucket.facts {
                if fact.network != network {
                    continue;
                }
                let slot = out.entry(bucket.key.clone()).or_insert((0, 0));
                slot.0 += fact.rx;
                slot.1 += fact.tx;
            }
        }
        out
    }

    /// Totaux par application d'un réseau entre deux dates incluses, du plus utilisé au moins utilisé.
    pub fn app_totals(&self, network: &str, start: &str, end: &str) -> Vec<(String, u64, u64)> {
        let mut merged: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for bucket in &self.days {
            if bucket.key.as_str() < start || bucket.key.as_str() > end {
                continue;
            }
            for fact in &bucket.facts {
                if fact.network != network {
                    continue;
                }
                let slot = merged.entry(fact.app.clone()).or_insert((0, 0));
                slot.0 += fact.rx;
                slot.1 += fact.tx;
            }
        }
        sort_apps(merged)
    }

    /// Totaux par jour et par application d'un réseau, en une seule passe sur
    /// `days` (équivaut à `totals_by_day` + `app_totals`).
    pub fn day_range_summary(&self, network: &str, start: &str, end: &str) -> DayRange {
        let mut totals: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        let mut apps: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for bucket in &self.days {
            if bucket.key.as_str() < start || bucket.key.as_str() > end {
                continue;
            }
            for fact in &bucket.facts {
                if fact.network != network {
                    continue;
                }
                let day_slot = totals.entry(bucket.key.clone()).or_insert((0, 0));
                day_slot.0 += fact.rx;
                day_slot.1 += fact.tx;
                let app_slot = apps.entry(fact.app.clone()).or_insert((0, 0));
                app_slot.0 += fact.rx;
                app_slot.1 += fact.tx;
            }
        }
        DayRange { totals, apps: sort_apps(apps) }
    }

    /// Douze tranches de 2 h d'une journée, applications du jour et applications
    /// de la tranche sélectionnée, en une seule passe sur `hours`.
    pub fn day_hours_summary(
        &self,
        network: &str,
        day: &str,
        selected_bin: Option<usize>,
    ) -> DayHours {
        let selected_bin = selected_bin.filter(|index| *index < 12);
        let mut bins = vec![(0u64, 0u64); 12];
        let mut day_apps: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        let mut bin_apps: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for bucket in &self.hours {
            let Some(hour) = hour_of(&bucket.key, day) else {
                continue;
            };
            let bin = hour / 2;
            for fact in &bucket.facts {
                if fact.network != network {
                    continue;
                }
                bins[bin].0 += fact.rx;
                bins[bin].1 += fact.tx;
                let slot = day_apps.entry(fact.app.clone()).or_insert((0, 0));
                slot.0 += fact.rx;
                slot.1 += fact.tx;
                if selected_bin == Some(bin) {
                    let slot = bin_apps.entry(fact.app.clone()).or_insert((0, 0));
                    slot.0 += fact.rx;
                    slot.1 += fact.tx;
                }
            }
        }
        DayHours { bins, apps: sort_apps(day_apps), bin_apps: sort_apps(bin_apps) }
    }

    /// Totaux (rx, tx) par heure, bornés aux clés incluses.
    pub fn totals_by_hour_range(
        &self,
        network: &str,
        start: &str,
        end: &str,
    ) -> BTreeMap<String, (u64, u64)> {
        let mut out: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for bucket in &self.hours {
            if bucket.key.as_str() < start || bucket.key.as_str() > end {
                continue;
            }
            for fact in &bucket.facts {
                if fact.network != network {
                    continue;
                }
                let slot = out.entry(bucket.key.clone()).or_insert((0, 0));
                slot.0 += fact.rx;
                slot.1 += fact.tx;
            }
        }
        out
    }

    /// Totaux par application sur une plage horaire, du plus utilisé au moins utilisé.
    pub fn app_totals_by_hour_range(
        &self,
        network: &str,
        start: &str,
        end: &str,
    ) -> Vec<(String, u64, u64)> {
        let mut merged: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for bucket in &self.hours {
            if bucket.key.as_str() < start || bucket.key.as_str() > end {
                continue;
            }
            for fact in &bucket.facts {
                if fact.network != network {
                    continue;
                }
                let slot = merged.entry(fact.app.clone()).or_insert((0, 0));
                slot.0 += fact.rx;
                slot.1 += fact.tx;
            }
        }
        sort_apps(merged)
    }
}

/// Résultat de [`TrafficStore::day_range_summary`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DayRange {
    pub totals: BTreeMap<String, (u64, u64)>,
    pub apps: Vec<(String, u64, u64)>,
}

/// Résultat de [`TrafficStore::day_hours_summary`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DayHours {
    /// Douze tranches de 2 h, de `00h` à `22h`.
    pub bins: Vec<(u64, u64)>,
    /// Applications de la journée entière.
    pub apps: Vec<(String, u64, u64)>,
    /// Applications de la tranche demandée (vide sans tranche).
    pub bin_apps: Vec<(String, u64, u64)>,
}

/// Classe les applications du plus utilisé au moins utilisé, puis par nom.
fn sort_apps(merged: BTreeMap<String, (u64, u64)>) -> Vec<(String, u64, u64)> {
    let mut list: Vec<(String, u64, u64)> =
        merged.into_iter().map(|(name, (rx, tx))| (name, rx, tx)).collect();
    list.sort_by(|a, b| {
        (b.1 + b.2)
            .cmp(&(a.1 + a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    list
}

/// Heure locale d'une clé `AAAA-MM-JJTHH` du jour demandé.
fn hour_of(key: &str, day: &str) -> Option<usize> {
    let hour = key.strip_prefix(day)?.strip_prefix('T')?;
    if hour.len() != 2 {
        return None;
    }
    hour.parse::<usize>().ok().filter(|hour| *hour < 24)
}

/// Lit le contrat `traffic.json` (écrit par le compagnon).
///
/// Le magasin 90 jours n'est reconstruit que lorsque le fichier change : les
/// cycles de collecte suivants réutilisent la même valeur.
pub fn read() -> Arc<TrafficStore> {
    static CACHE: companion::Memo<TrafficStore> = OnceLock::new();
    let path = companion::state_dir().join("traffic.json");
    companion::memoized(&CACHE, &path, |path| {
        Ok(from_json(&companion::read_contract(path, KIND)?))
    })
    .unwrap_or_else(|error| Arc::new(TrafficStore { error, ..Default::default() }))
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
    fn summaries_by_network_day_and_app() {
        let doc = json!({
            "version": 1,
            "kind": "traffic-store",
            "hours": {},
            "days": {
                "2026-12-16": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 100, "tx": 10},
                    {"app": "Non attribué", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 50, "tx": 5}
                ],
                "2026-12-18": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 200, "tx": 20},
                    {"app": "bun", "network": "Maison", "iface": "wlan0", "rx": 30, "tx": 0},
                    {"app": "Atelier", "network": "Atelier", "iface": "wlan0", "rx": 5, "tx": 1}
                ]
            }
        });
        let store = from_json(&doc);
        assert_eq!(store.network_labels(), vec!["Maison", "Hors Wi-Fi", "Atelier"]);
        assert_eq!(store.wifi_ssid_labels(), vec!["Maison", "Atelier"]);

        let week = store.totals_by_day("Maison", "2026-12-12", "2026-12-18");
        assert_eq!(week.len(), 2);
        assert_eq!(week.get("2026-12-16"), Some(&(100, 10)));
        assert_eq!(week.get("2026-12-18"), Some(&(230, 20)));
        // Les jours hors bornes sont exclus.
        let narrow = store.totals_by_day("Maison", "2026-12-17", "2026-12-18");
        assert_eq!(narrow.len(), 1);
        assert_eq!(narrow.get("2026-12-18"), Some(&(230, 20)));

        let apps = store.app_totals("Maison", "2026-12-12", "2026-12-18");
        assert_eq!(
            apps,
            vec![
                ("firefox".to_string(), 300, 30),
                ("bun".to_string(), 30, 0)
            ]
        );
        assert!(store.app_totals("Absent", "2026-12-12", "2026-12-18").is_empty());
    }

    #[test]
    fn summaries_by_network_hour_and_app() {
        let doc = json!({
            "hours": {
                "2026-12-18T08": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 100, "tx": 10},
                    {"app": "firefox", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 900, "tx": 0}
                ],
                "2026-12-18T09": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 200, "tx": 20},
                    {"app": "bun", "network": "Maison", "iface": "wlan0", "rx": 30, "tx": 0}
                ],
                "2026-12-18T12": [
                    {"app": "outside", "network": "Maison", "iface": "wlan0", "rx": 500, "tx": 0}
                ]
            }
        });
        let store = from_json(&doc);
        let totals = store.totals_by_hour_range("Maison", "2026-12-18T08", "2026-12-18T09");
        assert_eq!(totals, BTreeMap::from([
            ("2026-12-18T08".to_string(), (100, 10)),
            ("2026-12-18T09".to_string(), (230, 20)),
        ]));
        assert_eq!(
            store.app_totals_by_hour_range("Maison", "2026-12-18T08", "2026-12-18T09"),
            vec![("firefox".to_string(), 300, 30), ("bun".to_string(), 30, 0)]
        );
    }

    #[test]
    fn single_pass_summaries_match_the_ranged_helpers() {
        let doc = json!({
            "hours": {
                // Journée voisine : ne doit jamais entrer dans les tranches du 18.
                "2026-12-17T23": [
                    {"app": "veille", "network": "Maison", "iface": "wlan0", "rx": 9000, "tx": 900}
                ],
                "2026-12-18T00": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 100, "tx": 10},
                    {"app": "bun", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 999, "tx": 0}
                ],
                "2026-12-18T01": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 50, "tx": 5}
                ],
                "2026-12-18T12": [
                    {"app": "alpha", "network": "Maison", "iface": "wlan0", "rx": 30, "tx": 0},
                    {"app": "zulu", "network": "Maison", "iface": "wlan0", "rx": 0, "tx": 30}
                ],
                "2026-12-18T23": [
                    {"app": "bun", "network": "Maison", "iface": "wlan0", "rx": 7, "tx": 3}
                ]
            },
            "days": {
                "2026-12-11": [
                    {"app": "hors", "network": "Maison", "iface": "wlan0", "rx": 1, "tx": 1}
                ],
                "2026-12-16": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 100, "tx": 10}
                ],
                "2026-12-18": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 200, "tx": 20},
                    {"app": "bun", "network": "Maison", "iface": "wlan0", "rx": 30, "tx": 0},
                    {"app": "zulu", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 500, "tx": 0}
                ],
                "2026-12-19": [
                    {"app": "hors", "network": "Maison", "iface": "wlan0", "rx": 2, "tx": 2}
                ]
            }
        });
        let store = from_json(&doc);

        let expected_bins: Vec<(u64, u64)> = (0..12)
            .map(|index| {
                let start = format!("2026-12-18T{:02}", index * 2);
                let end = format!("2026-12-18T{:02}", index * 2 + 1);
                let totals = store.totals_by_hour_range("Maison", &start, &end);
                (
                    totals.values().map(|value| value.0).sum(),
                    totals.values().map(|value| value.1).sum(),
                )
            })
            .collect();
        let expected_apps =
            store.app_totals_by_hour_range("Maison", "2026-12-18T00", "2026-12-18T23");
        assert_eq!(
            expected_apps,
            vec![
                ("firefox".to_string(), 150, 15),
                ("alpha".to_string(), 30, 0),
                ("zulu".to_string(), 0, 30),
                ("bun".to_string(), 7, 3)
            ]
        );

        for bin in 0..12 {
            let summary = store.day_hours_summary("Maison", "2026-12-18", Some(bin));
            assert_eq!(summary.bins, expected_bins);
            assert_eq!(summary.apps, expected_apps);
            let start = format!("2026-12-18T{:02}", bin * 2);
            let end = format!("2026-12-18T{:02}", bin * 2 + 1);
            assert_eq!(
                summary.bin_apps,
                store.app_totals_by_hour_range("Maison", &start, &end),
                "tranche {bin}"
            );
        }

        // La tranche 0 couvre 00 h et 01 h : firefox seulement, sans le « veille » de la veille.
        let first = store.day_hours_summary("Maison", "2026-12-18", Some(0));
        assert_eq!(first.bins[0], (150, 15));
        assert_eq!(first.bin_apps, vec![("firefox".to_string(), 150, 15)]);
        // 23 h appartient à la tranche 22 h → 23 h.
        assert_eq!(first.bins[11], (7, 3));
        assert_eq!(first.bins[11], expected_bins[11]);

        // Sans sélection, ou au-delà des douze tranches, aucun détail d'application.
        let none = store.day_hours_summary("Maison", "2026-12-18", None);
        assert_eq!(none.bins, expected_bins);
        assert!(none.bin_apps.is_empty());
        assert!(store
            .day_hours_summary("Maison", "2026-12-18", Some(12))
            .bin_apps
            .is_empty());

        // Jour ou réseau absent : douze barres à zéro, aucune application.
        let empty = store.day_hours_summary("Atelier", "2026-12-18", Some(3));
        assert_eq!(empty.bins, vec![(0, 0); 12]);
        assert!(empty.apps.is_empty());
        assert!(empty.bin_apps.is_empty());

        let range = store.day_range_summary("Maison", "2026-12-12", "2026-12-18");
        assert_eq!(range.totals, store.totals_by_day("Maison", "2026-12-12", "2026-12-18"));
        assert_eq!(range.apps, store.app_totals("Maison", "2026-12-12", "2026-12-18"));
        assert_eq!(
            range.apps,
            vec![
                ("firefox".to_string(), 300, 30),
                ("bun".to_string(), 30, 0)
            ]
        );
        assert!(store
            .day_range_summary("Atelier", "2026-12-12", "2026-12-18")
            .totals
            .is_empty());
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
