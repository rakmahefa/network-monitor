"""Contrat `devices.json` : appareils du réseau local, écrit par le compagnon.

La découverte et la résolution DNS restent dans `lan.py`, hors du fil de
l'interface. L'interface Rust lit uniquement ce fichier versionné. Un balayage
est demandé en lançant `network-monitor-companion devices --scan --json --write`, donc
dans un fil séparé côté interface.
"""

import time
from pathlib import Path

from . import config as cfg
from . import contract, lan
from .util import now_iso

DEVICES_FILE = cfg.STATE_DIR / "devices.json"
KIND = "devices"


def build(devices, ssid="", ssid_interface=""):
    """Document complet, prêt à écrire."""
    clean = []
    for device in devices:
        clean.append(
            {
                "name": device.get("name", ""),
                "ip": device.get("ip", ""),
                "mac": device.get("mac", ""),
                "interface": device.get("interface", ""),
                "state": device.get("state", ""),
                "role": device.get("role", ""),
                "ssid": device.get("ssid", ""),
            }
        )
    return {
        "version": contract.VERSION,
        "kind": KIND,
        "updated_at": now_iso(),
        "updated_epoch": time.time(),
        "count": len(clean),
        "ssid": ssid,
        "ssid_interface": ssid_interface,
        "devices": clean,
    }


def snapshot(scan=False, path=None, write=True):
    """Lit (ou balaie), écrit `devices.json` si `write`, et renvoie le document."""
    ssid, ssid_interface = lan.current_ssid()
    wifi = (ssid, ssid_interface)
    devices = lan.discover_merged(wifi=wifi) if scan else lan.neighbors(wifi=wifi)
    doc = build(devices, ssid, ssid_interface)
    if write:
        contract.atomic_write(path or DEVICES_FILE, doc)
    return doc


def read(path=None):
    """Relit le contrat, en vérifiant sa version et la forme de la liste."""
    doc = contract.read_json(path or DEVICES_FILE, KIND)
    devices = doc.get("devices")
    if not isinstance(devices, list):
        raise contract.ContractError("devices.json : « devices » n'est pas une liste")
    for entry in devices:
        if not isinstance(entry, dict) or not entry.get("ip"):
            raise contract.ContractError("devices.json : appareil sans adresse IP")
    return doc


def ensure_file(path=None):
    """Crée `devices.json` au premier lancement, sans bloquer longtemps."""
    target = Path(path or DEVICES_FILE)
    if target.exists():
        return None
    return snapshot(scan=False, path=target)
