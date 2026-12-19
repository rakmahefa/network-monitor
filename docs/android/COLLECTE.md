# Collecte Android

Sur Android, le compagnon Python n'est pas lancé. La collecte est assurée par
`AndroidCollector` dans le module `android/`, à chaque appel du snapshot
(toutes les 2 à 5 s selon l'état de l'interface).

## Contraintes Android

- Pas de démon en arrière-plan : la collecte s'arrête quand le processus de
  l'application est tué.
- Les API `TrafficStats` donnent des compteurs cumulés depuis le démarrage
  pour l'appareil ou par UID ; seuls les deltas entre deux appels sont
  enregistrés.
- `NetworkStatsManager` n'est pas utilisé : le collecteur s'appuie sur les
  compteurs `TrafficStats` par UID et sur `/proc/net/dev`. La permission
  `PACKAGE_USAGE_STATS` est déclarée dans `Dioxus.toml` mais n'est pas
  requise pour le fonctionnement actuel.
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
nom. L'interface active est lue via `ConnectivityManager.getActiveNetwork()`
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

- Énumération des applications installées via `PackageManager`.
- Table `UID → application` : un UID peut porter plusieurs paquets ; le nom
  affiché est le libellé de l'application, avec repli sur le nom de paquet.
- Delta `TrafficStats.getUidRxBytes(uid)` / `getUidTxBytes(uid)` par rapport
  à l'échantillon précédent.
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

Une sauvegarde est faite au maximum toutes les 30 s (et à la sortie quand
l'application le permet), avec écriture atomique. Un compteur négatif (reset
au redémarrage) est traité comme zéro : aucun octet négatif n'est écrit.

### Alertes

Les événements sont écrits dans `events.jsonl` en JSON compact, une ligne par
événement :

- pic de trafic : `{"ts": "...", "type": "spike", "down_bps": 0, "up_bps": 0,
  "threshold_mb_s": 3.0}` quand le débit dépasse le seuil pendant
  `spike_samples` fenêtres, avec respect du `cooldown_s` ;
- nouvelle application : `{"ts": "...", "type": "new_app", "app": "Firefox",
  "bytes": 4096}` quand une application jusqu'ici inconnue dépasse
  `min_app_bytes`, si `notify_new_apps` est vrai.

Le fichier est vidé par l'action `alerts --clear`. Au-delà de 1 000 000
d'octets, il est remplacé par `events.old.jsonl` avant la prochaine
écriture.

### Wi-Fi et SSID

Le SSID courant et l'interface Wi-Fi sont lus via `ConnectivityManager` /
`WifiManager`. Un changement de SSID ou d'interface réinitialise la session
`current` (`since`, `rx`, `tx` à zéro). Les jours de `ssid.json` sont dérivés
des jours du magasin `traffic.json`, puis les périodes `day`, `week` et
`month` sont recalculées pour la date locale courante. Les jours de plus de
30 jours sont retirés.

### Volume de données

Le quota utilise les jours du magasin `traffic.json` comme équivalent local
des jours `vnstat` :

- somme `rx + tx` des jours dans `[start, end]` ;
- filtre optionnel sur `interface` ;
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
