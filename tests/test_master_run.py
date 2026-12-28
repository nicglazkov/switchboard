"""Deterministic rehearsal limits. No Git, server or timer."""
import unittest

try:
    from scripts.checks.master_run import timings
except ImportError:
    raise unittest.SkipTest('The rehearsal is not included in this export')


class RehearsalTests(unittest.TestCase):
    def test_nearest_rank_and_separate_action_budget(self):
        sample = timings([521] + list(range(1, 100)), [2654, 5000])
        self.assertTrue(sample['ok'])
        self.assertEqual(sample['median_read_ms'], 50.5)
        self.assertEqual(sample['p99_read_ms'], 99)
        self.assertEqual(sample['max_read_ms'], 521)
        self.assertFalse(timings([1] * 98 + [200, 521], [1])['ok'])
        self.assertFalse(timings([1] * 99 + [1000], [1])['ok'])
        self.assertFalse(timings([1], [5000.01])['ok'])
        self.assertFalse(timings([200], [1])['ok'])
