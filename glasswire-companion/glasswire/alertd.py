"""Démon d'alertes : pic de trafic et nouvelle application connectée."""

import argparse
import os
import subprocess
import threading
import time
from pathlib import Path

from . import config as cfg
from .netstats import RateSampler
from .util import fmt_bytes, fmt_rate, now_iso

HELPER = "/usr/lib/ksysguard/ksgrd_network_helper"
WINDOW_SECONDS = 2.0
SEED_GRACE_SECONDS = 25.0

_name_cache = {}


def process_name(pid):
    """Nom de l'exécutable d'un PID, ou None si on n'a pas le droit de le lire."""
    if pid in _name_cache:
        return _name_cache[pid]
    name = None
    try:
        name = Path(os.readlink(f"/proc/{pid}/exe")).name
    except OSError:
        try:
            name = Path(f"/proc/{pid}/comm").read_text(encoding="utf-8").strip()
        except OSError:
            name = None
    if name:
        if len(_name_cache) > 2000:
            _name_cache.clear()
        _name_cache[pid] = name
    return name


def notification_env():
    """Environnement avec le bus de session, même lancé depuis systemd --user."""
    env = os.environ.copy()
    if "DBUS_SESSION_BUS_ADDRESS" not in env:
        socket_path = f"/run/user/{os.getuid()}/bus"
        if Path(socket_path).exists():
            env["DBUS_SESSION_BUS_ADDRESS"] = f"unix:path={socket_path}"
    return env


def notify(summary, body, icon="network-wired", urgency="normal", dry_run=False):
    if dry_run:
        print(f"[notification] {summary} — {body}", flush=True)
        return
    try:
        subprocess.run(
            ["notify-send", "--app-name=GlassWire", f"--icon={icon}", f"--urgency={urgency}", summary, body],
            check=False,
            timeout=5,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=notification_env(),
        )
    except (OSError, subprocess.SubprocessError):
        pass


def parse_helper_line(line):
    """'05:43:43|PID|150942|IN|673|OUT|1275' -> (pid, octets_in, octets_out)."""
    parts = line.strip().split("|")
    if len(parts) < 7 or parts[1] != "PID":
        return None
    try:
        return int(parts[2]), int(parts[4]), int(parts[6])
    except ValueError:
        return None


class ProcessTrafficReader(threading.Thread):
    """Lit la sortie du helper KDE (trafic par PID) et pousse des lots agrégés."""

    daemon = True

    def __init__(self, on_window):
        super().__init__(name="ksgrd-reader")
        self.on_window = on_window
        self._stop = threading.Event()

    def stop(self):
        self._stop.set()

    def run(self):
        while not self._stop.is_set():
            try:
                proc = subprocess.Popen(
                    [HELPER],
                    stdout=subprocess.PIPE,
                    stderr=subprocess.DEVNULL,
                    text=True,
                    bufsize=1,
                )
            except OSError:
                self._stop.wait(30)
                continue

            window = {}
            opened = time.monotonic()
            try:
                for line in proc.stdout:
                    if self._stop.is_set():
                        break
                    parsed = parse_helper_line(line)
                    if parsed:
                        pid, inbound, outbound = parsed
                        previous = window.get(pid, (0, 0))
                        window[pid] = (previous[0] + inbound, previous[1] + outbound)
                    if time.monotonic() - opened >= WINDOW_SECONDS:
                        if window:
                            self.on_window(window)
                            window = {}
                        opened = time.monotonic()
            finally:
                proc.terminate()
                try:
                    proc.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    proc.kill()
            self._stop.wait(1)


class AlertDaemon:
    def __init__(self, dry_run=False, debug=False, overrides=None):
        self.config = cfg.load_config()
        if overrides:
            self.config["alerts"].update(overrides)
        self.alerts = self.config["alerts"]
        self.sampler = RateSampler(self.alerts.get("ignore_interfaces", ["lo"]))
        self.dry_run = dry_run
        self.debug = debug
        self._pending = {}
        self._lock = threading.Lock()
        self._known = cfg.load_known_apps()
        self._seeded = self._known is not None
        self._known = self._known or {}
        self._started = time.monotonic()
        self._last_spike = 0.0
        self._above_samples = 0

    # --- collecte -----------------------------------------------------
    def on_window(self, window):
        if not self.alerts.get("notify_new_apps", True):
            return
        aggregated = {}
        for pid, (inbound, outbound) in window.items():
            name = process_name(pid)
            if not name:
                continue
            aggregated[name] = aggregated.get(name, 0) + inbound + outbound
        with self._lock:
            for name, total in aggregated.items():
                self._pending[name] = self._pending.get(name, 0) + total

    # --- boucle -------------------------------------------------------
    def tick(self, elapsed_active=None):
        if not self.alerts.get("enabled", True):
            return
        rx, tx, _dt = self.sampler.sample()
        threshold = float(self.alerts.get("spike_mb_per_s", 3.0)) * 1024 * 1024
        if threshold > 0 and (rx + tx) >= threshold:
            self._above_samples += 1
        else:
            self._above_samples = 0

        needed = max(int(self.alerts.get("spike_samples", 2)), 1)
        cooldown = float(self.alerts.get("cooldown_s", 300))
        if self._above_samples >= needed and (time.monotonic() - self._last_spike) >= cooldown:
            self._alert_spike(rx, tx)
            self._last_spike = time.monotonic()
            self._above_samples = 0

        with self._lock:
            pending, self._pending = self._pending, {}
        minimum = float(self.alerts.get("min_app_bytes", 4096))

        if not self._seeded:
            # Amorçage : tout ce qui parle déjà sur le réseau est mémorisé sans
            # alerte, pour ne pas signaler comme « nouvelle » une app déjà ouverte.
            for name in pending:
                self._known.setdefault(name, {"first_seen": now_iso()})
            if (time.monotonic() - self._started) >= SEED_GRACE_SECONDS:
                cfg.save_known_apps(self._known)
                self._seeded = True
                self._log(f"amorçage terminé : {len(self._known)} application(s) connues")
            return

        interesting = {name: total for name, total in pending.items() if total >= minimum}
        if self.debug and interesting:
            top = sorted(interesting.items(), key=lambda item: item[1], reverse=True)[:3]
            self._log("trafic par application : " + ", ".join(f"{name} {fmt_bytes(total)}" for name, total in top))
        for name, total in interesting.items():
            self._consider_app(name, total)

    def _alert_spike(self, rx, tx):
        event = {
            "ts": now_iso(),
            "type": "spike",
            "down_bps": round(rx),
            "up_bps": round(tx),
            "threshold_mb_s": self.alerts.get("spike_mb_per_s"),
        }
        cfg.append_event(event)
        self._log(f"pic de trafic ↓ {fmt_rate(rx)} ↑ {fmt_rate(tx)}")
        notify(
            "Pic de trafic réseau",
            f"↓ {fmt_rate(rx)}   ↑ {fmt_rate(tx)}  (seuil {float(self.alerts.get('spike_mb_per_s', 0)):.1f} Mo/s)",
            icon="network-transmit-receive",
            dry_run=self.dry_run,
        )

    def _consider_app(self, name, total):
        if name in self._known:
            return
        self._known[name] = {"first_seen": now_iso()}
        cfg.save_known_apps(self._known)
        if not self.alerts.get("notify_new_apps", True):
            return
        event = {"ts": now_iso(), "type": "new_app", "app": name, "bytes": total}
        cfg.append_event(event)
        self._log(f"nouvelle application connectée : {name} ({fmt_bytes(total)})")
        notify(
            "Nouvelle application connectée",
            f"{name} utilise le réseau ({fmt_bytes(total)} en 2 s)",
            icon="network-wired",
            dry_run=self.dry_run,
        )

    def _log(self, message):
        if self.debug:
            print(f"{now_iso()}  {message}", flush=True)

    def run(self, duration=None):
        reader = ProcessTrafficReader(self.on_window)
        reader.start()
        self._log("démon d'alertes démarré")
        started = time.monotonic()
        try:
            while True:
                time.sleep(WINDOW_SECONDS)
                self.tick()
                if duration and (time.monotonic() - started) >= duration:
                    break
        except KeyboardInterrupt:
            pass
        finally:
            reader.stop()
            self._log("démon d'alertes arrêté")


def main(argv=None):
    parser = argparse.ArgumentParser(prog="glasswire-companion alertd", description="Alertes réseau GlassWire")
    parser.add_argument("--no-notify", action="store_true", help="journalise au lieu d'envoyer des notifications")
    parser.add_argument("--debug", action="store_true", help="affiche les événements sur la sortie standard")
    parser.add_argument("--duration", type=float, default=None, help="s'arrête après N secondes")
    parser.add_argument("--threshold-mb", type=float, default=None, help="force le seuil de pic (Mo/s)")
    parser.add_argument("--cooldown", type=float, default=None, help="force le délai entre deux alertes (s)")
    parser.add_argument("--min-app-kb", type=float, default=None, help="force le trafic minimal par application (Ko)")
    args = parser.parse_args(argv)

    overrides = {}
    if args.threshold_mb is not None:
        overrides["spike_mb_per_s"] = args.threshold_mb
    if args.cooldown is not None:
        overrides["cooldown_s"] = args.cooldown
    if args.min_app_kb is not None:
        overrides["min_app_bytes"] = int(args.min_app_kb * 1024)

    daemon = AlertDaemon(dry_run=args.no_notify, debug=args.debug, overrides=overrides)
    daemon.run(duration=args.duration)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
