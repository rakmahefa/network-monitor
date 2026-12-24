# Architecture Android

## Vue d'ensemble

Network Monitor conserve **une seule interface** : le binaire Rust Dioxus de
`network-monitor-ui/`. Sur Android, il est construit avec la feature Cargo
`mobile` (`--no-default-features --features mobile`) et lancé par
`MainActivity` (WryActivity). La couche Rust reste responsable de :

- l'affichage et les interactions ;
- la boucle de rafraîchissement (`data::spawn`, toutes les 5 s) ;
- le fil des actions (`companion::start_action`, `running_label`,
  `take_report`) ;
- les tests de bureau.

La couche Kotlin située dans `android/` remplace le compagnon Python pour :

- la collecte et l'agrégation des données locales ;
- la lecture/écriture des contrats JSON ;
- la validation et l'exécution des actions ;
- les icônes d'applications.

## Flux de données

```text
data::spawn (fil Rust, toutes les 5 s)
  │
  ├─ data::collect(view)
  │     └─ [Android] android::snapshot(view)
  │             └─ JNI NetworkMonitorPlugin.snapshotJson(viewJson)
  │                     ├─ AndroidCollector.collect(view)
  │                     │     ├─ échantillonne les compteurs
  │                     │     ├─ met à jour les contrats dans filesDir
  │                     │     └─ agrège le snapshot
  │                     └─ retourne un JSON identique à data::Snapshot
  │
  ├─ companion::running_label()
  └─ companion::take_report()
        └─ [Android] NetworkMonitorPlugin.executeActionJson(argsJson)
                ├─ alerts --save / --test / --clear
                ├─ tracking --save
                ├─ quota --save
                └─ devices --write [--scan]
```

Le snapshot Kotlin est désérialisé dans `data::Snapshot` (dérive
`serde::Deserialize`, `#[serde(default)]` sur les structures). Tous les champs
déjà utilisés par l'interface sont fournis ; un champ manquant retombe sur sa
valeur par défaut, jamais sur une panique.

## Pont JNI

Le module Rust `src/android.rs` (compilé seulement sur `target_os = "android"`)
déclare le pont avec la macro Dioxus/Manganis :

```rust
#[manganis::ffi("../android")]
extern "Kotlin" {
    pub type NetworkMonitorPlugin;

    pub fn snapshot_json(this: &NetworkMonitorPlugin, view_json: String) -> String;
    pub fn read_settings_json(this: &NetworkMonitorPlugin) -> String;
    pub fn execute_action_json(this: &NetworkMonitorPlugin, args_json: String) -> String;
    pub fn read_icon_json(this: &NetworkMonitorPlugin, name: String) -> String;
    pub fn take_open_target_json(this: &NetworkMonitorPlugin) -> String;
}
```

Correspondance JNI générée par la macro :

| Méthode Rust | Méthode Kotlin | Signature JNI |
| --- | --- | --- |
| `snapshot_json` | `snapshotJson(String)` | `(Ljava/lang/String;)Ljava/lang/String;` |
| `read_settings_json` | `readSettingsJson()` | `()Ljava/lang/String;` |
| `execute_action_json` | `executeActionJson(String)` | `(Ljava/lang/String;)Ljava/lang/String;` |
| `read_icon_json` | `readIconJson(String)` | `(Ljava/lang/String;)Ljava/lang/String;` |
| `take_open_target_json` | `takeOpenTargetJson()` | `()Ljava/lang/String;` |

La macro lit le namespace dans `android/build.gradle.kts` (première ligne
commençant par `namespace`) et l'utilise pour le nom JNI de la classe :
`com/networkmonitor/android/NetworkMonitorPlugin`. La classe Kotlin doit donc
porter exactement le paquet `com.networkmonitor.android` et le nom
`NetworkMonitorPlugin`.

Le constructeur Kotlin attendu par la macro est :

```kotlin
class NetworkMonitorPlugin(activity: Activity) {
    // ...
}
```

Le plugin est créé une fois côté Rust (`OnceLock<Result<NetworkMonitorPlugin,
String>>`) puis réutilisé. Une méthode JNI renvoie une chaîne JSON ; en cas
d'erreur interne, Kotlin renvoie un JSON valide avec un message d'erreur
(`{"error":"..."}` ou un snapshot dégradé avec `data_problem`) plutôt que de
lever une exception Java.

## Rôle des modules Kotlin

| Module | Responsabilité |
| --- | --- |
| `NetworkMonitorPlugin` | point d'entrée JNI, cache d'instance, sérialisation JSON des réponses |
| `AndroidCollector` | échantillonnage Android, mise à jour des contrats, calcul du snapshot |
| `ContractStore` | chemins sous `filesDir`, lecture vérifiée, écriture atomique, configuration, événements, applis connues |
| `TrafficStore` | document `traffic-store`, nettoyage et agrégats par jour/heure |
| `SsidTraffic` | document `ssid-traffic`, périodes et libellés Wi-Fi |
| `Quota` | validation, bornes de période, calcul et sauvegarde du quota |
| `Sharing` | partage Wi-Fi (point d'accès) : détection, volume du jour, erreur et document `sharing.json` |
| `TetheringState` | interfaces de partage fournies par `TetheringManager` (API 36+), sans permission supplémentaire |
| `CounterBaseline` | recalage des deltas de compteurs (interfaces apparues/disparues, remises à zéro) |
| `Attribution` | application au premier plan indicative d'un pic via `UsageStatsManager` |
| `Permissions` | vérification/demande `POST_NOTIFICATIONS` et `PACKAGE_USAGE_STATS` |
| `Tracking` | document `tracking`, exclusions et sauvegarde |
| `Alerts` | réglages, validation, sauvegarde, notifications (quota, pic avec attribution et action « Arrêter… », résumé multiligne, icône `ic_stat_monitor`, couleur jaune/rouge pour le quota), test, vidage des événements |
| `MonitorRuntime` | singleton du processus : `ContractStore` et `AndroidCollector` partagés, état du service |
| `MonitorService` | service de premier plan opt-in `specialUse` (`START_STICKY`, tick 60 s, résumé `ongoing`) |
| `BootReceiver` | relance `MonitorService` au boot ou après mise à jour si `alerts.continuous` |
| `Devices` | lecture des voisins réseau et document `devices.json` |
| `Formatters` | octets/débits en unités binaires françaises |
| `CalendarUtil.kt` | dates, fenêtres calendaires et libellés français |
| `Icons` | icônes `PackageManager` en `data:` base64 |

## Suivi continu Android

Par défaut, le collecteur n'est appelé que par l'interface (toutes les 2 à
5 s). Le réglage `alerts.continuous` (case « Suivi continu » dans l'onglet
Alertes, désactivé par défaut) active un service de premier plan :

- `MonitorService` est déclaré `android:foregroundServiceType="specialUse"`
  avec les permissions `FOREGROUND_SERVICE`,
  `FOREGROUND_SERVICE_SPECIAL_USE` et `RECEIVE_BOOT_COMPLETED` ; il est
  démarré par `startForegroundService` et renvoie `START_STICKY`.
- Il utilise le même `AndroidCollector` que l'interface via `MonitorRuntime`
  (accès sérialisés par `@Synchronized`) et appelle `collect(ViewState(),
  forceSummary = true)` toutes les 60 s : écriture des contrats, évaluation
  des seuils de quota et mise à jour du résumé.
- La notification du résumé (ID `1000`) devient `ongoing` tant que le service
  tourne ; elle affiche une ligne par métrique (réseau actif, Mobile si
  distinct, Partage Wi-Fi, Quota, Dernier relevé) et la première ligne seule en
  vue repliée. À l'arrêt,
  `stopForeground` et `cancelSummary` la retirent.
- `BootReceiver` relaie `BOOT_COMPLETED` et `MY_PACKAGE_REPLACED` vers
  `MonitorService.start` si `alerts.continuous` est vrai. C'est un meilleur
  effort : Android 12+ encadre les démarrages en arrière-plan et certains
  constructeurs exigent une autorisation de démarrage automatique.
- Aucun wake lock n'est pris : Doze retarde les ticks et les buckets
  `NetworkStats` rattrapent au réveil. Le SSID lu en arrière-plan peut être
  indisponible selon la permission de localisation (« SSID masqué »).
- L'activité redémarre aussi le service à l'ouverture si le réglage est actif
  et le service arrêté (repli si le boot n'a pas fonctionné).

## Adaptations Rust

Les modules Rust existants gardent leur comportement de bureau. Les branches
Android sont ajoutées par `#[cfg(target_os = "android")]` :

- `data::collect(view)` : appelle `android::snapshot(view)` sur Android ;
- `alerts::read_settings()` : appelle `android::read_settings()` ;
- `companion::run_blocking()` : appelle `android::execute_action()` et convertit
  le résultat `{"ok": bool, "message": "..."}` en `ActionReport` ;
- `icons::warm()` / `icons::data_uri()` : sans effet sur Android (les icônes
  arrivent déjà dans le snapshot) ;
- `main.rs` : `dioxus::LaunchBuilder::new().launch(App)` sur Android, et imports
  `dioxus::desktop::{Config, WindowBuilder}` conditionnés au bureau ;
- `Cargo.toml` :

```toml
[features]
default = ["desktop"]
desktop = ["dioxus/desktop"]
mobile = ["dioxus/mobile"]

[dependencies]
dioxus = "0.7"
manganis = "0.7"
serde = { version = "1", features = ["derive"] }
```

Le build Android utilise `--no-default-features --features mobile` : la
dépendance `dioxus` ne doit donc pas activer `desktop` en dur dans
`[dependencies]`.

## Stockage local

```text
context.filesDir/
└── network-monitor-companion/
    ├── config.json
    ├── known_apps.json
    ├── events.jsonl
    ├── events.old.jsonl
    ├── app-totals.json
    ├── app-days.json
    ├── app-hours.json
    ├── ip-hours.json
    ├── live-rate.json
    ├── devices.json
    ├── ssid.json
    ├── traffic.json
    ├── sharing.json
    ├── tracking.json
    ├── notify-state.json
    └── quota.json
```

Toutes les écritures passent par un fichier temporaire `.tmp` du même dossier,
suivi d'un `renameTo` atomique. Les lectures vérifient `version` et `kind`
quand le contrat en porte un.
