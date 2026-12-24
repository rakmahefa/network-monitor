//! Alertes : réglages, service et événements.
//!
//! La configuration est validée et écrite par le compagnon Python (`alerts`).
//! Cette page ne modifie jamais `config.json` elle-même.

use crate::companion;
use serde::Deserialize;
#[cfg(any(not(target_os = "android"), test))]
use serde_json::Value;
#[cfg(not(target_os = "android"))]
use std::path::PathBuf;

#[derive(Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub spike_mb_per_s: f64,
    pub spike_samples: i64,
    pub cooldown_s: i64,
    pub notify_new_apps: bool,
    pub quota_reminder: bool,
    pub summary_notification: bool,
    pub continuous: bool,
    pub min_app_bytes: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            spike_mb_per_s: 3.0,
            spike_samples: 2,
            cooldown_s: 300,
            notify_new_apps: true,
            quota_reminder: true,
            summary_notification: true,
            continuous: false,
            min_app_bytes: 4096,
        }
    }
}

#[cfg(not(target_os = "android"))]
fn config_path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"));
    base.join("network-monitor/config.json")
}

/// Réglages courants, lus dans `config.json` (rapide, sans commande).
pub fn read_settings() -> Result<Settings, String> {
    #[cfg(target_os = "android")]
    {
        crate::android::read_settings()
    }

    #[cfg(not(target_os = "android"))]
    {
        let path = config_path();
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("{} illisible : {error}", path.display()))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("config.json invalide : {error}"))?;
        let alerts = &value["alerts"];
        Ok(Settings {
            enabled: alerts["enabled"].as_bool().unwrap_or(true),
            spike_mb_per_s: alerts["spike_mb_per_s"].as_f64().unwrap_or(3.0),
            spike_samples: alerts["spike_samples"].as_i64().unwrap_or(2),
            cooldown_s: alerts["cooldown_s"].as_i64().unwrap_or(300),
            notify_new_apps: alerts["notify_new_apps"].as_bool().unwrap_or(true),
            quota_reminder: alerts["quota_reminder"].as_bool().unwrap_or(true),
            summary_notification: alerts["summary_notification"].as_bool().unwrap_or(true),
            continuous: alerts["continuous"].as_bool().unwrap_or(false),
            min_app_bytes: alerts["min_app_bytes"].as_i64().unwrap_or(4096),
        })
    }
}

impl Settings {
    pub fn to_json(&self) -> String {
        format!(
            "{{\"enabled\":{},\"spike_mb_per_s\":{},\"spike_samples\":{},\"cooldown_s\":{},\"notify_new_apps\":{},\"quota_reminder\":{},\"summary_notification\":{},\"continuous\":{},\"min_app_bytes\":{}}}",
            self.enabled,
            self.spike_mb_per_s,
            self.spike_samples,
            self.cooldown_s,
            self.notify_new_apps,
            self.quota_reminder,
            self.summary_notification,
            self.continuous,
            self.min_app_bytes
        )
    }
}

pub fn start_save(settings: &Settings) -> bool {
    companion::start_action(
        "alerts",
        "Enregistrement et redémarrage du service…",
        vec!["alerts".to_string(), "--save".to_string(), settings.to_json()],
        std::time::Duration::from_secs(40),
    )
}

pub fn start_test() -> bool {
    companion::start_action(
        "alerts",
        "Envoi de la notification de test…",
        vec!["alerts".to_string(), "--test".to_string()],
        std::time::Duration::from_secs(20),
    )
}

pub fn start_clear() -> bool {
    companion::start_action(
        "alerts",
        "Vidage du journal…",
        vec!["alerts".to_string(), "--clear".to_string()],
        std::time::Duration::from_secs(20),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_to_validation_json() {
        let settings = Settings {
            enabled: false,
            spike_mb_per_s: 1.5,
            spike_samples: 1,
            cooldown_s: 120,
            notify_new_apps: false,
            quota_reminder: false,
            summary_notification: false,
            continuous: true,
            min_app_bytes: 2048,
        };
        let value: Value = serde_json::from_str(&settings.to_json()).unwrap();
        assert_eq!(value["enabled"], false);
        assert_eq!(value["spike_mb_per_s"], 1.5);
        assert_eq!(value["min_app_bytes"], 2048);
        assert_eq!(value["quota_reminder"], false);
        assert_eq!(value["summary_notification"], false);
        assert_eq!(value["continuous"], true);
    }
}
