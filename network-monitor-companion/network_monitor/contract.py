"""Contrats JSON partagés entre le compagnon et Network Monitor.

Les contrats partagés vivent sous `XDG_STATE_HOME/network-monitor/` et
portent un `version` (entier) et un `kind`. Le compagnon est le seul à écrire
ces fichiers : il valide puis remplace le fichier d'un bloc (écriture dans un
fichier temporaire du même répertoire, puis `os.replace`), donc un lecteur ne
voit jamais un document à moitié écrit.

Version 1 :
  - `devices.json`      : appareils du réseau local et SSID observé ;
  - `live-rate.json`    : débits par interface et par application/réseau/interface ;
  - `app-hours.json`    : octets par application et par heure locale ;
  - `ip-hours.json`     : octets TCP observés par adresse distante et par heure ;
  - `ssid-samples.json` : débits observés avec l'interface et le SSID ;
  - `tracking.json`     : applications connues et celles masquées ;
  - `quota.json`        : volume virtuel consommé et restant sur la période ;
  - `ssid.json`         : trafic mesuré par Wi-Fi (SSID), par jour et période ;
  - `traffic.json`      : magasin de trafic unifié, cellules (app, réseau, interface)
                          par heure et par jour.

Les fichiers internes au Store n'ont pas de `kind` : `app-days.json` est en
version 1 et `app-totals.json` utilise `TOTALS_VERSION` (version 2).
"""

import json
import os
from pathlib import Path

VERSION = 1


class ContractError(ValueError):
    """Document absent, illisible ou d'une version inconnue."""


def _replace_and_sync(tmp, path):
    """Remplace `path` par `tmp` et rend le renommage durable (au mieux).

    Sans `fsync` du répertoire parent, l'entrée de répertoire créée par
    `os.replace` peut rester dans le cache après une coupure : le fichier
    d'état reviendrait à sa version précédente. Sur les systèmes de fichiers
    qui refusent le `fsync` d'un répertoire, on continue sans bloquer.
    """
    os.replace(tmp, path)
    flags = getattr(os, "O_DIRECTORY", None)
    if flags is None:
        return
    try:
        dir_fd = os.open(str(Path(path).parent), os.O_RDONLY | flags)
    except OSError:
        return
    try:
        os.fsync(dir_fd)
    except OSError:
        pass
    finally:
        os.close(dir_fd)


def atomic_write(path, doc, compact=False):
    """Écrit un document JSON complet, puis le met en place d'un seul geste.

    `compact=True` retire l'indentation et les espaces superflus, pour les gros
    documents machine relus par l'interface (`traffic.json`, `app-hours.json`,
    `ip-hours.json`). Les documents lisibles/éditables gardent l'indentation.
    """
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    if compact:
        text = json.dumps(doc, ensure_ascii=False, separators=(",", ":")) + "\n"
    else:
        text = json.dumps(doc, ensure_ascii=False, indent=2) + "\n"
    with tmp.open("w", encoding="utf-8") as handle:
        handle.write(text)
        handle.flush()
        os.fsync(handle.fileno())
    _replace_and_sync(tmp, path)


def atomic_write_text(path, text):
    """Comme `atomic_write`, pour un contenu déjà mis en forme."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    with tmp.open("w", encoding="utf-8") as handle:
        handle.write(text)
        handle.flush()
        os.fsync(handle.fileno())
    _replace_and_sync(tmp, path)


def read_json(path, kind=None, expected_version=VERSION):
    """Lit un document versionné ; lève `ContractError` si inutilisable."""
    path = Path(path)
    try:
        doc = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        raise ContractError(f"fichier absent : {path.name}") from None
    except (OSError, ValueError) as error:
        raise ContractError(f"{path.name} illisible : {error}") from error
    if not isinstance(doc, dict):
        raise ContractError(f"{path.name} n'est pas un objet JSON")
    if doc.get("version") != expected_version:
        raise ContractError(
            f"{path.name} : version {doc.get('version')!r}, attendu {expected_version}"
        )
    if kind is not None and doc.get("kind") != kind:
        raise ContractError(f"{path.name} : type {doc.get('kind')!r}, attendu {kind!r}")
    return doc
