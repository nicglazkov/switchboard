"""scripts/install/setup.py: the addresses it offers, the server.json it writes, folders, and the pasted lines."""
import contextlib, importlib.util, io, json, os, shutil, subprocess, sys, tempfile, unittest
from pathlib import Path, PurePosixPath
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('sb_setup', ROOT / 'scripts' / 'install' / 'setup.py')
setup = importlib.util.module_from_spec(spec)
spec.loader.exec_module(setup)
sys.path.insert(0, str(ROOT / 'server'))
import options  # noqa: E402


class Candidates(unittest.TestCase):
    def test_order_and_notes(self):
        got = setup.candidates(lan=lambda: '10.0.0.5', ts=lambda: (['100.64.0.12'], 'studio.tail1234.ts.net'),
                               hostname=lambda: 'Studio.lan', mac=False)
        self.assertEqual([a for a, _ in got], ['10.0.0.5', 'studio.tail1234.ts.net', '100.64.0.12', 'studio'])

    def test_mac_names_are_bonjour_names(self):
        got = setup.candidates(lan=lambda: None, ts=lambda: ([], None), hostname=lambda: 'Laptop', mac=True)
        self.assertEqual(got, [('laptop.local', "this computer's name")])

    def test_nothing_found(self):
        self.assertEqual(setup.candidates(lan=lambda: None, ts=lambda: ([], None), hostname=lambda: 'localhost'), [])


class Lookup(unittest.TestCase):
    """The addresses come from the server's own lookup (server/addresses.py), here and in an installed copy."""

    def test_the_servers_lookup_is_used(self):
        class Fake:
            def home_ip(self):
                return '192.0.2.10'

            def tailscale_status(self):
                return '{"Self": {"DNSName": "studio.vpn.example.", "TailscaleIPs": ["100.64.0.12", "fd7a::1"]}}'
        with mock.patch.object(setup, '_lookup', Fake):
            self.assertEqual(setup.lan_ip(), '192.0.2.10')
            self.assertEqual(setup.tailscale(), (['100.64.0.12'], 'studio.vpn.example'))

    def test_it_is_found_in_the_repo_and_in_an_installed_copy(self):
        self.assertTrue(hasattr(setup._lookup(), 'home_ip'))
        with tempfile.TemporaryDirectory() as tmp:
            for d in ('server', 'install'):
                Path(tmp, d).mkdir()
            for f in ('addresses.py', 'ports.py'):
                shutil.copy(ROOT / 'server' / f, Path(tmp, 'server'))
            shutil.copy(ROOT / 'scripts' / 'install' / 'setup.py', Path(tmp, 'install'))
            r = subprocess.run([sys.executable, '-c', 'import setup; print(setup._lookup().__class__.__module__)'],
                               cwd=Path(tmp, 'install'), capture_output=True, text=True)
            self.assertEqual(r.stdout.strip(), 'addresses', r.stderr)


class ServerJson(unittest.TestCase):
    def test_chosen_address_first(self):
        d = setup.server_json('studio.local', ['10.0.0.5', 'studio.local'])
        self.assertEqual(d['hosts'], ['studio.local', '10.0.0.5'])
        self.assertEqual(d['origins'], ['http://studio.local:8130', 'http://10.0.0.5:8130'])
        self.assertEqual(d['bind'], ['0.0.0.0'])
        self.assertNotIn('allow', d)

    def test_keeps_what_the_person_wrote(self):
        old = {'bind': ['10.0.0.5'], 'hosts': ['nas'], 'origins': ['http://nas:9000'], 'allow': ['tailscale']}
        d = setup.server_json('10.0.0.5', [], old)
        self.assertEqual(d['bind'], ['10.0.0.5'])
        self.assertEqual(d['hosts'], ['10.0.0.5', 'nas'])
        self.assertEqual(d['origins'], ['http://10.0.0.5:8130', 'http://nas:8130', 'http://nas:9000'])
        self.assertEqual(d['allow'], ['tailscale'])

    def test_ipv6_in_brackets(self):
        self.assertEqual(setup.server_json('fd7a::1', [])['origins'], ['http://[fd7a::1]:8130'])

    def test_server_reads_what_setup_writes(self):
        sys.path.insert(0, str(ROOT / 'server'))
        import server
        import tempfile, json
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, 'server.json').write_text(json.dumps(setup.server_json('studio.local', ['10.0.0.5'])))
            cfg = server.ServerConfig(tmp, tmp)
            self.assertTrue(cfg.host_ok('studio.local'))
            self.assertTrue(cfg.host_ok('10.0.0.5'))
            self.assertFalse(cfg.host_ok('evil.example.com'))
            self.assertEqual(cfg.origins[0], 'http://studio.local:8130')


# server.json with every setting the server reads, none of them at its default, and one it does not know.
EVERY = {'bind': ['192.0.2.7'], 'hosts': ['nas'], 'origins': ['http://nas:9000'], 'allow': [], 'peers': ['203.0.113.0/24'],
         'keys': 'only', 'keys_ready_days': 30, 'made_by_hand': {'a': [1, 2]}}


class SetupAgain(unittest.TestCase):
    """Setup on a server that was set up before changes its address and nothing else (#321)."""

    def setUp(self):
        self.cfg = Path(tempfile.mkdtemp(prefix='sb-setup-'))
        self.addCleanup(shutil.rmtree, self.cfg, True)
        self.path = self.cfg / 'server.json'
        self.said, self.restarts = [], 0
        sys.path.insert(0, str(ROOT / 'server'))
        self.addCleanup(sys.path.remove, str(ROOT / 'server'))

    def run_setup(self, address='192.0.2.9', yes=True, answer=''):
        def restart():
            self.restarts += 1
        ask = setup.Ask(yes=yes, inp=lambda p: answer, out=lambda t='': self.said.append(t))
        with mock.patch.object(setup, 'CFG', self.cfg), mock.patch.object(setup, 'restart_server', restart), \
                mock.patch.object(setup, 'candidates', lambda: [('studio.local', 'its name')]):
            setup.step_address(mock.Mock(), ask, address)
        return json.loads(self.path.read_text())

    def test_setup_restarts_its_installed_command_even_with_an_older_command_on_path(self):
        ctl = self.cfg / '.local' / 'bin' / 'switchboard'
        ctl.parent.mkdir(parents=True)
        ctl.touch()
        with mock.patch.object(setup, 'IS_WIN', False), mock.patch.object(Path, 'home', return_value=self.cfg), \
                mock.patch.object(setup.shutil, 'which', return_value='/other/switchboard'), mock.patch.object(setup.subprocess, 'run') as run:
            setup.restart_server()
        run.assert_called_once_with([str(ctl), 'restart'], capture_output=True, check=True, timeout=60)

    def test_old_server_still_answering_cannot_confirm_failed_restart(self):
        for windows, error in [(False, PermissionError()), (True, subprocess.CalledProcessError(1, 'powershell'))]:
            api = mock.Mock()
            with mock.patch.object(setup, 'IS_WIN', windows), mock.patch.object(setup, 'CFG', self.cfg), \
                    mock.patch.object(setup, 'save_address', return_value=True), mock.patch.object(setup, 'candidates', return_value=[]), \
                    mock.patch.object(setup.subprocess, 'run', side_effect=error):
                with self.assertRaisesRegex(RuntimeError, 'saved.*restart was not confirmed.*restart'):
                    setup.step_address(api, setup.Ask(yes=True, out=self.said.append), '192.0.2.5')
            api.wait_up.assert_not_called()
            self.assertFalse((self.cfg / 'setup.json').exists())

    def test_known_host_accepts_an_existing_entry_with_non_utf8_comment(self):
        def found(argv, **kwargs):
            b'host ssh-ed25519 example # \xff'.decode('utf-8', errors=kwargs.get('errors', 'strict'))
            return subprocess.CompletedProcess(argv, 0)

        with mock.patch.object(setup.subprocess, 'run', side_effect=found) as run:
            setup.known_host('me@studio')
        run.assert_called_once()

    def test_pairing_command_names_the_windows_controller_outside_path(self):
        with mock.patch.object(setup, 'IS_WIN', True), mock.patch.dict(setup.os.environ, {}, clear=True):
            self.assertIn(r'"$env:LOCALAPPDATA\Switchboard\switchboard.ps1" code', setup.pairing_command())
            setup.os.environ['SWITCHBOARD_BASE'] = 'custom'
            self.assertIn(r'"$env:SWITCHBOARD_BASE\switchboard.ps1" code', setup.pairing_command())

    def test_every_setting_is_kept(self):
        self.path.write_text(json.dumps(EVERY))
        d = self.run_setup()
        for k in set(EVERY) - {'hosts', 'origins'}:
            self.assertEqual(d.get(k), EVERY[k], k)
        self.assertEqual(d['hosts'], ['192.0.2.9', 'studio.local', 'nas'])
        self.assertIn('http://nas:9000', d['origins'])
        self.assertEqual(self.restarts, 1)
        import server
        self.assertEqual(server.ServerConfig(self.cfg, self.cfg).keys, 'only')

    def test_the_list_above_has_every_setting_the_server_reads(self):
        import keys, server
        read = set()

        class Seen(dict):
            def get(self, k, default=None):
                read.add(k)
                return super().get(k, default)

            def __contains__(self, k):
                read.add(k)
                return super().__contains__(k)
        d = Seen(EVERY)
        server.ServerConfig._clean(d)
        keys.mode_of(d)
        keys.days_of(d)
        self.assertGreaterEqual(len(read), 7)
        self.assertLessEqual(read, set(EVERY), 'add the new setting to EVERY')

    def test_it_says_that_keys_only_stays_on(self):
        self.path.write_text(json.dumps(EVERY))
        self.run_setup()
        self.assertIn('Keys only is still on', '\n'.join(self.said))
        self.assertNotIn('Open Switchboard at http://192.0.2.9:8130', '\n'.join(self.said))

    def test_a_damaged_file_goes_back_to_its_copy(self):
        self.path.write_text('{"keys": "on')
        (self.cfg / 'server.json.bak').write_text(json.dumps(EVERY))
        self.assertEqual(self.run_setup()['keys'], 'only')

    def test_a_damaged_file_with_no_copy_is_not_replaced_by_an_open_one(self):
        for left in ('server.json', 'server.json.bad-20261122-101500'):  # (the server puts it aside when it starts)
            with self.subTest(left=left):
                (self.cfg / left).write_text('{"keys": "on')
                with self.assertRaises(SystemExit) as e:
                    self.run_setup()
                self.assertIn('server.json could not be read', str(e.exception))
                self.assertFalse(self.path.exists() and 'bind' in self.path.read_text())
        # and with a person there it is theirs to say
        self.assertEqual(self.run_setup(yes=False, answer='y')['bind'], ['0.0.0.0'])

    def test_the_copy_beside_it_is_the_new_file(self):
        self.path.write_text(json.dumps(dict(EVERY, keys='off')))
        self.run_setup()
        self.assertEqual(json.loads((self.cfg / 'server.json.bak').read_text()), json.loads(self.path.read_text()))

    def test_the_same_address_again_restarts_nothing(self):
        self.path.write_text(json.dumps(EVERY))
        first = self.run_setup()
        self.assertEqual((self.run_setup(), self.restarts), (first, 1))


class OtherPorts(unittest.TestCase):
    def test_a_server_on_other_ports_and_folders_is_the_one_set_up(self):
        env = dict(SWITCHBOARD_PORT='9130', SWITCHBOARD_HUB_PORT='9132', SWITCHBOARD_DOWNLOADS_PORT='9131', SWITCHBOARD_CONFIG_DIR='/t/cfg')
        with mock.patch.dict(os.environ, env):
            m = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(m)
        self.assertEqual((m.LOCAL, m.HUB_PORT, m.CFG), ('http://127.0.0.1:9130', 9132, Path('/t/cfg')))
        self.assertEqual(m.server_json('studio', [])['origins'], ['http://studio:9130'])
        self.assertIn('http://studio:9131/install-agent.sh', m.link_lines('studio', 'ABC')['linux'])


class Addresses(unittest.TestCase):
    def test_valid(self):
        for a in ('10.0.0.5', 'studio.local', 'studio', 'fd7a::1', 'studio.tail1234.ts.net'):
            self.assertTrue(setup.valid_address(a), a)
        for a in ('', ' ', 'a b', 'http://x', '-oProxy', 'x;rm', 'host:8130'):
            self.assertFalse(setup.valid_address(a), a)


class Folders(unittest.TestCase):
    def test_full_folder(self):
        home = PurePosixPath('/home/you')  # (Windows would turn it into \home\you)
        with mock.patch.object(setup.Path, 'home', return_value=home):
            cases = {'Code': '~/Code', './Code': '~/Code', '~/Code': '~/Code', '~': '~', '': '~', '/srv/work': '/srv/work',
                     'C:\\Users\\you': 'C:\\Users\\you', 'D:/work': 'D:/work', '/home/you/Code': '~/Code', '/home/you': '~',
                     '/home/yourname/x': '/home/yourname/x'}
            for given, want in cases.items():
                self.assertEqual(setup.full_folder(given), want, given)

    def test_hidden_folder_and_drive_roots(self):
        self.assertEqual(setup.full_folder('./.work'), '~/.work')
        self.assertEqual(setup.full_folder('.work'), '~/.work')
        self.assertEqual(setup._join('/', 'src'), '/src')
        self.assertEqual(setup._join('/', ''), '/')
        self.assertEqual(setup._join('D:/', ''), 'D:/')

    def test_picker_reads_once_per_level_and_reaches_later_folders(self):
        api = mock.Mock()
        api.machines.return_value = [{'name': 'desk', 'root': '~/code'}]
        kids = [{'name': str(i), 'folder': str(i)} for i in range(1, 51)]
        api.call.side_effect = [{'folders': kids}, {'folders': []}]
        answers = iter(['99', 'n', 'p', 'n', '50', ''])
        out = []
        ask = setup.Ask(inp=lambda _: next(answers), out=out.append)
        self.assertEqual(setup.pick_folder(api, 'desk', ask), '~/code/50')
        self.assertEqual(out.count('    50. 50'), 2)
        self.assertEqual(api.call.call_count, 2)
        self.assertEqual(setup.pick_folder(api, 'desk', setup.Ask(yes=True)), '~/code')
        self.assertEqual(api.call.call_count, 2)

    def test_eof_during_browsing_does_not_set_a_new_root(self):
        for listing in ({'folders': []}, {}, {'folders': [None]}, RuntimeError('offline')):
            api = mock.Mock()
            api.machines.return_value = [{'name': 'work', 'label': 'Work', 'root': '~/code'}]
            api.call.side_effect = [{'folders': [{'name': 'src', 'folder': 'src'}]}, listing, {}]
            out = []
            ask = setup.Ask(inp=mock.Mock(side_effect=['1', EOFError]), out=out.append)
            setup.step_folder(api, 'work', ask)
            self.assertEqual([call.args[0] for call in api.call.call_args_list], ['GET', 'GET'])
            self.assertEqual(any('Could not look' in line for line in out), listing != {'folders': []})

    def test_join(self):
        self.assertEqual(setup._join('~', ''), '~')
        self.assertEqual(setup._join('~', 'Desktop/Claude'), '~/Desktop/Claude')
        self.assertEqual(setup._join('~/Code/', 'app'), '~/Code/app')


class Lines(unittest.TestCase):
    def test_ipv6_install_lines(self):
        for lines in (setup.link_lines('2001:db8::1', 'ABC'), setup.ssh_lines('2001:db8::1', 'example')):
            for line in lines.values():
                self.assertIn('http://[2001:db8::1]:8131/', line)
                self.assertIn('server "[2001:db8::1]"', line.lower())

    def test_missing_ssh_tools_name_the_program_and_an_alternative(self):
        with mock.patch.object(setup.subprocess, 'run', side_effect=FileNotFoundError()):
            with self.assertRaisesRegex(RuntimeError, 'ssh-keygen.*OpenSSH.*code'):
                setup.known_host('me@studio')
        with mock.patch.object(setup.subprocess, 'run', return_value=mock.Mock(returncode=1)), \
                mock.patch.object(setup.shutil, 'which', return_value=None):
            with self.assertRaisesRegex(RuntimeError, 'ssh-keyscan.*OpenSSH.*code'):
                setup.known_host('me@studio')

    def test_server_lost_after_startup_gives_a_way_back_without_retrying_the_code(self):
        for windows, command in [(True, 'switchboard.ps1'), (False, 'switchboard')]:
            api = mock.Mock()
            api.call.side_effect = RuntimeError('server offline')
            err = io.StringIO()
            with mock.patch.object(setup, 'Api', return_value=api), mock.patch.object(setup, 'IS_WIN', windows), \
                    contextlib.redirect_stderr(err):
                self.assertEqual(setup.main(['--address', '192.0.2.9', '--code']), 1)
            self.assertIn('server offline', err.getvalue())
            self.assertIn(command + ('" setup' if windows else ' setup'), err.getvalue())
            api.call.assert_called_once_with('POST', '/api/pair', {})

    def test_one_code_per_invocation(self):
        for flags in ([], ['--json']):
            api = mock.Mock()
            api.call.return_value = {'code': 'ABC', 'expires': 123}
            out = io.StringIO()
            with mock.patch.object(setup, 'Api', return_value=api), contextlib.redirect_stdout(out):
                self.assertEqual(setup.main(['--address', '2001:db8::1', '--code'] + flags), 0)
            api.call.assert_called_once_with('POST', '/api/pair', {})
            self.assertIn('ABC', out.getvalue())
            if flags:
                self.assertEqual(json.loads(out.getvalue())['hub'], '[2001:db8::1]:8132')

    def test_code_lines(self):
        lines = setup.link_lines('studio.local', 'ABC234')
        self.assertEqual(lines['linux'], 'curl -fsSL http://studio.local:8131/install-agent.sh | bash -s -- --server studio.local --code ABC234')
        self.assertEqual(lines['mac'], lines['linux'])
        self.assertIn("urlopen('http://studio.local:8131/install-agent.sh')", lines['linux (no curl)'])
        self.assertIn('-Server studio.local -Code ABC234', lines['windows'])
        self.assertIn('http://studio.local:8131/install-agent.ps1', lines['windows'])

    def test_ssh_lines_quote_the_key(self):
        pub = 'ssh-ed25519 AAAAC3Nza switchboard@server'
        for line in setup.ssh_lines('10.0.0.5', pub).values():
            self.assertIn(f'"{pub}"', line)


class Asking(unittest.TestCase):
    def test_end_of_input_does_not_issue_another_code(self):
        api = mock.Mock()
        api.machines.return_value = []
        ask = setup.Ask(inp=mock.Mock(side_effect=EOFError), out=lambda _: None)
        with mock.patch.object(setup, 'keys_only', return_value=False), mock.patch.object(setup, 'hub_up'):
            self.assertEqual(setup.step_machines(api, 'desk', ask), [])
        api.call.assert_not_called()

    def test_end_of_input_stops_an_empty_address_prompt(self):
        ask = setup.Ask(inp=mock.Mock(side_effect=EOFError), out=lambda _: None)
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(setup, 'CFG', Path(tmp)), \
                mock.patch.object(setup, 'candidates', return_value=[]):
            with self.assertRaisesRegex(SystemExit, 'no address'):
                setup.step_address(mock.Mock(), ask)

    def test_choose_takes_default_and_retries(self):
        out = []
        answers = iter(['9', 'x', '2'])
        ask = setup.Ask(inp=lambda p: next(answers), out=out.append)
        self.assertEqual(ask.choose('Pick one', ['a', 'b', 'c']), 1)
        self.assertEqual(out.count('  Type a number from 1 to 3.'), 2)
        self.assertEqual(setup.Ask(inp=lambda p: '', out=out.append).choose('Pick one', ['a', 'b'], default=2), 1)

    def test_yes_never_asks(self):
        ask = setup.Ask(yes=True, inp=lambda p: self.fail('asked'), out=lambda *a: None)
        self.assertEqual(ask.line('Folder', '~'), '~')
        self.assertTrue(ask.yes_no('Go on?'))


class FakeApi:
    """The server's setup route over a prefs dict: what is saved, and how often. No test reaches a real server."""
    def __init__(self, raw=None, broken=False):
        self.raw, self.broken, self.posts = options.fresh() if raw is None else raw, broken, []

    def call(self, method, path, body=None, timeout=15):
        assert path == '/api/setup/options', path
        if self.broken:
            raise RuntimeError('unknown path')
        if method == 'POST':
            self.posts.append(body)
            body = dict(body)
            if body.pop('answered', False):
                self.raw[options.ANSWERED] = True
            try:
                self.raw.update(options.setup_changes(self.raw, body), options_seen=list(options.SETUP_KEYS))
            except ValueError as e:
                raise RuntimeError(str(e))
        return options.setup_view(self.raw)

    def wait_up(self, seconds=30):
        return {}

    def on(self):
        return [o['key'] for o in options.setup_view(self.raw)['options'] if o['on']]


class Choosing(unittest.TestCase):
    """The optional settings step. Answers that run out are the end of the input."""
    N = len(options.SETUP)

    def run_step(self, api, *answers, yes=False):
        out, left = [], list(answers)

        def inp(prompt):
            if not left:
                raise EOFError
            v = left.pop(0)
            if v is KeyboardInterrupt:
                raise v
            return v
        setup.step_options(api, setup.Ask(yes=yes, inp=inp, out=lambda t='': out.append(t)))
        self.assertEqual(left, [], 'every answer was asked for')
        return '\n'.join(out)

    def test_one_enter_leaves_everything_off(self):
        api = FakeApi()
        said = self.run_step(api, '')
        self.assertEqual((api.on(), api.posts), ([], [{}]))
        self.assertIn('All the optional settings are off.', said)
        for o in options.setup_view(api.raw)['options']:
            self.assertIn(o['label'], said)

    def test_enter_all_the_way_through_leaves_everything_off(self):
        api = FakeApi()
        said = self.run_step(api, 'c', *[''] * self.N, '')
        self.assertEqual(api.on(), [])
        for o in options.setup_view(api.raw)['options']:
            self.assertTrue(o['does'] in said and o['sends'] in said, o['key'])
        self.assertEqual(said.count(options.PLAN), 4)

    def test_picking_two_says_what_is_on_and_where(self):
        api = FakeApi()
        said = self.run_step(api, 'c', 'n', 'y', *['n'] * (self.N - 3), 'yes', '')
        self.assertEqual(api.on(), ['ai_chat_names', 'notifications'])
        self.assertEqual(api.posts, [{'ai_chat_names': True, 'notifications': True}])
        self.assertIn('Name new chats  (Settings > AI and agent settings)', said)
        self.assertIn('Phone notifications  (Settings > Notifications)', said)

    def test_going_back_changes_an_answer(self):
        api = FakeApi()
        # yes to the first, back from the second, no. Then back from the end, and yes to the last
        self.run_step(api, 'c', 'y', 'b', 'n', *[''] * (self.N - 1), 'b', 'y', '')
        self.assertEqual(api.on(), ['notifications'])
        api = FakeApi()
        self.run_step(api, 'c', 'b', '')  # back from the first is the list again
        self.assertEqual((api.on(), api.posts), ([], [{}]))

    def test_quitting_halfway_saves_nothing(self):
        for stop in ((), (KeyboardInterrupt,)):
            api = FakeApi()
            said = self.run_step(api, 'c', 'y', 'y', *stop)
            self.assertEqual((api.on(), api.posts), ([], []))
            self.assertIn('none of these changed', said)

    def test_running_it_again_keeps_or_clears_what_was_picked(self):
        api = FakeApi(dict(options.fresh(), ai_ask_cards=True))
        self.run_step(api, '')
        self.run_step(api, 'c', *[''] * self.N, '')
        self.assertEqual(api.on(), ['ai_ask_cards'])
        self.run_step(api, 'o')
        self.assertEqual(api.on(), [])

    def test_choosing_here_answers_the_question_in_the_app(self):
        earlier = {k: True for k in options.ASK_KEYS}  # an install from before #276 was fixed
        some = ['y'] * 2 + ['n'] * (self.N - 2)
        for answers, on in ((['']), list(options.ASK_KEYS)), (['c', *some, ''], ['ai_ask_cards', 'ai_chat_names']), (['o'], []):
            api = FakeApi(dict(earlier, notify={}))
            self.assertTrue(options.asked(api.raw))
            said = self.run_step(api, *answers)
            self.assertNotIn("They're off unless", said)
            self.assertIs(api.posts[-1]['answered'], True)
            self.assertEqual(([k for k in api.on() if k != 'notifications'], options.asked(api.raw)), (on, []))
        for args in (('--set', 'ai_chat_names=off'), ('--new-options',)):
            api = FakeApi(dict(earlier))
            self.main(api, *args)
            self.assertTrue(options.asked(api.raw), 'one setting, or the note, is not an answer about the rest')
        api = FakeApi(dict(earlier))
        self.run_step(api, 'c', 'n')  # stopped halfway
        self.assertTrue(options.asked(api.raw))

    def test_a_new_setting_is_mentioned_once(self):
        api = FakeApi(dict(options.fresh(), options_seen=[k for k in options.SETUP_KEYS if k != 'ai_ask_cards']))
        self.assertIn("New since you last looked: Summarize waiting chats. It's off.", self.run_step(api, ''))
        self.assertNotIn('New since', self.run_step(api, ''))

    def test_nobody_there_and_an_old_server_change_nothing(self):
        api = FakeApi()
        self.assertIn('All the optional settings are off.', self.run_step(api, yes=True))
        self.assertEqual(api.posts, [])
        self.assertIn('Could not read them', self.run_step(FakeApi(broken=True)))

    def main(self, api, *argv):
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(setup, 'Api', lambda base: api), contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = setup.main(list(argv))
        return rc, out.getvalue() + err.getvalue()

    def test_flags(self):
        api = FakeApi()
        rc, said = self.main(api, '--set', 'ai_chat_names=on,ai_ask_cards=on', '--set', 'notifications=ON')
        self.assertEqual((rc, api.on()), (0, ['ai_ask_cards', 'ai_chat_names', 'notifications']), said)
        self.assertEqual(self.main(api, '--set', 'ai_ask_cards=off')[0], 0)
        self.assertEqual(api.on(), ['ai_chat_names', 'notifications'])
        for bad in ('ai_ask_cards', 'ai_ask_cards=yes', '=on'):
            self.assertEqual(self.main(api, '--set', bad)[0], 2, bad)
        rc, said = self.main(api, '--set', 'ai_ask_cards=on,nope=on')
        self.assertEqual((rc, api.on()), (1, ['ai_chat_names', 'notifications']))
        self.assertIn('nope is not a setting', said)
        said = self.main(api, '--options')[1]
        self.assertRegex(said, r'ai_chat_names +on ')
        self.assertRegex(said, r'ai_ask_cards +off ')

    def test_an_address_with_set_is_used_too(self):
        api, used = FakeApi(), []
        with mock.patch.object(setup, 'step_address', lambda api, ask, given=None: used.append(given)):
            self.assertEqual(self.main(api, '--set', 'ai_chat_names=on', '--address', '192.0.2.7')[0], 0)
            self.assertEqual(self.main(api, '--options', '--address', '192.0.2.8')[0], 0)
            rc, said = self.main(api, '--set', 'ai_ask_cards=on', '--address', 'not an address')
        self.assertEqual((rc, api.on(), used), (2, ['ai_chat_names'], ['192.0.2.7', '192.0.2.8']))
        self.assertIn('is not an address', said)

    def test_lost_save_reply_does_not_report_old_settings(self):
        api = FakeApi()
        real = api.call

        def lost(method, *args, **kwargs):
            reply = real(method, *args, **kwargs)
            if method == 'POST':
                raise RuntimeError('connection lost')
            return reply

        api.call = lost
        said = self.run_step(api, 'c', 'y', *[''] * (self.N - 1), '')
        self.assertEqual(len(api.posts), 1)
        self.assertIn(setup.controller() + ' setup --options', said)
        self.assertNotIn('none of these changed', said)
        self.assertNotIn('All the optional settings are off.', said)

    def test_unreadable_reply_is_a_request_error(self):
        with mock.patch.object(setup.urllib.request, 'urlopen') as opened:
            for reply in (b'', b'{"saved":', b'null', b'{}', b'{"options":[]}', b'{"options":[{}]}'):
                opened.return_value.__enter__.return_value.read.return_value = reply
                with self.assertRaises(RuntimeError):
                    setup.Api().call('POST', '/api/setup/options', {})

    def test_settings_reply_without_news_still_works(self):
        view = options.setup_view({})
        view.pop('new', None)
        with mock.patch.object(setup.urllib.request, 'urlopen') as opened:
            opened.return_value.__enter__.return_value.read.return_value = json.dumps(view).encode()
            result = setup.Api().call('GET', '/api/setup/options')
            self.assertEqual(result['options'], view['options'])
            self.assertFalse(setup.say_new(result, setup.Ask()))

    def test_stopping_while_it_saves_does_not_say_nothing_changed(self):
        api = FakeApi()
        real = api.call
        api.call = lambda method, *a, **k: real(method, *a, **k) if method == 'GET' else (_ for _ in ()).throw(KeyboardInterrupt)
        said = self.run_step(api, 'c', 'y', *[''] * (self.N - 1), '')
        self.assertIn('may have changed', said)
        self.assertNotIn('none of these changed', said)

    def test_the_windows_script_takes_a_list_or_a_text(self):
        ps = (Path(setup.__file__).parent / 'install-server.ps1').read_text(encoding='utf-8')
        self.assertIn('[string[]]$Set', ps)
        self.assertIn("$SetText = $Set -join ','", ps)
        self.assertIn('--set $SetText', ps)
        self.assertEqual(setup.parse_set(['a=on, b=off']), {'a': True, 'b': False})

    def test_update_keeps_each_single_choice_and_announces_a_new_one_once(self):
        for key in options.SETUP_KEYS:
            with self.subTest(key=key):
                api = FakeApi()
                self.assertEqual(self.main(api, '--set', key + '=on')[0], 0)
                self.assertEqual(api.on(), [key])
                new = 'ai_chat_names' if key != 'ai_chat_names' else 'ai_ask_cards'
                api.raw['options_seen'] = [k for k in options.SETUP_KEYS if k != new]
                updated = FakeApi(dict(api.raw))
                code, said = self.main(updated, '--new-options')
                self.assertEqual(code, 0, said)
                self.assertIn('Name new chats' if new == 'ai_chat_names' else 'Summarize waiting chats', said)
                self.assertEqual(self.main(FakeApi(dict(updated.raw)), '--new-options'), (0, ''))
                self.assertEqual(updated.on(), [key])

    def test_the_installer_mentions_a_new_one_once(self):
        api = FakeApi(dict(options.fresh(), options_seen=[k for k in options.SETUP_KEYS if k != 'ai_chat_names']))
        self.assertIn('Name new chats', self.main(api, '--new-options')[1])
        self.assertEqual(self.main(api, '--new-options'), (0, ''))
        self.assertEqual(api.on(), [])


if __name__ == '__main__':
    unittest.main()
