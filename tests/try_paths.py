"""Integration cases for scripts/checks/tries/paths.py, outside ordinary discovery."""
from contextlib import contextmanager
import http.client
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest

LOCAL = '127.0.0.1'
DEAD = 'http://127.0.0.1:1'


@contextmanager
def serving(app):
    import server
    with server.make_server(LOCAL, 0, app) as listener:
        thread = threading.Thread(target=listener.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        try:
            yield listener.server_address[1]
        finally:
            listener.shutdown()
            thread.join(2)


def request(port, path, body=None, ua='SwitchboardDesktop/1.0'):
    c = http.client.HTTPConnection(LOCAL, port, timeout=4)
    try:
        c.request('GET' if body is None else 'POST', path, None if body is None else json.dumps(body),
                  {'X-Switchboard': '1', 'Content-Type': 'application/json', 'User-Agent': ua})
        reply = c.getresponse()
        if reply.status != 200:
            raise AssertionError(f'{path} returned {reply.status}')
        return json.loads(reply.read())
    finally:
        c.close()


class HttpPaths(unittest.TestCase):
    def setUp(self):
        home = Path(os.environ['SB_TRIES_HOME']).resolve()
        self.assertEqual(home, Path.cwd().resolve())
        self.assertEqual(home, Path.home().resolve())
        self.assertTrue(Path(os.environ['SB_TESTS_TMP']).resolve().is_relative_to(home))
        for key in ('SWITCHBOARD_NODE_CONTROL', 'SWITCHBOARD_HUB_URL'):
            self.assertEqual(os.environ.get(key), DEAD)

    def fixture(self, kind):
        case = kind()
        self.addCleanup(case.doCleanups)
        case.setUp()
        self.addCleanup(case.tearDown)
        return case

    def test_two_clients_dismiss_a_cold_question(self):
        from tests import test_alerts as alerts
        case = self.fixture(alerts.Base)
        row = alerts.asks(ctx=300000, cache_expires_at=alerts.NOW + 60)
        case.look(0, row)
        case.look(11, row)
        phone = 'SwitchboardApp/1.0'
        with serving(case.app) as port:
            alert, = request(port, '/api/alerts')['alerts']
            case.now[0] += 110
            board = request(port, '/api/sessions', ua=phone)
            desk = next(m for m in board['machines'] if m['name'] == 'desk')
            chat, = desk['sessions']
            self.assertEqual((chat['activity'], chat['cache']), ('needs', 'cold'))
            self.assertEqual(board['alerts'], [alert])
            op = {'dismiss': alert['id']}
            self.assertEqual(request(port, '/api/alerts', op, phone)['dismissed'], 1)
            self.assertEqual(request(port, '/api/alerts')['alerts'], [])
            self.assertEqual(request(port, '/api/alerts', op)['dismissed'], 0)
            self.assertEqual(request(port, '/api/summary')['needs_you'], 1)

    def test_queue_across_two_restarts(self):
        from tests.test_later import Later
        case = self.fixture(Later)
        text = 'Keep + and two lines.\nSecond line.'
        with serving(case.app) as port:
            def queue(prompt):
                return request(port, '/api/new', dict(machine='desk', folder='switchboard',
                                                       prompt=prompt, when={'kind': 'on'}))['later']
            keep, cancel = queue(text), queue('Do not run')
            self.assertNotEqual(keep, cancel)
            request(port, '/api/later', dict(op='cancel', id=cancel))
            self.assertEqual(case.starts(), [])
        case.app = case.boot()
        with serving(case.app) as port:
            item = request(port, '/api/later/' + keep)['item']
            self.assertEqual((item['state'], item['prompt']), ('waiting', text))
            case.back()
            case.until(keep, 'started')
        case.app = case.boot()
        case.app.feat.later.tick()
        with serving(case.app) as port:
            self.assertEqual(request(port, '/api/later/' + keep)['item']['state'], 'started')
            self.assertEqual(case.starts(), [text])

    def test_move_preview_then_retry_from_another_client(self):
        from tests.test_handover_server import ContinueMoveServerTest, SID
        case = self.fixture(ContinueMoveServerTest)
        app, machines = case.setup_pair()
        body = dict(machine='desk', sid=SID, to='tower', folder='moved')
        with serving(app) as port:
            preview = request(port, '/api/continue', dict(body, preview=True))
            self.assertEqual([c['mode'] for c in preview['choices']], ['summary', 'whole'])
            self.assertFalse(machines.got('import_chat'))
            body.update(mode='whole', request_id='repeat-1234')
            job = request(port, '/api/continue', body)['job']
            self.assertEqual(case.wait(app, job)['state'], 'done')
            self.assertEqual(request(port, '/api/continue', body, 'SwitchboardApp/1')['job'], job)
            self.assertEqual(len(machines.got('import_chat')), 1)
            self.assertEqual(len(machines.got('supersede')), 1)

    def test_switch_model_over_http(self):
        from tests.test_handover_server import HandoverServerTest, SID
        case = self.fixture(HandoverServerTest)
        app = case.app(agent='codex', account='cx')
        with serving(app) as port:
            r = request(port, '/api/handover', dict(machine='desk', sid=SID, agent='codex',
                                                     model='gpt-6-codex', effort='low'))
            self.assertEqual(case.wait(app, r['job'])['state'], 'done')
            resume, = case.m.got('resume')
            self.assertEqual((resume['relaunch'], resume['model'], resume['effort']), (True, 'gpt-6-codex', 'low'))
            self.assertFalse(case.m.got('start'))

    def test_wake_from_two_clients(self):
        from unittest import mock
        from tests.test_sleep import Quiet, SleepTest, cold, sid, test_reaper
        case = self.fixture(SleepTest)
        with mock.patch.object(test_reaper, 'Machine', Quiet):
            app = case.start()
        case.m.sessions['desk'] = [cold(1, 30, limit=1_000_000, ctx=165_000)]
        self.assertEqual(case.look(app), [sid(1)])
        self.assertEqual(case.m.sessions['desk'][0]['status'], 'stopped')
        case.m.features += ('answer', 'relaunch')
        app.fleet.poll()
        # Keep the first job in flight until both clients have heard back.
        release = threading.Event()
        self.addCleanup(release.set)
        app._drive = lambda jid: release.wait(10)
        body = dict(machine='desk', sid=sid(1))
        with serving(app) as port:
            self.assertTrue(request(port, '/api/wake', body)['asleep'])
            self.assertFalse(app.jobs)
            job = request(port, '/api/wake', dict(body, how='whole'))['job']
            again = request(port, '/api/wake', dict(body, how='summary'), 'SwitchboardApp/1')
            self.assertEqual(again['job'], job)
            self.assertEqual(list(app.jobs), [job])
            self.assertEqual(app.jobs[job]['kind'], 'resume')

    def test_stop_then_install_again(self):
        from tests import test_install_stopped as stopped
        case = self.fixture(stopped.StoppedInstallTest)
        shutil.copy(stopped.scripts.ROOT / 'server/leftovers.py', case.kits[stopped.NEW] / 'server/leftovers.py')
        steps, errors = case.first('plain', 0, '')
        self.assertFalse(errors)
        self.assertGreater(steps, 3)
        _, errors = case.first('plain', steps // 2, 'again')
        self.assertFalse(errors)

    def test_last_of_ten_thousand(self):
        from tests.test_scale import _setup_app
        with tempfile.TemporaryDirectory() as folder:
            app = _setup_app(10000, 0, Path(folder))
            with serving(app) as port:
                for endpoint, key, field in [('machines', 'machines', 'name'), ('accounts/destinations', 'rows', 'machine')]:
                    path = '/api/' + endpoint + '?limit=2'
                    first = request(port, path)
                    self.assertEqual([r[field] for r in first[key]], ['m0000', 'm0001'])
                    second = request(port, path + '&after=' + first['after'])
                    self.assertEqual([r[field] for r in second[key]], ['m0002', 'm0003'])
                    last = request(port, path + '&q=HOST%209999')
                    self.assertEqual([r[field] for r in last[key]], ['m9999'])
                    self.assertIsNone(last['after'])

    def test_disconnect_rejoin_remove(self):
        from tests.e2e.lab import Lab, ROOT, free_port
        lab = Lab(poll=1)
        self.addCleanup(lab.stop)
        state = lab.ctrl / 'state'
        state.mkdir()
        port, control = free_port(), free_port()
        address = f'{LOCAL}:{port}'
        lab.env.update(LAB_HUB='1', SWITCHBOARD_HUB_URL='http://' + address, SWITCHBOARD_HUB_PORT=str(port))
        hub_home = lab.tmp / 'hub'
        hub_home.mkdir()
        hub_env = dict(os.environ, HOME=str(hub_home), SWITCHBOARD_HUB_LISTEN=address,
                       SWITCHBOARD_HUB_TUNNEL_LISTEN=f'{LOCAL}:0',
                       SWITCHBOARD_MACHINES=str(state / 'machines.json'), SWITCHBOARD_TERM_KEY=str(hub_home / 'term.key'))

        def stop(proc):
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(2)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(2)

        def spawn(key, env, *args):
            proc = subprocess.Popen([os.environ[key], *args], env=env, stdin=subprocess.DEVNULL,
                                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            self.addCleanup(stop, proc)
            return proc

        def nodes():
            return request(port, '/internal/nodes')['nodes']

        def start_hub():
            hub = spawn('SB_HUB_BIN', hub_env)

            def ready():
                self.assertIsNone(hub.poll())
                try:
                    return isinstance(nodes(), list)
                except OSError:
                    return False
            lab.wait(ready, 5)
            return hub

        hub = start_hub()
        lab.start(timeout=8, caps=False)
        pair = request(lab.port, '/api/pair', {})
        # The home offers its network address where it has one. This trial stays on loopback.
        self.assertEqual(pair['hub'].rpartition(':')[2], str(port))
        home = lab.tmp / 'member'
        (home / 'Desktop' / 'Claude').mkdir(parents=True)
        files = home / '.claude' / 'switchboard'
        env = dict(os.environ, HOME=str(home), SWITCHBOARD_NODE_CONFIG=str(home / 'node.json'),
                   SWITCHBOARD_SB=str(ROOT / 'agent/sb.py'), SWITCHBOARD_PYTHON=sys.executable,
                   SWITCHBOARD_NODE_CONTROL=f'http://{LOCAL}:{control}', SB_HOME=str(files),
                   SWITCHBOARD_NODE_HUB=address, SWITCHBOARD_NODE_API_TARGET=f'{LOCAL}:{lab.port}',
                   SWITCHBOARD_NODE_HUB_TARGET=f'{LOCAL}:1', SWITCHBOARD_NODE_BIND=f'{LOCAL}:0',
                   SWITCHBOARD_NODE_API_FORWARD='off', SWITCHBOARD_NODE_HUB_FORWARD='off')
        pairer = spawn('SB_NODE_BIN', env, 'pair', address, pair['code'], '--name', 'member', '--label', 'Member')
        self.assertEqual(pairer.wait(5), 0)
        member = spawn('SB_NODE_BIN', env, 'run')

        def online():
            self.assertIsNone(member.poll())
            return any(n['name'] == 'member' and n['online'] for n in nodes())

        def transfer(name):
            data = (name + ' through the link').encode()
            status, result = lab.upload('member', name, data)
            self.assertEqual(status, 200, result)
            path = Path(result['path']).resolve()
            self.assertTrue(path.is_relative_to(files / 'uploads'))
            self.assertEqual(path.read_bytes(), data)

        lab.wait(online, 8)

        def on_board():
            return any(m['name'] == 'member' and m['online'] and 'upload' in m['features']
                       for m in lab.sessions()['machines'])
        lab.wait(on_board, 10)
        transfer('before.txt')
        stop(hub)
        with self.assertRaises(ConnectionRefusedError):
            nodes()
        start_hub()
        lab.wait(online, 12)
        lab.wait(on_board, 10)
        transfer('after.txt')
        request(lab.port, '/api/machines', dict(op='remove', machine='member'))
        lab.wait(lambda: all(n['name'] != 'member' for n in nodes()), 4)
        lab.wait(lambda: all(m['name'] != 'member' for m in lab.sessions()['machines']), 4)
        self.assertEqual(lab.upload('member', 'removed.txt', b'no')[0], 400)
        self.assertFalse(list(files.rglob('removed.txt')))
