"""Claude's memory and orphans on a machine, and timeouts that end the whole process tree."""
import os, shutil, subprocess, sys, tempfile, time, unittest
from pathlib import Path
from tests.helpers import fresh_sb


def P(ppid, name, age_h=10, mb=100, tty='??'):
    return {'ppid': ppid, 'name': name, 'age': age_h * 3600, 'mb': mb, 'tty': tty}


class OrphanRulesTest(unittest.TestCase):
    def setUp(self):
        self.sb = fresh_sb(tempfile.mkdtemp())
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
        self.assertIn('only a person stops it', r['failed'][0]['error'])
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
        self.sb = fresh_sb(tempfile.mkdtemp())

    def _alive(self, pid):
        try:
            os.kill(pid, 0)
        except OSError:
            return False
        st = Path(f'/proc/{pid}/stat')
        return not (st.exists() and ') Z' in st.read_text())

    def test_timeout_ends_grandchildren(self):
        tmp = Path(tempfile.mkdtemp())
        pidf = tmp / 'grandchild'
        with self.assertRaises(subprocess.TimeoutExpired):
            self.sb.run_tree(['sh', '-c', f'sleep 60 & echo $! > {pidf}; wait'], '', 1)
        gpid = int(pidf.read_text())
        time.sleep(0.2)
        self.assertFalse(self._alive(gpid), 'a claude -p timeout left its children running')

    def test_run_to_file_timeout_ends_grandchildren(self):
        tmp = Path(tempfile.mkdtemp())
        pidf = tmp / 'grandchild'
        with self.assertRaises(RuntimeError):
            self.sb._run_to_file(['sh', '-c', f'sleep 60 & echo $! > {pidf}; wait'], 1)
        time.sleep(0.2)
        self.assertFalse(self._alive(int(pidf.read_text())))

    @unittest.skipUnless(sys.platform.startswith('linux') or sys.platform == 'darwin', 'ps')
    def test_a_real_orphan_is_found_and_killed(self):
        tmp = Path(tempfile.mkdtemp())
        exe = tmp / 'claude'
        os.symlink(shutil.which('sleep'), exe)
        pidf = tmp / 'pid'
        subprocess.run(['sh', '-c', f'( setsid {exe} 300 < /dev/null > /dev/null 2>&1 & echo $! > {pidf} ) &'], check=True)
        for _ in range(50):
            if pidf.exists() and pidf.read_text().strip():
                break
            time.sleep(0.05)
        pid = int(pidf.read_text())
        time.sleep(0.3)
        try:
            procs = self.sb.claude_procs()
            if procs.get(pid, {}).get('ppid') != 1:
                self.skipTest('orphans are re-parented to a subreaper here, not pid 1')
            found = [o for o in self.sb.find_orphans([], procs, {'workers': {}}) if o['pid'] == pid]
            self.assertEqual(len(found), 1, 'the planted orphan was not found')
            self.assertEqual(self.sb.find_orphans([{'pid': pid}], procs, {'workers': {}}), [], 'a session pid counted as orphan')
            self.sb._kill_orphan(found[0], sleep=lambda s: time.sleep(s))
            time.sleep(0.2)
            self.assertFalse(self._alive(pid))
        finally:
            try:
                os.kill(pid, 9)
            except OSError:
                pass


if __name__ == '__main__':
    unittest.main()
