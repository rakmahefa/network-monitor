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
from datetime import date, datetime, timedelta
from pathlib import Path

from . import config as cfg
from . import contract
from .ssid_traffic import HORS_WIFI, SSID_MASQUE
from .util import now_iso

KIND = "traffic-store"
APP_OTHER = "Non attribué"
NET_OFF_WIFI = HORS_WIFI
NET_WIFI_HIDDEN = SSID_MASQUE
NET_MOBILE = "Données mobiles"
KEEP_DAYS = 90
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


def build_doc(hours=None, days=None, today=None):
    """Document `traffic.json` complet, sans les jours plus vieux que `KEEP_DAYS`."""
    today = today or date.today()
    cutoff = (today - timedelta(days=KEEP_DAYS - 1)).isoformat()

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
