import json
import tempfile
import unittest
from datetime import date, datetime
from pathlib import Path

from network_monitor import contract, ssid_traffic


def epoch(year, month, day, hour=12):
    return datetime(year, month, day, hour, 0, 0).timestamp()


class SsidTrafficTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = Path(self.tmp.name) / "ssid.json"

    def tearDown(self):
        self.tmp.cleanup()

    def test_label_for_separates_mobile_interfaces(self):
        for name in ("wwan0", "rmnet0", "ppp0", "pdp0", "ccmni0", "seth0", "WWAN1"):
            self.assertEqual(
                ssid_traffic.label_for(name, wireless=()), "Données mobiles", name
            )
        for name in ("eth0", "wlan0", "lo", "", "dummy0"):
            self.assertNotEqual(
                ssid_traffic.label_for(name, wireless=()), "Données mobiles", name
            )

    def test_mobile_prefixes_match_android_reference(self):
        # Même liste que `NetworkUtil.mobilePrefixes` (NetworkUtilTest.kt).
        self.assertEqual(
            ssid_traffic.MOBILE_PREFIXES,
            ("wwan", "rmnet", "pdp", "ppp", "ccmni", "seth"),
        )
        self.assertTrue(ssid_traffic.is_mobile_name("ppp0"))
        self.assertFalse(ssid_traffic.is_mobile_name("dummy0"))

    def test_mobile_bytes_are_not_folded_into_off_wifi(self):
        tracker = ssid_traffic.SsidTracker(path=self.path, save_seconds=0.0)
        doc = tracker.record(
            {"wlan0": (100.0, 20.0), "eth0": (50.0, 10.0), "wwan0": (30.0, 6.0)},
            elapsed=2.0,
            ssid="Maison",
            ssid_interface="wlan0",
            wireless=["wlan0"],
            moment=epoch(2026, 12, 18),
        )
        day = list(doc["days"].values())[0]
        self.assertEqual(day["Données mobiles"], {"rx": 60, "tx": 12})
        self.assertEqual(day["Hors Wi-Fi"], {"rx": 100, "tx": 20})
        self.assertEqual(day["Maison"], {"rx": 200, "tx": 40})
        # Le SSID courant ne compte que les octets Wi-Fi.
        self.assertEqual(doc["current"]["rx"], 200)
        self.assertEqual(doc["current"]["tx"], 40)

    def test_attributes_wifi_bytes_to_ssid_and_others_separately(self):
        tracker = ssid_traffic.SsidTracker(path=self.path, save_seconds=0.0)
        doc = tracker.record(
            {"wlan0": (100.0, 20.0), "eth0": (50.0, 10.0)},
            elapsed=2.0,
            ssid="Maison",
            ssid_interface="wlan0",
            wireless=["wlan0", "wlan1"],
            moment=epoch(2026, 12, 18),
        )
        day = list(doc["days"].values())[0]
        self.assertEqual(day["Maison"], {"rx": 200, "tx": 40})
        self.assertEqual(day["Hors Wi-Fi"], {"rx": 100, "tx": 20})
        self.assertEqual(doc["current"]["ssid"], "Maison")
        self.assertEqual(doc["current"]["interface"], "wlan0")
        self.assertEqual(doc["current"]["rx"], 200)
        self.assertEqual(doc["current"]["tx"], 40)
        self.assertEqual(doc["version"], contract.VERSION)
        self.assertEqual(doc["kind"], "ssid-traffic")

        # Interface Wi-Fi sans SSID lisible : groupe « SSID masqué ».
        doc = tracker.record(
            {"wlan1": (10.0, 0.0)}, elapsed=1.0, wireless=["wlan1"], moment=epoch(2026, 12, 19)
        )
        hidden_day = doc["days"]["2026-12-19"]
        self.assertEqual(hidden_day[ssid_traffic.SSID_MASQUE], {"rx": 10, "tx": 0})
        self.assertEqual(doc["current"]["ssid"], "")

    def test_ssid_change_restarts_current_session(self):
        tracker = ssid_traffic.SsidTracker(path=self.path, save_seconds=0.0)
        tracker.record(
            {"wlan0": (10.0, 0.0)}, elapsed=1.0, ssid="Maison", ssid_interface="wlan0",
            wireless=["wlan0"], moment=epoch(2026, 12, 18),
        )
        doc = tracker.record(
            {"wlan0": (20.0, 5.0)}, elapsed=1.0, ssid="Atelier", ssid_interface="wlan0",
            wireless=["wlan0"], moment=epoch(2026, 12, 18),
        )
        self.assertEqual(doc["current"]["ssid"], "Atelier")
        self.assertEqual(doc["current"]["rx"], 20)
        self.assertEqual(doc["current"]["tx"], 5)
        day = doc["days"]["2026-12-18"]
        self.assertEqual(day["Maison"], {"rx": 10, "tx": 0})
        self.assertEqual(day["Atelier"], {"rx": 20, "tx": 5})

    def test_periods_use_calendar_windows_and_sort_by_usage(self):
        days = {
            "2026-12-18": {"Maison": {"rx": 100, "tx": 50}},
            "2026-12-15": {"Maison": {"rx": 10, "tx": 0}, "Atelier": {"rx": 500, "tx": 0}},
            "2026-12-01": {"Atelier": {"rx": 7, "tx": 3}},
            "2026-11-30": {"Maison": {"rx": 999, "tx": 0}},
        }
        periods = ssid_traffic.summarize(days, today=date(2026, 12, 18))
        day = periods["day"]
        self.assertEqual(day["start"], "2026-12-18")
        self.assertEqual([item["name"] for item in day["ssids"]], ["Maison"])
        self.assertEqual(day["rx"], 100)
        self.assertEqual(day["tx"], 50)

        week = periods["week"]
        self.assertEqual(week["start"], "2026-12-12")
        self.assertEqual([item["name"] for item in week["ssids"]], ["Atelier", "Maison"])
        self.assertEqual(week["rx"], 610)
        self.assertEqual(week["tx"], 50)

        month = periods["month"]
        self.assertEqual(month["start"], "2026-11-19")
        self.assertEqual([item["name"] for item in month["ssids"]], ["Maison", "Atelier"])
        self.assertEqual(month["rx"], 1616)
        self.assertEqual(month["tx"], 53)

    def test_old_days_are_pruned_and_file_reloaded(self):
        tracker = ssid_traffic.SsidTracker(path=self.path, save_seconds=0.0)
        tracker.days = {"2026-11-01": {"Maison": {"rx": 5, "tx": 0}}}
        tracker._loaded = True
        doc = tracker.record(
            {"wlan0": (10.0, 0.0)}, elapsed=1.0, ssid="Maison", ssid_interface="wlan0",
            wireless=["wlan0"], moment=epoch(2026, 12, 18),
        )
        self.assertNotIn("2026-11-01", doc["days"])
        self.assertIn("2026-12-18", doc["days"])

        reloaded = ssid_traffic.SsidTracker(path=self.path, save_seconds=0.0)
        doc = reloaded.record(
            {"wlan0": (1.0, 0.0)}, elapsed=1.0, ssid="Maison", ssid_interface="wlan0",
            wireless=["wlan0"], moment=epoch(2026, 12, 18, 13),
        )
        self.assertEqual(doc["days"]["2026-12-18"]["Maison"]["rx"], 11)

    def test_bad_or_missing_file_is_ignored(self):
        self.path.write_text("{pas du json", encoding="utf-8")
        tracker = ssid_traffic.SsidTracker(path=self.path, save_seconds=0.0)
        doc = tracker.record(
            {"wlan0": (4.0, 1.0)}, elapsed=1.0, ssid="Maison", ssid_interface="wlan0",
            wireless=["wlan0"], moment=epoch(2026, 12, 18),
        )
        self.assertEqual(doc["days"]["2026-12-18"]["Maison"], {"rx": 4, "tx": 1})
        written = contract.read_json(self.path, "ssid-traffic")

        state = ssid_traffic.read_state(path=self.path, today=date(2026, 12, 18))
        self.assertTrue(state["ok"])
        self.assertEqual(state["doc"]["periods"]["day"]["rx"], 4)

        missing = ssid_traffic.read_state(path=Path(self.tmp.name) / "absent.json")
        self.assertFalse(missing["ok"])
        self.assertIn("absent", missing["error"])

    def test_idle_record_does_not_rewrite_the_file(self):
        tracker = ssid_traffic.SsidTracker(path=self.path, save_seconds=0.0)
        tracker.record(
            {"wlan0": (1.0, 1.0)}, elapsed=1.0, ssid="Maison", ssid_interface="wlan0",
            wireless=["wlan0"], moment=epoch(2026, 12, 18), force=True,
        )
        before = self.path.read_bytes()
        mtime = self.path.stat().st_mtime_ns
        for _ in range(3):
            self.assertIsNone(
                tracker.record(
                    {}, 0.0, ssid="Maison", ssid_interface="wlan0", wireless=["wlan0"],
                    moment=epoch(2026, 12, 18),
                )
            )
        self.assertEqual(self.path.read_bytes(), before)
        self.assertEqual(self.path.stat().st_mtime_ns, mtime)

    def test_ts_and_days_are_json_serialisable(self):
        tracker = ssid_traffic.SsidTracker(path=self.path, save_seconds=0.0)
        tracker.record(
            {"wlan0": (1.0, 1.0)}, elapsed=1.0, ssid="Maison", ssid_interface="wlan0",
            wireless=["wlan0"], moment=epoch(2026, 12, 18),
        )
        dumped = json.loads(self.path.read_text(encoding="utf-8"))
        self.assertEqual(dumped["kind"], "ssid-traffic")


if __name__ == "__main__":
    unittest.main()


class VirtualInterfaceTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = Path(self.tmp.name) / "ssid.json"

    def tearDown(self):
        self.tmp.cleanup()

    def test_virtual_interfaces_add_no_off_wifi_bytes(self):
        tracker = ssid_traffic.SsidTracker(path=self.path, save_seconds=0.0)
        doc = tracker.record(
            {"eth0": (100.0, 10.0), "docker0": (100.0, 10.0), "veth1": (100.0, 10.0), "wg0": (100.0, 10.0)},
            elapsed=1.0,
            ssid="Maison",
            ssid_interface="wlan0",
            wireless=["wlan0"],
            moment=epoch(2026, 12, 18),
            exclude_interfaces=("docker0", "veth1", "wg0"),
        )
        day = list(doc["days"].values())[0]
        self.assertEqual(day, {"Hors Wi-Fi": {"rx": 100, "tx": 10}})
