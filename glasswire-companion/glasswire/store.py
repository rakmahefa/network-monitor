"""Totaux par application : le démon d'alertes est le seul collecteur.

Ce module tient le compte du jour, l'écrit dans `app-totals.json` et archive
le jour écoulé dans `app-days.json` (30 jours). L'interface Rust ne fait que
lire ces deux fichiers.
"""

import json
import subprocess
import time
from datetime import date
from pathlib import Path

from . import config as cfg

TOTALS_FILE = cfg.STATE_DIR / "app-totals.json"
DAYS_FILE = cfg.STATE_DIR / "app-days.json"
KEEP_DAYS = 30


def _today():
    return date.today().isoformat()


def _clock():
    return time.strftime("%H:%M")


def _write(path, doc):
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp = path.with_suffix(".tmp")
        tmp.write_text(json.dumps(doc, ensure_ascii=False), encoding="utf-8")
        tmp.replace(path)
    except OSError:
        pass


def vnstat_day():
    """Octets du jour, toutes interfaces, selon vnstat. None si indisponible."""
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
    rx = tx = 0
    for interface in data.get("interfaces", []):
        days = interface.get("traffic", {}).get("day", [])
        if not days:
            continue
        rx += int(days[-1].get("rx", 0))
        tx += int(days[-1].get("tx", 0))
    return rx, tx


class Store:
    """Totaux par application du jour, avec la base vnstat du premier relevé."""

    def __init__(self):
        self.day = _today()
        self.totals = {}
        self.since = ""
        self.start = None
        self._load()

    def _load(self):
        try:
            data = json.loads(TOTALS_FILE.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return
        if data.get("day") != self.day:
            self._archive(data.get("day"), data.get("apps") or {})
            return
        for name, value in (data.get("apps") or {}).items():
            rx = int(value.get("rx", 0))
            tx = int(value.get("tx", 0))
            if rx + tx:
                self.totals[name] = [rx, tx]
        if "start_rx" in data and "start_tx" in data:
            self.start = (int(data["start_rx"]), int(data["start_tx"]))
            self.since = data.get("since", "")

    def add(self, name, rx, tx):
        self._roll()
        slot = self.totals.setdefault(name, [0, 0])
        slot[0] += rx
        slot[1] += tx

    def save(self):
        self._roll()
        if self.start is None:
            self.start = vnstat_day() or (0, 0)
            self.since = _clock()
        apps = {name: {"rx": value[0], "tx": value[1]} for name, value in self.totals.items()}
        _write(
            TOTALS_FILE,
            {
                "version": 2,
                "day": self.day,
                "since": self.since,
                "start_rx": self.start[0],
                "start_tx": self.start[1],
                "apps": apps,
            },
        )

    def _roll(self):
        today = _today()
        if today == self.day:
            return
        apps = {name: {"rx": value[0], "tx": value[1]} for name, value in self.totals.items()}
        self._archive(self.day, apps)
        self.day = today
        self.totals = {}
        self.start = None
        self.since = ""

    def _archive(self, day, apps):
        if not day or not apps:
            return
        try:
            doc = json.loads(DAYS_FILE.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            doc = {"version": 1, "days": {}}
        days = doc.setdefault("days", {})
        target = days.setdefault(day, {})
        for name, value in apps.items():
            slot = target.setdefault(name, {"rx": 0, "tx": 0})
            slot["rx"] += int(value.get("rx", 0))
            slot["tx"] += int(value.get("tx", 0))
        for old in sorted(days)[:-KEEP_DAYS]:
            days.pop(old, None)
        _write(DAYS_FILE, doc)


__all__ = ["Store", "vnstat_day", "TOTALS_FILE", "DAYS_FILE"]
