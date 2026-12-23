# Collecte Android

Sur Android, le compagnon Python n'est pas lancé. La collecte est assurée par
`AndroidCollector` dans le module `android/`, à chaque appel du snapshot
(toutes les 2 à 5 s selon l'état de l'interface), et par le service de suivi
continu opt-in toutes les 60 s.

## Contraintes Android

- Par défaut, pas de démon en arrière-plan : la collecte s'arrête quand le
  processus de l'application est tué. Le réglage `alerts.continuous`
  (« Suivi continu ») démarre un service de premier plan `specialUse`
  (`MonitorService`, `START_STICKY`, tick de 60 s) qui utilise le même
  `AndroidCollector` partagé via `MonitorRuntime`, met à jour le résumé
  `ongoing` et évalue les seuils de quota application fermée. Le service est
  relancé au boot par `BootReceiver` en meilleur effort (Android 12+ encadre
  les démarrages en arrière-plan ; certains constructeurs coupent les services
  sans autorisation de démarrage automatique ni désactivation de
  l'optimisation de batterie).
- Aucun wake lock n'est pris : Doze retarde les ticks du service et les
  buckets `NetworkStats` rattrapent au réveil. En arrière-plan, la lecture du
  SSID peut être refusée et retomber sur `SSID masqué`.
- Les API `TrafficStats` donnent des compteurs cumulés depuis le démarrage
  pour l'appareil ou par UID ; seuls les deltas entre deux appels sont
  enregistrés.
- `NetworkStatsManager` fournit les octets par application via
  `queryDetails` (Wi-Fi et mobile) quand l'accès « Utilisation des données »
  est accordé. La permission spéciale `PACKAGE_USAGE_STATS` est déclarée
  dans `Dioxus.toml` et s'accorde dans Réglages → Accès spéciaux → Accès aux
  données d'utilisation. Sans cet accès, le collecteur se replie sur les
  compteurs `TrafficStats` par UID, qui ne voient en pratique que l'UID
  appelant (Network Monitor) ; l'état est alors signalé explicitement dans
  l'interface.
- Le SSID nécessite la permission de localisation sur Android 8.1+ ; sans
  elle, le libellé est `SSID masqué`.
- Les adresses MAC des voisins ne sont pas toujours visibles selon la version
  d'Android ; une valeur vide est préférée à une valeur inventée.

## Sources et correspondance

### Compteurs d'interface

1. Lecture de `/proc/net/dev` si le fichier est accessible et lisible.
2. Sinon repli sur `TrafficStats.getTotalRxBytes()` et
   `TrafficStats.getTotalTxBytes()` attribués à l'interface active.
3. Les valeurs `UNSUPPORTED` (`-1`) sont ignorées.

Les interfaces loopback (`lo`) sont exclues. Les interfaces sont triées par
nom. La base du jour (`base_rx`/`base_tx`) est recalée par `CounterBaseline` :
un changement d'ensemble d'interfaces (VPN coupé, tethering débranché, repli
`TrafficStats`) retire la contribution des interfaces disparues et ajoute celle
des interfaces apparues, sans vider les totaux par application ; seul un
compteur qui recule sur un ensemble inchangé est traité comme un vrai
redémarrage (archivage de la journée puis base à zéro). L'interface active est lue via `ConnectivityManager.getActiveNetwork()`
et `LinkProperties.getInterfaceName()` (API 21+), puis `NetworkCapabilities`
pour distinguer Wi-Fi, cellulaire, VPN et autre.

### Débits en direct

Le collecteur calcule la différence de compteurs divisée par le temps écoulé
depuis le dernier échantillon, et écrit `live-rate.json` :

```json
{
  "version": 1,
  "kind": "live-rate",
  "ts": "2026-12-19T10:00:02+01:00",
  "epoch": 1766134802.0,
  "rx_bps": 12345.0,
  "tx_bps": 678.0,
  "interfaces": {
    "wlan0": { "rx_bps": 12345.0, "tx_bps": 678.0, "ssid": "Maison" }
  },
  "apps": [
    {
      "app": "Firefox",
      "network": "Maison",
      "iface": "wlan0",
      "rx_bps": 12000.0,
      "tx_bps": 600.0
    }
  ]
}
```

Le champ `apps` est toujours présent (tableau, éventuellement vide) pour que
Rust considère `apps_available = true`.

### Applications

- Source principale : buckets `NetworkStatsManager.queryDetails` pour Wi-Fi et
  mobile, sur une fenêtre couvrant la veille et le jour courant. Une seule
  requête par type de réseau (`subscriberId = null` sur API ≥ 29).
- Les buckets sont relus sur un fil de travail dédié, au plus toutes les 60 s,
  sans bloquer `buildSnapshot()`. Le résultat est mis en cache par jour ; la
  granularité (`apps_bucket_seconds`) est lue sur les timestamps des buckets.
- La durée des buckets varie selon l'appareil (le plus souvent 2 h). Chaque
  bucket est réparti au prorata sur les heures locales qu'il chevauche :
  l'attribution horaire et les tranches de 2 h de l'Aperçu sont donc
  interpolées, ce que l'interface indique à côté de la granularité.
- En cas d'échec (accès refusé, exception `queryDetails`, aucun bucket, aucun
  UID résolu), le problème est journalisé (`networkstats:`) et exposé à
  l'interface. Les nouvelles tentatives suivent un délai croissant de 1, 2, 4
  puis 5 min maximum.
- Si l'accès est révoqué en cours de journée, les dernières données par
  application du jour sont figées et signalées comme périmées (`stale`) ;
  aucun repli `TrafficStats` n'est mélangé aux totaux `NetworkStats`.
- Résolution `UID → application` via `PackageManager.getPackagesForUid()` et
  le libellé de l'application, avec repli sur le nom de paquet ; les UID non
  résolus sont comptés dans le journal.
- Repli sans accès à l'utilisation : delta
  `TrafficStats.getUidRxBytes(uid)` / `getUidTxBytes(uid)` par rapport à
  l'échantillon précédent. En pratique, seul Network Monitor est alors
  mesurable ; l'interface l'indique par un bandeau et un état vide explicite.
- Le snapshot expose `apps_source` (`networkstats`, `stale` ou
  `trafficstats`), `apps_updated_at`, `apps_bucket_seconds`, `apps_problem`
  (`permission_denied`, `query_failed`, `no_buckets`,
  `uid_resolution_failed`, `refreshing`, `collect_failed`) et `apps_error`.
- Quand les buckets sont disponibles, les totaux et la série du jour de
  l'Aperçu (graphique, anneau, historique, mois) utilisent ces mêmes totaux
  absolus, filtrés par type de réseau (Wi-Fi/mobile) selon l'interface
  choisie. La liste des applications et le graphique restent ainsi cohérents
  même si l'application vient d'être lancée.
- Un UID sans compteur exploitable, ou une application système sans trafic,
  n'apparaît pas.
- Les octets par application sont ajoutés dans `traffic.json` (heures et
  jours), `app-hours.json` et `app-totals.json`.
- Les applications masquées via `tracking.json` sont retirées des listes
  affichées, comme sur Linux.

### Attribution réseau

Fonction de classement d'une interface `name` :

| Situation | Libellé |
| --- | --- |
| `name == ssidInterface` et SSID non vide | `ssid` |
| interface Wi-Fi sans SSID lisible | `SSID masqué` |
| interface cellulaire | `Données mobiles` |
| toute autre interface | `Hors Wi-Fi` |

Les octets par application sont rangés sous le réseau de l'interface active
(ou de l'interface de l'application si elle est connue). Pour chaque
interface, les octets restants après déduction des applications sont ajoutés
sous `Non attribué`.

Les libellés réservés ne sont jamais proposés comme SSID dans le filtre de
l'Aperçu (`wifi_ssid_labels`).

### Historique par heure et par jour

À partir de la fenêtre échantillonnée, le collecteur met à jour :

- `traffic.json` : cellules `(app, réseau, interface)` pour l'heure locale
  `AAAA-MM-JJTHH` et le jour `AAAA-MM-JJ`, conservation 90 jours ;
- `app-hours.json` : octets par application et par heure, même clé de jour et
  d'heure ;
- `app-totals.json` : totaux courants par application pour le jour, avec
  `day`, `start_rx`, `start_tx`, `since` et `apps` ;
- `app-days.json` : archive des jours précédents (version 1, champ `days`).

Quand les buckets `NetworkStats` sont disponibles, les faits des jours couverts
(veille et jour courant) sont reconstruits à partir de ces buckets, avec un
reliquat « Non attribué » pour les UID non résolus. Les octets Wi-Fi sont
rattachés au SSID courant s'il est connu, sinon à `SSID masqué` ; les octets
mobiles à `Données mobiles`. Les deltas temps réel ne sont pas ajoutés par
dessus ces jours : `traffic.json`, le quota et `ssid.json` partagent ainsi les
mêmes totaux complets que l'Aperçu et la liste des applications, au lieu de ne
compter que le trafic depuis le lancement. Sans accès aux buckets, le repli
temps réel reste utilisé.

Une sauvegarde est faite au maximum toutes les 30 s (et à la sortie quand
l'application le permet), avec écriture atomique. Un compteur négatif (reset
au redémarrage) est traité comme zéro : aucun octet négatif n'est écrit.

### Alertes

Les événements sont écrits dans `events.jsonl` en JSON compact, une ligne par
événement :

- pic de trafic : `{"ts": "...", "type": "spike", "down_bps": 0, "up_bps": 0,
  "threshold_mb_s": 3.0}` quand le débit dépasse le seuil pendant
  `spike_samples` fenêtres, avec respect du `cooldown_s`. Les champs
  optionnels `app`, `pid` et `attribution` documentent le meilleur effort
  d'attribution : `attribution = "foreground"` avec `app` (nom lisible) si
  `UsageStatsManager` (`PACKAGE_USAGE_STATS` accordé) a vu une application
  reprise dans les 15 dernières secondes, sinon `attribution = "unknown"`.
  Ce n'est pas une preuve de causalité : `NetworkStatsManager` agrège des
  buckets de plusieurs heures et `TrafficStats` par UID ne voit que l'UID
  appelant. Une attribution exacte nécessiterait un `VpnService`, hors
  périmètre ;
- nouvelle application : `{"ts": "...", "type": "new_app", "app": "Firefox",
  "bytes": 4096}` quand une application jusqu'ici inconnue dépasse
  `min_app_bytes`, si `notify_new_apps` est vrai.

Le seuil de pic et l'attribution utilisent le même périmètre : interfaces hors
`alerts.ignore_interfaces` et hors interfaces de partage Wi-Fi actives. La
notification de pic affiche les débits et le seuil sur une première ligne,
puis l'attribution (`Application au premier plan : <app> (indicatif)` ou
`Attribution : non attribuée`). Quand une application au premier plan est
identifiée, l'action « Arrêter… » ouvre l'écran système des informations de
l'application (`Settings.ACTION_APPLICATION_DETAILS_SETTINGS`) ; Android
n'autorise aucun force-stop par une application tierce.

Le fichier est vidé par l'action `alerts --clear`. Au-delà de 1 000 000
d'octets, il est remplacé par `events.old.jsonl` avant la prochaine
écriture.

### Wi-Fi et SSID

Le SSID courant et l'interface Wi-Fi sont lus via `ConnectivityManager` /
`WifiManager`. Un changement de SSID ou d'interface réinitialise la session
`current` (`since`, `rx`, `tx` à zéro). Les jours de `ssid.json` sont dérivés
des jours du magasin `traffic.json` (alimentés par les buckets NetworkStats
quand ils sont disponibles), puis les périodes `day`, `week` et `month` sont
recalculées pour la date locale courante. Les jours de plus de 30 jours sont
retirés. Les buckets ne donnant pas le SSID, le trafic Wi-Fi antérieur à un
changement de réseau ne peut pas être ventilé entre plusieurs SSID : il est
rattaché au SSID courant ou à `SSID masqué`.

### Partage Wi-Fi (point d'accès)

Le trafic des appareils connectés au point d'accès est accumulé depuis les
deltas de `/proc/net/dev` des interfaces AP détectées (noms `ap*`, `uap*`,
`swlan*`, `softap*`, ou interface Wi-Fi avec adresse locale distincte du Wi-Fi
connecté ; `p2p*` et `lo` exclus). Il est écrit dans `sharing.json` (contrat
`wifi-sharing`, sauvegarde toutes les 30 s, rétention 90 jours) et exposé dans
le snapshot (`sharing`). Il est exclu de `traffic.json`, de `ssid.json` et du
quota ; le résumé de notification affiche le volume partagé du jour.

### Volume de données

Le quota utilise les jours du magasin `traffic.json` comme équivalent local
des jours `vnstat` (alimentés par les buckets NetworkStats pour la veille et le
jour courant quand ils sont disponibles) :

- somme `rx + tx` des jours dans `[start, end]` ;
- filtre optionnel sur `interface` ;
- exclusion des interfaces de partage Wi-Fi connues (`sharing.json`) ;
- si `enabled` est faux, `consumed = 0` et pas d'erreur ;
- si aucune donnée n'est disponible, `consumed = 0` sans inventer de volume.

Les bornes et libellés sont ceux de `prefs.py` (voir `CONTRATS.md`).

### Appareils du réseau local

- Adresses locales : `NetworkInterface.getNetworkInterfaces()`.
- Voisins : lecture de `/proc/net/arp` quand il est accessible.
- Passerelle : route par défaut de `LinkProperties`, marquée
  `role = "Passerelle"`.
- État : `REACHABLE` si les drapeaux ARP indiquent une entrée complète,
  sinon `STALE`.
- Nom : résolution DNS inverse bornée (`InetAddress.getByName(ip).canonicalHostName`
  avec délai), sinon nom vide, jamais un blocage long.
- `devices --write` relit les voisins ; `devices --write --scan` tente en
  plus de rafraîchir la table ARP (petites connexions locales bornées) avant
  de construire le document.
- Un échec de lecture n'écrase pas un document valide avec des données
  incohérentes ; l'erreur est renvoyée dans le compte rendu d'action.

### Système

- `hostname` : `Build.MODEL` ou nom d'hôte si disponible ;
- `kernel` : `System.getProperty("os.version")` complété par la version
  Android ;
- pare-feu : aucun pare-feu système lisible sans privilège, champs vides ;
- liens : interfaces du noyau avec état `UP`/`DOWN` (ou `UNKNOWN`).

## Limites affichées

L'interface doit rester honnête sur Android :

- la collecte ne tourne que lorsque l'application est ouverte ;
- les octets par application proviennent des compteurs UID, pas d'une
  inspection des sockets TCP ;
- le trafic sans application identifiable va dans `Non attribué` ;
- l'historique antérieur à l'installation n'existe pas ;
- un appareil silencieux du réseau local n'apparaît qu'après avoir été vu
  par le noyau ou par un balayage.
