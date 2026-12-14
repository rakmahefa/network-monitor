import unittest

from glasswire import sockets


class SocketAddressTests(unittest.TestCase):
    def test_peer_address_parses_ipv4_and_ipv6(self):
        self.assertEqual(sockets.peer_address("192.168.1.10:443"), "192.168.1.10")
        self.assertEqual(sockets.peer_address("[2001:db8::1]:443"), "2001:db8::1")
        self.assertEqual(sockets.peer_address("[fe80::1]%wlan0:22"), "fe80::1")
        self.assertEqual(sockets.peer_address("::1:80"), "::1")
        self.assertEqual(sockets.peer_address("*:*"), "")
        self.assertEqual(sockets.peer_address("0.0.0.0:*"), "")
        self.assertEqual(sockets.peer_address(""), "")

    def test_by_ip_sums_without_previous(self):
        rows = [
            (1, 100, 10, "192.168.1.5"),
            (2, 50, 5, "192.168.1.5"),
            (3, 7, 1, "192.168.1.6"),
            (4, 9, 9, ""),
        ]
        totals = sockets.by_ip(rows)
        self.assertEqual(totals["192.168.1.5"], (150, 15))
        self.assertEqual(totals["192.168.1.6"], (7, 1))
        self.assertNotIn("", totals)

    def test_by_ip_uses_only_positive_deltas(self):
        previous = [
            (1, 100, 10, "192.168.1.5"),
            (2, 50, 5, "192.168.1.6"),
        ]
        rows = [
            (1, 160, 4, "192.168.1.5"),
            (2, 50, 5, "192.168.1.6"),
        ]
        totals = sockets.by_ip(rows, previous)
        self.assertEqual(totals, {"192.168.1.5": (60, 0)})


if __name__ == "__main__":
    unittest.main()
