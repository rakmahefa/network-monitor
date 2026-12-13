//! Collecte des données : vnstat, applications, interfaces.
//!
//! L'interface ne mesure rien : le démon d'alertes (`glasswire-alertd`) est le
//! seul collecteur et écrit les totaux par application dans
//! `$XDG_STATE_HOME/glasswire-companion/app-totals.json`. Ici on lit ce fichier
//! et l'archive des jours passés `app-days.json`, et on ajoute vnstat.
use crate::icons;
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
    /// Vrai quand aucun relevé récent n'arrive : le démon n'est pas lancé.
    pub apps_stale: bool,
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
) -> PeriodApps {
    let mut out = PeriodApps::default();
    for day in calendar_window(today, period) {
        if day == today {
            for app in today_apps {
                let slot = out.apps.entry(app.name.clone()).or_insert((0, 0));
                slot.0 += app.rx;
                slot.1 += app.tx;
            }
            out.attr += today_attr.0 + today_attr.1;
            out.other_rx += today_other.0;
            out.other_tx += today_other.1;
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
        let (rx, tx) = sums(apps);
        out.attr += rx + tx;
        if let Some(use_day) = day_uses.iter().find(|item| item.day == day) {
            out.other_rx += use_day.rx.saturating_sub(rx);
            out.other_tx += use_day.tx.saturating_sub(tx);
        }
        for (name, (rx, tx)) in apps {
            let slot = out.apps.entry(name.clone()).or_insert((0, 0));
            slot.0 += rx;
            slot.1 += tx;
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

fn sums(totals: &HashMap<String, (u64, u64)>) -> (u64, u64) {
    totals
        .values()
        .fold((0, 0), |(rx, tx), (r, t)| (rx + r, tx + t))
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
fn read_totals() -> Totals {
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
    if value["day"].as_str() != Some(today().as_str()) {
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
                totals.apps.push(AppUse { name: name.clone(), rx, tx, icon: None });
            }
        }
    }
    totals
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

fn collect(view: &View) -> Snapshot {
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

    // Historique global : sert aux applications et à « Autre », jamais filtré
    // par l'interface choisie dans l'aperçu.
    let all_points = hours
        .as_ref()
        .map(|data| hourly_points(data, None))
        .unwrap_or_default();
    // Série filtrée : seulement pour le graphique affiché.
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

    // Totaux écrits par le démon d'alertes, seul collecteur.
    let totals = read_totals();
    let attr_rx = totals.rx;
    let attr_tx = totals.tx;
    let other_rx = day_all.0.saturating_sub(totals.start_rx).saturating_sub(attr_rx);
    let other_tx = day_all.1.saturating_sub(totals.start_tx).saturating_sub(attr_tx);
    let since_label = totals.since.clone();
    let apps_stale = totals.stale;
    let mut list = totals.apps;

    // ---- Période de l'onglet Applications : 1, 7 ou 30 jours ----
    // Fenêtre calendaire stricte : les jours manquants restent manquants.
    let period = match view.apps_period {
        7 => 7,
        30 => 30,
        _ => 1,
    };
    let chart_days = day_list(&points);
    let all_day_uses = day_list(&all_points);
    let today_str = today();
    let archive = read_archive();
    let aggregate = aggregate_period(
        &today_str,
        period,
        &archive,
        &all_day_uses,
        &list,
        (attr_rx, attr_tx),
        (other_rx, other_tx),
        !totals.stale,
    );
    let per_attr = aggregate.attr;
    let per_other_rx = aggregate.other_rx;
    let per_other_tx = aggregate.other_tx;
    let covered = aggregate.covered;
    let mut apps_period: Vec<AppUse> = aggregate
        .apps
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
    } else {
        format!("{covered} jours mesurés sur {period}")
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
        days: chart_days,
        links: links(),
        firewall: system_firewall(),
        other_rx,
        other_tx,
        attr_rx,
        attr_tx,
        since_label,
        apps_stale,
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

/// Démarre le fil de lecture ; l'état partagé est mis à jour toutes les 5 s.
pub fn spawn() -> Handle {
    let state = Arc::new(Mutex::new(Snapshot::default()));
    let view = Arc::new(Mutex::new(View::default()));

    let shared = state.clone();
    let view_handle = view.clone();
    std::thread::spawn(move || loop {
        let current = view_handle.lock().unwrap().clone();
        let snapshot = collect(&current);
        *shared.lock().unwrap() = snapshot;
        std::thread::sleep(Duration::from_secs(5));
    });

    Handle { snap: state, view }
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
        );
        // Seuls le 12 et le 13 comptent : le 6 est hors fenêtre et n'est pas
        // utilisé pour remplir le jour manquant du 11.
        assert_eq!(aggregate.covered, 1);
        assert_eq!(aggregate.apps.get("firefox"), Some(&(100, 50)));
        assert_eq!(aggregate.apps.get("old-app"), None);
    }

    #[test]
    fn thirty_day_window_is_calendar_based() {
        let mut archive = archive_with("2026-11-14", "inside", 10, 10);
        archive.extend(archive_with("2026-11-13", "outside", 10, 10));
        let aggregate = aggregate_period(
            "2026-12-13",
            30,
            &archive,
            &[],
            &[],
            (0, 0),
            (0, 0),
            true,
        );
        assert_eq!(aggregate.covered, 2);
        assert!(aggregate.apps.contains_key("inside"));
        assert!(!aggregate.apps.contains_key("outside"));
        assert_eq!(calendar_window("2026-12-13", 30).len(), 30);
        assert_eq!(calendar_window("2026-12-13", 7).last().unwrap(), "2026-12-07");
    }

    #[test]
    fn history_scope_is_global_despite_interface_filter() {
        let data = hours_fixture();
        let filtered = day_list(&hourly_points(&data, Some("eth0")));
        let global = day_list(&hourly_points(&data, None));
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
        );
        assert_eq!(aggregate.apps.get("firefox"), Some(&(100, 50)));
        // « Autre » vient du total toutes interfaces (150/50) moins les apps.
        assert_eq!((aggregate.other_rx, aggregate.other_tx), (50, 0));
        assert_eq!(aggregate.covered, 2);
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
        let months = monthly(&data, None);
        assert_eq!(months.len(), 2);
        assert_eq!((months[0].rx, months[0].tx), (150, 15));
        assert_eq!(months[1].label, "déce");
        let total = buckets_total(&months);
        assert_eq!(total, 385);
        let share = bucket_share(months[1].rx + months[1].tx, total);
        assert!((share - 57.142).abs() < 0.01, "part = {share}");
    }
}
