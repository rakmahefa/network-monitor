# Portage Android — plan de travail

> État : **implémenté, validation APK en attente de la CI**. Le module Kotlin
> (`android/`), le pont Rust (`network-monitor-ui/src/android.rs`),
> `Dioxus.toml` et le job CI `android` sont en place. Le Kotlin compile contre
> `android-36` (`compileSdk = 36`, `buildToolsVersion = "36.0.0"`,
> `targetSdk = 34`, Kotlin 2.0.20) et le pont Rust Android passe `cargo check`
> et `cargo clippy` ciblés ; les tests JVM passent avec
> `./gradlew :android:testDebugUnitTest`. L'assemblage APK via Gradle/NDK r28
> reste exécuté dans le job CI.

## 1. Objectif

Faire tourner **Network Monitor** sur Android en conservant :

- l'interface Dioxus/Rust existante (`network-monitor-ui/`) ;
- les contrats JSON versionnés déjà utilisés sur Linux ;
- les écrans, la mise en forme française et les actions de l'interface ;
- un comportement de bureau inchangé, validé par les tests Rust actuels.

Le compagnon Python n'existe pas sur Android. La couche Kotlin placée à la
racine du dépôt (`android/`) joue donc à la fois le rôle de :

- collecteur local (équivalent Android de `glasswire-alertd`) ;
- lecteur/écrivain des contrats (`contract.py`, `config.py`) ;
- validateur et exécuteur des actions (`alerts`, `tracking`, `quota`,
  `devices`) ;
- fournisseur des icônes d'applications ;
- pont JNI vers Rust pour le snapshot complet et les actions.

## 2. Architecture retenue

```text
┌──────────────────────────────────────────────────────────────┐
│ MainActivity (Dioxus, WryActivity)                           │
│   └── UI Rust/Dioxus                                        │
│         ├── data::collect()  ──► android::snapshot(view)     │
│         ├── alerts::read_settings() ─► android::settings()   │
│         ├── companion::start_action() ─► android::execute()  │
│         └── icons::* (stub Android)                          │
└──────────────────────────────────────────────────────────────┘
                         │ JNI (manganis::ffi)
┌──────────────────────────────────────────────────────────────┐
│ android/ — module Gradle bibliothèque                        │
│   com.networkmonitor.android.NetworkMonitorPlugin(Activity)  │
│     ├── snapshotJson(viewJson): String                       │
│     ├── readSettingsJson(): String                           │
│     ├── executeActionJson(argsJson): String                  │
│     └── readIconJson(name): String                           │
│   MonitorRuntime (collecteur et store partagés du processus)  │
│     ├── MonitorService (foreground specialUse, tick 60 s)     │
│     └── BootReceiver (relance si alerts.continuous)           │
│                                                              │
│   ContractStore  → fichiers versionnés, écriture atomique     │
│   AndroidCollector → compteurs, SSID, applis, appareils       │
│   TrafficStore / SsidTraffic / Quota / Tracking / Alerts      │
│   Formatters / Calendar                                      │
└──────────────────────────────────────────────────────────────┘
                         │
        context.filesDir/glasswire-companion/
          config.json, app-totals.json, app-days.json,
          app-hours.json, ip-hours.json, live-rate.json,
          devices.json, ssid.json, traffic.json, events.jsonl,
          tracking.json, quota.json, known_apps.json
```

### Pourquoi un snapshot produit par Kotlin ?

Le `Snapshot` Rust contient déjà tous les champs attendus par l'interface
(jour affiché, séries, agrégats, contrats, réglages, alertes, appareils,
icônes…). Sur Android, les sources système sont très différentes de Linux
(`TrafficStats`, `ConnectivityManager`, `PackageManager`). Il est plus simple
et plus sûr de :

1. laisser Kotlin collecter et agréger les données Android ;
2. renvoyer **un seul JSON** dont les clés correspondent exactement à
   `data::Snapshot` ;
3. désérialiser ce JSON dans Rust (`serde`) puis laisser toute l'interface
   existante fonctionner sans changement.

Cela évite de dupliquer la logique de collecte dans le pont Rust et garde un
seul point d'entrée pour les données Android.

### Pourquoi les actions passent aussi par Kotlin ?

Les actions de l'interface appellent déjà `companion::start_action(tag, label,
args, timeout)` avec des arguments de la forme
`alerts --save <json>`, `quota --save <json>`, `devices --write --scan`, etc.
Sur Android, `companion::run_blocking()` appelle
`NetworkMonitorPlugin.executeActionJson(argsJson)`. Kotlin exécute l'action,
valide et écrit les contrats, puis renvoie un résultat uniforme
`{"ok": bool, "message": "..."}`. Le fil d'action et l'affichage de l'état
(`Running`, `ActionReport`) restent ceux de l'interface Rust.

## 3. Découpage du module Kotlin

| Fichier | Rôle |
| --- | --- |
| `android/build.gradle.kts` | module bibliothèque Android, `namespace = "com.networkmonitor.android"`, Kotlin 17, compile/target 34, min 24 |
| `android/src/main/AndroidManifest.xml` | déclaration minimale du module |
| `NetworkMonitorPlugin.kt` | façade JNI : `snapshotJson`, `readSettingsJson`, `executeActionJson`, `readIconJson` |
| `ContractStore.kt` | chemins, lecture vérifiée (`version`/`kind`), écriture atomique, config par défaut, événements, applis connues |
| `Json.kt` / `Models.kt` | lecture typée `org.json` et petites structures partagées |
| `Formatters.kt` | `fmtBytes`, `fmtRate`, `fmtTime`, valeurs d'unités du quota |
| `CalendarUtil.kt` | dates civiles, fenêtres calendaires, libellés français |
| `TrafficStore.kt` | nettoyage/validation du magasin unifié, agrégats par jour/heure, libellés réseau |
| `SsidTraffic.kt` | document `ssid-traffic`, périodes jour/semaine/mois, libellés réservés |
| `Quota.kt` | validation, bornes de période, calcul vnstat remplacé par l'historique local, `quota.json` |
| `Tracking.kt` | `tracking.json`, validation des exclusions, sauvegarde de `config.json` |
| `Alerts.kt` | réglages, validation, sauvegarde, notifications quota/résumé, test de notification Android, vidage du journal, état « service » |
| `MonitorRuntime.kt` | singleton partagé `ContractStore` + `AndroidCollector`, état du service |
| `MonitorService.kt` | service de premier plan opt-in `specialUse` (tick 60 s, résumé `ongoing`, `START_STICKY`) |
| `BootReceiver.kt` | relance du service au boot et après mise à jour si `alerts.continuous` |
| `Devices.kt` | lecture `/proc/net/arp`, passerelle, noms DNS, balayage local limité, document `devices.json` |
| `NetworkUtil.kt` | interfaces, compteurs, route par défaut, libellés réseau, SSID |
| `AndroidActions.kt` | exécution des actions `alerts`, `tracking`, `quota`, `devices` et message uniforme |
| `AndroidCollector.kt` | échantillonnage des compteurs, attribution par application/interface/SSID, construction du snapshot |
| `AppBuckets.kt` | buckets `NetworkStatsManager` horodatés (`queryDetails`), attribution par heure et erreurs par type de réseau |
| `AppsStatus.kt` | résolution de l'état exposé à l'interface (`source`, `problem`, `error`, fraîcheur, granularité) |
| `Icons.kt` | icônes `PackageManager` en URI `data:` (base64), cache mémoire |

Le module n'utilise que le SDK Android et `org.json` : pas d'AndroidX, pas de
dépendance réseau, pas de base de données.

## 4. Contrats et compatibilité

Les documents gardent les mêmes noms, versions et types que le compagnon
Python :

- contrats versionnés : `version: 1`, `kind` attendu ;
- `app-totals.json` : schéma interne version 2 ;
- `app-days.json` : version 1 ;
- `config.json` : mêmes clés et mêmes valeurs par défaut ;
- erreurs lisibles en français, avec les mêmes formulations quand elles sont
  visibles dans l'interface.

Les chemins Android sont :

```text
context.filesDir/glasswire-companion/
```

`config.json` est rangé dans ce même dossier sur Android. Les chemins Linux
(`XDG_CONFIG_HOME`, `XDG_STATE_HOME`) ne sont pas utilisés.

Détail des champs : voir [`CONTRATS.md`](CONTRATS.md).

## 5. Sources de données Android

| Donnée Linux | Remplacement Android |
| --- | --- |
| `vnstat --json h/d/m` | compteurs persistés par heure/jour dans `traffic.json` et `app-hours.json` |
| `/proc/net/dev` | lecture directe si disponible, sinon `TrafficStats` |
| `ss` / sockets TCP | `TrafficStats.getUidRxBytes/TxBytes` par UID, agrégés par application |
| `ip -o link` | `NetworkInterface.getNetworkInterfaces()` et `ConnectivityManager` |
| `ip neigh` | `/proc/net/arp`, passerelle de `LinkProperties` |
| `nmcli` / `iw` | `WifiManager.connectionInfo` (SSID), avec repli « SSID masqué » |
| `systemctl` service | état local du collecteur embarqué et du service « Suivi continu » opt-in |
| `notify-send` | `NotificationManager` + canal Android |
| icônes de thème Linux | icônes `PackageManager` encodées en base64 |
| vnstat pour le quota | somme des jours locaux du magasin de trafic |

### Attribution réseau

Chaque fenêtre mesurée est ajoutée au magasin unifié :

- interface Wi-Fi active et SSID connu → SSID ;
- interface Wi-Fi sans SSID lisible → `SSID masqué` ;
- interface cellulaire → `Données mobiles` ;
- autres interfaces → `Hors Wi-Fi` ;
- application inconnue → `Non attribué`.

Les octets par application proviennent des deltas de `TrafficStats` par UID.
Le reste des octets de l'interface est ajouté à `Non attribué`, après
déduction des octets déjà attribués à cette interface.

## 6. Phases

### Phase 0 — documentation et cadrage

- [x] Rédiger le plan, l'architecture et les contrats Android.
- [x] Valider les choix de sources Android et les limites affichées.

### Phase 1 — module Android minimal

- [x] `android/build.gradle.kts`, manifeste et sources Kotlin.
- [x] `NetworkMonitorPlugin(Activity)` avec méthodes JNI exactes.
- [x] `ContractStore`, formateurs, calendrier.
- [x] Initialisation des contrats par défaut au premier lancement.

### Phase 2 — contrats et actions

- [x] `TrafficStore`, `SsidTraffic`, `Quota`, `Tracking`, `Alerts`, `Devices`.
- [x] Validation et écriture atomique identiques au compagnon.
- [x] Actions `alerts`, `tracking`, `quota`, `devices` via `executeActionJson`.
- [x] Notifications Android et vidage du journal.

### Phase 3 — collecte et snapshot

- [x] Échantillonnage des compteurs et des UID.
- [x] Mise à jour de `traffic.json`, `app-hours.json`, `app-totals.json`,
  `live-rate.json`, `ssid.json`, `devices.json`.
- [x] Calcul des séries, agrégats de période, tranches de 2 h, vues SSID.
- [x] Icônes d'applications.
- [x] Snapshot JSON complet et stable.

### Phase 4 — pont Rust

- [x] Ajouter `mod android` (Android uniquement) et le bloc
  `#[manganis::ffi("../android")] extern "Kotlin"`.
- [x] Brancher `data::collect`, `alerts::read_settings`,
  `companion::run_blocking` et `icons::*` sur Android.
- [x] Ajouter `serde::Deserialize` aux types du snapshot.
- [x] Adapter `main.rs` : lancement `mobile`, imports desktop conditionnels.
- [x] `Cargo.toml` : features `desktop` (défaut) / `mobile`, dépendances
  `manganis` et `serde`.

### Phase 5 — configuration Dioxus et CI

- [x] `network-monitor-ui/Dioxus.toml` : identifiant, SDK, permissions.
- [x] Job CI `android` : JDK 17, SDK, NDK r28, cibles Rust, `cargo-ndk`,
  `dx`, build APK et artefact.
- [x] Vérifier que le job CI ne dépend d'aucun outil Android local.

### Phase 6 bis — suivi continu Android (opt-in)

- [x] `MonitorRuntime` partagé entre l'interface et le service.
- [x] `MonitorService` `specialUse` (`START_STICKY`, tick 60 s, résumé `ongoing`).
- [x] `BootReceiver` + permissions `FOREGROUND_SERVICE`,
  `FOREGROUND_SERVICE_SPECIAL_USE` et `RECEIVE_BOOT_COMPLETED`.
- [x] Réglage `alerts.continuous` dans l'onglet Alertes (désactivé par défaut).
- [ ] Validation sur appareil réel (démarrage, reboot, permission refusée, Doze).

### Phase 6 — validation

- [x] `cargo test --locked`, `cargo clippy --locked --all-targets -- -D warnings`
  et build desktop inchangés.
- [x] Tests Python inchangés.
- [x] Compilation de contrôle du Kotlin (kotlinc contre `android-36`) et du
  pont Rust Android (`cargo check`/`cargo clippy --target x86_64-linux-android`).
- [ ] Build APK dans la CI et téléchargement de l'artefact.
- [x] Mise à jour du README (section Android, limites, artefact CI).

## 7. Risques et parades

| Risque | Parade |
| --- | --- |
| API Android différentes selon la version | `Build.VERSION.SDK_INT` et replis silencieux ; jamais de crash si une permission manque |
| compteurs par UID indisponibles | repli sur « Non attribué », jamais de crash |
| SSID illisible sans permission de localisation | libellé `SSID masqué`, pas d'invention de réseau |
| absence de service en arrière-plan | service de premier plan opt-in `specialUse` + `BootReceiver` en meilleur effort ; sinon collecte pendant l'ouverture de l'app ; limites documentées |
| chemins/contrats divergents | tests de validation et mêmes noms de fichiers |
| compilation Android impossible en local | job CI dédié, `dx build --platform android --release --target aarch64-linux-android`, artefact APK |
| `cargo --locked` cassé par les nouvelles dépendances | mise à jour de `Cargo.lock` avant la CI |

## 8. Critères d'acceptation

1. L'APK release arm64 se construit dans le job `android` de la CI.
2. L'interface Android démarre et affiche un snapshot non vide (interfaces,
   trafic, applications mesurées).
3. Les écrans Alertes, Applis suivies, Volume et Appareils lisent et écrivent
   les contrats Android.
4. Le build et les tests desktop restent verts.
5. Aucun outil Android n'est requis sur la machine de développement locale.

## 9. Follow-up — attribution par application fiable (buckets `NetworkStatsManager`)

### 9.1 Contexte

La liste Applications ne montre que Network Monitor dans deux cas :

- l'accès aux données d'utilisation n'est pas accordé : le repli
  `TrafficStats` ne renvoie que le compteur de l'UID appelant depuis
  Android 7 (les autres UID sont `UNSUPPORTED`) ;
- l'accès est accordé mais la requête porte sur une fenêtre de 5 s : les
  buckets `NetworkStats` durent de l'ordre de deux heures, donc aucun bucket
  complet n'est retourné et le repli silencieux ramène à `TrafficStats`.

Le correctif ne doit pas consister à forcer du temps réel par application :
Android ne fournit pas cette granularité via `NetworkStatsManager`.

### 9.2 Décision d'architecture

Séparer les usages :

| Usage | Source | Fraîcheur |
| --- | --- | --- |
| Débit total et graphique temps réel | compteurs d'interface | ~1 s |
| Débit de Network Monitor elle-même | `TrafficStats` (UID appelant) | ~1 s |
| Octets par application | `queryDetails` + buckets horodatés | à la clôture d'un bucket |
| Temps réel par application | hors périmètre (VPN optionnel ultérieur) | — |

Règles :

- utiliser `queryDetails` (et non `querySummary`) pour conserver les
  timestamps `start`/`end` des buckets ;
- recalculer les données du jour à partir des buckets absolus (idempotent),
  au lieu d'accumuler des deltas ;
- ne pas coder la durée des buckets en dur : lire les timestamps ;
- ne jamais afficher les octets d'un bucket comme un débit instantané ;
- ne pas mélanger, dans une même journée, les totaux issus de
  `NetworkStats` et ceux issus du repli `TrafficStats` ;
- limiter cette itération à l'attribution globale par application.
  `NetworkStats` ne fournit pas le SSID : les vues par SSID des applications
  continuent d'utiliser le modèle temps réel existant et restent limitées ;
  une timeline SSID pourra faire l'objet d'un suivi séparé.

### 9.3 Étapes

- [x] **Étape 1 — socle `AppBuckets`** : ajouter le modèle de buckets
  (`uid`, `startMs`, `endMs`, `rx`, `tx`), la requête `queryDetails` pour
  Wi-Fi et mobile (`subscriberId = null` sur API ≥ 29, une seule requête par
  type de réseau) et l'attribution aux heures par recouvrement proportionnel.
- [x] **Étape 2 — branchement du collecteur** : remplacer le chemin
  `querySummary`/deltas par les buckets ; recalculer et remplacer les
  entrées du jour et de la veille dans `totalsApps`, `appHours` et
  `appDays` ; conserver `TrafficStats` temps réel pour `live.apps` et
  `traffic.json` ; exposer `apps_source`, `apps_updated_at` et
  `apps_bucket_seconds` dans le snapshot ; journaliser le nombre de buckets
  et d'UID.
- [x] **Étape 3 — fraîcheur et thread** : rafraîchir les buckets sur un
  thread de travail avec un cache, au plus toutes les 60 s à 5 min, sans
  bloquer `buildSnapshot()` ; geler les données par application si l'accès
  est révoqué en cours de journée (état périmé, pas de repli mélangé).
  Implémenté avec `Executors.newSingleThreadExecutor`, cache par jour,
  temporisation exponentielle 1/2/4/5 min et invalidation par `epoch` des
  requêtes lancées avant une révocation.
- [x] **Étape 4 — UI et documentation** : libellé de granularité dans
  l'écran Applications, retrait des débits « o/s » par application issus des
  buckets, état vide avec accès aux réglages, état périmé ; mettre à jour
  `COLLECTE.md` et `README.md`.
  Fait : bannière de granularité, bandeau d'accès aux réglages et états
  vide/périmé explicites ; `COLLECTE.md` et `README.md` décrivent
  `NetworkStatsManager`, le repli `TrafficStats` et les champs d'état.
- [x] **Étape 5 — validation** : critères ci-dessous, vérification avec
  Réglages → Utilisation des données, `adb shell appops get
  com.networkmonitor.app GET_USAGE_STATS`, journal `networkstats:`, tests
  Rust et build CI.
  Validation locale : tests Kotlin (`AppBucketsTest`, `AppsStatusTest`),
  tests Rust et clippy, compilation Kotlin de contrôle. La matrice sur
  appareil est documentée dans `docs/android/VALIDATION.md` ; les vérifications
  physiques restent à exécuter quand un appareil ou émulateur est connecté.

### 9.4 Critères d'acceptation

1. Accès accordé : après clôture d'un bucket, la liste contient toutes les
   applications ayant du trafic, avec des totaux cohérents avec Réglages →
   Utilisation des données.
2. Accès refusé : la liste se limite explicitement à Network Monitor avec le
   bandeau d'explication, sans crash.
3. Accès révoqué : les données par application sont figées et signalées,
   sans double comptage.
4. Redémarrage de l'application : les totaux du jour restent identiques.
5. Mobile : pas de double comptage `subscriberId`/`null` ; une seule requête
   par type de réseau.
6. Aucun pic de débit par application à la clôture d'un bucket ; l'interface
   ne bloque pas pendant la requête.
7. Le graphique total temps réel reste fluide et inchangé.
8. Documentation à jour et CI verte.

### 9.5 Hors périmètre de cette itération

- temps réel par application via `VpnService` (opt-in ultérieur, coût
  batterie, notification persistante, conflit avec les autres VPN) ;
- root/eBPF ;
- reconstruction complète des 30 derniers jours depuis `NetworkStats`
  (l'archive locale reste la référence) ;
- attribution par SSID des octets par application (suivi dédié).
