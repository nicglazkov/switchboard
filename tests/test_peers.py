"""Who may talk to the server: the address a request really came from, not the Host it claims.

A client on the open internet can send `Host: localhost` and `X-Switchboard: 1`. Its own address it cannot choose."""
import contextlib, io, json, socket, sys, threading, unittest, urllib.error, urllib.request
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock
from tests.helpers import hub_says, server_main

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, server  # noqa: E402

HOME = ('127.0.0.1', '127.8.9.1', '::1', '10.0.0.7', '169.254.3.4', '100.64.0.5', 'fd7a:115c:a1e0::5', 'fc00::1',
        'fe80::1', 'fe80::1%en0', '::ffff:10.0.0.7', '::ffff:100.64.0.5', '::ffff:127.0.0.1',
        '172.16.0.1', '172.31.255.254', '192.168.1.20', '100.127.255.254', '::ffff:192.168.1.20')  # leakscan: allow
AWAY = ('203.0.113.9', '8.8.8.8', '172.32.0.1', '100.128.0.1', '100.63.255.255', '2001:db8::1', '::ffff:203.0.113.9',
        '0.0.0.0', '::', '', 'studio', None)


def write(p, d):
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(json.dumps(d))


def config(**kw):
    d = Path(mkdtemp())
    write(d / 'cfg' / 'server.json', dict({'bind': ['0.0.0.0'], 'hosts': ['studio'], 'origins': []}, **kw))
    return server.ServerConfig(d / 'cfg', d / 'state')


class PeerRuleTest(unittest.TestCase):
    def test_your_own_networks_are_let_in_and_the_rest_is_not(self):
        for a in HOME:
            self.assertTrue(server.peer_ok(a), a)
        for a in AWAY:
            self.assertFalse(server.peer_ok(a), a)

    def test_a_server_json_without_the_key_keeps_the_defaults(self):
        c = config()
        self.assertTrue(all(c.peer_ok(a) for a in HOME))
        self.assertFalse(any(c.peer_ok(a) for a in AWAY))

    def test_more_networks_can_be_named(self):
        c = config(peers=['203.0.113.0/24', '2001:db8::/32', '198.51.100.7', 'not a network', 5])
        for a in ('203.0.113.9', '::ffff:203.0.113.9', '2001:db8::1', '198.51.100.7', '10.0.0.7', '127.0.0.1'):
            self.assertTrue(c.peer_ok(a), a)
        for a in ('8.8.8.8', '198.51.100.8', ''):
            self.assertFalse(c.peer_ok(a), a)

    def test_any_address_only_when_asked_for_by_name(self):
        c = config(peers=['any'])
        for a in ('8.8.8.8', '2001:db8::1', '10.0.0.7'):
            self.assertTrue(c.peer_ok(a), a)
        self.assertFalse(config(peers=[]).peer_ok('8.8.8.8'))
        self.assertFalse(config(peers='any').peer_ok('8.8.8.8'), 'a list, like the other keys')


class BindTest(unittest.TestCase):
    """What server.json may say about where to listen (#291)."""

    def read(self, **kw):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            return config(**kw), out.getvalue()

    def test_what_works_today_is_read_as_before_and_says_nothing(self):
        for bind, want in ((['0.0.0.0'], ['0.0.0.0']), (['10.0.0.5', '100.64.0.5'], ['10.0.0.5', '100.64.0.5']),
                           (['127.0.0.1'], ['127.0.0.1']), ([], ['0.0.0.0']), (None, ['0.0.0.0'])):
            c, said = self.read(bind=bind)
            self.assertEqual((c.bind, said), (want, ''))
        self.assertEqual(self.read(bind=['localhost'])[0].bind, ['127.0.0.1'])

    def test_one_address_written_as_text_is_that_address(self):
        for bind in ('10.0.0.5', '100.64.0.5', '0.0.0.0', '::1'):
            self.assertEqual(self.read(bind=bind)[0].bind, [bind])
        c = self.read(hosts='Tower', origins='http://tower:8130', allow='tailscale', peers='203.0.113.0/24')[0]
        self.assertEqual((c.origins, c.allow, 'tower' in c.hosts, '1' in c.hosts), (['http://tower:8130'], {'tailscale'}, True, False))
        self.assertTrue(c.peer_ok('203.0.113.9'))
        self.assertFalse(c.peer_ok('198.51.100.7'))

    def test_a_wrong_value_never_opens_more(self):
        for bind in ('0', 'all', '', ' ', ['0'], ['10.1'], ['10.0.0.5:8130'], ['10.0.0.0/24'], [''], [5], 5, 0, True, False, {'a': 1}):
            with self.assertRaises(server.BadConfig, msg=repr(bind)) as e:
                self.read(bind=bind)
            self.assertIn('bind', str(e.exception))
        with self.assertRaises(server.BadConfig) as e:
            self.read(bind='studio-lan')
        self.assertIn('studio-lan', str(e.exception))
        c, said = self.read(bind=['10.0.0.5', '0', 5])  # the good one is served, and only that one
        self.assertEqual(c.bind, ['10.0.0.5'])
        self.assertIn('5, "0"', said)
        for allow in (5, False, {'a': 1}, 'everything'):
            c, said = self.read(allow=allow)
            self.assertEqual(c.allow, set(), allow)
            self.assertIn('allow', said)
        c, said = self.read(peers=['10.0.0.5', 'my office'])
        self.assertIn('my office', said)

    def test_keys_only_does_not_care(self):
        self.assertEqual(self.read(bind='all', keys='only')[0].bind, ['127.0.0.1'])

    def test_the_server_does_not_start_on_a_bad_bind(self):
        d = Path(mkdtemp())
        write(d / 'cfg' / 'server.json', {'bind': '0'})
        out = io.StringIO()
        with contextlib.redirect_stdout(out), self.assertRaises(SystemExit) as e:
            server_main(server, d / 'cfg', d / 'state', mock.Mock(side_effect=AssertionError('started')))
        self.assertEqual(e.exception.code, 1)
        self.assertIn('"0"', out.getvalue())

    def test_ipv6_is_answered(self):
        self.assertEqual(self.read(bind=['::1', '[fd7a:115c:a1e0::5]', '::ffff:10.0.0.5'])[0].bind,
                         ['::1', 'fd7a:115c:a1e0::5', '10.0.0.5'])
        if not socket.has_ipv6:
            self.skipTest('no IPv6 here')
        app = server.App(fleet.Fleet([{'name': 'studio', 'label': 'Studio', 'target': 'me@x', 'os': 'mac'}], Quiet()),
                         state_dir=Path(mkdtemp()), web_dir=Path(server.__file__).resolve().parent / 'web', server_cfg=self.read(bind=['::1'])[0])
        for host in ('::1', '::'):
            try:
                httpd = server.make_server(host, 0, app)
            except OSError as e:
                self.skipTest(f'no IPv6 here: {e}')
            threading.Thread(target=httpd.serve_forever, daemon=True).start()
            self.addCleanup(httpd.server_close)
            self.addCleanup(httpd.shutdown)
            port = httpd.server_address[1]
            with urllib.request.urlopen(f'http://[::1]:{port}/api/sessions', timeout=5) as r:
                self.assertEqual(r.status, 200)
            # "::" is every IPv6 address and no IPv4 one. (Not tried on 127.0.0.1: another program can have that port there.)
            self.assertEqual(httpd.socket.getsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY), 1)


class Quiet:
    def __call__(self, target, req, timeout):
        return {'ok': True, 'sessions': [], 'replaced': []}


class PeerHttpTest(unittest.TestCase):
    """Every way in, with a request that looks right in all but where it came from."""

    def serve(self, peer, server_cfg=None):
        state = Path(mkdtemp())
        app = server.App(fleet.Fleet([{'name': 'studio', 'label': 'Studio', 'target': 'me@x', 'os': 'mac'}], Quiet()),
                         state_dir=state, web_dir=Path(server.__file__).resolve().parent / 'web')
        app.server_cfg = server_cfg
        hub_says(app.feat.reaper)  # not the hub that may run on this computer

        class From(server.make_handler(app)):
            def setup(self):
                super().setup()
                self.client_address = (peer, 50000)
        httpd = server.Server(('127.0.0.1', 0), From)
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        self.addCleanup(httpd.shutdown)
        self.app, self.port = app, httpd.server_address[1]

    def req(self, path, body=None, ctype='application/json', extra=None):
        h = dict({'Host': 'localhost'}, **(extra or {}))
        data = None
        if body is not None:
            h.update({'Content-Type': ctype, 'X-Switchboard': '1'})
            data = body if isinstance(body, bytes) else json.dumps(body).encode()
        r = urllib.request.Request(f'http://127.0.0.1:{self.port}{path}', data=data, headers=h)
        try:
            with urllib.request.urlopen(r, timeout=5) as resp:
                return resp.status, resp.read(200)
        except urllib.error.HTTPError as e:
            return e.code, e.read()

    WAYS = (('/api/sessions', None), ('/', None), ('/icon.svg', None), ('/api/stream', None),
            ('/api/app/files/Switchboard-0.8.22.dmg', None), ('/api/prefs', {'summary_model': 'sonnet'}),
            ('/api/upload?machine=studio&name=a.txt', b'hello'))

    def test_an_address_from_elsewhere_is_refused_on_every_way_in(self):
        self.serve('203.0.113.9')
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            for path, body in self.WAYS:
                st, b = self.req(path, body, 'application/octet-stream' if isinstance(body, bytes) else 'application/json')
                self.assertEqual(st, 403, path)
                self.assertEqual(json.loads(b), {'ok': False, 'error': 'forbidden address'}, path)
        self.assertEqual(self.app.prefs()['summary_model'], 'opus', 'nothing was changed')
        lines = [ln for ln in out.getvalue().splitlines() if 'refused' in ln]
        self.assertEqual(len(lines), 1, 'one line, not one per request')
        self.assertIn('203.0.113.9', lines[0])

    def test_the_log_says_how_many_were_refused_once_a_minute(self):
        self.serve('203.0.113.9')
        now = [1000.0]
        self.app.clock = lambda: now[0]
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            for _ in range(3):
                self.req('/api/sessions')
            now[0] += 61
            self.req('/api/sessions')
        lines = [ln for ln in out.getvalue().splitlines() if 'refused' in ln]
        self.assertEqual(len(lines), 2)
        self.assertIn('2 more', lines[1])

    def test_a_home_address_is_served_as_before(self):
        for peer in ('10.0.0.7', '100.64.0.5', '::ffff:10.0.0.7'):
            self.serve(peer)
            self.assertEqual(self.req('/api/sessions')[0], 200, peer)
            self.assertEqual(self.req('/api/prefs', {'summary_model': 'opus'})[0], 200, peer)

    def test_a_named_network_and_any_are_served(self):
        for peers in (['203.0.113.0/24'], ['any']):
            self.serve('203.0.113.9', config(peers=peers))
            self.assertEqual(self.req('/api/sessions')[0], 200, peers)

    def test_the_host_is_still_checked(self):
        self.serve('10.0.0.7', config())
        r = urllib.request.Request(f'http://127.0.0.1:{self.port}/api/sessions', headers={'Host': 'evil.example'})
        with self.assertRaises(urllib.error.HTTPError) as e:
            urllib.request.urlopen(r, timeout=5)
        self.assertEqual((e.exception.code, json.loads(e.exception.read())['error']), (403, 'forbidden host'))

    def test_through_a_proxy_on_this_computer_the_address_it_passes_on_is_checked(self):
        # cloudflared, nginx or Tailscale Serve: every request arrives from 127.0.0.1 with the real client in a header
        self.serve('127.0.0.1')
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            for h in ({'X-Forwarded-For': '203.0.113.9'}, {'X-Forwarded-For': '100.64.0.5, 203.0.113.9'},
                      {'X-Forwarded-For': '203.0.113.9, 127.0.0.1'}, {'CF-Connecting-IP': '203.0.113.9'},
                      {'X-Real-IP': '2001:db8::1'}, {'True-Client-IP': '203.0.113.9'},
                      {'Forwarded': 'for=203.0.113.9;proto=https'}, {'Forwarded': 'for="[2001:db8::1]:4711"'},
                      {'X-Forwarded-For': 'unknown'}, {'X-Forwarded-For': ''},
                      {'Tailscale-Funnel-Request': '?1', 'X-Forwarded-For': '100.64.0.5'}):
                for path, body in self.WAYS:
                    st, b = self.req(path, body, 'application/octet-stream' if isinstance(body, bytes) else
                                     'application/json', h)
                    self.assertEqual(st, 403, (h, path)); self.assertEqual(json.loads(b), {"ok": False, "error": "forbidden address"}, (h, path))
        self.assertEqual(self.app.prefs()['summary_model'], 'opus', 'nothing was changed')

    def test_a_proxy_passing_on_a_home_address_is_served(self):
        # Tailscale Serve to a tailnet device, or a proxy on the LAN, keeps working
        self.serve('127.0.0.1')
        for h in ({'X-Forwarded-For': '100.64.0.5'}, {'X-Forwarded-For': '10.0.0.7, 10.0.0.20'},
                  {'Forwarded': 'for=10.0.0.7:4711'}, {'X-Real-IP': 'fd7a:115c:a1e0::5'}, {}):
            self.assertEqual(self.req('/api/sessions', extra=h)[0], 200, h)
            self.assertEqual(self.req('/api/prefs', {'summary_model': 'opus'}, extra=h)[0], 200, h)

    def test_any_lets_a_proxy_and_funnel_through_when_asked_for(self):
        self.serve('127.0.0.1', config(peers=['any']))
        for h in ({'X-Forwarded-For': '203.0.113.9'}, {'Tailscale-Funnel-Request': '?1'}):
            self.assertEqual(self.req('/api/sessions', extra=h)[0], 200, h)

    def test_a_proxy_on_the_servers_own_address_or_elsewhere_at_home_is_checked_too(self):
        cfg = config(bind=['10.0.0.5'], hosts=['10.0.0.5'])
        for peer in ('10.0.0.5', '10.0.0.7', '100.64.0.5', '::ffff:10.0.0.5', 'fd7a:115c:a1e0::5'):
            self.serve(peer, cfg)
            with contextlib.redirect_stdout(io.StringIO()):
                for h in ({'X-Forwarded-For': '203.0.113.9'}, {'X-Forwarded-For': '10.0.0.7, 203.0.113.9'},
                          {'Forwarded': 'for=203.0.113.9'}, {'Tailscale-Funnel-Request': '?1'}):
                    h['Host'] = '10.0.0.5:8130'
                    for path, body in self.WAYS:
                        st, b = self.req(path, body, 'application/octet-stream' if isinstance(body, bytes) else 'application/json', h)
                        self.assertEqual(st, 403, (peer, h, path)); self.assertEqual(json.loads(b), {"ok": False, "error": "forbidden address"}, (peer, h, path))
            for h in ({}, {'X-Forwarded-For': '10.0.0.20'}, {'X-Forwarded-For': '100.64.0.9'}):  # as before
                self.assertEqual(self.req('/api/sessions', extra=h)[0], 200, (peer, h))

    def test_any_and_a_named_network_let_a_proxy_elsewhere_through(self):
        for peers in (['any'], ['203.0.113.0/24']):
            self.serve('10.0.0.5', config(peers=peers))
            self.assertEqual(self.req('/api/sessions', extra={'X-Forwarded-For': '203.0.113.9'})[0], 200, peers)

    def test_forwarded_for_reads_every_header(self):
        from email.message import Message
        m = Message()
        self.assertIsNone(server.forwarded_for(m))
        m['X-Forwarded-For'] = '192.0.2.1, 192.0.2.2'
        m['Forwarded'] = 'for=192.0.2.3:80, for="[2001:db8::2]:443";proto=https'
        m['CF-Connecting-IP'] = '192.0.2.4'
        self.assertEqual(sorted(server.forwarded_for(m)), ['192.0.2.1', '192.0.2.2', '192.0.2.3', '192.0.2.4',
                                                            '2001:db8::2'])

if __name__ == '__main__':
    unittest.main()
