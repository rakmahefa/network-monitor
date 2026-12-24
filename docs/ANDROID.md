# Network Monitor sur Android

Ce dossier décrit le portage Android de Network Monitor. Le plan de travail
courant est dans [`android/PLAN.md`](android/PLAN.md).

## En bref

- **Interface** : le binaire Rust/Dioxus existant, construit avec la feature
  Cargo `mobile` et empaqueté par `dx build --platform android --release
  --target aarch64-linux-android`.
- **Collecteur et contrats** : un module Kotlin à la racine du dépôt
  (`android/`), compilé comme sous-projet Gradle `:plugins:networkmonitorplugin`.
- **Échange Rust ↔ Kotlin** : JNI via `manganis::ffi`, avec un snapshot JSON
  complet et des actions JSON.
- **Stockage** : `context.filesDir/network-monitor/` sur l'appareil.

## Documents

| Document | Contenu |
| --- | --- |
| [`android/PLAN.md`](android/PLAN.md) | plan de travail, phases, risques et critères d'acceptation |
| [`android/ARCHITECTURE.md`](android/ARCHITECTURE.md) | flux de données, pont JNI et rôle de chaque module |
| [`android/CONTRATS.md`](android/CONTRATS.md) | fichiers JSON, schémas, erreurs et actions |
| [`android/COLLECTE.md`](android/COLLECTE.md) | sources Android, attribution réseau et limites |
| [`android/CI.md`](android/CI.md) | job GitHub Actions, outils et artefact APK |

## État

Le portage est **implémenté** : le module Kotlin `android/`, le pont JNI
Rust (`network-monitor-ui/src/android.rs`), la configuration `Dioxus.toml`
et le job CI `android` sont en place. Le module compile avec
`compileSdk = 36`, `buildToolsVersion = "36.0.0"`, `minSdk = 24` et
`targetSdk = 34` (Kotlin 2.0.20, AGP 8.5.2, Gradle 8.7 ; voir
`android/build.gradle.kts`, `gradle.properties` et `docs/android/CI.md`).
Les tests JVM passent avec `./gradlew :android:testDebugUnitTest` ; le pont
Rust Android passe `cargo check` et `cargo clippy` ciblés. L'assemblage de
l'APK via Gradle et le NDK r28 reste validé par le job CI `android`.

## Commandes

```bash
# Bureau (inchangé)
cd network-monitor-ui
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings

# Android (CI, arm64)
cd network-monitor-ui
dx build --platform android --release --target aarch64-linux-android
```

L'APK est produit dans :

```text
network-monitor-ui/target/dx/**/android/app/app/build/outputs/apk/*/*.apk
```

et publié dans l'artefact CI `network-monitor-android-apk`.

## Icône Android

L'icône personnalisée (`@mipmap/ic_monitor`) est dans
`android/src/main/res/` : icône adaptative pour Android 8 et plus
(`drawable/ic_monitor_foreground.xml`, `mipmap-anydpi-v26/ic_monitor.xml`,
couleur `values/colors.xml`) et images PNG de repli pour Android 7 et versions
précédentes (`mipmap-*/ic_monitor.png`). Le manifeste de l'application est
`android/AppManifest.xml`, déclaré par `android_manifest` dans
`network-monitor-ui/Dioxus.toml` ; il reprend les permissions et l'activité
principale et pointe vers `@mipmap/ic_monitor`. Les notifications utilisent la
petite icône monochrome `drawable/ic_stat_monitor.xml` (même motif réseau,
blanc opaque sur fond transparent) ; les alertes de quota gardent leur couleur
jaune/rouge via `setColor`.

Le trafic des appareils connectés au point d'accès (partage Wi-Fi) est suivi
dans `sharing.json` et affiché dans la cellule « Partage Wi-Fi » de l'Aperçu et
dans le résumé de notification ; il reste hors quota. Le contrat distingue
inactif, actif sans trafic (0 légitime), actif mesuré et indisponible
(`error` non vide → `Partage Wi-Fi : indisponible`). La mesure vient de
`TrafficStats.getRxBytes(String)` / `getTxBytes(String)` sur API 31+, avec
repli `/proc/net/dev` ; si aucune source n'est lisible, l'erreur est propagée
dans `sharing.json`. La détection croise les noms d'interface, les préfixes AP
et `TetheringManager` sur API 36+ (aucune permission supplémentaire).

## Notifications et alertes de pic

Le résumé « Données utilisées aujourd'hui » est multiligne : réseau actif en
première ligne (SSID Wi‑Fi lisible, sinon `SSID masqué`, `Données mobiles` ou
`Hors Wi‑Fi`, avec les octets du jour de ce réseau hors partage), puis `Mobile`
sauf si le réseau actif est `Données mobiles`, puis `Partage Wi‑Fi`, `Quota` et
`Dernier relevé`. Android place la première ligne (le réseau actif) dans
`setContentText` et tout le corps dans `BigTextStyle` ; la marque des canaux et
des notifications est « Network Monitor » (`ic_stat_monitor`). Un partage
indisponible affiche `Partage Wi-Fi : indisponible` au lieu de `0 o`.

Un pic de trafic (débit hors `alerts.ignore_interfaces` et hors partage Wi-Fi
actif) crée un événement `spike` avec `app`/`attribution` en meilleur effort :
`UsageStatsManager` (`PACKAGE_USAGE_STATS` accordé) fournit l'application
reprise dans les 15 dernières secondes, affichée
`Application au premier plan : <app> (indicatif)` ; sinon
`Attribution : non attribuée`. `NetworkStatsManager` (buckets de plusieurs
heures) et `TrafficStats` par UID ne permettent pas une attribution exacte :
elle nécessiterait un `VpnService`, hors périmètre. L'action « Arrêter… »
ouvre `Settings.ACTION_APPLICATION_DETAILS_SETTINGS` pour le package ciblé ;
Android n'autorise aucun force-stop par une application tierce.

## Suivi continu

Par défaut, la collecte s'arrête avec l'application. Le réglage opt-in
« Suivi continu » (`alerts.continuous`, onglet Alertes) démarre un service de
premier plan `specialUse` (`MonitorService`) qui collecte toutes les 60 s,
met à jour le résumé « Données utilisées aujourd'hui » en notification
`ongoing` et évalue les seuils de quota application fermée. `BootReceiver` le
relance au démarrage si le réglage est actif (meilleur effort selon le
constructeur) ; sans ce réglage, l'application reste seule à collecter.
Désactiver le réglage arrête le service et retire la notification.

## Journal de diagnostic

Au démarrage, l'application écrit un journal dans
`Download/networkmonitor-AAAA...log` (via MediaStore sur Android 10 et plus).
Il contient le cycle de vie de l'activité, la création du plugin Kotlin, les
premiers snapshots, les erreurs de collecte et les paniques Rust. Si le
fichier public est refusé, le journal va dans le dossier `Download` externe
de l'application, puis dans ses fichiers internes ; le chemin exact est écrit
dans la première ligne `log: fichier ...`.
