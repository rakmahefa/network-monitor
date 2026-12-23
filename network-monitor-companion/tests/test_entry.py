import sys
import unittest
from unittest import mock

from network_monitor import __main__ as entry


class AppDeprecationTests(unittest.TestCase):
    def test_app_opens_network_monitor_when_installed(self):
        with mock.patch.object(entry.shutil, "which", return_value="/usr/bin/network-monitor"), \
                mock.patch.object(entry.os, "execv") as execv:
            entry.open_ui(["--help"])
        execv.assert_called_once_with("/usr/bin/network-monitor", ["/usr/bin/network-monitor", "--help"])

    def test_app_prints_a_deprecation_message_without_binary(self):
        with mock.patch.object(entry.shutil, "which", return_value=None), \
                mock.patch("sys.stderr") as stderr:
            code = entry.open_ui([])
        text = "".join(call.args[0] for call in stderr.write.call_args_list)
        self.assertEqual(code, 1)
        self.assertIn("network-monitor", text)
        self.assertIn("n'est plus fournie", text)

    def test_alertd_and_cli_commands_still_exist(self):
        with mock.patch("network_monitor.alertd.main", return_value=0) as alertd, \
                mock.patch("network_monitor.cli.history_cmd", return_value=0) as history, \
                mock.patch("network_monitor.cli.devices_cmd", return_value=0) as devices, \
                mock.patch("network_monitor.actions.main", return_value=0) as actions:
            self.assertEqual(entry.main(["alertd"]), 0)
            self.assertEqual(entry.main(["history"]), 0)
            self.assertEqual(entry.main(["devices"]), 0)
            self.assertEqual(entry.main(["alerts", "--state"]), 0)
        alertd.assert_called_once()
        history.assert_called_once()
        devices.assert_called_once()
        actions.assert_called_once()


if __name__ == "__main__":
    unittest.main()
