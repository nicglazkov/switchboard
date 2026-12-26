"""Packed answers: gzip for the big lists, only for a client that asks for it."""
import gzip, http.client, json, threading, unittest, unittest.mock
from tests import test_sub_chats as subs  # (puts server/ on the path)
from tests.test_server import sess
import server  # noqa: E402


class PackedTest(subs.Base):
    def setUp(self):
        super().setUp()
        self.many = [sess(f'{i:08x}-1111-2222-3333-444444444444') for i in range(60)]
        self.make()
        self.s = server.make_server('127.0.0.1', 0, self.app)
        threading.Thread(target=self.s.serve_forever, daemon=True).start()
        self.addCleanup(self.s.server_close)
        self.addCleanup(self.s.shutdown)

    def get(self, path, accept=None, big=True):
        with unittest.mock.patch.object(self.app, 'get', lambda *a: {'chats': self.many if big else []}) if path != '/api/stream' else unittest.mock.MagicMock():
            c = http.client.HTTPConnection('127.0.0.1', self.s.server_port, timeout=10)
            self.addCleanup(c.close)
            c.putrequest('GET', path, skip_accept_encoding=True)
            if accept is not None:
                c.putheader('Accept-Encoding', accept)
            c.endheaders()
            r = c.getresponse()
            return dict(r.getheaders()), b'' if path == '/api/stream' else r.read()

    def test_only_for_a_client_that_asks(self):
        plain_h, plain = self.get('/api/sessions')
        self.assertEqual(json.loads(plain)['chats'], self.many)
        self.assertFalse({'Content-Encoding', 'Vary'} & set(plain_h))
        for ask in ('identity', '', 'deflate, br', 'gzip;q=0', 'gzip; q=0.0'):
            h, body = self.get('/api/sessions', ask)
            self.assertEqual((body, set(h)), (plain, set(plain_h)), ask)
        for ask in ('gzip', 'gzip, deflate', 'br;q=1.0, GZIP;q=0.5'):
            h, body = self.get('/api/sessions?all=1', ask)
            self.assertEqual((h['Content-Encoding'], h['Vary'], h['Content-Length']), ('gzip', 'Accept-Encoding', str(len(body))))
            self.assertEqual(gzip.decompress(body), plain)
            self.assertLess(len(body), len(plain) / 4)

    def test_never_a_small_one_a_stream_or_one_that_can_hold_a_secret(self):
        self.assertNotIn('Content-Encoding', self.get('/api/sessions', 'gzip', big=False)[0])
        for path in ('/api/accounts', '/api/keys/devices', '/api/server', '/api/transcript/desk/x', '/api/browse', '/api/files/desk', '/api/library', '/api/stream', '/'):
            self.assertNotIn('Content-Encoding', self.get(path, 'gzip')[0], path)

    def test_a_small_answer_does_not_wait_for_the_head_to_be_acknowledged(self):
        import socket
        seen = []
        real = server.BaseHTTPRequestHandler.handle
        def handle(h):
            seen.append(h.connection.getsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY))
            real(h)
        with unittest.mock.patch.object(server.BaseHTTPRequestHandler, 'handle', handle):
            self.get('/api/sessions', 'gzip')
        self.assertTrue(seen and all(seen))

    def test_a_refusal_is_plain(self):
        def no(*a):
            raise server.HttpError(409, 'x' * 9000)
        with unittest.mock.patch.object(server, 'PACK_FROM', 1):
            c = http.client.HTTPConnection('127.0.0.1', self.s.server_port, timeout=10)
            self.addCleanup(c.close)
            with unittest.mock.patch.object(self.app, 'get', no):
                c.request('GET', '/api/sessions', headers={'Accept-Encoding': 'gzip'})
                r = c.getresponse()
                self.assertEqual((r.status, r.getheader('Content-Encoding'), json.loads(r.read())['error'][:1]), (409, None, 'x'))


if __name__ == '__main__':
    unittest.main()
