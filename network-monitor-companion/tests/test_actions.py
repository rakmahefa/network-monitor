import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from network_monitor import actions, config as cfg


class AlertSettingsTests(unittest.TestCase):
    def test_validation_reports_each_bad_field(self):
        clean, errors = actions.validate(
            {
                "alerts": {
                    "enabled": True,
                    "spike_mb_per_s": 0.01,
                    "spike_samples": 3,
                    "cooldown_s": 10,
                    "notify_new_apps": False,
                    "min_app_bytes": "beaucoup",
                }
            }
        )
        self.assertNotIn("spike_mb_per_s", clean)
        self.assertNotIn("cooldown_s", clean)
        self.assertNotIn("min_app_bytes", clean)
        joined = " ".join(errors)
        self.assertIn("spike_mb_per_s", joined)
        self.assertIn("cooldown_s", joined)
        self.assertIn("min_app_bytes", joined)

    def test_valid_settings_are_normalised(self):
        clean, errors = actions.validate(
            {
                "enabled": True,
                "spike_mb_per_s": 2.5,
                "spike_samples": 2,
                "cooldown_s": 300,
                "notify_new_apps": True,
                "min_app_bytes": 4096,
            }
        )
        self.assertEqual(errors, [])
        self.assertEqual(clean["cooldown_s"], 300)
        self.assertEqual(clean["spike_mb_per_s"], 2.5)
        self.assertTrue(clean["summary_notification"])

    def test_summary_notification_is_a_bool_defaulting_to_true(self):
        base = {
            "enabled": True,
            "spike_mb_per_s": 3.0,
            "spike_samples": 2,
            "cooldown_s": 300,
            "notify_new_apps": True,
            "min_app_bytes": 4096,
        }
        clean, errors = actions.validate(base)
        self.assertEqual(errors, [])
        self.assertTrue(clean["summary_notification"])
        clean, errors = actions.validate({**base, "summary_notification": False})
        self.assertEqual(errors, [])
        self.assertFalse(clean["summary_notification"])
        with tempfile.TemporaryDirectory() as tmp:
            config_file = Path(tmp) / "config.json"
            with mock.patch.object(cfg, "CONFIG_DIR", Path(tmp)), \
                    mock.patch.object(cfg, "CONFIG_FILE", config_file):
                config = cfg.load_config()
                config["alerts"]["summary_notification"] = False
                cfg.save_config(config)
                state = actions.read_state()
            self.assertFalse(state["alerts"]["summary_notification"])
            self.assertEqual(
                json.loads(config_file.read_text(encoding="utf-8"))["alerts"][
                    "summary_notification"
                ],
                False,
            )

    def test_save_writes_atomic_config_and_reports_restart_failure(self):
        with tempfile.TemporaryDirectory() as tmp:
            config_file = Path(tmp) / "config.json"
            with mock.patch.object(cfg, "CONFIG_FILE", config_file), \
                    mock.patch.object(cfg, "CONFIG_DIR", Path(tmp)), \
                    mock.patch.object(actions, "service_state", return_value={"active": "active"}), \
                    mock.patch.object(actions, "_run", return_value=(1, "", "unit not found")):
                result = actions.save_settings(
                    {
                        "enabled": False,
                        "spike_mb_per_s": 1.5,
                        "spike_samples": 1,
                        "cooldown_s": 120,
                        "notify_new_apps": False,
                        "min_app_bytes": 2048,
                    }
                )
            self.assertFalse(result["ok"])
            self.assertIn("unit not found", result["errors"][0])
            written = json.loads(config_file.read_text(encoding="utf-8"))
            self.assertFalse(written["alerts"]["enabled"])
            self.assertEqual(written["alerts"]["spike_mb_per_s"], 1.5)
            self.assertFalse((Path(tmp) / "config.tmp").exists())

    def test_load_config_does_not_mutate_defaults(self):
        with tempfile.TemporaryDirectory() as tmp:
            config_file = Path(tmp) / "config.json"
            with mock.patch.object(cfg, "CONFIG_DIR", Path(tmp)), \
                    mock.patch.object(cfg, "CONFIG_FILE", config_file):
                config = cfg.load_config()
                config["alerts"]["enabled"] = False
                self.assertTrue(cfg.DEFAULTS["alerts"]["enabled"])
                config["tracking"]["excluded_apps"].append("steam")
                self.assertEqual(cfg.DEFAULTS["tracking"]["excluded_apps"], [])
                self.assertTrue(cfg.load_config()["alerts"]["enabled"])
                self.assertTrue(cfg.DEFAULTS["alerts"]["summary_notification"])

    def test_clear_events_replaces_the_journal(self):
        with tempfile.TemporaryDirectory() as tmp:
            events = Path(tmp) / "events.jsonl"
            events.write_text('{"ts": "2026-12-14T10:00:00"}\n', encoding="utf-8")
            with mock.patch.object(cfg, "EVENTS_FILE", events):
                self.assertTrue(actions.clear_events()["ok"])
            self.assertEqual(events.read_text(encoding="utf-8"), "")


if __name__ == "__main__":
    unittest.main()
