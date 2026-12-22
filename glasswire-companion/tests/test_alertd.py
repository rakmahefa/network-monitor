import tempfile
import threading
import unittest
from datetime import datetime
from pathlib import Path
from unittest import mock

from glasswire import alertd, contract, lan, sockets, store as store_mod, traffic_store, writer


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
                apps=cells,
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
                    mobile, wifi = daemon._today_network_totals("2026-12-18")
            finally:
                daemon._writer.close()
        self.assertEqual(mobile, 120)
        self.assertEqual(wifi, 16)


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
                    {
                        ("firefox", "Maison 5G", "wlan0"): [100, 10],
                        ("code", "Hors Wi-Fi", "eth0"): [20, 2],
                    },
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


if __name__ == "__main__":
    unittest.main()
