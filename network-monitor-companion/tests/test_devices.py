import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from network_monitor import contract, devices


class DevicesContractTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = Path(self.tmp.name) / "devices.json"

    def tearDown(self):
        self.tmp.cleanup()

    def test_build_and_read_round_trip(self):
        doc = devices.build(
            [
                {
                    "name": "Passerelle",
                    "ip": "192.168.1.1",
                    "mac": "aa:bb:cc:dd:ee:ff",
                    "interface": "wlan0",
                    "state": "REACHABLE",
                    "role": "Passerelle",
                    "ssid": "Maison",
                },
                {"name": "", "ip": "192.168.1.2"},
            ],
            ssid="Maison",
            ssid_interface="wlan0",
        )
        self.assertEqual(doc["version"], contract.VERSION)
        self.assertEqual(doc["count"], 2)
        self.assertEqual(doc["ssid"], "Maison")
        contract.atomic_write(self.path, doc)

        read = devices.read(self.path)
        self.assertEqual(read["devices"][0]["ip"], "192.168.1.1")
        self.assertEqual(read["devices"][1]["mac"], "")
        self.assertTrue(Path(self.path).exists())

    def test_missing_file_is_an_explicit_error(self):
        with self.assertRaises(contract.ContractError) as context:
            devices.read(self.path)
        self.assertIn("absent", str(context.exception))

    def test_unknown_version_is_rejected(self):
        contract.atomic_write(
            self.path,
            {"version": 99, "kind": "devices", "devices": []},
        )
        with self.assertRaises(contract.ContractError) as context:
            devices.read(self.path)
        self.assertIn("version", str(context.exception))

    def test_bad_shape_is_rejected(self):
        contract.atomic_write(
            self.path,
            {"version": contract.VERSION, "kind": "devices", "devices": [{"name": "x"}]},
        )
        with self.assertRaises(contract.ContractError):
            devices.read(self.path)

    def test_cli_json_writes_the_same_document(self):
        from network_monitor import cli

        found = [{"name": "PC", "ip": "10.0.0.4", "mac": "", "interface": "eth0",
                  "state": "STALE", "role": ""}]
        with mock.patch.object(cli.lan, "neighbors", return_value=found), \
                mock.patch.object(cli.lan, "current_ssid", return_value=("", "")), \
                mock.patch.object(devices, "DEVICES_FILE", self.path), \
                mock.patch("sys.stdout") as stdout:
            code = cli.devices_cmd(["--json", "--write"])
        self.assertEqual(code, 0)
        written = devices.read(self.path)
        self.assertEqual(written["devices"][0]["ip"], "10.0.0.4")
        self.assertIn('"version"', "".join(call.args[0] for call in stdout.write.call_args_list))


if __name__ == "__main__":
    unittest.main()
