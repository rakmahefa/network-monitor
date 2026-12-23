import json
import tempfile
import unittest
from datetime import date
from pathlib import Path
from unittest import mock

from network_monitor import config as cfg
from network_monitor import prefs


class QuotaTests(unittest.TestCase):
    def test_month_quota_computes_consumed_and_remaining(self):
        quota = {"enabled": True, "bytes": 10 * 1024 ** 3, "period": "month",
                 "start": "", "end": "", "interface": ""}
        entries = [
            ("wlan0", date(2026, 12, 1), 2 * 1024 ** 3, 0),
            ("wlan0", date(2026, 12, 10), 3 * 1024 ** 3, 1024 ** 3),
            ("wlan0", date(2026, 11, 30), 50 * 1024 ** 3, 0),
        ]
        doc = prefs.compute_quota(quota, today=date(2026, 12, 10), days=entries)
        self.assertTrue(doc["enabled"])
        self.assertEqual(doc["consumed"], 6 * 1024 ** 3)
        self.assertEqual(doc["remaining"], 4 * 1024 ** 3)
        self.assertEqual(doc["over"], 0)
        self.assertEqual(doc["days_left"], 22)
        self.assertEqual(doc["end"], "2026-12-31")
        self.assertEqual(doc["daily_allowance"], (4 * 1024 ** 3) // 22)

    def test_interface_filter_and_overflow_floor_at_zero(self):
        quota = {"enabled": True, "bytes": 1024 ** 3, "period": "custom",
                 "start": "2026-12-01", "end": "2026-12-05", "interface": "eth0"}
        entries = [
            ("eth0", date(2026, 12, 2), 2 * 1024 ** 3, 0),
            ("wlan0", date(2026, 12, 2), 8 * 1024 ** 3, 0),
        ]
        doc = prefs.compute_quota(quota, today=date(2026, 12, 10), days=entries)
        self.assertEqual(doc["consumed"], 2 * 1024 ** 3)
        self.assertEqual(doc["remaining"], 0)
        self.assertEqual(doc["over"], 1024 ** 3)
        self.assertEqual(doc["days_left"], 0)
        self.assertEqual(doc["daily_allowance"], 0)

    def test_disabled_quota_does_not_query_vnstat(self):
        with mock.patch.object(prefs, "vnstat_days", side_effect=AssertionError("appelé")):
            doc = prefs.compute_quota({"enabled": False, "bytes": 5 * 1024 ** 3},
                                      today=date(2026, 12, 10))
        self.assertFalse(doc["enabled"])
        self.assertEqual(doc["consumed"], 0)
        self.assertEqual(doc["error"], "")

    def test_validation_reports_bad_fields(self):
        _clean, errors = prefs.validate_quota(
            {"enabled": True, "bytes": 10, "period": "année", "start": "hier", "end": ""}
        )
        joined = " ".join(errors)
        self.assertIn("bytes", joined)
        self.assertIn("period", joined)

        _clean, errors = prefs.validate_quota(
            {"enabled": True, "bytes": 1024 ** 3, "period": "custom",
             "start": "2026-12-10", "end": "2026-12-01"}
        )
        self.assertIn("end doit être après start", errors[0])


class PersistenceTests(unittest.TestCase):
    def test_save_tracking_writes_config_and_doc(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            known = {"codex": {"first_seen": "2026-12-01T10:00:00"},
                     "steam": {"first_seen": "2026-12-02T10:00:00"}}
            with mock.patch.object(cfg, "CONFIG_DIR", tmp_path), \
                    mock.patch.object(cfg, "STATE_DIR", tmp_path), \
                    mock.patch.object(cfg, "CONFIG_FILE", tmp_path / "config.json"), \
                    mock.patch.object(cfg, "KNOWN_APPS_FILE", tmp_path / "known_apps.json"):
                (tmp_path / "known_apps.json").write_text(json.dumps(known), encoding="utf-8")
                result = prefs.save_tracking({"excluded_apps": ["steam", " steam ", ""]})
                self.assertFalse(result["ok"])
                result = prefs.save_tracking({"excluded_apps": ["steam", " steam "]})
                self.assertTrue(result["ok"])
                written = json.loads((tmp_path / "config.json").read_text(encoding="utf-8"))
                self.assertEqual(written["tracking"]["excluded_apps"], ["steam"])
                doc = json.loads((tmp_path / "tracking.json").read_text(encoding="utf-8"))
                self.assertEqual(doc["kind"], "tracking")
                self.assertEqual(doc["total"], 2)
                self.assertEqual(doc["tracked"], 1)
                self.assertEqual(doc["hidden"], 1)

    def test_save_quota_writes_config_and_publishes_doc(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            days = [("wlan0", date(2026, 12, 2), 1024 ** 3, 0)]
            with mock.patch.object(cfg, "CONFIG_DIR", tmp_path), \
                    mock.patch.object(cfg, "STATE_DIR", tmp_path), \
                    mock.patch.object(cfg, "CONFIG_FILE", tmp_path / "config.json"), \
                    mock.patch.object(prefs, "vnstat_days", return_value=days):
                result = prefs.save_quota(
                    {"enabled": True, "bytes": 10 * 1024 ** 3, "period": "custom",
                     "start": "2026-12-01", "end": "2026-12-31", "interface": "wlan0"}
                )
                self.assertTrue(result["ok"], result)
                written = json.loads((tmp_path / "config.json").read_text(encoding="utf-8"))
                self.assertEqual(written["quota"]["interface"], "wlan0")
                doc = json.loads((tmp_path / "quota.json").read_text(encoding="utf-8"))
                self.assertEqual(doc["kind"], "quota")
                self.assertEqual(doc["consumed"], 1024 ** 3)
                self.assertEqual(doc["remaining"], 9 * 1024 ** 3)
                self.assertEqual(doc["interface"], "wlan0")


if __name__ == "__main__":
    unittest.main()
