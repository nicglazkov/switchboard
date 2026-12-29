"""server/ports.py (which ports this home computer uses, and which program has one that is taken), and the installer
over a port that another program has. The other program is a small server this test starts itself, on a free port."""
import contextlib, io, json, os, re, select, socket, subprocess, sys, tempfile, time, unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
import durable, keys, nodes, ports  # noqa: E402
from tests.helpers import free_port  # noqa: E402
from tests.test_install_server import BAD_SERVER, GOOD_SERVER, HUB, LOGGED, MV, SYSTEMCTL, UNAME, Installs  # noqa: E402

OTHER = '''import http.server, socket, sys
socket.getfqdn = lambda *a: ""
class H(http.server.BaseHTTPRequestHandler):
    server_version = sys.argv[2]
    def do_GET(self):
        self.send_response(404)
        self.end_headers()
    def log_message(self, *a):
        pass
http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
'''


KEYS_PY = 'import os, sys\nprint({"mode": "both", "old": os.environ.get("SB_TEST_OLD", "")}[sys.argv[1]])\n'


def with_keys(test):
    """Each kit of this test has a keys.py: keys are on, and SB_TEST_OLD is what it says about an older switchboard-node."""
    kit = test.kit

    def made(*a):
        f = kit(*a)
        (f.parents[2] / 'server' / 'keys.py').write_text(KEYS_PY)
        return f
    test.kit = made


def other(test, folder, says='Else', name='app.py'):
    """(process, port) of another program that listens here."""
    f = Path(folder) / name
    f.write_text(OTHER)
    port = free_port(lease=test.addCleanup)
    p = subprocess.Popen([sys.executable, str(f), str(port), says], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    test.addCleanup(p.wait)
    test.addCleanup(p.kill)
    end = time.monotonic() + 30
    while True:
        try:
            socket.create_connection(('127.0.0.1', port), timeout=0.2).close()
            return p, port
        except OSError:
            test.assertIsNone(p.poll())
            if time.monotonic() >= end:
                raise AssertionError('the other program did not start')
            time.sleep(0.01)


class Which(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.cfg = Path(d.name)
        self.env = {'SWITCHBOARD_CONFIG_DIR': str(self.cfg)}

    def test_the_usual_ones_then_the_file_then_the_environment(self):
        self.assertEqual(ports.read(self.env), (8130, 8131, 8132))
        ports.save(self.cfg, (8140, 8131, 8142))
        self.assertEqual(ports.read(self.env), (8140, 8131, 8142))
        self.assertEqual(ports.read(dict(self.env, SWITCHBOARD_DOWNLOADS_PORT='9000')), (8140, 9000, 8142))

    def test_a_file_that_makes_no_sense_counts_as_none(self):
        for bad in ('{"server":[],"downloads":8131,"hub":8132}', '[' * 3000 + ']' * 3000, '', 'no', '[]', '{}', '{"server": 8140}', '{"server": "8140", "downloads": 8131, "hub": 8132}',
                    '{"server": 8131, "downloads": 8131, "hub": 8132}', '{"server": 80, "downloads": 8131, "hub": 8132}',
                    '{"server": true, "downloads": 8131, "hub": 8132}'):
            (self.cfg / 'ports.json').write_text(bad)
            self.assertEqual(ports.read(self.env), ports.USUAL, bad)
        (self.cfg / 'ports.json').write_text('{"server": 8140, "downloads": 8131, "hub": 8136}')
        self.assertEqual(ports.read(self.env), ports.USUAL, 'never the port the hub keeps for paired computers')

    def test_the_addresses_in_server_json_move_with_the_port(self):
        (self.cfg / 'server.json').write_text(json.dumps({'keys': 'both', 'origins': [
            'http://192.0.2.10:8130', 'http://studio.local:8130', 'https://home.example.com', 'http://192.0.2.10:9000']}))
        self.assertTrue(ports.save(self.cfg, (8140, 8131, 8132)))
        self.assertEqual(json.loads((self.cfg / 'server.json').read_text()), {'keys': 'both', 'origins': [
            'http://192.0.2.10:8140', 'http://studio.local:8140', 'https://home.example.com', 'http://192.0.2.10:9000']})
        self.assertFalse(ports.save(self.cfg, (8140, 8131, 8132)))
        self.assertTrue(ports.save(self.cfg, ports.USUAL))
        self.assertIn('http://192.0.2.10:8130', (self.cfg / 'server.json').read_text())

    def test_port_move_does_not_replace_an_unreadable_baseline(self):
        path = self.cfg / 'ports.json'
        for bad in ('{', '[]', '{"server":8130,"downloads":8131,"hub":8132,"moving_from":[1]}'):
            path.write_text(bad)
            with self.assertRaises(OSError):
                ports.save(self.cfg, (8140, 8141, 8142))
            self.assertEqual(path.read_text(), bad)

    def test_interrupted_port_change_recovers_at_each_write(self):
        import durable
        put = durable.put
        target = (8140, 8131, 8142)
        for stop in (2, 3, 4):
            for action in ('startup', 'retry', 'rollback'):
                cfg = self.cfg / (action + str(stop))
                cfg.mkdir()
                server = cfg / 'server.json'
                node = cfg / 'node.json'
                server.write_text('{"origins":["http://127.0.0.1:8130"]}')
                node.write_text('{"hub":"127.0.0.1:8132"}')
                calls = []

                def interrupted(path, *args, **kw):
                    calls.append(path)
                    if len(calls) == stop:
                        raise OSError('interrupted')
                    return put(path, *args, **kw)

                with self.subTest(action=action, stop=stop), mock.patch.dict(os.environ, SWITCHBOARD_NODE_CONFIG=str(node)):
                    with mock.patch.object(durable, 'put', side_effect=interrupted), self.assertRaises(OSError):
                        ports.save(cfg, target)
                    self.assertEqual(ports.kept(cfg), target)
                    final = ports.USUAL if action == 'rollback' else target
                    self.assertTrue(ports.recover(cfg) if action == 'startup' else ports.save(cfg, final))
                    self.assertFalse(ports.recover(cfg))
                    self.assertEqual(ports.kept(cfg), final)
                    self.assertEqual(json.loads(server.read_text())['origins'], [f'http://127.0.0.1:{final[0]}'])
                    self.assertEqual(json.loads(node.read_text())['hub'], f'127.0.0.1:{final[2]}')

    def test_moved_addresses_reach_helper_and_pairing(self):
        base = 'http://studio.local'
        server = self.cfg / 'server.json'
        server.write_text(json.dumps(dict(origins=[base + ':8130/', 'https://studio.local:8130'])))
        downloads = self.cfg / 'downloads.json'
        downloads.write_text(json.dumps(dict(node=base + ':8131/node', url='http://other.example:8131/app')))
        ports.save(self.cfg, (8140, 8141, 8142))
        origins = json.loads(server.read_text())['origins']
        self.assertEqual(origins, [base + ':8140/', 'https://studio.local:8130'])
        self.assertEqual(nodes.fleet_mod.helper_servers(origins), origins)
        self.assertEqual(json.loads(downloads.read_text()), dict(node=base + ':8141/node', url='http://other.example:8131/app'))
        for path in (server, downloads):
            self.assertEqual(path.read_bytes(), path.with_suffix('.json.bak').read_bytes())
        with mock.patch.dict(os.environ), mock.patch.object(nodes, 'HUB_PORT', 8142), \
                mock.patch.object(nodes, 'DOWNLOADS_PORT', 8141), \
                mock.patch.object(nodes, 'hub_call', return_value=dict(code='K7M2QX', expires=600)):
            os.environ.pop('SWITCHBOARD_DOWNLOADS', None)
            got = nodes.pair('127.0.0.1:8140', cfg_dir=self.cfg, origins=origins, kit_node=self.cfg / 'node')
        self.assertEqual(got['hub'], 'studio.local:8142')
        for line in got['install'].values():
            self.assertIn('studio.local:8141/node', line)
            self.assertIn('studio.local:8142', line)

    def test_interrupted_port_change_can_resume_or_roll_back(self):
        server, node = self.cfg / 'server.json', self.cfg / 'node.json'
        target = (8140, 8141, 8142)
        put = durable.put

        def fail(path, *args, **kw):
            if path == node:
                raise OSError('busy')
            put(path, *args, **kw)

        for finish in (ports.USUAL, target):
            server.write_text(json.dumps(dict(origins='http://studio.local:8130')))
            node.write_text(json.dumps(dict(hub='studio.local:8132')))
            with mock.patch.dict(os.environ, SWITCHBOARD_NODE_CONFIG=str(node)):
                with mock.patch.object(durable, 'put', side_effect=fail), self.assertRaises(OSError):
                    ports.save(self.cfg, target)
                self.assertEqual(ports.kept(self.cfg), target)
                self.assertTrue(ports.save(self.cfg, finish))
            self.assertEqual(json.loads(server.read_text())['origins'], f'http://studio.local:{finish[0]}')
            self.assertEqual(json.loads(node.read_text())['hub'], f'studio.local:{finish[2]}')
            self.assertEqual(ports.kept(self.cfg), finish)
            self.assertNotIn('moving_from', json.loads((self.cfg / 'ports.json').read_text()))

    def test_this_computers_own_link_moves_with_the_hub(self):
        (self.cfg / 'server.json').write_text(json.dumps({'origins': ['http://192.0.2.10:8130']}))
        node = self.cfg / 'node.json'
        for hub, then in (('127.0.0.1:8132', '127.0.0.1:8142'), ('[::1]:8132', '[::1]:8142'), ('192.0.2.10:8132', '192.0.2.10:8142'),
                          ('192.0.2.77:8132', '192.0.2.77:8132'), ('127.0.0.1:9132', '127.0.0.1:9132'), ('', ''), ('[x:8132', '[x:8132')):
            with self.subTest(hub), mock.patch.dict(os.environ):
                os.environ.pop('SWITCHBOARD_NODE_CONFIG', None)
                was = {'hub': hub, 'machine': 'studio', 'token': 't', 'home': None}
                node.write_text(json.dumps(was))
                ports.save(self.cfg, (8130, 8131, 8142))
                self.assertEqual(json.loads(node.read_text()), dict(was, hub=then))
                ports.save(self.cfg, ports.USUAL)
                self.assertEqual(json.loads(node.read_text()), was, 'and back, after an update that failed')

    def test_a_helper_that_only_knows_the_usual_ports_is_named(self):
        old = {'role': 'home', 'version': '0.9.33'}
        def on(*at, file=True):
            return mock.patch.multiple(ports, read=mock.Mock(return_value=at), kept=mock.Mock(return_value=at if file else None))
        with on(8140, 8131, 8142):
            self.assertIn('ports 8130 and 8132, but they are on 8140 and 8142', nodes.too_old(old))
            self.assertIsNone(nodes.too_old(dict(old, server='127.0.0.1:8140')))
            self.assertIsNone(nodes.too_old(dict(old, role='member')))
        with on(8130, 8131, 8142):
            self.assertIn('so no device can be added or removed with a key', nodes.too_old(old))
        with on(8140, 8131, 8142, file=False):
            self.assertIsNone(nodes.too_old(old), 'a home that sets its ports in the environment tells its node so too')
        with on(8130, 8141, 8132):
            self.assertIsNone(nodes.too_old(old), 'only the downloads moved, and no device asks for those with a key')

    def test_the_line_that_replaces_an_older_helper_is_the_one_for_this_computer(self):
        with tempfile.TemporaryDirectory(prefix='a b') as d:
            self.assertIsNone(nodes.newer_line(d, 'linux'), 'nothing to install from')
            for system, name in (('linux', 'switchboard-node-linux'), ('darwin', 'switchboard-node-mac'), ('win32', 'switchboard-node.exe')):
                f = Path(d) / name
                f.write_text('x')
                line = nodes.newer_line(d, system)
                self.assertEqual(line, f'& "{f}" install' if system == 'win32' else f"chmod +x '{f}' && '{f}' install")

    def test_the_status_says_that_the_helper_is_too_old(self):
        out = io.StringIO()
        with tempfile.TemporaryDirectory() as d:
            for mode, want in (('both', 'the node is old.\n'), ('off', '')):
                (Path(d) / 'server.json').write_text(json.dumps({'keys': mode}))
                out.seek(0), out.truncate()
                with contextlib.redirect_stdout(out), mock.patch.object(nodes, 'control_call', return_value={}), \
                        mock.patch.object(nodes, 'too_old', return_value='the node is old.'):
                    self.assertEqual(keys.main(['old', '--config', d]), 0)
                self.assertEqual(out.getvalue(), want)

    def test_nothing_is_written_for_the_usual_ones(self):
        self.assertFalse(ports.save(self.cfg, ports.USUAL))
        self.assertEqual(list(self.cfg.iterdir()), [])

    def test_a_free_one_in_the_place_of_each_that_is_taken(self):
        pick = lambda *busy: ports.pick(ports.USUAL, lambda p: p in busy)
        self.assertEqual(pick(), (8130, 8131, 8132))
        self.assertEqual(pick(8130), (8140, 8131, 8132))
        self.assertEqual(pick(8130, 8140, 8132), (8150, 8131, 8142))
        self.assertEqual(ports.pick((8120, 8126, 8127), lambda p: p < 8130), (8140, 8146, 8147), 'never 8130, 8136 or 8137')

    def test_occupied_ports_at_the_top_of_each_range_can_move(self):
        busy = {65535, 32767, 8140}
        self.assertEqual(ports.pick((65535, 8141, 32767), busy.__contains__), (8142, 8141, 8143))

    def test_the_lines_for_a_new_computer_carry_ports_that_are_not_the_usual_ones(self):
        self.assertNotIn('port', str(nodes.agent_lines('192.0.2.10', 'K7M2QX')).lower())
        with mock.patch.object(nodes, 'DOWNLOADS_PORT', 8141), mock.patch.object(nodes, 'HUB_PORT', 8142):
            got = nodes.agent_lines('192.0.2.10', 'K7M2QX')
        self.assertEqual(got['linux'], 'curl -fsSL http://192.0.2.10:8141/install-agent.sh | bash -s -- --server 192.0.2.10 '
                                       '--code K7M2QX --downloads-port 8141 --hub-port 8142')
        self.assertTrue(got['windows'].endswith('-Code K7M2QX -DownloadsPort 8141 -HubPort 8142'), got['windows'])


class Who(unittest.TestCase):
    def test_what_a_program_is_called(self):
        for path, args, want in (
                ('/Applications/Docker.app/Contents/MacOS/com.docker.backend', [], 'Docker'),
                ('/usr/sbin/nginx', ['-g', 'daemon off;'], 'nginx'),
                ('nginx.exe', [], 'nginx'),
                ('/usr/bin/python3.12', ['-u', '/srv/app.py', '--password', 'x'], 'python3.12 (app.py)'),
                ('/usr/bin/python3', ['-m', 'http.server', '8130'], 'python3 (http.server)'),
                ('/usr/bin/python3', ['-c', 'secret'], 'python3'),
                ('/Library/Frameworks/Python.framework/Versions/3.13/Resources/Python.app/Contents/MacOS/Python', ['app.py'], 'Python (app.py)'),
                ('/usr/bin/node', ['a b; c'], 'node'), ('', [], None)):
            self.assertEqual(ports.called(path, args), want)

    def test_what_is_said(self):
        self.assertEqual(ports.sentence(8130, 'nginx', False), 'nginx already uses port 8130.')
        self.assertEqual(ports.sentence(8130, 'python3 (server.py)', True), 'Another Switchboard on this computer already uses port 8130.')
        self.assertEqual(ports.sentence(8130, None, False), "Another program already uses port 8130. Its name couldn't be found.")

    def test_a_listener_in_windows_own_words(self):
        said = '''
Aktive Verbindungen

  Proto  Lokale Adresse         Remoteadresse          Status           PID
  TCP    0.0.0.0:8130           0.0.0.0:0              ABHÖREN         4711
  TCP    0.0.0.0:18130          0.0.0.0:0              ABHÖREN         1
  TCP    192.0.2.10:8130        192.0.2.20:51000       HERGESTELLT     2
  TCP    [::]:8130              [::]:0                 ABHÖREN         4712
'''
        self.assertEqual(ports._windows_pids(said, 8130), [4711, 4712])

    def test_a_listener_on_linux(self):
        said = '''  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000:1FC2 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0 100 0 0 10 0
   1: 0100007F:1FC2 0100007F:C350 01 00000000:00000000 00:00000000 00000000  1000        0 4243 1 0 100 0 0 10 0
   2: 0100007F:1FC3 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4244 1 0 100 0 0 10 0
'''
        self.assertEqual(ports._linux_inodes(said, 8130), {'4242'})
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'net').mkdir()
            (root / 'net' / 'tcp').write_text(said)
            fd = root / '321' / 'fd'
            fd.mkdir(parents=True)
            for n in ('4', '5'):
                (fd / n).touch()
            with mock.patch.object(os, 'readlink', side_effect=[FileNotFoundError(), 'socket:[4242]']):
                self.assertEqual(ports._linux_pids(8130, tmp), [321])

    def test_a_real_one(self):
        from tests.helpers import require_process_list
        with tempfile.TemporaryDirectory() as d:
            p, port = other(self, d)
            self.assertTrue(ports.busy(port))
            name, ours = ports.who(port)
            self.assertFalse(ours)
            with self.subTest('listener name'):
                if os.name == 'nt' and name is None:
                    self.assertIsNone(p.poll())
                    self.assertIn(p.pid, ports.pids(port))
                    require_process_list(p.pid)
                self.assertIsNotNone(name)
            if os.name != 'nt':
                self.assertRegex(name, r'(?i)^python[\d.]* \(app\.py\)$')
            p2, port2 = other(self, d, says='Switchboard', name='server.py')
            self.assertTrue(ports.who(port2)[1])
            self.assertFalse(ports.busy(free_port()))
            self.assertIsNone(p.poll())

    @unittest.skipUnless(sys.platform.startswith('linux'), 'a program names itself through /proc')
    def test_a_name_that_is_not_utf8(self):
        p = subprocess.Popen([sys.executable, '-c', "import sys; open('/proc/self/comm', 'wb').write(b'caf\\xe9'); print('named', flush=True); sys.stdin.read()"],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.addCleanup(p.communicate)  # (closes its input, which ends it)
        self.assertEqual(p.stdout.readline(), b'named\n')
        self.assertEqual(Path('/proc', str(p.pid), 'comm').read_bytes(), b'caf\xe9\n')
        self.assertRegex(ports.name_of(p.pid), '^python')

    def test_the_hub_and_the_downloads_are_known_too(self):
        said = {'/healthz': b'{"ok":true,"service":"switchboard-hub"}'}
        with mock.patch.object(ports, '_ask', lambda port, path: ({}, said.get(path, b''))):
            self.assertTrue(ports.switchboard(1))
            said.clear()
            self.assertFalse(ports.switchboard(1))
            said['/node/SHA256SUMS'] = b'a' * 64 + b'  sb.py\n'
            self.assertTrue(ports.switchboard(1))

    def test_tunnel_port_8136_names_other_program_but_allows_hub(self):
        with mock.patch.object(ports, 'busy', return_value=True):
            with mock.patch.object(ports, 'who', return_value=('nginx', False)):
                self.assertEqual(ports.tunnel_taken(8136), 'nginx already uses port 8136.')
            with mock.patch.object(ports, 'who', return_value=('switchboard-hub', False)):
                self.assertIsNone(ports.tunnel_taken(8136))
        with mock.patch.object(ports, 'busy', return_value=False):
            self.assertIsNone(ports.tunnel_taken(8136))

    def test_old_desktop_detection_for_custom_hub_port(self):
        import term
        self.assertTrue(term.old_desktop_for_ports('SwitchboardDesktop/0.9.37'))
        self.assertFalse(term.old_desktop_for_ports('SwitchboardDesktop/0.9.38'))
        self.assertFalse(term.old_desktop_for_ports('SwitchboardDesktop/test'))
        self.assertTrue(term.loopback_host('127.0.0.1:8130'))
        self.assertTrue(term.loopback_host('localhost:8140'))
        self.assertFalse(term.loopback_host('192.0.2.10:8130'))


class TakenPort(Installs):
    """install-server.sh when another program has the server's port."""

    def setUp(self):
        super().setUp()
        self.program, self.taken = other(self, self.tmp)
        self.env['SWITCHBOARD_PORT'] = str(self.taken)

    def kept(self):
        return json.loads((self.home / '.config' / 'switchboard' / 'ports.json').read_text())

    def test_it_is_named_and_nothing_is_installed(self):
        code, out = self.install('1.0.0', '--no-hub')
        self.assertEqual(code, 1, out)
        self.assertRegex(out, rf'(?i)python[\d.]* \(app\.py\) already uses port {self.taken}\.')
        self.assertIn('--other-ports', out)
        self.assertFalse((self.share / 'app').exists())
        self.assertFalse((self.share / 'install.lock').exists(), 'refused first install must not leave install.lock')
        self.assertFalse(self.share.exists(), 'refused first install must not leave an empty share folder')
        self.assertIsNone(self.program.poll(), 'the other program still runs')

    def test_other_ports_and_an_update_that_keeps_them(self):
        # the stand-in server listens where the test says, so the port that will be picked is worked out first
        new = ports.pick((self.taken, int(self.env['SWITCHBOARD_DOWNLOADS_PORT']), int(self.env['SWITCHBOARD_HUB_PORT'])))[0]
        self.env.update(SB_TEST_PORT=str(new))
        del self.env['SWITCHBOARD_INSTALL_CHECK_URL']
        self.url = f'http://127.0.0.1:{new}/'
        code, out = self.install('1.0.0', '--no-hub', '--other-ports')
        self.assertEqual(code, 0, out)
        self.assertEqual(self.kept()['server'], new, out)
        self.assertEqual(self.answer(), '1.0.0')
        self.assertIsNone(self.program.poll())
        for k in ('SWITCHBOARD_PORT', 'SWITCHBOARD_DOWNLOADS_PORT', 'SWITCHBOARD_HUB_PORT'):
            del self.env[k]
        code, out = self.install('2.0.0', '--no-hub')  # as an update runs it: nothing said about ports
        self.assertEqual(code, 0, out)
        self.assertEqual(self.answer(), '2.0.0')
        code, out = self.run_script(self.bin / 'switchboard', 'status')
        self.assertIn(f'http://127.0.0.1:{new}  running', out)

    def in_a_terminal(self, version, answer):
        """(code, what is on the screen) of an install that is asked about in a terminal."""
        import pty
        mine, its = pty.openpty()
        env = dict(self.env, TERM='xterm', SWITCHBOARD_INSTALL_WAIT='10')
        env.pop('NO_COLOR')
        p = subprocess.Popen(['bash', str(self.kit(version)), '--no-setup', '--no-service', '--no-hub'], env=env, cwd=str(self.tmp),
                             stdin=its, stdout=its, stderr=its, start_new_session=True)
        os.close(its)
        self.addCleanup(p.kill)
        out, said, end = b'', False, time.monotonic() + 90
        while time.monotonic() < end:
            if select.select([mine], [], [], 0.2)[0]:
                try:
                    got = os.read(mine, 65536)
                except OSError:  # (Linux: the other end is closed)
                    break
                if not got:
                    break
                out += got
            elif p.poll() is not None:
                break
            if not said and b'[Y/n]' in out:
                said = True
                os.write(mine, answer)
        os.close(mine)
        return p.wait(10), re.sub(r'\x1b\[[0-9;?]*[A-Za-z]', '', out.decode('utf-8', 'replace')).replace('\r', '')

    def test_the_question_in_a_terminal(self):
        code, out = self.in_a_terminal('1.0.0', b'n\n')
        self.assertEqual(code, 1, out)
        self.assertIn('Use other ports for Switchboard? [Y/n]', out)
        self.assertIn(f'already uses port {self.taken}.', out)
        self.assertIn('Nothing was installed.', out)
        self.assertFalse((self.share / 'app').exists())
        new = ports.pick((self.taken, int(self.env['SWITCHBOARD_DOWNLOADS_PORT']), int(self.env['SWITCHBOARD_HUB_PORT'])))[0]
        self.env['SB_TEST_PORT'] = str(new)
        del self.env['SWITCHBOARD_INSTALL_CHECK_URL']
        self.url = f'http://127.0.0.1:{new}/'
        code, out = self.in_a_terminal('2.0.0', b'\n')
        self.assertEqual(code, 0, out)
        self.assertEqual(self.kept()['server'], new)
        self.assertEqual(self.answer(), '2.0.0')
        with_keys(self)
        self.env['SB_TEST_OLD'] = 'the node is old.'
        for k in ('SWITCHBOARD_PORT', 'SWITCHBOARD_DOWNLOADS_PORT', 'SWITCHBOARD_HUB_PORT'):
            del self.env[k]
        code, out = self.in_a_terminal('3.0.0', b'')
        self.assertEqual(code, 0, out)
        self.assertIn('switchboard-node on this computer is too old for these ports', out)
        self.assertIn(f'server :{new}', out)

    def test_ports_from_the_environment_that_the_file_cannot_keep(self):
        # a home that ran like this before goes on, and nothing is written for it
        for k in ('SWITCHBOARD_PORT', 'SWITCHBOARD_DOWNLOADS_PORT', 'SWITCHBOARD_HUB_PORT'):
            self.env[k] = str(self.port)
        code, out = self.install('1.0.0', '--no-hub')
        self.assertEqual(code, 0, out)
        self.assertEqual(self.answer(), '1.0.0')
        self.assertFalse((self.home / '.config' / 'switchboard' / 'ports.json').exists())

    def test_ports_that_make_no_sense(self):
        code, out = self.install('1.0.0', '--no-hub', '--ports', '8140,8140,80')
        self.assertEqual(code, 1, out)
        self.assertIn('three different ports', out)
        self.assertFalse((self.share / 'app').exists())


class MovedPorts(Installs):
    """An update that moves the ports and then fails: the server from before is there again on its own ports, with its hub."""
    KEYS = ('SWITCHBOARD_PORT', 'SWITCHBOARD_DOWNLOADS_PORT', 'SWITCHBOARD_HUB_PORT')
    # the stand-in server on the port that the real one would take
    SERVER = 'import os, ports\nos.environ["SB_TEST_PORT"] = str(ports.read()[0])\n' + GOOD_SERVER

    def setUp(self):
        super().setUp()
        self.was = [int(self.env.pop(k)) for k in self.KEYS]
        del self.env['SWITCHBOARD_INSTALL_CHECK_URL']
        self.new = []
        while len(self.new) < 3:
            p = free_port(lease=self.addCleanup)
            if p not in self.was + self.new:
                self.new.append(p)
        self.cfg = self.home / '.config' / 'switchboard'
        self.hub_args = ('--hub-binary', str(self.shim('hub-A', HUB % 'A')))

    def run_it(self, version, *args, server=None, **env):
        env.setdefault('SWITCHBOARD_INSTALL_WAIT', '1' if server else '20')
        return self.run_script(self.kit(version, server or self.SERVER), '--yes', '--no-setup', '--plain', *self.hub_args, *args, **env)

    def to(self, ports):
        return '--ports', ','.join(map(str, ports))

    def state(self, units):
        files = [self.cfg / 'ports.json', self.cfg / 'server.json', self.share / 'env', *(self.home / units).glob('*switchboard*')]
        return {f.name: f.read_text() for f in files if f.is_file()}

    def stand_ins(self):
        self.shim('mv', MV)
        self.shim('launchctl', LOGGED)
        self.shim('systemctl', SYSTEMCTL)
        return ('Linux', '.config/systemd/user', '*switchboard-downloads.service.new *'), ('Darwin', 'Library/LaunchAgents', '*com.switchboard.downloads.plist.new *')

    def test_the_service_files_go_back_too(self):
        for system, units, _ in self.stand_ins():
            with self.subTest(system):
                self.shim('uname', UNAME % system)
                self.cfg.mkdir(parents=True, exist_ok=True)
                (self.cfg / 'server.json').write_text(json.dumps({'origins': [f'http://studio.local:{self.was[0]}']}, indent=1))
                code, out = self.run_it(f'1.0.0-{system}', '--service', '--no-start', *self.to(self.was))
                self.assertEqual(code, 0, out)
                before = self.state(units)
                self.assertEqual(len(before), 6, before)
                self.assertIn(f':{self.was[2]}', ''.join(before.values()))
                code, out = self.run_it(f'2.0.0-{system}', *self.to(self.new), server=BAD_SERVER)  # (and nothing really starts it)
                self.assertEqual(code, 1, out)
                self.assertIn('was put back and started again', out)
                self.assertEqual(self.state(units), before)
                self.assertFalse((self.share / 'run' / 'ports-was').exists())
                # and an update that says nothing about ports keeps them
                code, out = self.run_it(f'3.0.0-{system}', '--no-start')
                self.assertEqual((code, self.state(units)), (0, before), out)

    def test_the_next_install_puts_them_back_after_one_that_was_killed(self):
        for system, units, at in self.stand_ins():
            with self.subTest(system):
                self.shim('uname', UNAME % system)
                code, out = self.run_it(f'1.0.0-{system}', '--service', '--no-start', *self.to(self.was))
                self.assertEqual(code, 0, out)
                before = self.state(units)
                self.shim('mv', MV.replace('-TERM', '-KILL'))
                code, out = self.run_it(f'2.0.0-{system}', '--no-start', *self.to(self.new), STOP_AT=at)
                self.assertNotEqual(code, 0, out)
                self.assertNotEqual(self.state(units), before)
                code, out = self.run_it(f'2.1.0-{system}', '--no-start', FAIL_AT='*.back *')
                self.assertNotEqual(code, 0, out)
                self.assertIn('restore the previous ports', out)
                self.assertTrue((self.share / 'run' / 'ports-was').is_dir())
                code, out = self.run_it(f'3.0.0-{system}', '--no-start')
                self.assertEqual((code, self.state(units)), (0, before), out)
                self.assertEqual(self.installed_version(), f'3.0.0-{system}')

    def test_paired_devices_go_on_only_when_the_helper_here_knows_the_ports(self):
        with_keys(self)
        self.url = f'http://127.0.0.1:{self.was[0]}/'
        code, out = self.run_it('1.0.0', '--no-service', *self.to(self.was))
        self.assertEqual(code, 0, out)
        self.assertNotIn('Devices paired', out)
        (self.cfg / 'server.json').write_text('{}')
        goes_on = 'Devices paired with a key go on as they are.'
        for version, at, old in (('2.0.0', self.new, 'the node is old.'), ('3.0.0', self.was, '')):
            code, out = self.run_it(version, '--no-service', *self.to(at), SB_TEST_OLD=old)
            self.assertEqual(code, 0, out)
            self.assertIn('The ports changed.', out)
            self.assertIn(f'change the port to {at[0]}', out)
            self.assertIn(f'new code and command for hub port {at[2]}', out)
            self.assertEqual((goes_on in out, 'the node is old.' in out), (not old, bool(old)), out)

    def test_background_processes_go_back_to_their_ports(self):
        """Also when the environment names them, which comes before ports.json."""
        self.url = f'http://127.0.0.1:{self.was[0]}/'
        code, out = self.run_it('1.0.0', '--no-service', *self.to(self.was))
        self.assertEqual((code, self.answer()), (0, '1.0.0'), out)
        env = self.share / 'env'
        env.write_text(f'export SWITCHBOARD_HUB_LISTEN=127.0.0.1:{self.was[2]}\n' + env.read_text())
        before = self.state('none')
        for version, env in (('2.0.0', {}), ('3.0.0', dict(zip(self.KEYS, map(str, self.was))))):
            with self.subTest(env=env):
                code, out = self.run_it(version, '--no-service', *self.to(self.new), server=BAD_SERVER, **env)
                self.assertEqual(code, 1, out)
                self.assertEqual((self.answer(), self.state('none')), ('1.0.0', before), out)

    def test_a_server_that_ran_runs_again_whatever_was_asked(self):
        """--no-start starts nothing new, and where the old one ran is asked on the ports it has, not on the new ones."""
        self.url = f'http://127.0.0.1:{self.was[0]}/'
        code, out = self.run_it('1.0.0', '--no-service', *self.to(self.was))
        self.assertEqual((code, self.answer()), (0, '1.0.0'), out)
        before = self.state('.config/systemd/user')
        _, units, at = self.stand_ins()[0]
        self.shim('uname', UNAME % 'Linux')
        code, out = self.run_it('2.0.0', '--no-start', '--service', *self.to(self.new), FAIL_AT=at)
        self.assertNotEqual(code, 0, out)
        self.assertEqual((self.answer(), self.state(units)), ('1.0.0', before), out)

    def test_a_home_whose_ports_are_in_the_environment_has_its_own_hub_there(self):
        env = dict(zip(self.KEYS, map(str, self.was)))
        code, out = self.run_it('1.0.0', '--no-service', '--no-start', **env)
        self.assertEqual(code, 0, out)
        (self.cfg / 'ports.json').unlink()  # (a version from before ports.json)
        s = socket.create_server(('127.0.0.1', self.was[2]))  # its hub
        self.addCleanup(s.close)
        self.url = f'http://127.0.0.1:{self.was[0]}/'
        code, out = self.run_it('2.0.0', '--no-service', **env)
        self.assertEqual((code, self.answer()), (0, '2.0.0'), out)
        self.assertNotIn('The ports changed', out)


del Installs  # (its own tests run in their own file)

if __name__ == '__main__':
    unittest.main()
