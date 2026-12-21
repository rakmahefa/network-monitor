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
- **Stockage** : `context.filesDir/glasswire-companion/` sur l'appareil.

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
et le job CI `android` sont en place. Le code Kotlin compile contre
`android-34` (Kotlin 2.0.20) et le pont Rust Android passe `cargo check` et
`cargo clippy` ciblés. L'assemblage de l'APK via Gradle et le NDK r28 reste
validé par le job CI `android` ; aucun SDK, NDK ou Gradle Android n'est
installé sur la machine de développement.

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
dans le résumé de notification ; il reste hors quota.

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
