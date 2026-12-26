"""Three small things at the server's edges: many Refresh taps share a poll, the jobs kept over a restart are put
right before anything watches them, and a POST that does not say how long it is gets a plain answer."""
import email.message, json, socket, sys, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, server  # noqa: E402
from tests import test_server_jobs  # noqa: E402
from tests.helpers import until  # noqa: E402
from tests.test_server import MACH  # noqa: E402

SID = test_server_jobs.SID


class SlowFleet(fleet.Fleet):
    polls, gate = 0, None

    def poll(self, timeout=15):
        self.polls += 1
        if self.gate:
            self.gate.wait(5)
        return super().poll(timeout)


class RefreshTest(unittest.TestCase):
    def make(self):
        f = SlowFleet(MACH, test_server_jobs.Machine())
        self.state = Path(mkdtemp())
        app = server.App(f, state_dir=self.state, web_dir=self.state)
        app._refresh_soon = lambda *a, **k: None
        return app

    def test_one_refresh_is_one_poll(self):
        app = self.make()
        self.assertIn('machines', app.post('/api/refresh', {}))
        self.assertIn('machines', app.post('/api/refresh', {}))
        self.assertEqual(app.fleet.polls, 2, 'one after the other: each is asked anew')

    def test_many_at_once_share_a_poll(self):
        app = self.make()
        app.fleet.gate = threading.Event()
        out = []
        ts = [threading.Thread(target=lambda: out.append(app.post('/api/refresh', {}))) for _ in range(8)]
        ts[0].start()
        until(lambda: app.fleet.polls, 'the first poll')
        for t in ts[1:]:
            t.start()
        until(lambda: len(app._refresh_cv._waiters) == 7, "the seven wait on the first one's poll")
        app.fleet.gate.set()
        for t in ts:
            t.join(10)
        self.assertEqual((len(out), all('machines' in r for r in out)), (8, True))
        self.assertEqual(app.fleet.polls, 2, 'the first, and one more that began after the others asked')

    def test_a_poll_that_fails_does_not_leave_the_next_one_waiting(self):
        app = self.make()
        boom = [True]
        real = app.fleet.poll

        def poll(timeout=15):
            if boom.pop() if boom else False:
                raise OSError('no')
            return real(timeout)
        app.fleet.poll = poll
        with self.assertRaises(OSError):
            app.post('/api/refresh', {})
        self.assertIn('machines', app.post('/api/refresh', {}))


class RecoverOrderTest(unittest.TestCase):
    def test_the_jobs_are_put_right_and_saved_before_anything_watches_them(self):
        st, now, seen = Path(mkdtemp()), time.time(), []
        job = lambda **kw: dict({'kind': 'fresh', 'machine': 'desk', 'plan': {'req': {'verb': 'fresh', 'sid': SID}}, 'title': 'Lights',
                                 'state': 'running', 'step': 'running', 'created': now - 30, 'watched': 0}, **kw)
        (st / 'jobs.json').write_text(json.dumps({'s-aaaaaaaaaaaa': job(inner='0123456789ab'), 's-bbbbbbbbbbbb': job(),
                                                  's-cccccccccccc': job(inner='0123456789ac')}))

        class App(server.App):
            def _rewatch(self, jid):  # as its thread would find things the moment it starts
                seen.append((jid, self.jobs_lock.acquire(False), json.loads((st / 'jobs.json').read_text())['s-bbbbbbbbbbbb']['state']))
                self.jobs_lock.release()

        class Now(threading.Thread):
            def start(self):
                self._target(*self._args) if self._target.__name__ == '_rewatch' else super().start()
        real, server.threading.Thread = server.threading.Thread, Now
        try:
            App(fleet.Fleet(MACH, test_server_jobs.Machine()), state_dir=st, web_dir=st).carry_on()
        finally:
            server.threading.Thread = real
        self.assertEqual(seen, [('s-aaaaaaaaaaaa', True, 'error'), ('s-cccccccccccc', True, 'error')])


class NoLengthTest(unittest.TestCase):
    def test_a_post_sent_in_chunks_is_refused_and_the_connection_ends(self):
        st = Path(mkdtemp())
        app = server.App(fleet.Fleet(MACH, test_server_jobs.Machine()), state_dir=st, web_dir=st)
        httpd = server.Server(('127.0.0.1', 0), server.make_handler(app))
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        self.addCleanup(httpd.shutdown)
        self.addCleanup(httpd.server_close)
        s = socket.create_connection(('127.0.0.1', httpd.server_address[1]), timeout=5)
        self.addCleanup(s.close)
        body = b'{"summary_model": "sonnet"}'
        s.sendall(b'POST /api/prefs HTTP/1.1\r\nHost: localhost\r\nX-Switchboard: 1\r\nContent-Type: application/json\r\n'
                  b'Transfer-Encoding: chunked\r\n\r\n' + b'%x\r\n%s\r\n0\r\n\r\n' % (len(body), body)
                  + b'GET /api/prefs HTTP/1.1\r\nHost: localhost\r\n\r\n')
        got = b''
        while True:
            try:
                more = s.recv(65536)
            except OSError:
                break
            if not more:
                break
            got += more
        head = got.split(b'\r\n\r\n')[0].decode()
        self.assertTrue(head.startswith('HTTP/1.1 411') or head.startswith('HTTP/1.0 411'), head)
        self.assertIn('Connection: close', head)
        self.assertEqual(got.count(b'HTTP/1.'), 1, 'what it sent is not read as a second request')
        self.assertNotEqual(app.prefs()['summary_model'], 'sonnet')


class BrokenConnectionTest(unittest.TestCase):
    """#279: phones and GitHub drop off in the middle of an answer."""
    def setUp(self):
        st = Path(mkdtemp())
        self.app = server.App(fleet.Fleet(MACH, test_server_jobs.Machine()), state_dir=st, web_dir=st)
        self.httpd = server.Server(('127.0.0.1', 0), server.make_handler(self.app))
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.addCleanup(self.httpd.server_close)
        self.addCleanup(self.httpd.shutdown)
        self.logged, real = [], server.log
        server.log = self.logged.append
        self.addCleanup(setattr, server, 'log', real)

    def ask(self, path, timeout=5):
        s = socket.create_connection(('127.0.0.1', self.httpd.server_address[1]), timeout=timeout)
        self.addCleanup(s.close)
        s.sendall(f'GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n'.encode())
        return s

    def read(self, s):
        got = b''
        while more := s.recv(65536):
            got += more
        return got

    def test_a_client_that_leaves_is_not_an_error_and_gets_no_second_answer(self):
        for gone in (BrokenPipeError(), ConnectionResetError(), TimeoutError(), OSError(113, 'No route to host')):
            with self.subTest(repr(gone)):
                codes = []
                headers = email.message.Message()
                headers['Host'] = 'localhost'

                class Left(server.make_handler(self.app)):
                    def __init__(self):  # no socket: only what _guarded does
                        self.client_address, self.headers, self.close_connection = ('127.0.0.1', 1), headers, False

                    def _send(self, code, data, *a, **k):
                        codes.append(code)
                        raise gone
                h = Left()
                h._guarded(lambda: {'ok': True})
                self.assertEqual((codes, h.close_connection, self.logged), ([200], True, []))

    def test_an_error_in_the_work_is_still_logged_and_answered(self):
        for boom in (KeyError('x'), TimeoutError('a slow disk'), BrokenPipeError('a helper went away'), 'not json'):
            with self.subTest(repr(boom)):
                self.logged.clear()

                def get(*a, **k):
                    if isinstance(boom, Exception):
                        raise boom
                    return {'ok': object()}
                self.app.get = get
                s = self.ask('/api/x')
                got = s.recv(65536)
                self.assertTrue(got.startswith(b'HTTP/1.1 500'), got[:80])
                self.assertEqual([m.startswith('error: Traceback') for m in self.logged], [True])

    def test_a_download_that_comes_up_short_ends_the_connection(self):
        class Resp:
            parts = [b'x' * 10]

            def read(self, n):
                return self.parts.pop(0) if self.parts else b''

            def __enter__(self):
                return self

            def __exit__(self, *a):
                pass
        self.app.app_file = lambda name: ('acme/board', '0.9.0')
        real = server.releases_mod.open_file
        self.addCleanup(setattr, server.releases_mod, 'open_file', real)
        server.releases_mod.open_file = lambda *a, **k: (200, {'Content-Length': '100'}, Resp())
        got = self.read(self.ask('/api/app/files/Switchboard-mac.zip', timeout=3))  # it ends, and not by the timeout
        self.assertTrue(got.endswith(b'\r\n\r\n' + b'x' * 10))
        Resp.parts = [b'x' * 60, b'x' * 40]
        s = self.ask('/api/app/files/Switchboard-mac.zip', timeout=1)
        with self.assertRaises(socket.timeout):  # a whole one leaves it open for the next request
            self.read(s)


if __name__ == '__main__':
    unittest.main()
