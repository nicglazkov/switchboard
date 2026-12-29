"""Claude's memory and orphans on a machine, and timeouts that end the whole process tree."""
import json, os, shutil, subprocess, sys, tempfile, time, unittest
from pathlib import Path
from unittest import mock
from tests.helpers import fresh_sb, stand_in_claude, until


def P(ppid, name, age_h=10, mb=100, tty='??'):
    return {'ppid': ppid, 'name': name, 'age': age_h * 3600, 'mb': mb, 'tty': tty}


class EndTreeOnWindowsTest(unittest.TestCase):
    """What kill_tree ends there, on a made-up list of processes. Windows leaves a dead parent's number on its children and
    gives that number to someone else."""
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.sb = fresh_sb(home.name)
        self.table = {400: (1, 'git.exe'), 404: (400, 'git.exe'), 408: (404, 'git-remote.exe'),
                      500: (400, 'editor.exe'), 504: (500, 'shell.exe')}  # the editor's parent was an earlier 400
        self.made = {400: 100.0, 404: 100.5, 408: 101.0, 500: 7.0, 504: 200.0}
        self.open, self.ended, self.later, self.keep = [], [], None, ()

    def end(self):
        test = self

        class K32:
            def OpenProcess(self, access, inherit, pid):
                if pid not in test.made:
                    return None
                test.open.append(pid)
                return pid

            def TerminateProcess(self, h, code):
                test.assertIn(h, test.open)
                test.ended.append(h)

            def CloseHandle(self, h):
                test.open.remove(h)
        looks = [self.table, self.later or self.table]
        with mock.patch.multiple(self.sb, IS_WIN=True, _win_k32=K32, _win_created=lambda k, h: self.made[h],
                                 process_table=lambda: looks.pop(0), protected_pids=lambda agents, procs: set(self.keep)):
            self.sb.kill_tree(mock.Mock(pid=400))
        self.assertEqual(self.open, [], 'every one of them is let go')
        return self.ended

    def test_what_it_started_is_ended_and_an_unrelated_program_is_not(self):
        self.assertEqual(self.end(), [408, 404])
        self.ended.clear()
        self.keep = (408,)  # Claude's own service
        self.assertEqual(self.end(), [404])

    def test_no_time_to_be_had_is_no_reason_to_end_it(self):
        self.made[404] = None
        self.assertEqual(self.end(), [])
        self.made.update({400: None, 404: 100.5})
        self.assertEqual(self.end(), [])
        self.made.update({400: 100.0})
        del self.made[408]  # it can't be opened
        self.assertEqual(self.end(), [404])

    def test_a_number_that_went_to_another_program_meanwhile(self):
        self.later = dict(self.table)
        self.later[408] = (77, 'notes.exe')  # between the list and the look at it
        self.assertEqual(self.end(), [404])


class OrphanRulesTest(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.sb = fresh_sb(home.name)
        self.sb.IS_WIN = False

    def test_etime(self):
        self.assertEqual(self.sb._etime_s('38:34'), 38 * 60 + 34)
        self.assertEqual(self.sb._etime_s('11:38:03'), 11 * 3600 + 38 * 60 + 3)
        self.assertEqual(self.sb._etime_s('16-13:03:38'), 16 * 86400 + 13 * 3600 + 3 * 60 + 38)

    def test_only_the_cli_counts_as_claude(self):
        yes = ('claude', 'claude bg-pty-host', 'claude bg-spare', '/Users/you/.local/bin/claude')
        no = ('Claude', '/Applications/Claude.app/Contents/MacOS/Claude', 'Claude Helper (Renderer)',
              '/Applications/Claude.app/Contents/Helpers/chrome-native-host', 'claudette', 'zsh')
        for n in yes:
            self.assertTrue(self.sb.is_claude_cli(n), n)
        for n in no:
            self.assertFalse(self.sb.is_claude_cli(n), n)

    def fixture(self):
        """The Laptop as measured on 2026-10-12, plus planted orphans."""
        procs = {
            20350: P(1, 'login', tty='ttys004'), 20719: P(20350, 'claude', tty='ttys004'),      # a terminal session
            22305: P(1, 'claude bg-pty-host'), 22319: P(22305, 'claude bg-spare', tty='ttys003'),  # re-adopted worker
            89891: P(1, '/Users/you/.local/bin/claude'),                                          # the background service
            40167: P(89891, 'claude bg-pty-host'), 40182: P(40167, 'claude bg-spare'),
            40356: P(89891, 'claude bg-pty-host'), 40376: P(40356, 'claude bg-spare'),            # a warm spare
            501: P(1, 'claude', age_h=30, mb=410),                                                # a stray claude -p
            502: P(1, 'claude', age_h=2),                                                         # too young (reap skips)
            503: P(1, 'claude', tty='ttys009'),                                                   # still has a terminal
            504: P(1, 'claude bg-pty-host', age_h=40), 505: P(504, 'claude bg-spare', age_h=40),  # a leaked worker
            506: P(1, 'Claude'),                                                                  # the desktop app
            507: P(1, 'claude', age_h=9),                                                         # a stale daemon
        }
        agents = [{'kind': 'interactive', 'pid': 20719}, {'kind': 'background', 'pid': 22319}, {'kind': 'background', 'pid': 40182}]
        roster = {'supervisorPid': 89891, 'workers': {'e77f5d8c': {'pid': 22305}, 'c9fb3d27': {'pid': 40167}}}
        args = {501: ['claude', '-p', '--model', 'haiku'], 502: ['claude', '-p'], 503: ['claude'],
                504: ['claude', '--bg-pty-host', '--', '--bg-spare'], 505: ['claude', '--bg-spare'], 507: ['claude', 'daemon', 'run']}
        return procs, agents, roster, args

    def test_orphans_are_only_what_nothing_owns(self):
        procs, agents, roster, args = self.fixture()
        found = self.sb.find_orphans(agents, procs, roster, cmdlines=lambda pids: {p: args[p] for p in pids if p in args})
        self.assertEqual(sorted(o['pid'] for o in found), [501, 502, 504, 505])
        o = next(o for o in found if o['pid'] == 501)
        self.assertEqual((o['mb'], o['age_h']), (410, 30.0))

    def test_sessions_and_the_service_are_never_orphans(self):
        procs, agents, roster, args = self.fixture()
        keep = self.sb.protected_pids(agents, procs, roster)
        for pid in (20719, 22305, 22319, 89891, 40167, 40182, 40356, 40376):
            self.assertIn(pid, keep)
        self.assertNotIn(501, keep)

    def test_without_a_roster_background_helpers_are_left_alone(self):
        procs, agents, roster, args = self.fixture()
        found = self.sb.find_orphans(agents, procs, None, cmdlines=lambda pids: {p: args[p] for p in pids if p in args})
        self.assertEqual(sorted(o['pid'] for o in found), [501, 502])

    def test_unknown_command_line_is_left_alone(self):
        procs, agents, roster, _ = self.fixture()
        self.assertEqual(self.sb.find_orphans(agents, procs, roster, cmdlines=lambda pids: {}), [])

    def test_windows_parent_dead_or_reused(self):
        self.sb.IS_WIN = True
        procs = {10: {'ppid': 9, 'name': 'powershell.exe', 'created': 100.0}, 11: {'ppid': 10, 'name': 'claude.exe', 'created': 200.0},
                 12: {'ppid': 77, 'name': 'claude.exe', 'created': 200.0},                       # parent gone
                 13: {'ppid': 14, 'name': 'claude.exe', 'created': 200.0},
                 14: {'ppid': 1, 'name': 'notepad.exe', 'created': 900.0}}                       # pid reused later
        self.assertFalse(self.sb._parent_gone(procs[11], procs))
        self.assertTrue(self.sb._parent_gone(procs[12], procs))
        self.assertTrue(self.sb._parent_gone(procs[13], procs))

    def test_reap_never_goes_under_six_hours(self):
        procs, agents, roster, args = self.fixture()
        self.sb.find_orphans = lambda ags: [{'pid': 501, 'mb': 410, 'age_h': 30.0, 'start': 1.0, 'by': 'claude'},
                                            {'pid': 502, 'mb': 100, 'age_h': 2.0, 'start': 1.0, 'by': 'claude'}]
        killed, still = [], lambda orphans: {o['pid']: False for o in orphans}
        r = self.sb.reap_orphans([], min_age_h=0.5, kill=lambda o: killed.append(o['pid']), burning=still)
        self.assertEqual(killed, [501])
        self.assertEqual(r['killed'], [{'pid': 501, 'mb': 410, 'age_h': 30.0}])
        r = self.sb.reap_orphans([], dry_run=True, kill=lambda o: self.fail('dry run killed'), burning=lambda o: self.fail('sampled'))
        self.assertEqual([o['pid'] for o in r['killed']], [501])

    def found(self, more_procs, more_args, loose=()):
        procs, agents, roster, args = self.fixture()
        procs.update(more_procs)
        args.update(more_args)
        return {o['pid']: o for o in self.sb.find_orphans(agents, procs, roster, loose=set(loose),
                                                         cmdlines=lambda pids: {p: args[p] for p in pids if p in args})}

    def test_each_orphan_says_who_started_it(self):
        own = ['claude', '-p', '--model', 'haiku', '--no-session-persistence', '--tools', '', '--setting-sources', '',
               '--strict-mcp-config', '--system-prompt', 'x', '--output-format', 'json']  # what Switchboard itself starts
        found = self.found({508: P(1, 'claude', age_h=50), 509: P(1, 'claude', age_h=50), 510: P(508, 'claude', age_h=40),
                            511: P(509, 'claude', age_h=40)},
                           {508: ['/Users/you/.local/bin/claude', '--resume', 'abc', '--model', 'opus'], 509: own,
                            510: ['claude', '--bg-spare'], 511: ['claude', '--resume', 'abc']})
        self.assertEqual({p: o['by'] for p, o in found.items()},
                         {501: 'outside', 502: 'outside', 504: 'claude', 505: 'claude', 508: 'outside', 509: 'claude',
                          510: 'outside', 511: 'claude'}, 'a family is judged by the orphan at its top')
        self.assertEqual(found[501]['cmd'], 'claude -p --model haiku')
        self.assertLessEqual(len(found[508]['cmd']), 120)
        self.assertEqual(self.found({509: P(1, 'claude', age_h=50)}, {509: own}, loose=[509])[509]['by'], 'outside',
                         'words cut from a line of text prove nothing')

    def test_only_what_is_plainly_claudes_own_is_called_that(self):
        by = self.sb.orphan_by
        outside = (['claude'], ['claude', '--continue'], ['claude', '--resume', 'x'], ['node', 'cli.js', '--model', 'opus'], [], None,
                   ['claude', '-p', 'summarize the logs'],                      # nohup, a LaunchAgent, a systemd unit, Task Scheduler
                   ['claude', '--print', 'hi'], ['claude', '-p', '--output-format', 'stream-json'],
                   ['claude', '--sdk-url', 'ws://127.0.0.1:1'], ['claude', '--no-session-persistence'],
                   ['claude', 'bg-color is wrong'], ['claude', 'why does stream-json break'], ['claude', '--resume', 'bg-work'],
                   ['claude', '--bgcolor', 'red'], ['claude', '--bg'], ['claude', '--bg', 'fix the tests'], ['claude', '--bg-worker'],
                   ['claude', 'use --bg-spare and --bg-pty-host here'], ['claude', 'bg-spare'],
                   ['claude', '-p', '--no-session-persistence', '--strict-mcp-config'],  # three of the four
                   ['claude', 'run -p --no-session-persistence --strict-mcp-config --setting-sources'])
        for a in outside:
            self.assertEqual(by(a), 'outside', a)
            self.assertEqual(by(a, 'claude'), 'outside', a)
        # the same words, where the command line is only a line of text cut at its spaces
        for a in (['claude', 'fix', 'the', '-p', 'flag'], ['claude', 'use', '--bg-spare'], ['claude', '--bg-pty-host'],
                  ['claude', '-p', '--no-session-persistence', '--strict-mcp-config', '--setting-sources']):
            self.assertEqual(by(a, 'claude', exact=False), 'outside', a)
        for a in (['claude', '--bg-pty-host', '--', '--bg-spare'], ['claude', '--bg-spare'],
                  ['claude', '-p', '--model', 'haiku', '--no-session-persistence', '--tools', '', '--setting-sources', '', '--strict-mcp-config']):
            self.assertEqual(by(a), 'claude', a)
        for name in ('claude bg-spare', 'claude bg-pty-host', '/Users/you/.local/bin/claude bg-spare'):
            self.assertEqual(by(['claude'], name), 'claude', name)
            self.assertEqual(by(['claude'], name, exact=False), 'claude', 'its own name for itself is not a word of a prompt')
        for name in ('claude', 'claude bg-', 'claude bg-color is wrong', 'node', 'my claude bg-spare tool'):
            self.assertEqual(by(['claude'], name), 'outside', name)

    def test_the_mark_of_switchboards_own_runs_is_read_from_the_environment_only(self):
        by = self.sb.orphan_by
        self.assertEqual(by(['claude', '-p'], env=['TERM=xterm', 'SB_INTERNAL=1', 'HOME=/Users/you']), 'claude')
        self.assertEqual(by(['claude', '-p'], env=lambda: ['SB_INTERNAL=1']), 'claude')
        for env in (None, [], ['TERM=xterm', 'NOT_SB_INTERNAL=1'], ['SB_INTERNAL=0'], ['SB_INTERNAL='], 'SB_INTERNAL=1',
                    lambda: None, lambda: 1 / 0):
            self.assertEqual(by(['claude', '-p'], env=env), 'outside', env)
        self.assertEqual(by(['claude', '-p'], env=['SB_INTERNAL=1'], exact=False), 'outside')
        self.assertEqual(by(['claude', '-p', 'SB_INTERNAL=1']), 'outside', 'a word of the prompt')
        # ps prints the environment after the command line: the command's own words are counted off first
        import unittest.mock as mock
        run = lambda text: mock.patch.object(self.sb.subprocess, 'run', lambda *a, **k: mock.Mock(stdout=text))
        with mock.patch.object(self.sb.sys, 'platform', 'darwin'):
            with run('claude -p say SB_INTERNAL=1 TERM=xterm HOME=/Users/you\n'):
                self.assertEqual(self.sb._proc_env(7, ['claude', '-p', 'say SB_INTERNAL=1']), ['TERM=xterm', 'HOME=/Users/you'])
            with run('claude -p hi TERM=xterm SB_INTERNAL=1\n'):
                self.assertEqual(self.sb._proc_env(7, ['claude', '-p', 'hi']), ['TERM=xterm', 'SB_INTERNAL=1'])
            with run('claude bg-spare TERM=xterm SB_INTERNAL=1\n'):
                self.assertIsNone(self.sb._proc_env(7, ['claude', '-p', 'hi']), 'not the command line that was read')
            with run(''):
                self.assertIsNone(self.sb._proc_env(7, ['claude']))
            self.assertIsNone(self.sb._proc_env(7, []))

    def test_one_a_person_started_goes_only_when_a_person_asks(self):
        found = [{'pid': 501, 'mb': 410, 'age_h': 30.0, 'start': 1.0, 'by': 'claude', 'cmd': 'claude --bg-spare'},
                 {'pid': 508, 'mb': 300, 'age_h': 50.0, 'start': 1.0, 'by': 'outside', 'cmd': 'claude --resume abc'},
                 {'pid': 509, 'mb': 300, 'age_h': 50.0, 'start': 1.0}]  # who started it is not known
        self.sb.find_orphans = lambda ags: found
        killed, still = [], lambda orphans: {o['pid']: False for o in orphans}
        r = self.sb.reap_orphans([], kill=lambda o: killed.append(o['pid']), burning=still)
        self.assertEqual((killed, [o['pid'] for o in r['failed']]), ([501], [508, 509]))
        self.assertIn('only you can stop it', r['failed'][0]['error'])
        killed.clear()
        r = self.sb.reap_orphans([], kill=lambda o: killed.append(o['pid']), pids={508}, by_user=True, burning=lambda o: self.fail('sampled'))
        self.assertEqual((killed, r['failed']), ([508], []))
        seen = []
        self.sb.reap_orphans = lambda ags, *a, **kw: seen.append(kw) or {'ok': True, 'killed': [], 'failed': []}
        self.sb.rpc({'verb': 'reap_orphans', 'pids': [508], 'by_user': 'yes'}, 1.0, agents=[])
        self.sb.rpc({'verb': 'reap_orphans', 'pids': [508], 'by_user': True}, 1.0, agents=[])
        self.assertEqual([k['by_user'] for k in seen], [False, True], 'only a plain true counts')

    def test_one_at_work_or_not_known_is_left_this_time(self):
        found = [{'pid': n, 'mb': 100, 'age_h': 30.0, 'start': 1.0, 'by': 'claude', 'cmd': 'claude --bg-spare'} for n in (601, 602, 603, 604)]
        self.sb.find_orphans = lambda ags: found
        killed = []
        r = self.sb.reap_orphans([], kill=lambda o: killed.append(o['pid']), burning=lambda os_: {601: False, 602: True, 603: None})
        self.assertEqual((killed, [o['pid'] for o in r['failed']]), ([601], [602, 603, 604]))
        self.assertIn('using the processor', r['failed'][0]['error'])
        # the sample: the process and all under it, together
        self.sb.claude_procs = lambda: {601: P(1, 'claude'), 611: P(601, 'node'), 602: P(1, 'claude'), 603: P(1, 'claude'), 613: P(603, 'node')}
        self.sb.cpu_sample = lambda pids: {601: 0.0, 611: 0.01, 602: 0.06, 603: 0.0}
        self.assertEqual(self.sb._orphans_burning(found[:3]), {601: False, 602: False, 603: None})
        self.sb.cpu_sample = lambda pids: {601: 0.06, 611: 0.06, 602: 0.5, 603: 0.0, 613: 0.0}
        self.assertEqual(self.sb._orphans_burning(found[:3]), {601: True, 602: True, 603: False})
        self.sb.cpu_sample = lambda pids: None
        self.assertEqual(self.sb._orphans_burning(found[:1]), {601: None})

    def test_claude_memory_is_every_claude_process_summed(self):
        # The Claude Code command line and its background helpers count; the desktop app and anything else don't.
        procs = {
            10: P(1, 'login', mb=50, tty='ttys001'), 11: P(10, 'claude', mb=1200.4, tty='ttys001'),
            12: P(11, 'claude bg-pty-host', mb=900.7, tty='ttys001'), 13: P(12, '/Users/you/.local/bin/claude', mb=1000.2, tty='ttys001'),
            14: P(1, 'Claude', mb=3000), 15: P(11, 'node', mb=500, tty='ttys001'),
        }
        self.sb.find_orphans = lambda agents, procs: []
        m = self.sb.claude_mem([{'pid': 11}], procs)
        self.assertEqual(m, {'claude_mb': 3101, 'procs': 3, 'orphans': []})
        self.assertEqual(self.sb.claude_mem([], {}), {'claude_mb': 0, 'procs': 0, 'orphans': []})

    def test_list_reports_memory(self):
        self.sb.claude_mem = lambda ags, procs=None: {'claude_mb': 3120, 'procs': 7, 'orphans': []}
        self.sb.claude_procs = lambda: []
        self.sb.list_sessions = lambda now, ags, rep=None, procs=None: []
        r = self.sb.rpc({'verb': 'list'}, time.time(), agents=[])
        self.assertEqual(r['mem'], {'claude_mb': 3120, 'procs': 7, 'orphans': []})
        self.sb.claude_mem = lambda ags, procs=None: 1 / 0
        self.assertIsNone(self.sb.rpc({'verb': 'list'}, time.time(), agents=[])['mem'])


@unittest.skipIf(sys.platform == 'win32', 'process groups')
class RealProcessTest(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.sb = fresh_sb(home.name)

    def _alive(self, pid):
        try:
            os.kill(pid, 0)
            st = Path(f'/proc/{pid}/stat')
            return not (st.exists() and ') Z' in st.read_text())
        except OSError:  # (also when it ends between the two)
            return False

    def after_fork(self, pidf):
        # Start the real one-second timeout once the shell has actually forked.
        original = self.sb.time_limit

        def ready(pid, timeout):
            until(lambda: pidf.exists() and pidf.read_text().strip(), 'grandchild pid')
            return original(pid, timeout)
        return mock.patch.object(self.sb, 'time_limit', ready)

    def test_timeout_ends_grandchildren(self):
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp, True)
        pidf = tmp / 'grandchild'
        with self.after_fork(pidf), self.assertRaises(subprocess.TimeoutExpired):
            self.sb.run_tree(['sh', '-c', 'sleep 60 & echo $! > "$1"; wait', 'test', str(pidf)], '', 1)
        gpid = int(pidf.read_text())
        until(lambda: not self._alive(gpid), 'a claude -p timeout ends its children too')

    def test_run_to_file_timeout_ends_grandchildren(self):
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp, True)
        pidf = tmp / 'grandchild'
        with self.after_fork(pidf), self.assertRaises(RuntimeError):
            self.sb._run_to_file(['sh', '-c', 'sleep 60 & echo $! > "$1"; wait', 'test', str(pidf)], 1)
        until(lambda: not self._alive(int(pidf.read_text())), 'its children end too')

    @unittest.skipUnless(sys.platform.startswith('linux'), 'the user service of Linux')
    def test_a_time_limit_outlives_the_request_that_set_it(self):
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp, True)
        (tmp / 'state').mkdir()
        code = (f'import sys, pathlib; sys.path.insert(0, {str(Path(self.sb.__file__).parent)!r}); import sb; '
                f'sb.paths = lambda: {{"state": pathlib.Path({str(tmp / "state")!r})}}; '
                f'sb._run_to_file(["sh", "-c", "echo $$ > {tmp}/hangs; setsid sleep 120 & echo $! > {tmp}/service; sleep 120"], 60)')
        p = subprocess.Popen([sys.executable, '-c', code])
        self.addCleanup(p.wait, 10)
        self.addCleanup(p.kill)
        until(lambda: (tmp / 'service').exists() and (tmp / 'service').read_text().strip()
              and any(self.sb._jdict(f).get('until') for f in (tmp / 'state/timed').glob('*.json')),
              'service and complete time limit')
        hangs, service = (int((tmp / n).read_text()) for n in ('hangs', 'service'))
        self.addCleanup(lambda: subprocess.run(['kill', str(service)]))
        until(lambda: os.getsid(service) == service, 'it has its own session')
        p.kill()  # as the node does with a request that takes too long
        p.wait()
        self.assertTrue(self._alive(hangs), 'nobody waits for it now')
        with mock.patch.object(self.sb, 'paths', lambda: {'state': tmp / 'state'}):
            self.assertEqual(self.sb.end_overdue(), 0, 'it still has time')
            with mock.patch.object(self.sb.time, 'time', lambda: time.monotonic() + 1e10):
                self.assertEqual(self.sb.end_overdue(), 0, 'the clock was changed, no time went by')
            later = time.monotonic() + 100
            entry = next((tmp / 'state/timed').glob('*.json'))
            d = json.loads(entry.read_text())
            entry.write_text(json.dumps({**d, 'boot': 'another'}))
            with mock.patch.object(self.sb.time, 'monotonic', lambda: later):
                self.assertEqual(self.sb.end_overdue(), 0, 'from before the computer started')
                self.assertTrue(self._alive(hangs))
                entry.write_text(json.dumps(d))
                self.assertEqual(self.sb.end_overdue(), 1)
            until(lambda: not self._alive(hangs), 'it ends')
            self.assertTrue(self._alive(service), 'a service it started in its own session is not part of it')
            self.assertEqual(list((tmp / 'state/timed').iterdir()), [])
            # a number that belongs to another program by now is left alone
            (tmp / 'state/timed/1.json').write_text(json.dumps({**d, 'pid': service, 'start': 1, 'until': 0}))
            self.assertEqual(self.sb.end_overdue(), 0)
            self.assertFalse((tmp / 'state/timed/1.json').exists())
            self.assertTrue(self._alive(service))
            # and one that ended by itself leaves nothing behind
            self.sb._run_to_file(['true'], 5)
            self.sb.run_tree(['true'], '', 5)
            self.assertEqual(list((tmp / 'state/timed').iterdir()), [])

    @unittest.skipUnless(sys.platform.startswith('linux'), 'the user service of Linux')
    def test_a_program_that_is_still_waited_for_is_never_ended(self):
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp, True)
        p = subprocess.Popen(['sleep', '60'], start_new_session=True)
        self.addCleanup(p.wait)
        self.addCleanup(p.kill)
        real = time.monotonic, time.time
        with mock.patch.object(self.sb, 'paths', lambda: {'state': tmp}), self.sb.time_limit(p.pid, 60):
            # whatever a clock says after a sleep or a change
            with mock.patch.object(self.sb.time, 'monotonic', lambda: real[0]() + 3600), \
                    mock.patch.object(self.sb.time, 'time', lambda: real[1]() + 3600):
                self.assertEqual(self.sb.end_overdue(), 0)
            self.assertIsNone(p.poll())
            self.assertEqual(len(list((tmp / 'timed').iterdir())), 1, 'it stays noted')

    @unittest.skipUnless(sys.platform.startswith('linux') or sys.platform == 'darwin', 'ps')
    def test_a_real_orphan_is_found_and_killed(self):
        tmp = Path(tempfile.mkdtemp())
        # through a Python that ends at once (a Mac has no setsid command)
        start = ('import subprocess, sys; n = subprocess.DEVNULL\n'
                 'print(subprocess.Popen(sys.argv[1:], stdin=n, stdout=n, stderr=n, start_new_session=True).pid)')
        pid = int(subprocess.run([sys.executable, '-c', start, *stand_in_claude(tmp)], check=True, capture_output=True, text=True).stdout)
        try:
            until(lambda: pid in self.sb.claude_procs(), 'it runs under its own name')
            procs = self.sb.claude_procs()
            if procs.get(pid, {}).get('ppid') != 1:
                self.skipTest('orphans are re-parented to a subreaper here, not pid 1')
            found = [o for o in self.sb.find_orphans([], procs, {'workers': {}}) if o['pid'] == pid]
            self.assertEqual(len(found), 1, 'the planted orphan was not found')
            # (only this one: another copy of this test on the same computer has planted its own)
            listed = [o['pid'] for o in self.sb.find_orphans([{'pid': pid}], procs, {'workers': {}})]
            self.assertNotIn(pid, listed, 'a session pid counted as orphan')
            self.sb._kill_orphan(found[0], sleep=lambda s: time.sleep(s))
            until(lambda: not self._alive(pid), 'it is ended')
        finally:
            try:
                os.kill(pid, 9)
            except OSError:
                pass

    @unittest.skipIf(os.name == 'nt', 'POSIX permissions')
    def test_paths_rechecks_permissions(self):
        with tempfile.TemporaryDirectory() as root, mock.patch.object(self.sb, 'SB_HOME', Path(root)):
            self.sb.paths()
            os.chmod(root, 0o755)
            self.sb.paths()
            self.assertFalse(os.stat(root).st_mode & 0o077)

    def test_idle_launcher_exits_and_clears_beat(self):
        """A launcher with nothing queued exits after idle_s and deletes its beat file (#266)."""
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp, True)
        q, asks, state = tmp / 'queue', tmp / 'asks', tmp / 'state'
        for d in (q, asks, state):
            d.mkdir()
        me = tmp / 'sb.py'
        me.write_text('# stub\n')
        calls, clock = [], [10.0]
        def advance(delay):
            clock[0] += delay
        def drain():
            calls.append(True)
            if len(calls) == 1:
                advance(0.06)
                self.sb._last_launch = clock[0]
            return 0
        with mock.patch.object(self.sb, 'paths_q', lambda: {'queue': q}), \
                mock.patch.object(self.sb, '_asks_dir', lambda: asks), \
                mock.patch.object(self.sb, 'paths', lambda: {'state': state, 'log': tmp / 'sb.log'}), \
                mock.patch.object(self.sb, 'sweep_tmp', lambda: None), \
                mock.patch.object(self.sb, 'launch_queue', drain):
            with mock.patch.object(self.sb.time, 'monotonic', lambda: clock[0]):
                rc = self.sb.launcher_daemon(me=me, sleep=advance, idle_s=0.05)
        self.assertEqual(rc, 0)
        self.assertGreater(len(calls), 1)
        self.assertFalse((q / '.launcher').exists())

    @unittest.skipIf(os.name == 'nt', 'POSIX signals')
    def test_close_during_attach_reaps_the_client(self):
        import signal
        sb, child, handlers = self.sb, mock.Mock(), {}
        child.poll.return_value = None
        def launch(*args, **kwargs):
            handlers[signal.SIGTERM](signal.SIGTERM, None)
            return child
        with mock.patch.object(sb, 'codex_tmux', return_value=['tmux']), \
                mock.patch.object(sb, 'codex_alive', return_value={}), \
                mock.patch.object(sb, 'codex_in_tmux', return_value=True), \
                mock.patch.object(signal, 'signal', side_effect=lambda sig, fn: handlers.update({sig: fn})), \
                mock.patch.object(os, 'chdir'), mock.patch.object(subprocess, 'Popen', side_effect=launch):
            with self.assertRaises(SystemExit):
                sb.codex_attach({'run': 'r1'})
        child.terminate.assert_called_once()
        child.wait.assert_called_once_with(timeout=2)

    @unittest.skipIf(os.name == 'nt', 'POSIX signals')
    def test_codex_attach_ends_tmux_child_on_term(self):
        """When codex_attach receives SIGTERM, its tmux attach child is ended too (#266)."""
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp, True)
        pidfile = tmp / 'child.pid'
        fake_tmux = tmp / 'tmux'
        fake_tmux.write_text(f'#!/bin/sh\necho $$ > "{pidfile}"\nexec sleep 30\n')
        fake_tmux.chmod(0o755)
        code = (
            f'import sys; sys.path.insert(0, {str(Path(self.sb.__file__).parent)!r}); import sb\n'
            f'sb.codex_tmux = lambda *a: [{str(fake_tmux)!r}, *a]\n'
            f'sb.codex_in_tmux = lambda *a, **k: True\n'
            f'sb.codex_alive = lambda *a, **k: {{}}\n'
            f'sb.codex_attach({{"run": "r1"}})\n'
        )
        p = subprocess.Popen([sys.executable, '-c', code])
        self.addCleanup(p.wait)
        until(lambda: pidfile.exists() and pidfile.read_text().strip().isdigit(), 'child started')
        child_pid = int(pidfile.read_text().strip())
        p.terminate()
        p.wait(timeout=5)
        until(lambda: not self._alive(child_pid), 'tmux attach child ended on SIGTERM')

    def test_awake_worker_reaps_child_on_battery_and_exit(self):
        """awake_worker waits on its sleep-inhibitor child when unplugged or exiting so no zombie stays (#265)."""
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp, True)
        state = tmp / 'state'
        state.mkdir()
        (state / 'awake.json').write_text(json.dumps({'until': time.time() + 30}))
        waited, terminated = [], []

        class FakeProc:
            def __init__(self):
                self.stdin = mock.Mock()
                self._gone = False
            def poll(self):
                return 0 if self._gone else None
            def terminate(self):
                terminated.append(1)
            def wait(self, timeout=None):
                waited.append(timeout)
                self._gone = True
                return 0

        power_seq = iter([True, False])
        sleeps = []

        def fake_sleep(_):
            sleeps.append(1)
            if len(sleeps) >= 2:
                (state / 'awake.json').write_text(json.dumps({'until': 0}))

        with mock.patch.object(self.sb, 'IS_WIN', False), \
                mock.patch.object(self.sb, 'paths', lambda: {'state': state, 'log': tmp / 'sb.log'}), \
                mock.patch.object(self.sb, 'external_power', side_effect=lambda: next(power_seq, False)), \
                mock.patch.object(self.sb.subprocess, 'Popen', return_value=FakeProc()), \
                mock.patch.object(self.sb.time, 'sleep', side_effect=fake_sleep):
            self.assertEqual(self.sb.awake_worker(), 0)
        self.assertEqual(len(terminated), 1)
        self.assertEqual(len(waited), 1)


if __name__ == '__main__':
    unittest.main()
