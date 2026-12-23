# Plan d'implémentation (en attente d'aval)

> Statut : **plan validé, en attente du feu vert pour coder — aucun code
> modifié**. Dernière mise à jour après confirmation des 4 derniers points
> (semaine calendaire, bureau en meilleur effort, daemon Android `specialUse`
> + boot, mois sans navigation passée).

## 1. Décisions retenues

| Sujet | Décision |
| --- | --- |
| Période partagée | **Jour** = aujourd'hui ; **Semaine** = **semaine calendaire en cours** (lundi → aujourd'hui) ; **Mois** = **mois calendaire en cours** (1er → aujourd'hui) pour l'Aperçu, Applications et le filtre SSID. La vue 12 mois reste dans **Historique**. |
| Rappel quotidien | **Réglage dans l'onglet Alertes**, activé par défaut (`alerts.quota_reminder`), commun Android/bureau. |
| Seuils de quota | **90 % / 100 % fixes** pour cette version (pas de réglage). |
| Daemon Android | **Service de premier plan opt-in** (« Suivi continu ») + **démarrage automatique au boot** si activé. Type retenu : **`specialUse`** (pas `dataSync`). |
| Bureau | **Parité des fonctionnalités** dans le même lot : seuils, rappel, journal, réglage, action « Gérer » et résumé en **meilleur effort** selon le serveur de notifications. |
| « Gérer » | Deep link direct vers la page « Volume de données » (Android et bureau). |
| Tranches | Passage à **2 h (12 barres)** sur Android **et** bureau, avec ajustements d'affichage mobile. |
| Mois / navigation | Pas de navigation vers les mois précédents ; 12 mois conservé dans **Historique**. |

## 2. Période liée : jour, semaine, mois calendaires

**Verdict : impact modéré, faisable sans changer la rétention.** La rétention
actuelle (30 jours passés archivés + aujourd'hui) couvre à la fois une semaine
calendaire (≤ 7 jours) et un mois calendaire de 31 jours (au pire 30 jours
passés + le jour courant). Aucun fichier de données ni migration nécessaires.

Changements nécessaires :

- **Fenêtre d'agrégation** : remplacer la fenêtre glissante par une fenêtre
  calendaire `période en cours → aujourd'hui` :
  - Jour : aujourd'hui ;
  - Semaine : lundi → aujourd'hui ;
  - Mois : 1er du mois → aujourd'hui.

  À appliquer dans `aggregate_period` (bureau `data.rs` + Android
  `AndroidCollector.aggregatePeriod`), les vues SSID (`ssid_period` /
  `ssidPeriod`) et les séries Aperçu (`week_for_day` / `weekForDay` pour la
  semaine, nouvelle série `month_days` pour le mois). `calendar_window` reste
  le helper glissant pour « hier » et les tests ; on ajoute un helper
  calendaire dédié (`period_window` / `periodWindow`) plutôt que de changer
  le sens du helper existant. `apps_period = 30` continue de porter le mode
  « Mois » côté contrat, sans changer les valeurs 1/7/30.
- **Série Aperçu** : semaine = barres lundi → aujourd'hui (1 à 7 barres) ;
  mois = nouvelle série `month_days` (1er → aujourd'hui, 1 à 31 barres)
  construite depuis les totaux journaliers déjà calculés, des deux côtés.
  `snapshot.months` reste la série 12 mois pour Historique.
- **Libellés** : puces `Aujourd'hui / Semaine / Mois` (ou `Jour / Semaine /
  Mois`) ; sous-titre Applications « semaine en cours » / « X jours mesurés
  cette semaine », « mois en cours » / « X jours mesurés ce mois » ; barre de
  date « Semaine en cours · jusqu'au … » / « Mois en cours · jusqu'au … ».
  `apps_period_days` reste la clé de mode (1/7/30) ; le nombre de jours
  réellement couverts est déjà exposé par `apps_period_covered` et les
  libellés.
- **Navigation** : flèches précédent/suivant et `selected_bin` uniquement en
  mode Jour ; `day_offset` remis à 0 en Semaine/Mois. Pas de navigation vers
  les semaines ni les mois précédents (choix de cohérence ; l'archive
  applications ne garde que 30 jours passés). Le Jour reste navigable dans
  l'historique disponible.
- **Limites à assumer** : en début de semaine/mois, la vue contient peu de
  barres (1 à 3) ; la vue 12 mois quitte l'Aperçu pour Historique ; sur
  Android, Historique reste limité à ~3 mois tant que `traffic.json` garde
  90 jours (étendre à 365 jours serait une phase séparée).
- **Quota** : sa période (`day/week/month/custom`) reste un réglage
  indépendant ; `prefs.period_bounds` (Python) et `Quota.periodBounds`
  (Kotlin) utilisent déjà la semaine lundi → dimanche et le mois calendaire,
  donc les bornes UI et quota sont désormais alignées.

Fichiers concernés : `network-monitor-ui/src/main.rs`, `data.rs`,
`android/.../AndroidCollector.kt`, `NetworkMonitorPlugin.kt` (si `month_days`
est ajouté au snapshot), `README.md`, `docs/android/CONTRATS.md`, tests
`data.rs` (et tests Android s'il y en a).

## 3. Daemon Android : `specialUse` + démarrage au boot

- **Type de service : `specialUse` recommandé.**
  - `dataSync` ne correspond pas à un suivi continu et, à partir d'Android 15
    (target 35+), il est plafonné à **6 h par 24 h** : inadapté à un daemon
    24/7.
  - `specialUse` n'a pas de plafond horaire. Il exige
    `FOREGROUND_SERVICE_SPECIAL_USE` et une propriété
    `android.app.PROPERTY_SPECIAL_USE_FGS_SUBTYPE` dans le manifeste. Une
    déclaration Play Console n'est requise que si l'application est publiée
    sur le Play Store (ici l'APK est distribué par la CI/GitHub).
- **Démarrage au boot** : ajouter `RECEIVE_BOOT_COMPLETED` + un
  `BootReceiver` qui relance le service si le réglage « Suivi continu » est
  activé. Le service est `START_STICKY`. Cela reste **du meilleur effort** :
  Android 12+ encadre les démarrages de service de premier plan depuis
  l'arrière-plan (exemption `BOOT_COMPLETED`, à vérifier sur target 35), et
  certains constructeurs (Xiaomi, Huawei, Samsung…) coupent les services en
  arrière-plan sauf si l'utilisateur autorise le démarrage automatique et
  désactive l'optimisation de batterie. Après un arrêt forcé par
  l'utilisateur, Android ne relance rien tant que l'application n'est pas
  rouverte.
- **Activation opt-in** : l'utilisateur active « Suivi continu » une fois
  (demande de `POST_NOTIFICATIONS`, explication batterie). Ensuite le service
  survit au reboot via le receiver. Si le démarrage au boot échoue sur un
  appareil, le service reste utilisable en l'activant depuis l'application.
- **Architecture** : collecteur unique partagé dans le processus
  (`MonitorRuntime` / singleton), utilisé par l'Activity (plugin JNI) et par
  le service. Le service tick toutes les 30–60 s avec un `ViewState` par
  défaut ; l'interface lit le même état. La notification `ongoing` du service
  est le résumé « Données utilisées aujourd'hui ».
- **Contraintes** : Doze diffère les ticks (pas de wake lock ; les buckets
  `NetworkStats` rattrapent au réveil) ; lecture du SSID en arrière-plan
  incertaine (localisation arrière-plan ou « SSID masqué ») ; sur Android
  13+, la notification du service peut être masquée par l'utilisateur sans
  arrêter le service.

## 4. Parité bureau

- **Seuils 90/100 + rappel quotidien + dédoublonnage** : module Python pur
  (`network_monitor/quota_notify.py`), évalué par `alertd` après
  `prefs.publish_quota()` (toutes les 60 s et au rechargement de config), pas
  dans `prefs.save_quota()` pour éviter les doublons. État
  `notify-state.json` dans `XDG_STATE_DIR` (écriture atomique).
- **Rappel quotidien** : réglage `alerts.quota_reminder` (défaut `true`) dans
  `config.py`, `actions.py` (`validate`, `read_state`), `alerts.rs` +
  formulaire de l'onglet Alertes ; côté Android `Alerts.kt`,
  `ContractStore.defaultConfig()`. Un rappel au plus une fois par jour local
  tant que le plafond est dépassé, sans doublon le jour du dépassement.
- **Journal** : événements `quota_warning`, `quota_exceeded`,
  `quota_reminder` dans `events.jsonl` ; extension des parseurs/libellés
  Rust (`data.rs`) et Kotlin (`Alerts.kt`), et de `actions.py`
  (`_format_events`).
- **« Gérer »** : `notify-send --action` dans un fil dédié (bloquant, dépend du
  serveur de notifications) ; au clic, lance `network-monitor` avec un
  marqueur (ex. `NETWORK_MONITOR_OPEN=quota`) pour ouvrir la page Volume.
  Meilleur effort : certains bureaux n'affichent pas les actions.
- **Résumé « Données utilisées aujourd'hui »** : pas de groupe ni de volet
  persistant sur bureau. Implémentation **meilleur effort** avec une
  notification remplaçable (`notify-send --print-id` / `--replace-id`,
  `--expire-time=0`, urgence basse) mise à jour ≤ 60 s ; le rendu dépend du
  serveur de notifications. **Validé** en meilleur effort.
- Le daemon bureau (`network-monitor-alertd.service`) tourne déjà en continu : pas
  de réglage « Suivi continu » nécessaire côté bureau.

## 5. Notifications Android (phase 1)

- Canaux : `network-monitor` existant (pics/nouvelles applis),
  `network-monitor-quota` (`IMPORTANCE_DEFAULT`), `network-monitor-status`
  (`IMPORTANCE_LOW`, silencieux).
- Groupe `network-monitor`, résumé ID `1000` (« Données utilisées
  aujourd'hui », Mobile / Wi-Fi du jour + état quota, `setGroupSummary`,
  `setOnlyAlertOnce`, `BigTextStyle` avec heure du dernier relevé, action
  « Gérer »), IDs `1101` avertissement jaune, `1102` dépassement rouge,
  `1103` rappel quotidien, `1001` alertes existantes.
- Machine à états idempotente : clé `period + start + end`, seuils 90/100,
  saut direct → dépassement seul, avertissement conservé, reset au changement
  de période, annulation si quota désactivé/en erreur, rappel quotidien selon
  le réglage. État `notify-state.json` (interne, non contractuel).
- Permission `POST_NOTIFICATIONS` demandée à l'activation et depuis le test.
- Deep link : `PendingIntent.getActivity` (`FLAG_UPDATE_CURRENT |
  FLAG_IMMUTABLE`) avec extra `open=quota` ; `MainActivity.onNewIntent` +
  cible consommée via le plugin ; côté Rust, ouverture de l'overlay
  `quota_open` au prochain snapshot.

## 6. Tranches 2 h (Android + bureau)

- Impact modéré, sans migration : passer les 8 tranches de 3 h à **12 tranches
  de 2 h** (00 h, 02 h… 22 h), `selected_bin` valide `0..11`, partout en même
  temps : `data.rs` (`bins_for_day`, `ssid_today_period`, `slice_for`),
  `AndroidCollector.kt` (`binsForDay`, `ssidTodayPeriod`, `sliceFor`, cache),
  `NetworkMonitorPlugin.kt`, `main.rs` (calculs `* 3`/`+ 3`, libellés
  « tranches de 2 h », « sur 2 »), tests et docs.
- UI mobile : activer `bars dense` dès 8 barres (au lieu de > 12) et
  n'afficher qu'une étiquette sur deux (00, 04, 08…) pour éviter le
  débordement.
- Corriger l'incohérence de doc sur la granularité des buckets
  (`README.md` « souvent 1 h ou 15 min » vs `COLLECTE.md` « souvent 2 h ») et
  garder la mention d'interpolation (la durée/alignement des buckets reste
  définie par l'appareil ; 2 h est la valeur courante la plus fréquente).

## 7. Phases et critères d'acceptation

| Phase | Livrables | Critères d'acceptation |
| --- | --- | --- |
| **1. Notifications Android + bureau** | Canaux/groupe/résumé/IDs/actions ; deep link Volume ; permission ; machine à états 90/100 + rappel réglable + état persistant + événements ; `quota_notify.py` + `alertd.py` ; réglage Alertes ; parité bureau (action et résumé meilleur effort) ; tests Kotlin/Python/Rust. | 89→90 % : un avertissement jaune une fois ; 100 % : dépassement rouge sans supprimer l'avertissement ; saut direct > 100 % : dépassement seul ; pas de doublon même période ; rappel une fois par jour si activé, rien si désactivé ; « Gérer » ouvre Volume ; changement de période réinitialise ; journal et point Alertes mis à jour ; tests verts. |
| **2. Période liée (semaine et mois calendaires)** | `apps_period` unique 1/7/30 ; fenêtres calendaires lundi → aujourd'hui et 1er → aujourd'hui ; séries Aperçu semaine et `month_days` ; liste d'apps Aperçu sur `apps_period` ; SSID partagé ; 12 mois dans Historique ; libellés/flèches ; tests. | Changer la période dans Applications met à jour Aperçu et SSID ; un mercredi, « Semaine » couvre lundi → mercredi ; le 1er du mois « Mois » couvre 1 → aujourd'hui ; le 31, le 1er du mois est inclus ; plus de liste d'apps d'aujourd'hui en Semaine/Mois ; 12 mois visible dans Historique. |
| **3. Tranches 2 h** | 12 barres bureau + Android, `selected_bin` 0..11, CSS/labels, tests, docs. | 12 barres identiques sur bureau et Android ; sélection d'une tranche 2 h correcte (détail, couverture, apps) ; pas de débordement mobile ; tests verts. |
| **4. Daemon Android opt-in** | `MonitorRuntime` partagé, `MonitorService` (`specialUse`), `BootReceiver`, réglage « Suivi continu », permission FGS + boot, notification `ongoing` = résumé, tick 30–60 s, gestion Doze/SSID arrière-plan. | Service démarre depuis l'app, survit au reboot si activé, met à jour le résumé et évalue les seuils app fermée ; désactivation arrête le service et retire la notification ; pas de crash si permission refusée ; test sur appareil réel. |

Les phases 2 et 3 sont indépendantes de la phase 1 et peuvent être menées en
parallèle ou interverties. La phase 4 vient après la phase 1 (elle réutilise
la machine à états et le résumé).

## 8. Points confirmés (plan validé, en attente du feu vert)

1. **Semaine** : calendaire, lundi → aujourd'hui, en cours uniquement (mêmes
   flèches réservées au Jour) — confirmé si impact modéré : **oui**.
2. **Bureau** : résumé et action « Gérer » en meilleur effort selon le serveur
   de notifications, reste à parité complète — **confirmé**.
3. **Android** : `specialUse` + `BootReceiver` en meilleur effort selon
   constructeur, avec repli sur activation manuelle du service — **confirmé**.
4. **Mois** : pas de navigation vers les mois précédents, 12 mois conservé
   uniquement dans Historique — **confirmé**.

**Reste à donner : le feu vert pour lancer l'implémentation** (phase 1 en
premier, puis 2 et 3, puis 4).
