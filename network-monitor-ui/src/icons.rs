//! Icônes réelles des applications : thème d'icônes + fichiers `.desktop`.
//!
//! Résultat : une URI `data:` prête pour `<img src>` (aucun accès fichier
//! depuis la page web, donc pas de souci de protocole).

/// Sur Android, les icônes sont déjà fournies par Kotlin dans le snapshot.
#[cfg(target_os = "android")]
mod android {
    pub fn warm() {}

    pub fn data_uri(_process: &str) -> Option<std::sync::Arc<str>> {
        None
    }
}

#[cfg(target_os = "android")]
pub use android::{data_uri, warm};

#[cfg(not(target_os = "android"))]
mod desktop {
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

struct Index {
    /// nom d'icône -> (fichier, préférence de taille)
    files: HashMap<String, (PathBuf, u32)>,
    /// nom d'exécutable ou identifiant .desktop -> nom d'icône déclaré
    desktop: HashMap<String, String>,
}

static INDEX: OnceLock<Mutex<Option<Index>>> = OnceLock::new();
static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<str>>>>> = OnceLock::new();
static INDEX_BUILDING: AtomicBool = AtomicBool::new(false);

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(value) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(value));
    } else {
        dirs.push(home().join(".local/share"));
    }
    let system = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for entry in system.split(':').filter(|entry| !entry.is_empty()) {
        dirs.push(PathBuf::from(entry));
    }
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    dirs
}

/// Thème d'icônes choisi par l'utilisateur, puis thèmes de secours.
fn themes() -> Vec<String> {
    let mut list = Vec::new();
    let mut add = |name: &str| {
        let name = name.trim().trim_matches('"').to_string();
        if !name.is_empty() && !list.contains(&name) {
            list.push(name);
        }
    };

    let mut in_icons = false;
    if let Ok(text) = std::fs::read_to_string(home().join(".config/kdeglobals")) {
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_icons = line.eq_ignore_ascii_case("[Icons]");
                continue;
            }
            if let Some(value) = line.strip_prefix("Theme=") {
                add(value);
            } else if in_icons {
                if let Some(value) = line.strip_prefix("Theme=") {
                    add(value);
                }
            }
        }
    }
    if let Ok(text) = std::fs::read_to_string(home().join(".config/gtk-3.0/settings.ini")) {
        for line in text.lines() {
            if let Some(value) = line.trim().strip_prefix("gtk-icon-theme-name=") {
                add(value);
            }
        }
    }
    for fallback in ["breeze", "Papirus", "Adwaita", "hicolor"] {
        add(fallback);
    }
    list
}

fn size_score(path: &Path) -> u32 {
    for component in path.components() {
        let part = component.as_os_str().to_string_lossy().to_lowercase();
        if part.contains("scalable") {
            return 1300;
        }
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            if let Ok(size) = digits.parse::<u32>() {
                return size;
            }
        }
    }
    0
}

fn extension(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_lowercase().as_str() {
        "svg" => Some("image/svg+xml"),
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn scan_dir(root: &Path, files: &mut HashMap<String, (PathBuf, u32)>, depth: usize) {
    if depth > 5 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            scan_dir(&path, files, depth + 1);
            continue;
        }
        let Some(parent) = path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) else {
            continue;
        };
        if !parent.eq_ignore_ascii_case("apps") && !parent.eq_ignore_ascii_case("pixmaps") {
            continue;
        }
        if extension(&path).is_none() {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        let key = stem.to_lowercase();
        let score = size_score(&path);
        match files.get(&key) {
            Some((_, best)) if *best >= score => {}
            _ => {
                files.insert(key, (path, score));
            }
        }
    }
}

fn scan_desktop(dir: &Path, map: &mut HashMap<String, String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let mut icon = None;
        let mut exec = None;
        for line in text.lines() {
            if let Some(value) = line.strip_prefix("Icon=") {
                if icon.is_none() {
                    icon = Some(value.trim().to_string());
                }
            } else if let Some(value) = line.strip_prefix("Exec=") {
                if exec.is_none() {
                    exec = Some(value.trim().to_string());
                }
            }
        }
        let Some(icon) = icon.filter(|value| !value.is_empty()) else { continue };
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            map.insert(stem.to_lowercase(), icon.clone());
        }
        let Some(exec) = exec else { continue };
        for token in exec.split_whitespace() {
            let token = token.trim_matches('"').trim_matches('\'');
            if token.is_empty()
                || token.contains('=')
                || token.contains('%')
                || token.starts_with('-')
                || token == "env"
                || token == "flatpak"
                || token == "run"
            {
                continue;
            }
            if let Some(name) = Path::new(token).file_name().and_then(|n| n.to_str()) {
                map.insert(name.to_lowercase(), icon.clone());
            }
            break;
        }
    }
}

fn build_index() -> Index {
    let mut files = HashMap::new();
    let mut desktop = HashMap::new();

    for base in data_dirs() {
        for theme in themes() {
            scan_dir(&base.join("icons").join(&theme), &mut files, 0);
        }
        scan_dir(&base.join("pixmaps"), &mut files, 0);
        scan_desktop(&base.join("applications"), &mut desktop);
    }
    // Repli : thèmes système même si XDG_DATA_HOME est en lecture seule.
    for theme in themes() {
        scan_dir(&Path::new("/usr/share/icons").join(&theme), &mut files, 0);
    }

    Index { files, desktop }
}

fn index() -> &'static Mutex<Option<Index>> {
    INDEX.get_or_init(|| Mutex::new(None))
}

fn b64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let first = chunk[0] as u32;
        let second = *chunk.get(1).unwrap_or(&0) as u32;
        let third = *chunk.get(2).unwrap_or(&0) as u32;
        let value = (first << 16) | (second << 8) | third;
        out.push(TABLE[(value >> 18) as usize & 63] as char);
        out.push(TABLE[(value >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(value >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[value as usize & 63] as char } else { '=' });
    }
    out
}

fn encode(path: &Path) -> Option<String> {
    let mime = extension(path)?;
    let bytes = std::fs::read(path).ok()?;
    if bytes.is_empty() || bytes.len() > 512 * 1024 {
        return None;
    }
    Some(format!("data:{mime};base64,{}", b64(&bytes)))
}

/// Noms d'icônes plausibles pour un exécutable.
fn candidates(process: &str) -> Vec<String> {
    let base = process.to_lowercase();
    let mut names = vec![base.clone()];

    for suffix in ["-bin", ".bin", "-stable", "-nightly", "-git", "-beta", "-helper", ".real"] {
        if let Some(stripped) = base.strip_suffix(suffix) {
            names.push(stripped.to_string());
        }
    }
    let trimmed = base.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.').to_string();
    if !trimmed.is_empty() {
        names.push(trimmed.clone());
    }
    if let Some(head) = base.split('-').next() {
        if head != base && !head.is_empty() {
            names.push(head.to_string());
        }
    }
    for name in names.clone() {
        if let Some(without_lib) = name.strip_prefix("lib") {
            names.push(without_lib.to_string());
        }
    }
    names
}

fn resolve(index: &Index, process: &str) -> Option<String> {
    let names = candidates(process);

    let mut icon_names: Vec<String> = Vec::new();
    for name in &names {
        if let Some(icon) = index.desktop.get(name) {
            icon_names.push(icon.to_lowercase());
        }
    }
    icon_names.extend(names.iter().cloned());

    for name in icon_names {
        if let Some((path, _)) = index.files.get(&name) {
            return encode(path);
        }
    }
    None
}

/// Lance la construction de l'index d'icônes en arrière-plan, sans bloquer l'UI.
pub fn warm() {
    let guard = index().lock().unwrap();
    if guard.is_some() {
        return;
    }
    drop(guard);
    if INDEX_BUILDING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let built = build_index();
        *index().lock().unwrap() = Some(built);
        INDEX_BUILDING.store(false, Ordering::SeqCst);
    });
}

/// URI `data:` de l'icône de l'application, ou `None` si elle est inconnue.
///
/// Renvoie un `Arc<str>` partagé : recopier une icône (4 Ko typiquement) dans
/// chaque `Snapshot` cloné coûtait plus cher que tout le reste de la collecte.
///
/// La première construction de l'index est faite en arrière-plan : on ne bloque
/// pas le premier affichage des données pour cela.
pub fn data_uri(process: &str) -> Option<Arc<str>> {
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache.lock().unwrap().get(process) {
        return hit.clone();
    }

    let guard = index().lock().unwrap();
    if guard.is_none() {
        // Démarre la construction si elle n'est pas déjà en cours.
        if !INDEX_BUILDING.swap(true, Ordering::SeqCst) {
            std::thread::spawn(|| {
                let built = build_index();
                *index().lock().unwrap() = Some(built);
                INDEX_BUILDING.store(false, Ordering::SeqCst);
            });
        }
        drop(guard);
        return None;
    }
    let found = guard
        .as_ref()
        .and_then(|index| resolve(index, process))
        .map(Arc::<str>::from);
    drop(guard);

    cache.lock().unwrap().insert(process.to_string(), found.clone());
    found
}
}

#[cfg(not(target_os = "android"))]
pub use desktop::{data_uri, warm};
