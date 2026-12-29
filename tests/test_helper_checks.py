"""Three checks on Linux (#296), the tools of a launch that failed (#297), and polls that find nothing new (#298)."""
import json, os, shutil, subprocess, sys, threading, time, unittest
from pathlib import Path
from unittest import mock
from tests.helpers import stand_in_claude, until
from tests.test_jobs import JobBase
from tests.test_rpc import RpcBase, NOW, SID_A, SID_B

LINUX = sys.platform.startswith('linux')
# Stands in for a user's own systemd: it takes over what is left under it, and it has that name.
SYSTEMD = '''
import ctypes, subprocess, sys, time
libc = ctypes.CDLL(None)
libc.prctl(36, 1, 0, 0, 0)
libc.prctl(15, b'systemd', 0, 0, 0)
subprocess.run(['sh', '-c', '%(run)s </dev/null >/dev/null 2>&1 & echo $!'], start_new_session=True)
own = subprocess.Popen(['sh', '-c', 'export INVOCATION_ID=x SYSTEMD_EXEC_PID=$$; exec %(run)s'], stdin=subprocess.DEVNULL,
                       stdout=subprocess.DEVNULL, start_new_session=True)
print(own.pid, flush=True)
time.sleep(300)
'''


class LinuxTest(RpcBase):
    @unittest.skipUnless(LINUX, 'what takes over a program whose parent ended differs by system')
    def test_a_leftover_under_a_users_systemd_is_found_and_its_own_service_is_not(self):
        env = {k: v for k, v in os.environ.items() if k not in ('INVOCATION_ID', 'SYSTEMD_EXEC_PID')}
        top = subprocess.Popen([sys.executable, '-c', SYSTEMD % {'run': ' '.join(stand_in_claude(self.tmp))}], stdout=subprocess.PIPE, env=env)
        pids = []
        try:
            pids = [int(top.stdout.readline()), int(top.stdout.readline())]
            procs = until(lambda: next((ps for ps in [self.sb.claude_procs()] if set(pids) <= set(ps)), None), 'both run')
            self.assertEqual([procs[p]['ppid'] for p in pids], [top.pid] * 2)
            found = {o['pid'] for o in self.sb.find_orphans([], procs, {'workers': {}})}
            self.assertEqual(found & set(pids), {pids[0]})
        finally:
            for p in pids:
                try:
                    os.kill(p, 9)
                except OSError:
                    pass
            top.kill()
            top.wait()
            top.stdout.close()

    @unittest.skipUnless(LINUX, 'reads /proc')
    def test_the_marks_systemd_leaves(self):
        def gone(ppid, env):
            with mock.patch.object(self.sb, '_environ', lambda pid: env):
                return self.sb._parent_gone({'ppid': ppid}, {9: {'name': 'systemd'}, 8: {'name': 'bash'}}, 50)
        for ppid in (1, 9):
            self.assertTrue(gone(ppid, {'HOME': '/h'}))
            self.assertTrue(gone(ppid, {'INVOCATION_ID': 'x', 'SYSTEMD_EXEC_PID': '40'}), 'left by a service')
            self.assertFalse(gone(ppid, {'INVOCATION_ID': 'x', 'SYSTEMD_EXEC_PID': '50'}), 'the service itself')
            self.assertFalse(gone(ppid, {'INVOCATION_ID': 'x'}), 'an older systemd: cannot tell')
        self.assertTrue(gone(1, None))
        self.assertFalse(gone(9, None))
        self.assertFalse(gone(8, {}), 'its parent is a shell that still runs')

    @unittest.skipUnless(LINUX, 'reads /proc')
    def test_the_services_path_on_linux(self):
        p = subprocess.Popen(['/bin/sleep', '30'], env={'PATH': '/opt/my tools/bin:/usr/bin', 'X': '1'})
        try:
            # what is left after no_tasks.py's own folder, which comes first
            until(lambda: (self.sb._service_path({'supervisorPid': p.pid}) or '').split(':')[1:]
                  == ['/opt/my tools/bin', '/usr/bin'], 'its path')
        finally:
            p.kill()
            p.wait()
        self.assertIsNone(self.sb._service_path({'supervisorPid': p.pid}))
        self.assertIsNone(self.sb._service_path({}))

    def test_no_warning_and_no_fix_when_the_path_is_not_known(self):
        self.cjson.write_text(json.dumps({'mcpServers': {'a': {'command': 'no-such-program-here'}}}))
        self.sb._service_path = lambda roster=None: None
        self.sb.account_status_ask = lambda aid: {'signed_in': True}
        self.assertEqual(self.sb.setup_issues([], time.time(), force=True), [])
        before = self.cjson.read_text()
        with mock.patch.object(self.sb, 'IS_WIN', False):
            self.assertFalse(self.sb.setup_fix('mcp-path', time.time())['ok'])
        self.assertEqual(self.cjson.read_text(), before)

    def test_a_path_with_a_space_on_a_mac(self):
        said = 'claude daemon run HOME=/Users/you PATH=/Users/you/My Tools/bin:/usr/bin TERM=xterm\n'
        with mock.patch.object(self.sb.sys, 'platform', 'darwin'), mock.patch.object(self.sb, 'IS_WIN', False), \
                mock.patch.object(self.sb.subprocess, 'run', lambda *a, **k: subprocess.CompletedProcess(a, 0, said, '')):
            self.assertEqual(self.sb._service_path({'supervisorPid': 77}), '/Users/you/My Tools/bin:/usr/bin')

    @unittest.skipUnless(LINUX, 'reads /proc')
    def test_one_program_that_ended_changes_nothing_for_the_others(self):
        words = [sys.executable, '-c', 'import time; time.sleep(30)', 'two words']
        p, done = subprocess.Popen(words), subprocess.Popen(['true'])
        done.wait()
        try:
            until(lambda: self.sb._cmdlines([p.pid], set()) == {p.pid: words}, 'it runs')
            loose = set()
            self.assertEqual(self.sb._cmdlines([p.pid, done.pid], loose), {p.pid: words})
            self.assertEqual(loose, set())
        finally:
            p.kill()
            p.wait()


class FailedLaunchToolsTest(JobBase):
    def setUp(self):
        super().setUp()
        d = self.sb.lib_root() / 'alpha' / '1' / '.claude-plugin'
        d.mkdir(parents=True)
        (d / 'plugin.json').write_text(json.dumps({'name': 'alpha', 'description': 'Says hello.'}))
        self.start_with = ['alpha']

    def opened(self, sid):
        """What a chat someone opens in that folder is given."""
        self.sb.handle_hook({'hook_event_name': 'SessionStart', 'source': 'startup', 'session_id': sid,
                             'cwd': str(self.root / 'proj')}, NOW + 6, None)
        return (self.sb.chat_tools_rec(sid) or {}).get('tools')

    def ask(self):
        return self.job({'verb': 'start', 'folder': 'proj', 'prompt': 'go', 'tools': self.start_with})

    def test_every_way_out_takes_the_list_away(self):
        def boom(argv, cwd, env):
            raise OSError('no claude')
        ways = {'refused': {'runner': self.runner(rc=1, out='boom')}, 'never up': {'live': lambda bg: 'stuck'},
                'broke': {'runner': boom}}
        for i, (way, kw) in enumerate(ways.items()):
            with self.subTest(way):
                jid = self.ask()
                self.drain(**kw)
                self.assertEqual(self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[])['state'], 'error')
                self.assertIsNone(self.opened(f'cccccccc-1111-2222-3333-44444444444{i}'))

    def test_kept_out_of_the_folder(self):
        self.ask()
        with mock.patch.object(self.sb, 'IS_MAC', True), mock.patch.object(self.sb, 'blind_text', lambda out: True), \
                mock.patch.object(self.sb, 'can_read', lambda p: True):
            self.drain(runner=self.runner(rc=1, out='Operation not permitted'))
        self.assertIsNone(self.opened(SID_A))

    def test_a_second_try_gets_its_own(self):
        self.ask()
        got, health = [], iter(['stuck', 'ready'])

        def run(argv, cwd, env):
            got.append(self.opened([SID_A, SID_B][len(got)]))
            return 0, f'  claude stop {len(got)}022c163    stop this session\n'
        self.drain(runner=run, live=lambda bg: next(health))
        self.assertEqual(got, [['alpha'], ['alpha']])


class QuietPollTest(RpcBase):
    def setUp(self):
        super().setUp()
        self.git, real = [], self.sb.subprocess.run

        def run(argv, *a, **k):
            if 'rev-parse' in argv:
                self.git.append(argv)
            return real(argv, *a, **k)
        p = mock.patch.object(self.sb.subprocess, 'run', run)
        p.start()
        self.addCleanup(p.stop)
        real([shutil.which('git'), 'init', '-q', str(self.root / 'proj')], check=True, capture_output=True)
        self.sub = self.root / 'proj' / 'sub'
        self.sub.mkdir()

    def on(self, folder):
        self.cjson.write_text(json.dumps({'projects': {str(folder): {'enabledMcpServers': ['computer-use']}, 'odd': None}}))

    def test_no_git_when_no_folder_has_computer_use(self):
        self.cjson.write_text(json.dumps({'projects': {str(self.sub): {}}}))
        self.assertFalse(self.sb.computer_use_on(str(self.sub)))
        self.assertEqual(self.git, [])

    @unittest.skipIf(os.name == 'nt', 'computer use is set up another way there')
    def test_only_the_folder_that_holds_the_git_folder_is_the_top(self):
        victim, dep = self.root / 'proj', self.root / 'proj' / 'vendor' / 'dep'
        dep.mkdir(parents=True)
        run = lambda *a: subprocess.run([shutil.which('git'), *map(str, a)], check=True, capture_output=True)
        run('init', '-q', dep)
        self.on(victim)
        for top in (victim, dep.parent, self.root, '/', self.tmp):  # as a downloaded folder's own settings might say
            run('config', '--file', dep / '.git' / 'config', 'core.worktree', top)
            self.assertIn(self.sb._git_top(str(dep)), (None, str(dep)), top)
            self.assertFalse(self.sb.computer_use_on(str(dep)), top)
        self.assertEqual(self.sb._git_top(str(self.sub)), str(victim))

    @unittest.skipIf(os.name == 'nt', 'computer use is set up another way there')
    def test_a_wrong_top_saved_earlier_is_not_used(self):
        got = self.root / 'got'
        (got / '.git').mkdir(parents=True)
        self.on(self.root / 'proj')
        (self.sb.paths()['state'] / 'git_tops.json').write_text(json.dumps({str(got): [str(got), str(self.root / 'proj')]}))
        self.assertFalse(self.sb.computer_use_on(str(got)))

    @unittest.skipIf(os.name == 'nt', 'computer use is set up another way there')
    def test_no_git_runs_to_find_a_folders_top(self):
        self.on(self.root / 'proj')
        self.assertTrue(self.sb.computer_use_on(str(self.sub)))
        self.assertFalse(self.sb.computer_use_on(str(self.root)))
        shutil.move(self.root / 'proj' / '.git', self.sub / '.git')  # its own repository now
        self.assertFalse(self.sb.computer_use_on(str(self.sub)))
        self.assertEqual(self.git, [])

    @unittest.skipIf(os.name == 'nt', 'computer use is set up another way there')
    def test_a_folder_opened_through_a_link_has_its_repository(self):
        self.on(self.root / 'proj')
        link = self.root / 'link'
        link.symlink_to(self.sub, target_is_directory=True)
        self.assertTrue(self.sb.computer_use_on(str(link)))

    def test_cached_top_tracks_nested_repositories_between_polls(self):
        top = self.sb._git_top
        walk = self.sb._git_walk
        walk.cache_clear()
        self.assertEqual(top(str(self.sub)), os.path.realpath(self.sub.parent))
        self.assertEqual(top(str(self.sub)), os.path.realpath(self.sub.parent))
        self.assertEqual(walk.cache_info().hits, 1)
        marker = self.sub / '.git'
        marker.mkdir()
        self.assertEqual(top(str(self.sub)), os.path.realpath(self.sub))
        marker.rmdir()
        self.assertEqual(top(str(self.sub)), os.path.realpath(self.sub.parent))
        self.assertEqual(self.git, [])

    def sleeper(self, n):
        """A chat of its own. With the same title or first message it would count as a copy of the last one."""
        path = Path(self.transcript(SID_A[:-1] + str(n), str(self.sub), NOW - 60, title=f'Chat {n}', url_id='cse_' + str(n)))
        path.write_text(path.read_text(encoding='utf-8').replace('first thing I asked', f'thing {n}'), encoding='utf-8')
        os.utime(path, (NOW - 60, NOW - 60))

    def test_polling_a_missing_or_empty_queue_never_creates_directories(self):
        home = self.root / 'unused'
        with mock.patch.object(self.sb, 'SB_HOME', home):
            self.assertEqual(self.sb.launch_queue(), 0)
            self.assertFalse(home.exists())
            (home / 'queue').mkdir(parents=True)
            with mock.patch.object(Path, 'mkdir', side_effect=AssertionError('idle mkdir')):
                self.assertEqual(self.sb.launch_queue(), 0)

    def test_list_shares_folder_and_settings_only_during_one_poll(self):
        sb = self.sb
        for n in range(10):
            self.sleeper(n)
        with mock.patch.object(sb.sys, 'platform', 'darwin' if LINUX else sys.platform), \
                mock.patch.object(sb, '_apple_stand_in', lambda exe: False), \
                mock.patch.object(sb, 'computer_use_on') as enabled, \
                mock.patch.object(sb, 'compact_or_none') as compact:
            for i in range(1, 11):
                enabled.return_value = bool(i % 2)
                compact.return_value = {'value': 100000 + i}
                result = sb.rpc({'verb': 'list'}, NOW + i, agents=[])
                self.assertEqual(result['compact'], compact.return_value)
                self.assertEqual(len(result['sessions']), 10)
                for row in result['sessions']:
                    self.assertEqual(bool(row['flags'].get('computer')), enabled.return_value)
                self.assertEqual((enabled.call_count, compact.call_count), (i, i))

    def test_three_warm_lists_with_ten_sleepers(self):
        # One nominal minute. Print counts only, never paths or arguments.
        sb = self.sb
        for n in range(10):
            self.sleeper(n)
        sb.rpc({'verb': 'list'}, NOW, agents=[])
        counts = dict(scandir=0, listdir=0, starts=0)
        thread = threading.current_thread()

        def count(key, call):
            def counted(*args, **kwargs):
                if threading.current_thread() is thread:
                    counts[key] += 1
                return call(*args, **kwargs)
            return counted

        with mock.patch.object(os, 'scandir', count('scandir', os.scandir)), \
                mock.patch.object(os, 'listdir', count('listdir', os.listdir)), \
                mock.patch.object(sb.subprocess, 'Popen', count('starts', sb.subprocess.Popen)), \
                mock.patch.object(sb, 'session_meta', wraps=sb.session_meta) as meta:
            for second in (20, 40, 60):
                result = sb.rpc({'verb': 'list'}, NOW + second, agents=[])
                self.assertEqual(len(result['sessions']), 10)
            meta.assert_not_called()
        if os.environ.get('SB_TRIES_HOME'):
            print('TRY_IDLE_MINUTE', counts)

    def test_roam_reads_settings_once_even_when_readable(self):
        with mock.patch.object(self.sb, 'agent_conf', side_effect=[{}, {'roam': False}, {'unread': True}]) as read:
            self.assertEqual([self.sb._reported_roam() for _ in range(3)], [True, False, None])
            self.assertEqual(read.call_count, 3)

    def test_ten_polls_with_nothing_new_start_and_write_nothing(self):
        self.transcript(SID_A, str(self.sub), NOW - 60)
        self.on(self.root / 'proj')
        sb = self.sb
        real_git = mock.patch.object(sb, '_apple_stand_in', lambda exe: False)  # Linux has no xcode-select to ask
        with mock.patch.object(sb.sys, 'platform', 'darwin' if LINUX else sys.platform), real_git:
            # (all tests in one process share the module, so a thread an earlier test left running comes through here too)
            earlier = set(threading.enumerate()) - {threading.current_thread()}
            sb.rpc({'verb': 'list'}, NOW, agents=[])
            self.git.clear()
            wrote, real, real_lock = [], sb._write_then_replace, sb.lock_take

            def write(p, *a, **k):
                if threading.current_thread() not in earlier:
                    wrote.append(p.name)
                return real(p, *a, **k)

            def lock(p, *a, **k):
                if threading.current_thread() in earlier:
                    return real_lock(p, *a, **k)
                wrote.append(p.name)
            with mock.patch.object(sb, '_write_then_replace', write), mock.patch.object(sb, 'lock_take', lock):
                elapsed = 0
                for i in range(10):
                    start = time.perf_counter_ns()
                    r = sb.rpc({'verb': 'list'}, NOW + i, agents=[])
                    elapsed += time.perf_counter_ns() - start
                    self.assertTrue(r['sessions'][0]['flags'].get('computer') or not LINUX)
                    self.assertEqual(sb.launch_queue(), 0)
        self.assertEqual((self.git, wrote), ([], []))
        if os.environ.get('SB_TRIES_HOME'):
            print('TRY_LIST_NS', elapsed)

    def test_an_earlier_tests_thread_does_not_count(self):
        stop, on = threading.Event(), threading.Event()

        def leftover():
            while not stop.is_set():
                self.sb._write_then_replace(self.tmp / 'theirs.json', b'{}')
                on.set()
        t = threading.Thread(target=leftover, daemon=True)
        t.start()
        try:
            self.assertTrue(on.wait(10))
            self.test_ten_polls_with_nothing_new_start_and_write_nothing()
        finally:  # before tearDown removes the folder it writes in
            stop.set()
            t.join(10)

    def test_a_claim_left_behind_is_still_answered(self):
        q = self.sb.paths_q()['queue']
        (q / 'aabbccddeeff.claimed').write_text('{}')
        self.sb.launch_queue()
        self.assertEqual(self.sb._jget(q / 'aabbccddeeff.result.json')['state'], 'error')
        self.assertEqual(list(q.glob('*.claimed')), [])


if __name__ == '__main__':
    unittest.main()
