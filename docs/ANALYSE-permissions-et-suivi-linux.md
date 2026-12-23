# Permissions regroupées dans Réglages et « Non attribué » Linux — analyse, axes, TODO et followup

> Statut : **mis en œuvre** (PERM-2 à PERM-6 et NA-1 à NA-4 ; validation réelle Android/Linux restant à faire). Analyse initiale sur `master` @ `a422516` (23/12/2026), implémentation sur `master` au 23/12/2026.
> Limites de la session : aucun appareil Android connecté en ADB ; les boîtes de
> dialogue système Android n'ont donc pas pu être observées en vrai. Les données
> Linux citées proviennent de l'état réel `~/.local/state/network-monitor/`
> relevé le 23/12/2026 vers 10:50 (heure locale, fichiers en cours d'écriture).
> `screenshots/` reste non suivi et n'a été ni modifié ni ajouté au dépôt.

## 1. Synthèse

Deux sujets distincts sont investigués ici, sans modification de code :

1. **Les contrats visuels liés aux permissions sont éclatés et incomplets.**
   Deux bandeaux globaux (« Permission Wi-Fi/localisation non accordée » et
   « Accès aux données d'utilisation non accordé », `main.rs:1675-1700`)
   s'affichent au-dessus de **tous** les onglets, tandis que la page
   « Réglages » ne contient aujourd'hui qu'un lien vers Diagnostics et deux
   chemins de données (`main.rs:2283-2309`). Le suivi continu Android et les
   consignes batterie/démarrage automatique restent dans l'onglet Alertes
   (`main.rs:2502-2507`, `main.rs:2582-2585`). Surtout :
   - la permission de notification n'est exposée nulle part dans le snapshot
     (`AndroidCollector.kt:1606-1607`, `data.rs:296-302`) ; seuls Wi-Fi et
     accès usage le sont ;
   - les actions `permissions --request` et `usage --open` sont bien exécutées,
     mais la boucle de suivi des actions de l'interface (`main.rs:516-560`)
     n'accepte que les tags `devices`, `alerts`, `tracking` et `quota` : leur
     message et leur erreur éventuelle sont ignorés ;
   - une action de permission rend la main **avant** le choix de l'utilisateur
     (dialogue système asynchrone), et aucun `onRequestPermissionsResult`
     n'existe dans `android/MainActivity.kt` : seul un snapshot ultérieur
     reflète la décision.
   Piste proposée (§2) : déplacer les états et actions de permissions dans une
   section dédiée de « Réglages », supprimer les bandeaux globaux, exposer
   `notification_permission_granted` avec le même repli `default_true` que les
   deux champs existants, et suivre les retours d'action dans l'interface.

2. **Le « Non attribué » Linux atteint ~92 % du trafic du jour, et une cause
   précise est confirmée.** Les sockets dont l'adresse locale est une IPv4
   encapsulée en IPv6 (`::ffff:192.168.0.26`) ne sont pas résolues par
   `lan.interface_for_address` : l'adresse existe dans la table sous
   `192.168.0.26`, pas sous `::ffff:192.168.0.26`. Ces sockets ont donc une
   interface vide. Comme `SocketTrafficReader` alimente quand même `Store.add`
   (`app-totals.json`) avec tout propriétaire trouvé, alors que
   `app_cells_by_interface(..., include_unknown=False)` écarte une interface
   vide pour `traffic.json`, les octets de ces applications sont comptés dans
   `app-totals.json` puis basculent dans le reliquat « Non attribué » de
   `traffic.json`. C'est cohérent avec l'écart observé : `ABDownloadManager`
   (~8,6 Mo) et `java` (~0,1 Mo) figurent dans `app-totals.json` mais dans
   aucune cellule de `traffic.json`.
   Le correctif d'adresse est ciblé et testable (§3), mais il ne fera pas
   disparaître tout le « Non attribué » : l'UDP/QUIC, les sockets root/autre
   UID, les connexions plus courtes qu'un relevé, les applications masquées et
   les adresses locales non résolues (wildcards, adresses ambiguës, bail DHCP
   récent) restent structurellement hors de la mesure TCP par socket.

## 2. Problème 1 — permissions dispersées et contrats visuels incomplets

### 2.1 Ce que le code fait aujourd'hui

| Endroit | Référence | Comportement actuel |
| --- | --- | --- |
| Bandeaux globaux | `network-monitor-ui/src/main.rs:1675-1700` | Hors de tout `if current_tab`, donc visibles sur tous les onglets. Affiche `!wifi_permission_granted` (bouton « Demander » → action `permissions --request`) et `!usage_access_granted` (bouton « Ouvrir les réglages » → `usage --open`). Aucun bandeau pour les notifications ni pour le service. |
| Page Réglages | `main.rs:2283-2309` | Seulement le lien vers Diagnostics et deux lignes de chemins (`config.json`, dossier d'état). |
| Permissions Android | `android/.../Permissions.kt:16-99` | `requiredWifiPermissions()` API 33+ = `NEARBY_WIFI_DEVICES` + `ACCESS_FINE_LOCATION` + `ACCESS_COARSE_LOCATION`, sinon fine + coarse ; `wifiGranted()` API 33+ = nearby **ou** fine, sinon fine ; `requestWifiPermission()` code 4242. `notificationGranted()` = `POST_NOTIFICATIONS` sur API 33+, vrai avant ; `requestNotificationPermission()` code 4243 (no-op avant 33). `usageGranted()` lit l'AppOp `OPSTR_GET_USAGE_STATS == MODE_ALLOWED` ; `openUsageSettings()` ouvre `ACTION_USAGE_ACCESS_SETTINGS` avec `package:<pkg>`. |
| Snapshot Android | `AndroidCollector.kt:1606-1607` et repli `:2361-2362` | N'expose que `wifi_permission_granted` et `usage_access_granted`. Pas de champ notification. |
| Snapshot Rust | `network-monitor-ui/src/data.rs:296-302`, repli bureau `:1937-1938` | `wifi_permission_granted` et `usage_access_granted` avec `#[serde(default = "default_true")]` ; le repli bureau force `true`. Pas de champ notification. |
| Actions Android | `AndroidActions.kt:143-173` | `permissions --request` demande uniquement Wi-Fi/localisation et renvoie `ok`, `wifi_permission_granted`, `usage_access_granted`, `message`. `usage --open` ouvre les réglages d'usage et renvoie `usage_access_granted`, `message`. |
| Actions alertes | `AndroidActions.kt:95-127`, `Alerts.kt:757-770` | `alerts --save` demande `POST_NOTIFICATIONS` si `enabled` ou `continuous` et démarre/arrête `MonitorService`. `alerts --test` déclenche la demande et renvoie `{"ok":false,"error":"permission de notification demandée"}` si `canNotify` est faux. Il n'y a pas d'action de permission de notification dédiée. |
| Suivi continu | `Alerts.kt:270-278`, `MonitorService.kt`, `BootReceiver.kt` | `serviceState()` renvoie `active` (`actif`/`arrêté`), `enabled` (`activé`/`désactivé`), `ok`, `error`. Service de premier plan `specialUse`, tick 60 s, notification `ongoing`, `startForeground` échoue proprement puis `stopSelf()`. Relance au boot en meilleur effort. |
| UI Alertes | `main.rs:2459-2606` | Affiche l'état du service, les réglages d'alertes, le bouton « Suivi continu » (Android), le bouton de test et une notice batterie/démarrage auto. Aucun état de permission de notification, ni de permission batterie/autostart. |
| Boucle d'actions | `main.rs:516-560` | Seuls les tags `devices`, `alerts`, `tracking` et `quota` mettent à jour un message ou déclenchent `refresh_now()`. Les tags `permissions` et `usage` ne sont jamais traités. |
| Cycle d'action | `companion.rs:320-337`, `android.rs:202-245`, `Permissions.kt:40-70` | L'action est lancée dans un fil et rend son compte rendu dès que l'appel revient. Les demandes système sont postées sur le fil UI (`runOnUiThread`), donc le compte rendu revient avant le choix de l'utilisateur. |

### 2.2 Problèmes constatés

1. **Contrat visuel éclaté.** Les permissions Wi-Fi et usage sont des
   bandeaux globaux ; le suivi continu et les consignes batterie sont dans
   Alertes ; les permissions n'apparaissent pas dans Réglages. Un utilisateur
   qui cherche « ce que l'application a le droit de faire » ne trouve ni état
   cohérent ni actions regroupées.
2. **Permission de notification invisible.** `POST_NOTIFICATIONS` conditionne
   les alertes, le résumé et le suivi continu, mais n'est affichée qu'à travers
   un test qui échoue ou une demande déclenchée par `alerts --save`. L'état
   n'est ni dans le snapshot ni dans l'UI.
3. **Retours d'action perdus.** `permissions --request` et `usage --open`
   renvoient un JSON `ok`/`message`, mais `main.rs:516-560` ignore ces tags :
   aucun état « en cours », aucun message de succès ou d'erreur, aucun
   `refresh_now()`. Le seul retour visible est indirect (le bandeau disparaît
   au snapshot suivant s'il est accordé).
4. **Décision asynchrone mal comprise par le retour immédiat.** `permissions
   --request` renvoie `wifi_permission_granted` calculé **au moment de
   l'appel**, avant l'affichage du dialogue ; `usage --open` renvoie `true`
   dès que `startActivity` ne lève pas, pas quand l'utilisateur a accordé.
   L'UI ne doit donc pas utiliser ces champs comme état final. Après le
   dialogue, seul le snapshot suivant (boucle toutes les 5 s,
   `data.rs:2009-2049`) donne le nouvel état ; `refresh_now()` ne peut être
   déclenché qu'après le retour de l'action, donc avant la fin du dialogue si
   l'utilisateur réfléchit.
5. **Pas de callback de résultat.** Aucun `onRequestPermissionsResult` dans
   `android/MainActivity.kt` ; ce n'est pas bloquant (le snapshot se rafraîchit
   toutes les 5 s), mais rend toute mise à jour immédiate impossible sans
   ajouter un mécanisme (callback ou action différée). À garder en tête pour
   l'UX : un état « en attente de réponse système » ne peut pas être fiable
   sans callback.
6. **Défaut initial et snapshot dégradé.** `Snapshot` dérive `Default`, donc
   `wifi_permission_granted`, `usage_access_granted` (et le futur champ
   notification) valent `false` dans `Snapshot::default()`, utilisé à
   l'initialisation de l'UI (`main.rs:383`, `data.rs:2012`) et par
   `degraded_snapshot` (`android.rs:96-102`). Avec les bandeaux globaux, un
   faux « permission non accordée » peut s'afficher brièvement ou lors d'une
   panne du pont Android, alors que le problème est la collecte, pas la
   permission. Le repli bureau de `data.rs:1937-1938` force `true`, mais
   `Default` ne le fait pas.
7. **Sémantique de `wifiGranted` et de `notificationGranted` à connaître.**
   - `wifiGranted` API 33+ accepte `NEARBY_WIFI_DEVICES` **ou**
     `ACCESS_FINE_LOCATION`, alors que la demande système porte sur les trois
     permissions ; le dialogue peut donc encore être proposé après un accord
     partiel. Ne pas « corriger » ce contrat sans validation.
   - `notificationGranted` ne vérifie que la permission runtime : sur
     Android 13+, un canal ou les notifications de l'application peuvent être
     coupés dans les réglages système alors que la permission est accordée.
     Une ligne « Notifications : accordées » pourrait être trompeuse ; il faut
     décider si le contrat expose la permission runtime ou l'état effectif
     (`NotificationManager.areNotificationsEnabled()` existe depuis l'API 24,
     sans dépendance AndroidX).
   - `usageGranted` est un AppOp spécial : pas de dialogue de permission
     possible, l'utilisateur doit passer par les réglages système.
8. **Batterie / démarrage automatique sans état fiable.** La notice Android
   est statique. Il n'existe pas d'API standard pour l'autorisation de
   démarrage automatique des constructeurs ; `PowerManager.isIgnoringBatteryOptimizations`
   existe pour l'optimisation de batterie, mais ouvrir directement la demande
   d'exemption implique `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` et une politique
   Play à évaluer. Ne pas inventer de booléen « autostart accordé ».
9. **Contrats existants à préserver.**
   - noms et sens de `wifi_permission_granted`, `usage_access_granted` ;
   - repli bureau `default_true` / `true` ;
   - codes de requête Android 4242 (Wi-Fi/localisation) et 4243
     (notifications) ;
   - formes JSON des actions (`ok`, `errors`, `message`, champs booléens) et
     `service.active` / `service.enabled` en chaînes ;
   - clés de configuration `alerts.*` et comportement de `alerts --save`
     (démarrage/arrêt du service, demande de `POST_NOTIFICATIONS`).

### 2.3 Modèle visuel proposé pour la page « Réglages » (à valider)

Principe : **aucun bandeau global pour les permissions**. Les états et
actions vivent dans « Réglages » sur Android ; les messages contextuels qui
existent déjà dans les pages métier restent (par exemple l'état vide
« Accès aux données d'utilisation requis pour lister les applications. » dans
`main.rs:1032-1033`, ou `SSID masqué`). Un éventuel point discret sur l'icône
Réglages pour signaler qu'une permission manque est une option, pas une
obligation (voir décisions).

Structure proposée de l'onglet Réglages (Android) :

```text
Réglages
Network Monitor

Autorisations
  Wi-Fi et localisation       [À accorder]   Demander
    Le SSID Wi-Fi peut être masqué sans cette autorisation.
  Accès aux données d'utilisation [À accorder] Ouvrir les réglages
    Seule Network Monitor est mesurable ; les autres applications sont absentes.
  Notifications               [Accordées / À accorder] Demander
    Les alertes, le résumé et le suivi continu ne s'affichent pas sans elles.

Suivi continu et arrière-plan
  Service                     [actif]        activé
    Le suivi continu se règle dans l'onglet Alertes.
  Batterie et démarrage auto  (notice)
    Pour fiabiliser l'arrière-plan, autorisez le démarrage automatique et
    désactivez l'optimisation de batterie pour Network Monitor.

Diagnostics
  [lien vers Diagnostics]

Données
  Configuration : ~/.config/network-monitor/config.json
  État versionné : ~/.local/state/network-monitor/
```

Règles proposées :

| Ligne | État affiché | Condition | Action | Effet attendu |
| --- | --- | --- | --- | --- |
| Wi-Fi et localisation | `Accordée` / `À accorder` | `snapshot.wifi_permission_granted` | « Demander » → `permissions --request` (4242). Optionnel : « Ouvrir les réglages » si refus définitif (pas d'action existante). | Le SSID peut être lu ; sinon `SSID masqué`. |
| Accès aux données d'utilisation | `Accordé` / `À accorder` | `snapshot.usage_access_granted` | « Ouvrir les réglages » → `usage --open`. | `NetworkStatsManager` peut lister les applications. |
| Notifications | `Accordées` / `À accorder` (ou `Non requises` avant Android 13) | nouveau `snapshot.notification_permission_granted` (ou état effectif, à trancher) | Bouton à définir : action dédiée recommandée, voir ci-dessous. | Alertes, résumé et notification du service peuvent s'afficher. |
| Suivi continu | `actif`/`arrêté`, `activé`/`désactivé` | `snapshot.service` | Lecture seule ; le réglage reste dans Alertes (ou déplacé, décision à prendre). | Visibilité de l'état sans dupliquer le formulaire d'alertes. |
| Batterie / démarrage auto | notice informative | Android uniquement | Aucune action engageante par défaut. | Déplace la notice actuelle de l'onglet Alertes vers Réglages. |

Choix proposés pour l'action « Notifications » :

1. **Option recommandée : action dédiée** `permissions --request-notifications`
   (ou `permissions --notifications`) appelant
   `Permissions.requestNotificationPermission()` (code 4243). En cas de refus
   définitif, prévoir `permissions --open-notifications` avec
   `Settings.ACTION_APP_NOTIFICATION_SETTINGS` +
   `Settings.EXTRA_APP_PACKAGE` ; le comportement exact selon constructeur
   reste à valider sur appareil.
2. Réutiliser `alerts --test` : le code demande déjà `POST_NOTIFICATIONS` et
   renvoie un message clair, mais mélange « tester une notification » et
   « accorder une permission », avec un `ok:false` normal en cas de demande.
   Moins propre pour une ligne de permission.
3. Élargir `permissions --request` à Wi-Fi + notifications : couplage et
   deux dialogues successifs à gérer ; déconseillé sans validation.

Gestion du retour d'action proposée :

- ajouter dans la boucle `main.rs:516-560` le traitement des tags
  `permissions` et `usage` avec des signaux dédiés (par exemple
  `perm_busy`, `perm_ok`, `perm_msg`) ;
- afficher le message sous la section « Autorisations » (pas en bandeau
  global), avec le style `datanote` / `info` / `error` déjà utilisé ;
- appeler `data::refresh_now()` à la réception du compte rendu (et accepter que
  l'état de permission ne change qu'au snapshot suivant si le dialogue est
  encore ouvert) ;
- ne pas écrire les booléens renvoyés par `permissions --request` dans l'état
  local de l'UI comme s'ils étaient définitifs ;
- conserver l'exclusion mutuelle actuelle des actions (`companion::start_action`
  n'accepte qu'une action à la fois) et désactiver les boutons pendant
  `busy`, ou afficher « Une action est déjà en cours. ».

Options à trancher :

- **Desktop** : afficher dans Réglages une section « Autorisations » avec une
  ligne neutre « Aucune autorisation système requise sur ordinateur » (pour un
  contrat identique), ou masquer complètement la section et ne garder que
  Diagnostics/Données. Recommandation : ligne neutre, sans état « non
  accordé » ni bouton.
- **Indicateur sur l'icône Réglages** : un point ou une puce discrète si une
  permission manque, ou rien du tout par respect strict du « tout dans
  Réglages ». Recommandation : rien par défaut, à reconsidérer si la
  découvrabilité est insuffisante.
- **Emplacement du suivi continu** : le laisser dans Alertes (où
  `alert_form` et `alerts --save` le gèrent déjà) avec affichage en lecture
  seule dans Réglages, ou déplacer aussi le bouton et la notice dans Réglages
  en adaptant l'enregistrement. Recommandation : laisser le contrôle dans
  Alertes pour ne pas dupliquer le formulaire ni changer le contrat de
  sauvegarde ; Réglages expose l'état et la notice.
- **Sémantique de `notification_permission_granted`** : permission runtime
  seule (cohérente avec `Permissions.notificationGranted` / `canNotify`) ou
  état effectif incluant `areNotificationsEnabled()` et les canaux. Si l'état
  effectif est retenu, prévoir un libellé qui ne promette pas que la
  permission système est la seule cause.
- **Android < 13** : `notificationGranted()` renvoie `true` sans permission
  runtime. Afficher « Accordées » ou « Non requises » nécessite soit de
  connaître le niveau d'API côté Rust, soit d'accepter « Accordées » avec une
  explication « permission requise à partir d'Android 13 ».

### 2.4 Contrat de données et d'actions

Existant à conserver :

```json
// Snapshot (Android et replis)
"wifi_permission_granted": true,
"usage_access_granted": true,
"service": { "active": "actif", "enabled": "désactivé", "ok": true, "error": "" }
```

Ajout proposé, minimal et rétrocompatible :

```json
// Snapshot Android (snapshot normal et fallback), Rust : serde(default = "default_true")
"notification_permission_granted": true
```

- `data.rs` : nouveau champ `#[serde(default = "default_true")]` dans
  `Snapshot` ; repli bureau `true`, comme les deux autres.
- `AndroidCollector.kt:1606-1607` et `:2361-2362` : ajouter
  `Permissions.notificationGranted(appContext)` (ou la fonction d'état effectif
  retenue).
- Champs existants inchangés ; aucun nouveau `kind` de contrat de fichier.
- Actions existantes inchangées : 4242, 4243, `permissions --request`,
  `usage --open`, `alerts --test`, `alerts --save`.
- Action nouvelle éventuelle : `permissions --request-notifications` (et
  éventuellement `permissions --open-notifications`) ; à figer dans
  `docs/android/CONTRATS.md` avant implémentation.

### 2.5 Tests et validation proposés pour l'axe permissions

- **Rust (`network-monitor-ui/src/data.rs`)** : désérialiser un snapshot
  Android ancien sans `notification_permission_granted` → `true` ; avec `false`
  → `false` ; vérifier les replis bureau (`wifi`, `usage`,
  `notification` à `true`) ; vérifier le cas `Snapshot::default()` si le défaut
  est modifié.
- **Android JVM** : les tests existants (`AlertsQuotaTest`, `AlertsSpikeTest`,
  `AppBucketsTest`, `AppsStatusTest`, `SharingTest`, etc.) ne lancent pas
  d'API Android réelles (pas de Robolectric/AndroidX dans
  `android/build.gradle.kts`). Pour tester la logique de permission, extraire
  une fonction pure de décision (par exemple normalisation des adresses, ou
  validation de message) ou tester `AndroidActions.execute` sur `usage`/
  `permissions` sans dialogue ; sinon prévoir une validation instrumentée sur
  appareil, hors de la CI JVM actuelle.
- **Validation réelle sur appareil Android** (aucun appareil connecté pendant
  cette analyse) :
  1. Android 13+ : accorder/refuser `POST_NOTIFICATIONS`, vérifier l'état dans
     Réglages, `alerts --test` et la notification du service ; couper les
     notifications dans les réglages système et vérifier si l'état affiché
     reste honnête.
  2. Wi-Fi/localisation : accorder/refuser via le bouton « Demander », vérifier
     que le dialogue s'ouvre (code 4242) et que l'état se met à jour au
     snapshot suivant ; tester un refus définitif.
  3. Usage access : ouvrir les réglages (AppOps), accorder/retirer, vérifier
     `usage_access_granted` et la liste Applications ; vérifier le comportement
     du bouton quand l'activité est absente.
  4. Vérifier qu'aucun bandeau global n'apparaît sur les autres onglets, que la
     page Réglages reste lisible en petit écran, et que le message d'action
     s'affiche dans Réglages (et non dans Alertes).
  5. Desktop : vérifier que Réglages n'affiche ni permission manquante ni
     bouton Android, et que le snapshot sans le nouveau champ reste accepté.

## 3. Problème 2 — suivi Linux et « Non attribué » élevé

### 3.1 Constat chiffré (relevé du 23/12/2026 vers 10:50)

- `traffic.json`, jour `2026-12-23` : total ~1 057 983 728 octets ; cellule
  `Non attribué` ~973 471 028 octets, soit **92,0 %** ; trafic attribué aux
  applications ~84 512 700 octets.
- Presque tout le « Non attribué » est sur la même interface et le même réseau :

| Cellule | Reçu | Envoyé | Total |
| --- | ---: | ---: | ---: |
| `Non attribué` / `MAHEFA-AP` / `wlp0s20f3` | 895 545 267 | 77 415 553 | 972 960 820 |
| `Non attribué` / `SSID masqué` / `wlp0s20f3` | 409 132 | 101 076 | 510 208 |

- Applications réellement attribuées au même moment : `firefox` ~43,7 Mo,
  `opencode` ~34,9 Mo, `ssh` ~2,9 Mo, `git-remote-http` ~2,83 Mo,
  `curl` ~0,12 Mo, `pingsender` ~0,07 Mo.
- Historique récent du pourcentage « Non attribué » : 18/12 37,2 % ;
  19/12 66,6 % ; 20/12 66,2 % ; 21/12 79,0 % ; 22/12 73,8 % ; 23/12 92,0 %.
  Le phénomène est ancien et s'est aggravé avec les jours de forte
  consommation.
- **Écart confirmé entre les deux magasins** : `app-totals.json` totalise
  ~93,64 Mo pour le jour, alors que les cellules applicatives de `traffic.json`
  n'en totalisent que ~84,51 Mo (écart ~9,1 Mo). Deux applications présentes
  dans `app-totals.json` sont **absentes** des cellules de `traffic.json` :
  `ABDownloadManager` (~8,60 Mo) et `java` (~0,10 Mo). Le reste de l'écart est
  faible et peut venir du décalage temporel des deux écritures.

### 3.2 Mécanique actuelle : où passent les octets

1. `SocketTrafficReader.run` (`network-monitor-companion/network_monitor/alertd.py:252-345`)
   lit toutes les secondes (`SAMPLE_SECONDS = 1.0`) les sockets TCP via
   `sockets.read()` (`ss -tinpH -e`). Pour chaque socket, il calcule l'écart de
   compteurs depuis le relevé précédent, retrouve le propriétaire par
   `/proc/<pid>/fd` (`sockets.owners`, même UID), puis construit :
   - `window` : octets par nom de propriétaire ;
   - `by_interface` : octets par `(nom, interface)` où l'interface vient de
     `interface_for_local(local)` ;
   - `by_process` : octets par `(pid, nom, interface)`.
   Une socket vue pour la première fois n'est comptée intégralement que si le
   processus propriétaire a démarré après le démon ; sinon le delta est nul
   (pour ne pas attribuer un historique antérieur au lancement).
2. `AlertDaemon.on_window` (`alertd.py:574-652`) retire les octets des
   interfaces ignorées et des applications masquées, puis :
   - construit `attributed_cells` via `app_cells_by_interface(...,
     include_unknown=False)` (`alertd.py:24-51`) : une cellule dont
     l'interface est vide est **écartée** ;
   - construit `live_cells` avec `include_unknown=True` pour les débits en
     direct ;
   - ajoute à `Store.add` (`store.py:160-171`, qui alimente `app-totals.json`
     et `app-hours.json`) **tous** les noms de `window` non masqués, sans
     exiger d'interface ;
   - accumule `attributed_cells` dans `_app_pending` pour `traffic.json`.
3. `tick` transmet `_app_pending` à `TrafficTracker.record`
   (`traffic_store.py:308-367`). Celui-ci compte les octets par application
   dans `traffic.json`, puis, pour chaque interface et chaque réseau, déduit
   les octets déjà attribués du débit d'interface mesuré par `RateSampler` et
   inscrit le reste sous `APP_OTHER = "Non attribué"`.

Deux chemins de divergence en découlent :

- **Interface vide (bug d'adresse locale).** Un propriétaire connu mais dont
  l'adresse locale ne résout pas d'interface est compté dans `window` →
  `app-totals.json`, mais pas dans `attributed_cells` → `traffic.json`. Ses
  octets sont donc comptés dans `app-totals.json` **et** restent dans le
  reliquat « Non attribué » de l'interface dans `traffic.json`. C'est
  exactement le cas observé pour `ABDownloadManager` et `java`.
- **Applications masquées.** `tracking.excluded_apps` (ici `kdeconnectd`)
  retire l'application de `window` et des cellules applicatives ; ses octets
  ne sont donc ni dans `app-totals.json` ni dans `traffic.json` comme
  application, et le reliquat d'interface les classe mécaniquement en
  « Non attribué ». C'est cohérent avec « les applis masquées ne sont pas
  mesurées », mais mérite d'être dit explicitement dans la documentation et
  l'infobulle.

### 3.3 Bug confirmé des adresses IPv4 encapsulées en IPv6

`lan.parse_interface_addresses` (`lan.py:43-63`) analyse `ip -o addr show` et
stocke les adresses sous leur forme compressée. Sur la machine :

```text
addresses = {'192.168.0.26': 'wlp0s20f3',
             'fe80::4978:e95e:7f98:e047': 'wlp0s20f3', ...}
```

Or une socket dual-stack vue par `ss` peut avoir comme adresse locale
`[::ffff:192.168.0.26]:49060`. Les vérifications faites :

```text
socket_address("[::ffff:192.168.0.26]:49060") == "::ffff:192.168.0.26"
lan.interface_for_address("::ffff:192.168.0.26", adresses) == ""
lan.interface_for_address("192.168.0.26", adresses) == "wlp0s20f3"
ipaddress.ip_address("::ffff:192.168.0.26").ipv4_mapped == IPv4Address('192.168.0.26')
```

La cause est donc précise : `interface_for_address` (`lan.py:66-79`) compare
la forme `::ffff:192.168.0.26` à une table qui ne contient que
`192.168.0.26`. Une socket réellement présente sur la machine portait bien
`::ffff:192.168.0.26` comme adresse locale ; elle appartenait à `kdeconnectd`
(exclu de la mesure), ce qui prouve que le format existe sur ce système. Pour
`ABDownloadManager` et `java`, aucune socket active n'a été capturée au moment
de l'échantillon : l'hypothèse d'une adresse encapsulée (ou d'une socket non
résolue) est **plausible mais pas directement prouvée** pour ces deux
processus ; l'écart entre `app-totals.json` et `traffic.json` reste, lui,
constaté.

Autres cas d'interface vide dans `sockets.socket_address` (`sockets.py:28-42`) :

- `*`, `0.0.0.0`, `::` renvoient `""` : une socket locale wildcard ne peut pas
  être rattachée à une interface, même si son propriétaire est connu ;
- une adresse IP présente sur plusieurs interfaces est marquée ambiguë
  (`None` dans `parse_interface_addresses`) puis renvoyée vide par
  `interface_for_address` ;
- une adresse IPv6 avec zone (`fe80::…%wlp0s20f3`) est correctement résolue
  par le scope (`lan.py:69-73`) ;
- `_address_interfaces` n'est relu que toutes les 60 s (ou au changement de
  SSID) (`alertd.py:654-669`) : une nouvelle adresse/DHCP peut rester non
  résolue jusqu'à ce rafraîchissement ;
- `sockets.owners` mémorise définitivement `None` pour un inode introuvable
  (socket d'un autre UID/root) : ces sockets ne sont jamais attribuées ;
- une socket dont l'adresse locale est valide mais dont le propriétaire n'est
  pas trouvé dans `/proc` est ignorée de `window` et reste dans le reliquat
  d'interface.

### 3.4 Causes structurelles restantes du « Non attribué »

Même après correction des adresses encapsulées, le reliquat ne tombera pas à
zéro. À documenter clairement et à distinguer du bug :

| Cause | Mécanisme | Réductible sans privilège ? |
| --- | --- | --- |
| UDP / QUIC | `ss -tinpH -e` ne lit que le TCP ; l'UDP n'a pas de compteur par socket dans `tcp_info`. QUIC, DNS, etc. ne sont comptés que par les compteurs d'interface, donc en reliquat. | Non. Nécessiterait capture/eBPF ou comptabilité privilégiée. |
| Sockets root / autre UID | `/proc/<pid>/fd` est illisible pour les autres UID ; `sockets.owners` ne voit que les processus accessibles. | Non sans privilège. |
| Connexions courtes | Un relevé par seconde : une connexion ouverte et fermée entre deux relevés disparaît de `ss` ; ses octets restent dans le compteur d'interface. | Non sans réduire l'intervalle ou capturer les événements. |
| Applications masquées | `tracking.excluded_apps` retire l'application des mesures ; ses octets reviennent au reliquat d'interface. | Comportement voulu ; à expliquer dans l'UI/docs (ou afficher un libellé dédié si décidé). |
| Adresses locales wildcard/ambiguës | `0.0.0.0`, `::`, `*` ou adresse multi-interfaces non résolue. | Partiellement : wildcard non rattachable ; ambiguïté à traiter au cas par cas. |
| Adresse/DHCP récent | Table d'interfaces rafraîchie toutes les 60 s. | Oui, en rafraîchissant à la demande (voir NA-3). |
| Overhead, retransmissions, non-TCP | Les compteurs d'interface incluent les en-têtes et tous les paquets ; `tcp_info` mesure les octets applicatifs observés. | Non ; écart de mesure normal. |
| `quota`/SSID exclus | Trafic des interfaces ignorées ou partage Wi-Fi exclu de certaines mesures ; le total général vnstat peut différer de la somme `traffic.json`. | Déjà documenté dans `README.md` et `docs/android/COLLECTE.md`. |

Complément documentaire : `README.md` (section « Mesure et limites ») et
`docs/android/COLLECTE.md` mentionnent déjà TCP seul, l'UDP/QUIC, les autres
UID et les connexions courtes. Il faut y ajouter le cas des applications
masquées reversées dans « Non attribué » et, après correction, la distinction
entre le bug d'adresse et ces limites structurelles. À noter aussi que le
libellé historique « Autre » utilisé dans certaines infobulles/anciens textes
correspond désormais à `Non attribué` ; vérifier la cohérence des libellés
(sans changement de contrat JSON).

### 3.5 Correctifs proposés pour le suivi Linux

1. **Normaliser les adresses IPv4-mapped (correctif prioritaire).**
   - Dans `lan.py`, ajouter une fonction pure de normalisation, par exemple
     `canonical_address(text)` : retirer la zone `%…` après l'avoir utilisée
     pour le scope, parser avec `ipaddress.ip_address`, et si
     `address.ipv4_mapped` n'est pas `None`, renvoyer la forme IPv4
     (`str(address.ipv4_mapped)`), sinon `address.compressed`.
   - Utiliser cette normalisation dans `parse_interface_addresses` (clé
     stockée) **et** dans `interface_for_address` (après le cas du scope et
     avant la recherche). Ainsi `::ffff:192.168.0.26`, `::ffff:c0a8:1a` et
     `192.168.0.26` désignent la même interface ; une IPv6 normale et une
     adresse avec zone continuent de fonctionner.
   - Option à trancher : appliquer la même normalisation à
     `sockets.peer_address` / `by_ip` pour que `ip-hours.json` ne sépare pas
     `::ffff:8.8.8.8` de `8.8.8.8`. Attention à la compatibilité de lecture
     des clés déjà écrites : les anciennes entrées resteraient distinctes, les
     nouvelles seraient fusionnées ; l'UI lit des clés arbitraires. À décider
     et tester séparément.
2. **Traiter le cas de l'interface inconnue (décision à prendre).**
   - Option A (minimale) : corriger les adresses et laisser le comportement
     actuel pour les sockets restantes sans interface (comptées dans
     `app-totals.json`, absentes de `traffic.json`, en reliquat). C'est simple
     mais conserve l'écart entre les deux magasins.
   - Option B (cohérence) : ne plus ajouter dans `Store.add` les noms dont
     toutes les sockets sont sans interface, afin que `app-totals.json` et
     `traffic.json` montrent les mêmes applications. Effet de bord : une
     nouvelle application non résolue ne serait plus comptée dans
     `app-totals.json` tant que son interface n'est pas connue ; à vérifier
     avec les alertes « nouvelle application » (qui lisent `window`).
   - Option C (observabilité) : garder le comportement actuel mais exposer un
     diagnostic des octets à interface non résolue (journal ou compteur
     interne), sans modifier les contrats de fichiers.
   Recommandation : appliquer d'abord le correctif d'adresse, mesurer
   l'écart résiduel, puis choisir B ou C selon le volume restant. Ne pas
   inventer une interface pour ces octets et ne pas les ajouter à
   `traffic.json` sous une cellule `iface: ""` sans mécanisme de déduction
   (risque de double comptage avec le reliquat d'interface).
3. **Rafraîchir les adresses à la demande (NA-3).**
   Dans `SocketTrafficReader`, quand `interface_for_local(local)` renvoie `""`
   pour une adresse locale qui n'est ni un wildcard (`0.0.0.0`, `::`, `*`) ni
   vide, déclencher une relecture de `lan.interface_addresses()` limitée en
   fréquence (par exemple au plus une fois toutes les 5 s), afin de réduire la
   fenêtre de 60 s après un nouveau bail. Vérifier que le coût de `ip -o addr
   show` reste acceptable.
4. **Ne pas essayer de résoudre l'UDP/QUIC ou les sockets root sans privilège.**
   Documenter que ces octets restent dans « Non attribué » ; toute solution
   exacte (eBPF, comptabilité noyau, VPN local) sort du périmètre et change
   les privilèges/limites de l'outil.
5. **Vérifier `ss` et les états de sockets.** `sockets.parse_ss` ignore les
   sockets dont l'adresse distant est vide ou loopback. Les sockets en écoute
   ou sans compteurs `tcp_info` ne doivent pas être comptées ; après le
   correctif, vérifier qu'aucune socket `ESTAB` légitime avec adresse locale
   IPv4-mapped n'est encore ignorée. Une socket `0.0.0.0`/`::` observée en
   dehors des états d'écoute doit être documentée comme non résolue.

### 3.6 Tests et validation proposés pour le suivi Linux

- **Tests unitaires Python** (fichier `tests/test_lan.py` à créer, ou ajout dans
  `tests/test_sockets.py` / `tests/test_alertd.py`) :
  1. `parse_interface_addresses` avec `inet 192.168.0.26/24` sur `wlp0s20f3`
     puis `interface_for_address("::ffff:192.168.0.26", adresses) == "wlp0s20f3"` ;
  2. forme hexadécimale `::ffff:c0a8:1a` et majuscules → même résultat ;
  3. IPv4 normale, IPv6 normale et adresse avec zone `%wlp0s20f3` → résolution
     inchangée ;
  4. `*`, `0.0.0.0`, `::`, chaîne vide et adresse ambiguë → `""` ;
  5. `parse_interface_addresses` avec une ligne IPv6 mappée si `ip` en produit
     un jour → clé normalisée ;
  6. si la normalisation des pairs est retenue : `by_ip` / `peer_address`
     fusionnent `::ffff:8.8.8.8` et `8.8.8.8`, et les anciennes entrées
     restent lisibles.
- **Tests d'intégration `alertd` / `traffic_store`** :
  - simuler un lot `SocketTrafficReader` avec une socket propriétaire
    `app` et adresse locale `::ffff:192.168.0.26` ; vérifier que
    `by_interface` porte l'interface `wlp0s20f3`, que `app_cells_by_interface`
    produit une cellule attribuée et que `TrafficTracker.record` déduit ces
    octets du reliquat d'interface ;
  - tester le cas d'une interface vide pour verrouiller l'option retenue
    (A/B/C) et vérifier `app-totals.json` vs `traffic.json` ;
  - tester une application présente dans `tracking.excluded_apps` : absente
    des cellules applicatives et son trafic inclus dans le reliquat ;
  - vérifier que les tests existants de `test_traffic_store.py` (déduction
    « Non attribué »), `test_alertd.py` et `test_sockets.py` restent verts.
- **Validation réelle Linux** :
  1. relever `ss -tinpH -e` avant/après en présence d'une socket
     `::ffff:192.168.0.26` (par exemple `kdeconnectd` ou un client dual-stack)
     et vérifier que `interface_for_address` renvoie `wlp0s20f3` ;
  2. comparer `traffic.json`, `app-totals.json` et le total d'interface vnstat
     sur une période de téléchargement (par exemple avec
     `ABDownloadManager`, `java`, `firefox`) ;
  3. vérifier que les applications auparavant présentes dans `app-totals.json`
     seulement apparaissent désormais dans les cellules de `traffic.json` et
     que le « Non attribué » baisse du montant correspondant, sans prétendre
     le supprimer ;
  4. consigner le reliquat restant comme UDP/QUIC, root/autre UID, connexions
     courtes, applications masquées et éventuels wildcards.

## 4. Axes de travail

| Axe | Objectif | Fichiers principaux | Priorité |
| --- | --- | --- | --- |
| **PA. Contrat visuel Réglages et permissions** | Regrouper états/actions de permissions dans Réglages, supprimer les bandeaux globaux, gérer les retours d'action et l'asynchronisme. | `network-monitor-ui/src/main.rs`, `data.rs`, `android/.../Permissions.kt`, `AndroidActions.kt`, `AndroidCollector.kt`, `docs/android/CONTRATS.md` | P0 (spécification), P1 (implémentation) |
| **PB. Observabilité notification** | Exposer `notification_permission_granted` (ou état effectif) sans casser les champs existants ; décider de l'action dédiée et de l'ouverture des réglages de notification. | `AndroidCollector.kt`, `Permissions.kt`, `AndroidActions.kt`, `data.rs`, `main.rs` | P1 |
| **PC. Correctif adresses Linux** | Normaliser les IPv4-mapped dans `lan` et rattacher les sockets à leur interface ; décider du cas interface inconnue et du rafraîchissement des adresses. | `network-monitor-companion/network_monitor/lan.py`, `sockets.py`, `alertd.py`, `tests/test_lan.py`/`test_sockets.py`/`test_alertd.py` | P0 |
| **PD. Documentation et tests** | Expliquer le « Non attribué » restant, l'écart `app-totals`/`traffic`, les applications masquées, et tester les contrats anciens/nouveaux. | `README.md`, `docs/ANDROID.md`, `docs/android/{CONTRATS,COLLECTE,VALIDATION}.md`, tests | P1/P2 |

## 5. TODO

### P0/P1 — permissions et page Réglages

- [x] **PERM-1 (spécification)** : validé et implémenté — section
  « Autorisations » à trois lignes dans Réglages, état du suivi continu et
  notice batterie/démarrage auto en lecture seule dans Réglages (le contrôle
  reste dans Alertes), ligne neutre sur ordinateur, aucun indicateur sur
  l'icône Réglages, bandeaux globaux supprimés.
- [x] **PERM-2 (contrat snapshot)** : implémenté — `notification_permission_granted`
  exposé dans `AndroidCollector.kt` (snapshot et repli) et `data.rs`
  (`#[serde(default = "default_true")]`, repli bureau `true`), champs et codes
  existants inchangés. Sémantique retenue : permission runtime
  (`Permissions.notificationGranted`, `POST_NOTIFICATIONS` sur Android 13+,
  toujours `true` avant), cohérente avec `canNotify`.
- [x] **PERM-3 (actions et retours)** : implémenté — tags
  `permissions`/`usage` suivis dans la boucle `main.rs` (occupé, message,
  `refresh_now()`), les booléens du compte rendu ne servent pas d'état final.
  Actions ajoutées : `permissions --request-notifications` (code 4243) et
  `permissions --open-notifications` (`ACTION_APP_NOTIFICATION_SETTINGS`,
  repli `ACTION_APPLICATION_DETAILS_SETTINGS`) ; `alerts --test` inchangé.
- [x] **PERM-4 (UI Réglages)** : implémenté — section Autorisations (trois
  lignes, états et actions), section Suivi continu et arrière-plan (état
  service/option, notice batterie/démarrage auto, lien vers Alertes),
  Diagnostics et Données ; bandeaux globaux supprimés ; messages contextuels
  Applications et SSID conservés. L'état `service.active` reconnaît `active`
  (bureau) et `actif` (Android), avec libellé adapté.
- [x] **PERM-5 (défaut/dégradé)** : implémenté — champ interne `loaded`
  (non sérialisé) mis à vrai à la lecture d'un snapshot Android réel et laissé
  faux pour `Snapshot::default()` et `degraded_snapshot` ; Réglages affiche
  alors une attente plutôt qu'un faux refus. Tests Rust de désérialisation
  ancien/nouveau snapshot, repli bureau et snapshot dégradé ajoutés.
- [ ] **PERM-6 (tests Android et validation réelle)** : tests JVM ajoutés
  (`PermissionsTest`, 67 tests JUnit au total) et checklist de validation
  ajoutée dans `docs/android/VALIDATION.md` (notification accordée/refusée/
  coupée, Wi-Fi 4242, AppOps usage, absence de bandeaux globaux,
  rafraîchissement après dialogue, refus définitif). Aucun appareil n'étant
  connecté pendant cette session, validation réelle restant à faire.

### P0/P1 — suivi Linux

- [x] **NA-1 (correctif principal)** : implémenté — `lan.canonical_address`
  normalise les IPv4-mapped (IPv4, hexadécimal, majuscules, IPv6 complète) et
  est utilisé dans `parse_interface_addresses`/`interface_for_address` ;
  zones IPv6, wildcards et adresses invalides conservés ; `sockets.peer_address`
  et `by_ip` normalisent aussi les adresses distantes (`ip-hours.json`).
- [x] **NA-2 (interface inconnue)** : option B retenue et implémentée — les
  octets des sockets sans interface résolue ne sont plus ajoutés à
  `app-totals.json` (aligné sur `traffic.json` avec `include_unknown=False`)
  et restent dans le reliquat « Non attribué » de `traffic.json` ; test
  ajouté, aucune cellule `iface: ""` dans `traffic.json`.
- [x] **NA-3 (fraîcheur des adresses)** : implémenté — `AlertDaemon._interface_for_local`
  relit `lan.interface_addresses()` au plus une fois toutes les 5 s
  (`ADDRESS_RETRY_SECONDS`) pour une adresse locale réelle non résolue ; les
  wildcards et adresses invalides ne déclenchent rien.
- [x] **NA-4 (tests Python)** : implémenté — `tests/test_lan.py` (normalisation,
  IPv6, zones, wildcards, ambiguïté), tests `sockets` (socket mappée, adresses
  distantes) et `alertd` (interface vide/reliquat, rafraîchissement 5 s) ;
  suite Python à 136 tests.
- [ ] **NA-5 (validation réelle)** : à faire sur une session avec socket
  IPv4-mapped après déploiement du code ; comparer `app-totals.json`,
  `traffic.json` et vnstat sur un téléchargement, mesurer la baisse du
  « Non attribué » et consigner le reliquat structurel restant.

### P2 — documentation et captures

- [x] **DOC-3 (documentation)** : fait — `README.md`, `docs/android/CONTRATS.md`
  (champ snapshot, actions et codes 4242/4243), `docs/android/COLLECTE.md` et
  `docs/android/VALIDATION.md` (scénarios et tests locaux) mis à jour.
- [ ] **DOC-2 (captures, déjà ouvert)** : aucune nouvelle capture Android/Linux
  n'a pu être produite dans cette session (pas d'appareil Android connecté,
  capture KWin `org.kde.KWin.ScreenShot2` soumise à autorisation interactive) ;
  `screenshots/` reste non suivi et ne doit jamais être ajouté au dépôt.

## 6. Followup (après validation et implémentation)

1. **Commandes de contrôle** :
   - `cd network-monitor-companion && python3 -m unittest discover -s tests` (tests
     Python, 128 tests existants avant ajout) ;
   - `cd network-monitor-ui && cargo test` (tests Rust, 43–45 tests selon
     comptage des modules) ;
   - `ANDROID_HOME=/home/neko/.bubblewrap/android_sdk JAVA_HOME=/usr/lib/jvm/java-17-openjdk ./gradlew :android:testDebugUnitTest`
     pour les tests JVM Android.
2. **Validation UI et permissions sur Android réel** : tester les trois
   permissions, les retours d'action, l'absence de faux « non accordé » au
   démarrage/dégradé, l'ouverture des réglages d'usage et de notification,
   et la mise à jour après dialogue système. Vérifier aussi le rendu de la
   page Réglages en mode portrait/petit écran.
3. **Validation Linux réelle** : reproduire avec une socket locale
   `::ffff:192.168.0.26`, vérifier la nouvelle attribution dans
   `traffic.json` et `app-totals.json`, puis comparer au total vnstat. Ne pas
   promettre un « Non attribué » nul : documenter la part UDP/QUIC, root/autre
   UID, connexions courtes et applications masquées.
4. **Décisions arrêtées lors de la mise en œuvre** :
   - section Autorisations à trois lignes dans Réglages, ligne neutre sur
     ordinateur, aucun indicateur sur l'icône Réglages ; notice
     batterie/démarrage auto et état du suivi en lecture seule dans Réglages,
     contrôle dans Alertes ;
   - `notification_permission_granted` = permission runtime
     `POST_NOTIFICATIONS` (`true` avant Android 13, donc « Accordée » avec
     explication) ;
   - actions dédiées `permissions --request-notifications` (4243) et
     `permissions --open-notifications` ; `permissions --request` (4242),
     `usage --open`, `alerts --test` et `alerts --save` inchangés ;
   - sockets à interface inconnue : option B (hors `app-totals.json`, dans le
     reliquat de `traffic.json`) ; adresses distantes normalisées ; adresses
     locales réelles non résolues relues au plus toutes les 5 s ;
   - applications masquées (`kdeconnectd`, etc.) : comportement actuel
     conservé, leurs octets d'interface restent dans « Non attribué ».

## 7. Références vérifiées

- Code Rust : `network-monitor-ui/src/main.rs` (bandeaux `:1675-1700`, boucle
  d'actions `:516-560`, Réglages `:2283-2309`, Alertes `:2459-2606`,
  Applications `:1032-1033`), `data.rs` (snapshot `:281-302`, repli bureau
  `:1937-1938`, collecte Android `:1631-1635`, boucle de rafraîchissement
  `:2009-2049`), `android.rs` (`:96-102`, `:202-245`), `companion.rs`
  (`:188-337`).
- Code Android : `android/.../Permissions.kt` (`:16-99`),
  `AndroidActions.kt` (`:95-173`), `Alerts.kt` (`:270-307`, `:757-770`),
  `MonitorService.kt` (`:21-131`), `BootReceiver.kt` (`:13-25`),
  `AndroidCollector.kt` (`:923-950`, `:1601-1625`, `:2355-2362`),
  `android/MainActivity.kt`, `android/AppManifest.xml`,
  `android/build.gradle.kts` (`compileSdk = 36`, `minSdk = 24`,
  `targetSdk = 34`, tests JVM sans Robolectric).
- Code Python : `network-monitor-companion/network_monitor/lan.py` (`:43-79`),
  `sockets.py` (`:28-42`, `:92-107`, `:254-291`), `alertd.py` (`:24-51`,
  `:252-345`, `:574-652`, `:654-669`), `store.py` (`:160-185`),
  `traffic_store.py` (`:308-367`).
- Données réelles : `~/.local/state/network-monitor/traffic.json`,
  `app-totals.json`, `~/.config/network-monitor/config.json` (exclusion
  `kdeconnectd`), `ss -tinpH -e` (socket locale `::ffff:192.168.0.26`).
- Documentation existante : `README.md` (Réglages, mesure et limites),
  `docs/ANDROID.md`, `docs/android/CONTRATS.md`,
  `docs/android/COLLECTE.md`, `docs/android/VALIDATION.md`,
  `docs/ANALYSE-partage-wifi-et-notifications.md` (modèle de suivi).
