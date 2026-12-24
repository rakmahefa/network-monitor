import json
import tempfile
import unittest
from datetime import datetime, timedelta
from pathlib import Path
from unittest import mock

from network_monitor import contract, store as store_mod


class HourlyStoreTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = Path(self.tmp.name)
        self.hours_path = base / "app-hours.json"
        self.ips_path = base / "ip-hours.json"
        self.totals_path = base / "app-totals.json"
        self.days_path = base / "app-days.json"
        self.patches = [
            mock.patch.object(store_mod, "TOTALS_FILE", self.totals_path),
            mock.patch.object(store_mod, "DAYS_FILE", self.days_path),
            mock.patch.object(store_mod, "vnstat_day", return_value=(1000, 500)),
        ]
        for patch in self.patches:
            patch.start()
        self.now = datetime(2026, 12, 14, 1, 30)
        self.store = store_mod.Store(
            clock=lambda: self.now,
            hours_path=self.hours_path,
            ips_path=self.ips_path,
        )

    def tearDown(self):
        for patch in self.patches:
            patch.stop()
        self.tmp.cleanup()

    def test_app_bytes_are_aggregated_per_hour(self):
        self.store.add("firefox", 100, 10)
        self.now = datetime(2026, 12, 14, 1, 55)
        self.store.add("firefox", 50, 5)
        self.now = datetime(2026, 12, 14, 2, 5)
        self.store.add("firefox", 30, 3)
        self.store.add("code", 7, 1)
        self.store.save(force_hours=True)

        doc = json.loads(self.hours_path.read_text(encoding="utf-8"))
        self.assertEqual(doc["version"], contract.VERSION)
        self.assertEqual(doc["kind"], "app-hours")
        hour1 = doc["days"]["2026-12-14"]["1"]
        self.assertEqual(hour1["firefox"], {"rx": 150, "tx": 15})
        hour2 = doc["days"]["2026-12-14"]["2"]
        self.assertEqual(hour2["firefox"], {"rx": 30, "tx": 3})
        self.assertEqual(hour2["code"], {"rx": 7, "tx": 1})

        # Les trois heures sélectionnées dans l'interface sont bien la somme
        # des seaux horaires, sans répartition d'un total quotidien.
        total_rx = sum(
            apps["firefox"]["rx"]
            for hour, apps in doc["days"]["2026-12-14"].items()
            if int(hour) in (1, 2, 3)
        )
        self.assertEqual(total_rx, 180)

    def test_idle_save_does_not_rewrite_files(self):
        self.store.add("firefox", 100, 10)
        self.store.save(force_hours=True)
        before = {
            path: (path.read_bytes(), path.stat().st_mtime_ns)
            for path in (self.totals_path, self.hours_path, self.ips_path)
        }
        self.store.save()
        for path, (content, mtime) in before.items():
            self.assertEqual(path.read_bytes(), content)
            self.assertEqual(path.stat().st_mtime_ns, mtime)

    def test_app_totals_survive_save_and_restart(self):
        self.store.start = (1000, 500)
        self.store.since = "01:30"
        self.store.add("firefox", 120, 45)
        self.store.add("code", 30, 10)
        self.store.save(force_hours=True)

        saved = json.loads(self.totals_path.read_text(encoding="utf-8"))
        self.assertEqual(saved["version"], store_mod.TOTALS_VERSION)

        restarted = store_mod.Store(
            clock=lambda: self.now,
            hours_path=self.hours_path,
            ips_path=self.ips_path,
        )
        self.assertEqual(restarted.totals, {"firefox": [120, 45], "code": [30, 10]})
        self.assertEqual(restarted.start, (1000, 500))
        self.assertEqual(restarted.since, "01:30")

        restarted.add("firefox", 5, 7)
        restarted.save(force_hours=True)
        reloaded = store_mod.Store(
            clock=lambda: self.now,
            hours_path=self.hours_path,
            ips_path=self.ips_path,
        )
        self.assertEqual(reloaded.totals, {"firefox": [125, 52], "code": [30, 10]})
        self.assertEqual(reloaded.since, "01:30")

    def test_midnight_starts_a_new_day(self):
        self.now = datetime(2026, 12, 14, 23, 59)
        self.store.add("firefox", 100, 10)
        self.now = datetime(2026, 12, 15, 0, 1)
        self.store.add("firefox", 20, 2)
        self.store.save(force_hours=True)

        doc = json.loads(self.hours_path.read_text(encoding="utf-8"))
        self.assertEqual(doc["days"]["2026-12-14"]["23"]["firefox"]["rx"], 100)
        self.assertEqual(doc["days"]["2026-12-15"]["0"]["firefox"]["rx"], 20)
        self.assertEqual(self.store.day, "2026-12-15")

    def test_archive_replaces_the_day_instead_of_accumulating(self):
        self.store._archive("2026-12-20", {"firefox": {"rx": 100, "tx": 10}})
        self.store._archive("2026-12-20", {"firefox": {"rx": 100, "tx": 10}})

        doc = json.loads(self.days_path.read_text(encoding="utf-8"))
        self.assertEqual(doc["days"]["2026-12-20"], {"firefox": {"rx": 100, "tx": 10}})

    def test_stale_totals_archived_twice_after_restart_are_not_doubled(self):
        # Minuit : `_roll` archive le jour mais `app-totals.json` n'est réécrit
        # qu'au bout de 5 s. Un redémarrage dans cette fenêtre relit encore le
        # jour précédent et le réarchive.
        self.now = datetime(2026, 12, 14, 23, 59)
        self.store.add("firefox", 100, 10)
        self.store.save(force_hours=True)
        stale = self.totals_path.read_bytes()

        for _ in range(2):
            self.totals_path.write_bytes(stale)
            store_mod.Store(
                clock=lambda: datetime(2026, 12, 15, 0, 1),
                hours_path=self.hours_path,
                ips_path=self.ips_path,
            )

        doc = json.loads(self.days_path.read_text(encoding="utf-8"))
        self.assertEqual(doc["days"]["2026-12-14"], {"firefox": {"rx": 100, "tx": 10}})

    def test_autumn_dst_repeated_hour_merges_into_one_bucket(self):
        # 25 octobre 2026, fin de l'heure d'été : 02:30 existe deux fois.
        first = datetime(2026, 10, 25, 2, 30, fold=0)
        second = datetime(2026, 10, 25, 2, 30, fold=1)
        self.now = first
        self.store.add("firefox", 100, 0)
        self.now = second
        self.store.add("firefox", 40, 0)
        self.store.save(force_hours=True)

        doc = json.loads(self.hours_path.read_text(encoding="utf-8"))
        buckets = doc["days"]["2026-10-25"]
        self.assertEqual(list(buckets), ["2"])
        # Fusion assumée : une seule heure locale, 140 octets mesurés.
        self.assertEqual(buckets["2"]["firefox"]["rx"], 140)

    def test_retention_keeps_thirty_days(self):
        start = datetime(2026, 1, 1)
        for offset in range(32):
            day = start + timedelta(days=offset)
            self.store.hours[day.date().isoformat()] = {
                12: {"firefox": [1, 0]}
            }
        self.store.save(force_hours=True)
        doc = json.loads(self.hours_path.read_text(encoding="utf-8"))
        self.assertEqual(len(doc["days"]), store_mod.KEEP_DAYS)
        self.assertNotIn("2026-01-01", doc["days"])
        self.assertIn("2026-02-01", doc["days"])

    def test_ip_bytes_are_kept_per_remote_address(self):
        self.store.add_ip("192.168.88.23", 400, 20)
        self.store.add_ip("192.168.88.23", 100, 5)
        self.store.add_ip("", 50, 5)
        self.store.save(force_hours=True)

        doc = json.loads(self.ips_path.read_text(encoding="utf-8"))
        self.assertEqual(doc["kind"], "ip-hours")
        entry = doc["days"]["2026-12-14"]["1"]["192.168.88.23"]
        self.assertEqual(entry, {"rx": 500, "tx": 25})
        self.assertEqual(len(doc["days"]["2026-12-14"]["1"]), 1)

    def test_hour_files_are_written_compact(self):
        self.store.add("firefox", 100, 10)
        self.store.add_ip("192.168.88.23", 400, 20)
        self.store.save(force_hours=True)

        for path in (self.hours_path, self.ips_path):
            raw = path.read_text(encoding="utf-8")
            self.assertTrue(raw.endswith("\n"))
            self.assertEqual(raw.count("\n"), 1)  # une seule ligne + saut final
            self.assertEqual(
                raw,
                json.dumps(json.loads(raw), ensure_ascii=False, separators=(",", ":")) + "\n",
            )


class VnstatDayTests(unittest.TestCase):
    """La base du jour ne doit jamais reprendre le total d'un autre jour."""

    def _vnstat(self, payload, today="2026-12-23"):
        completed = mock.Mock(stdout=json.dumps(payload), returncode=0)
        with mock.patch("subprocess.run", return_value=completed):
            return store_mod.vnstat_day(today=today)

    def test_last_entry_of_yesterday_is_not_todays_base(self):
        payload = {
            "interfaces": [
                {
                    "name": "wlan0",
                    "traffic": {
                        "day": [
                            {"date": {"year": 2026, "month": 12, "day": 22},
                             "rx": 15000000000, "tx": 900000000}
                        ]
                    },
                }
            ]
        }
        self.assertEqual(self._vnstat(payload), (0, 0))

    def test_only_todays_entries_are_summed(self):
        payload = {
            "interfaces": [
                {
                    "name": "eth0",
                    "traffic": {
                        "day": [
                            {"date": {"year": 2026, "month": 12, "day": 22},
                             "rx": 900, "tx": 90},
                            {"date": {"year": 2026, "month": 12, "day": 23},
                             "rx": 100, "tx": 10},
                        ]
                    },
                },
                {
                    "name": "wlan0",
                    "traffic": {
                        "day": [
                            {"date": {"year": 2026, "month": 12, "day": 22},
                             "rx": 9000, "tx": 900},
                            {"date": {"year": 2026, "month": 12, "day": 23},
                             "rx": 30, "tx": 3},
                        ]
                    },
                },
            ]
        }
        self.assertEqual(self._vnstat(payload), (130, 13))

    def test_entries_without_a_readable_date_are_ignored(self):
        payload = {
            "interfaces": [
                {
                    "name": "eth0",
                    "traffic": {
                        "day": [
                            {"rx": 500, "tx": 50},
                            {"date": {"year": "x", "month": 12, "day": 23},
                             "rx": 700, "tx": 70},
                            {"date": {"year": 2026, "month": 12, "day": 23},
                             "rx": 10, "tx": 1},
                        ]
                    },
                }
            ]
        }
        self.assertEqual(self._vnstat(payload), (10, 1))

    def test_defaults_to_the_local_day(self):
        today = datetime.now().date()
        yesterday = today - timedelta(days=1)
        payload = {
            "interfaces": [
                {
                    "name": "eth0",
                    "traffic": {
                        "day": [
                            {"date": {"year": today.year, "month": today.month,
                                      "day": today.day},
                             "rx": 42, "tx": 4},
                            {"date": {"year": yesterday.year, "month": yesterday.month,
                                      "day": yesterday.day},
                             "rx": 1000, "tx": 100},
                        ]
                    },
                }
            ]
        }
        completed = mock.Mock(stdout=json.dumps(payload), returncode=0)
        with mock.patch("subprocess.run", return_value=completed):
            self.assertEqual(store_mod.vnstat_day(), (42, 4))

    def test_store_base_ignores_yesterdays_vnstat_entry(self):
        payload = {
            "interfaces": [
                {
                    "name": "wlan0",
                    "traffic": {
                        "day": [
                            {"date": {"year": 2026, "month": 12, "day": 13},
                             "rx": 15000000000, "tx": 900000000}
                        ]
                    },
                }
            ]
        }
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            completed = mock.Mock(stdout=json.dumps(payload), returncode=0)
            with mock.patch("subprocess.run", return_value=completed), mock.patch.object(
                store_mod, "TOTALS_FILE", base / "app-totals.json"
            ), mock.patch.object(store_mod, "DAYS_FILE", base / "app-days.json"):
                store = store_mod.Store(
                    clock=lambda: datetime(2026, 12, 14, 0, 1),
                    hours_path=base / "app-hours.json",
                    ips_path=base / "ip-hours.json",
                )
                store.prime_start()
                self.assertEqual(store.start, (0, 0))


if __name__ == "__main__":
    unittest.main()
