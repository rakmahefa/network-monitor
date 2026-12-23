# Validation Android — liste des applications

Matrice de vérification manuelle des critères §9.4 de `PLAN.md`. Les commandes
supposent un appareil ou un émulateur connecté en `adb` et le paquet
`com.networkmonitor.app` installé.

## Prérequis

```bash
adb devices
adb shell appops get com.networkmonitor.app GET_USAGE_STATS
adb logcat -c
adb logcat -s NetworkMonitor
```

Le journal est aussi écrit dans `Download/networkmonitor-*.log`. Les lignes
utiles commencent par `networkstats:`.

Pour simuler l'accord ou le refus sans passer par les réglages :

```bash
# Accès accordé
adb shell appops set com.networkmonitor.app GET_USAGE_STATS allow

# Accès refusé
adb shell appops set com.networkmonitor.app GET_USAGE_STATS ignore
```

## Matrice

| Scénario | Manipulation | Attendu | État |
| --- | --- | --- | --- |
| Accès accordé | `appops set ... allow`, ouvrir Applications, comparer avec Réglages → Utilisation des données | Toutes les applications ayant du trafic apparaissent, totaux cohérents, `apps_source=networkstats`, granularité affichée | À exécuter sur appareil |
| Accès refusé | `appops set ... ignore`, relancer l'application | Bandeau explicatif avec bouton « Ouvrir les réglages », liste limitée à Network Monitor, état vide explicite, aucun crash | À exécuter sur appareil |
| Révocation en cours de journée | Accorder, attendre un relevé, passer à `ignore` | Les données du jour restent figées, bandeau « données figées », pas de double comptage ni de mélange `TrafficStats` | À exécuter sur appareil |
| Redémarrage de l'application | Accorder, relever les totaux, tuer puis rouvrir | Totaux du jour identiques, pas de reprise à zéro | À exécuter sur appareil |
| Wi-Fi et mobile | Générer du trafic sur chaque type de réseau, vérifier le journal | Une seule requête par type, pas de double comptage `subscriberId`/`null`, erreurs par type détaillées si un type échoue ; un échec partiel conserve le cache précédent et retente avec backoff | À exécuter sur appareil |
| Fluidité | Naviguer pendant un rafraîchissement | Aucun blocage de l'interface, pas de pic de débit par application, graphique temps réel inchangé | À exécuter sur appareil |
| Échec de requête | Refuser l'accès ou simuler l'absence de buckets | `apps_problem` vaut `permission_denied`, `query_failed`, `no_buckets` ou `uid_resolution_failed` ; message lisible et journal `networkstats:` | Vérifié par tests unitaires (`AppsStatusTest`) |
| Suivi continu | Onglet Alertes, activer « Suivi continu », enregistrer | Permission de notification demandée si besoin, service de premier plan actif, notification « Données utilisées aujourd'hui » `ongoing`, résumé mis à jour toutes les 60 s | À exécuter sur appareil |
| Seuils app fermée | Suivi continu actif, fermer l'application, franchir 90 % puis 100 % du quota | Alertes jaune puis rouge et événements journalisés sans l'interface ouverte | À exécuter sur appareil |
| Désactivation | Couper « Suivi continu » puis enregistrer | Service arrêté, notification `ongoing` retirée, aucun crash | À exécuter sur appareil |
| Redémarrage | Suivi continu actif, redémarrer l'appareil | Service relancé si le constructeur l'autorise ; sinon repli sur ouverture manuelle de l'application | À exécuter sur appareil |
| Permission refusée | Refuser `POST_NOTIFICATIONS`, activer le suivi continu | Service sans crash, résumé non affiché, alertes de quota journalisées | À exécuter sur appareil |
| Résumé multiligne | Ouvrir l'application avec quota actif, dérouler la notification « Données utilisées aujourd'hui » | Chaque métrique sur sa ligne (Mobile, Wi-Fi, Partage Wi-Fi, Quota, Dernier relevé) ; vue repliée limitée à la première ligne ; marque « Network Monitor » | À exécuter sur appareil |
| Partage indisponible | Rendre les compteurs par interface illisibles ou simuler `error` | `sharing.json` porte un `error`, le résumé affiche `Partage Wi-Fi : indisponible`, l'Aperçu affiche `—` avec l'infobulle | Vérifié par tests JVM et Rust ; à confirmer sur appareil |
| Partage actif sans trafic | Activer le partage Wi-Fi sans appareil connecté | `today_total = 0`, `error` vide, affichage `0 o` sans message d'erreur | Vérifié par tests JVM/Python/Rust ; à confirmer sur appareil |
| Pic attribué (indicatif) | Accorder `PACKAGE_USAGE_STATS`, générer un pic avec une application au premier plan | Événement `spike` avec `app` et `attribution=foreground`, notification « Application au premier plan : … (indicatif) » et action « Arrêter… » ouvrant les réglages de l'application | À exécuter sur appareil |
| Pic non attribué | Refuser `PACKAGE_USAGE_STATS` ou générer un pic sans activité récente | `attribution=unknown`, notification « Attribution : non attribuée », aucune action d'arrêt | À exécuter sur appareil |

## Vérifications locales exécutées

- `AlertsQuotaTest`, `AlertsSpikeTest`, `SharingTest`, `CounterBaselineTest`,
  `AppBucketsTest`, `AppsStatusTest`, `TrafficReconciliationTest` et les autres
  tests JUnit du module : exécutés avec `./gradlew :android:testDebugUnitTest`
  (SDK Android 36, `compileSdk = 36`, `targetSdk = 34`).
- `glasswire-companion` : 128 tests Python OK (dont partage, résumé, pic,
  arrêt de processus et refus root/autre UID/PID recyclé).
- `network-monitor-ui` : `cargo test` OK (lecture `sharing.json`, événements
  `spike` anciens et enrichis).
- Compilation Kotlin de contrôle de tout `android/src/main/kotlin`.
- `cargo test --locked` et `cargo clippy --locked --all-targets -- -D warnings`
  sur `network-monitor-ui`.
- Aucun appareil n'était connecté (`adb devices` vide) : les scénarios
  physiques restent à cocher après installation de l'APK construit par la CI.
