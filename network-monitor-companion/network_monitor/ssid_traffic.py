"""Trafic par Wi-Fi (SSID) : accumulation des octets mesurés et état partagé.

Le démon additionne les octets réellement mesurés sur l'interface Wi-Fi et les
attribue au SSID observé. Le trafic d'une interface cellulaire va dans
« Données mobiles », celui des autres interfaces dans « Hors Wi-Fi » et celui
d'une interface Wi-Fi sans SSID lisible dans « SSID masqué ». L'historique
vnstat n'est jamais réattribué à un SSID.

`ssid.json` (contrat version 1, `kind: "ssid-traffic"`) contient la connexion
en cours, l'archive par jour (30 jours) et les totaux prêts pour l'interface.
"""

import argparse
import json
import sys
import time
from datetime import date, datetime, timedelta
from pathlib import Path

from . import config as cfg
from . import contract
from .util import now_iso

SSID_KIND = "ssid-traffic"
HORS_WIFI = "Hors Wi-Fi"
SSID_MASQUE = "SSID masqué"
DONNEES_MOBILES = "Données mobiles"
# Préfixes des interfaces cellulaires, alignés sur `NetworkUtil.mobilePrefixes`
# côté Android (même liste, même ordre) : modem intégré, USB, PPP.
MOBILE_PREFIXES = ("wwan", "rmnet", "pdp", "ppp", "ccmni", "seth")
KEEP_DAYS = 30
SSID_SAVE_SECONDS = 30.0
PERIODS = (
    ("day", 1, "aujourd'hui"),
    ("week", 7, "7 derniers jours"),
    ("month", 30, "30 derniers jours"),
)


def ssid_path():
    return cfg.STATE_DIR / "ssid.json"


def is_mobile_name(name):
    """Vrai pour une interface cellulaire (wwan0, rmnet0, ppp0, modem USB…)."""
    return str(name or "").lower().startswith(MOBILE_PREFIXES)


def label_for(name, ssid="", ssid_interface="", wireless=()):
    """Libellé réseau : SSID, « Données mobiles », « SSID masqué » ou « Hors Wi-Fi »."""
    if ssid and name == ssid_interface:
        return ssid
    if is_mobile_name(name):
        return DONNEES_MOBILES
    if name in set(wireless or ()):
        return SSID_MASQUE
    return HORS_WIFI


def empty_current():
    return {"ssid": "", "interface": "", "since": "", "rx": 0, "tx": 0}


def _int(value):
    try:
        return max(int(float(value)), 0)
    except (TypeError, ValueError):
        return 0


def clean_days(raw):
    """Archive par jour nettoyée ; ignore les entrées mal formées."""
    days = {}
    if not isinstance(raw, dict):
        return days
    for day, buckets in raw.items():
        if not isinstance(day, str) or not isinstance(buckets, dict):
            continue
        entries = {}
        for name, value in buckets.items():
            if not isinstance(name, str) or not isinstance(value, dict):
                continue
            entries[name] = {"rx": _int(value.get("rx", 0)), "tx": _int(value.get("tx", 0))}
        if entries:
            days[day] = entries
    return days


def _clean_current(raw):
    current = raw if isinstance(raw, dict) else {}
    return {
        "ssid": str(current.get("ssid") or ""),
        "interface": str(current.get("interface") or ""),
        "since": str(current.get("since") or ""),
        "rx": _int(current.get("rx", 0)),
        "tx": _int(current.get("tx", 0)),
    }


def load_state(path=None):
    """Charge l'état existant (jours et connexion en cours), sinon vide."""
    try:
        doc = contract.read_json(path or ssid_path(), SSID_KIND)
    except contract.ContractError:
        return {"days": {}, "current": empty_current()}
    return {"days": clean_days(doc.get("days")), "current": _clean_current(doc.get("current"))}


def summarize(days, today=None):
    """Totaux par SSID pour aujourd'hui, 7 jours et 30 jours, triés par usage."""
    today = today or date.today()
    periods = {}
    for key, span, label in PERIODS:
        start = (today - timedelta(days=span - 1)).isoformat()
        end = today.isoformat()
        merged = {}
        for day, buckets in days.items():
            if start <= day <= end:
                for name, value in buckets.items():
                    slot = merged.setdefault(name, {"rx": 0, "tx": 0})
                    slot["rx"] += value["rx"]
                    slot["tx"] += value["tx"]
        ssids = [
            {"name": name, "rx": value["rx"], "tx": value["tx"]}
            for name, value in merged.items()
        ]
        ssids.sort(key=lambda item: (-(item["rx"] + item["tx"]), item["name"]))
        periods[key] = {
            "label": label,
            "start": start,
            "end": end,
            "rx": sum(item["rx"] for item in ssids),
            "tx": sum(item["tx"] for item in ssids),
            "ssids": ssids,
        }
    return periods


def build_doc(days, current=None, today=None):
    """Document `ssid.json` complet."""
    return {
        "version": contract.VERSION,
        "kind": SSID_KIND,
        "ts": now_iso(),
        "current": current or empty_current(),
        "days": days,
        "periods": summarize(days, today=today),
    }


class SsidTracker:
    """Accumule les octets mesurés par SSID et écrit `ssid.json` par période."""

    def __init__(self, path=None, save_seconds=SSID_SAVE_SECONDS):
        self.path = Path(path or ssid_path())
        self.save_seconds = save_seconds
        self.days = {}
        self.current = empty_current()
        self._saved_at = None
        self._loaded = False

    def _ensure(self):
        if not self._loaded:
            state = load_state(self.path)
            self.days = state["days"]
            self.current = state["current"]
            self._loaded = True

    def record(
        self,
        rates,
        elapsed,
        ssid="",
        ssid_interface="",
        wireless=(),
        moment=None,
        force=False,
        exclude_interfaces=(),
    ):
        """Ajoute une fenêtre mesurée et renvoie le document écrit, ou None."""
        self._ensure()
        moment = time.time() if moment is None else moment
        today = datetime.fromtimestamp(moment).date()
        day_key = today.isoformat()
        changed = False

        # Connexion en cours : un changement de SSID ou d'interface repart à zéro.
        if ssid:
            if self.current.get("ssid") != ssid or self.current.get("interface") != ssid_interface:
                self.current = {
                    "ssid": str(ssid),
                    "interface": str(ssid_interface or ""),
                    "since": now_iso(),
                    "rx": 0,
                    "tx": 0,
                }
                changed = True
        elif self.current.get("ssid"):
            self.current = empty_current()
            changed = True

        wireless_set = set(wireless or ())
        excluded = set(exclude_interfaces or ())
        if elapsed and elapsed > 0 and isinstance(rates, dict):
            buckets = self.days.setdefault(day_key, {})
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
                changed = True
                label = label_for(
                    name, ssid=ssid, ssid_interface=ssid_interface, wireless=wireless_set
                )
                bucket = buckets.setdefault(label, {"rx": 0, "tx": 0})
                bucket["rx"] += rx
                bucket["tx"] += tx
                if ssid and label == ssid:
                    self.current["rx"] += rx
                    self.current["tx"] += tx

        cutoff = (today - timedelta(days=KEEP_DAYS - 1)).isoformat()
        for day in [day for day in self.days if day < cutoff]:
            del self.days[day]
            changed = True

        now = time.monotonic()
        due = self._saved_at is None or now - self._saved_at >= self.save_seconds
        if force or ((changed or not self.path.exists()) and due):
            return self.flush(today=today)
        return None

    def flush(self, today=None):
        doc = build_doc(self.days, dict(self.current), today=today)
        contract.atomic_write(self.path, doc)
        self._saved_at = time.monotonic()
        return doc


def read_state(path=None, today=None):
    """État lu depuis le fichier, avec période recalculée pour aujourd'hui."""
    try:
        doc = contract.read_json(path or ssid_path(), SSID_KIND)
    except contract.ContractError as error:
        return {"ok": False, "error": str(error), "doc": build_doc({}, None, today=today)}
    days = clean_days(doc.get("days"))
    current = _clean_current(doc.get("current"))
    return {"ok": True, "error": "", "doc": build_doc(days, current, today=today)}


def main(argv=None):
    parser = argparse.ArgumentParser(prog="network-monitor-companion ssid", description="Trafic par Wi-Fi")
    parser.add_argument("--state", action="store_true", help="état courant")
    parser.parse_args(argv)
    result = read_state()
    json.dump(result, sys.stdout, ensure_ascii=False)
    sys.stdout.write("\n")
    return 0 if result.get("ok") else 1


if __name__ == "__main__":
    raise SystemExit(main())
