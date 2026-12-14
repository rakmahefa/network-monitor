import unittest
from unittest import mock

from glasswire import lan


class SsidTests(unittest.TestCase):
    def test_nmcli_connected_wifi(self):
        def fake_run(args, timeout=6):
            if args[:3] == ["nmcli", "-t", "-f"] and args[3] == "DEVICE,TYPE,STATE":
                return "lo:loopback:unmanaged\nwlp2s0:wifi:connected\n"
            if args[:3] == ["nmcli", "-t", "-f"] and args[3] == "active,ssid":
                return "non:Voisin\noui:Maison 5G\n"
            return ""

        with mock.patch.object(lan, "_run", side_effect=fake_run), \
                mock.patch.object(lan, "wireless_interfaces", return_value=["wlp2s0"]):
            self.assertEqual(lan.current_ssid(), ("Maison 5G", "wlp2s0"))

    def test_iw_fallback_when_nmcli_has_no_ssid(self):
        def fake_run(args, timeout=6):
            if args[:2] == ["iw", "dev"]:
                return "Connected to aa:bb:cc\n\tSSID: Atelier\n"
            return ""

        with mock.patch.object(lan, "_run", side_effect=fake_run), \
                mock.patch.object(lan, "wireless_interfaces", return_value=["wlp2s0"]):
            self.assertEqual(lan.current_ssid(), ("Atelier", "wlp2s0"))

    def test_no_wifi_returns_empty_values(self):
        with mock.patch.object(lan, "_run", return_value=""), \
                mock.patch.object(lan, "wireless_interfaces", return_value=[]):
            self.assertEqual(lan.current_ssid(), ("", ""))

    def test_neighbors_tag_only_the_connected_wifi_interface(self):
        neigh = (
            "192.168.1.1 dev wlan0 lladdr aa:bb:cc:dd:ee:ff REACHABLE\n"
            "192.168.1.2 dev eth0 lladdr 11:22:33:44:55:66 STALE\n"
        )

        def fake_run(args, timeout=6):
            if args[:2] == ["ip", "neigh"]:
                return neigh
            if args[:2] == ["ip", "-o"] and args[2] == "addr":
                return "2: eth0 inet 192.168.1.50/24 brd 192.168.1.255 scope global eth0\n"
            return ""

        with mock.patch.object(lan, "_run", side_effect=fake_run), \
                mock.patch.object(lan, "current_ssid", return_value=("Maison", "wlan0")), \
                mock.patch.object(lan, "_hostnames", return_value={}):
            devices = lan.neighbors()
        by_ip = {device["ip"]: device for device in devices}
        self.assertEqual(by_ip["192.168.1.1"]["ssid"], "Maison")
        self.assertEqual(by_ip["192.168.1.2"]["ssid"], "")


if __name__ == "__main__":
    unittest.main()
