"""Partage Wi-Fi (point d'accès) : détection et volume du jour.

Le trafic des appareils connectés au point d'accès de la machine est mesuré
sur les interfaces en mode AP (par exemple `ap0`, `uap0`, `swlan0`). Il est
purement informatif : il n'entre ni dans le quota de données, ni dans le
trafic par application ou par SSID de la machine.

`sharing.json` (contrat version 1, `kind: "wifi-sharing"`) contient l'état
courant, le volume du jour et l'archive par jour (90 jours). La détection est
au mieux : `iw dev` (type AP) d'abord, puis les noms d'interface connus si
`iw` est indisponible. Aucun privilège n'est demandé.
"""

import re
import subprocess
import time
from datetime import date, timedelta
from pathlib import Path

from . import config as cfg
from . import contract
from .util import now_iso

KIND = "wifi-sharing"
SHARE_SAVE_SECONDS = 30.0
DETECT_SECONDS = 30.0
KEEP_DAYS = 90
AP_PREFIXES = ("ap", "softap", "swlan", "uap", "wifi_ap")
DAY_KEY = re.compile(r"^\d{4}-\d{2}-\d{2}$")


def sharing_path():
    return cfg.STATE_DIR / "sharing.json"


def _iw_ap_interfaces():
    """Interfaces en mode AP d'après `iw dev`, ou None si `iw` est inutilisable."""
    try:
        result = subprocess.run(
            ["iw", "dev"],
            capture_output=True,
            text=True,
            timeout=3,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    if result.returncode != 0:
        return None
    found = []
    current = ""
    for line in result.stdout.splitlines():
        text = line.strip()
        if text.startswith("Interface "):
            current = text.split(None, 1)[1].strip()
        elif text.startswith("type ") and current:
            kind = text.split(None, 1)[1].strip().lower()
            if kind == "ap":
                found.append(current)
    return sorted(set(found))


def _sysfs_ap_interfaces():
    """Interfaces à préfixe AP dans `/sys/class/net`, ou None si illisible."""
    base = Path("/sys/class/net")
    try:
        names = [
            entry.name
            for entry in base.iterdir()
            if entry.name.lower().startswith(AP_PREFIXES)
        ]
    except OSError:
        return None
    return sorted(set(names))


def detect_interfaces_with_error():
    """Interfaces de partage Wi-Fi actives et erreur éventuelle de détection.

    `iw dev` d'abord ; s'il est indisponible ou ne voit aucun AP, repli sur
    `/sys/class/net`. Une erreur n'est renvoyée que si aucune source n'a pu
    être consultée (les deux indisponibles), pour distinguer « pas de partage »
    de « détection impossible ».
    """
    detected = _iw_ap_interfaces()
    if detected:
        return detected, ""
    fallback = _sysfs_ap_interfaces()
    if fallback:
        return fallback, ""
    if detected is None and fallback is None:
        return [], "détection du partage indisponible"
    return [], ""


def detect_interfaces():
    """Interfaces de partage Wi-Fi actives (au mieux, sans privilège)."""
    return detect_interfaces_with_error()[0]


def _int(value):
    if isinstance(value, bool):
        return 0
    try:
        return max(int(float(value)), 0)
    except (TypeError, ValueError):
        return 0


def clean_days(raw):
    """Archive par jour nettoyée ; ignore les clés et valeurs mal formées."""
    days = {}
    if not isinstance(raw, dict):
        return days
    for day, value in raw.items():
        if not isinstance(day, str) or not DAY_KEY.match(day):
            continue
        if not isinstance(value, dict):
            continue
        rx = _int(value.get("rx", 0))
        tx = _int(value.get("tx", 0))
        if rx + tx > 0:
            days[day] = {"rx": rx, "tx": tx}
    return dict(sorted(days.items()))


def clean_interfaces(raw):
    if not isinstance(raw, list):
        return []
    names = []
    for item in raw:
        if isinstance(item, str) and item.strip() and item.strip() not in names:
            names.append(item.strip())
    return sorted(names)


def prune_days(days, today=None):
    today = today or date.today()
    cutoff = (today - timedelta(days=KEEP_DAYS - 1)).isoformat()
    for day in [day for day in days if day < cutoff]:
        del days[day]


def load_state(path=None):
    """Charge l'état existant (jours et interfaces connues), sinon vide."""
    try:
        doc = contract.read_json(path or sharing_path(), KIND)
    except contract.ContractError:
        return {"days": {}, "known": []}
    known = clean_interfaces(doc.get("known_interfaces"))
    return {"days": clean_days(doc.get("days")), "known": known}


def build_doc(days, active_interfaces=(), known_interfaces=(), today=None, error=""):
    """Document `sharing.json` complet pour aujourd'hui."""
    today = today or date.today()
    day_key = today.isoformat() if isinstance(today, date) else str(today)
    active = clean_interfaces(list(active_interfaces or ()))
    known = sorted(set(clean_interfaces(list(known_interfaces or ()))) | set(active))
    entry = days.get(day_key) or {"rx": 0, "tx": 0}
    rx = _int(entry.get("rx", 0))
    tx = _int(entry.get("tx", 0))
    copied = {day: {"rx": _int(value.get("rx", 0)), "tx": _int(value.get("tx", 0))}
              for day, value in days.items()}
    return {
        "version": contract.VERSION,
        "kind": KIND,
        "ts": now_iso(),
        "active": bool(active),
        "interface": active[0] if active else "",
        "interfaces": active,
        "known_interfaces": known,
        "today": day_key,
        "today_rx": rx,
        "today_tx": tx,
        "today_total": rx + tx,
        "days": copied,
        "error": error,
    }


def known_interfaces(path=None):
    """Interfaces de partage déjà vues (traçabilité et affichage seulement)."""
    return load_state(path)["known"]


def active_interfaces(path=None):
    """Interfaces de partage actives, seules exclues du quota et des agrégats."""
    try:
        doc = contract.read_json(path or sharing_path(), KIND)
    except contract.ContractError:
        return []
    return clean_interfaces(doc.get("interfaces"))


def read_doc(path=None, today=None):
    state = load_state(path)
    prune_days(state["days"], today=today or date.today())
    return build_doc(state["days"], (), state["known"], today=today or date.today())


class SharingTracker:
    """Accumule les octets du partage Wi-Fi et écrit `sharing.json` par période."""

    def __init__(
        self,
        path=None,
        save_seconds=SHARE_SAVE_SECONDS,
        detect_seconds=DETECT_SECONDS,
        detect=None,
        writer=None,
    ):
        self.path = Path(path or sharing_path())
        self.save_seconds = save_seconds
        self.detect_seconds = detect_seconds
        self.detect = detect or detect_interfaces_with_error
        self._writer = writer
        self.days = {}
        self.known = []
        self.active = []
        self.error = ""
        self._loaded = False
        self._detected_at = None
        self._saved_at = None
        self._day_key = None
        self._dirty = False

    def _ensure(self):
        if self._loaded:
            return
        state = load_state(self.path)
        self.days = state["days"]
        self.known = state["known"]
        self._loaded = True

    def _refresh_detect(self, now):
        if self._detected_at is not None and now - self._detected_at < self.detect_seconds:
            return
        try:
            raw = self.detect()
            if isinstance(raw, tuple) and len(raw) == 2:
                detected, error = raw
            else:
                detected, error = raw, ""
            detected = clean_interfaces(list(detected or ()))
            error = str(error or "").strip()
        except Exception:
            detected = []
            error = "détection du partage indisponible"
        self._detected_at = now
        if error != self.error:
            self.error = error
            self._dirty = True
        if detected != self.active:
            self.active = detected
            self._dirty = True
        merged = sorted(set(self.known) | set(detected))
        if merged != self.known:
            self.known = merged
            self._dirty = True

    def exclude_interfaces(self):
        """Interfaces AP actives : seules à ne pas compter pour la machine."""
        self._ensure()
        self._refresh_detect(time.monotonic())
        return tuple(self.active)

    def today_total(self, today=None):
        self._ensure()
        today = today or date.today()
        day_key = today.isoformat() if isinstance(today, date) else str(today)
        entry = self.days.get(day_key) or {}
        return _int(entry.get("rx", 0)) + _int(entry.get("tx", 0))

    def record(self, rates, elapsed=0.0, moment=None, force=False):
        """Ajoute une fenêtre mesurée et renvoie le document écrit, ou None."""
        self._ensure()
        moment = time.time() if moment is None else moment
        day = date.fromtimestamp(moment)
        day_key = day.isoformat()
        now = time.monotonic()
        self._refresh_detect(now)

        if self._day_key != day_key:
            self._day_key = day_key
            self._dirty = True

        if elapsed and elapsed > 0 and isinstance(rates, dict):
            for name in self.active:
                pair = rates.get(name)
                if not pair:
                    continue
                try:
                    rx_bps, tx_bps = float(pair[0]), float(pair[1])
                except (TypeError, ValueError, IndexError):
                    continue
                rx = int(round(max(rx_bps, 0.0) * elapsed))
                tx = int(round(max(tx_bps, 0.0) * elapsed))
                if rx + tx == 0:
                    continue
                bucket = self.days.setdefault(day_key, {"rx": 0, "tx": 0})
                bucket["rx"] += rx
                bucket["tx"] += tx
                self._dirty = True

        before = len(self.days)
        prune_days(self.days, today=day)
        if len(self.days) != before:
            self._dirty = True

        due = self._saved_at is None or now - self._saved_at >= self.save_seconds
        if force or ((self._dirty or not self.path.exists()) and due):
            return self.flush(today=day)
        return None

    def flush(self, today=None):
        self._ensure()
        today = today or date.today()
        day_key = today.isoformat() if isinstance(today, date) else str(today)
        doc = build_doc(self.days, self.active, self.known, today=day_key, error=self.error)
        self._saved_at = time.monotonic()
        self._dirty = False
        if self._writer is None:
            contract.atomic_write(self.path, doc)
        else:
            path = self.path
            self._writer.submit(lambda: contract.atomic_write(path, doc))
        return doc
