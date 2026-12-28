"""The run's temp folder (tests/temproot.py): one a run, and what a killed run left behind goes at the next run."""
import errno, io, os, signal, subprocess, sys, tempfile, time, unittest
from pathlib import Path
from unittest import mock
from tests import temproot

WAITS = 'import time; print(1, flush=True); time.sleep(300)'
ENDS = unittest.skipIf(temproot.cannot(), temproot.cannot())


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

    def runs(self, mark=None, *cmd, **env):
        """A program on its own, as `switchboard start` leaves one."""
        clean = {k: v for k, v in os.environ.items() if k not in (temproot.MARK, temproot.BOX)}
        p = subprocess.Popen(cmd or [sys.executable, '-uc', WAITS], start_new_session=True, stdout=subprocess.PIPE,
                             env=dict(clean, **({temproot.MARK: mark} if mark else {}), **env))
        self.addCleanup(p.stdout.close)
        self.addCleanup(p.wait)
        self.addCleanup(p.kill)
        p.stdout.readline()  # it runs
        return p

    def over(self):
        """The mark of a run that is gone."""
        p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(300)'])
        mark = f'{p.pid}.{temproot._stat(p.pid)[19]}.{temproot._space()}.{"0" * 16}'
        self.assertFalse(temproot._gone(mark))
        p.kill()
        p.wait()
        self.assertTrue(temproot._gone(mark))
        return mark

    def over_here(self):
        """The same, but only in this test: any other run that starts meanwhile would rightly end what has over()'s."""
        mark, real = f'{os.getpid()}.{temproot._stat("self")[19]}.{temproot._space()}.{"5" * 16}', temproot._gone
        patch = mock.patch.object(temproot, '_gone', lambda m: m == mark or real(m))
        patch.start()
        self.addCleanup(patch.stop)
        return mark

    def names(self, parent):
        """Programs that only name a run's folder: a reader of its log, a chat with it in its prompt, a script that is in there."""
        d = parent / f'{temproot.PREFIX}x'
        d.mkdir()
        (d / 'log').write_text('1\n')
        (d / 'waits.py').write_text(WAITS)
        return [self.runs(None, 'tail', '-f', str(d / 'log')), self.runs(None, sys.executable, '-u', str(d / 'waits.py')),
                self.runs(None, sys.executable, '-uc', WAITS, f'Look at {d}/log and say what failed.')]

    @ENDS
    def test_what_a_gone_run_left_running_ends_and_nothing_else(self):
        parent = Path(tempfile.mkdtemp()).resolve()
        over = self.over()
        ends = [self.runs(over), self.runs(over)]
        named = self.names(parent)
        (parent / f'{temproot.PREFIX}x' / 'waits.py').unlink()  # (a folder that can't be seen proves nothing either)
        far = over.split('.')
        far[2] = '1'  # of a run in a container, which is another process here, or none
        stays = [self.runs(os.environ[temproot.MARK]), self.runs('.'.join(far)), self.runs('odd')]
        pid = str(os.getpid())
        again = f'{pid}.1.{temproot._space()}.{"0" * 16}'  # its number went to another process since
        ends.append(self.runs(again))
        said = io.StringIO()
        with mock.patch.object(sys, 'stderr', said):
            left = temproot.stop_gone(str(parent))
        self.assertEqual([p.wait(20) for p in ends], [-9] * 3)
        self.assertEqual([p.poll() for p in named + stays], [None] * 6)
        self.assertEqual(left, sorted(p.pid for p in named))
        for p in named:
            self.assertIn(f'({p.pid})', said.getvalue())
        self.assertNotIn('Look at', said.getvalue(), 'never what a chat was asked')

    @ENDS
    def test_a_program_in_a_container_is_left_alone(self):
        over = self.over_here()
        p, real = self.runs(over), temproot._space
        with mock.patch.object(temproot, '_space', lambda pid='self': '1' if pid == p.pid else real(pid)):
            temproot.stop_gone('/nowhere')
            temproot.stop(over)
        self.assertIsNone(p.poll())

    @ENDS
    def test_what_runs_in_a_terminal_is_left_alone(self):
        p, real = self.runs(self.over_here()), temproot._stat
        with mock.patch.object(temproot, '_stat', lambda pid: [*real(pid)[:4], '34816', *real(pid)[5:]] if pid == p.pid else real(pid)):
            temproot.stop_gone('/nowhere')
        self.assertIsNone(p.poll())

    @ENDS
    def test_one_test_ends_only_its_own(self):
        mark = f'{os.getpid()}.{temproot._stat("self")[19]}.{temproot._space()}.{"1" * 16}'
        named = self.names(Path(tempfile.mkdtemp()).resolve())
        mine, other = self.runs(mark, **{temproot.BOX: '/a'}), self.runs(mark, **{temproot.BOX: '/b'})
        temproot.stop(mark, '/a')
        self.assertEqual((mine.wait(20), other.poll()), (-9, None))
        temproot.stop(None)
        temproot.stop('')
        temproot.stop(mark)
        self.assertEqual((other.wait(20), [p.poll() for p in named]), (-9, [None] * 3))

    @ENDS
    def test_a_python_without_the_calls_ends_the_same_ones(self):
        mark = f'{os.getpid()}.{temproot._stat("self")[19]}.{temproot._space()}.{"2" * 16}'
        mine, other = self.runs(mark), self.runs(f'{mark[:-1]}3')
        with mock.patch.object(os, 'pidfd_open', None, create=True), mock.patch.object(signal, 'pidfd_send_signal', None, create=True):
            self.assertEqual(temproot.cannot(), '')
            temproot.stop(mark)
        self.assertEqual((mine.wait(20), other.poll()), (-9, None))

    @ENDS
    def test_a_computer_without_handles_ends_nothing_and_says_why(self):
        mark = f'{os.getpid()}.{temproot._stat("self")[19]}.{temproot._space()}.{"4" * 16}'
        p = self.runs(mark)
        for call in ('_hold', '_signal'):
            with mock.patch.object(temproot, call, side_effect=OSError(errno.ENOSYS, 'Function not implemented')):
                self.assertIn('no handle on a process (Function not implemented)', temproot.cannot())
                temproot.stop(mark)
            self.assertIsNone(p.poll())

    @ENDS
    def test_a_run_ends_what_it_still_has_running(self):
        env = {k: v for k, v in os.environ.items() if k not in (temproot.KEY, temproot.MARK)}
        env['TMPDIR'] = tempfile.mkdtemp()
        code = ('import subprocess, sys; sys.path.insert(0, sys.argv[1]); import temproot\n'
                'p = subprocess.Popen([sys.executable, "-uc", sys.argv[2]], start_new_session=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL); p.stdout.readline(); print(p.pid)')
        out = subprocess.run([sys.executable, '-c', code, str(Path(__file__).resolve().parent), WAITS], env=env, capture_output=True,
                             text=True, timeout=60)
        self.assertNotIn(int(out.stdout), temproot._others(), out.stderr)

    def test_a_run_signs_its_folder(self):
        env = {k: v for k, v in os.environ.items() if k != temproot.KEY}
        env['TMPDIR'] = env['TEMP'] = env['TMP'] = parent = tempfile.mkdtemp()
        code = ('import os, sys; sys.path.insert(0, sys.argv[1]); import temproot; r = os.environ[temproot.KEY]; '
                'print(r); print(open(os.path.join(r, temproot.OWNER)).read() == str(os.getpid()))')
        child = subprocess.run([sys.executable, '-c', code, str(Path(__file__).resolve().parent)], env=env,
                               capture_output=True, text=True, timeout=60)
        missing_owner = temproot.OWNER in child.stderr and 'FileNotFoundError:' in child.stderr
        denied = 'PermissionError:' in child.stderr and (temproot.OWNER in child.stderr or 'in mkdtemp' in child.stderr)
        if child.returncode and (missing_owner or denied):
            from tests.helpers import require_child_temp
            require_child_temp(env, owner=True)
        self.assertEqual(child.returncode, 0, child.stderr)
        out = child.stdout.splitlines()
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
