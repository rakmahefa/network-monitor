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
| Accès refusé | `appops set ... ignore`, relancer l'application | Réglages → Autorisations affiche « À accorder » et « Ouvrir les réglages » ; Applications affiche un état vide explicite et la liste est limitée à Network Monitor ; aucun bandeau global, aucun crash | À exécuter sur appareil |
| Révocation en cours de journée | Accorder, attendre un relevé, passer à `ignore` | Les données du jour restent figées, bandeau « données figées », pas de double comptage ni de mélange `TrafficStats` | À exécuter sur appareil |
| Redémarrage de l'application | Accorder, relever les totaux, tuer puis rouvrir | Totaux du jour identiques, pas de reprise à zéro | À exécuter sur appareil |
| Wi-Fi et mobile | Générer du trafic sur chaque type de réseau, vérifier le journal | Une seule requête par type, pas de double comptage `subscriberId`/`null`, erreurs par type détaillées si un type échoue ; un échec partiel conserve le cache précédent et retente avec backoff | À exécuter sur appareil |
| Fluidité | Naviguer pendant un rafraîchissement | Aucun blocage de l'interface, pas de pic de débit par application, graphique temps réel inchangé | À exécuter sur appareil |
| Échec de requête | Refuser l'accès ou simuler l'absence de buckets | `apps_problem` vaut `permission_denied`, `query_failed`, `no_buckets` ou `uid_resolution_failed` ; message lisible et journal `networkstats:` | Vérifié par tests unitaires (`AppsStatusTest`) |
| Suivi continu | Onglet Alertes, activer « Suivi continu », enregistrer | Permission de notification demandée si besoin, service de premier plan actif, notification « Données utilisées aujourd'hui » `ongoing`, résumé mis à jour toutes les 60 s | À exécuter sur appareil |
| Seuils app fermée | Suivi continu actif, fermer l'application, franchir 90 % puis 100 % du quota | Alertes jaune puis rouge et événements journalisés sans l'interface ouverte | À exécuter sur appareil |
| Désactivation | Couper « Suivi continu » puis enregistrer | Service arrêté, notification `ongoing` retirée, aucun crash | À exécuter sur appareil |
| Redémarrage | Suivi continu actif, redémarrer l'appareil | Service relancé si le constructeur l'autorise ; sinon repli sur ouverture manuelle de l'application | À exécuter sur appareil |
| Permission refusée | Refuser `POST_NOTIFICATIONS`, activer le suivi continu | Service sans crash, résumé non affiché, alertes de quota journalisées ; Réglages indique « À accorder » et propose « Demander »/« Réglages » | À exécuter sur appareil |
| Résumé multiligne | Ouvrir l'application avec quota actif, dérouler la notification « Données utilisées aujourd'hui » | Réseau actif en première ligne (SSID, `SSID masqué`, `Données mobiles` ou `Hors Wi‑Fi`), puis `Mobile` si distinct, `Partage Wi‑Fi`, `Quota`, `Dernier relevé` ; vue repliée limitée à la première ligne ; marque « Network Monitor » | À exécuter sur appareil |
| Permissions dans Réglages | Ouvrir Réglages sans autoriser Wi-Fi/localisation, usage et notifications | Section « Autorisations » avec une ligne par permission, puce « À accorder » et bouton adapté ; aucun bandeau sur les autres onglets ; attendre le premier snapshot affiche « État des autorisations en attente… » au lieu d'un faux refus | À exécuter sur appareil |
| Demande Wi-Fi | Réglages → « Demander » (Wi-Fi/localisation) | Dialogue système (code 4242) ; le message n'apparaît qu'au compte rendu ; l'état se met à jour au snapshot suivant après accord ou refus ; refus définitif : le bouton reste disponible et le SSID affiche « SSID masqué » | À exécuter sur appareil |
| Accès utilisation | Réglages → « Ouvrir les réglages » | `ACTION_USAGE_ACCESS_SETTINGS` s'ouvre ; accorder puis retirer `GET_USAGE_STATS` met à jour `usage_access_granted` et la liste Applications | À exécuter sur appareil |
| Notification demandée | Android 13+, permission refusée, Réglages → « Demander » | Dialogue système `POST_NOTIFICATIONS` (code 4243) ; « Accordée/À accorder » reflète la permission runtime après le snapshot ; `alerts --test` et le suivi continu se comportent selon la réponse | À exécuter sur appareil |
| Notifications coupées | Permission runtime accordée puis notifications coupées dans les réglages système | `notification_permission_granted` reste vrai (permission runtime) ; aucune promesse que les notifications s'affichent ; « Réglages » ouvre les réglages de notification | À exécuter sur appareil |
| Réglages notification | Réglages → bouton « Réglages » (ligne Notifications) | `ACTION_APP_NOTIFICATION_SETTINGS` (API 26+) avec le paquet, repli `ACTION_APPLICATION_DETAILS_SETTINGS` ; message d'échec si l'activité est absente | À exécuter sur appareil |
| État dégradé | Simuler une erreur du pont Kotlin ou un snapshot invalide | Réglages affiche l'attente/erreur du collecteur, jamais « À accorder » par défaut ; pas de crash | À exécuter sur appareil |
| Bureau (Réglages) | Ouvrir Réglages sur ordinateur | Ligne neutre « Aucune autorisation système requise sur ordinateur. » ; aucun bouton Android ; un ancien snapshot sans `notification_permission_granted` reste accepté | Vérifié par tests Rust |
| Partage indisponible | Rendre les compteurs par interface illisibles ou simuler `error` | `sharing.json` porte un `error`, le résumé affiche `Partage Wi-Fi : indisponible`, l'Aperçu affiche `—` avec l'infobulle | Vérifié par tests JVM et Rust ; à confirmer sur appareil |
| Partage actif sans trafic | Activer le partage Wi-Fi sans appareil connecté | `today_total = 0`, `error` vide, affichage `0 o` sans message d'erreur | Vérifié par tests JVM/Python/Rust ; à confirmer sur appareil |
| Pic attribué (indicatif) | Accorder `PACKAGE_USAGE_STATS`, générer un pic avec une application au premier plan | Événement `spike` avec `app` et `attribution=foreground`, notification « Application au premier plan : … (indicatif) » et action « Arrêter… » ouvrant les réglages de l'application | À exécuter sur appareil |
| Pic non attribué | Refuser `PACKAGE_USAGE_STATS` ou générer un pic sans activité récente | `attribution=unknown`, notification « Attribution : non attribuée », aucune action d'arrêt | À exécuter sur appareil |

## Vérifications locales exécutées

- `AlertsQuotaTest`, `AlertsSpikeTest`, `SharingTest`, `CounterBaselineTest`,
  `AppBucketsTest`, `AppsStatusTest`, `TrafficReconciliationTest`,
  `PermissionsTest` et les autres tests JUnit du module (67 tests) :
  exécutés avec `./gradlew :android:testDebugUnitTest`
  (SDK Android 36, `compileSdk = 36`, `targetSdk = 34`).
- `network-monitor-companion` : 136 tests Python OK (dont partage, résumé, pic,
  arrêt de processus, refus root/autre UID/PID recyclé, normalisation
  IPv4-mapped, sockets et rafraîchissement des adresses inconnues).
- `network-monitor-ui` : `cargo test` OK (44 réussis, 2 ignorés ; dont
  normalisation et lecture `sharing.json`, événements `spike`, snapshot
  Android ancien/nouveau et repli bureau).
- Compilation Kotlin de contrôle de tout `android/src/main/kotlin`.
- `cargo test --locked` et `cargo clippy --locked --all-targets -- -D warnings`
  sur `network-monitor-ui`.
- Aucun appareil n'était connecté (`adb devices` vide) : les scénarios
  physiques restent à cocher après installation de l'APK construit par la CI.
