import json
import tempfile
import threading
import unittest
from datetime import datetime
from pathlib import Path
from unittest import mock

from network_monitor import actions, alertd, config as cfg, contract, quota_notify


def quota_doc(consumed, limit=1000, period="month", start="2026-12-01", end="2026-12-31", **extra):
    doc = {
        "enabled": True,
        "bytes": limit,
        "consumed": consumed,
        "remaining": max(limit - consumed, 0),
        "over": max(consumed - limit, 0),
        "period": period,
        "start": start,
        "end": end,
        "interface": "",
        "error": "",
    }
    doc.update(extra)
    return doc


class QuotaStateMachineTests(unittest.TestCase):
    def setUp(self):
        self.now = datetime(2026, 12, 21, 10, 0, 0).astimezone()

    def evaluate(self, consumed, state=None, now=None, **kwargs):
        return quota_notify.evaluate(
            quota_doc(consumed), state, now=now or self.now, **kwargs
        )

    def test_crossing_ninety_warns_once_then_hundred_exceeds(self):
        state, actions = self.evaluate(890)
        self.assertEqual(actions, [])
        state, actions = self.evaluate(900, state)
        self.assertEqual([a["type"] for a in actions], ["quota_warning"])
        self.assertEqual(actions[0]["event"]["type"], "quota_warning")
        self.assertEqual(actions[0]["event"]["percent"], 90)
        state, actions = self.evaluate(950, state)
        self.assertEqual(actions, [])
        state, actions = self.evaluate(1000, state)
        self.assertEqual([a["type"] for a in actions], ["quota_exceeded"])
        self.assertEqual(actions[0]["event"]["type"], "quota_exceeded")
        self.assertEqual(actions[0]["event"]["percent"], 100)
        # Le dépassement ne supprime pas l'avertissement (les deux flags restent).
        self.assertTrue(state["warned"])
        self.assertTrue(state["exceeded"])
        state, actions = self.evaluate(1050, state)
        self.assertEqual(actions, [])

    def test_direct_jump_over_hundred_only_exceeds(self):
        state, actions = self.evaluate(1200)
        self.assertEqual([a["type"] for a in actions], ["quota_exceeded"])
        self.assertFalse(state["warned"])
        self.assertEqual(actions[0]["event"]["over"], 200)
        self.assertEqual(actions[0]["urgency"], "critical")

    def test_no_duplicate_within_same_period(self):
        state, _ = self.evaluate(900)
        _, again = self.evaluate(900, state)
        self.assertEqual(again, [])
        state, _ = self.evaluate(1000, state)
        _, again = self.evaluate(1000, state)
        self.assertEqual(again, [])

    def test_period_change_resets_alerts(self):
        state, _ = self.evaluate(1000)
        self.assertTrue(state["exceeded"])
        next_doc = quota_doc(950, period="month", start="2027-01-01", end="2027-01-31")
        state, actions = quota_notify.evaluate(next_doc, state, now=self.now)
        self.assertEqual([a["type"] for a in actions], ["quota_warning"])
        self.assertEqual(state["key"], "month|2027-01-01|2027-01-31")

    def test_daily_reminder_once_per_day_when_enabled(self):
        state, _ = self.evaluate(1000)
        next_day = datetime(2026, 12, 22, 9, 0, 0).astimezone()
        state, actions = self.evaluate(1100, state, now=next_day)
        self.assertEqual([a["type"] for a in actions], ["quota_reminder"])
        self.assertEqual(actions[0]["event"]["type"], "quota_reminder")
        _, again = self.evaluate(1200, state, now=next_day)
        self.assertEqual(again, [])
        day_after = datetime(2026, 12, 23, 9, 0, 0).astimezone()
        state, actions = self.evaluate(1200, state, now=day_after)
        self.assertEqual([a["type"] for a in actions], ["quota_reminder"])

    def test_daily_reminder_disabled_emits_nothing(self):
        state, _ = self.evaluate(1000, reminder_enabled=False)
        next_day = datetime(2026, 12, 22, 9, 0, 0).astimezone()
        _, actions = self.evaluate(1100, state, now=next_day, reminder_enabled=False)
        self.assertEqual(actions, [])

    def test_no_reminder_same_day_as_exceeded(self):
        state, actions = self.evaluate(1000)
        self.assertEqual([a["type"] for a in actions], ["quota_exceeded"])
        later = datetime(2026, 12, 21, 23, 0, 0).astimezone()
        _, actions = self.evaluate(1000, state, now=later)
        self.assertEqual(actions, [])

    def test_disabled_or_error_clears_state_and_requests_clear(self):
        state, _ = self.evaluate(1000)
        state, actions = quota_notify.evaluate(quota_doc(1000, enabled=False), state, now=self.now)
        self.assertEqual(actions, [{"type": "clear"}])
        self.assertEqual(state["key"], "")
        self.assertFalse(state["exceeded"])
        _, actions = quota_notify.evaluate(quota_doc(1000, enabled=False), state, now=self.now)
        self.assertEqual(actions, [])
        state, _ = self.evaluate(1000)
        _, actions = quota_notify.evaluate(
            quota_doc(1000, error="vnstat indisponible"), state, now=self.now
        )
        self.assertEqual(actions, [{"type": "clear"}])

    def test_alerts_disabled_suppresses_everything(self):
        _, actions = self.evaluate(1000, alerts_enabled=False)
        self.assertEqual(actions, [])

    def test_event_has_shared_fields(self):
        _, actions = self.evaluate(1200)
        event = actions[0]["event"]
        for key in ("ts", "type", "percent", "consumed", "bytes", "over", "period", "start", "end", "interface"):
            self.assertIn(key, event)
        self.assertEqual(event["consumed"], 1200)
        self.assertEqual(event["bytes"], 1000)
        self.assertEqual(event["over"], 200)
        self.assertEqual(event["period"], "month")
        self.assertEqual(event["start"], "2026-12-01")
        self.assertEqual(event["end"], "2026-12-31")

    def test_state_round_trip_is_atomic(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "notify-state.json"
            state, _ = self.evaluate(1000)
            quota_notify.save_state(state, path)
            loaded = quota_notify.load_state(path)
            self.assertEqual(loaded, quota_notify.normalize_state(state))
            self.assertEqual(json.loads(path.read_text())["version"], 1)
            self.assertFalse((Path(tmp) / "notify-state.json.tmp").exists())

    def test_summary_body_reports_active_network_and_quota(self):
        body = quota_notify.summary_body(quota_doc(500), "Maison", 700, 300, "10:30")
        self.assertEqual(
            body.splitlines(),
            [
                "Maison : 700 o",
                "Mobile : 300 o",
                "Partage Wi-Fi : 0 o",
                "Quota : 50 % · reste 500 o",
                "Dernier relevé : 10:30",
            ],
        )
        mobile = quota_notify.summary_body(
            quota_doc(500), "Données mobiles", 300, 300, "10:30"
        )
        self.assertEqual(
            mobile.splitlines(),
            [
                "Données mobiles : 300 o",
                "Partage Wi-Fi : 0 o",
                "Quota : 50 % · reste 500 o",
                "Dernier relevé : 10:30",
            ],
        )
        for label in ("SSID masqué", "Hors Wi-Fi"):
            lines = quota_notify.summary_body(quota_doc(500), label, 40, 300, "10:30").splitlines()
            self.assertEqual(lines[0], f"{label} : 40 o")
            self.assertEqual(lines[1], "Mobile : 300 o")
        exceeded = quota_notify.summary_body(quota_doc(1200), "Hors Wi-Fi", 0, 0, "10:30")
        self.assertIn("Quota dépassé : 120 %", exceeded)
        unavailable = quota_notify.summary_body(
            quota_doc(500), "Hors Wi-Fi", 0, 0, "10:30", 0, shared_error="mesure indisponible"
        )
        self.assertEqual(unavailable.splitlines()[2], "Partage Wi-Fi : indisponible")

    def test_quota_notifications_use_the_network_monitor_icon(self):
        for event_type in (
            quota_notify.TYPE_WARNING,
            quota_notify.TYPE_EXCEEDED,
            quota_notify.TYPE_REMINDER,
            "inconnu",
        ):
            self.assertEqual(quota_notify.icon_for(event_type), "network-monitor")


class AlertSettingsQuotaReminderTests(unittest.TestCase):
    def test_quota_reminder_defaults_to_true_and_is_saved(self):
        clean, errors = actions.validate(
            {
                "enabled": True,
                "spike_mb_per_s": 3.0,
                "spike_samples": 2,
                "cooldown_s": 300,
                "notify_new_apps": True,
                "min_app_bytes": 4096,
            }
        )
        self.assertEqual(errors, [])
        self.assertTrue(clean["quota_reminder"])
        clean, errors = actions.validate(
            {
                "enabled": True,
                "spike_mb_per_s": 3.0,
                "spike_samples": 2,
                "cooldown_s": 300,
                "notify_new_apps": True,
                "quota_reminder": False,
                "min_app_bytes": 4096,
            }
        )
        self.assertEqual(errors, [])
        self.assertFalse(clean["quota_reminder"])

    def test_continuous_defaults_to_false_and_is_saved(self):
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
        self.assertFalse(clean["continuous"])
        clean, errors = actions.validate({**base, "continuous": True})
        self.assertEqual(errors, [])
        self.assertTrue(clean["continuous"])

    def test_format_events_labels_quota_events(self):
        formatted = actions._format_events(
            [
                {"type": "quota_warning", "percent": 90, "consumed": 900, "bytes": 1000},
                {
                    "type": "quota_exceeded",
                    "percent": 110,
                    "consumed": 1100,
                    "bytes": 1000,
                    "over": 100,
                },
                {"type": "quota_reminder", "percent": 120, "consumed": 1200, "bytes": 1000, "over": 200},
            ]
        )
        self.assertEqual(
            [item["label"] for item in formatted],
            ["Quota presque atteint", "Quota dépassé", "Rappel de quota"],
        )
        self.assertIn("90 %", formatted[0]["detail"])
        self.assertIn("dépassement", formatted[1]["detail"])

    def test_format_events_spike_attribution_and_legacy(self):
        legacy = actions._format_events(
            [{"type": "spike", "down_bps": 2048, "up_bps": 0, "threshold_mb_s": 3.0}]
        )[0]
        self.assertEqual(legacy["label"], "Pic de trafic")
        self.assertNotIn("Attribution", legacy["detail"])

        socket_event = actions._format_events(
            [
                {
                    "type": "spike",
                    "down_bps": 2048,
                    "up_bps": 0,
                    "threshold_mb_s": 3.0,
                    "app": "firefox",
                    "pid": 1234,
                    "attribution": "socket",
                }
            ]
        )[0]
        self.assertIn("Principal contributeur : firefox (PID 1234)", socket_event["detail"])

        foreground = actions._format_events(
            [
                {
                    "type": "spike",
                    "app": "YouTube",
                    "attribution": "foreground",
                }
            ]
        )[0]
        self.assertIn("Application au premier plan : YouTube (indicatif)", foreground["detail"])

        unknown = actions._format_events(
            [{"type": "spike", "attribution": "unknown"}]
        )[0]
        self.assertIn("Attribution : non attribuée", unknown["detail"])


class AlertDaemonQuotaTests(unittest.TestCase):
    def test_evaluate_quota_writes_events_and_notifies_with_action(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            events = base / "events.jsonl"
            events.write_text("", encoding="utf-8")
            doc = quota_doc(900)
            with (
                mock.patch.object(alertd, "Store", return_value=mock.MagicMock()),
                mock.patch.object(alertd.prefs, "publish_tracking"),
                mock.patch.object(alertd.prefs, "publish_quota", return_value=quota_doc(0)),
                mock.patch.object(alertd.lan, "current_ssid", return_value=("", "")),
                mock.patch.object(alertd.lan, "wireless_interfaces", return_value=[]),
                mock.patch.object(alertd.lan, "interface_addresses", return_value={}),
                mock.patch.object(cfg, "STATE_DIR", base),
                mock.patch.object(cfg, "EVENTS_FILE", events),
                mock.patch.object(alertd, "notify") as notify,
            ):
                daemon = alertd.AlertDaemon(dry_run=True)
                try:
                    daemon._evaluate_quota(doc)
                finally:
                    daemon._writer.close()
            lines = [json.loads(line) for line in events.read_text().splitlines() if line.strip()]
            self.assertEqual(len(lines), 1)
            self.assertEqual(lines[0]["type"], "quota_warning")
            self.assertEqual(lines[0]["percent"], 90)
            notify.assert_called_once()
            kwargs = notify.call_args.kwargs
            self.assertEqual(kwargs["action"], "Gérer")
            self.assertEqual(kwargs["dry_run"], True)
            state = json.loads((base / "notify-state.json").read_text())
            self.assertTrue(state["warned"])
            self.assertEqual(state["key"], "month|2026-12-01|2026-12-31")

    def test_clear_on_disable_and_period_change(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            events = base / "events.jsonl"
            events.write_text("", encoding="utf-8")
            with (
                mock.patch.object(alertd, "Store", return_value=mock.MagicMock()),
                mock.patch.object(alertd.prefs, "publish_tracking"),
                mock.patch.object(alertd.prefs, "publish_quota", return_value=quota_doc(0)),
                mock.patch.object(alertd.lan, "current_ssid", return_value=("", "")),
                mock.patch.object(alertd.lan, "wireless_interfaces", return_value=[]),
                mock.patch.object(alertd.lan, "interface_addresses", return_value={}),
                mock.patch.object(cfg, "STATE_DIR", base),
                mock.patch.object(cfg, "EVENTS_FILE", events),
                mock.patch.object(alertd, "notify"),
                mock.patch.object(alertd, "clear_quota_notifications") as clear,
            ):
                daemon = alertd.AlertDaemon(dry_run=True)
                try:
                    daemon._evaluate_quota(quota_doc(1000))
                    self.assertEqual(clear.call_count, 0)
                    daemon._evaluate_quota(
                        quota_doc(950, start="2027-01-01", end="2027-01-31")
                    )
                    self.assertEqual(clear.call_count, 1)
                    daemon._evaluate_quota(quota_doc(950, enabled=False))
                    self.assertEqual(clear.call_count, 2)
                finally:
                    daemon._writer.close()

    def test_send_summary_replaces_previous_id(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            daemon = alertd.AlertDaemon.__new__(alertd.AlertDaemon)
            daemon._quota_state_lock = threading.Lock()
            daemon._quota_state = {"summary_id": 7}
            with (
                mock.patch.object(cfg, "STATE_DIR", base),
                mock.patch.object(alertd.subprocess, "run") as run,
            ):
                run.return_value = mock.Mock(returncode=0, stdout="42\n", stderr="")
                daemon._send_summary("ligne")
            command = run.call_args.args[0]
            self.assertIn("--print-id", command)
            self.assertIn("--replace-id=7", command)
            self.assertIn("--expire-time=0", command)
            self.assertEqual(daemon._quota_state["summary_id"], 42)
            state = json.loads((base / "notify-state.json").read_text())
            self.assertEqual(state["summary_id"], 42)

    def _summary_daemon(self, summary_id, enabled):
        daemon = alertd.AlertDaemon.__new__(alertd.AlertDaemon)
        daemon._quota_state_lock = threading.Lock()
        daemon._quota_state = {"summary_id": summary_id}
        daemon._summary_generation = 0
        daemon.alerts = {"summary_notification": enabled}
        return daemon

    def test_disabled_summary_closes_existing_notification_and_clears_state(self):
        with tempfile.TemporaryDirectory() as tmp:
            daemon = self._summary_daemon(7, False)
            with (
                mock.patch.object(cfg, "STATE_DIR", Path(tmp)),
                mock.patch.object(alertd, "close_notification") as close,
                mock.patch.object(threading, "Thread") as thread,
            ):
                daemon._update_summary({})
            close.assert_called_once_with(7)
            thread.assert_not_called()
            self.assertEqual(daemon._quota_state["summary_id"], 0)
            saved = json.loads((Path(tmp) / "notify-state.json").read_text())
            self.assertEqual(saved["summary_id"], 0)

    def test_in_flight_summary_is_closed_when_setting_turns_off(self):
        with tempfile.TemporaryDirectory() as tmp:
            daemon = self._summary_daemon(0, True)
            started = threading.Event()
            release = threading.Event()

            def fake_run(*_args, **_kwargs):
                started.set()
                release.wait(2)
                return mock.Mock(returncode=0, stdout="42\n", stderr="")

            with (
                mock.patch.object(cfg, "STATE_DIR", Path(tmp)),
                mock.patch.object(alertd.subprocess, "run", side_effect=fake_run),
                mock.patch.object(alertd, "close_notification") as close,
            ):
                sender = threading.Thread(
                    target=daemon._send_summary,
                    args=("ligne", daemon._summary_generation),
                )
                sender.start()
                self.assertTrue(started.wait(2))
                daemon._disable_summary()
                release.set()
                sender.join(2)
            close.assert_called_once_with(42)
            self.assertEqual(daemon._quota_state["summary_id"], 0)
            self.assertFalse((Path(tmp) / "notify-state.json").exists())


if __name__ == "__main__":
    unittest.main()
