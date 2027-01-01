//! Interface réseau en Dioxus + Rust.

// Sur Android, la collecte et les actions passent par le module Kotlin ; le
// code de bureau reste compilé pour partager les types et l'interface, mais
// plusieurs de ses fonctions ne sont pas appelées sur mobile.
#![cfg_attr(target_os = "android", allow(dead_code))]

#[cfg(not(target_os = "android"))]
use dioxus::desktop::tao::dpi::LogicalSize;
#[cfg(not(target_os = "android"))]
use dioxus::desktop::{Config, WindowBuilder};
use dioxus::prelude::*;
use std::sync::Arc;
use std::time::Duration;

mod alerts;
#[cfg(target_os = "android")]
mod android;
mod companion;
mod data;
mod devices;
mod icons;
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod logfile;
mod prefs;
mod quota;
mod sharing;
mod ssid;
mod traffic_store;
mod tracking;
use data::{bucket_share, buckets_total, fmt_bytes, fmt_rate, Snapshot};

const CHART_H: f64 = 168.0;
const CYAN: &str = "#29b6f6";
const GREEN: &str = "#b5e61d";
const INK: &str = "#546e7a";
const MUTED: &str = "#90a4ae";
const LIVE_WINDOW_S: f64 = 300.0;
const LIVE_W: f64 = 540.0;
const LIVE_H: f64 = 204.0;

/// Point du graphe en direct, gardé par l'interface (5 dernières minutes).
#[derive(Clone, PartialEq)]
struct LiveSample {
    epoch: f64,
    rx_bps: f64,
    tx_bps: f64,
}

fn now_epoch() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|age| age.as_secs_f64())
        .unwrap_or(0.0)
}

fn main() {
    #[cfg(target_os = "android")]
    {
        logfile::init();
        logfile::info("main", "démarrage Android");
        dioxus::LaunchBuilder::new().launch(App);
    }

    #[cfg(not(target_os = "android"))]
    {
        let mut window = WindowBuilder::new()
            .with_title("Network Monitor")
            .with_inner_size(LogicalSize::new(560.0, 920.0))
            .with_min_inner_size(LogicalSize::new(480.0, 640.0));
        if prefs::fullscreen_on_start() {
            window = window.with_fullscreen(Some(dioxus::desktop::tao::window::Fullscreen::Borderless(None)));
        }
        dioxus::LaunchBuilder::new()
            .with_cfg(Config::new().with_menu(None).with_window(window))
            .launch(App);
    }
}

fn split_amount(text: &str) -> (String, String) {
    match text.rsplit_once(' ') {
        Some((value, unit)) => (value.to_string(), unit.to_string()),
        None => (text.to_string(), String::new()),
    }
}

fn avatar_color(name: &str) -> &'static str {
    const PALETTE: [&str; 8] = [
        "#78909c", "#ef5350", "#42a5f5", "#26a69a", "#ab47bc", "#ffa726", "#5c6bc0", "#8d6e63",
    ];
    let hash: u32 = name.bytes().fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
    PALETTE[(hash as usize) % PALETTE.len()]
}

fn monogram(name: &str) -> String {
    name.chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string())
}

fn time_label(label: &str) -> String {
    if let Some(hour) = label.strip_suffix('h') {
        if let Ok(value) = hour.parse::<u32>() {
            return format!("{value:02}:00");
        }
    }
    label.to_string()
}

/// Échelle des barres : la plus grosse application ou « Autre ».
fn scale_for(apps: &[data::AppUse], other: u64) -> u64 {
    apps.iter()
        .map(|app| app.rx + app.tx)
        .max()
        .unwrap_or(0)
        .max(other)
        .max(1)
}

fn attach_live_rates(
    mut apps: Vec<data::AppUse>,
    live: &data::LiveRate,
    network: Option<&str>,
) -> Vec<data::AppUse> {
    let fresh = live.error.is_empty()
        && live.apps_available
        && live.age_s.is_some_and(|age| age <= 8);
    if !fresh {
        return apps;
    }
    for app in &mut apps {
        app.live_bps = Some(
            live.apps
                .iter()
                .filter(|rate| {
                    rate.name == app.name
                        && network.is_none_or(|selected| rate.network == selected)
                })
                .map(|rate| rate.rx_bps + rate.tx_bps)
                .sum(),
        );
    }
    apps
}

/// État d'un appareil (table de voisinage du noyau) en français.
fn device_state_label(state: &str) -> &str {
    match state {
        "REACHABLE" | "UP" => "présent",
        "STALE" | "DELAY" => "vu récemment",
        "PROBE" | "PERMANENT" => "en cours",
        "FAILED" | "INCOMPLETE" => "absent",
        "" => "inconnu",
        other => other,
    }
}

/// État d'une interface (`ip -o link`) en français.
fn link_state_label(state: &str) -> &str {
    match state {
        "UP" => "activée",
        "DOWN" => "désactivée",
        "UNKNOWN" => "inconnue",
        "DORMANT" => "en veille",
        "LOWERLAYERDOWN" => "lien coupé",
        "NOTPRESENT" => "absente",
        "" => "inconnue",
        other => other,
    }
}

/// Icône d'aide « i » : le texte détaillé n'apparaît qu'au survol.
#[component]
fn Info(tip: String) -> Element {
    rsx! {
        span { class: "info", role: "img", aria_label: "Aide", "title": "{tip}", "i" }
    }
}

/// Ligne d'application, réutilisée par l'aperçu et par la page Applications.
#[component]
fn AppList(
    apps: Vec<data::AppUse>,
    top: u64,
    empty: String,
    on_open: EventHandler<String>,
) -> Element {
    rsx! {
        if apps.is_empty() {
            div { class: "empty", "{empty}" }
        }
        for app in apps.iter() {
            {
                let energy = app.rx + app.tx;
                let share = (energy as f64 / top as f64).clamp(0.04, 1.0);
                let tx_part = if energy > 0 { app.tx as f64 / energy as f64 } else { 0.0 };
                let track_tip = format!(
                    "{:.0} % envoyé, {:.0} % reçu",
                    tx_part * 100.0,
                    (1.0 - tx_part) * 100.0
                );
                let rate_tip = app
                    .live_bps
                    .map(|rate| format!(" · débit actuel {}", fmt_rate(rate)))
                    .unwrap_or_default();
                let app_tip = format!(
                    "{} · reçu {} · envoyé {} · {:.0} % du plus gros usage{}",
                    app.name,
                    fmt_bytes(app.rx),
                    fmt_bytes(app.tx),
                    share * 100.0,
                    rate_tip
                );
                let pick = app.name.clone();
                let tip_name = app.name.clone();
                rsx! {
                    // `key` : au réordonnancement (le tri suit le trafic), Dioxus
                    // déplace le nœud au lieu de réécrire ses attributs, icône
                    // `data:` comprise.
                    div { key: "{app.name}", class: "approw", "title": "{app_tip}",
                        onclick: move |_| on_open.call(pick.clone()),
                        if let Some(icon) = app.icon.clone() {
                            div { class: "avatar icon",
                                img { class: "appicon", src: "{icon}", alt: "{tip_name}", "title": "{tip_name}" }
                            }
                        } else {
                            div { class: "avatar", style: "background: {avatar_color(&app.name)}", "{monogram(&app.name)}" }
                        }
                        div { class: "appmain",
                            div { class: "appline",
                                span { class: "appname", "title": "{app.name}", "{app.name}" }
                                div { class: "appmetrics",
                                    span { class: "appval",
                                        "title": "Reçu {fmt_bytes(app.rx)} · envoyé {fmt_bytes(app.tx)}",
                                        "{fmt_bytes(energy)}"
                                    }
                                    if let Some(rate) = app.live_bps {
                                        span { class: "apprate", "title": "Débit actuel reçu + envoyé", "{fmt_rate(rate)}" }
                                    }
                                }
                            }
                            div { class: "track", "title": "{track_tip}",
                                div { class: "fill", style: "width: {share * 100.0:.1}%",
                                    div { class: "fillrx", style: "width: {(1.0 - tx_part) * 100.0:.1}%" }
                                    div { class: "filltx", style: "width: {tx_part * 100.0:.1}%" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Ligne « Autre » : trafic du jour que le helper n'attribue à aucune application.
#[component]
fn OtherRow(other_rx: u64, other_tx: u64, top: u64, since: String) -> Element {
    let energy = other_rx + other_tx;
    if energy == 0 {
        return rsx! {};
    }
    let share = (energy as f64 / top.max(1) as f64).clamp(0.04, 1.0);
    let tx_part = other_tx as f64 / energy as f64;
    let scope = if since.is_empty() { "aujourd'hui".to_string() } else { since.clone() };
    let tip = format!(
        "Trafic non attribué ({scope}) : total vnstat, toutes interfaces, moins le trafic des applications. Système, noyau et processus trop courts."
    );
    let track_tip = format!(
        "{:.0} % envoyé, {:.0} % reçu",
        tx_part * 100.0,
        (1.0 - tx_part) * 100.0
    );
    rsx! {
        div { class: "approw static", "title": "{tip}",
            div { class: "avatar", style: "background: #90a4ae", "A" }
            div { class: "appmain",
                div { class: "appline",
                    span { class: "appname", "Autre" }
                    span { class: "appval",
                        "title": "Reçu {fmt_bytes(other_rx)} · envoyé {fmt_bytes(other_tx)}",
                        "{fmt_bytes(energy)}"
                    }
                }
                div { class: "track", "title": "{track_tip}",
                    div { class: "fill", style: "width: {share * 100.0:.1}%",
                        div { class: "fillrx", style: "width: {(1.0 - tx_part) * 100.0:.1}%" }
                        div { class: "filltx", style: "width: {tx_part * 100.0:.1}%" }
                    }
                }
            }
        }
    }
}

/// Barre du bas : cinq destinations, un seul onglet actif.
#[component]
fn Nav(tab: String, alerts: usize, alert_tip: String, onpick: EventHandler<String>) -> Element {
    let cls = |key: &str| if tab == key { "nav on" } else { "nav" };
    rsx! {
        div { class: "bottomnav",
            button { class: cls("apercu"),
                "title": "Vue d'ensemble : graphique, chiffres et applications",
                onclick: move |_| onpick.call("apercu".to_string()),
                svg { view_box: "0 0 24 24", width: "24", height: "24", fill: "none",
                    stroke: "currentColor", stroke_width: "1.9", stroke_linecap: "round",
                    path { d: "M20 12a8 8 0 1 1-2.3-5.6" }
                    polyline { points: "20,3 20,8 15,8" }
                }
                span { class: "navlabel", "Aperçu" }
            }
            button { class: cls("applications"),
                "title": "Applications : liste complète et détail",
                onclick: move |_| onpick.call("applications".to_string()),
                svg { view_box: "0 0 24 24", width: "24", height: "24", fill: "none",
                    stroke: "currentColor", stroke_width: "1.9", stroke_linecap: "round",
                    line { x1: "4", y1: "7", x2: "20", y2: "7" }
                    line { x1: "4", y1: "12", x2: "20", y2: "12" }
                    line { x1: "4", y1: "17", x2: "20", y2: "17" }
                }
                span { class: "navlabel", "Applications" }
            }
            button { class: cls("appareils"),
                "title": "Appareils du réseau local",
                onclick: move |_| onpick.call("appareils".to_string()),
                svg { view_box: "0 0 24 24", width: "24", height: "24", fill: "none",
                    stroke: "currentColor", stroke_width: "1.7", stroke_linecap: "round",
                    rect { x: "3", y: "5", width: "18", height: "12", rx: "2" }
                    line { x1: "8", y1: "21", x2: "16", y2: "21" }
                    line { x1: "12", y1: "17", x2: "12", y2: "21" }
                }
                span { class: "navlabel", "Appareils" }
            }
            button { class: cls("historique"),
                "title": "Historique par jour et par mois",
                onclick: move |_| onpick.call("historique".to_string()),
                svg { view_box: "0 0 24 24", width: "24", height: "24", fill: "none",
                    stroke: "currentColor", stroke_width: "1.7", stroke_linecap: "round",
                    circle { cx: "12", cy: "13", r: "8" }
                    polyline { points: "12,9 12,13 15,15" }
                    line { x1: "9", y1: "2.5", x2: "15", y2: "2.5" }
                }
                span { class: "navlabel", "Historique" }
            }
            button { class: cls("alertes"),
                "title": "{alert_tip}",
                onclick: move |_| onpick.call("alertes".to_string()),
                svg { view_box: "0 0 24 24", width: "24", height: "24", fill: "none",
                    stroke: "currentColor", stroke_width: "1.7", stroke_linecap: "round",
                    path { d: "M18 8a6 6 0 1 0-12 0c0 7-3 9-3 9h18s-3-2-3-9" }
                    path { d: "M13.7 21a2 2 0 0 1-3.4 0" }
                }
                if alerts > 0 {
                    span { class: "dot" }
                }
                span { class: "navlabel", "Alertes" }
            }
        }
    }
}

/// Cible d'ouverture au démarrage (bureau) : `NETWORK_MONITOR_OPEN=quota`.
fn initial_open_target() -> String {
    std::env::var("NETWORK_MONITOR_OPEN").unwrap_or_default()
}

/// Cible d'ouverture transmise par une notification (Android).
fn take_open_target() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        crate::android::take_open_target()
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

/// Publie une valeur dans un signal sans réveiller les abonnés si elle n'a pas
/// changé.
///
/// `Signal::set` marque le composant sale sans comparer : réécrire les dix
/// signaux d'état du compagnon toutes les 600 ms provoquait 1,7 rendu/s même à
/// l'arrêt, et chaque rendu reconstruit toute la page.
fn publish<T: PartialEq + 'static>(signal: &mut Signal<T>, value: T) {
    if *signal.peek() != value {
        signal.set(value);
    }
}

/// État lisible des débits en direct, partagé par la pastille et la carte.
struct LiveState {
    ok: bool,
    text: String,
    tip: String,
}

impl LiveState {
    fn of(live: &data::LiveRate) -> Self {
        let stale = live.age_s.map(|age| age > 8).unwrap_or(true);
        let text = if !live.error.is_empty() {
            "Direct indisponible".to_string()
        } else if stale {
            "Débit périmé".to_string()
        } else {
            fmt_rate(live.rx_bps + live.tx_bps)
        };
        let tip = if !live.error.is_empty() {
            live.error.clone()
        } else {
            match live.age_s {
                Some(age) if age <= 8 => {
                    format!("Débit mesuré à {} · il y a {age} s", live.measured)
                }
                Some(age) => format!(
                    "Débit périmé : dernière mesure il y a {age} s (démon network-monitor-alertd muet)"
                ),
                None => "Aucune heure de mesure dans live-rate.json".to_string(),
            }
        };
        Self { ok: live.error.is_empty() && !stale, text, tip }
    }
}

#[derive(Props, Clone, PartialEq)]
struct LivePillProps {
    live: Signal<data::LiveRate>,
    chart: Signal<bool>,
    selected_bin: Signal<Option<usize>>,
}

/// Pastille « Direct » de l'en-tête : elle seule suit les débits en direct.
#[component]
fn LivePill(props: LivePillProps) -> Element {
    let live = props.live;
    let mut chart = props.chart;
    let mut selected_bin = props.selected_bin;
    let state = LiveState::of(&live());
    let on = chart();
    let button_tip = if on {
        "Revenir au graphique par tranches de 2 h".to_string()
    } else {
        format!("{} · afficher le trafic en direct (5 dernières minutes)", state.tip)
    };
    rsx! {
        button { class: if on { "pill live on" } else if state.ok { "pill live" } else { "pill live stale" },
            aria_label: "Activité", "title": "{button_tip}",
            onclick: move |_| {
                let next = !*chart.peek();
                chart.set(next);
                if next {
                    selected_bin.set(None);
                }
            },
            span { class: if state.ok { "livedot" } else { "livedot off" } }
            span { class: "livelabel", "{state.text}" }
        }
    }
}

#[derive(Props, Clone, PartialEq)]
struct LiveStatProps {
    live: Signal<data::LiveRate>,
}

/// Carte « Temps réel » de l'aperçu : même état, autre habillage.
#[component]
fn LiveStat(props: LiveStatProps) -> Element {
    let live = props.live;
    let state = LiveState::of(&live());
    rsx! {
        div { class: if state.ok { "stat liveok" } else { "stat livestale" }, "title": "{state.tip}",
            svg { view_box: "0 0 24 24", width: "14", height: "14", fill: "none",
                stroke: "currentColor", stroke_width: "2", stroke_linecap: "round",
                stroke_linejoin: "round",
                polyline { points: "2,12 6,12 9,5 13,19 16,10 18,12 22,12" }
            }
            div { class: "val", "{state.text}" }
            span { class: "statlabel", "Temps réel" }
        }
    }
}

/// Géométrie du graphe en direct : fenêtre glissante, échelle et chemins SVG.
struct LivePlot {
    points: Vec<LiveSample>,
    start: f64,
    max: f64,
}

impl LivePlot {
    /// Garde les mesures de la fenêtre, dans l'ordre, et fixe le pic.
    fn new(samples: Vec<LiveSample>, start: f64) -> Self {
        let mut points: Vec<LiveSample> =
            samples.into_iter().filter(|item| item.epoch >= start).collect();
        points.sort_by(|a, b| {
            a.epoch.partial_cmp(&b.epoch).unwrap_or(std::cmp::Ordering::Equal)
        });
        let max = points
            .iter()
            .map(|item| item.rx_bps.max(item.tx_bps))
            .fold(0.0_f64, f64::max)
            .max(1.0);
        Self { points, start, max }
    }

    fn x(&self, epoch: f64) -> f64 {
        4.0 + ((epoch - self.start) / LIVE_WINDOW_S).clamp(0.0, 1.0) * (LIVE_W - 8.0)
    }

    fn y(&self, value: f64) -> f64 {
        4.0 + (1.0 - (value / self.max).clamp(0.0, 1.0)) * (LIVE_H - 8.0)
    }

    fn path(&self, pick: fn(&LiveSample) -> f64) -> String {
        self.points
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let command = if index == 0 { "M" } else { "L" };
                format!("{command} {:.1} {:.1}", self.x(item.epoch), self.y(pick(item)))
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Props, Clone, PartialEq)]
struct LiveChartProps {
    samples: Signal<Vec<LiveSample>>,
    /// Débits en direct : le graphe suit leur publication.
    live: Signal<data::LiveRate>,
    show_rx: bool,
    show_tx: bool,
}

/// Graphe du trafic en direct.
///
/// Composant à part : les échantillons arrivent toutes les deux secondes, et
/// les lire depuis `App` reconstruisait toute la page à ce rythme.
#[component]
fn LiveChart(props: LiveChartProps) -> Element {
    let samples = props.samples;
    let live = props.live;
    let current = live();
    let plot = LivePlot::new(samples(), now_epoch() - LIVE_WINDOW_S);
    let stale = current.age_s.map(|age| age > 8).unwrap_or(true);
    let note = if !current.error.is_empty() {
        format!("Débits indisponibles : {}", current.error)
    } else if stale {
        format!(
            "Débit périmé : dernière mesure à {} il y a {} s (démon network-monitor-alertd muet).",
            current.measured,
            current.age_s.unwrap_or(0)
        )
    } else if plot.points.len() < 2 {
        "En attente de mesures…".to_string()
    } else {
        format!(
            "Mesuré à {} · il y a {} s · compteurs /proc/net/dev, boucle locale exclue",
            current.measured,
            current.age_s.unwrap_or(0)
        )
    };

    if current.error.is_empty() && !stale && plot.points.len() >= 2 {
        let y_max = plot.y(plot.max);
        let y_mid = plot.y(plot.max / 2.0);
        let y_zero = plot.y(0.0);
        let rx_path = plot.path(|item| item.rx_bps);
        let tx_path = plot.path(|item| item.tx_bps);
        let latest = plot.points.last().cloned();
        let peak = plot.max;
        return rsx! {
            div { class: "livebox",
                div { class: "livehead",
                    if let Some(last) = latest {
                        span { class: "rx", "↓ {fmt_rate(last.rx_bps)}" }
                        span { class: "tx", "↑ {fmt_rate(last.tx_bps)}" }
                    }
                    span { class: "livepeak", "pic {fmt_rate(peak)}" }
                }
                svg { view_box: "0 0 540 204", class: "liveplot",
                    line { x1: "4", y1: "{y_max:.1}", x2: "536", y2: "{y_max:.1}",
                        stroke: "#e3eff6", stroke_width: "1" }
                    line { x1: "4", y1: "{y_mid:.1}", x2: "536", y2: "{y_mid:.1}",
                        stroke: "#e3eff6", stroke_width: "1" }
                    line { x1: "4", y1: "{y_zero:.1}", x2: "536", y2: "{y_zero:.1}",
                        stroke: "#dceef7", stroke_width: "1" }
                    if props.show_rx {
                        path { d: "{rx_path}", fill: "none", stroke: CYAN,
                            stroke_width: "2.2", stroke_linejoin: "round", stroke_linecap: "round" }
                    }
                    if props.show_tx {
                        path { d: "{tx_path}", fill: "none", stroke: GREEN,
                            stroke_width: "2.2", stroke_linejoin: "round", stroke_linecap: "round" }
                    }
                }
                div { class: "livehint livefoot", "{note}" }
            }
        };
    }

    rsx! {
        div { class: "liveempty", "{note}" }
    }
}

/// Anneau du volume : part reçue, longueurs d'arc et valeur centrale.
struct RingGeometry {
    value: String,
    unit: String,
    cyan_len: f64,
    green_len: f64,
    circumference: f64,
    rx_share: f64,
}

fn ring_geometry(total: u64, shown_rx: u64, vnstat_missing: bool) -> RingGeometry {
    let circumference = 2.0 * std::f64::consts::PI * 52.0;
    let rx_share = if total > 0 { shown_rx as f64 / total as f64 } else { 0.0 };
    // vnstat indisponible : afficher « — » plutôt qu'un zéro trompeur.
    let (value, unit) = if vnstat_missing {
        ("—".to_string(), String::new())
    } else {
        split_amount(&fmt_bytes(total))
    };
    RingGeometry {
        value,
        unit,
        cyan_len: circumference * rx_share,
        green_len: circumference * (1.0 - rx_share),
        circumference,
        rx_share,
    }
}

/// Rangée de chiffres de l'aperçu : téléchargé, envoyé, volume, partage, direct.
#[component]
fn StatsRow(
    scope_label: String,
    vnstat_missing: bool,
    shown_rx: u64,
    shown_tx: u64,
    total: u64,
    sharing_tip: String,
    sharing_text: String,
    live: Signal<data::LiveRate>,
) -> Element {
    let ring = ring_geometry(total, shown_rx, vnstat_missing);
    let ring_title = format!(
        "Volume sur {scope_label} — reçu {} ({:.0} %), envoyé {} ({:.0} %)",
        fmt_bytes(shown_rx),
        ring.rx_share * 100.0,
        fmt_bytes(shown_tx),
        (1.0 - ring.rx_share) * 100.0
    );
    rsx! {
        div { class: "statsrow",
            div { class: "stat", "title": "Téléchargé sur {scope_label}",
                svg { view_box: "0 0 24 24", width: "14", height: "14", fill: "none",
                    stroke: CYAN, stroke_width: "2", stroke_linecap: "round",
                    line { x1: "12", y1: "4", x2: "12", y2: "20" }
                    polyline { points: "6,14 12,20 18,14" }
                }
                div { class: "val",
                    if vnstat_missing { "—" } else { "{fmt_bytes(shown_rx)}" }
                }
                span { class: "statlabel", "Téléch." }
            }
            div { class: "stat", "title": "Envoyé sur {scope_label}",
                svg { view_box: "0 0 24 24", width: "14", height: "14", fill: "none",
                    stroke: GREEN, stroke_width: "2.2", stroke_linecap: "round",
                    line { x1: "12", y1: "20", x2: "12", y2: "4" }
                    polyline { points: "6,10 12,4 18,10" }
                }
                div { class: "val",
                    if vnstat_missing { "—" } else { "{fmt_bytes(shown_tx)}" }
                }
                span { class: "statlabel", "Envoyé" }
            }
            div { class: "stat ringcell", "title": "{ring_title}",
                svg { view_box: "0 0 120 120", class: "ring", "title": "{ring_title}", width: "64", height: "64",
                    circle { cx: "60", cy: "60", r: "52", fill: "none", stroke: "#dceef7",
                        stroke_width: "9" }
                    circle { cx: "60", cy: "60", r: "52", fill: "none", stroke: CYAN,
                        stroke_width: "9", stroke_linecap: "butt",
                        transform: "rotate(-90 60 60)",
                        stroke_dasharray: "{ring.cyan_len:.1} {ring.circumference:.1}",
                        stroke_dashoffset: "0" }
                    circle { cx: "60", cy: "60", r: "52", fill: "none", stroke: GREEN,
                        stroke_width: "9", stroke_linecap: "butt",
                        transform: "rotate(-90 60 60)",
                        stroke_dasharray: "{ring.green_len:.1} {ring.circumference:.1}",
                        stroke_dashoffset: "-{ring.cyan_len:.1}" }
                    text { x: "60", y: "58", text_anchor: "middle", fill: INK,
                        font_size: "27", font_weight: "600", "{ring.value}" }
                    text { x: "60", y: "75", text_anchor: "middle", fill: MUTED,
                        font_size: "14", "{ring.unit}" }
                }
                span { class: "statlabel", "Volume" }
            }
            div { class: "stat", "title": "{sharing_tip}",
                svg { view_box: "0 0 24 24", width: "14", height: "14", fill: "none",
                    stroke: MUTED, stroke_width: "1.9", stroke_linecap: "round",
                    stroke_linejoin: "round",
                    path { d: "M5 12.5a10 10 0 0 1 14 0" }
                    path { d: "M8.5 15.5a5.5 5.5 0 0 1 7 0" }
                    circle { cx: "12", cy: "18.5", r: "1.2", fill: MUTED, stroke: "none" }
                }
                div { class: "val", "{sharing_text}" }
                span { class: "statlabel", "Partage Wi-Fi" }
            }
            LiveStat { live: live }
        }
    }
}

#[component]
fn App() -> Element {
    use_hook(|| logfile::info("ui", "App monté"));
    let handle = use_hook(data::spawn);
    let view = handle.view.clone();
    let mut snap = use_signal(|| Arc::new(Snapshot::default()));
    let mut live = use_signal(data::LiveRate::default);
    let mut period_menu = use_signal(|| false);
    let mut iface_menu = use_signal(|| false);
    let mut search_open = use_signal(|| false);
    let mut query = use_signal(String::new);
    let mut show_rx = use_signal(|| true);
    let mut show_tx = use_signal(|| true);
    // Onglet et tranche de départ, pour ouvrir directement une page précise
    // (captures de vérification) : NETWORK_MONITOR_TAB / NETWORK_MONITOR_SLICE.
    let initial_bin = std::env::var("NETWORK_MONITOR_SLICE")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value < 12);
    let mut selected_bin = use_signal(|| initial_bin);
    let mut open_app = use_signal(|| None::<String>);
    let mut tab = use_signal(|| {
        std::env::var("NETWORK_MONITOR_TAB").unwrap_or_else(|_| "apercu".to_string())
    });
    let live_chart = use_signal(|| false);
    let mut fullscreen_start = use_signal(prefs::fullscreen_on_start);
    let mut display_msg = use_signal(String::new);
    let live_samples = use_signal(Vec::<LiveSample>::new);
    let mut devices_query = use_signal(String::new);
    let mut devices_msg = use_signal(String::new);
    let mut devices_busy = use_signal(|| false);
    let mut devices_ok = use_signal(|| true);
    let mut alert_form = use_signal(|| alerts::read_settings().unwrap_or_default());
    let mut alert_msg = use_signal(String::new);
    let mut alert_busy = use_signal(|| false);
    let mut alert_ok = use_signal(|| true);
    // Page « Applis suivies » : brouillon des exclusions et recherche.
    let mut tracked_open = use_signal(|| false);
    let mut tracked_search = use_signal(String::new);
    let mut tracked_draft = use_signal(Vec::<String>::new);
    let mut tracked_msg = use_signal(String::new);
    let mut tracked_busy = use_signal(|| false);
    let mut tracked_ok = use_signal(|| true);
    // Page « Volume de données » : formulaire du quota.
    let mut quota_open = use_signal(|| false);
    let mut pending_quota_open = use_signal(|| initial_open_target().trim() == "quota");
    let mut quota_form = use_signal(quota::Settings::default);
    let mut quota_unit = use_signal(|| "Go".to_string());
    let mut quota_msg = use_signal(String::new);
    let mut quota_busy = use_signal(|| false);
    let mut quota_ok = use_signal(|| true);
    // Autorisations Android : état occupé et compte rendu de l'action.
    let mut perm_busy = use_signal(|| false);
    let mut perm_msg = use_signal(String::new);
    let mut perm_ok = use_signal(|| true);
    // Page « Trafic par Wi-Fi » : période affichée (day, week, month).
    let mut ssid_open = use_signal(|| false);
    let mut ssid_period = use_signal(|| "day".to_string());
    let view_bin = view.clone();

    // Une seule source de vérité : le signal `selected_bin` pilote la vue.
    use_effect(move || {
        view_bin.lock().unwrap().selected_bin = selected_bin();
        data::refresh_now();
    });
    // L'onglet visible est transmis au collecteur pour ne lire que le utile.
    let view_page = view.clone();
    use_effect(move || {
        view_page.lock().unwrap().page = tab();
        data::refresh_now();
    });
    // Ouvre la page Volume sur demande (variable d'environnement ou notification).
    let quota_snap = snap;
    use_effect(move || {
        if !pending_quota_open() {
            return;
        }
        let current = quota_snap();
        if current.ifaces.is_empty()
            && current.data_problem.is_empty()
            && current.quota.period.is_empty()
        {
            return;
        }
        quota_form.set(quota::Settings::from_quota(&current.quota));
        quota_unit.set("Go".to_string());
        quota_msg.set(String::new());
        quota_open.set(true);
        pending_quota_open.set(false);
    });

    // Le fil de collecte publie chaque snapshot : on attend la publication
    // plutôt que de relire et comparer tout le snapshot toutes les 2 s.
    use_future(move || {
        let mut snapshots = handle.snapshots.clone();
        async move {
            loop {
                let current = snapshots.borrow_and_update().clone();
                if !Arc::ptr_eq(&snap.peek(), &current) {
                    snap.set(current);
                }
                if snapshots.changed().await.is_err() {
                    break;
                }
            }
        }
    });

    // Les débits en direct ont leur propre canal : la pastille, la carte et le
    // graphe les lisent, le reste de la page ne bouge pas.
    use_future(move || {
        let mut channel = handle.live.clone();
        async move {
            loop {
                publish(&mut live, channel.borrow_and_update().clone());
                if channel.changed().await.is_err() {
                    break;
                }
            }
        }
    });

    // Demande d'ouverture venue d'Android (intent) ou d'un lien.
    use_future(move || async move {
        loop {
            if let Some(target) = take_open_target() {
                if target == "quota" {
                    pending_quota_open.set(true);
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });

    // Échantillons du débit en direct pour le graphe des 5 dernières minutes.
    let live_src = live;
    let mut live_sink = live_samples;
    use_future(move || async move {
        loop {
            let live = live_src.peek().clone();
            let fresh = live.error.is_empty()
                && live.epoch > 0.0
                && live.age_s.map(|age| age <= 8).unwrap_or(false);
            if fresh {
                let mut list = live_sink.peek().clone();
                if list.last().map(|item| item.epoch) != Some(live.epoch) {
                    list.push(LiveSample {
                        epoch: live.epoch,
                        rx_bps: live.rx_bps,
                        tx_bps: live.tx_bps,
                    });
                    let cutoff = live.epoch - LIVE_WINDOW_S;
                    list.retain(|item| item.epoch >= cutoff);
                    live_sink.set(list);
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });

    // Suit l'action du compagnon en cours et range son compte rendu.
    use_future(move || async move {
        loop {
            match companion::running_label() {
                Some(running) => {
                    publish(&mut devices_busy, running.tag == "devices");
                    publish(&mut alert_busy, running.tag == "alerts");
                    publish(&mut tracked_busy, running.tag == "tracking");
                    publish(&mut quota_busy, running.tag == "quota");
                    publish(
                        &mut perm_busy,
                        running.tag == "permissions" || running.tag == "usage",
                    );
                    if running.tag == "devices" {
                        publish(&mut devices_msg, running.label);
                    } else if running.tag == "alerts" {
                        publish(&mut alert_msg, running.label);
                    } else if running.tag == "tracking" {
                        publish(&mut tracked_msg, running.label);
                    } else if running.tag == "quota" {
                        publish(&mut quota_msg, running.label);
                    } else if running.tag == "permissions" || running.tag == "usage" {
                        publish(&mut perm_msg, running.label);
                    }
                }
                None => {
                    publish(&mut devices_busy, false);
                    publish(&mut alert_busy, false);
                    publish(&mut tracked_busy, false);
                    publish(&mut quota_busy, false);
                    publish(&mut perm_busy, false);
                }
            }
            if let Some(report) = companion::take_report() {
                if report.tag == "devices" {
                    publish(&mut devices_ok, report.ok);
                    publish(&mut devices_msg, report.message);
                } else if report.tag == "alerts" {
                    publish(&mut alert_ok, report.ok);
                    publish(&mut alert_msg, report.message);
                } else if report.tag == "tracking" {
                    publish(&mut tracked_ok, report.ok);
                    publish(&mut tracked_msg, report.message);
                    data::refresh_now();
                } else if report.tag == "quota" {
                    publish(&mut quota_ok, report.ok);
                    publish(&mut quota_msg, report.message);
                    data::refresh_now();
                } else if report.tag == "permissions" || report.tag == "usage" {
                    // Les booléens du compte rendu reflètent l'état avant le
                    // dialogue système : seul le snapshot suivant fait foi.
                    publish(&mut perm_ok, report.ok);
                    publish(&mut perm_msg, report.message);
                    data::refresh_now();
                }
            }
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
    });

    let snapshot = snap();
    let ssid_on = snapshot.ssid_selected;
    let period_days = snapshot.apps_period_days;
    let day_mode = period_days <= 1;
    let week_mode = period_days == 7;
    let month_mode = period_days >= 30;
    let ssid_today_on = ssid_on && day_mode;
    // Tranche de 2 h choisie : uniquement en mode Jour.
    let slice_on = selected_bin().is_some() && day_mode;
    // Échelle des barres : la plus grosse application ou « Autre » de la période.
    let top_app = scale_for(
        &snapshot.apps_period,
        snapshot.apps_period_other_rx + snapshot.apps_period_other_tx,
    );

    let buckets = if ssid_on {
        if week_mode {
            snapshot.ssid_week.clone()
        } else if month_mode {
            snapshot.ssid_month.clone()
        } else {
            snapshot.ssid_today.clone()
        }
    } else if week_mode {
        snapshot.week.clone()
    } else if month_mode {
        snapshot.month_days.clone()
    } else {
        snapshot.bins.clone()
    };
    let ssid_period_label = if day_mode {
        "Aujourd'hui · tranches de 2 h".to_string()
    } else {
        snapshot.apps_period_label.clone()
    };
    let (shown_rx, shown_tx) = if slice_on {
        if ssid_on {
            selected_bin()
                .and_then(|index| buckets.get(index))
                .map(|bucket| (bucket.rx, bucket.tx))
                .unwrap_or_default()
        } else {
            (snapshot.slice_rx, snapshot.slice_tx)
        }
    } else if !ssid_on && !week_mode && !month_mode {
        (snapshot.period_rx, snapshot.period_tx)
    } else {
        (
            buckets.iter().map(|bucket| bucket.rx).sum::<u64>(),
            buckets.iter().map(|bucket| bucket.tx).sum::<u64>(),
        )
    };
    let total = if ssid_on || slice_on || !day_mode {
        shown_rx + shown_tx
    } else {
        snapshot.period_total()
    };
    // Total de la série affichée : part cohérente en jour, semaine ou mois.
    let series_total = buckets_total(&buckets);
    // Une série masquée par la légende ne compte plus dans l'échelle.
    let rx_on = show_rx();
    let tx_on = show_tx();
    let energy_of = |bucket: &data::Bucket| -> u64 {
        (if rx_on { bucket.rx } else { 0 }) + (if tx_on { bucket.tx } else { 0 })
    };
    let max = buckets.iter().map(energy_of).max().unwrap_or(0).max(1);
    let peak = buckets
        .iter()
        .enumerate()
        .max_by_key(|(_, bucket)| energy_of(bucket))
        .map(|(index, _)| index);

    // vnstat indisponible : afficher « — » plutôt qu'un zéro trompeur.
    let vnstat_missing = snapshot.data_problem.contains("vnstat") && !ssid_on;

    let x_labels: Vec<String> = if buckets.is_empty() {
        vec!["—".to_string()]
    } else if day_mode {
        // Jour : douze tranches de 2 h, une étiquette sur deux (00, 04, 08…)
        // pour éviter le débordement sur mobile.
        buckets.iter().step_by(2).map(|bucket| time_label(&bucket.label)).collect()
    } else if !month_mode {
        // Semaine : un libellé par jour.
        buckets.iter().map(|bucket| time_label(&bucket.label)).collect()
    } else {
        // Mois : cinq étiquettes réparties sur la période.
        let last = buckets.len() - 1;
        let mut labels: Vec<String> = Vec::new();
        for index in 0..5 {
            let at = (index * last) / 4;
            let label = time_label(&buckets[at].label);
            if labels.last() != Some(&label) {
                labels.push(label);
            }
        }
        labels
    };

    // Recherche : filtre sur le nom des applications.
    let needle = query().trim().to_lowercase();
    let visible: Vec<data::AppUse> = snapshot
        .apps_period
        .iter()
        .filter(|app| needle.is_empty() || app.name.to_lowercase().contains(&needle))
        .take(if needle.is_empty() { 6 } else { 24 })
        .cloned()
        .collect();
    let visible = attach_live_rates(
        visible,
        &live.peek(),
        ssid_on.then_some(snapshot.ssid_name.as_str()),
    );
    // Liste complète pour la page Applications (période choisie, 24 au plus).
    let all_apps: Vec<data::AppUse> = snapshot
        .apps_period
        .iter()
        .filter(|app| needle.is_empty() || app.name.to_lowercase().contains(&needle))
        .take(24)
        .cloned()
        .collect();

    let scope_label = if ssid_on && slice_on {
        let start = selected_bin().unwrap_or(0) * 2;
        format!(
            "SSID « {} » · tranche {start:02}:00 → {:02}:00",
            snapshot.ssid_name,
            (start + 2) % 24
        )
    } else if ssid_on {
        format!("SSID « {} » · {ssid_period_label}", snapshot.ssid_name)
    } else if month_mode {
        "mois en cours".to_string()
    } else if week_mode {
        "semaine en cours".to_string()
    } else if slice_on {
        format!(
            "tranche {} · {} h mesurées sur 2",
            selected_bin().map(|bin| format!("{:02}:00 → {:02}:00", bin * 2, (bin * 2 + 2) % 24)).unwrap_or_default(),
            snapshot.slice_cover_hours
        )
    } else {
        "jour affiché".to_string()
    };

    let search_class = if search_open() { "iconbtn on" } else { "iconbtn" };

    // Partage Wi-Fi : volume du jour, purement informatif (hors quota).
    let sharing = &snapshot.sharing;
    let sharing_text = if !sharing.error.is_empty() {
        "—".to_string()
    } else {
        fmt_bytes(sharing.today_total)
    };
    let sharing_tip = if !sharing.error.is_empty() {
        format!("Partage Wi-Fi indisponible : {}", sharing.error)
    } else if sharing.is_active() {
        format!(
            "Partage Wi-Fi actif sur {} — aujourd'hui reçu {}, envoyé {} (total {}, hors quota)",
            sharing.interface,
            fmt_bytes(sharing.today_rx),
            fmt_bytes(sharing.today_tx),
            fmt_bytes(sharing.today_total)
        )
    } else {
        format!(
            "Partage Wi-Fi inactif — volume du jour {} (hors quota)",
            sharing_text
        )
    };

    let live_chart_on = live_chart();
    // Onglet affiché dans la barre du bas.
    let current_tab = tab();
    let apps_tab = current_tab == "apercu" || current_tab == "applications";
    let wall_state = match snapshot.firewall.state.as_str() {
        "active" => "actif",
        "inactive" => "inactif",
        "failed" => "en échec",
        "activating" => "démarrage",
        "" => "non détecté",
        other => other,
    };
    let wall_active = snapshot.firewall.state == "active";
    let empty_preview = if needle.is_empty() {
        "En attente du trafic par application…".to_string()
    } else {
        "Aucune application ne correspond.".to_string()
    };

    // Liste affichée par la page détail : celle de l'onglet courant.
    let displayed_apps: Vec<data::AppUse> = snapshot.apps_period.clone();
    let displayed_attr = snapshot.apps_period_attr.max(1);
    let displayed_top = scale_for(&displayed_apps, 0);
    let since_note = if day_mode {
        if snapshot.since_label.is_empty() {
            "aujourd'hui".to_string()
        } else {
            format!("depuis {}", snapshot.since_label)
        }
    } else {
        format!("sur {}", snapshot.apps_period_label)
    };
    let detail_scope = snapshot.apps_period_label.clone();

    // Page détail d'une application : rang, parts et volumes du trafic attribué.
    let app_page = open_app().and_then(|name| {
        let rank = displayed_apps.iter().position(|app| app.name == name)?;
        let app = &displayed_apps[rank];
        let energy = app.rx + app.tx;
        let share = energy as f64 / displayed_attr as f64 * 100.0;
        let biggest = energy as f64 / displayed_top as f64 * 100.0;
        Some((
            app.name.clone(),
            app.icon.clone(),
            energy,
            app.rx,
            app.tx,
            format!("{share:.1} %").replace('.', ","),
            rank + 1,
            format!("{biggest:.0} %"),
        ))
    });

    // Détail de la tranche choisie en cliquant une barre.
    let bin_pick: Option<(String, u64, u64, u64, String)> = if day_mode {
        selected_bin().and_then(|index| {
            buckets.get(index).map(|bucket| {
                let start: u32 = bucket.label.trim_end_matches('h').parse().unwrap_or(0);
                let title = if bucket.label.ends_with('h') {
                    format!("Tranche {:02}:00 → {:02}:00", start, (start + 2) % 24)
                } else {
                    bucket.label.clone()
                };
                let energy = bucket.rx + bucket.tx;
                let share = bucket_share(energy, series_total);
                let scope = if ssid_on { "sur la période affichée" } else { "du jour" };
                (title, bucket.rx, bucket.tx, energy, format!("{share:.0} % {scope}"))
            })
        })
    } else {
        None
    };
    let view_prev = view.clone();
    let view_next = view.clone();
    let view_all = view.clone();
    let view_auto = view_all.clone();
    let view_all_ifaces = view_all.clone();
    let iface_display = |name: &str| -> String {
        let base = snapshot
            .iface_labels
            .get(name)
            .cloned()
            .unwrap_or_else(|| name.to_string());
        let collisions = snapshot
            .ifaces
            .iter()
            .filter(|candidate| {
                snapshot
                    .iface_labels
                    .get(*candidate)
                    .cloned()
                    .unwrap_or_else(|| (*candidate).to_string())
                    == base
            })
            .count();
        if collisions > 1 {
            format!("{} ({})", base, name)
        } else {
            base
        }
    };
    let iface_button_label = if ssid_on {
        format!("Wi‑Fi · {}", snapshot.ssid_name)
    } else if !snapshot.iface_selected {
        "Toutes les interfaces".to_string()
    } else {
        iface_display(&snapshot.iface)
    };
    let mode_button_label = if week_mode {
        "Semaine".to_string()
    } else if month_mode {
        "Mois".to_string()
    } else {
        "Aujourd'hui".to_string()
    };
    let datebar_label = if week_mode {
        format!("Semaine en cours · jusqu'au {}", snapshot.date_label)
    } else if month_mode {
        format!("Mois en cours · jusqu'au {}", snapshot.date_label)
    } else {
        snapshot.date_label.clone()
    };
    let ssid_apps_now: Vec<data::AppUse> = if ssid_on {
        let source = if ssid_today_on {
            if slice_on {
                &snapshot.ssid_today_slice_apps
            } else {
                &snapshot.ssid_today_apps
            }
        } else if month_mode {
            &snapshot.ssid_month_apps
        } else {
            &snapshot.ssid_week_apps
        };
        source
            .iter()
            .filter(|app| needle.is_empty() || app.name.to_lowercase().contains(&needle))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let ssid_apps_now = attach_live_rates(
        ssid_apps_now,
        &live.peek(),
        ssid_on.then_some(snapshot.ssid_name.as_str()),
    );
    let ssid_apps_top = scale_for(&ssid_apps_now, 0);
    let ssid_detail_scope = if ssid_today_on && slice_on {
        let start = selected_bin().unwrap_or(0) * 2;
        format!("tranche {start:02}:00 → {:02}:00", (start + 2) % 24)
    } else {
        ssid_period_label.to_string()
    };
    let ssid_apps_empty = if needle.is_empty() {
        "Aucune application mesurée pour ce SSID sur la période.".to_string()
    } else {
        "Aucune application ne correspond.".to_string()
    };
    let can_go_back = snapshot.day_offset < snapshot.max_offset;
    let can_go_next = snapshot.day_offset > 0;

    // Textes d'aide au survol.
    let alert_title = if snapshot.alerts == 0 {
        format!("Aucune alerte le {}", snapshot.date_label)
    } else if snapshot.alerts == 1 {
        format!("1 alerte le {}", snapshot.date_label)
    } else {
        format!("{} alertes le {}", snapshot.alerts, snapshot.date_label)
    };
    // Échelle de la liste de l'onglet Applications (période choisie).
    let top_period = scale_for(
        &snapshot.apps_period,
        snapshot.apps_period_other_rx + snapshot.apps_period_other_tx,
    );
    let period_sub = format!(
        "{} · {} application{}",
        snapshot.apps_period_label,
        snapshot.apps_period_total,
        if snapshot.apps_period_total > 1 { "s" } else { "" }
    );
    let apps_bucket_label = if snapshot.apps_bucket_seconds >= 3600 && snapshot.apps_bucket_seconds % 3600 == 0 {
        format!("{} h", snapshot.apps_bucket_seconds / 3600)
    } else if snapshot.apps_bucket_seconds >= 60 {
        format!("{} min", snapshot.apps_bucket_seconds.div_ceil(60))
    } else if snapshot.apps_bucket_seconds > 0 {
        format!("{} s", snapshot.apps_bucket_seconds)
    } else {
        String::new()
    };
    let period_sub = if snapshot.apps_source == "networkstats" && !apps_bucket_label.is_empty() {
        format!("{period_sub} · granularité {apps_bucket_label} · tranches 2 h interpolées")
    } else {
        period_sub
    };
    let interpolation_note = if snapshot.apps_source == "networkstats" && !apps_bucket_label.is_empty() {
        format!(
            "Heures et tranches de 2 h interpolées depuis les buckets NetworkStats de {}.",
            apps_bucket_label
        )
    } else {
        String::new()
    };
    let apps_empty_text = if snapshot.apps_problem == "permission_denied" {
        "Accès aux données d'utilisation requis pour lister les applications.".to_string()
    } else if snapshot.apps_problem == "refreshing" {
        "Lecture des statistiques par application…".to_string()
    } else if !snapshot.apps_error.is_empty() {
        format!("Applications indisponibles : {}", snapshot.apps_error)
    } else if needle.is_empty() {
        "Aucune application mesurée sur la période.".to_string()
    } else {
        "Aucune application ne correspond.".to_string()
    };

    // Appareils filtrés par la recherche, avec les octets TCP observés du jour.
    let device_needle = devices_query().trim().to_lowercase();
    let device_rows: Vec<(devices::Device, String)> = snapshot
        .devices
        .devices
        .iter()
        .filter(|device| {
            device_needle.is_empty()
                || device.name.to_lowercase().contains(&device_needle)
                || device.ip.contains(&device_needle)
                || device.mac.to_lowercase().contains(&device_needle)
                || device.interface.to_lowercase().contains(&device_needle)
        })
        .map(|device| {
            let observed = snapshot
                .ip_day
                .iter()
                .find(|(ip, _, _)| ip == &device.ip)
                .map(|(_, rx, tx)| {
                    format!("TCP observé aujourd'hui : ↓ {} · ↑ {}", fmt_bytes(*rx), fmt_bytes(*tx))
                })
                .unwrap_or_else(|| "Aucun octet TCP observé aujourd'hui".to_string());
            (device.clone(), observed)
        })
        .collect();
    let devices_updated = snapshot
        .devices
        .updated_at
        .get(11..16)
        .unwrap_or("")
        .to_string();
    let slice_app_bytes: u64 = snapshot
        .slice_apps
        .iter()
        .map(|app| app.rx + app.tx)
        .sum();
    // Cartes « Applis suivies » et « Volume restant » de l'Aperçu.
    let tracking_sub = if !snapshot.tracking.error.is_empty() {
        "Indisponible".to_string()
    } else if snapshot.tracking.hidden > 0 {
        format!(
            "{} suivies · {} masquées",
            snapshot.tracking.tracked, snapshot.tracking.hidden
        )
    } else {
        format!("{} suivies", snapshot.tracking.tracked)
    };
    let quota_state = &snapshot.quota;
    let quota_pct = quota_state.percent();
    let quota_over = quota_state.error.is_empty() && quota_state.over > 0;
    let quota_cls = if quota_over || quota_pct >= 100.0 {
        "over"
    } else if quota_pct >= 80.0 {
        "warn"
    } else {
        ""
    };
    let quota_sub = if !quota_state.error.is_empty() {
        "Indisponible".to_string()
    } else if !quota_state.enabled {
        "Définir un volume".to_string()
    } else if quota_state.over > 0 {
        format!("Dépassé de {}", fmt_bytes(quota_state.over))
    } else {
        format!(
            "{} restants sur {}",
            fmt_bytes(quota_state.remaining),
            fmt_bytes(quota_state.bytes)
        )
    };
    let quota_sub2 = if quota_state.error.is_empty() && quota_state.enabled {
        format!(
            "{} · ≈ {}/jour",
            quota_state.label,
            fmt_bytes(quota_state.daily_allowance)
        )
    } else {
        String::new()
    };
    let tracked_needle = tracked_search().trim().to_lowercase();
    let tracked_now = tracked_draft();
    let tracked_rows: Vec<String> = snapshot
        .tracking
        .apps
        .iter()
        .filter(|app| tracked_needle.is_empty() || app.name.to_lowercase().contains(&tracked_needle))
        .map(|app| app.name.clone())
        .collect();
    let tracked_all: Vec<String> = snapshot.tracking.apps.iter().map(|app| app.name.clone()).collect();
    let tracked_draft_hidden = tracked_now
        .iter()
        .filter(|name| snapshot.tracking.apps.iter().any(|app| &&app.name == name))
        .count();
    let tracked_page_sub = format!(
        "{} suivies · {} masquées sur {}",
        snapshot.tracking.total.saturating_sub(tracked_draft_hidden),
        tracked_draft_hidden,
        snapshot.tracking.total
    );
    let quota_edit = quota_form();
    let quota_unit_now = quota_unit();
    // Trafic par Wi-Fi : carte de l'onglet Appareils et page de détail.
    let wifi = &snapshot.ssid_traffic;
    let wifi_period_key = ssid_period();
    let wifi_period = wifi.period(&wifi_period_key);
    let wifi_top = wifi_period
        .ssids
        .iter()
        .map(|item| item.rx + item.tx)
        .max()
        .unwrap_or(0)
        .max(1);
    let wifi_card_sub = if !wifi.error.is_empty() {
        "Indisponible".to_string()
    } else if wifi.current.ssid.is_empty() {
        if wifi.day.total() > 0 {
            format!("Aucun Wi-Fi observé · aujourd'hui {}", fmt_bytes(wifi.day.total()))
        } else {
            "Aucun Wi-Fi observé".to_string()
        }
    } else {
        format!(
            "SSID « {} » sur {} · aujourd'hui {}",
            wifi.current.ssid,
            wifi.current.interface,
            fmt_bytes(wifi.day.total())
        )
    };
    let snap_for_track = snapshot.clone();
    let snap_for_quota = snapshot.clone();
    let max_day = snapshot
        .days
        .iter()
        .map(|day| day.rx + day.tx)
        .max()
        .unwrap_or(0)
        .max(1);
    let ifaces_text = if snapshot.ifaces.is_empty() {
        "—".to_string()
    } else {
        snapshot.ifaces.join(", ")
    };

    rsx! {
        style { dangerous_inner_html: CSS }
        div { class: "app",

            if let Some((name, icon, energy, rx, tx, share, rank, biggest)) = app_page {
                div { class: "detailpage",
                    div { class: "detailbar",
                        button { class: "arrow", "title": "Retour à la liste des applications",
                            onclick: move |_| open_app.set(None),
                            svg { view_box: "0 0 24 24", width: "20", height: "20", fill: "none",
                                stroke: "currentColor", stroke_width: "1.8", stroke_linecap: "round",
                                polyline { points: "15,5 8,12 15,19" }
                            }
                        }
                        span { class: "detailtitle", "Détail de l'application" }
                    }
                    div { class: "detailhead",
                        if let Some(src) = icon {
                            div { class: "avatar icon",
                                img { class: "appicon big", src: "{src}", alt: "{name}", "title": "{name}" }
                            }
                        } else {
                            div { class: "avatar", style: "background: {avatar_color(&name)}", "{monogram(&name)}" }
                        }
                        div { class: "detailname", "{name}" }
                        div { class: "detaildate", "{detail_scope}" }
                    }
                    div { class: "detailgrid",
                        div { class: "dcell",
                            span { class: "dlabel", "Total" }
                            span { class: "dvalue", "{fmt_bytes(energy)}" }
                        }
                        div { class: "dcell",
                            span { class: "dlabel", "Reçu" }
                            span { class: "dvalue rx", "{fmt_bytes(rx)}" }
                        }
                        div { class: "dcell",
                            span { class: "dlabel", "Envoyé" }
                            span { class: "dvalue tx", "{fmt_bytes(tx)}" }
                        }
                        div { class: "dcell",
                            "title": "Part du trafic attribué aux applications {since_note}",
                            span { class: "dlabel", "Part attribuée" }
                            span { class: "dvalue", "{share}" }
                        }
                        div { class: "dcell",
                            span { class: "dlabel", "Rang" }
                            span { class: "dvalue", "#{rank}" }
                        }
                        div { class: "dcell",
                            span { class: "dlabel", "Du plus gros usage" }
                            span { class: "dvalue", "{biggest}" }
                        }
                    }
                    div { class: "detailnote",
                        Info { tip: format!("Chiffres mesurés en local pour « {detail_scope} ». Le noyau ne donne que l'instant présent : chaque jour mesuré est enregistré dans app-days.json et gardé 30 jours. Le graphique, lui, couvre le jour affiché.") }
                    }
                }
            }

            // Page « Trafic par Wi-Fi » : consommation mesurée par SSID.
            if ssid_open() {
                div { class: "quickpage",
                    div { class: "detailbar",
                        button { class: "arrow", "title": "Retour aux appareils",
                            onclick: move |_| ssid_open.set(false),
                            svg { view_box: "0 0 24 24", width: "20", height: "20", fill: "none",
                                stroke: "currentColor", stroke_width: "1.8", stroke_linecap: "round",
                                polyline { points: "15,5 8,12 15,19" }
                            }
                        }
                        span { class: "detailtitle", "Trafic par Wi-Fi" }
                        Info { tip: "Octets mesurés par le démon et attribués au SSID observé toutes les 10 s. Le trafic des autres interfaces va dans « Hors Wi-Fi ». L'historique vnstat n'est jamais réattribué. Les données commencent à l'activation du suivi.".to_string() }
                    }
                    div { class: "ssidbody",
                        if !wifi.error.is_empty() {
                            div { class: "datanote error", "Trafic par Wi-Fi indisponible : {wifi.error}" }
                        }
                        if !wifi.current.ssid.is_empty() {
                            div { class: "kvgrid",
                                div { class: "kvrow",
                                    span { class: "kk", "Connecté à" }
                                    span { "SSID « {wifi.current.ssid} » sur {wifi.current.interface}" }
                                }
                                if !wifi.current.since.is_empty() {
                                    div { class: "kvrow", span { class: "kk", "Depuis" } span { "{wifi.current.since}" } }
                                }
                                div { class: "kvrow",
                                    span { class: "kk", "Session" }
                                    span { "↓ {fmt_bytes(wifi.current.rx)} · ↑ {fmt_bytes(wifi.current.tx)}" }
                                }
                            }
                        } else {
                            div { class: "ssidline", "Aucun Wi-Fi connecté ou SSID illisible." }
                        }
                        div { class: "secthead", "Consommation" }
                        div { class: "perchips",
                            for (key, label) in [("day", "Aujourd'hui"), ("week", "7 jours"), ("month", "30 jours")] {
                                button { class: if wifi_period_key == key { "chip on" } else { "chip" },
                                    "title": "Afficher {label}",
                                    onclick: move |_| ssid_period.set(key.to_string()),
                                    "{label}"
                                }
                            }
                        }
                        div { class: "kvgrid",
                            div { class: "kvrow",
                                span { class: "kk", "Total {wifi_period.label}" }
                                span { "↓ {fmt_bytes(wifi_period.rx)} · ↑ {fmt_bytes(wifi_period.tx)}" }
                            }
                        }
                        if wifi_period.ssids.is_empty() {
                            div { class: "empty", "Aucun trafic Wi-Fi mesuré pour cette période." }
                        }
                        for item in wifi_period.ssids.iter() {
                            {
                                let energy = item.rx + item.tx;
                                let share = (energy as f64 / wifi_top as f64).clamp(0.04, 1.0);
                                let tx_part = if energy > 0 { item.tx as f64 / energy as f64 } else { 0.0 };
                                let period_total = wifi_period.total();
                                let pct = if period_total > 0 { energy as f64 * 100.0 / period_total as f64 } else { 0.0 };
                                rsx! {
                                    div { class: "ssidrow",
                                        div { class: "ssidmain",
                                            div { class: "appline",
                                                span { class: "appname", "title": "{item.name}", "{item.name}" }
                                                span { class: "appval",
                                                    "title": "Reçu {fmt_bytes(item.rx)} · envoyé {fmt_bytes(item.tx)}",
                                                    "{fmt_bytes(energy)}"
                                                }
                                            }
                                            div { class: "track",
                                                div { class: "fill", style: "width: {share * 100.0:.1}%",
                                                    div { class: "fillrx", style: "width: {(1.0 - tx_part) * 100.0:.1}%" }
                                                    div { class: "filltx", style: "width: {tx_part * 100.0:.1}%" }
                                                }
                                            }
                                            div { class: "ssidsub", "↓ {fmt_bytes(item.rx)} · ↑ {fmt_bytes(item.tx)} · {pct:.0} %" }
                                        }
                                    }
                                }
                            }
                        }
                        div { class: "notice",
                            "Seul le trafic Wi-Fi est attribué à un SSID. Le trafic Ethernet et VPN est classé « Hors Wi-Fi ». Un Wi-Fi sans SSID lisible est classé « SSID masqué ». Les chiffres ne couvrent que la période où le démon tourne."
                        }
                    }
                }
            }

            // Page « Applis suivies » : basculer chaque application entre suivie et masquée.
            if tracked_open() {
                div { class: "quickpage",
                    div { class: "detailbar",
                        button { class: "arrow", "title": "Retour à l'aperçu",
                            onclick: move |_| tracked_open.set(false),
                            svg { view_box: "0 0 24 24", width: "20", height: "20", fill: "none",
                                stroke: "currentColor", stroke_width: "1.8", stroke_linecap: "round",
                                polyline { points: "15,5 8,12 15,19" }
                            }
                        }
                        span { class: "detailtitle", "Applis suivies" }
                        Info { tip: "Une application masquée n'est plus mesurée ni affichée dans les listes, et ne déclenche plus d'alerte « nouvelle application ». Le total général vnstat ne change pas. Les réglages sont validés et écrits par le compagnon ; le démon les applique sans redémarrage.".to_string() }
                    }
                    div { class: "pagehead",
                        span { class: "pagesub", "{tracked_page_sub}" }
                    }
                    div { class: "devcontrols",
                        input {
                            class: "searchinput",
                            r#type: "text",
                            placeholder: "Rechercher une application",
                            "title": "Filtrer la liste des applications connues",
                            value: "{tracked_search()}",
                            oninput: move |event| tracked_search.set(event.value()),
                        }
                        button { class: "chip btn", "title": "Suivre toutes les applications",
                            onclick: move |_| tracked_draft.set(Vec::new()),
                            "Tout suivre"
                        }
                        button { class: "chip btn", "title": "Masquer toutes les applications",
                            onclick: move |_| tracked_draft.set(tracked_all.clone()),
                            "Tout masquer"
                        }
                    }
                    if !tracked_msg().is_empty() {
                        div { class: "msgwrap",
                            div { class: if tracked_busy() { "datanote" } else if tracked_ok() { "datanote info" } else { "datanote error" }, "{tracked_msg}" }
                        }
                    }
                    div { class: "tracklist",
                        if tracked_rows.is_empty() {
                            div { class: "empty", "Aucune application ne correspond." }
                        }
                        for name in tracked_rows.iter() {
                            {
                                let hidden = tracked_now.iter().any(|item| item == name);
                                let name_click = name.clone();
                                rsx! {
                                    div { class: "trackrow",
                                        div { class: "avatar", style: "background: {avatar_color(name)}", "{monogram(name)}" }
                                        span { class: "trackname", "title": "{name}", "{name}" }
                                        button { class: if hidden { "toggle off" } else { "toggle on" },
                                            "title": if hidden { "Suivre cette application" } else { "Masquer cette application" },
                                            onclick: move |_| {
                                                let mut draft = tracked_draft();
                                                if let Some(pos) = draft.iter().position(|item| item == &name_click) {
                                                    draft.remove(pos);
                                                } else {
                                                    draft.push(name_click.clone());
                                                }
                                                tracked_draft.set(draft);
                                            },
                                            if hidden { "Masquée" } else { "Suivie" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "buttonrow",
                        button { class: "btn primary", disabled: tracked_busy(),
                            "title": "Valider et écrire les exclusions dans la configuration",
                            onclick: move |_| {
                                if tracking::start_save(&tracked_draft()) {
                                    tracked_msg.set("Enregistrement des applis suivies…".to_string());
                                } else {
                                    tracked_msg.set("Une action est déjà en cours.".to_string());
                                }
                            },
                            "Enregistrer"
                        }
                    }
                }
            }

            // Page « Volume de données » : quota virtuel sur une période choisie.
            if quota_open() {
                div { class: "quickpage",
                    div { class: "detailbar",
                        button { class: "arrow", "title": "Retour à l'aperçu",
                            onclick: move |_| quota_open.set(false),
                            svg { view_box: "0 0 24 24", width: "20", height: "20", fill: "none",
                                stroke: "currentColor", stroke_width: "1.8", stroke_linecap: "round",
                                polyline { points: "15,5 8,12 15,19" }
                            }
                        }
                        span { class: "detailtitle", "Volume de données" }
                        Info { tip: "Volume virtuel que l'utilisateur s'accorde sur une période. La consommation vient des jours vnstat (toutes interfaces ou une seule). Le calcul se fait côté compagnon dans quota.json.".to_string() }
                    }
                    if quota_state.enabled && quota_state.error.is_empty() {
                        div { class: "qpreview",
                            div { class: "qpct",
                                span { "Consommé : {fmt_bytes(quota_state.consumed)} sur {fmt_bytes(quota_state.bytes)}" }
                                span { "{quota_pct:.0} %" }
                            }
                            div { class: "qbar big",
                                div { class: "qfill {quota_cls}", style: "width: {quota_pct:.1}%" }
                            }
                        }
                    }
                    if !quota_state.error.is_empty() {
                        div { class: "datanote error", "Calcul du volume indisponible : {quota_state.error}" }
                    } else if quota_state.enabled {
                        div { class: "kvgrid",
                            div { class: "kvrow", span { class: "kk", "Restant" } span { "{fmt_bytes(quota_state.remaining)}" } }
                            if quota_state.over > 0 {
                                div { class: "kvrow", span { class: "kk", "Dépassement" } span { "{fmt_bytes(quota_state.over)}" } }
                            }
                            div { class: "kvrow", span { class: "kk", "Période" } span { "{quota_state.label}" } }
                            div { class: "kvrow", span { class: "kk", "Jours restants" } span { "{quota_state.days_left} sur {quota_state.days_total}" } }
                            div { class: "kvrow", span { class: "kk", "Moyenne autorisée" } span { "≈ {fmt_bytes(quota_state.daily_allowance)}/jour" } }
                        }
                    }
                    div { class: "secthead", "Réglages" }
                    div { class: "formgrid",
                        button { class: if quota_edit.enabled { "chip on" } else { "chip" },
                            "title": "Activer ou désactiver le quota",
                            onclick: move |_| {
                                let mut form = quota_form();
                                form.enabled = !form.enabled;
                                quota_form.set(form);
                            },
                            if quota_edit.enabled { "Quota actif : oui" } else { "Quota actif : non" }
                        }
                        label { class: "field",
                            span { "Volume ({quota_unit_now})" }
                            input { class: "forminput", r#type: "number", step: "0.5", min: "0.1",
                                value: "{quota::unit_value(quota_edit.bytes, &quota_unit_now)}",
                                oninput: move |event| {
                                    if let Some(bytes) = quota::bytes_from_value(&event.value(), &quota_unit()) {
                                        let mut form = quota_form();
                                        form.bytes = bytes;
                                        quota_form.set(form);
                                    }
                                },
                            }
                        }
                        div { class: "field",
                            span { "Unité" }
                            div { class: "perchips flush",
                                for unit in ["Go", "Mo"] {
                                    button { class: if quota_unit_now == unit { "chip on" } else { "chip" },
                                        "title": "Afficher le volume en {unit}",
                                        onclick: move |_| quota_unit.set(unit.to_string()),
                                        "{unit}"
                                    }
                                }
                            }
                        }
                    }
                    div { class: "secthead", "Période" }
                    div { class: "perchips",
                        for (key, label) in [("day", "Jour"), ("week", "Semaine"), ("month", "Mois"), ("custom", "Personnalisée")] {
                            {
                                let on = quota_edit.period == key;
                                rsx! {
                                    button { class: if on { "chip on" } else { "chip" },
                                        "title": "Période du quota : {label}",
                                        onclick: move |_| {
                                            let mut form = quota_form();
                                            form.period = key.to_string();
                                            quota_form.set(form);
                                        },
                                        "{label}"
                                    }
                                }
                            }
                        }
                    }
                    if quota_edit.period == "custom" {
                        div { class: "formgrid",
                            label { class: "field",
                                span { "Début" }
                                input { class: "forminput", r#type: "date",
                                    value: "{quota_edit.start}",
                                    oninput: move |event| {
                                        let mut form = quota_form();
                                        form.start = event.value();
                                        quota_form.set(form);
                                    },
                                }
                            }
                            label { class: "field",
                                span { "Fin" }
                                input { class: "forminput", r#type: "date",
                                    value: "{quota_edit.end}",
                                    oninput: move |event| {
                                        let mut form = quota_form();
                                        form.end = event.value();
                                        quota_form.set(form);
                                    },
                                }
                            }
                        }
                    }
                    div { class: "secthead", "Interface comptée" }
                    div { class: "perchips",
                        button { class: if quota_edit.interface.is_empty() { "chip on" } else { "chip" },
                            "title": "Compter toutes les interfaces vnstat",
                            onclick: move |_| {
                                let mut form = quota_form();
                                form.interface = String::new();
                                quota_form.set(form);
                            },
                            "Toutes"
                        }
                        for name in snapshot.ifaces.iter() {
                            {
                                let name = name.clone();
                                let on = quota_edit.interface == name;
                                rsx! {
                                    button { class: if on { "chip on" } else { "chip" },
                                        "title": "Compter seulement {name}",
                                        onclick: move |_| {
                                            let mut form = quota_form();
                                            form.interface = name.clone();
                                            quota_form.set(form);
                                        },
                                        "{name}"
                                    }
                                }
                            }
                        }
                    }
                    if !quota_msg().is_empty() {
                        div { class: "msgwrap",
                            div { class: if quota_busy() { "datanote" } else if quota_ok() { "datanote info" } else { "datanote error" }, "{quota_msg}" }
                        }
                    }
                    div { class: "buttonrow",
                        button { class: "btn primary", disabled: quota_busy(),
                            "title": "Valider, écrire la configuration et recalculer le volume",
                            onclick: move |_| {
                                if quota::start_save(&quota_form()) {
                                    quota_msg.set("Enregistrement du volume…".to_string());
                                } else {
                                    quota_msg.set("Une action est déjà en cours.".to_string());
                                }
                            },
                            "Enregistrer"
                        }
                    }
                    div { class: "notice",
                        "Le volume virtuel est comparé aux jours vnstat de la période choisie. Une période terminée ne compte plus de jours restants ; le reste est plancher à zéro et le dépassement est affiché à part."
                    }
                }
            }

            // En-tête
            div { class: "topbar",
                if apps_tab {
                button { class: "{search_class}", aria_label: "Rechercher",
                    "title": "Rechercher une application",
                    onclick: move |_| {
                        let open = search_open();
                        search_open.set(!open);
                        if open {
                            query.set(String::new());
                        }
                    },
                    svg { view_box: "0 0 24 24", width: "24", height: "24", fill: "none",
                        stroke: "currentColor", stroke_width: "1.8", stroke_linecap: "round",
                        circle { cx: "11", cy: "11", r: "7" }
                        line { x1: "16.5", y1: "16.5", x2: "21", y2: "21" }
                    }
                }
                } else {
                    span { class: "spacer" }
                }
                div { class: "title", "title": "Network Monitor — trafic réseau", "Network Monitor" }
                div { class: "topactions",
                    LivePill { live: live, chart: live_chart, selected_bin: selected_bin }
                    button { class: if current_tab == "reglages" || current_tab == "diagnostics" { "iconbtn on" } else { "iconbtn" },
                        aria_label: "Réglages", "title": "Réglages et diagnostics",
                        onclick: move |_| tab.set("reglages".to_string()),
                        svg { view_box: "0 0 24 24", width: "22", height: "22", fill: "none",
                            stroke: "currentColor", stroke_width: "1.7", stroke_linecap: "round",
                            circle { cx: "12", cy: "12", r: "3.2" }
                            path { d: "M19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.9.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.9 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.9.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.9-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.9V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z" }
                        }
                    }
                }
            }

            if search_open() && apps_tab {
                div { class: "searchbar",
                    input {
                        class: "searchinput",
                        r#type: "text",
                        placeholder: "Rechercher une application",
                        "title": "Filtrer la liste par nom d'application",
                        value: "{query}",
                        autofocus: true,
                        oninput: move |event| query.set(event.value()),
                    }
                    button { class: "clear", aria_label: "Fermer la recherche",
                        "title": "Fermer la recherche",
                        onclick: move |_| {
                            query.set(String::new());
                            search_open.set(false);
                        },
                        "×"
                    }
                }
            }

            if !snapshot.data_problem.is_empty() {
                div { class: "datanote error",
                    "Mesures incomplètes : {snapshot.data_problem}"
                }
            } else if snapshot.data_stale {
                div { class: "datanote",
                    "Donnée réutilisée après un échec, âgée de {snapshot.data_age_s} s."
                }
            }

            if current_tab == "apercu" {
            div { class: "tabpage overviewpage",
            // Sélecteurs
            div { class: "controls",
                div { class: "periodpick",
                    button { class: "select", "title": "Période partagée : aujourd'hui, semaine en cours ou mois en cours", onclick: move |_| {
                        let open = period_menu();
                        period_menu.set(!open);
                    },
                        "{mode_button_label}"
                        svg { view_box: "0 0 24 24", width: "18", height: "18", fill: MUTED,
                            polygon { points: "6,9 18,9 12,16" }
                        }
                    }
                    if period_menu() {
                        div { class: "menu",
                            for (days, label) in [("1", "Aujourd'hui"), ("7", "Semaine"), ("30", "Mois")] {
                                {
                                    let days = days.parse::<i64>().unwrap_or(1);
                                    let label = label.to_string();
                                    let view_pick = view.clone();
                                    rsx! {
                                        button { class: "menuitem", onclick: move |_| {
                                            {
                                                let mut guard = view_pick.lock().unwrap();
                                                guard.apps_period = days;
                                                guard.day_offset = 0;
                                            }
                                            period_menu.set(false);
                                            selected_bin.set(None);
                                            data::refresh_now();
                                        }, "{label}" }
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "ifacepick",
                    button { class: "select", "title": "Interface ou Wi-Fi (SSID) filtré", onclick: move |_| {
                        let open = iface_menu();
                        iface_menu.set(!open);
                    },
                        "{iface_button_label}"
                        svg { view_box: "0 0 24 24", width: "18", height: "18", fill: MUTED,
                            polygon { points: "6,9 18,9 12,16" }
                        }
                    }
                    if iface_menu() {
                        div { class: "menu",
                            button { class: "menuitem", "title": "Suivre le réseau actif (Wi‑Fi, mobile, route par défaut)", onclick: move |_| {
                                {
                                    let mut guard = view_auto.lock().unwrap();
                                    guard.auto_network = true;
                                    guard.iface = None;
                                    guard.ssid = None;
                                }
                                selected_bin.set(None);
                                data::refresh_now();
                                iface_menu.set(false);
                            },
                                "Réseau actif (automatique)"
                            }
                            button { class: "menuitem", "title": "Graphique sur toutes les interfaces", onclick: move |_| {
                                {
                                    let mut guard = view_all_ifaces.lock().unwrap();
                                    guard.auto_network = false;
                                    guard.iface = None;
                                    guard.ssid = None;
                                }
                                selected_bin.set(None);
                                data::refresh_now();
                                iface_menu.set(false);
                            },
                                "Toutes les interfaces"
                            }
                            for name in snapshot.ifaces.iter() {
                                {
                                    let name = name.clone();
                                    let view_item = view.clone();
                                    rsx! {
                                        button { class: "menuitem", "title": "Graphique sur {name}", onclick: move |_| {
                                            {
                                                let mut guard = view_item.lock().unwrap();
                                                guard.auto_network = false;
                                                guard.iface = Some(name.clone());
                                                guard.ssid = None;
                                            }
                                            selected_bin.set(None);
                                            data::refresh_now();
                                            iface_menu.set(false);
                                        },
                                            "{iface_display(&name)}"
                                        }
                                    }
                                }
                            }
                            if !snapshot.ssid_networks.is_empty() {
                                div { class: "menulabel", "Par Wi‑Fi (SSID)" }
                                for name in snapshot.ssid_networks.iter() {
                                    {
                                        let name = name.clone();
                                        let view_item = view.clone();
                                        rsx! {
                                            button { class: "menuitem", "title": "Graphique et applications sur {name}", onclick: move |_| {
                                                {
                                                    let mut guard = view_item.lock().unwrap();
                                                    guard.auto_network = false;
                                                    guard.iface = None;
                                                    guard.ssid = Some(name.clone());
                                                }
                                                selected_bin.set(None);
                                                data::refresh_now();
                                                iface_menu.set(false);
                                            },
                                                "{name}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Graphique
            div { class: "chartcard",
                if live_chart_on {
                    div { class: "datebar",
                        span { class: "spacer" }
                        span { class: "date", "title": "Débit total, toutes interfaces, boucle locale exclue", "Trafic en direct · 5 dernières minutes" }
                        span { class: "spacer" }
                    }
                    LiveChart {
                        samples: live_samples,
                        live: live,
                        show_rx: rx_on,
                        show_tx: tx_on,
                    }
                    div { class: "xlabels",
                        for label in ["−4 min", "−3 min", "−2 min", "−1 min", "maintenant"] {
                            span { "{label}" }
                        }
                    }
                } else {
                    if ssid_on {
                        div { class: "datebar",
                            span { class: "spacer" }
                            span { class: "date", "title": "Trafic mesuré par le démon, classé par réseau", "SSID « {snapshot.ssid_name} » · {ssid_period_label}" }
                            span { class: "spacer" }
                        }
                    } else {
                        div { class: "datebar",
                            span { class: "spacer" }
                            if day_mode {
                                button { class: "arrow", aria_label: "Jour précédent", "title": "Jour précédent",
                                    disabled: !can_go_back,
                                    onclick: move |_| {
                                        view_prev.lock().unwrap().day_offset += 1;
                                        data::refresh_now();
                                        selected_bin.set(None);
                                    },
                                    svg { view_box: "0 0 24 24", width: "18", height: "18", fill: "none",
                                        stroke: MUTED, stroke_width: "1.8", stroke_linecap: "round",
                                        polyline { points: "15,5 8,12 15,19" }
                                    }
                                }
                                span { class: "date",
                                    "title": "Jour affiché dans le graphique",
                                    "{datebar_label}"
                                }
                                if can_go_next {
                                    button { class: "arrow", aria_label: "Jour suivant", "title": "Jour suivant",
                                        onclick: move |_| {
                                            let mut guard = view_next.lock().unwrap();
                                            guard.day_offset = (guard.day_offset - 1).max(0);
                                            drop(guard);
                                            data::refresh_now();
                                            selected_bin.set(None);
                                        },
                                        svg { view_box: "0 0 24 24", width: "18", height: "18", fill: "none",
                                            stroke: MUTED, stroke_width: "1.8", stroke_linecap: "round",
                                            polyline { points: "9,5 16,12 9,19" }
                                        }
                                    }
                                }
                            } else {
                                span { class: "date",
                                    "title": if week_mode { "Semaine en cours : lundi jusqu'à aujourd'hui" } else { "Mois en cours : du 1er à aujourd'hui" },
                                    "{datebar_label}"
                                }
                            }
                            span { class: "spacer" }
                        }
                    }
                    div { class: "chart",
                        div { class: "ymax", "title": "Pic de la période : {fmt_bytes(max)}",
                            if vnstat_missing { "—" } else { "{fmt_bytes(max)}" }
                        }
                        div { class: if buckets.len() >= 8 { "bars dense" } else { "bars" },
                            for (index, bucket) in buckets.iter().enumerate() {
                                {
                                    let energy = energy_of(bucket);
                                    let height = if energy == 0 {
                                        2.0
                                    } else {
                                        ((energy as f64 / max as f64) * CHART_H).max(6.0)
                                    };
                                    let tx_height = if energy > 0 && tx_on {
                                        height * bucket.tx as f64 / energy as f64
                                    } else {
                                        0.0
                                    };
                                    let rx_height = height - tx_height;
                                    let row = format!(
                                        "{} · reçu {} · envoyé {}",
                                        bucket.label,
                                        fmt_bytes(bucket.rx),
                                        fmt_bytes(bucket.tx)
                                    );
                                    rsx! {
                                        button { class: if day_mode && Some(index) == selected_bin() { "bar on" } else { "bar" },
                                            "title": "{row}",
                                            onclick: move |_| {
                                                if !day_mode {
                                                    return;
                                                }
                                                let current = selected_bin();
                                                let next = if current == Some(index) { None } else { Some(index) };
                                                selected_bin.set(next);
                                            },
                                            if Some(index) == peak && energy > 0 {
                                                div { class: "marker", "title": "Pic de la période" }
                                            }
                                            div { class: "stack",
                                                div { class: "rx", style: "height: {rx_height:.1}px" }
                                                div { class: "tx", style: "height: {tx_height:.1}px" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "xlabels",
                        for label in x_labels.iter() {
                            span { "{label}" }
                        }
                    }
                }
                div { class: "legend",
                    button { class: if rx_on { "legbtn" } else { "legbtn off" },
                        "title": "Afficher ou masquer le trafic reçu (bleu)",
                        onclick: move |_| {
                            let now = show_rx();
                            if now && !show_tx() {
                                return;
                            }
                            show_rx.set(!now);
                        },
                        span { class: "swatch rx" }
                        "Reçu"
                    }
                    button { class: if tx_on { "legbtn" } else { "legbtn off" },
                        "title": "Afficher ou masquer le trafic envoyé (vert)",
                        onclick: move |_| {
                            let now = show_tx();
                            if now && !show_rx() {
                                return;
                            }
                            show_tx.set(!now);
                        },
                        span { class: "swatch tx" }
                        "Envoyé"
                    }
                }
                if !live_chart_on && !interpolation_note.is_empty() {
                    div { class: "livehint interpnote", "{interpolation_note}" }
                }
            }

            if !live_chart_on {
                if let Some((bin_title, bin_rx, bin_tx, bin_total, bin_share)) = bin_pick {
                    div { class: "bininfo",
                        div { class: "binhead",
                            span { class: "bintitle", "{bin_title}" }
                            button { class: "binclose", "title": "Fermer le détail",
                                onclick: move |_| selected_bin.set(None),
                                "×"
                            }
                        }
                        div { class: "binvals",
                            span { class: "rx", "Reçu {fmt_bytes(bin_rx)}" }
                            span { class: "tx", "Envoyé {fmt_bytes(bin_tx)}" }
                            span { "Total {fmt_bytes(bin_total)}" }
                            span { class: "share", "{bin_share}" }
                        }

                    }
                }
            }

            // Chiffres du jour : 5 cellules strictement sur une ligne.
            StatsRow {
                scope_label: scope_label.clone(),
                vnstat_missing,
                shown_rx,
                shown_tx,
                total,
                sharing_tip: sharing_tip.clone(),
                sharing_text: sharing_text.clone(),
                live,
            }

            // Deux cartes ouvrant leurs pages : applis suivies et volume restant.
            div { class: "quickrow",
                button { class: "quickcard", "title": "Choisir les applications suivies",
                    onclick: move |_| {
                        tracked_draft.set(snap_for_track.tracking.excluded.clone());
                        tracked_search.set(String::new());
                        tracked_msg.set(String::new());
                        tracked_open.set(true);
                    },
                    span { class: "qicon",
                        svg { view_box: "0 0 24 24", width: "16", height: "16", fill: "none",
                            stroke: "currentColor", stroke_width: "2", stroke_linecap: "round",
                            line { x1: "5", y1: "7", x2: "19", y2: "7" }
                            line { x1: "5", y1: "12", x2: "19", y2: "12" }
                            line { x1: "5", y1: "17", x2: "19", y2: "17" }
                        }
                    }
                    div { class: "qtext",
                        span { class: "qtitle", "Applis suivies" }
                        span { class: "qsub", "{tracking_sub}" }
                    }
                    span { class: "qchev", "›" }
                }
                button { class: "quickcard", "title": "Définir un volume de données virtuel",
                    onclick: move |_| {
                        quota_form.set(quota::Settings::from_quota(&snap_for_quota.quota));
                        quota_unit.set("Go".to_string());
                        quota_msg.set(String::new());
                        quota_open.set(true);
                    },
                    span { class: "qicon",
                        svg { view_box: "0 0 24 24", width: "16", height: "16", fill: "none",
                            stroke: "currentColor", stroke_width: "2", stroke_linecap: "round",
                            circle { cx: "12", cy: "12", r: "8" }
                            polyline { points: "12,7 12,12 15.5,14" }
                        }
                    }
                    div { class: "qtext",
                        span { class: "qtitle", "Volume restant" }
                        span { class: "qsub", "{quota_sub}" }
                        if quota_state.error.is_empty() && quota_state.enabled {
                            div { class: "qbar",
                                div { class: "qfill {quota_cls}", style: "width: {quota_pct:.1}%" }
                            }
                        }
                        if !quota_sub2.is_empty() {
                            span { class: "qsub2", "{quota_sub2}" }
                        }
                    }
                    span { class: "qchev", "›" }
                }
            }

            // Applications de l'aperçu : le SSID ou la tranche choisie filtre la liste.
            div { class: "applist",
                if ssid_on {
                    if !snapshot.ssid_error.is_empty() {
                        div { class: "datanote error", "Magasin de trafic indisponible : {snapshot.ssid_error}" }
                    }
                    div { class: "secthead", "Détail par application · SSID « {snapshot.ssid_name} » · {ssid_detail_scope}" }
                    AppList { apps: ssid_apps_now.clone(), top: ssid_apps_top, empty: ssid_apps_empty.clone(),
                        on_open: move |_| {} }
                    div { class: "note",
                        "Octets par application mesurés par sockets TCP et rangés sous le SSID connecté au moment du relevé. « Non attribué » couvre le reste des octets de l'interface. Le suivi commence au démarrage du démon."
                    }
                } else if slice_on {
                    {
                        let needle = query().trim().to_lowercase();
                        let slice_view: Vec<data::AppUse> = snapshot
                            .slice_apps
                            .iter()
                            .filter(|app| needle.is_empty() || app.name.to_lowercase().contains(&needle))
                            .cloned()
                            .collect();
                        let slice_view = attach_live_rates(slice_view, &live.peek(), None);
                        let slice_top = scale_for(&slice_view, 0);
                        rsx! {
                            AppList { apps: slice_view, top: slice_top,
                                empty: "Aucune application mesurée pendant cette tranche.".to_string(),
                                on_open: move |name| open_app.set(Some(name)) }
                            div { class: "slicecover",
                                "Couverture : {snapshot.slice_cover_hours} h mesurées sur 2 · applications mesurées : {fmt_bytes(slice_app_bytes)} (TCP observé, toutes interfaces). Les applications sans mesure sont absentes de cette tranche."
                            }
                        }
                    }
                } else {
                    AppList { apps: visible.clone(), top: top_app, empty: empty_preview.clone(),
                        on_open: move |name| open_app.set(Some(name)) }
                    OtherRow { other_rx: snapshot.apps_period_other_rx, other_tx: snapshot.apps_period_other_tx, top: top_app,
                        since: snapshot.apps_period_label.clone() }
                }
            }
            // Hors de la liste défilante : le lien reste toujours visible.
            if !slice_on && !ssid_on && needle.is_empty() && snapshot.apps_period_total > 6 {
                button { class: "morelink",
                    "title": "Ouvrir l'onglet Applications",
                    onclick: move |_| tab.set("applications".to_string()),
                    "Voir les {snapshot.apps_period_total} applications →"
                }
            }
            if snapshot.apps_stale && !ssid_on {
                div { class: "note",
                    "Aucun relevé récent des applications : le service network-monitor-alertd est-il lancé ? (systemctl --user status network-monitor-alertd)"
                }
            }
            if snapshot.day_offset > 0 && !ssid_on {
                div { class: "note",
                    "Les applications montrent le trafic mesuré {since_note}, pas celui du {snapshot.date_label} : la mesure ne garde pas d'historique par application."
                }
            }
            }
            }

            // Onglet Appareils : contrat devices.json, recherche et actions.
            if current_tab == "appareils" {
                div { class: "tabpage",
                    div { class: "pagehead",
                        span { class: "pagetitle", "Appareils" }
                        span { class: "pagesub",
                            "{snapshot.devices.count} appareil(s) · {snapshot.apps_total} application(s) suivie(s)"
                        }
                        Info { tip: format!("Source : table de voisinage du noyau, complétée par un balayage nmap sans privilèges. Fichier devices.json écrit à {devices_updated}. Le filtre par appareil/IP porte sur les octets « TCP observé », jamais sur le graphique vnstat : l'UDP/QUIC, les connexions trop courtes et les processus invisibles peuvent manquer.") }
                    }
                    div { class: "devcontrols",
                        input {
                            class: "searchinput",
                            r#type: "text",
                            placeholder: "Nom, IP, MAC ou interface",
                            "title": "Filtrer la liste des appareils",
                            value: "{devices_query}",
                            oninput: move |event| devices_query.set(event.value()),
                        }
                        button { class: "chip btn", "title": "Relire la table de voisinage",
                            disabled: devices_busy(),
                            onclick: move |_| {
                                if devices::start(false) {
                                    devices_msg.set("Lecture des appareils…".to_string());
                                } else {
                                    devices_msg.set("Une action est déjà en cours.".to_string());
                                }
                            },
                            "Actualiser"
                        }
                        button { class: "chip btn", "title": "Balayer le réseau local avec nmap, sans privilèges",
                            disabled: devices_busy(),
                            onclick: move |_| {
                                if devices::start(true) {
                                    devices_msg.set("Balayage du réseau local en cours…".to_string());
                                } else {
                                    devices_msg.set("Une action est déjà en cours.".to_string());
                                }
                            },
                            if devices_busy() { "Balayage…" } else { "Sonder le réseau" }
                        }
                    }
                    if !devices_msg().is_empty() {
                        div { class: if devices_busy() { "datanote" } else if devices_ok() { "datanote info" } else { "datanote error" }, "{devices_msg}" }
                    }
                    if !snapshot.devices.error.is_empty() {
                        div { class: "datanote error", "Appareils indisponibles : {snapshot.devices.error}" }
                    }
                    button { class: "ssidcard", "title": "Voir le trafic mesuré par Wi-Fi (SSID)",
                        onclick: move |_| ssid_open.set(true),
                        span { class: "qicon",
                            svg { view_box: "0 0 24 24", width: "16", height: "16", fill: "none",
                                stroke: "currentColor", stroke_width: "2", stroke_linecap: "round",
                                path { d: "M5 12.5a10 10 0 0 1 14 0" }
                                path { d: "M8.5 16a5 5 0 0 1 7 0" }
                                circle { cx: "12", cy: "19", r: "1" }
                            }
                        }
                        div { class: "qtext",
                            span { class: "qtitle", "Trafic par Wi-Fi" }
                            span { class: "qsub", "{wifi_card_sub}" }
                        }
                        span { class: "qchev", "›" }
                    }
                    if device_rows.is_empty() {
                        div { class: "empty",
                            if snapshot.devices.error.is_empty() { "Aucun appareil ne correspond." } else { "Aucune liste lue." }
                        }
                    }
                    for (device, observed) in device_rows.iter() {
                        div { class: "devrow", "title": "{device.name} · {device.ip} · MAC {device.mac}",
                            div { class: "devmain",
                                div { class: "devhead",
                                    span { class: "devname", "{device.name}" }
                                    span { class: "devip", "{device.ip}" }
                                }
                                div { class: "devmeta",
                                    if !device.mac.is_empty() { span { "MAC {device.mac}" } } else { span { "MAC inconnue" } }
                                    if !device.interface.is_empty() { span { "· {device.interface}" } }
                                    if !device.role.is_empty() { span { "· {device.role}" } }
                                    if !device.ssid.is_empty() { span { "· Wi-Fi {device.ssid}" } }
                                }
                                div { class: "devobs", "{observed}" }
                            }
                            span { class: if device.state == "REACHABLE" || device.state == "UP" { "chip on" } else { "chip" }, "{device_state_label(&device.state)}" }
                        }
                    }
                }
            }

            // Réglages : autorisations, suivi continu, Diagnostics et chemins.
            if current_tab == "reglages" {
                div { class: "tabpage",
                    div { class: "pagehead",
                        span { class: "pagetitle", "Réglages" }
                        span { class: "pagesub", "Network Monitor" }
                        Info { tip: "Le compagnon Python valide et écrit la configuration, les appareils, les débits et les mesures horaires. L'interface ne fait que les lire. Les autorisations système et l'état du suivi continu sont affichés ici ; les réglages d'alertes et le suivi continu se modifient dans l'onglet Alertes.".to_string() }
                    }
                    div { class: "secthead", "Autorisations" }
                    if cfg!(target_os = "android") {
                        if !snapshot.loaded {
                            div { class: "datanote", "État des autorisations en attente du collecteur Android…" }
                        } else {
                            div { class: "kvgrid",
                                div { class: "kvrow",
                                    div { class: "kvcol",
                                        span { class: "kvname", "Wi-Fi et localisation" }
                                        span { class: "kvhelp", "Sans elle, le SSID Wi-Fi peut être masqué." }
                                    }
                                    div { class: "kvright",
                                        span { class: if snapshot.wifi_permission_granted { "chip on" } else { "chip" },
                                            if snapshot.wifi_permission_granted { "Accordée" } else { "À accorder" }
                                        }
                                        if !snapshot.wifi_permission_granted {
                                            button { class: "chip btn", disabled: perm_busy(),
                                                "title": "Demander la permission Wi-Fi et localisation",
                                                onclick: move |_| {
                                                    if companion::start_action(
                                                        "permissions",
                                                        "Demande de permission…",
                                                        vec!["permissions".to_string(), "--request".to_string()],
                                                        Duration::from_secs(10),
                                                    ) {
                                                        perm_ok.set(true);
                                                        perm_msg.set("Demande de permission Wi-Fi/localisation…".to_string());
                                                    } else {
                                                        perm_ok.set(false);
                                                        perm_msg.set("Une action est déjà en cours.".to_string());
                                                    }
                                                },
                                                "Demander"
                                            }
                                        }
                                    }
                                }
                                div { class: "kvrow",
                                    div { class: "kvcol",
                                        span { class: "kvname", "Accès aux données d'utilisation" }
                                        span { class: "kvhelp", "Sans lui, seule Network Monitor est mesurable." }
                                    }
                                    div { class: "kvright",
                                        span { class: if snapshot.usage_access_granted { "chip on" } else { "chip" },
                                            if snapshot.usage_access_granted { "Accordé" } else { "À accorder" }
                                        }
                                        if !snapshot.usage_access_granted {
                                            button { class: "chip btn", disabled: perm_busy(),
                                                "title": "Ouvrir les réglages d'accès aux données d'utilisation",
                                                onclick: move |_| {
                                                    if companion::start_action(
                                                        "usage",
                                                        "Ouverture des réglages…",
                                                        vec!["usage".to_string(), "--open".to_string()],
                                                        Duration::from_secs(10),
                                                    ) {
                                                        perm_ok.set(true);
                                                        perm_msg.set("Ouverture des réglages d'utilisation…".to_string());
                                                    } else {
                                                        perm_ok.set(false);
                                                        perm_msg.set("Une action est déjà en cours.".to_string());
                                                    }
                                                },
                                                "Ouvrir les réglages"
                                            }
                                        }
                                    }
                                }
                                div { class: "kvrow",
                                    div { class: "kvcol",
                                        span { class: "kvname", "Notifications" }
                                        span { class: "kvhelp", "Autorisation runtime demandée à partir d'Android 13 ; alertes, résumé et suivi continu en dépendent." }
                                    }
                                    div { class: "kvright",
                                        span { class: if snapshot.notification_permission_granted { "chip on" } else { "chip" },
                                            if snapshot.notification_permission_granted { "Accordée" } else { "À accorder" }
                                        }
                                        if !snapshot.notification_permission_granted {
                                            button { class: "chip btn", disabled: perm_busy(),
                                                "title": "Demander la permission de notification",
                                                onclick: move |_| {
                                                    if companion::start_action(
                                                        "permissions",
                                                        "Demande de permission…",
                                                        vec!["permissions".to_string(), "--request-notifications".to_string()],
                                                        Duration::from_secs(10),
                                                    ) {
                                                        perm_ok.set(true);
                                                        perm_msg.set("Demande de permission de notification…".to_string());
                                                    } else {
                                                        perm_ok.set(false);
                                                        perm_msg.set("Une action est déjà en cours.".to_string());
                                                    }
                                                },
                                                "Demander"
                                            }
                                        }
                                        button { class: "chip btn", disabled: perm_busy(),
                                            "title": "Ouvrir les réglages de notification de Network Monitor",
                                            onclick: move |_| {
                                                if companion::start_action(
                                                    "permissions",
                                                    "Ouverture des réglages…",
                                                    vec!["permissions".to_string(), "--open-notifications".to_string()],
                                                    Duration::from_secs(10),
                                                ) {
                                                    perm_ok.set(true);
                                                    perm_msg.set("Ouverture des réglages de notification…".to_string());
                                                } else {
                                                    perm_ok.set(false);
                                                    perm_msg.set("Une action est déjà en cours.".to_string());
                                                }
                                            },
                                            "Réglages"
                                        }
                                    }
                                }
                            }
                            if !perm_msg().is_empty() {
                                div { class: if perm_busy() { "datanote" } else if perm_ok() { "datanote info" } else { "datanote error" },
                                    "{perm_msg()}"
                                }
                            }
                            div { class: "kvhelp", "L'état est relu après le dialogue système ; une action est possible à la fois." }
                        }
                    } else {
                        div { class: "datanote", "Aucune autorisation système requise sur ordinateur." }
                    }
                    if cfg!(target_os = "android") {
                        div { class: "secthead", "Suivi continu et arrière-plan" }
                        if !snapshot.loaded {
                            div { class: "datanote", "État du suivi en attente du collecteur Android…" }
                        } else {
                            div { class: "kvgrid",
                                div { class: "kvrow",
                                    span { class: "kk", "Service de suivi" }
                                    span { class: if snapshot.service.active == "active" || snapshot.service.active == "actif" { "chip on" } else { "chip" },
                                        "{snapshot.service.active}"
                                    }
                                }
                                div { class: "kvrow",
                                    span { class: "kk", "Option suivi continu" }
                                    span { "{snapshot.service.enabled}" }
                                }
                            }
                            div { class: "notice",
                                "Le suivi continu démarre un service de premier plan (notification « Données utilisées aujourd'hui ») et se relance au redémarrage si le constructeur le permet. Pour fiabiliser l'arrière-plan, autorisez le démarrage automatique et désactivez l'optimisation de batterie pour Network Monitor."
                            }
                            div { class: "buttonrow",
                                button { class: "btn", "title": "Ouvrir l'onglet Alertes pour modifier le suivi continu",
                                    onclick: move |_| tab.set("alertes".to_string()),
                                    "Régler dans Alertes"
                                }
                            }
                        }
                    }
                    button { class: "diaglink",
                        "title": "Pare-feu en lecture seule, interfaces et système",
                        onclick: move |_| tab.set("diagnostics".to_string()),
                        div { class: "diagtext",
                            span { class: "diagtitle", "Diagnostics" }
                            span { class: "diagsub", "Pare-feu (lecture seule), interfaces et système" }
                        }
                        svg { view_box: "0 0 24 24", width: "18", height: "18", fill: "none",
                            stroke: MUTED, stroke_width: "1.8", stroke_linecap: "round",
                            polyline { points: "9,5 16,12 9,19" }
                        }
                    }
                    if !cfg!(target_os = "android") {
                        div { class: "secthead", "Affichage" }
                        div { class: "formgrid",
                            button { class: if fullscreen_start() { "chip on" } else { "chip" },
                                "title": "Ouvrir la fenêtre en plein écran à chaque démarrage (utile sur téléphone et sur petit écran)",
                                onclick: move |_| {
                                    let next = !fullscreen_start();
                                    match prefs::set_fullscreen_on_start(next) {
                                        Ok(()) => {
                                            fullscreen_start.set(next);
                                            prefs::apply_fullscreen(next);
                                            display_msg.set(String::new());
                                        }
                                        Err(error) => {
                                            display_msg.set(format!("Réglage non enregistré : {error}"))
                                        }
                                    }
                                },
                                if fullscreen_start() { "Plein écran au démarrage : oui" } else { "Plein écran au démarrage : non" }
                            }
                        }
                        if !display_msg().is_empty() {
                            div { class: "datanote error", "{display_msg()}" }
                        }
                        div { class: "kvgrid",
                            div { class: "kvrow",
                                span { class: "kk", "Préférence d'affichage" }
                                span { "~/.config/network-monitor/ui.json" }
                            }
                        }
                    }
                    div { class: "secthead", "Données" }
                    div { class: "kvgrid",
                        div { class: "kvrow", span { class: "kk", "Configuration" } span { "~/.config/network-monitor/config.json" } }
                        div { class: "kvrow", span { class: "kk", "État versionné" } span { "~/.local/state/network-monitor/" } }
                    }
                }
            }

            // Diagnostics : pare-feu et système, en lecture seule.
            if current_tab == "diagnostics" {
                div { class: "tabpage",
                    div { class: "pagehead",
                        button { class: "arrow", "title": "Retour aux réglages",
                            onclick: move |_| tab.set("reglages".to_string()),
                            svg { view_box: "0 0 24 24", width: "18", height: "18", fill: "none",
                                stroke: MUTED, stroke_width: "1.8", stroke_linecap: "round",
                                polyline { points: "15,5 8,12 15,19" }
                            }
                        }
                        span { class: "pagetitle", "Diagnostics" }
                        span { class: "ro", "title": "Cette page ne change aucune règle", "lecture seule" }
                        Info { tip: "Les règles se modifient dans le module Pare-feu de Plasma ou avec l'outil du système (firewalld, ufw, nftables).".to_string() }
                    }
                    div { class: "notice",
                        "Cette page lit l'état du système. Elle ne modifie aucune règle et ne demande aucun droit d'administrateur. Le démon d'alertes reste le seul à écrire les mesures."
                    }
                    div { class: "secthead", "Pare-feu du système" }
                    div { class: "kvgrid",
                        div { class: "kvrow", "title": "Gestionnaire de pare-feu trouvé par systemctl",
                            span { class: "kk", "Gestionnaire" }
                            span {
                                if snapshot.firewall.manager.is_empty() { "aucun" } else { "{snapshot.firewall.manager}" }
                            }
                        }
                        div { class: "kvrow", "title": "État renvoyé par systemctl is-active",
                            span { class: "kk", "État" }
                            span { class: if wall_active { "chip on" } else { "chip" }, "{wall_state}" }
                        }
                    }
                    div { class: "secthead", "Système" }
                    div { class: "kvgrid",
                        div { class: "kvrow", span { class: "kk", "Machine" } span { "{snapshot.hostname}" } }
                        div { class: "kvrow", span { class: "kk", "Noyau" } span { "{snapshot.kernel}" } }
                        div { class: "kvrow", span { class: "kk", "Interfaces vnstat" }
                            span { "{ifaces_text}" }
                        }
                    }
                    div { class: "secthead", "Interfaces réseau" }
                    if snapshot.links.is_empty() {
                        div { class: "empty", "Aucune interface lue." }
                    }
                    for link in snapshot.links.iter() {
                        div { key: "{link.name}", class: "linkrow",
                            "title": "Interface {link.name} — état {link.state}",
                            span { class: "linkname", "{link.name}" }
                            span { class: if link.state == "UP" { "chip on" } else { "chip" }, "{link_state_label(&link.state)}" }
                        }
                    }
                }
            }

            // Onglet Historique
            if current_tab == "historique" {
                div { class: "tabpage",
                    div { class: "pagehead",
                        span { class: "pagetitle", "Historique" }
                        span { class: "pagesub", "{snapshot.date_label}" }
                        Info { tip: "Les jours viennent de l'historique horaire de vnstat, les mois de vnstat --json m.".to_string() }
                    }
                    div { class: "summary",
                        div { class: "sumcell",
                            span { class: "sumlabel", "Aujourd'hui" }
                            span { class: "sumval", "{fmt_bytes(snapshot.today_total)}" }
                        }
                        div { class: "sumcell",
                            span { class: "sumlabel", "Hier" }
                            span { class: "sumval", "{fmt_bytes(snapshot.yesterday_total)}" }
                        }
                        div { class: "sumcell",
                            span { class: "sumlabel", "Ce mois" }
                            span { class: "sumval",
                                "{snapshot.months.last().map(|m| fmt_bytes(m.rx + m.tx)).unwrap_or_else(|| \"—\".to_string())}"
                            }
                        }
                        div { class: "sumcell",
                            span { class: "sumlabel", "12 derniers mois" }
                            span { class: "sumval", "{fmt_bytes(snapshot.total_12m)}" }
                        }
                    }
                    if !snapshot.ifaces.is_empty() {
                        div { class: "ssidline", "Interfaces : {snapshot.ifaces.join(\", \")} · source vnstat" }
                    }
                    div { class: "secthead", "Jours" }
                    if snapshot.days.is_empty() {
                        div { class: "empty", "Aucun jour mesuré." }
                    }
                    for (index, day) in snapshot.days.iter().enumerate() {
                        {
                            let total = day.rx + day.tx;
                            let on = index as i64 == snapshot.day_offset;
                            let view_day = view.clone();
                            let pct = total as f64 / max_day as f64 * 100.0;
                            let rx_part = if total > 0 { day.rx as f64 / total as f64 * 100.0 } else { 0.0 };
                            let tip = if on {
                                "Jour affiché dans le graphique".to_string()
                            } else {
                                format!("Afficher {} dans le graphique", day.label)
                            };
                            rsx! {
                                button {
                                    key: "{day.day}",
                                    class: if on { "dayrow on" } else { "dayrow" },
                                    "title": "{tip}",
                                    onclick: move |_| {
                                        {
                                            let mut guard = view_day.lock().unwrap();
                                            guard.apps_period = 1;
                                            guard.day_offset = index as i64;
                                        }
                                        data::refresh_now();
                                        selected_bin.set(None);
                                        tab.set("apercu".to_string());
                                    },
                                    span { class: "dayname", "{day.label}" }
                                    div { class: "daybar",
                                        div { class: "fill", style: "width: {pct:.1}%",
                                            div { class: "fillrx", style: "width: {rx_part:.1}%" }
                                            div { class: "filltx", style: "width: {(100.0 - rx_part):.1}%" }
                                        }
                                    }
                                    span { class: "dayval",
                                        span { class: "rx", "↓ {fmt_bytes(day.rx)}" }
                                        span { class: "tx", "↑ {fmt_bytes(day.tx)}" }
                                        span { class: "tot", "{fmt_bytes(total)}" }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "secthead", "Mois" }
                    if snapshot.months.is_empty() {
                        div { class: "empty", "Aucun historique mensuel." }
                    }
                    for month in snapshot.months.iter().rev() {
                        div { key: "{month.label}", class: "dayrow static",
                            "title": "Total de {month.label} : {fmt_bytes(month.rx + month.tx)}",
                            span { class: "dayname", "{month.label}" }
                            span { class: "dayval",
                                span { class: "rx", "↓ {fmt_bytes(month.rx)}" }
                                span { class: "tx", "↑ {fmt_bytes(month.tx)}" }
                                span { class: "tot", "{fmt_bytes(month.rx + month.tx)}" }
                            }
                        }
                    }
                }
            }

            // Onglet Alertes : événements, service, réglages et actions.
            if current_tab == "alertes" {
                div { class: "tabpage",
                    div { class: "pagehead",
                        span { class: "pagetitle", "Alertes" }
                        span { class: if snapshot.service.active == "active" || snapshot.service.active == "actif" { "chip on" } else { "chip" },
                            "service : {snapshot.service.active}" }
                        Info { tip: format!("Fichier lu : ~/.local/state/network-monitor/events.jsonl (80 derniers événements). {alert_title}.") }
                    }
                    div { class: "secthead", "Service" }
                    div { class: "kvgrid",
                        div { class: "kvrow",
                            span { class: "kk", if cfg!(target_os = "android") { "Suivi continu" } else { "network-monitor-alertd" } }
                            span { class: if snapshot.service.active == "active" || snapshot.service.active == "actif" { "chip on" } else { "chip" }, "{snapshot.service.active}" }
                        }
                        div { class: "kvrow",
                            span { class: "kk", if cfg!(target_os = "android") { "Option suivi continu" } else { "Démarrage automatique" } }
                            span { "{snapshot.service.enabled}" }
                        }
                        if !snapshot.service.error.is_empty() {
                            div { class: "kvrow",
                                span { class: "kk", "Erreur" }
                                span { "{snapshot.service.error}" }
                            }
                        }
                    }
                    div { class: "secthead", "Réglages" }
                    div { class: "formgrid",
                        button { class: if alert_form().enabled { "chip on" } else { "chip" },
                            "title": "Activer ou couper la détection",
                            onclick: move |_| { let mut form = alert_form(); form.enabled = !form.enabled; alert_form.set(form); },
                            if alert_form().enabled { "Alertes actives : oui" } else { "Alertes actives : non" }
                        }
                        button { class: if alert_form().notify_new_apps { "chip on" } else { "chip" },
                            "title": "Prévenir quand une nouvelle application se connecte",
                            onclick: move |_| { let mut form = alert_form(); form.notify_new_apps = !form.notify_new_apps; alert_form.set(form); },
                            if alert_form().notify_new_apps { "Nouvelles applis : oui" } else { "Nouvelles applis : non" }
                        }
                        button { class: if alert_form().quota_reminder { "chip on" } else { "chip" },
                            "title": "Recevoir un rappel quotidien tant que le quota est dépassé",
                            onclick: move |_| { let mut form = alert_form(); form.quota_reminder = !form.quota_reminder; alert_form.set(form); },
                            if alert_form().quota_reminder { "Rappel quotidien : oui" } else { "Rappel quotidien : non" }
                        }
                        if !cfg!(target_os = "android") {
                            button { class: if alert_form().summary_notification { "chip on" } else { "chip" },
                                "title": "Afficher la notification de bureau « Données utilisées aujourd'hui », mise à jour chaque minute ; la désactiver retire aussi celle déjà affichée",
                                onclick: move |_| { let mut form = alert_form(); form.summary_notification = !form.summary_notification; alert_form.set(form); },
                                if alert_form().summary_notification { "Résumé persistant : oui" } else { "Résumé persistant : non" }
                            }
                        }
                        if cfg!(target_os = "android") {
                            button { class: if alert_form().continuous { "chip on" } else { "chip" },
                                "title": "Démarrer le suivi continu en arrière-plan (service de premier plan et notification permanente)",
                                onclick: move |_| { let mut form = alert_form(); form.continuous = !form.continuous; alert_form.set(form); },
                                if alert_form().continuous { "Suivi continu : oui" } else { "Suivi continu : non" }
                            }
                        }
                        label { class: "field",
                            span { "Seuil de pic (Mo/s)" }
                            input { class: "forminput", r#type: "number", step: "0.5", min: "0.1", max: "1000",
                                value: "{alert_form().spike_mb_per_s}",
                                oninput: move |event| {
                                    let mut form = alert_form();
                                    if let Ok(value) = event.value().parse::<f64>() { form.spike_mb_per_s = value; alert_form.set(form); }
                                },
                            }
                        }
                        label { class: "field",
                            span { "Échantillons avant alerte" }
                            input { class: "forminput", r#type: "number", min: "1", max: "30",
                                value: "{alert_form().spike_samples}",
                                oninput: move |event| {
                                    let mut form = alert_form();
                                    if let Ok(value) = event.value().parse::<i64>() { form.spike_samples = value; alert_form.set(form); }
                                },
                            }
                        }
                        label { class: "field",
                            span { "Délai entre alertes (s)" }
                            input { class: "forminput", r#type: "number", min: "60", max: "86400", step: "60",
                                value: "{alert_form().cooldown_s}",
                                oninput: move |event| {
                                    let mut form = alert_form();
                                    if let Ok(value) = event.value().parse::<i64>() { form.cooldown_s = value; alert_form.set(form); }
                                },
                            }
                        }
                        label { class: "field",
                            span { "Trafic minimal par app (Ko / 2 s)" }
                            input { class: "forminput", r#type: "number", min: "1", max: "10240",
                                value: "{alert_form().min_app_bytes / 1024}",
                                oninput: move |event| {
                                    let mut form = alert_form();
                                    if let Ok(value) = event.value().parse::<i64>() { form.min_app_bytes = value * 1024; alert_form.set(form); }
                                },
                            }
                        }
                    }
                    div { class: "buttonrow",
                        button { class: "btn primary", disabled: alert_busy(),
                            "title": "Valider, écrire la configuration et redémarrer le service",
                            onclick: move |_| {
                                if alerts::start_save(&alert_form()) {
                                    alert_msg.set("Enregistrement et redémarrage du service…".to_string());
                                } else {
                                    alert_msg.set("Une action est déjà en cours.".to_string());
                                }
                            },
                            "Enregistrer et redémarrer"
                        }
                        button { class: "btn", disabled: alert_busy(),
                            "title": "Envoyer une notification de bureau",
                            onclick: move |_| {
                                if alerts::start_test() { alert_msg.set("Envoi de la notification de test…".to_string()); }
                                else { alert_msg.set("Une action est déjà en cours.".to_string()); }
                            },
                            "Tester une notification"
                        }
                        button { class: "btn", disabled: alert_busy(),
                            "title": "Vider events.jsonl d'un seul geste",
                            onclick: move |_| {
                                if alerts::start_clear() { alert_msg.set("Vidage du journal…".to_string()); }
                                else { alert_msg.set("Une action est déjà en cours.".to_string()); }
                            },
                            "Vider le journal"
                        }
                    }
                    if !alert_msg().is_empty() {
                        div { class: if alert_busy() { "datanote" } else if alert_ok() { "datanote info" } else { "datanote error" }, "{alert_msg}" }
                    }
                    if cfg!(target_os = "android") {
                        div { class: "notice",
                            "Les autorisations, l'état du suivi continu et les consignes batterie/démarrage automatique sont regroupés dans l'onglet Réglages."
                        }
                    } else {
                        div { class: "notice",
                            "Les réglages sont validés puis écrits d'un bloc par le compagnon. Le redémarrage et la notification passent par systemctl et notify-send, hors du fil de l'interface."
                        }
                    }
                    div { class: "secthead", "Événements récents" }
                    if snapshot.recent_alerts.is_empty() {
                        div { class: "empty", "Aucun événement enregistré." }
                    }
                    for alert in snapshot.recent_alerts.iter() {
                        div { class: "alertrow",
                            "title": "{alert.kind} à {alert.time} · {alert.detail}",
                            span { class: "atime", "{alert.time}" }
                            div { class: "abody",
                                span { class: "akind", "{alert.kind}" }
                                span { class: "adetail", "{alert.detail}" }
                            }
                        }
                    }
                }
            }

            // Onglet Applications
            if current_tab == "applications" {
                div { class: "tabpage",
                    div { class: "pagehead",
                        span { class: "pagetitle", "Applications" }
                        span { class: "pagesub", "{period_sub}" }
                        Info { tip: "Un clic sur une application ouvre sa page de détail (total, reçu, envoyé, part, rang). La ligne Autre rassemble le trafic que la mesure par socket n'attribue à personne : système, noyau, UDP et connexions trop courtes. L'historique par application est gardé 30 jours. Sur Android, les buckets NetworkStats sont répartis au prorata sur les heures locales : l'attribution horaire et les tranches de 2 h sont donc interpolées.".to_string() }
                    }
                    if snapshot.apps_source == "stale" {
                        div { class: "datanote error",
                            if snapshot.apps_error.is_empty() {
                                "Données par application figées : la mise à jour a échoué."
                            } else {
                                "Données par application figées : {snapshot.apps_error}."
                            }
                            if !snapshot.apps_updated_at.is_empty() {
                                " Dernier relevé : {snapshot.apps_updated_at}."
                            }
                        }
                    } else if snapshot.apps_problem == "refreshing" {
                        div { class: "datanote info",
                            "Lecture des statistiques par application…"
                        }
                    } else if !snapshot.apps_problem.is_empty()
                        && snapshot.apps_problem != "permission_denied"
                        && snapshot.apps_problem != "collect_failed"
                    {
                        div { class: "datanote error",
                            "Liste des applications incomplète : {snapshot.apps_error}."
                        }
                    }
                    div { class: "perchips",
                        for (days, text) in [("1", "Aujourd'hui"), ("7", "Semaine"), ("30", "Mois")] {
                            {
                                let view_chip = view.clone();
                                let on = snapshot.apps_period_days.to_string() == days;
                                rsx! {
                                    button { class: if on { "chip on" } else { "chip" },
                                        "title": "Période de la liste des applications : {text}",
                                        onclick: move |_| {
                                            {
                                                let mut guard = view_chip.lock().unwrap();
                                                guard.apps_period = days.parse().unwrap_or(1);
                                                guard.day_offset = 0;
                                            }
                                            selected_bin.set(None);
                                            data::refresh_now();
                                        },
                                        "{text}"
                                    }
                                }
                            }
                        }
                    }
                    AppList { apps: all_apps.clone(), top: top_period,
                        empty: apps_empty_text.clone(),
                        on_open: move |name| open_app.set(Some(name)) }
                    OtherRow { other_rx: snapshot.apps_period_other_rx, other_tx: snapshot.apps_period_other_tx,
                        top: top_period, since: snapshot.apps_period_label.clone() }
                }
            }

            // Barre de navigation
            Nav { tab: current_tab.clone(), alerts: snapshot.alerts, alert_tip: alert_title.clone(),
                onpick: move |key| tab.set(key)
            }
        }
    }
}

const CSS: &str = r#"
:root { --ink: #546e7a; --ink-dark: #455a64; --muted: #90a4ae; --faint: #b0bec5;
  --cyan: #29b6f6; --green: #b5e61d; --rx: #0298d8; --tx: #7f9c00;
  --line: #eef4f7; --soft: #f3fafd; --panel: #f7fbfd; }
* { box-sizing: border-box; margin: 0; padding: 0; }
button:focus-visible, input:focus-visible { outline: 2px solid var(--cyan); outline-offset: 2px; }
.spacer { width: 36px; flex: none; }
span.info { display: inline-flex; align-items: center; justify-content: center; width: 18px; height: 18px;
  border-radius: 50%; background: var(--line); color: var(--muted); font-size: 11px;
  font-style: normal; font-weight: 600; cursor: help; flex: none; }
.morelink { display: block; width: 100%; background: #fff; border: 0;
  border-top: 1px solid var(--line); padding: 8px 16px;
  font-family: inherit; font-size: 13px; color: var(--rx); cursor: pointer; text-align: center; flex: none; }
.morelink:hover { color: var(--cyan); }
.daybar { flex: 1; height: 6px; border-radius: 3px; background: var(--line);
  overflow: hidden; min-width: 40px; }
html, body { height: 100%; }
body { background: #fff; color: var(--ink);
  font-family: "Noto Sans", "Cantarell", "Segoe UI", system-ui, sans-serif;
  -webkit-font-smoothing: antialiased; }
.app { display: flex; flex-direction: column; height: 100vh; overflow: hidden; }

.topbar { display: flex; align-items: center; justify-content: space-between;
  padding: 14px 16px 8px; background: var(--soft); }
.title { font-size: 21px; font-weight: 600; color: var(--ink); letter-spacing: .2px; }
.iconbtn { width: 36px; height: 34px; display: flex; align-items: center;
  justify-content: center; color: #8fa8b8; background: none; border: 0; cursor: pointer; }
.iconbtn.on { color: var(--cyan); }
.searchbar { display: flex; align-items: center; gap: 8px; padding: 2px 16px 10px;
  background: var(--soft); border-bottom: 1px solid #e2eef6; }
.searchinput { flex: 1; min-width: 0; border: 1px solid #dbe8f0; border-radius: 16px;
  padding: 7px 14px; font-family: inherit; font-size: 14px; color: var(--ink);
  background: #fff; outline: none; }
.searchinput:focus { border-color: var(--cyan); }
.clear { background: none; border: 0; font-size: 22px; line-height: 1; color: var(--muted);
  cursor: pointer; padding: 0 4px; font-family: inherit; }
.ifacepick, .periodpick { position: relative; }
.periodpick .menu { left: 0; right: auto; }
.menu { position: absolute; right: 0; top: 130%; z-index: 5; min-width: 190px;
  background: #fff; border: 1px solid #e2eef6; border-radius: 10px;
  box-shadow: 0 8px 22px rgba(84,110,122,.16); padding: 4px;
  display: flex; flex-direction: column; }
.menuitem { background: none; border: 0; text-align: left; font-family: inherit;
  font-size: 14px; color: var(--ink); padding: 8px 10px; border-radius: 7px;
  cursor: pointer; white-space: nowrap; }
.menuitem:hover { background: #f0f8fc; }
.menulabel { padding: 8px 10px 4px; font-size: 11px; font-weight: 600; letter-spacing: .4px;
  text-transform: uppercase; color: var(--muted); }
.pill { border: 1px solid #dbe8f0; background: #fff; border-radius: 18px;
  padding: 4px 12px; display: flex; align-items: center; cursor: default; }
.iconbtn:hover { color: var(--cyan); }
.select:hover { color: var(--cyan); }
.pill:hover { border-color: var(--cyan); }
.arrow:hover:not(:disabled) { color: var(--cyan); }
.approw:hover { background: var(--panel); }
.nav:hover { color: #607d8b; }

.controls { display: flex; align-items: center; justify-content: space-between;
  padding: 4px 18px 12px; background: var(--soft); border-bottom: 1px solid #e2eef6; }
.select { background: none; border: 0; color: #607d8b; font-size: 15px;
  font-family: inherit; display: flex; align-items: center; gap: 4px; cursor: pointer; }

.chartcard { background: linear-gradient(#f4fafd, #fbfdfe);
  border-bottom: 1px solid #e6eff5; padding: 6px 12px 0; }
.datebar { display: flex; align-items: center; gap: 12px; color: #8fa8b8;
  font-size: 13px; padding: 4px 6px 6px; }
.bell { display: flex; align-items: center; gap: 5px; }
.date { flex: 1; text-align: center; font-size: 14px; color: #78909c; }
.arrow { background: none; border: 0; padding: 2px; display: flex; align-items: center;
  color: #8fa8b8; cursor: pointer; }
.arrow:disabled { opacity: .35; cursor: default; }
.chart { position: relative; height: 208px; padding: 0 4px; }
.ymax { position: absolute; top: 2px; left: 2px; font-size: 11px; color: var(--muted); }
.bars { display: flex; align-items: flex-end; justify-content: space-around;
  gap: 8px; height: 100%; padding-top: 26px; }
.bars.dense { gap: 2px; }
.bars.dense .bar { flex: 1 1 0; min-width: 0; }
.bars.dense .stack { width: 100%; max-width: 12px; }
.bar { flex: 0 0 24px; display: flex; flex-direction: column; justify-content: flex-end;
  align-items: center; height: 100%; position: relative; background: none; border: 0;
  padding: 0; cursor: pointer; }
.bar.on .stack { outline: 2px solid #ffb74d; outline-offset: 2px; }
.bininfo { display: flex; flex-direction: column; gap: 5px; padding: 9px 16px 10px;
  background: var(--panel); border-bottom: 1px solid #e6eff5; font-size: 13px;
  color: #607d8b; }
.binhead { display: flex; align-items: center; justify-content: space-between; }
.bintitle { font-weight: 600; color: var(--ink-dark); }
.binclose { background: none; border: 0; font-size: 18px; line-height: 1; padding: 0 2px;
  color: var(--muted); cursor: pointer; }
.binclose:hover { color: var(--ink); }
.binvals { display: flex; flex-wrap: wrap; gap: 14px; }
.binvals .rx { color: var(--rx); }
.binvals .tx { color: var(--tx); }
.binvals .share { color: var(--muted); }
.stack { width: 20px; border-radius: 10px; overflow: hidden; display: flex;
  flex-direction: column; justify-content: flex-end; }
.stack .rx { background: var(--cyan); width: 100%; }
.stack .tx { background: var(--green); width: 100%; }
.marker { width: 11px; height: 11px; border-radius: 50%; background: #f4511e;
  position: absolute; top: 12px; z-index: 2; }
.legend { display: flex; gap: 18px; justify-content: center; padding: 2px 0 9px; }
.legbtn { background: none; border: 0; font-family: inherit; font-size: 12px;
  color: #607d8b; display: flex; align-items: center; gap: 6px; cursor: pointer;
  padding: 2px 4px; border-radius: 6px; }
.legbtn:hover { background: #eef7fc; }
.legbtn.off { opacity: .45; text-decoration: line-through; }
.swatch { width: 10px; height: 10px; border-radius: 3px; }
.swatch.rx { background: var(--cyan); }
.swatch.tx { background: var(--green); }
.xlabels { display: flex; justify-content: space-between; font-size: 11px;
  color: var(--muted); padding: 8px 6px 2px; }

.statsrow { display: grid; grid-template-columns: repeat(5, minmax(0, 1fr));
  gap: 2px; align-items: center; padding: 8px 2px;
  border-bottom: 1px solid #e9f1f6; }
.dayrow .daybar { max-width: 140px; }
.stat { display: flex; flex-direction: column; align-items: center; gap: 3px;
  min-width: 0; max-width: 100%; }
.stat svg { flex: none; }
.stat .val { font-size: clamp(10px, 2.7vw, 13px); color: var(--ink);
  white-space: nowrap; max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
.statlabel { font-size: clamp(8px, 2.2vw, 10px); color: var(--muted);
  white-space: nowrap; max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
.ringcell { gap: 2px; }
.ring { display: block; width: 100%; max-width: 64px; height: auto; }
.stat.liveok .val { color: var(--rx); }
.stat.livestale .val { color: var(--muted); }

.applist { min-height: 0; }
.empty { padding: 28px 18px; color: var(--faint); font-size: 14px; text-align: center; }
.approw { display: flex; align-items: center; gap: 14px; padding: 11px 16px;
  cursor: pointer; }
.approw.static { cursor: default; border-top: 1px solid var(--line); }
.detailpage { position: fixed; inset: 0; z-index: 20; background: #fff;
  display: flex; flex-direction: column; overflow-y: auto; }
.detailbar { display: flex; align-items: center; gap: 10px; padding: 12px 14px 8px;
  background: var(--soft); color: #8fa8b8; }
.detailtitle { font-size: 15px; font-weight: 600; color: var(--ink); }
.detailhead { display: flex; flex-direction: column; align-items: center; gap: 8px;
  padding: 18px 18px 14px; border-bottom: 1px solid var(--line); }
.detailhead .avatar { width: 64px; height: 64px; font-size: 26px; }
.appicon.big { width: 44px; height: 44px; }
.detailname { font-size: 19px; font-weight: 600; color: var(--ink-dark); text-align: center; }
.detaildate { font-size: 13px; color: var(--muted); }
.detailgrid { display: grid; grid-template-columns: 1fr 1fr; gap: 1px; background: var(--line); }
.dcell { background: #fff; padding: 14px 16px; display: flex; flex-direction: column; gap: 4px; }
.dlabel { font-size: 12px; color: var(--muted); }
.dvalue { font-size: 17px; color: var(--ink); }
.dvalue.rx { color: var(--rx); }
.dvalue.tx { color: var(--tx); }
.detailnote { padding: 16px 18px; font-size: 12px; line-height: 1.5; color: var(--muted); }
.avatar { width: 40px; height: 40px; border-radius: 50%; flex: none; display: flex;
  align-items: center; justify-content: center; color: #fff; font-size: 16px; font-weight: 600; }
.avatar.icon { background: #f2f8fb; }
.appicon { width: 28px; height: 28px; object-fit: contain; display: block; }
.appmain { flex: 1; display: flex; flex-direction: column; gap: 7px; min-width: 0; }
.appline { display: flex; align-items: baseline; justify-content: space-between; gap: 10px; }
.appname { font-size: 16px; color: var(--ink); overflow: hidden; text-overflow: ellipsis;
  white-space: nowrap; }
.appmetrics { display: flex; align-items: baseline; gap: 10px; flex: none; }
.appval { font-size: 16px; color: #78909c; flex: none; }
.apprate { min-width: 64px; text-align: right; font-size: 12px; color: #0288d1; flex: none; }
.track { height: 6px; border-radius: 3px; background: var(--line); overflow: hidden; }
.fill { height: 100%; display: flex; min-width: 6px; }
.fillrx { background: var(--cyan); height: 100%; }
.filltx { background: var(--green); height: 100%; }

.bottomnav { display: flex; align-items: center; justify-content: space-around;
  padding: 9px 6px 12px; border-top: 1px solid var(--line); background: #fff; }
.nav { color: var(--muted); display: flex; flex-direction: column; align-items: center; gap: 3px;
  position: relative; padding: 2px 6px; background: none; border: 0; font-family: inherit;
  cursor: pointer; }
.nav.on { color: var(--cyan); }
.navlabel { font-size: 10px; line-height: 1; }
.nav.on .navlabel { font-weight: 600; }
.dot { position: absolute; top: 0; right: 10px; width: 7px; height: 7px;
  border-radius: 50%; background: #ff5252; }

.tabpage { flex: 1; overflow-y: auto; min-height: 60px; }
.pagehead { display: flex; align-items: baseline; justify-content: space-between; gap: 10px;
  padding: 14px 16px 6px; }
.pagetitle { font-size: 19px; font-weight: 600; color: var(--ink-dark); }
.pagesub { font-size: 13px; color: var(--muted); }
.ro { font-size: 11px; color: #0288d1; background: #e6f5fd; border-radius: 10px;
  padding: 3px 9px; }
.notice { margin: 4px 16px 6px; padding: 10px 12px; background: var(--panel);
  border-radius: 10px; font-size: 12px; line-height: 1.5; color: #78909c; }
.secthead { padding: 12px 16px 6px; font-size: 11px; font-weight: 600; letter-spacing: .4px;
  text-transform: uppercase; color: var(--muted); }
.kvgrid { margin: 0 16px 4px; border: 1px solid var(--line); border-radius: 10px; overflow: hidden; }
.kvrow { display: flex; align-items: center; justify-content: space-between; padding: 10px 12px;
  font-size: 14px; color: var(--ink); border-bottom: 1px solid #f2f7fa; }
.kvrow:last-child { border-bottom: 0; }
.kvcol { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
.kvname { font-size: 14px; color: var(--ink); }
.kvhelp { font-size: 11px; color: var(--muted); line-height: 1.4; }
.tabpage > .kvhelp { margin: 2px 16px 6px; }
.kvright { display: flex; align-items: center; gap: 8px; flex: none; }
.kk { color: var(--muted); font-size: 13px; }
.chip { font-size: 12px; padding: 3px 9px; border-radius: 10px; background: #f0f4f7;
  color: #78909c; border: 0; font-family: inherit; }
.perchips { display: flex; gap: 8px; padding: 2px 16px 10px; }
.perchips .chip { padding: 5px 12px; cursor: pointer; }
.perchips .chip:hover { color: #0288d1; }
.chip.on { background: #eaf6d9; color: #6d8a00; }
.linkrow { display: flex; align-items: center; justify-content: space-between; gap: 10px;
  padding: 10px 16px; font-size: 14px; color: var(--ink); border-bottom: 1px solid #f4f8fb; }
.linkname { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.dayrow { display: flex; align-items: center; justify-content: space-between; gap: 10px;
  padding: 11px 16px; font-family: inherit; font-size: 14px; color: var(--ink);
  background: none; border: 0; border-bottom: 1px solid #f4f8fb; width: 100%;
  text-align: left; cursor: pointer; }
.dayrow.static { cursor: default; }
.dayrow:hover:not(.static) { background: var(--panel); }
.dayrow.on { background: #f0f9fe; box-shadow: inset 3px 0 0 var(--cyan); }
.dayval { display: flex; gap: 10px; font-size: 13px; flex: none; }
.dayval .rx { color: var(--rx); }
.dayval .tx { color: var(--tx); }
.dayval .tot { color: #78909c; }
.alertrow { display: flex; gap: 12px; padding: 11px 16px; border-bottom: 1px solid #f4f8fb; }
.atime { font-size: 13px; color: var(--muted); flex: none; width: 42px; }
.abody { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
.akind { font-size: 14px; color: var(--ink); }
.adetail { font-size: 12px; color: var(--muted); }
.note { padding: 14px 16px 20px; font-size: 12px; line-height: 1.5; color: var(--faint); }
.datanote { margin: 6px 16px 8px; padding: 8px 10px; border-radius: 8px;
  background: #fff7e6; color: #8d6e00; font-size: 12px; line-height: 1.4; }
.datanote.error { background: #fdecea; color: #b71c1c; }
.datanote.info { background: #eef7fc; color: #0277bd; }

.topactions { display: flex; align-items: center; gap: 2px; }
.pill.live { gap: 6px; padding: 5px 10px; font-size: 12px; color: var(--ink); }
.pill.live:hover { border-color: var(--cyan); }
.pill.live.stale { color: #a1887f; border-color: #ffe0b2; background: #fffaf2; }
.pill.live.on { color: #0277bd; border-color: var(--cyan); background: #eef7fc; }
.livedot { width: 8px; height: 8px; border-radius: 50%; background: #43a047; flex: none; }
.livedot.off { background: #ffb74d; }
.livelabel { font-size: 12px; white-space: nowrap; }
.livehint { color: var(--muted); line-height: 1.45; }
.livebox { padding: 2px 4px 0; }
.livehead { display: flex; align-items: baseline; gap: 14px; padding: 0 4px 2px; font-size: 13px; }
.livehead .rx { color: var(--rx); }
.livehead .tx { color: var(--tx); }
.livehead .livepeak { margin-left: auto; font-size: 11px; color: var(--muted); }
.liveplot { display: block; width: 100%; height: auto; }
.liveempty { height: 208px; display: flex; align-items: center; justify-content: center;
  padding: 0 18px; text-align: center; font-size: 13px; line-height: 1.5; color: var(--muted); }
.livefoot { padding: 6px 4px 0; font-size: 11px; }
.interpnote { padding: 0 16px 8px; font-size: 11px; text-align: center; }
.scope { display: flex; flex-wrap: wrap; gap: 4px 12px; padding: 2px 6px 4px;
  font-size: 11px; color: var(--muted); }
.scopepart.apps { color: #78909c; }
.slicecover { padding: 10px 16px 14px; font-size: 11px; line-height: 1.5; color: var(--muted); }
.devcontrols { display: flex; gap: 8px; padding: 2px 16px 10px; align-items: center; }
.devcontrols .searchinput { flex: 1; min-width: 0; }
.btn { border: 1px solid #dbe8f0; background: #fff; color: var(--ink); border-radius: 14px;
  padding: 6px 11px; font-family: inherit; font-size: 12px; cursor: pointer; }
.btn:hover:not(:disabled) { border-color: var(--cyan); color: #0288d1; }
.btn:disabled { opacity: .5; cursor: default; }
.btn.primary { background: #e8f6fe; border-color: #b3e2f9; color: #0277bd; }
.chip.btn { padding: 6px 11px; cursor: pointer; }
.chip.btn:hover:not(:disabled) { color: #0288d1; }
.chip.btn:disabled { opacity: .5; cursor: default; }
.devrow { display: flex; align-items: flex-start; justify-content: space-between; gap: 10px;
  padding: 10px 16px; border-bottom: 1px solid #f2f7fa; }
.devmain { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
.devhead { display: flex; align-items: baseline; gap: 9px; min-width: 0; }
.devname { font-size: 15px; color: var(--ink-dark); overflow: hidden; text-overflow: ellipsis;
  white-space: nowrap; }
.devip { font-size: 13px; color: #78909c; flex: none; }
.devmeta { font-size: 11px; color: var(--muted); display: flex; flex-wrap: wrap; gap: 4px; }
.devobs { font-size: 11px; color: #78909c; }
.ssidline { margin: 2px 16px 8px; padding: 8px 11px; background: var(--soft); border-radius: 9px;
  font-size: 11px; line-height: 1.45; color: #78909c; }
.ssidcard { display: flex; align-items: center; gap: 10px; width: calc(100% - 32px);
  margin: 2px 16px 10px; padding: 10px 12px; background: #fff; border: 1px solid #e2eef6;
  border-radius: 12px; font-family: inherit; text-align: left; cursor: pointer; }
.ssidcard:hover { border-color: var(--cyan); }
.ssidbody { flex: 1; overflow-y: auto; padding-bottom: 14px; }
.ssidrow { padding: 10px 16px; border-bottom: 1px solid var(--line); }
.ssidmain { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
.ssidsub { font-size: 11px; color: #78909c; }
.summary { display: grid; grid-template-columns: repeat(4, 1fr); gap: 1px;
  background: var(--line); margin: 2px 16px 8px; border-radius: 10px; overflow: hidden; }
.sumcell { display: flex; flex-direction: column; gap: 3px; background: #fff; padding: 9px 10px; }
.sumlabel { font-size: 10px; color: var(--muted); }
.sumval { font-size: 13px; color: var(--ink); }
.diaglink { display: flex; align-items: center; justify-content: space-between; gap: 12px;
  margin: 4px 16px 10px; padding: 12px 14px; background: #fff; border: 1px solid #e2eef6;
  border-radius: 11px; font-family: inherit; cursor: pointer; text-align: left; }
.diaglink:hover { border-color: var(--cyan); }
.diagtext { display: flex; flex-direction: column; gap: 3px; }
.diagtitle { font-size: 15px; color: var(--ink-dark); }
.diagsub { font-size: 11px; color: var(--muted); }
.formgrid { display: flex; flex-wrap: wrap; gap: 8px 10px; padding: 2px 16px 4px; align-items: flex-end; }
.field { display: flex; flex-direction: column; gap: 3px; font-size: 11px; color: var(--muted); }
.forminput { width: 110px; border: 1px solid #dbe8f0; border-radius: 8px; padding: 6px 8px;
  font-family: inherit; font-size: 13px; color: var(--ink); background: #fff; outline: none; }
.forminput:focus { border-color: var(--cyan); }
.buttonrow { display: flex; flex-wrap: wrap; gap: 8px; padding: 10px 16px 6px; }
.quickrow { display: grid; grid-template-columns: 1fr 1fr; gap: 8px;
  padding: 8px 12px; border-bottom: 1px solid #e9f1f6; flex: none; }
.quickcard { display: flex; align-items: center; gap: 9px; padding: 9px 10px;
  background: #fff; border: 1px solid #e2eef6; border-radius: 11px; font-family: inherit;
  text-align: left; cursor: pointer; min-width: 0; color: var(--ink); }
.quickcard:hover { border-color: var(--cyan); }
.qicon { width: 26px; height: 26px; border-radius: 8px; background: var(--soft);
  display: flex; align-items: center; justify-content: center; color: var(--rx); flex: none; }
.qtext { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
.qtitle { font-size: 12px; font-weight: 600; color: var(--ink-dark); }
.qsub { font-size: 11px; color: #78909c; white-space: nowrap; overflow: hidden;
  text-overflow: ellipsis; }
.qsub2 { font-size: 10px; color: var(--muted); white-space: nowrap; overflow: hidden;
  text-overflow: ellipsis; }
.qchev { color: var(--faint); font-size: 18px; line-height: 1; flex: none; }
.qbar { height: 4px; border-radius: 2px; background: var(--line); overflow: hidden;
  margin-top: 3px; }
.qbar.big { height: 8px; border-radius: 4px; }
.qfill { height: 100%; background: var(--cyan); border-radius: 2px; }
.qfill.warn { background: #ffa726; }
.qfill.over { background: #ef5350; }
.qpreview { margin: 12px 16px 6px; }
.qpct { display: flex; justify-content: space-between; font-size: 12px;
  color: var(--muted); margin-bottom: 5px; gap: 10px; }
.quickpage { position: fixed; inset: 0; z-index: 30; background: #fff;
  display: flex; flex-direction: column; overflow: hidden; }
.quickpage .detailbar { border-bottom: 1px solid #e2eef6; padding: 12px 14px 10px; }
.quickpage .detailtitle { flex: 1; }
.msgwrap { padding: 0 16px; flex: none; }
.msgwrap .datanote { margin: 6px 0 8px; }
.quickpage .formgrid, .quickpage .perchips, .quickpage .buttonrow, .quickpage .notice { flex: none; }
.perchips.flush { padding: 0; }
.tracklist { flex: 1; overflow-y: auto; min-height: 80px; border-top: 1px solid var(--line); }
.trackrow { display: flex; align-items: center; gap: 12px; padding: 9px 16px;
  border-bottom: 1px solid var(--line); }
.trackrow .avatar { width: 32px; height: 32px; font-size: 14px; }
.trackname { flex: 1; min-width: 0; font-size: 14px; color: var(--ink);
  overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.toggle { font-size: 12px; padding: 5px 12px; border-radius: 12px; border: 0;
  font-family: inherit; cursor: pointer; flex: none; }
.toggle.on { background: #eaf6d9; color: #6d8a00; }
.toggle.off { background: #f0f4f7; color: #78909c; }
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static RENDERS: AtomicUsize = AtomicUsize::new(0);
    static PAGE_RENDERS: AtomicUsize = AtomicUsize::new(0);

    fn sample(epoch: f64, rx_bps: f64) -> LiveSample {
        LiveSample { epoch, rx_bps, tx_bps: rx_bps / 2.0 }
    }

    /// Page minimale : un signal d'échantillons et le graphe en direct.
    fn probe_page() -> Element {
        let mut samples = use_signal(Vec::<LiveSample>::new);
        let mut live = use_signal(|| data::LiveRate {
            measured: "12:00:02".to_string(),
            age_s: Some(1),
            ..Default::default()
        });
        let round = PAGE_RENDERS.fetch_add(1, Ordering::SeqCst);
        use_hook(move || {
            if round == 0 {
                spawn(async move {
                    let now = now_epoch();
                    samples.set(vec![sample(now - 10.0, 1_000.0), sample(now - 5.0, 2_000.0)]);
                    live.set(data::LiveRate {
                        rx_bps: 1_000.0,
                        tx_bps: 500.0,
                        measured: "12:00:04".to_string(),
                        age_s: Some(1),
                        ..Default::default()
                    });
                });
            }
        });
        rsx! {
            LiveChart {
                samples: samples,
                live: live,
                show_rx: true,
                show_tx: true,
            }
        }
    }

    #[test]
    fn live_updates_only_rerender_their_widgets() {
        PAGE_RENDERS.store(0, Ordering::SeqCst);
        let mut dom = VirtualDom::new(probe_page);
        dom.rebuild_in_place();
        assert_eq!(PAGE_RENDERS.load(Ordering::SeqCst), 1, "rendu initial");

        // Un échantillon et un débit de plus : seuls les widgets du direct
        // doivent se réafficher, pas la page.
        dom.render_immediate_to_vec();
        dom.render_immediate_to_vec();
        assert_eq!(
            PAGE_RENDERS.load(Ordering::SeqCst),
            1,
            "les débits en direct ne doivent pas réafficher la page"
        );
    }

    #[test]
    fn the_ring_dashes_out_when_vnstat_is_missing() {
        let ring = ring_geometry(4_000, 1_000, true);
        assert_eq!(ring.value, "—", "pas de zéro trompeur");
        assert_eq!(ring.unit, "");
        assert_eq!(ring.rx_share, 0.25, "la part reçue reste calculable");
        assert!((ring.cyan_len + ring.green_len - ring.circumference).abs() < 1e-6);

        let ring = ring_geometry(4_000, 1_000, false);
        assert_eq!(ring.value, "3,9");
        assert_eq!(ring.unit, "Ko");

        // Volume nul : pas de division par zéro, anneau vide.
        let ring = ring_geometry(0, 0, false);
        assert_eq!(ring.rx_share, 0.0);
        assert_eq!(ring.cyan_len, 0.0);
        assert_eq!(ring.green_len, ring.circumference);
    }

    #[test]
    fn live_state_reads_the_rate_and_flags_stale_data() {
        let fresh = data::LiveRate {
            rx_bps: 1_000.0,
            tx_bps: 500.0,
            measured: "12:00:02".to_string(),
            age_s: Some(2),
            ..Default::default()
        };
        let state = LiveState::of(&fresh);
        assert!(state.ok);
        assert_eq!(state.text, fmt_rate(1_500.0));
        assert!(state.tip.contains("il y a 2 s"), "{}", state.tip);

        let stale = data::LiveRate {
            measured: "11:00:00".to_string(),
            age_s: Some(42),
            ..Default::default()
        };
        let state = LiveState::of(&stale);
        assert!(!state.ok);
        assert_eq!(state.text, "Débit périmé");
        assert!(state.tip.contains("il y a 42 s"), "{}", state.tip);

        let broken = data::LiveRate {
            error: "live-rate.json illisible".to_string(),
            ..Default::default()
        };
        let state = LiveState::of(&broken);
        assert!(!state.ok);
        assert_eq!(state.text, "Direct indisponible");
        assert_eq!(state.tip, "live-rate.json illisible");

        // Aucune mesure : ni heure ni âge.
        let state = LiveState::of(&data::LiveRate::default());
        assert!(!state.ok);
        assert!(state.tip.contains("Aucune heure de mesure"), "{}", state.tip);
    }

    #[test]
    fn live_plot_keeps_the_window_and_clamps_the_scale() {
        let plot = LivePlot::new(
            vec![
                sample(900.0, 1.0),
                sample(1200.0, 10.0),
                sample(1100.0, 20.0),
            ],
            1000.0,
        );
        assert_eq!(plot.points.len(), 2, "les mesures hors fenêtre sont écartées");
        assert_eq!(plot.points[0].epoch, 1100.0, "les mesures sont remises dans l'ordre");
        assert_eq!(plot.points[1].epoch, 1200.0);
        assert_eq!(plot.max, 20.0);
        assert_eq!(plot.y(0.0), 4.0 + (LIVE_H - 8.0));
        assert_eq!(plot.y(20.0), 4.0);
        assert_eq!(plot.y(2000.0), 4.0, "au-delà du pic, on reste dans le cadre");

        let path = plot.path(|item| item.rx_bps);
        assert_eq!(path.matches('M').count(), 1);
        assert_eq!(path.matches('L').count(), 1);
    }

    #[test]
    fn an_empty_plot_still_has_a_scale() {
        let plot = LivePlot::new(Vec::new(), 1000.0);
        assert_eq!(plot.max, 1.0, "pas de division par zéro");
        assert!(plot.path(|item| item.rx_bps).is_empty());
        assert!(plot.y(0.0).is_finite());
    }

    /// Sonde de rendu : après le premier rendu elle écrit deux fois la même
    /// valeur puis une valeur différente, et compte les rendus.
    fn probe() -> Element {
        let mut flag = use_signal(|| false);
        let mut text = use_signal(|| "0".to_string());
        let round = RENDERS.fetch_add(1, Ordering::SeqCst);
        use_hook(move || {
            if round == 0 {
                // Une tâche s'exécute hors du rendu, comme la boucle d'état.
                spawn(async move {
                    publish(&mut flag, false);
                    publish(&mut text, "0".to_string());
                    publish(&mut flag, true);
                });
            }
        });
        rsx! {
            div { "{flag()} {text()}" }
        }
    }

    #[test]
    fn publish_only_rerenders_when_the_value_changes() {
        RENDERS.store(0, Ordering::SeqCst);
        let mut dom = VirtualDom::new(probe);
        dom.rebuild_in_place();
        assert_eq!(RENDERS.load(Ordering::SeqCst), 1, "rendu initial");

        // Les deux écritures identiques ne doivent rien salir ; la troisième,
        // différente, provoque exactement un rendu de plus.
        dom.render_immediate_to_vec();
        assert_eq!(
            RENDERS.load(Ordering::SeqCst),
            2,
            "seule la valeur qui change doit provoquer un rendu"
        );

        dom.render_immediate_to_vec();
        assert_eq!(RENDERS.load(Ordering::SeqCst), 2, "plus rien à rendre ensuite");
    }
}
