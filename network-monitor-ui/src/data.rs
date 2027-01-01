//! Collecte des données : vnstat, applications, interfaces.
//!
//! L'interface ne mesure rien : le démon d'alertes (`network-monitor-alertd`) est le
//! seul collecteur et écrit les totaux par application dans
//! `$XDG_STATE_HOME/network-monitor/app-totals.json`. Ici on lit ce fichier
//! et l'archive des jours passés `app-days.json`, et on ajoute vnstat.
use crate::{alerts, devices, icons, quota, ssid, tracking, traffic_store};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

/// Nombre de sous-processus lancés depuis le démarrage du programme.
static SPAWN_COUNT: AtomicUsize = AtomicUsize::new(0);

const COMMAND_TIMEOUT: Duration = Duration::from_secs(6);
const VNSTAT_TIMEOUT: Duration = Duration::from_secs(4);
const VNSTAT_MONTH_TIMEOUT: Duration = Duration::from_secs(8);

#[cfg(test)]
fn subprocess_count() -> usize {
    SPAWN_COUNT.load(Ordering::Relaxed)
}

/// Lance une commande avec une attente bornée.
///
/// Les tuyaux sont lus par deux fils pour ne pas bloquer sur un gros volume ;
/// au timeout le processus fils est tué, pour ne pas laisser d'orphelin.
fn run(program: &str, args: &[&str], timeout: Duration) -> Option<Output> {
    SPAWN_COUNT.fetch_add(1, Ordering::Relaxed);
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdout_pipe = child.stdout.take()?;
    let mut stderr_pipe = child.stderr.take()?;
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
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    Some(Output {
        status,
        stdout: stdout_reader.join().unwrap_or_default(),
        stderr: stderr_reader.join().unwrap_or_default(),
    })
}

#[derive(Clone)]
struct Cached<T> {
    value: T,
    at: Instant,
}

/// Résultat d'un cache avec sa provenance.
#[derive(Clone)]
struct Fetched<T> {
    value: Option<T>,
    /// Âge de la valeur renvoyée, en secondes.
    age_s: u64,
    /// Vrai quand une ancienne valeur est réutilisée après un échec.
    stale: bool,
    /// Vrai quand aucune valeur n'est disponible.
    failed: bool,
    /// Raison de l'échec de la dernière tentative, vide après un succès.
    error: String,
}

/// Valeur en cache si elle est dans le TTL, sinon rafraîchissement.
///
/// En cas d'échec, l'ancienne valeur est renvoyée et marquée périmée avec son
/// âge : elle n'est jamais présentée comme fraîche.
fn cached_fetch<T: Clone>(
    slot: &mut Option<Cached<T>>,
    ttl: Duration,
    now: Instant,
    produce: impl FnOnce() -> Option<T>,
) -> Fetched<T> {
    if let Some(entry) = slot.as_ref() {
        let age = now.duration_since(entry.at);
        if age <= ttl {
            return Fetched {
                value: Some(entry.value.clone()),
                age_s: age.as_secs(),
                stale: false,
                failed: false,
                error: String::new(),
            };
        }
    }
    let produced = produce().ok_or_else(String::new);
    store_fetched(slot, now, produced)
}

/// Range le résultat d'une production (déjà faite hors verrou si besoin).
///
/// L'échec garde sa raison : c'est elle qui part dans `data_problem`, au lieu
/// d'un « indisponible » qui ne dit pas quoi corriger.
fn store_fetched<T: Clone>(
    slot: &mut Option<Cached<T>>,
    now: Instant,
    produced: Result<T, String>,
) -> Fetched<T> {
    match produced {
        Ok(value) => {
            *slot = Some(Cached { value: value.clone(), at: now });
            Fetched { value: Some(value), age_s: 0, stale: false, failed: false, error: String::new() }
        }
        Err(error) => match slot.as_ref() {
            Some(entry) => {
                let age = now.duration_since(entry.at);
                Fetched {
                    value: Some(entry.value.clone()),
                    age_s: age.as_secs(),
                    stale: true,
                    failed: false,
                    error,
                }
            }
            None => Fetched { value: None, age_s: 0, stale: false, failed: true, error },
        },
    }
}

type VnstatCache = HashMap<&'static str, Option<Cached<Value>>>;
static VNSTAT_CACHE: OnceLock<Mutex<VnstatCache>> = OnceLock::new();
static LINKS_CACHE: OnceLock<Mutex<Option<Cached<Vec<Link>>>>> = OnceLock::new();
static FIREWALL_CACHE: OnceLock<Mutex<Option<Cached<Firewall>>>> = OnceLock::new();
static SERVICE_CACHE: OnceLock<Mutex<Option<Cached<ServiceState>>>> = OnceLock::new();
static VIEW_WAKE: OnceLock<(Mutex<u64>, std::sync::Condvar)> = OnceLock::new();

fn wake_state() -> &'static (Mutex<u64>, std::sync::Condvar) {
    VIEW_WAKE.get_or_init(|| (Mutex::new(0), std::sync::Condvar::new()))
}

/// Demande une collecte immédiate après un changement de vue (tranche, jour,
/// interface, période ou onglet).
pub fn refresh_now() {
    let (lock, cond) = wake_state();
    if let Ok(mut generation) = lock.lock() {
        *generation += 1;
        cond.notify_all();
    }
}

// vnstat ne met à jour son historique que toutes les 5 minutes : 15 s reste
// frais pour h et d, et 5 minutes suffisent pour m.
const TTL_HOURS: Duration = Duration::from_secs(15);
const TTL_DAY: Duration = Duration::from_secs(15);
const TTL_MONTH: Duration = Duration::from_secs(300);
const TTL_SYSTEM: Duration = Duration::from_secs(45);

const MONTHS: [&str; 12] = [
    "janvier", "février", "mars", "avril", "mai", "juin",
    "juillet", "août", "septembre", "octobre", "novembre", "décembre",
];

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Bucket {
    pub label: String,
    pub rx: u64,
    pub tx: u64,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AppUse {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
    /// Icône réelle du thème d'icônes, sous forme d'URI `data:`.
    ///
    /// `Arc<str>` : les listes sont recopiées plusieurs fois par rendu (aperçu,
    /// page détaillée, page Applications), une `String` recopiait l'icône à
    /// chaque fois.
    pub icon: Option<Arc<str>>,
    /// Débit reçu + envoyé de la mesure live, affiché uniquement dans l'Aperçu.
    pub live_bps: Option<f64>,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DayUse {
    pub day: String,
    pub label: String,
    pub rx: u64,
    pub tx: u64,
}

/// Une ligne de `events.jsonl`, mise en forme pour la page Alertes.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Alert {
    pub time: String,
    pub kind: String,
    pub detail: String,
}

/// Une interface réseau et son état, lus dans `ip -o link`.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Link {
    pub name: String,
    pub state: String,
}

/// Pare-feu du système, lu sans privilèges (lecture seule).
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Firewall {
    pub manager: String,
    pub state: String,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LiveIface {
    pub name: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub ssid: String,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LiveAppRate {
    pub name: String,
    pub network: String,
    pub iface: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
}

/// Débits reçus/envoyés lus dans `live-rate.json`.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LiveRate {
    pub rx_bps: f64,
    pub tx_bps: f64,
    /// Heure locale de la dernière mesure (HH:MM:SS).
    pub measured: String,
    /// Horodatage de la dernière mesure (secondes epoch), 0 si absent.
    pub epoch: f64,
    /// Âge de la mesure en secondes, `None` si absente.
    pub age_s: Option<u64>,
    pub interfaces: Vec<LiveIface>,
    pub apps: Vec<LiveAppRate>,
    /// Vrai si le démon a publié le champ `apps` du contrat étendu.
    pub apps_available: bool,
    pub ssid: String,
    /// Message explicite quand le démon n'a rien écrit.
    pub error: String,
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ServiceState {
    pub active: String,
    pub enabled: String,
    pub error: String,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub iface: String,
    /// Vrai quand l'utilisateur a choisi une interface précise.
    pub iface_selected: bool,
    /// Interfaces connues de vnstat.
    pub ifaces: Vec<String>,
    /// Libellés lisibles des interfaces (Android), clé = nom brut.
    #[serde(default)]
    pub iface_labels: HashMap<String, String>,
    /// Permission Wi-Fi/localisation accordée (Android).
    #[serde(default = "default_true")]
    pub wifi_permission_granted: bool,
    /// Accès aux données d'utilisation accordé (Android).
    #[serde(default = "default_true")]
    pub usage_access_granted: bool,
    /// Permission runtime de notification accordée (Android, toujours vrai
    /// avant Android 13). Non sérialisée : remplie à la lecture du snapshot.
    #[serde(default = "default_true")]
    pub notification_permission_granted: bool,
    /// Snapshot réellement reçu du collecteur (faux avant le premier relevé et
    /// sur un snapshot dégradé), pour ne pas afficher de faux refus.
    #[serde(skip)]
    pub loaded: bool,
    /// Décalage en jours de la vue affichée (0 = aujourd'hui).
    pub day_offset: i64,
    /// Nombre de jours en arrière disponibles dans l'historique horaire.
    pub max_offset: i64,
    pub date_label: String,
    pub bins: Vec<Bucket>,
    /// Semaine en cours (lundi → aujourd'hui), du plus ancien au plus récent.
    #[serde(default)]
    pub week: Vec<Bucket>,
    /// Mois en cours (1er → aujourd'hui), du plus ancien au plus récent.
    #[serde(default)]
    pub month_days: Vec<Bucket>,
    pub months: Vec<Bucket>,
    pub period_rx: u64,
    pub period_tx: u64,
    pub apps: Vec<AppUse>,
    /// Nombre total d'applications suivies (la liste affichée peut être coupée).
    pub apps_total: usize,
    /// Alertes du démon pour le jour affiché.
    pub alerts: usize,
    /// Détail des alertes du jour affiché, de la plus récente à la plus ancienne.
    pub alerts_list: Vec<Alert>,
    /// Jours de l'historique horaire, du plus récent au plus ancien.
    pub days: Vec<DayUse>,
    pub links: Vec<Link>,
    pub firewall: Firewall,
    /// Trafic du jour que la mesure par socket n'attribue à aucune application.
    pub other_rx: u64,
    pub other_tx: u64,
    /// Trafic attribué aux applications depuis le premier relevé.
    pub attr_rx: u64,
    pub attr_tx: u64,
    /// Heure du premier relevé de la session (HH:MM).
    pub since_label: String,
    /// Vrai quand aucun relevé récent n'arrive : le démon n'est pas lancé.
    pub apps_stale: bool,
    /// Provenance des octets par application sur Android (`networkstats`, `stale`, `trafficstats`).
    #[serde(default)]
    pub apps_source: String,
    /// Heure ISO du dernier relevé NetworkStats (Android).
    #[serde(default)]
    pub apps_updated_at: String,
    /// Granularité des buckets NetworkStats en secondes (Android).
    #[serde(default)]
    pub apps_bucket_seconds: u64,
    /// Cause d'une liste d'applications incomplète (Android), vide si OK.
    #[serde(default)]
    pub apps_problem: String,
    /// Libellé lisible associé à `apps_problem`.
    #[serde(default)]
    pub apps_error: String,
    /// Problème de collecte à afficher (vide si tout va bien).
    pub data_problem: String,
    /// Vrai quand une ancienne valeur est réutilisée après un échec.
    pub data_stale: bool,
    /// Âge de la plus ancienne valeur réutilisée, en secondes.
    pub data_age_s: u64,
    /// Applications agrégées sur la période partagée (Aperçu, Applications, SSID).
    pub apps_period: Vec<AppUse>,
    /// Nombre total d'applications sur la période (la liste peut être coupée).
    pub apps_period_total: usize,
    /// Mode de période : 1 (aujourd'hui), 7 (semaine en cours) ou 30 (mois en cours).
    pub apps_period_days: i64,
    /// Nombre de jours réellement mesurés dans la fenêtre calendaire en cours.
    pub apps_period_covered: usize,
    pub apps_period_label: String,
    /// Trafic non attribué sur la période.
    pub apps_period_other_rx: u64,
    pub apps_period_other_tx: u64,
    /// Trafic attribué aux applications sur la période.
    pub apps_period_attr: u64,
    /// Appareils du réseau local (contrat `devices.json`).
    pub devices: devices::DevicesView,
    /// Réglages d'alertes lus dans `config.json`.
    pub alert_settings: alerts::Settings,
    /// Applications connues et masquées (contrat `tracking.json`).
    pub tracking: tracking::Tracking,
    /// Volume de données et consommation (contrat `quota.json`).
    pub quota: quota::Quota,
    /// Partage Wi-Fi (point d'accès) du jour (contrat `sharing.json`).
    pub sharing: crate::sharing::WifiSharing,
    /// Trafic par Wi-Fi (contrat `ssid.json`).
    pub ssid_traffic: ssid::SsidView,
    /// Vrai quand l'Aperçu est filtré sur un réseau du magasin `traffic.json`.
    pub ssid_selected: bool,
    /// Libellé du réseau choisi (SSID, « Hors Wi-Fi »…).
    pub ssid_name: String,
    /// Réseaux présents dans `traffic.json`, du plus utilisé au moins utilisé.
    pub ssid_networks: Vec<String>,
    /// Erreur de lecture de `traffic.json` (vide si tout va bien).
    pub ssid_error: String,
    /// Douze tranches de 2 h du SSID choisi pour aujourd'hui.
    pub ssid_today: Vec<Bucket>,
    /// Applications du SSID choisi aujourd'hui.
    pub ssid_today_apps: Vec<AppUse>,
    /// Applications de la tranche de 2 h choisie dans la vue du jour.
    pub ssid_today_slice_apps: Vec<AppUse>,
    /// Série par jour du réseau choisi : semaine en cours (lundi → aujourd'hui).
    pub ssid_week: Vec<Bucket>,
    /// Série par jour du réseau choisi : mois en cours (1er → aujourd'hui).
    pub ssid_month: Vec<Bucket>,
    /// Applications du réseau choisi sur la semaine en cours.
    pub ssid_week_apps: Vec<AppUse>,
    /// Applications du réseau choisi sur le mois en cours.
    pub ssid_month_apps: Vec<AppUse>,
    /// État du service d'alertes, lu hors du fil UI.
    pub service: ServiceState,
    /// Journaux d'alertes récents, toutes dates confondues.
    pub recent_alerts: Vec<Alert>,
    /// Débits en direct du démon.
    pub live: LiveRate,
    /// Applications de la tranche de 2 h sélectionnée (heures réellement mesurées).
    pub slice_apps: Vec<AppUse>,
    pub slice_cover_hours: usize,
    pub slice_rx: u64,
    pub slice_tx: u64,
    /// Octets TCP observés par IP pour le jour affiché : (ip, reçu, envoyé).
    pub ip_day: Vec<(String, u64, u64)>,
    pub today_total: u64,
    pub yesterday_total: u64,
    pub total_12m: u64,
    pub hostname: String,
    pub kernel: String,
}

impl Snapshot {
    pub fn period_total(&self) -> u64 {
        self.period_rx + self.period_tx
    }

}

/// Débit lisible, en unités binaires (1024) comme le compagnon Python.
pub fn fmt_rate(bytes_per_s: f64) -> String {
    format!("{}/s", fmt_scaled(bytes_per_s.max(0.0)))
}

/// Octets en unités binaires (1024) avec étiquettes françaises (« 1,5 Ko »).
/// Même règle que `util.fmt_bytes` côté Python.
pub fn fmt_bytes(value: u64) -> String {
    fmt_scaled(value as f64)
}

fn fmt_scaled(mut value: f64) -> String {
    const UNITS: [&str; 5] = ["o", "Ko", "Mo", "Go", "To"];
    let mut index = 0;
    while value >= 1024.0 && index < UNITS.len() - 1 {
        value /= 1024.0;
        index += 1;
    }
    if index == 0 {
        return format!("{} {}", value as u64, UNITS[index]);
    }
    // Un arrondi qui atteint 1024 passe à l'unité suivante.
    let rounded = (value * 10.0).round() / 10.0;
    if rounded >= 1024.0 && index < UNITS.len() - 1 {
        value /= 1024.0;
        index += 1;
    }
    format!("{value:.1} {}", UNITS[index]).replace('.', ",")
}

// ---------------------------------------------------------------- persistance

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn state_dir() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/state"));
    base.join("network-monitor")
}

fn totals_path() -> PathBuf {
    state_dir().join("app-totals.json")
}

fn days_path() -> PathBuf {
    state_dir().join("app-days.json")
}

/// Archive des jours passés : jour (AAAA-MM-JJ) -> application -> (rx, tx).
type Archive = BTreeMap<String, HashMap<String, (u64, u64)>>;

fn events_path() -> PathBuf {
    state_dir().join("events.jsonl")
}

/// Événement du journal du démon, analysé avec `serde_json` (pas de recherche
/// de sous-chaîne : un JSON compact ou un champ texte ne casse rien).
#[derive(Clone, Debug, PartialEq)]
struct Event {
    day: String,
    time_hm: String,
    time_md: String,
    kind: EventKind,
}

#[derive(Clone, Debug, PartialEq)]
enum EventKind {
    Spike {
        down_bps: u64,
        up_bps: u64,
        threshold_mb_s: f64,
        app: Option<String>,
        pid: Option<u64>,
        attribution: Option<String>,
    },
    NewApp { app: String, bytes: u64 },
    Quota { kind: &'static str, percent: u64, consumed: u64, bytes: u64, over: u64 },
}

fn spike_attribution(
    app: &Option<String>,
    pid: Option<u64>,
    attribution: &Option<String>,
) -> Option<String> {
    if let Some(app) = app {
        if attribution.as_deref() == Some("foreground") {
            return Some(format!("Application au premier plan : {app} (indicatif)"));
        }
        if let Some(pid) = pid {
            return Some(format!("Principal contributeur : {app} (PID {pid})"));
        }
        return Some(format!("Application : {app}"));
    }
    if attribution.as_deref() == Some("unknown") {
        return Some("Attribution : non attribuée".to_string());
    }
    None
}

fn parse_event(line: &str) -> Option<Event> {
    let value: Value = serde_json::from_str(line).ok()?;
    let ts = value["ts"].as_str()?;
    let day = ts.get(..10)?.to_string();
    let time_hm = ts.get(11..16).unwrap_or("").to_string();
    let time_md = match (ts.get(8..10), ts.get(11..16)) {
        (Some(date), Some(hm)) => format!("{date}/{hm}"),
        _ => ts.to_string(),
    };
    let kind = match value["type"].as_str()? {
        "spike" => EventKind::Spike {
            down_bps: value["down_bps"].as_u64().unwrap_or(0),
            up_bps: value["up_bps"].as_u64().unwrap_or(0),
            threshold_mb_s: value["threshold_mb_s"].as_f64().unwrap_or(0.0),
            app: value["app"].as_str().filter(|v| !v.is_empty()).map(str::to_string),
            pid: value["pid"].as_u64().filter(|v| *v > 0),
            attribution: value["attribution"]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_string),
        },
        "new_app" => EventKind::NewApp {
            app: value["app"].as_str().unwrap_or("?").to_string(),
            bytes: value["bytes"].as_u64().unwrap_or(0),
        },
        "quota_warning" | "quota_exceeded" | "quota_reminder" => EventKind::Quota {
            kind: match value["type"].as_str()? {
                "quota_warning" => "quota_warning",
                "quota_exceeded" => "quota_exceeded",
                _ => "quota_reminder",
            },
            percent: value["percent"].as_u64().unwrap_or(0),
            consumed: value["consumed"].as_u64().unwrap_or(0),
            bytes: value["bytes"].as_u64().unwrap_or(0),
            over: value["over"].as_u64().unwrap_or(0),
        },
        _ => return None,
    };
    Some(Event { day, time_hm, time_md, kind })
}

impl Event {
    fn kind_label(&self) -> &'static str {
        match self.kind {
            EventKind::Spike { .. } => "Pic de trafic",
            EventKind::NewApp { .. } => "Nouvelle application",
            EventKind::Quota { kind, .. } => match kind {
                "quota_warning" => "Quota presque atteint",
                "quota_exceeded" => "Quota dépassé",
                _ => "Rappel de quota",
            },
        }
    }

    fn detail(&self) -> String {
        match &self.kind {
            EventKind::Spike {
                down_bps,
                up_bps,
                app,
                pid,
                attribution,
                ..
            } => {
                let base = format!(
                    "↓ {}/s · ↑ {}/s",
                    fmt_bytes(*down_bps),
                    fmt_bytes(*up_bps)
                );
                match spike_attribution(app, *pid, attribution) {
                    Some(attr) => format!("{base} · {attr}"),
                    None => base,
                }
            }
            EventKind::NewApp { app, bytes } => {
                format!("{app} · {}", fmt_bytes(*bytes))
            }
            EventKind::Quota { kind, percent, consumed, bytes, over } => {
                let base = format!("{percent} % · {} sur {}", fmt_bytes(*consumed), fmt_bytes(*bytes));
                if *kind == "quota_warning" {
                    base
                } else if *over > 0 {
                    format!("{base} · dépassement {}", fmt_bytes(*over))
                } else {
                    format!("{base} · plafond atteint")
                }
            }
        }
    }

    fn detail_recent(&self) -> String {
        match &self.kind {
            EventKind::Spike {
                down_bps,
                up_bps,
                threshold_mb_s,
                app,
                pid,
                attribution,
            } => {
                let base = format!(
                    "↓ {}/s · ↑ {}/s (seuil {threshold_mb_s} Mo/s)",
                    fmt_bytes(*down_bps),
                    fmt_bytes(*up_bps)
                );
                match spike_attribution(app, *pid, attribution) {
                    Some(attr) => format!("{base} · {attr}"),
                    None => base,
                }
            }
            _ => self.detail(),
        }
    }

    fn alert(&self, recent: bool) -> Alert {
        Alert {
            time: if recent { self.time_md.clone() } else { self.time_hm.clone() },
            kind: self.kind_label().to_string(),
            detail: if recent { self.detail_recent() } else { self.detail() },
        }
    }
}

/// Lit `events.jsonl` une seule fois par cycle, et seulement s'il a changé.
fn read_events() -> Arc<Vec<Event>> {
    static CACHE: crate::companion::Memo<Vec<Event>> = OnceLock::new();
    crate::companion::memoized(&CACHE, &events_path(), |path| {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("{} illisible : {error}", path.display()))?;
        Ok(text.lines().filter_map(parse_event).collect())
    })
    .unwrap_or_default()
}

/// Nombre d'alertes enregistrées par `network-monitor-alertd` pour un jour donné.
fn alert_count(events: &[Event], day: &str) -> usize {
    if day.len() != 10 {
        return 0;
    }
    events.iter().filter(|event| event.day == day).count()
}

/// Détail des alertes d'un jour : heure, type et valeurs.
fn alerts_for(events: &[Event], day: &str) -> Vec<Alert> {
    let mut list: Vec<Alert> = events
        .iter()
        .filter(|event| event.day == day)
        .map(|event| event.alert(false))
        .collect();
    list.reverse();
    list
}

/// Agrégat de l'onglet Applications sur une fenêtre calendaire.
#[derive(Default)]
struct PeriodApps {
    apps: BTreeMap<String, (u64, u64)>,
    attr: u64,
    other_rx: u64,
    other_tx: u64,
    /// Jours de la fenêtre qui ont réellement des données.
    covered: usize,
}

/// Additionne uniquement les jours de la fenêtre calendaire demandée.
///
/// L'historique global (`archive`, `day_uses`) ne dépend pas de l'interface
/// choisie dans l'aperçu : la ligne « Autre » couvre toutes les interfaces.
#[allow(clippy::too_many_arguments)]
fn aggregate_period(
    today: &str,
    period: i64,
    archive: &Archive,
    day_uses: &[DayUse],
    today_apps: &[AppUse],
    today_attr: (u64, u64),
    today_other: (u64, u64),
    today_covered: bool,
    tracking: &tracking::Tracking,
) -> PeriodApps {
    let mut out = PeriodApps::default();
    for day in period_window(today, period) {
        if day == today {
            let mut hidden = (0u64, 0u64);
            for app in today_apps {
                if tracking.is_excluded(&app.name) {
                    hidden.0 += app.rx;
                    hidden.1 += app.tx;
                    continue;
                }
                let slot = out.apps.entry(app.name.clone()).or_insert((0, 0));
                slot.0 += app.rx;
                slot.1 += app.tx;
            }
            // Les octets d'une application masquée basculent dans « Autre » :
            // somme(applications) + Autre reste égal au total de la période.
            out.attr += today_attr.0.saturating_sub(hidden.0) + today_attr.1.saturating_sub(hidden.1);
            out.other_rx += today_other.0 + hidden.0;
            out.other_tx += today_other.1 + hidden.1;
            if today_covered {
                out.covered += 1;
            }
            continue;
        }
        let Some(apps) = archive.get(&day) else { continue };
        if apps.is_empty() {
            continue;
        }
        out.covered += 1;
        let mut kept = (0u64, 0u64);
        for (name, (rx, tx)) in apps {
            if tracking.is_excluded(name) {
                continue;
            }
            kept.0 += rx;
            kept.1 += tx;
            let slot = out.apps.entry(name.clone()).or_insert((0, 0));
            slot.0 += rx;
            slot.1 += tx;
        }
        // `attr` ne compte plus que les applications listées ; le reste du
        // total du jour (masquées comprises) va dans « Autre ».
        out.attr += kept.0 + kept.1;
        if let Some(use_day) = day_uses.iter().find(|item| item.day == day) {
            out.other_rx += use_day.rx.saturating_sub(kept.0);
            out.other_tx += use_day.tx.saturating_sub(kept.1);
        }
    }
    out
}

/// Total d'énergie (reçu + envoyé) d'une série de barres.
pub fn buckets_total(buckets: &[Bucket]) -> u64 {
    buckets.iter().map(|bucket| bucket.rx + bucket.tx).sum()
}

/// Part d'une barre dans le total fourni, en pourcentage.
pub fn bucket_share(energy: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        energy as f64 / total as f64 * 100.0
    }
}

/// Totaux par jour de l'historique horaire, du plus récent au plus ancien,
/// pour les `days` navigables (aujourd'hui inclus, même sans mesure).
fn day_list(points: &[HourPoint], days: &[String]) -> Vec<DayUse> {
    let mut map: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    for point in points {
        let slot = map.entry(point.0.as_str()).or_insert((0, 0));
        slot.0 += point.3;
        slot.1 += point.4;
    }
    days.iter()
        .rev()
        .map(|day| {
            let (rx, tx) = map.get(day.as_str()).copied().unwrap_or((0, 0));
            DayUse { label: label_from_date(day), day: day.clone(), rx, tx }
        })
        .collect()
}

/// Jours navigables : ceux de l'historique horaire plus aujourd'hui.
///
/// Aujourd'hui n'a pas forcément de point horaire (vnstat n'a pas encore écrit
/// l'heure courante, appareil éteint, mode avion). L'ajouter garde l'index de
/// « Jours » aligné sur `day_offset` : l'élément 0 reste aujourd'hui.
fn navigable_days(points: &[HourPoint], current_day: &str) -> Vec<String> {
    let mut days: Vec<String> = points.iter().map(|point| point.0.clone()).collect();
    days.push(current_day.to_string());
    days.sort();
    days.dedup();
    days
}

/// Jour de référence du graphique : aujourd'hui tant qu'on ne remonte pas
/// l'historique, le jour ciblé sinon.
fn chart_day_for(offset: i64, current_day: &str, target: &str) -> String {
    if offset == 0 {
        current_day.to_string()
    } else {
        target.to_string()
    }
}

/// Totaux par jour du quotidien vnstat, du plus récent au plus ancien.
fn day_uses_from_daily(points: &[DayPoint]) -> Vec<DayUse> {
    points
        .iter()
        .rev()
        .map(|(day, rx, tx)| DayUse {
            label: label_from_date(day),
            day: day.clone(),
            rx: *rx,
            tx: *tx,
        })
        .collect()
}

fn read_links() -> Option<Vec<Link>> {
    let out = run("ip", &["-o", "link", "show"], COMMAND_TIMEOUT)?;
    if !out.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(3, ':');
                parts.next()?;
                let name = parts.next()?.trim().to_string();
                let rest = parts.next()?;
                let state = rest
                    .find("state ")
                    .and_then(|at| rest[at + 6..].split_whitespace().next())
                    .unwrap_or("?")
                    .to_string();
                Some(Link { name, state })
            })
            .collect(),
    )
}

/// Interfaces du noyau avec leur état, cache 45 s.
fn links() -> Fetched<Vec<Link>> {
    let cache = LINKS_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap();
    cached_fetch(&mut guard, TTL_SYSTEM, Instant::now(), read_links)
}

fn read_firewall() -> Option<Firewall> {
    for unit in ["firewalld", "ufw", "nftables"] {
        let out = run(
            "systemctl",
            &["show", "-p", "LoadState", "--value", unit],
            COMMAND_TIMEOUT,
        )?;
        if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != "loaded" {
            continue;
        }
        let state = run("systemctl", &["is-active", unit], COMMAND_TIMEOUT)?;
        return Some(Firewall {
            manager: unit.to_string(),
            state: String::from_utf8_lossy(&state.stdout).trim().to_string(),
        });
    }
    Some(Firewall::default())
}

/// Pare-feu installé et son état, cache 45 s (aucun privilège).
fn system_firewall() -> Fetched<Firewall> {
    let cache = FIREWALL_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap();
    cached_fetch(&mut guard, TTL_SYSTEM, Instant::now(), read_firewall)
}

/// Jour local courant, sans lancer de sous-processus.
pub(crate) fn today() -> String {
    let Ok(since) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return String::new();
    };
    let seconds = since.as_secs() as libc::time_t;
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    // `localtime_r` applique le fuseau et l'heure d'été du système ; en cas
    // d'échec on retombe sur le jour UTC, jamais sur une date vide.
    if unsafe { libc::localtime_r(&seconds, &mut local) }.is_null() {
        return format_day((since.as_secs() / 86_400) as i64);
    }
    format!(
        "{:04}-{:02}-{:02}",
        local.tm_year + 1900,
        local.tm_mon + 1,
        local.tm_mday
    )
}

/// Numéro de jour depuis 1970-01-01 (algorithme civil de Hinnant).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn parse_day(day: &str) -> Option<i64> {
    let mut parts = day.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let date: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&date) {
        return None;
    }
    Some(days_from_civil(year, month, date))
}

fn format_day(days: i64) -> String {
    let (year, month, date) = civil_from_days(days);
    format!("{year:04}-{month:02}-{date:02}")
}

/// Jours calendaires de la fenêtre, du plus récent au plus ancien.
///
/// Une fenêtre de 7 ou 30 jours contient exactement ces dates : un jour sans
/// données n'est jamais remplacé par un jour plus ancien.
fn calendar_window(today: &str, period: i64) -> Vec<String> {
    let Some(base) = parse_day(today) else {
        return Vec::new();
    };
    (0..period.max(1)).map(|back| format_day(base - back)).collect()
}

/// Jours calendaires de la période en cours, du plus récent au plus ancien.
///
/// Jour : aujourd'hui ; semaine : lundi → aujourd'hui ; mois : 1er du mois →
/// aujourd'hui. Le mode « Mois » reste porté par `apps_period = 30`.
fn period_window(today: &str, period: i64) -> Vec<String> {
    let Some(base) = parse_day(today) else {
        return Vec::new();
    };
    let start = match period {
        7 => base - (base + 3).rem_euclid(7),
        30 => {
            let (year, month, _) = civil_from_days(base);
            days_from_civil(year, month, 1)
        }
        _ => base,
    };
    if start > base {
        return vec![today.to_string()];
    }
    (start..=base).rev().map(format_day).collect()
}

/// Totaux lus dans `app-totals.json`, écrit par le démon d'alertes.
#[derive(Default)]
struct Totals {
    apps: Vec<AppUse>,
    rx: u64,
    tx: u64,
    start_rx: u64,
    start_tx: u64,
    since: String,
    /// Vrai quand le fichier est absent, d'un autre jour, ou trop ancien.
    stale: bool,
}

/// Lit les totaux du jour écrits par le démon. Un fichier d'un autre jour est
/// ignoré : c'est le démon qui archive le jour écoulé.
fn read_totals(today: &str) -> Totals {
    let mut totals = Totals { stale: true, ..Default::default() };
    let path = totals_path();
    let age = std::fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| std::time::SystemTime::now().duration_since(time).ok())
        .map(|age| age.as_secs())
        .unwrap_or(u64::MAX);

    let Ok(text) = std::fs::read_to_string(&path) else {
        return totals;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return totals;
    };
    if value["day"].as_str() != Some(today) {
        return totals;
    }

    totals.stale = age > 120;
    totals.start_rx = value["start_rx"].as_u64().unwrap_or(0);
    totals.start_tx = value["start_tx"].as_u64().unwrap_or(0);
    totals.since = value["since"].as_str().unwrap_or("").to_string();
    if let Some(map) = value["apps"].as_object() {
        for (name, entry) in map {
            let rx = entry["rx"].as_u64().unwrap_or(0);
            let tx = entry["tx"].as_u64().unwrap_or(0);
            if rx + tx > 0 {
                totals.rx += rx;
                totals.tx += tx;
                totals.apps.push(AppUse { name: name.clone(), rx, tx, icon: None, live_bps: None });
            }
        }
    }
    totals
}

/// Lit `app-days.json` : les jours passés et leurs applications.
///
/// L'archive n'est reconstruite que lorsque le fichier change.
fn read_archive() -> Arc<Archive> {
    static CACHE: crate::companion::Memo<Archive> = OnceLock::new();
    crate::companion::memoized(&CACHE, &days_path(), |path| {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("{} illisible : {error}", path.display()))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("{} invalide : {error}", path.display()))?;
        Ok(archive_from_json(&value))
    })
    .unwrap_or_default()
}

fn archive_from_json(value: &Value) -> Archive {
    let mut archive = Archive::new();
    let Some(days) = value["days"].as_object() else {
        return archive;
    };
    for (day, apps) in days {
        let mut map: HashMap<String, (u64, u64)> = HashMap::new();
        if let Some(apps) = apps.as_object() {
            for (name, entry) in apps {
                let rx = entry["rx"].as_u64().unwrap_or(0);
                let tx = entry["tx"].as_u64().unwrap_or(0);
                if rx + tx > 0 {
                    map.insert(name.clone(), (rx, tx));
                }
            }
        }
        if !map.is_empty() {
            archive.insert(day.clone(), map);
        }
    }
    archive
}

// --------------------------------------------------------------------- vnstat

/// Sortie vnstat mise en cache : courte pour h et d, longue pour m.
fn vnstat(period: &'static str) -> Fetched<Value> {
    let (ttl, timeout) = match period {
        "h" => (TTL_HOURS, VNSTAT_TIMEOUT),
        "d" => (TTL_DAY, VNSTAT_TIMEOUT),
        _ => (TTL_MONTH, VNSTAT_MONTH_TIMEOUT),
    };
    let cache = VNSTAT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let now = Instant::now();
    {
        let guard = cache.lock().unwrap();
        if let Some(Some(entry)) = guard.get(period) {
            let age = now.duration_since(entry.at);
            if age <= ttl {
                return Fetched {
                    value: Some(entry.value.clone()),
                    age_s: age.as_secs(),
                    stale: false,
                    failed: false,
                    error: String::new(),
                };
            }
        }
    }
    // Le sous-processus tourne hors du verrou : un autre appelant n'attend pas.
    let produced = match run("vnstat", &["--json", period], timeout) {
        None => Err(vnstat_missing_message().to_string()),
        Some(out) if !out.status.success() => {
            Err(vnstat_failure(&String::from_utf8_lossy(&out.stderr)))
        }
        Some(out) => serde_json::from_slice(&out.stdout)
            .map_err(|error| format!("vnstat --json {period} : sortie illisible ({error})")),
    };
    let mut guard = cache.lock().unwrap();
    let slot = guard.entry(period).or_insert(None);
    store_fetched(slot, now, produced)
}

/// Message unique pour les périodes vnstat en échec, `None` si tout va bien.
fn vnstat_problem(failed: &[&str], failure: &str) -> Option<String> {
    if failed.is_empty() {
        return None;
    }
    let periods = failed.join(", ");
    Some(if failure.is_empty() {
        format!("vnstat indisponible ({periods})")
    } else {
        format!("vnstat indisponible ({periods}) : {failure}")
    })
}

/// Réunit les problèmes sans répéter : trois périodes en échec pour la même
/// raison ne doivent pas produire trois fois la même phrase.
fn unique_problems(problems: &[String]) -> String {
    let mut unique: Vec<&str> = Vec::new();
    for problem in problems {
        if !unique.contains(&problem.as_str()) {
            unique.push(problem);
        }
    }
    unique.join(" · ")
}

/// Message quand `vnstat` ne se lance pas du tout.
fn vnstat_missing_message() -> &'static str {
    "vnstat introuvable : installez le paquet vnstat"
}

/// Raison d'un échec de `vnstat`, avec la piste utile.
///
/// « indisponible » ne dit pas quoi corriger ; la base absente ou les droits
/// manquants se règlent en une commande, autant la donner.
fn vnstat_failure(stderr: &str) -> String {
    let detail = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let detail = detail.strip_prefix("Error: ").unwrap_or(detail);
    let mut message = if detail.is_empty() {
        "échec sans message".to_string()
    } else {
        detail.to_string()
    };
    // Les droits passent avant la base : « permission denied … database »
    // parle des droits, pas d'une base absente.
    let lower = detail.to_lowercase();
    if lower.contains("permission") || lower.contains("denied") {
        message.push_str(" — droits insuffisants sur la base vnstat (groupe vnstat)");
    } else if lower.contains("database") || lower.contains("base de données") {
        message.push_str(" — activez la collecte : sudo systemctl enable --now vnstat");
    }
    message
}

fn interfaces(data: &Value, only: Option<&str>) -> Vec<(String, Value)> {
    data.get("interfaces")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| Some((item.get("name")?.as_str()?.to_string(), item.clone())))
                .filter(|(name, _)| only.is_none_or(|want| want == name))
                .collect()
        })
        .unwrap_or_default()
}

/// Interfaces retenues pour les totaux (Aperçu, Historique, « Autre »).
///
/// `vnstat` additionne chaque interface : un tunnel `wg0` ou un pont `docker0`
/// recopie des octets déjà comptés sur le lien physique. Le compagnon exclut
/// ces interfaces partout ailleurs (`traffic.json`, `quota.json`) et publie la
/// liste dans `quota.json`; on applique donc le même périmètre. Un choix
/// explicite d'interface dans l'Aperçu reste prioritaire.
fn counted_interfaces(
    data: &Value,
    only: Option<&str>,
    exclude: &HashSet<String>,
) -> Vec<(String, Value)> {
    interfaces(data, only)
        .into_iter()
        .filter(|(name, _)| only.is_some() || !exclude.contains(name))
        .collect()
}

/// Une heure de trafic : (jour local, heure, horodatage, octets reçus, envoyés).
type HourPoint = (String, i64, i64, u64, u64);

fn hourly_points(data: &Value, only: Option<&str>, exclude: &HashSet<String>) -> Vec<HourPoint> {
    let mut points: Vec<HourPoint> = Vec::new();
    for (_, iface) in counted_interfaces(data, only, exclude) {
        let entries = iface["traffic"]["hour"].as_array().cloned().unwrap_or_default();
        for entry in entries {
            let date = &entry["date"];
            let day = format!(
                "{:04}-{:02}-{:02}",
                date["year"].as_i64().unwrap_or(0),
                date["month"].as_i64().unwrap_or(0),
                date["day"].as_i64().unwrap_or(0),
            );
            points.push((
                day,
                entry["time"]["hour"].as_i64().unwrap_or(0),
                entry["timestamp"].as_i64().unwrap_or(0),
                entry["rx"].as_u64().unwrap_or(0),
                entry["tx"].as_u64().unwrap_or(0),
            ));
        }
    }
    points.sort_by_key(|point| point.2);
    points
}

/// Une journée de trafic : (jour local, octets reçus, envoyés).
type DayPoint = (String, u64, u64);

/// Totaux journaliers lus dans `vnstat --json d`.
///
/// C'est le seul historique assez long pour les vues calendaires : vnstat garde
/// 62 jours de quotidien contre 4 jours d'horaire par défaut.
fn daily_points(data: &Value, only: Option<&str>, exclude: &HashSet<String>) -> Vec<DayPoint> {
    let mut totals: HashMap<String, (u64, u64)> = HashMap::new();
    for (_, iface) in counted_interfaces(data, only, exclude) {
        let entries = iface["traffic"]["day"].as_array().cloned().unwrap_or_default();
        for entry in entries {
            let date = &entry["date"];
            let day = format!(
                "{:04}-{:02}-{:02}",
                date["year"].as_i64().unwrap_or(0),
                date["month"].as_i64().unwrap_or(0),
                date["day"].as_i64().unwrap_or(0),
            );
            let slot = totals.entry(day).or_insert((0, 0));
            slot.0 += entry["rx"].as_u64().unwrap_or(0);
            slot.1 += entry["tx"].as_u64().unwrap_or(0);
        }
    }
    let mut points: Vec<DayPoint> =
        totals.into_iter().map(|(day, (rx, tx))| (day, rx, tx)).collect();
    points.sort_by(|left, right| left.0.cmp(&right.0));
    points
}

/// Totaux journaliers reconstruits depuis l'historique horaire.
fn day_points_from_hours(points: &[HourPoint]) -> Vec<DayPoint> {
    let mut totals: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for (day, _, _, rx, tx) in points {
        let slot = totals.entry(day.clone()).or_insert((0, 0));
        slot.0 += rx;
        slot.1 += tx;
    }
    totals.into_iter().map(|(day, (rx, tx))| (day, rx, tx)).collect()
}

/// Totaux journaliers des vues calendaires et de « Autre ».
///
/// Le quotidien fait foi ; l'horaire ne sert que de repli quand `vnstat --json d`
/// est indisponible, pour ne pas vider les barres Semaine/Mois.
fn calendar_day_points(daily: &[DayPoint], hourly: &[HourPoint]) -> Vec<DayPoint> {
    if daily.is_empty() {
        day_points_from_hours(hourly)
    } else {
        daily.to_vec()
    }
}

fn label_from_date(day: &str) -> String {
    let mut parts = day.split('-');
    let _year = parts.next();
    let month: usize = parts.next().and_then(|part| part.parse().ok()).unwrap_or(1);
    let date: u64 = parts.next().and_then(|part| part.parse().ok()).unwrap_or(1);
    let name = MONTHS.get(month.saturating_sub(1)).copied().unwrap_or("");
    format!("{date} {name}")
}

/// Étiquette courte d'une barre journalière : `JJ` pour un mois, `JJ/MM` sinon.
fn day_bar_label(day: &str, compact: bool) -> String {
    if compact {
        day.get(8..10).unwrap_or(day).to_string()
    } else {
        format!("{}/{}", day.get(8..10).unwrap_or(""), day.get(5..7).unwrap_or(""))
    }
}

/// Trafic d'un jour, en tranches fixes de 2 h (12 barres).
///
/// Les tranches sont calées sur l'horloge (00 h, 02 h…) et non sur le nombre
/// de points : vnstat omet les heures sans trafic, donc un regroupement par
/// nombre de points décale les barres et leurs étiquettes.
fn bins_for_day(points: &[HourPoint], day: &str) -> Vec<Bucket> {
    let mut bins: Vec<Bucket> = (0..12)
        .map(|slot| Bucket { label: format!("{:02}h", slot * 2), rx: 0, tx: 0 })
        .collect();
    for (_, hour, _, rx, tx) in points.iter().filter(|point| point.0 == day) {
        let slot = ((*hour).div_euclid(2) as usize).min(11);
        bins[slot].rx += rx;
        bins[slot].tx += tx;
    }
    bins
}

/// Totaux journaliers d'une série de jours, du plus ancien au plus récent.
fn daily_buckets(points: &[DayPoint], days: &[String], compact: bool) -> Vec<Bucket> {
    let totals: HashMap<&str, (u64, u64)> =
        points.iter().map(|(day, rx, tx)| (day.as_str(), (*rx, *tx))).collect();
    days.iter()
        .rev()
        .map(|day| {
            let (rx, tx) = totals.get(day.as_str()).copied().unwrap_or((0, 0));
            Bucket { label: day_bar_label(day, compact), rx, tx }
        })
        .collect()
}

/// Trafic de la semaine en cours (lundi → `end_day`), du plus ancien au plus récent.
fn week_for_day(points: &[DayPoint], end_day: &str) -> Vec<Bucket> {
    daily_buckets(points, &period_window(end_day, 7), false)
}

/// Trafic du mois en cours (1er → `end_day`), du plus ancien au plus récent.
fn month_days_for(points: &[DayPoint], end_day: &str) -> Vec<Bucket> {
    daily_buckets(points, &period_window(end_day, 30), true)
}

/// Trafic par mois (12 derniers), agrégé sur toutes les interfaces.
fn monthly(data: &Value, only: Option<&str>, exclude: &HashSet<String>) -> Vec<Bucket> {
    let mut merged: HashMap<i64, (String, u64, u64)> = HashMap::new();
    for (_, iface) in counted_interfaces(data, only, exclude) {
        let entries = iface["traffic"]["month"].as_array().cloned().unwrap_or_default();
        for entry in entries {
            let ts = entry["timestamp"].as_i64().unwrap_or(0);
            let month = entry["date"]["month"].as_i64().unwrap_or(1) as usize;
            let short = MONTHS
                .get(month.saturating_sub(1))
                .copied()
                .unwrap_or("")
                .chars()
                .take(4)
                .collect::<String>();
            let slot = merged.entry(ts).or_insert((short, 0, 0));
            slot.1 += entry["rx"].as_u64().unwrap_or(0);
            slot.2 += entry["tx"].as_u64().unwrap_or(0);
        }
    }
    let mut list: Vec<(i64, Bucket)> = merged
        .into_iter()
        .map(|(ts, (label, rx, tx))| (ts, Bucket { label, rx, tx }))
        .collect();
    list.sort_by_key(|(ts, _)| *ts);
    list.into_iter().map(|(_, b)| b).collect()
}

/// Totaux du jour `today` lus dans `vnstat --json d`, toutes interfaces.
///
/// vnstat n'écrit l'entrée du jour qu'à sa première mise à jour : la dernière
/// entrée de `traffic.day` peut encore être celle d'hier. Seule l'entrée datée
/// du jour courant compte ; une journée sans entrée vaut zéro.
fn day_totals(data: &Value, only: Option<&str>, exclude: &HashSet<String>, today: &str) -> (u64, u64) {
    let mut rx = 0;
    let mut tx = 0;
    for (_, iface) in counted_interfaces(data, only, exclude) {
        let entries = iface["traffic"]["day"].as_array().cloned().unwrap_or_default();
        for entry in entries.iter().filter(|entry| entry_day(entry) == today) {
            rx += entry["rx"].as_u64().unwrap_or(0);
            tx += entry["tx"].as_u64().unwrap_or(0);
        }
    }
    (rx, tx)
}

/// Jour local `AAAA-MM-JJ` d'une entrée `vnstat --json`.
fn entry_day(entry: &Value) -> String {
    let date = &entry["date"];
    format!(
        "{:04}-{:02}-{:02}",
        date["year"].as_i64().unwrap_or(0),
        date["month"].as_i64().unwrap_or(0),
        date["day"].as_i64().unwrap_or(0),
    )
}

/// Préfixes des interfaces cellulaires, alignés sur `ssid_traffic.MOBILE_PREFIXES`.
const MOBILE_PREFIXES: [&str; 6] = ["wwan", "rmnet", "pdp", "ppp", "ccmni", "seth"];

fn is_mobile_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    MOBILE_PREFIXES.iter().any(|prefix| lower.starts_with(prefix))
}

/// Interface de la route par défaut, lue dans `ip -o -4 route show default`.
fn default_route_interface() -> Option<String> {
    let out = run("ip", &["-o", "-4", "route", "show", "default"], COMMAND_TIMEOUT)?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(pos) = line.find("dev ") {
            if let Some(name) = line[pos + 4..].split_whitespace().next() {
                if !name.is_empty() {
                    return Some(name.to_string());
                }
            }
        }
    }
    None
}

fn primary_interface(day: Option<&Value>) -> String {
    if let Some(data) = day {
        if let Some((name, _)) = interfaces(data, None).into_iter().next() {
            return name;
        }
    }
    default_route_interface().unwrap_or_else(|| "réseau".to_string())
}

/// Vrai si l'interface est un périphérique Wi-Fi d'après `/sys/class/net`.
fn is_wireless_interface(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && std::path::Path::new("/sys/class/net")
            .join(name)
            .join("wireless")
            .exists()
}

/// Réseau Wi-Fi actif : SSID lisible (vide si masqué) et interface associée.
#[derive(Clone, Debug, Default, PartialEq)]
struct ActiveWifi {
    ssid: String,
    iface: Option<String>,
}

fn live_ssid_for(live: &LiveRate, iface: &str) -> Option<String> {
    live.interfaces
        .iter()
        .find(|item| item.name == iface && !item.ssid.trim().is_empty())
        .map(|item| item.ssid.trim().to_string())
}

fn current_ssid_for(current: &ssid::CurrentSsid, iface: &str) -> Option<String> {
    let wanted = current.interface.trim();
    let name = current.ssid.trim();
    (!name.is_empty() && !wanted.is_empty() && wanted == iface).then(|| name.to_string())
}

/// Détermine le Wi-Fi actif en suivant la route par défaut.
///
/// Un SSID n'est retenu que si son interface correspond au réseau actif. Sans
/// route connue, un SSID lisible dans `live-rate.json` ou `ssid.json` sert de
/// repli ; une interface Wi-Fi de route sans SSID lisible reste « SSID masqué ».
fn active_wifi(
    route_iface: Option<&str>,
    live: &LiveRate,
    current: &ssid::CurrentSsid,
) -> Option<ActiveWifi> {
    let route = route_iface.map(str::trim).filter(|name| !name.is_empty());
    if let Some(name) = route {
        let ssid = live_ssid_for(live, name).or_else(|| current_ssid_for(current, name));
        if ssid.is_some() || is_wireless_interface(name) {
            return Some(ActiveWifi {
                ssid: ssid.unwrap_or_default(),
                iface: Some(name.to_string()),
            });
        }
        return None;
    }
    if let Some(item) = live
        .interfaces
        .iter()
        .find(|item| !item.ssid.trim().is_empty())
    {
        return Some(ActiveWifi {
            ssid: item.ssid.trim().to_string(),
            iface: Some(item.name.clone()).filter(|name| !name.trim().is_empty()),
        });
    }
    let current_ssid = current.ssid.trim();
    if current_ssid.is_empty() {
        return None;
    }
    let iface = current.interface.trim();
    Some(ActiveWifi {
        ssid: current_ssid.to_string(),
        iface: (!iface.is_empty()).then(|| iface.to_string()),
    })
}

/// Sélection résolue de l'Aperçu : interface matérielle et/ou SSID.
#[derive(Clone, Debug, Default, PartialEq)]
struct Selection {
    iface: Option<String>,
    ssid: Option<String>,
}

/// Résout le filtre de l'Aperçu : explicite ou réseau actif automatique.
#[allow(clippy::too_many_arguments)]
fn resolve_selection(
    auto_network: bool,
    explicit_iface: Option<&str>,
    explicit_ssid: Option<&str>,
    known_names: &[String],
    ifaces: &[String],
    networks: &[String],
    default_iface: Option<&str>,
    active_wifi: Option<&ActiveWifi>,
    mobile_iface: Option<&str>,
) -> Selection {
    if !auto_network {
        let iface = explicit_iface
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .filter(|name| known_names.is_empty() || known_names.iter().any(|item| item == name))
            .map(str::to_string);
        let ssid = explicit_ssid
            .map(str::trim)
            .filter(|name| !name.is_empty() && networks.iter().any(|item| item == name))
            .map(str::to_string);
        return Selection { iface, ssid };
    }
    let real_ifaces: Vec<&String> = ifaces
        .iter()
        .filter(|name| !name.is_empty() && name.as_str() != "réseau")
        .collect();
    if let Some(wifi) = active_wifi {
        let ssid = wifi.ssid.trim();
        if !ssid.is_empty() && networks.iter().any(|item| item == ssid) {
            return Selection { iface: None, ssid: Some(ssid.to_string()) };
        }
        if let Some(iface) = wifi
            .iface
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty() && real_ifaces.iter().any(|item| item.as_str() == *name))
        {
            return Selection { iface: Some(iface.to_string()), ssid: None };
        }
    }
    if let Some(mobile) = mobile_iface
        .map(str::trim)
        .filter(|name| !name.is_empty() && real_ifaces.iter().any(|item| item.as_str() == *name))
    {
        return Selection { iface: Some(mobile.to_string()), ssid: None };
    }
    if let Some(route) = default_iface
        .map(str::trim)
        .filter(|name| !name.is_empty() && real_ifaces.iter().any(|item| item.as_str() == *name))
    {
        return Selection { iface: Some(route.to_string()), ssid: None };
    }
    match real_ifaces.first() {
        Some(name) => Selection { iface: Some((*name).clone()), ssid: None },
        None => Selection::default(),
    }
}

fn parse_live_apps(value: &Value) -> Vec<LiveAppRate> {
    value["apps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let name = entry["app"].as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            Some(LiveAppRate {
                name: name.to_string(),
                network: entry["network"].as_str().unwrap_or("").to_string(),
                iface: entry["iface"].as_str().unwrap_or("").to_string(),
                rx_bps: entry["rx_bps"].as_f64().unwrap_or(0.0).max(0.0),
                tx_bps: entry["tx_bps"].as_f64().unwrap_or(0.0).max(0.0),
            })
        })
        .collect()
}

/// Débits en direct écrits par le démon ; l'âge est calculé ici, pas par le démon.
fn read_live() -> LiveRate {
    let path = crate::companion::state_dir().join("live-rate.json");
    let value = match crate::companion::read_contract_cached(&path, "live-rate") {
        Ok(value) => value,
        Err(error) => return LiveRate { error, ..Default::default() },
    };
    let mut view = LiveRate {
        rx_bps: value["rx_bps"].as_f64().unwrap_or(0.0),
        tx_bps: value["tx_bps"].as_f64().unwrap_or(0.0),
        epoch: value["epoch"].as_f64().unwrap_or(0.0),
        apps: parse_live_apps(&value),
        apps_available: value["apps"].is_array(),
        ..Default::default()
    };
    if let Some(ts) = value["ts"].as_str() {
        view.measured = ts.get(11..19).unwrap_or("").to_string();
    }
    if let Some(epoch) = value["epoch"].as_f64() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|age| age.as_secs_f64())
            .unwrap_or(0.0);
        view.age_s = Some((now - epoch).max(0.0) as u64);
    }
    if let Some(map) = value["interfaces"].as_object() {
        for (name, entry) in map {
            let ssid = entry["ssid"].as_str().unwrap_or("").to_string();
            if view.ssid.is_empty() && !ssid.is_empty() {
                view.ssid = ssid.clone();
            }
            view.interfaces.push(LiveIface {
                name: name.clone(),
                rx_bps: entry["rx_bps"].as_f64().unwrap_or(0.0),
                tx_bps: entry["tx_bps"].as_f64().unwrap_or(0.0),
                ssid,
            });
        }
        view.interfaces.sort_by(|a, b| a.name.cmp(&b.name));
    }
    view
}

/// État du service, lu par le fil de collecte (jamais par le fil UI).
fn read_service() -> ServiceState {
    let active = run("systemctl", &["--user", "is-active", "network-monitor-alertd.service"], COMMAND_TIMEOUT);
    let enabled = run("systemctl", &["--user", "is-enabled", "network-monitor-alertd.service"], COMMAND_TIMEOUT);
    match (active, enabled) {
        (Some(active), Some(enabled)) => ServiceState {
            active: String::from_utf8_lossy(&active.stdout).trim().to_string(),
            enabled: String::from_utf8_lossy(&enabled.stdout).trim().to_string(),
            error: String::new(),
        },
        _ => ServiceState {
            active: "inconnu".to_string(),
            enabled: "inconnu".to_string(),
            error: "systemctl --user indisponible".to_string(),
        },
    }
}

/// Événements récents du journal, toutes dates confondues.
fn recent_alerts(events: &[Event], limit: usize) -> Vec<Alert> {
    let mut list: Vec<Alert> = events.iter().rev().map(|event| event.alert(true)).collect();
    list.truncate(limit);
    list
}

/// État du service avec un cache de 45 s (deux sous-processus économisés).
fn service() -> ServiceState {
    let cache = SERVICE_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap();
    cached_fetch(&mut guard, TTL_SYSTEM, Instant::now(), || Some(read_service()))
        .value
        .unwrap_or_default()
}

/// Octets par application et par heure locale : {jour: {heure: {app: (rx, tx)}}}.
type AppHours = HashMap<String, HashMap<u32, HashMap<String, (u64, u64)>>>;

fn read_app_hours() -> Arc<AppHours> {
    static CACHE: crate::companion::Memo<AppHours> = OnceLock::new();
    let path = crate::companion::state_dir().join("app-hours.json");
    crate::companion::memoized(&CACHE, &path, |path| {
        Ok(app_hours_from_json(&crate::companion::read_contract(path, "app-hours")?))
    })
    .unwrap_or_default()
}

/// Analyse `app-hours.json`. Séparé pour les tests.
fn app_hours_from_json(value: &Value) -> AppHours {
    let mut out = AppHours::new();
    if let Some(days) = value["days"].as_object() {
        for (day, hours) in days {
            let Some(hours) = hours.as_object() else { continue };
            for (hour, apps) in hours {
                let Ok(hour) = hour.parse::<u32>() else { continue };
                let Some(apps) = apps.as_object() else { continue };
                let slot = out.entry(day.clone()).or_default().entry(hour).or_default();
                for (name, entry) in apps {
                    let rx = entry["rx"].as_u64().unwrap_or(0);
                    let tx = entry["tx"].as_u64().unwrap_or(0);
                    if rx + tx > 0 {
                        let value = slot.entry(name.clone()).or_insert((0, 0));
                        value.0 += rx;
                        value.1 += tx;
                    }
                }
            }
        }
    }
    out
}

/// Somme des deux heures d'une tranche, avec le nombre d'heures mesurées.
fn slice_for(hours: &AppHours, day: &str, start: usize) -> (Vec<AppUse>, usize, u64, u64) {
    let mut map: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut covered = 0usize;
    if let Some(day_hours) = hours.get(day) {
        for hour in start..(start + 2).min(24) {
            let Some(apps) = day_hours.get(&(hour as u32)) else { continue };
            if apps.is_empty() {
                continue;
            }
            covered += 1;
            for (name, (rx, tx)) in apps {
                let slot = map.entry(name.clone()).or_insert((0, 0));
                slot.0 += rx;
                slot.1 += tx;
            }
        }
    }
    let rx_total = map.values().map(|value| value.0).sum();
    let tx_total = map.values().map(|value| value.1).sum();
    let mut apps: Vec<AppUse> = map
        .into_iter()
        .map(|(name, (rx, tx))| AppUse { name, rx, tx, icon: None, live_bps: None })
        .collect();
    apps.sort_by_key(|app| std::cmp::Reverse(app.rx + app.tx));
    apps.truncate(24);
    (apps, covered, rx_total, tx_total)
}

/// Retire les applications masquées (exclues du suivi).
fn keep_tracked(apps: &mut Vec<AppUse>, tracking: &tracking::Tracking) {
    if tracking.excluded.is_empty() {
        return;
    }
    apps.retain(|app| !tracking.is_excluded(&app.name));
}

/// Pages qui affichent une liste d'applications avec leurs icônes.
///
/// Les autres pages ne lisent jamais `AppUse::icon` : joindre les icônes
/// n'ajouterait que du poids au snapshot (et, sur Android, au JSON qui
/// traverse JNI). Une page inconnue garde les icônes : mieux vaut un snapshot
/// un peu plus gros qu'une liste sans icônes.
fn page_shows_app_icons(page: &str) -> bool {
    !matches!(page, "appareils" | "historique" | "alertes" | "reglages" | "diagnostics")
}

/// Joint l'icône de chaque application, une seule fois par liste.
fn attach_icons(apps: &mut [AppUse]) {
    for app in apps.iter_mut() {
        app.icon = icons::data_uri(&app.name);
    }
}

/// Octets observés d'un jour, gardés tant que `ip-hours.json` ne change pas.
type IpDay = Vec<(String, u64, u64)>;

/// Cache d'une journée : empreinte du fichier, jour et octets par IP.
type IpDayCache = OnceLock<Mutex<Option<(crate::companion::Stamp, String, Arc<IpDay>)>>>;

static IP_DAY_CACHE: IpDayCache = OnceLock::new();

/// Octets TCP observés par adresse distante pour un jour.
///
/// `ip-hours.json` peut peser plusieurs dizaines de Mo : la journée n'est
/// ré-agrégée que lorsque le fichier change.
fn read_ip_day(day: &str) -> IpDay {
    let cell = IP_DAY_CACHE.get_or_init(|| Mutex::new(None));
    let path = crate::companion::state_dir().join("ip-hours.json");
    let Some(stamp) = crate::companion::stamp(&path) else {
        *cell.lock().unwrap() = None;
        return Vec::new();
    };
    {
        let cached = cell.lock().unwrap();
        if let Some((seen, seen_day, list)) = cached.as_ref() {
            if *seen == stamp && seen_day == day {
                return list.as_ref().clone();
            }
        }
    }
    let Ok(value) = crate::companion::read_contract(&path, "ip-hours") else {
        return Vec::new();
    };
    let list = Arc::new(ip_day_from_json(&value, day));
    *cell.lock().unwrap() = Some((stamp, day.to_string(), list.clone()));
    list.as_ref().clone()
}

fn ip_day_from_json(value: &Value, day: &str) -> IpDay {
    let mut totals: HashMap<String, (u64, u64)> = HashMap::new();
    if let Some(hours) = value["days"].get(day).and_then(Value::as_object) {
        for ips in hours.values().filter_map(Value::as_object) {
            for (address, entry) in ips {
                let slot = totals.entry(address.clone()).or_insert((0, 0));
                slot.0 += entry["rx"].as_u64().unwrap_or(0);
                slot.1 += entry["tx"].as_u64().unwrap_or(0);
            }
        }
    }
    let mut list: IpDay = totals
        .into_iter()
        .map(|(ip, (rx, tx))| (ip, rx, tx))
        .filter(|(_, rx, tx)| rx + tx > 0)
        .collect();
    list.sort_by_key(|(_, rx, tx)| std::cmp::Reverse(rx + tx));
    list
}

fn read_system() -> (String, String) {
    let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|text| text.trim().to_string())
        .unwrap_or_default();
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|text| text.trim().to_string())
        .unwrap_or_default();
    (hostname, kernel)
}

/// Série par jour et applications d'un réseau du magasin `traffic.json`.
///
/// La fenêtre est calendaire : un jour sans mesure reste une barre à zéro.
fn ssid_period(
    store: &traffic_store::TrafficStore,
    network: &str,
    today: &str,
    period: i64,
) -> (Vec<Bucket>, Vec<AppUse>) {
    let days = period_window(today, period);
    let latest = days.first().cloned().unwrap_or_default();
    let earliest = days.last().cloned().unwrap_or_default();
    let summary = store.day_range_summary(network, &earliest, &latest);
    let compact = period >= 30;
    let series: Vec<Bucket> = days
        .iter()
        .rev()
        .map(|day| {
            let (rx, tx) = summary.totals.get(day).copied().unwrap_or((0, 0));
            Bucket { label: day_bar_label(day, compact), rx, tx }
        })
        .collect();
    let mut apps: Vec<AppUse> = summary
        .apps
        .into_iter()
        .map(|(name, rx, tx)| AppUse { name, rx, tx, icon: None, live_bps: None })
        .collect();
    apps.truncate(24);
    (series, apps)
}

/// Série horaire de la journée : douze barres de 2 h et les applications associées.
fn ssid_today_period(
    store: &traffic_store::TrafficStore,
    network: &str,
    today: &str,
    selected_bin: Option<usize>,
) -> (Vec<Bucket>, Vec<AppUse>, Vec<AppUse>) {
    let summary = store.day_hours_summary(network, today, selected_bin);
    let series: Vec<Bucket> = summary
        .bins
        .iter()
        .enumerate()
        .map(|(index, (rx, tx))| Bucket { label: format!("{:02}h", index * 2), rx: *rx, tx: *tx })
        .collect();

    let to_apps = |items: Vec<(String, u64, u64)>| {
        let mut apps: Vec<AppUse> = items
            .into_iter()
            .map(|(name, rx, tx)| AppUse { name, rx, tx, icon: None, live_bps: None })
            .collect();
        apps.truncate(24);
        apps
    };
    (series, to_apps(summary.apps), to_apps(summary.bin_apps))
}

/// Sur Android, la collecte et l'agrégation sont faites par le module Kotlin.
#[cfg(target_os = "android")]
fn collect(view: &View) -> Snapshot {
    crate::android::snapshot(view)
}

#[cfg(not(target_os = "android"))]
fn collect(view: &View) -> Snapshot {
    // Une seule lecture par période et par cycle, puis cache court.
    let hours_fetch = vnstat("h");
    let day_fetch = vnstat("d");
    let month_fetch = vnstat("m");
    let hours = hours_fetch.value.clone();
    let day_data = day_fetch.value.clone();
    let month_data = month_fetch.value.clone();

    let mut problems: Vec<String> = Vec::new();
    let mut data_stale = false;
    let mut data_age_s = 0u64;
    // Les trois périodes échouent souvent pour la même raison : un seul
    // message, avec les périodes concernées et la piste de correction.
    let mut failed_periods: Vec<&str> = Vec::new();
    let mut failure = String::new();
    for (label, fetched) in [("h", &hours_fetch), ("d", &day_fetch), ("m", &month_fetch)] {
        if fetched.failed {
            failed_periods.push(label);
            if failure.is_empty() {
                failure = fetched.error.clone();
            }
        } else if fetched.stale {
            data_stale = true;
            data_age_s = data_age_s.max(fetched.age_s);
        }
    }
    if let Some(problem) = vnstat_problem(&failed_periods, &failure) {
        problems.push(problem);
    }

    // Interfaces et historique horaire (seul historique qui couvre les jours passés).
    let mut names: Vec<String> = hours
        .as_ref()
        .map(|data| interfaces(data, None).into_iter().map(|(name, _)| name).collect())
        .unwrap_or_default();
    names.sort();
    let ifaces = if names.is_empty() {
        vec![primary_interface(day_data.as_ref())]
    } else {
        names.clone()
    };
    let live = read_live();
    let ssid_traffic = ssid::read();
    let traffic_store = traffic_store::read();
    let all_networks = traffic_store.wifi_ssid_labels();
    let default_iface = default_route_interface();
    let active_wifi_state = active_wifi(
        default_iface.as_deref(),
        &live,
        &ssid_traffic.current,
    );
    let mobile_iface = default_iface
        .as_deref()
        .map(str::trim)
        .filter(|name| is_mobile_name(name));
    let selection = resolve_selection(
        view.auto_network,
        view.iface.as_deref(),
        view.ssid.as_deref(),
        &names,
        &ifaces,
        &all_networks,
        default_iface.as_deref(),
        active_wifi_state.as_ref(),
        mobile_iface,
    );
    let only = selection.iface.clone();
    // Périmètre des totaux : mêmes interfaces écartées que le quota.
    let quota_state = quota::read();
    let excluded: HashSet<String> = quota_state.excluded_interfaces.iter().cloned().collect();

    // Historique global : sert aux applications et à « Autre », jamais filtré
    // par l'interface choisie dans l'aperçu.
    let all_points = hours
        .as_ref()
        .map(|data| hourly_points(data, None, &excluded))
        .unwrap_or_default();
    // Série filtrée : seulement pour le graphique affiché.
    let points = hours
        .as_ref()
        .map(|data| hourly_points(data, only.as_deref(), &excluded))
        .unwrap_or_default();

    // Barres calendaires et « Autre » : le quotidien vnstat (62 j) couvre des
    // jours que l'horaire (4 j) a déjà oubliés.
    let day_points = calendar_day_points(
        &day_data
            .as_ref()
            .map(|data| daily_points(data, only.as_deref(), &excluded))
            .unwrap_or_default(),
        &points,
    );
    let all_day_points = calendar_day_points(
        &day_data
            .as_ref()
            .map(|data| daily_points(data, None, &excluded))
            .unwrap_or_default(),
        &all_points,
    );

    // La semaine et le mois en cours s'arrêtent toujours à aujourd'hui.
    let current_day = today();
    let days = navigable_days(&points, &current_day);
    let max_offset = days.len().saturating_sub(1) as i64;
    let period = match view.apps_period {
        7 => 7,
        30 => 30,
        _ => 1,
    };
    // La semaine et le mois en cours ne se naviguent pas : seul le Jour
    // utilise `day_offset` et les tranches.
    let offset = if period > 1 { 0 } else { view.day_offset.clamp(0, max_offset) };
    let active_bin = if period > 1 {
        None
    } else {
        view.selected_bin.filter(|bin| *bin < 12)
    };
    let target = days
        .get(days.len().saturating_sub(1 + offset as usize))
        .cloned()
        .unwrap_or_default();

    // La semaine et le mois en cours s'arrêtent toujours à aujourd'hui.
    let week = week_for_day(&day_points, &current_day);
    let month_days = month_days_for(&day_points, &current_day);
    let chart_day = chart_day_for(offset, &current_day, &target);
    let bins = bins_for_day(&points, &chart_day);
    let period_rx = bins.iter().map(|bin| bin.rx).sum();
    let period_tx = bins.iter().map(|bin| bin.tx).sum();

    let date_label = if offset == 0 {
        label_from_date(&current_day)
    } else {
        label_from_date(&target)
    };

    let mut months = month_data
        .as_ref()
        .map(|data| monthly(data, only.as_deref(), &excluded))
        .unwrap_or_default();
    if months.len() > 12 {
        months = months.split_off(months.len() - 12);
    }

    // Total du jour, toutes interfaces : base du calcul du trafic non attribué.
    let day_all = day_data
        .as_ref()
        .map(|data| day_totals(data, None, &excluded, &current_day))
        .unwrap_or((0, 0));

    // Totaux écrits par le démon d'alertes, seul collecteur.
    let today_str = current_day;
    let totals = read_totals(&today_str);
    let tracking = tracking::read();
    // Le démon réécrit live-rate.json à chaque fenêtre (2 s), même sans trafic :
    // il sert de battement de cœur. Un fichier de totaux ancien avec un
    // battement frais veut dire « aucun trafic », pas « démon arrêté ».
    let heartbeat_stale = live.age_s.map(|age| age > 15).unwrap_or(true);
    let apps_stale = totals.stale && heartbeat_stale;
    let attr_rx = totals.rx;
    let attr_tx = totals.tx;
    let other_rx = day_all.0.saturating_sub(totals.start_rx).saturating_sub(attr_rx);
    let other_tx = day_all.1.saturating_sub(totals.start_tx).saturating_sub(attr_tx);
    let since_label = totals.since.clone();
    let mut list = totals.apps;

    // ---- Période partagée : 1, 7 ou 30 (fenêtre calendaire en cours) ----
    let chart_days = day_list(&points, &days);
    let all_day_uses = day_uses_from_daily(&all_day_points);
    let archive = read_archive();
    let aggregate = aggregate_period(
        &today_str,
        period,
        &archive,
        &all_day_uses,
        &list,
        (attr_rx, attr_tx),
        (other_rx, other_tx),
        !apps_stale,
        &tracking,
    );
    keep_tracked(&mut list, &tracking);
    let per_attr = aggregate.attr;
    let per_other_rx = aggregate.other_rx;
    let per_other_tx = aggregate.other_tx;
    let covered = aggregate.covered;
    let mut apps_period: Vec<AppUse> = aggregate
        .apps
        .into_iter()
        .map(|(name, (rx, tx))| AppUse { name, rx, tx, icon: None, live_bps: None })
        .collect();
    apps_period.sort_by_key(|app| std::cmp::Reverse(app.rx + app.tx));
    let apps_period_total = apps_period.len();
    apps_period.truncate(24);
    let period_len = period_window(&today_str, period).len().max(1);
    let apps_period_label = match period {
        1 => "Aujourd'hui".to_string(),
        7 if covered >= period_len => "semaine en cours".to_string(),
        7 => format!("{covered} jours mesurés cette semaine"),
        _ if covered >= period_len => "mois en cours".to_string(),
        _ => format!("{covered} jours mesurés ce mois"),
    };

    list.sort_by_key(|app| std::cmp::Reverse(app.rx + app.tx));
    let apps_total = list.len();
    list.truncate(24);

    // ---- Filtre « Par Wi-Fi (SSID) » : magasin `traffic.json` ----
    let selected_ssid = selection.ssid.clone();
    let ssid_selected = selected_ssid.is_some();
    let ssid_name = selected_ssid.clone().unwrap_or_default();
    let (mut ssid_today, mut ssid_today_apps, mut ssid_today_slice_apps) =
        (Vec::new(), Vec::new(), Vec::new());
    let (mut ssid_week, mut ssid_week_apps) = (Vec::new(), Vec::new());
    let (mut ssid_month, mut ssid_month_apps) = (Vec::new(), Vec::new());
    if let Some(name) = selected_ssid.as_deref() {
        let (series, apps, slice_apps) =
            ssid_today_period(&traffic_store, name, &today_str, active_bin);
        ssid_today = series;
        ssid_today_apps = apps;
        ssid_today_slice_apps = slice_apps;
        let (series, apps) = ssid_period(&traffic_store, name, &today_str, 7);
        ssid_week = series;
        ssid_week_apps = apps;
        let (series, apps) = ssid_period(&traffic_store, name, &today_str, 30);
        ssid_month = series;
        ssid_month_apps = apps;
    }

    let shown_day = chart_day;
    let events = read_events();
    let alerts = alert_count(&events, &shown_day);
    let alerts_list = alerts_for(&events, &shown_day);

    // Journal, service et contrats locaux.
    let service = service();
    let alert_settings = alerts::read_settings().unwrap_or_default();
    let devices_view = devices::read();
    let recent = recent_alerts(&events, 80);
    // `app-hours.json` n'est lu que si une tranche est choisie.
    let (mut slice_apps, slice_cover_hours, _apps_rx, _apps_tx) = match active_bin {
        Some(bin) => {
            let app_hours = read_app_hours();
            slice_for(&app_hours, &shown_day, bin * 2)
        }
        None => (Vec::new(), 0, 0, 0),
    };
    keep_tracked(&mut slice_apps, &tracking);
    // Le donut et les totaux de la tranche restent les octets vnstat : la liste
    // d'applications, elle, vient des mesures horaires par application.
    let (slice_rx, slice_tx) = active_bin
        .and_then(|bin| bins.get(bin))
        .map(|bucket| (bucket.rx, bucket.tx))
        .unwrap_or((0, 0));
    // Les octets par IP ne servent qu'à la page Appareils.
    let ip_day = if view.page == "appareils" {
        read_ip_day(&shown_day)
    } else {
        Vec::new()
    };
    let global_months = month_data
        .as_ref()
        .map(|data| monthly(data, None, &excluded))
        .unwrap_or_default();
    let total_12m = global_months.iter().map(|month| month.rx + month.tx).sum();
    let yesterday = calendar_window(&today_str, 2)
        .get(1)
        .and_then(|day| all_day_uses.iter().find(|item| &item.day == day))
        .map(|item| item.rx + item.tx)
        .unwrap_or(0);
    let (hostname, kernel) = read_system();

    let links_fetch = links();
    let firewall_fetch = system_firewall();
    if links_fetch.failed {
        problems.push("interfaces indisponibles".to_string());
    }
    if firewall_fetch.failed {
        problems.push("état du pare-feu indisponible".to_string());
    }
    if links_fetch.stale {
        data_stale = true;
        data_age_s = data_age_s.max(links_fetch.age_s);
    }
    if firewall_fetch.stale {
        data_stale = true;
        data_age_s = data_age_s.max(firewall_fetch.age_s);
    }

    let iface_selected = only.is_some();
    let mut iface_labels: HashMap<String, String> = HashMap::new();
    for name in &ifaces {
        if is_mobile_name(name) {
            iface_labels.insert(name.clone(), traffic_store::NET_MOBILE.to_string());
        }
    }
    if let Some(wifi) = &active_wifi_state {
        if let Some(iface) = wifi.iface.as_deref().filter(|name| ifaces.iter().any(|item| item == name)) {
            let label = if wifi.ssid.trim().is_empty() {
                traffic_store::NET_WIFI_HIDDEN
            } else {
                wifi.ssid.trim()
            };
            iface_labels.insert(iface.to_string(), label.to_string());
        }
    }

    // Les icônes ne servent qu'aux pages qui listent des applications.
    if page_shows_app_icons(&view.page) {
        for apps in [
            &mut apps_period,
            &mut list,
            &mut slice_apps,
            &mut ssid_today_apps,
            &mut ssid_today_slice_apps,
            &mut ssid_week_apps,
            &mut ssid_month_apps,
        ] {
            attach_icons(apps);
        }
    }

    Snapshot {
        data_problem: unique_problems(&problems),
        iface_selected,
        data_stale,
        data_age_s,
        alerts_list,
        days: chart_days,
        links: links_fetch.value.unwrap_or_default(),
        firewall: firewall_fetch.value.unwrap_or_default(),
        other_rx,
        other_tx,
        attr_rx,
        attr_tx,
        since_label,
        apps_stale,
        apps_source: String::new(),
        apps_updated_at: String::new(),
        apps_bucket_seconds: 0,
        apps_problem: String::new(),
        apps_error: String::new(),
        apps_period,
        apps_period_total,
        apps_period_days: period,
        apps_period_covered: covered,
        apps_period_label,
        apps_period_other_rx: per_other_rx,
        apps_period_other_tx: per_other_tx,
        apps_period_attr: per_attr,
        iface: only
            .clone()
            .or_else(|| ifaces.first().cloned())
            .unwrap_or_else(|| primary_interface(day_data.as_ref())),
        ifaces,
        iface_labels,
        wifi_permission_granted: true,
        usage_access_granted: true,
        notification_permission_granted: true,
        loaded: true,
        day_offset: offset,
        max_offset,
        date_label,
        bins,
        week,
        month_days,
        months,
        period_rx,
        period_tx,
        apps: list,
        apps_total,
        alerts,
        devices: devices_view,
        alert_settings,
        tracking,
        quota: quota_state,
        sharing: crate::sharing::read(),
        ssid_traffic,
        ssid_selected,
        ssid_name,
        ssid_networks: all_networks,
        ssid_error: traffic_store.error.clone(),
        ssid_today,
        ssid_today_apps,
        ssid_today_slice_apps,
        ssid_week,
        ssid_month,
        ssid_week_apps,
        ssid_month_apps,
        service,
        recent_alerts: recent,
        live,
        slice_apps,
        slice_cover_hours,
        slice_rx,
        slice_tx,
        ip_day,
        today_total: day_all.0 + day_all.1,
        yesterday_total: yesterday,
        total_12m,
        hostname,
        kernel,
    }
}

/// Choix faits par l'utilisateur : jour affiché et réseau filtré.
#[derive(Clone)]
pub struct View {
    pub day_offset: i64,
    pub iface: Option<String>,
    /// Réseau du magasin `traffic.json` choisi dans l'Aperçu (SSID…).
    pub ssid: Option<String>,
    /// Vrai par défaut : suivre le réseau actif (SSID, mobile, route).
    pub auto_network: bool,
    /// Période partagée (Aperçu, Applications, SSID), en jours : 1, 7 ou 30.
    pub apps_period: i64,
    /// Tranche de 2 h sélectionnée dans le graphique (0 à 11, mode Jour seulement).
    pub selected_bin: Option<usize>,
    /// Onglet visible, pour ne lire que ce que la page affiche.
    pub page: String,
}

impl Default for View {
    fn default() -> Self {
        Self {
            day_offset: 0,
            iface: None,
            ssid: None,
            auto_network: true,
            apps_period: 0,
            selected_bin: None,
            page: String::new(),
        }
    }
}

/// État partagé entre l'interface et les fils de collecte.
///
/// Le Snapshot est derrière un `Arc` : le fil UI en clone une référence, pas
/// les listes d'applications et leurs icônes. Il arrive par un canal `watch` :
/// le fil UI attend la publication au lieu de relire et de comparer tout le
/// snapshot à intervalle fixe.
#[derive(Clone)]
pub struct Handle {
    pub snapshots: watch::Receiver<Arc<Snapshot>>,
    /// Débits en direct, publiés à leur propre rythme (2 s sur poste de
    /// travail, avec le snapshot sur Android) : la pastille et le graphe les
    /// lisent sans réafficher la page.
    pub live: watch::Receiver<LiveRate>,
    pub view: Arc<Mutex<View>>,
}

/// Démarre le fil de lecture ; l'état partagé est mis à jour toutes les 5 s.
pub fn spawn() -> Handle {
    crate::icons::warm();
    let (publisher, snapshots) = watch::channel(Arc::new(Snapshot::default()));
    let (live_publisher, live) = watch::channel(LiveRate::default());
    let live_publisher = Arc::new(live_publisher);
    let view = Arc::new(Mutex::new(View::default()));

    // Le démon réécrit `live-rate.json` toutes les 2 s : la pastille et le
    // graphe n'ont pas à attendre le snapshot complet (5 s) pour être à jour.
    #[cfg(not(target_os = "android"))]
    {
        let live_publisher = live_publisher.clone();
        std::thread::spawn(move || loop {
            let _ = live_publisher.send(read_live());
            std::thread::sleep(Duration::from_secs(2));
        });
    }

    let collector_live = live_publisher;
    let view_handle = view.clone();
    std::thread::spawn(move || {
        let mut first = true;
        let mut last_problem = String::new();
        loop {
            let (wake_lock, wake_cond) = wake_state();
            let generation = *wake_lock.lock().unwrap();
            let current = view_handle.lock().unwrap().clone();
            let snapshot = collect(&current);
            if first || snapshot.data_problem != last_problem {
                crate::logfile::info(
                    "data",
                    &format!(
                        "snapshot: {} interface(s), {} appli(s), problème: {}",
                        snapshot.ifaces.len(),
                        snapshot.apps.len(),
                        if snapshot.data_problem.is_empty() {
                            "aucun".to_string()
                        } else {
                            snapshot.data_problem.clone()
                        }
                    ),
                );
                first = false;
                last_problem = snapshot.data_problem.clone();
            }
            // `send` remplace la valeur et réveille l'abonné ; sans abonné,
            // la valeur est simplement conservée pour le prochain.
            let _ = collector_live.send(snapshot.live.clone());
            let _ = publisher.send(Arc::new(snapshot));
            // Dormir jusqu'à 5 s, mais se réveiller dès qu'une vue change.
            let guard = wake_lock.lock().unwrap();
            let _ = wake_cond.wait_timeout_while(guard, Duration::from_secs(5), |value| {
                *value == generation
            });
        }
    });

    Handle { snapshots, live, view }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hours_fixture() -> Value {
        json!({"interfaces": [
            {"name": "eth0", "traffic": {"hour": [
                {"date": {"year": 2026, "month": 12, "day": 13},
                 "time": {"hour": 10}, "timestamp": 1765620000, "rx": 1000, "tx": 100}
            ]}},
            {"name": "wlan0", "traffic": {"hour": [
                {"date": {"year": 2026, "month": 12, "day": 12},
                 "time": {"hour": 9}, "timestamp": 1765530000, "rx": 500, "tx": 50},
                {"date": {"year": 2026, "month": 12, "day": 13},
                 "time": {"hour": 10}, "timestamp": 1765620000, "rx": 300, "tx": 30}
            ]}}
        ]})
    }

    fn archive_with(day: &str, app: &str, rx: u64, tx: u64) -> Archive {
        let mut archive = Archive::new();
        let mut apps = HashMap::new();
        apps.insert(app.to_string(), (rx, tx));
        archive.insert(day.to_string(), apps);
        archive
    }

    fn day_use(day: &str, rx: u64, tx: u64) -> DayUse {
        DayUse { day: day.to_string(), label: label_from_date(day), rx, tx }
    }

    #[test]
    fn a_vnstat_failure_says_what_to_fix() {
        let message = vnstat_failure("Error: Unable to read database \"/var/lib/vnstat/vnstat.db\".\n");
        assert!(
            message.starts_with("Unable to read database"),
            "le préfixe Error: est retiré : {message}"
        );
        assert!(message.contains("systemctl enable --now vnstat"), "{message}");

        let message = vnstat_failure("Error: Permission denied while opening database");
        assert!(message.contains("droits insuffisants"), "{message}");

        assert_eq!(vnstat_failure("   \n\n"), "échec sans message");
        assert_eq!(
            vnstat_missing_message(),
            "vnstat introuvable : installez le paquet vnstat"
        );
    }

    #[test]
    fn the_three_vnstat_periods_are_reported_once() {
        assert_eq!(
            vnstat_problem(&["h", "d", "m"], "base absente").unwrap(),
            "vnstat indisponible (h, d, m) : base absente"
        );
        assert_eq!(vnstat_problem(&["h"], "").unwrap(), "vnstat indisponible (h)");
        assert!(vnstat_problem(&[], "base absente").is_none());
    }

    #[test]
    fn repeated_problems_are_reported_once() {
        let problems = vec![
            "vnstat indisponible (h, d, m) : base absente".to_string(),
            "interfaces indisponibles".to_string(),
            "vnstat indisponible (h, d, m) : base absente".to_string(),
        ];
        assert_eq!(
            unique_problems(&problems),
            "vnstat indisponible (h, d, m) : base absente · interfaces indisponibles"
        );
        assert_eq!(unique_problems(&[]), "");
    }

    #[test]
    fn only_the_pages_that_list_apps_keep_icons() {
        // Aperçu et Applications affichent les listes ; une page inconnue (ou
        // vide au démarrage) les garde aussi : mieux vaut un snapshot plus gros
        // qu'une liste sans icônes.
        for page in ["apercu", "applications", ""] {
            assert!(page_shows_app_icons(page), "page {page:?}");
        }
        for page in ["appareils", "historique", "alertes", "reglages", "diagnostics"] {
            assert!(!page_shows_app_icons(page), "page {page:?}");
        }
    }

    #[test]
    fn a_copied_app_list_shares_its_icons() {
        let icon: Arc<str> = Arc::from("data:image/png;base64,AAAA");
        let apps = vec![AppUse {
            name: "firefox".to_string(),
            rx: 10,
            tx: 5,
            icon: Some(icon),
            live_bps: None,
        }];

        // Chaque rendu recopie la liste (aperçu, page détaillée, Applications) :
        // l'icône doit suivre par pointeur, pas être recopiée.
        let copy = apps.clone();
        let original = apps[0].icon.as_ref().unwrap();
        let cloned = copy[0].icon.as_ref().unwrap();
        assert!(Arc::ptr_eq(original, cloned), "l'icône doit être partagée, pas recopiée");
        assert_eq!(original.as_ref(), "data:image/png;base64,AAAA");
    }

    #[test]
    fn icons_dominate_the_snapshot_payload() {
        // 24 applications dans deux listes, icônes de 4 Ko (PNG 48 px encodé en
        // base64) : c'est la charge utile que le WebView reçoit par mise à jour.
        let icon: Arc<str> = Arc::from(format!("data:image/png;base64,{}", "A".repeat(4000)));
        let list: Vec<Value> = (0..24)
            .map(|index| {
                serde_json::json!({
                    "name": format!("app{index}"),
                    "rx": 1000,
                    "tx": 500,
                    "icon": icon.as_ref(),
                })
            })
            .collect();
        let bare: Vec<Value> = list
            .iter()
            .map(|app| {
                let mut app = app.clone();
                app["icon"] = Value::Null;
                app
            })
            .collect();
        let with_icons = serde_json::to_vec(&serde_json::json!({
            "apps": &list,
            "apps_period": &list,
        }))
        .unwrap();
        let without_icons = serde_json::to_vec(&serde_json::json!({
            "apps": &bare,
            "apps_period": &bare,
        }))
        .unwrap();

        let icons = with_icons.len() - without_icons.len();
        println!(
            "charge utile : {} octets avec icônes, {} sans ({icons} octets d'icônes, {} %)",
            with_icons.len(),
            without_icons.len(),
            icons * 100 / with_icons.len()
        );
        assert!(icons > 190_000, "icônes : {icons} octets sur {}", with_icons.len());
        assert!(
            icons * 100 / with_icons.len() >= 95,
            "les icônes doivent dominer la charge utile ({} %)",
            icons * 100 / with_icons.len()
        );
    }

    #[test]
    fn android_snapshot_notification_permission_defaults_true() {
        let old: Snapshot = serde_json::from_value(json!({"iface": "wlan0"})).unwrap();
        assert!(old.wifi_permission_granted);
        assert!(old.usage_access_granted);
        assert!(old.notification_permission_granted);
        assert!(!old.loaded);
        let refused: Snapshot = serde_json::from_value(json!({
            "iface": "wlan0",
            "notification_permission_granted": false
        }))
        .unwrap();
        assert!(!refused.notification_permission_granted);
        assert!(refused.wifi_permission_granted);
        assert!(refused.usage_access_granted);
        assert!(!Snapshot::default().loaded);
        assert!(!Snapshot::default().notification_permission_granted);
    }

    #[test]
    fn calendar_window_keeps_missing_days_empty() {
        let _ = hours_fixture();
        let mut archive = archive_with("2026-12-12", "firefox", 100, 50);
        archive.extend(archive_with("2026-12-06", "old-app", 900, 900));
        let aggregate = aggregate_period(
            "2026-12-13",
            7,
            &archive,
            &[day_use("2026-12-12", 150, 50)],
            &[],
            (0, 0),
            (0, 0),
            false,
            &tracking::Tracking::default(),
        );
        // Seuls le 12 et le 13 comptent : le 6 est hors fenêtre et n'est pas
        // utilisé pour remplir le jour manquant du 11.
        assert_eq!(aggregate.covered, 1);
        assert_eq!(aggregate.apps.get("firefox"), Some(&(100, 50)));
        assert_eq!(aggregate.apps.get("old-app"), None);
    }

    #[test]
    fn thirty_day_window_is_calendar_based() {
        let mut archive = archive_with("2026-12-12", "inside", 10, 10);
        archive.extend(archive_with("2026-11-30", "outside", 10, 10));
        let aggregate = aggregate_period(
            "2026-12-13",
            30,
            &archive,
            &[],
            &[],
            (0, 0),
            (0, 0),
            true,
            &tracking::Tracking::default(),
        );
        assert_eq!(aggregate.covered, 2);
        assert!(aggregate.apps.contains_key("inside"));
        assert!(!aggregate.apps.contains_key("outside"));
        assert_eq!(calendar_window("2026-12-13", 30).len(), 30);
        assert_eq!(calendar_window("2026-12-13", 7).last().unwrap(), "2026-12-07");
    }

    #[test]
    fn period_window_is_calendar_and_current_period_only() {
        // Mercredi 16 décembre 2026 : lundi 14 → mercredi 16.
        assert_eq!(
            period_window("2026-12-16", 7),
            vec!["2026-12-16", "2026-12-15", "2026-12-14"]
        );
        // Lundi : un seul jour dans la semaine en cours.
        assert_eq!(period_window("2026-12-21", 7), vec!["2026-12-21"]);
        // Le 1er du mois : un seul jour.
        assert_eq!(period_window("2026-12-01", 30), vec!["2026-12-01"]);
        // Le 31 : le 1er du mois est inclus.
        let month = period_window("2026-12-31", 30);
        assert_eq!(month.len(), 31);
        assert_eq!(month.first().unwrap(), "2026-12-31");
        assert_eq!(month.last().unwrap(), "2026-12-01");
        // La fenêtre glissante reste disponible pour « hier ».
        assert_eq!(calendar_window("2026-12-13", 7).len(), 7);
    }

    #[test]
    fn totals_skip_virtual_interfaces_unless_explicitly_selected() {
        let data = json!({
            "interfaces": [
                {"name": "wlan0", "traffic": {
                    "day": [{"date": {"year": 2026, "month": 12, "day": 23}, "rx": 100, "tx": 10}],
                    "hour": [{"date": {"year": 2026, "month": 12, "day": 23},
                              "time": {"hour": 10}, "timestamp": 2, "rx": 100, "tx": 10}],
                    "month": [{"date": {"year": 2026, "month": 12}, "timestamp": 2,
                               "rx": 100, "tx": 10}]
                }},
                {"name": "wg0", "traffic": {
                    "day": [{"date": {"year": 2026, "month": 12, "day": 23}, "rx": 50, "tx": 5}],
                    "hour": [{"date": {"year": 2026, "month": 12, "day": 23},
                              "time": {"hour": 10}, "timestamp": 2, "rx": 50, "tx": 5}],
                    "month": [{"date": {"year": 2026, "month": 12}, "timestamp": 2,
                               "rx": 50, "tx": 5}]
                }},
                {"name": "docker0", "traffic": {
                    "day": [{"date": {"year": 2026, "month": 12, "day": 23}, "rx": 7, "tx": 1}],
                    "hour": [{"date": {"year": 2026, "month": 12, "day": 23},
                              "time": {"hour": 10}, "timestamp": 2, "rx": 7, "tx": 1}],
                    "month": [{"date": {"year": 2026, "month": 12}, "timestamp": 2,
                               "rx": 7, "tx": 1}]
                }}
            ]
        });
        let excluded: HashSet<String> =
            ["wg0", "docker0"].iter().map(|name| name.to_string()).collect();
        // Sans filtre explicite : seules les interfaces physiques comptent.
        assert_eq!(day_totals(&data, None, &excluded, "2026-12-23"), (100, 10));
        assert_eq!(hourly_points(&data, None, &excluded).len(), 1);
        assert_eq!(daily_points(&data, None, &excluded), vec![("2026-12-23".to_string(), 100, 10)]);
        let months = monthly(&data, None, &excluded);
        assert_eq!(months.last().map(|bucket| (bucket.rx, bucket.tx)), Some((100, 10)));
        // Un choix explicite dans l'Aperçu reste prioritaire sur l'exclusion.
        assert_eq!(day_totals(&data, Some("wg0"), &excluded, "2026-12-23"), (50, 5));
        // Sans exclusion, le double comptage reste visible : le filtre agit bien.
        assert_eq!(day_totals(&data, None, &HashSet::new(), "2026-12-23"), (157, 16));
    }

    #[test]
    fn preview_week_and_month_series_are_calendar_based() {
        let points = vec![
            ("2026-12-14".to_string(), 10, 2),
            ("2026-12-16".to_string(), 20, 4),
            ("2026-12-13".to_string(), 99, 99),
            ("2026-11-30".to_string(), 77, 77),
            ("2026-12-01".to_string(), 5, 1),
        ];
        let week = week_for_day(&points, "2026-12-16");
        assert_eq!(week.len(), 3);
        assert_eq!(week[0].label, "14/12");
        assert_eq!((week[0].rx, week[0].tx), (10, 2));
        assert_eq!(week[1].label, "15/12");
        assert_eq!((week[1].rx, week[1].tx), (0, 0));
        assert_eq!(week[2].label, "16/12");
        assert_eq!((week[2].rx, week[2].tx), (20, 4));
        let month = month_days_for(&points, "2026-12-16");
        assert_eq!(month.len(), 16);
        assert_eq!(month[0].label, "01");
        assert_eq!((month[0].rx, month[0].tx), (5, 1));
        assert_eq!(month[15].label, "16");
        assert_eq!((month[15].rx, month[15].tx), (20, 4));
    }

    /// `vnstat --json d` peut encore exposer l'entrée d'hier juste après
    /// minuit : le total du jour ne doit jamais reprendre celui de la veille.
    #[test]
    fn day_totals_ignores_yesterdays_entry() {
        let data = json!({"interfaces": [
            {"name": "eth0", "traffic": {"day": [
                {"date": {"year": 2026, "month": 12, "day": 22}, "rx": 900, "tx": 90},
                {"date": {"year": 2026, "month": 12, "day": 23}, "rx": 100, "tx": 10}
            ]}},
            {"name": "wlan0", "traffic": {"day": [
                {"date": {"year": 2026, "month": 12, "day": 22}, "rx": 9000, "tx": 900}
            ]}}
        ]});
        assert_eq!(day_totals(&data, None, &HashSet::new(), "2026-12-23"), (100, 10));
        // Aucune entrée datée du jour : zéro, pas le total de la veille.
        assert_eq!(day_totals(&data, None, &HashSet::new(), "2026-12-24"), (0, 0));
        // Le filtre d'interface reste appliqué.
        assert_eq!(day_totals(&data, Some("eth0"), &HashSet::new(), "2026-12-23"), (100, 10));
        assert_eq!(day_totals(&data, Some("wlan0"), &HashSet::new(), "2026-12-23"), (0, 0));
    }

    /// `vnstat --json d` couvre 62 jours alors que `--json h` n'en garde que 4 :
    /// les barres Semaine/Mois et « Autre » doivent survivre à la rétention horaire.
    #[test]
    fn calendar_views_survive_hourly_retention() {
        let days: Vec<String> = (5..=14).map(|day| format!("2026-12-{day:02}")).collect();
        let day_entries: Vec<Value> = days
            .iter()
            .map(|day| {
                let mut parts = day.split('-');
                parts.next();
                let month: u64 = parts.next().unwrap().parse().unwrap();
                let date: u64 = parts.next().unwrap().parse().unwrap();
                json!({"date": {"year": 2026, "month": month, "day": date},
                       "rx": 100, "tx": 10})
            })
            .collect();
        // Horaire limité aux trois derniers jours, comme avec `HourlyDays 4`.
        let hour_entries: Vec<Value> = days
            .iter()
            .rev()
            .take(3)
            .map(|day| {
                let mut parts = day.split('-');
                parts.next();
                let month: u64 = parts.next().unwrap().parse().unwrap();
                let date: u64 = parts.next().unwrap().parse().unwrap();
                json!({"date": {"year": 2026, "month": month, "day": date},
                       "time": {"hour": 10}, "timestamp": 1765620000,
                       "rx": 100, "tx": 10})
            })
            .collect();
        let data = json!({"interfaces": [
            {"name": "wlan0", "traffic": {"day": day_entries, "hour": hour_entries}}
        ]});

        let daily = daily_points(&data, None, &HashSet::new());
        let hourly = hourly_points(&data, None, &HashSet::new());
        assert_eq!(daily.len(), 10);
        assert_eq!(hourly.len(), 3);

        let day_points = calendar_day_points(&daily, &hourly);
        let month = month_days_for(&day_points, "2026-12-14");
        assert_eq!(month.len(), 14);
        assert_eq!(month.iter().filter(|bar| bar.rx + bar.tx > 0).count(), 10);
        // Les barres antérieures à la rétention horaire ne sont plus vides.
        assert_eq!(month[4].label, "05");
        assert_eq!((month[4].rx, month[4].tx), (100, 10));

        let mut archive = Archive::new();
        for day in &days {
            archive.extend(archive_with(day, "firefox", 60, 6));
        }
        let aggregate = aggregate_period(
            "2026-12-20",
            30,
            &archive,
            &day_uses_from_daily(&day_points),
            &[],
            (0, 0),
            (0, 0),
            false,
            &tracking::Tracking::default(),
        );
        assert_eq!(aggregate.covered, 10);
        // « Autre » est calculé pour chaque jour couvert : 10 × (100 − 60).
        assert_eq!(aggregate.other_rx, 400);
        assert_eq!(aggregate.other_tx, 40);
    }

    #[test]
    fn calendar_points_fall_back_to_hours_without_daily_data() {
        let hourly = vec![
            ("2026-12-13".to_string(), 9, 0, 40, 4),
            ("2026-12-13".to_string(), 10, 0, 60, 6),
            ("2026-12-12".to_string(), 9, 0, 7, 1),
        ];
        let day_points = calendar_day_points(&[], &hourly);
        assert_eq!(day_points, vec![
            ("2026-12-12".to_string(), 7, 1),
            ("2026-12-13".to_string(), 100, 10),
        ]);
        assert_eq!(week_for_day(&day_points, "2026-12-13").last().unwrap().rx, 100);
    }

    #[test]
    fn today_is_the_chart_day_even_without_hourly_data() {
        // vnstat n'a pas encore publié l'heure courante (ou appareil éteint) :
        // l'écran « Aujourd'hui » ne doit pas afficher les barres de la veille.
        let points = vec![
            ("2026-12-13".to_string(), 9, 0, 70, 7),
            ("2026-12-14".to_string(), 9, 0, 40, 4),
            ("2026-12-14".to_string(), 10, 0, 60, 6),
        ];
        let days = navigable_days(&points, "2026-12-15");
        assert_eq!(days.last().unwrap(), "2026-12-15");
        assert_eq!(days[days.len() - 2], "2026-12-14");

        // La liste « Jours » est indexée comme `day_offset` : l'élément 0 est
        // aujourd'hui, même sans mesure, et affiche zéro.
        let list = day_list(&points, &days);
        assert_eq!(list[0].day, "2026-12-15");
        assert_eq!((list[0].rx, list[0].tx), (0, 0));
        assert_eq!(list[1].day, "2026-12-14");
        assert_eq!((list[1].rx, list[1].tx), (100, 10));

        let target = days.last().unwrap().clone();
        let today_bins = bins_for_day(&points, &chart_day_for(0, "2026-12-15", &target));
        assert!(today_bins.iter().all(|bin| bin.rx == 0 && bin.tx == 0));
        // Remonter d'un jour garde les barres du jour ciblé.
        let yesterday = days[days.len() - 2].clone();
        let yesterday_bins = bins_for_day(&points, &chart_day_for(1, "2026-12-15", &yesterday));
        assert_eq!(yesterday_bins.iter().map(|bin| bin.rx).sum::<u64>(), 100);

        // Un jour déjà couvert par l'horaire n'est pas dupliqué.
        assert_eq!(navigable_days(&points, "2026-12-14").len(), 2);
    }

    #[test]
    fn history_scope_is_global_despite_interface_filter() {
        let data = hours_fixture();
        let no_exclude = HashSet::new();
        let filtered_points = hourly_points(&data, Some("eth0"), &no_exclude);
        let global_points = hourly_points(&data, None, &no_exclude);
        let filtered = day_list(&filtered_points, &navigable_days(&filtered_points, "2026-12-13"));
        let global = day_list(&global_points, &navigable_days(&global_points, "2026-12-13"));
        assert_eq!(filtered.len(), 1);
        assert_eq!(global.len(), 2);

        let archive = archive_with("2026-12-12", "firefox", 100, 50);
        let aggregate = aggregate_period(
            "2026-12-13",
            7,
            &archive,
            &[day_use("2026-12-12", 150, 50)],
            &[],
            (0, 0),
            (0, 0),
            true,
            &tracking::Tracking::default(),
        );
        assert_eq!(aggregate.apps.get("firefox"), Some(&(100, 50)));
        // « Autre » vient du total toutes interfaces (150/50) moins les apps.
        assert_eq!((aggregate.other_rx, aggregate.other_tx), (50, 0));
        assert_eq!(aggregate.covered, 2);
    }

    #[test]
    fn excluded_interfaces_leave_the_totals_unless_explicitly_chosen() {
        let data = hours_fixture();
        let excluded: HashSet<String> = ["wlan0".to_string()].into_iter().collect();

        // Sans choix explicite, l'interface écartée (tunnel, pont, partage) ne
        // compte plus : seule l'heure d'eth0 reste.
        let points = hourly_points(&data, None, &excluded);
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].3, 1000);

        // Un choix explicite dans l'Aperçu reste prioritaire sur l'exclusion.
        assert_eq!(hourly_points(&data, Some("wlan0"), &excluded).len(), 2);
    }

    #[test]
    #[ignore = "mesure locale : lit de vrais fichiers d'état"]
    fn measure_collection_pages() {
        let views = [
            ("apercu", View::default()),
            ("appareils", View { page: "appareils".to_string(), ..Default::default() }),
            ("tranche 2 h", View { selected_bin: Some(0), ..Default::default() }),
        ];
        let cycles = 5;
        for (label, view) in views {
            let mut durations = Vec::new();
            for _ in 0..cycles {
                let start = Instant::now();
                let _ = collect(&view);
                durations.push(start.elapsed());
            }
            let warm: u128 = durations[1..].iter().map(|d| d.as_millis()).sum();
            println!(
                "{label} : {:?} ms (cycle à chaud {:.1} ms)",
                durations.iter().map(|d| d.as_millis()).collect::<Vec<_>>(),
                warm as f64 / (cycles - 1) as f64
            );
        }
    }

    #[test]
    #[ignore = "mesure locale : lance de vrais sous-processus"]
    fn measure_collection_cycles() {
        let view = View::default();
        let cycles = 5;
        let mut spawns = Vec::new();
        let mut durations = Vec::new();
        for _ in 0..cycles {
            let before = subprocess_count();
            let start = Instant::now();
            let _ = collect(&view);
            durations.push(start.elapsed());
            spawns.push(subprocess_count() - before);
            std::thread::sleep(Duration::from_secs(5));
        }
        let total: u128 = durations.iter().map(|d| d.as_millis()).sum();
        println!("sous-processus par cycle : {spawns:?}");
        println!(
            "durees (ms) : {:?}",
            durations.iter().map(|d| d.as_millis()).collect::<Vec<_>>()
        );
        println!("duree moyenne (ms) : {:.1}", total as f64 / cycles as f64);
    }

    #[test]
    fn monthly_detail_merges_interfaces_and_shares_sum() {
        let data = json!({"interfaces": [
            {"name": "eth0", "traffic": {"month": [
                {"date": {"month": 11, "year": 2026},
                 "timestamp": 1762000000, "rx": 100, "tx": 10}
            ]}},
            {"name": "wlan0", "traffic": {"month": [
                {"date": {"month": 11, "year": 2026},
                 "timestamp": 1762000000, "rx": 50, "tx": 5},
                {"date": {"month": 12, "year": 2026},
                 "timestamp": 1764600000, "rx": 200, "tx": 20}
            ]}}
        ]});
        let months = monthly(&data, None, &HashSet::new());
        assert_eq!(months.len(), 2);
        assert_eq!((months[0].rx, months[0].tx), (150, 15));
        assert_eq!(months[1].label, "déce");
        let total = buckets_total(&months);
        assert_eq!(total, 385);
        let share = bucket_share(months[1].rx + months[1].tx, total);
        assert!((share - 57.142).abs() < 0.01, "part = {share}");
    }

    #[test]
    fn day_bins_are_twelve_two_hour_slices() {
        let points = vec![
            ("2026-12-14".to_string(), 0, 0, 10, 1),
            ("2026-12-14".to_string(), 1, 1, 20, 2),
            ("2026-12-14".to_string(), 2, 2, 30, 3),
            ("2026-12-14".to_string(), 23, 3, 40, 4),
            ("2026-12-13".to_string(), 0, 4, 999, 999),
        ];
        let bins = bins_for_day(&points, "2026-12-14");
        assert_eq!(bins.len(), 12);
        assert_eq!(bins[0].label, "00h");
        assert_eq!((bins[0].rx, bins[0].tx), (30, 3));
        assert_eq!(bins[1].label, "02h");
        assert_eq!((bins[1].rx, bins[1].tx), (30, 3));
        assert_eq!(bins[11].label, "22h");
        assert_eq!((bins[11].rx, bins[11].tx), (40, 4));
        assert_eq!(buckets_total(&bins), 110);
    }

    #[test]
    fn hourly_slice_sums_only_the_selected_hours() {
        let value = json!({
            "version": 1,
            "kind": "app-hours",
            "days": {
                "2026-12-14": {
                    "0": {"firefox": {"rx": 100, "tx": 10}},
                    "1": {"firefox": {"rx": 200, "tx": 20}, "code": {"rx": 5, "tx": 1}},
                    "2": {"firefox": {"rx": 300, "tx": 30}},
                    "3": {"firefox": {"rx": 900, "tx": 90}}
                }
            }
        });
        let hours = app_hours_from_json(&value);
        // Tranche 00 → 02 : heures 0 et 1 seulement.
        let (apps, covered, rx, tx) = slice_for(&hours, "2026-12-14", 0);
        assert_eq!(covered, 2);
        assert_eq!((rx, tx), (305, 31));
        let firefox = apps.iter().find(|app| app.name == "firefox").unwrap();
        assert_eq!((firefox.rx, firefox.tx), (300, 30));
        assert_eq!(apps.iter().find(|app| app.name == "code").unwrap().rx, 5);

        // Tranche 02 → 04 : heures 2 et 3.
        let (_, covered, rx, tx) = slice_for(&hours, "2026-12-14", 2);
        assert_eq!((covered, rx, tx), (2, 1200, 120));

        // Une tranche sans mesure ne prétend rien couvrir.
        let (_, covered, rx, _) = slice_for(&hours, "2026-12-15", 0);
        assert_eq!((covered, rx), (0, 0));
    }

    #[test]
    fn ssid_period_builds_calendar_bars_and_apps() {
        let value = json!({
            "version": 1,
            "kind": "traffic-store",
            "hours": {},
            "days": {
                "2026-12-16": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 100, "tx": 10},
                    {"app": "bun", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 900, "tx": 0}
                ],
                "2026-12-18": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 200, "tx": 20},
                    {"app": "curl", "network": "Maison", "iface": "wlan0", "rx": 30, "tx": 0}
                ]
            }
        });
        let store = traffic_store::from_json(&value);
        let (series, apps) = ssid_period(&store, "Maison", "2026-12-18", 7);
        // Vendredi 18 : lundi 14 → vendredi 18, soit cinq barres.
        assert_eq!(series.len(), 5);
        assert_eq!(series.first().unwrap().label, "14/12");
        assert_eq!((series.first().unwrap().rx, series.first().unwrap().tx), (0, 0));
        assert_eq!(series[2].label, "16/12");
        assert_eq!((series[2].rx, series[2].tx), (100, 10));
        assert_eq!(series.last().unwrap().label, "18/12");
        assert_eq!((series.last().unwrap().rx, series.last().unwrap().tx), (230, 20));
        let (month, _) = ssid_period(&store, "Maison", "2026-12-18", 30);
        assert_eq!(month.len(), 18);
        assert_eq!(month.first().unwrap().label, "01");
        assert_eq!(month.last().unwrap().label, "18");
        assert_eq!(
            apps.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(),
            vec!["firefox", "curl"]
        );
        assert_eq!((apps[0].rx, apps[0].tx), (300, 30));
        // Un réseau absent ne produit que des bars à zéro.
        let (empty, no_apps) = ssid_period(&store, "Atelier", "2026-12-18", 7);
        assert!(buckets_total(&empty) == 0);
        assert!(no_apps.is_empty());
    }

    #[test]
    fn ssid_today_uses_two_hour_bars_and_filters_app_detail() {
        let store = traffic_store::from_json(&json!({
            "hours": {
                "2026-12-18T00": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 100, "tx": 10},
                    {"app": "bun", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 999, "tx": 0}
                ],
                "2026-12-18T01": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 50, "tx": 5}
                ],
                "2026-12-18T02": [
                    {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 200, "tx": 20}
                ],
                "2026-12-18T03": [
                    {"app": "bun", "network": "Maison", "iface": "wlan0", "rx": 50, "tx": 5}
                ]
            }
        }));
        let (series, apps, selected) =
            ssid_today_period(&store, "Maison", "2026-12-18", Some(0));
        assert_eq!(series.len(), 12);
        assert_eq!(series[0].label, "00h");
        assert_eq!((series[0].rx, series[0].tx), (150, 15));
        assert_eq!(series[1].label, "02h");
        assert_eq!((series[1].rx, series[1].tx), (250, 25));
        assert_eq!(series[11].label, "22h");
        assert_eq!(series[11].rx + series[11].tx, 0);
        assert_eq!(apps.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(), vec!["firefox", "bun"]);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].name, "firefox");
        assert_eq!((selected[0].rx, selected[0].tx), (150, 15));
        let (_, _, second) = ssid_today_period(&store, "Maison", "2026-12-18", Some(1));
        assert_eq!(second.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(), vec!["firefox", "bun"]);
        assert_eq!((second[0].rx, second[0].tx), (200, 20));
    }

    #[test]
    fn cache_reuses_fresh_value_and_marks_stale_reuse() {
        let now = Instant::now();
        let ttl = Duration::from_secs(10);
        let mut slot: Option<Cached<u64>> = None;
        let mut calls = 0;

        let first = cached_fetch(&mut slot, ttl, now, || {
            calls += 1;
            Some(1)
        });
        assert_eq!(first.value, Some(1));
        assert!(!first.stale && !first.failed);

        let hit = cached_fetch(&mut slot, ttl, now + Duration::from_secs(5), || {
            calls += 1;
            Some(2)
        });
        assert_eq!(hit.value, Some(1));
        assert_eq!(calls, 1);

        // Après le TTL, un échec renvoie l'ancienne valeur avec son âge.
        let stale = cached_fetch(&mut slot, ttl, now + Duration::from_secs(42), || {
            calls += 1;
            None
        });
        assert_eq!(stale.value, Some(1));
        assert!(stale.stale);
        assert!(!stale.failed);
        assert_eq!(stale.age_s, 42);
        assert_eq!(calls, 2);

        let fresh = cached_fetch(&mut slot, ttl, now + Duration::from_secs(43), || {
            calls += 1;
            Some(3)
        });
        assert_eq!(fresh.value, Some(3));
        assert!(!fresh.stale);
        assert_eq!(fresh.age_s, 0);
    }

    #[test]
    fn cache_failure_without_value_is_an_error_not_zero() {
        let mut slot: Option<Cached<u64>> = None;
        let result = cached_fetch(&mut slot, Duration::from_secs(10), Instant::now(), || None);
        assert!(result.failed);
        assert!(!result.stale);
        assert_eq!(result.value, None);
    }

    #[test]
    fn cache_ttl_choices_stay_coherent() {
        assert!(TTL_MONTH > TTL_DAY);
        assert!(TTL_DAY >= Duration::from_secs(5));
        assert!(TTL_SYSTEM >= Duration::from_secs(30));
        assert!(TTL_SYSTEM <= Duration::from_secs(60));
    }

    #[test]
    fn byte_format_is_binary_french_and_matches_companion() {
        // Mêmes sorties que util.fmt_bytes côté Python.
        assert_eq!(fmt_bytes(0), "0 o");
        assert_eq!(fmt_bytes(999), "999 o");
        assert_eq!(fmt_bytes(1500), "1,5 Ko");
        assert_eq!(fmt_bytes(999_999), "976,6 Ko");
        assert_eq!(fmt_bytes(1_048_575), "1,0 Mo");
        assert_eq!(fmt_bytes(1_073_741_824), "1,0 Go");
        assert_eq!(fmt_rate(2048.0), "2,0 Ko/s");
    }

    #[test]
    fn parses_live_application_rates_with_network_dimensions() {
        let apps = parse_live_apps(&json!({
            "apps": [
                {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx_bps": 2048.0, "tx_bps": 512.0},
                {"app": "firefox", "network": "Hors Wi-Fi", "iface": "eth0", "rx_bps": 256.0, "tx_bps": 0.0},
                {"app": "", "network": "Maison", "iface": "wlan0", "rx_bps": 1.0, "tx_bps": 0.0}
            ]
        }));
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "firefox");
        assert_eq!(apps[0].network, "Maison");
        assert_eq!(apps[0].iface, "wlan0");
        assert_eq!((apps[0].rx_bps, apps[0].tx_bps), (2048.0, 512.0));
        assert_eq!(apps[1].network, "Hors Wi-Fi");
    }

    #[test]
    fn quota_events_are_parsed_and_labelled() {
        let warning = parse_event(
            r#"{"ts":"2026-12-21T10:00:00+01:00","type":"quota_warning","percent":90,"consumed":900,"bytes":1000,"over":0}"#,
        )
        .unwrap();
        assert_eq!(warning.kind_label(), "Quota presque atteint");
        assert_eq!(warning.detail(), "90 % · 900 o sur 1000 o");
        let exceeded = parse_event(
            r#"{"ts":"2026-12-21T10:05:00+01:00","type":"quota_exceeded","percent":120,"consumed":1200,"bytes":1000,"over":200}"#,
        )
        .unwrap();
        assert_eq!(exceeded.kind_label(), "Quota dépassé");
        assert!(exceeded.detail().contains("dépassement"));
        let reminder = parse_event(
            r#"{"ts":"2026-12-22T09:00:00+01:00","type":"quota_reminder","percent":100,"consumed":1000,"bytes":1000,"over":0}"#,
        )
        .unwrap();
        assert_eq!(reminder.kind_label(), "Rappel de quota");
        assert!(reminder.detail().contains("plafond atteint"));
    }

    #[test]
    fn events_are_parsed_as_json_not_by_substring() {
        let compact = r#"{"ts":"2026-12-14T10:05:00+03:00","type":"new_app","app":"x","bytes":1500}"#;
        let event = parse_event(compact).unwrap();
        assert_eq!(event.day, "2026-12-14");
        assert_eq!(event.time_hm, "10:05");
        assert_eq!(event.time_md, "14/10:05");
        assert_eq!(event.alert(false).detail, "x · 1,5 Ko");

        // Un champ texte qui contient « "ts": " » ne trompe plus le parseur.
        let tricky = r#"{"ts": "2026-12-14T11:00:00+03:00", "type": "spike", "down_bps": 2048, "up_bps": 0, "threshold_mb_s": 3.0, "note": "\"ts\": \"2020-01-01"}"#;
        let event = parse_event(tricky).unwrap();
        assert_eq!(event.day, "2026-12-14");
        assert_eq!(events_for_day(&[event], "2026-12-14").len(), 1);
        assert!(parse_event("pas du json").is_none());
        assert!(parse_event(r#"{"ts": "2026-12-14T11:00:00+03:00", "type": "autre"}"#).is_none());
    }

    #[test]
    fn spike_attribution_is_optional_and_legacy_events_still_parse() {
        let legacy = parse_event(
            r#"{"ts":"2026-12-14T11:00:00+03:00","type":"spike","down_bps":2048,"up_bps":0,"threshold_mb_s":3.0}"#,
        )
        .unwrap();
        assert_eq!(legacy.detail(), "↓ 2,0 Ko/s · ↑ 0 o/s");
        assert_eq!(
            legacy.detail_recent(),
            "↓ 2,0 Ko/s · ↑ 0 o/s (seuil 3 Mo/s)"
        );

        let socket = parse_event(
            r#"{"ts":"2026-12-14T11:01:00+03:00","type":"spike","down_bps":2048,"up_bps":0,"threshold_mb_s":3.0,"app":"firefox","pid":1234,"attribution":"socket"}"#,
        )
        .unwrap();
        assert!(socket
            .detail()
            .ends_with(" · Principal contributeur : firefox (PID 1234)"));
        assert!(socket
            .detail_recent()
            .ends_with(" · Principal contributeur : firefox (PID 1234)"));

        let foreground = parse_event(
            r#"{"ts":"2026-12-14T11:02:00+03:00","type":"spike","down_bps":2048,"up_bps":0,"threshold_mb_s":3.0,"app":"YouTube","attribution":"foreground"}"#,
        )
        .unwrap();
        assert!(foreground
            .detail()
            .ends_with(" · Application au premier plan : YouTube (indicatif)"));

        let unknown = parse_event(
            r#"{"ts":"2026-12-14T11:03:00+03:00","type":"spike","down_bps":2048,"up_bps":0,"threshold_mb_s":3.0,"attribution":"unknown"}"#,
        )
        .unwrap();
        assert!(unknown.detail().ends_with(" · Attribution : non attribuée"));
    }

    fn events_for_day(events: &[Event], day: &str) -> Vec<Alert> {
        alerts_for(events, day)
    }

    #[test]
    fn excluded_apps_are_removed_from_lists() {
        let mut apps = vec![
            AppUse { name: "codex".to_string(), rx: 10, tx: 5, icon: None, live_bps: None },
            AppUse { name: "steam".to_string(), rx: 20, tx: 2, icon: None, live_bps: None },
        ];
        let tracking = tracking::Tracking {
            excluded: vec!["steam".to_string()],
            ..Default::default()
        };
        keep_tracked(&mut apps, &tracking);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "codex");
        keep_tracked(&mut apps, &tracking::Tracking::default());
        assert_eq!(apps.len(), 1);
    }

    #[test]
    fn hidden_apps_bytes_fall_into_other() {
        let tracking = tracking::Tracking {
            excluded: vec!["steam".to_string()],
            ..Default::default()
        };
        // Aujourd'hui : totals.apps contient steam (20,2) et codex (10,5),
        // attr = somme de toutes les applications de app-totals.json.
        let today_apps = vec![
            AppUse { name: "codex".to_string(), rx: 10, tx: 5, icon: None, live_bps: None },
            AppUse { name: "steam".to_string(), rx: 20, tx: 2, icon: None, live_bps: None },
        ];
        let today_attr = (30, 7);
        let today_other = (100, 40);
        let empty_archive = Archive::new();
        let today = aggregate_period(
            "2026-12-16", 1, &empty_archive, &[], &today_apps, today_attr, today_other, true, &tracking,
        );
        // La ligne masquée disparaît de la liste…
        assert_eq!(today.apps.len(), 1);
        assert_eq!(today.apps["codex"], (10, 5));
        // …mais ses octets vont dans « Autre » et attr ne les compte plus.
        assert_eq!(today.attr, 15);
        assert_eq!(today.other_rx, 120);
        assert_eq!(today.other_tx, 42);
        let total = today_attr.0 + today_attr.1 + today_other.0 + today_other.1;
        let listed: u64 = today.apps.values().map(|(rx, tx)| rx + tx).sum();
        assert_eq!(listed + today.other_rx + today.other_tx, total);

        // Jours archivés : même invariant, les octets masqués restent dans le total.
        let mut archive = Archive::new();
        let mut day = HashMap::new();
        day.insert("codex".to_string(), (10u64, 5u64));
        day.insert("steam".to_string(), (20u64, 2u64));
        archive.insert("2026-12-15".to_string(), day);
        let day_uses = vec![DayUse { day: "2026-12-15".to_string(), rx: 100, tx: 40, ..Default::default() }];
        let past = aggregate_period(
            "2026-12-16", 7, &archive, &day_uses, &[], (0, 0), (0, 0), false, &tracking,
        );
        assert_eq!(past.apps["codex"], (10, 5));
        assert!(!past.apps.contains_key("steam"));
        assert_eq!(past.attr, 15);
        assert_eq!(past.other_rx, 90); // 100 - 10 (codex), steam compris dans Autre
        assert_eq!(past.other_tx, 35); // 40 - 5
        let listed: u64 = past.apps.values().map(|(rx, tx)| rx + tx).sum();
        assert_eq!(listed + past.other_rx + past.other_tx, 140);
    }

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn auto_selection_prefers_known_active_ssid_then_mobile_then_route() {
        let ifaces = strings(&["eth0", "wlan0", "wwan0"]);
        let networks = strings(&["Maison"]);

        // 1. Wi-Fi actif avec SSID dont le trafic est déjà mesuré.
        let wifi = ActiveWifi {
            ssid: "Maison".to_string(),
            iface: Some("wlan0".to_string()),
        };
        assert_eq!(
            resolve_selection(true, None, None, &ifaces, &ifaces, &networks, Some("wlan0"), Some(&wifi), None),
            Selection { iface: None, ssid: Some("Maison".to_string()) }
        );

        // 2. SSID lisible absent du magasin : interface Wi-Fi matérielle.
        let unknown = ActiveWifi {
            ssid: "Bureau".to_string(),
            iface: Some("wlan0".to_string()),
        };
        assert_eq!(
            resolve_selection(true, None, None, &ifaces, &ifaces, &networks, Some("wlan0"), Some(&unknown), None),
            Selection { iface: Some("wlan0".to_string()), ssid: None }
        );

        // 2 bis. Wi-Fi masqué (SSID vide) : interface Wi-Fi si connue.
        let hidden = ActiveWifi {
            ssid: String::new(),
            iface: Some("wlan0".to_string()),
        };
        assert_eq!(
            resolve_selection(true, None, None, &ifaces, &ifaces, &networks, Some("wlan0"), Some(&hidden), None),
            Selection { iface: Some("wlan0".to_string()), ssid: None }
        );

        // 3. Mobile actif via la route par défaut.
        assert_eq!(
            resolve_selection(true, None, None, &ifaces, &ifaces, &networks, Some("wwan0"), None, Some("wwan0")),
            Selection { iface: Some("wwan0".to_string()), ssid: None }
        );

        // 4. Ethernet : interface de la route par défaut.
        assert_eq!(
            resolve_selection(true, None, None, &ifaces, &ifaces, &networks, Some("eth0"), None, None),
            Selection { iface: Some("eth0".to_string()), ssid: None }
        );

        // 5. Route absente des interfaces connues : première interface.
        assert_eq!(
            resolve_selection(true, None, None, &ifaces, &ifaces, &networks, Some("tun0"), None, None),
            Selection { iface: Some("eth0".to_string()), ssid: None }
        );

        // 6. Aucune interface réelle : aucune sélection (le libellé reste « Toutes »).
        let placeholder = strings(&["réseau"]);
        assert_eq!(
            resolve_selection(true, None, None, &[], &placeholder, &networks, None, None, None),
            Selection::default()
        );
        assert_eq!(
            resolve_selection(true, None, None, &[], &[], &networks, None, None, None),
            Selection::default()
        );
    }

    #[test]
    fn explicit_selection_stays_in_force_and_auto_ignores_stale_fields() {
        let ifaces = strings(&["eth0", "wlan0", "wwan0"]);
        let networks = strings(&["Maison"]);
        // Choix explicite d'une interface : l'auto est désactivé.
        assert_eq!(
            resolve_selection(false, Some("eth0"), Some("Inconnu"), &ifaces, &ifaces, &networks, Some("wwan0"), None, Some("wwan0")),
            Selection { iface: Some("eth0".to_string()), ssid: None }
        );
        // Choix explicite d'un SSID connu.
        assert_eq!(
            resolve_selection(false, Some("eth0"), Some("Maison"), &ifaces, &ifaces, &networks, Some("wwan0"), None, Some("wwan0")),
            Selection { iface: Some("eth0".to_string()), ssid: Some("Maison".to_string()) }
        );
        // « Toutes les interfaces » explicite : champs vides en mode manuel.
        assert_eq!(
            resolve_selection(false, None, None, &ifaces, &ifaces, &networks, Some("wlan0"), None, None),
            Selection::default()
        );
        // Retour en automatique : les champs explicites restés en mémoire sont ignorés.
        assert_eq!(
            resolve_selection(true, Some("eth0"), Some("Inconnu"), &ifaces, &ifaces, &networks, Some("wwan0"), None, Some("wwan0")),
            Selection { iface: Some("wwan0".to_string()), ssid: None }
        );
    }

    #[test]
    fn active_wifi_only_uses_the_default_route_interface() {
        let live = LiveRate {
            interfaces: vec![LiveIface {
                name: "wlan0".to_string(),
                ssid: "Maison".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let current = ssid::CurrentSsid {
            ssid: "Atelier".to_string(),
            interface: "wlan1".to_string(),
            ..Default::default()
        };
        assert_eq!(
            active_wifi(Some("wlan0"), &live, &current),
            Some(ActiveWifi {
                ssid: "Maison".to_string(),
                iface: Some("wlan0".to_string()),
            })
        );
        let current_only = ssid::CurrentSsid {
            ssid: "Atelier".to_string(),
            interface: "wlan1".to_string(),
            ..Default::default()
        };
        assert_eq!(
            active_wifi(Some("wlan1"), &LiveRate::default(), &current_only),
            Some(ActiveWifi {
                ssid: "Atelier".to_string(),
                iface: Some("wlan1".to_string()),
            })
        );
        // Sans route connue, un SSID lisible reste utilisable.
        assert_eq!(
            active_wifi(None, &live, &current),
            Some(ActiveWifi {
                ssid: "Maison".to_string(),
                iface: Some("wlan0".to_string()),
            })
        );
    }

    #[test]
    fn view_defaults_to_automatic_network_selection() {
        let view = View::default();
        assert!(view.auto_network);
        assert!(view.iface.is_none());
        assert!(view.ssid.is_none());
    }
}
