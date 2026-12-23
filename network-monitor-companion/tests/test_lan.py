import unittest

from network_monitor import lan


class InterfaceAddressTests(unittest.TestCase):
    def test_ipv4_mapped_address_resolves_to_the_same_interface(self):
        addresses = lan.parse_interface_addresses(
            "3: wlp0s20f3    inet 192.168.0.26/24 scope global dynamic wlp0s20f3\n"
            "3: wlp0s20f3    inet6 fe80::4978:e95e:7f98:e047/64 scope link\n"
        )
        for text in (
            "::ffff:192.168.0.26",
            "::FFFF:192.168.0.26",
            "::ffff:c0a8:1a",
            "0:0:0:0:0:ffff:192.168.0.26",
        ):
            self.assertEqual(lan.interface_for_address(text, addresses), "wlp0s20f3", text)

    def test_plain_ipv4_ipv6_and_zone_still_resolve(self):
        addresses = lan.parse_interface_addresses(
            "2: wlan0 inet 192.168.1.20/24 scope global wlan0\n"
            "2: wlan0 inet6 2001:db8::20/64 scope global\n"
            "2: wlan0 inet6 fe80::1/64 scope link\n"
        )
        self.assertEqual(lan.interface_for_address("192.168.1.20", addresses), "wlan0")
        self.assertEqual(lan.interface_for_address("2001:db8::20", addresses), "wlan0")
        self.assertEqual(lan.interface_for_address("fe80::1%wlan0", addresses), "wlan0")
        self.assertEqual(lan.interface_for_address("fe80::1", addresses), "wlan0")

    def test_mapped_address_ambiguous_stays_unresolved(self):
        addresses = lan.parse_interface_addresses(
            "2: wlan0 inet 192.168.1.20/24 scope global wlan0\n"
            "3: eth0 inet 192.168.1.20/24 scope global eth0\n"
        )
        self.assertEqual(lan.interface_for_address("192.168.1.20", addresses), "")
        self.assertEqual(lan.interface_for_address("::ffff:192.168.1.20", addresses), "")

    def test_wildcards_and_invalid_addresses_return_empty(self):
        addresses = {"192.168.1.20": "wlan0"}
        for text in ("", "*", "0.0.0.0", "::", "pas-une-adresse"):
            self.assertEqual(lan.interface_for_address(text, addresses), "", text)

    def test_parse_normalizes_a_mapped_line(self):
        addresses = lan.parse_interface_addresses(
            "2: wlan0 inet 192.168.1.20/24 scope global wlan0\n"
            "2: wlan0 inet6 ::ffff:192.168.1.20/128 scope global\n"
        )
        self.assertEqual(addresses, {"192.168.1.20": "wlan0"})


if __name__ == "__main__":
    unittest.main()
