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


class RateSampler:
    """Échantillonne les compteurs et renvoie un débit en octets/seconde.

    `rates` garde le débit de chaque interface depuis le dernier relevé : le
    démon s'en sert pour le fichier de débits en direct et les échantillons
    Wi-Fi, sans relire `/proc/net/dev` une seconde fois.
    """

    def __init__(self, ignore=("lo",)):
        self.ignore = tuple(ignore)
        self._last_time = None
        self._previous_counters = None
        self.rates = {}
        self.elapsed = 0.0

    def sample(self):
        now = time.monotonic()
        counters = read_counters()
        if self._previous_counters is None:
            self._last_time = now
            self._previous_counters = counters
            self.rates = {}
            self.elapsed = 0.0
            return 0.0, 0.0, 0.0
        elapsed = max(now - self._last_time, 1e-6)
        deltas = per_interface_deltas(counters, self._previous_counters, self.ignore)
        self.rates = {
            name: (rx / elapsed, tx / elapsed) for name, (rx, tx) in deltas.items()
        }
        self.elapsed = elapsed
        self._previous_counters = counters
        self._last_time = now
        drx = sum(rx for rx, _ in deltas.values())
        dtx = sum(tx for _, tx in deltas.values())
        return drx / elapsed, dtx / elapsed, elapsed


def per_interface_deltas(counters, previous, ignore=("lo",)):
    """Octets écoulés par interface depuis le relevé `previous`.

    Une interface absente du relevé précédent vient d'être créée (ou recréée) :
    ses compteurs repartent de zéro, donc la valeur courante est la fenêtre.
    Un compteur qui recule traduit la même remise à zéro : on retient la valeur
    courante plutôt que de perdre la fenêtre. Parité avec `CounterBaseline`
    côté Android.
    """
    deltas = {}
    if previous is None:
        return deltas
    for name, (rx, tx) in counters.items():
        if name in ignore:
            continue
        prx, ptx = previous.get(name, (0, 0))
        deltas[name] = (rx - prx if rx >= prx else rx, tx - ptx if tx >= ptx else tx)
    return deltas


def per_interface_rates(counters, previous, elapsed, ignore=("lo",)):
    """Débit par interface, pour détailler une alerte."""
    if elapsed <= 0:
        return {}
    return {
        name: (rx / elapsed, tx / elapsed)
        for name, (rx, tx) in per_interface_deltas(counters, previous, ignore).items()
    }
