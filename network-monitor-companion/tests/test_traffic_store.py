import json
import os
import stat
import tempfile
import unittest
from datetime import date, datetime
from pathlib import Path
from unittest import mock

from network_monitor import contract, traffic_store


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

    def test_compact_write_is_smaller_and_roundtrips(self):
        hours, days = {}, {}
        for hour in range(24):
            traffic_store.add_entry(
                hours,
                days,
                "firefox",
                "Maison 5G",
                "wlan0",
                100 + hour,
                20,
                moment=epoch(2026, 12, 18, hour),
            )
        doc = traffic_store.build_doc(hours, days, today=date(2026, 12, 18))
        contract.atomic_write(self.path, doc, compact=True)

        raw = self.path.read_text(encoding="utf-8")
        self.assertEqual(raw, json.dumps(doc, ensure_ascii=False, separators=(",", ":")) + "\n")
        self.assertEqual(raw.count("\n"), 1)  # une seule ligne + saut final
        indented = json.dumps(doc, ensure_ascii=False, indent=2) + "\n"
        self.assertLess(len(raw), len(indented))
        self.assertEqual(traffic_store.read(self.path), doc)


    def test_atomic_write_fsyncs_the_parent_directory(self):
        synced = []
        real_fsync = os.fsync

        def record(fd):
            info = os.fstat(fd)
            synced.append(stat.S_ISDIR(info.st_mode))
            real_fsync(fd)

        with mock.patch.object(contract.os, "fsync", side_effect=record):
            contract.atomic_write(self.path, {"version": 1, "value": "état"})
            contract.atomic_write_text(self.path, "texte\n")

        # Un fsync pour le fichier temporaire, un pour le répertoire, par écriture.
        self.assertEqual(synced, [False, True, False, True])
        self.assertEqual(self.path.read_text(encoding="utf-8"), "texte\n")
        self.assertFalse(self.path.with_name(self.path.name + ".tmp").exists())

    def test_atomic_write_tolerates_directory_fsync_failures(self):
        def refuse(path, flags):
            raise OSError("système de fichiers sans fsync de répertoire")

        with mock.patch.object(contract.os, "open", side_effect=refuse):
            contract.atomic_write(self.path, {"version": 1, "value": "état"})

        self.assertEqual(
            json.loads(self.path.read_text(encoding="utf-8")), {"version": 1, "value": "état"}
        )


class TrafficTrackerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = Path(self.tmp.name) / "traffic.json"

    def tearDown(self):
        self.tmp.cleanup()

    def test_mobile_interface_becomes_its_own_network(self):
        tracker = traffic_store.TrafficTracker(path=self.path, save_seconds=0.0)
        doc = tracker.record(
            {"wwan0": (100.0, 20.0), "eth0": (50.0, 0.0)},
            elapsed=2.0,
            moment=epoch(2026, 12, 18, 14),
        )
        cells = doc["hours"]["2026-12-18T14"]
        self.assertEqual(traffic_store.NET_MOBILE, "Données mobiles")
        self.assertEqual(
            cells,
            [
                {"app": "Non attribué", "network": "Données mobiles", "iface": "wwan0", "rx": 200, "tx": 40},
                {"app": "Non attribué", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 100, "tx": 0},
            ],
        )
        self.assertEqual(doc["days"]["2026-12-18"], cells)

    def test_apps_and_unattributed_interface_bytes(self):
        tracker = traffic_store.TrafficTracker(path=self.path, save_seconds=0.0)
        doc = tracker.record(
            {"wlan0": (100.0, 10.0), "eth0": (50.0, 5.0)},
            elapsed=2.0,
            ssid="Maison 5G",
            ssid_interface="wlan0",
            wireless=["wlan0"],
            apps={("firefox", "wlan0"): (120, 20)},
            moment=epoch(2026, 12, 18, 14),
        )
        cells = doc["hours"]["2026-12-18T14"]
        self.assertEqual(
            cells,
            [
                {"app": "Non attribué", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 100, "tx": 10},
                {"app": "Non attribué", "network": "Maison 5G", "iface": "wlan0", "rx": 80, "tx": 0},
                {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 120, "tx": 20},
            ],
        )
        # Le total d'un réseau reste celui de son interface.
        wlan_rx = sum(cell["rx"] for cell in cells if cell["network"] == "Maison 5G")
        self.assertEqual(wlan_rx, 200)
        self.assertEqual(doc["days"]["2026-12-18"], cells)
        self.assertEqual(doc["kind"], "traffic-store")

    def test_app_cells_use_the_network_of_the_interface_window(self):
        tracker = traffic_store.TrafficTracker(path=self.path, save_seconds=0.0)
        doc = tracker.record(
            {"wlan0": (1000.0, 0.0)},
            elapsed=1.0,
            ssid="Bureau",
            ssid_interface="wlan0",
            wireless=["wlan0"],
            apps={("firefox", "wlan0"): (1000, 0)},
            moment=epoch(2026, 12, 18, 14),
        )
        # Aucun reliquat : les octets applicatifs portent le réseau du tick.
        self.assertEqual(
            doc["hours"]["2026-12-18T14"],
            [{"app": "firefox", "network": "Bureau", "iface": "wlan0", "rx": 1000, "tx": 0}],
        )

    def test_app_budget_is_not_subtracted_from_another_ethernet_interface(self):
        tracker = traffic_store.TrafficTracker(path=self.path, save_seconds=0.0)
        doc = tracker.record(
            {"eth0": (50.0, 0.0), "eth1": (50.0, 0.0)},
            elapsed=1.0,
            apps={("firefox", "eth0"): (100, 0)},
            moment=epoch(2026, 12, 18, 14),
        )
        cells = doc["hours"]["2026-12-18T14"]
        self.assertIn(
            {"app": "Non attribué", "network": "Hors Wi-Fi", "iface": "eth1", "rx": 50, "tx": 0},
            cells,
        )
        self.assertIn(
            {"app": "firefox", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 100, "tx": 0},
            cells,
        )

    def test_excluded_interfaces_drop_app_cells(self):
        tracker = traffic_store.TrafficTracker(path=self.path, save_seconds=0.0)
        doc = tracker.record(
            {"tun0": (1000.0, 0.0), "ap0": (1000.0, 0.0), "wlan0": (100.0, 10.0)},
            elapsed=1.0,
            ssid="Maison 5G",
            ssid_interface="wlan0",
            wireless=["wlan0"],
            apps={
                ("firefox", "tun0"): (1_000_000, 0),
                ("firefox", "ap0"): (1_000_000, 0),
                ("firefox", "wlan0"): (100, 10),
            },
            moment=epoch(2026, 12, 18, 14),
            exclude_interfaces=("tun0", "ap0"),
        )
        cells = doc["hours"]["2026-12-18T14"]
        self.assertEqual(
            cells,
            [{"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 100, "tx": 10}],
        )
        self.assertEqual(doc["days"]["2026-12-18"], cells)

    def test_hidden_ssid_excess_apps_and_reload(self):
        tracker = traffic_store.TrafficTracker(path=self.path, save_seconds=0.0)
        doc = tracker.record(
            {"wlan1": (5.0, 0.0)},
            elapsed=1.0,
            wireless=["wlan1"],
            moment=epoch(2026, 12, 18, 9),
        )
        self.assertEqual(
            doc["hours"]["2026-12-18T09"],
            [
                {"app": "Non attribué", "network": "SSID masqué", "iface": "wlan1", "rx": 5, "tx": 0}
            ],
        )

        # Plus d'octets par application que sur l'interface : pas de résidu négatif.
        doc = tracker.record(
            {"wlan0": (1.0, 0.0)},
            elapsed=1.0,
            ssid="Maison",
            ssid_interface="wlan0",
            wireless=["wlan0"],
            apps={("firefox", "wlan0"): (50, 0)},
            moment=epoch(2026, 12, 18, 10),
        )
        cells = doc["hours"]["2026-12-18T10"]
        self.assertEqual(len(cells), 1)
        self.assertEqual(cells[0]["app"], "firefox")
        self.assertEqual(cells[0]["rx"], 50)

        # Rechargement : les nouvelles mesures s'ajoutent aux anciennes.
        reloaded = traffic_store.TrafficTracker(path=self.path, save_seconds=0.0)
        doc = reloaded.record(
            {"wlan0": (2.0, 0.0)},
            elapsed=1.0,
            ssid="Maison",
            ssid_interface="wlan0",
            wireless=["wlan0"],
            moment=epoch(2026, 12, 18, 10),
        )
        cells = doc["hours"]["2026-12-18T10"]
        self.assertEqual(cells[0], {"app": "Non attribué", "network": "Maison", "iface": "wlan0", "rx": 2, "tx": 0})
        self.assertEqual(cells[1], {"app": "firefox", "network": "Maison", "iface": "wlan0", "rx": 50, "tx": 0})
        self.assertIn("2026-12-18T09", doc["hours"])

    def test_saves_after_interval_and_prunes(self):
        tracker = traffic_store.TrafficTracker(path=self.path, save_seconds=3600.0)
        doc = tracker.record(
            {"eth0": (10.0, 0.0)},
            elapsed=1.0,
            moment=epoch(2026, 12, 18, 8),
            force=True,
        )
        self.assertIn("2026-12-18T08", doc["hours"])
        # Fenêtre suivante avant le délai : pas d'écriture immédiate.
        self.assertIsNone(
            tracker.record(
                {"eth0": (10.0, 0.0)}, elapsed=1.0, moment=epoch(2026, 12, 18, 8)
            )
        )
        written = traffic_store.read(self.path)
        self.assertEqual(written["hours"]["2026-12-18T08"][0]["rx"], 10)

        # Les clés de plus de 90 jours sont retirées.
        old = traffic_store.TrafficTracker(path=self.path, save_seconds=0.0)
        old.hours = {"2026-09-19T23": [{"app": "a", "network": "n", "iface": "i", "rx": 1, "tx": 0}]}
        old.days = {"2026-09-19": [{"app": "a", "network": "n", "iface": "i", "rx": 1, "tx": 0}]}
        old._loaded = True
        fresh = old.record(
            {"eth0": (1.0, 0.0)},
            elapsed=1.0,
            moment=epoch(2026, 12, 18, 8),
            force=True,
        )
        self.assertEqual(list(fresh["hours"].keys()), ["2026-12-18T08"])
        self.assertEqual(list(fresh["days"].keys()), ["2026-12-18"])

    def test_flush_writes_compact_document(self):
        tracker = traffic_store.TrafficTracker(path=self.path, save_seconds=0.0)
        doc = tracker.record(
            {"wlan0": (100.0, 10.0)},
            elapsed=2.0,
            ssid="Maison 5G",
            ssid_interface="wlan0",
            wireless=["wlan0"],
            apps={("firefox", "wlan0"): (100, 10)},
            moment=epoch(2026, 12, 18, 14),
        )
        raw = self.path.read_text(encoding="utf-8")
        self.assertEqual(raw, json.dumps(doc, ensure_ascii=False, separators=(",", ":")) + "\n")
        self.assertEqual(raw.count("\n"), 1)
        self.assertEqual(traffic_store.read(self.path), doc)

    def test_idle_record_does_not_rewrite_the_file(self):
        tracker = traffic_store.TrafficTracker(path=self.path, save_seconds=0.0)
        tracker.record(
            {"eth0": (10.0, 0.0)}, elapsed=1.0, moment=epoch(2026, 12, 18, 8), force=True
        )
        before = self.path.read_bytes()
        mtime = self.path.stat().st_mtime_ns
        for _ in range(3):
            self.assertIsNone(
                tracker.record({}, 0.0, moment=epoch(2026, 12, 18, 8))
            )
        self.assertEqual(self.path.read_bytes(), before)
        self.assertEqual(self.path.stat().st_mtime_ns, mtime)

    def test_serialize_doc_matches_json_dumps_with_caches(self):
        hours = {
            "2026-12-18T13": [
                {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 10, "tx": 2},
            ],
            "2026-12-18T14": [
                {"app": "code", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 7, "tx": 1},
                {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 3, "tx": 0},
            ],
        }
        days = {
            "2026-12-18": [
                {"app": "firefox", "network": "Maison 5G", "iface": "wlan0", "rx": 13, "tx": 2},
            ]
        }
        hour_cells, day_cells, hour_json, day_json = {}, {}, {}, {}
        doc = traffic_store.build_doc(
            hours, days, today=date(2026, 12, 18),
            hour_cache=hour_cells, day_cache=day_cells,
        )
        first = traffic_store.serialize_doc(doc, hour_json, day_json)
        self.assertEqual(
            first, json.dumps(doc, ensure_ascii=False, separators=(",", ":")) + "\n"
        )
        # Deuxième sérialisation : seuls les textes en cache sont réutilisés.
        second = traffic_store.serialize_doc(doc, hour_json, day_json)
        self.assertEqual(second, first)


if __name__ == "__main__":
    unittest.main()


class VirtualInterfaceTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = Path(self.tmp.name) / "traffic.json"

    def tearDown(self):
        self.tmp.cleanup()

    def test_bridge_and_tunnel_bytes_are_not_counted(self):
        tracker = traffic_store.TrafficTracker(path=self.path, save_seconds=0.0)
        doc = tracker.record(
            {"eth0": (100.0, 10.0), "docker0": (100.0, 10.0), "wg0": (100.0, 10.0)},
            elapsed=1.0,
            apps={("firefox", "wg0"): (100, 10)},
            moment=epoch(2026, 12, 18, 14),
            exclude_interfaces=("docker0", "wg0"),
        )
        cells = doc["hours"]["2026-12-18T14"]
        self.assertEqual(
            cells,
            [{"app": "Non attribué", "network": "Hors Wi-Fi", "iface": "eth0", "rx": 100, "tx": 10}],
        )
