//! Préférences d'affichage.
//!
//! Gardées dans `ui.json`, à côté de `config.json` mais séparées : `config.json`
//! appartient au compagnon Python et un réglage de fenêtre n'a rien à y faire.

use std::path::{Path, PathBuf};

fn prefs_path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config")
        });
    base.join("network-monitor/ui.json")
}

fn read_fullscreen(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value["fullscreen"].as_bool())
        .unwrap_or(false)
}

fn write_fullscreen(path: &Path, value: bool) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|error| format!("{} : {error}", dir.display()))?;
    }
    std::fs::write(path, format!("{{\"fullscreen\":{value}}}\n"))
        .map_err(|error| format!("{} : {error}", path.display()))
}

/// Vrai si la fenêtre doit s'ouvrir en plein écran au démarrage.
pub fn fullscreen_on_start() -> bool {
    if cfg!(target_os = "android") {
        // Android n'a pas de fenêtre à agrandir : l'application est déjà plein
        // écran, la préférence n'a pas de sens.
        return false;
    }
    read_fullscreen(&prefs_path())
}

/// Enregistre la préférence pour les prochains démarrages.
pub fn set_fullscreen_on_start(value: bool) -> Result<(), String> {
    if cfg!(target_os = "android") {
        return Ok(());
    }
    write_fullscreen(&prefs_path(), value)
}

/// Applique la préférence à la fenêtre courante.
#[cfg(not(target_os = "android"))]
pub fn apply_fullscreen(value: bool) {
    dioxus::desktop::window().set_fullscreen(value);
}

#[cfg(target_os = "android")]
pub fn apply_fullscreen(_value: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("nm-prefs-{}-{name}", std::process::id()))
            .join("ui.json")
    }

    #[test]
    fn the_fullscreen_preference_survives_a_round_trip() {
        let path = temp_path("roundtrip");
        assert!(!read_fullscreen(&path), "absent : pas de plein écran");

        write_fullscreen(&path, true).expect("écriture");
        assert!(read_fullscreen(&path));
        assert!(path.exists(), "le fichier est créé avec ses dossiers");

        write_fullscreen(&path, false).expect("écriture");
        assert!(!read_fullscreen(&path));

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_broken_file_does_not_block_startup() {
        let path = temp_path("broken");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "pas du json").unwrap();
        assert!(!read_fullscreen(&path), "fichier illisible = réglage par défaut");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
