import json
import tempfile
import unittest
from datetime import date, datetime
from pathlib import Path

from glasswire import contract, traffic_store


def epoch(year, month, day, hour=12, minute=0):
    return datetime(year, month, day, hour, minute, 0).timestamp()


class TrafficStoreContractTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = Path(self.tmp.name) / "traffic.json"

    def tearDown(self):
        self.tmp.cleanup()

    def test_build_merges_sorts_and_drops_malformed(self):
        doc = traffic_store.build_doc(
            hours={
                "2026-12-18T14": [
                    {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 10, "tx": 2},
                    {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 5, "tx": 1},
                    {"app": "spotify", "network": "Maison 5G", "iface": "wlan0", "rx": 0, "tx": 0},
                    {"app": "", "network": "Maison 5G", "iface": "wlan0", "rx": 7, "tx": 0},
                    {"app": "curl", "network": "Maison 5G", "iface": "wlan0", "rx": -4, "tx": 0},
                    {"app": "curl", "network": "Maison 5G", "iface": "wlan0", "rx": "9", "tx": 0},
                    {"app": "curl", "network": "Maison 5G", "iface": "wlan0", "rx": True, "tx": 0},
                    "pas une cellule",
                    {"app": "Non attribué", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 3, "tx": 4},
                ],
                "2026-12-18T25": [{"app": "x", "network": "y", "iface": "z", "rx": 1, "tx": 0}],
                "n'importe quoi": [{"app": "x", "network": "y", "iface": "z", "rx": 1, "tx": 0}],
            },
            days={
                "2026-12-18": [
                    {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 15, "tx": 3},
                ],
                "2026-13-01": [{"app": "x", "network": "y", "iface": "z", "rx": 1, "tx": 0}],
            },
            today=date(2026, 12, 18),
        )
        self.assertEqual(doc["version"], contract.VERSION)
        self.assertEqual(doc["kind"], "traffic-store")
        self.assertEqual(doc["retention_days"], traffic_store.KEEP_DAYS)
        self.assertEqual(list(doc["hours"].keys()), ["2026-12-18T14"])
        cells = doc["hours"]["2026-12-18T14"]
        self.assertEqual(
            cells,
            [
                {"app": "Non attribué", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 3, "tx": 4},
                {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 15, "tx": 3},
            ],
        )
        self.assertEqual(doc["days"]["2026-12-18"][0]["rx"], 15)
        json.dumps(doc)  # sérialisable

    def test_add_entry_feeds_hour_and_day_and_defaults(self):
        hours, days = {}, {}
        result = traffic_store.add_entry(
            hours, days, "firefox", "Maison 5G", "wlan0", 100, 20, moment=epoch(2026, 12, 18, 14, 35)
        )
        self.assertEqual(result, ("2026-12-18T14", "2026-12-18"))
        traffic_store.add_entry(
            hours, days, "firefox", "Maison 5G", "wlan0", 50, 5, moment=epoch(2026, 12, 18, 14, 50)
        )
        traffic_store.add_entry(
            hours, days, "", "", "", 7, 0, moment=epoch(2026, 12, 18, 14, 59)
        )
        traffic_store.add_entry(
            hours, days, "firefox", "Maison 5G", "wlan0", 0, 0, moment=epoch(2026, 12, 18, 14)
        )
        traffic_store.add_entry(
            hours, days, "firefox", "Maison 5G", "wlan0", -1, 0, moment=epoch(2026, 12, 18, 14)
        )
        doc = traffic_store.build_doc(hours, days, today=date(2026, 12, 18))
        hour = doc["hours"]["2026-12-18T14"]
        self.assertEqual(
            hour,
            [
                {"app": "Non attribué", "network": "Hors Wi-Fi", "iface": "", "rx": 7, "tx": 0},
                {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 150, "tx": 25},
            ],
        )
        self.assertEqual(doc["days"]["2026-12-18"], hour)

    def test_prunes_old_hours_and_days(self):
        today = date(2026, 12, 18)
        cutoff = "2026-09-20"  # 18/12 – 89 jours
        hours = {
            "2026-09-19T23": [{"app": "a", "network": "n", "iface": "i", "rx": 1, "tx": 0}],
            "2026-09-20T00": [{"app": "a", "network": "n", "iface": "i", "rx": 2, "tx": 0}],
        }
        days = {
            "2026-09-19": [{"app": "a", "network": "n", "iface": "i", "rx": 1, "tx": 0}],
            cutoff: [{"app": "a", "network": "n", "iface": "i", "rx": 2, "tx": 0}],
        }
        doc = traffic_store.build_doc(hours, days, today=today)
        self.assertEqual(list(doc["hours"].keys()), [f"{cutoff}T00"])
        self.assertEqual(list(doc["days"].keys()), [cutoff])

    def test_write_read_roundtrip_and_errors(self):
        hours, days = {}, {}
        traffic_store.add_entry(
            hours, days, "firefox", "Maison 5G", "wlan0", 10, 2, moment=epoch(2026, 12, 18)
        )
        doc = traffic_store.build_doc(hours, days, today=date(2026, 12, 18))
        contract.atomic_write(self.path, doc)
        loaded = traffic_store.read(self.path)
        self.assertEqual(loaded["kind"], "traffic-store")
        self.assertEqual(loaded["days"]["2026-12-18"][0]["app"], "firefox")

        contract.atomic_write(
            self.path, {"version": contract.VERSION, "kind": "traffic-store", "hours": []}
        )
        with self.assertRaises(contract.ContractError) as context:
            traffic_store.read(self.path)
        self.assertIn("hours", str(context.exception))

        contract.atomic_write(
            self.path, {"version": 9, "kind": "traffic-store", "hours": {}, "days": {}}
        )
        with self.assertRaises(contract.ContractError):
            traffic_store.read(self.path)
        with self.assertRaises(contract.ContractError):
            traffic_store.read(Path(self.tmp.name) / "absent.json")


if __name__ == "__main__":
    unittest.main()
