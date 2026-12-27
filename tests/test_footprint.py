import unittest

from scripts.lab.footprint import seconds, summary


class Footprint(unittest.TestCase):
    def test_twenty_idle_chats(self):
        def sample(t):
            return (t, {i: (i + t / 10, 2048) for i in range(20)}, None, None)
        result = summary([sample(0), sample(60)])
        self.assertEqual(seconds("1-01:02:03.25"), 90123.25)
        self.assertEqual((result["cpu_percent_one_core"], result["mean_rss_mib"]), (200, 40))
        self.assertIsNone(result["system_gpu_percent"])
        self.assertIsNone(result["battery_points_lost"])
        with self.assertRaises(ValueError):
            summary([sample(0), (60, {}, None, None)])

    def test_harbor_whole_machine_counters(self):
        rows = [(0, {1: (1, 1024)}, 0, 80), (60, {1: (4, 2048)}, 10, 78)]
        report = summary(rows)
        self.assertEqual((report["system_gpu_percent"], report["battery_points_lost"]), (5, 2))
        self.assertEqual((report["mean_rss_mib"], report["peak_rss_mib"]), (1.5, 2))
