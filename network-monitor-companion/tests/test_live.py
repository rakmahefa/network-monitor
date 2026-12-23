import json
import tempfile
import time
import unittest
from pathlib import Path

from network_monitor import contract, live


class LiveContractTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = Path(self.tmp.name) / "live-rate.json"
        self.ssid_path = Path(self.tmp.name) / "ssid-samples.json"

    def tearDown(self):
        self.tmp.cleanup()

    def test_publish_rates_writes_totals_and_interfaces(self):
        doc = live.publish_rates(
            {"wlan0": (1200.0, 300.0), "lo": (5.0, 5.0)},
            elapsed=1.0,
            ssid="Maison",
            ssid_interface="wlan0",
            apps={("firefox", "Maison", "wlan0"): (320.0, 64.0)},
            path=self.path,
            moment=time.time() - 3,
        )
        self.assertEqual(doc["rx_bps"], 1205.0)
        self.assertEqual(doc["interfaces"]["wlan0"]["ssid"], "Maison")
        self.assertEqual(doc["interfaces"]["lo"]["ssid"], "")
        self.assertEqual(
            doc["apps"],
            [{"app": "firefox", "network": "Maison", "iface": "wlan0", "rx_bps": 320.0, "tx_bps": 64.0}],
        )

        read = live.read_live(self.path)
        self.assertEqual(read["version"], contract.VERSION)
        self.assertGreaterEqual(read["age_s"], 2.5)

    def test_ssid_samples_are_kept_with_interface_and_ssid(self):
        live.record_ssid_samples(
            {"wlan0": (10.0, 2.0)}, ssid="Maison", ssid_interface="wlan0",
            path=self.ssid_path,
        )
        doc = live.record_ssid_samples(
            {"wlan0": (20.0, 4.0)}, ssid="Maison", ssid_interface="wlan0",
            path=self.ssid_path,
        )
        self.assertEqual(doc["version"], contract.VERSION)
        self.assertEqual(len(doc["samples"]), 2)
        self.assertEqual(doc["samples"][-1]["interface"], "wlan0")
        self.assertEqual(doc["samples"][-1]["ssid"], "Maison")
        self.assertEqual(doc["samples"][-1]["rx_bps"], 20.0)

    def test_no_wifi_means_no_sample_file(self):
        self.assertIsNone(
            live.record_ssid_samples({}, ssid="", ssid_interface="", path=self.ssid_path)
        )
        self.assertFalse(self.ssid_path.exists())

    def test_ssid_recorder_buffers_samples_between_writes(self):
        recorder = live.SsidRecorder(path=self.ssid_path, save_seconds=30.0)
        # Premier échantillon : écrit tout de suite (fichier initial).
        recorder.record({"wlan0": (10.0, 1.0)}, ssid="Maison", ssid_interface="wlan0")
        self.assertTrue(self.ssid_path.exists())
        # Les suivants restent en mémoire jusqu'au délai.
        self.assertIsNone(
            recorder.record({"wlan0": (20.0, 2.0)}, ssid="Maison", ssid_interface="wlan0")
        )
        on_disk = contract.read_json(self.ssid_path, "ssid-samples")
        self.assertEqual(len(on_disk["samples"]), 1)
        flushed = recorder.flush()
        self.assertEqual(len(flushed["samples"]), 2)
        on_disk = contract.read_json(self.ssid_path, "ssid-samples")
        self.assertEqual(len(on_disk["samples"]), 2)


if __name__ == "__main__":
    unittest.main()
