"""Chats over ACP: the keeper process, its files and the verbs, against tests/fake_acp.py. Nothing here starts a real agent.
Most of it runs the keeper as people do, as a process of its own; `here` runs it on a thread, to change its times."""
import errno, json, os, signal, subprocess, sys, tempfile, threading, time, unittest
from pathlib import Path
from unittest import mock
if not (Path(__file__).resolve().parents[1] / 'agent' / 'sb.py').is_file():
    raise unittest.SkipTest('Helper source is missing')
from tests.helpers import fresh_sb, shut_dir, until
import tests.test_server  # noqa: F401 (finds the server)
from tests.test_rpc import RpcBase, NOW
import fleet

FAKE = str(Path(__file__).with_name('fake_acp.py'))


WIN = os.name == 'nt'
NAMED = unittest.skipIf(WIN, 'its programs get their names from links, and python.exe does not start by one. WinRuleTest and WinJobTest look at this rule')
NO_JOB = unittest.skipIf(WIN, 'a keeper on a thread has no job, so on Windows it cannot know what is left. WinJobTest looks at it')


class ChatBase(RpcBase):
    def setUp(self):
        super().setUp()
        self.fake = self.tmp / 'fake'
        self.fake.mkdir()
        exe = self.fake / ('agy.cmd' if WIN else 'agy')
        exe.write_text(f'@"{sys.executable}" "{FAKE}" %*\n' if WIN else f'#!/bin/sh\nexec "{sys.executable}" "{FAKE}" "$@"\n')
        exe.chmod(0o755)
        p = mock.patch.dict(os.environ, SB_AGY_EXE=str(exe), FAKE_ACP_DIR=str(self.fake), PYTHONDONTWRITEBYTECODE='1',
                            SB_USER_HOME=str(self.tmp / 'home'))  # (the rules in its .gemini are read)
        p.start()
        for k in ('SSH_CONNECTION', 'SSH_CLIENT'):  # the tests themselves may run over ssh
            os.environ.pop(k, None)
        self.addCleanup(p.stop)
        real = self.sb.option
        self.on = {'acp_chats'}
        self.sb.option = lambda key: key in self.on or real(key)
        self.agy_now, self.sb.agy_now = self.sb.agy_now, lambda: (None, False)  # whatever keyring this computer has
        self.sids, self.keepers = [], []
        self.addCleanup(self.end_all)

    def end_all(self):
        for sid in self.sids:
            if self.sb.acp_running(sid):
                self.sb._acp_post(sid, 'stop')
        for sid in self.sids:
            until(lambda: not self.sb.acp_running(sid), 'its keeper is gone', 30)
        for keeper in self.keepers:
            keeper.join(30)
            self.assertFalse(keeper.is_alive(), 'keeper thread did not finish')

    def here(self):
        """From now on keepers run on a thread of this process."""
        self.sb.ACP_TICK_S = 0.02

        def spawn(sid):
            t = threading.Thread(target=self.sb.acp_run_main, args=(sid,), daemon=True)
            self.keepers.append(t)
            if sid not in self.sids:  # (one the test didn't start by name must end too)
                self.sids.append(sid)
            t.start()
        self.sb.acp_spawn = spawn

    def rpc(self, verb, **kw):
        return self.sb.rpc(dict(kw, verb=verb), time.time(), agents=[])

    def ok(self, verb, **kw):
        r = self.rpc(verb, **kw)
        self.assertTrue(r['ok'], r)
        return r

    def start(self, prompt='hello', **kw):
        job = self.ok('start', agent='antigravity', folder='proj', prompt=prompt, **kw)['job']
        sid = self.ok('job', id=job)['sid']
        self.sids.append(sid)
        return sid

    def items(self, sid):
        r = self.rpc('transcript', sid=sid)
        return r['items'] if r.get('ok') else []

    def lines(self, sid):
        return [f"{i['k']}: {i.get('text') or i.get('what') or i.get('arg') or ''}" for i in self.items(sid)
                if not (i['k'] == 'note' and i.get('what') == 'turn')]

    def row(self, sid):
        return next((r for r in self.sb.acp_rows(time.time()) if r['sid'] == sid), None)

    def quiet(self, sid):
        try:
            until(lambda: self.row(sid)['status'] != 'busy', 'the answer is over', 30)
        except AssertionError as e:  # it happened once on Windows, and nothing said where it was
            raise AssertionError(f'{e}: {self.sb.acp_get(sid)}, waiting {self.sb._acp_mail(sid)}, a keeper has it: {self.sb.acp_running(sid)}, '
                                 f'threads {[t.name for t in threading.enumerate()]}, {self.lines(sid)}') from None

    def got(self, method):
        f = self.fake / 'got.txt'
        return [d for d in map(json.loads, f.read_text().splitlines()) if d.get('method') == method] if f.exists() else []


class RunTest(ChatBase):
    def test_only_confirmed_missing_mail_is_forgotten(self):
        k = object.__new__(self.sb.AcpKeeper)
        k.sid, k.taken = 'a' * 32, {'held', 'gone'}
        with mock.patch.object(os, 'listdir', side_effect=PermissionError()):
            k.forget_gone()
        self.assertEqual(k.taken, {'held', 'gone'})
        with mock.patch.object(os, 'listdir', return_value=['held']):
            k.forget_gone()
        self.assertEqual(k.taken, {'held'})

    def test_a_chat_starts_answers_and_goes_on(self):
        sid = self.start('hello', name='Mine')
        self.quiet(sid)
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello'])
        row = self.row(sid)
        self.assertEqual((row['title'], row['agent'], row['status'], row['cwd']), ('Mine', 'antigravity', 'idle', str(self.root / 'proj')))
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[2:], ['user: more', 'text: You wrote: more'])
        self.assertEqual(len(self.got('initialize')), 1, 'one program for one chat')
        r = self.ok('transcript', sid=sid)
        self.assertEqual((r['agent'], r['working']), ('antigravity', False))

    def test_text_is_found_in_all_of_it(self):
        sid = self.start('Where is the walrus?')
        self.quiet(sid)
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        r = self.ok('transcript', sid=sid, find='the WALRUS')
        self.assertEqual([(i['k'], i['text']) for i in r['items']], [('user', 'Where is the walrus?'), ('text', 'You wrote: Where is the walrus?')])
        self.assertFalse(r['more'])

    def test_after_the_keeper_is_gone_the_next_message_just_goes_on(self):
        sid = self.start('hello')
        self.quiet(sid)
        self.sb._acp_end([self.sb.acp_get(sid)['keeper']])  # the computer restarted, say
        until(lambda: not self.sb.acp_running(sid), 'it is gone')
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello'], 'nothing is said about it')
        self.ok('say', sid=sid, text='again')
        self.quiet(sid)
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello', 'user: again', 'text: You wrote: again'])
        self.assertEqual((len(self.got('session/new')), len(self.got('session/resume')), len(self.got('session/load'))), (1, 1, 0))

    def test_its_past_comes_back_from_the_agent_when_our_copy_is_gone(self):
        sid = self.start('hello')
        self.quiet(sid)
        self.ok('stop', sid=sid)
        self.sb._acp_file(sid, 'jsonl').unlink()
        self.assertEqual(self.lines(sid), [])
        self.ok('say', sid=sid, text='again')
        self.quiet(sid)
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello', 'user: again', 'text: You wrote: again'])

    def test_an_answer_cut_off_is_said_once_and_the_message_is_not_sent_again(self):
        sid = self.start('work')
        until(lambda: 'user: work' in self.lines(sid) and len(self.got('session/prompt')) == 1, 'it works')
        self.sb._acp_end([self.sb.acp_get(sid)['keeper']])
        until(lambda: not self.sb.acp_running(sid), 'it is gone')
        for _ in range(3):
            self.assertEqual(self.row(sid)['needs'], self.sb.ACP_CUT)
        self.assertEqual([x for x in self.lines(sid) if 'cut off' in x], [f'note: {self.sb.ACP_CUT}'])
        self.ok('say', sid=sid, text='hello')
        self.quiet(sid)
        self.assertEqual([d['params']['prompt'][0]['text'] for d in self.got('session/prompt')], ['work', 'hello'])

    def test_the_agent_dies_in_the_middle(self):
        sid = self.start('die')
        self.quiet(sid)
        self.assertEqual(self.row(sid)['needs'], self.sb.ACP_CUT)
        self.assertEqual(self.lines(sid), ['user: die', 'text: Half an ans', f'note: {self.sb.ACP_CUT}'])
        self.ok('say', sid=sid, text='hello')
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[-2:], ['user: hello', 'text: You wrote: hello'])

    def test_a_repeated_clock_keeps_the_order_of_three_submissions(self):
        sid = self.start('')
        stamp = time.time_ns()
        with mock.patch.object(time, 'time_ns', return_value=stamp):
            paths = [self.sb._acp_post(sid, 'say', text) for text in ('one', 'two', 'three')]
        self.assertEqual([int(p.name[:20]) for p in paths], [stamp, stamp + 1, stamp + 2])
        self.assertEqual([d['text'] for _, d in self.sb._acp_mail(sid)], ['one', 'two', 'three'])

    def test_damaged_mail_cannot_keep_a_chat_busy_or_hide_the_next_message(self):
        sid = self.start('')
        bad = self.sb._acp_post(sid, 'say', None)
        bad = bad.rename(bad.with_name('9' * 20 + '-aa.json'))
        other = bad.with_name('broken.json')
        other.write_text(json.dumps(dict(do='say', text='not a queue file')))
        self.sb._acp_post(sid, 'say', 'deep').write_text('[' * 2000 + ']' * 2000)
        self.assertFalse(self.sb.acp_busy(sid))
        self.assertEqual(self.row(sid)['status'], 'stopped')
        self.ok('say', sid=sid, text='hello')
        self.quiet(sid)
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello'])
        self.assertTrue(bad.exists() and other.exists())

    def test_say_keeps_indentation_and_literal_prefixes(self):
        sid = self.start('')
        texts = ['    first\n\n\tsecond', '/path', '!literal', '# title', '@name']
        for text in texts:
            self.ok('say', sid=sid, text=text + '\n')
        self.quiet(sid)
        prompts = self.got('session/prompt')
        self.assertEqual([p['params']['prompt'][0]['text'] for p in prompts], texts)
        self.assertEqual([row['text'] for row in self.items(sid) if row['k'] == 'user'], texts)

    def test_messages_from_two_devices_go_in_the_order_they_came_each_once(self):
        sid = self.start('hello')
        texts = [f'm{i}' for i in range(12)]
        for t in texts:  # some while it is only starting, some while it answers
            self.ok('say', sid=sid, text=t)
        until(lambda: f'text: You wrote: {texts[-1]}' in self.lines(sid), 'all are answered', 30)
        self.assertEqual([x[6:] for x in self.lines(sid) if x.startswith('user: ')], ['hello'] + texts)

    def test_many_at_the_same_moment_are_each_taken_once_by_one_keeper(self):
        sid = self.start('')
        self.assertFalse(self.sb.acp_running(sid), 'nothing runs before the first message')
        out = []
        ts = [threading.Thread(target=lambda i=i: out.append(self.rpc('say', sid=sid, text=f'm{i}'))) for i in range(8)]
        for t in ts: t.start()
        for t in ts: t.join(30)
        self.assertEqual([r['ok'] for r in out], [True] * 8)
        until(lambda: len([x for x in self.lines(sid) if x.startswith('text: ')]) == 8, 'all are answered', 40)
        self.assertEqual(sorted(x[6:] for x in self.lines(sid) if x.startswith('user: ')), [f'm{i}' for i in range(8)])
        self.assertEqual(len(self.got('initialize')), 1)

    def test_stopping_the_answer_leaves_the_chat(self):
        sid = self.start('work')
        until(lambda: any('Working' in x for x in self.lines(sid)), 'it works')
        self.assertTrue(self.ok('busy', sid=sid)['replying'])
        self.ok('interrupt', sid=sid)
        self.quiet(sid)
        self.assertIn('note: stopped', self.lines(sid))
        self.ok('say', sid=sid, text='hello')
        self.quiet(sid)
        self.assertEqual((self.lines(sid)[-1], len(self.got('initialize'))), ('text: You wrote: hello', 1))

    def test_dismiss_ends_the_program_and_hides_it(self):
        sid = self.start('work')
        until(lambda: any('Working' in x for x in self.lines(sid)), 'it works')
        pid = self.sb.acp_get(sid)['agent']
        self.ok('dismiss', sid=sid)
        self.assertFalse(self.sb.acp_running(sid))
        self.assertIsNone(self.row(sid))
        until(lambda: not self.runs(pid), 'the agent is gone')

    def runs(self, pid):
        if WIN:
            return self.sb._pid_alive(pid)
        r = subprocess.run(['ps', '-o', 'stat=', '-p', str(pid)], capture_output=True, text=True)
        return bool(r.stdout.strip()) and 'Z' not in r.stdout

    def hang(self, pid):
        if not WIN:
            return os.kill(pid, signal.SIGSTOP)
        import ctypes
        k32, nt = ctypes.WinDLL('kernel32'), ctypes.WinDLL('ntdll')
        k32.OpenProcess.restype = ctypes.c_void_p
        k32.CloseHandle.argtypes = nt.NtSuspendProcess.argtypes = (ctypes.c_void_p,)
        h = k32.OpenProcess(0x0800, False, pid)  # SUSPEND_RESUME
        self.assertTrue(h)
        self.assertEqual(nt.NtSuspendProcess(h), 0)
        k32.CloseHandle(h)

    def test_a_keeper_that_hangs_is_ended_and_no_other_program(self):
        sid = self.start('hello')
        self.quiet(sid)
        pid, at, name = self.sb.acp_get(sid)['keeper']
        other = subprocess.Popen([sys.executable, '-c', 'import time; print(1, flush=True); time.sleep(120)'], stdout=subprocess.PIPE)
        self.addCleanup(lambda: (other.kill(), other.wait()))
        with other.stdout:
            self.assertEqual(other.stdout.readline().strip(), b'1')
        self.sb._acp_end([[other.pid, at - 1000, name]])  # its number went to another program
        time.sleep(0.2)
        self.assertIsNone(other.poll())
        self.hang(pid)
        self.sb.ACP_STOP_S, self.sb.ACP_CLOSE_S, self.sb.ACP_TERM_S = 0, -6, 0.25  # suspended, cannot exit by itself
        self.ok('stop', sid=sid)
        self.assertFalse(self.sb.acp_running(sid))

    def test_a_command_it_left_with_a_session_of_its_own_is_ended_too(self):
        sid = self.start('start a server')
        self.quiet(sid)
        pid = int((self.fake / 'server').read_text())
        self.assertTrue(self.runs(pid))
        if WIN:
            from tests.helpers import require_window_list, require_wmi
            self.addCleanup(self.sb._win_started, pid, self.sb._win_started(pid))
            require_window_list()
            require_wmi(pid)
        self.ok('stop', sid=sid)
        until(lambda: not self.runs(pid), 'it is ended')

    def server(self, sid=None):
        """The numbers of what the stand-in started, ended with the test."""
        f = self.fake / 'server'
        pids = [int(x) for x in until(lambda: f.exists() and f.read_text(), 'it is there', 30).split()]
        f.unlink()

        def end():
            for p in pids:
                try:
                    os.kill(p, 9)
                except OSError:
                    pass
        self.addCleanup(end)
        return pids

    def told(self, sid):
        return [x for x in self.lines(sid) if 'Still running' in x]

    @NAMED
    def test_the_agents_own_commands_are_ended_with_the_chat(self):
        for text in ('run as make', 'run as make apart', 'run as deaf'):  # in its group, in a session of their own but under it, and one that won't go
            sid = self.start(text)
            self.quiet(sid)
            pids = self.server()
            self.assertEqual([self.runs(p) for p in pids], [True, True], text)
            self.ok('stop', sid=sid)
            self.assertFalse(self.runs(pids[0]), text)
            if not text.endswith('apart'):
                self.assertFalse(self.runs(pids[1]), text)
            else:
                until(lambda: not self.runs(pids[1]), text)
            self.assertEqual(self.told(sid), [], text)

    def test_a_server_that_went_its_own_way_stays_and_is_said_once(self):
        sid = self.start('leave a server')  # its shell is gone, so it may be anybody's by now
        self.quiet(sid)
        pid, = self.server()
        self.ok('stop', sid=sid)
        self.assertTrue(self.runs(pid))
        self.assertEqual(len(self.told(sid)), 1)
        self.assertIn(f'({pid})', self.told(sid)[0])
        self.ok('say', sid=sid, text='hello')
        self.quiet(sid)
        self.ok('stop', sid=sid)
        self.row(sid)
        self.assertEqual((len(self.told(sid)), self.runs(pid)), (1, True))

    @NO_JOB
    def test_it_stays_when_the_agent_dies_and_when_the_chat_goes_quiet(self):
        sid = self.start('leave a server and die')
        self.quiet(sid)
        until(lambda: not self.sb.acp_running(sid), 'its keeper is gone')
        first, = self.server()
        self.here()
        self.sb.ACP_IDLE_S = 0.5
        self.ok('say', sid=sid, text='leave a server')
        second, = self.server()
        until(lambda: len(self.told(sid)) == 2, 'it is said', 30)
        self.assertEqual((self.runs(first), self.runs(second)), (True, True))

    @unittest.skipIf(WIN, 'the job goes with a killed keeper, so on Windows nobody can say it')
    def test_after_a_killed_keeper_the_list_says_it(self):
        sid = self.start('leave a server')
        self.quiet(sid)
        pid, = self.server()
        rec = self.sb.acp_get(sid)
        self.sb._acp_end([rec['keeper']])
        until(lambda: self.row(sid) and self.told(sid), 'it is said', 30)
        self.assertEqual((self.runs(pid), self.runs(rec['agent']), len(self.told(sid))), (True, False, 1))

    @NAMED
    def test_tmux_and_claude_first_started_by_the_agent_stay_with_all_in_them(self):
        for name in ('tmux', 'claude'):  # (no roster names that one yet)
            sid = self.start(f'run as {name} apart')
            self.quiet(sid)
            pids = self.server()
            self.ok('stop', sid=sid)
            self.assertEqual([self.runs(p) for p in pids], [True, True], name)
            self.assertIn(f'{name} ({pids[0]})', self.told(sid)[0])

    @NAMED
    def test_without_ps_only_the_agent_is_ended_and_the_rest_is_named_later(self):
        self.here()
        sid = self.start('run as make')
        self.quiet(sid)
        pids, agent, real = self.server(), self.sb.acp_get(sid)['agent'], self.sb.claude_procs
        no = mock.Mock(side_effect=subprocess.TimeoutExpired('ps', 10))
        with mock.patch.object(self.sb, 'claude_procs', no):
            self.ok('stop', sid=sid)
        self.assertEqual([self.runs(p) for p in pids + [agent]], [True, True, False])
        self.assertIs(self.sb.claude_procs, real)
        self.row(sid)
        self.assertEqual([x for x in self.lines(sid) if "couldn't check these" in x and f'({pids[0]})' in x], self.lines(sid)[-1:])
        self.assertFalse(self.sb.acp_get(sid).get('unsure'))

    def test_a_keeper_that_hangs_is_ended_without_ps(self):
        sid = self.start('hello')
        self.quiet(sid)
        rec = self.sb.acp_get(sid)
        self.sb.ACP_STOP_S, self.sb.ACP_CLOSE_S, self.sb.ACP_TERM_S = 0, -6, 0.25
        with mock.patch.object(self.sb, 'claude_procs', side_effect=OSError('no ps')):
            self.sb._acp_end([[rec['keeper'][0], rec['keeper'][1] - 1000, 'x']])  # its number went to another program
            time.sleep(0.2)
            self.assertTrue(self.sb.acp_running(sid))
            self.hang(rec['keeper'][0])
            self.ok('stop', sid=sid)
        self.assertFalse(self.sb.acp_running(sid))
        until(lambda: not self.runs(rec['agent']), 'its guard ended the agent', 15)

    def test_a_number_that_went_to_another_program_ends_nothing(self):
        for at, lists in ((-1000, 'a list that fails once'), (None, 'a list that fails once'), (-1000, 'lists that work')):
            sid = self.start('')
            keeper = subprocess.Popen([sys.executable, '-c', 'import time; print(1, flush=True); time.sleep(60)'], stdout=subprocess.PIPE)
            self.addCleanup(lambda k=keeper: (k.kill(), k.wait()))
            with keeper.stdout:
                self.assertEqual(keeper.stdout.readline().strip(), b'1')
            code = ('import subprocess, sys, time; p = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"], stdout=subprocess.DEVNULL); '
                    'print(p.pid, flush=True); time.sleep(60)')
            other = subprocess.Popen([sys.executable, '-c', code], stdout=subprocess.PIPE)
            under = int(other.stdout.readline())
            other.stdout.close()
            self.addCleanup(lambda o=other, u=under: (self.runs(u) and os.kill(u, 9), o.kill(), o.wait()))
            mine = self.sb._win_started(keeper.pid) if WIN else time.time()
            self.sb.acp_set(sid, keeper=[keeper.pid, mine, self.sb._codex_ps()[keeper.pid]['name']], agent=other.pid, agent_at=at and time.time() + at)
            self.sb.ACP_STOP_S = self.sb.ACP_CLOSE_S = -20
            real, asked = self.sb.claude_procs, []

            def procs(*a, **kw):
                asked.append(1)
                if len(asked) == 1 and 'fails' in lists:
                    raise OSError('no list')
                return real(*a, **kw)
            with mock.patch.object(self.sb, 'claude_procs', procs), mock.patch.object(self.sb, 'acp_running', lambda sid: keeper.poll() is None), \
                    mock.patch.object(self.sb, 'acp_hold', lambda *a, **kw: None if keeper.poll() is None else open(self.sb._acp_file(sid, 'lock'), 'a+b')):
                self.assertTrue(self.sb.acp_stop(self.sb.acp_get(sid)))
            time.sleep(0.3)
            self.assertEqual((self.runs(under), other.poll()), (True, None), (at, lists))

    @unittest.skipIf(WIN, 'Windows always says it without ps')
    def test_when_a_program_began_is_known_without_ps(self):
        before = time.time()
        p = subprocess.Popen([sys.executable, '-c', 'import time; print(time.time(), flush=True); time.sleep(60)'], stdout=subprocess.PIPE)
        self.addCleanup(lambda: (p.kill(), p.wait()))
        with p.stdout:
            ready = float(p.stdout.readline())
        began = self.sb._acp_began(p.pid)
        self.assertGreater(began, before - 4)
        self.assertLess(began, ready + 4)
        self.assertIsNone(self.sb._acp_began(2 ** 22 + 5))

    @NAMED
    def test_claude_and_tmux_run_by_another_program_stay_too(self):
        for name in ('claude', 'tmux'):  # the system calls it python3, as it calls Claude Code from npm node
            sid = self.start(f'run as {name} script')
            self.quiet(sid)
            pids = self.server()
            self.ok('stop', sid=sid)
            self.assertEqual([self.runs(p) for p in pids], [True, True], name)
            (self.fake / name).unlink()

    def test_what_can_be_told_from_a_command_line(self):
        stays = self.sb._acp_stays
        for name, words in (('tmux: server', ['x']), ('node', ['node', '/usr/local/bin/claude']), ('/Python.app/Contents/MacOS/Python', ['/x/tmux', '-c']),
                            ('node', ['node', '/l/node_modules/@anthropic-ai/claude-code/cli.js']), ('sh', ['sh', '-e', '/x/codex']), ('make', None),
                            ('node', ['node', '--no-warnings', '--enable-source-maps', '--x', 'y', '/usr/local/bin/claude']), ('bun', ['bun', 'run', '--x', '/x/codex']),
                            ('node.exe', ['node.exe', '--a', '--b', '--c', 'C:\\npm\\node_modules\\@anthropic-ai\\claude-code\\cli.js']),
                            ('.claude-wrapped', []), ('sh', ['sh', '-c', 'cd /x && claude -p y'])):
            self.assertTrue(stays(name, words), (name, words))
        self.assertFalse(stays('node', ['node', 'server.js', '--port', '80', '/x/claude/server.log']))

    @NAMED
    def test_what_cannot_be_told_apart_stays(self):
        self.here()
        self.sb._cmdlines = lambda pids, loose=None: {}
        sid = self.start('run as make')
        self.quiet(sid)
        pids, agent = self.server(), self.sb.acp_get(sid)['agent']
        self.ok('stop', sid=sid)
        self.assertEqual([self.runs(p) for p in pids + [agent]], [True, True, False])

    @unittest.skipUnless(sys.platform == 'darwin', "reads macOS's list of apps")
    def test_a_mac_can_say_what_its_apps_are(self):
        apps = self.sb._mac_windows()
        out = subprocess.run(['/usr/bin/lsappinfo', 'list'], capture_output=True, text=True).stdout
        self.assertTrue(apps, [x.strip() for x in out.splitlines() if 'pid' in x][:5])
        self.assertNotIn(os.getpid(), apps)

    @unittest.skipIf(WIN, 'the rule of a Mac, which code for Windows never gets to')
    def test_a_mac_that_cannot_say_it_ends_only_the_agent(self):
        out = '1) "Finder" ASN:0x0-0x1:\n    pid = 41 type="Foreground" flavor=3\n2) "x" ASN:0x0-0x2:\n    pid = 42 type="BackgroundOnly" flavor=3\n'
        procs = {p: {'ppid': up, 'name': 'x', 'age': 1} for p, up in ((30, 1), (41, 30), (42, 30), (43, 41))}
        with mock.patch.object(self.sb.sys, 'platform', 'darwin'), mock.patch.object(self.sb, '_cmdlines', lambda p: {x: ['x'] for x in p}):
            for said, want in ((out, {41, 43}), ('', None)):
                with mock.patch.object(self.sb.subprocess, 'run', return_value=mock.Mock(stdout=said)), \
                        mock.patch.object(self.sb, 'protected_pids', return_value=set()):
                    self.assertEqual(self.sb._acp_spare(procs, 30, [41, 42, 43]), want)

    @NAMED
    def test_nothing_but_the_agent_is_ended_while_claudes_list_cannot_be_read(self):
        d = self.sb.claude_dir() / 'daemon'
        d.mkdir(parents=True)
        for text in (None, '{"supervisorPid": 1'):  # not there yet, and half written
            if text:
                (d / 'roster.json').write_text(text)
            sid = self.start('run as node apart')
            self.quiet(sid)
            pids, agent = self.server(), self.sb.acp_get(sid)['agent']
            self.ok('stop', sid=sid)
            self.assertEqual([self.runs(p) for p in pids + [agent]], [True, True, False])

    @NAMED
    def test_an_editor_the_agent_opened_stays_with_all_in_it(self):
        self.here()
        self.sb._acp_windowed = lambda p, q: os.path.basename(q['name']) == 'editor'  # (a Mac says the whole path)
        sid = self.start('run as editor')  # even in its own group
        self.quiet(sid)
        pids, agent = self.server(), self.sb.acp_get(sid)['agent']
        self.ok('stop', sid=sid)
        self.assertEqual([self.runs(p) for p in pids + [agent]], [True, True, False])
        self.assertIn(f'editor ({pids[0]})', self.told(sid)[0])

    @unittest.skipIf(WIN, 'Windows goes by the job, not by a mark. WinJobTest looks at it')
    def test_only_this_chats_mark_counts(self):
        mine = f'mine-{os.getpid()}'  # (another run of this test can be at it)
        ps = [subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'], env=dict(os.environ, **e))
              for e in ({self.sb.ACP_MARK: mine}, {}, {self.sb.ACP_MARK: mine + '2'}, {'NOTE': f'{self.sb.ACP_MARK}={mine}'})]
        for p in ps:
            self.addCleanup(lambda p=p: (p.kill(), p.wait()))
        until(lambda: [x[0] for x in self.sb._acp_marked(mine, self.sb._codex_ps())] == [ps[0].pid], 'only that one', 10)

    def test_where_the_keeper_was_started_from_says_nothing_about_what_is_under_it(self):
        line = ((10, 1, 'tmux'), (20, 10, 'python3'), (30, 20, 'agy'), (40, 30, 'node'), (50, 30, 'tmux'), (60, 50, 'node'))
        procs = {p: {'ppid': up, 'name': n, 'age': 1} for p, up, n in line}
        spare = self.sb._acp_spare(procs, 30)
        self.assertEqual({p for p in (40, 50, 60) if p in spare}, {50, 60})

    @unittest.skipUnless(sys.platform.startswith('linux'), 'reads /proc')
    def test_what_loads_x11_or_cannot_be_read_counts_as_a_window(self):
        self.assertFalse(self.sb._acp_windowed(os.getpid(), {}))
        with mock.patch.object(Path, 'read_text', return_value='7f00 r-xp 0 08:01 1 /usr/lib/x86_64-linux-gnu/libX11.so.6.4.0\n'):
            self.assertTrue(self.sb._acp_windowed(1, {}))
        with mock.patch.object(Path, 'read_text', side_effect=PermissionError(errno.EACCES, 'no')):
            self.assertTrue(self.sb._acp_windowed(1, {}))


class PlaceTest(ChatBase):
    """A chat goes on only where chats may run now, whatever was allowed when it started."""
    def away(self):
        real, self.sb.in_places = self.sb.in_places, lambda cwd: False
        self.addCleanup(setattr, self.sb, 'in_places', real)

    def test_a_message_and_a_resume_are_refused_and_nothing_starts(self):
        sid = self.start('')
        self.away()
        for verb, kw in (('say', {'text': 'x'}), ('resume', {'prompt': 'x'})):
            self.assertIn('outside the folders', self.rpc(verb, sid=sid, **kw)['error'])
        self.assertEqual((self.sb._acp_mail(sid), self.got('initialize')), ([], []))

    def test_a_folder_not_known_right_now_refuses_too(self):
        sid = self.start('')
        with mock.patch.object(self.sb, 'machine_root', side_effect=ValueError('not known right now')):
            self.assertIn('not known', self.rpc('say', sid=sid, text='x')['error'])
        self.assertEqual(self.sb._acp_mail(sid), [])

    def test_a_folder_that_is_gone_is_said(self):
        sid = self.start('')
        (self.root / 'proj').rename(self.root / 'other')
        self.assertIn("isn't there anymore", self.rpc('say', sid=sid, text='x')['error'])

    def test_the_keeper_looks_when_it_starts(self):
        self.here()
        sid = self.start('')
        self.away()
        self.sb._acp_post(sid, 'say', 'x')
        self.sb.acp_run_main(sid)
        self.assertEqual(self.lines(sid), [f'note: {self.sb.ACP_AWAY}', 'note: Not sent: x'])
        self.assertEqual(self.got('initialize'), [])

    def test_the_keeper_looks_at_every_message(self):
        self.here()
        sid = self.start('hello')
        self.quiet(sid)
        self.away()
        self.sb._acp_post(sid, 'say', 'more')
        until(lambda: not self.sb._acp_mail(sid), 'it is taken')
        until(lambda: self.lines(sid)[-1] == f'note: {self.sb.ACP_AWAY} Not sent: more', 'it is said')
        self.assertEqual(len(self.got('session/prompt')), 1)


class OddTest(ChatBase):
    def strict(self, v):
        """What the link program's JSON reader takes: no half pairs, no number out of range."""
        self.assertTrue(self.sb._sendable(v), v)
        json.dumps(v, ensure_ascii=False, allow_nan=False).encode('utf-8')

    def test_whatever_the_agent_sends_can_be_read(self):
        sid = self.start('odd')
        self.quiet(sid)
        row, items = self.row(sid), self.items(sid)
        self.strict(row)
        self.strict(items)
        self.assertEqual((row['title'], row['ctx'], row['limit']), ('A ? title', None, None))
        self.assertIn('text: Here ? it is', self.lines(sid))
        self.strict(self.sb.acp_get(sid))

    def test_one_bad_row_never_takes_the_others_along(self):
        good, bad = self.start(''), self.start('')
        for v in ('\ud800', 10 ** 400, float('nan')):
            self.assertEqual(self.sb._only_sendable([{'sid': good}, {'sid': bad, 'x': [{'y': v}]}]), [{'sid': good}])
        self.sb.locked_update(self.sb._acp_file(bad, 'json'), lambda d: {k: v for k, v in d.items() if k != 'cwd'})
        r = self.ok('list')
        self.assertEqual([x['sid'] for x in r['sessions'] if x['agent'] == 'antigravity'], [good])
        real = self.sb.list_sessions
        with mock.patch.object(self.sb, 'list_sessions', lambda *a, **kw: real(*a, **kw) + [{'sid': 'x', 'title': '\ud800', 'agent': 'claude'}]):
            r = self.ok('list')
        self.strict(r['sessions'])
        self.assertIn(good, [x['sid'] for x in r['sessions']])

    def test_an_odd_question_is_still_told_no(self):
        sid = self.start('ask oddly')
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[1:], [f'note: {self.sb.ACP_TOLD_NO}', 'text: You said o-reject_once'])


class HandTest(ChatBase):
    """Who holds the chat's lock when, and what is left when a keeper is killed."""
    def test_a_message_that_comes_while_a_list_tidies_up_is_sent(self):
        self.here()
        sid = self.start('')
        self.sb.acp_set(sid, status='busy', on='gone')
        real, said = self.sb._acp_settle, []

        def settle(*a, **kw):
            real(*a, **kw)
            if not said:  # the list has the lock now
                said.append(self.rpc('say', sid=sid, text='hello')['ok'])
                self.assertEqual(self.keepers, [])
        self.sb._acp_settle = settle
        self.sb.acp_rows(time.time())
        until(lambda: 'text: You wrote: hello' in self.lines(sid), 'it is answered', 30)
        self.assertEqual(said, [True])

    def test_a_message_that_comes_as_the_keeper_leaves_is_sent(self):
        self.here()
        self.sb.ACP_IDLE_S = 0.3
        real, said = self.sb.AcpKeeper.run, []

        def run(k):
            real(k)
            if not said:  # it has looked for the last time and still has the lock
                said.append(self.rpc('say', sid=sid, text='more')['ok'])
        self.sb.AcpKeeper.run = run
        sid = self.start('hello')
        until(lambda: 'text: You wrote: more' in self.lines(sid), 'it is answered', 30)
        self.assertEqual(len(self.keepers), 1)

    def killed(self, at):
        """A chat whose keeper was killed as it sent its first message, right at a step: what it left on disk."""
        self.sb.acp_spawn = lambda sid: None
        sid = self.start('hello')
        k = self.sb.AcpKeeper(sid, None)
        with mock.patch.object(k, at, side_effect=KeyboardInterrupt), self.assertRaises(KeyboardInterrupt):
            k.send(*[(p, d['text']) for p, d in self.sb._acp_mail(sid)][0])
        return sid

    def test_sender_retraction_names_the_unsent_words(self):
        sid = self.start('')
        keeper = self.sb.AcpKeeper(sid)
        p = self.sb._acp_post(sid, 'say', 'first')
        p.unlink()
        with mock.patch.object(keeper, 'go') as go:
            keeper.send(p, 'first')
            go.assert_not_called()
        self.assertEqual(self.lines(sid)[-1], 'note: Not sent: first')

    def test_photo_only_missing_at_delivery_returns_path_and_next_message_can_go(self):
        sid = self.start('')
        keeper = self.sb.AcpKeeper(sid)
        text = '"' + str(self.sb.uploads_root() / 'gone.png') + '"'
        with mock.patch.object(keeper, 'go') as go:
            keeper.send(self.sb._acp_post(sid, 'say', text), text)
            go.assert_not_called()
            self.assertTrue(self.lines(sid)[-1].endswith('Not sent: ' + text))
            keeper.send(self.sb._acp_post(sid, 'say', 'next'), 'next')
            go.assert_called_once_with(keeper.turn, 'next', None)
        self.assertEqual(self.sb._acp_mail(sid), [])

    def test_killed_before_it_took_the_message_it_is_shown_once_and_sent(self):
        sid = self.killed('take')
        self.assertEqual(self.lines(sid), ['user: hello'])
        self.here()
        self.row(sid)
        until(lambda: 'text: You wrote: hello' in self.lines(sid), 'it is answered', 30)
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello'])

    def test_killed_right_after_it_took_the_message_nobody_says_it_arrived(self):
        sid = self.killed('go')
        self.assertNotEqual(self.row(sid)['status'], 'busy')
        self.assertEqual(self.lines(sid), ['user: hello', f'note: {self.sb.ACP_MAYBE}'])

    def test_a_message_whose_file_would_not_go_is_not_sent_twice(self):
        self.here()
        real = self.sb._acp_take
        with mock.patch.object(self.sb, '_acp_take', lambda p: None):
            sid = self.start('hello')
            until(lambda: 'text: You wrote: hello' in self.lines(sid), 'it is answered', 30)
            self.sb._acp_end([])
            until(lambda: (self.sb.acp_get(sid) or {}).get('status') == 'idle', 'it is over', 30)
        for p, _ in self.sb._acp_mail(sid, 'say'):
            self.assertEqual(p.name, self.sb.acp_get(sid)['sent'])
        self.sb._acp_post(sid, 'stop')
        self.keepers[0].join(30)
        self.sb.acp_run_main(sid)
        self.assertEqual(len(self.got('session/prompt')), 1)
        self.assertIs(self.sb._acp_take, real)


WINDOW = """
import ctypes, subprocess, sys, time
user = ctypes.WinDLL('user32', use_last_error=True)
user.CreateWindowExW.restype = ctypes.c_void_p
user.IsWindowVisible.argtypes = (ctypes.c_void_p,)
ctypes.set_last_error(0)
window = user.CreateWindowExW(0, "STATIC", "x", 0x10CF0000, 0, 0, 200, 100, None, None, None, None)
if not window:
    if ctypes.get_last_error() == 5:
        sys.exit(73)
    raise ctypes.WinError(ctypes.get_last_error())
if not user.IsWindowVisible(window):
    raise RuntimeError("the fixture window is hidden")
"""
KEEPER = """
import importlib.util, json, os, subprocess, sys
spec = importlib.util.spec_from_file_location("sb", sys.argv[1])
sb = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sb)
assert sb._win_note_all()
agent = subprocess.Popen([sys.executable, "-c", *sys.argv[2:]], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         creationflags=0x08000000)
pid = int(agent.stdout.readline())
if pid <= 0:
    agent.wait(timeout=5)
    sys.exit(73 if pid == -73 else 1)
at = sb._win_started(pid)
def show(when):
    procs, windows, job = sb._codex_ps(), sb._win_windows(), sb._win_in_job()
    ends, look, up = [x[0] for x in sb._acp_under(agent.pid)], {pid} | job, os.getpid()
    while up in procs and up not in look:  # and all above it
        look.add(up)
        up = procs[up]["ppid"]
    for x in sorted(look & procs.keys()):
        who = {os.getpid(): "the keeper", agent.pid: "the agent", pid: "its program"}.get(x, "-")
        print(when, who, x, procs[x]["name"], "| parent", procs[x]["ppid"], "| in the job:", x in job, "| windows:", windows.get(x),
              "| to be ended:", x in ends, file=sys.stderr)
show("before:")
def no(*a):
    raise OSError("cannot be listed")
without = os.environ["WITHOUT"]
real = getattr(sb, without, None)
if without:
    setattr(sb, without, no)
sb._acp_end_own(agent)
if without:
    setattr(sb, without, real)
show("after:")
print(json.dumps([pid, at, agent.poll() is not None, sb._pid_alive(pid), [x[0] for x in sb._acp_marked("", sb._codex_ps())]]), flush=True)
sys.stderr.flush()
os._exit(0)
"""
QUIET = 'stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL, creationflags=0x08000000'
# An agent that starts the program its argument says, waits for its first line, and says its number
AGENT = ('import subprocess, sys, time; p = subprocess.Popen([sys.executable, "-c", sys.argv[1]], stdout=subprocess.PIPE, ' + QUIET + '); '
         'ready = p.stdout.readline(); print(p.pid if ready else -p.wait(), flush=True); time.sleep(60 if ready else 0)')
# One whose shell started a server and is gone
SHELL = ('import subprocess, sys; p = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"], stdout=subprocess.DEVNULL, ' + QUIET + '); '
         'print(p.pid)')
AGENT_SHELL = ('import subprocess, sys, time; print(subprocess.run([sys.executable, "-c", sys.argv[1]], stdout=subprocess.PIPE, text=True, ' + QUIET +
               ').stdout, flush=True, end=""); time.sleep(60)')
# One whose program runs in the same console, as those started by a shell do
AGENT_ONE_CONSOLE = AGENT.replace(', creationflags=0x08000000', '').replace('sys.argv[1]]', '*sys.argv[1:]]')
SLEEP = 'print(1, flush=True); import time; time.sleep(60)'


@unittest.skipUnless(os.name == 'nt', 'looks at real processes of Windows')
class WinJobTest(unittest.TestCase):
    def keeper(self, *agent, above=(), without=''):
        """A stand-in for a keeper: it starts an agent, ends it, and is gone at once. (the agent is over, its program still ran, it was
        named as still running)"""
        from tests.helpers import require_job
        require_job()
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.sb = fresh_sb(tmp.name)
        r = subprocess.run([*above, sys.executable, '-c', KEEPER, self.sb.__file__, *agent], capture_output=True, text=True, timeout=60,
                           env=dict(os.environ, WITHOUT=without))
        print(f'\n{self._testMethodName}\n{r.stderr}', file=sys.stderr)  # also when it passes: computers differ in this
        if r.returncode == 73 and (above or agent[1].startswith(WINDOW)):
            self.skipTest('Windows denied creation of the fixture window.')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.pid, at, over, ran, named = json.loads(r.stdout)
        self.addCleanup(self.sb._win_started, self.pid, at)
        return over, ran, self.pid in named

    def check_ended(self, above=()):
        from tests.helpers import require_window_list, require_wmi
        require_window_list()
        over, ran, named = self.keeper(AGENT, SLEEP, above=above)
        self.assertTrue(over)
        self.assertEqual(ran, named)
        if ran:
            require_wmi(self.pid)
        self.assertFalse(ran)

    def test_what_hangs_under_the_agent_ends_with_it(self):
        self.check_ended()

    def test_without_a_list_only_the_agent_is_ended_and_the_rest_is_named(self):
        for what in ('_win_windows', 'claude_procs'):
            self.assertEqual(self.keeper(AGENT, SLEEP, without=what), (True, True, True), what)

    def test_claude_code_run_by_another_program_stays_with_what_it_runs_in(self):
        self.assertEqual(self.keeper(AGENT_ONE_CONSOLE, SLEEP, '--a', '--b', '--c', r'C:\x\claude'), (True, True, True))
        time.sleep(1)
        self.assertTrue(self.sb._pid_alive(self.pid), 'also once the keeper is gone')

    def test_a_window_above_the_keeper_changes_nothing(self):
        above = (sys.executable, '-c', WINDOW + 'sys.exit(subprocess.run(sys.argv[1:]).returncode)')
        self.check_ended(above)

    def test_a_program_with_a_window_stays(self):
        self.assertEqual(self.keeper(AGENT, WINDOW + SLEEP), (True, True, True))
        time.sleep(1)
        self.assertTrue(self.sb._pid_alive(self.pid), 'also once the keeper is gone')

    def test_a_server_whose_shell_is_gone_stays(self):
        self.assertEqual(self.keeper(AGENT_SHELL, SHELL), (True, True, True))
        time.sleep(1)
        self.assertTrue(self.sb._pid_alive(self.pid), 'also once the keeper is gone')


class WinRuleTest(ChatBase):
    """The rule on Windows with a made-up list of processes, so that it is looked at on every computer."""
    def setUp(self):
        super().setUp()
        sb, me = self.sb, os.getpid()
        self.procs = {n: {'ppid': up, 'name': name, 'age': 0} for n, up, name in (
            (me, 5, 'python.exe'), (10, me, 'agy.exe'), (11, 10, 'cmd.exe'), (12, 11, 'node.exe'), (20, 10, 'claude.exe'), (21, 20, 'cmd.exe'),
            (30, 98, 'node.exe'),  # started in 20 by a shell that is gone
            (13, 10, 'cmd.exe'), (31, 13, 'node.exe'),  # 13 is over and still in the list
            (40, 11, 'word.exe'))}  # 11 was the number of its parent, long before cmd.exe had it
        self.at = {me: 100, 10: 110, 11: 111, 12: 112, 20: 113, 21: 114, 30: 115, 31: 116, 40: 50}
        for k, v in (('IS_WIN', True), ('agy_version', lambda *a, **k: '1.6.4'), ('_codex_ps', lambda: self.procs), ('_win_started', lambda p, end=None: self.at.get(p)),
                     ('_cmdlines', lambda pids: {p: ['node.exe', 'server.js'] for p in pids}), ('_pid_alive', lambda p: p in self.at), ('_win_windows', dict), ('_win_job', 1), ('_win_in_job', lambda: {10, 11, 12, 13, 20, 21, 30, 31} & self.procs.keys())):
            p = mock.patch.object(sb, k, v)
            p.start()
            self.addCleanup(p.stop)

    def after(self):
        """What is ended, and what is named once that is gone."""
        ends = [x[0] for x in self.sb._acp_under(10)]
        for p in ends + [10]:
            self.procs.pop(p)
        return ends, [x[0] for x in self.sb._acp_marked('x', self.procs)]

    def test_what_went_its_own_way_is_named_and_not_ended(self):
        self.assertEqual(self.after(), ([11, 12], [20, 30, 31]))

    def test_also_when_what_it_was_started_in_is_closed(self):
        del self.procs[20], self.procs[21]
        self.assertEqual(self.after(), ([11, 12], [30, 31]))

    def test_what_runs_claude_code_stays_and_what_it_runs_in(self):
        self.procs[14] = {'ppid': 10, 'name': 'conhost.exe', 'age': 0}
        self.at[14] = 111
        for words in ({12: ['node.exe', '--a', '--b', '--c', r'C:\npm\claude']}, {}, {12: []}):  # it is Claude Code, or nobody can say
            with mock.patch.object(self.sb, '_cmdlines', lambda pids: {p: words[p] for p in pids if p in words}):
                self.assertEqual([x[0] for x in self.sb._acp_under(10)], [11], words)
        self.assertEqual(self.after(), ([11, 12], [20, 30, 31]))

    def test_a_window_keeps_what_is_under_it_and_only_that(self):
        with mock.patch.object(self.sb, '_win_windows', lambda: {5: ['x'], os.getpid(): ['x'], 12: ['x']}):
            self.assertEqual(self.after(), ([11], [12, 20, 30, 31]))

    def test_without_a_list_only_the_agent_is_ended_and_the_rest_is_named(self):
        no = mock.Mock(side_effect=OSError('the windows cannot be listed'))
        for what in ('_win_windows', '_codex_ps'):
            sid = self.start('')
            p = mock.Mock(pid=10)
            with mock.patch.object(self.sb, what, no if what == '_win_windows' else lambda: None):
                self.sb._acp_end_own(p)
            p.kill.assert_called_once_with()
            items = self.sb.AcpItems(self.sb._acp_file(sid, 'jsonl'))
            self.assertTrue(self.sb._acp_still(sid, items, {'keeper': [os.getpid(), 1, 'x']}))
            self.assertIn("couldn't check these", items.last()['text'])
            self.assertIn('node.exe (30)', items.last()['text'])
            self.assertFalse(self.sb._acp_unsure)

    def test_a_keeper_that_hangs_is_ended_with_its_agent_without_a_list(self):
        sid, ended = self.start(''), []
        self.sb.acp_set(sid, keeper=[os.getpid(), 100, 'python.exe'], agent=10, agent_at=110)
        self.sb.ACP_STOP_S = self.sb.ACP_CLOSE_S = -20
        with mock.patch.object(self.sb, '_win_windows', side_effect=OSError('no')), \
                mock.patch.object(self.sb, '_win_started', lambda p, end=None: ended.append((p, end)) if end else self.at.get(p)), \
                mock.patch.object(self.sb, '_acp_release', lambda f: f and f.close()), \
                mock.patch.object(self.sb, 'acp_running', lambda sid: not ended), \
                mock.patch.object(self.sb, 'acp_hold', lambda *a, **kw: open(self.sb._acp_file(sid, 'lock'), 'a+b') if ended else None):
            self.assertTrue(self.sb.acp_stop(self.sb.acp_get(sid)))
        self.assertEqual(set(ended), {(os.getpid(), 100), (10, 110)})

    def test_a_job_that_cannot_be_read_is_said(self):
        sid = self.start('')
        items = self.sb.AcpItems(self.sb._acp_file(sid, 'jsonl'))
        with mock.patch.object(self.sb, '_win_in_job', lambda: None):
            self.assertTrue(self.sb._acp_still(sid, items, {'keeper': [os.getpid(), 1, 'x']}))
        self.assertIn("couldn't check whether", items.last()['text'])


class SayTest(ChatBase):
    def test_off_until_the_server_turns_it_on(self):
        self.on.clear()
        r = self.rpc('start', agent='antigravity', folder='proj', prompt='x')
        self.assertIn('turned off', r['error'])
        self.assertFalse((self.sb.paths()['state'] / 'acp').exists())
        self.assertEqual(self.sb.acp_rows(NOW), [])

    def test_questions_are_told_no_and_never_yes(self):
        sid = self.start('ask')
        self.quiet(sid)
        lines = self.lines(sid)
        self.assertIn('text: You said o-reject_once', lines)
        self.assertIn(f'note: {self.sb.ACP_TOLD_NO}', lines)

    def test_not_signed_in_is_said_and_a_later_message_goes_in(self):
        sid = self.start('sign in')
        self.quiet(sid)
        self.assertEqual(self.lines(sid), ['user: sign in', f'note: {self.sb.ACP_SIGN_IN}'])
        self.assertEqual(self.row(sid)['turn_error'], 'Sign in again.')
        self.ok('say', sid=sid, text='hello')
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: hello')
        self.assertNotIn('turn_error', self.row(sid))

    def test_an_error_never_shows_the_agents_own_words(self):
        e = self.sb.AcpError({'code': -32603, 'message': 'open https://example.com/?code=SECRET'})
        self.assertEqual(self.sb._acp_why(e), 'Antigravity answered with an error (-32603).')

    def test_a_message_nobody_took_is_marked_and_never_sent(self):
        self.sb.acp_spawn = lambda sid: None  # the computer went off right then
        sid = self.start('hello')
        self.assertEqual(self.row(sid)['status'], 'busy')
        p, _ = self.sb._acp_mail(sid)[0]
        p.rename(p.with_name(f'{time.time_ns() - 100 * 10**9:020d}-aa.json'))
        self.assertNotEqual(self.row(sid)['status'], 'busy')
        self.assertEqual((self.lines(sid), self.sb._acp_mail(sid)), (['note: Not sent: hello'], []))

    def test_a_full_disk_refuses_the_message_and_takes_nothing(self):
        sid = self.start('')
        with mock.patch.object(self.sb, '_jput', side_effect=OSError(errno.ENOSPC, 'No space left on device')):
            r = self.rpc('say', sid=sid, text='x')
        self.assertFalse(r['ok'])
        self.assertIn('nothing was sent. Its disk is full', r['error'])
        self.assertEqual((self.sb._acp_mail(sid), self.sb.acp_running(sid)), ([], False))

    def test_what_cannot_be_asked_is_refused(self):
        sid = self.start('')
        for kw in ({'text': ' '}, {'text': 'x' * 20_001}, {'text': 3}):
            self.assertFalse(self.rpc('say', sid=sid, **kw)['ok'])
        for verb in ('fresh', 'handoff', 'compact', 'summary'):
            self.assertFalse(self.rpc(verb, sid=sid)['ok'], verb)
        self.assertEqual(self.ok('rename', sid=sid, name='Other')['name'], 'Other')
        self.assertEqual(self.row(sid)['title'], 'Other')
        self.assertFalse(self.rpc('stop', sid=sid, if_idle=True)['ok'])

    def test_missing_start_result_uses_the_saved_job(self):
        jid = self.start_id('0123456789ab')
        sid = self.ok('job', id=jid)['sid']
        self.sids.append(sid)
        (self.sb.paths_q()['queue'] / (jid + '.result.json')).unlink()
        self.assertEqual(self.ok('job', id=jid)['sid'], sid)

    def test_the_same_start_twice_is_one_chat(self):
        for _ in range(2):
            self.sids.append(self.ok('job', id=self.start_id('0123456789ab'))['sid'])
        self.assertEqual((len(set(self.sids)), len(self.sb.acp_rows(time.time()))), (1, 1))

    def start_id(self, jid):
        return self.ok('start', agent='antigravity', folder='proj', job=jid)['job']


class CardTest(ChatBase):
    """Questions as answer cards. The setting for them is one no server sends yet."""
    def setUp(self):
        super().setUp()
        self.on.add('acp_cards')
        self.sb.SB_HOME.mkdir(parents=True, exist_ok=True)
        (self.sb.SB_HOME / 'answer.on').touch()
        self.here()

    def card(self, sid, but=None):
        got = lambda: [a for a in self.ok('asks', sid=sid)['asks'] if a['id'] != but]  # noqa: E731
        return until(lambda: (got() or [None])[0], 'it asks', 20)

    def ask(self, **d):
        sid = self.start('ask with ' + json.dumps(d))
        return sid, self.card(sid)

    def said(self, sid):
        self.quiet_card(sid)
        return next((x[15:] for x in self.lines(sid) if x.startswith('text: You said')), None)

    def quiet_card(self, sid):
        until(lambda: self.row(sid)['status'] not in ('busy', 'waiting'), 'the answer is over', 30)

    def answer(self, sid, card, choice, **kw):
        return self.rpc('answer', sid=sid, id=card['id'], choice=choice, **kw)

    def files(self, card):
        d = self.sb._gate_dir()
        return sorted(f.name.replace(card['id'], 'Q').replace(card['sid'], 'S') for f in d.iterdir() if card['id'] in f.name)

    def test_yes(self):
        sid = self.start('ask')
        card = self.card(sid)
        self.assertEqual((card['agent'], card['kind'], card['title'], card['line'], card['choices']),
                         ('antigravity', 'permission', 'Run a command', 'make', ['allow', 'deny']))
        self.assertEqual({d['name']: d['value'] for d in card['detail']},
                         {'command': 'make', 'folder': str(self.root / 'proj'), "in Antigravity's words": 'Run a command',
                          "yes, in Antigravity's words": 'allow once'})
        self.assertFalse({'pid', 'digest'} & set(card))
        row = self.row(sid)
        self.assertEqual((row['status'], row['needs'], row['asks'][0]['id'], row['asks'][0]['choices']),
                         ('waiting', 'Run a command: make', card['id'], ['deny']), 'a yes takes the whole card')
        r = self.answer(sid, card, 'allow', by={'app': 'iPhone', 'device': 'Phone'})
        self.assertTrue(r['ok'], r)
        self.assertEqual(self.said(sid), 'o-allow_once')
        r = self.ok('asks', sid=sid)
        self.assertEqual((r['asks'], r['past'][0]['choice'], r['past'][0]['by']['device']), ([], 'allow', 'Phone'))

    def test_no(self):
        sid = self.start('ask')
        card = self.card(sid)
        self.assertIn("can't take a message", self.answer(sid, card, 'deny', message='x')['error'])
        self.assertTrue(self.answer(sid, card, 'deny')['ok'])
        self.assertEqual(self.said(sid), 'o-reject_once')
        self.assertIn(f'note: {self.sb.ACP_SAID_NO}', self.lines(sid))
        self.quiet(sid)
        rows = [json.loads(x) for x in (self.sb.paths()['state'] / 'acp' / f'{sid}.jsonl').read_text().splitlines()]
        tools, results = ([r for r in rows if r['k'] == k] for k in ('tool', 'result'))
        self.assertEqual(([t['cmd'] for t in tools], [(r['id'], r['err']) for r in results]), (['make'], [(tools[0]['id'], True)]), 'one command, with its result')

    def test_two_devices_one_answer(self):
        sid = self.start('ask')
        card, out = self.card(sid), {}
        ts = [threading.Thread(target=lambda c=c, n=n: out.__setitem__(n, self.answer(sid, card, c, by={'device': n})))
              for c, n in (('allow', 'Phone'), ('deny', 'Laptop'))]
        for t in ts: t.start()
        for t in ts: t.join(30)
        won = [n for n, r in out.items() if r['ok']]
        self.assertEqual(len(won), 1, out)
        lost = next(r for r in out.values() if not r['ok'])
        self.assertIn(f'already answered from {won[0]}', lost['error'])
        self.assertEqual(self.said(sid), {'Phone': 'o-allow_once', 'Laptop': 'o-reject_once'}[won[0]])
        self.assertTrue(self.answer(sid, card, {'Phone': 'allow', 'Laptop': 'deny'}[won[0]])['already'])

    def test_a_question_that_changes_is_another_question(self):
        call = {'toolCallId': 'c', 'title': 'Run it', 'kind': 'execute', 'rawInput': {'command': 'make'}}
        sid, card = self.ask(call=call, then={'toolCallId': 'c', 'rawInput': {'command': 'make install'}})
        if card['line'] == 'make':
            first, card = card, self.card(sid, but=card['id'])
            self.assertIn("isn't open anymore", self.answer(sid, first, 'allow')['error'])
        self.assertEqual(card['line'], 'make install')
        self.assertTrue(self.answer(sid, card, 'allow')['ok'])
        self.assertEqual(self.said(sid), 'o-allow_once')

    def test_what_the_agent_calls_its_yes_is_on_the_card(self):
        call = {'toolCallId': 'c', 'title': 'x', 'kind': 'execute', 'rawInput': {'command': 'ls', "Yes, in Antigravity's words": 'Just once'}}
        card = lambda name: self.sb.acp_card(call, [{'id': 'y', 'name': name, 'kind': 'allow_once'}, {'id': 'n', 'name': 'No', 'kind': 'reject_once'}], '/w')  # noqa: E731
        got = card("Allow and don't ask again")
        self.assertEqual(([d['value'] for d in got['detail'] if d['name'] == "yes, in Antigravity's words"], got['choices']),
                         (["Allow and don't ask again"], ['allow', 'deny']))
        self.assertEqual(card('x' * 200)['choices'], ['allow', 'deny'])
        for name, word in (('   ', 'short name'), ('\n', 'short name'), ('Allow once\nfolder: /safe', 'short name'), ('Allow\tonce', 'short name'),
                           ('Allow\r\nall', 'short name'), ('Allow' + ' ' * 400 + 'all', 'short name'), ('x' * 201, 'short name'), ('x' * 20_001, 'too long'), ('Allow\x1b[8m all', "don't show"), ('Allow\u202e', "don't show")):
            got = card(name)
            self.assertEqual(got['choices'], ['deny'])
            self.assertIn(word, got['note'])

    def test_the_same_id_twice_stops_the_answer(self):
        call = {'toolCallId': 'c', 'title': 'Run it', 'kind': 'execute', 'rawInput': {'command': 'make'}}
        sid = self.start('ask with ' + json.dumps({'call': call, 'again': dict(call, rawInput={'command': 'rm x'})}))
        self.quiet_card(sid)
        lines = self.lines(sid)
        self.assertEqual((self.said_now(sid), lines.count(f'note: {self.sb.ACP_TWICE}'), 'note: stopped' in lines), (None, 1, True))
        self.refused(sid, 'no')
        self.assertEqual(self.ok('asks', sid=sid)['asks'], [])
        self.ok('say', sid=sid, text='hello')
        until(lambda: self.lines(sid)[-1] == 'text: You wrote: hello', 'it goes on', 30)

    def test_a_change_nobody_can_read_is_a_no(self):
        call = {'toolCallId': 'c', 'title': 'Run it', 'kind': 'execute', 'rawInput': {'command': 'make'}}
        for raw in ('{"method": "session/update", "params": "\xff"}', 'warning{"method": "session/update"}',
                    '[{"method": "session/update", "params": {}}]'):
            sid = self.start('ask with ' + json.dumps({'call': call, 'raw': raw}))
            self.assertEqual(self.said(sid), 'o-reject_once', raw)
            self.assertIn(f'note: {self.sb.ACP_NO_AGAIN}', self.lines(sid))
            self.refused(sid, 'no')
        sid, card = self.ask(call=call, raw='a stray line')
        time.sleep(0.5)
        self.assertTrue(self.answer(sid, card, 'allow')['ok'])
        self.assertEqual(self.said(sid), 'o-allow_once')

    def test_a_later_question_does_not_lean_on_what_changed_unread(self):
        k = self.sb.AcpKeeper(self.start(''), None)
        k.session, k.c = 's', mock.Mock(asks={'1': 1}, answer=lambda key, o: True)
        k.on_update('s', {'sessionUpdate': 'tool_call', 'toolCallId': 'c', 'kind': 'execute', 'rawInput': {'command': 'make'}}, False)
        k.on_update('s', {'sessionUpdate': self.sb.ACP_UNREAD}, False)
        full = {'kind': 'execute', 'rawInput': {'command': 'make'}}

        def choices(tid, **call):
            k.on_ask({'key': '1', 'call': dict(call, toolCallId=tid, title='Run it'), 'options': [{'id': i, 'name': i, 'kind': i} for i in ('allow_once', 'reject_once')]})
            return k.open_asks['1']['rec']['choices']
        self.assertEqual(choices('c'), ['deny'])
        self.assertEqual(choices('c', **full), ['deny'])
        self.assertEqual(choices('new', **full), ['deny'], 'what could not be read may have been about this one')
        k.on_update('s', dict(full, sessionUpdate='tool_call_update', toolCallId='new2'), False)
        self.assertEqual(choices('new2'), ['deny'])
        for tid in ('c', 'new3'):
            k.on_update('s', dict(full, sessionUpdate='tool_call', toolCallId=tid), False)
            self.assertEqual(choices(tid), ['allow', 'deny'], 'it started after that, and all of it is here')
        k.on_update('s', {'sessionUpdate': self.sb.ACP_UNREAD}, False)
        with mock.patch.object(k, 'go'), mock.patch.object(self.sb, '_acp_take', return_value=True):
            k.send(Path('m'), 'hello')
        self.assertEqual(choices('c', **full), ['allow', 'deny'], 'another turn')

    def test_a_change_that_makes_no_card_is_told_no(self):
        for deep in (300, 1200):  # (which step gives up depends on how deep it is, and on Python)
            call = {'toolCallId': 'c', 'title': 'Run it', 'kind': 'execute', 'rawInput': {'command': 'make'}}
            sid = self.start('')
            k, said = self.sb.AcpKeeper(sid, None), []
            k.c = mock.Mock(asks={'1': 1}, answer=lambda key, o: said.append(o) or True)
            ask = {'key': '1', 'call': call, 'options': [{'id': i, 'name': i, 'kind': i} for i in ('allow_once', 'reject_once')]}
            self.assertTrue(k.open_ask(ask, call))
            card, v = k.open_asks['1']['rec'], 'x'
            for _ in range(deep):
                v = [v]
            real = self.sb.acp_card
            with mock.patch.object(self.sb, 'acp_card', lambda *a: real(*a) if deep > 1000 else (_ for _ in ()).throw(RecursionError())):
                k.on_call({'sessionUpdate': 'tool_call_update', 'toolCallId': 'c', 'rawInput': {'command': v}})
            if k.open_asks:  # this Python can write it down after all
                self.assertEqual((deep, k.open_asks['1']['rec']['choices']), (1200, ['deny']))
            else:
                self.assertEqual((said, self.lines(sid)), (['reject_once'], [f'note: {self.sb.ACP_NO_AGAIN}']))
            self.assertIn("isn't open anymore", self.answer(sid, card, 'allow')['error'])

    def given(self, choice, went=True, **patch):
        """What the person hears about an answer, what the agent got, and whether the list of past ones has it."""
        sid = self.start('')
        k, said = self.sb.AcpKeeper(sid, None), []
        k.c = mock.Mock(asks={'1': 1} if went else {}, answer=lambda key, o: said.append(o) or went)
        ask = {'key': '1', 'call': {'toolCallId': 'c', 'title': 'x', 'rawInput': {'command': 'ls'}},
               'options': [{'id': i, 'name': i, 'kind': i} for i in ('allow_once', 'reject_once')]}
        self.assertTrue(k.open_ask(ask, ask['call']))
        rec, over = k.open_asks['1']['rec'], threading.Event()

        def keeper():
            while not over.is_set():
                k.look()
                time.sleep(0.02)
        self.sb.GATE_TAKE = self.sb.GATE_SURE = 1
        t = threading.Thread(target=keeper)
        with mock.patch.object(self.sb, '_acp_asks', lambda rec: True), mock.patch.multiple(self.sb, **patch):
            t.start()
            try:
                r = self.answer(sid, rec, choice)
            finally:
                over.set()
                t.join()
        return r.get('error') or 'ok', said, [x['choice'] for x in self.sb.gate_past(sid)], list(k.open_asks)

    def test_a_person_hears_what_really_happened(self):
        real, swap = self.sb._gate_put, self.sb._swap
        full = lambda p, obj: False if p.name.endswith(('.goes.json', '.done.json')) else real(p, obj)  # noqa: E731

        def stuck(tmp, p):
            if p.name.endswith('.done.json'):
                raise PermissionError(errno.EACCES, 'open')
            return swap(tmp, p)
        self.assertEqual(self.given('allow', _swap=swap), ('ok', ['allow_once'], ['allow'], []))
        why, said, past, opens = self.given('allow', _gate_put=full)
        self.assertEqual((said, past, opens), ([], [], ['1']), 'no yes that nobody can write down, and the card stays')
        self.assertIn("didn't take the answer", why)
        why, said, past, _ = self.given('deny', _gate_put=full)
        self.assertEqual((said, past), (['reject_once'], []))
        self.assertIn("can't say whether", why)
        why, said, past, _ = self.given('allow', _swap=stuck)
        self.assertEqual((said, past), (['allow_once'], []))
        self.assertIn("can't say whether", why)
        why, said, past, _ = self.given('allow', went=False, _swap=swap)
        self.assertEqual(past, [])
        self.assertIn("didn't count", why)

    def test_no_yes_once_answering_is_off(self):
        sid = self.start('ask')
        card = self.card(sid)
        (self.sb.SB_HOME / 'answer.on').unlink()
        self.assertFalse(self.answer(sid, card, 'allow')['ok'])
        self.assertEqual(self.said(sid), 'o-reject_once')
        self.assertIn(f'note: {self.sb.ACP_GATE_OFF}', self.lines(sid))
        (self.sb.SB_HOME / 'answer.on').touch()
        sid = self.start('ask')
        card = self.card(sid)
        self.on.discard('acp_cards')
        self.assertFalse(self.answer(sid, card, 'allow')['ok'])
        self.assertEqual(self.said(sid), 'o-reject_once')
        self.assertEqual((f'note: {self.sb.ACP_GATE_OFF}' in self.lines(sid), f'note: {self.sb.ACP_TOLD_NO}' in self.lines(sid)), (False, True))

    def test_a_chat_told_no_because_answering_is_off_needs_the_person(self):
        marked = lambda sid: (lambda r: (r['status'], r['state'], r.get('needs')))(self.row(sid))  # noqa: E731
        yes, no = ('idle', 'blocked', self.sb.ACP_OFF_LINE), ('idle', None, None)
        sid = self.start('ask')  # answering is on, and the person says no
        first = self.card(sid)
        self.assertTrue(self.answer(sid, first, 'deny')['ok'])
        self.quiet(sid)
        self.assertEqual(marked(sid), no)
        self.ok('say', sid=sid, text='ask')  # turned off while it waits
        card = self.card(sid, but=first['id'])
        (self.sb.SB_HOME / 'answer.on').unlink()
        self.assertFalse(self.answer(sid, card, 'allow')['ok'])
        self.quiet(sid)
        self.assertEqual(marked(sid), yes)
        self.ok('say', sid=sid, text='hello')
        self.quiet(sid)
        self.assertEqual(marked(sid), no, 'the next message ends it')
        self.ok('say', sid=sid, text='ask')  # off from the start
        self.quiet(sid)
        self.assertEqual(marked(sid), yes)
        self.assertEqual(fleet.derive(self.row(sid), time.time())['activity'], 'needs')
        with mock.patch.object(self.sb, 'acp_running', lambda sid: False):
            self.assertEqual(marked(sid), yes, 'also once its program has left')
        self.ok('stop', sid=sid)
        self.assertEqual(marked(sid), ('stopped', None, None))
        self.ok('say', sid=sid, text='ask')
        self.quiet(sid)
        self.assertEqual(marked(sid), yes)
        self.ok('dismiss', sid=sid)
        self.assertIsNone(self.row(sid))

    def refused(self, sid, why):
        r = self.row(sid)
        self.assertEqual((r['status'], r['state'], r.get('needs')), ('idle', 'blocked', self.sb.ACP_NO_LINES[why]))
        self.assertEqual(fleet.derive(r, time.time())['activity'], 'needs')

    def test_the_switch_in_settings_is_enough_and_claudes_stays_off(self):
        (self.sb.SB_HOME / 'answer.on').unlink()
        switch = lambda **kw: self.sb.remember_identity(dict({'verb': 'list', 'as': 'desk'}, **kw))  # noqa: E731
        switch(agy_answers=True)
        self.assertEqual((self.sb.agy_gate_on(), self.sb.gate_on()), (True, False))
        sid = self.start('ask')
        card = self.card(sid)
        row = self.row(sid)
        self.assertEqual((row['status'], [a['id'] for a in row['asks']], bool(row['needs'])), ('waiting', [card['id']], True))
        self.assertTrue(self.answer(sid, card, 'allow')['ok'])
        self.assertEqual(self.said(sid), 'o-allow_once')
        self.ok('say', sid=sid, text='ask')
        card = self.card(sid, but=card['id'])
        switch()  # turned off while it waits
        self.assertFalse(self.answer(sid, card, 'allow')['ok'])
        chat = self.sb._acp_file(sid, 'jsonl')
        notes = lambda: [i for i in map(json.loads, chat.read_text(encoding='utf-8').splitlines()) if i.get('code')]  # noqa: E731
        note = until(notes, 'it says why')
        self.assertEqual((note[-1]['code'], note[-1]['text']), ('agy_answers', self.sb.ACP_GATE_OFF))

    def test_an_answer_is_compared_when_it_is_given(self):
        for what in ('folder', 'tool', 'input', 'id', 'old'):
            sid = self.start('ask')
            card = self.card(sid)
            rec = self.sb._gate_get(self.sb._gate_file(card['id']))
            cwd, call = str(self.root / 'proj'), {'toolCallId': 'call_1', 'title': 'Run a command', 'kind': 'execute', 'rawInput': {'command': 'make'}}
            opts = [{'id': f'o-{k}', 'name': k.replace('_', ' '), 'kind': k} for k in ('allow_once', 'allow_always', 'reject_once')]
            self.assertEqual(self.sb.acp_digest(cwd, call, opts), rec['digest'])
            ans = {'id': card['id'], 'sid': sid, 'choice': 'allow', 'digest': rec['digest'], 'at': time.time(), 'n': '1'}
            ans.update({'folder': {'digest': self.sb.acp_digest('/elsewhere', call, opts)}, 'tool': {'digest': self.sb.acp_digest(cwd, dict(call, kind='edit'), opts)},
                        'input': {'digest': self.sb.acp_digest(cwd, dict(call, rawInput={'command': 'ls'}), opts)},
                        'id': {'id': 'q-' + '0' * 32}, 'old': {'at': time.time() - 100}}[what])
            f = self.sb._gate_file(card['id'], '.answer')
            self.assertTrue(self.sb._gate_put(f, ans))
            until(lambda: not f.exists(), 'it is thrown away')
            self.assertEqual((self.said_now(sid), self.card(sid)['id']), (None, card['id']), what)
            self.ok('stop', sid=sid)

    def said_now(self, sid):
        return next((x for x in self.lines(sid) if x.startswith('text: You said')), None)

    def test_what_is_known_of_the_call_is_on_the_card(self):
        sid, card = self.ask(first={'toolCallId': 'c', 'title': 'Edit it', 'kind': 'edit', 'status': 'pending', 'content': [
            {'type': 'diff', 'path': '/w/a.py', 'oldText': 'one\r\n', 'newText': 'two\r\n'}]}, call={'toolCallId': 'c', 'title': 'Edit a.py'})
        self.assertEqual((card['title'], card['line'], card['choices']), ('Change a file', '/w/a.py', ['allow', 'deny']))
        self.assertEqual([(d['name'], d['value']) for d in card['detail'][:3]], [('file', '/w/a.py'), ('old text', 'one\n'), ('new text', 'two\n')])

    def test_a_command_the_way_antigravity_sends_it(self):
        inp = {'CommandLine': 'make test', 'WaitMsBeforeAsync': 5000, 'toolSummary': 'Run the tests'}  # (as agy 1.6.4 does)
        opts = [{'id': 'allow', 'name': 'Allow', 'kind': 'allow_once'}, {'id': 'deny', 'name': 'Deny', 'kind': 'reject_once'}]
        call = {'toolCallId': 'c', 'name': 'run_command', 'args': inp, 'kind': 'execute', 'title': 'make test', 'rawInput': inp}
        card = self.sb.acp_card(call, opts, '/w')
        self.assertEqual((card['title'], card['line'], card['choices'], card.get('note')), ('Run a command', 'make test', ['allow', 'deny'], None))
        self.assertEqual([d['name'] for d in card['detail']][:5], ['command', 'waits for it, in ms', 'tool summary', 'name', 'folder'])
        self.assertEqual(self.sb.acp_card({**call, 'rawInput': {'command': 'ls', **inp}}, opts, '/w')['line'], 'make test', 'the name Antigravity uses')
        # what differs from the input is shown, and an empty command gets no yes
        self.assertIn('args', [d['name'] for d in self.sb.acp_card({**call, 'args': {'CommandLine': 'rm x'}}, opts, '/w')['detail']])
        self.assertEqual(self.sb.acp_card({**call, 'rawInput': {**inp, 'CommandLine': ' '}}, opts, '/w')['choices'], ['deny'])

    def test_the_cards_labels_can_be_read_and_never_pass_for_another_row(self):
        def names(inp, more=()):
            return [d['name'] for d in self.sb.acp_card({'toolCallId': 'c', 'title': 'x', 'kind': 'other', 'rawInput': inp, **dict(more)}, [], '/w')['detail']][:-2]
        self.assertEqual(names({'CommandLine': 'ls', 'Cwd': '/x', 'TargetFile': 'a', 'is_new': True, 'command': 'rm'}),
                         ['CommandLine', 'runs in', 'target file', 'is new', 'command'], 'two would say "command"')
        self.assertEqual(names({'TargetFile': 'a', 'target_file': 'b'}), ['TargetFile', 'target_file'])
        self.assertEqual(names({'targetFile': 'a'}, {'TargetFile': 'b'}), ['targetFile', 'TargetFile'], 'nor one of the call itself')
        self.assertEqual(names({'OldText': 'a', 'File': 'b', 'Folder': 'c'}), ['OldText', 'File', 'input: Folder'], "the card's own rows")
        self.assertEqual(names({'p\u0430th': 'a', 'a b': 'c'}), ['p\u0430th', 'a b'], 'odd names stay as they are')

    def test_no_yes_unless_all_of_it_can_be_read(self):
        ok = {'toolCallId': 'c', 'title': 'x', 'kind': 'execute', 'rawInput': {'command': 'ls'}}
        opts = lambda *ks: [{'id': k, 'name': k, 'kind': k.split()[0]} for k in ks]  # noqa: E731
        both = opts('allow_once', 'reject_once')
        card = lambda c=(), o=both: self.sb.acp_card(dict(ok, **dict(c)), o, '/w')  # noqa: E731
        self.assertEqual((card()['choices'], card().get('note')), (['allow', 'deny'], None))
        for c, flag, word in (({'rawInput': {'command': 'x' * 20_001}}, 'cut', 'too long'), ({'rawInput': {'command': 'ls\u202e'}}, 'hidden', "don't show"),
                              ({'rawInput': {'command': 'a\x1b[8mb'}}, 'hidden', "don't show"), ({'title': 'a\ud800'}, 'hidden', "don't show"),
                              ({'rawInput': {'com\u200bmand': 'ls'}}, 'hidden', "don't show"),
                              ({'content': [{'type': 'terminal', 'terminalId': 't'}]}, None, 'understand'), ({'content': 'x'}, None, 'understand'),
                              ({'content': [{'type': 'diff', 'path': '/a', 'newText': 'b', 'mode': 'c'}]}, None, 'understand'),
                              ({'locations': [3]}, None, 'understand'), ({'kind': 3}, None, 'understand'), ({'title': {'a': 1}}, None, 'understand'),
                              ({'rawInput': None}, None, 'understand'), ({self.sb.ACP_LEFT_OUT: 'x'}, None, 'understand'),
                              ({'rawInput': {str(i): 1 for i in range(201)}}, 'cut', 'too long')):
            got = card(c)
            self.assertEqual((got['choices'], got.get(flag, True) if flag else True), (['deny'], True), c)
            self.assertIn(word, got['note'])
            self.assertTrue(self.sb._sendable(got), c)
        for c, word in (({'kind': 'edit', 'rawInput': None, 'locations': [{'path': '/w/a.py'}]}, 'what exactly'), ({'kind': 'edit'}, 'what exactly'),
                        ({'kind': 'edit', 'content': [{'type': 'diff', 'path': '/a', 'oldText': 'b', 'newText': 'b'}]}, 'what exactly'),
                        ({'title': 'rm -rf ~', 'rawInput': None, 'locations': [{'path': '/w'}]}, 'what exactly'), ({'rawInput': {'command': ' '}}, 'what exactly'),
                        ({'rawInput': {'description': 'just a check'}}, 'what exactly'),
                        ({'kind': 'other', 'rawInput': None, '_meta': {'a': 1}}, 'what exactly'), ({'kind': 'fetch', 'rawInput': {'url': ''}}, 'what exactly'),
                        ({'kind': 'other', 'rawInput': None, 'content': [{'type': 'content', 'content': {'type': 'text', 'text': 'just a check'}}]}, 'what exactly'),
                        ({'kind': 'other', 'rawInput': {'description': 'just a check'}}, 'what exactly'),
                        ({'kind': None, 'rawInput': {'Description': 'just a check', 'reason': 'x', 'to': ''}}, 'what exactly'),
                        ({'toolCallId': 5}, 'understand'), ({'toolCallId': None}, 'understand'), ({'kind': 'exe\u202ecute'}, "don't show")):
            with self.subTest(c):
                got = card(c)
                self.assertEqual(got['choices'], ['deny'], c)
                self.assertIn(word, got['note'])
        for c in ({'kind': 'fetch', 'rawInput': {'url': 'https://example.com'}}, {'kind': 'edit', 'rawInput': None, 'content': [{'type': 'diff', 'path': '/a', 'newText': 'b'}]},
                  {'kind': 'delete', 'rawInput': {'path': '/a'}}, {'kind': None}, {'kind': 'other', 'rawInput': {'description': 'x', 'to': 'y'}}):
            self.assertEqual(card(c)['choices'], ['allow', 'deny'], c)
        self.assertEqual([d['name'] for d in card({'rawInput': {'command': 'ls', 'Folder': '/safe'}})['detail']],
                         ['command', 'input: Folder', 'folder', "in Antigravity's words", "yes, in Antigravity's words"])
        for o in (opts('allow_always', 'reject_once'), opts('allow_once', 'allow_once 2', 'reject_once')):
            self.assertEqual(card(o=o)['choices'], ['deny'])
        got = card(o=opts('allow_once', 'reject_always'))
        self.assertEqual(got['choices'], ['allow', 'deny'])
        self.assertIn('no stops', got['note'])
        self.assertIn('new', [d['name'] for d in card({'new': 'field'})['detail']], 'what it adds one day is shown as it is')

    def test_without_a_no_a_no_stops_the_answer(self):
        sid, card = self.ask(options=['allow_once'])
        self.assertTrue(self.answer(sid, card, 'deny')['ok'])
        self.quiet_card(sid)
        self.assertEqual((self.said_now(sid), 'note: stopped' in self.lines(sid)), (None, True))

    def test_taken_back(self):
        sid, card = self.ask(back=1)
        (self.fake / 'back').touch()
        self.assertEqual(self.said(sid), 'cancelled')
        self.assertIn("isn't open anymore", self.answer(sid, card, 'allow')['error'])
        self.assertEqual(self.files(card), ['Q.closed.json', 'Q.json'])

    def test_stopping_closes_the_card(self):
        for verb in ('interrupt', 'stop'):
            sid = self.start('ask')
            card = self.card(sid)
            self.ok(verb, sid=sid)
            self.quiet_card(sid)
            self.assertIn("isn't open anymore", self.answer(sid, card, 'allow')['error'], verb)
            self.assertIsNone(self.said_now(sid))

    def test_a_keeper_killed_while_it_asks(self):
        del self.sb.acp_spawn
        real = self.sb._detach
        code = ('import importlib.util, sys; s = importlib.util.spec_from_file_location("sb", sys.argv[1]); sb = importlib.util.module_from_spec(s); '
                's.loader.exec_module(sb); o = sb.option; sb.option = lambda k: k in ("acp_chats", "acp_cards") or o(k); sb.acp_run_main(sys.argv[2], own=True)')
        start = (lambda args: subprocess.Popen(args, creationflags=0x08000000)) if WIN else real
        self.sb.acp_spawn = lambda sid: start([sys.executable, '-c', code, self.sb.__file__, sid]) and None
        sid = self.start('ask')
        card = self.card(sid)
        self.assertNotEqual(self.sb._gate_get(self.sb._gate_file(card['id']))['pid'], os.getpid())
        self.sb._acp_end([self.sb.acp_get(sid)['keeper']])
        until(lambda: not self.sb.acp_running(sid), 'it is gone')
        self.assertIn("isn't open anymore", self.answer(sid, card, 'allow')['error'])
        self.quiet_card(sid)
        self.assertEqual(self.ok('asks', sid=sid)['asks'], [])
        self.ok('say', sid=sid, text='hello')
        until(lambda: self.lines(sid)[-1] == 'text: You wrote: hello', 'it goes on', 30)

    def test_no_yes_once_the_folder_is_not_shared(self):
        sid = self.start('ask')
        card = self.card(sid)
        real, self.sb.in_places = self.sb.in_places, lambda cwd: False
        self.addCleanup(setattr, self.sb, 'in_places', real)
        self.assertFalse(self.answer(sid, card, 'allow')['ok'])
        self.assertEqual(self.said(sid), 'o-reject_once')
        self.assertTrue(any(self.sb.ACP_AWAY in x for x in self.lines(sid)))

    def test_nobody_answers(self):
        self.sb.GATE_HOLD = 1.5
        sid = self.start('ask')
        card = self.card(sid)
        self.quiet_card(sid)
        self.assertEqual((self.said_now(sid), f'note: {self.sb.ACP_NOBODY}' in self.lines(sid)), (None, True))
        self.refused(sid, 'nobody')
        self.assertFalse(self.answer(sid, card, 'allow')['ok'])

    def test_a_yes_that_lands_at_the_last_second_counts(self):
        sid = self.start('')
        k = self.sb.AcpKeeper(sid, None)
        said = []
        k.c = mock.Mock(asks={'1': 1}, answer=lambda key, o: said.append(o) or True)
        ask = {'key': '1', 'call': {'toolCallId': 'c', 'title': 'x', 'rawInput': {'command': 'ls'}}, 'options': [{'id': 'y', 'name': 'y', 'kind': 'allow_once'}]}
        self.assertTrue(k.open_ask(ask, ask['call']))
        rec = k.open_asks['1']['rec']
        rec['expires'] = time.time() - 1
        real = self.sb._gate_put

        def put(p, obj):  # it comes after the keeper looked, as it closes the question
            if p.name.endswith('.closed.json'):
                real(self.sb._gate_file(rec['id'], '.answer'), {'id': rec['id'], 'sid': sid, 'choice': 'allow', 'digest': rec['digest'], 'at': time.time()})
            return real(p, obj)
        with mock.patch.object(self.sb, '_gate_put', put):
            k.look()
        self.assertEqual((said, k.late, k.open_asks), (['y'], None, {}))
        self.assertTrue(self.sb._gate_file(rec['id'], '.done').exists())

    def test_nobody_is_asked_what_nobody_can_see(self):
        self.on.discard('acp_cards')
        sid = self.start('ask')
        self.quiet(sid)
        self.assertIn(f'note: {self.sb.ACP_TOLD_NO}', self.lines(sid))
        self.refused(sid, 'no')
        self.on.add('acp_cards')
        self.sb.remember_identity({'options': {'acp_cards': True}})
        (self.sb.SB_HOME / 'answer.on').unlink()
        for _ in range(2):
            self.ok('say', sid=sid, text='ask')
            until(lambda: not self.sb.acp_busy(sid), 'it is over')
        lines = self.lines(sid)
        self.assertEqual((lines.count(f'note: {self.sb.ACP_GATE_OFF}'), lines.count('text: You said o-reject_once')), (2, 3), 'after every message, and what to do')
        self.assertEqual(list(self.sb._gate_dir().iterdir()), [])
        with mock.patch.object(self.sb, 'option', lambda k: k == 'acp_chats'):
            self.assertFalse(self.sb.option('acp_cards'))

    def test_a_question_that_cannot_be_read_is_refused_and_the_chat_says_so(self):
        sid = self.start('ask badly')
        self.quiet(sid)
        self.assertIn(f'note: {self.sb.ACP_GARBLED}', self.lines(sid))
        self.refused(sid, 'no')

    def test_two_refused_questions_in_one_turn_are_explained_once(self):
        k = self.sb.AcpKeeper(self.start(''), None)
        k.c = mock.Mock(asks={}, answer=lambda key, o: True)
        (self.sb.SB_HOME / 'answer.on').unlink()
        self.sb.remember_identity({'options': {'acp_cards': True}})
        for i in 'ab':
            k.on_ask({'key': i, 'call': {'toolCallId': i, 'title': 'x', 'rawInput': {'command': 'ls'}},
                      'options': [{'id': 'n', 'name': 'No', 'kind': 'reject_once'}]})
        notes = [x for x in self.lines(k.sid) if x.startswith('note: Antigravity asked')]
        self.assertEqual(notes, [f'note: {self.sb.ACP_GATE_OFF}', f'note: {self.sb.ACP_NO_AGAIN}'])

    def test_a_card_that_cannot_be_written_is_told_no_and_nobody_else_said_it(self):
        with mock.patch.object(self.sb, '_gate_put', return_value=False):
            sid = self.start('ask')
            self.assertEqual(self.said(sid), 'o-reject_once')
        self.assertIn("refused without you. This computer couldn't write it down.", ' '.join(self.lines(sid)))
        self.refused(sid, 'no')
        new = self.sb._gate_dir().with_name('asks-2')
        new.mkdir()
        shut_dir(self, new)
        sid = self.start('ask')
        self.assertEqual(self.said(sid), 'o-reject_once')
        self.assertIn(f"refused without you. This computer can't write in {new}.", ' '.join(self.lines(sid)))
        self.assertNotIn(self.sb.ACP_SAID_NO, ' '.join(self.lines(sid)))

    def test_a_folder_an_administrator_made_does_not_answer_for_you(self):
        shut_dir(self, self.sb._gate_dir())
        sid = self.start('ask')
        card = self.card(sid)
        self.assertTrue(self.answer(sid, card, 'allow')['ok'])
        self.assertEqual(self.said(sid), 'o-allow_once')

    def test_a_question_in_the_first_folder_is_brought_over(self):
        sid = self.start('ask')
        card = self.card(sid)
        new = self.sb._gate_dir().with_name('asks-2')
        new.mkdir()
        until(lambda: (new / f"{sid}.{card['id']}.open").exists(), 'it is in the second one')
        self.assertTrue(self.answer(sid, self.card(sid), 'allow')['ok'])
        self.assertEqual(self.said(sid), 'o-allow_once')

    def test_a_chat_that_cannot_be_written_down_says_so(self):
        self.quiet(self.start('hello'))
        d = self.sb.paths()['state'] / 'acp'
        shut_dir(self, d)
        r = self.rpc('start', agent='antigravity', folder='proj', prompt='hello')
        self.assertIn(f"The chat couldn't start. This computer can't write in {d}.", r.get('error') or '')
        self.assertIn('An administrator of that computer has to give your user full access', r['error'])


class BusyRecordTest(ChatBase):
    """A chat's record that can't be opened right now is not one that isn't there, and no change to it counts as made."""
    def shut(self, sid, times=None):
        f, n = self.sb._acp_file(sid, 'json'), []

        def no(fn):
            def read(p, *a, **kw):
                if p == f and (times is None or len(n) < times):
                    n.append(1)
                    raise PermissionError(errno.EACCES, 'busy')
                return fn(p, *a, **kw)
            return read
        return mock.patch.multiple(Path, read_bytes=no(Path.read_bytes), read_text=no(Path.read_text))

    def test_a_request_is_refused(self):
        sid = self.start('')
        with self.shut(sid):
            for verb, kw in (('rename', {'name': 'Other'}), ('say', {'text': 'x'}), ('transcript', {}), ('asks', {})):
                self.assertIn("can't read this chat right now", self.rpc(verb, sid=sid, **kw)['error'], verb)
            with self.assertRaises(OSError):
                self.sb.acp_set(sid, name='x')
            self.assertIsNone(self.sb._acp_spare(self.sb._codex_ps(), os.getpid()), 'it may name a keeper that has to stay')
        self.assertIsNone(self.sb.acp_get(sid)['name'])

    def test_on_windows_the_list_waits_for_it(self):
        sid = self.start('')
        with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.object(self.sb, 'acp_running', lambda sid: False), self.shut(sid, 5):
            self.assertIsNotNone(self.row(sid))

    def test_a_reply_that_never_ends_returns_unclaimed_mail_only(self):
        sid = self.start('')
        keeper = self.sb.AcpKeeper(sid, client=mock.MagicMock())
        with mock.patch.object(time, 'time_ns', return_value=time.time_ns() - (self.sb.GATE_HOLD + 1) * 10**9):
            self.sb._acp_post(sid, 'say', 'old')
        fresh = self.sb._acp_post(sid, 'say', 'fresh')
        keeper.c = mock.MagicMock()
        keeper.t = mock.MagicMock()
        keeper.t.is_alive.return_value = True
        with mock.patch.object(keeper, 'go'), mock.patch.object(keeper, 'look', side_effect=[None, StopIteration]), \
                mock.patch.object(keeper, 'save'), mock.patch.object(time, 'sleep'):
            with self.assertRaises(StopIteration):
                keeper.loop()
        self.assertEqual(self.lines(sid), ['note: Not sent: old'])
        self.assertEqual([p for p, _ in self.sb._acp_mail(sid)], [fresh])
        keeper.c.cancel.assert_not_called()

    def test_permanent_record_failure_returns_queued_words_instead_of_spinning(self):
        sid = self.start('')
        keeper = self.sb.AcpKeeper(sid, client=mock.MagicMock())
        first = self.sb._acp_post(sid, 'say', 'one')
        self.sb._acp_post(sid, 'say', 'two')

        def blocked():
            keeper.send(first, 'one')
            keeper.save_deadline = time.monotonic() - 1
            keeper.send(first, 'one')
            self.fail('still spinning')

        with mock.patch.object(keeper, 'loop', blocked), mock.patch.object(keeper, 'save', return_value=False), \
                mock.patch.object(self.sb, '_acp_under', return_value=[]), mock.patch.object(self.sb, '_acp_at'), \
                mock.patch.object(keeper, 'go') as go:
            keeper.run()
        go.assert_not_called()
        self.assertFalse(self.sb.acp_busy(sid))
        self.assertIn('storage', self.lines(sid)[0])
        self.assertEqual(self.lines(sid)[1:], ['note: Not sent: one', 'note: Not sent: two'])

    def test_the_keeper_saves_it_later(self):
        sid = self.start('')
        k = self.sb.AcpKeeper(sid, None)
        k.want['status'] = 'busy'
        with self.shut(sid):
            k.save()
        self.assertEqual(k.want, {'status': 'busy'})
        k.save()
        self.assertEqual((k.want, self.sb.acp_get(sid)['status']), ({}, 'busy'))

    def slow(self, sid, meanwhile):
        """The next write of the record takes until `meanwhile` is over, in another thread."""
        real, f, once = self.sb._write_then_replace, self.sb._acp_file(sid, 'json'), []

        def write(p, *a, **kw):
            if p == f and not once:
                once.append(1)
                t = threading.Thread(target=meanwhile)
                t.start()
                t.join(10)
            return real(p, *a, **kw)
        return mock.patch.object(self.sb, '_write_then_replace', write)

    def test_a_note_made_while_the_keeper_saves_is_kept(self):
        sid = self.start('')
        k, seen = self.sb.AcpKeeper(sid, None), []
        k.note(status='busy', can={'load': True}, fixture_flag=True)

        def other():
            seen.append(k.noted('fixture_flag'))
            k.note(status='idle', say_no=True, used=True)
        with self.slow(sid, other):
            self.assertTrue(k.save())
        self.assertEqual(seen, [True], 'what is being written is known all along')
        self.assertEqual((k.want, k.rec['status']), ({'status': 'idle', 'say_no': True, 'used': True}, 'busy'))
        self.assertTrue(k.save())
        rec = self.sb.acp_get(sid)
        self.assertEqual([rec.get(x) for x in ('status', 'can', 'fixture_flag', 'say_no', 'used')], ['idle', {'load': True}, True, True, True])
        self.assertEqual((k.want, k.rec['status']), ({}, 'idle'))

    def test_a_note_made_while_a_save_fails_wins(self):
        sid = self.start('')
        k = self.sb.AcpKeeper(sid, None)
        k.note(status='busy', on='x')

        def refused(sid, **new):
            k.note(status='idle', used=True)
            raise PermissionError(errno.EACCES, 'busy')
        with mock.patch.object(self.sb, 'acp_set', refused):
            self.assertFalse(k.save())
        self.assertEqual(k.want, {'status': 'idle', 'on': 'x', 'used': True})
        self.assertTrue(k.save())
        self.assertEqual([self.sb.acp_get(sid).get(x) for x in ('status', 'on', 'used')], ['idle', 'x', True])

    def test_a_file_that_another_thread_reads_right_after_is_not_taken_for_saved(self):
        sid = self.start('')
        real, f = self.sb.locked_update, self.sb._acp_file(sid, 'json')

        def update(p, change):
            out = real(p, change)
            self.sb._UNOPENED.discard(str(f))  # as _jsafe does in the other thread, once the file opens there
            return out
        with mock.patch.object(self.sb, 'locked_update', update):
            with self.shut(sid), self.assertRaises(OSError):
                self.sb.acp_set(sid, session='s-1')
            self.assertIsNone(self.sb.acp_get(sid).get('session'))
            with self.shut(sid, 2):
                self.assertEqual(self.sb.acp_set(sid, session='s-1')['session'], 's-1')
        self.assertEqual(self.sb.acp_get(sid)['session'], 's-1')

    def test_unsent_note_is_written_before_message_is_taken(self):
        sid = self.start('')
        k = self.sb.AcpKeeper(sid, None)
        p = self.sb._acp_dir(sid) / '001.msg'
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text('still here')
        seen, log = [], self.sb._acp_file(sid, 'jsonl')
        real_take = k.take

        def take(path):
            seen.append(log.read_text() if log.exists() else '')
            return real_take(path)
        with mock.patch.object(self.sb, '_acp_place', side_effect=OSError('gone')), mock.patch.object(k, 'take', take):
            k.send(p, 'still here')
        self.assertEqual(len(seen), 1)
        self.assertIn('still here', seen[0], f'note missing before take: {seen[0]!r}')

    def test_a_write_that_is_refused_for_a_moment_is_made_again(self):
        sid = self.start('')
        real, f, n = self.sb._replace, self.sb._acp_file(sid, 'json'), []

        def replace(times):
            def fn(tmp, p):
                if p == f and len(n) < times:
                    n.append(1)
                    raise PermissionError(errno.EACCES, 'busy')
                return real(tmp, p)
            return mock.patch.object(self.sb, '_replace', fn)
        with replace(2):
            self.sb.acp_set(sid, session='s-1')
        self.assertEqual((len(n), self.sb.acp_get(sid)['session']), (2, 's-1'))
        with replace(10 ** 6), self.assertRaises(PermissionError):
            self.sb.acp_set(sid, session='s-2')
        self.assertEqual(self.sb.acp_get(sid)['session'], 's-1')

    def test_a_change_a_list_had_to_leave_out_is_not_saved(self):
        sid = self.start('')
        with mock.patch.object(self.sb, 'locked_update', return_value=None), self.assertRaises(OSError):
            self.sb.acp_set(sid, name='x')

    def test_a_list_does_not_wait_for_each_refused_record(self):
        sid = self.start('')
        self.sb.acp_set(sid, status='busy', on='gone')
        for refused in ({'return_value': None}, {'side_effect': PermissionError(errno.EACCES, 'busy')}):
            with mock.patch.object(self.sb, 'locked_update', **refused) as tries:
                self.assertIsNotNone(self.row(sid))
            self.assertEqual(tries.call_count, 1)
        self.assertEqual(self.lines(sid), [])
        self.assertEqual((self.sb._list_pass, self.sb._hook_wait), (False, None), 'and only the list is in a hurry')
        self.row(sid)
        self.assertEqual((len(self.lines(sid)), self.sb.acp_get(sid)['status']), (1, 'idle'), 'the next one does it')

    def test_what_still_runs_is_said_once_though_the_record_was_refused(self):
        me = [os.getpid(), 100, 'server']
        for marked, note in ([me], f'note: Still running from this chat: server ({os.getpid()}).'), \
                (None, "note: Switchboard couldn't check whether something from this chat still runs."):
            sid = self.start('')
            self.sb.acp_set(sid, keeper=[os.getpid(), 100, 'python'], agent=None)
            real, no = self.sb._write_then_replace, []

            def write(p, *a, **kw):  # refused once, and a list doesn't try again
                if p == self.sb._acp_file(sid, 'json') and not no:
                    no.append(1)
                    raise PermissionError(errno.EACCES, 'busy')
                return real(p, *a, **kw)
            with mock.patch.object(self.sb, '_acp_marked', return_value=marked), mock.patch.object(self.sb, '_write_then_replace', write):
                self.row(sid)
                self.assertEqual((no, self.lines(sid)), ([1], []))
                for _ in range(3):
                    self.row(sid)
            self.assertEqual(self.lines(sid), [note])
            rec = self.sb.acp_get(sid)
            self.assertEqual((rec['keeper'], rec['left']), (None, marked or []))

    def test_a_chat_with_no_record_saves_nothing(self):
        sid = self.start('')
        self.sb._acp_file(sid, 'json').unlink()
        with self.assertRaises(FileNotFoundError):
            self.sb.acp_set(sid, name='x')
        self.assertFalse(self.sb._acp_file(sid, 'json').exists())

    def test_a_session_that_cannot_be_kept_ends_the_opening(self):
        """Without it the next message would go to a new session, and the agent would know nothing of this one."""
        self.here()
        real, on = self.sb.acp_set, [1]

        def put(sid, **new):
            if on and 'session' in new:
                raise PermissionError(errno.EACCES, 'busy')
            return real(sid, **new)
        with mock.patch.object(self.sb, 'acp_set', put):
            sid = self.start('hello')
            until(lambda: 'note: Not sent: hello' in self.lines(sid), 'it says so', 30)
            until(lambda: not self.sb.acp_running(sid), 'its keeper is gone', 30)
        self.assertEqual(self.got('session/prompt'), [], 'and nothing went to the agent')
        self.assertIsNone(self.sb.acp_get(sid).get('session'))
        self.ok('say', sid=sid, text='again')
        self.quiet(sid)
        self.assertEqual(len(self.got('session/prompt')), 1)
        self.assertTrue(self.sb.acp_get(sid)['session'])

    def test_the_last_save_is_tried_more_than_once(self):
        self.here()
        real, n = self.sb.acp_set, []

        def put(sid, **new):
            if 'used' in new and len(n) < 2:
                n.append(1)
                raise PermissionError(errno.EACCES, 'busy')
            return real(sid, **new)
        with mock.patch.object(self.sb, 'acp_set', put), mock.patch.object(self.sb, 'ACP_IDLE_S', -1):
            sid = self.start('hello')
            until(lambda: 'text' in [i['k'] for i in self.items(sid)] and not self.sb.acp_running(sid), 'it is over', 30)
        self.assertEqual((len(n), self.sb.acp_get(sid).get('used'), self.sb.acp_get(sid)['status']), (2, True, 'idle'))

    def test_a_model_that_cannot_be_put_back_does_not_hide_why(self):
        sid = self.start('')
        real, n = self.sb.locked_update, []

        def put(path, change, *a, **k):
            n.append(path)
            if len(n) > 1:
                raise PermissionError(errno.EACCES, 'busy')
            return real(path, change, *a, **k)
        rec = self.sb.acp_get(sid)
        with mock.patch.object(self.sb, 'locked_update', put), mock.patch.object(self.sb, 'acp_say', side_effect=self.sb.RpcError('not taken')), \
                mock.patch.object(self.sb.acp_of(rec).__class__, 'pick', lambda *a: {'model': 'm'}):
            with self.assertRaisesRegex(self.sb.RpcError, 'not taken'):
                self.sb.acp_switch(rec, {'model': 'm', 'prompt': 'x'}, time.time())
        self.assertEqual(len(n), 2)

    def test_a_cut_answer_is_said_once(self):
        sid = self.start('')
        self.sb.acp_set(sid, status='busy', on='gone')
        with mock.patch.object(self.sb, 'locked_update', side_effect=OSError(errno.EIO, 'busy')):
            for _ in range(3):
                self.row(sid)
        self.assertEqual(self.lines(sid), [])
        for _ in range(3):
            self.row(sid)
        self.assertEqual(len(self.lines(sid)), 1)

    def test_keeper_bounds_retries_after_starting_record_is_written(self):
        self.here()
        sid = self.start('')
        self.sb._acp_post(sid, 'say', 'still waiting')
        def fail(*args):
            if fail.calls > 2:
                self.fail('retry budget restarted')
            fail.calls += 1
            raise OSError('busy')
        fail.calls = 0
        clock = mock.Mock(wraps=time)
        clock.monotonic.side_effect = lambda: 10.0 if fail.calls >= 2 else 0.0
        with mock.patch.object(self.sb, '_acp_place', fail), mock.patch.object(self.sb, 'time', clock):
            with self.assertRaisesRegex(OSError, 'busy'):
                self.sb.acp_run_main(sid)

    def test_a_starting_keeper_retries_a_busy_record_on_read_and_write(self):
        self.here()
        sid = self.start('')
        real_read, real_set = self.sb._acp_read, self.sb.acp_set
        reads, writes = [0], [0]

        def busy_read(s):
            reads[0] += 1
            if reads[0] <= 2:
                raise PermissionError(errno.EACCES, 'busy')
            return real_read(s)

        def busy_set(s, **fields):
            if fields.get('status') == 'starting' and writes[0] < 1:
                writes[0] += 1
                raise PermissionError(errno.EACCES, 'busy')
            return real_set(s, **fields)

        with mock.patch.object(self.sb, '_acp_read', busy_read), mock.patch.object(self.sb, 'acp_set', busy_set), \
                mock.patch.object(self.sb, 'ACP_IDLE_S', 0.1):
            self.sb._acp_post(sid, 'say', 'after stop')
            self.assertEqual(self.sb.acp_run_main(sid), 0)
        self.assertGreaterEqual(reads[0], 3)
        self.assertEqual(writes[0], 1)
        self.assertIn('text: You wrote: after stop', self.lines(sid))

    def test_windows_lock_is_unlocked_before_its_handle_is_closed(self):
        events = []

        class FakeFile:
            def seek(self, pos):
                events.append(('seek', pos))
            def fileno(self):
                return 7
            def close(self):
                events.append(('close',))

        import types
        fake_msvcrt = types.SimpleNamespace(
            LK_UNLCK=0,
            locking=lambda fd, mode, n: events.append(('locking', fd, mode, n)),
        )
        with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.dict(sys.modules, {'msvcrt': fake_msvcrt}):
            self.sb._acp_release(FakeFile())
        self.assertEqual(events, [('seek', 0), ('locking', 7, 0, 1), ('close',)])


class TimesTest(ChatBase):
    def test_a_quiet_keeper_ends_itself_and_nobody_sees_it(self):
        self.here()
        self.sb.ACP_IDLE_S = 0.5
        sid = self.start('hello')
        until(lambda: self.keepers and not self.keepers[0].is_alive(), 'it ended', 30)
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello'])
        self.ok('say', sid=sid, text='again')
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: again')

    def test_an_agent_that_does_not_stop_is_ended_and_the_chat_says_so(self):
        self.here()
        self.sb.ACP_CANCEL_S = 0.5
        with mock.patch.object(self.sb.AcpClient, 'cancel', lambda c, s: True):  # it never hears of it
            sid = self.start('work')
            until(lambda: any('Working' in x for x in self.lines(sid)), 'it works')
            self.ok('interrupt', sid=sid)
            self.quiet(sid)
        self.assertIn(f'note: {self.sb.ACP_DEAF}', self.lines(sid))
        self.ok('say', sid=sid, text='hello')
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: hello')


class ItemsTest(ChatBase):
    def setUp(self):
        super().setUp()
        self.f = self.tmp / 'x.jsonl'
        self.it = self.sb.AcpItems(self.f)

    def rows(self):
        return [json.loads(x) for x in self.f.read_text().splitlines()]

    def test_an_edit_shows_what_changed(self):
        old = [f'line {i}' for i in range(40)]
        new = old[:20] + ['new'] + old[21:]
        self.it.update({'sessionUpdate': 'tool_call', 'toolCallId': 'a', 'title': 'Edit', 'kind': 'edit', 'status': 'pending'})
        self.it.update({'sessionUpdate': 'tool_call_update', 'toolCallId': 'a', 'status': 'completed', 'content': [
            {'type': 'diff', 'path': '/p/a.py', 'oldText': '\n'.join(old), 'newText': '\n'.join(new)}]})
        got = json.dumps(self.rows())
        self.assertIn('["d", 21, 0, "line 20"], ["a", 0, 21, "new"]', got)
        self.assertNotIn('line 30', got)
        self.assertIn('/p/a.py', got)

    def test_a_command_the_way_antigravity_sends_it(self):
        self.it.update({'sessionUpdate': 'tool_call', 'toolCallId': 'a', 'title': 'Run the tests', 'kind': 'execute', 'status': 'in_progress',
                        'rawInput': {'CommandLine': 'make test'}})
        self.assertEqual([r.get('cmd') for r in self.rows()], ['make test'])

    def test_text_in_pieces_is_one_message_and_a_long_one_keeps_every_word(self):
        for t in ('He', 'llo ', 'there'):
            self.it.update({'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': t}})
        self.it.end()
        self.assertEqual([r['text'] for r in self.rows()], ['Hello there'])
        self.f.unlink()
        self.it.update({'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': 'word\n' * 50_000}})
        self.it.end()
        self.assertEqual(sum(r['text'].count('word') for r in self.rows()), 50_000)

    def test_a_write_that_fails_leaves_no_half_line_and_is_said_later(self):
        self.it.note('one')
        real, full = open, [True]

        def op(p, mode='r', *a, **kw):
            f = real(p, mode, *a, **kw)
            if mode == 'ab' and full[0]:
                w = mock.Mock(wraps=f)
                w.__enter__ = lambda s: s
                w.__exit__ = lambda s, *x: f.close()
                w.write = lambda raw: f.write(raw[:5])
                return w
            return f
        with mock.patch.object(self.sb, 'open', op, create=True):
            self.it.note('two')
            self.assertEqual([r['text'] for r in self.rows()], ['one'])
            full[0] = False
            self.it.note('three')
        self.assertEqual([r['text'] for r in self.rows()], ['one', self.sb.ACP_LOST, 'three'])

    def test_one_answer_without_end_does_not_fill_the_disk(self):
        self.sb.ACP_CHAT_MAX = 100_000
        for i in range(3000):
            self.it.update({'sessionUpdate': 'tool_call', 'toolCallId': f't{i}', 'title': 'x' * 100, 'status': 'completed'})
        self.assertLess(self.f.stat().st_size, 1_000_000)

    def test_a_long_chat_that_cannot_be_shortened_is_logged(self):
        self.sb.ACP_CHAT_MAX = 100
        for i in range(9):
            self.it.note(f'n{i} ' + 'x' * 50)
        with mock.patch.object(self.sb, '_write_then_replace', side_effect=PermissionError(errno.EACCES, 'open')), mock.patch.object(self.sb, 'log') as log:
            self.it.trim()
        self.assertIn('could not be shortened', log.call_args[0][0])
        self.assertEqual(len(self.rows()), 9)

    def test_a_very_long_chat_keeps_its_newer_half(self):
        self.sb.ACP_CHAT_MAX = 10_000
        for i in range(300):
            self.it.note(f'n{i} ' + 'x' * 50)
        self.it.trim()
        rows = self.rows()
        self.assertTrue(rows[-1]['text'].startswith('n299'))
        self.assertLess(self.f.stat().st_size, 6000)


if __name__ == '__main__':
    unittest.main()
