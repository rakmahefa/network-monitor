//! Pont JNI entre l'interface Rust et le module Android `android/`.
//!
//! Le plugin Kotlin expose quatre méthodes qui renvoient toujours une chaîne
//! JSON. Côté Rust, on ne propage jamais une panique : une erreur du pont
//! devient un snapshot dégradé ou un compte rendu d'action en échec.

use crate::alerts;
use crate::companion::ActionReport;
use crate::data::{Snapshot, View};
use serde_json::{json, Value};
use std::sync::OnceLock;

#[manganis::ffi("../android")]
extern "Kotlin" {
    pub type NetworkMonitorPlugin;

    pub fn snapshot_json(this: &NetworkMonitorPlugin, view_json: String) -> String;
    pub fn read_settings_json(this: &NetworkMonitorPlugin) -> String;
    pub fn execute_action_json(this: &NetworkMonitorPlugin, args_json: String) -> String;
    pub fn read_icon_json(this: &NetworkMonitorPlugin, name: String) -> String;
    pub fn take_open_target_json(this: &NetworkMonitorPlugin) -> String;
}

static PLUGIN: OnceLock<Result<NetworkMonitorPlugin, String>> = OnceLock::new();

fn plugin() -> Result<&'static NetworkMonitorPlugin, String> {
    PLUGIN
        .get_or_init(|| {
            let created = create_plugin();
            match &created {
                Ok(_) => crate::logfile::info("plugin", "NetworkMonitorPlugin créé"),
                Err(error) => crate::logfile::error(
                    "plugin",
                    &format!("création impossible : {error}"),
                ),
            }
            created
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// Crée le plugin Kotlin via le chargeur de classes de l'activité.
///
/// `FindClass` depuis un fil natif cherche dans le chargeur système et ne
/// voit pas les classes de l'application. On passe donc par
/// `activity.getClassLoader().loadClass(...)`. On efface aussi toute
/// exception JNI en attente pour ne pas corrompre les appels suivants.
fn create_plugin() -> Result<NetworkMonitorPlugin, String> {
    use manganis::jni::objects::{JClass, JValue};
    let created: Option<Result<NetworkMonitorPlugin, String>> =
        manganis::android::with_activity(|env, activity| {
            let result = (|| -> Result<NetworkMonitorPlugin, String> {
                let loader = env
                    .call_method(activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
                    .map_err(|error| format!("chargeur de classes indisponible : {error:?}"))?
                    .l()
                    .map_err(|error| format!("chargeur de classes invalide : {error:?}"))?;
                let class_name = env
                    .new_string("com.networkmonitor.android.NetworkMonitorPlugin")
                    .map_err(|error| format!("nom de classe invalide : {error:?}"))?;
                let class_obj = env
                    .call_method(
                        &loader,
                        "loadClass",
                        "(Ljava/lang/String;)Ljava/lang/Class;",
                        &[JValue::Object(&class_name)],
                    )
                    .map_err(|error| format!("classe Kotlin introuvable : {error:?}"))?
                    .l()
                    .map_err(|error| format!("classe Kotlin invalide : {error:?}"))?;
                let class = JClass::from(class_obj);
                let instance = env
                    .new_object(
                        &class,
                        "(Landroid/app/Activity;)V",
                        &[JValue::Object(activity)],
                    )
                    .map_err(|error| format!("constructeur Kotlin en échec : {error:?}"))?;
                let global = env
                    .new_global_ref(&instance)
                    .map_err(|error| format!("référence globale JNI impossible : {error:?}"))?;
                Ok(NetworkMonitorPlugin::from_global_ref(global))
            })();
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            Some(result)
        });
    match created {
        Some(result) => result,
        None => Err("contexte Android indisponible".to_string()),
    }
}

fn degraded_snapshot(problem: String) -> Snapshot {
    Snapshot {
        apps_stale: true,
        data_problem: problem,
        ..Default::default()
    }
}

fn parse_snapshot(text: &str) -> Result<Snapshot, String> {
    let value: Value = serde_json::from_str(text)
        .map_err(|error| format!("réponse Android invalide : {error}"))?;
    if let Some(error) = value
        .get("error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|error| !error.is_empty())
    {
        return Err(format!("collecte Android indisponible : {error}"));
    }
    serde_json::from_value(value)
        .map(|mut snapshot: Snapshot| {
            snapshot.loaded = true;
            snapshot
        })
        .map_err(|error| format!("snapshot Android invalide : {error}"))
}

/// Demande un snapshot complet au collecteur Kotlin.
pub fn snapshot(view: &View) -> Snapshot {
    let view_json = json!({
        "day_offset": view.day_offset,
        "iface": view.iface.clone(),
        "ssid": view.ssid.clone(),
        "auto_network": view.auto_network,
        "apps_period": view.apps_period,
        "selected_bin": view.selected_bin,
        "page": view.page.clone(),
    })
    .to_string();

    let plugin = match plugin() {
        Ok(plugin) => plugin,
        Err(error) => return degraded_snapshot(format!("collecte Android indisponible : {error}")),
    };
    match snapshot_json(plugin, view_json) {
        Ok(text) => parse_snapshot(&text).unwrap_or_else(|error| {
            crate::logfile::error("snapshot", &error);
            degraded_snapshot(error)
        }),
        Err(error) => {
            let message = format!("collecte Android indisponible : {error}");
            crate::logfile::error("snapshot", &message);
            degraded_snapshot(message)
        }
    }
}

/// Lit les réglages d'alertes depuis `config.json` via Kotlin.
pub fn read_settings() -> Result<alerts::Settings, String> {
    let plugin = plugin()?;
    let text = read_settings_json(plugin)
        .map_err(|error| format!("config.json invalide : {error}"))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("config.json invalide : {error}"))?;
    if let Some(error) = value
        .get("error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|error| !error.is_empty())
    {
        return Err(error.to_string());
    }
    serde_json::from_value(value).map_err(|error| format!("config.json invalide : {error}"))
}

/// Exécute une action du compagnon (alertes, suivi, quota, appareils).
pub fn execute_action(args: &[String]) -> ActionReport {
    let args_json = match serde_json::to_string(args) {
        Ok(text) => text,
        Err(error) => {
            return ActionReport {
                tag: String::new(),
                ok: false,
                message: format!("action Android invalide : {error}"),
            }
        }
    };
    let plugin = match plugin() {
        Ok(plugin) => plugin,
        Err(error) => {
            return ActionReport {
                tag: String::new(),
                ok: false,
                message: format!("pont Android indisponible : {error}"),
            }
        }
    };
    match execute_action_json(plugin, args_json) {
        Ok(text) => parse_action_report(&text),
        Err(error) => {
            let message = format!("action Android impossible : {error}");
            crate::logfile::error("action", &message);
            ActionReport {
                tag: String::new(),
                ok: false,
                message,
            }
        }
    }
}

fn parse_action_report(text: &str) -> ActionReport {
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            return ActionReport {
                tag: String::new(),
                ok: false,
                message: format!("réponse Android invalide : {error}"),
            }
        }
    };
    let ok = value["ok"].as_bool().unwrap_or(false);
    let mut message = value["message"]
        .as_str()
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if message.is_empty() {
        if ok {
            message = "Terminé.".to_string();
        } else if let Some(errors) = value["errors"].as_array() {
            message = errors
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
        }
        if message.is_empty() {
            message = value["error"]
                .as_str()
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| "échec".to_string());
        }
    }
    ActionReport {
        tag: String::new(),
        ok,
        message,
    }
}

/// Consomme une cible d'ouverture demandée par une notification (« quota »).
pub fn take_open_target() -> Option<String> {
    let plugin = plugin().ok()?;
    let text = take_open_target_json(plugin).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let target = value
        .get("open")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|target| !target.is_empty())?;
    Some(target.to_string())
}

/// Icône d'une application, demandée directement à Kotlin.
///
/// Le snapshot contient déjà les icônes des applications affichées ; ce
/// fallback reste disponible pour les appels ponctuels.
#[allow(dead_code)]
pub fn read_icon(name: &str) -> Option<String> {
    let plugin = plugin().ok()?;
    let text = read_icon_json(plugin, name.to_string()).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let icon = value
        .get("icon")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|icon| !icon.is_empty())?;
    Some(icon.to_string())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsed_snapshot_marks_loaded_and_defaults_notification_permission() {
        let snapshot = parse_snapshot(r#"{"iface":"wlan0"}"#).unwrap();
        assert!(snapshot.loaded);
        assert!(snapshot.notification_permission_granted);
        let refused = parse_snapshot(
            r#"{"iface":"wlan0","notification_permission_granted":false}"#,
        )
        .unwrap();
        assert!(refused.loaded);
        assert!(!refused.notification_permission_granted);
        let degraded = degraded_snapshot("panne".to_string());
        assert!(!degraded.loaded);
        assert!(!degraded.notification_permission_granted);
    }
}
