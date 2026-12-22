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

## Vérifications locales exécutées

- `AppBucketsTest`, `AppsStatusTest`, `TrafficReconciliationTest` et les autres
  tests JUnit du module : exécutés avec `./gradlew :android:test` (et aussi
  avec `kotlinc`/JUnit contre `android-36`, API compatible avec
  `compileSdk 34`).
- Compilation Kotlin de contrôle de tout `android/src/main/kotlin`.
- `cargo test --locked` et `cargo clippy --locked --all-targets -- -D warnings`
  sur `network-monitor-ui`.
- Aucun appareil n'était connecté (`adb devices` vide) : les scénarios
  physiques restent à cocher après installation de l'APK construit par la CI.
