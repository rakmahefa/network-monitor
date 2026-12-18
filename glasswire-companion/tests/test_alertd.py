import tempfile
import unittest
from datetime import datetime
from pathlib import Path

from glasswire import alertd, lan, sockets, traffic_store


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


if __name__ == "__main__":
    unittest.main()
