"""Formatage partagé (octets, débits, heures)."""

from datetime import datetime


def fmt_bytes(value, digits=1):
    value = float(value)
    units = ["o", "Ko", "Mo", "Go", "To"]
    index = 0
    while value >= 1024 and index < len(units) - 1:
        value /= 1024
        index += 1
    if index == 0:
        return f"{int(value)} {units[index]}"
    return f"{value:.{digits}f} {units[index]}".replace(".", ",")


def fmt_rate(bytes_per_second):
    return fmt_bytes(bytes_per_second) + "/s"


def fmt_time(timestamp_iso):
    """ISO 8601 -> '28/11 05:41' ; tolère les valeurs inconnues."""
    if not timestamp_iso:
        return "—"
    try:
        moment = datetime.fromisoformat(timestamp_iso)
    except ValueError:
        return timestamp_iso
    return moment.strftime("%d/%m %H:%M")


def now_iso():
    return datetime.now().astimezone().isoformat(timespec="seconds")
