import os
import signal
import socket
import unittest
from unittest import mock

from network_monitor import sockets


class SocketAddressTests(unittest.TestCase):
    def test_peer_address_parses_ipv4_and_ipv6(self):
        self.assertEqual(sockets.peer_address("192.168.1.10:443"), "192.168.1.10")
        self.assertEqual(sockets.peer_address("[2001:db8::1]:443"), "2001:db8::1")
        self.assertEqual(sockets.peer_address("[fe80::1]%wlan0:22"), "fe80::1")
        self.assertEqual(sockets.socket_address("[fe80::1%wlan0]:22"), "fe80::1%wlan0")
        self.assertEqual(sockets.peer_address("::1:80"), "::1")
        self.assertEqual(sockets.peer_address("*:*"), "")
        self.assertEqual(sockets.peer_address("0.0.0.0:*"), "")
        self.assertEqual(sockets.peer_address(""), "")
        self.assertEqual(sockets.peer_address("[::ffff:8.8.8.8]:443"), "8.8.8.8")
        self.assertEqual(sockets.peer_address("[::ffff:808:808]:443"), "8.8.8.8")

    def test_parse_ss_keeps_the_local_socket_address(self):
        output = """ESTAB 0 0 192.168.1.20:40000 203.0.113.10:443 users:(\"firefox\",pid=1,fd=3) ino:10
 cubic wscale:7,7 bytes_sent:20 bytes_received:120
ESTAB 0 0 10.0.0.20:40001 203.0.113.11:443 users:(\"firefox\",pid=1,fd=4) ino:11
 cubic wscale:7,7 bytes_sent:4 bytes_received:80
"""
        self.assertEqual(
            sockets.parse_ss(output),
            [
                (10, 120, 20, "192.168.1.20", "203.0.113.10"),
                (11, 80, 4, "10.0.0.20", "203.0.113.11"),
            ],
        )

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

    def test_by_ip_merges_ipv4_mapped_with_plain_ipv4(self):
        totals = sockets.by_ip(
            [
                (1, 100, 10, "::ffff:192.168.1.5"),
                (2, 50, 5, "192.168.1.5"),
                (3, 7, 1, "::ffff:c0a8:106"),
            ]
        )
        self.assertEqual(totals, {"192.168.1.5": (150, 15), "192.168.1.6": (7, 1)})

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


class OwnersCacheTests(unittest.TestCase):
    def test_owners_limits_the_scan_to_wanted_inodes(self):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
            inode = os.fstat(sock.fileno()).st_ino
            owners = sockets.owners({inode})
        self.assertEqual(set(owners), {inode})
        self.assertEqual(owners[inode][0], os.getpid())
        self.assertTrue(owners[inode][1])

    def test_owners_reuses_the_cache_and_purges_closed_inodes(self):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
            inode = os.fstat(sock.fileno()).st_ino
            cache = {}
            self.assertIn(inode, sockets.owners({inode}, cache))
            self.assertIn(inode, cache)
            self.assertEqual(sockets.owners(set(), cache), {})
            self.assertEqual(cache, {})

    def test_owners_remembers_invisible_inodes(self):
        missing = 2**63 - 1
        cache = {}
        self.assertEqual(sockets.owners({missing}, cache), {})
        self.assertIsNone(cache[missing])
        self.assertEqual(sockets.owners({missing}, cache), {})



class StopProcessTests(unittest.TestCase):
    def test_stop_process_sends_sigterm_to_own_process(self):
        with (
            mock.patch.object(sockets, "process_uid", return_value=1000),
            mock.patch.object(sockets, "start_ticks", return_value=42),
            mock.patch.object(sockets.os, "kill") as kill,
        ):
            ok, message = sockets.stop_process(
                4321, expected_start=42, uid=1000, own_pid=1
            )
        self.assertTrue(ok)
        self.assertEqual(message, "arrêt demandé")
        kill.assert_called_once_with(4321, signal.SIGTERM)

    def test_stop_process_refuses_root_and_other_uid(self):
        for owner, expected in ((0, "processus système refusé"), (1001, "processus d'un autre utilisateur")):
            with (
                mock.patch.object(sockets, "process_uid", return_value=owner),
                mock.patch.object(sockets.os, "kill") as kill,
            ):
                ok, message = sockets.stop_process(4321, uid=1000, own_pid=1)
            self.assertFalse(ok)
            self.assertEqual(message, expected)
            kill.assert_not_called()

    def test_stop_process_refuses_recycled_pid_and_protected_pids(self):
        with (
            mock.patch.object(sockets, "process_uid", return_value=1000),
            mock.patch.object(sockets, "start_ticks", return_value=99),
            mock.patch.object(sockets.os, "kill") as kill,
        ):
            ok, message = sockets.stop_process(
                4321, expected_start=42, uid=1000, own_pid=1
            )
        self.assertFalse(ok)
        self.assertEqual(message, "processus remplacé")
        kill.assert_not_called()

        for pid in (1, 10):
            with mock.patch.object(sockets.os, "kill") as kill:
                ok, message = sockets.stop_process(pid, uid=1000, own_pid=10)
            self.assertFalse(ok)
            self.assertIn("refusé", message)
            kill.assert_not_called()

    def test_stop_process_reports_missing_process(self):
        with (
            mock.patch.object(sockets, "process_uid", return_value=None),
            mock.patch.object(sockets.os, "kill") as kill,
        ):
            ok, message = sockets.stop_process(4321, uid=1000, own_pid=1)
        self.assertFalse(ok)
        self.assertEqual(message, "processus introuvable")
        kill.assert_not_called()

if __name__ == "__main__":
    unittest.main()
