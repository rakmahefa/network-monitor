# Partage Wi-Fi et notifications — analyse, axes, TODO et followup

> Statut : **mis en œuvre** (P0/P1/P2, cases cochées ci-dessous ; validation sur appareil Android réel restant à faire). Base initiale : `master` @ `04302f1` (à jour au 23/12/2026).
> Limites de la session : aucun appareil Android connecté en ADB ; recherche web
> indisponible (HTTP 402), vérifications faites sur les SDK locaux (`android-35`,
> `android-36`), le dépôt AOSP `system/sepolicy` et la documentation Android.
> Note : `master` a avancé pendant l'investigation (#28 écritures compactes,
> #32 exclusion des seules interfaces AP actives, #33 `CounterBaseline`) ; le
> document a été aligné sur `04302f1` avant commit.

## 1. Synthèse

Trois sujets distincts se recoupent dans les notifications :

1. **Le contrat visuel du résumé est fragile.** Android (`Alerts.summaryBody`) et
   bureau (`quota_notify.summary_body`) concatènent `Mobile · Wi-Fi · Partage Wi-Fi`
   sur **une seule ligne**. La largeur d'une notification (surtout Android en vue
   repliée et `notify-send` selon le serveur) coupe la ligne n'importe où, d'où le
   « Partage Wi-Fi » orphelin et le « 0 o » rejeté à la ligne. S'y ajoute une
   incohérence de marque côté bureau : l'ancien nom d'application était encore utilisé dans les notifications, alors que le reste
   de l'application et Android affichent « Network Monitor ».
2. **« Partage Wi-Fi : 0 o » n'est pas un bug unique mais trois situations
   indiscernables dans l'affichage** : partage inactif, partage actif sans trafic,
   ou détection/mesure indisponible. Or le code actuel rend la troisième situation
   très probable sur Android récent (lecture de `/proc/net/dev` bloquée par
   SELinux pour les applications non privilégiées) et possible sur Linux
   (`iw` absent/inerte, AP nommé `wlan0`/`wlp*`, erreurs avalées en `[]`). Le champ
   `error` du contrat `sharing.json` existe mais **n'est jamais renseigné** par
   les producteurs, et le résumé n'affiche que le total.
3. **Les alertes de pic sont trop pauvres et sans action.** Android
   (`AndroidCollector.kt:1243-1274`) et bureau (`alertd.py:710-726`) ne
   notifient que les débits et le seuil, sans nom d'application ni de processus
   à l'origine du pic, et sans action pour arrêter le responsable. Le plan
   proposé (§4) ajoute une attribution au meilleur effort, différenciée selon
   la plateforme, et une action d'arrêt avec les garde-fous imposés par Android
   et Linux.

Point positif : les API publiques Android permettent de réduire fortement la
fragilité sans privilège :
- `TrafficStats.getRxBytes(String iface)` / `getTxBytes(String iface)` sont
  publiques depuis l'API 31 (Android 12), donc utilisables avec le
  `compileSdk = 34` actuel (garde `SDK_INT >= 31`) ;
- `android.net.TetheringManager` est publique depuis l'API 36 (callback
  `onTetheredInterfacesChanged(Set<TetheringInterface>)`, permission
  `ACCESS_NETWORK_STATE` déjà déclarée), mais impose de passer `compileSdk` à 36.

## 2. Problème 1 — retour à la ligne et contrat visuel

### Constat

Capture Android : le résumé commence par
`Mobile : 207,9 Mo · Wi-Fi : 0 o · Partage Wi-Fi : 0 o` et se coupe avant le
montant final. Capture Linux : même ligne, coupure après `Partage Wi-Fi :`,
en-tête avec l'ancien nom de l'application, largeur de notification d'environ 300 px.

### Causes actuelles

| Endroit | Code | Effet |
| --- | --- | --- |
| Android | `android/.../Alerts.kt:285-315` (`summaryBody`) | Trois volumes concaténés avec ` · ` sur une seule ligne ; `buildSummary` (`:529-555`) met toute la ligne dans `setContentText` et dans `BigTextStyle`. |
| Bureau | `network-monitor-companion/network_monitor/quota_notify.py:135-153` (`summary_body`) | Même ligne unique pour Mobile / Wi-Fi / Partage Wi-Fi, même titre `SUMMARY_TITLE`. |
| Bureau | `network-monitor-companion/network_monitor/alertd.py:166` et `:482` | l'ancien nom d'application était utilisé pour toutes les notifications du daemon, alors que le canal Android s'appelle « Network Monitor » et que le README/documentation parlent de Network Monitor. |

Aucun des deux formats n'a de règle de largeur : la coupure est déléguée au
serveur de notifications. Le séparateur ` · ` ne protège ni le libellé ni la
valeur « Partage Wi-Fi ».

### Contrat visuel proposé

Règles :
- **une paire libellé / valeur par ligne**, jamais de séparateur ` · ` entre les
  volumes ; chaque ligne reste courte même avec des valeurs en Go ;
- ordre stable : `Mobile`, `Wi-Fi`, `Partage Wi-Fi`, puis `Quota`, puis
  `Dernier relevé` ;
- Android : `setContentText` reçoit uniquement la première ligne (vue repliée
  propre), `BigTextStyle.bigText` reçoit les cinq lignes (vue dépliée) ;
- bureau : le corps passé à `notify-send` contient les `\n` ; si un serveur
  fusionne les lignes, le format reste lisible car chaque ligne est autonome ;
- partage indisponible : `Partage Wi-Fi : indisponible` (quand `error` est
  renseigné) au lieu d'un `0 o` trompeur ;
- marque : afficher **Network Monitor** partout (canal Android, nom d'application
  du résumé et des alertes bureau) ; les noms internes de paquets/CLI
  (`network-monitor-companion`, service `network-monitor-alertd`) sont harmonisés.

Exemple cible :

```text
Données utilisées aujourd'hui
Mobile : 207,9 Mo
Wi-Fi : 0 o
Partage Wi-Fi : 0 o
Quota : désactivé
Dernier relevé : 08:32
```

Variante si l'on veut limiter la hauteur (moins sûre sur mobile) : regrouper
`Quota` et `Dernier relevé` sur une seule ligne
`Quota : désactivé · relevé 08:32`. La version une-ligne-par-métrique reste la
recommandation principale.

Cas d'erreur :

```text
Partage Wi-Fi : indisponible
```

## 3. Problème 2 — « Partage Wi-Fi » toujours à 0

### 3.1 Ce que le code fait aujourd'hui

**Android**
- `Sharing.detect` (`Sharing.kt:33-50`) ne regarde que les clés de `counters`.
  Est AP : un nom à préfixe `ap`, `softap`, `swlan`, `uap`, `wifi_ap`, ou une
  interface Wi-Fi (`isWifiName`) différente de `state.wifiIface` et
  `state.activeIface`, avec une adresse locale (`withAddress`). `p2p*` et `lo`
  sont exclus.
- `counters` vient de `NetworkUtil.readCounters()` (`NetworkUtil.kt:121-140`),
  qui lit **`/proc/net/dev`**. Toute erreur d'ouverture/lecture est avalée et
  renvoie une map vide.
- `NetworkUtil.localAddresses()` (`NetworkUtil.kt:192-211`) passe par
  `NetworkInterface.getNetworkInterfaces()` ; là aussi les exceptions sont
  avalées.
- L'accumulation (`AndroidCollector.kt:972-1021`) n'ajoute les deltas que pour
  les interfaces de `sharingActive` (détection réévaluée toutes les 30 s).
  Depuis #32 (`sharingSet = sharingActive.toSet()`), seules les interfaces AP
  **actives** (`interfaces`) sont exclues du quota et des agrégats ;
  `known_interfaces` ne sert plus qu'à la traçabilité et à l'affichage.
- `Sharing.buildDoc` accepte un paramètre `error`, mais l'appelant passe toujours
  la valeur par défaut `""`.
- `compileSdk = 34`, `minSdk = 24`, `targetSdk = 34`
  (`android/build.gradle.kts:8-12`).

**Linux**
- `sharing._iw_ap_interfaces()` (`sharing.py:36-60`) exécute `iw dev` et renvoie
  la liste des interfaces dont `type` vaut `ap`, ou `None` si `iw` est absent ou
  échoue.
- `detect_interfaces()` (`sharing.py:63-77`) retourne le résultat de `iw` **dès
  qu'il n'est pas `None`**, même si la liste est vide ; sinon, repli sur les noms
  à préfixe AP dans `/sys/class/net`.
- `SharingTracker._refresh_detect` (`sharing.py:214-228`) avale toute exception
  du détecteur en `[]`.
- `build_doc` accepte `error`, mais le tracker ne le renseigne jamais.
- La mesure du débit se fait via `RateSampler` / `/proc/net/dev`
  (`network-monitor-companion/network_monitor/netstats.py`), qui liste les interfaces
  réellement présentes.

**Affichage**
- Le résumé Android et bureau n'affiche que `shared_bytes` (total du jour), donc
  un 0 ne dit pas s'il s'agit d'inactivité, d'absence de trafic ou d'un échec de
  détection.
- L'UI Rust (`network-monitor-ui/src/main.rs:749-771`, `:2058-2067`) distingue
  déjà `error`, `active` et `inactive` dans l'infobulle et affiche `—` en erreur,
  mais ne reçoit jamais d'erreur des producteurs.
- `sharing.json` (`docs/android/CONTRATS.md:324-362`) contient bien
  `active`, `interfaces`, `known_interfaces`, `error`, en version 1.

### 3.2 Scénarios à distinguer

| Situation réelle | `active` | `today_total` | `error` attendu | Affichage attendu |
| --- | --- | --- | --- | --- |
| Partage désactivé | `false` | total du jour éventuellement > 0 | `""` | `Partage Wi-Fi : X` |
| Partage actif, aucun octet | `true` | `0` | `""` | `Partage Wi-Fi : 0 o` |
| Partage actif, trafic mesuré | `true` | `> 0` | `""` | `Partage Wi-Fi : X` |
| Détection/mesure impossible | `false` | `0` ou dernier connu | message court | `Partage Wi-Fi : indisponible` |

### 3.3 Fragilités Android (remise en question)

1. **`/proc/net/dev` n'est pas une source fiable pour une application ordinaire.**
   Dans la politique SELinux AOSP actuelle (`system/sepolicy`), la règle
   `r_dir_file` vers `proc_net_type` exclut explicitement `untrusted_app_all`
   (`private/app.te`), et `untrusted_app_all.te` n'ajoute aucune autorisation
   `proc_net`. De même, `/sys/class/net` est de type `sysfs_net`, avec un
   `neverallow all_untrusted_apps sysfs_net:file`. Conséquence : sur un appareil
   SELinux enforcing récent, `File("/proc/net/dev").canRead()` peut être faux ou
   la lecture échouer, et le code renvoie une map vide sans aucun signal. Cela
   expliquerait à lui seul un partage toujours à 0, indépendamment de la
   détection.
2. **La détection dépend des mêmes clés que la mesure.** Pas de clé dans
   `counters` ⇒ pas d'interface AP ⇒ pas de compteur ⇒ 0.
3. **Noms constructeurs non couverts.** Les préfixes couvrent `ap`, `softap`,
   `swlan`, `uap`, `wifi_ap`, mais pas un point d'accès exposé sous un nom
   `wlan0`/`wlan1` sans adresse locale visible ou si `localAddresses()` ne le
   liste pas (politiques réseau, interface sans IP au moment du tick).
4. **Repli `nonDefaultWifi` conditionné à une adresse locale** : une interface AP
   active mais pas encore configurée (pas de bail/DHCP) ou non exposée par
   `NetworkInterface` est ignorée.
5. **Pas de distinction actif/inactif/erreur** : `sharingActive` vide peut vouloir
   dire « pas de partage » ou « source illisible » ; `error` reste `""`.
6. **Pas de test sur appareil réel** : aucun device ADB n'était attaché durant
   cette session, donc le comportement SELinux/constructeur reste à confirmer.

Pistes Android praticables :
- **Mesure** : utiliser `TrafficStats.getRxBytes(iface)` et
  `TrafficStats.getTxBytes(iface)` à partir de l'API 31 (valeurs depuis la
  création de l'interface ; surveiller les remises à zéro en cas de recréation,
  comme pour `/proc/net/dev`). Repli `/proc/net/dev` pour API < 31, avec
  propagation d'une erreur explicite si aucune source n'est lisible.
- **Détection** :
  - API 31+ : énumérer les interfaces via `NetworkInterface.getNetworkInterfaces()`
    et croiser avec `TrafficStats.getRxBytes/TxBytes` (une valeur ≠ `UNSUPPORTED`
    indique une interface suivie) et les préfixes AP ;
  - API 36+ (si `compileSdk` passe à 36) : `TetheringManager` +
    `registerTetheringEventCallback` donne la liste autoritaire des interfaces
    partagées (`TetheringInterface.getInterface()`), sans deviner les noms ;
  - conserver le repli par préfixes et par adresse locale pour les anciennes API.
- **Observabilité** : si `/proc/net/dev` est illisible et que la mesure API 31+
  échoue aussi, renseigner `error` (par exemple « mesure indisponible ») plutôt
  que d'afficher `0 o`.

À vérifier avant de choisir : le niveau d'API exact de `TetheringManager` (36,
confirmé sur `android-36/android.jar` et la doc), l'absence de permission
supplémentaire (seule `ACCESS_NETWORK_STATE` est requise et déjà déclarée), et
la compatibilité AGP/CI avec `compileSdk = 36`.

### 3.4 Fragilités Linux (remise en question)

1. **Repli court-circuité** : `_iw_ap_interfaces()` renvoie `[]` (et non `None`)
   quand `iw dev` réussit mais ne liste aucune interface ; `detect_interfaces()`
   retourne alors `[]` sans consulter `/sys/class/net`. Si `iw` ne voit pas
   l'interface AP pour une raison de pilote ou d'environnement, le repli par nom
   ne joue jamais.
2. **AP nommé `wlan0`/`wlp*`** : `iw` le détecte correctement s'il fonctionne,
   mais si `iw` est absent ou échoue, le repli sur les préfixes AP le rate.
3. **Erreurs confondues avec l'inactivité** : si `iw` échoue, le repli peut
   lui-même retourner `[]` sur erreur `/sys/class/net` ; le tracker avale toute
   exception du détecteur en `[]`. Aucun `error` n'est écrit.
4. **Mesure** : le débit est lu dans `/proc/net/dev` par `RateSampler` ; les
   interfaces AP doivent donc être détectées pour être exclues et comptées dans
   `sharing.json`. Une interface AP non détectée part dans le trafic Wi-Fi
   normal et laisse « Partage Wi-Fi » à 0.
5. **Pas de distinction « actif sans trafic » / « inactif »** dans le résumé.

Pistes Linux :
- exécuter `iw dev` et, s'il échoue **ou renvoie une liste vide**, tenter le repli
  sur les préfixes (ou fusionner les deux sources) ;
- distinguer l'échec de détection (renvoyer une erreur) de l'absence d'interface
  AP ;
- renseigner `error` dans `sharing.json` en cas d'échec des deux sources ;
- documenter la limite « AP nommé `wlan0`/`wlp*` sans `iw` » et, si besoin,
  prévoir une option de configuration ou une détection complémentaire
  (`/sys/class/net/<iface>/wireless` + mode via `iw` uniquement).

## 4. Alertes de pic — enrichissement et action d'arrêt

### 4.1 Constat actuel

| Endroit | Code | Comportement actuel |
| --- | --- | --- |
| Android | `AndroidCollector.kt:1243-1274` | Détecte un pic sur `rxRateTotal + txRateTotal` (toutes interfaces), écrit un événement `spike` avec `ts`, `type`, `down_bps`, `up_bps`, `threshold_mb_s`, puis `Alerts.notifyBestEffort` avec le titre fixe « Pic de trafic réseau » et le corps `↓ … · ↑ …`. Aucun nom d'application/processus, aucune action. |
| Android | `Alerts.kt:481-495` (`postNotification`) | Notification `ALERT_ID = 1001`, canal `network-monitor`, `BigTextStyle`, sans `addAction` ni cible d'action. |
| Bureau | `alertd.py:675-686` et `:710-726` (`_alert_spike`) | Même détection sur le débit total ; événement `spike` minimal ; `notify("Pic de trafic réseau", "↓ … ↑ … (seuil …)")` sans action. |
| Affichage | `actions.py:75-81`, `network-monitor-ui/src/data.rs:519-560`, `Alerts.kt:663-673` | La page Alertes et `events.jsonl` n'affichent que débits + seuil ; les champs `app`/`pid` n'existent pas pour `spike`. |
| Documentation | `docs/android/COLLECTE.md:176-186`, `CONTRATS.md:197-199` | Format `spike` documenté sans attribution ni action. |

### 4.2 Contenu cible de la notification

Exemple bureau (application identifiée) :

```text
Pic de trafic réseau
↓ 12,4 Mo/s · ↑ 1,1 Mo/s (seuil 3,0 Mo/s)
Principal contributeur : firefox (PID 1234)
[Arrêter firefox]
```

Exemple Android (meilleur effort, application au premier plan) :

```text
Pic de trafic — YouTube
↓ 12,4 Mo/s · ↑ 1,1 Mo/s (seuil 3,0 Mo/s)
Application au premier plan (indicatif)
[Arrêter…]
```

Règles proposées :
- le titre reste stable ou devient `Pic de trafic — <app>` si l'app est connue ;
- le corps garde débits + seuil sur une ligne, puis une ligne d'attribution
  explicite (`Application :`, `Processus :`, ou `Attribution : non attribuée`) ;
- si l'attribution est indirecte (Android premier plan), le libellé le dit
  clairement (éviter de faire croire à une preuve de causalité) ;
- si aucune app/processus n'est identifié, pas d'action d'arrêt (ou action
  neutre « Voir les applications »), et affichage `Attribution : non attribuée` ;
- l'événement `events.jsonl` gagne des champs **optionnels** et rétrocompatibles
  `app` (nom lisible), `pid` (entier, si connu) et `attribution` (par exemple
  `socket`, `foreground`, `unknown`) ; les anciens événements restent valides ;
- la page Alertes (Android + Rust) affiche l'app/processus quand ces champs sont
  présents.

### 4.3 Attribution de l'app/processus : faisabilité par plateforme

**Linux — faisable, avec limites TCP.**
- `SocketTrafficReader` (`alertd.py:236-322`, `sockets.py`) attribue déjà les
  octets de chaque fenêtre de 2 s aux noms de processus propriétaires via
  `ss` + `/proc/<pid>/fd` (`on_window(window, …)`).
- Au moment du pic (`tick` après réception du dernier lot), il suffit de
  conserver le dernier lot d'attribution et de prendre le plus gros
  contributeur (sur la fenêtre du pic ou cumulé sur `spike_samples` fenêtres).
- Il faut étendre `SocketTrafficReader`/`sockets.owners` pour conserver aussi le
  **PID** (actuellement le nom seul est gardé dans `window`), et exposer le
  résultat à `_alert_spike`.
- Limites à écrire dans l'UI/docs : TCP seulement (pas d'UDP/QUIC), sockets
  d'autres UID invisibles, connexions plus courtes qu'un relevé manquées,
  processus multi-sockets/propriétaire unique non exhaustif. Si le pic n'est pas
  attribuable : `Attribution : non attribuée`.

**Android — attribution exacte impossible sans VPN ; proposer un meilleur effort.**
- `TrafficStats.getUidRxBytes/TxBytes(uid)` ne renvoie que l'UID appelant depuis
  Android N (déjà commenté dans `AndroidCollector.kt:417-421`) ; les buckets
  `NetworkStatsManager` ont une granularité de plusieurs heures (souvent 2 h) et
  ne peuvent pas désigner l'app d'un pic de 2 s. Le cache `traffic.json` est
  cumulé sur la journée.
- Option recommandée (meilleur effort) : `UsageStatsManager` (permission spéciale
  `PACKAGE_USAGE_STATS` déjà déclarée dans `AppManifest.xml` et vérifiée par
  `Permissions.usageGranted`) pour lire le dernier événement
  `ACTIVITY_RESUMED`/`MOVE_TO_FOREGROUND` dans les dernières secondes et afficher
  `Application au premier plan : <app>` avec la mention « indicatif ». Cela ne
  couvre pas les téléchargements en arrière-plan, le partage Wi-Fi, ni les
  services système.
- Option exacte mais lourde : `VpnService` pour observer le trafic par UID en
  temps réel. Consentement utilisateur, conflit avec un VPN existant, batterie et
  complexité : **hors périmètre de ce lot**, à documenter comme limite.
- Si l'accès usage n'est pas accordé ou aucun événement récent : `Attribution :
  non attribuée` (pas de blocage du pic).

**Périmètre du pic à trancher** : aujourd'hui `totalRate` additionne tous les
débits d'interfaces (`rates`), y compris éventuellement le partage Wi-Fi ou les
interfaces ignorées. Il faut décider si le pic doit rester « toutes interfaces »
ou exclure `ignore_interfaces`/partage, et attribuer sur le même périmètre que le
seuil (sinon un pic de partage serait attribué à tort à une app locale).

### 4.4 Action d'arrêt : faisabilité et garde-fous

**Linux — action réelle possible pour les processus de l'utilisateur.**
- `notify-send --action` est déjà utilisé pour « Gérer »
  (`_send_notification` dans `alertd.py:165-260`), mais le code ne gère qu'une
  action codée en dur (`gerer`) et un seul rappel `open_quota_page`. À
  généraliser : clé d'action + libellé + callback, sans bloquer le démon (le fil
  `--wait` existe déjà).
- Au clic sur « Arrêter <processus> » :
  1. retrouver le PID enregistré au moment de l'alerte et vérifier qu'il existe
     encore, que son UID est celui du démon (`os.getuid()`) et que sa date de
     démarrage (`/proc/<pid>/stat`, champ 22) correspond à celle mémorisée pour
     éviter un PID recyclé ;
  2. envoyer `SIGTERM` (pas `SIGKILL` automatique), journaliser l'action et
     afficher une notification de résultat (arrêté / introuvable / refusé) ;
  3. si le processus appartient à root/autre utilisateur, ne pas proposer
     l'action (ou la refuser avec message clair) ; les serveurs de notification
     sans support des actions n'affichent pas le bouton (repli déjà géré).
- Limites : un processus multi-processus (ex. contenu Firefox/Chrome) peut
  nécessiter plusieurs arrêts ; cibler le PID propriétaire des sockets est un
  bon compromis. Décider si l'arrêt est direct au clic ou passe par une
  confirmation (notification/boîte de dialogue) — impact UX et sécurité.
- Alternative/fallback pour les serveurs sans actions : bouton dans la page
  Alertes de l'UI Rust (hors notification), à évaluer.

**Android — pas de force-stop possible depuis une app tierce.**
- Il n'existe pas d'API publique permettant à une application de forcer l'arrêt
  d'une autre application. `ActivityManager.killBackgroundProcesses(pkg)` ne
  concerne que les processus en arrière-plan (permission
  `KILL_BACKGROUND_PROCESSES`, à confirmer) et n'arrête pas une app au premier
  plan ; le force-stop reste réservé au système.
- Action réaliste : l'action « Arrêter… » de la notification ouvre l'écran
  système des informations de l'application
  (`Settings.ACTION_APPLICATION_DETAILS_SETTINGS`, URI `package:<pkg>`), où
  l'utilisateur peut forcer l'arrêt. Le libellé doit être honnête (ouvrir les
  réglages / « Arrêter… ») et ne pas promettre un arrêt immédiat.
- Mise en œuvre : `PendingIntent.getActivity` (ou `BroadcastReceiver` dédié +
  `PendingIntent.getBroadcast`) ; aucun composant d'action de notification
  n'existe aujourd'hui pour les pics (`Alerts.postNotification` n'a pas
  d'action). Ajouter le composant et le déclarer dans `AppManifest.xml` si
  broadcast ; `POST_NOTIFICATIONS` déjà gérée.
- Alternative à évaluer : si l'app ciblée est en arrière-plan et que la
  permission `KILL_BACKGROUND_PROCESSES` est accordée, tenter
  `killBackgroundProcesses` puis notifier le résultat ; en cas d'échec ou d'app
  au premier plan, ouvrir les réglages. À trancher avant implémentation.

## 5. Axes de travail

| Axe | Objectif | Fichiers principaux | Priorité |
| --- | --- | --- | --- |
| **A. Contrat visuel des notifications** | Supprimer les coupures arbitraires, rendre le résumé lisible sur Android et bureau, unifier la marque. | `Alerts.kt`, `quota_notify.py`, `alertd.py`, tests | P0 |
| **B. Détection et mesure du partage Android** | Ne plus dépendre exclusivement de `/proc/net/dev` ; gérer API 31+ et API 36, les noms constructeurs et les erreurs. | `NetworkUtil.kt`, `Sharing.kt`, `AndroidCollector.kt`, `build.gradle.kts`, `SharingTest.kt` | P0/P1 |
| **C. Détection et mesure du partage Linux** | Corriger le court-circuit `iw` vide, gérer les AP hors préfixes, distinguer erreur et inactif. | `sharing.py`, `netstats.py`, `alertd.py`, `test_sharing.py` | P1 |
| **D. Contrat de données et observabilité** | Renseigner `error`, exposer un état clair (inactif / actif sans trafic / actif mesuré / indisponible) sans casser la version 1 du contrat. | `sharing.json`, `Sharing.kt`, `sharing.py`, `network-monitor-ui/src/sharing.rs`, `main.rs` | P1 |
| **E. Documentation, tests et validation réelle** | Aligner docs et tests ; valider sur appareils et serveurs de notifications réels. | `CONTRATS.md`, `COLLECTE.md`, `README.md`, `ANDROID.md`, CI, captures | P1/P2 |
| **F. Alertes de pic enrichies et action d'arrêt** | Afficher l'app/processus à l'origine du pic (au meilleur effort selon la plateforme) et proposer une action d'arrêt sûre et honnête sur ses limites. | `AndroidCollector.kt`, `Alerts.kt`, `alertd.py`, `sockets.py`, `actions.py`, `data.rs`, `AppManifest.xml`, tests | P1 |

## 6. TODO

### P0 — visuel et marque

- [x] **NV-1 (Android)** : modifier `Alerts.summaryBody` pour produire une ligne
  par métrique ; adapter `buildSummary` pour que `setContentText` ne contienne
  que la première ligne et `BigTextStyle` les cinq lignes. Mettre à jour les
  tests Android concernés.
- [x] **NV-2 (Bureau)** : modifier `quota_notify.summary_body` selon le même
  format ; ajouter/adapter les tests `test_quota_notify.py` et
  `test_sharing.py` (assertions sur les lignes séparées, plus sur la ligne
  unique).
- [x] **NV-3 (Marque)** : unifier `--app-name` dans `alertd.py`
  (`_send_notification` et `_send_summary`) vers « Network Monitor » ; vérifier
  qu'aucun autre libellé utilisateur ne reste avec l'ancien nom.
- [x] **NV-4 (Spécification)** : figer le format dans un test de contrat ou une
  fonction commune de formatage par plateforme (ordre des lignes, libellés,
  cas `indisponible`), pour éviter une nouvelle dérive Android/bureau.

### P0/P1 — partage Android

- [x] **AN-1** : ajouter dans `NetworkUtil` une source de compteurs par
  interface :
  - API 31+ : `TrafficStats.getRxBytes(name)` / `getTxBytes(name)` ;
  - API < 31 ou échec : repli `/proc/net/dev` ;
  - si aucune source n'est lisible : remonter une erreur (pas de map vide
    silencieuse). Pour les remises à zéro/redémarrage, s'appuyer sur
    `CounterBaseline` (`CounterBaseline.kt`, #33) plutôt que sur une baisse de
    somme, et ne pas confondre disparition d'interface AP et reset de compteur.
- [x] **AN-2** : adapter `Sharing.detect` pour ne plus dépendre uniquement de
  `counters.keys` : énumérer `NetworkInterface.getNetworkInterfaces()`, croiser
  avec les compteurs `TrafficStats` et les préfixes AP ; conserver les règles
  `p2p*`/`lo`/exclusions actuelles. Gérer les remises à zéro de compteurs.
- [x] **AN-3** : évaluer le passage à `compileSdk = 36` et l'usage de
  `TetheringManager` (API 36, `ACCESS_NETWORK_STATE`) pour obtenir la liste
  autoritaire des interfaces partagées ; garder un repli pour API < 36. Décision
  à prendre sur le niveau de risque CI/AGP.
- [x] **AN-4** : si aucun compteur n'est exploitable ou si la détection échoue,
  renseigner `error` dans `Sharing.buildDoc` et le propager depuis
  `AndroidCollector` (ne pas écrire `0 o` comme si tout allait bien).
- [x] **AN-5** : compléter `SharingTest.kt` : nom `wlan*` avec adresse, AP sans
  adresse, compteurs absents/illisibles, reset de compteurs, `error` non vide.

### P1 — partage Linux

- [x] **LX-1** : dans `sharing.detect_interfaces`, ne plus retourner le résultat
  vide de `iw dev` sans repli : si `iw` échoue **ou** renvoie `[]`, tenter
  `/sys/class/net` (ou fusionner les deux listes).
- [x] **LX-2** : distinguer « aucune interface AP » de « détection
  impossible » ; faire remonter une erreur à `SharingTracker` / `build_doc`
  (champ `error`).
- [x] **LX-3** : tests `test_sharing.py` pour `iw` absent, `iw` en erreur,
  `iw` vide avec repli, AP nommé `wlan0` avec `iw`, erreur `sysfs`, et
  vérification de `error` dans le document produit.

### P1 — alertes de pic

- [x] **PIC-1 (contrat)** : figer le format enrichi des notifications de pic
  (titre, lignes débit/seuil, ligne d'attribution, action) et le schéma
  d'événement `spike` avec champs optionnels `app`, `pid`, `attribution`
  (rétrocompatible) ; mettre à jour `docs/android/CONTRATS.md` et
  `docs/android/COLLECTE.md` en même temps que le code.
- [x] **PIC-2 (périmètre)** : trancher le périmètre du seuil de pic (toutes
  interfaces ou hors `ignore_interfaces`/partage Wi-Fi) et attribuer le
  responsable sur ce même périmètre.
- [x] **PIC-3 (Linux, attribution)** : conserver le dernier lot par application
  et par PID issu de `SocketTrafficReader` (étendre `sockets.owners`/`window`
  pour garder le PID), calculer le principal contributeur au moment du pic +
  gérer `Attribution : non attribuée` (TCP seulement, UDP/QUIC et autres UID
  exclus).
- [x] **PIC-4 (Linux, action)** : généraliser `notify()`/`_send_notification`
  pour accepter une action et son callback (actuellement clé `gerer` codée en
  dur) ; ajouter l'action « Arrêter <processus> » avec vérification UID,
  PID + date de démarrage (`/proc/<pid>/stat`), envoi `SIGTERM`, journalisation
  et notification de résultat ; tester le refus pour root/autre UID et le PID
  réutilisé.
- [x] **PIC-5 (Android, attribution)** : ajouter l'identification au meilleur
  effort de l'application au premier plan via `UsageStatsManager` (si
  `PACKAGE_USAGE_STATS` accordé), libellé « indicatif », sinon « non
  attribuée » ; ne pas utiliser les buckets `NetworkStats` comme preuve d'un pic
  de 2 s ; documenter que l'attribution exacte nécessiterait un `VpnService`
  (hors périmètre).
- [x] **PIC-6 (Android, action)** : ajouter l'action « Arrêter… » à la
  notification de pic via `PendingIntent` (ouvrir
  `Settings.ACTION_APPLICATION_DETAILS_SETTINGS` pour le package ciblé, ajouter
  un receiver si nécessaire et le déclarer dans `AppManifest.xml`) ; ne pas
  promettre de force-stop tiers ; si l'option `killBackgroundProcesses` est
  retenue pour les apps en arrière-plan, la borner aux cas autorisés et garder
  le repli réglages.
- [x] **PIC-7 (affichage/events)** : afficher `app`/`pid`/`attribution` dans
  `events.jsonl` et la page Alertes des deux plateformes (`actions.py`,
  `data.rs`, `Alerts.kt`), avec tests de parsing d'anciens événements sans ces
  champs.

### P1 — contrat et UI

- [x] **CT-1** : figer le modèle d'état (inactif / actif sans trafic / actif
  mesuré / indisponible) dans `docs/android/CONTRATS.md` ; réutiliser
  `active` + `error` pour rester en version 1 (pas de nouveau champ sauf besoin
  avéré).
- [x] **CT-2** : faire afficher `Partage Wi-Fi : indisponible` dans le résumé
  quand `error` est non vide, sur les deux plateformes ; vérifier que l'UI Rust
  conserve son infobulle active/inactive/erreur.
- [x] **CT-3** : vérifier que `sharing.json` d'un jour sans trafic reste à 0
  légitimement et qu'un jour précédent ne fait pas basculer l'affichage en
  erreur.

### P2 — documentation

- [x] **DOC-1** : mettre à jour `README.md` (description du résumé et limites
  Android), `docs/ANDROID.md`, `docs/android/CONTRATS.md` et
  `docs/android/COLLECTE.md` (sources de compteurs API 31+/36, format du résumé,
  marque, champ `error`). `CI.md`, `ARCHITECTURE.md`, `VALIDATION.md` et
  `PLAN.md` sont alignés sur `compileSdk = 36` et les nouveaux modules.
- [ ] **DOC-2** : ajouter les nouvelles captures Android/Linux après
  implémentation (les captures actuelles sont dans `screenshots/`, non suivies).
  En attente : aucun appareil Android connecté, et la capture d'écran KWin
  (`org.kde.KWin.ScreenShot2`) exige une autorisation interactive. Les fichiers
  de `screenshots/` montrent l'ancien résumé et restent non suivis.

## 7. Followup (après implémentation ou à planifier)

1. **Tests automatisés** :
   - `cd network-monitor-companion && python3 -m unittest discover -s tests` (mettre à
     jour les assertions de format du résumé et ajouter les cas d'erreur) ;
   - tests JVM Android via le job CI / `./gradlew` (vérifier `SharingTest` et
     les tests d'`Alerts` s'ils existent) ;
   - `cd network-monitor-ui && cargo test` (lecture `sharing.json`, états).
2. **Validation Android réelle** (aucun appareil n'était disponible pendant
   l'investigation) :
   - tester sur au moins un Pixel/Android 12-14, un Android 15/16 et un
     constructeur à noms d'interfaces spécifiques (Samsung, Xiaomi) ;
   - vérifier dans les logs si `/proc/net/dev` est lisible ou refusé, et si
     `TrafficStats.getRxBytes(iface)` renvoie une valeur exploitable pour
     l'interface AP ;
   - activer le point d'accès, générer du trafic depuis un second appareil,
     vérifier `sharing.json` (`active`, `interfaces`, `today_total`, `error`) et
     le résumé ; couper le partage et vérifier le retour à `active=false` sans
     perte du total du jour ;
   - comparer l'affichage de la notification repliée/dépliée et vérifier
     l'absence de coupure de « Partage Wi-Fi ».
3. **Validation Linux réelle** :
   - tester sur GNOME et KDE avec valeurs courtes et longues (Go), vérifier le
     rendu multi-lignes et l'absence de troncature ;
   - tester avec `iw` présent, `iw` absent, `iw dev` renvoyant une sortie vide,
     et un point d'accès nommé `wlan0`/`wlp*` ;
   - vérifier `--app-name=Network Monitor` et l'icône dans les deux serveurs.
4. **Validation des alertes de pic** :
   - **Linux** : provoquer un pic avec un processus de test (téléchargement
     `curl`/`python3`) et vérifier que le nom/PID affiché correspond au
     propriétaire des sockets ; cliquer « Arrêter » et vérifier `SIGTERM`,
     l'absence d'action pour root/autre UID, le cas PID recyclé et le rendu des
     actions sur GNOME/KDE (serveur sans actions → pas de bouton) ; vérifier le
     cas « non attribuée » (UDP/QUIC, autre UID).
   - **Android** : vérifier l'attribution « application au premier plan » avec
     `PACKAGE_USAGE_STATS` accordé puis refusé, le cas où aucune app n'est
     identifiable ; cliquer sur « Arrêter… » et vérifier l'ouverture de l'écran
     système de l'application ciblée ; confirmer qu'aucun force-stop tiers n'est
     tenté ; tester un pic pendant le partage Wi-Fi (appareil externe).
   - **Affichage** : vérifier le titre/corps sur notification repliée et
     dépliée, et la présence de `app`/`pid` dans `events.jsonl` + page Alertes
     (anciens et nouveaux événements).
5. **Contrôle de compatibilité** : si `compileSdk` passe à 36, vérifier AGP,
   rétrocompatibilité `minSdk = 24`, comportement de `TetheringManager` sur
   Android 16 et absence de permission supplémentaire.
6. **Décisions à prendre avant de coder** :
   - confirmer la marque affichée : « Network Monitor » partout ;
   - valider le format une-ligne-par-métrique (5 lignes) ou une variante plus
     compacte ;
   - décider si le résumé doit afficher l'état actif/inactif en plus du volume
     ou seulement « indisponible » en erreur ;
   - décider du bump `compileSdk` 36 pour `TetheringManager` ou de se limiter à
     `TrafficStats` (API 31+) + `NetworkInterface` dans un premier lot ;
   - étendre la règle anti-coupure aux autres notifications (alertes quota) ;
   - pour les alertes de pic : périmètre du seuil (toutes interfaces vs hors
     partage/ignorées) ; attribution Android limitée au premier plan (indicatif)
     plutôt qu'un `VpnService` ; action Linux directe au clic ou avec
     confirmation ; opportunité d'un `killBackgroundProcesses` Android en plus
     de l'ouverture des réglages ; arrêt d'un PID ou du groupe de processus
     Linux.

## 8. Références vérifiées

- Code : `android/src/main/kotlin/com/networkmonitor/android/Alerts.kt`,
  `Sharing.kt`, `NetworkUtil.kt`, `AndroidCollector.kt`,
  `android/src/test/kotlin/com/networkmonitor/android/SharingTest.kt`,
  `network-monitor-companion/network_monitor/quota_notify.py`, `sharing.py`,
  `alertd.py`, `sockets.py`, `actions.py`, `netstats.py`,
  `network-monitor-companion/tests/test_sharing.py`, `test_quota_notify.py`,
  `network-monitor-ui/src/main.rs`, `src/sharing.rs`, `src/data.rs`,
  `android/AppManifest.xml`,
  `docs/android/CONTRATS.md`, `docs/android/COLLECTE.md`, `README.md`.
- SDK local : `android/build.gradle.kts` (`compileSdk = 34`, `minSdk = 24`,
  `targetSdk = 34`) ; `android-35/android.jar` : `TrafficStats.getRxBytes(String)`
  et `getTxBytes(String)` publics ; `android-36/android.jar` :
  `android.net.TetheringManager` et `TetheringInterface` publics, absents des
  SDK 34/35.
- Documentation Android : `TrafficStats.getRxBytes/getTxBytes` « Added in API
  level 31 » ; `TetheringManager` « Added in API level 36 »,
  `registerTetheringEventCallback` requiert
  `Manifest.permission.ACCESS_NETWORK_STATE`.
- AOSP `system/sepolicy` : `private/app.te` exclut `untrusted_app_all` de
  `r_dir_file(..., proc_net_type)` ; `private/untrusted_app_all.te` ne contient
  aucune autorisation `proc_net` ; `private/app_neverallows.te` interdit
  `sysfs_net:file` à `all_untrusted_apps` ; `genfscon` classe `/proc/net` en
  `proc_net` et `/sys/class/net` en `sysfs_net`.
