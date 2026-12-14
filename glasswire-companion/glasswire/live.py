"""Débits en direct et échantillons Wi-Fi par SSID.

`live-rate.json` est réécrit à chaque relevé du démon (environ une seconde).
L'interface le lit et marque la valeur périmée si l'horodatage est trop ancien.
Aucun fichier n'est réécrit si le démon ne collecte pas : l'interface voit donc
l'âge réel de la dernière mesure.

`ssid-samples.json` enregistre les variations de compteurs avec l'interface et
le SSID observé. L'historique vnstat n'est jamais réattribué à un SSID.
"""

import time
from pathlib import Path

from . import config as cfg
from . import contract
from .util import now_iso

LIVE_FILE = cfg.STATE_DIR / "live-rate.json"
SSID_FILE = cfg.STATE_DIR / "ssid-samples.json"
LIVE_KIND = "live-rate"
SSID_KIND = "ssid-samples"
KEEP_SAMPLES = 240


def publish_rates(rates, elapsed=0.0, ssid="", ssid_interface="", path=None, moment=None):
    """Écrit les débits par interface. `rates` : {iface: (rx_octets_s, tx_octets_s)}."""
    interfaces = {}
    rx_total = 0.0
    tx_total = 0.0
    for name, (rx, tx) in sorted(rates.items()):
        interfaces[name] = {
            "rx_bps": round(float(rx), 1),
            "tx_bps": round(float(tx), 1),
            "ssid": ssid if name == ssid_interface else "",
        }
        rx_total += float(rx)
        tx_total += float(tx)
    doc = {
        "version": contract.VERSION,
        "kind": LIVE_KIND,
        "ts": now_iso(),
        "epoch": time.time() if moment is None else moment,
        "elapsed_s": round(float(elapsed), 3),
        "rx_bps": round(rx_total, 1),
        "tx_bps": round(tx_total, 1),
        "interfaces": interfaces,
    }
    contract.atomic_write(path or LIVE_FILE, doc)
    return doc


def record_ssid_samples(rates, ssid="", ssid_interface="", path=None, moment=None):
    """Ajoute un échantillon horodaté par interface Wi-Fi, puis élague."""
    if not ssid or not ssid_interface:
        return None
    target = Path(path or SSID_FILE)
    samples = []
    try:
        doc = contract.read_json(target, SSID_KIND)
        samples = [item for item in doc.get("samples", []) if isinstance(item, dict)]
    except contract.ContractError:
        samples = []
    rx, tx = rates.get(ssid_interface, (0.0, 0.0))
    samples.append(
        {
            "ts": now_iso(),
            "epoch": time.time() if moment is None else moment,
            "interface": ssid_interface,
            "ssid": ssid,
            "rx_bps": round(float(rx), 1),
            "tx_bps": round(float(tx), 1),
        }
    )
    samples = samples[-KEEP_SAMPLES:]
    doc = {
        "version": contract.VERSION,
        "kind": SSID_KIND,
        "ssid": ssid,
        "interface": ssid_interface,
        "samples": samples,
    }
    contract.atomic_write(target, doc)
    return doc


def read_live(path=None):
    """Contrat de débit en direct, avec l'âge de la mesure en secondes."""
    doc = contract.read_json(path or LIVE_FILE, LIVE_KIND)
    epoch = float(doc.get("epoch") or 0)
    doc["age_s"] = max(time.time() - epoch, 0.0) if epoch else None
    return doc
