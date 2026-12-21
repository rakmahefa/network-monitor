"""Démon d'alertes : pic de trafic et nouvelle application connectée."""

import argparse
import os
import subprocess
import threading
import time
from pathlib import Path

from . import config as cfg
from . import lan, live, prefs, sockets, ssid_traffic, traffic_store, writer
from .netstats import RateSampler
from .store import Store
from .util import fmt_bytes, fmt_rate, now_iso

WINDOW_SECONDS = 2.0
SAMPLE_SECONDS = 1.0
SEED_GRACE_SECONDS = 25.0
SSID_SECONDS = 10.0
ADDRESS_SECONDS = 60.0


def app_cells_by_interface(apps, ssid="", ssid_interface="", wireless=(), include_unknown=False):
    """Associe les octets d'une application à l'interface de sa socket TCP."""
    cells = {}
    for key, pair in (apps or {}).items():
        try:
            name, interface = key
            rx, tx = int(pair[0]), int(pair[1])
        except (TypeError, ValueError, IndexError):
            continue
        if not name or rx < 0 or tx < 0 or rx + tx == 0:
            continue
        if interface:
            network = ssid_traffic.label_for(
                interface, ssid=ssid, ssid_interface=ssid_interface, wireless=wireless
            )
        elif include_unknown:
            network = ""
        else:
            continue
        slot = cells.setdefault((name, network, interface), [0, 0])
        slot[0] += rx
        slot[1] += tx
    return {key: (value[0], value[1]) for key, value in cells.items()}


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
    # Hors du fil de collecte : un barreur de notification ne retarde pas
    # l'échantillon suivant.
    threading.Thread(
        target=_send_notification,
        args=(summary, body, icon, urgency),
        daemon=True,
        name="notify-send",
    ).start()


def _send_notification(summary, body, icon, urgency):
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


class SocketTrafficReader(threading.Thread):
    """Relève les octets par socket TCP et pousse un lot par fenêtre.

    Chaque socket donne des compteurs cumulés : seul l'écart depuis le relevé
    précédent est ajouté. Un socket vu pour la première fois compte son
    historique seulement si son processus est né après ce démon.
    """

    daemon = True

    def __init__(self, on_window, interface_for_local=None):
        super().__init__(name="socket-reader")
        self.on_window = on_window
        self.interface_for_local = interface_for_local or (lambda _address: "")
        self._stop = threading.Event()

    def stop(self):
        self._stop.set()

    def run(self):
        own_start = sockets.start_ticks(os.getpid()) or 0
        starts = {}
        last = {}
        owners_cache = {}
        last_sample = time.monotonic()
        while not self._stop.is_set():
            started = time.monotonic()
            totals = sockets.read()
            wanted = {row[0] for row in totals if len(row) >= 3}
            owners = sockets.owners(wanted, owners_cache)
            window = {}
            by_interface = {}
            by_address = {}
            for row in totals:
                if len(row) >= 5:
                    inode, inbound, outbound, local, address = row[:5]
                elif len(row) == 4:
                    inode, inbound, outbound, address = row
                    local = ""
                else:
                    continue
                owner = owners.get(inode)
                if owner is None:
                    continue
                previous = last.get(inode)
                if previous is None:
                    pid = owner[0]
                    if len(starts) > 2000:
                        starts.clear()
                    if pid not in starts:
                        starts[pid] = sockets.start_ticks(pid) or 0
                    fresh = starts[pid] > own_start
                    delta = (inbound, outbound) if fresh else (0, 0)
                else:
                    delta = (
                        max(inbound - previous[0], 0),
                        max(outbound - previous[1], 0),
                    )
                if delta[0] + delta[1] == 0:
                    continue
                slot = window.setdefault(owner[1], [0, 0])
                slot[0] += delta[0]
                slot[1] += delta[1]
                interface = self.interface_for_local(local) if local else ""
                app_slot = by_interface.setdefault((owner[1], interface), [0, 0])
                app_slot[0] += delta[0]
                app_slot[1] += delta[1]
                if address:
                    peer = by_address.setdefault(address, [0, 0])
                    peer[0] += delta[0]
                    peer[1] += delta[1]
            last = {row[0]: (row[1], row[2]) for row in totals if len(row) >= 3}
            sampled_at = time.monotonic()
            sample_elapsed = max(sampled_at - last_sample, 0.0)
            last_sample = sampled_at
            if window:
                self.on_window(
                    {name: (value[0], value[1]) for name, value in window.items()},
                    {address: (value[0], value[1]) for address, value in by_address.items()},
                    {key: (value[0], value[1]) for key, value in by_interface.items()},
                    sample_elapsed,
                )
            else:
                self.on_window({}, {}, {}, sample_elapsed)
            elapsed = time.monotonic() - started
            self._stop.wait(max(SAMPLE_SECONDS - elapsed, 0.2))


class AlertDaemon:
    def __init__(self, dry_run=False, debug=False, overrides=None):
        self._overrides = dict(overrides or {})
        self._config_mtime = self._file_mtime()
        self.config = cfg.load_config()
        if overrides:
            self.config["alerts"].update(overrides)
        self.alerts = self.config["alerts"]
        self._excluded = prefs.excluded_set(self.config)
        self._quota_at = time.monotonic()
        self._publish_prefs()
        self.sampler = RateSampler(self.alerts.get("ignore_interfaces", ["lo"]))
        self.dry_run = dry_run
        self.debug = debug
        self._pending = {}
        self._lock = threading.Lock()
        self._known = cfg.load_known_apps()
        self._seeded = self._known is not None
        self._known = self._known or {}
        self._writer = writer.Writer()
        self._store = Store()
        self._started = time.monotonic()
        self._last_spike = 0.0
        self._above_samples = 0
        # Lu dès le démarrage : les premières applications ne sont pas
        # classées « Hors Wi-Fi » avant le premier tick.
        self._ssid = lan.current_ssid()
        self._ssid_at = time.monotonic()
        self._wireless = lan.wireless_interfaces()
        self._address_interfaces = lan.interface_addresses()
        self._address_at = time.monotonic()
        self._ssid_recorder = live.SsidRecorder()
        self._ssid_tracker = ssid_traffic.SsidTracker()
        # Octets par application en attente de la prochaine fenêtre du démon.
        self._app_pending = {}
        self._app_live_pending = {}
        self._app_live_elapsed = 0.0
        self._traffic_tracker = traffic_store.TrafficTracker(writer=self._writer)

    def _file_mtime(self):
        try:
            return cfg.CONFIG_FILE.stat().st_mtime
        except OSError:
            return 0.0

    def _reload_config(self):
        """Relit la config quand elle change (exclusions, quota), sans redémarrer."""
        mtime = self._file_mtime()
        if mtime == self._config_mtime:
            return
        self._config_mtime = mtime
        self.config = cfg.load_config()
        if self._overrides:
            self.config["alerts"].update(self._overrides)
        self.alerts = self.config["alerts"]
        self._excluded = prefs.excluded_set(self.config)
        self._publish_prefs()
        self._log(f"configuration rechargée : {len(self._excluded)} application(s) masquée(s)")

    def _publish_prefs(self):
        try:
            prefs.publish_tracking(self.config)
        except OSError:
            pass
        prefs.publish_quota(self.config)
        self._quota_at = time.monotonic()

    # --- collecte -----------------------------------------------------
    def _interface_for_local(self, address):
        return lan.interface_for_address(address, self._address_interfaces)

    def on_window(self, window, by_address=None, app_by_interface=None, sample_elapsed=0.0):
        """Enregistre le trafic de la fenêtre, puis cherche les nouvelles apps."""
        ssid, ssid_interface = self._ssid
        live_cells = app_cells_by_interface(
            app_by_interface,
            ssid=ssid,
            ssid_interface=ssid_interface,
            wireless=self._wireless,
            include_unknown=True,
        )
        attributed_cells = app_cells_by_interface(
            app_by_interface,
            ssid=ssid,
            ssid_interface=ssid_interface,
            wireless=self._wireless,
        )
        with self._lock:
            self._app_live_elapsed += max(float(sample_elapsed), 0.0)
            for key, (inbound, outbound) in live_cells.items():
                if key[0] in self._excluded:
                    continue
                slot = self._app_live_pending.setdefault(key, [0, 0])
                slot[0] += inbound
                slot[1] += outbound
            for (name, network, iface), (inbound, outbound) in attributed_cells.items():
                if name in self._excluded:
                    continue
                slot = self._app_pending.setdefault((name, network, iface), [0, 0])
                slot[0] += inbound
                slot[1] += outbound

        for name, (inbound, outbound) in window.items():
            if name in self._excluded:
                continue
            self._store.add(name, inbound, outbound)
        for address, (inbound, outbound) in (by_address or {}).items():
            self._store.add_ip(address, inbound, outbound)
        if not self.alerts.get("notify_new_apps", True):
            return
        with self._lock:
            for name, (inbound, outbound) in window.items():
                if name in self._excluded:
                    continue
                total = inbound + outbound
                if total:
                    self._pending[name] = self._pending.get(name, 0) + total

    def _current_ssid(self):
        """SSID observé, relu au plus une fois toutes les 10 s.

        Les interfaces Wi-Fi et les adresses locales ne changent pas toutes les
        10 s : elles ne sont relues qu'au changement de SSID ou toutes les 60 s.
        """
        now = time.monotonic()
        if now - self._ssid_at >= SSID_SECONDS:
            previous = self._ssid
            self._ssid = lan.current_ssid()
            self._ssid_at = now
            if self._ssid != previous or now - self._address_at >= ADDRESS_SECONDS:
                self._wireless = lan.wireless_interfaces()
                self._address_interfaces = lan.interface_addresses()
                self._address_at = now
        return self._ssid

    # --- boucle -------------------------------------------------------
    def tick(self, elapsed_active=None):
        self._reload_config()
        if time.monotonic() - self._quota_at >= prefs.QUOTA_SAVE_SECONDS:
            prefs.publish_quota(self.config)
            self._quota_at = time.monotonic()
        # Les débits en direct sont publiés même si les alertes sont coupées.
        rx, tx, dt = self.sampler.sample()
        ssid, ssid_interface = self._current_ssid()
        with self._lock:
            app_live_pending, self._app_live_pending = self._app_live_pending, {}
            app_live_elapsed, self._app_live_elapsed = self._app_live_elapsed, 0.0
        app_live_rates = {}
        if app_live_elapsed > 0:
            app_live_rates = {
                key: (inbound / app_live_elapsed, outbound / app_live_elapsed)
                for key, (inbound, outbound) in app_live_pending.items()
            }
        live.publish_rates(
            self.sampler.rates,
            dt,
            ssid=ssid,
            ssid_interface=ssid_interface,
            apps=app_live_rates,
        )
        if dt:
            self._ssid_recorder.record(
                self.sampler.rates, ssid=ssid, ssid_interface=ssid_interface
            )
            self._ssid_tracker.record(
                self.sampler.rates,
                dt,
                ssid=ssid,
                ssid_interface=ssid_interface,
                wireless=self._wireless,
                moment=time.time(),
            )
            with self._lock:
                app_cells = self._app_pending
                self._app_pending = {}
            self._traffic_tracker.record(
                self.sampler.rates,
                dt,
                ssid=ssid,
                ssid_interface=ssid_interface,
                wireless=self._wireless,
                apps=app_cells,
                moment=time.time(),
            )

        # Persistance demandée depuis le fil principal : le fil d'échantillonnage
        # ne fait que du calcul mémoire, l'écriture disque va au fil d'écriture.
        self._store.save(writer=self._writer)

        if not self.alerts.get("enabled", True):
            return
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
        # vnstat (sous-processus jusqu'à 10 s) résolu une seule fois, avant que
        # le fil d'échantillonnage ne démarre.
        self._store.prime_start()
        reader = SocketTrafficReader(self.on_window, self._interface_for_local)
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
            reader.join()
            self._ssid_recorder.flush()
            self._ssid_tracker.flush()
            self._traffic_tracker.flush()
            self._store.flush(writer=self._writer)
            prefs.publish_quota(self.config)
            # Vide la file et attend les écritures en cours avant de rendre la main.
            self._writer.close()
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
