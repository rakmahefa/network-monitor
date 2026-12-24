"""Alertes de quota : seuils 90/100 %, rappel quotidien et résumé.

Module pur : la machine à états reçoit le document `quota.json` et l'état
persistant `notify-state.json`, puis rend les actions à exécuter (journal et
notifications). Le démon `alertd` écrit les événements et envoie les
notifications ; l'interface Android applique exactement les mêmes règles.
"""

import json
from datetime import datetime

from . import config as cfg
from . import contract
from .ssid_traffic import DONNEES_MOBILES, HORS_WIFI
from .util import fmt_bytes

STATE_VERSION = 1
WARN_PERCENT = 90
SUMMARY_TITLE = "Données utilisées aujourd'hui"
TYPE_WARNING = "quota_warning"
TYPE_EXCEEDED = "quota_exceeded"
TYPE_REMINDER = "quota_reminder"


def state_path():
    return cfg.STATE_DIR / "notify-state.json"


def empty_state():
    return {
        "key": "",
        "warned": False,
        "exceeded": False,
        "reminder_day": "",
        "summary_id": 0,
    }


def normalize_state(raw):
    state = empty_state()
    if not isinstance(raw, dict):
        return state
    state["key"] = str(raw.get("key") or "")
    state["warned"] = bool(raw.get("warned", False))
    state["exceeded"] = bool(raw.get("exceeded", False))
    state["reminder_day"] = str(raw.get("reminder_day") or "")
    try:
        state["summary_id"] = max(int(raw.get("summary_id") or 0), 0)
    except (TypeError, ValueError):
        state["summary_id"] = 0
    return state


def load_state(path=None):
    path = path or state_path()
    try:
        doc = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return empty_state()
    return normalize_state(doc)


def save_state(state, path=None):
    state = normalize_state(state)
    doc = {"version": STATE_VERSION, **state}
    contract.atomic_write(path or state_path(), doc)
    return state


def percent_of(consumed, limit):
    """Pourcentage arrondi au plus proche, comme Kotlin et Rust."""
    limit = max(int(limit or 0), 0)
    if limit <= 0:
        return 0
    consumed = max(int(consumed or 0), 0)
    return int((consumed * 100 + limit // 2) // limit)


def _fields(doc):
    doc = doc or {}
    limit = max(int(doc.get("bytes") or 0), 0)
    consumed = max(int(doc.get("consumed") or 0), 0)
    over = max(consumed - limit, 0) if limit > 0 else 0
    return limit, consumed, over, percent_of(consumed, limit)


def title_for(event_type):
    return {
        TYPE_WARNING: "Quota de données presque atteint",
        TYPE_EXCEEDED: "Quota de données dépassé",
        TYPE_REMINDER: "Quota de données toujours dépassé",
    }.get(event_type, "Quota de données")


def body_for(event_type, doc):
    limit, consumed, over, percent = _fields(doc)
    if event_type == TYPE_WARNING:
        remaining = max(limit - consumed, 0)
        return (
            f"{percent} % consommés ({fmt_bytes(consumed)} sur {fmt_bytes(limit)})"
            f" · reste {fmt_bytes(remaining)}"
        )
    suffix = f"dépassement de {fmt_bytes(over)}" if over > 0 else "plafond atteint"
    return f"{percent} % consommés ({fmt_bytes(consumed)} sur {fmt_bytes(limit)}) · {suffix}"


def icon_for(event_type):
    """Icône Network Monitor pour toutes les alertes de quota.

    La sévérité reste portée par l'urgence (normale ou critique) ; la couleur
    jaune/rouge est appliquée côté Android par `setColor`.
    """
    return "network-monitor"


def urgency_for(event_type):
    return "critical" if event_type == TYPE_EXCEEDED else "normal"


def label_for(event_type):
    return {
        TYPE_WARNING: "Quota presque atteint",
        TYPE_EXCEEDED: "Quota dépassé",
        TYPE_REMINDER: "Rappel de quota",
    }.get(event_type, "Quota de données")


def detail_for(event_type, doc):
    limit, consumed, over, percent = _fields(doc)
    text = f"{percent} % · {fmt_bytes(consumed)} sur {fmt_bytes(limit)}"
    if event_type != TYPE_WARNING:
        text += f" · dépassement {fmt_bytes(over)}" if over > 0 else " · plafond atteint"
    return text


def summary_body(doc, active_network, active_bytes, mobile_bytes, clock, shared_bytes=0, shared_error=""):
    """Corps du résumé : réseau actif en tête, puis « Mobile : » s'il est distinct."""
    doc = doc or {}
    active_label = str(active_network or "").strip() or HORS_WIFI
    active = max(int(active_bytes or 0), 0)
    mobile = max(int(mobile_bytes or 0), 0)
    shared = max(int(shared_bytes or 0), 0)
    shared_label = (
        "indisponible" if str(shared_error or "").strip() else fmt_bytes(shared)
    )
    lines = [f"{active_label} : {fmt_bytes(active)}"]
    if active_label != DONNEES_MOBILES:
        lines.append(f"Mobile : {fmt_bytes(mobile)}")
    lines.append(f"Partage Wi-Fi : {shared_label}")
    enabled = bool(doc.get("enabled", False))
    error = str(doc.get("error") or "").strip()
    limit, consumed, over, percent = _fields(doc)
    if error:
        lines.append("Quota : calcul indisponible")
    elif not enabled or limit <= 0:
        lines.append("Quota : désactivé")
    elif consumed >= limit:
        suffix = f" · +{fmt_bytes(over)}" if over > 0 else ""
        lines.append(f"Quota dépassé : {percent} %{suffix}")
    else:
        lines.append(f"Quota : {percent} % · reste {fmt_bytes(max(limit - consumed, 0))}")
    lines.append(f"Dernier relevé : {clock}")
    return "\n".join(lines)


def _iso(now):
    try:
        return now.astimezone().isoformat(timespec="seconds")
    except (AttributeError, ValueError):
        return now.isoformat(timespec="seconds")


def _event(event_type, doc, now, percent, consumed, limit, over):
    return {
        "ts": _iso(now),
        "type": event_type,
        "percent": percent,
        "consumed": consumed,
        "bytes": limit,
        "over": over,
        "period": str(doc.get("period") or ""),
        "start": str(doc.get("start") or ""),
        "end": str(doc.get("end") or ""),
        "interface": str(doc.get("interface") or ""),
    }


def evaluate(doc, state=None, now=None, reminder_enabled=True, alerts_enabled=True):
    """Évalue le quota et rend `(nouvel_état, actions)`.

    Une action est un dictionnaire `type`, `event` et, pour une notification,
    `title`, `body`, `icon`, `urgency`. Le type `clear` demande d'annuler les
    notifications de quota quand le quota est coupé, en erreur ou change de
    période. L'état ne contient que la période en cours : changer de période
    réinitialise les alertes.
    """
    now = now or datetime.now().astimezone()
    today = now.date().isoformat()
    state = normalize_state(state)
    doc = doc or {}
    limit, consumed, over, percent = _fields(doc)
    active = (
        bool(doc.get("enabled", False))
        and bool(alerts_enabled)
        and not str(doc.get("error") or "").strip()
        and limit > 0
    )
    if not active:
        was_active = bool(
            state["key"] or state["warned"] or state["exceeded"] or state["reminder_day"]
        )
        new_state = {
            **state,
            "key": "",
            "warned": False,
            "exceeded": False,
            "reminder_day": "",
        }
        actions = [{"type": "clear"}] if was_active else []
        return new_state, actions

    key = f"{doc.get('period', '')}|{doc.get('start', '')}|{doc.get('end', '')}"
    if key != state["key"]:
        state = {
            **state,
            "key": key,
            "warned": False,
            "exceeded": False,
            "reminder_day": "",
        }

    actions = []

    def emit(event_type):
        actions.append(
            {
                "type": event_type,
                "event": _event(event_type, doc, now, percent, consumed, limit, over),
                "title": title_for(event_type),
                "body": body_for(event_type, doc),
                "icon": icon_for(event_type),
                "urgency": urgency_for(event_type),
            }
        )

    exceeded = consumed >= limit
    warning = (not exceeded) and (consumed * 100 >= limit * WARN_PERCENT)
    if exceeded and not state["exceeded"]:
        state["exceeded"] = True
        # Pas de rappel séparé le jour où le dépassement est signalé.
        state["reminder_day"] = today
        emit(TYPE_EXCEEDED)
    elif warning and not state["warned"] and not state["exceeded"]:
        state["warned"] = True
        emit(TYPE_WARNING)
    if exceeded and reminder_enabled and state["reminder_day"] != today:
        state["reminder_day"] = today
        emit(TYPE_REMINDER)
    return state, actions
