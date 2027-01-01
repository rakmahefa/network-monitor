import json
import os
import tempfile
import threading
import unittest
from datetime import datetime
from pathlib import Path
from unittest import mock

from network_monitor import alertd, contract, lan, sockets, store as store_mod, traffic_store, writer


class AppNetworkAttributionTests(unittest.TestCase):
    def test_same_app_on_wifi_and_ethernet_keeps_both_networks(self):
        addresses = lan.parse_interface_addresses(
            "2: wlan0 inet 192.168.1.20/24 scope global wlan0\n"
            "3: eth0 inet 10.0.0.20/24 scope global eth0\n"
        )
        output = """ESTAB 0 0 192.168.1.20:40000 203.0.113.10:443 users:(\"firefox\",pid=1,fd=3) ino:10
 cubic bytes_sent:20 bytes_received:120
ESTAB 0 0 10.0.0.20:40001 203.0.113.11:443 users:(\"firefox\",pid=1,fd=4) ino:11
 cubic bytes_sent:4 bytes_received:80
"""
        app_by_interface = {}
        for _inode, rx, tx, local, _peer in sockets.parse_ss(output):
            interface = lan.interface_for_address(local, addresses)
            self.assertTrue(interface)
            slot = app_by_interface.setdefault(("firefox", interface), [0, 0])
            slot[0] += rx
            slot[1] += tx

        cells = alertd.app_cells_by_interface(
            app_by_interface,
            ssid="Maison 5G",
            ssid_interface="wlan0",
            wireless=["wlan0"],
        )
        self.assertEqual(
            cells,
            {
                ("firefox", "Maison 5G", "wlan0"): (120, 20),
                ("firefox", "Hors Wi-Fi", "eth0"): (80, 4),
            },
        )

        with tempfile.TemporaryDirectory() as temp:
            tracker = traffic_store.TrafficTracker(
                path=Path(temp) / "traffic.json", save_seconds=0.0
            )
            doc = tracker.record(
                {"wlan0": (100.0, 10.0), "eth0": (50.0, 5.0)},
                elapsed=2.0,
                ssid="Maison 5G",
                ssid_interface="wlan0",
                wireless=["wlan0"],
                apps=alertd.app_bytes_by_interface(app_by_interface),
                moment=datetime(2026, 12, 18, 14).timestamp(),
            )

        self.assertEqual(
            doc["hours"]["2026-12-18T14"],
            [
                {"app": "Non attribué", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 20, "tx": 6},
                {"app": "Non attribué", "network": "Maison 5G", "iface": "wlan0", "rx": 80, "tx": 0},
                {"app": "firefox", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 80, "tx": 4},
                {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 120, "tx": 20},
            ],
        )

    def test_app_bytes_by_interface_drops_ignored_and_unresolved_sockets(self):
        cells = alertd.app_bytes_by_interface(
            {
                ("firefox", "wlan0"): (100, 10),
                ("firefox", "tun0"): (900, 90),
                ("code", ""): (5, 5),
            },
            ignore=("tun0",),
        )
        self.assertEqual(cells, {("firefox", "wlan0"): (100, 10)})

    def test_network_change_between_socket_window_and_tick_does_not_double_count(self):
        app_by_interface = {("firefox", "wlan0"): (1000, 0)}
        # Fenêtre socket lue quand « Maison » était le réseau actif.
        cells = alertd.app_bytes_by_interface(app_by_interface)
        with tempfile.TemporaryDirectory() as temp:
            tracker = traffic_store.TrafficTracker(
                path=Path(temp) / "traffic.json", save_seconds=0.0
            )
            # Le tick relit le SSID : « Bureau » est le réseau de la fenêtre.
            doc = tracker.record(
                {"wlan0": (1000.0, 0.0)},
                elapsed=1.0,
                ssid="Bureau",
                ssid_interface="wlan0",
                wireless=["wlan0"],
                apps=cells,
                moment=datetime(2026, 12, 31, 19).timestamp(),
            )
        recorded = doc["hours"]["2026-12-31T19"]
        self.assertEqual(
            recorded,
            [{"app": "firefox", "network": "Bureau", "iface": "wlan0", "rx": 1000, "tx": 0}],
        )
        # 1000 octets mesurés sur wlan0, 1000 octets dans traffic.json.
        self.assertEqual(sum(cell["rx"] + cell["tx"] for cell in recorded), 1000)


class MobileSummaryTotalsTests(unittest.TestCase):
    def test_ignored_and_sharing_interfaces_are_dropped_from_app_cells(self):
        app_by_interface = {
            ("firefox", "wlan0"): (100, 10),
            ("firefox", "tun0"): (900, 90),
            ("firefox", "ap0"): (500, 50),
        }
        cells = alertd.app_cells_by_interface(
            app_by_interface,
            ssid="Maison 5G",
            ssid_interface="wlan0",
            wireless=["wlan0"],
            include_unknown=True,
            ignore=("tun0", "ap0"),
        )
        self.assertEqual(cells, {("firefox", "Maison 5G", "wlan0"): (100, 10)})

    def test_today_totals_separate_mobile_from_other_networks(self):
        doc = {
            "days": {
                "2026-12-18": [
                    {"app": "a", "network": "Données mobiles", "iface": "wwan0", "rx": 100, "tx": 20},
                    {"app": "a", "network": "Maison", "iface": "wlan0", "rx": 10, "tx": 1},
                    {"app": "a", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 5, "tx": 0},
                ]
            }
        }
        with (
            mock.patch.object(alertd, "Store", return_value=_RecordingStore()),
            mock.patch.object(alertd.prefs, "publish_tracking"),
            mock.patch.object(alertd.prefs, "publish_quota"),
            mock.patch.object(alertd.lan, "current_ssid", return_value=("", "")),
            mock.patch.object(alertd.lan, "wireless_interfaces", return_value=[]),
            mock.patch.object(alertd.lan, "interface_addresses", return_value={}),
        ):
            daemon = alertd.AlertDaemon(dry_run=True)
            try:
                with (
                    mock.patch.object(traffic_store, "read", return_value=doc),
                    mock.patch.object(
                        daemon._sharing_tracker, "exclude_interfaces", return_value=()
                    ),
                ):
                    totals = daemon._today_network_totals("2026-12-18")
            finally:
                daemon._writer.close()
        self.assertEqual(
            totals,
            {"Données mobiles": 120, "Maison": 11, "Hors Wi-Fi": 5},
        )


    def test_today_totals_use_loaded_tracker_without_rereading(self):
        cells = [
            {"app": "a", "network": "Données mobiles", "iface": "wwan0", "rx": 100, "tx": 20},
            {"app": "a", "network": "Maison", "iface": "wlan0", "rx": 10, "tx": 1},
            {"app": "a", "network": "Maison", "iface": "ap0", "rx": 70, "tx": 0},
        ]
        with (
            mock.patch.object(alertd, "Store", return_value=_RecordingStore()),
            mock.patch.object(alertd.prefs, "publish_tracking"),
            mock.patch.object(alertd.prefs, "publish_quota"),
            mock.patch.object(alertd.lan, "current_ssid", return_value=("", "")),
            mock.patch.object(alertd.lan, "wireless_interfaces", return_value=[]),
            mock.patch.object(alertd.lan, "interface_addresses", return_value={}),
        ):
            daemon = alertd.AlertDaemon(dry_run=True)
            try:
                tracker = daemon._traffic_tracker
                tracker.days = {"2026-12-18": cells}
                tracker._loaded = True
                with (
                    mock.patch.object(
                        traffic_store,
                        "read",
                        side_effect=AssertionError("traffic.json relu"),
                    ),
                    mock.patch.object(
                        daemon._sharing_tracker,
                        "exclude_interfaces",
                        return_value=("ap0",),
                    ),
                ):
                    totals = daemon._today_network_totals("2026-12-18")
            finally:
                daemon._writer.close()
        self.assertEqual(totals, {"Données mobiles": 120, "Maison": 11})


class ActiveNetworkLabelTests(unittest.TestCase):
    def test_priority_matches_selection(self):
        label = alertd.active_network_label
        self.assertEqual(
            label("Maison 5G", "wlan0", "wlan0", ["wlan0"]), "Maison 5G"
        )
        # Wi-Fi associé mais route Ethernet : ce n'est pas le réseau actif.
        self.assertEqual(
            label("Maison 5G", "wlan0", "eth0", ["wlan0"]), "Hors Wi-Fi"
        )
        self.assertEqual(
            label("", "", "wlan0", ["wlan0"]), "SSID masqué"
        )
        self.assertEqual(
            label("", "", "wwan0", ["wlan0"]), "Données mobiles"
        )
        self.assertEqual(label("", "", "eth0", ["wlan0"]), "Hors Wi-Fi")
        # Sans route connue, un SSID lisible reste le réseau actif.
        self.assertEqual(label("Maison 5G", "wlan0", "", []), "Maison 5G")
        self.assertEqual(label("", "", "", []), "Hors Wi-Fi")


class StartupSummaryTests(unittest.TestCase):
    def test_startup_publishes_summary_with_ssid_state_initialized(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            config = {
                "alerts": {
                    "enabled": True,
                    "summary_notification": True,
                    "notify_new_apps": True,
                    "quota_reminder": True,
                    "ignore_interfaces": ["lo"],
                },
                "devices": {"refresh_s": 30},
                "tracking": {"excluded_apps": []},
                "quota": {
                    "enabled": False,
                    "bytes": 0,
                    "period": "month",
                    "start": "",
                    "end": "",
                    "interface": "",
                },
            }
            with (
                mock.patch.object(alertd, "Store", return_value=_RecordingStore()),
                mock.patch.object(alertd.prefs, "publish_tracking"),
                mock.patch.object(alertd.prefs, "publish_quota", return_value={}),
                mock.patch.object(
                    alertd.lan, "current_ssid", return_value=("MANOA_5G", "wlp0s20f3")
                ),
                mock.patch.object(
                    alertd.lan, "wireless_interfaces", return_value=["wlp0s20f3"]
                ),
                mock.patch.object(alertd.lan, "interface_addresses", return_value={}),
                mock.patch.object(
                    alertd.lan, "gateway", return_value=(None, "wlp0s20f3")
                ),
                mock.patch.object(
                    alertd.traffic_store, "read", side_effect=OSError("absent")
                ),
                mock.patch.object(alertd.cfg, "CONFIG_FILE", base / "config.json"),
                mock.patch.object(alertd.cfg, "EVENTS_FILE", base / "events.jsonl"),
                mock.patch.object(alertd.cfg, "STATE_DIR", base),
                mock.patch.object(alertd.cfg, "load_config", return_value=config),
                mock.patch.object(alertd.cfg, "load_known_apps", return_value={}),
                mock.patch.object(alertd.threading, "Thread") as thread,
            ):
                daemon = alertd.AlertDaemon(dry_run=False)
                try:
                    self.assertEqual(daemon._ssid, ("MANOA_5G", "wlp0s20f3"))
                    self.assertEqual(daemon._wireless, ["wlp0s20f3"])
                    summary_calls = [
                        call
                        for call in thread.call_args_list
                        if call.kwargs.get("name") == "notify-summary"
                    ]
                    self.assertEqual(len(summary_calls), 1)
                    self.assertIn(
                        "MANOA_5G : 0 o", summary_calls[0].kwargs["args"][0]
                    )
                    thread.return_value.start.assert_called()
                finally:
                    daemon._writer.close()


class SpikeAlertTests(unittest.TestCase):
    def daemon(self, temp):
        events = Path(temp) / "events.jsonl"
        events.write_text("", encoding="utf-8")
        patches = [
            mock.patch.object(alertd, "Store", return_value=mock.MagicMock()),
            mock.patch.object(alertd.prefs, "publish_tracking"),
            mock.patch.object(alertd.prefs, "publish_quota", return_value={}),
            mock.patch.object(alertd.lan, "current_ssid", return_value=("", "")),
            mock.patch.object(alertd.lan, "wireless_interfaces", return_value=[]),
            mock.patch.object(alertd.lan, "interface_addresses", return_value={}),
            mock.patch.object(alertd.cfg, "EVENTS_FILE", events),
            mock.patch.object(alertd.cfg, "STATE_DIR", Path(temp)),
        ]
        stack = []
        for patch in patches:
            stack.append(patch)
            patch.start()
        try:
            return alertd.AlertDaemon(dry_run=True), events, stack
        except Exception:
            for patch in reversed(stack):
                patch.stop()
            raise

    def test_socket_attribution_and_stop_action(self):
        with tempfile.TemporaryDirectory() as temp:
            daemon, events, stack = self.daemon(temp)
            try:
                daemon._last_socket_lot = [(4321, "firefox", 900, 100)]
                with (
                    mock.patch.object(alertd.sockets, "start_ticks", return_value=42),
                    mock.patch.object(alertd.sockets, "process_uid", return_value=1000),
                    mock.patch.object(alertd.os, "getuid", return_value=1000),
                    mock.patch.object(alertd, "notify") as notify,
                ):
                    daemon._alert_spike(2 * 1024 * 1024, 512 * 1024)
                event = json.loads(events.read_text(encoding="utf-8").splitlines()[0])
                self.assertEqual(event["app"], "firefox")
                self.assertEqual(event["pid"], 4321)
                self.assertEqual(event["attribution"], "socket")
                self.assertEqual(event["threshold_mb_s"], 3.0)
                body = notify.call_args.args[1]
                lines = body.splitlines()
                self.assertIn("↓", lines[0])
                self.assertIn("seuil 3,0 Mo/s", lines[0])
                self.assertEqual(lines[1], "Principal contributeur : firefox (PID 4321)")
                kwargs = notify.call_args.kwargs
                self.assertEqual(kwargs["action"], "Arrêter firefox")
                self.assertEqual(kwargs["action_key"], "stop")
                callback = kwargs["on_action"]

                with (
                    mock.patch.object(
                        alertd.sockets, "stop_process", return_value=(True, "arrêt demandé")
                    ) as stop,
                    mock.patch.object(alertd, "notify") as result,
                ):
                    callback()
                stop.assert_called_once_with(4321, expected_start=42)
                self.assertEqual(result.call_args.args[0], "Arrêt demandé")
                self.assertIn("firefox (PID 4321) : arrêt demandé", result.call_args.args[1])
            finally:
                daemon._writer.close()
                for patch in reversed(stack):
                    patch.stop()

    def test_unknown_or_non_actionable_attribution(self):
        with tempfile.TemporaryDirectory() as temp:
            daemon, events, stack = self.daemon(temp)
            try:
                with mock.patch.object(alertd, "notify") as notify:
                    daemon._alert_spike(1024 * 1024, 0)
                event = json.loads(events.read_text(encoding="utf-8").splitlines()[0])
                self.assertEqual(event["attribution"], "unknown")
                self.assertNotIn("app", event)
                self.assertNotIn("pid", event)
                body = notify.call_args.args[1]
                self.assertEqual(body.splitlines()[1], "Attribution : non attribuée")
                self.assertNotIn("action", notify.call_args.kwargs)

                daemon._last_socket_lot = [(999, "systemd", 50, 0)]
                with (
                    mock.patch.object(alertd.sockets, "start_ticks", return_value=7),
                    mock.patch.object(alertd.sockets, "process_uid", return_value=0),
                    mock.patch.object(alertd, "notify") as notify,
                ):
                    daemon._alert_spike(1024 * 1024, 0)
                self.assertEqual(
                    notify.call_args.args[1].splitlines()[1],
                    "Principal contributeur : systemd (PID 999)",
                )
                self.assertNotIn("action", notify.call_args.kwargs)
            finally:
                daemon._writer.close()
                for patch in reversed(stack):
                    patch.stop()

    def test_on_window_keeps_process_lot_on_spike_perimeter(self):
        fake = _RecordingStore()
        with (
            mock.patch.object(alertd, "Store", return_value=fake),
            mock.patch.object(alertd.prefs, "publish_tracking"),
            mock.patch.object(alertd.prefs, "publish_quota"),
            mock.patch.object(alertd.lan, "current_ssid", return_value=("Maison 5G", "wlan0")),
            mock.patch.object(alertd.lan, "wireless_interfaces", return_value=["wlan0"]),
            mock.patch.object(alertd.lan, "interface_addresses", return_value={}),
        ):
            daemon = alertd.AlertDaemon(
                dry_run=True, overrides={"ignore_interfaces": ["lo", "tun0"]}
            )
            try:
                with mock.patch.object(
                    daemon._sharing_tracker, "exclude_interfaces", return_value=("ap0",)
                ):
                    daemon.on_window(
                        {"firefox": (100, 10)},
                        {},
                        {},
                        1.0,
                        app_by_pid={
                            (111, "firefox", "wlan0"): (100, 10),
                            (222, "firefox", "tun0"): (50, 5),
                            (333, "code", "ap0"): (40, 4),
                        },
                    )
                self.assertEqual(
                    daemon._last_socket_lot,
                    [(111, "firefox", 100, 10)],
                )
            finally:
                daemon._writer.close()


class SocketTrafficReaderTests(unittest.TestCase):
    def test_reader_forwards_lot_by_pid(self):
        captured = {}
        reader = None

        def on_window(window, by_address, by_interface, elapsed, app_by_pid=None):
            captured["app_by_pid"] = app_by_pid
            reader.stop()

        reader = alertd.SocketTrafficReader(
            on_window, interface_for_local=lambda _address: "wlan0"
        )
        own_pid = os.getpid()
        with (
            mock.patch.object(
                sockets,
                "read",
                return_value=[(10, 100, 50, "192.168.1.2", "203.0.113.1")],
            ),
            mock.patch.object(sockets, "owners", return_value={10: (999, "firefox")}),
            mock.patch.object(
                sockets,
                "start_ticks",
                side_effect=lambda pid: 10 if pid == own_pid else 20,
            ),
        ):
            reader.run()
        self.assertEqual(
            captured["app_by_pid"],
            {(999, "firefox", "wlan0"): (100, 50)},
        )

class _RecordingStore:
    """Store minimal : enregistre les ajouts et interdit toute écriture."""

    def __init__(self):
        self.added = []
        self.ips = []

    def add(self, name, rx, tx):
        self.added.append((name, rx, tx))

    def add_ip(self, address, rx, tx):
        self.ips.append((address, rx, tx))

    def save(self, *args, **kwargs):
        raise AssertionError("on_window ne doit pas persister")


class DeferredWriteTests(unittest.TestCase):
    def test_on_window_never_persists(self):
        fake = _RecordingStore()
        with (
            mock.patch.object(alertd, "Store", return_value=fake),
            mock.patch.object(alertd.prefs, "publish_tracking"),
            mock.patch.object(alertd.prefs, "publish_quota"),
            mock.patch.object(alertd.lan, "current_ssid", return_value=("Maison 5G", "wlan0")),
            mock.patch.object(alertd.lan, "wireless_interfaces", return_value=["wlan0"]),
            mock.patch.object(alertd.lan, "interface_addresses", return_value={}),
        ):
            daemon = alertd.AlertDaemon(dry_run=True)
            try:
                daemon.on_window(
                    {"firefox": (100, 10)},
                    {"203.0.113.5": (10, 1)},
                    {("firefox", "wlan0"): (100, 10)},
                    1.0,
                )
            finally:
                daemon._writer.close()
        self.assertEqual(fake.added, [("firefox", 100, 10)])
        self.assertEqual(fake.ips, [("203.0.113.5", 10, 1)])

    def test_on_window_drops_ignored_and_sharing_interfaces(self):
        fake = _RecordingStore()
        with (
            mock.patch.object(alertd, "Store", return_value=fake),
            mock.patch.object(alertd.prefs, "publish_tracking"),
            mock.patch.object(alertd.prefs, "publish_quota"),
            mock.patch.object(alertd.lan, "current_ssid", return_value=("Maison 5G", "wlan0")),
            mock.patch.object(alertd.lan, "wireless_interfaces", return_value=["wlan0"]),
            mock.patch.object(alertd.lan, "interface_addresses", return_value={}),
        ):
            daemon = alertd.AlertDaemon(
                dry_run=True, overrides={"ignore_interfaces": ["lo", "tun0"]}
            )
            try:
                with mock.patch.object(
                    daemon._sharing_tracker, "exclude_interfaces", return_value=("ap0",)
                ):
                    daemon.on_window(
                        {"firefox": (1500, 150), "code": (20, 2)},
                        {},
                        {
                            ("firefox", "wlan0"): (100, 10),
                            ("firefox", "tun0"): (900, 90),
                            ("firefox", "ap0"): (500, 50),
                            ("code", "eth0"): (20, 2),
                        },
                        1.0,
                    )
                # Les cellules retenues sont lues avant la remise à zéro du tick.
                self.assertEqual(
                    daemon._app_pending,
                    {("firefox", "wlan0"): [100, 10], ("code", "eth0"): [20, 2]},
                )
                self.assertEqual(
                    daemon._app_live_pending,
                    {
                        ("firefox", "Maison 5G", "wlan0"): [100, 10],
                        ("code", "Hors Wi-Fi", "eth0"): [20, 2],
                    },
                )
            finally:
                daemon._writer.close()
        # app-totals.json ne compte pas les octets des interfaces exclues.
        self.assertEqual(fake.added, [("firefox", 100, 10), ("code", 20, 2)])

    def test_on_window_skips_unresolved_interface_bytes_like_traffic_json(self):
        fake = _RecordingStore()
        with (
            mock.patch.object(alertd, "Store", return_value=fake),
            mock.patch.object(alertd.prefs, "publish_tracking"),
            mock.patch.object(alertd.prefs, "publish_quota"),
            mock.patch.object(alertd.lan, "current_ssid", return_value=("Maison 5G", "wlan0")),
            mock.patch.object(alertd.lan, "wireless_interfaces", return_value=["wlan0"]),
            mock.patch.object(alertd.lan, "interface_addresses", return_value={}),
        ):
            daemon = alertd.AlertDaemon(dry_run=True)
            try:
                daemon.on_window(
                    {"firefox": (600, 60), "java": (300, 30)},
                    {},
                    {
                        ("firefox", "wlan0"): (100, 10),
                        ("firefox", ""): (500, 50),
                        ("java", ""): (300, 30),
                    },
                    1.0,
                )
                self.assertEqual(daemon._app_pending, {("firefox", "wlan0"): [100, 10]})
            finally:
                daemon._writer.close()
        # Les octets sans interface restent dans « Non attribué » de traffic.json.
        self.assertEqual(fake.added, [("firefox", 100, 10)])

    def test_store_save_writer_runs_off_caller_thread(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            threads = []
            real = contract.atomic_write

            def spy(path, doc, compact=False):
                threads.append(threading.current_thread().name)
                return real(path, doc, compact=compact)

            with (
                mock.patch.object(store_mod, "TOTALS_FILE", base / "app-totals.json"),
                mock.patch.object(store_mod, "DAYS_FILE", base / "app-days.json"),
                mock.patch.object(contract, "atomic_write", side_effect=spy),
            ):
                store = store_mod.Store(
                    hours_path=base / "app-hours.json",
                    ips_path=base / "ip-hours.json",
                )
                store.start = (0, 0)
                store.add("firefox", 10, 2)
                state_writer = writer.Writer()
                store.save(force_hours=True, writer=state_writer)
                state_writer.close()

            self.assertTrue((base / "app-hours.json").exists())
            self.assertEqual(threads, ["state-writer"] * 3)

    def test_traffic_tracker_writes_on_writer_thread(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "traffic.json"
            threads = []
            real = contract.atomic_write_text

            def spy(write_path, text):
                threads.append(threading.current_thread().name)
                return real(write_path, text)

            with mock.patch.object(contract, "atomic_write_text", side_effect=spy):
                state_writer = writer.Writer()
                tracker = traffic_store.TrafficTracker(
                    path=path, save_seconds=0.0, writer=state_writer
                )
                doc = tracker.record({"eth0": (10.0, 0.0)}, elapsed=1.0, force=True)
                state_writer.close()

            self.assertTrue(path.exists())
            self.assertEqual(traffic_store.read(path), doc)
            self.assertEqual(threads, ["state-writer"])

    def test_interface_for_local_refreshes_unknown_address_at_most_every_5s(self):
        with (
            mock.patch.object(alertd, "Store", return_value=_RecordingStore()),
            mock.patch.object(alertd.prefs, "publish_tracking"),
            mock.patch.object(alertd.prefs, "publish_quota"),
            mock.patch.object(alertd.lan, "current_ssid", return_value=("Maison 5G", "wlan0")),
            mock.patch.object(alertd.lan, "wireless_interfaces", return_value=["wlan0"]),
            mock.patch.object(alertd.lan, "interface_addresses", return_value={}),
        ):
            daemon = alertd.AlertDaemon(dry_run=True)
            try:
                daemon._address_retry_at = 900.0
                refreshed = {"192.168.0.26": "wlp0s20f3"}
                with (
                    mock.patch.object(
                        alertd.lan, "interface_addresses", return_value=refreshed
                    ) as addresses,
                    mock.patch.object(alertd.time, "monotonic", return_value=1000.0),
                ):
                    self.assertEqual(
                        daemon._interface_for_local("::ffff:192.168.0.26"), "wlp0s20f3"
                    )
                    addresses.assert_called_once()
                    # Même inconnue, dans la fenêtre de 5 s : pas de nouvelle lecture.
                    self.assertEqual(daemon._interface_for_local("10.9.8.7"), "")
                    addresses.assert_called_once()
                # Après 5 s, une nouvelle adresse inconnue déclenche une relecture.
                with (
                    mock.patch.object(
                        alertd.lan, "interface_addresses", return_value=refreshed
                    ) as addresses,
                    mock.patch.object(alertd.time, "monotonic", return_value=1005.0),
                ):
                    self.assertEqual(daemon._interface_for_local("10.9.8.7"), "")
                    addresses.assert_called_once()
                # Les wildcards et adresses vides ne déclenchent aucune lecture.
                with (
                    mock.patch.object(alertd.lan, "interface_addresses") as addresses,
                    mock.patch.object(alertd.time, "monotonic", return_value=2000.0),
                ):
                    self.assertEqual(daemon._interface_for_local(""), "")
                    self.assertEqual(daemon._interface_for_local("0.0.0.0"), "")
                    self.assertEqual(daemon._interface_for_local("::"), "")
                    addresses.assert_not_called()
            finally:
                daemon._writer.close()

    def test_current_ssid_refreshes_addresses_at_most_every_minute(self):
        with (
            mock.patch.object(alertd, "Store", return_value=_RecordingStore()),
            mock.patch.object(alertd.prefs, "publish_tracking"),
            mock.patch.object(alertd.prefs, "publish_quota"),
            mock.patch.object(alertd.lan, "current_ssid", return_value=("Maison 5G", "wlan0")),
            mock.patch.object(alertd.lan, "wireless_interfaces", return_value=["wlan0"]) as wireless,
            mock.patch.object(alertd.lan, "interface_addresses", return_value={}) as addresses,
        ):
            daemon = alertd.AlertDaemon(dry_run=True)
            try:
                wireless.reset_mock()
                addresses.reset_mock()

                daemon._ssid_at -= alertd.SSID_SECONDS
                daemon._current_ssid()
                wireless.assert_not_called()
                addresses.assert_not_called()

                daemon._ssid_at -= alertd.SSID_SECONDS
                daemon._address_at -= alertd.ADDRESS_SECONDS
                daemon._current_ssid()
                wireless.assert_called_once()
                addresses.assert_called_once()
            finally:
                daemon._writer.close()


class SocketTrafficReaderTests(unittest.TestCase):
    def test_a_running_reader_can_be_joined(self):
        """`Thread.join()` appelle `self._stop()` (Python 3.12 et avant).

        Un évènement nommé `_stop` sur le lecteur écrasait cette méthode :
        `join()` levait `TypeError` dès que le fil était encore vivant, donc
        à l'arrêt du démon, dans le `finally` de `run()`.
        """
        reader = alertd.SocketTrafficReader(lambda *args, **kwargs: None)
        reader.start()
        try:
            reader.join(0.05)
        finally:
            reader.stop()
            reader.join(5)
        self.assertFalse(reader.is_alive())


if __name__ == "__main__":
    unittest.main()



class IgnoredInterfaceTests(unittest.TestCase):
    def test_virtual_interfaces_are_ignored_for_traffic_and_ssid(self):
        with (
            mock.patch.object(alertd, "Store", return_value=_RecordingStore()),
            mock.patch.object(alertd.prefs, "publish_tracking"),
            mock.patch.object(alertd.prefs, "publish_quota"),
            mock.patch.object(alertd.lan, "current_ssid", return_value=("", "")),
            mock.patch.object(alertd.lan, "wireless_interfaces", return_value=[]),
            mock.patch.object(alertd.lan, "interface_addresses", return_value={}),
        ):
            daemon = alertd.AlertDaemon(dry_run=True)
            try:
                with (
                    mock.patch.object(
                        daemon._sharing_tracker, "exclude_interfaces", return_value=("ap0",)
                    ),
                    mock.patch.object(
                        alertd.lan, "virtual_interfaces", return_value=["docker0", "wg0"]
                    ),
                ):
                    ignored = daemon._ignored_interfaces()
            finally:
                daemon._writer.close()
        self.assertEqual(ignored, {"lo", "ap0", "docker0", "wg0"})
