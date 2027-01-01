"""Actions ponctuelles de la page Alertes de Network Monitor.

L'interface ne lance ni `systemctl` ni `notify-send` elle-même : elle appelle
`network-monitor-companion alerts ...` dans un fil séparé. Ce module valide les
réglages, écrit la configuration de façon atomique, puis rend un compte rendu
JSON (succès, erreurs et sortie des commandes).
"""

import argparse
import json
import subprocess
import sys

from . import config as cfg
from . import contract, notifications
from .util import fmt_bytes

SERVICE = "network-monitor-alertd.service"

LIMITS = {
    "spike_mb_per_s": (0.1, 1000.0),
    "spike_samples": (1, 30),
    "cooldown_s": (60, 86400),
    "min_app_bytes": (1, 10485760),
}


def _run(command, timeout=8):
    """Commande bornée ; ne lève pas, rend (code, stdout, stderr)."""
    try:
        result = subprocess.run(
            command, capture_output=True, text=True, timeout=timeout, check=False
        )
        return result.returncode, result.stdout.strip(), result.stderr.strip()
    except (OSError, subprocess.SubprocessError) as error:
        return 1, "", str(error)


def service_state():
    """État du service, sans privilèges, avec les erreurs visibles."""
    active_code, active, active_err = _run(["systemctl", "--user", "is-active", SERVICE], 5)
    enabled_code, enabled, enabled_err = _run(["systemctl", "--user", "is-enabled", SERVICE], 5)
    errors = [text for text in (active_err, enabled_err) if text]
    return {
        "active": active or "inconnu",
        "enabled": enabled or "inconnu",
        "ok": active_code == 0,
        "error": " · ".join(errors),
    }


def read_state(limit=80):
    """Réglages courants, état du service et événements récents."""
    alerts = cfg.load_config()["alerts"]
    return {
        "alerts": {
            "enabled": bool(alerts.get("enabled", True)),
            "spike_mb_per_s": float(alerts.get("spike_mb_per_s", 3.0)),
            "spike_samples": int(alerts.get("spike_samples", 2)),
            "cooldown_s": int(float(alerts.get("cooldown_s", 300))),
            "notify_new_apps": bool(alerts.get("notify_new_apps", True)),
            "quota_reminder": bool(alerts.get("quota_reminder", True)),
            "summary_notification": bool(alerts.get("summary_notification", True)),
            "continuous": bool(alerts.get("continuous", False)),
            "min_app_bytes": int(alerts.get("min_app_bytes", 4096)),
        },
        "service": service_state(),
        "events": _format_events(cfg.read_events(limit)),
    }


def _spike_attribution(event):
    app = str(event.get("app") or "").strip()
    attribution = str(event.get("attribution") or "").strip()
    try:
        pid = int(event.get("pid") or 0)
    except (TypeError, ValueError):
        pid = 0
    if app:
        if attribution == "foreground":
            return f"Application au premier plan : {app} (indicatif)"
        if pid > 0:
            return f"Principal contributeur : {app} (PID {pid})"
        return f"Application : {app}"
    if attribution == "unknown":
        return "Attribution : non attribuée"
    return ""


def _format_events(events):
    out = []
    for event in events:
        kind = event.get("type", "?")
        if kind == "spike":
            detail = (
                f"Pic à ↓ {fmt_bytes(event.get('down_bps', 0))}/s"
                f" · ↑ {fmt_bytes(event.get('up_bps', 0))}/s"
                f" (seuil {event.get('threshold_mb_s', '?')} Mo/s)"
            )
            attribution = _spike_attribution(event)
            if attribution:
                detail = f"{detail} · {attribution}"
            label = "Pic de trafic"
        elif kind in ("quota_warning", "quota_exceeded", "quota_reminder"):
            percent = event.get("percent", "?")
            consumed = fmt_bytes(event.get("consumed", 0))
            limit = fmt_bytes(event.get("bytes", 0))
            over = int(event.get("over") or 0)
            if kind == "quota_warning":
                label = "Quota presque atteint"
                detail = f"{percent} % · {consumed} sur {limit}"
            elif kind == "quota_exceeded":
                label = "Quota dépassé"
                suffix = f"dépassement {fmt_bytes(over)}" if over > 0 else "plafond atteint"
                detail = f"{percent} % · {consumed} sur {limit} · {suffix}"
            else:
                label = "Rappel de quota"
                suffix = f"dépassement {fmt_bytes(over)}" if over > 0 else "plafond atteint"
                detail = f"{percent} % · {consumed} sur {limit} · {suffix}"
        else:
            detail = f"{event.get('app', '?')} · {fmt_bytes(event.get('bytes', 0))} en 2 s"
            label = "Nouvelle application"
        out.append(
            {
                "ts": event.get("ts", ""),
                "type": kind,
                "label": label,
                "detail": detail,
            }
        )
    return out


def validate(payload):
    """Réglages complets et bornés, ou liste d'erreurs lisibles."""
    errors = []
    clean = {}
    source = payload.get("alerts", payload) if isinstance(payload, dict) else {}
    for key, (low, high) in LIMITS.items():
        if key not in source:
            errors.append(f"{key} manquant")
            continue
        try:
            value = float(source[key])
        except (TypeError, ValueError):
            errors.append(f"{key} n'est pas un nombre")
            continue
        if key != "spike_mb_per_s":
            value = int(value)
        if not low <= value <= high:
            errors.append(f"{key} hors bornes ({low} à {high})")
            continue
        clean[key] = round(value, 2) if key == "spike_mb_per_s" else value
    for key in (
        "enabled",
        "notify_new_apps",
        "quota_reminder",
        "summary_notification",
        "continuous",
    ):
        if key not in source:
            if key in ("quota_reminder", "summary_notification"):
                clean[key] = True
            elif key == "continuous":
                clean[key] = False
            else:
                errors.append(f"{key} manquant")
        else:
            clean[key] = bool(source[key])
    return clean, errors


def save_settings(payload):
    """Valide, écrit la configuration d'un bloc, puis redémarre le service."""
    clean, errors = validate(payload)
    if errors:
        return {"ok": False, "errors": errors, "service": service_state()}

    config = cfg.load_config()
    before = dict(config["alerts"])
    config["alerts"].update(clean)
    try:
        cfg.save_config(config)
    except OSError as error:
        return {"ok": False, "errors": [f"écriture impossible : {error}"], "service": service_state()}

    code, _out, err = _run(["systemctl", "--user", "restart", SERVICE], 20)
    state = service_state()
    if code != 0:
        return {
            "ok": False,
            "errors": [f"redémarrage impossible : {err or 'systemctl a échoué'}"],
            "saved": clean,
            "previous": before,
            "service": state,
        }
    return {"ok": True, "errors": [], "saved": clean, "service": state}


def test_notification():
    """Envoie une notification de test ; l'échec est renvoyé tel quel."""
    if not notifications.available():
        return {"ok": False, "error": notifications.missing_reason()}
    code, _out, err = _run(
        notifications.base_argv() + ["Network Monitor", "Les notifications fonctionnent."],
        8,
    )
    if code != 0:
        return {"ok": False, "error": err or f"notify-send a échoué ({code})"}
    return {"ok": True, "error": ""}


def clear_events():
    """Vide le journal en remplaçant le fichier d'un seul geste."""
    try:
        contract.atomic_write_text(cfg.EVENTS_FILE, "")
    except OSError as error:
        return {"ok": False, "error": f"vidage impossible : {error}"}
    return {"ok": True, "error": ""}


def main(argv=None):
    parser = argparse.ArgumentParser(prog="network-monitor-companion alerts")
    parser.add_argument("--state", action="store_true", help="réglages, service et événements")
    parser.add_argument("--save", metavar="JSON", help="valide et applique ces réglages")
    parser.add_argument("--test", action="store_true", help="envoie une notification de test")
    parser.add_argument("--clear", action="store_true", help="vide le journal des alertes")
    args = parser.parse_args(argv)

    if args.save:
        try:
            payload = json.loads(args.save)
        except ValueError as error:
            result = {"ok": False, "errors": [f"JSON invalide : {error}"], "service": service_state()}
        else:
            result = save_settings(payload)
    elif args.test:
        result = test_notification()
    elif args.clear:
        result = clear_events()
    else:
        result = read_state()
    json.dump(result, sys.stdout, ensure_ascii=False)
    sys.stdout.write("\n")
    return 0 if result.get("ok", True) else 1


if __name__ == "__main__":
    raise SystemExit(main())
