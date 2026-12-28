"""Check the workload and arithmetic without a performance threshold."""
import json
import runpy
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / 'scripts' / 'backend_speed.py'


REQUIRED = [SCRIPT] + [ROOT / 'server' / name for name in ('fleet.py', 'durable.py', 'options.py')]


@unittest.skipUnless(all(path.is_file() for path in REQUIRED), 'Backend tools missing')
class BackendSpeedTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        original = sys.path[:]
        try:
            cls.tool = runpy.run_path(str(SCRIPT))
        finally:
            sys.path[:] = original

    def test_work_is_local_and_consistent(self):
        with tempfile.TemporaryDirectory() as folder:
            work = self.tool['workload'](2, 4, folder)
            self.assertEqual(len(work['poll.decode']()), 2)
            self.assertEqual(len(work['poll.clean']()), 8)
            board = work['list.snapshot']()
            self.assertEqual(json.loads(work['list.encode']()), board)
            rows = [s for m in board['machines'] for s in m['sessions']]
            self.assertEqual([{k: row[k] for k in state} for row, state in
                              zip(rows, work['within_snapshot.derive']())], work['within_snapshot.derive']())
            work['write.100_jobs']()
            self.assertEqual(len(json.loads((Path(folder) / 'synthetic.json').read_text())), 100)

    def test_nearest_rank_and_warmup(self):
        calls = []
        ticks = iter(t for ms in range(1, 21) for t in (0, ms * 1000000))
        result = self.tool['measure']({'stage': lambda: calls.append(1)}, 20, ticks.__next__)
        self.assertEqual(len(calls), 21)
        self.assertEqual(result, [dict(stage='stage', median_ms=10.5, p95_ms=19)])
