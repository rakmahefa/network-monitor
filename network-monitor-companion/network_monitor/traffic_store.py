"""Contrat `traffic.json` : magasin de trafic unifié.

Une mesure est une cellule (application, réseau, interface) avec `rx` et `tx`.
`hours` indexe les cellules par heure locale (`AAAA-MM-JJTHH`), `days` par jour
local (`AAAA-MM-JJ`). Le réseau est un libellé : un SSID, « Hors Wi-Fi »,
« SSID masqué » ou « Données mobiles ». Une application inconnue porte le
libellé « Non attribué ».

Le compagnon est le seul à écrire ce document (écriture atomique de
`contract.py`). L'interface le relit sans jamais appeler le système.
"""

import json
import re
import time
from datetime import date, datetime, timedelta
from pathlib import Path

from . import config as cfg
from . import contract
from .ssid_traffic import DONNEES_MOBILES, HORS_WIFI, SSID_MASQUE, label_for
from .util import now_iso

KIND = "traffic-store"
APP_OTHER = "Non attribué"
NET_OFF_WIFI = HORS_WIFI
NET_WIFI_HIDDEN = SSID_MASQUE
NET_MOBILE = DONNEES_MOBILES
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


def clean_buckets(raw, hour=False, cache=None):
    """Heures ou jours nettoyés ; les clés mal formées ou vides sont retirées.

    `cache` (facultatif) garde les cellules déjà nettoyées d'un seau : les
    seaux clos ne changent plus, les relaver à chaque écriture est inutile.
    L'appelant doit retirer du cache toute clé qu'il modifie.
    """
    buckets = {}
    if not isinstance(raw, dict):
        return buckets
    pattern = HOUR_KEY if hour else DAY_KEY
    for key, entries in raw.items():
        if not _valid_key(key, pattern, hour=hour):
            continue
        cells = cache.get(key) if cache is not None else None
        if cells is None:
            cells = clean_entries(entries)
            if cache is not None:
                cache[key] = cells
        if cells:
            buckets[key] = cells
    return dict(sorted(buckets.items()))


def _cutoff(today=None):
    today = today or date.today()
    return (today - timedelta(days=KEEP_DAYS - 1)).isoformat()


def prune_in_place(hours, days, today=None):
    """Retire des dictionnaires mutables les clés plus vieilles que `KEEP_DAYS`.

    Renvoie le nombre de clés retirées, pour que l'appelant sache s'il doit
    réécrire le document.
    """
    cutoff = _cutoff(today)
    removed = 0
    for key in [key for key in hours if key[:10] < cutoff]:
        del hours[key]
        removed += 1
    for key in [key for key in days if key < cutoff]:
        del days[key]
        removed += 1
    return removed


def build_doc(hours=None, days=None, today=None, hour_cache=None, day_cache=None):
    """Document `traffic.json` complet, sans les jours plus vieux que `KEEP_DAYS`.

    `hour_cache` et `day_cache` évitent de renettoyer les seaux déjà vus
    (voir `clean_buckets`).
    """
    cutoff = _cutoff(today)

    def prune(raw, hour, cache):
        if not isinstance(raw, dict):
            return {}
        pattern = HOUR_KEY if hour else DAY_KEY
        kept = {}
        for key, entries in raw.items():
            if not _valid_key(key, pattern, hour=hour) or key[:10] < cutoff:
                continue
            cells = cache.get(key) if cache is not None else None
            if cells is None:
                cells = clean_entries(entries)
                if cache is not None:
                    cache[key] = cells
            if cells:
                kept[key] = cells
        return dict(sorted(kept.items()))

    return {
        "version": contract.VERSION,
        "kind": KIND,
        "ts": now_iso(),
        "retention_days": KEEP_DAYS,
        "hours": prune(hours, True, hour_cache),
        "days": prune(days, False, day_cache),
    }


def _bucket_json(buckets, cache):
    """Objet JSON des seaux, en réutilisant le texte déjà encodé."""
    items = []
    for key, cells in buckets.items():
        encoded = cache.get(key) if cache is not None else None
        if encoded is None:
            encoded = json.dumps(cells, ensure_ascii=False, separators=(",", ":"))
            if cache is not None:
                cache[key] = encoded
        items.append(json.dumps(key, ensure_ascii=False) + ":" + encoded)
    return "{" + ",".join(items) + "}"


def serialize_doc(doc, hour_json=None, day_json=None):
    """Texte compact de `build_doc`, identique à `json.dumps(doc)`.

    Les seaux déjà encodés sont réutilisés : seule l'heure courante et le jour
    courant sont réencodés à chaque écriture.
    """
    head = {
        key: doc[key]
        for key in ("version", "kind", "ts", "retention_days")
    }
    text = json.dumps(head, ensure_ascii=False, separators=(",", ":"))[:-1]
    text += ',"hours":' + _bucket_json(doc["hours"], hour_json)
    text += ',"days":' + _bucket_json(doc["days"], day_json)
    return text + "}\n"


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
        self._dirty = False
        self._pruned_day = None
        self._hour_cells = {}
        self._day_cells = {}
        self._hour_json = {}
        self._day_json = {}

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

    def today_cells(self, day):
        """Cellules du jour déjà en mémoire, sans relire `traffic.json`."""
        try:
            self._ensure()
        except (OSError, contract.ContractError):
            return []
        return self.days.get(day) or []

    def _touch(self, hour_key, day_key):
        """Invalide les caches d'un seau qui vient de recevoir des octets."""
        self._hour_cells.pop(hour_key, None)
        self._hour_json.pop(hour_key, None)
        self._day_cells.pop(day_key, None)
        self._day_json.pop(day_key, None)

    def _add(self, app, network, iface, rx, tx, moment):
        keys = add_entry(self.hours, self.days, app, network, iface, rx, tx, moment=moment)
        if keys is not None:
            self._dirty = True
            self._touch(*keys)
        return keys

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
        exclude_interfaces=(),
    ):
        """Ajoute une fenêtre mesurée et renvoie le document écrit, ou None."""
        self._ensure()
        moment = time.time() if moment is None else moment

        # 1. Octets par application, étiquetés ici avec le même libellé réseau
        #    que les octets d'interface de la fenêtre.
        excluded = set(exclude_interfaces or ())
        app_total = {}
        for key, pair in (apps or {}).items():
            try:
                app, iface = key
                rx, tx = int(pair[0]), int(pair[1])
            except (TypeError, ValueError, IndexError):
                continue
            if rx < 0 or tx < 0 or rx + tx == 0:
                continue
            if iface and iface in excluded:
                continue
            network = label_for(
                iface, ssid=ssid, ssid_interface=ssid_interface, wireless=wireless
            )
            slot = app_total.setdefault((network, iface), [0, 0])
            slot[0] += rx
            slot[1] += tx
            self._add(app, network, iface, rx, tx, moment)

        # 2. Octets par interface : le réseau vient de l'interface, moins les
        #    octets déjà comptés pour les applications de ce même réseau.
        groups = {}
        if elapsed and elapsed > 0 and isinstance(rates, dict):
            for name, pair in rates.items():
                if name in excluded:
                    continue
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
                    self._add(APP_OTHER, network, name, rx, tx, moment)

        day = date.fromtimestamp(moment)
        if self._pruned_day != day:
            self._pruned_day = day
            if prune_in_place(self.hours, self.days, today=day):
                self._dirty = True
                self._hour_cells.clear()
                self._day_cells.clear()
                self._hour_json.clear()
                self._day_json.clear()

        now = time.monotonic()
        due = self._saved_at is None or now - self._saved_at >= self.save_seconds
        if force or ((self._dirty or not self.path.exists()) and due):
            return self.flush(today=day)
        return None

    def flush(self, today=None):
        doc = build_doc(
            self.hours,
            self.days,
            today=today,
            hour_cache=self._hour_cells,
            day_cache=self._day_cells,
        )
        text = serialize_doc(doc, self._hour_json, self._day_json)
        self._saved_at = time.monotonic()
        self._dirty = False
        if self._writer is None:
            contract.atomic_write_text(self.path, text)
        else:
            path = self.path
            self._writer.submit(lambda: contract.atomic_write_text(path, text))
        return doc
