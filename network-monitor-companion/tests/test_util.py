import unittest

from network_monitor import util


class FormatTests(unittest.TestCase):
    def test_bytes_are_binary_with_french_units(self):
        # Format verrouillé : mêmes sorties que fmt_bytes côté Rust.
        self.assertEqual(util.fmt_bytes(0), "0 o")
        self.assertEqual(util.fmt_bytes(999), "999 o")
        self.assertEqual(util.fmt_bytes(1500), "1,5 Ko")
        self.assertEqual(util.fmt_bytes(999_999), "976,6 Ko")
        self.assertEqual(util.fmt_bytes(1_048_575), "1,0 Mo")
        self.assertEqual(util.fmt_bytes(1_073_741_824), "1,0 Go")
        self.assertEqual(util.fmt_rate(2048), "2,0 Ko/s")


if __name__ == "__main__":
    unittest.main()
