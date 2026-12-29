"""GET /api/updates (server/updates.py): what waits for a yes, for the app, the home server and each helper."""
import json, sys, threading, unittest, urllib.error, urllib.request
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
import fleet, nodes, server, serverctl, updates  # noqa: E402

LATEST = {'version': '0.9.24', 'files': {'mac': {'file': 'a', 'build': '20261220'}, 'server': {'file': 'k', 'build': ''}}}
MINE = updates.agent_build()


class ItemsTest(unittest.TestCase):
    def app(self, version, build='', system='mac', **kw):
        return updates.app_item(LATEST, 'notes', version, build, system, **kw)

    def test_the_app_hears_only_about_a_newer_build_for_its_own_system(self):
        self.assertEqual(self.app('0.9.23', '20261201')['want'], '0.9.24')
        self.assertIsNotNone(self.app('0.9.24', '20261201'), 'the same version built again')
        for v, b, s in (('0.9.24', '20261220', 'mac'), ('0.9.25', '1', 'mac'), ('0.9.24', '', 'mac'), ('0.9.23', '1', 'linux'), ('', '1', 'mac')):
            self.assertIsNone(self.app(v, b, s), (v, b, s))
        self.assertEqual(self.app('0.9.23', device='studio')['id'], 'app:studio')

    def server(self, have='0.9.23', state=None, why=None, latest=LATEST):
        return updates.server_item(latest, 'notes', have, state, why, 'Studio')

    def test_the_server_is_ready_running_or_failed(self):
        i = self.server()
        self.assertEqual((i['state'], i['can'], i['restarts']), ('ready', True, ['server', 'hub', 'downloads']))
        i = self.server(state={'version': '0.9.24', 'ok': None, 'step': 'downloading'})
        self.assertEqual((i['state'], i['step'], i['can']), ('running', 'downloading', False))
        i = self.server(state={'version': '0.9.24', 'ok': False, 'error': 'the release isn\'t signed'})
        self.assertEqual((i['state'], i['error'], i['can']), ('failed', "the release isn't signed", True))
        self.assertEqual(self.server(state={'version': '0.9.22', 'ok': False})['state'], 'ready', 'an old failure is over')

    def test_restart_list_tracks_the_installed_parts(self):
        with mock.patch.object(serverctl, 'hub_installed', return_value=False):
            self.assertEqual(self.server()['restarts'], ['server', 'downloads'])

    def test_later_on_an_offer_does_not_hide_a_failed_attempt(self):
        later = {'server': '0.9.24'}
        state = {'version': '0.9.24', 'started': 123.5, 'ok': None}
        def notice():
            return updates.finish([self.server(state=state)], later, {})[0]
        self.assertFalse(notice()['later'])
        state['ok'] = False
        self.assertFalse(notice()['later'])
        later = updates.put_off(later, {'id': 'server', 'target': notice()['target']})
        self.assertTrue(notice()['later'])
        state['started'] += 1
        self.assertFalse(notice()['later'])

    def test_the_server_goes_away_when_it_is_up_to_date_and_says_why_it_cannot(self):
        self.assertIsNone(self.server('0.9.24'))
        self.assertIsNone(self.server('0.9.25'))
        self.assertIsNone(self.server(latest={}), 'nothing is known of a newer one')
        i = self.server(why='On Windows, run the server installer again to update it.')
        self.assertEqual((i['can'], i['why_not'][:10]), (False, 'On Windows'))
        self.assertFalse(self.server(have='')['can'])

    def helpers(self, *machines, nodes=None, version='0.9.23'):
        return updates.helper_items(list(machines), nodes or {}, version, MINE, 'notes', lambda os_: f'line for {os_}')

    def test_each_computer_with_an_older_helper_is_listed(self):
        m = lambda name, agent, on=True: {'name': name, 'label': name.title(), 'online': on, 'os': 'linux', 'versions': {'agent': agent}}  # noqa: E731
        got = self.helpers(m('laptop', 'abc1234'), m('tower', MINE), m('studio', MINE), m('mini', 'abc1234'), m('off', 'abc1234', False),
                           {'name': 'new', 'online': False, 'versions': None},
                           nodes={'laptop': '0.9.23', 'tower': '0.9.21', 'studio': '0.9.23', 'mini': '0.9.24'})
        self.assertEqual([(i['machine'], i['parts'], i['state']) for i in got],
                         [('laptop', ['agent'], 'ready'), ('tower', ['node'], 'ready'), ('off', ['agent'], 'off')])
        self.assertEqual([i['restarts'] for i in got], [[], ['link'], []])
        self.assertEqual([i['needs_code'] for i in got], [False, True, False])
        self.assertIn('offline', got[2]['why_not'])
        self.assertEqual(got[0]['command'], 'line for linux')

    def test_later_holds_until_a_newer_version(self):
        later = updates.put_off({}, {'id': 'server', 'target': '0.9.24'})
        i, = updates.finish([self.server()], later, {'studio': 2, 'tower': 1})
        self.assertEqual((i['later'], i['chats'], i['chats_keep']), (True, 3, True))
        i, = updates.finish([self.server(latest=dict(LATEST, version='0.9.25'))], later, {})
        self.assertFalse(i['later'])
        self.assertEqual(updates.put_off(later, {'id': 'server', 'target': '0.9.24', 'later': False}), {})
        for bad in ({}, {'id': 'x', 'target': '1'}, {'id': 'server', 'target': '../x'}, {'id': 'server', 'target': '1', 'later': 'no'}, {'id': ['server'], 'target': '1'}):
            with self.assertRaises(ValueError):
                updates.put_off({}, bad)


class RouteTest(unittest.TestCase):
    def setUp(self):
        self.agent = 'abc1234'

        def transport(target, req, timeout):
            if target == 'me@tower' and self.off:
                raise OSError('no route')
            return {'ok': True, 'machine': 'tower', 'sessions': [], 'versions': {'agent': self.agent}, 'now': 0}
        self.off = False
        machines = [{'name': 'tower', 'label': 'Tower', 'target': 'me@tower', 'os': 'linux'}]
        self.app = server.App(fleet.Fleet(machines, transport), state_dir=mkdtemp(), web_dir=ROOT / 'server' / 'web', pusher=lambda *a: None)
        self.app.fleet.poll()
        self.app._look_for_builds = lambda: {'ok': True, 'latest': LATEST, 'page': 'https://example.org/notes'}
        httpd = server.make_server('127.0.0.1', 0, self.app)
        self.port = httpd.server_address[1]
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        self.addCleanup(httpd.server_close)
        self.addCleanup(httpd.shutdown)
        p = mock.patch.multiple(serverctl, version=lambda: ('0.9.23', ''), why_not=lambda *a: None)
        p.start()
        self.addCleanup(p.stop)

    def req(self, path, body=None):
        r = urllib.request.Request(f'http://127.0.0.1:{self.port}{path}', data=None if body is None else json.dumps(body).encode(),
                                   headers={'Content-Type': 'application/json', 'X-Switchboard': '1'})
        try:
            with urllib.request.urlopen(r, timeout=5) as resp:
                return resp.status, json.loads(resp.read())
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read())

    def test_one_list_that_empties_by_itself(self):
        _, d = self.req('/api/updates?app=0.9.23&build=1&os=mac&device=laptop')
        self.assertEqual([(i['id'], i['state']) for i in d['updates']], [('app:laptop', 'ready'), ('server', 'ready'), ('helper:tower', 'ready')])
        self.assertEqual(d['waiting'], 3)
        self.assertEqual(d['updates'][1]['notes'], 'https://example.org/notes')

        # later is kept, for this version only
        tower = d['updates'][2]
        self.assertEqual(self.req('/api/updates/later', {'id': tower['id'], 'target': tower['target']})[0], 200)
        self.assertEqual(self.req('/api/updates/later', {'id': 'nonsense'})[0], 400)
        _, d = self.req('/api/updates')
        self.assertEqual([(i['id'], i['later']) for i in d['updates']], [('server', False), ('helper:tower', True)])
        self.assertEqual(d['waiting'], 1)

        # a computer that goes off keeps its entry, and says so
        self.off = True
        self.app.fleet.poll()
        self.assertEqual(self.req('/api/updates')[1]['updates'][1]['state'], 'off')

        # an update that failed says why
        u = Path(self.app.state_dir) / 'update'
        u.mkdir()
        (u / 'state.json').write_text(json.dumps({'version': '0.9.24', 'ok': False, 'error': 'the installer stopped'}))
        self.assertEqual(self.req('/api/updates')[1]['updates'][0]['error'], 'the installer stopped')

        # everything up to date: nothing left
        self.off, self.agent = False, MINE
        self.app.fleet.poll()
        with mock.patch.object(serverctl, 'version', return_value=('0.9.24', '')):
            self.assertEqual(self.req('/api/updates')[1], {'ok': True, 'updates': [], 'waiting': 0, 'error': None})

    def test_a_server_without_a_release_key_cannot_update_itself(self):
        item = lambda: self.req('/api/updates')[1]['updates'][0]  # noqa: E731
        with mock.patch.object(serverctl, 'update_keys', return_value=['key']), \
                mock.patch.object(serverctl.releases_mod, 'repo', return_value='example/app'):
            self.assertEqual((item()['id'], item()['can'], item()['why_not']), ('server', True, None))
            with mock.patch.object(serverctl, 'update_keys', return_value=[]):
                i = item()
                self.assertEqual((i['can'], i['why_not'][:30]), (False, 'This server has no release key'))
            with mock.patch.object(serverctl.releases_mod, 'repo', return_value=None):  # the list came from a private page
                i = item()
                self.assertEqual((i['can'], i['why_not'][:38]), (False, 'Updates from GitHub are turned off on '))

    def test_the_line_for_a_computer(self):
        line = lambda host: self.app.updates_view({}, host)['updates'][1]['command']  # noqa: E731
        cfg = mock.Mock(origins=['http://127.0.0.1:8130', 'http://0.0.0.0:8130', 'http://10.0.0.5:8130'], local_only=False)
        with mock.patch.object(nodes, 'KIT_NODE', ROOT):
            for host in ('127.0.0.1:8130', '0.0.0.0:8130', 'LOCALHOST:8130'):
                self.assertIsNone(line(host), 'no address of this server that Tower could use is known')
            with mock.patch.object(self.app, 'server_cfg', cfg):
                for host in ('127.0.0.1:8130', 'localhost:8130', '[::1]:8130', '0.0.0.0:8130', '[::]:8130', '[::ffff:127.0.0.1]:8130',
                             '[::ffff:0.0.0.0]:8130', 'LOCALHOST:8130', 'localhost.:8130', '10.0.0.5:8130'):  # asked on this server: not the way to it from Tower
                    self.assertEqual(line(host), 'curl -fsSL http://10.0.0.5:8131/install-agent.sh | bash -s -- --server 10.0.0.5 --update', host)
        self.assertIsNone(line('10.0.0.5:8130'), 'this server hands out no downloads')

    def test_the_version_a_node_said_is_kept_while_it_is_away(self):
        row = {'name': 'tower', 'label': 'Tower', 'os': 'linux', 'online': True, 'since': 1, 'version': '0.9.20'}
        with mock.patch.object(nodes, 'hub_call', return_value={'nodes': [row]}):
            nodes.sync(self.app.fleet)
        with mock.patch.object(nodes, 'hub_call', return_value={'nodes': [dict(row, online=False, version=None)]}):
            nodes.sync(self.app.fleet)
        self.assertEqual(self.app.fleet.node_versions, {'tower': '0.9.20'})
        self.assertEqual(self.req('/api/updates')[1]['updates'][1]['parts'], ['agent', 'node'])


if __name__ == '__main__':
    unittest.main()
