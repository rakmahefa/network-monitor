# Network Monitor

Moniteur réseau pour Linux, centré sur le trafic par application, sans
droits root.

Il a deux parties :

- **`network-monitor-ui/`** — l'interface principale, en Rust avec Dioxus.
- **`network-monitor-companion/`** — le collecteur Python : démon d'alertes et
  commandes. Il n'a plus de fenêtre PySide.

## Ce que fait l'interface

Cinq destinations :

- **Aperçu** — graphique en douze tranches de 2 h (Aujourd'hui), semaine en
  cours lundi → aujourd'hui ou mois en cours 1er → aujourd'hui (une barre par
  jour), ligne de statistiques à cinq cellules sur une seule ligne (Téléch.,
  Envoyé, anneau Volume, Partage Wi-Fi du jour, Trafic temps réel), colonnes
  ↓ / ↑, débit TCP actuel en Ko/s à droite de chaque application, filtre par
  SSID partageant la même période et son détail par application. Le sélecteur
  de réseau suit par défaut le réseau actif (SSID Wi‑Fi lisible, sinon interface
  mobile, sinon route par défaut) ; « Réseau actif (automatique) » réactive ce
  suivi et « Toutes les interfaces » reste un choix explicite distinct ;
- **Applications** — liste sur Aujourd'hui, Semaine en cours ou Mois en cours
  et détail par application ;
- **Appareils** — nom, IP, MAC, interface, état, SSID observé et recherche ;
  boutons Rafraîchir et Sonder le réseau, état de progression et erreurs ;
  carte « Trafic par Wi-Fi » ouvrant la consommation par SSID (aujourd'hui,
  7 jours, 30 jours) ;
- **Historique** — totaux du jour, d'hier, du mois et de 12 mois, jours et mois
  vnstat ;
- **Alertes** — événements, réglages (dont le suivi continu sur Android), test
  de notification et vidage du journal ; l'état du service y est visible.

La période est partagée entre l'Aperçu, Applications et le filtre SSID :
**Aujourd'hui** couvre le jour courant, **Semaine** le lundi → aujourd'hui et
**Mois** le 1er du mois → aujourd'hui. Seul le mode Aujourd'hui se navigue
avec les flèches précédent/suivant et les tranches ; les 12 derniers mois
restent dans **Historique**.

Le pare-feu, les interfaces et les informations système sont dans
**Diagnostics**, ouvert depuis **Réglages** (roue dentée en haut à droite).
Sur Android, **Réglages** regroupe aussi les autorisations système
(Wi-Fi/localisation, accès aux données d'utilisation, notifications), l'état du
suivi continu et les consignes batterie/démarrage automatique ; aucun bandeau
global ne s'affiche sur les autres onglets. Sur ordinateur, la section
Autorisations indique qu'aucune autorisation système n'est requise.

Le bouton **Activité**, en haut à droite, bascule le graphique de l'Aperçu
entre les tranches de 2 h et le trafic en direct des 5 dernières minutes
(reçu et envoyé en Ko/s ou Mo/s). L'interface garde ces échantillons en
mémoire ; ils repartent à zéro à l'ouverture. Le bouton signale aussi un débit
périmé si le démon ne répond plus.

## Comment ça marche

Le collecteur est le seul à lire et à écrire les données. Il lit les octets de
chaque connexion TCP avec `ss`, le programme avec `/proc/<pid>/fd`, et les
compteurs d'interface avec `/proc/net/dev`.

Les fichiers d'échange sont dans
`${XDG_STATE_HOME:-~/.local/state}/network-monitor/`. Les contrats partagés
(`devices`, `live-rate`, `app-hours`, `ip-hours`, `ssid-samples`, `ssid`,
`traffic-store` et `wifi-sharing`) portent `version: 1` et un `kind`. Les fichiers internes au Store n'ont pas de `kind` :
`app-days.json` est en version 1 et `app-totals.json` utilise son propre schéma
version 2. Le compagnon valide les fichiers et les remplace d'un bloc (fichier
temporaire puis `os.replace`).

| Fichier | Contenu |
| --- | --- |
| `app-totals.json` | octets par application depuis le début du jour (schéma 2) |
| `app-days.json` | archive par jour, 30 jours |
| `app-hours.json` | octets par application et par heure locale, 30 jours |
| `ip-hours.json` | octets TCP observés par adresse distante et par heure |
| `live-rate.json` | débits par interface et par application/réseau/interface, horodatés |
| `ssid-samples.json` | débits observés avec l'interface et le SSID |
| `devices.json` | appareils du réseau local et SSID observé |
| `ssid.json` | trafic mesuré par Wi-Fi (SSID), par jour et par période |
| `traffic.json` | magasin de trafic unifié : cellules (app, réseau, interface) par heure et par jour, 90 jours |
| `sharing.json` | partage Wi-Fi (point d'accès) : volume du jour, interfaces AP, état/erreur et archive 90 jours, hors quota |

Le démon écrit `traffic.json` (kind `traffic-store`) : les octets mesurés par
interface sont classés par réseau (SSID, « Données mobiles », « Hors Wi-Fi »,
« SSID masqué ») et par interface. Une interface cellulaire (`wwan*`,
`rmnet*`, `pdp*`, `ppp*`, `ccmni*`, `seth*`) va dans « Données mobiles », comme
sur Android. Pour les applications, l'adresse locale de chaque socket TCP
détermine d'abord son interface ; le SSID n'est utilisé que si cette interface
est le Wi-Fi correspondant. Une adresse IPv4 encapsulée en IPv6
(`::ffff:a.b.c.d`) est ramenée à son IPv4 avant résolution. Une interface
introuvable n'est pas devinée ni rangée sous le SSID : les octets
correspondants restent dans le reliquat « Non attribué » de l'interface et ne
sont pas ajoutés à `app-totals.json`, pour rester cohérents avec
`traffic.json`. Le reste des octets de chaque interface va dans « Non
attribué ». Archive : heures et jours, 90 jours, sauvegarde toutes les 30 s et
à l'arrêt. Dans l'Aperçu, « Aujourd'hui » regroupe les heures en
tranches de 2 h ; les vues Semaine (lundi → aujourd'hui) et Mois (1er →
aujourd'hui) affichent une barre par jour, avec le détail par application.

Le trafic des appareils connectés au point d'accès de la machine (partage
Wi-Fi) est suivi à part dans `sharing.json` : interfaces détectées via `iw dev`
(mode AP), avec repli sur les noms (`ap*`, `uap*`, `swlan*`, `softap*`) dans
`/sys/class/net` si `iw` est absent, échoue ou ne renvoie rien ; volume du jour
et archive 90 jours. Si ni `iw` ni `/sys/class/net` ne sont consultables,
`sharing.json` porte `error = "détection du partage indisponible"` et le résumé
affiche `Partage Wi-Fi : indisponible` au lieu d'un `0 o` trompeur. Un jour
sans trafic reste légitimement à `0 o` avec `error` vide. Le partage est
purement informatif : il n'entre ni dans le quota de données, ni dans
`traffic.json`, ni dans `ssid.json`.

L'interface Rust lit ces documents. Elle ne mesure pas et n'écrit pas la
configuration. Chaque contrat est gardé en mémoire avec son empreinte
(`mtime`, taille) : un cycle de rafraîchissement ne relit un fichier que s'il a
changé, et les agrégats dérivés (`app-days.json`, `app-hours.json`,
`ip-hours.json`, `events.jsonl`) ne sont recalculés qu'à ce moment-là. Le jour
courant vient de `localtime_r`, sans sous-processus.

L'historique global vient de `vnstat`. Les appareils viennent de `ip neigh`,
complété par un balayage `nmap -sn` sans privilèges. Le SSID vient de `nmcli`,
puis de `iw`.

Aucun mot de passe n'est demandé. Aucun paquet système n'est installé par le
programme. Le pare-feu n'est jamais modifié.

## Installation

### Paquet Arch / Manjaro

Depuis la [Release](https://github.com/rakmahefa/network-monitor/releases) :

```bash
sudo pacman -U network-monitor-bin-0.1.0-1-x86_64.pkg.tar.zst
```

Ce paquet installe l'interface, le collecteur et l'unité
`network-monitor-alertd.service`. À l'installation, il active et démarre le
démon dans les sessions ouvertes ; après une mise à jour, il le redémarre pour
qu'il n'exécute pas l'ancien code. À la désinstallation (`pacman -R`), il
arrête et désactive le démon dans les sessions encore actives, sans attendre
la déconnexion ni un redémarrage.

### Depuis les sources

```bash
cd network-monitor-ui
cargo build --release
```

Puis, pour le collecteur :

```bash
cd network-monitor-companion
./install.sh
```

`SKIP_SERVICE=1 ./install.sh` installe sans activer le service.

### Android (APK)

Le portage Android réutilise l'interface Rust/Dioxus (`network-monitor-ui/`)
avec un module Kotlin à la racine du dépôt (`android/`) qui remplace le
compagnon Python : collecte via `TrafficStats`, contrats JSON dans
`context.filesDir/network-monitor/`, actions et notifications locales.
Le compagnon Python et `systemctl` ne sont pas utilisés sur Android.

L'APK est construit uniquement dans le job CI `android`
(`.github/workflows/ci.yml`) avec JDK 17, le SDK Android, le NDK r28,
`cargo-ndk` et `dx build --platform android --release --target
aarch64-linux-android`. L'artefact publié s'appelle
`network-monitor-android-apk` (APK release arm64, signé en debug). Aucun SDK,
NDK ou Gradle Android n'est requis sur la machine de développement.

Pour compiler l'APK hors CI, il faut disposer de ces outils puis lancer :

```bash
cd network-monitor-ui
dx build --platform android --release --target aarch64-linux-android
```

Détails, schémas et limites : [`docs/ANDROID.md`](docs/ANDROID.md) et
[`docs/android/`](docs/android/README.md).

## Utilisation

```bash
network-monitor                  # l'interface principale
network-monitor-companion alertd       # le démon d'alertes et de collecte
network-monitor-companion history      # historique vnstat dans le terminal
network-monitor-companion devices      # appareils du réseau local (--scan pour balayer)
network-monitor-companion devices --json --write   # met à jour devices.json
network-monitor-companion alerts --state           # réglages, service et événements
network-monitor-companion ssid         # trafic mesuré par Wi-Fi (SSID)
network-monitor-companion app          # alias : ouvre network-monitor, sinon message
```

Le service :

```bash
systemctl --user status network-monitor-alertd
journalctl --user -u network-monitor-alertd -f
```

Sous Wayland, si la fenêtre ne s'ouvre pas, lancez-la avec :
`GDK_BACKEND=x11 network-monitor`.

Pour ouvrir directement une page pendant un test :
`NETWORK_MONITOR_TAB=appareils network-monitor`, pour choisir une tranche de
2 h : `NETWORK_MONITOR_TAB=apercu NETWORK_MONITOR_SLICE=2 network-monitor`, et
pour ouvrir la page « Volume de données » : `NETWORK_MONITOR_OPEN=quota
network-monitor` (c'est aussi ce que lance l'action « Gérer » des
notifications de quota).

## Réglages

Le fichier `~/.config/network-monitor/config.json` est créé au premier
lancement. L'onglet Alertes valide puis écrit ce fichier d'un bloc ; il redémarre
ensuite le service avec `systemctl --user restart`.

| Clé | Défaut | Rôle |
| --- | --- | --- |
| `alerts.enabled` | `true` | détection active |
| `alerts.spike_mb_per_s` | `3.0` | seuil du pic de trafic (Mo/s) |
| `alerts.spike_samples` | `2` | mesures de suite au-dessus du seuil |
| `alerts.cooldown_s` | `300` | délai minimal entre deux alertes |
| `alerts.notify_new_apps` | `true` | alerter sur une nouvelle application |
| `alerts.quota_reminder` | `true` | rappel quotidien tant que le quota est dépassé |
| `alerts.summary_notification` | `true` | résumé persistant « Données utilisées aujourd'hui » sur bureau (voir ci-dessous) |
| `alerts.continuous` | `false` | suivi continu Android (service de premier plan, relance au boot si le constructeur le permet) |
| `alerts.min_app_bytes` | `4096` | trafic minimal pour suivre une application |
| `alerts.ignore_interfaces` | `["lo"]` | interfaces ignorées : compteurs, octets par application et quota |
| `devices.refresh_s` | `30` | rafraîchissement de la liste des appareils |

Le démon accepte aussi `--threshold-mb`, `--cooldown`, `--min-app-kb`,
`--no-notify`, `--debug` et `--duration`.

Sur Android, l'onglet **Réglages** rassemble les autorisations et l'état du
suivi continu :

- **Wi-Fi et localisation** (`wifi_permission_granted`) : bouton « Demander »
  (`permissions --request`, requête 4242) ; sans elle, le SSID peut être masqué ;
- **Accès aux données d'utilisation** (`usage_access_granted`) : bouton
  « Ouvrir les réglages » (`usage --open`) ; sans lui, seule Network Monitor
  est mesurable ;
- **Notifications** (`notification_permission_granted`, permission runtime
  `POST_NOTIFICATIONS`, toujours accordée avant Android 13) : boutons
  « Demander » (`permissions --request-notifications`, requête 4243) et
  « Réglages » (`permissions --open-notifications`) ;
- **Suivi continu et arrière-plan** : état du service et de l'option, notice
  batterie/démarrage automatique ; le réglage reste dans l'onglet Alertes.

Le résultat d'une action n'est affiché qu'après le compte rendu ; l'état des
permissions est relu dans le snapshot après le dialogue système (la réponse
d'action décrit l'état avant la décision de l'utilisateur). Une seule action
est possible à la fois.

### Alertes de quota

Le consommé du quota (bureau) est la somme des jours vnstat, interface par
interface. Comme pour `traffic.json`, `ssid.json` et `app-totals.json`, les
interfaces virtuelles (`docker0`, `veth*`, `br-*`, `virbr*`, `wg*`, `tun*`,
`tailscale*`, `ifb*`…, voir `lan.virtual_interfaces()`), les interfaces de
partage Wi-Fi actives et celles de `alerts.ignore_interfaces` sont exclues :
un VPN ou des conteneurs ne gonflent plus `consumed` d'un facteur 2 à 3, et
les alertes 90 % / 100 % ne partent plus trop tôt. Une interface choisie
explicitement dans les réglages (`quota.interface`) reste comptée telle quelle,
même si elle figure dans `alerts.ignore_interfaces`.

Le démon d'alertes (bureau) et le collecteur Android appliquent les mêmes
seuils fixes : avertissement à 90 % du quota, dépassement à 100 %, une seule
fois par période, plus un rappel quotidien si `alerts.quota_reminder` est
activé (sans doublon le jour du dépassement). Un saut direct au-delà de 100 %
n'émet que le dépassement. Les événements `quota_warning`, `quota_exceeded` et
`quota_reminder` sont journalisés dans `events.jsonl` et visibles dans
l'onglet Alertes. L'état interne est conservé dans `notify-state.json`.

Les notifications portent une action « Gérer » qui ouvre la page « Volume de
données » (bureau : `notify-send --action` dans un fil dédié, meilleur effort
selon le serveur ; Android : extra `open=quota`). Les autres alertes portent
une action par défaut « Ouvrir » : sur un bureau qui ne fait rien quand on
touche une notification sans action — Plasma Mobile par exemple —, toucher la
notification ouvre l'interface. Toutes portent l'icône Network Monitor
(`network-monitor` sur bureau, `ic_stat_monitor` sur Android) ; sur Android,
les alertes de quota gardent la couleur jaune/rouge via `setColor`. Le nom
d'application des notifications bureau est `Network Monitor`
(`--app-name=Network Monitor`), comme le canal et l'icône Android.

Sur bureau, chaque notification porte aussi le hint
`desktop-entry=network-monitor` (`notifications.base_argv()`), qui la rattache
à `network-monitor.desktop` : Plasma (Mobile compris) et GNOME y lisent
l'icône de l'application, regroupent ses notifications dans l'historique et
exposent ses réglages par application. Sans ce hint, la notification s'affiche
sous un nom libre, avec l'icône de repli, et l'utilisateur ne peut pas régler
son comportement.

`notify-send` vient du paquet `libnotify`, dépendance optionnelle : sans lui,
`alertd` écrit une ligne `attention : notifications indisponibles : installez
libnotify…` au démarrage (visible par `journalctl --user -u
network-monitor-alertd`, même sans `--debug`) et l'action « Tester la
notification » des réglages rend le même motif au lieu d'échouer en silence.

Le résumé « Données utilisées aujourd'hui » est multiligne et commence par le
réseau actif avec les octets du jour de ce réseau (hors partage) : SSID Wi‑Fi
lisible, sinon `SSID masqué`, `Données mobiles` ou `Hors Wi‑Fi`. La ligne
`Mobile :` n'est conservée que si le réseau actif n'est pas `Données mobiles` :

```text
Maison 5G : 701,2 Mo
Mobile : 11,2 Mo
Partage Wi-Fi : 0 o
Quota : 42 % · reste 292,1 Mo
Dernier relevé : 08:32
```

`Partage Wi-Fi` affiche `indisponible` quand `sharing.json` porte un `error`
non vide, jamais un `0 o` ambigu. Android met `setContentText` sur la première
ligne (le réseau actif) et le corps complet dans `BigTextStyle` (quatre ou cinq
lignes) ; le résumé est remplaçable sur bureau (`--print-id` / `--replace-id`)
et dans le groupe `network-monitor` sur Android (canaux `network-monitor`,
`network-monitor-quota` et `network-monitor-status`), mis à jour au plus
toutes les 60 s. Quand le suivi continu Android est actif, ce résumé devient la
notification `ongoing` du service de premier plan ; le désactiver arrête le
service et retire la notification.

Sur bureau, le réglage `alerts.summary_notification` (défaut `true`,
indépendant de `alerts.enabled`) contrôle ce résumé. Décoché, `alertd` n'envoie
plus de nouvelle notification et ferme celle déjà affichée via
`CloseNotification` (meilleur effort selon le serveur de notifications) ; le
réglage est ignoré sur Android, où le résumé appartient au suivi continu.

### Alertes de pic de trafic

Un pic est signalé après `alerts.spike_samples` mesures au-dessus de
`alerts.spike_mb_per_s`, avec le délai `alerts.cooldown_s`, sur le débit des
interfaces hors `alerts.ignore_interfaces` et hors partage Wi-Fi actif. La
notification « Pic de trafic réseau » affiche les débits et le seuil, puis une
ligne d'attribution :

- bureau : `Principal contributeur : <app> (PID <pid>)` pour le processus
  propriétaire des sockets TCP de l'utilisateur, avec l'action « Arrêter
  <app> » (voir ci-dessous) ; `Attribution : non attribuée` sinon. Seuls le TCP
  est observé (pas l'UDP/QUIC), une socket peut être partagée et un processus
  multi-processus n'est pas exhaustif ;
- Android : `Application au premier plan : <app> (indicatif)` si
  `UsageStatsManager` (`PACKAGE_USAGE_STATS` accordé) a vu une activité reprise
  dans les 15 dernières secondes, `Attribution : non attribuée` sinon. Ce n'est
  pas une preuve de causalité : `NetworkStatsManager` agrège des buckets de
  plusieurs heures et `TrafficStats` par UID ne voit que l'UID appelant. Une
  attribution exacte nécessiterait un `VpnService`, hors périmètre.

L'action d'arrêt est bornée. Sur bureau, « Arrêter <app> » n'est proposée que
pour un processus de l'utilisateur du démon (UID non root, PID > 1, différent
du démon, date de démarrage `/proc/<pid>/stat` connue) ; au clic, l'UID et la
date de démarrage sont revérifiés pour écarter un PID recyclé, puis `SIGTERM`
est envoyé et le résultat est journalisé et notifié. Sur Android, aucun
force-stop tiers n'est possible : l'action « Arrêter… » ouvre simplement
l'écran système des informations de l'application
(`Settings.ACTION_APPLICATION_DETAILS_SETTINGS`). Les événements `spike` de
`events.jsonl` conservent les champs de base et ajoutent au besoin `app`,
`pid` et `attribution`, sans casser les anciens événements.

## Mesure et limites

- **TCP seulement.** L'UDP n'a pas de compteur par connexion : le QUIC va dans
  « Non attribué ». Les connexions très courtes peuvent échapper à la mesure.
- Les applications des autres utilisateurs et de root ne sont pas visibles.
- Les applications masquées (`tracking.excluded_apps`) sont retirées des
  cellules applicatives ; leurs octets d'interface restent dans « Non
  attribué ». Les adresses locales non résolues (wildcards `*`, `0.0.0.0`,
  `::`, adresse ambiguë ou bail nouveau non encore relu) restent aussi dans le
  reliquat et ne sont pas comptées dans `app-totals.json`.
- **Octets par IP = TCP observé.** Ce n'est pas tout le trafic de l'appareil.
  Les lignes « TCP observé » le disent explicitement.
- La liste des appareils ne montre que les hôtes déjà vus par le noyau. Un
  appareil silencieux apparaît après un balayage.
- **Tranches de 2 h :** le donut et les totaux viennent de vnstat ; la liste
  d'applications vient des heures réellement mesurées. La couverture affichée
  (« X h mesurées sur 2 ») ne cache pas les heures manquantes.
- **Mois vnstat :** les données d'applications par mois ne sont pas collectées.
  La vue Mois en cours (SSID) vient du magasin unifié par jour ; les barres
  Semaine/Mois de l'Aperçu viennent des totaux quotidiens de vnstat (62 jours,
  au-delà de la rétention horaire de 4 jours) et les 12 mois de l'Historique
  viennent de vnstat.
- **SSID :** le SSID courant est lu toutes les 10 s et jamais réattribué à
  l'historique vnstat. `ssid-samples.json` garde les variations avec
  l'interface et le SSID. `ssid.json` additionne les octets réellement mesurés
  sur l'interface Wi-Fi : le trafic d'une interface cellulaire va dans
  « Données mobiles », celui des autres interfaces dans « Hors Wi-Fi » et un
  Wi-Fi sans SSID lisible dans « SSID masqué ». Le suivi commence à
  l'activation.
- **App × SSID :** les octets par application viennent des sockets TCP et sont
  rangés selon l'interface de leur adresse locale, puis sous le SSID de cette
  interface Wi-Fi. Ethernet reste « Hors Wi-Fi ». Les adresses IPv4
  encapsulées en IPv6 (`::ffff:a.b.c.d`, y compris forme hexadécimale) sont
  normalisées vers leur IPv4 avant résolution, y compris pour les adresses
  distantes de `ip-hours.json`. L'interface d'une socket inconnue n'est pas
  attribuée à un SSID ; ses octets restent dans « Non attribué » et ne sont
  pas ajoutés à `app-totals.json`. La table des adresses locales est relue
  toutes les 60 s et à la demande (au plus toutes les 5 s) quand une adresse
  réelle reste inconnue.
- **Changement d'heure :** les heures sont locales. À l'automne, l'heure
  répétée est fusionnée ; au printemps, l'heure sautée est absente.
- Le pare-feu est en lecture seule.
- **Android :** par défaut, la collecte s'arrête quand l'application est tuée.
  Le réglage opt-in « Suivi continu » (`alerts.continuous`) démarre un service
  de premier plan (`specialUse`, tick de 60 s, sans wake lock) qui met à jour
  le résumé et évalue les seuils de quota application fermée, et se relance
  au redémarrage via `BootReceiver` en meilleur effort. Android 12+ encadre
  les démarrages depuis l'arrière-plan et certains constructeurs coupent les
  services sauf si le démarrage automatique est autorisé et l'optimisation de
  batterie désactivée ; Doze décale les ticks et le SSID en arrière-plan peut
  devenir « SSID masqué ». Les octets par application viennent des
  buckets `NetworkStatsManager.queryDetails` (Wi-Fi et mobile) lorsque
  l'accès « Utilisation des données » est accordé ; sans cet accès, le repli
  `TrafficStats` par UID ne mesure en pratique que Network Monitor et
  l'interface l'indique clairement. Un redémarrage de l'appareil remet les
  compteurs d'interface à zéro : la base du jour persistée
  (`base_rx`/`base_tx`) est alors recalée (`CounterBaseline.rebased()`) au
  premier relevé, pour que le total du jour ne reste pas figé à `0`. Les
  compteurs par interface viennent de
  `TrafficStats.getRxBytes(String)` / `getTxBytes(String)` sur API 31+ (repli
  `/proc/net/dev` si la source API est vide ou indisponible), avec l'erreur
  explicite `compteurs réseau indisponibles` ou `compteurs par interface
  indisponibles` quand aucune source fiable n'est lisible. La détection du
  partage croise les noms d'interface, les préfixes AP et, sur API 36+,
  `TetheringManager` (`TetheringEventCallback`) sans permission
  supplémentaire. La granularité des buckets est définie
  par l'appareil (le plus souvent 2 h ; elle peut varier selon l'appareil) et
  un rafraîchissement échoué conserve
  les dernières données du jour en état « périmé ». Il n'y a pas d'historique
  `vnstat`. Le SSID exige la permission de localisation, sinon il apparaît
  comme « SSID masqué ». Les appareils viennent de `/proc/net/arp` et de la
  passerelle, avec un balayage local limité (pas de `nmap`). La page
  Alertes utilise les notifications Android et son propre journal
  `events.jsonl`. Le résumé est découpé en une ligne par métrique (Android :
  première ligne en vue repliée, corps complet en `BigTextStyle`) et la marque
  affichée est partout « Network Monitor ». Les pics ne sont attribuables
  qu'à titre indicatif via l'application au premier plan, et l'action
  « Arrêter… » ouvre les réglages Android sans promettre de force-stop.

## Tests

```bash
cd network-monitor-companion && python3 -m unittest discover -s tests
cd network-monitor-ui && cargo test
```

Les tests Python couvrent la lecture de `devices.json`, les erreurs et les
commandes, l'agrégation horaire par application, les bornes de journée et le
changement d'heure, le suivi du SSID et l'analyse des adresses TCP. Les tests
JVM Android s'exécutent avec `./gradlew :android:testDebugUnitTest` (SDK
Android 36) et couvrent les contrats, le partage Wi-Fi, le résumé et les
alertes de pic.

## Licence

MIT. Voir [LICENSE](LICENSE).
