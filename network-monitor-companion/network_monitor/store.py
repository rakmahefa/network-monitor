"""Mesures locales : totaux du jour, heures par application et par IP.

Le démon d'alertes est le seul collecteur. Il tient :

- `app-totals.json` : le compte du jour par application ;
- `app-days.json`   : l'archive des jours passés (30 jours) ;
- `app-hours.json`  : les octets par application et par heure locale ;
- `ip-hours.json`   : les octets TCP observés par adresse distante et par heure.

Les écritures sont atomiques et versionnées (voir `contract.py`).

Les heures sont des heures locales. Au changement d'heure d'automne, l'heure
répétée est fusionnée dans le même seau : la couverture affichée reste honnête
(elle compte les seaux réellement mesurés), mais deux heures réelles peuvent
être réunies. Au printemps, l'heure sautée est simplement absente.
"""

import threading
import time
from datetime import datetime

from . import config as cfg
from . import contract

TOTALS_FILE = cfg.STATE_DIR / "app-totals.json"
TOTALS_VERSION = 2
DAYS_FILE = cfg.STATE_DIR / "app-days.json"
HOURS_FILE = cfg.STATE_DIR / "app-hours.json"
IP_HOURS_FILE = cfg.STATE_DIR / "ip-hours.json"
KEEP_DAYS = 30
MAX_IPS_PER_HOUR = 512
HOURS_SAVE_SECONDS = 60.0
TOTALS_SAVE_SECONDS = 5.0


def _today():
    return datetime.now().date().isoformat()


def _clock():
    return datetime.now().strftime("%H:%M")


def local_parts(moment=None):
    """(jour local AAAA-MM-JJ, heure locale 0-23) d'un instant."""
    moment = moment or datetime.now()
    return moment.strftime("%Y-%m-%d"), moment.hour


def _prune(days):
    """Garde les `KEEP_DAYS` derniers jours, triés comme des dates ISO."""
    for old in sorted(days)[:-KEEP_DAYS]:
        days.pop(old, None)
    return days


def _int_pair(value):
    try:
        return int(value.get("rx", 0)), int(value.get("tx", 0))
    except (AttributeError, TypeError, ValueError):
        return 0, 0


class Store:
    """Totaux par application du jour, avec la base vnstat du premier relevé."""

    def __init__(self, clock=None, hours_path=None, ips_path=None):
        self._clock = clock or datetime.now
        self._lock = threading.RLock()
        self.hours_path = hours_path or HOURS_FILE
        self.ips_path = ips_path or IP_HOURS_FILE
        self.day = local_parts(self._clock())[0]
        self.totals = {}
        self.since = ""
        self.start = None
        self.hours = self._load_hours()
        self.ip_hours = self._load_ip_hours()
        self._hours_saved = None
        self._totals_saved = None
        self._totals_dirty = False
        self._hours_dirty = False
        self._load()

    # --- chargement ---------------------------------------------------
    def _load(self):
        try:
            # app-totals has its own schema version (and no `kind` field).
            # Keep it separate from the shared version-1 exchange contracts.
            data = contract.read_json(TOTALS_FILE, expected_version=TOTALS_VERSION)
        except contract.ContractError:
            return
        if data.get("day") != self.day:
            self._archive(data.get("day"), data.get("apps") or {})
            return
        for name, value in (data.get("apps") or {}).items():
            rx, tx = _int_pair(value)
            if rx + tx:
                self.totals[name] = [rx, tx]
        if "start_rx" in data and "start_tx" in data:
            self.start = (int(data["start_rx"]), int(data["start_tx"]))
            self.since = data.get("since", "")

    def _load_hours(self):
        try:
            doc = contract.read_json(self.hours_path, "app-hours")
        except contract.ContractError:
            return {}
        out = {}
        for day, hours in (doc.get("days") or {}).items():
            if not isinstance(hours, dict):
                continue
            slots = {}
            for hour, apps in hours.items():
                try:
                    number = int(hour)
                except (TypeError, ValueError):
                    continue
                if not 0 <= number <= 23 or not isinstance(apps, dict):
                    continue
                bucket = {}
                for name, value in apps.items():
                    rx, tx = _int_pair(value)
                    if rx + tx:
                        bucket[name] = [rx, tx]
                if bucket:
                    slots[number] = bucket
            if slots:
                out[day] = slots
        return out

    def _load_ip_hours(self):
        try:
            doc = contract.read_json(self.ips_path, "ip-hours")
        except contract.ContractError:
            return {}
        out = {}
        for day, hours in (doc.get("days") or {}).items():
            if not isinstance(hours, dict):
                continue
            slots = {}
            for hour, ips in hours.items():
                try:
                    number = int(hour)
                except (TypeError, ValueError):
                    continue
                if not 0 <= number <= 23 or not isinstance(ips, dict):
                    continue
                bucket = {}
                for address, value in ips.items():
                    rx, tx = _int_pair(value)
                    if rx + tx:
                        bucket[address] = [rx, tx]
                if bucket:
                    slots[number] = bucket
            if slots:
                out[day] = slots
        return out

    # --- ajout --------------------------------------------------------
    def add(self, name, rx, tx):
        with self._lock:
            self._roll()
            slot = self.totals.setdefault(name, [0, 0])
            slot[0] += rx
            slot[1] += tx
            day, hour = local_parts(self._clock())
            bucket = self.hours.setdefault(day, {}).setdefault(hour, {}).setdefault(name, [0, 0])
            bucket[0] += rx
            bucket[1] += tx
            self._totals_dirty = True
            self._hours_dirty = True

    def add_ip(self, address, rx, tx):
        if not address or address in ("*", "0.0.0.0", "::"):
            return
        with self._lock:
            self._roll()
            day, hour = local_parts(self._clock())
            slots = self.ip_hours.setdefault(day, {}).setdefault(hour, {})
            if address not in slots and len(slots) >= MAX_IPS_PER_HOUR:
                return
            slot = slots.setdefault(address, [0, 0])
            slot[0] += rx
            slot[1] += tx
            self._hours_dirty = True

    def prime_start(self):
        """Résout la base vnstat une seule fois, hors du fil d'échantillonnage."""
        with self._lock:
            if self.start is None:
                self.start = vnstat_day() or (0, 0)
                self.since = _clock()
                self._totals_dirty = True

    # --- écriture -----------------------------------------------------
    def save(self, force_hours=False, force=False, writer=None):
        """Écrit les totaux (toutes les 5 s) et les heures (toutes les 60 s).

        `force` ou `force_hours` écrit tout de suite : fin de démon, tests.
        `writer` délègue l'écriture (sérialisation + `fsync`) à un fil dédié,
        pour ne pas immobiliser le fil appelant.
        """
        for path, doc, compact in self.prepare_writes(force_hours=force_hours, force=force):
            if writer is None:
                contract.atomic_write(path, doc, compact=compact)
            else:
                writer.submit(
                    lambda p=path, d=doc, c=compact: contract.atomic_write(p, d, compact=c)
                )

    def prepare_writes(self, force_hours=False, force=False):
        """Documents à écrire maintenant, selon les délais ; ne touche pas au disque."""
        with self._lock:
            self._roll()
            if self.start is None:
                self.start = vnstat_day() or (0, 0)
                self.since = _clock()
                self._totals_dirty = True
            now = time.monotonic()
            writes = []
            if (
                force
                or force_hours
                or self._totals_saved is None
                or (self._totals_dirty and now - self._totals_saved >= TOTALS_SAVE_SECONDS)
            ):
                apps = {name: {"rx": value[0], "tx": value[1]} for name, value in self.totals.items()}
                writes.append(
                    (
                        TOTALS_FILE,
                        {
                            "version": TOTALS_VERSION,
                            "day": self.day,
                            "since": self.since,
                            "start_rx": self.start[0],
                            "start_tx": self.start[1],
                            "apps": apps,
                        },
                        False,
                    )
                )
                self._totals_saved = now
                self._totals_dirty = False
            if (
                force
                or force_hours
                or self._hours_saved is None
                or (self._hours_dirty and now - self._hours_saved >= HOURS_SAVE_SECONDS)
            ):
                writes.extend(self._hours_docs())
                self._hours_saved = now
                self._hours_dirty = False
            return writes

    def flush(self, writer=None):
        """Écrit tout ce qui est en mémoire, sans attendre le prochain délai."""
        self.save(force_hours=True, force=True, writer=writer)

    def _hours_docs(self):
        _prune(self.hours)
        _prune(self.ip_hours)
        return [
            (
                self.hours_path,
                {
                    "version": contract.VERSION,
                    "kind": "app-hours",
                    "days": {
                        day: {
                            str(hour): {
                                name: {"rx": value[0], "tx": value[1]}
                                for name, value in apps.items()
                            }
                            for hour, apps in sorted(hours.items())
                        }
                        for day, hours in sorted(self.hours.items())
                    },
                },
                True,
            ),
            (
                self.ips_path,
                {
                    "version": contract.VERSION,
                    "kind": "ip-hours",
                    "days": {
                        day: {
                            str(hour): {
                                address: {"rx": value[0], "tx": value[1]}
                                for address, value in ips.items()
                            }
                            for hour, ips in sorted(hours.items())
                        }
                        for day, hours in sorted(self.ip_hours.items())
                    },
                },
                True,
            ),
        ]

    def _roll(self):
        today = local_parts(self._clock())[0]
        if today == self.day:
            return
        apps = {name: {"rx": value[0], "tx": value[1]} for name, value in self.totals.items()}
        self._archive(self.day, apps)
        self.day = today
        self.totals = {}
        self.start = None
        self.since = ""
        self._totals_dirty = True
        self._hours_dirty = True

    def _archive(self, day, apps):
        if not day or not apps:
            return
        try:
            doc = contract.read_json(DAYS_FILE)
        except contract.ContractError:
            doc = {"version": 1, "days": {}}
        days = doc.setdefault("days", {})
        # Remplace l'entrée du jour au lieu de l'additionner : `_roll` et `_load`
        # passent toujours les totaux complets d'une journée, donc un réarchivage
        # (redémarrage juste après minuit, horloge locale qui recule) ne doit pas
        # compter deux fois. Même invariant que `AndroidCollector.archiveDay`.
        target = {}
        for name, value in apps.items():
            rx, tx = _int_pair(value)
            if rx + tx:
                target[name] = {"rx": rx, "tx": tx}
        if target:
            days[day] = target
        _prune(days)
        contract.atomic_write(DAYS_FILE, doc)


def vnstat_day(today=None):
    """Octets du jour `today` (local), toutes interfaces, selon vnstat.

    vnstat n'écrit l'entrée du jour qu'à sa première mise à jour : la dernière
    entrée de `traffic.day` peut encore être celle d'hier. Seule l'entrée datée
    du jour courant compte ; une journée sans entrée vaut zéro. None si vnstat
    est indisponible.
    """
    import json
    import subprocess

    try:
        result = subprocess.run(
            ["vnstat", "--json", "d"],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
        data = json.loads(result.stdout)
    except (OSError, subprocess.SubprocessError, ValueError):
        return None
    try:
        year, month, day = (int(part) for part in (today or _today()).split("-"))
    except (AttributeError, ValueError):
        return None
    rx = tx = 0
    for interface in data.get("interfaces", []):
        for entry in interface.get("traffic", {}).get("day", []):
            date = entry.get("date") or {}
            try:
                stamp = (int(date.get("year")), int(date.get("month")), int(date.get("day")))
            except (AttributeError, TypeError, ValueError):
                continue
            if stamp != (year, month, day):
                continue
            rx += int(entry.get("rx", 0))
            tx += int(entry.get("tx", 0))
    return rx, tx


__all__ = [
    "Store",
    "vnstat_day",
    "TOTALS_FILE",
    "DAYS_FILE",
    "HOURS_FILE",
    "IP_HOURS_FILE",
    "local_parts",
]
