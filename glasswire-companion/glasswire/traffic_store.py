"""Contrat `traffic.json` : magasin de trafic unifié.

Une mesure est une cellule (application, réseau, interface) avec `rx` et `tx`.
`hours` indexe les cellules par heure locale (`AAAA-MM-JJTHH`), `days` par jour
local (`AAAA-MM-JJ`). Le réseau est un libellé : un SSID, « Hors Wi-Fi »,
« SSID masqué » ou « Données mobiles ». Une application inconnue porte le
libellé « Non attribué ».

Le compagnon est le seul à écrire ce document (écriture atomique de
`contract.py`). L'interface le relit sans jamais appeler le système.
"""

import re
import time
from datetime import date, datetime, timedelta
from pathlib import Path

from . import config as cfg
from . import contract
from .ssid_traffic import HORS_WIFI, SSID_MASQUE, label_for
from .util import now_iso

KIND = "traffic-store"
APP_OTHER = "Non attribué"
NET_OFF_WIFI = HORS_WIFI
NET_WIFI_HIDDEN = SSID_MASQUE
NET_MOBILE = "Données mobiles"
KEEP_DAYS = 90
SAVE_SECONDS = 30.0
HOUR_KEY = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}$")
DAY_KEY = re.compile(r"^\d{4}-\d{2}-\d{2}$")


def store_path():
    return cfg.STATE_DIR / "traffic.json"


def _int(value):
    """Entier positif ou nul ; refuse booléens, chaînes, flottants et négatifs."""
    if isinstance(value, bool) or not isinstance(value, int):
        return None
    return value if value >= 0 else None


def _valid_key(key, pattern, hour=False):
    """Clé de date (ou d'heure) bien formée : mois 01–12, jour 01–31, heure 00–23."""
    if not isinstance(key, str) or not pattern.match(key):
        return False
    month = int(key[5:7])
    day = int(key[8:10])
    if not (1 <= month <= 12 and 1 <= day <= 31):
        return False
    if hour and int(key[11:13]) > 23:
        return False
    return True


def clean_entries(raw):
    """Cellules fusionnées et triées ; les entrées mal formées sont ignorées."""
    merged = {}
    if not isinstance(raw, list):
        return []
    for item in raw:
        if not isinstance(item, dict):
            continue
        app = item.get("app")
        network = item.get("network")
        iface = item.get("iface", "")
        if not isinstance(app, str) or not app.strip():
            continue
        if not isinstance(network, str) or not network.strip():
            continue
        app = app.strip()
        network = network.strip()
        iface = iface.strip() if isinstance(iface, str) else ""
        rx = _int(item.get("rx", 0))
        tx = _int(item.get("tx", 0))
        if rx is None or tx is None or rx + tx == 0:
            continue
        key = (app, network, iface)
        cell = merged.setdefault(
            key, {"app": app, "network": network, "iface": iface, "rx": 0, "tx": 0}
        )
        cell["rx"] += rx
        cell["tx"] += tx
    return [merged[key] for key in sorted(merged)]


def clean_buckets(raw, hour=False):
    """Heures ou jours nettoyés ; les clés mal formées ou vides sont retirées."""
    buckets = {}
    if not isinstance(raw, dict):
        return buckets
    pattern = HOUR_KEY if hour else DAY_KEY
    for key, entries in raw.items():
        if not _valid_key(key, pattern, hour=hour):
            continue
        cells = clean_entries(entries)
        if cells:
            buckets[key] = cells
    return dict(sorted(buckets.items()))


def _cutoff(today=None):
    today = today or date.today()
    return (today - timedelta(days=KEEP_DAYS - 1)).isoformat()


def prune_in_place(hours, days, today=None):
    """Retire des dictionnaires mutables les clés plus vieilles que `KEEP_DAYS`."""
    cutoff = _cutoff(today)
    for key in [key for key in hours if key[:10] < cutoff]:
        del hours[key]
    for key in [key for key in days if key < cutoff]:
        del days[key]


def build_doc(hours=None, days=None, today=None):
    """Document `traffic.json` complet, sans les jours plus vieux que `KEEP_DAYS`."""
    cutoff = _cutoff(today)

    def prune(raw, hour):
        return {
            key: value
            for key, value in clean_buckets(raw, hour=hour).items()
            if key[:10] >= cutoff
        }

    return {
        "version": contract.VERSION,
        "kind": KIND,
        "ts": now_iso(),
        "retention_days": KEEP_DAYS,
        "hours": prune(hours, True),
        "days": prune(days, False),
    }


def add_entry(hours, days, app, network, iface, rx, tx, moment=None):
    """Ajoute des octets à la cellule (app, réseau, interface) de l'heure et du jour.

    `hours` et `days` sont les dictionnaires du document, mutés sur place.
    Renvoie `(hour_key, day_key)`, ou `None` si rien n'est ajouté.
    """
    if not isinstance(hours, dict) or not isinstance(days, dict):
        return None
    rx_value = _int(rx)
    tx_value = _int(tx)
    if rx_value is None or tx_value is None or rx_value + tx_value == 0:
        return None
    app = app.strip() if isinstance(app, str) and app.strip() else APP_OTHER
    network = network.strip() if isinstance(network, str) and network.strip() else NET_OFF_WIFI
    iface = iface.strip() if isinstance(iface, str) else ""
    moment = datetime.now().timestamp() if moment is None else moment
    local = datetime.fromtimestamp(moment)
    day_key = local.strftime("%Y-%m-%d")
    hour_key = local.strftime("%Y-%m-%dT%H")
    for bucket_key, target in ((hour_key, hours), (day_key, days)):
        entries = target.get(bucket_key)
        if not isinstance(entries, list):
            entries = []
            target[bucket_key] = entries
        found = None
        for cell in entries:
            if (
                isinstance(cell, dict)
                and cell.get("app") == app
                and cell.get("network") == network
                and cell.get("iface", "") == iface
            ):
                found = cell
                break
        if found is None:
            entries.append(
                {"app": app, "network": network, "iface": iface, "rx": rx_value, "tx": tx_value}
            )
        else:
            found["rx"] = int(found.get("rx", 0)) + rx_value
            found["tx"] = int(found.get("tx", 0)) + tx_value
    return hour_key, day_key


def read(path=None):
    """Relit et normalise `traffic.json` ; lève `ContractError` si inutilisable."""
    doc = contract.read_json(path or store_path(), KIND)
    for key in ("hours", "days"):
        if key in doc and not isinstance(doc[key], dict):
            raise contract.ContractError(f"traffic.json : « {key} » n'est pas un objet")
    result = dict(doc)
    result["hours"] = clean_buckets(doc.get("hours", {}), hour=True)
    result["days"] = clean_buckets(doc.get("days", {}), hour=False)
    return result


class TrafficTracker:
    """Accumule les cellules (app, réseau, interface) et écrit `traffic.json`.

    Chaque fenêtre mesurée apporte :
    - les octets par application (sockets TCP), rangés d'après l'interface
      source de chaque socket ;
    - les octets par interface, rangés sous le réseau de l'interface ;
    - le reste de chaque interface sous « Non attribué », après déduction des
      applications de cette même interface.
    """

    def __init__(self, path=None, save_seconds=SAVE_SECONDS, writer=None):
        self.path = Path(path or store_path())
        self.save_seconds = save_seconds
        self._writer = writer
        self.hours = {}
        self.days = {}
        self._saved_at = None
        self._loaded = False

    def _ensure(self):
        if self._loaded:
            return
        try:
            doc = read(self.path)
            self.hours = doc.get("hours", {})
            self.days = doc.get("days", {})
        except contract.ContractError:
            self.hours = {}
            self.days = {}
        self._loaded = True

    def record(
        self,
        rates,
        elapsed,
        ssid="",
        ssid_interface="",
        wireless=(),
        apps=None,
        moment=None,
        force=False,
    ):
        """Ajoute une fenêtre mesurée et renvoie le document écrit, ou None."""
        self._ensure()
        moment = time.time() if moment is None else moment

        # 1. Octets par application, déjà attribués à un réseau et une interface.
        app_total = {}
        for key, pair in (apps or {}).items():
            try:
                app, network, iface = key
                rx, tx = int(pair[0]), int(pair[1])
            except (TypeError, ValueError, IndexError):
                continue
            if rx < 0 or tx < 0 or rx + tx == 0:
                continue
            slot = app_total.setdefault((network, iface), [0, 0])
            slot[0] += rx
            slot[1] += tx
            add_entry(self.hours, self.days, app, network, iface, rx, tx, moment=moment)

        # 2. Octets par interface : le réseau vient de l'interface, moins les
        #    octets déjà comptés pour les applications de ce même réseau.
        groups = {}
        if elapsed and elapsed > 0 and isinstance(rates, dict):
            for name, pair in rates.items():
                try:
                    rx_bps, tx_bps = float(pair[0]), float(pair[1])
                except (TypeError, ValueError, IndexError):
                    continue
                rx = int(round(max(rx_bps, 0.0) * elapsed))
                tx = int(round(max(tx_bps, 0.0) * elapsed))
                if rx + tx == 0:
                    continue
                network = label_for(
                    name, ssid=ssid, ssid_interface=ssid_interface, wireless=wireless
                )
                groups.setdefault(network, []).append([name, rx, tx])
        for network, entries in groups.items():
            for name, rx, tx in entries:
                budget = list(app_total.get((network, name), [0, 0]))
                rx -= min(rx, budget[0])
                tx -= min(tx, budget[1])
                if rx + tx:
                    add_entry(
                        self.hours,
                        self.days,
                        APP_OTHER,
                        network,
                        name,
                        rx,
                        tx,
                        moment=moment,
                    )

        prune_in_place(self.hours, self.days, today=date.fromtimestamp(moment))
        now = time.monotonic()
        if force or self._saved_at is None or now - self._saved_at >= self.save_seconds:
            return self.flush(today=date.fromtimestamp(moment))
        return None

    def flush(self, today=None):
        doc = build_doc(self.hours, self.days, today=today)
        self._saved_at = time.monotonic()
        if self._writer is None:
            contract.atomic_write(self.path, doc, compact=True)
        else:
            path = self.path
            self._writer.submit(lambda: contract.atomic_write(path, doc, compact=True))
        return doc
