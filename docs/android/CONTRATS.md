# Contrats JSON Android

Les contrats gardent les noms, versions, types et erreurs du compagnon
Python. Le dossier racine est :

```text
context.filesDir/network-monitor/
```

## Format d'écriture

- JSON UTF-8 indenté de 2 espaces, accents non échappés, saut de ligne final.
- Fichier temporaire `<nom>.tmp` dans le même dossier, `fsync`, puis
  remplacement atomique.
- Les lecteurs tolèrent les champs inconnus ; les champs absents prennent une
  valeur par défaut documentée.

## Contrats versionnés

| Fichier | `kind` | Version | Contenu |
| --- | --- | --- | --- |
| `devices.json` | `devices` | 1 | appareils du réseau local |
| `live-rate.json` | `live-rate` | 1 | débits par interface et par application |
| `app-hours.json` | `app-hours` | 1 | octets par application et par heure |
| `ip-hours.json` | `ip-hours` | 1 | octets par IP distante et par heure |
| `ssid-samples.json` | `ssid-samples` | 1 | échantillons de débit et SSID |
| `tracking.json` | `tracking` | 1 | applications connues/exclues |
| `quota.json` | `quota` | 1 | volume virtuel et consommation |
| `sharing.json` | `wifi-sharing` | 1 | partage Wi-Fi (point d'accès), volume du jour |
| `ssid.json` | `ssid-traffic` | 1 | trafic mesuré par Wi-Fi |
| `traffic.json` | `traffic-store` | 1 | magasin de trafic unifié |

Fichiers internes sans `kind` :

- `app-totals.json` : schéma version 2 ;
- `app-days.json` : version 1 ;
- `config.json` : configuration sans enveloppe de contrat ;
- `known_apps.json` : dictionnaire des applications connues ;
- `notify-state.json` : état interne des alertes de quota (version 1, non
  contractuel : `key`, `warned`, `exceeded`, `reminder_day`, `summary_id`) ;
- `events.jsonl` : une ligne JSON par événement.

## Vérification à la lecture

Un contrat versionné est refusé si :

- le fichier n'existe pas ou n'est pas lisible ;
- le texte n'est pas un objet JSON valide ;
- `version` n'est pas l'entier attendu ;
- `kind` n'est pas la chaîne attendue.

Les erreurs Rust visibles dans l'interface gardent les formulations de
`companion::read_contract` :

```text
{chemin} illisible : {erreur}
{chemin} invalide : {erreur}
{chemin} : version {valeur:?}, attendu {version}
{chemin} : type {valeur:?}, attendu {kind}
```

Le pont Kotlin renvoie les mêmes messages quand il relaie une erreur de
lecture.

## Configuration (`config.json`)

Valeurs par défaut, fusion récursive avec le fichier existant :

```json
{
  "alerts": {
    "enabled": true,
    "spike_mb_per_s": 3.0,
    "spike_samples": 2,
    "cooldown_s": 300,
    "notify_new_apps": true,
    "quota_reminder": true,
    "summary_notification": true,
    "continuous": false,
    "min_app_bytes": 4096,
    "ignore_interfaces": ["lo"]
  },
  "devices": {
    "refresh_s": 30
  },
  "tracking": {
    "excluded_apps": []
  },
  "quota": {
    "enabled": false,
    "bytes": 107374182400,
    "period": "month",
    "start": "",
    "end": "",
    "interface": ""
  }
}
```

Un fichier absent, illisible ou corrompu retombe silencieusement sur les
valeurs par défaut.

## Alertes

### Validation des réglages

Bornes :

| Clé | Minimum | Maximum |
| --- | --- | --- |
| `spike_mb_per_s` | `0.1` | `1000.0` |
| `spike_samples` | `1` | `30` |
| `cooldown_s` | `60` | `86400` |
| `min_app_bytes` | `1` | `10485760` |

Messages :

```text
{clé} manquant
{clé} n'est pas un nombre
{clé} hors bornes ({min} à {max})
```

`spike_mb_per_s` est arrondi à deux décimales. `enabled`,
`notify_new_apps`, `quota_reminder`, `summary_notification` et `continuous`
sont des booléens ; `quota_reminder` et `summary_notification` absents valent
`true`, `continuous` absent vaut `false`. `summary_notification` est un réglage
de bureau : Android ne l'affiche pas et son résumé reste porté par
`continuous`.

### Résultat de `alerts --save`

```json
{ "ok": true, "errors": [], "saved": { }, "service": { } }
```

En cas d'échec de redémarrage :

```json
{
  "ok": false,
  "errors": ["redémarrage impossible : ..."],
  "saved": { },
  "previous": { },
  "service": { }
}
```

Sur Android, le « redémarrage » réinitialise simplement l'état du collecteur
local et réussit ; la configuration est écrite avant.

### Service

Sur Linux, `service_state()` interroge `systemctl --user`. Sur Android, le
collecteur est embarqué dans l'application et le service de premier plan
« Suivi continu » est opt-in :

```json
{ "active": "actif", "enabled": "activé", "ok": true, "error": "" }
```

`active` vaut `actif` si le service tourne, sinon `arrêté` ; `enabled` vaut
`activé` si `alerts.continuous` est vrai, sinon `désactivé`. Les champs
`active` et `enabled` restent des chaînes affichables. À l'enregistrement des
alertes, `continuous` vrai demande `POST_NOTIFICATIONS` si besoin et démarre
`MonitorService` ; `continuous` faux arrête le service et retire la
notification de résumé. Le démarrage peut échouer sans crash (permission
refusée, restriction constructeur) et reste réessayable depuis l'application.

### Notification de test

```json
{ "ok": true, "error": "" }
```

Android crée les canaux de notification et poste une notification
« Network Monitor — Les notifications fonctionnent. ». Si la permission
`POST_NOTIFICATIONS` manque (Android 13+), la demande système est déclenchée
et l'action renvoie :

```json
{ "ok": false, "error": "permission de notification demandée" }
```

La permission est aussi demandée à l'enregistrement des alertes quand elles
sont actives.

### Vidage du journal

`alerts --clear` remplace `events.jsonl` par un fichier vide de façon
atomique :

```json
{ "ok": true, "error": "" }
```

### Événements affichés

Chaque ligne valide de `events.jsonl` produit un événement :

- `spike` : libellé « Pic de trafic ». Champs de base :
  `{"ts": "...", "type": "spike", "down_bps": 0, "up_bps": 0,
  "threshold_mb_s": 3.0}`. Champs optionnels rétrocompatibles :
  `app` (nom lisible), `pid` (entier positif, si connu) et `attribution`
  (`socket`, `foreground` ou `unknown`). Détail :
  `↓ {octets}/s · ↑ {octets}/s` et, dans les événements récents,
  ` (seuil {threshold} Mo/s)` ; si une attribution est présente, suffixe
  ` · Principal contributeur : {app} (PID {pid})` (socket Linux),
  ` · Application au premier plan : {app} (indicatif)` (Android) ou
  ` · Attribution : non attribuée` (unknown). Les anciens événements sans ces
  champs gardent le détail minimal ;
- `new_app` : libellé « Nouvelle application », détail
  `{application} · {octets}` ;
- `quota_warning` : libellé « Quota presque atteint », détail
  `{percent} % · {consumed} sur {bytes}` ;
- `quota_exceeded` : libellé « Quota dépassé », détail
  `{percent} % · {consumed} sur {bytes} · dépassement {over}` (ou
  `plafond atteint` si `over` vaut 0) ;
- `quota_reminder` : libellé « Rappel de quota », même détail que
  `quota_exceeded`.

Les événements de quota portent aussi `period`, `start`, `end` et
`interface`. Les événements du jour affiché sont ordonnés du plus récent au
plus ancien. Les événements récents sont limités à 80 et datés au format
`JJ/HH:MM`.

### Notifications de pic de trafic

Titre fixe « Pic de trafic réseau ». Corps sur deux lignes minimum :

```text
↓ {débit descendant}/s · ↑ {débit montant}/s (seuil {threshold} Mo/s)
{attribution}
```

L'attribution vaut `Principal contributeur : {app} (PID {pid})` sur bureau
lorsqu'un processus propriétaire des sockets TCP est identifié,
`Application au premier plan : {app} (indicatif)` sur Android lorsque
`UsageStatsManager` fournit une application reprise récemment, sinon
`Attribution : non attribuée`. Android ouvre le corps complet en
`BigTextStyle` et n'affiche que la première ligne en vue repliée.

Action facultative :

- bureau : `Arrêter {app}` via `notify-send --action`, proposée uniquement si
  le processus appartient à l'utilisateur du démon (UID non root, PID > 1,
  différent du démon, date de démarrage connue). Le clic vérifie à nouveau
  l'UID et la date de démarrage (`/proc/<pid>/stat`), envoie `SIGTERM` puis
  notifie le résultat ;
- Android : `Arrêter…` ouvre
  `Settings.ACTION_APPLICATION_DETAILS_SETTINGS` pour le package au premier
  plan ; aucun force-stop tiers n'est promis ni tenté. Sans attribution, la
  notification n'a pas d'action.

Le seuil et l'attribution portent sur le même périmètre : interfaces hors
`alerts.ignore_interfaces` et hors partage Wi-Fi actif.

### Notifications de quota

Canaux Android (tous créés par `Alerts.ensureChannels`) :

- `network-monitor` (nom « Network Monitor », importance par défaut) : pics et
  nouvelles applis ;
- `network-monitor-quota` (nom « Alertes de quota », importance par défaut) :
  avertissement, dépassement et rappel ;
- `network-monitor-status` (nom « Résumé du jour », importance basse,
  silencieux) : résumé du jour.

Groupe `network-monitor`. IDs : résumé `1000`, avertissement `1101`,
dépassement `1102`, rappel `1103`, alertes existantes `1001`. Toutes les
notifications utilisent la petite icône monochrome
`R.drawable.ic_stat_monitor` (Network Monitor) et le nom d'application
« Network Monitor » ; les alertes de quota gardent la couleur jaune
(`0xFFFFA000`) ou rouge (`0xFFD32F2F`) appliquée par `setColor`. Les
notifications de quota et le résumé portent l'action « Gérer » qui ouvre
l'application avec l'extra `open=quota` (page « Volume de données »).

#### Résumé du jour

Titre `Données utilisées aujourd'hui`, corps multiligne avec le réseau actif
en première ligne puis les autres métriques dans cet ordre stable :

```text
{libellé du réseau actif} : {octets}
Mobile : {octets}
Partage Wi-Fi : {octets ou "indisponible"}
Quota : {pourcentage} % · reste {octets} | dépassé {pourcentage} % [· +{octets}] | désactivé | calcul indisponible
Dernier relevé : HH:MM
```

Le libellé du réseau actif est le SSID Wi‑Fi lisible, sinon `SSID masqué`,
`Données mobiles` (réseau mobile actif) ou `Hors Wi‑Fi` (Ethernet, autre ou
aucun réseau actif). Les octets affichés sont ceux du jour attribués à ce
libellé dans `traffic.json`, hors interfaces de partage Wi‑Fi actives. La ligne
`Mobile :` est omise quand le réseau actif est `Données mobiles` (total déjà
affiché). `Partage Wi‑Fi : indisponible` est affiché dès que `error` de
`sharing.json` est non vide. Android met la première ligne (réseau actif) dans
`setContentText` et toutes les lignes dans `BigTextStyle` ; la notification est
`setGroupSummary(true)`, `setOnlyAlertOnce(true)`, non auto-annulable. Sur
bureau, `quota_notify.summary_body` produit exactement les mêmes lignes et le
corps est passé à `notify-send --app-name=Network Monitor --expire-time=0`
(remplaçable via `--print-id` / `--replace-id`). Quand le service de suivi
continu tourne, le résumé `1000` est `ongoing` (`setOngoing(true)`), mis à jour
à chaque tick de 60 s ; il est annulé à l'arrêt du service.

Vue transmise au collecteur Android (`view_json`) :

```json
{
  "day_offset": 0,
  "iface": null,
  "ssid": null,
  "auto_network": true,
  "apps_period": 1,
  "selected_bin": null,
  "page": ""
}
```

`auto_network` absent vaut `true`. En mode automatique, `iface` et `ssid` sont
ignorés et la sélection est résolue à chaque collecte : SSID Wi‑Fi actif présent
dans `wifi_ssid_labels` → filtre SSID ; sinon interface Wi‑Fi matérielle si
connue ; sinon interface mobile active ; sinon interface de la route par défaut
si elle est connue ; sinon première interface connue ; aucune sélection si
aucune interface réelle. Tout choix explicite (`iface`, `ssid` ou « Toutes les
interfaces ») passe `auto_network` à `false` et conserve le comportement
manuel.

Seuils fixes : avertissement à 90 %, dépassement à 100 %. Une seule alerte de
chaque type par période (`period + start + end`), un saut direct au-delà de
100 % n'émet que le dépassement, l'avertissement est conservé lors du
dépassement, la période suivante réinitialise l'état, un quota désactivé ou
en erreur annule les alertes de quota. Le rappel quotidien (`quota_reminder`)
est émis au plus une fois par jour local tant que le plafond est dépassé, sans
doublon le jour du dépassement. Le compagnon de bureau applique les mêmes
règles dans `quota_notify.py` et `alertd` (journal identique dans
`events.jsonl`, état `notify-state.json` dans `XDG_STATE_HOME`).

## Applis suivies (`tracking.json`)

```json
{
  "version": 1,
  "kind": "tracking",
  "ts": "2026-12-19T10:00:00+01:00",
  "apps": [
    { "name": "Firefox", "first_seen": "", "tracked": true }
  ],
  "excluded": [],
  "total": 1,
  "tracked": 1,
  "hidden": 0
}
```

Validation de `{"excluded_apps": [...]}` :

- `excluded_apps doit être une liste` ;
- `excluded_apps contient un nom vide`.

Les noms sont coupés des espaces, dédoublonnés, triés par
`casefold`, et enregistrés dans `config.json` puis `tracking.json`.

## Volume de données (`quota.json`)

Bornes : `MIN_BYTES = 1048576`, `MAX_BYTES = 50 * 1024^4`.
Périodes : `day`, `week`, `month`, `custom`.

```json
{
  "version": 1,
  "kind": "quota",
  "ts": "...",
  "enabled": false,
  "bytes": 107374182400,
  "consumed": 0,
  "remaining": 107374182400,
  "over": 0,
  "period": "month",
  "start": "2026-12-01",
  "end": "2026-12-31",
  "label": "mois jusqu'au 31/12/2026",
  "days_total": 31,
  "days_left": 19,
  "daily_allowance": 0,
  "interface": "",
  "error": ""
}
```

Erreurs de validation :

```text
enabled manquant
bytes hors bornes (1048576 à 54975581388800)
period inconnu (day, week, month, custom)
start doit être une date AAAA-MM-JJ
end doit être une date AAAA-MM-JJ
end doit être après start
interface doit être un nom
```

Bornes de période :

- `day` : aujourd'hui, libellé `aujourd'hui` ;
- `week` : lundi à dimanche, libellé `semaine jusqu'au JJ/MM/AAAA` ;
- `month` : premier au dernier jour du mois, libellé
  `mois jusqu'au JJ/MM/AAAA` ;
- `custom` : dates fournies, libellé `jusqu'au JJ/MM/AAAA`.

La consommation Android additionne les jours du magasin `traffic.json` dans
la fenêtre, filtrés par interface si elle est renseignée et en excluant les
interfaces de partage Wi-Fi *actives* (`interfaces` de `sharing.json`).
Les seuils 90/100 %, le rappel quotidien et les événements associés sont
décrits dans la section « Alertes » ci-dessus.

## Partage Wi-Fi (`sharing.json`)

Trafic des appareils connectés au point d'accès de l'appareil. Contrat séparé
de `traffic.json` pour ne pas polluer le filtre SSID ni les applications ; il
est purement informatif et exclu du quota.

```json
{
  "version": 1,
  "kind": "wifi-sharing",
  "ts": "...",
  "active": true,
  "interface": "ap0",
  "interfaces": ["ap0"],
  "known_interfaces": ["ap0"],
  "today": "2026-12-21",
  "today_rx": 300,
  "today_tx": 700,
  "today_total": 1000,
  "days": {
    "2026-12-21": { "rx": 300, "tx": 700 }
  },
  "error": ""
}
```

- `active` vaut vrai quand une interface AP est détectée ; `interface` est la
  première, `interfaces` la liste triée des interfaces AP actives.
- `known_interfaces` accumule toutes les interfaces AP déjà vues (y compris
  inactives) pour la traçabilité et l'affichage uniquement : seules les
  interfaces listées dans `interfaces` (AP actives) sont exclues du quota et du
  magasin de trafic, sinon une interface redevenue station resterait exclue à vie.
- `today*` décrit le jour local courant ; `days` conserve 90 jours.
- `error` est vide quand la détection a pu s'exécuter (même sans interface AP)
  et contient un message court sinon (`détection du partage indisponible`,
  `compteurs réseau indisponibles` ou `compteurs par interface
  indisponibles` côté Android). Il est effacé dès que la source redevient
  disponible.
- Détection Android : `NetworkUtil.interfaceNames()` (`NetworkInterface`),
  compteurs API 31+ `TrafficStats.getRxBytes/getTxBytes(String)` (repli
  `/proc/net/dev`) et `TetheringManager` API 36+ (`TetheringEventCallback`).
  Sont AP les noms `ap*`, `uap*`, `swlan*`, `softap*`, `wifi_ap*`, les
  interfaces Wi-Fi distinctes du Wi-Fi connecté et du réseau actif avec une
  adresse locale, ou les interfaces signalées par `TetheringManager` ;
  `p2p*` et `lo` sont exclus. Bureau : `iw dev` (type `AP`) puis, si `iw` est
  absent, échoue ou renvoie une liste vide, repli sur les mêmes préfixes dans
  `/sys/class/net` ; l'erreur `détection du partage indisponible` n'est
  produite que si `iw` et `/sys/class/net` sont tous deux inutilisables.
- Un volume d'un autre jour est affiché à zéro par l'interface Rust jusqu'au
  prochain relevé ; ce n'est jamais une erreur.

### Modèle d'état (version 1)

L'état est entièrement décrit par `active`, `interfaces` et `error` (plus les
volumes) ; aucun champ supplémentaire n'est nécessaire :

| État | Champs | Affichage / notification |
| --- | --- | --- |
| indisponible | `error` non vide | « Partage Wi-Fi : indisponible » (résumé, infobulle « Partage Wi-Fi indisponible : <error> » ; la cellule affiche `—` côté Rust) |
| inactif | `error == ""`, `active == false` (ou `interfaces == []`) | volume du jour à 0 légitime s'il n'y a pas eu de trafic ; infobulle « Partage Wi-Fi inactif — volume du jour ... » |
| actif sans trafic | `error == ""`, `active == true`, `today_total == 0` | volume 0 légitime, sans erreur |
| actif mesuré | `error == ""`, `active == true`, `today_total > 0` | volume du jour affiché, hors quota |

Un jour sans trafic n'écrit pas d'entrée dans `days` (les entrées nulles sont
ignorées), mais `today_rx`, `today_tx` et `today_total` restent à `0` avec
`error == ""`. Au changement de jour, `today*` repart à zéro sans changer
`active`, `interfaces`, `known_interfaces` ni `error` ; un `sharing.json` dont
`today` est antérieur au jour courant est donc lu comme un volume nul
légitime, jamais comme une erreur. Un `error` éventuel est un message de la
dernière détection et doit être effacé dès que la détection redevient
disponible (même sans interface AP).

## Trafic par Wi-Fi (`ssid.json`)

```json
{
  "version": 1,
  "kind": "ssid-traffic",
  "ts": "...",
  "current": {
    "ssid": "",
    "interface": "",
    "since": "",
    "rx": 0,
    "tx": 0
  },
  "days": {
    "2026-12-18": {
      "Maison": { "rx": 100, "tx": 20 },
      "Hors Wi-Fi": { "rx": 10, "tx": 2 }
    }
  },
  "periods": {
    "day":   { "label": "aujourd'hui",       "start": "...", "end": "...", "rx": 0, "tx": 0, "ssids": [] },
    "week":  { "label": "7 derniers jours",  "start": "...", "end": "...", "rx": 0, "tx": 0, "ssids": [] },
    "month": { "label": "30 derniers jours", "start": "...", "end": "...", "rx": 0, "tx": 0, "ssids": [] }
  }
}
```

Libellés réservés : `Hors Wi-Fi`, `SSID masqué`, `Données mobiles`.
Les listes `ssids` sont triées par octets décroissants puis par nom.

## Magasin de trafic (`traffic.json`)

```json
{
  "version": 1,
  "kind": "traffic-store",
  "ts": "...",
  "retention_days": 90,
  "hours": {
    "2026-12-18T14": [
      { "app": "Firefox", "network": "Maison", "iface": "wlan0", "rx": 10, "tx": 2 }
    ]
  },
  "days": {
    "2026-12-18": [
      { "app": "Firefox", "network": "Maison", "iface": "wlan0", "rx": 100, "tx": 20 }
    ]
  }
}
```

Constantes :

- `APP_OTHER = "Non attribué"` ;
- `NET_OFF_WIFI = "Hors Wi-Fi"` ;
- `NET_WIFI_HIDDEN = "SSID masqué"` ;
- `NET_MOBILE = "Données mobiles"` ;
- conservation : 90 jours.

Règles de nettoyage :

- clés d'heure `AAAA-MM-JJTHH` avec mois 01–12, jour 01–31, heure 00–23 ;
- clés de jour `AAAA-MM-JJ` avec mois 01–12, jour 01–31 ;
- cellules fusionnées par `(app, network, iface)` ;
- champs `app`/`network` vides, valeurs négatives ou non entières, cellules
  nulles ignorées ;
- fait nul ignoré, cellules triées par `(app, network, iface)` ;
- `hours`/`days` non objet → erreur
  `traffic.json : « hours » n'est pas un objet` (idem `days`).

Agrégats disponibles :

- `networkLabels()` : réseaux triés par octets décroissants puis nom ;
- `wifiSsidLabels()` : mêmes libellés sans les trois libellés réservés ;
- totaux par jour / plage horaire pour un réseau ;
- totaux par application sur une plage.

## Appareils (`devices.json`)

```json
{
  "version": 1,
  "kind": "devices",
  "updated_at": "...",
  "updated_epoch": 0,
  "count": 1,
  "ssid": "Maison",
  "ssid_interface": "wlan0",
  "devices": [
    {
      "name": "Passerelle",
      "ip": "192.168.1.1",
      "mac": "aa:bb:cc:dd:ee:ff",
      "interface": "wlan0",
      "state": "REACHABLE",
      "role": "Passerelle",
      "ssid": "Maison"
    }
  ]
}
```

Erreurs de forme :

- `devices.json : « devices » n'est pas une liste` ;
- `devices.json : un appareil n'a pas d'adresse IP`.

## Débits en direct (`live-rate.json`)

Champs utilisés par l'interface :

- `ts`, `epoch`, `rx_bps`, `tx_bps` ;
- `interfaces` : `{ "wlan0": { "rx_bps": 0, "tx_bps": 0, "ssid": "..." } }` ;
- `apps` : tableau de `{ "app", "network", "iface", "rx_bps", "tx_bps" }`.

L'âge est calculé côté Rust à partir de `epoch` ; un âge supérieur à 8 s
rend l'activité périmée, et un âge supérieur à 15 s signale un battement
manquant.

## Octets par application et par heure (`app-hours.json`)

```json
{
  "version": 1,
  "kind": "app-hours",
  "days": {
    "2026-12-18": {
      "14": { "Firefox": { "rx": 10, "tx": 2 } }
    }
  }
}
```

Utilisé pour la liste d'applications d'une tranche de 2 h et pour la
couverture (`X h mesurées sur 2`).

## Snapshot

Le snapshot Kotlin reprend exactement les champs de `data::Snapshot` en
`snake_case` : interface, jours, mois, applications, alertes, appareils,
réglages, suivi, quota, SSID, service, direct, tranche, IP, totaux et système.
Les sections `devices`, `alert_settings`, `tracking`, `quota`, `sharing` et
`ssid_traffic` embarquent les contrats ci-dessus (sans leur enveloppe si le
champ Rust correspondant n'en a pas besoin).

Périodes partagées (Aperçu, Applications et filtre SSID) :

- `apps_period_days` porte le mode : `1` = Aujourd'hui (jour courant), `7` =
  Semaine en cours (lundi → aujourd'hui), `30` = Mois en cours (1er →
  aujourd'hui). Ces fenêtres sont calendaires et ne couvrent que la période
  en cours ;
- `apps_period`, `apps_period_total`, `apps_period_covered`,
  `apps_period_label`, `apps_period_attr` et `apps_period_other_*` décrivent
  les applications et le trafic non attribué de cette fenêtre. Libellés :
  `Aujourd'hui`, `semaine en cours` / `X jours mesurés cette semaine`,
  `mois en cours` / `X jours mesurés ce mois` ;
- séries du graphique : `bins` (jour, 12 tranches de 2 h), `week` (1 à 7
  barres lundi → aujourd'hui, libellé `JJ/MM`), `month_days` (1 à 31 barres
  1er → aujourd'hui, libellé `JJ`) ; `months` reste les 12 mois de
  l'Historique ;
- en Semaine et Mois, `day_offset` vaut `0` et `selected_bin` est ignoré
  (seul le mode Aujourd'hui se navigue et sélectionne une tranche) ; en mode
  Aujourd'hui, `selected_bin` vaut `0` à `11` (tranches de 2 h, de 00 h à
  22 h).

### Autorisations Android

Le snapshot (normal et repli) expose trois booléens de permission :

- `wifi_permission_granted` : permission Wi-Fi/localisation accordée ;
- `usage_access_granted` : accès aux données d'utilisation accordé (AppOp
  `GET_USAGE_STATS`) ;
- `notification_permission_granted` : permission runtime
  `POST_NOTIFICATIONS` accordée sur Android 13+, toujours `true` avant.
  Ce champ reflète la permission runtime, pas les canaux ni le réglage
  système « notifications autorisées » ; sur bureau et dans un ancien
  snapshot sans ce champ il vaut `true` (comme les deux autres).

Côté Rust, `notification_permission_granted` utilise
`#[serde(default = "default_true")]` ; le champ interne `loaded` (non
sérialisé) distingue un snapshot réellement reçu d'un état initial ou
dégradé, pour ne pas afficher de faux « À accorder ».

Actions liées aux autorisations :

| Commande | Effet | Champs du compte rendu |
| --- | --- | --- |
| `permissions` | lit l'état des trois permissions | `ok`, `errors`, `wifi_permission_granted`, `usage_access_granted`, `notification_permission_granted` |
| `permissions --request` | demande Wi-Fi/localisation (code 4242) | `ok`, `errors`, `wifi_permission_granted`, `usage_access_granted`, `notification_permission_granted`, `message` |
| `permissions --request-notifications` | demande `POST_NOTIFICATIONS` (code 4243) sur Android 13+ ; sans effet avant | `ok`, `errors`, `notification_permission_granted`, `message` |
| `permissions --open-notifications` | ouvre `ACTION_APP_NOTIFICATION_SETTINGS` (API 26+, repli `ACTION_APPLICATION_DETAILS_SETTINGS`) | `ok`, `errors`, `notification_permission_granted`, `message` |
| `usage --open` | ouvre `ACTION_USAGE_ACCESS_SETTINGS` (inchangé) | `ok`, `errors`, `usage_access_granted`, `message` |

Les codes 4242 et 4243 sont inchangés. `permissions --request-notifications`
renvoie `ok: false` avant Android 13 (message « permission de notification non
requise avant Android 13 ») ou si l'activité est indisponible. Les booléens
d'un compte rendu décrivent l'état au moment de l'appel, avant la décision de
l'utilisateur dans le dialogue système : l'interface ne les utilise pas comme
état final et relit le snapshot après le compte rendu.
