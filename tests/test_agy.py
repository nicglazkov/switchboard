"""Antigravity on a computer: where agy is, its version, whether it's signed in, and the server's switch. Against tests/fake_acp.py."""
import contextlib, io, os, time, unittest
from pathlib import Path
from unittest import mock
from tests.test_acp_chats import ChatBase, WIN
from tests.test_rpc import RpcBase, NOW, fresh_sb

ME = 'antigravity'


def fake_models():
    import ast
    src = (Path(__file__).with_name('fake_acp.py')).read_text(encoding='utf-8')
    return next(ast.literal_eval(n.value) for n in ast.parse(src).body if isinstance(n, ast.Assign) and getattr(n.targets[0], 'id', None) == 'MODELS')


class FindTest(RpcBase):
    """Nothing is run here: what each agy says is made up."""

    def setUp(self):
        super().setUp()
        self.home = self.tmp / 'home'
        self.said, self.asked, self.real_version = {}, [], self.sb.agy_version
        for k, v in (('user_home', lambda: self.home), ('agy_version', lambda exe, run=None: self.asked.append(exe) or self.said.get(exe))):
            p = mock.patch.object(self.sb, k, v)
            p.start()
            self.addCleanup(p.stop)
        p = mock.patch.dict(os.environ, PATH=str(self.tmp / 'bin'), LOCALAPPDATA=str(self.home / 'AppData' / 'Local'))
        p.start()
        self.addCleanup(p.stop)
        for k in ('SB_AGY_EXE', 'SSH_CONNECTION', 'SSH_CLIENT'):  # the tests themselves may run over ssh
            os.environ.pop(k, None)
        self.own = str(self.sb._agy_own())

    def put(self, p, ver):
        p = Path(p)
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text('x')
        p.chmod(0o755)
        self.said[str(p)] = ver
        return str(p)

    def test_where_googles_installer_puts_it(self):
        self.assertEqual(self.sb.agy_find(NOW), (None, None))
        self.assertEqual(self.own, str(self.home / ('AppData/Local/agy/bin/agy.exe' if WIN else '.local/bin/agy')))
        self.put(self.own, '1.6.4')
        self.assertEqual(self.sb.agy_find(NOW), (self.own, '1.6.4'))

    def test_the_windows_place(self):
        with mock.patch.object(self.sb, 'IS_WIN', True):
            self.assertEqual(self.sb._agy_own(), self.home / 'AppData' / 'Local' / 'agy' / 'bin' / 'agy.exe')

    def test_the_editors_agy_on_path_is_not_it(self):
        other = self.put(self.tmp / 'bin' / ('agy.exe' if WIN else 'agy'), None)
        self.assertEqual(self.sb.agy_find(NOW), (None, None))
        self.assertEqual(self.asked, [other])
        self.put(self.own, '1.6.4')
        self.assertEqual(self.sb.agy_find(NOW)[0], self.own)

    def test_one_on_path_is_found(self):
        other = self.put(self.tmp / 'bin' / ('agy.exe' if WIN else 'agy'), '1.6.4')
        self.assertEqual(self.sb.agy_find(NOW), (other, '1.6.4'))

    def test_the_version_is_asked_once_until_the_file_changes(self):
        self.put(self.own, '1.5.27')
        for _ in range(3):
            self.assertEqual(self.sb.agy_wire(NOW)['state'], 'old')
        self.assertEqual(len(self.asked), 1)
        self.said[self.own] = '1.5.28'
        os.utime(self.own, (NOW, NOW))
        self.assertEqual(self.sb.agy_wire(NOW)['state'], 'ok')
        self.assertEqual(len(self.asked), 2)
        self.sb.agy_wire(NOW + self.sb.AGY_KEEP_S + 1)
        self.assertEqual(len(self.asked), 3)

    def test_one_that_does_not_run_is_here_but_no_good(self):
        self.put(self.own, None)
        w = self.sb.agy_wire(NOW)
        self.assertEqual((w['state'], w['version'], w['need']), ('missing', None, '1.5.28'))
        self.sb.option = lambda key: True
        self.assertTrue(self.sb.rpc({'verb': 'agent_install', 'agent': ME}, time.time(), agents=[])['ok'], 'so it can be installed again')


    @unittest.skipIf(WIN, 'macOS marks a download, and the paths in its scripts start with /')
    def test_the_mark_of_a_download_that_nobody_opened(self):
        real, wrapper, linked = self.tmp / 'cask' / 'antigravity', self.tmp / 'cask' / 'wrap' / 'agy', self.tmp / 'bin' / 'agy'
        wrapper.parent.mkdir(parents=True)
        linked.parent.mkdir(parents=True, exist_ok=True)
        real.write_bytes(bytes([0xcf, 0xfa]) + b'program')
        wrapper.write_text(f'#!/bin/bash\nAGY_CLI_DISABLE_AUTO_UPDATE="true" exec "{real}"  "$@"\n')  # as Homebrew writes it
        linked.write_text(wrapper.read_text())
        marks = {}
        with mock.patch.object(self.sb, 'ON_MAC', True), mock.patch.object(self.sb, '_mac_mark', lambda p: marks.get(os.path.basename(p))):
            for mark, held in ((None, False), ('0381;6b2ec774;;5C52D52A', True), ('03c1;6b2ec774;;5C52D52A', False), ('01c1;0;;', False), ('', True), ('odd', True)):
                marks['antigravity'] = mark
                self.assertEqual([self.sb._mac_held(str(p)) for p in (real, wrapper, linked)], [held] * 3, mark)
            self.assertTrue(self.sb._mac_held(str(self.tmp / 'gone')), 'when nobody can tell, it is not started')
            with mock.patch.object(self.sb, 'ON_MAC', False):
                self.assertFalse(self.sb._mac_held(str(real)))

    def test_one_that_macos_would_ask_about_is_never_started_by_itself(self):
        self.put(self.own, '1.6.4')
        self.sb.option = lambda key: True
        held, begun = [True], []
        with mock.patch.object(self.sb, '_mac_held', lambda exe: held[0]), mock.patch.object(self.sb, 'agy_look_soon', begun.append), \
                mock.patch.object(self.sb, 'agy_check'), mock.patch.object(self.sb, 'agy_models_look'):
            for _ in range(2):
                w = self.sb.agy_or_nothing(time.time())[ME]
                self.assertEqual((w['state'], w.get('held')), ('unknown', True))
            self.sb.agy_look()
            for go in (lambda: self.sb.agy_sure(time.time()), lambda: self.sb.agy_client('.')):
                with self.assertRaisesRegex(Exception, 'run agy once and choose Open'):
                    go()
            self.assertEqual((self.asked, begun), ([], []))
            again = lambda: self.sb.rpc({'verb': 'accounts', 'account': ME, 'refresh': True}, time.time(), agents=[])[ME]
            self.assertEqual(again()['state'], 'ok', 'a person asked')
            self.assertEqual((self.sb.agy_or_nothing(time.time() + self.sb.AGY_KEEP_S + 1)[ME]['state'], bool(begun)), ('ok', True), 'it ran, so it may')
            os.utime(self.own, (NOW, NOW))  # updated: it may ask again
            self.assertEqual(self.sb.agy_or_nothing(time.time())[ME].get('held'), True)
            held[0] = False  # opened by its owner
            self.sb.agy_look()
            self.assertEqual(self.sb.agy_or_nothing(time.time())[ME]['state'], 'ok')

    def test_a_stuck_one_never_holds_up_the_list(self):
        import subprocess
        self.put(self.own, None)
        real, begun = subprocess.Popen, []
        def popen(argv, **kw):
            begun.append(argv[-1])
            return mock.Mock()
        def stuck(exe, run=None):
            time.sleep(2)
        self.sb.option = lambda key: True
        with mock.patch.object(self.sb, 'agy_version', stuck), mock.patch.object(self.sb.subprocess, 'Popen', popen):
            t = time.monotonic()
            self.assertEqual([self.sb.agy_or_nothing(NOW + i)[ME]['state'] for i in range(3)], ['unknown'] * 3)
            self.assertLess(time.monotonic() - t, 1.5)
        self.assertEqual(begun, ['agy-look'], 'one at a time')
        self.assertIs(subprocess.Popen, real)
        self.said[self.own] = '1.6.4'
        self.sb.agy_look()  # what that process does
        with mock.patch.object(self.sb.subprocess, 'Popen', popen):
            w = lambda at: self.sb.agy_or_nothing(at)[ME]
            self.assertEqual(w(time.time())['version'], '1.6.4')
            self.assertEqual(len(begun), 1)
            self.assertEqual(w(time.time() + self.sb.AGY_KEEP_S + 1)['version'], '1.6.4', 'what was known stays while it looks')
            os.utime(self.own, (NOW, NOW))
            self.assertEqual(w(time.time() + self.sb.AGY_KEEP_S + 2)['version'], '1.6.4')
            self.assertEqual(len(begun), 2)

    def test_one_too_slow_at_first_is_unknown_until_check_again(self):
        self.put(self.own, None)
        self.sb.option = lambda key: True
        ask = lambda **req: self.sb.rpc(dict({'agent': ME}, **req), time.time(), agents=[])
        real, fast = self.sb.agy_version, []
        def slow(exe, run=None):
            if not fast:
                raise self.sb.AgyUnseen
            return real(exe)
        with mock.patch.object(self.sb, 'agy_version', slow), mock.patch.object(self.sb, 'agy_check'):
            self.sb.agy_look()
            self.assertEqual(self.sb.agy_or_nothing(time.time())[ME]['state'], 'unknown')
            r = ask(verb='accounts', account=ME, refresh=True)
            self.assertEqual((r['ok'], r[ME]['state'], r[ME]['version']), (True, 'unknown', None))
            for req in ({'verb': 'account_login', 'account': ME}, {'verb': 'agent_update'}):
                self.assertIn("hasn't answered", ask(**req)['error'])
            with self.assertRaises(ValueError) as e:
                self.sb.agy_sure(time.time())
            self.assertIn("hasn't answered", str(e.exception))
            self.assertTrue(ask(verb='agent_install')['ok'], 'one that never answers can be installed again')
            fast.append(1)
            self.said[self.own] = '1.6.4'
            self.assertEqual(ask(verb='accounts', account=ME)[ME]['state'], 'unknown', 'only a person has it asked at once')
            self.assertEqual(ask(verb='accounts', account=ME, refresh=True)[ME]['state'], 'ok')
            self.assertEqual(self.sb.agy_or_nothing(time.time())[ME]['state'], 'ok')

    def test_check_again_asks_one_that_did_not_run(self):
        self.put(self.own, None)
        self.sb.option = lambda key: True
        req = {'verb': 'accounts', 'agent': ME, 'account': ME, 'refresh': True}
        with mock.patch.object(self.sb, 'agy_check'):
            self.assertEqual(self.sb.rpc(req, time.time(), agents=[])[ME]['state'], 'missing')
            self.said[self.own] = '1.6.4'
            self.assertEqual(self.sb.rpc(req, time.time(), agents=[])[ME]['state'], 'ok')

    def test_only_no_answer_in_time_is_unknown(self):
        import subprocess
        def late(*a, **k):
            raise subprocess.TimeoutExpired('agy', 5)
        def gone(*a, **k):
            raise OSError('gone')
        self.assertRaises(self.sb.AgyUnseen, self.real_version, 'agy', late)
        self.assertIsNone(self.real_version('agy', gone))

    def test_one_that_says_nothing_for_once_keeps_its_version(self):
        self.put(self.own, '1.6.4')
        self.sb.agy_find(NOW)
        self.said[self.own] = None
        late = NOW + self.sb.AGY_KEEP_S + 1
        self.assertEqual(self.sb.agy_find(late)[1], '1.6.4')
        self.sb.agy_find(late + 1)
        self.assertEqual(len(self.asked), 2)
        self.sb.agy_find(late + self.sb.AGY_AGAIN_S + 1)
        self.assertEqual(len(self.asked), 3)

    def test_an_old_one_does_not_hide_a_new_one(self):
        self.put(self.own, '1.1.25')
        self.assertEqual(self.sb.agy_find(NOW), (self.own, '1.1.25'))
        new = self.put(self.tmp / 'bin' / ('agy.exe' if WIN else 'agy'), '1.6.4')
        self.assertEqual(self.sb.agy_find(NOW), (new, '1.6.4'))

    def test_what_install_and_update_run(self):
        self.sb.option = lambda key: True
        ask = lambda verb, **kw: self.sb.rpc(dict({'verb': verb, 'agent': ME}, **kw), time.time(), agents=[])
        self.assertFalse(ask('agent_update')['ok'])
        self.assertFalse(ask('agent_install', agent='gemini')['ok'])
        tok = ask('agent_install', method='; rm -rf x', command='x', name='x')['token']
        ran = []
        def go(argv, env=None, **kw):
            ran.append(argv)
            self.put(self.own, '1.6.4')
            return mock.Mock(returncode=0)
        out = io.StringIO()
        with mock.patch('sys.stderr', out):
            rc = self.sb.run_term(f'term {tok}', isatty=lambda: True, run=go, watch=lambda a, e: go(a).returncode)
        self.assertEqual((rc, len(ran)), (0, 1))
        self.assertRegex(ran[0][-1], r'^(set -o pipefail; curl -fsSL https://antigravity.google/cli/install.sh \| bash|irm https://antigravity.google/cli/install.ps1 \| iex)$')
        self.assertIn('This computer has Antigravity CLI 1.6.4', out.getvalue())
        self.assertFalse(ask('agent_install')['ok'], 'it is there now')
        self.assertTrue(ask('agent_update')['ok'])
        self.assertIn('Ctrl+C ends this', out.getvalue())
        self.assertEqual(self.sb.setup_argv(ME, 'update'), [self.own, 'update'])
        self.assertIsNone(self.sb.agy_signed()[0], 'nothing looked whether someone is signed in')

    @unittest.skipIf(WIN, 'Homebrew is for macOS and Linux')
    def test_one_from_homebrew_is_updated_by_it(self):
        real = self.put(self.tmp / 'brew' / 'Caskroom' / 'antigravity-cli' / '1.6.4' / 'agy', '1.6.4')
        (self.tmp / 'bin').mkdir()
        os.symlink(real, self.tmp / 'bin' / 'agy')
        self.said[str(self.tmp / 'bin' / 'agy')] = '1.6.4'
        self.assertEqual(self.sb.agy_wire(NOW)['brew'], 'brew upgrade --cask antigravity-cli')
        self.assertEqual(self.sb.setup_argv(ME, 'update'), [f'{self.tmp}/brew/bin/brew', 'upgrade', '--cask', 'antigravity-cli'])


class SetupTest(RpcBase):
    """Install and Update of Claude Code and Codex. What is on the computer is made up, and nothing is run."""

    def setUp(self):
        super().setUp()
        self.look = self.sb.setup_look
        self.have = {'claude': (None, None), 'codex': (None, None), ME: (None, None)}
        for k, v in (('setup_look', lambda agent, now=None, claude=None, again=False: self.have[agent]), ('IS_WIN', False)):
            p = mock.patch.object(self.sb, k, v)
            p.start()
            self.addCleanup(p.stop)

    def put(self, agent, path, ver):
        p = self.tmp / path
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text('x')
        self.have[agent] = (str(p), ver)
        return str(p)

    def ask(self, verb, **kw):
        return self.sb.rpc(dict({'verb': verb}, **kw), time.time(), agents=[])

    def argv(self, agent, action):
        a = self.sb.setup_argv(agent, action)
        return a and [os.path.basename(a[0]), *a[1:]]

    def test_each_installs_with_its_makers_own_command(self):
        self.assertEqual(self.argv('claude', 'install')[-1], 'set -o pipefail; curl -fsSL https://claude.ai/install.sh | bash')
        self.assertEqual(self.argv('codex', 'install')[-1], 'set -o pipefail; curl -fsSL https://chatgpt.com/codex/install.sh | sh')
        with mock.patch.object(self.sb, 'IS_WIN', True):
            self.assertEqual(self.sb.setup_argv('claude', 'install')[-1], 'irm https://claude.ai/install.ps1 | iex')
            self.assertEqual(self.sb.setup_argv('codex', 'install')[-1], 'irm https://chatgpt.com/codex/install.ps1 | iex')
            self.assertTrue(self.ask('agent_install', agent='codex')['ok'])
        self.assertIsNone(self.sb.setup_argv('claude', 'update'), 'there is none')

    @unittest.skipIf(WIN, 'paths of macOS and Linux')
    def test_each_is_updated_the_way_it_came(self):
        for agent, path, ver, want in (
                ('claude', '.local/share/claude/versions/2.1.300', '2.1.300', ['2.1.300', 'update']),
                ('claude', 'brew/Caskroom/claude-code@latest/2.1/claude', '2.1.300', ['brew', 'upgrade', '--cask', 'claude-code@latest']),
                ('codex', 'brew/Caskroom/codex/0.180.0/codex', '0.180.0', ['brew', 'upgrade', '--cask', 'codex']),
                ('codex', 'brew/Cellar/node/24/lib/node_modules/@openai/codex/bin/codex', '0.180.0', ['codex', 'update']),
                ('codex', '.nvm/versions/node/v24/bin/codex', '0.128.0', ['codex', 'update']),
                ('codex', 'old/codex', '0.127.9', None), ('codex', 'odd/codex', None, None)):
            self.put(agent, path, ver)
            self.assertEqual(self.argv(agent, 'update'), want, path)
        self.assertIn("couldn't start", self.ask('agent_update', agent='codex')['error'])
        self.put('codex', 'old/codex', '0.127.9')
        self.assertIn("can't update itself", self.ask('agent_update', agent='codex')['error'])

    def test_a_slow_codex_is_preferred_to_a_broken_one(self):
        sb = self.sb
        with mock.patch.dict(os.environ, SB_CODEX_EXE=''), mock.patch.object(sb, 'IS_WIN', True), \
                mock.patch.object(sb, '_codex_candidates', return_value=['bad.exe', 'slow.exe']), \
                mock.patch.object(sb, '_codex_held', return_value=False), mock.patch.object(sb, '_codex_probe', return_value=None), \
                mock.patch.dict(sb._CODEX_PROBE, {'slow.exe': (None, 0, 1, True)}, clear=True):
            self.assertEqual(sb.codex_exe(), 'slow.exe')

    def test_a_broken_listener_cannot_spin(self):
        listener = mock.Mock()
        listener.accept.side_effect = [OSError(), EOFError(), StopIteration()]
        with mock.patch.object(self.sb.time, 'sleep') as sleep, self.assertRaises(StopIteration):
            self.sb._win_codex_accept(listener, None)
        self.assertEqual(sleep.call_args_list, [mock.call(0.25), mock.call(0.25)])

    def test_linux_kind_uses_battery_then_graphical_session(self):
        sb = self.sb
        supplies, sessions = self.tmp / 'power', self.tmp / 'sessions'
        supplies.mkdir()
        sessions.mkdir()
        roots = {'/sys/class/power_supply': supplies, '/run/systemd/sessions': sessions}
        with mock.patch.object(sb, 'IS_WIN', False), mock.patch.object(sb.sys, 'platform', 'linux'), \
                mock.patch.object(sb, 'paths', return_value={'state': self.tmp}), \
                mock.patch.object(sb, 'Path', side_effect=roots.__getitem__), \
                mock.patch.object(sb, '_jdict', return_value={}), mock.patch.object(sb, '_jput'), \
                mock.patch.dict(os.environ, DISPLAY='', WAYLAND_DISPLAY=''):
            session = sessions / '1'
            session.write_text('TYPE=tty')
            self.assertEqual(sb.device_form(), 'server')
            session.write_text('TYPE=wayland')
            self.assertEqual(sb.device_form(), 'desktop')
            battery = supplies / 'BAT0'
            battery.mkdir()
            (battery / 'type').write_text('Battery')
            self.assertEqual(sb.device_form(), 'laptop')

    def test_an_unavailable_device_probe_waits_a_minute(self):
        sb = self.sb
        with mock.patch.object(sb, 'IS_WIN', True), mock.patch.object(sb, '_jdict', return_value={}), \
                mock.patch.object(sb, '_jput') as put, mock.patch('ctypes.windll', None, create=True):
            self.assertIsNone(sb.device_form())
            record = put.call_args.args[1]
            self.assertTrue(record['unknown'])
            sb._jdict.return_value = record
            self.assertIsNone(sb.device_form())
            put.assert_called_once()

    def test_codex_on_windows_is_found_where_its_installer_puts_it(self):
        d = self.tmp / 'Local' / 'Programs' / 'OpenAI' / 'Codex' / 'bin'
        d.mkdir(parents=True)
        (d / 'codex.exe').write_text('')
        with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.dict(os.environ, LOCALAPPDATA=str(self.tmp / 'Local')):
            self.assertIn(str(d / 'codex.exe'), self.sb._codex_candidates())
            with mock.patch.object(self.sb, 'setup_look', lambda agent, *a, **k: (str(d / 'codex.exe'), '0.180.0') if agent == 'codex' else (None, None)):
                said = self.sb.setup_or_nothing(time.time(), None)['agent_setup']['codex']
            self.assertEqual((said['version'], said['update']), ('0.180.0', 'codex update'))
        with mock.patch.object(self.sb, 'IS_WIN', False), mock.patch.dict(os.environ, LOCALAPPDATA=str(self.tmp / 'Local')):
            self.assertNotIn(str(d / 'codex.exe'), self.sb._codex_candidates())

    def test_an_older_standalone_codex_on_windows_says_what_to_do(self):
        d = self.tmp / 'Programs' / 'OpenAI' / 'Codex' / 'bin'
        d.mkdir(parents=True)
        attrs, real, exe = [0x10], os.lstat, str(d / 'codex.exe')
        said = [None, None]
        with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.dict(os.environ, LOCALAPPDATA=str(self.tmp)), \
                mock.patch.object(self.sb, 'setup_look', lambda agent, *a, **k: tuple(said) if agent == 'codex' else (None, None)), \
                mock.patch.object(self.sb.os, 'lstat', lambda p, **k: mock.Mock(st_file_attributes=attrs[0]) if p == d else real(p, **k)):
            row = lambda: self.sb.setup_or_nothing(time.time(), None)['agent_setup']['codex'].get('old_copy', False)
            (d / 'codex.exe').write_text('')
            self.assertFalse(row())
            (d / 'rg.exe').write_text('')
            for said[:] in ((exe, None), (exe, '0.125.0'), (exe, '0.130.0')):  # one that doesn't start, one without `codex update`, one with it
                self.assertTrue(row(), said)
                for verb in ('agent_install', 'agent_update') if said[1] else ('agent_install',):
                    self.assertIn('answer y', self.ask(verb, agent='codex')['error'], (verb, said))
            said[:] = (str(self.tmp / 'npm' / 'codex.cmd'), '0.180.0')  # another one works, and is updated its own way
            self.assertFalse(row())
            self.assertTrue(self.ask('agent_update', agent='codex')['ok'])
            said[:], attrs[0] = (exe, '0.180.0'), 0x410  # a junction: a current install
            self.assertFalse(row())
            self.assertTrue(self.ask('agent_update', agent='codex')['ok'])

    def test_one_from_winget(self):
        with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.object(self.sb.os.path, 'realpath', lambda p: os.sep.join(('C:', 'WinGet', 'Packages', 'claude.exe'))):
            self.assertEqual(self.sb.setup_argv('claude', 'update', ('claude.exe', '2.1.300')), ['winget', 'upgrade', '--exact', '--id', 'Anthropic.ClaudeCode'])

    def test_the_list_says_what_is_there(self):
        self.put('codex', 'x/codex', '0.180.0')
        r = self.sb.rpc({'verb': 'list'}, NOW, agents=[])  # also with Antigravity off
        self.assertEqual(r['agent_setup'], {'claude': {'here': False, 'version': None, 'update': None},
                                            'codex': {'here': True, 'version': '0.180.0', 'update': 'codex update'}})
        self.assertIn('agent_setup', r['features'])

    def test_a_claude_code_that_says_nothing_is_asked_once_for_a_list(self):
        asked = []
        with mock.patch.object(self.sb, 'setup_look', self.look), mock.patch.object(self.sb, '_claude_exe', return_value=__file__), \
                mock.patch.object(self.sb, 'codex_exe', return_value=None), mock.patch.object(self.sb, 'claude_version', lambda *a: asked.append(1)):
            r = self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        self.assertEqual((r['agent_setup']['claude'], len(asked)), ({'here': True, 'version': None, 'update': None}, 1))

    def test_a_key_set_for_every_program_is_told_and_never_shown(self):
        with mock.patch.object(self.sb, 'setup_look', self.look), mock.patch.dict(os.environ, ANTHROPIC_API_KEY='made-up-key'):
            r = self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        self.assertIs(r['agent_setup']['claude']['key_set'], True)
        self.assertNotIn('made-up-key', str(r))

    def test_a_codex_that_was_slow_once_is_asked_anew_at_the_click_and_after(self):
        import subprocess
        exe, said, ran = self.put('codex', 'x/codex', None), [], []
        def run(argv, **kw):
            ran.append(argv)
            if not said:
                raise subprocess.TimeoutExpired(argv, 15)
            return mock.Mock(returncode=said[0] is None, stdout=f'codex-cli {said[0]}')
        with mock.patch.object(self.sb, 'setup_look', self.look), mock.patch.object(self.sb, '_codex_candidates', return_value=[exe]), \
                mock.patch.object(self.sb.subprocess, 'run', run):
            t = time.time()
            there = lambda at: self.sb.setup_or_nothing(at, None)['agent_setup']['codex']['version']
            self.assertIsNone(there(t))
            self.assertTrue(self.ask('agent_install', agent='codex')['ok'])
            said.append('0.180.0')
            self.assertIn('already', self.ask('agent_install', agent='codex')['error'])
            self.assertEqual(there(time.time()), '0.180.0')
            # it was slow at the click, and works once the terminal is over
            said.clear()
            self.sb._CODEX_PROBE.clear()
            (self.sb.paths()['state'] / 'codex_version.json').unlink()
            self.assertIsNone(there(time.time()))
            out = io.StringIO()
            envs = []
            self.sb.setup_term({'agent': 'codex', 'action': 'install'}, watch=lambda argv, env: envs.append(env) or said.append('0.180.0') or 0, out=out)
            self.assertEqual(envs[0].get('CODEX_NON_INTERACTIVE'), '1', 'its installer asks nothing')
            self.assertNotIn('CODEX_NON_INTERACTIVE', os.environ)
            self.sb.setup_term({'agent': 'codex', 'action': 'update'}, watch=lambda argv, env: envs.append(env) or 0, out=out)
            self.assertEqual([e.get('CODEX_NON_INTERACTIVE') for e in envs], ['1', None], 'an update runs as before')
            self.assertIn('This computer has Codex 0.180.0', out.getvalue())

    def test_codex_on_windows_that_was_not_installed_says_why(self):
        d = self.tmp / 'Programs' / 'OpenAI' / 'Codex' / 'bin'
        d.mkdir(parents=True)
        real = os.lstat

        def end(code, ver=None):
            out = io.StringIO()
            run = lambda argv, **kw: self.have.update(codex=(str(d / 'codex.exe'), ver) if ver else (None, None)) or mock.Mock(returncode=code)
            self.have['codex'] = (None, None)
            got = self.sb.setup_term({'agent': 'codex', 'action': 'install'}, run=run, out=out)
            return got, out.getvalue().strip().splitlines()[-1]
        with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.dict(os.environ, LOCALAPPDATA=str(self.tmp), CODEX_INSTALL_DIR=''), \
                mock.patch.object(self.sb.socket, 'getaddrinfo', return_value=[]) as look, \
                mock.patch.object(self.sb.os, 'lstat', lambda p, **k: mock.Mock(st_file_attributes=0x10) if p == d else real(p, **k)):
            self.assertEqual(end(0, '0.180.0'), (0, 'Switchboard: This computer has Codex 0.180.0.'))
            code, said = end(0)
            self.assertEqual(code, 1, "the app must not say that it's installed")
            self.assertIn("Codex isn't on this computer", said)
            self.assertIn('You stopped it', end(130)[1])
            code, said = end(5)
            self.assertEqual(code, 5)
            self.assertIn('stopped with code 5', said)
            (d / 'notes.txt').write_text('')
            self.assertIn('other files in', end(1)[1])
            (d / 'codex.exe').write_text('')
            code, said = end(0)
            self.assertEqual(code, 1)
            self.assertIn("doesn't start", said)
            look.side_effect = OSError('no such host')
            self.assertIn('other files in', end(1)[1], 'behind a proxy the lookup fails too')
            for p in d.iterdir():
                p.unlink()
            self.assertIn('may not be able to reach chatgpt.com', end(1)[1])

    def test_a_codex_on_windows_that_is_slow_after_its_install_is_installed(self):
        import subprocess
        d, said = self.tmp / 'Programs' / 'OpenAI' / 'Codex' / 'bin', [None]

        def probe(argv, **kw):
            if said[0] is None:
                raise subprocess.TimeoutExpired(argv, 15)
            return mock.Mock(returncode=said[0], stdout='')

        def install(argv, **kw):
            d.mkdir(parents=True, exist_ok=True)
            (d / 'codex.exe').write_text('')
            return mock.Mock(returncode=0)
        with mock.patch.object(self.sb, 'setup_look', self.look), mock.patch.object(self.sb, 'IS_WIN', True), \
                mock.patch.dict(os.environ, LOCALAPPDATA=str(self.tmp), CODEX_INSTALL_DIR=''), mock.patch.object(self.sb.subprocess, 'run', probe):
            for said[0], code, text in ((None, 0, 'too slow to say its version. Press Check again'), (3, 1, "doesn't start")):
                out = io.StringIO()
                self.assertEqual(self.sb.setup_term({'agent': 'codex', 'action': 'install'}, run=install, out=out), code)
                self.assertIn(text, out.getvalue())

    def test_codex_on_windows_in_a_folder_of_the_persons_choice(self):
        usual, own = self.tmp / 'Programs' / 'OpenAI' / 'Codex' / 'bin', self.tmp / 'own'
        for d in (usual, own):
            d.mkdir(parents=True)
            (d / 'codex.exe').write_text('')
        (usual / 'rg.exe').write_text('')
        real = os.lstat
        mine = lambda: [p for p in self.sb._codex_candidates() if p.startswith(str(self.tmp))]
        with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.dict(os.environ, LOCALAPPDATA=str(self.tmp), CODEX_INSTALL_DIR=str(own)), \
                mock.patch.object(self.sb.os, 'lstat', lambda p, **k: mock.Mock(st_file_attributes=0x10) if p == usual else real(p, **k)):
            self.assertEqual(mine(), [str(own / 'codex.exe'), str(usual / 'codex.exe')])
            self.assertFalse(self.sb._codex_old_standalone((None, None)), 'the installer leaves the usual folder alone')
            (own / 'rg.exe').write_text('')
            with mock.patch.object(self.sb.os, 'lstat', return_value=mock.Mock(st_file_attributes=0x10)):
                self.assertTrue(self.sb._codex_old_standalone((str(own / 'codex.exe'), '0.1')))
            os.environ['CODEX_INSTALL_DIR'] = ' '
            self.assertEqual(mine(), [str(usual / 'codex.exe')])
            self.assertTrue(self.sb._codex_old_standalone((None, None)))

    def test_claude_code_is_gone_only_when_that_is_sure(self):
        exe = self.tmp / 'x-claude'
        here = lambda: self.sb.setup_or_nothing(time.time(), None, 'claude')['agent_setup']['claude']['here']
        with mock.patch.object(self.sb, 'setup_look', self.look), mock.patch.object(self.sb, '_claude_exe', return_value=str(exe)), \
                mock.patch.dict(os.environ, PATH=str(self.tmp / 'nothing')):
            self.assertIs(here(), False)
            with mock.patch.object(self.sb.os, 'lstat', side_effect=PermissionError(13, 'no')):
                self.assertIs(here(), True, "it couldn't be looked at")
            if not WIN:
                exe.symlink_to(self.tmp / 'nowhere')
                self.assertIs(here(), True, 'a link that leads nowhere')
        with mock.patch.object(self.sb, 'setup_look', self.look), mock.patch.object(self.sb, '_claude_exe', return_value=str(self.tmp / 'none')), \
                mock.patch.object(self.sb, 'IS_WIN', WIN), mock.patch.dict(os.environ, PATH=os.pathsep.join(str(self.tmp / d) for d in ('nothing', 'other'))):
            self.assertIs(here(), False)
            (self.tmp / 'other').mkdir()
            self.assertIs(here(), False)
            if WIN:
                (self.tmp / 'other' / 'claude.cmd').write_text('')
            else:
                (self.tmp / 'other' / 'claude').symlink_to(self.tmp / 'nowhere')
            self.assertIs(here(), True, 'in another folder of the PATH')

    def refuse(self, *folders):
        """Windows follows no folder link that a program made while someone is there over ssh: looking at anything in it fails."""
        def look(real):
            def f(p, *a, **kw):
                if isinstance(p, (str, os.PathLike)) and any(Path(p).is_relative_to(d) for d in folders):
                    e = OSError(22, 'The path cannot be traversed because it contains an untrusted mount point')
                    e.winerror = 448
                    raise e
                return real(p, *a, **kw)
            return f
        many = contextlib.ExitStack()
        for at, name in ((os, 'stat'), (os, 'lstat'), (os.path, 'realpath')):
            many.enter_context(mock.patch.object(at, name, look(getattr(at, name))))
        return many

    @unittest.skipIf(any(os.path.exists(f'{d}/{c}') for d in ('/opt/homebrew/bin', '/usr/local/bin') for c in ('codex', 'agy', 'opencode', 'copilot')),
                     'this computer has one of the agents where every Mac is searched')
    def test_an_agent_behind_a_link_that_windows_refuses_is_not_called_gone(self):
        codex, other, exe = self.tmp / 'Programs' / 'OpenAI' / 'Codex' / 'bin', self.tmp / 'other', self.tmp / 'x' / 'claude.exe'
        there = lambda ver=None: self.sb.setup_or_nothing(time.time(), ver)['agent_setup']
        gone, unsure = ({'here': x, 'version': None, 'update': None} for x in (False, True))
        with mock.patch.object(self.sb, 'setup_look', self.look), mock.patch.object(self.sb, 'IS_WIN', True), \
                mock.patch.object(self.sb, '_claude_exe', return_value=str(exe)), \
                mock.patch.dict(os.environ, LOCALAPPDATA=str(self.tmp), CODEX_INSTALL_DIR='', PATH=str(other)):
            for k in ('SB_CODEX_EXE', 'SB_AGY_EXE'):
                os.environ.pop(k, None)
            self.assertEqual(there(), {'claude': gone, 'codex': gone})
            self.assertEqual(self.sb.codex_none(), self.sb.CODEX_MISSING)
            with self.refuse(codex):
                self.assertEqual(there(), {'claude': gone, 'codex': unsure}, 'one that the PATH does not name')
                self.assertEqual((self.sb.codex_exe(), self.sb.codex_none()), (None, self.sb.CODEX_UNSEEN))
                self.assertIn("doesn't start", self.sb._codex_win_why(0))
                self.assertEqual(self.sb.agy_find(NOW), (None, None))
                os.environ['PATH'] = os.pathsep.join((str(codex), str(other)))
                self.assertEqual(there(), {'claude': unsure, 'codex': unsure}, 'Claude Code may be in there too')
                self.put('claude', 'x/claude.exe', None)
                self.assertEqual(there('2.1.300'), {'claude': {'here': True, 'version': '2.1.300', 'update': 'claude update'}, 'codex': unsure})
                exe.unlink()
            with self.refuse(codex, other, exe.parent, self.tmp / 'agy'):
                self.assertEqual(there(), {'claude': unsure, 'codex': unsure})
                self.assertRaises(self.sb.AgyUnseen, self.sb.agy_find, NOW)
        log = self.sb.paths()['log']
        self.assertNotIn('agent setup', log.read_text() if log.exists() else '')

    @unittest.skipIf(any(os.path.exists(f'{d}/{c}') for d in ('/opt/homebrew/bin', '/usr/local/bin') for c in ('codex', 'agy', 'opencode', 'copilot')),
                     'this computer has one of the agents where every Mac is searched')
    def test_opencode_and_copilot_in_a_folder_that_cannot_be_looked_at_are_not_called_gone(self):
        with mock.patch.dict(os.environ, PATH=str(self.tmp / 'none')):
            for k in ('SB_OPENCODE_EXE', 'SB_COPILOT_EXE'):
                os.environ.pop(k, None)
            for find, own in ((self.sb.oc_find, '.opencode/bin'), (self.sb.cop_find, '.local/bin')):
                self.assertEqual(find(NOW), (None, None))
                with self.refuse(self.sb.user_home() / own):
                    self.assertRaises(self.sb.AgyUnseen, find, NOW)

    def test_one_agent_that_cannot_be_looked_at_leaves_the_other_on_the_list(self):
        fine = {'here': True, 'version': '2.1.300', 'update': 'x update'}
        for bad, good in (('codex', 'claude'), ('claude', 'codex')):
            def look(agent, *a, **kw):
                if agent == bad:
                    raise OSError(22, 'no')
                return str(self.tmp / 'x'), '2.1.300'
            with self.subTest(bad), mock.patch.object(self.sb, 'setup_look', look):
                self.assertEqual(self.sb.setup_or_nothing(time.time(), None)['agent_setup'],
                                 {good: fine, bad: {'here': True, 'version': None, 'update': None}})

    def test_a_new_download_of_claude_or_codex_is_not_started_by_itself(self):
        self.sb = fresh_sb(self.tmp)  # with the real run_claude_cmd
        exe, claude, ran = self.put('codex', 'x/codex', None), self.put('codex', 'x/claude', None), []
        def run(argv, **kw):
            ran.append('codex')
            return mock.Mock(returncode=0, stdout='codex-cli 0.180.0')
        def out(argv, timeout, **kw):
            ran.append(' '.join(argv[1:]))
            return 0, '2.1.300 (Claude Code)' if '--version' in argv else '[]'
        with mock.patch.object(self.sb, '_codex_candidates', return_value=[str(exe)]), mock.patch.object(self.sb, 'IS_WIN', False), \
                mock.patch.object(self.sb.subprocess, 'run', run), mock.patch.object(self.sb, '_claude_exe', return_value=str(claude)), \
                mock.patch.object(self.sb, '_run_to_file', out), mock.patch.object(self.sb, 'run_tree', lambda *a, **k: ran.append('usage')), \
                mock.patch.object(self.sb, '_mac_held', return_value=True):
            there = lambda: self.sb.setup_or_nothing(time.time(), self.sb.claude_version())['agent_setup']
            held = {'here': True, 'held': True, 'version': None, 'update': None}
            self.assertEqual(there(), {'claude': held, 'codex': held})
            self.assertFalse(self.sb.agents_known(self.sb._account_agents(self.sb.ACCOUNT_DEFAULT)))
            self.assertRaises(self.sb.ClaudeHeld, self.sb.ask_account_usage)
            self.assertRaises(self.sb.ClaudeHeld, self.sb.run_claude_opus, 'text', 'system')
            self.assertFalse(self.sb.wake_launcher(run=lambda *a: ran.append('wake')))
            self.assertEqual((ran, self.sb.codex_exe()), ([], None))
            for agent, v in (('claude', '2.1.300'), ('codex', '0.180.0')):
                self.assertEqual(self.ask('accounts', agent=agent, refresh=True)['agent_setup'][agent]['version'], v, 'a person asked')
            self.assertEqual(self.sb.codex_exe(), str(exe))
            for p in (exe, claude):  # an update of one that ran here: macOS may know it, and its chats must not go blank
                os.utime(p, (5, 5))
            self.sb._CODEX_PROBE.clear()
            self.assertEqual([there()[a]['version'] for a in ('claude', 'codex')], ['2.1.300', '0.180.0'])
            self.assertTrue(self.sb.agents_known(self.sb._account_agents(self.sb.ACCOUNT_DEFAULT)))

    def test_one_that_is_slow_says_so_and_is_asked_again_on_a_press(self):
        import subprocess
        exe, said = self.put('codex', 'x/codex', None), {'codex': None, 'claude': None}
        def run(argv, **kw):
            if said['codex'] is None:
                raise subprocess.TimeoutExpired(argv, 15)
            return mock.Mock(returncode=0, stdout=f'codex-cli {said["codex"]}')
        def claude(args, timeout):
            if said['claude'] is None:
                raise self.sb.ClaudeSlow('claude did not finish within 20s')
            return said['claude']
        with mock.patch.object(self.sb, 'setup_look', self.look), mock.patch.object(self.sb, '_codex_candidates', return_value=[exe]), \
                mock.patch.object(self.sb.subprocess, 'run', run), mock.patch.object(self.sb, '_claude_exe', return_value=__file__), \
                mock.patch.object(self.sb, 'run_claude_cmd', claude):
            there = lambda: self.sb.setup_or_nothing(time.time(), self.sb.claude_version())['agent_setup']
            again = lambda agent: self.ask('accounts', agent=agent, refresh=True)['agent_setup']
            slow = {'here': True, 'slow': True, 'version': None, 'update': None}
            self.assertEqual(there(), {'claude': slow, 'codex': slow})
            self.sb._CODEX_PROBE.clear()  # another process reads it from the file
            self.assertEqual(there(), {'claude': slow, 'codex': slow})
            said['codex'] = '0.180.0'
            self.assertEqual(there()['codex'], slow, 'not asked at every poll')
            self.assertEqual(again('codex'), {'codex': {'here': True, 'version': '0.180.0', 'update': 'codex update', 'signed_in': False}})  # (no ~/.codex)
            said['claude'] = 'it broke'
            self.assertEqual(again('claude'), {'claude': {'here': True, 'version': None, 'update': None}}, 'it answered, so it is not slow')
            said['claude'] = '2.1.300 (Claude Code)'
            self.assertEqual(again('claude')['claude']['version'], '2.1.300')
            said['claude'] = '2.1.301 (Claude Code)'  # updated behind the same file
            self.assertEqual((there()['claude']['version'], again('claude')['claude']['version'], there()['claude']['version']), ('2.1.300', '2.1.301', '2.1.301'))
            said['claude'] = None
            for r in (again('claude')['claude'], there()['claude']):
                self.assertEqual((r['version'], 'slow' in r), ('2.1.301', False), 'slow for once: the version it had stands')

    def test_how_long_codex_is_taken_as_known(self):
        import subprocess
        exe, said, ran = self.put('codex', 'x/codex', None), ['slow'], []
        def run(argv, **kw):
            ran.append(kw['timeout'])
            if said[0] == 'slow':
                raise subprocess.TimeoutExpired(argv, 15)
            return mock.Mock(returncode=0 if said[0] else 1, stdout=f'codex-cli {said[0]}')
        ask, t = (lambda at: self.sb._codex_probe(exe, at)), NOW
        with mock.patch.object(self.sb.subprocess, 'run', run):
            self.assertEqual([ask(t), ask(t + 599)], [None, None])
            self.assertEqual(ran, [15])
            said[0] = '0.180.0'
            self.assertEqual([ask(t + 601), ask(t + 80_000)], ['0.180.0'] * 2)
            self.assertEqual(ran, [15, 5])
            said[0] = 'slow'
            t += 601 + self.sb.CODEX_PROBE_S
            self.assertEqual([ask(t), ask(t + 599)], ['0.180.0'] * 2, 'slow for once')
            self.assertEqual(len(ran), 3)
            said[0] = None
            self.assertIsNone(ask(t + 601), 'it does not run any more')

    def test_the_terminal_says_who_runs_and_how_it_went(self):
        exe = self.put('codex', 'x/codex', '0.180.0')
        ran, out = [], io.StringIO()
        def go(argv, env):
            ran.append((argv, env['PATH'].split(os.pathsep)[0]))
            self.have['codex'] = (exe, '0.181.0')
            return mock.Mock(returncode=0)
        tok = self.ask('agent_update', agent='codex', running=2, command='rm x', account='default')['token']
        with mock.patch('sys.stderr', out):
            rc = self.sb.run_term(f'term {tok}', isatty=lambda: True, watch=lambda a, e: go(a, e).returncode)
        self.assertEqual((rc, ran), (0, [([exe, 'update'], os.path.dirname(exe))]))
        self.assertIn('2 Codex chats are running here, and an update can disturb them.', out.getvalue())
        self.assertIn('This computer has Codex 0.181.0.', out.getvalue())
        self.assertIsNone(self.sb.login_take(tok), 'one use only')
        self.assertFalse(self.ask('agent_install', agent='codex')['ok'], 'it is there')
        self.assertFalse(self.ask('agent_update', agent='claude')['ok'], 'it is not there')
        self.have['codex'] = (exe, None)
        self.assertTrue(self.ask('agent_install', agent='codex')['ok'], 'it does not run')


class VersionTest(RpcBase):
    def test_only_what_the_cli_says_counts(self):
        for said, ver in (('1.6.4\n', '1.6.4'), ('agy 1.6.4\n', '1.6.4'), ('1.7.0-beta.1\n', '1.7.0'),
                          ('1.107.0\n1504c8cc4b34dbfbb4a97ebe954b3da2b5634516\narm64\n', None), ('', None), ('hello', None)):
            r = mock.Mock(returncode=0, stdout=said)
            self.assertEqual(self.sb.agy_version('agy', run=lambda *a, **k: r), ver, said)


class SwitchTest(RpcBase):
    def test_a_server_turns_it_on_and_off(self):
        ask = lambda **o: self.sb.rpc({'verb': 'list', 'options': o}, NOW, agents=[])
        with mock.patch.object(self.sb, 'agy_find', return_value=('agy', '1.6.4')), mock.patch.dict(os.environ):
            for k in ('SSH_CONNECTION', 'SSH_CLIENT'):  # the tests themselves may run over ssh
                os.environ.pop(k, None)
            self.assertNotIn(ME, ask())
            r = ask(acp_chats=True, acp_cards=True)
            self.assertEqual(r[ME], {'state': 'ok', 'version': '1.6.4', 'need': '1.5.28', 'signed_in': None, 'checked': None,
                                     'brew': None, 'can_sign_in': True})
            self.assertTrue(self.sb.option('acp_cards'))
            self.assertNotIn(ME, ask(acp_chats='yes'))
        self.assertIn(ME, self.sb.AGENT_FEATURES)

    def test_while_it_is_off_agy_is_never_looked_for(self):
        with mock.patch.object(self.sb, 'agy_find', side_effect=AssertionError('looked')):
            self.assertTrue(self.sb.rpc({'verb': 'list'}, NOW, agents=[])['ok'])
            for v in ('accounts', 'account_login'):
                self.assertIn('turned off', self.sb.rpc({'verb': v, 'account': ME, 'refresh': True}, NOW, agents=[])['error'])

    def test_no_other_account_gets_its_id(self):
        self.assertEqual(self.sb.account_new_id('Antigravity', set()), 'account')
        self.assertFalse(self.sb.rpc({'verb': 'account_add', 'name': 'Work', 'id': ME}, NOW, agents=[])['ok'])


class SignInTest(ChatBase):
    def setUp(self):
        super().setUp()
        p = mock.patch.dict(os.environ)  # the tests themselves may run over ssh
        p.start()
        self.addCleanup(p.stop)
        for k in ('SSH_CONNECTION', 'SSH_CLIENT'):
            os.environ.pop(k, None)
        self.linux(False)

    def linux(self, yes, keyring=True):
        for k, v in (('_agy_linux', yes), ('_agy_keyring', keyring)):
            p = mock.patch.object(self.sb, k, return_value=v)
            p.start()
            self.addCleanup(p.stop)

    def ran(self):
        f = self.fake / 'cli.txt'
        return f.read_text().splitlines() if f.exists() else []

    def state(self):
        w = self.sb.agy_wire(time.time())
        return w['state'], w['signed_in']

    def term(self, verb, **kw):
        tok = self.ok(verb, account=ME, **kw)['token']
        import subprocess
        run = lambda argv, **k: subprocess.run(argv, **{'stdin': subprocess.DEVNULL, 'stdout': subprocess.DEVNULL, **k})
        rc = self.sb.run_term(f'term {tok}', isatty=lambda: True, run=run, watch=lambda argv, env: run(argv, env=env).returncode)
        self.assertIsNone(self.sb.login_take(tok), 'one use only')
        return rc

    def test_the_list_never_asks(self):
        for _ in range(3):
            self.sb.agy_or_nothing(time.time())
        self.ok('accounts')
        self.ok('accounts', refresh=True)
        self.assertEqual(self.ran(), [])
        self.assertEqual(self.state(), ('ok', None))

    def test_check_again_asks_once(self):
        r = self.ok('accounts', account=ME, refresh=True)
        self.assertEqual((r[ME]['state'], r[ME]['signed_in']), ('signed_out', False))
        (self.fake / 'signed_in').write_text('')
        self.assertEqual(self.ok('accounts', account=ME)[ME]['state'], 'signed_out')
        self.assertEqual(self.ok('accounts', account=ME, refresh=True)[ME]['state'], 'ok')
        self.assertEqual(self.ran(), ['login --status'] * 2 + ['models'])
        self.assertEqual(self.ok('accounts', account=ME)[ME]['models'], [{'id': i, 'label': n} for i, n in fake_models()])
        for f in (self.tmp).rglob('*'):
            if f.is_file() and self.fake not in f.parents:
                self.assertNotIn(b'12345', f.read_bytes(), f'what it printed is in {f.name}')

    def test_an_old_one_is_never_asked(self):
        with mock.patch.object(self.sb, 'agy_version', lambda *a, **k: '1.1.25'), mock.patch.object(self.sb, 'agy_check', self.fail):
            self.assertEqual(self.ok('accounts', account=ME, refresh=True)[ME]['state'], 'old')
            self.assertFalse(self.rpc('account_login', account=ME)['ok'])
        self.assertEqual(self.ran(), [])

    def test_the_terminal_says_how_it_went(self):
        for rc, text in ((0, 'is signed in to'), (1, 'Nobody is signed in to Antigravity here. If you finished'), (7, "didn't say")):
            (self.sb.paths()['state'] / 'agy_signed.json').unlink(missing_ok=True)
            out, go = io.StringIO(), lambda argv, **k: mock.Mock(returncode=rc if '--status' in argv else 0)
            self.sb.agy_term({'action': 'login', 'method': 'device'}, run=go, watch=lambda a, e: 0, out=out)
            self.assertIn(text, out.getvalue())

    def test_a_no_over_ssh_on_windows_says_nothing(self):
        say = lambda rc: self.sb.agy_check('agy', lambda *a, **k: mock.Mock(returncode=rc))
        with mock.patch.dict(os.environ, SSH_CONNECTION='192.0.2.1 1 192.0.2.2 22'):
            with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.object(self.sb, 'agy_find', lambda *a: ('agy', '1.6.4')):
                say(1)
                self.assertEqual(self.state(), ('signed_out', None))
                with self.assertRaises(self.sb.RpcError) as e:  # before a chat starts
                    self.sb.agy_sure(time.time())
                self.assertIn('Link this computer with the Switchboard node', str(e.exception))
                with mock.patch.object(self.sb, '_agy_shut', lambda: False):
                    say(0)
                    self.assertEqual(self.state(), ('ok', True))
                self.assertEqual(self.state(), ('signed_out', None), 'who is signed in at the computer is not over SSH')
                say(0)
                say(1)
                self.assertEqual(self.state(), ('ok', True))
                self.assertFalse(self.sb.agy_wire(time.time())['can_sign_in'])
                self.assertIn('over SSH', self.rpc('account_login', account=ME, method='device')['error'])
                self.assertEqual(self.sb.agy_term({'action': 'login'}, run=self.fail, out=io.StringIO()), 1)
            with mock.patch.object(self.sb, 'IS_WIN', False):
                say(1)
        self.assertEqual(self.state(), ('signed_out', False))

    def test_in_and_out_in_a_terminal(self):
        self.assertEqual(self.term('account_login', method='device'), 0)
        self.assertEqual(self.ran(), ['login --no-browser', 'login --status', 'models'])
        self.assertEqual(self.state(), ('ok', True))
        self.assertEqual(self.term('account_logout'), 0)
        self.assertEqual(self.ran()[3:], ['logout', 'login --status'])
        self.assertNotIn('models', self.sb.agy_wire(time.time()))  # signed out: nothing is offered
        self.assertEqual(self.state(), ('signed_out', False))
        self.assertFalse(self.rpc('account_login', account=ME, method='console')['ok'])
        self.assertFalse(self.rpc('account_key', account=ME, key='k')['ok'])

    def test_no_answer_leaves_what_was_known(self):
        import subprocess
        self.sb.agy_signed_put(True)
        for run in (mock.Mock(side_effect=subprocess.TimeoutExpired('agy', 30)), mock.Mock(return_value=mock.Mock(returncode=2))):
            self.sb.agy_check('agy', run=run)
            self.assertEqual(self.state(), ('ok', True))

    def test_cannot_silently_use_the_only_login_for_a_different_account(self):
        r = self.rpc('start', agent=ME, account='work', folder='proj', prompt='hi')
        self.assertFalse(r['ok'])
        self.assertIn('sign-in', r['error'])

    def test_no_start_where_it_can_not_work(self):
        go = lambda: self.rpc('start', agent=ME, folder='proj', prompt='hi')
        self.sb.agy_signed_put(False)
        self.assertEqual(go()['need'], 'sign_in')
        with mock.patch.dict(os.environ, SB_AGY_EXE=str(self.fake / 'no')):
            self.assertEqual(go()['need'], 'install')
        with mock.patch.object(self.sb, '_agy_probe', return_value='1.5.27'):
            r = go()
            self.assertEqual(r['need'], 'install')
            self.assertIn('1.5.28', r['error'])
        self.assertEqual(self.sb.acp_rows(time.time()), [])

    def test_a_chat_says_what_it_ran_into(self):
        sid = self.start('sign in')
        self.quiet(sid)
        note = [i for i in self.items(sid) if i['k'] == 'note' and i['what'] == 'error'][0]
        self.assertEqual((note['code'], self.state()), ('sign_in', ('signed_out', False)))
        self.ok('stop', sid=sid)
        self.ok('say', sid=sid, text='hello')  # signed in since, in a terminal of theirs
        self.quiet(sid)
        self.assertEqual(self.state(), ('ok', True))


class InFileTest(SignInTest):
    """On Linux the keyring is often locked for a service. Then agy's file is tried, and a chat uses the one that worked."""

    def setUp(self):
        super().setUp()
        self.linux(True, keyring=False)
        self.here()

    def put(self, *names):
        for n in names:
            (self.fake / n).write_text('')

    def check(self):
        return self.ok('accounts', account=ME, refresh=True)[ME]['state']

    # (what SignInTest says about one place to look holds elsewhere)
    test_check_again_asks_once = test_in_and_out_in_a_terminal = test_a_chat_says_what_it_ran_into = None

    def test_someone_signed_in_through_the_keyring_stays_with_it(self):
        self.put('signed_in', 'in_file')
        self.assertEqual(self.check(), 'ok')
        self.assertEqual(self.ran(), ['login --status', 'models'])
        self.assertNotIn(self.sb.AGY_IN_FILE, self.sb.agy_env())

    def test_a_chat_uses_the_file_when_the_keyring_says_no(self):
        self.put('locked', 'in_file')
        for known in (True, False):  # after Check again, and when nobody ever looked
            if known:
                self.assertEqual(self.check(), 'ok')
            else:
                self.sb._agy_signed_file().unlink()
            sid = self.start('hello')
            self.quiet(sid)
            self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello'])
            self.ok('stop', sid=sid)
            self.assertEqual(self.sb.agy_env()[self.sb.AGY_IN_FILE], 'true', 'the chat that worked did not forget it')
        real = self.sb.agy_client
        def client(*a, **k):
            c = real(*a, **k)
            self.sb.agy_signed_put(False)  # another chat was told no just then
            return c
        with mock.patch.object(self.sb, 'agy_client', client):
            self.ok('say', sid=sid, text='more')
            self.quiet(sid)
        self.assertEqual(self.sb.agy_env().get(self.sb.AGY_IN_FILE), 'true')
        self.assertEqual(self.ran(), ['login --status', 'login --status (file)', 'models (file)', 'login --status', 'login --status (file)'])

    def test_an_agy_that_ignores_it_is_signed_out(self):
        self.put('locked')
        sid = self.start('hello')
        self.quiet(sid)
        self.assertEqual([i.get('code') for i in self.items(sid) if i['k'] == 'note' and i['what'] == 'error'][0], 'sign_in')
        self.assertEqual((self.check(), self.state()), ('signed_out', ('signed_out', False)))
        self.assertNotIn(self.sb.AGY_IN_FILE, self.sb.agy_env())

    def test_signing_in_goes_to_the_file_only_when_the_keyring_is_no_use(self):
        self.assertEqual(self.term('account_login', method='device'), 0)
        self.assertEqual(self.ran(), ['login --no-browser (file)', 'login --status', 'login --status (file)', 'models (file)'])
        self.assertEqual(self.state(), ('ok', True))
        self.assertEqual(self.term('account_logout'), 0)
        self.assertEqual(self.ran()[4:], ['logout (file)', 'login --status', 'login --status (file)'])
        self.assertEqual(self.state(), ('signed_out', False))
        self.linux(True, keyring=True)
        self.assertEqual(self.term('account_login', method='device'), 0)
        self.assertEqual(self.ran()[7:], ['login --no-browser', 'login --status', 'models'])

    def test_a_check_ends_in_time(self):
        import subprocess
        asked = []
        def run(argv, timeout, **k):
            asked.append(timeout)
            if len(asked) == 2:
                raise subprocess.TimeoutExpired('agy', timeout)
            return mock.Mock(returncode=1)
        self.sb.agy_check('agy', run)
        self.assertEqual((len(asked), max(asked) <= 30, self.state()), (2, True, ('ok', None)))


class KeyringTest(RpcBase):
    def test_locked_or_missing_is_no_use(self):
        import subprocess
        with mock.patch.object(self.sb, '_agy_linux', return_value=True), mock.patch.object(self.sb.shutil, 'which', return_value='busctl') as which:
            for rc, said, want in ((0, 'b false\n', True), (0, 'b true\n', False), (1, '', False)):
                self.assertEqual(self.sb._agy_keyring(lambda *a, **k: mock.Mock(returncode=rc, stdout=said)), want, said)
            self.assertFalse(self.sb._agy_keyring(mock.Mock(side_effect=subprocess.TimeoutExpired('busctl', 5))))
            which.return_value = None
            self.assertTrue(self.sb._agy_keyring(self.fail))
        with mock.patch.object(self.sb, '_agy_linux', return_value=False):
            self.assertTrue(self.sb._agy_keyring(self.fail))
            self.assertNotIn(self.sb.AGY_IN_FILE, self.sb.agy_env(True))


class SayTest(ChatBase):
    def test_the_same_message_twice_is_one(self):
        sid = self.start('hello')
        self.quiet(sid)
        for _ in range(2):
            self.assertEqual(self.ok('say', sid=sid, text='more', job='0123456789ab')['job'], '0123456789ab')
        self.assertEqual(self.ok('job', id='0123456789ab')['sid'], sid)
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[2:], ['user: more', 'text: You wrote: more'])

    def test_one_that_was_taken_counts_also_when_that_can_not_be_written_down(self):
        sid = self.start('hello')
        self.quiet(sid)
        real = self.sb._jput
        def full(p, d, *a, **k):
            if str(p).endswith('0123456789ab.result.json'):
                raise OSError(28, 'No space left on device')
            return real(p, d, *a, **k)
        with mock.patch.object(self.sb, '_jput', full):
            for _ in range(2):
                self.assertEqual(self.ok('say', sid=sid, text='more', job='0123456789ab')['job'], '0123456789ab')
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[2:], ['user: more', 'text: You wrote: more'])

    def test_a_personal_message_uses_the_mailbox_even_when_the_queue_is_full(self):
        sid = self.start('hello')
        self.quiet(sid)
        with mock.patch.object(self.sb, 'ACP_WAITING', 0):
            for _ in range(2):
                self.ok('say', sid=sid, text='more', job='0123456789ab', personal_message=True)
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[2:], ['user: more', 'text: You wrote: more'])

    def test_one_that_was_refused_may_come_again_with_its_id(self):
        sid = self.start('hello')
        self.quiet(sid)
        with mock.patch.object(self.sb, 'ACP_WAITING', 0):
            self.assertIn('waiting in this chat', self.rpc('say', sid=sid, text='more', job='0123456789ab')['error'])
        self.ok('say', sid=sid, text='more', job='0123456789ab')
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[2:], ['user: more', 'text: You wrote: more'])

    def test_a_message_that_waits_is_counted_and_now_stops_the_answer(self):
        sid = self.start('work')
        self.wait_for(sid, 'user: work')
        self.assertEqual(self.row(sid)['queued'], 0)
        self.ok('say', sid=sid, text='second')
        self.assertEqual((self.row(sid)['queued'], self.row(sid)['status']), (1, 'busy'))
        self.ok('say', sid=sid, text='third', cut=True)
        self.wait_for(sid, 'text: You wrote: third')
        self.quiet(sid)
        self.assertEqual(self.row(sid)['queued'], 0)
        self.assertEqual([x for x in self.lines(sid) if x.startswith('user')], ['user: work', 'user: second', 'user: third'])

    def test_a_stop_never_takes_a_message_that_came_after_it(self):
        self.here()
        sid = self.start('hello')
        self.quiet(sid)
        self.sb._acp_post(sid, 'cancel')  # the answer was over just then
        self.ok('say', sid=sid, text='more')
        self.wait_for(sid, 'text: You wrote: more')

    def wait_for(self, sid, line):
        from tests.helpers import until
        until(lambda: line in self.lines(sid), line, 30)


if __name__ == '__main__':
    unittest.main()
