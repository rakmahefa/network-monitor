import unittest
from unittest import mock

from network_monitor import netstats


class PerInterfaceDeltasTests(unittest.TestCase):
    def test_nominal_window_is_the_difference(self):
        previous = {"eth0": (1000, 500)}
        counters = {"eth0": (1600, 700)}
        self.assertEqual(netstats.per_interface_deltas(counters, previous), {"eth0": (600, 200)})

    def test_regressed_counter_counts_the_current_value(self):
        # Remise à zéro du noyau : les octets écoulés depuis sont la valeur courante.
        previous = {"wlan0": (9000, 4000)}
        counters = {"wlan0": (300, 120)}
        self.assertEqual(netstats.per_interface_deltas(counters, previous), {"wlan0": (300, 120)})

    def test_new_interface_is_not_dropped(self):
        # Interface recréée (reload Wi-Fi, VPN, tethering) : absente du relevé précédent.
        previous = {"eth0": (100, 50)}
        counters = {"eth0": (200, 90), "usb0": (40, 10)}
        self.assertEqual(
            netstats.per_interface_deltas(counters, previous),
            {"eth0": (100, 40), "usb0": (40, 10)},
        )

    def test_disappeared_interface_contributes_nothing(self):
        previous = {"eth0": (100, 50), "tun0": (5000, 5000)}
        counters = {"eth0": (150, 60)}
        self.assertEqual(netstats.per_interface_deltas(counters, previous), {"eth0": (50, 10)})

    def test_ignored_and_unknown_previous(self):
        counters = {"lo": (10, 10), "eth0": (5, 5)}
        self.assertEqual(netstats.per_interface_deltas(counters, {"eth0": (1, 1)}), {"eth0": (4, 4)})
        self.assertEqual(netstats.per_interface_deltas(counters, None), {})

    def test_rates_divide_deltas_by_elapsed(self):
        rates = netstats.per_interface_rates({"eth0": (100, 50)}, {"eth0": (0, 0)}, 2.0)
        self.assertEqual(rates, {"eth0": (50.0, 25.0)})
        self.assertEqual(netstats.per_interface_rates({"eth0": (100, 50)}, {}, 0.0), {})


class RateSamplerTests(unittest.TestCase):
    def _sampler_with(self, readings, times):
        sampler = netstats.RateSampler()
        return (
            mock.patch.object(netstats, "read_counters", side_effect=readings),
            mock.patch.object(netstats.time, "monotonic", side_effect=times),
            sampler,
        )

    def test_total_follows_the_per_interface_rule(self):
        readings = [
            {"eth0": (1000, 500)},
            # eth0 remis à zéro, usb0 apparaît : la fenêtre ne doit pas être perdue.
            {"eth0": (400, 100), "usb0": (60, 20)},
        ]
        patched_counters, patched_time, sampler = self._sampler_with(readings, [0.0, 2.0])
        with patched_counters, patched_time:
            self.assertEqual(sampler.sample(), (0.0, 0.0, 0.0))
            self.assertEqual(sampler.sample(), (230.0, 60.0, 2.0))
        self.assertEqual(sampler.rates, {"eth0": (200.0, 50.0), "usb0": (30.0, 10.0)})

    def test_disappeared_interface_does_not_zero_the_total(self):
        readings = [
            {"eth0": (1000, 100), "tun0": (8000, 8000)},
            {"eth0": (1200, 150)},
        ]
        patched_counters, patched_time, sampler = self._sampler_with(readings, [0.0, 2.0])
        with patched_counters, patched_time:
            sampler.sample()
            self.assertEqual(sampler.sample(), (100.0, 25.0, 2.0))

    def test_ignored_interfaces_are_excluded(self):
        readings = [{"lo": (10, 10), "eth0": (0, 0)}, {"lo": (20, 20), "eth0": (20, 10)}]
        patched_counters, patched_time, sampler = self._sampler_with(readings, [0.0, 2.0])
        with patched_counters, patched_time:
            sampler.sample()
            self.assertEqual(sampler.sample(), (10.0, 5.0, 2.0))
        self.assertEqual(sampler.rates, {"eth0": (10.0, 5.0)})


if __name__ == "__main__":
    unittest.main()
