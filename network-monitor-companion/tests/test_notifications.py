import contextlib
import io
import unittest
from unittest import mock

from network_monitor import actions, alertd, notifications


class BaseArgvTests(unittest.TestCase):
    def test_the_notification_is_attached_to_the_desktop_entry(self):
        """Sans ce hint, Plasma ne rattache pas la notification à l'application."""
        argv = notifications.base_argv()
        self.assertEqual(argv[0], "notify-send")
        self.assertIn("--app-name=Network Monitor", argv)
        self.assertIn("--icon=network-monitor", argv)
        self.assertIn("--urgency=normal", argv)
        self.assertIn("--hint=string:desktop-entry:network-monitor", argv)

    def test_icon_and_urgency_are_passed_through(self):
        argv = notifications.base_argv("autre-icone", "critical")
        self.assertIn("--icon=autre-icone", argv)
        self.assertIn("--urgency=critical", argv)

    def test_the_summary_and_body_come_last(self):
        argv = alertd.notification_argv("Titre", "Corps")
        self.assertEqual(argv[-2:], ["Titre", "Corps"])
        self.assertNotIn("--action=gerer=None", argv)
        self.assertFalse([item for item in argv if item.startswith("--action=")])


class ActionArgvTests(unittest.TestCase):
    def test_an_explicit_action_keeps_its_key(self):
        argv = alertd.notification_argv(
            "Pic de trafic réseau", "Corps", action="Arrêter firefox", action_key="stop"
        )
        self.assertIn("--action=stop=Arrêter firefox", argv)

    def test_the_identifier_is_forwarded_only_with_an_action(self):
        with_id = alertd.notification_argv("T", "C", action="Ouvrir", action_key="default", id_fd=7)
        self.assertIn("--action=default=Ouvrir", with_id)
        self.assertIn("--id-fd=7", with_id)
        without_id = alertd.notification_argv("T", "C", action="Ouvrir", action_key="default")
        self.assertFalse([item for item in without_id if item.startswith("--id-fd=")])


class DefaultActionTests(unittest.TestCase):
    def test_a_notification_without_action_opens_the_app(self):
        """Sur Plasma Mobile, toucher une notification sans action ne fait rien."""
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            alertd.notify("Nouvelle application connectée", "firefox utilise le réseau", dry_run=True)
        self.assertIn("[action: Ouvrir]", output.getvalue())

    def test_an_explicit_action_is_not_replaced(self):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            alertd.notify("Quota", "Corps", dry_run=True, action="Gérer")
        self.assertIn("[action: Gérer]", output.getvalue())
        self.assertNotIn("[action: Ouvrir]", output.getvalue())

    def test_opening_the_app_targets_the_requested_page(self):
        with mock.patch.object(alertd.subprocess, "Popen") as popen:
            alertd.open_quota_page()
        self.assertEqual(popen.call_args.args[0], ["network-monitor"])
        self.assertEqual(popen.call_args.kwargs["env"]["NETWORK_MONITOR_OPEN"], "quota")


class MissingNotifySendTests(unittest.TestCase):
    def test_the_reason_names_the_package_to_install(self):
        with mock.patch.object(notifications.shutil, "which", return_value=None):
            self.assertFalse(notifications.available())
        self.assertIn("libnotify", notifications.missing_reason())

    def test_the_test_notification_says_why_it_cannot_run(self):
        with mock.patch.object(notifications.shutil, "which", return_value=None), mock.patch.object(
            actions, "_run"
        ) as run:
            result = actions.test_notification()
        run.assert_not_called()
        self.assertFalse(result["ok"])
        self.assertIn("libnotify", result["error"])

    def test_the_daemon_warns_once_when_notifications_are_unavailable(self):
        daemon = alertd.AlertDaemon(dry_run=False)
        output = io.StringIO()
        with mock.patch.object(notifications, "available", return_value=False), mock.patch.object(
            daemon, "tick"
        ), mock.patch.object(daemon._store, "prime_start"), mock.patch.object(
            alertd, "WINDOW_SECONDS", 0.01
        ), mock.patch.object(daemon._writer, "close"), contextlib.redirect_stdout(output):
            daemon.run(duration=0.01)
        self.assertIn("attention : notifications indisponibles", output.getvalue())

    def test_a_dry_run_stays_quiet(self):
        daemon = alertd.AlertDaemon(dry_run=True)
        output = io.StringIO()
        with mock.patch.object(notifications, "available", return_value=False), mock.patch.object(
            daemon, "tick"
        ), mock.patch.object(daemon._store, "prime_start"), mock.patch.object(
            alertd, "WINDOW_SECONDS", 0.01
        ), mock.patch.object(daemon._writer, "close"), contextlib.redirect_stdout(output):
            daemon.run(duration=0.01)
        self.assertNotIn("notifications indisponibles", output.getvalue())


if __name__ == "__main__":
    unittest.main()
