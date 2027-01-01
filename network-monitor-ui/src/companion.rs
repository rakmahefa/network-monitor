//! Contrats d'état et actions du compagnon Python.
//!
//! Le compagnon écrit les documents versionnés sous `XDG_STATE_HOME`. Ici on
//! les relit, et on lance ses commandes dans un fil séparé : l'interface ne
//! bloque jamais sur `systemctl`, `notify-send`, `nmap` ou la découverte LAN.

use serde_json::Value;
use std::collections::{HashMap, VecDeque};
#[cfg(not(target_os = "android"))]
use std::io::Read;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "android"))]
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(not(target_os = "android"))]
use std::time::Instant;
use std::time::{Duration, SystemTime};

/// Version des documents partagés (`contract.py`).
pub const CONTRACT_VERSION: u64 = 1;

pub fn state_dir() -> PathBuf {
    if let Ok(value) = std::env::var("XDG_STATE_HOME") {
        if !value.is_empty() {
            return PathBuf::from(value).join("network-monitor");
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join(".local/state/network-monitor")
}

/// Lit un document versionné et vérifie sa version et son type.
pub fn read_contract(path: &std::path::Path, kind: &str) -> Result<Value, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("{} illisible : {error}", path.display()))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|error| format!("{} invalide : {error}", path.display()))?;
    check_contract(&value, path, kind)?;
    Ok(value)
}

fn check_contract(value: &Value, path: &Path, kind: &str) -> Result<(), String> {
    if value["version"].as_u64() != Some(CONTRACT_VERSION) {
        return Err(format!(
            "{} : version {:?}, attendu {CONTRACT_VERSION}",
            path.display(),
            value["version"]
        ));
    }
    if value["kind"].as_str() != Some(kind) {
        return Err(format!(
            "{} : type {:?}, attendu {kind}",
            path.display(),
            value["kind"]
        ));
    }
    Ok(())
}

/// Empreinte d'un fichier : date de modification et taille.
///
/// Le compagnon remplace ses fichiers d'un bloc (`os.replace`) : deux lectures
/// qui voient la même empreinte ont lu le même contenu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    modified: SystemTime,
    len: u64,
}

/// Empreinte du fichier, ou `None` s'il manque ou n'a pas de date lisible.
pub fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp { modified: meta.modified().ok()?, len: meta.len() })
}

/// Valeur dérivée d'un document, gardée tant que le fichier ne change pas.
pub type Memo<T> = OnceLock<Mutex<Option<(Stamp, Arc<T>)>>>;

struct CachedJson {
    stamp: Stamp,
    kind: String,
    value: Arc<Value>,
}

type JsonCache = HashMap<PathBuf, CachedJson>;

fn json_cache() -> &'static Mutex<JsonCache> {
    static CACHE: OnceLock<Mutex<JsonCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Lit un contrat sans le relire ni le reparser si `(mtime, taille)` n'ont pas bougé.
pub fn read_contract_cached(path: &Path, kind: &str) -> Result<Arc<Value>, String> {
    let Some(stamp) = stamp(path) else {
        json_cache().lock().unwrap().remove(path);
        return Err(format!("{} illisible", path.display()));
    };
    {
        let cache = json_cache().lock().unwrap();
        if let Some(entry) = cache.get(path) {
            if entry.stamp == stamp && entry.kind == kind {
                return Ok(entry.value.clone());
            }
        }
    }
    let value = Arc::new(read_contract(path, kind)?);
    json_cache().lock().unwrap().insert(
        path.to_path_buf(),
        CachedJson { stamp, kind: kind.to_string(), value: value.clone() },
    );
    Ok(value)
}

/// Recalcule une valeur dérivée seulement quand le fichier a changé.
pub fn memoized<T>(
    slot: &'static Memo<T>,
    path: &Path,
    build: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<Arc<T>, String> {
    let cell = slot.get_or_init(|| Mutex::new(None));
    let Some(stamp) = stamp(path) else {
        *cell.lock().unwrap() = None;
        return Err(format!("{} illisible", path.display()));
    };
    {
        let cached = cell.lock().unwrap();
        if let Some((seen, value)) = cached.as_ref() {
            if *seen == stamp {
                return Ok(value.clone());
            }
        }
    }
    let value = Arc::new(build(path)?);
    *cell.lock().unwrap() = Some((stamp, value.clone()));
    Ok(value)
}

/// Résultat lisible d'une action.
#[derive(Clone, Default)]
pub struct ActionReport {
    pub tag: String,
    pub ok: bool,
    pub message: String,
}

/// Action en cours, avec l'onglet qui l'a demandée.
#[derive(Clone)]
pub struct Running {
    pub tag: String,
    pub label: String,
}

/// File bornée de comptes rendus, dans l'ordre d'arrivée.
///
/// Le fil UI ne lit les comptes rendus que toutes les 600 ms : avec un seul
/// emplacement, une action terminée pendant cette fenêtre écrasait le compte
/// rendu de la précédente, qui n'était jamais affiché.
#[derive(Default)]
struct Reports(VecDeque<ActionReport>);

impl Reports {
    /// Au-delà, l'interface ne suit plus : on garde les plus récents.
    const MAX: usize = 16;

    fn push(&mut self, report: ActionReport) {
        if self.0.len() >= Self::MAX {
            self.0.pop_front();
        }
        self.0.push_back(report);
    }

    fn take(&mut self) -> Option<ActionReport> {
        self.0.pop_front()
    }
}

struct ActionState {
    running: Option<Running>,
    reports: Reports,
}

static ACTION: Mutex<ActionState> = Mutex::new(ActionState {
    running: None,
    reports: Reports(VecDeque::new()),
});

/// Programme du compagnon : variable d'environnement, installation, puis dépôt.
#[cfg(not(target_os = "android"))]
pub fn companion_program() -> String {
    if let Ok(value) = std::env::var("NETWORK_MONITOR_COMPANION") {
        if !value.is_empty() {
            return value;
        }
    }
    // Le dépôt d'abord : un binaire de développement doit utiliser le code
    // courant, même si une ancienne version est installée sous /usr/lib.
    let candidates = [
        "network-monitor-companion/run",
        "../network-monitor-companion/run",
        concat!(env!("CARGO_MANIFEST_DIR"), "/../network-monitor-companion/run"),
        "/usr/lib/network-monitor/run",
    ];
    for candidate in candidates {
        if std::path::Path::new(candidate).exists() {
            return candidate.to_string();
        }
    }
    "network-monitor-companion".to_string()
}

/// Commande bornée, sortie capturée. Ne panique pas.
pub fn run_blocking(args: &[String], timeout: Duration) -> ActionReport {
    #[cfg(target_os = "android")]
    {
        let _ = timeout;
        crate::android::execute_action(args)
    }

    #[cfg(not(target_os = "android"))]
    {
        run_blocking_desktop(args, timeout)
    }
}

#[cfg(not(target_os = "android"))]
fn run_blocking_desktop(args: &[String], timeout: Duration) -> ActionReport {
    let program = companion_program();
    let mut child = match Command::new(&program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            return ActionReport {
                tag: String::new(),
                ok: false,
                message: format!("compagnon introuvable ({program}) : {error}"),
            }
        }
    };
    // Les tuyaux sont lus en continu : sinon un compagnon qui écrit plus que
    // le tampon (~64 Ko) se bloquerait et serait tué à tort au timeout.
    let mut stdout_pipe = match child.stdout.take() {
        Some(pipe) => pipe,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return ActionReport {
                tag: String::new(),
                ok: false,
                message: "sortie du compagnon indisponible".to_string(),
            };
        }
    };
    let mut stderr_pipe = match child.stderr.take() {
        Some(pipe) => pipe,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return ActionReport {
                tag: String::new(),
                ok: false,
                message: "sortie du compagnon indisponible".to_string(),
            };
        }
    };
    let stdout_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return ActionReport {
                        tag: String::new(),
                        ok: false,
                        message: format!("commande interrompue après {} s", timeout.as_secs()),
                    };
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return ActionReport {
                    tag: String::new(),
                    ok: false,
                    message: format!("commande perdue : {error}"),
                }
            }
        }
    };
    let stdout = String::from_utf8_lossy(&stdout_reader.join().unwrap_or_default())
        .trim()
        .to_string();
    let stderr = String::from_utf8_lossy(&stderr_reader.join().unwrap_or_default())
        .trim()
        .to_string();
    if status.success() {
        ActionReport {
            tag: String::new(),
            ok: true,
            message: if stderr.is_empty() {
                "Terminé.".to_string()
            } else {
                stderr
            },
        }
    } else {
        // Les commandes `alerts` rendent un JSON avec une liste `errors`.
        let detail = serde_json::from_str::<Value>(&stdout)
            .ok()
            .and_then(|value| {
                value["errors"]
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .filter_map(|item| item.as_str())
                            .collect::<Vec<_>>()
                            .join(" · ")
                    })
                    .filter(|text| !text.is_empty())
            })
            .or_else(|| (!stderr.is_empty()).then(|| stderr.clone()))
            .or_else(|| (!stdout.is_empty()).then(|| stdout.clone()))
            .unwrap_or_else(|| format!("échec (code {:?})", status.code()));
        ActionReport { tag: String::new(), ok: false, message: detail }
    }
}

/// Démarre une action si aucune autre n'est en cours.
pub fn start_action(tag: &str, label: &str, args: Vec<String>, timeout: Duration) -> bool {
    let mut state = ACTION.lock().unwrap();
    if state.running.is_some() {
        return false;
    }
    state.running = Some(Running { tag: tag.to_string(), label: label.to_string() });
    drop(state);
    let tag = tag.to_string();
    std::thread::spawn(move || {
        let mut report = run_blocking(&args, timeout);
        report.tag = tag;
        let mut state = ACTION.lock().unwrap();
        state.running = None;
        state.reports.push(report);
    });
    true
}

/// Action en cours, ou `None`.
pub fn running_label() -> Option<Running> {
    ACTION.lock().unwrap().running.clone()
}

/// Prend le plus ancien compte rendu en attente, une seule fois.
pub fn take_report() -> Option<ActionReport> {
    ACTION.lock().unwrap().reports.take()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nm-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn report(tag: &str, ok: bool, message: &str) -> ActionReport {
        ActionReport { tag: tag.to_string(), ok, message: message.to_string() }
    }

    #[test]
    fn two_reports_wait_in_the_queue_instead_of_overwriting() {
        // Le fil UI ne lit que toutes les 600 ms : deux actions qui se terminent
        // dans la même fenêtre doivent toutes deux être affichées.
        let mut reports = Reports::default();
        reports.push(report("devices", true, "découverte terminée"));
        reports.push(report("quota", false, "quota illisible"));

        let first = reports.take().expect("premier compte rendu");
        assert_eq!(first.tag, "devices");
        assert_eq!(first.message, "découverte terminée");
        let second = reports.take().expect("second compte rendu");
        assert_eq!(second.tag, "quota");
        assert!(!second.ok);
        assert!(reports.take().is_none(), "la file doit être vide ensuite");
    }

    #[test]
    fn the_queue_keeps_the_most_recent_reports() {
        let mut reports = Reports::default();
        for index in 0..(Reports::MAX + 3) {
            reports.push(report("quota", true, &index.to_string()));
        }

        let kept: Vec<String> =
            std::iter::from_fn(|| reports.take()).map(|report| report.message).collect();
        assert_eq!(kept.len(), Reports::MAX);
        assert_eq!(kept.first().unwrap(), "3", "les plus anciens sont abandonnés");
        assert_eq!(kept.last().unwrap(), &(Reports::MAX + 2).to_string());
    }

    #[test]
    fn version_is_checked() {
        let dir = std::env::temp_dir().join(format!("nm-contract-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("devices.json");
        std::fs::write(&path, r#"{"version":1,"kind":"devices","devices":[]}"#).unwrap();
        assert!(read_contract(&path, "devices").is_ok());
        assert!(read_contract(&path, "live-rate").is_err());

        std::fs::write(&path, r#"{"version":9,"kind":"devices"}"#).unwrap();
        assert!(read_contract(&path, "devices").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cached_contract_is_reused_until_the_file_changes() {
        let dir = scratch("cache");
        let path = dir.join("devices.json");
        std::fs::write(&path, r#"{"version":1,"kind":"devices","devices":[]}"#).unwrap();

        let first = read_contract_cached(&path, "devices").unwrap();
        let second = read_contract_cached(&path, "devices").unwrap();
        assert!(Arc::ptr_eq(&first, &second), "le fichier inchangé doit être réutilisé");

        std::fs::write(&path, r#"{"version":1,"kind":"devices","devices":[{"name":"box"}]}"#).unwrap();
        let third = read_contract_cached(&path, "devices").unwrap();
        assert!(!Arc::ptr_eq(&first, &third), "le fichier modifié doit être relu");
        assert_eq!(third["devices"][0]["name"], "box");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn invalid_contract_is_not_cached() {
        let dir = scratch("invalid");
        let path = dir.join("devices.json");
        std::fs::write(&path, r#"{"version":9,"kind":"devices"}"#).unwrap();
        assert!(read_contract_cached(&path, "devices").is_err());

        std::fs::write(&path, r#"{"version":1,"kind":"devices","devices":[]}"#).unwrap();
        assert!(read_contract_cached(&path, "devices").is_ok());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn memoized_rebuilds_only_when_the_file_changes() {
        static SLOT: Memo<usize> = OnceLock::new();
        static BUILDS: AtomicUsize = AtomicUsize::new(0);
        let dir = scratch("memo");
        let path = dir.join("app-days.json");
        std::fs::write(&path, "12").unwrap();

        let build = |path: &Path| {
            BUILDS.fetch_add(1, Ordering::Relaxed);
            let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
            Ok(text.len())
        };
        let first = memoized(&SLOT, &path, build).unwrap();
        let second = memoized(&SLOT, &path, build).unwrap();
        assert_eq!(*first, 2);
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(BUILDS.load(Ordering::Relaxed), 1);

        std::fs::write(&path, "123456").unwrap();
        let third = memoized(&SLOT, &path, build).unwrap();
        assert_eq!(*third, 6);
        assert_eq!(BUILDS.load(Ordering::Relaxed), 2);
        std::fs::remove_dir_all(&dir).ok();
    }
}
