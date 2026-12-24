"""Configuration et chemins du compagnon Network Monitor."""

import copy
import json
import os
from pathlib import Path

APP = "network-monitor"

CONFIG_DIR = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / APP
STATE_DIR = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local" / "state") / APP
CONFIG_FILE = CONFIG_DIR / "config.json"
EVENTS_FILE = STATE_DIR / "events.jsonl"
KNOWN_APPS_FILE = STATE_DIR / "known_apps.json"

DEFAULTS = {
    "alerts": {
        "enabled": True,
        "spike_mb_per_s": 3.0,
        "spike_samples": 2,
        "cooldown_s": 300,
        "notify_new_apps": True,
        "quota_reminder": True,
        "summary_notification": True,
        "continuous": False,
        "min_app_bytes": 4096,
        "ignore_interfaces": ["lo"],
    },
    "devices": {
        "refresh_s": 30,
    },
    "tracking": {
        "excluded_apps": [],
    },
    "quota": {
        "enabled": False,
        "bytes": 107374182400,
        "period": "month",
        "start": "",
        "end": "",
        "interface": "",
    },
}


def _merge(base, override):
    result = copy.deepcopy(base)
    for key, value in (override or {}).items():
        if isinstance(value, dict) and isinstance(result.get(key), dict):
            result[key] = _merge(result[key], value)
        else:
            result[key] = copy.deepcopy(value)
    return result


def ensure_dirs():
    CONFIG_DIR.mkdir(parents=True, exist_ok=True)
    STATE_DIR.mkdir(parents=True, exist_ok=True)


def load_config():
    ensure_dirs()
    raw = {}
    if CONFIG_FILE.exists():
        try:
            raw = json.loads(CONFIG_FILE.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            raw = {}
    return _merge(DEFAULTS, raw)


def save_config(config):
    from . import contract

    ensure_dirs()
    contract.atomic_write(CONFIG_FILE, config)


def append_event(event):
    ensure_dirs()
    try:
        if EVENTS_FILE.exists() and EVENTS_FILE.stat().st_size > 1_000_000:
            EVENTS_FILE.replace(EVENTS_FILE.with_suffix(".old.jsonl"))
    except OSError:
        pass
    with EVENTS_FILE.open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(event, ensure_ascii=False) + "\n")


def read_events(limit=200):
    ensure_dirs()
    if not EVENTS_FILE.exists():
        return []
    events = []
    with EVENTS_FILE.open("r", encoding="utf-8") as handle:
        for line in handle:
            line = line.strip()
            if not line:
                continue
            try:
                events.append(json.loads(line))
            except ValueError:
                continue
    return events[-limit:][::-1]


def load_known_apps():
    if KNOWN_APPS_FILE.exists():
        try:
            return json.loads(KNOWN_APPS_FILE.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            pass
    return None


def save_known_apps(apps):
    from . import contract

    ensure_dirs()
    contract.atomic_write(KNOWN_APPS_FILE, apps)
