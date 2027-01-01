"""Démon d'alertes : pic de trafic et nouvelle application connectée."""

import argparse
import os
import subprocess
import threading
import time
from datetime import datetime
from pathlib import Path

from . import config as cfg
from . import lan, live, notifications, prefs, quota_notify, sharing, sockets, ssid_traffic
from . import traffic_store, writer
from .netstats import RateSampler
from .store import Store
from .util import fmt_bytes, fmt_rate, now_iso

WINDOW_SECONDS = 2.0
SAMPLE_SECONDS = 1.0
SEED_GRACE_SECONDS = 25.0
SSID_SECONDS = 10.0
ADDRESS_SECONDS = 60.0
ADDRESS_RETRY_SECONDS = 5.0


def active_network_label(ssid="", ssid_interface="", gateway_iface="", wireless=()):
    """Libellé du réseau actif : SSID, SSID masqué, Données mobiles ou Hors Wi-Fi.

    Un SSID n'est retenu que si son interface correspond à la route par défaut
    (ou si la route est inconnue). Une interface Wi-Fi de route sans SSID
    lisible devient « SSID masqué ».
    """
    name = str(ssid or "").strip()
    interface = str(ssid_interface or "").strip()
    route = str(gateway_iface or "").strip()
    wireless_names = {str(item) for item in (wireless or ()) if str(item)}
    if name and (not route or not interface or route == interface):
        return name
    if route:
        if route in wireless_names:
            return ssid_traffic.SSID_MASQUE
        if ssid_traffic.is_mobile_name(route):
            return ssid_traffic.DONNEES_MOBILES
        return ssid_traffic.HORS_WIFI
    if name:
        return name
    return ssid_traffic.HORS_WIFI


def _app_bytes(apps, ignore=()):
    """Octets valides par (application, interface), interfaces exclues retirées."""
    excluded = set(ignore or ())
    for key, pair in (apps or {}).items():
        try:
            name, interface = key
            rx, tx = int(pair[0]), int(pair[1])
        except (TypeError, ValueError, IndexError):
            continue
        if not name or rx < 0 or tx < 0 or rx + tx == 0:
            continue
        if interface and interface in excluded:
            continue
        yield name, interface, rx, tx


def app_cells_by_interface(
    apps, ssid="", ssid_interface="", wireless=(), include_unknown=False, ignore=()
):
    """Associe les octets d'une application à l'interface de sa socket TCP."""
    cells = {}
    for name, interface, rx, tx in _app_bytes(apps, ignore):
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


def app_bytes_by_interface(apps, ignore=()):
    """Octets par (application, interface), sans libellé réseau.

    `TrafficTracker.record()` calcule le libellé avec les paramètres de la
    fenêtre d'interface : les deux ne peuvent plus diverger au changement de
    réseau.
    """
    cells = {}
    for name, interface, rx, tx in _app_bytes(apps, ignore):
        if not interface:
            continue
        slot = cells.setdefault((name, interface), [0, 0])
        slot[0] += rx
        slot[1] += tx
    return {key: (value[0], value[1]) for key, value in cells.items()}


def ignored_app_bytes(apps, ignore=()):
    """Octets par application mesurés sur une interface exclue."""
    excluded = set(ignore or ())
    out = {}
    for key, pair in (apps or {}).items():
        try:
            name, interface = key
            rx, tx = int(pair[0]), int(pair[1])
        except (TypeError, ValueError, IndexError):
            continue
        if not interface or interface not in excluded:
            continue
        slot = out.setdefault(name, [0, 0])
        slot[0] += max(rx, 0)
        slot[1] += max(tx, 0)
    return {name: (value[0], value[1]) for name, value in out.items()}


def notification_env():
    """Environnement avec le bus de session, même lancé depuis systemd --user."""
    env = os.environ.copy()
    if "DBUS_SESSION_BUS_ADDRESS" not in env:
        socket_path = f"/run/user/{os.getuid()}/bus"
        if Path(socket_path).exists():
            env["DBUS_SESSION_BUS_ADDRESS"] = f"unix:path={socket_path}"
    return env


def open_app(page=None):
    """Ouvre l'interface, éventuellement sur une page (meilleur effort)."""
    env = os.environ.copy()
    if page:
        env["NETWORK_MONITOR_OPEN"] = page
    try:
        subprocess.Popen(
            ["network-monitor"],
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
    except OSError:
        pass


def open_quota_page():
    """Ouvre la page « Volume de données » de l'interface (meilleur effort)."""
    open_app("quota")


def notify(
    summary,
    body,
    icon="network-monitor",
    urgency="normal",
    dry_run=False,
    action=None,
    action_key="gerer",
    on_action=None,
):
    if action is None:
        # Sans action, Plasma Mobile ne fait rien quand on touche la
        # notification : celle par défaut ouvre l'interface.
        action, action_key, on_action = "Ouvrir", "default", open_app
    if dry_run:
        print(f"[notification] {summary} — {body} [action: {action}]", flush=True)
        return
    # Hors du fil de collecte : un barreur de notification ne retarde pas
    # l'échantillon suivant.
    threading.Thread(
        target=_send_notification,
        args=(summary, body, icon, urgency, action, action_key, on_action),
        daemon=True,
        name="notify-send",
    ).start()


_quota_alert_ids = []
_quota_alert_ids_lock = threading.Lock()


def _remember_alert_id(notification_id):
    if notification_id <= 0:
        return
    with _quota_alert_ids_lock:
        if notification_id not in _quota_alert_ids:
            _quota_alert_ids.append(notification_id)
        del _quota_alert_ids[:-16]


def _forget_alert_id(notification_id):
    with _quota_alert_ids_lock:
        try:
            _quota_alert_ids.remove(notification_id)
        except ValueError:
            pass


def close_notification(notification_id):
    """Ferme une notification de bureau par son identifiant (meilleur effort)."""
    try:
        notification_id = int(notification_id or 0)
    except (TypeError, ValueError):
        return
    if notification_id <= 0:
        return
    try:
        subprocess.run(
            [
                "gdbus",
                "call",
                "--session",
                "--dest",
                "org.freedesktop.Notifications",
                "--object-path",
                "/org/freedesktop/Notifications",
                "--method",
                "org.freedesktop.Notifications.CloseNotification",
                str(notification_id),
            ],
            check=False,
            timeout=2,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=notification_env(),
        )
    except (OSError, subprocess.SubprocessError):
        pass


def clear_quota_notifications():
    """Ferme les notifications de quota encore affichées (meilleur effort)."""
    with _quota_alert_ids_lock:
        ids = list(_quota_alert_ids)
        _quota_alert_ids.clear()
    for notification_id in ids:
        close_notification(notification_id)


def notification_argv(
    summary,
    body,
    icon=notifications.ICON,
    urgency="normal",
    action=None,
    action_key="gerer",
    id_fd=None,
):
    """Commande `notify-send` complète : action et identifiant compris."""
    args = notifications.base_argv(icon, urgency)
    if action:
        args.append(f"--action={action_key}={action}")
        if id_fd is not None:
            args.append(f"--id-fd={id_fd}")
    return args + [summary, body]


def _send_notification(summary, body, icon, urgency, action=None, action_key="gerer", on_action=None):
    if action:
        # --action implique --wait : le fil attend le clic sans bloquer le démon.
        # --id-fd transmet l'identifiant pour pouvoir fermer la notification.
        process = None
        read_fd = -1
        write_fd = -1
        try:
            read_fd, write_fd = os.pipe()
            os.set_inheritable(write_fd, True)
            process = subprocess.Popen(
                notification_argv(summary, body, icon, urgency, action, action_key, write_fd),
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                text=True,
                pass_fds=(write_fd,),
                env=notification_env(),
            )
        except OSError:
            process = None
        if process is not None:
            os.close(write_fd)
            write_fd = -1
            notification_id = 0
            try:
                with os.fdopen(read_fd, "r", encoding="utf-8", closefd=True) as reader:
                    read_fd = -1
                    line = reader.readline().strip()
                if line.isdigit():
                    notification_id = int(line)
            except (OSError, ValueError):
                notification_id = 0
            finally:
                if read_fd >= 0:
                    os.close(read_fd)
            if notification_id > 0:
                _remember_alert_id(notification_id)
            try:
                stdout, _ = process.communicate(timeout=86400)
            except (OSError, subprocess.SubprocessError):
                try:
                    process.kill()
                except OSError:
                    pass
                stdout = ""
            if notification_id > 0:
                _forget_alert_id(notification_id)
            if process.returncode == 0:
                if (stdout or "").strip() == action_key:
                    callback = on_action
                    if callback is None and action_key == "gerer":
                        callback = open_quota_page
                    if callback is not None:
                        try:
                            callback()
                        except Exception:
                            pass
                return
            # Serveur sans actions : repli sur une notification simple.
        elif write_fd >= 0:
            try:
                os.close(write_fd)
            except OSError:
                pass
    try:
        subprocess.run(
            notification_argv(summary, body, icon, urgency),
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
        # `_stopped` et non `_stop` : `Thread.join()` appelle `self._stop()`,
        # que l'évènement écraserait (TypeError au moment de rendre la main).
        self._stopped = threading.Event()

    def stop(self):
        self._stopped.set()

    def run(self):
        own_start = sockets.start_ticks(os.getpid()) or 0
        starts = {}
        last = {}
        owners_cache = {}
        last_sample = time.monotonic()
        while not self._stopped.is_set():
            started = time.monotonic()
            totals = sockets.read()
            wanted = {row[0] for row in totals if len(row) >= 3}
            owners = sockets.owners(wanted, owners_cache)
            window = {}
            by_interface = {}
            by_address = {}
            by_process = {}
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
                process_slot = by_process.setdefault((owner[0], owner[1], interface), [0, 0])
                process_slot[0] += delta[0]
                process_slot[1] += delta[1]
                if address:
                    peer = by_address.setdefault(address, [0, 0])
                    peer[0] += delta[0]
                    peer[1] += delta[1]
            last = {row[0]: (row[1], row[2]) for row in totals if len(row) >= 3}
            sampled_at = time.monotonic()
            sample_elapsed = max(sampled_at - last_sample, 0.0)
            last_sample = sampled_at
            process_lot = {
                key: (value[0], value[1]) for key, value in by_process.items()
            }
            if window:
                self.on_window(
                    {name: (value[0], value[1]) for name, value in window.items()},
                    {address: (value[0], value[1]) for address, value in by_address.items()},
                    {key: (value[0], value[1]) for key, value in by_interface.items()},
                    sample_elapsed,
                    app_by_pid=process_lot,
                )
            else:
                self.on_window({}, {}, {}, sample_elapsed, app_by_pid=process_lot)
            elapsed = time.monotonic() - started
            self._stopped.wait(max(SAMPLE_SECONDS - elapsed, 0.2))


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
        self.dry_run = dry_run
        self.debug = debug
        self._quota_state = quota_notify.load_state()
        self._quota_state_lock = threading.Lock()
        self._summary_generation = 0
        self._writer = writer.Writer()
        self._sharing_tracker = sharing.SharingTracker(writer=self._writer)
        # Lu dès le démarrage : les premières applications ne sont pas
        # classées « Hors Wi-Fi » avant le premier tick, et le résumé publié
        # par `_publish_prefs()` connaît déjà le réseau actif.
        self._ssid = lan.current_ssid()
        self._ssid_at = time.monotonic()
        self._wireless = lan.wireless_interfaces()
        self._address_interfaces = lan.interface_addresses()
        self._address_at = time.monotonic()
        self._address_retry_at = 0.0
        # Créé avant `_publish_prefs()` : le résumé de démarrage lit déjà le
        # jour courant dans les cellules en mémoire du tracker.
        self._traffic_tracker = traffic_store.TrafficTracker(writer=self._writer)
        self._publish_prefs()
        self.sampler = RateSampler(self.alerts.get("ignore_interfaces", ["lo"]))
        self._pending = {}
        self._lock = threading.Lock()
        self._known = cfg.load_known_apps()
        self._seeded = self._known is not None
        self._known = self._known or {}
        self._store = Store()
        self._started = time.monotonic()
        self._last_spike = 0.0
        self._above_samples = 0
        self._ssid_recorder = live.SsidRecorder()
        self._ssid_tracker = ssid_traffic.SsidTracker()
        # Octets par application en attente de la prochaine fenêtre du démon.
        self._app_pending = {}
        self._app_live_pending = {}
        self._app_live_elapsed = 0.0
        # Dernier lot de sockets par (PID, application, interface), pour le pic.
        self._last_socket_lot = []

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
        doc = prefs.publish_quota(self.config)
        self._quota_at = time.monotonic()
        self._evaluate_quota(doc)
        if not self.dry_run:
            self._update_summary(doc)

    def _evaluate_quota(self, doc):
        alerts = self.config.get("alerts") or {}
        with self._quota_state_lock:
            previous = quota_notify.normalize_state(self._quota_state)
            new_state, actions = quota_notify.evaluate(
                doc,
                previous,
                reminder_enabled=bool(alerts.get("quota_reminder", True)),
                alerts_enabled=bool(alerts.get("enabled", True)),
            )
            changed = new_state != previous
            period_changed = (
                bool(previous.get("key"))
                and bool(new_state.get("key"))
                and previous.get("key") != new_state.get("key")
            )
            if changed:
                self._quota_state = new_state
                try:
                    quota_notify.save_state(new_state)
                except OSError:
                    pass
        if period_changed:
            clear_quota_notifications()
        for action in actions:
            kind = action.get("type")
            if kind == "clear":
                clear_quota_notifications()
                continue
            event = action.get("event")
            if event:
                cfg.append_event(event)
            self._log(f"{quota_notify.label_for(kind)} : {action.get('body', '')}")
            notify(
                action.get("title", ""),
                action.get("body", ""),
                icon=action.get("icon", "network-monitor"),
                urgency=action.get("urgency", "normal"),
                dry_run=self.dry_run,
                action="Gérer",
            )

    def _today_network_totals(self, today):
        """Octets du jour par libellé réseau depuis `traffic.json`."""
        bucket = self._traffic_tracker.today_cells(today)
        excluded = set(self._sharing_tracker.exclude_interfaces())
        totals = {}
        for fact in bucket:
            if not isinstance(fact, dict):
                continue
            if fact.get("iface") in excluded:
                continue
            try:
                total = int(fact.get("rx") or 0) + int(fact.get("tx") or 0)
            except (TypeError, ValueError):
                continue
            if total <= 0:
                continue
            network = (
                str(fact.get("network") or "").strip() or traffic_store.NET_OFF_WIFI
            )
            totals[network] = totals.get(network, 0) + total
        return totals

    def _active_network(self):
        """Réseau actif déduit du SSID courant et de la route par défaut."""
        ssid, interface = self._current_ssid()
        try:
            _ip, gateway_iface = lan.gateway()
        except (OSError, subprocess.SubprocessError):
            gateway_iface = ""
        return active_network_label(
            ssid=ssid,
            ssid_interface=interface,
            gateway_iface=gateway_iface,
            wireless=self._wireless,
        )

    def _disable_summary(self):
        """Oublie le résumé courant, invalide un envoi en vol et le ferme."""
        with self._quota_state_lock:
            self._summary_generation = getattr(self, "_summary_generation", 0) + 1
            previous = int(self._quota_state.get("summary_id") or 0)
            if previous > 0:
                self._quota_state["summary_id"] = 0
                try:
                    quota_notify.save_state(self._quota_state)
                except OSError:
                    pass
        if previous > 0:
            close_notification(previous)

    def _update_summary(self, doc):
        if not self.alerts.get("summary_notification", True):
            self._disable_summary()
            return
        now = datetime.now().astimezone()
        today = now.date().isoformat()
        active_network = self._active_network()
        totals = self._today_network_totals(today)
        active_bytes = totals.get(active_network, 0)
        mobile = totals.get(traffic_store.NET_MOBILE, 0)
        shared = self._sharing_tracker.today_total(now.date())
        body = quota_notify.summary_body(
            doc,
            active_network,
            active_bytes,
            mobile,
            now.strftime("%H:%M"),
            shared,
            shared_error=self._sharing_tracker.error,
        )
        if self.dry_run:
            print(f"[notification] {quota_notify.SUMMARY_TITLE} — {body}", flush=True)
            return
        with self._quota_state_lock:
            generation = getattr(self, "_summary_generation", 0)
        threading.Thread(
            target=self._send_summary,
            args=(body, generation),
            daemon=True,
            name="notify-summary",
        ).start()

    def _send_summary(self, body, generation=None):
        with self._quota_state_lock:
            current_generation = getattr(self, "_summary_generation", 0)
            if generation is None:
                generation = current_generation
            if generation != current_generation:
                return
            previous = int(self._quota_state.get("summary_id") or 0)
        command = notifications.base_argv(notifications.ICON, "low") + [
            "--expire-time=0",
            "--print-id",
        ]
        if previous > 0:
            command.append(f"--replace-id={previous}")
        command.extend([quota_notify.SUMMARY_TITLE, body])
        try:
            result = subprocess.run(
                command,
                capture_output=True,
                text=True,
                timeout=5,
                check=False,
                env=notification_env(),
            )
            if result.returncode != 0 and previous > 0:
                # Serveur sans --replace-id : nouvelle notification à la place.
                fallback = [
                    item for item in command if not item.startswith("--replace-id=")
                ]
                result = subprocess.run(
                    fallback,
                    capture_output=True,
                    text=True,
                    timeout=5,
                    check=False,
                    env=notification_env(),
                )
        except (OSError, subprocess.SubprocessError):
            return
        if result.returncode != 0:
            return
        new_id = 0
        for line in reversed(result.stdout.splitlines()):
            line = line.strip()
            if line.isdigit():
                new_id = int(line)
                break
        if new_id <= 0:
            return
        stale = False
        with self._quota_state_lock:
            if generation != getattr(self, "_summary_generation", 0):
                # Le réglage a été coupé pendant l'envoi : ne pas garder une
                # notification orpheline ni écraser l'état remis à zéro.
                stale = True
            elif new_id != int(self._quota_state.get("summary_id") or 0):
                self._quota_state["summary_id"] = new_id
                try:
                    quota_notify.save_state(self._quota_state)
                except OSError:
                    pass
        if stale:
            close_notification(new_id)

    # --- collecte -----------------------------------------------------
    def _interface_for_local(self, address):
        if not address:
            return ""
        canonical = lan.canonical_address(address)
        if not canonical or canonical in ("0.0.0.0", "::"):
            return ""
        interface = lan.interface_for_address(address, self._address_interfaces)
        if interface:
            return interface
        # Une adresse locale réelle inconnue peut venir d'un bail ou d'une
        # interface qui vient de changer : relire la table sans attendre les 60 s.
        now = time.monotonic()
        if now - self._address_retry_at < ADDRESS_RETRY_SECONDS:
            return ""
        self._address_retry_at = now
        self._address_interfaces = lan.interface_addresses()
        self._address_at = now
        return lan.interface_for_address(address, self._address_interfaces)

    def _ignored_interfaces(self):
        """Interfaces ignorées, partage Wi-Fi et interfaces virtuelles, hors quota.

        Les ponts de conteneurs et les tunnels recopient des octets déjà
        comptés sur le lien physique : ils ne doivent entrer ni dans
        `traffic.json`, ni dans `ssid.json`, ni dans `app-totals.json`.
        """
        return (
            set(self.sampler.ignore)
            | set(self._sharing_tracker.exclude_interfaces())
            | set(lan.virtual_interfaces())
        )

    def on_window(
        self,
        window,
        by_address=None,
        app_by_interface=None,
        sample_elapsed=0.0,
        app_by_pid=None,
    ):
        """Enregistre le trafic de la fenêtre, puis cherche les nouvelles apps."""
        ssid, ssid_interface = self._ssid
        ignored = self._ignored_interfaces()
        if app_by_pid is not None:
            lot = []
            for key, pair in app_by_pid.items():
                try:
                    pid, name, interface = key
                    pid = int(pid)
                    rx, tx = int(pair[0]), int(pair[1])
                except (TypeError, ValueError, IndexError):
                    continue
                if pid <= 0 or not name or name in self._excluded:
                    continue
                if rx + tx <= 0:
                    continue
                if interface and interface in ignored:
                    continue
                lot.append((pid, name, rx, tx))
            with self._lock:
                self._last_socket_lot = lot
        live_cells = app_cells_by_interface(
            app_by_interface,
            ssid=ssid,
            ssid_interface=ssid_interface,
            wireless=self._wireless,
            include_unknown=True,
            ignore=ignored,
        )
        attributed_cells = app_bytes_by_interface(app_by_interface, ignore=ignored)
        with self._lock:
            self._app_live_elapsed += max(float(sample_elapsed), 0.0)
            for key, (inbound, outbound) in live_cells.items():
                if key[0] in self._excluded:
                    continue
                slot = self._app_live_pending.setdefault(key, [0, 0])
                slot[0] += inbound
                slot[1] += outbound
            for (name, iface), (inbound, outbound) in attributed_cells.items():
                if name in self._excluded:
                    continue
                slot = self._app_pending.setdefault((name, iface), [0, 0])
                slot[0] += inbound
                slot[1] += outbound

        dropped = ignored_app_bytes(app_by_interface, ignored)
        # Une socket sans interface résolue n'entre pas dans les cellules de
        # traffic.json (include_unknown=False) : elle ne doit pas non plus
        # compter dans app-totals.json, sinon les deux magasins divergent.
        unresolved = {}
        for key, pair in (app_by_interface or {}).items():
            try:
                name, interface = key
                rx, tx = int(pair[0]), int(pair[1])
            except (TypeError, ValueError, IndexError):
                continue
            if interface or not name or name in self._excluded:
                continue
            slot = unresolved.setdefault(name, [0, 0])
            slot[0] += max(rx, 0)
            slot[1] += max(tx, 0)
        for name, (inbound, outbound) in window.items():
            if name in self._excluded:
                continue
            drop_rx, drop_tx = dropped.get(name, (0, 0))
            unknown_rx, unknown_tx = unresolved.get(name, (0, 0))
            inbound = max(inbound - drop_rx - unknown_rx, 0)
            outbound = max(outbound - drop_tx - unknown_tx, 0)
            if inbound + outbound:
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
            doc = prefs.publish_quota(self.config)
            self._quota_at = time.monotonic()
            self._evaluate_quota(doc)
            self._update_summary(doc)
        # Les débits en direct sont publiés même si les alertes sont coupées.
        rx, tx, dt = self.sampler.sample()
        ssid, ssid_interface = self._current_ssid()
        self._sharing_tracker.record(self.sampler.rates, dt, moment=time.time())
        ignored = self._ignored_interfaces()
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
                exclude_interfaces=ignored,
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
                exclude_interfaces=ignored,
            )

        # Persistance demandée depuis le fil principal : le fil d'échantillonnage
        # ne fait que du calcul mémoire, l'écriture disque va au fil d'écriture.
        self._store.save(writer=self._writer)

        if not self.alerts.get("enabled", True):
            return
        ignored = self._ignored_interfaces()
        spike_rates = {
            name: pair
            for name, pair in self.sampler.rates.items()
            if name not in ignored
        }
        spike_rx = sum(max(float(pair[0]), 0.0) for pair in spike_rates.values())
        spike_tx = sum(max(float(pair[1]), 0.0) for pair in spike_rates.values())
        threshold = float(self.alerts.get("spike_mb_per_s", 3.0)) * 1024 * 1024
        if threshold > 0 and (spike_rx + spike_tx) >= threshold:
            self._above_samples += 1
        else:
            self._above_samples = 0

        needed = max(int(self.alerts.get("spike_samples", 2)), 1)
        cooldown = float(self.alerts.get("cooldown_s", 300))
        if self._above_samples >= needed and (time.monotonic() - self._last_spike) >= cooldown:
            self._alert_spike(spike_rx, spike_tx)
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

    def _top_socket_process(self):
        with self._lock:
            lot = list(self._last_socket_lot)
        if not lot:
            return None
        return max(lot, key=lambda item: (item[2] + item[3], item[1], -item[0]))

    def _process_actionable(self, pid, expected_start):
        if pid <= 1 or pid == os.getpid() or expected_start is None:
            return False
        owner = sockets.process_uid(pid)
        return owner is not None and owner != 0 and owner == os.getuid()

    def _stop_alert_process(self, pid, name, expected_start):
        ok, message = sockets.stop_process(pid, expected_start=expected_start)
        self._log(f"arrêt de {name} (PID {pid}) : {message}")
        notify(
            "Arrêt demandé" if ok else "Arrêt refusé",
            f"{name} (PID {pid}) : {message}",
            icon="network-monitor",
            dry_run=self.dry_run,
        )
        return ok

    def _alert_spike(self, rx, tx):
        threshold = float(self.alerts.get("spike_mb_per_s", 0))
        process = self._top_socket_process()
        lines = [
            f"↓ {fmt_rate(rx)} · ↑ {fmt_rate(tx)} (seuil {threshold:.1f} Mo/s)".replace(".", ",")
        ]
        event = {
            "ts": now_iso(),
            "type": "spike",
            "down_bps": round(rx),
            "up_bps": round(tx),
            "threshold_mb_s": self.alerts.get("spike_mb_per_s"),
            "attribution": "unknown",
        }
        action = None
        action_key = "gerer"
        on_action = None
        if process is not None:
            pid, name, _process_rx, _process_tx = process
            expected_start = sockets.start_ticks(pid)
            event["app"] = name
            event["pid"] = pid
            event["attribution"] = "socket"
            lines.append(f"Principal contributeur : {name} (PID {pid})")
            if self._process_actionable(pid, expected_start):
                action = f"Arrêter {name}"
                action_key = "stop"
                on_action = lambda: self._stop_alert_process(pid, name, expected_start)
        else:
            lines.append("Attribution : non attribuée")
        cfg.append_event(event)
        self._log(f"pic de trafic ↓ {fmt_rate(rx)} ↑ {fmt_rate(tx)}")
        kwargs = {
            "icon": "network-monitor",
            "dry_run": self.dry_run,
        }
        if action:
            kwargs["action"] = action
            kwargs["action_key"] = action_key
            kwargs["on_action"] = on_action
        notify("Pic de trafic réseau", "\n".join(lines), **kwargs)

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
            icon="network-monitor",
            dry_run=self.dry_run,
        )

    def _log(self, message):
        if self.debug:
            print(f"{now_iso()}  {message}", flush=True)

    def _warn(self, message):
        """Écrit toujours : atterrit dans le journal systemd, même sans --debug."""
        print(f"{now_iso()}  attention : {message}", flush=True)

    def run(self, duration=None):
        # vnstat (sous-processus jusqu'à 10 s) résolu une seule fois, avant que
        # le fil d'échantillonnage ne démarre.
        self._store.prime_start()
        reader = SocketTrafficReader(self.on_window, self._interface_for_local)
        reader.start()
        self._log("démon d'alertes démarré")
        if not notifications.available() and not self.dry_run:
            self._warn(notifications.missing_reason())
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
            self._sharing_tracker.flush()
            self._store.flush(writer=self._writer)
            prefs.publish_quota(self.config)
            # Vide la file et attend les écritures en cours avant de rendre la main.
            self._writer.close()
            self._log("démon d'alertes arrêté")


def main(argv=None):
    parser = argparse.ArgumentParser(prog="network-monitor-companion alertd", description="Alertes réseau Network Monitor")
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
