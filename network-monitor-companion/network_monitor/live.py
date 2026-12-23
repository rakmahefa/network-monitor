"""Débits en direct et échantillons Wi-Fi par SSID.

`live-rate.json` est réécrit à chaque fenêtre du démon (WINDOW_SECONDS = 2 s),
même sans trafic : il sert aussi de battement de cœur. Il contient les débits
par interface et, pour les sockets TCP observées, par application/réseau/interface.
L'interface le lit et marque la valeur périmée si l'horodatage est trop ancien.

`ssid-samples.json` enregistre les variations de compteurs avec l'interface et
le SSID observé. Les échantillons sont gardés en mémoire et écrits au plus une
fois toutes les 30 s. L'historique vnstat n'est jamais réattribué à un SSID.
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
SSID_SAVE_SECONDS = 30.0


def publish_rates(
    rates, elapsed=0.0, ssid="", ssid_interface="", apps=None, path=None, moment=None
):
    """Écrit les débits par interface et application, en octets/seconde."""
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
    app_rates = []
    for key, pair in sorted((apps or {}).items()):
        try:
            name, network, interface = key
            rx, tx = float(pair[0]), float(pair[1])
        except (TypeError, ValueError, IndexError):
            continue
        if not name or rx < 0 or tx < 0:
            continue
        app_rates.append(
            {
                "app": str(name),
                "network": str(network),
                "iface": str(interface),
                "rx_bps": round(rx, 1),
                "tx_bps": round(tx, 1),
            }
        )
    doc = {
        "version": contract.VERSION,
        "kind": LIVE_KIND,
        "ts": now_iso(),
        "epoch": time.time() if moment is None else moment,
        "elapsed_s": round(float(elapsed), 3),
        "rx_bps": round(rx_total, 1),
        "tx_bps": round(tx_total, 1),
        "interfaces": interfaces,
        "apps": app_rates,
    }
    contract.atomic_write(path or LIVE_FILE, doc)
    return doc


class SsidRecorder:
    """Échantillons Wi-Fi gardés en mémoire, écrits par période."""

    def __init__(self, path=None, save_seconds=SSID_SAVE_SECONDS):
        self.path = Path(path or SSID_FILE)
        self.save_seconds = save_seconds
        self.samples = None
        self.ssid = ""
        self.interface = ""
        self._saved_at = None

    def _load(self):
        samples = []
        try:
            doc = contract.read_json(self.path, SSID_KIND)
            samples = [item for item in doc.get("samples", []) if isinstance(item, dict)]
        except contract.ContractError:
            samples = []
        self.samples = samples

    def record(self, rates, ssid="", ssid_interface="", moment=None, force=False):
        if not ssid or not ssid_interface:
            return None
        if self.samples is None:
            self._load()
        rx, tx = rates.get(ssid_interface, (0.0, 0.0))
        self.samples.append(
            {
                "ts": now_iso(),
                "epoch": time.time() if moment is None else moment,
                "interface": ssid_interface,
                "ssid": ssid,
                "rx_bps": round(float(rx), 1),
                "tx_bps": round(float(tx), 1),
            }
        )
        self.samples = self.samples[-KEEP_SAMPLES:]
        self.ssid = ssid
        self.interface = ssid_interface
        now = time.monotonic()
        if force or self._saved_at is None or now - self._saved_at >= self.save_seconds:
            return self.flush()
        return None

    def flush(self):
        if self.samples is None:
            return None
        doc = {
            "version": contract.VERSION,
            "kind": SSID_KIND,
            "ssid": self.ssid,
            "interface": self.interface,
            "samples": self.samples,
        }
        contract.atomic_write(self.path, doc)
        self._saved_at = time.monotonic()
        return doc


def record_ssid_samples(rates, ssid="", ssid_interface="", path=None, moment=None):
    """Ajoute un échantillon et l'écrit tout de suite (usage ponctuel, tests)."""
    recorder = SsidRecorder(path=path, save_seconds=0.0)
    return recorder.record(rates, ssid=ssid, ssid_interface=ssid_interface, moment=moment, force=True)


def read_live(path=None):
    """Contrat de débit en direct, avec l'âge de la mesure en secondes."""
    doc = contract.read_json(path or LIVE_FILE, LIVE_KIND)
    epoch = float(doc.get("epoch") or 0)
    doc["age_s"] = max(time.time() - epoch, 0.0) if epoch else None
    return doc
