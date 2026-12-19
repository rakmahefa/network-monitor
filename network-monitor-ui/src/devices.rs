//! Appareils du réseau local, lus depuis `devices.json`.

use crate::companion;
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Device {
    pub name: String,
    pub ip: String,
    pub mac: String,
    pub interface: String,
    pub state: String,
    pub role: String,
    pub ssid: String,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DevicesView {
    pub devices: Vec<Device>,
    pub count: usize,
    pub updated_at: String,
    pub ssid: String,
    pub ssid_interface: String,
    /// Message d'erreur explicite quand la liste ne peut pas être lue.
    pub error: String,
}

/// Lit le contrat `devices.json` (écrit par le compagnon).
pub fn read() -> DevicesView {
    let path = companion::state_dir().join("devices.json");
    match companion::read_contract(&path, "devices") {
        Ok(value) => from_json(&value),
        Err(error) => DevicesView { error, ..Default::default() },
    }
}

/// Analyse un document déjà validé. Séparé pour les tests.
pub fn from_json(value: &Value) -> DevicesView {
    let mut view = DevicesView {
        updated_at: value["updated_at"].as_str().unwrap_or("").to_string(),
        ssid: value["ssid"].as_str().unwrap_or("").to_string(),
        ssid_interface: value["ssid_interface"].as_str().unwrap_or("").to_string(),
        ..Default::default()
    };
    let Some(list) = value["devices"].as_array() else {
        view.error = "devices.json : « devices » n'est pas une liste".to_string();
        return view;
    };
    for entry in list {
        let ip = entry["ip"].as_str().unwrap_or("").to_string();
        if ip.is_empty() {
            view.error = "devices.json : un appareil n'a pas d'adresse IP".to_string();
            continue;
        }
        view.devices.push(Device {
            name: entry["name"].as_str().unwrap_or("").to_string(),
            ip,
            mac: entry["mac"].as_str().unwrap_or("").to_string(),
            interface: entry["interface"].as_str().unwrap_or("").to_string(),
            state: entry["state"].as_str().unwrap_or("").to_string(),
            role: entry["role"].as_str().unwrap_or("").to_string(),
            ssid: entry["ssid"].as_str().unwrap_or("").to_string(),
        });
    }
    view.count = view.devices.len();
    view
}

/// Demande une lecture (`scan = false`) ou un balayage nmap (`scan = true`).
pub fn start(scan: bool) -> bool {
    let mut args = vec!["devices".to_string(), "--write".to_string()];
    if scan {
        args.push("--scan".to_string());
    }
    let label = if scan { "Balayage du réseau local…" } else { "Lecture des appareils…" };
    companion::start_action("devices", label, args, std::time::Duration::from_secs(150))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_devices_and_counts_them() {
        let doc = json!({
            "version": 1,
            "kind": "devices",
            "updated_at": "2026-12-14T06:52:24+03:00",
            "ssid": "MANOA_5G",
            "ssid_interface": "wlp0s20f3",
            "devices": [
                {"name": "Passerelle", "ip": "192.168.88.1", "mac": "aa:bb", "interface": "wlp0s20f3",
                 "state": "REACHABLE", "role": "Passerelle", "ssid": "MANOA_5G"},
                {"name": "", "ip": "192.168.88.23", "mac": "", "interface": "wlp0s20f3",
                 "state": "STALE", "role": ""}
            ]
        });
        let view = from_json(&doc);
        assert!(view.error.is_empty());
        assert_eq!(view.count, 2);
        assert_eq!(view.devices[1].ip, "192.168.88.23");
        assert_eq!(view.devices[0].ssid, "MANOA_5G");
        assert_eq!(view.updated_at, "2026-12-14T06:52:24+03:00");
    }

    #[test]
    fn rejects_bad_shape_with_a_message() {
        let view = from_json(&json!({"devices": "non"}));
        assert!(!view.error.is_empty());
        let view = from_json(&json!({"devices": [{"name": "sans ip"}]}));
        assert!(view.devices.is_empty());
        assert!(view.error.contains("adresse IP"));
    }
}
