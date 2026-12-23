"""Lecture des compteurs réseau du noyau et calcul des débits."""

import time

PROC_NET_DEV = "/proc/net/dev"


def read_counters():
    """Retourne {interface: (octets_recus, octets_envoyes)} depuis /proc/net/dev."""
    counters = {}
    with open(PROC_NET_DEV, "r", encoding="ascii", errors="replace") as handle:
        lines = handle.readlines()[2:]
    for line in lines:
        if ":" not in line:
            continue
        name, data = line.split(":", 1)
        fields = data.split()
        if len(fields) < 9:
            continue
        counters[name.strip()] = (int(fields[0]), int(fields[8]))
    return counters


def totals(counters, ignore=("lo",)):
    rx = sum(v[0] for k, v in counters.items() if k not in ignore)
    tx = sum(v[1] for k, v in counters.items() if k not in ignore)
    return rx, tx


class RateSampler:
    """Échantillonne les compteurs et renvoie un débit en octets/seconde.

    `rates` garde le débit de chaque interface depuis le dernier relevé : le
    démon s'en sert pour le fichier de débits en direct et les échantillons
    Wi-Fi, sans relire `/proc/net/dev` une seconde fois.
    """

    def __init__(self, ignore=("lo",)):
        self.ignore = tuple(ignore)
        self._last = None
        self._last_time = None
        self._previous_counters = None
        self.rates = {}
        self.elapsed = 0.0

    def sample(self):
        now = time.monotonic()
        counters = read_counters()
        rx, tx = totals(counters, self.ignore)
        if self._last is None:
            self._last = (rx, tx)
            self._last_time = now
            self._previous_counters = counters
            self.rates = {}
            self.elapsed = 0.0
            return 0.0, 0.0, 0.0
        elapsed = max(now - self._last_time, 1e-6)
        drx = max(rx - self._last[0], 0)
        dtx = max(tx - self._last[1], 0)
        self.rates = per_interface_rates(
            counters, self._previous_counters, elapsed, self.ignore
        )
        self.elapsed = elapsed
        self._last = (rx, tx)
        self._previous_counters = counters
        self._last_time = now
        return drx / elapsed, dtx / elapsed, elapsed


def per_interface_rates(counters, previous, elapsed, ignore=("lo",)):
    """Débit par interface, pour détailler une alerte."""
    rates = {}
    if not previous or elapsed <= 0:
        return rates
    for name, (rx, tx) in counters.items():
        if name in ignore or name not in previous:
            continue
        prx, ptx = previous[name]
        rates[name] = (max(rx - prx, 0) / elapsed, max(tx - ptx, 0) / elapsed)
    return rates
