# Network Monitor — un GlassWire pour Linux

Surveillance réseau en deux parties, sans page System Monitor :

1. **`network-monitor-ui/`** — l'interface « façon GlassWire » en **Dioxus +
   Rust** : barres de trafic par tranche de 3 h, anneau du volume, chiffres
   ↓/↑, liste des applications avec barres à deux couleurs.
2. **`glasswire-companion/`** — un compagnon en Python/PySide6 pour les
   **alertes** de pic de trafic et de nouvelle application connectée,
   l'**historique jour/mois** depuis `vnstat`, et la **liste des appareils**
   du réseau local.

## Pourquoi pas de page System Monitor ?

La première version livrait une page `glasswire.page` pour KDE System Monitor.
Elle est retirée. Elle n'offrait que 9 faces figées (linechart, barchart,
textonly, applicationstable…), sans jauge circulaire, sans icônes
d'application, sans barres à deux couleurs, et surtout **sans historique par
application** : les capteurs ne donnent que l'instant présent. Tout cela est
maintenant dans `network-monitor-ui`.

Rien n'est fait en root, aucun paquet système n'est installé et le pare-feu
n'est jamais touché.

## Interface Rust (Dioxus)

```bash
cd network-monitor-ui
cargo run                # mode développement
cargo build --release    # binaire optimisé
```

La première compilation télécharge et compile Dioxus (environ 10 minutes) ;
les suivantes prennent moins d'une minute. Le rendu est une fenêtre de
440 × 920 px, mise en page type téléphone comme GlassWire.

Données affichées :

- barres du **jour affiché**, en huit tranches fixes de 3 h (00 h → 21 h),
  calées sur l'horloge comme dans l'historique ; le pic de la période est marqué
  d'un point orange ; un clic sur une barre ouvre le détail de la tranche (reçu,
  envoyé, total, part de la période) ;
- anneau central : volume de la période, part reçue en bleu, part envoyée en vert ;
- légende **Reçu / Envoyé** sous le graphique : un clic masque une série et
  l'échelle se recalcule sur l'autre ;
- colonnes ↓ / ↑, nombre d'applications suivies, volume du mois ;
- applications triées par trafic, avec leur vraie icône prise dans le thème
  d'icônes (repli sur une pastille à initiale quand l'icône manque), barre
  proportionnelle à la plus grosse app ; un clic ouvre la page **détail de
  l'application** (total, reçu, envoyé, part de la période, rang) ;
- ligne **Autre** en fin de liste : trafic du jour vu par vnstat (toutes
  interfaces) que la mesure par socket n'attribue à aucune application —
  système, noyau, UDP et connexions trop courtes — avec son volume et sa barre ;
- cloche du graphique : nombre d'alertes du démon pour le jour affiché, lu dans
  `events.jsonl` (le point rouge de la barre du bas suit le même chiffre) ;
- portée des chiffres : le graphique, l'anneau et les colonnes ↓/↑ couvrent le
  **jour affiché** ; les applications indiquent leur heure de départ
  (« depuis 13:00 ») ; la part de chaque application est calculée sur le trafic
  attribué, pas sur le total du jour ;
- aide au survol sur les icônes, les barres, les chiffres et les applications ;
- bouton **Jour / Mois** pour changer l'échelle du graphique ;
- flèche ‹ pour reculer d'un jour dans l'historique horaire de vnstat (jusqu'à
  plusieurs jours en arrière), flèche › pour revenir ;
- menu d'interface réseau : filtre le graphique sur une seule interface, ou
  sur toutes ;
- loupe pour rechercher une application par son nom.

La barre du bas a cinq onglets, un seul actif à la fois (icône bleue et nom en gras) :

- **Aperçu** : graphique, anneau, chiffres et premières applications ;
- **Pare-feu** : **lecture seule**, sans privilèges — gestionnaire de pare-feu
  (`firewalld`, `ufw` ou `nftables`) et son état lus avec `systemctl`, puis les
  interfaces de `ip -o link` avec leur état ; aucune règle n'est modifiée ;
- **Historique** : totaux par jour (historique horaire de vnstat) et par mois ;
  un clic sur un jour l'affiche dans le graphique ;
- **Alertes** : journal du démon pour le jour affiché (heure, type, valeurs) ;
- **Applications** : liste complète filtrée par la recherche, même page détail,
  avec un **sélecteur de période** (`Aujourd'hui`, `7 jours`, `30 jours`) qui
  additionne les jours mesurés ; la ligne **Autre** de ces périodes est calculée
  de la même façon que pour le jour en cours.

Les totaux par application viennent des compteurs TCP du noyau, lus par
`NETLINK_SOCK_DIAG` (le mécanisme de `ss`) puis rattachés au processus par
`/proc`. Aucun privilège et aucun outil externe. Le jour en cours est écrit dans `$XDG_STATE_HOME/glasswire-companion/app-totals.json` (par défaut
`~/.local/state/glasswire-companion/`) et rechargé au lancement. Au changement
de jour, le jour écoulé passe dans `app-days.json`, qui garde **30 jours** ;
l'onglet Applications les additionne. Un jour sans archive n'est pas compté
dans la période (le titre indique alors « N jours mesurés »).

## Installation

```bash
./install.sh                     # compagnon + démon d'alertes
SKIP_SERVICE=1 ./install.sh      # sans activer le service systemd
```

L'installeur copie le compagnon dans `~/.local/lib/glasswire-companion`, crée
le lanceur `~/.local/bin/glasswire-companion`, l'entrée de menu « GlassWire »
et l'unité `glasswire-alertd.service` (activée en mode `--user`).

## Utilisation

```bash
glasswire-companion app        # fenêtre : Alertes, Historique, Appareils
glasswire-companion alertd     # démon d'alertes (notifications bureau)
glasswire-companion history    # historique vnstat dans le terminal
glasswire-companion devices    # voisins connus (--scan pour balayer le réseau)
```

Service :

```bash
systemctl --user status glasswire-alertd
journalctl --user -u glasswire-alertd -f
```

## Réglages

`~/.config/glasswire-companion/config.json` (créé au premier lancement) :

| Clé | Défaut | Rôle |
| --- | --- | --- |
| `alerts.spike_mb_per_s` | `3.0` | seuil du pic de trafic (Mo/s) |
| `alerts.spike_samples` | `2` | mesures consécutives au-dessus du seuil |
| `alerts.cooldown_s` | `300` | délai minimal entre deux alertes |
| `alerts.notify_new_apps` | `true` | alerter sur une nouvelle application |
| `alerts.min_app_bytes` | `4096` | trafic minimal pour considérer une app |
| `alerts.ignore_interfaces` | `["lo"]` | interfaces ignorées |
| `devices.refresh_s` | `30` | rafraîchissement de la liste des appareils |

Le démon accepte aussi des surcharges ponctuelles :
`--threshold-mb`, `--cooldown`, `--min-app-kb`, `--no-notify`, `--debug`,
`--duration`.

L'état vit dans `~/.local/state/glasswire-companion/` : `events.jsonl`
(historique des alertes) et `known_apps.json` (applications déjà vues). Pour
réamorcer la détection de nouvelles applications, supprimer `known_apps.json`
et redémarrer le service.

## Comment ça marche

- Le trafic par application vient de `NETLINK_SOCK_DIAG`, le protocole du
  noyau qui donne les octets cumulés de chaque socket TCP (`bytes_received`,
  `bytes_sent`), puis d'un parcours de `/proc/<pid>/fd` pour trouver le
  propriétaire du socket. Pas besoin de `nethogs`, de capture de paquets ni de
  root.
- Le démon d'alertes lit les mêmes compteurs avec `ss` (paquet iproute2, déjà
  nécessaire pour `ip`) : les alertes « nouvelle application » marchent donc
  aussi sans composant KDE.
- Le débit global est lu dans `/proc/net/dev`.
- L'historique vient de `vnstat --json d|m`.
- Les appareils viennent de la table de voisinage du noyau (`ip neigh`), plus un
  `nmap -sn` optionnel — toujours sans privilèges.
- Les notifications passent par `notify-send`, avec un
  `DBUS_SESSION_BUS_ADDRESS` de secours pour fonctionner depuis `systemd --user`.

## Limites connues

- Les applications des autres utilisateurs et de root ne sont pas visibles
  (lecture de `/proc/<pid>/exe` refusée).
- **TCP seulement** : l'UDP n'a pas de compteur par socket, donc le QUIC (une
  partie de la vidéo et du web) va dans « Autre ». Une connexion plus courte
  que le relevé de 500 ms peut aussi échapper à la mesure.
- La liste des appareils ne montre que les hôtes déjà vus par le noyau ; un
  appareil silencieux n'apparaît qu'après un balayage (`nmap -sn`, option
  `--scan`).
- Aucune fonction de pare-feu n'est fournie : l'onglet Pare-feu est en lecture
  seule.
