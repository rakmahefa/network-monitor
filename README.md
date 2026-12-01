# Network Monitor — un GlassWire pour KDE Plasma

Surveillance réseau en deux parties pour Manjaro/Plasma 6 :

1. **`glasswire.page`** — une page prête pour **KDE System Monitor** : trafic en
   direct, débit instantané, volume de la session, table des applications et
   détails de la connexion.
2. **`glasswire-companion/`** — un compagnon en Python/PySide6 pour ce qu'une
   page seule ne sait pas faire : **alertes** de pic de trafic et de nouvelle
   application connectée, **historique jour/mois** depuis `vnstat`, et **liste
   des appareils** du réseau local.

Rien n'est fait en root, aucun paquet système n'est installé et le pare-feu
n'est jamais touché.

## Installation

```bash
./install.sh                     # page + compagnon + démon d'alertes
SKIP_SERVICE=1 ./install.sh      # sans activer le service systemd
```

L'installeur copie le compagnon dans `~/.local/lib/glasswire-companion`, crée
le lanceur `~/.local/bin/glasswire-companion`, l'entrée de menu « GlassWire »,
la page dans `~/.local/share/plasma-systemmonitor/glasswire.page` et l'unité
`glasswire-alertd.service` (activée en mode `--user`).

## Utilisation

```bash
glasswire-companion app        # fenêtre : Alertes, Historique, Appareils
glasswire-companion alertd     # démon d'alertes (notifications bureau)
glasswire-companion history    # historique vnstat dans le terminal
glasswire-companion devices    # voisins connus (--scan pour balayer le réseau)
```

Dans System Monitor : menu **⋯ → Configurer la page → Ouvrir une page** puis
`glasswire.page`, ou directement la page « GlassWire » de la liste.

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

- Le trafic par application vient de `/usr/lib/ksysguard/ksgrd_network_helper`
  (binaire KDE avec `cap_net_raw`, donc utilisable sans privilèges) : pas besoin
  de `nethogs` ni de root.
- Le débit global est lu dans `/proc/net/dev`.
- L'historique vient de `vnstat --json d|m`.
- Les appareils viennent de la table de voisinage du noyau (`ip neigh`), plus un
  `nmap -sn` optionnel — toujours sans privilèges.
- Les notifications passent par `notify-send`, avec un
  `DBUS_SESSION_BUS_ADDRESS` de secours pour fonctionner depuis `systemd --user`.

## Limites connues

- Les applications des autres utilisateurs et de root ne sont pas visibles
  (lecture de `/proc/<pid>/exe` refusée).
- La liste des appareils ne montre que les hôtes déjà vus par le noyau ; un
  appareil silencieux n'apparaît qu'après un balayage (`nmap -sn`, option
  `--scan`).
- System Monitor 6.7 n'a ni alarmes ni notifications : c'est le rôle du
  compagnon. Aucune fonction de pare-feu n'est fournie.
