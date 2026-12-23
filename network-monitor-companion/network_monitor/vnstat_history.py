"""Historique de consommation jour/mois fourni par vnstat."""

import json
import subprocess

VNSTAT = "vnstat"


class VnstatError(RuntimeError):
    pass


def _run(period):
    try:
        result = subprocess.run(
            [VNSTAT, "--json", period],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
    except (OSError, subprocess.SubprocessError) as error:
        raise VnstatError(f"vnstat indisponible : {error}") from error
    if result.returncode != 0:
        raise VnstatError(result.stderr.strip() or f"vnstat a échoué ({result.returncode})")
    try:
        return json.loads(result.stdout)
    except ValueError as error:
        raise VnstatError("réponse vnstat illisible") from error


def _entries(data, key):
    """Aplatit les entrées d'une période pour toutes les interfaces."""
    merged = {}
    interfaces = []
    for interface in data.get("interfaces", []):
        name = interface.get("name", "?")
        interfaces.append(name)
        for entry in interface.get("traffic", {}).get(key, []):
            date = entry.get("date", {})
            if key == "day":
                label = f"{date.get('day', 0):02d}/{date.get('month', 0):02d}/{date.get('year', 0)}"
                sort_key = int(entry.get("timestamp", 0))
            else:
                label = f"{date.get('month', 0):02d}/{date.get('year', 0)}"
                sort_key = int(entry.get("timestamp", 0))
            slot = merged.setdefault(sort_key, {"label": label, "rx": 0, "tx": 0, "timestamp": sort_key})
            slot["rx"] += int(entry.get("rx", 0))
            slot["tx"] += int(entry.get("tx", 0))
    ordered = [merged[k] for k in sorted(merged, reverse=True)]
    return ordered, interfaces


def history(days=30, months=12):
    """Retourne {'days': [...], 'months': [...], 'interfaces': [...]} du plus récent au plus ancien."""
    data_day = _run("d")
    data_month = _run("m")
    day_entries, interfaces = _entries(data_day, "day")
    month_entries, _ = _entries(data_month, "month")
    return {
        "days": day_entries[:days],
        "months": month_entries[:months],
        "interfaces": sorted(set(interfaces)),
    }


def summary(hist):
    """Quelques chiffres pour l'en-tête de l'onglet Historique."""
    today = hist["days"][0] if hist["days"] else {"rx": 0, "tx": 0, "label": "—"}
    yesterday = hist["days"][1] if len(hist["days"]) > 1 else {"rx": 0, "tx": 0}
    month = hist["months"][0] if hist["months"] else {"rx": 0, "tx": 0, "label": "—"}
    total = sum(item["rx"] + item["tx"] for item in hist["months"])
    return {
        "today": today,
        "yesterday": yesterday,
        "month": month,
        "total": total,
    }
