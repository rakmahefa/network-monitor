//! Volume de données : quota virtuel calculé par le compagnon.
//!
//! `quota.json` porte à la fois la configuration enregistrée (volume, période,
//! interface) et la consommation calculée depuis vnstat. La page Volume
//! enregistre ses réglages via `network-monitor-companion quota --save`.

use crate::companion;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

pub const DEFAULT_BYTES: u64 = 107_374_182_400; // 100 Go

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Quota {
    pub enabled: bool,
    pub bytes: u64,
    pub consumed: u64,
    pub remaining: u64,
    pub over: u64,
    pub period: String,
    pub start: String,
    pub end: String,
    pub label: String,
    pub days_total: i64,
    pub days_left: i64,
    pub daily_allowance: u64,
    pub interface: String,
    pub error: String,
    /// Interfaces écartées des totaux (virtuelles, partage Wi-Fi, ignorées).
    pub excluded_interfaces: Vec<String>,
}

impl Quota {
    /// Part consommée du volume, bornée à 100 % pour la barre.
    pub fn percent(&self) -> f64 {
        if self.bytes == 0 {
            0.0
        } else {
            (self.consumed as f64 / self.bytes as f64 * 100.0).clamp(0.0, 100.0)
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub bytes: u64,
    pub period: String,
    pub start: String,
    pub end: String,
    pub interface: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            bytes: DEFAULT_BYTES,
            period: "month".to_string(),
            start: String::new(),
            end: String::new(),
            interface: String::new(),
        }
    }
}

impl Settings {
    pub fn from_quota(quota: &Quota) -> Self {
        Self {
            enabled: quota.enabled,
            bytes: if quota.bytes > 0 { quota.bytes } else { DEFAULT_BYTES },
            period: if quota.period.is_empty() {
                "month".to_string()
            } else {
                quota.period.clone()
            },
            start: quota.start.clone(),
            end: quota.end.clone(),
            interface: quota.interface.clone(),
        }
    }

    pub fn to_json(&self) -> String {
        json!({
            "enabled": self.enabled,
            "bytes": self.bytes,
            "period": self.period,
            "start": self.start,
            "end": self.end,
            "interface": self.interface
        })
        .to_string()
    }
}

/// Lit `quota.json` (contrat du compagnon).
pub fn read() -> Quota {
    let path = companion::state_dir().join("quota.json");
    match companion::read_contract_cached(&path, "quota") {
        Ok(value) => from_json(&value),
        Err(error) => Quota { error, ..Default::default() },
    }
}

fn from_json(value: &Value) -> Quota {
    let text = |key: &str| value[key].as_str().unwrap_or("").to_string();
    Quota {
        enabled: value["enabled"].as_bool().unwrap_or(false),
        bytes: value["bytes"].as_u64().unwrap_or(0),
        consumed: value["consumed"].as_u64().unwrap_or(0),
        remaining: value["remaining"].as_u64().unwrap_or(0),
        over: value["over"].as_u64().unwrap_or(0),
        period: text("period"),
        start: text("start"),
        end: text("end"),
        label: text("label"),
        days_total: value["days_total"].as_i64().unwrap_or(0),
        days_left: value["days_left"].as_i64().unwrap_or(0),
        daily_allowance: value["daily_allowance"].as_u64().unwrap_or(0),
        interface: text("interface"),
        error: text("error"),
        excluded_interfaces: value["excluded_interfaces"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Valeur pour un champ numérique, dans l'unité choisie (« Go » ou « Mo »).
pub fn unit_value(bytes: u64, unit: &str) -> String {
    let factor = if unit == "Mo" { 1024.0 * 1024.0 } else { 1024.0 * 1024.0 * 1024.0 };
    let value = bytes as f64 / factor;
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() {
        "0".to_string()
    } else {
        text.to_string()
    }
}

pub fn bytes_from_value(text: &str, unit: &str) -> Option<u64> {
    let value = text.trim().replace(',', ".").parse::<f64>().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let factor = if unit == "Mo" { 1024.0 * 1024.0 } else { 1024.0 * 1024.0 * 1024.0 };
    Some((value * factor).round() as u64)
}

pub fn start_save(settings: &Settings) -> bool {
    companion::start_action(
        "quota",
        "Enregistrement du volume…",
        vec!["quota".to_string(), "--save".to_string(), settings.to_json()],
        Duration::from_secs(25),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quota_doc_and_formats_units() {
        let value = json!({
            "version": 1, "kind": "quota", "enabled": true,
            "bytes": 107374182400u64, "consumed": 26843545600u64,
            "remaining": 80530636800u64, "over": 0, "period": "month",
            "start": "2026-12-01", "end": "2026-12-31", "label": "mois jusqu'au 31/12/2026",
            "days_total": 31, "days_left": 17, "daily_allowance": 4738790400u64,
            "interface": "", "error": ""
        });
        let quota = from_json(&value);
        assert!(quota.enabled);
        assert_eq!(quota.bytes, 100 * 1024 * 1024 * 1024);
        assert!((quota.percent() - 25.0).abs() < 0.01);
        assert_eq!(unit_value(quota.bytes, "Go"), "100");
        assert_eq!(bytes_from_value("50", "Go"), Some(50 * 1024 * 1024 * 1024));
        assert_eq!(bytes_from_value("512", "Mo"), Some(512 * 1024 * 1024));
        assert_eq!(bytes_from_value("abc", "Go"), None);
        let settings = Settings::from_quota(&quota);
        let round: Value = serde_json::from_str(&settings.to_json()).unwrap();
        assert_eq!(round["period"], "month");
        assert_eq!(round["bytes"], 107374182400u64);
    }
}
