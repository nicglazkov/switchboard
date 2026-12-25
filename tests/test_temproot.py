"""The run's temp folder (tests/temproot.py): one a run, and what a killed run left behind goes at the next run."""
import os, subprocess, sys, tempfile, time, unittest
from pathlib import Path
from tests import temproot


class TempRootTest(unittest.TestCase):
    def test_every_temp_folder_of_this_run_is_inside_its_one_folder(self):
        root = os.environ[temproot.KEY]
        self.assertTrue(os.path.basename(root).startswith(temproot.PREFIX))
        self.assertEqual(os.path.dirname(os.path.realpath(tempfile.mkdtemp())), root)

    def test_a_killed_runs_folder_is_removed_by_the_next_run_and_a_live_one_is_not(self):
        parent = Path(tempfile.mkdtemp())
        dead = subprocess.Popen([sys.executable, '-c', 'pass'])
        dead.wait()
        made = {}
        for name, pid, age in (('killed', dead.pid, 0), ('live', os.getpid(), 0), ('unsigned', None, 0),
                               ('unsigned-old', None, 2 * 86400), ('odd-old', 'words', 2 * 86400)):
            d = made[name] = parent / f'{temproot.PREFIX}{name}'
            (d / 'tmpabc').mkdir(parents=True)
            if pid is not None:
                (d / temproot.OWNER).write_text(str(pid))
            os.utime(d, (time.time() - age,) * 2)
        other = parent / 'not-ours'
        other.mkdir()
        os.utime(other, (time.time() - 9 * 86400,) * 2)
        gone = temproot.sweep(str(parent), keep=os.path.realpath(made['live']))
        want = {'sbt-unsigned-old', 'sbt-odd-old'} | (set() if os.name == 'nt' else {'sbt-killed'})
        self.assertEqual(set(gone), want)
        self.assertEqual({p.name for p in parent.iterdir()}, {'not-ours', 'sbt-live', 'sbt-unsigned'} | ({'sbt-killed'} if os.name == 'nt' else set()))
        self.assertEqual(temproot.sweep(str(parent / 'nowhere')), [])

    def test_a_run_signs_its_folder(self):
        env = {k: v for k, v in os.environ.items() if k != temproot.KEY}
        env['TMPDIR'] = env['TEMP'] = env['TMP'] = parent = tempfile.mkdtemp()
        code = ('import os, sys; sys.path.insert(0, sys.argv[1]); import temproot; r = os.environ[temproot.KEY]; '
                'print(r); print(open(os.path.join(r, temproot.OWNER)).read() == str(os.getpid()))')
        out = subprocess.run([sys.executable, '-c', code, str(Path(__file__).resolve().parent)], env=env, capture_output=True,
                             text=True, timeout=60).stdout.split()
        self.assertEqual(out[1], 'True')
        self.assertEqual(os.path.dirname(out[0]), os.path.realpath(parent))
        self.assertFalse(os.path.exists(out[0]), 'removed when the run ended')

    def test_a_thread_still_logging_at_the_end_does_not_abort_python(self):
        code = ('import sys, threading; sys.path.insert(0, sys.argv[1]); import temproot\n'
                'def logs():\n    while True: print("x" * 200, flush=True)\n'
                'for _ in range(4): threading.Thread(target=logs, daemon=True).start()\n')
        env = {k: v for k, v in os.environ.items() if k != temproot.KEY}
        for _ in range(8):
            r = subprocess.run([sys.executable, '-c', code, str(Path(__file__).resolve().parent)], env=env, capture_output=True,
                               text=True, timeout=60)
            self.assertEqual(r.returncode, 0, r.stderr[-600:])


if __name__ == '__main__':
    unittest.main()
