//! Collecte des données : vnstat, trafic par application, interfaces.
//!
//! Les totaux par application sont conservés d'un lancement à l'autre dans
//! `$XDG_STATE_HOME/glasswire-companion/app-totals.json`.

use crate::icons;
use crate::procs;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MONTHS: [&str; 12] = [
    "janvier", "février", "mars", "avril", "mai", "juin",
    "juillet", "août", "septembre", "octobre", "novembre", "décembre",
];

#[derive(Clone, Default, PartialEq)]
pub struct Bucket {
    pub label: String,
    pub rx: u64,
    pub tx: u64,
}

#[derive(Clone, Default, PartialEq)]
pub struct AppUse {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
    /// Icône réelle du thème d'icônes, sous forme d'URI `data:`.
    pub icon: Option<String>,
}

#[derive(Clone, Default, PartialEq)]
pub struct DayUse {
    pub day: String,
    pub label: String,
    pub rx: u64,
    pub tx: u64,
}

/// Une ligne de `events.jsonl`, mise en forme pour la page Alertes.
#[derive(Clone, Default, PartialEq)]
pub struct Alert {
    pub time: String,
    pub kind: String,
    pub detail: String,
}

/// Une interface réseau et son état, lus dans `ip -o link`.
#[derive(Clone, Default, PartialEq)]
pub struct Link {
    pub name: String,
    pub state: String,
}

/// Pare-feu du système, lu sans privilèges (lecture seule).
#[derive(Clone, Default, PartialEq)]
pub struct Firewall {
    pub manager: String,
    pub state: String,
}

#[derive(Clone, Default, PartialEq)]
pub struct Snapshot {
    pub iface: String,
    /// Interfaces connues de vnstat.
    pub ifaces: Vec<String>,
    /// Décalage en jours de la vue affichée (0 = aujourd'hui).
    pub day_offset: i64,
    /// Nombre de jours en arrière disponibles dans l'historique horaire.
    pub max_offset: i64,
    pub date_label: String,
    pub bins: Vec<Bucket>,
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
    /// Applications agrégées sur la période choisie dans l'onglet Applications.
    pub apps_period: Vec<AppUse>,
    /// Nombre total d'applications sur la période (la liste peut être coupée).
    pub apps_period_total: usize,
    /// Nombre de jours de la période : 1, 7 ou 30.
    pub apps_period_days: i64,
    /// Nombre de jours réellement mesurés dans la période.
    pub apps_period_covered: usize,
    pub apps_period_label: String,
    /// Trafic non attribué sur la période.
    pub apps_period_other_rx: u64,
    pub apps_period_other_tx: u64,
    /// Trafic attribué aux applications sur la période.
    pub apps_period_attr: u64,
}

impl Snapshot {
    pub fn period_total(&self) -> u64 {
        self.period_rx + self.period_tx
    }

    /// Trafic non attribué (système, noyau, processus trop courts).
    pub fn other_total(&self) -> u64 {
        self.other_rx + self.other_tx
    }

    /// Trafic attribué aux applications depuis le premier relevé.
    pub fn attributed(&self) -> u64 {
        self.attr_rx + self.attr_tx
    }
}

pub fn fmt_bytes(value: u64) -> String {
    let v = value as f64;
    if v >= 1e9 {
        format!("{:.2} GB", v / 1e9)
    } else if v >= 1e7 {
        format!("{:.1} MB", v / 1e6)
    } else if v >= 1e6 {
        format!("{:.2} MB", v / 1e6)
    } else if v >= 1e3 {
        format!("{:.0} KB", v / 1e3)
    } else {
        format!("{value} B")
    }
    .replace('.', ",")
}

// ---------------------------------------------------------------- persistance

/// Totaux par application, remis à zéro au changement de jour.
struct AppStore {
    day: String,
    totals: HashMap<String, (u64, u64)>,
    /// Somme déjà écrite sur disque, pour éviter les écritures inutiles.
    saved: u64,
    /// Totaux vnstat du jour au premier relevé : base du calcul « Autre ».
    start_rx: u64,
    start_tx: u64,
    started: bool,
    /// Heure locale du premier relevé (HH:MM).
    started_at: String,
}

impl Default for AppStore {
    fn default() -> Self {
        Self {
            day: today(),
            totals: HashMap::new(),
            saved: 0,
            start_rx: 0,
            start_tx: 0,
            started: false,
            started_at: String::new(),
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn state_dir() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/state"));
    base.join("glasswire-companion")
}

fn totals_path() -> PathBuf {
    state_dir().join("app-totals.json")
}

fn days_path() -> PathBuf {
    state_dir().join("app-days.json")
}

/// Jours conservés dans l'archive des applications.
const KEEP_DAYS: usize = 30;

/// Archive des jours passés : jour (AAAA-MM-JJ) -> application -> (rx, tx).
type Archive = BTreeMap<String, HashMap<String, (u64, u64)>>;

fn events_path() -> PathBuf {
    state_dir().join("events.jsonl")
}

/// Jour (AAAA-MM-JJ) d'un événement du démon d'alertes.
fn event_day(line: &str) -> Option<&str> {
    const KEY: &str = "\"ts\": \"";
    let start = line.find(KEY)? + KEY.len();
    line.get(start..start + 10)
}

/// Nombre d'alertes enregistrées par `glasswire-alertd` pour un jour donné.
fn alert_count(day: &str) -> usize {
    if day.len() != 10 {
        return 0;
    }
    let Ok(text) = std::fs::read_to_string(events_path()) else {
        return 0;
    };
    text.lines().filter(|line| event_day(line) == Some(day)).count()
}

/// Détail des alertes d'un jour : heure, type et valeurs.
fn alerts_for(day: &str) -> Vec<Alert> {
    let Ok(text) = std::fs::read_to_string(events_path()) else {
        return Vec::new();
    };
    let mut list: Vec<Alert> = text
        .lines()
        .filter(|line| event_day(line) == Some(day))
        .filter_map(|line| {
            let value: Value = serde_json::from_str(line).ok()?;
            let time = value["ts"].as_str()?.get(11..16)?.to_string();
            match value["type"].as_str()? {
                "spike" => Some(Alert {
                    time,
                    kind: "Pic de trafic".to_string(),
                    detail: format!(
                        "↓ {}/s · ↑ {}/s",
                        fmt_bytes(value["down_bps"].as_u64().unwrap_or(0)),
                        fmt_bytes(value["up_bps"].as_u64().unwrap_or(0))
                    ),
                }),
                "new_app" => Some(Alert {
                    time,
                    kind: "Nouvelle application".to_string(),
                    detail: format!(
                        "{} · {}",
                        value["app"].as_str().unwrap_or("?"),
                        fmt_bytes(value["bytes"].as_u64().unwrap_or(0))
                    ),
                }),
                _ => None,
            }
        })
        .collect();
    list.reverse();
    list
}

/// Totaux par jour de l'historique horaire, du plus récent au plus ancien.
fn day_list(points: &[HourPoint]) -> Vec<DayUse> {
    let mut map: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for point in points {
        let slot = map.entry(point.0.clone()).or_insert((0, 0));
        slot.0 += point.3;
        slot.1 += point.4;
    }
    map.into_iter()
        .rev()
        .map(|(day, (rx, tx))| DayUse { label: label_from_date(&day), day, rx, tx })
        .collect()
}

/// Interfaces du noyau avec leur état (UP, DOWN, UNKNOWN).
fn links() -> Vec<Link> {
    let Ok(out) = Command::new("ip").args(["-o", "link", "show"]).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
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
        .collect()
}

/// Pare-feu installé et son état, lus avec `systemctl` (aucun privilège).
fn system_firewall() -> Firewall {
    for unit in ["firewalld", "ufw", "nftables"] {
        let loaded = Command::new("systemctl")
            .args(["show", "-p", "LoadState", "--value", unit])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim() == "loaded")
            .unwrap_or(false);
        if !loaded {
            continue;
        }
        let state = Command::new("systemctl")
            .args(["is-active", unit])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .unwrap_or_default();
        return Firewall { manager: unit.to_string(), state };
    }
    Firewall::default()
}

fn today() -> String {
    let out = Command::new("date").arg("+%F").output();
    match out {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        _ => String::new(),
    }
}

fn sum_of(totals: &HashMap<String, (u64, u64)>) -> u64 {
    totals.values().map(|(rx, tx)| rx + tx).sum()
}

fn sums(totals: &HashMap<String, (u64, u64)>) -> (u64, u64) {
    totals
        .values()
        .fold((0, 0), |(rx, tx), (r, t)| (rx + r, tx + t))
}

/// Heure locale au format HH:MM.
fn clock() -> String {
    let out = Command::new("date").arg("+%H:%M").output();
    match out {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        _ => String::new(),
    }
}

fn load_store() -> AppStore {
    let mut store = AppStore::default();
    let Ok(text) = std::fs::read_to_string(totals_path()) else {
        return store;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return store;
    };
    if value["day"].as_str() != Some(store.day.as_str()) {
        // Fichier d'un autre jour : on l'archive avant de repartir de zéro.
        let mut old: HashMap<String, (u64, u64)> = HashMap::new();
        if let Some(map) = value["apps"].as_object() {
            for (name, entry) in map {
                old.insert(
                    name.clone(),
                    (
                        entry["rx"].as_u64().unwrap_or(0),
                        entry["tx"].as_u64().unwrap_or(0),
                    ),
                );
            }
        }
        if let Some(day) = value["day"].as_str() {
            archive_day(day, &old);
        }
        return store;
    }
    if let Some(map) = value["apps"].as_object() {
        for (name, entry) in map {
            let rx = entry["rx"].as_u64().unwrap_or(0);
            let tx = entry["tx"].as_u64().unwrap_or(0);
            if rx + tx > 0 {
                store.totals.insert(name.clone(), (rx, tx));
            }
        }
    }
    // Un fichier écrit par une version plus ancienne n'a pas de base vnstat.
    if let (Some(start_rx), Some(start_tx)) = (
        value["start_rx"].as_u64(),
        value["start_tx"].as_u64(),
    ) {
        store.start_rx = start_rx;
        store.start_tx = start_tx;
        store.started = true;
        store.started_at = value["since"].as_str().unwrap_or("").to_string();
    }
    store.saved = sum_of(&store.totals);
    store
}

/// Lit `app-days.json` : les jours passés et leurs applications.
fn read_archive() -> Archive {
    let mut archive = Archive::new();
    let Ok(text) = std::fs::read_to_string(days_path()) else {
        return archive;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return archive;
    };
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

fn write_archive(archive: &Archive) {
    let mut days = serde_json::Map::new();
    for (day, apps) in archive {
        let mut map = serde_json::Map::new();
        for (name, (rx, tx)) in apps {
            map.insert(name.clone(), serde_json::json!({ "rx": rx, "tx": tx }));
        }
        days.insert(day.clone(), Value::Object(map));
    }
    let doc = serde_json::json!({ "version": 1, "days": days });

    let path = days_path();
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, doc.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Ajoute un jour à l'archive et ne garde que les 30 derniers jours.
fn archive_day(day: &str, totals: &HashMap<String, (u64, u64)>) {
    if day.len() != 10 || totals.is_empty() {
        return;
    }
    let mut archive = read_archive();
    let apps = archive.entry(day.to_string()).or_default();
    for (name, (rx, tx)) in totals {
        let slot = apps.entry(name.clone()).or_insert((0, 0));
        slot.0 += rx;
        slot.1 += tx;
    }
    while archive.len() > KEEP_DAYS {
        let Some(oldest) = archive.keys().next().cloned() else { break };
        archive.remove(&oldest);
    }
    write_archive(&archive);
}

/// Change de jour : archive le jour écoulé, puis repart de zéro.
fn roll_day(guard: &mut AppStore) {
    if guard.day == today() {
        return;
    }
    archive_day(&guard.day, &guard.totals);
    guard.day = today();
    guard.totals.clear();
    guard.saved = 0;
    guard.started = false;
    guard.started_at.clear();
}

fn save_store(store: &AppStore) {
    let mut apps = serde_json::Map::new();
    for (name, (rx, tx)) in &store.totals {
        apps.insert(name.clone(), serde_json::json!({ "rx": rx, "tx": tx }));
    }
    let doc = serde_json::json!({
        "version": 2,
        "day": store.day,
        "since": store.started_at,
        "start_rx": store.start_rx,
        "start_tx": store.start_tx,
        "apps": apps,
    });

    let path = totals_path();
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, doc.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

// --------------------------------------------------------------------- vnstat

fn vnstat(period: &str) -> Option<Value> {
    let out = Command::new("vnstat").args(["--json", period]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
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

/// Une heure de trafic : (jour local, heure, horodatage, octets reçus, envoyés).
type HourPoint = (String, i64, i64, u64, u64);

fn hourly_points(data: &Value, only: Option<&str>) -> Vec<HourPoint> {
    let mut points: Vec<HourPoint> = Vec::new();
    for (_, iface) in interfaces(data, only) {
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

fn label_from_date(day: &str) -> String {
    let mut parts = day.split('-');
    let _year = parts.next();
    let month: usize = parts.next().and_then(|part| part.parse().ok()).unwrap_or(1);
    let date: u64 = parts.next().and_then(|part| part.parse().ok()).unwrap_or(1);
    let name = MONTHS.get(month.saturating_sub(1)).copied().unwrap_or("");
    format!("{date} {name}")
}

/// Trafic d'un jour, en tranches fixes de 3 h (8 barres).
///
/// Les tranches sont calées sur l'horloge (00 h, 03 h…) et non sur le nombre
/// de points : vnstat omet les heures sans trafic, donc un regroupement par
/// nombre de points décale les barres et leurs étiquettes.
fn bins_for_day(points: &[HourPoint], day: &str) -> Vec<Bucket> {
    let mut bins: Vec<Bucket> = (0..8)
        .map(|slot| Bucket { label: format!("{:02}h", slot * 3), rx: 0, tx: 0 })
        .collect();
    for (_, hour, _, rx, tx) in points.iter().filter(|point| point.0 == day) {
        let slot = ((*hour).div_euclid(3) as usize).min(7);
        bins[slot].rx += rx;
        bins[slot].tx += tx;
    }
    bins
}

/// Trafic par mois (12 derniers), agrégé sur toutes les interfaces.
fn monthly(data: &Value, only: Option<&str>) -> Vec<Bucket> {
    let mut merged: HashMap<i64, (String, u64, u64)> = HashMap::new();
    for (_, iface) in interfaces(data, only) {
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

fn day_totals(data: &Value, only: Option<&str>) -> (u64, u64, String) {
    let mut rx = 0;
    let mut tx = 0;
    let mut label = String::new();
    for (_, iface) in interfaces(data, only) {
        let entries = iface["traffic"]["day"].as_array().cloned().unwrap_or_default();
        if let Some(today) = entries.last() {
            rx += today["rx"].as_u64().unwrap_or(0);
            tx += today["tx"].as_u64().unwrap_or(0);
            if label.is_empty() {
                let day = today["date"]["day"].as_u64().unwrap_or(1);
                let month = today["date"]["month"].as_u64().unwrap_or(1) as usize;
                let name = MONTHS.get(month.saturating_sub(1)).copied().unwrap_or("");
                label = format!("{day} {name}");
            }
        }
    }
    (rx, tx, label)
}

fn primary_interface() -> String {
    if let Some(data) = vnstat("d") {
        if let Some((name, _)) = interfaces(&data, None).into_iter().next() {
            return name;
        }
    }
    let out = Command::new("ip").args(["-o", "-4", "route", "show", "default"]).output();
    if let Ok(out) = out {
        let text = String::from_utf8_lossy(&out.stdout);
        if let Some(pos) = text.find("dev ") {
            let rest = &text[pos + 4..];
            if let Some(name) = rest.split_whitespace().next() {
                return name.to_string();
            }
        }
    }
    "réseau".to_string()
}

/// Lit le trafic par application toutes les 500 ms, par socket TCP.
///
/// Chaque socket donne des octets cumulés : on ajoute seulement la différence
/// depuis le relevé précédent. Un socket vu pour la première fois compte son
/// historique seulement si son processus est né après nous : sinon ce trafic
/// date d'avant le lancement et fausserait les totaux.
fn read_sockets(store: Arc<Mutex<AppStore>>) {
    let own_start = procs::start_ticks(std::process::id()).unwrap_or(u64::MAX);
    let mut start_cache: HashMap<u32, u64> = HashMap::new();
    let mut last: HashMap<u32, (u64, u64)> = HashMap::new();
    loop {
        let sockets = procs::sample();
        let owners = procs::owners();
        let mut seen: HashMap<u32, (u64, u64)> = HashMap::new();
        let mut deltas: HashMap<String, (u64, u64)> = HashMap::new();
        for socket in sockets {
            seen.insert(socket.inode, (socket.rx, socket.tx));
            let Some(owner) = owners.get(&socket.inode) else { continue };
            let previous = match last.get(&socket.inode) {
                Some(previous) => *previous,
                None => {
                    if start_cache.len() > 2000 {
                        start_cache.clear();
                    }
                    let started = *start_cache
                        .entry(owner.pid)
                        .or_insert_with(|| procs::start_ticks(owner.pid).unwrap_or(0));
                    if started > own_start { (0, 0) } else { (socket.rx, socket.tx) }
                }
            };
            let rx = socket.rx.saturating_sub(previous.0);
            let tx = socket.tx.saturating_sub(previous.1);
            if rx + tx == 0 {
                continue;
            }
            let slot = deltas.entry(owner.name.clone()).or_insert((0, 0));
            slot.0 += rx;
            slot.1 += tx;
        }
        last = seen;
        if !deltas.is_empty() {
            let mut guard = store.lock().unwrap();
            roll_day(&mut guard);
            for (name, (rx, tx)) in deltas {
                let slot = guard.totals.entry(name).or_insert((0, 0));
                slot.0 += rx;
                slot.1 += tx;
            }
        }
        // Un relevé de 500 ms limite la perte : un socket fermé entre deux
        // relevés laisse sa dernière tranche dans « Autre ».
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn collect(store: &Arc<Mutex<AppStore>>, view: &View) -> Snapshot {
    // Interfaces et historique horaire (seul historique qui couvre les jours passés).
    let hours = vnstat("h");
    let mut names: Vec<String> = hours
        .as_ref()
        .map(|data| interfaces(data, None).into_iter().map(|(name, _)| name).collect())
        .unwrap_or_default();
    names.sort();
    let ifaces = if names.is_empty() {
        vec![primary_interface()]
    } else {
        names.clone()
    };
    let only = view.iface.clone().filter(|name| names.is_empty() || names.contains(name));

    let points = hours
        .as_ref()
        .map(|data| hourly_points(data, only.as_deref()))
        .unwrap_or_default();

    let mut days: Vec<String> = points.iter().map(|point| point.0.clone()).collect();
    days.sort();
    days.dedup();
    let max_offset = days.len().saturating_sub(1) as i64;
    let offset = view.day_offset.clamp(0, max_offset);
    let target = days
        .get(days.len().saturating_sub(1 + offset as usize))
        .cloned()
        .unwrap_or_default();

    let bins = bins_for_day(&points, &target);
    let period_rx = bins.iter().map(|bin| bin.rx).sum();
    let period_tx = bins.iter().map(|bin| bin.tx).sum();

    let date_label = if offset == 0 {
        vnstat("d")
            .as_ref()
            .map(|data| day_totals(data, only.as_deref()).2)
            .unwrap_or_default()
    } else {
        label_from_date(&target)
    };

    let mut months = vnstat("m")
        .map(|data| monthly(&data, only.as_deref()))
        .unwrap_or_default();
    if months.len() > 12 {
        months = months.split_off(months.len() - 12);
    }

    // Total du jour, toutes interfaces : base du calcul du trafic non attribué.
    let day_all = vnstat("d")
        .map(|data| day_totals(&data, None))
        .unwrap_or((0, 0, String::new()));

    let (mut list, other_rx, other_tx, attr_rx, attr_tx, since_label): (
        Vec<AppUse>,
        u64,
        u64,
        u64,
        u64,
        String,
    ) = {
        let mut guard = store.lock().unwrap();
        roll_day(&mut guard);
        let mut dirty = false;
        if !guard.started {
            guard.start_rx = day_all.0;
            guard.start_tx = day_all.1;
            guard.started = true;
            guard.started_at = clock();
            dirty = true;
        }
        let sum = sum_of(&guard.totals);
        if dirty || sum != guard.saved {
            save_store(&guard);
            guard.saved = sum;
        }

        let (arx, atx) = sums(&guard.totals);
        let orx = day_all.0.saturating_sub(guard.start_rx).saturating_sub(arx);
        let otx = day_all.1.saturating_sub(guard.start_tx).saturating_sub(atx);

        let apps: Vec<AppUse> = guard
            .totals
            .iter()
            .map(|(name, (rx, tx))| AppUse {
                name: name.clone(),
                rx: *rx,
                tx: *tx,
                icon: None,
            })
            .collect();

        (apps, orx, otx, arx, atx, guard.started_at.clone())
    };

    // ---- Période de l'onglet Applications : 1, 7 ou 30 jours ----
    let period = view.apps_period.max(1);
    let day_uses = day_list(&points);
    let mut per_apps: HashMap<String, (u64, u64)> = list
        .iter()
        .map(|app| (app.name.clone(), (app.rx, app.tx)))
        .collect();
    let mut per_attr = attr_rx + attr_tx;
    let mut per_other_rx = other_rx;
    let mut per_other_tx = other_tx;
    let mut covered = 1usize;
    if period > 1 {
        let archive = read_archive();
        for (day, apps) in archive.iter().rev() {
            if covered >= period as usize {
                break;
            }
            // Un jour sans historique vnstat ne peut pas être réconcilié.
            let Some(use_day) = day_uses.iter().find(|item| &item.day == day) else {
                continue;
            };
            let (arx, atx) = sums(apps);
            per_attr += arx + atx;
            per_other_rx += use_day.rx.saturating_sub(arx);
            per_other_tx += use_day.tx.saturating_sub(atx);
            for (name, (rx, tx)) in apps {
                let slot = per_apps.entry(name.clone()).or_insert((0, 0));
                slot.0 += rx;
                slot.1 += tx;
            }
            covered += 1;
        }
    }
    let mut apps_period: Vec<AppUse> = per_apps
        .into_iter()
        .map(|(name, (rx, tx))| AppUse { name, rx, tx, icon: None })
        .collect();
    apps_period.sort_by_key(|app| std::cmp::Reverse(app.rx + app.tx));
    let apps_period_total = apps_period.len();
    apps_period.truncate(24);
    for app in &mut apps_period {
        app.icon = icons::data_uri(&app.name);
    }
    let apps_period_label = if period <= 1 {
        "Aujourd'hui".to_string()
    } else if covered >= period as usize {
        format!("{period} derniers jours")
    } else if covered == 1 {
        "1 jour mesuré".to_string()
    } else {
        format!("{covered} jours mesurés")
    };

    list.sort_by_key(|app| std::cmp::Reverse(app.rx + app.tx));
    let apps_total = list.len();
    list.truncate(24);
    for app in &mut list {
        app.icon = icons::data_uri(&app.name);
    }

    let shown_day = if offset == 0 { today() } else { target.clone() };
    let alerts = alert_count(&shown_day);
    let alerts_list = alerts_for(&shown_day);

    Snapshot {
        alerts_list,
        days: day_uses,
        links: links(),
        firewall: system_firewall(),
        other_rx,
        other_tx,
        attr_rx,
        attr_tx,
        since_label,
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
            .unwrap_or_else(primary_interface),
        ifaces,
        day_offset: offset,
        max_offset,
        date_label,
        bins,
        months,
        period_rx,
        period_tx,
        apps: list,
        apps_total,
        alerts,
    }
}

/// Choix faits par l'utilisateur : jour affiché et interface réseau.
#[derive(Clone, Default)]
pub struct View {
    pub day_offset: i64,
    pub iface: Option<String>,
    /// Période de l'onglet Applications, en jours : 1, 7 ou 30.
    pub apps_period: i64,
}

/// État partagé entre l'interface et les fils de collecte.
#[derive(Clone)]
pub struct Handle {
    pub snap: Arc<Mutex<Snapshot>>,
    pub view: Arc<Mutex<View>>,
}

/// Démarre les fils de collecte ; l'état partagé est mis à jour toutes les 5 s.
pub fn spawn() -> Handle {
    let state = Arc::new(Mutex::new(Snapshot::default()));
    let view = Arc::new(Mutex::new(View::default()));
    let store = Arc::new(Mutex::new(load_store()));

    let socket_store = store.clone();
    std::thread::spawn(move || read_sockets(socket_store));

    let shared = state.clone();
    let view_handle = view.clone();
    std::thread::spawn(move || loop {
        let current = view_handle.lock().unwrap().clone();
        let snapshot = collect(&store, &current);
        *shared.lock().unwrap() = snapshot;
        std::thread::sleep(Duration::from_secs(5));
    });

    Handle { snap: state, view }
}
