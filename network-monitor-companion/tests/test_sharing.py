import tempfile
import time
import unittest
from datetime import date, datetime
from pathlib import Path
from unittest import mock

from network_monitor import contract, prefs, quota_notify, sharing, ssid_traffic, traffic_store


class SharingDetectionTests(unittest.TestCase):
    def test_iw_output_finds_only_ap_interfaces(self):
        output = """
phy#0
\tInterface wlan0
\t\tifindex 3
\t\ttype managed
phy#1
\tInterface ap0
\t\tifindex 8
\t\ttype AP
"""
        completed = mock.Mock(returncode=0, stdout=output, stderr="")
        with mock.patch.object(sharing.subprocess, "run", return_value=completed):
            self.assertEqual(sharing._iw_ap_interfaces(), ["ap0"])

    def test_missing_iw_falls_back_to_interface_names(self):
        with mock.patch.object(sharing, "_iw_ap_interfaces", return_value=None):
            with mock.patch.object(Path, "iterdir", return_value=[]):
                self.assertEqual(sharing.detect_interfaces(), [])

    def test_iw_empty_output_falls_back_to_sysfs_prefixes(self):
        entries = []
        for name in ("ap0", "wlan0"):
            entry = mock.Mock()
            entry.name = name
            entries.append(entry)
        with mock.patch.object(sharing, "_iw_ap_interfaces", return_value=[]):
            with mock.patch.object(Path, "iterdir", return_value=entries):
                self.assertEqual(sharing.detect_interfaces(), ["ap0"])
                self.assertEqual(sharing.detect_interfaces_with_error(), (["ap0"], ""))

    def test_iw_ap_interface_named_wlan0_is_detected(self):
        output = """
phy#0
\tInterface wlan0
\t\tifindex 3
\t\ttype AP
"""
        completed = mock.Mock(returncode=0, stdout=output, stderr="")
        with mock.patch.object(sharing.subprocess, "run", return_value=completed):
            self.assertEqual(sharing.detect_interfaces_with_error(), (["wlan0"], ""))

    def test_iw_error_and_readable_sysfs_has_no_error(self):
        with mock.patch.object(sharing, "_iw_ap_interfaces", return_value=None):
            with mock.patch.object(Path, "iterdir", return_value=[]):
                self.assertEqual(sharing.detect_interfaces_with_error(), ([], ""))

    def test_iw_none_and_sysfs_unreadable_reports_error(self):
        with mock.patch.object(sharing, "_iw_ap_interfaces", return_value=None):
            with mock.patch.object(Path, "iterdir", side_effect=OSError("refusé")):
                detected, error = sharing.detect_interfaces_with_error()
                self.assertEqual(detected, [])
                self.assertTrue(error)
                self.assertEqual(sharing.detect_interfaces(), [])

    def test_iw_empty_and_sysfs_unreadable_is_not_an_error(self):
        with mock.patch.object(sharing, "_iw_ap_interfaces", return_value=[]):
            with mock.patch.object(Path, "iterdir", side_effect=OSError("refusé")):
                self.assertEqual(sharing.detect_interfaces_with_error(), ([], ""))

    def test_name_cleaning_and_pruning(self):
        self.assertEqual(sharing.clean_interfaces(["ap0", " ap0 ", "", 3, "uap0"]), ["ap0", "uap0"])
        days = {"2026-09-01": {"rx": 1, "tx": 2}, "2026-12-21": {"rx": 3, "tx": 4}}
        sharing.prune_days(days, today=date(2026, 12, 21))
        self.assertNotIn("2026-09-01", days)
        self.assertIn("2026-12-21", days)


class SharingTrackerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = Path(self.tmp.name) / "sharing.json"
        self.now = time.time()

    def tearDown(self):
        self.tmp.cleanup()

    def tracker(self, detected):
        return sharing.SharingTracker(
            path=self.path,
            save_seconds=0.0,
            detect_seconds=0.0,
            detect=lambda: list(detected),
        )

    def test_accumulates_only_ap_interface_bytes(self):
        tracker = self.tracker(["ap0"])
        doc = tracker.record(
            {"wlan0": (100.0, 100.0), "ap0": (10.0, 20.0)},
            elapsed=2.0,
            moment=self.now,
        )
        self.assertIsNotNone(doc)
        self.assertTrue(doc["active"])
        self.assertEqual(doc["interface"], "ap0")
        self.assertEqual(doc["today_rx"], 20)
        self.assertEqual(doc["today_tx"], 40)
        self.assertEqual(doc["today_total"], 60)
        self.assertEqual(doc["known_interfaces"], ["ap0"])
        self.assertEqual(tracker.exclude_interfaces(), ("ap0",))
        on_disk = contract.read_json(self.path, "wifi-sharing")
        self.assertEqual(on_disk["today_total"], 60)

    def test_inactive_keeps_today_volume_and_interface_history(self):
        tracker = self.tracker(["ap0"])
        tracker.record({"ap0": (5.0, 5.0)}, elapsed=1.0, moment=self.now)
        tracker.detect = lambda: []
        doc = tracker.record({}, elapsed=1.0, moment=self.now, force=True)
        self.assertFalse(doc["active"])
        self.assertEqual(doc["interface"], "")
        self.assertEqual(doc["interfaces"], [])
        self.assertEqual(doc["today_total"], 10)
        self.assertEqual(doc["known_interfaces"], ["ap0"])
        # Le partage coupé ne doit plus exclure l'interface des agrégats.
        self.assertEqual(tracker.exclude_interfaces(), ())
        self.assertEqual(sharing.active_interfaces(self.path), [])

    def test_main_interface_back_to_station_stops_being_excluded(self):
        tracker = self.tracker(["wlan0"])
        tracker.record({"wlan0": (500.0, 250.0)}, elapsed=2.0, moment=self.now)
        self.assertEqual(tracker.exclude_interfaces(), ("wlan0",))
        station = self.tracker([])
        doc = station.record({"wlan0": (1500.0, 500.0)}, elapsed=2.0, moment=self.now, force=True)
        self.assertFalse(doc["active"])
        self.assertEqual(doc["interfaces"], [])
        # `known` garde la trace, mais l'exclusion suit uniquement l'état actif.
        self.assertEqual(doc["known_interfaces"], ["wlan0"])
        self.assertEqual(station.exclude_interfaces(), ())
        self.assertEqual(sharing.active_interfaces(self.path), [])
        self.assertEqual(sharing.known_interfaces(self.path), ["wlan0"])

    def test_new_day_resets_today_but_keeps_history(self):
        day_one = datetime(2026, 12, 21, 23, 59, tzinfo=datetime.now().astimezone().tzinfo).timestamp()
        day_two = datetime(2026, 12, 22, 0, 1, tzinfo=datetime.now().astimezone().tzinfo).timestamp()
        tracker = self.tracker(["ap0"])
        tracker.record({"ap0": (100.0, 0.0)}, elapsed=1.0, moment=day_one)
        doc = tracker.record({}, elapsed=1.0, moment=day_two, force=True)
        self.assertEqual(doc["today"], "2026-12-22")
        self.assertEqual(doc["today_total"], 0)
        self.assertEqual(doc["days"]["2026-12-21"], {"rx": 100, "tx": 0})

    def test_today_total_uses_local_date(self):
        tracker = self.tracker(["ap0"])
        day = datetime(2026, 12, 21, 10, 0).astimezone()
        tracker.record({"ap0": (50.0, 25.0)}, elapsed=1.0, moment=day.timestamp())
        self.assertEqual(tracker.today_total(date(2026, 12, 21)), 75)
        self.assertEqual(tracker.today_total(date(2026, 12, 22)), 0)


    def test_detection_error_is_written_and_cleared(self):
        state = {"error": True}

        def detect():
            if state["error"]:
                return [], "détection du partage indisponible"
            return ["ap0"], ""

        tracker = sharing.SharingTracker(
            path=self.path,
            save_seconds=0.0,
            detect_seconds=0.0,
            detect=detect,
        )
        doc = tracker.record({}, elapsed=1.0, moment=self.now, force=True)
        self.assertFalse(doc["active"])
        self.assertEqual(doc["error"], "détection du partage indisponible")
        state["error"] = False
        doc = tracker.record({"ap0": (10.0, 5.0)}, elapsed=2.0, moment=self.now, force=True)
        self.assertTrue(doc["active"])
        self.assertEqual(doc["interfaces"], ["ap0"])
        self.assertEqual(doc["error"], "")
        self.assertEqual(doc["today_total"], 30)

    def test_day_without_traffic_is_zero_without_error(self):
        tracker = self.tracker(["ap0"])
        doc = tracker.record({}, elapsed=1.0, moment=self.now, force=True)
        self.assertTrue(doc["active"])
        self.assertEqual(doc["interfaces"], ["ap0"])
        self.assertEqual(doc["today_rx"], 0)
        self.assertEqual(doc["today_tx"], 0)
        self.assertEqual(doc["today_total"], 0)
        self.assertEqual(doc["error"], "")
        on_disk = contract.read_json(self.path, "wifi-sharing")
        self.assertEqual(on_disk["today_total"], 0)
        self.assertEqual(on_disk["error"], "")

    def test_previous_day_document_is_zero_without_error(self):
        tracker = self.tracker(["ap0"])
        self.now = datetime(2026, 12, 21, 12, 0).astimezone().timestamp()
        doc = tracker.record({"ap0": (10.0, 5.0)}, elapsed=2.0, moment=self.now, force=True)
        self.assertEqual(doc["today_total"], 30)
        reloaded = sharing.SharingTracker(
            path=self.path,
            save_seconds=0.0,
            detect_seconds=0.0,
            detect=lambda: [],
        )
        # Jour courant suivant : le volume affiché repart à zéro, sans erreur.
        self.assertEqual(
            reloaded.record({}, elapsed=1.0, moment=self.now + 86400, force=True)["today_total"],
            0,
        )
        uploaded = contract.read_json(self.path, "wifi-sharing")
        self.assertEqual(uploaded["error"], "")
        self.assertEqual(uploaded["days"]["2026-12-21"], {"rx": 20, "tx": 10})

    def test_detector_exception_becomes_error(self):
        def boom():
            raise RuntimeError("boom")

        tracker = sharing.SharingTracker(
            path=self.path,
            save_seconds=0.0,
            detect_seconds=0.0,
            detect=boom,
        )
        doc = tracker.record({}, elapsed=1.0, moment=self.now, force=True)
        self.assertEqual(doc["error"], "détection du partage indisponible")
        self.assertFalse(doc["active"])


class SharingIntegrationTests(unittest.TestCase):
    def test_quota_excludes_sharing_interfaces(self):
        entries = [
            ("wlan0", date(2026, 12, 21), 100, 50),
            ("ap0", date(2026, 12, 21), 1000, 2000),
        ]
        quota = {"enabled": True, "bytes": 10_000, "period": "day"}
        with_excluded = prefs.compute_quota(
            quota, today=date(2026, 12, 21), days=entries, exclude_interfaces=("ap0",)
        )
        self.assertEqual(with_excluded["consumed"], 150)
        without = prefs.compute_quota(quota, today=date(2026, 12, 21), days=entries)
        self.assertEqual(without["consumed"], 3150)

    def test_publish_quota_reads_sharing_known_interfaces(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            sharing_path = base / "sharing.json"
            doc = sharing.build_doc(
                {"2026-12-21": {"rx": 10, "tx": 20}},
                active_interfaces=["ap0"],
                known_interfaces=["ap0"],
                today=date(2026, 12, 21),
            )
            contract.atomic_write(sharing_path, doc)
            quota_path = base / "quota.json"
            entries = [("ap0", date(2026, 12, 21), 500, 500), ("wlan0", date(2026, 12, 21), 10, 5)]
            config = {"quota": {"enabled": True, "bytes": 10_000, "period": "day"}}
            with mock.patch.object(sharing, "sharing_path", return_value=sharing_path), \
                 mock.patch.object(prefs, "quota_path", return_value=quota_path), \
                 mock.patch.object(prefs, "vnstat_days", return_value=entries):
                result = prefs.publish_quota(config, path=quota_path, today=date(2026, 12, 21))
            self.assertEqual(result["consumed"], 15)

    def test_publish_quota_counts_wifi_back_after_hotspot(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            sharing_path = base / "sharing.json"
            doc = sharing.build_doc(
                {},
                active_interfaces=[],
                known_interfaces=["wlan0"],
                today=date(2026, 12, 21),
            )
            contract.atomic_write(sharing_path, doc)
            quota_path = base / "quota.json"
            entries = [("wlan0", date(2026, 12, 21), 500, 500)]
            config = {"quota": {"enabled": True, "bytes": 10_000, "period": "day"}}
            with mock.patch.object(sharing, "sharing_path", return_value=sharing_path), \
                 mock.patch.object(prefs, "quota_path", return_value=quota_path), \
                 mock.patch.object(prefs, "vnstat_days", return_value=entries):
                result = prefs.publish_quota(config, path=quota_path, today=date(2026, 12, 21))
            self.assertEqual(result["consumed"], 1000)

    def test_traffic_and_ssid_trackers_skip_sharing_interfaces(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            traffic = traffic_store.TrafficTracker(path=base / "traffic.json")
            traffic.record(
                {"wlan0": (100.0, 0.0), "ap0": (500.0, 500.0)},
                elapsed=1.0,
                ssid="Maison",
                ssid_interface="wlan0",
                wireless=("wlan0",),
                exclude_interfaces=("ap0",),
                force=True,
                moment=datetime(2026, 12, 21, 10, 0).astimezone().timestamp(),
            )
            traffic_doc = contract.read_json(base / "traffic.json", "traffic-store")
            cells = traffic_doc["days"]["2026-12-21"]
            self.assertTrue(all(cell["iface"] != "ap0" for cell in cells))

            ssid = ssid_traffic.SsidTracker(path=base / "ssid.json")
            ssid.record(
                {"wlan0": (100.0, 0.0), "ap0": (500.0, 500.0)},
                elapsed=1.0,
                ssid="Maison",
                ssid_interface="wlan0",
                wireless=("wlan0",),
                exclude_interfaces=("ap0",),
                force=True,
                moment=datetime(2026, 12, 21, 10, 0).astimezone().timestamp(),
            )
            ssid_doc = contract.read_json(base / "ssid.json", "ssid-traffic")
            day = ssid_doc["days"]["2026-12-21"]
            self.assertEqual(day["Maison"]["rx"], 100)
            self.assertEqual(sum(item["rx"] + item["tx"] for item in day.values()), 100)

    def test_summary_includes_wifi_sharing(self):
        doc = {
            "enabled": True,
            "bytes": 1000,
            "consumed": 500,
            "remaining": 500,
            "over": 0,
            "period": "month",
            "start": "2026-12-01",
            "end": "2026-12-31",
            "interface": "",
            "error": "",
        }
        body = quota_notify.summary_body(doc, "Maison", 700, 300, "10:30", 900)
        lines = body.splitlines()
        self.assertEqual(lines[0], "Maison : 700 o")
        self.assertEqual(lines[1], "Mobile : 300 o")
        self.assertEqual(lines[2], "Partage Wi-Fi : 900 o")
        self.assertEqual(len(lines), 5)


if __name__ == "__main__":
    unittest.main()
