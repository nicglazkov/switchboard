import io, json, os, sys, tempfile, threading, time, unittest
from unittest import mock
from pathlib import Path

_PRIVATE = ('agent/sb.py',)
if not all((Path(__file__).resolve().parents[1] / path).is_file() for path in _PRIVATE):
    raise unittest.SkipTest('Private files are missing from this export.')

from tests.helpers import fresh_sb


class TermModeTest(unittest.TestCase):
    """sb.py is the forced command. `term <bg_id>` from the hub opens `claude attach`; everything else is the RPC."""

    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.sb = fresh_sb(self.tmp)

    @unittest.skipIf(os.name == 'nt', 'Windows uses the console')
    def test_closed_while_starting_and_reaped_after_kill(self):
        import signal
        proc = mock.Mock(pid=42)
        expired = self.sb.subprocess.TimeoutExpired('attach', 1)
        proc.wait.side_effect = [expired, -9]

        def start(*args, **kwargs):
            signal.getsignal(signal.SIGHUP)(signal.SIGHUP, None)
            return proc

        watch = self.sb.attach_watch
        with mock.patch.object(self.sb, 'GONE_S', 0), mock.patch.object(self.sb, 'IS_WIN', False), \
                mock.patch.object(self.sb, '_claude_exe', return_value='/x/claude'), \
                mock.patch.object(self.sb.os, 'chdir'), mock.patch.object(self.sb, 'attach_watch', lambda *a, **kw: watch(*a, popen=start, children=self.fail, **kw)):
            self.assertEqual(self.sb.run_term('term c03ef0d9', isatty=lambda: True), 137)
        proc.send_signal.assert_called_once_with(signal.SIGHUP)
        proc.kill.assert_called_once_with()
        proc.wait.side_effect = [expired, expired, -9]
        with mock.patch.object(self.sb.os, 'kill'):
            self.sb.attach_watch(['attach'], {}, popen=lambda *a, **k: proc, children=lambda pid: [43])
        proc.wait.assert_called_with()

    def test_what_counts_as_a_terminal_request(self):
        tr = self.sb.term_request
        for cmd in (None, '', '   ', 'ls', 'terminal', 'rpc', '{"verb": "list"}'):
            self.assertIsNone(tr(cmd), cmd)
        self.assertEqual(tr('term c03ef0d9'), ('attach', 'c03ef0d9'))
        self.assertEqual(tr(' term c03ef0d9 \n'), ('attach', 'c03ef0d9'))
        self.assertEqual(tr('term ' + 'a' * 36), ('attach', 'a' * 36))
        for cmd in ('term', 'term c03ef0d', 'term C03EF0D9', 'term c03ef0d9; rm -rf ~', 'term c03ef0d9 x', 'term ../x',
                    'term c03ef0d9\nterm x', 'term ' + 'a' * 65):
            self.assertEqual(tr(cmd)[0], 'bad', cmd)

    def test_attach_replaces_the_process_with_claude(self):
        seen = {}
        with mock.patch.dict(os.environ, {'ANTHROPIC_API_KEY': 'sk-test', 'SB_INTERNAL': '1', 'LANG': ''}), \
                mock.patch.object(self.sb, 'IS_WIN', False), mock.patch.object(self.sb, '_claude_exe', lambda: '/x/claude'):
            rc = self.sb.run_term('term c03ef0d9', isatty=lambda: True, execve=lambda p, a, e: seen.update(p=p, a=a, e=e))
        self.assertEqual(rc, 0)
        self.assertEqual((seen['p'], seen['a']), ('/x/claude', ['/x/claude', 'attach', 'c03ef0d9']))
        self.assertNotIn('ANTHROPIC_API_KEY', seen['e'])   # bills the plan login, like every session Switchboard starts
        self.assertNotIn('SB_INTERNAL', seen['e'])         # its hooks run: it is a session you drive
        self.assertEqual(seen['e']['COLORTERM'], 'truecolor')
        self.assertEqual(seen['e']['LANG'], 'en_US.UTF-8')

    def test_windows_runs_it_on_the_console_and_returns_its_code(self):
        calls = []

        def run(argv, **kw):
            calls.append((argv, kw))
            return mock.Mock(returncode=3)
        with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.object(self.sb, '_claude_exe', lambda: 'C:/claude.exe'):
            rc = self.sb.run_term('term c03ef0d9', isatty=lambda: True, run=run)
        self.assertEqual(rc, 3)
        argv, kw = calls[0]
        self.assertEqual(argv, ['C:/claude.exe', 'attach', 'c03ef0d9'])
        self.assertNotIn('stdin', kw)   # inherited console, nothing redirected
        self.assertNotIn('stdout', kw)

    def test_unix_runs_attach_under_the_watch(self):
        seen = {}
        with mock.patch.object(self.sb, 'IS_WIN', False), mock.patch.object(self.sb, '_claude_exe', lambda: '/x/claude'):
            rc = self.sb.run_term('term c03ef0d9', isatty=lambda: True, watch=lambda a, e: seen.update(a=a) or 0)
        self.assertEqual(rc, 0)
        self.assertEqual(seen['a'], ['/x/claude', 'attach', 'c03ef0d9'])

    @unittest.skipIf(os.name == 'nt', 'Windows runs attach on the console, with nothing watching it')
    def test_leaving_the_chat_closes_the_agent_list_and_says_so(self):
        """`exit` in the chat: Claude Code opens `claude agents` under attach. It is closed, and the tab goes."""
        class Proc:
            pid, waits, killed = 4242, 0, False

            def wait(self, timeout=None):
                self.waits += 1
                if self.waits < 3:
                    raise self_sb.subprocess.TimeoutExpired('claude', timeout)
                return -15

            def kill(self):
                self.killed = True
        self_sb = self.sb
        proc, polls, killed = Proc(), [], []
        lists = iter([[], [777]])

        def children(pid):
            polls.append(pid)
            return next(lists)
        with mock.patch.object(self.sb.os, 'kill', lambda pid, sig: killed.append(pid)):
            rc = self.sb.attach_watch(['/x/claude', 'attach', 'c03ef0d9'], {}, popen=lambda a, **kw: proc,
                                      children=children, poll=0)
        self.assertEqual(rc, self.sb.TERM_LEFT)
        self.assertEqual(polls, [4242, 4242])
        self.assertEqual(killed, [777])

    @unittest.skipIf(os.name == 'nt', 'Windows runs attach on the console, with nothing watching it')
    def test_any_other_end_passes_its_code_back(self):
        proc = mock.Mock(pid=1)
        proc.wait.return_value = 0
        rc = self.sb.attach_watch(['/x/claude', 'attach', 'c03ef0d9'], {}, popen=lambda a, **kw: proc,
                                  children=self.fail, poll=0)
        self.assertEqual(rc, 0)
        proc.wait.return_value = -9
        self.assertEqual(self.sb.attach_watch(['c'], {}, popen=lambda a, **kw: proc, children=self.fail, poll=0), 137)

    @unittest.skipIf(os.name == 'nt', 'Windows closes the console, which ends what runs in it')
    def test_a_sign_in_told_to_go_ends_even_when_it_wants_to_stay(self):
        """The tab closed or the link dropped: what runs under it is told, and ended when it doesn't listen."""
        import signal, sys, threading, time
        stays = 'import signal,time; signal.signal(signal.SIGHUP, signal.SIG_IGN); print("up", flush=True); time.sleep(60)'
        for gone_s, ends in ((0.2, 137), (None, 0)):
            code = stays if gone_s else 'import signal,sys,time; signal.signal(signal.SIGHUP, lambda *a: sys.exit(0)); print("up", flush=True); time.sleep(60)'
            r, w = os.pipe()

            def popen(argv, **kw):
                return self.sb.subprocess.Popen(argv, stdout=w, **kw)

            def close():
                os.read(r, 10)  # it is up
                os.kill(os.getpid(), signal.SIGHUP)
            threading.Thread(target=close, daemon=True).start()
            began = time.monotonic()
            self.assertEqual(self.sb.attach_watch([sys.executable, '-c', code], dict(os.environ), popen=popen, children=lambda pid: (),
                                                  poll=0.05, gone_s=gone_s), ends)
            self.assertLess(time.monotonic() - began, 20)
            os.close(r)
            os.close(w)

    @unittest.skipIf(os.name == 'nt', 'Windows closes the console, which ends what runs in it')
    def test_only_a_sign_in_or_out_is_cut_short(self):
        import io
        got = {}
        for action in ('login', 'logout', 'install', 'update'):
            with mock.patch.object(self.sb, 'attach_watch', side_effect=lambda *a, **kw: got.update({action: kw['gone_s']}) or 0):
                self.sb._term_run(action, 'codex', ['x'], {}, None, None, io.StringIO())
        self.assertEqual(got, {'login': self.sb.GONE_S, 'logout': self.sb.GONE_S, 'install': None, 'update': None})

    def test_only_claude_agents_counts_as_the_agent_list(self):
        def run(argv, **kw):
            if argv[0] == 'pgrep':
                return mock.Mock(stdout='11\n12\n13\n14\n')
            return mock.Mock(stdout='11 /Users/you/.local/bin/claude agents --settings x\n12 /bin/zsh -c agents\n'
                                    '13 /usr/bin/python3 x agents\n14 node /usr/lib/node_modules/@anthropic-ai/claude-code/cli.js agents\n')
        with mock.patch.object(self.sb.subprocess, 'run', run):
            self.assertEqual(self.sb.agent_view_children(10), [11, 14])
        with mock.patch.object(self.sb.subprocess, 'run', lambda argv, **kw: mock.Mock(stdout='')):
            self.assertEqual(self.sb.agent_view_children(10), [])

    def test_refusals(self):
        err = io.StringIO()
        with mock.patch.object(sys, 'stderr', err):
            self.assertEqual(self.sb.run_term('term nope', isatty=lambda: True, execve=self.fail), 2)
            self.assertEqual(self.sb.run_term('term c03ef0d9', isatty=lambda: False, execve=self.fail), 2)
        self.assertIn('not a background session id', err.getvalue())
        self.assertIn('needs ssh -t', err.getvalue())

    def test_a_missing_claude_says_so(self):
        def gone(*a):
            raise FileNotFoundError(2, 'No such file or directory')
        err = io.StringIO()
        with mock.patch.object(sys, 'stderr', err), mock.patch.object(self.sb, 'IS_WIN', False):
            self.assertEqual(self.sb.run_term('term c03ef0d9', isatty=lambda: True, execve=gone), 127)
        self.assertIn("couldn't start Claude Code", err.getvalue())

    def test_busy_attach_in_a_private_terminal(self):
        import threading
        sid = 'aaaaaaaa-1111-2222-3333-444444444444'
        bg = 'c03ef0d9'
        path = Path(self.tmp) / 'messages.jsonl'
        for text in ('review /this', '1. Review the plan', 'one\ntwo\tthree', 'look @/work/screen.png', 'long ' * 3500):
            with self.subTest(text=text[:12]):
                path.write_bytes(b'')
                read, output = os.pipe()
                keys, write = os.pipe()
                seen = []
                paste = b'\x1b[200~' + text.replace('\n', '\r').encode() + b'\x1b[201~'

                def draw(value):
                    frame = '\x1b[?2004h\x1b[2J\x1b[HWorking\r\n────────\r\n❯ ' + value + '\x1b(B\r\n────────\r\n  ? for shortcuts'
                    self.sb._win_codex_input(output, frame.encode())

                def terminal():
                    try:
                        draw('')
                        data = b''
                        while len(data) < len(paste):
                            piece = os.read(keys, 4096)
                            if not piece:
                                return
                            data += piece
                        seen.append(data)
                        draw('[Pasted text #1 +2 lines]' if len(text) > 100 else text.replace('\n', '\r\n  '))
                        seen.append(os.read(keys, 1))
                        path.write_text(json.dumps({'type': 'user', 'sessionId': sid, 'message': {'content': text}}) + '\n')
                        draw('')
                        seen.append(os.read(keys, 1))  # detach, no extra key
                    finally:
                        os.close(output)
                        os.close(keys)

                t = threading.Thread(target=terminal, daemon=True)
                t.start()
                out = io.StringIO()
                with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.object(self.sb, '_claude_exe', return_value='claude'), \
                        mock.patch.object(self.sb, '_win_codex_console', return_value=(read, write, None, None)) as console, \
                        mock.patch.object(sys, 'stdin', io.StringIO(json.dumps([sid, bg, text, str(path)]))), \
                        mock.patch.object(sys, 'stdout', out):
                    result = self.sb._attach_worker()
                t.join(5)
                os.close(read)
                self.assertEqual(result, 'sent')
                console.assert_called_once_with(['claude', 'attach', bg])
                self.assertEqual(seen, [paste, b'\r', b''])
                self.assertEqual(out.getvalue(), 'enter\n')

    @unittest.skipIf(os.name == 'nt', 'Unix PTY')
    def test_busy_attach_with_a_real_pty_and_a_stand_in_cli(self):
        path = Path(self.tmp) / 'chat.jsonl'
        path.write_bytes(b'')
        text = 'first\nsecond'
        script = r"""
import json, os, sys, tty
tty.setraw(0)
frame = '\x1b[?2004h\x1b[2J\x1b[H────────\r\n❯ {}\r\n────────\r\n  ? for shortcuts'
def paint(words):
    os.write(1, frame.format(words).encode())
def take(want):
    got = b''
    while len(got) < len(want):
        piece = os.read(0, len(want) - len(got))
        if not piece:
            sys.exit(2)
        got += piece
    if got != want:
        sys.exit(3)
paint('')
take(b'\x1b[200~first\rsecond\x1b[201~')
paint('first\r\n  second')
take(b'\r')
with open(sys.argv[1], 'a') as f:
    f.write(json.dumps(dict(type='queue-operation', operation='enqueue', content='first\nsecond')) + '\n')
paint('')
os.read(0, 1)
"""
        argv = [sys.executable, '-c', script, str(path)]
        data = json.dumps(['sid', 'c03ef0d9', text, str(path)])
        with mock.patch.object(self.sb, 'attach_argv', return_value=argv), \
                mock.patch.object(sys, 'stdin', io.StringIO(data)), mock.patch.object(sys, 'stdout', io.StringIO()):
            self.assertEqual(self.sb._attach_worker(), 'sent')

    def test_busy_box_rejects_a_menu_draft_and_incomplete_redraw(self):
        view = self.sb._AttachScreen()
        frame = '──────\r\n❯ {}\r\n──────\r\n  ? for shortcuts'
        for text, expected in (('draft', 'draft'), ('你好 世界', '你好 世界'), ('1. Yes', None), ('', '')):
            raw = ('\x1b[?2004h\x1b[H\x1b[2J' + frame.format(text)).encode()
            for byte in raw:
                view.feed(bytes([byte]))
            self.assertEqual(view.box(), expected)
        view.feed(b'\x1b[?2026h')
        self.assertIsNone(view.box())
        view.feed(b'\x1b[?2026l\r\n  Enter to confirm')
        self.assertIsNone(view.box())

    def test_a_message_claude_suggests_is_no_draft(self):
        # (the box of a real chat of 2.1.358: a message waited for it as for a person's draft, for as long as it was there)
        line, under = '\x1b[0;38;2;136;136;136m' + '─' * 40, '\x1b[0;38;2;255;193;7m  ⏵⏵ auto mode on'
        for box, seen in (('\x1b[2mGive me a status report.', ''), ('\x1b[2mFix it, then\r\n  run the tests', ''),
                          ('\x1b[7mG\x1b[27;2mive me a status report.', ''), ('\x1b[38;5;2mmade up', 'made up'),
                          ('\x1b[38;2;2;2;2mmade up', 'made up'), ('\x1b[7mm\x1b[27made up', 'made up'), ('\x1b[7mm\x1b[27m', 'm'),
                          ('/model \x1b[2m[name]', '/model [name]'), ('\x1b[2mold\x1b[22m\x1b[3Gnew', 'new'),
                          ('\x1b[2m[Pasted text #1 +3 lines]', '[Pasted text #1 +3 lines]')):
            with self.subTest(box=box):
                view = self.sb._AttachScreen()
                raw = f'\x1b[?2004h\x1b[H\x1b[2J{line}\r\n\x1b[m❯\xa0{box}\r\n{line}\r\n{under}'.encode()
                for byte in raw:
                    view.feed(bytes([byte]))
                self.assertEqual((view.box(), view.look()), (seen, ('box', seen)))
        # as it scrolls, and over it what we pasted
        view = self.sb._AttachScreen()
        view.feed(f'\x1b[?2004h\x1b[47;1H{line}\r\n\x1b[m❯ \x1b[2mDo it\r\n{line}\r\n{under}\r\n  one more row'.encode())
        self.assertEqual(view.box(), '')
        view.feed('\x1b[47;3H\x1b[0mhello'.encode())
        self.assertEqual(view.box('hello'), 'hello')

    def test_running_agents_under_the_box_do_not_hold_a_message(self):
        # (a real screen of 2.1.358: a message from the phone waited for as long as an agent ran)
        top = ('\x1b[?2004h\x1b[H\x1b[2J──────────── Photos ─\r\n❯ \r\n\r\n──────────────\r\n   warm 60m  Opus\r\n'
               '   fresh → /clear\r\n  ⏵⏵ auto mode on · 3 background tasks\r\n\r\n')
        for agents, expected in (('', ''), ('  ⏺ main', ''), ('  ⏺ main\r\n  ◯ general-purpose  Reading  21m 35s', ''),
                                 ('  ● main\r\n  ○ Explore', ''), ('  ⏺ main\r\n  ◯ Explore\r\n  ◯ Plan\r\n  ◯ fork', ''),
                                 ('  ◯ main\r\n  ⏺ general-purpose  21m', None),  # its box, not the chat's
                                 ('  ⏺ main\r\n❯ ◯ general-purpose  21m', None), ('  ⏺ main\r\n  ◯ Plan\r\n  Enter to view', None),
                                 ('  ⏺ main\r\n  Pick one\r\n  Photos', None)):
            with self.subTest(agents=agents):
                view = self.sb._AttachScreen()
                view.feed((top + agents).encode())
                self.assertEqual(view.box(), expected)

    SCREENS = dict(  # rows of real screens of 2.1.358, without what was said in them
        help='──────── ok ─\n❯ \n────────\n  ! for shell mode      esc twice to clear input       ctrl+shift+_ to undo\n'
             '  / for commands        shift+tab to cycle modes       ctrl+v to paste images\n  @ for file paths      ctrl+o to see full transcript\n'
             '  question              backslash (\\) then enter to    ctrl+g to edit in',
        history='─── History 1/2 ────────\n❯ first message\n────────\n  ⏵⏵ auto mode on (shift+tab to cycle)',
        shell='──────── ok ─\n! {}\n────────\n  ! for shell mode',
        slash='  ❯ /model        Switch model\n    /mobile       Show QR code\n────────\n❯ /mo\n────────\n  ⏵⏵ auto mode on (shift+tab to cycle)',
        numbered='────────\n❯ 1. buy milk\n────────\n  ⏸ manual mode on · ← for agents',
        stashed='             ◐ medium · /effort · draft stashed\n──────── ok ─\n❯ {}\n────────\n  ⏵⏵ auto mode on (shift+tab to cycle)',
        transcript='❯ first message\n⏺ OK\n────────\n  Showing detailed transcript · ctrl+…verbose',
        agent='──────── Look at part 1 ─\n❯ Message @general-purpose…\n────────\n  ⏵⏵ accept edits on · esc to stop · ↓ to manage\n  ◯ main\n'
              '  ⏺ general-purpose  Look at part 1   8s · ↑ 10 tokens\n  ◯ general-purpose  Look at part 2   8s · ↑ 10 tokens\n  ↓ 3 more',
        agent_list='──────── Look at part 1 ─\n❯ Message @general-purpose…\n────────\n  ↑/↓ to select\n{}◯ main\n{}⏺ general-purpose  Look at part 1   8s',
        main_list='──────── ok ─\n❯ {}\n────────\n  enter to view · x to stop\n  ⏺ main\n❯ ◯ general-purpose  Look at part 1   8s',
        permission='────────\n Bash command\n made up\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n tab to amend · esc to cancel',
        question='────────\n  Ask · Pick\n  Which one?\n  ❯ 1. [ ] One\n    2. [ ] Two\n       Submit\n  space to toggle · esc to cancel',
        shells='────────\n  Background\n  2 shells\n  ❯ ⏺ sleep 901   running\n    ⏺ sleep 900   running\n  ↑/↓ to navigate · x to stop · enter to view · esc to close',
        models='────────\n  Select model\n  Switch between models.\n  ❯ 1. Default (recommended) ✔\n    2. Opus\n  Enter to confirm · Esc to cancel',
        question_one='────────\n ☐ Pick\n Which one?\n ❯ 1. One\n   2. Two\n   3. Type something.\n Enter to select · ↑/↓ to navigate · Esc to cancel',
        search='  ❯ 4s ago   first message\n  ⌕ Filter history…\n  ↑/↓ to navigate · ctrl+s to change scope · enter to use · esc to cancel')

    def view_of(self, name, *words):
        view = self.sb._AttachScreen()
        view.feed(('\x1b[?2004h\x1b[H\x1b[2J* Done\r\n' + self.SCREENS[name].format(*words).replace('\n', '\r\n')).encode())
        return view

    def test_what_stands_in_the_way_of_a_message(self):
        for name, words, seen in (
                ('help', (), ('box', '')), ('history', (), ('box', 'first message')), ('shell', ('',), ('shell', '')),
                ('shell', ('ls',), ('shell', 'ls')), ('slash', (), ('box', '/mo')), ('numbered', (), ('box', '1. buy milk')),
                ('transcript', (), ('transcript', '')), ('agent', (), ('agent', '')), ('agent_list', ('❯ ', '  '), ('list', 0)),
                ('agent_list', ('  ', '❯ '), ('list', 1)), ('main_list', ('',), ('list', 1)), ('permission', (), ('other', '')),
                ('question', (), ('other', '')), ('shells', (), ('other', '')), ('search', (), ('other', ''))):
            with self.subTest(name=name, words=words):
                view = self.view_of(name, *words)
                self.assertEqual(view.look(), seen)
                self.assertRegex(view.marks(), r'^\d+ rows,( [^b-zA-Z\d])+$')
        self.assertIsNone(self.view_of('numbered').box())  # maybe a choice: only _attach_clear puts it away
        self.assertTrue(self.view_of('stashed', '').stashed())
        self.assertFalse(self.view_of('history').stashed())

    def clear(self, *steps, keys=True, question=False, close=False):
        """_attach_clear against screens that follow each other, one for each key. Returns its answer, the keys and the seconds."""
        now, pressed, steps = [0.0], [], [self.view_of(*s) for s in steps]
        view = steps.pop(0)

        def wait(seconds):
            now[0] += seconds

        def write(key):
            pressed.append(key)
            if steps:
                view.rows = steps.pop(0).rows
        with mock.patch.object(self.sb, '_attach_question', return_value=question):
            why = self.sb._attach_clear('sid', 'hello', view, wait, write, keys, clock=lambda: now[0], close=close)
        return why, pressed, now[0]

    def test_a_draft_or_another_page_makes_room_for_a_message(self):
        up, down = b'\x1b[A', b'\x1b[B'
        on = ('stashed', '')
        for steps, keys in (([on], []), ([('help',)], []), ([('stashed', 'hello')], []), ([('history',), on], [b'\x13']), ([('slash',), on], [b'\x13']),
                            ([('numbered',), on], [b'\x13']), ([('shell', 'ls'), on], [b'\x13']), ([('shell', ''), on], [b'\x7f']),
                            ([('transcript',), on], [b'\x0f']), ([('main_list', ''), on], [up]),
                            ([('agent',), ('agent_list', '  ', '❯ '), ('agent_list', '❯ ', '  '), ('main_list', ''), on], [down, up, b'\r', up])):
            with self.subTest(steps=steps):
                why, pressed, _ = self.clear(*steps)
                self.assertEqual((why, pressed), (None, keys))

    def test_nothing_is_pressed_in_a_menu_or_a_question(self):
        for name in ('permission', 'question', 'shells', 'search'):
            self.assertEqual(self.clear((name,))[:2], ('menu', []))
        self.assertEqual(self.clear(('history',), question=True)[:2], ('question', []))
        self.assertEqual(self.clear(('stashed', 'another draft'))[:2], ('draft', []))  # Claude Code keeps only one
        self.assertEqual(self.clear(('history',), keys=False)[:2], ('draft', []))  # Ctrl+S does something else there
        self.assertEqual(self.clear(('history',))[:2], ('draft', [b'\x13']))  # it did nothing

    def test_a_menu_left_open_may_be_closed_but_never_a_question(self):
        esc, on = b'\x1b', ('stashed', '')
        for name in ('shells', 'search', 'models'):
            self.assertEqual(self.clear((name,), on, close=True)[:2], (None, [esc]))
            why, pressed, took = self.clear((name,), close=True)  # it did nothing: once is enough
            self.assertEqual((why, pressed), ('menu', [esc]))
            self.assertLess(took, self.sb.ATTACH_PASTE)
        self.assertEqual(self.clear(('shells',), ('history',), on, close=True)[:2], (None, [esc, b'\x13']))
        for name in ('permission', 'question', 'question_one'):
            self.assertEqual(self.clear((name,), close=True)[:2], ('menu', []))
        self.assertEqual(self.clear(('shells',), close=True, question=True)[:2], ('menu', []))

    def test_enter_for_the_list_of_agents_looks_again_first(self):
        # (a permission that opened in that instant must not be answered)
        now, pressed, view = [0.0], [], self.view_of('agent_list', '❯ ', '  ')

        def wait(seconds):
            now[0] += seconds
            if seconds == 0.02:
                view.rows = self.view_of('permission').rows
        with mock.patch.object(self.sb, '_attach_question', return_value=False):
            why = self.sb._attach_clear('sid', 'hello', view, wait, pressed.append, clock=lambda: now[0])
        self.assertEqual((why, pressed), ('menu', []))

    def test_a_try_ends_before_anyone_gives_up_on_it(self):
        sb = self.sb
        now, n, view = [0.0], [0], self.view_of('history')

        def wait(seconds):  # somebody types without a pause
            now[0] += seconds
            n[0] += 1
            view.rows = self.view_of('stashed', 'a' * (n[0] % 90 + 1)).rows
        with mock.patch.object(sb, '_attach_question', return_value=False):
            self.assertEqual(sb._attach_clear('sid', 'hello', view, wait, self.fail, clock=lambda: now[0]), 'typing')
        self.assertLess(now[0], sb.ATTACH_CLEAR + 0.2)
        self.assertLess(sb.ATTACH_CLEAR, sb.ATTACH_PASTE)
        self.assertLessEqual(sb.ATTACH_PASTE + 14 + 1.3 + 2.5, sb.ATTACH_END)  # the transcript, the draft back, leaving
        self.assertLess(sb.ATTACH_LIST + sb.ATTACH_END, 40)  # the server's _call
        self.assertLess(sb.ATTACH_LIST + sb.ATTACH_END, 60)  # the lock

    def test_a_slow_chat_list_makes_no_try(self):
        sid = 'aaaaaaaa-1111-2222-3333-444444444444'
        row = dict(sessionId=sid, kind='background', status='idle', id='c03ef0d9')
        said = {}
        with mock.patch.object(self.sb, 'ATTACH_LIST', -1), mock.patch.object(self.sb.subprocess, 'run') as run:
            self.assertEqual(self.sb._busy_send(sid, 'Hello', lambda: [row], said), 'later')
        self.assertEqual(said, {'why': 'slow'})
        run.assert_not_called()

    def test_busy_attach_does_not_submit_a_different_draft_with_the_same_letters(self):
        same = self.sb._same_draft
        self.assertTrue(same('look at\nthis verylong\nword', 'look at this  verylongword'))  # as the box wraps it
        self.assertFalse(same('now\nhere it is', 'now here it was'))
        for draft in ('he llo', 'hello there'):
            out = []
            with mock.patch.object(self.sb, '_attach_question', return_value=False):
                result = self.sb._attach_submit('sid', 'hello', io.BytesIO(), mock.Mock(return_value=draft),
                                                out.append, self.fail)
            self.assertEqual((result, out), ('later', []))

    def test_our_own_paste_goes_out_however_the_box_draws_it(self):
        class Entered(Exception):
            pass
        for text, drawn in (('Cafe\u0301 now', 'Cafe now'), ('नमस्ते', 'नमसत'), ('Ship it \u2764\ufe0f now', 'Ship it \u2764  now'),
                            ('long word', 'long\nword'), ('ab', 'a b')):
            out = []
            with mock.patch.object(self.sb, '_attach_question', return_value=False), self.assertRaises(Entered):
                self.sb._attach_submit('sid', text, io.BytesIO(), mock.Mock(side_effect=['', drawn]), out.append,
                                       mock.Mock(side_effect=Entered))
            self.assertEqual(out, [b'\x1b[200~' + text.encode() + b'\x1b[201~'])
        self.assertTrue(self.sb._same_draft('नमसत', 'नमस्ते'))

    def test_a_message_that_is_only_a_picture_goes_in(self):
        """#1112: Claude Code shows a picture's path as [Image #1] in its box."""
        def run(text, frames, said, questions=(False, False)):
            out, old = [], io.BytesIO()

            def write(b):
                out.append(b)
                if b == b'\r':
                    old.write(json.dumps(dict(type='user', message=dict(content=[dict(type='text', text=said), dict(type='image')]))).encode() + b'\n')
                    old.seek(0)
            with mock.patch.object(self.sb, '_attach_question', side_effect=questions):
                got = self.sb._attach_submit('sid', text, old, mock.Mock(side_effect=frames), write, lambda: None, clock=mock.Mock(side_effect=[0, 15]))
            return got, out.count(b'\r')
        two = '/up/a.png /up/b c.JPG'
        self.assertEqual(run('/up/a.png', ['', '[Image #1]'], '[Image #1]'), ('sent', 1))
        self.assertEqual(run(two, ['', '[Image #4] [Image #5]'], '[Image #4] [Image #5]'), ('sent', 1))
        self.assertEqual(run('/up/a.png', ['', '[Image #2]'], '[Image #1]'), ('unclear', 1))  # another picture's
        self.assertEqual(run('/up/a.png', ['', '[Image #1]'], '', [False, True]), ('later', 0))  # a question came
        for text, shown in ((two, '[Image #4]'), ('/up/a.png', '[Image #1] [Image #2]'), ('/up/a.png', '[Image #1] and more'),
                            ('look at a.png', '[Image #1]'), ('hello', '[Image #1]')):
            self.assertEqual(run(text, ['', shown], ''), ('later', 0), (text, shown))
        self.assertEqual(run('/up/a.png', ['[Image #1]'], ''), ('later', 0))  # somebody's own picture

    def test_a_tab_is_drawn_as_a_space(self):
        view = self.sb._AttachScreen()
        view.feed('\x1b[?2004h──────\r\n❯ two\tthree\r\n──────'.encode())
        self.assertTrue(self.sb._same_draft(view.box(), 'two\tthree'))
        self.assertFalse(self.sb._same_draft(view.box(), 'twothree'))

    def test_busy_attach_never_answers_a_question_or_retypes_after_enter(self):
        for frames, questions, expected, writes in (
                (['draft'], [], 'later', 0), ([None], [], 'later', 0),
                ([''], [True], 'later', 0), (['', 'hello'], [False, True], 'later', 1),
                (['', None], [False], 'later', 1), (['hello', None], [False, False], 'unclear', 1), (['', 'hello', None], [False, False], 'unclear', 2),
                (['', 'hello', ''], [False, False], 'unclear', 2)):
            with self.subTest(frames=frames, questions=questions):
                out = []
                old = io.BytesIO(b'{"type":"user","message":{"content":"hello"}}\n')
                with mock.patch.object(self.sb, '_attach_question', side_effect=questions):
                    result = self.sb._attach_submit('sid', 'hello', old, mock.Mock(side_effect=frames),
                                                    out.append, lambda: None, clock=mock.Mock(side_effect=[0, 15]))
                self.assertEqual((result, len(out)), (expected, writes))
                self.assertEqual(out.count(b'\r'), int(result == 'unclear'))

    def test_on_windows_the_open_view_comes_back_after_a_message_was_typed_into_its_chat(self):
        sb, runs = self.sb, []

        def closes(*a, **kw):  # the first time by a message, then by the person
            runs.append(a)
            if len(runs) == 1:
                sb._view_mark('c03ef0d9', time.time())
                threading.Timer(0.3, sb._view_mark, ['c03ef0d9'], {'end': time.time() + 0.3}).start()
            else:
                sb._view_mark('c03ef0d9', time.time() - 20, time.time() - 10)
            return mock.Mock(returncode=7)
        with mock.patch.object(sb, 'IS_WIN', True), mock.patch.object(sb, 'attach_argv', return_value=['claude']), \
                mock.patch.object(sb, 'attach_env', return_value={}), mock.patch.object(sb, 'codex_run_get', return_value=None):
            self.assertEqual(sb.run_term('term c03ef0d9', isatty=lambda: True, run=closes), 7)
        self.assertEqual(len(runs), 2)
        now = [1000.0]
        step = lambda s: now.__setitem__(0, now[0] + s)
        sb._view_mark('c03ef0d9', 990.0)  # the one that typed was ended by something else and never said it was over
        self.assertFalse(sb._view_taken('c03ef0d9', step, lambda: now[0]))
        self.assertFalse(sb._view_taken('0badc0de', step, lambda: now[0]))

    def test_busy_rpc_attaches_to_a_busy_background_chat_also_with_a_view_open(self):
        sid = 'aaaaaaaa-1111-2222-3333-444444444444'
        row = dict(sessionId=sid, kind='background', status='busy', id='c03ef0d9', account='work')
        req = dict(verb='busy_send', sid=sid, text='Hello')
        with mock.patch.object(self.sb, 'claude_procs', return_value={}), \
                mock.patch.object(self.sb, 'find_session', return_value=('chat.jsonl', {})), \
                mock.patch.object(self.sb, 'attach_env', return_value={}) as env, \
                mock.patch.object(self.sb, 'attached', return_value=True), \
                mock.patch.object(self.sb.subprocess, 'run') as run:
            for change, expected in (({'status': 'waiting', 'state': 'blocked'}, 'later'), ({'state': 'blocked'}, 'later'),
                                     ({'kind': 'interactive'}, 'queue')):
                self.assertEqual(self.sb.rpc(req, 100, agents=[dict(row, **change)])['delivery'], expected)
            run.assert_not_called()
            for text, asked in (('/compact', 0), ('!ls', 0), ('/Users/you/a photo.jpg look', 1)):
                run.reset_mock()
                run.return_value.stdout = b'later\n'
                self.assertEqual(self.sb.rpc(dict(req, text=text), 100, agents=[row])['delivery'], 'later' if asked else 'queue')
                self.assertEqual(run.call_count, asked)
            run.return_value.stdout = b'why draft 9 rows, a\nlater\n'
            self.assertEqual(self.sb.rpc(req, 100, agents=[row]), dict(ok=True, delivery='later', why='draft'))
            for reply, expected in ((b'queue\n', 'queue'), (b'later\n', 'later'), (b'enter\nqueue\n', 'unclear'), (b'enter\nsent\n', 'sent')):
                run.return_value.stdout = reply
                self.assertEqual(self.sb.rpc(req, 100, agents=[row])['delivery'], expected)
                self.assertNotIn('Hello', run.call_args.args[0])
                self.assertEqual(json.loads(run.call_args.kwargs['input'])[2], 'Hello')
            env.assert_called_with('work')
            state = self.sb.paths()['state']
            for p in state.glob('*.agreed'):
                p.unlink()
            for reply, left in ((b'why draft 9 rows, a\nlater\n', False), (b'enter\nsent\n', True)):  # past the cold chat guard, once
                run.return_value.stdout = reply
                self.sb.rpc(dict(req, text='Hello  there\nagain'), 100, agents=[row])
                self.assertEqual(bool(list(state.glob('*.agreed'))), left)
            tagged = '\n<pasted_content id="1">Hello there\nagain</pasted_content>\n'
            self.assertEqual([self.sb.agreed_take(tagged, time.time()) for _ in range(2)], [True, False])
            for state in ('done', 'blocked', 'failed'):  # blocked: its last answer ended in a question
                self.assertEqual(self.sb.rpc(req, 100, agents=[dict(row, status='idle', state=state)])['delivery'], 'sent')

    def test_main_routes_on_ssh_original_command(self):
        with mock.patch.dict(os.environ, {'SSH_ORIGINAL_COMMAND': 'term c03ef0d9'}), \
                mock.patch.object(self.sb, 'run_term', return_value=7) as rt:
            self.assertEqual(self.sb.main(['sb.py', 'rpc']), 7)
        rt.assert_called_once_with('term c03ef0d9')
        # no command, or any other command: the JSON RPC as before
        for env in ({}, {'SSH_ORIGINAL_COMMAND': 'ls -la'}):
            out = io.StringIO()
            with mock.patch.dict(os.environ, env), mock.patch.object(self.sb, 'run_term', side_effect=self.fail), \
                    mock.patch.object(sys, 'stdin', io.StringIO('{"verb": "nope"}')), mock.patch.object(sys, 'stdout', out):
                os.environ.pop('SSH_ORIGINAL_COMMAND', None) if not env else None
                self.assertEqual(self.sb.main(['sb.py', 'rpc']), 0)
            self.assertFalse(json.loads(out.getvalue())['ok'])


if __name__ == '__main__':
    unittest.main()
