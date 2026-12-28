"""No test reaches this computer's real tasks and services (tests/no_tasks.py)."""
import os, shutil, subprocess, sys, tempfile, unittest
from pathlib import Path
from unittest import mock
from tests import no_tasks
from tests.helpers import ROOT, fresh_sb
from tests.test_install_server import Scripts
sys.path.insert(0, str(ROOT / 'server'))
import addresses  # noqa: E402


class NoTasksTest(unittest.TestCase):
    def setUp(self):
        self.file = Path(os.environ[no_tasks.KEY]) / no_tasks.ASKED
        self.tmp = Path(tempfile.mkdtemp())

    def asked(self, what):
        """What the stand-ins were asked while `what` ran."""
        no_tasks.expect(*no_tasks.TOOLS)
        had = self.file.read_text() if self.file.exists() else ''
        what()
        return (self.file.read_text() if self.file.exists() else '')[len(had):]

    def test_switchboards_own_task_is_never_the_real_one(self):
        sb = fresh_sb(self.tmp)
        with mock.patch.object(sb, 'IS_WIN', True):
            said = self.asked(sb.trigger_launcher)
        self.assertIn('/tn SwitchboardLaunch', said)

    def test_every_tool_by_name_and_by_path(self):
        for t in no_tasks.TOOLS:
            for first in (t, f'/bin/{t}', f'C:\\Windows\\System32\\{t.upper()}.EXE'):
                r = []
                said = self.asked(lambda: r.append(subprocess.run([first, 'sbt-none'], env={}, capture_output=True)))
                self.assertEqual((said.strip(), r[0].returncode), (f'{t} sbt-none', 0), first)
        self.assertEqual(subprocess.run(['schtasks', '/Query', '/TN', 'sbt-none'], env={}).returncode, 1)

    def test_the_real_tailscale_is_never_started(self):
        # as the server looks for it: on PATH, and then the Mac's app, whose command is the app itself
        code = ('import sys\nsys.path.insert(0, "server")\nimport addresses\n'
                'a = addresses.Addresses(1)\na.which = lambda n: sys.argv[1] == "path"\na.exists = lambda p: True\n'
                'print([a.tailscale_status()])')
        for where in ('path', 'app'):
            r = []
            said = self.asked(lambda: r.append(subprocess.run([sys.executable, '-c', code, where], cwd=ROOT, capture_output=True, text=True)))
            self.assertEqual((said.strip(), r[0].stdout.strip()), ('tailscale status --json', "['']"), (where, r[0].stderr))
        no_tasks._expected.clear()
        for first in ('tailscale', *addresses.PLACES['tailscale']):
            r = subprocess.run([first, 'status', '--json'], capture_output=True, text=True)
            self.assertEqual((r.returncode, r.stdout, r.stderr), (0, '', ''), first)
        self.assertEqual(no_tasks.unexpected(), [])  # asking is no reason to fail a test

    def test_a_python_that_a_test_starts_is_kept_away_too(self):
        code = "import subprocess; subprocess.run(['schtasks', '/run', '/tn', 'sbt-none'], check=True)"
        said = self.asked(lambda: subprocess.run([sys.executable, '-c', code], check=True, cwd=ROOT))
        self.assertEqual(said.strip(), 'schtasks /run /tn sbt-none')

    def test_a_shell_that_a_test_starts_is_kept_away_too(self):
        here = [t for t in no_tasks.TOOLS if (Path(os.environ[no_tasks.KEY]) / (t + ('.cmd' if os.name == 'nt' else ''))).exists()]
        if not here:
            self.skipTest('this computer has none of them')
        for t in here:
            self.assertEqual(self.asked(lambda: subprocess.run(f'{t} sbt-none', shell=True, check=True)).strip(), f'{t} sbt-none')
        if os.name != 'nt':  # with an environment that a test made itself, and with none at all
            for env in ({'PATH': '/usr/bin:/bin:/usr/sbin:/sbin'}, {'PATH': f'{self.tmp}:/usr/bin:/bin'}, {}):
                for t in here:
                    said = self.asked(lambda: subprocess.run(['/bin/sh', '-c', f'{t} sbt-none'], env=env, check=True))
                    self.assertEqual(said.strip(), f'{t} sbt-none', env)

    def test_a_cleared_environment_does_not_let_go(self):
        code = "import subprocess; subprocess.run(['schtasks', '/run', '/tn', 'sbt-none'], check=True)"
        keep = {k: os.environ[k] for k in ('SYSTEMROOT',) if k in os.environ}  # Windows starts nothing without it
        with mock.patch.dict(os.environ, keep, clear=True):
            for cmd in (['schtasks', '/run', '/tn', 'sbt-none'], [sys.executable, '-c', code]):
                self.assertEqual(self.asked(lambda: subprocess.run(cmd, check=True)).strip(), 'schtasks /run /tn sbt-none')
                said = self.asked(lambda: subprocess.run(cmd, check=True, env=dict(keep, X='1')))
                self.assertEqual(said.strip(), 'schtasks /run /tn sbt-none')

    def test_no_ctrl_c_to_the_whole_console_on_windows(self):
        sent = []
        kill = no_tasks.kill_there(lambda *a: sent.append(a), there=lambda pid: pid == 5)
        self.assertIsNone(kill(5, 0))
        with self.assertRaises(ProcessLookupError):
            kill(6, 0)
        code = 'def ask():\n    try:\n        kill(5, 0)\n    except Exception:\n        return "swallowed"\n'
        other, windows = {'kill': kill, 'IS_WIN': False}, {'kill': kill, 'IS_WIN': True}
        exec(code, other)
        exec(code, windows)
        self.assertIsNone(other['ask']())
        self.assertEqual(no_tasks.unexpected(), [])
        self.assertEqual(windows['ask'](), 'swallowed')
        self.assertEqual(no_tasks.unexpected(), ['os.kill 5 0'])  # so the test fails all the same
        with self.assertRaises(AssertionError):
            kill(5, 1)
        self.assertEqual(no_tasks.unexpected(), ['os.kill 5 1'])
        self.assertEqual(sent, [])
        kill(5, 15)
        self.assertEqual(sent, [(5, 15)])

    @unittest.skipUnless(os.name == 'nt', 'Windows')
    def test_windows_is_asked_whether_a_program_runs(self):
        p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])
        try:
            self.assertIsNone(os.kill(p.pid, 0))
        finally:
            p.kill()
            p.wait()
        with self.assertRaises(ProcessLookupError):
            os.kill(p.pid, 0)

    def run_file(self, body):
        f = self.tmp / 'test_sbt_sample.py'
        f.write_text('import subprocess, sys, unittest\nsys.path.insert(0, %r)\nfrom tests import no_tasks\n'
                     'class T(unittest.TestCase):\n%s\nunittest.main()\n' % (str(ROOT), body))
        env = {k: v for k, v in os.environ.items() if k not in (no_tasks.KEY, 'SB_TESTS_TMP')}  # a run of its own
        env.update({no_tasks.KEY: '', 'PYTHONPATH': ''})
        start = subprocess.Popen.__init__.__wrapped__
        with mock.patch.object(subprocess.Popen, '__init__', start):
            return subprocess.run([sys.executable, str(f), '-v'], env=env, capture_output=True, text=True, timeout=60)

    def test_an_unexpected_call_fails_the_test_that_made_it(self):
        ask = "subprocess.run(['systemctl', 'sbt-none'])"
        r = self.run_file(f'''    def test_a(self): {ask}
    def test_b(self): pass
    def test_c(self):
        no_tasks.expect('systemctl')
        {ask}
''')
        self.assertNotEqual(r.returncode, 0, r.stderr)
        self.assertRegex(r.stderr, r'(?s)test_a .*(FAIL|ERROR)\n.*test_b .*ok\n.*test_c .*ok\n')
        self.assertIn('systemctl sbt-none', r.stderr)

    def test_an_unexpected_call_after_the_last_test_fails_the_run(self):
        r = self.run_file('''    def test_a(self): pass
    @classmethod
    def tearDownClass(cls): subprocess.run(['systemctl', 'sbt-none'])
''')
        self.assertNotEqual(r.returncode, 0, r.stderr)
        self.assertIn('after the last test', r.stderr)

    def test_the_persons_own_agents_are_never_found_or_started(self):
        end = '.exe' if os.name == 'nt' else ''
        theirs = Path(tempfile.mkdtemp(dir=ROOT))  # outside the run's folder, as theirs are
        self.addCleanup(shutil.rmtree, theirs)
        ours = self.tmp / 'bin'
        ours.mkdir()
        for name in no_tasks.AGENTS:
            for d in (theirs, ours):
                shutil.copy(sys.executable, d / (name + end))
            real, own = theirs / (name + end), ours / (name + end)
            self.assertEqual([f(real) for f in (os.path.isfile, os.path.exists, Path.is_file, Path.exists)], [False] * 4, name)
            self.assertEqual([f(own) for f in (os.path.isfile, os.path.exists, Path.is_file, Path.exists)], [True] * 4, name)
            self.assertIsNone(shutil.which(name, path=str(theirs)))
            self.assertEqual(os.path.normcase(shutil.which(name, path=str(ours))), os.path.normcase(str(own)))
            env = dict(os.environ, PATH=str(theirs))
            for first in (str(real), name):
                for cwd in (None, self.tmp):
                    with self.assertRaises(FileNotFoundError, msg=first):
                        subprocess.run([first, '--version'], env=env, cwd=cwd, capture_output=True)
            code = 'import subprocess, sys; subprocess.run([sys.argv[1], "--version"])'  # and from a Python that a test starts
            p = subprocess.run([sys.executable, '-c', code, str(real)], capture_output=True, text=True)
            self.assertIn('hidden from the tests', p.stderr)

    def test_the_helper_finds_none_of_them_on_this_computer(self):
        os.environ.pop('SB_CODEX_EXE', None)
        sb = fresh_sb(self.tmp)
        self.assertEqual((sb._agy_candidates(), sb._codex_candidates(), os.path.isfile(sb._claude_exe())), ([], [], False))

    def test_a_folder_link_that_the_system_does_not_follow_hides_them_too(self):
        # (Codex puts such a link on PATH on Windows, and over ssh Windows refuses to follow it)
        real, far = os.path.realpath, os.path.abspath(os.path.join(os.sep, 'sbt-far'))

        def refuse(path, *a, **kw):
            if os.fsdecode(path).startswith(far):
                raise OSError(22, 'The path cannot be traversed because it contains an untrusted mount point')
            return real(path, *a, **kw)
        with mock.patch('os.path.realpath', refuse):
            self.assertTrue(no_tasks.hidden(os.path.join(far, 'codex.exe')))
            self.assertFalse(no_tasks.hidden(str(self.tmp / 'codex.exe')))
            self.assertFalse(no_tasks.of_a_test(os.path.join(far, 'schtasks.exe'), {}))

    def test_a_replaced_lstat_still_hides_them(self):
        far = os.path.abspath(os.path.join(os.sep, 'sbt-far'))
        with mock.patch('os.lstat', lambda path: type('S', (), {'st_mode': 'bad'})()):
            self.assertTrue(no_tasks.hidden(os.path.join(far, 'codex.exe')))
            self.assertFalse(no_tasks.hidden(str(self.tmp / 'codex.exe')))
            self.assertFalse(no_tasks.of_a_test(os.path.join(far, 'schtasks.exe'), {}))

    @unittest.skipIf(os.name == 'nt', 'a shell script')
    def test_a_tests_own_stand_in_is_used(self):
        f = self.tmp / 'systemctl'
        f.write_text('#!/bin/sh\necho mine\n')
        f.chmod(0o755)
        env = dict(os.environ, PATH=f'{self.tmp}{os.pathsep}{os.environ["PATH"]}')
        for first in ('systemctl', str(f)):
            self.assertEqual(subprocess.run([first], env=env, capture_output=True, text=True).stdout, 'mine\n')


class InstallScripts(Scripts):
    def test_the_install_tests_have_a_stand_in_of_their_own_for_each(self):
        f = self.tmp / 'all.sh'
        f.write_text(''.join(f'{t} sbt-none\n' for t in no_tasks.TOOLS))
        self.assertEqual(self.run_script(f)[0], 0)
        self.assertEqual(self.services.read_text().splitlines(), [f'{t} sbt-none' for t in no_tasks.TOOLS])


del Scripts  # its tests are not run again from here
