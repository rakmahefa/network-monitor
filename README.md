# Network Monitor

Moniteur réseau pour Linux, inspiré de GlassWire. Il montre le trafic par
application, sans droits root.

Il a deux parties :

- **`network-monitor-ui/`** — la fenêtre, en Rust avec Dioxus.
- **`glasswire-companion/`** — le collecteur, en Python avec PySide6.

## Ce que fait l'interface

Un aperçu du jour affiché :

- un graphique du trafic en huit tranches de 3 h ;
- un anneau avec le volume total ;
- les colonnes ↓ / ↑ et le volume du mois ;
- la liste des applications, triée par trafic, avec leur icône.

Cinq onglets : **Aperçu**, **Pare-feu** (lecture seule), **Historique**,
**Alertes**, **Applications**.

## Comment ça marche

Le collecteur est le seul à lire les données. Il lit les octets de chaque
connexion TCP avec `ss` et trouve le programme avec `/proc/<pid>/fd`. Il écrit
le résultat dans `~/.local/state/glasswire-companion/app-totals.json`, environ
une fois par seconde. L'interface lit ce fichier et ne fait rien d'autre.

L'historique vient de `vnstat`. Les appareils du réseau local viennent de
`ip neigh`.

Aucun mot de passe n'est demandé. Aucun paquet système n'est installé par le
programme. Le pare-feu n'est jamais modifié.

## Installation

### Paquet Arch / Manjaro

Depuis la [Release](https://github.com/rakmahefa/network-monitor/releases) :

```bash
sudo pacman -U network-monitor-bin-0.1.0-1-x86_64.pkg.tar.zst
```

Ce paquet installe l'interface, le collecteur et l'unité
`glasswire-alertd.service`.

### Depuis les sources

```bash
cd network-monitor-ui
cargo build --release
```

Puis, pour le collecteur :

```bash
cd glasswire-companion
./install.sh
```

`SKIP_SERVICE=1 ./install.sh` installe sans activer le service.

## Utilisation

```bash
network-monitor                  # la fenêtre
glasswire-companion app          # fenêtre du collecteur (alertes, historique, appareils)
glasswire-companion alertd       # le démon d'alertes
glasswire-companion history      # historique vnstat dans le terminal
glasswire-companion devices      # appareils du réseau local (--scan pour balayer)
```

Le service :

```bash
systemctl --user status glasswire-alertd
journalctl --user -u glasswire-alertd -f
```

Sous Wayland, si la fenêtre ne s'ouvre pas, lancez-la avec :
`GDK_BACKEND=x11 network-monitor`.

## Réglages

Le fichier `~/.config/glasswire-companion/config.json` est créé au premier
lancement.

| Clé | Défaut | Rôle |
| --- | --- | --- |
| `alerts.spike_mb_per_s` | `3.0` | seuil du pic de trafic (Mo/s) |
| `alerts.spike_samples` | `2` | mesures de suite au-dessus du seuil |
| `alerts.cooldown_s` | `300` | délai minimal entre deux alertes |
| `alerts.notify_new_apps` | `true` | alerter sur une nouvelle application |
| `alerts.min_app_bytes` | `4096` | trafic minimal pour suivre une application |
| `alerts.ignore_interfaces` | `["lo"]` | interfaces ignorées |
| `devices.refresh_s` | `30` | rafraîchissement de la liste des appareils |

Le démon accepte aussi `--threshold-mb`, `--cooldown`, `--min-app-kb`,
`--no-notify`, `--debug` et `--duration`.

## Limites

- **TCP seulement.** L'UDP n'a pas de compteur par connexion, donc le QUIC va
  dans la ligne « Autre ». Les connexions très courtes peuvent aussi échapper à
  la mesure.
- Les applications des autres utilisateurs et de root ne sont pas visibles.
- La liste des appareils ne montre que les hôtes déjà vus par le noyau. Un
  appareil silencieux apparaît après un balayage (`--scan`).
- Le pare-feu est en lecture seule.

## Licence

MIT. Voir [LICENSE](LICENSE).
