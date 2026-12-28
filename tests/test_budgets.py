"""Tests for scripts/check-budgets.py (#271) and the server/helper speedups (#267)."""
import importlib.util
import json
import os
import sys
import tempfile
import time
import unittest
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def load_budgets_module():
    spec = importlib.util.spec_from_file_location('check_budgets', ROOT / 'scripts' / 'check-budgets.py')
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


HERE = unittest.skipUnless((ROOT / 'scripts/check-budgets.py').exists(), 'the public copy does not have this script')


@HERE
class BudgetLogicTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.mod = load_budgets_module()

    def test_growth_and_new_resource_limits(self):
        self.assertEqual(self.mod.growth({'a': 12, 'b': 1, 'c': 3}, {'a': 9, 'b': 4}), {'a': 3})
        self.assertEqual(len(self.mod.check_limits({'server_start_ms': 5001, 'server_300_disk_mb': 129})), 2)
        with tempfile.TemporaryDirectory() as td:
            lim = Path(td) / 'limits.json'
            lim.write_text(json.dumps({'server_start_ms': None}), encoding='utf-8')
            with self.assertRaises(SystemExit) as caught:
                self.mod.main(['--limits', str(lim), '--skip-node'])
            self.assertEqual(caught.exception.code, 2)

    def test_parse_ps_time_formats(self):
        self.assertAlmostEqual(self.mod.parse_ps_time('0:00.25'), 0.25, places=3)
        self.assertAlmostEqual(self.mod.parse_ps_time('12:34.50'), 754.5, places=3)
        self.assertAlmostEqual(self.mod.parse_ps_time('1:02:03'), 3723.0, places=3)
        self.assertAlmostEqual(self.mod.parse_ps_time('2-01:00:05'), 2 * 86400 + 3605.0, places=3)

    def test_check_limits_passes_and_fails_with_clear_names(self):
        good = {k: v * 0.5 for k, v in self.mod.DEFAULT_LIMITS.items()}
        self.assertEqual(self.mod.check_limits(good), [])

        bad = dict(good)
        bad['server_300_rss_mb'] = self.mod.DEFAULT_LIMITS['server_300_rss_mb'] + 10.0
        bad['helper_300_list_ms'] = self.mod.DEFAULT_LIMITS['helper_300_list_ms'] + 5.0
        failures = self.mod.check_limits(bad)
        self.assertEqual(len(failures), 2)
        joined = '\n'.join(failures)
        self.assertIn('server_300_rss_mb', joined)
        self.assertIn('helper_300_list_ms', joined)

    def test_make_live_json_counts(self):
        d0 = self.mod.make_live_json(0)
        self.assertEqual(sum(len(m['sessions']) for m in d0['machines']), 0)
        d300 = self.mod.make_live_json(300)
        self.assertEqual(sum(len(m['sessions']) for m in d300['machines']), 300)
        names = [m['name'] for m in d300['machines']]
        self.assertEqual(names, ['studio', 'laptop', 'tower'])


class OptimizationEquivalenceTest(unittest.TestCase):
    def test_threads_decorate_matches_follow_how_with_cached_graph(self):
        sys.path.insert(0, str(ROOT / 'server'))
        import features
        import fleet as fleet_mod
        import server as srv

        with tempfile.TemporaryDirectory() as td:
            td = Path(td)
            now = time.time()
            sids = [str(uuid.uuid5(uuid.NAMESPACE_DNS, f'chain-{i}')) for i in range(4)]
            sessions = []
            for i, sid in enumerate(sids):
                t = now - (3 - i) * 7200
                sessions.append({
                    'sid': sid,
                    'title': 'Database schema cleanup plan',
                    'folder': 'repo-db',
                    'cwd': '/tmp/repo-db',
                    'ctx': 80000,
                    'cold': i < 3,
                    'mtime': t,
                    'active': t,
                    'started': t - 1800,
                    'kind': 'background',
                    'status': 'idle',
                    'state': 'idle',
                    'model': 'claude-opus-4-6',
                    'agent': 'claude',
                })
            machines = [{'name': 'studio', 'label': 'Studio', 'root': 'Desktop/Claude', 'target': 'fake@studio'}]
            fl = fleet_mod.Fleet(machines, lambda t, r, timeout=15: {'ok': True, 'sessions': list(sessions), 'replaced': [], 'now': now})
            state, cfg = td / 'state', td / 'cfg'
            state.mkdir()
            cfg.mkdir()
            app = srv.App(fl, state, ROOT / 'server' / 'web', cfg_dir=cfg, server_cfg=srv.ServerConfig(cfg, state, port=0))
            fl.poll()
            app.feat.threads.record(f'studio/{sids[1]}', f'studio/{sids[0]}', 'fresh')
            app.feat.threads.record(f'studio/{sids[2]}', f'studio/{sids[1]}', 'resume')

            snap = app.sessions()
            m = snap['machines'][0]
            self.assertEqual(len(m['sessions']), 1)
            self.assertEqual(m['sessions'][0]['sid'], sids[3])
            chats, parents, _, _ = app.feat.threads.graph()
            by_sid = {r['sid']: r for r in m['replaced']}
            self.assertEqual(set(by_sid.keys()), {sids[0], sids[1], sids[2]})
            for sid in (sids[0], sids[1], sids[2]):
                expected = features.follow_how(parents, f'studio/{sid}', chats) or 'same-topic'
                self.assertEqual(by_sid[sid]['how'], expected)

    def test_helper_paths_recreates_removed_dir_and_switches_home(self):
        sys.path.insert(0, str(ROOT / 'agent'))
        import sb

        orig_home = sb.SB_HOME
        try:
            with tempfile.TemporaryDirectory() as td1, tempfile.TemporaryDirectory() as td2:
                sb.SB_HOME = Path(td1) / 'sb'
                p1 = sb.paths()
                self.assertTrue(p1['state'].is_dir())
                p1['state'].rmdir()
                p1_again = sb.paths()
                self.assertTrue(p1_again['state'].is_dir())

                sb.SB_HOME = Path(td2) / 'sb'
                p2 = sb.paths()
                self.assertTrue(p2['state'].is_dir())
                self.assertNotEqual(p1['state'], p2['state'])
        finally:
            sb.SB_HOME = orig_home

    @HERE
    def test_cli_fails_when_limit_exceeded(self):
        mod = load_budgets_module()
        with tempfile.TemporaryDirectory() as td:
            lim = Path(td) / 'tight.json'
            lim.write_text(json.dumps({'server_300_rss_mb': 0.1}), encoding='utf-8')
            rc = mod.main(['--skip-node', '--idle-seconds', '0.5', '--limits', str(lim), '--json'])
            self.assertEqual(rc, 1)


if __name__ == '__main__':
    unittest.main()
