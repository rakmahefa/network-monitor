//! Interface façon GlassWire, en Dioxus + Rust.

use dioxus::desktop::tao::dpi::LogicalSize;
use dioxus::desktop::{Config, WindowBuilder};
use dioxus::prelude::*;
use std::time::Duration;

mod data;
mod icons;
use data::{fmt_bytes, Snapshot};

const CHART_H: f64 = 168.0;
const CYAN: &str = "#29b6f6";
const GREEN: &str = "#b5e61d";
const INK: &str = "#546e7a";
const MUTED: &str = "#90a4ae";

fn main() {
    dioxus::LaunchBuilder::new()
        .with_cfg(
            Config::new()
                .with_menu(None)
                .with_window(
                WindowBuilder::new()
                    .with_title("Network Monitor")
                    .with_inner_size(LogicalSize::new(440.0, 920.0))
                    .with_min_inner_size(LogicalSize::new(360.0, 640.0)),
            ),
        )
        .launch(App);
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

#[component]
fn App() -> Element {
    let handle = use_hook(data::spawn);
    let view = handle.view.clone();
    let mut snap = use_signal(Snapshot::default);
    let mut mode = use_signal(|| "Jour".to_string());
    let mut iface_menu = use_signal(|| false);
    let mut search_open = use_signal(|| false);
    let mut query = use_signal(String::new);
    let mut show_rx = use_signal(|| true);
    let mut show_tx = use_signal(|| true);
    let mut selected_bin = use_signal(|| None::<usize>);
    let mut open_app = use_signal(|| None::<String>);

    use_future(move || {
        let shared = handle.snap.clone();
        async move {
            loop {
                let current = shared.lock().unwrap().clone();
                snap.set(current);
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    });

    let snapshot = snap();
    let total = snapshot.period_total();
    let top_app = snapshot
        .apps
        .iter()
        .map(|app| app.rx + app.tx)
        .max()
        .unwrap_or(0)
        .max(1);

    let buckets = if mode() == "Mois" {
        snapshot.months.clone()
    } else {
        snapshot.bins.clone()
    };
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

    let (ring_value, ring_unit) = split_amount(&fmt_bytes(total));
    let circumference = 2.0 * std::f64::consts::PI * 52.0;
    let rx_share = if total > 0 { snapshot.period_rx as f64 / total as f64 } else { 0.0 };
    let cyan_len = circumference * rx_share;
    let green_len = circumference * (1.0 - rx_share);

    let x_labels: Vec<String> = if buckets.is_empty() {
        vec!["—".to_string()]
    } else {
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

    let month_total = snapshot
        .months
        .last()
        .map(|month| month.rx + month.tx)
        .unwrap_or(0);

    // Recherche : filtre sur le nom des applications.
    let needle = query().trim().to_lowercase();
    let visible: Vec<data::AppUse> = snapshot
        .apps
        .iter()
        .filter(|app| needle.is_empty() || app.name.to_lowercase().contains(&needle))
        .take(if needle.is_empty() { 6 } else { 24 })
        .cloned()
        .collect();
    let ring_title = format!(
        "{} au total — reçu {} ({:.0} %), envoyé {} ({:.0} %)",
        fmt_bytes(total),
        fmt_bytes(snapshot.period_rx),
        rx_share * 100.0,
        fmt_bytes(snapshot.period_tx),
        (1.0 - rx_share) * 100.0
    );

    let search_class = if search_open() { "iconbtn on" } else { "iconbtn" };

    // Page détail d'une application : rang, parts et volumes de la période.
    let app_page = open_app().and_then(|name| {
        let rank = snapshot.apps.iter().position(|app| app.name == name)?;
        let app = &snapshot.apps[rank];
        let energy = app.rx + app.tx;
        let share = if total > 0 {
            energy as f64 / total as f64 * 100.0
        } else {
            0.0
        };
        let biggest = energy as f64 / top_app as f64 * 100.0;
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
    let bin_pick: Option<(String, u64, u64, u64, String)> = selected_bin().and_then(|index| {
        buckets.get(index).map(|bucket| {
            let start: u32 = bucket.label.trim_end_matches('h').parse().unwrap_or(0);
            let title = if bucket.label.ends_with('h') {
                format!("Tranche {:02}:00 → {:02}:00", start, (start + 3) % 24)
            } else {
                bucket.label.clone()
            };
            let energy = bucket.rx + bucket.tx;
            let share = if total > 0 {
                energy as f64 / total as f64 * 100.0
            } else {
                0.0
            };
            (title, bucket.rx, bucket.tx, energy, format!("{share:.0} %"))
        })
    });    let view_prev = view.clone();
    let view_next = view.clone();
    let view_all = view.clone();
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
    let apps_title = if snapshot.apps_total == 1 {
        "1 application suivie".to_string()
    } else {
        format!("{} applications suivies", snapshot.apps_total)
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
                        div { class: "detaildate", "{snapshot.date_label}" }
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
                            span { class: "dlabel", "Part de la période" }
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
                        "Ces chiffres couvrent le {snapshot.date_label}. L'historique par application n'existe pas encore : le helper KDE ne donne que l'instant présent."
                    }
                }
            }

            // En-tête
            div { class: "topbar",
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
                div { class: "title", "title": "Network Monitor — trafic réseau", "Network Monitor" }
                button { class: "pill", aria_label: "Activité", "title": "Activité réseau en direct",
                    svg { view_box: "0 0 48 24", width: "42", height: "22", fill: "none",
                        stroke: CYAN, stroke_width: "2", stroke_linecap: "round",
                        path { d: "M2 20 L10 20 L14 8 L18 20 L22 20" }
                        path { d: "M22 20 L28 20 L32 4 L36 20 L46 20", stroke: GREEN }
                    }
                }
            }

            if search_open() {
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

            // Sélecteurs
            div { class: "controls",
                button { class: "select", "title": "Période du graphique : jour ou mois", onclick: move |_| {
                    let next = if mode() == "Jour" { "Mois" } else { "Jour" };
                    mode.set(next.to_string());
                },
                    "{mode()}"
                    svg { view_box: "0 0 24 24", width: "18", height: "18", fill: MUTED,
                        polygon { points: "6,9 18,9 12,16" }
                    }
                }
                div { class: "ifacepick",
                    button { class: "select", "title": "Interface réseau filtrée", onclick: move |_| {
                        let open = iface_menu();
                        iface_menu.set(!open);
                    },
                        "{snapshot.iface}"
                        svg { view_box: "0 0 24 24", width: "18", height: "18", fill: MUTED,
                            polygon { points: "6,9 18,9 12,16" }
                        }
                    }
                    if iface_menu() {
                        div { class: "menu",
                            button { class: "menuitem", "title": "Graphique sur toutes les interfaces", onclick: move |_| {
                                view_all.lock().unwrap().iface = None;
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
                                            view_item.lock().unwrap().iface = Some(name.clone());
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

            // Graphique
            div { class: "chartcard",
                div { class: "datebar",
                    span { class: "bell", "title": "{alert_title}",
                        svg { view_box: "0 0 24 24", width: "17", height: "17", fill: "none",
                            stroke: MUTED, stroke_width: "1.7", stroke_linecap: "round",
                            path { d: "M18 8a6 6 0 1 0-12 0c0 7-3 9-3 9h18s-3-2-3-9" }
                            path { d: "M13.7 21a2 2 0 0 1-3.4 0" }
                        }
                        if snapshot.alerts > 0 {
                            span { "{snapshot.alerts}" }
                        }
                    }
                    button { class: "arrow", aria_label: "Jour précédent", "title": "Jour précédent",
                        disabled: !can_go_back,
                        onclick: move |_| {
                            view_prev.lock().unwrap().day_offset += 1;
                        },
                        svg { view_box: "0 0 24 24", width: "18", height: "18", fill: "none",
                            stroke: MUTED, stroke_width: "1.8", stroke_linecap: "round",
                            polyline { points: "15,5 8,12 15,19" }
                        }
                    }
                    span { class: "date", "title": "Jour affiché dans le graphique", "{snapshot.date_label}" }
                    if can_go_next {
                        button { class: "arrow", aria_label: "Jour suivant", "title": "Jour suivant",
                            onclick: move |_| {
                                let mut guard = view_next.lock().unwrap();
                                guard.day_offset = (guard.day_offset - 1).max(0);
                            },
                            svg { view_box: "0 0 24 24", width: "18", height: "18", fill: "none",
                                stroke: MUTED, stroke_width: "1.8", stroke_linecap: "round",
                                polyline { points: "9,5 16,12 9,19" }
                            }
                        }
                    }
                }
                div { class: "chart",
                    div { class: "ymax", "title": "Pic de la période : {fmt_bytes(max)}", "{fmt_bytes(max)}" }
                    div { class: "bars",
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
                                    button { class: if Some(index) == selected_bin() { "bar on" } else { "bar" },
                                        "title": "{row}",
                                        onclick: move |_| {
                                            let current = selected_bin();
                                            selected_bin.set(if current == Some(index) { None } else { Some(index) });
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
            }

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
                        span { class: "share", "{bin_share} de la période" }
                    }
                }
            }

            // Chiffres du jour
            div { class: "statsrow",
                div { class: "stat",
                    svg { view_box: "0 0 24 24", width: "18", height: "18", fill: "none",
                        stroke: CYAN, stroke_width: "2", stroke_linecap: "round",
                        line { x1: "12", y1: "4", x2: "12", y2: "20" }
                        polyline { points: "6,14 12,20 18,14" }
                    }
                    div { class: "val", "title": "Reçu sur la période affichée", "{fmt_bytes(snapshot.period_rx)}" }
                }
                div { class: "stat",
                    svg { view_box: "0 0 24 24", width: "18", height: "18", fill: "none",
                        stroke: GREEN, stroke_width: "2.2", stroke_linecap: "round",
                        line { x1: "12", y1: "20", x2: "12", y2: "4" }
                        polyline { points: "6,10 12,4 18,10" }
                    }
                    div { class: "val", "title": "Envoyé sur la période affichée", "{fmt_bytes(snapshot.period_tx)}" }
                }
                div { class: "stat ringcell", "title": "{ring_title}",
                    svg { view_box: "0 0 120 120", class: "ring", "title": "{ring_title}", width: "112", height: "112",
                        circle { cx: "60", cy: "60", r: "52", fill: "none", stroke: "#dceef7",
                            stroke_width: "9" }
                        circle { cx: "60", cy: "60", r: "52", fill: "none", stroke: CYAN,
                            stroke_width: "9", stroke_linecap: "butt",
                            transform: "rotate(-90 60 60)",
                            stroke_dasharray: "{cyan_len:.1} {circumference:.1}",
                            stroke_dashoffset: "0" }
                        circle { cx: "60", cy: "60", r: "52", fill: "none", stroke: GREEN,
                            stroke_width: "9", stroke_linecap: "butt",
                            transform: "rotate(-90 60 60)",
                            stroke_dasharray: "{green_len:.1} {circumference:.1}",
                            stroke_dashoffset: "-{cyan_len:.1}" }
                        text { x: "60", y: "58", text_anchor: "middle", fill: INK,
                            font_size: "23", font_weight: "600", "{ring_value}" }
                        text { x: "60", y: "74", text_anchor: "middle", fill: MUTED,
                            font_size: "11", "{ring_unit}" }
                    }
                }
                div { class: "stat",
                    svg { view_box: "0 0 24 24", width: "19", height: "19", fill: "none",
                        stroke: "#b0bec5", stroke_width: "1.7", stroke_linecap: "round",
                        path { d: "M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8z" }
                        path { d: "M4 21c0-4 3.6-6 8-6s8 2 8 6" }
                        path { d: "M9 21c0-2 1.4-3.4 3-3.4s3 1.4 3 3.4" }
                    }
                    div { class: "val", "title": "{apps_title}", "{snapshot.apps_total}" }
                }
                div { class: "stat",
                    svg { view_box: "0 0 24 24", width: "19", height: "19", fill: "none",
                        stroke: "#b0bec5", stroke_width: "1.7", stroke_linecap: "round",
                        path { d: "M2 8.8a16 16 0 0 1 20 0" }
                        path { d: "M5 12.4a11 11 0 0 1 14 0" }
                        path { d: "M8.5 16a6 6 0 0 1 7 0" }
                        circle { cx: "12", cy: "19.5", r: "1.2", fill: "#b0bec5", stroke: "none" }
                    }
                    div { class: "val", "title": "Total du mois en cours", "{fmt_bytes(month_total)}" }
                }
            }

            // Applications
            div { class: "applist",
                if visible.is_empty() {
                    div { class: "empty",
                        if needle.is_empty() {
                            "En attente du trafic par application…"
                        } else {
                            "Aucune application ne correspond."
                        }
                    }
                }
                for app in visible.iter() {
                    {
                        let energy = app.rx + app.tx;
                        let share = (energy as f64 / top_app as f64).clamp(0.04, 1.0);
                        let tx_part = if energy > 0 { app.tx as f64 / energy as f64 } else { 0.0 };
                        let track_tip = format!(
                            "{:.0} % envoyé, {:.0} % reçu",
                            tx_part * 100.0,
                            (1.0 - tx_part) * 100.0
                        );
                        let open_name = app.name.clone();
                        let app_tip = format!(
                            "{} · reçu {} · envoyé {} · {:.0} % du plus gros usage",
                            app.name,
                            fmt_bytes(app.rx),
                            fmt_bytes(app.tx),
                            share * 100.0
                        );
                        rsx! {
                            div { class: "approw", "title": "{app_tip}",
                                onclick: move |_| open_app.set(Some(open_name.clone())),
                                if let Some(icon) = app.icon.clone() {
                                    div { class: "avatar icon",
                                        img { class: "appicon", src: "{icon}", alt: "{app.name}", "title": "{app.name}" }
                                    }
                                } else {
                                    div { class: "avatar", style: "background: {avatar_color(&app.name)}", "{monogram(&app.name)}" }
                                }
                                div { class: "appmain",
                                    div { class: "appline",
                                        span { class: "appname", "title": "{app.name}", "{app.name}" }
                                        span { class: "appval",
                                            "title": "Reçu {fmt_bytes(app.rx)} · envoyé {fmt_bytes(app.tx)}",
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
                }
            }

            // Barre de navigation
            div { class: "bottomnav",
                span { class: "nav on", "title": "Vue d'ensemble",
                    svg { view_box: "0 0 24 24", width: "26", height: "26", fill: "none",
                        stroke: "currentColor", stroke_width: "1.9", stroke_linecap: "round",
                        path { d: "M20 12a8 8 0 1 1-2.3-5.6" }
                        polyline { points: "20,3 20,8 15,8" }
                    }
                }
                span { class: "nav", "title": "Pare-feu — non géré par cette application",
                    svg { view_box: "0 0 24 24", width: "26", height: "26", fill: "none",
                        stroke: "currentColor", stroke_width: "1.7", stroke_linecap: "round",
                        path { d: "M12 3l8 3v6c0 5-3.4 8.4-8 9.7C7.4 20.4 4 17 4 12V6z" }
                    }
                }
                span { class: "nav", "title": "Historique jour et mois",
                    svg { view_box: "0 0 24 24", width: "26", height: "26", fill: "none",
                        stroke: "currentColor", stroke_width: "1.7", stroke_linecap: "round",
                        circle { cx: "12", cy: "13", r: "8" }
                        polyline { points: "12,9 12,13 15,15" }
                        line { x1: "9", y1: "2.5", x2: "15", y2: "2.5" }
                    }
                }
                span { class: "nav bellnav", "title": "{alert_title}",
                    svg { view_box: "0 0 24 24", width: "26", height: "26", fill: "none",
                        stroke: "currentColor", stroke_width: "1.7", stroke_linecap: "round",
                        path { d: "M18 8a6 6 0 1 0-12 0c0 7-3 9-3 9h18s-3-2-3-9" }
                        path { d: "M13.7 21a2 2 0 0 1-3.4 0" }
                    }
                    if snapshot.alerts > 0 {
                        span { class: "dot" }
                    }
                }
                span { class: "nav", "title": "Applications",
                    svg { view_box: "0 0 24 24", width: "26", height: "26", fill: "none",
                        stroke: "currentColor", stroke_width: "1.9", stroke_linecap: "round",
                        line { x1: "4", y1: "7", x2: "20", y2: "7" }
                        line { x1: "4", y1: "12", x2: "20", y2: "12" }
                        line { x1: "4", y1: "17", x2: "20", y2: "17" }
                    }
                }
            }
        }
    }
}

const CSS: &str = r#"
* { box-sizing: border-box; margin: 0; padding: 0; }
html, body { height: 100%; }
body { background: #fff; color: #546e7a;
  font-family: "Noto Sans", "Cantarell", "Segoe UI", system-ui, sans-serif;
  -webkit-font-smoothing: antialiased; }
.app { display: flex; flex-direction: column; height: 100vh; overflow: hidden; }

.topbar { display: flex; align-items: center; justify-content: space-between;
  padding: 14px 16px 8px; background: #f3fafd; }
.title { font-size: 21px; font-weight: 600; color: #546e7a; letter-spacing: .2px; }
.iconbtn { width: 36px; height: 34px; display: flex; align-items: center;
  justify-content: center; color: #8fa8b8; background: none; border: 0; cursor: pointer; }
.iconbtn.on { color: #29b6f6; }
.searchbar { display: flex; align-items: center; gap: 8px; padding: 2px 16px 10px;
  background: #f3fafd; border-bottom: 1px solid #e2eef6; }
.searchinput { flex: 1; min-width: 0; border: 1px solid #dbe8f0; border-radius: 16px;
  padding: 7px 14px; font-family: inherit; font-size: 14px; color: #546e7a;
  background: #fff; outline: none; }
.searchinput:focus { border-color: #29b6f6; }
.clear { background: none; border: 0; font-size: 22px; line-height: 1; color: #90a4ae;
  cursor: pointer; padding: 0 4px; font-family: inherit; }
.ifacepick { position: relative; }
.menu { position: absolute; right: 0; top: 130%; z-index: 5; min-width: 190px;
  background: #fff; border: 1px solid #e2eef6; border-radius: 10px;
  box-shadow: 0 8px 22px rgba(84,110,122,.16); padding: 4px;
  display: flex; flex-direction: column; }
.menuitem { background: none; border: 0; text-align: left; font-family: inherit;
  font-size: 14px; color: #546e7a; padding: 8px 10px; border-radius: 7px;
  cursor: pointer; white-space: nowrap; }
.menuitem:hover { background: #f0f8fc; }
.pill { border: 1px solid #dbe8f0; background: #fff; border-radius: 18px;
  padding: 4px 12px; display: flex; align-items: center; cursor: default; }
.iconbtn:hover { color: #29b6f6; }
.select:hover { color: #29b6f6; }
.pill:hover { border-color: #29b6f6; }
.arrow:hover:not(:disabled) { color: #29b6f6; }
.approw:hover { background: #f7fbfd; }
.nav:hover { color: #607d8b; }

.controls { display: flex; align-items: center; justify-content: space-between;
  padding: 4px 18px 12px; background: #f3fafd; border-bottom: 1px solid #e2eef6; }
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
.ymax { position: absolute; top: 2px; left: 2px; font-size: 11px; color: #90a4ae; }
.bars { display: flex; align-items: flex-end; justify-content: space-around;
  gap: 8px; height: 100%; padding-top: 26px; }
.bar { flex: 0 0 24px; display: flex; flex-direction: column; justify-content: flex-end;
  align-items: center; height: 100%; position: relative; background: none; border: 0;
  padding: 0; cursor: pointer; }
.bar.on .stack { outline: 2px solid #ffb74d; outline-offset: 2px; }
.bininfo { display: flex; flex-direction: column; gap: 5px; padding: 9px 16px 10px;
  background: #f7fbfd; border-bottom: 1px solid #e6eff5; font-size: 13px;
  color: #607d8b; }
.binhead { display: flex; align-items: center; justify-content: space-between; }
.bintitle { font-weight: 600; color: #455a64; }
.binclose { background: none; border: 0; font-size: 18px; line-height: 1; padding: 0 2px;
  color: #90a4ae; cursor: pointer; }
.binclose:hover { color: #546e7a; }
.binvals { display: flex; flex-wrap: wrap; gap: 14px; }
.binvals .rx { color: #0298d8; }
.binvals .tx { color: #7f9c00; }
.binvals .share { color: #90a4ae; }
.stack { width: 20px; border-radius: 10px; overflow: hidden; display: flex;
  flex-direction: column; justify-content: flex-end; }
.stack .rx { background: #29b6f6; width: 100%; }
.stack .tx { background: #b5e61d; width: 100%; }
.marker { width: 11px; height: 11px; border-radius: 50%; background: #f4511e;
  position: absolute; top: 12px; z-index: 2; }
.legend { display: flex; gap: 18px; justify-content: center; padding: 2px 0 9px; }
.legbtn { background: none; border: 0; font-family: inherit; font-size: 12px;
  color: #607d8b; display: flex; align-items: center; gap: 6px; cursor: pointer;
  padding: 2px 4px; border-radius: 6px; }
.legbtn:hover { background: #eef7fc; }
.legbtn.off { opacity: .45; text-decoration: line-through; }
.swatch { width: 10px; height: 10px; border-radius: 3px; }
.swatch.rx { background: #29b6f6; }
.swatch.tx { background: #b5e61d; }
.xlabels { display: flex; justify-content: space-between; font-size: 11px;
  color: #90a4ae; padding: 8px 6px 2px; }

.statsrow { display: grid; grid-template-columns: 1fr 1fr 1.2fr 1fr 1fr;
  align-items: center; padding: 10px 6px; border-bottom: 1px solid #e9f1f6; }
.stat { display: flex; flex-direction: column; align-items: center; gap: 4px; }
.stat .val { font-size: 14px; color: #546e7a; }
.ringcell { gap: 0; }
.ring { display: block; }

.applist { flex: 1; overflow-y: auto; min-height: 60px; }
.empty { padding: 28px 18px; color: #b0bec5; font-size: 14px; text-align: center; }
.approw { display: flex; align-items: center; gap: 14px; padding: 11px 16px;
  cursor: pointer; }
.detailpage { position: fixed; inset: 0; z-index: 20; background: #fff;
  display: flex; flex-direction: column; overflow-y: auto; }
.detailbar { display: flex; align-items: center; gap: 10px; padding: 12px 14px 8px;
  background: #f3fafd; color: #8fa8b8; }
.detailtitle { font-size: 15px; font-weight: 600; color: #546e7a; }
.detailhead { display: flex; flex-direction: column; align-items: center; gap: 8px;
  padding: 18px 18px 14px; border-bottom: 1px solid #eef4f7; }
.detailhead .avatar { width: 64px; height: 64px; font-size: 26px; }
.appicon.big { width: 44px; height: 44px; }
.detailname { font-size: 19px; font-weight: 600; color: #455a64; text-align: center; }
.detaildate { font-size: 13px; color: #90a4ae; }
.detailgrid { display: grid; grid-template-columns: 1fr 1fr; gap: 1px; background: #eef4f7; }
.dcell { background: #fff; padding: 14px 16px; display: flex; flex-direction: column; gap: 4px; }
.dlabel { font-size: 12px; color: #90a4ae; }
.dvalue { font-size: 17px; color: #546e7a; }
.dvalue.rx { color: #0298d8; }
.dvalue.tx { color: #7f9c00; }
.detailnote { padding: 16px 18px; font-size: 12px; line-height: 1.5; color: #90a4ae; }
.avatar { width: 40px; height: 40px; border-radius: 50%; flex: none; display: flex;
  align-items: center; justify-content: center; color: #fff; font-size: 16px; font-weight: 600; }
.avatar.icon { background: #f2f8fb; }
.appicon { width: 28px; height: 28px; object-fit: contain; display: block; }
.appmain { flex: 1; display: flex; flex-direction: column; gap: 7px; min-width: 0; }
.appline { display: flex; align-items: baseline; justify-content: space-between; gap: 10px; }
.appname { font-size: 16px; color: #546e7a; overflow: hidden; text-overflow: ellipsis;
  white-space: nowrap; }
.appval { font-size: 16px; color: #78909c; flex: none; }
.track { height: 6px; border-radius: 3px; background: #eef4f7; overflow: hidden; }
.fill { height: 100%; display: flex; min-width: 6px; }
.fillrx { background: #29b6f6; height: 100%; }
.filltx { background: #b5e61d; height: 100%; }

.bottomnav { display: flex; align-items: center; justify-content: space-around;
  padding: 9px 6px 12px; border-top: 1px solid #eef4f7; background: #fff; }
.nav { color: #90a4ae; display: flex; position: relative; padding: 2px 6px; }
.nav.on { color: #29b6f6; }
.dot { position: absolute; top: 0; right: 2px; width: 7px; height: 7px;
  border-radius: 50%; background: #ff5252; }
"#;
