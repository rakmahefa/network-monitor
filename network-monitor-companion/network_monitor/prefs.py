"""Applis suivies et volume de données : validation, état et calcul vnstat.

`tracking.json` liste les applications connues et celles masquées (exclues).
`quota.json` donne le volume virtuel restant sur la période choisie : le
compagnon calcule la consommation depuis les jours vnstat, l'interface ne fait
que lire et afficher. Les deux commandes sont appelées par l'interface :

    network-monitor-companion tracking --state | --save JSON
    network-monitor-companion quota    --state | --save JSON
"""

import argparse
import calendar
import json
import sys
from datetime import date, datetime, timedelta

from . import config as cfg
from . import contract
from . import lan
from . import sharing
from .util import now_iso

TRACKING_KIND = "tracking"
QUOTA_KIND = "quota"
PERIODS = ("day", "week", "month", "custom")
MIN_BYTES = 1048576
MAX_BYTES = 50 * 1024 ** 4
QUOTA_SAVE_SECONDS = 60.0


class QuotaError(RuntimeError):
    pass


def tracking_path():
    return cfg.STATE_DIR / "tracking.json"


def quota_path():
    return cfg.STATE_DIR / "quota.json"


# --- Applis suivies -------------------------------------------------------

def excluded_set(config):
    tracking = config.get("tracking") or {}
    names = tracking.get("excluded_apps") or []
    return {str(name) for name in names if str(name).strip()}


def _known_names(config):
    known = cfg.load_known_apps() or {}
    names = set(known.keys()) if isinstance(known, dict) else set()
    names |= excluded_set(config)
    return sorted(names, key=str.casefold)


def tracking_doc(config=None):
    """Document `tracking.json` : applis connues et exclues."""
    config = config or cfg.load_config()
    excluded = sorted(excluded_set(config), key=str.casefold)
    known = cfg.load_known_apps() or {}
    apps = []
    for name in _known_names(config):
        first_seen = ""
        if isinstance(known.get(name), dict):
            first_seen = str(known[name].get("first_seen", ""))
        apps.append(
            {
                "name": name,
                "first_seen": first_seen,
                "tracked": name not in excluded,
            }
        )
    return {
        "version": contract.VERSION,
        "kind": TRACKING_KIND,
        "ts": now_iso(),
        "apps": apps,
        "excluded": excluded,
        "total": len(apps),
        "tracked": sum(1 for app in apps if app["tracked"]),
        "hidden": sum(1 for app in apps if not app["tracked"]),
    }


def publish_tracking(config=None, path=None):
    doc = tracking_doc(config)
    contract.atomic_write(path or tracking_path(), doc)
    return doc


def validate_excluded(payload):
    """Liste propre de noms d'applis, ou erreurs lisibles."""
    source = payload.get("excluded_apps", payload) if isinstance(payload, dict) else payload
    if not isinstance(source, list):
        return [], ["excluded_apps doit être une liste"]
    clean = []
    errors = []
    for item in source:
        if not isinstance(item, str) or not item.strip():
            errors.append("excluded_apps contient un nom vide")
            continue
        name = item.strip()
        if name not in clean:
            clean.append(name)
    return clean, errors


def save_tracking(payload):
    clean, errors = validate_excluded(payload)
    if errors:
        return {"ok": False, "errors": errors}
    config = cfg.load_config()
    config.setdefault("tracking", {})["excluded_apps"] = sorted(clean, key=str.casefold)
    try:
        cfg.save_config(config)
        publish_tracking(config)
    except OSError as error:
        return {"ok": False, "errors": [f"écriture impossible : {error}"]}
    return {"ok": True, "errors": [], "doc": tracking_doc(config)}


# --- Volume de données ----------------------------------------------------

def _parse_day(value):
    try:
        return datetime.strptime(str(value), "%Y-%m-%d").date()
    except ValueError:
        return None


def period_bounds(quota, today=None):
    """(début, fin, libellé) de la période du quota, dates locales."""
    today = today or date.today()
    period = str((quota or {}).get("period", "month"))
    if period not in PERIODS:
        period = "month"
    if period == "day":
        return today, today, "aujourd'hui", period
    if period == "week":
        start = today - timedelta(days=today.weekday())
        end = start + timedelta(days=6)
        return start, end, f"semaine jusqu'au {end.strftime('%d/%m/%Y')}", period
    if period == "custom":
        start = _parse_day((quota or {}).get("start"))
        end = _parse_day((quota or {}).get("end"))
        if start is None or end is None or end < start:
            start, end = today, today
        return start, end, f"jusqu'au {end.strftime('%d/%m/%Y')}", period
    start = today.replace(day=1)
    last = calendar.monthrange(today.year, today.month)[1]
    end = today.replace(day=last)
    return start, end, f"mois jusqu'au {end.strftime('%d/%m/%Y')}", "month"


def vnstat_days():
    """Jours vnstat : liste de (interface, date ISO, rx, tx)."""
    import subprocess

    try:
        result = subprocess.run(
            ["vnstat", "--json", "d"],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
    except (OSError, subprocess.SubprocessError) as error:
        raise QuotaError(f"vnstat indisponible : {error}") from error
    if result.returncode != 0:
        raise QuotaError(result.stderr.strip() or f"vnstat a échoué ({result.returncode})")
    try:
        data = json.loads(result.stdout)
    except ValueError as error:
        raise QuotaError("réponse vnstat illisible") from error
    out = []
    for interface in data.get("interfaces", []):
        name = interface.get("name", "?")
        for entry in interface.get("traffic", {}).get("day", []):
            parts = entry.get("date", {})
            try:
                day = date(int(parts.get("year")), int(parts.get("month")), int(parts.get("day")))
            except (TypeError, ValueError):
                continue
            out.append((name, day, int(entry.get("rx", 0)), int(entry.get("tx", 0))))
    return out


def quota_excluded_interfaces(config):
    """Interfaces hors quota : partage Wi-Fi, virtuelles et ignorées.

    Les ponts de conteneurs et les tunnels (`wg*`, `docker0`, `veth*`…)
    recopient des octets déjà comptés sur le lien physique ; `vnstat` les
    additionne interface par interface, donc les exclure évite un facteur 2 à 3
    sur `consumed`. Une interface choisie explicitement dans les réglages reste
    comptée : le choix de l'utilisateur prime sur `ignore_interfaces`.
    """
    quota = config.get("quota") or {}
    excluded = set(sharing.active_interfaces())
    if not str(quota.get("interface") or "").strip():
        excluded |= set(lan.virtual_interfaces())
        alerts = config.get("alerts") or {}
        excluded |= {
            str(name) for name in (alerts.get("ignore_interfaces") or []) if str(name).strip()
        }
    return excluded


def traffic_excluded_interfaces(config):
    """Interfaces écartées des totaux de trafic (Aperçu, Historique).

    Le quota et `traffic.json` excluent déjà les virtuelles, le partage Wi-Fi
    et `alerts.ignore_interfaces` ; l'interface Rust additionne sinon toutes
    les interfaces de vnstat et compte deux fois VPN et conteneurs. La liste est
    publiée dans `quota.json` (`excluded_interfaces`) pour que l'Aperçu
    applique le même périmètre. Contrairement au quota, un `quota.interface`
    choisi explicitement ne réduit pas cette liste : c'est un réglage de
    volume, pas de périmètre d'affichage.
    """
    excluded = set(lan.virtual_interfaces()) | set(sharing.active_interfaces())
    alerts = config.get("alerts") or {}
    excluded |= {
        str(name) for name in (alerts.get("ignore_interfaces") or []) if str(name).strip()
    }
    return excluded


def compute_quota(quota, today=None, days=None, exclude_interfaces=(), excluded_interfaces=()):
    """Document `quota.json` : consommé et restant sur la période choisie.

    Les interfaces de partage Wi-Fi (`sharing.json`), virtuelles et ignorées
    sont exclues du total (voir `quota_excluded_interfaces`). Une interface
    choisie explicitement (`quota.interface`) est comptée telle quelle, même si
    elle figure dans `exclude_interfaces`.
    """
    quota = quota or {}
    today = today or date.today()
    start, end, label, period = period_bounds(quota, today)
    bytes_limit = max(int(quota.get("bytes") or 0), 0)
    enabled = bool(quota.get("enabled", False))
    interface = str(quota.get("interface") or "")
    error = ""
    consumed = 0
    if enabled:
        try:
            entries = vnstat_days() if days is None else days
        except QuotaError as exc:
            entries = []
            error = str(exc)
        excluded = set(exclude_interfaces or ())
        for name, day, rx, tx in entries:
            if interface:
                if name != interface:
                    continue
            elif name in excluded:
                continue
            if start <= day <= end:
                consumed += rx + tx
    days_total = max((end - start).days + 1, 1)
    days_left = max((end - today).days + 1, 0) if end >= today else 0
    remaining = max(bytes_limit - consumed, 0)
    over = max(consumed - bytes_limit, 0)
    allowance = remaining // max(days_left, 1) if enabled and days_left > 0 else 0
    return {
        "version": contract.VERSION,
        "kind": QUOTA_KIND,
        "ts": now_iso(),
        "enabled": enabled,
        "bytes": bytes_limit,
        "consumed": consumed,
        "remaining": remaining,
        "over": over,
        "period": period,
        "start": start.isoformat(),
        "end": end.isoformat(),
        "label": label,
        "days_total": days_total,
        "days_left": days_left,
        "daily_allowance": allowance,
        "interface": interface,
        "error": error,
        "excluded_interfaces": sorted(str(name) for name in excluded_interfaces),
    }


def publish_quota(config=None, path=None, today=None):
    config = config or cfg.load_config()
    doc = compute_quota(
        config.get("quota"), today=today,
        exclude_interfaces=quota_excluded_interfaces(config),
        excluded_interfaces=traffic_excluded_interfaces(config),
    )
    try:
        contract.atomic_write(path or quota_path(), doc)
    except OSError:
        pass
    return doc


def validate_quota(payload):
    """Réglages du quota normalisés, ou liste d'erreurs lisibles."""
    source = payload.get("quota", payload) if isinstance(payload, dict) else {}
    errors = []
    clean = {}
    if "enabled" not in source:
        errors.append("enabled manquant")
    else:
        clean["enabled"] = bool(source["enabled"])
    try:
        limit = int(float(source.get("bytes", 0)))
    except (TypeError, ValueError):
        limit = -1
    if limit < MIN_BYTES or limit > MAX_BYTES:
        errors.append(f"bytes hors bornes ({MIN_BYTES} à {MAX_BYTES})")
    else:
        clean["bytes"] = limit
    period = str(source.get("period", "month"))
    if period not in PERIODS:
        errors.append(f"period inconnu ({', '.join(PERIODS)})")
    else:
        clean["period"] = period
    start = str(source.get("start") or "")
    end = str(source.get("end") or "")
    if period == "custom":
        start_day = _parse_day(start)
        end_day = _parse_day(end)
        if start_day is None:
            errors.append("start doit être une date AAAA-MM-JJ")
        if end_day is None:
            errors.append("end doit être une date AAAA-MM-JJ")
        if start_day and end_day and end_day < start_day:
            errors.append("end doit être après start")
    elif period in PERIODS:
        start = ""
        end = ""
    clean["start"] = start
    clean["end"] = end
    interface = source.get("interface") or ""
    if not isinstance(interface, str):
        errors.append("interface doit être un nom")
    else:
        clean["interface"] = interface.strip()
    return clean, errors


def save_quota(payload):
    clean, errors = validate_quota(payload)
    if errors:
        return {"ok": False, "errors": errors}
    config = cfg.load_config()
    config["quota"] = clean
    try:
        cfg.save_config(config)
    except OSError as error:
        return {"ok": False, "errors": [f"écriture impossible : {error}"]}
    doc = publish_quota(config)
    return {"ok": True, "errors": [], "quota": doc}


def read_tracking_state():
    config = cfg.load_config()
    return {"ok": True, "doc": tracking_doc(config)}


def read_quota_state():
    config = cfg.load_config()
    quota = config.get("quota") or {}
    start, end, label, period = period_bounds(quota)
    interfaces = sorted({name for name, _day, _rx, _tx in _safe_days()})
    doc = compute_quota(
        quota,
        exclude_interfaces=quota_excluded_interfaces(config),
        excluded_interfaces=traffic_excluded_interfaces(config),
    )
    return {
        "ok": True,
        "quota": doc,
        "settings": quota,
        "period": period,
        "label": label,
        "start": start.isoformat(),
        "end": end.isoformat(),
        "interfaces": interfaces,
    }


def _safe_days():
    try:
        return vnstat_days()
    except QuotaError:
        return []


def main(command, argv=None):
    label = "tracking" if command == "tracking" else "quota"
    parser = argparse.ArgumentParser(prog=f"network-monitor-companion {label}")
    parser.add_argument("--state", action="store_true", help="état courant")
    parser.add_argument("--save", metavar="JSON", help="valide et applique ces réglages")
    args = parser.parse_args(argv)

    if args.save:
        try:
            payload = json.loads(args.save)
        except ValueError as error:
            result = {"ok": False, "errors": [f"JSON invalide : {error}"]}
        else:
            result = save_tracking(payload) if command == "tracking" else save_quota(payload)
    elif command == "tracking":
        result = read_tracking_state()
    else:
        result = read_quota_state()
    json.dump(result, sys.stdout, ensure_ascii=False)
    sys.stdout.write("\n")
    return 0 if result.get("ok", True) else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1] if len(sys.argv) > 1 else "quota", sys.argv[2:]))
