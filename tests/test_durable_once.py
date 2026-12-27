"""Tests for durable X-Request-Id deduplication across server restarts."""
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
import fleet as fleet_mod  # noqa: E402
import server as server_mod  # noqa: E402


class DurableOnceTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-once-test-')).resolve()
        self.state_dir = self.tmp / 'state'
        self.cfg_dir = self.tmp / 'cfg'
        self.state_dir.mkdir()
        self.cfg_dir.mkdir()
        self.now = 1_700_000_000.0

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _app(self):
        fl = fleet_mod.Fleet([], lambda *_a, **_kw: {'ok': True})
        return server_mod.App(
            fl,
            state_dir=self.state_dir,
            web_dir=self.state_dir,
            cfg_dir=self.cfg_dir,
            clock=lambda: self.now,
            sleep=lambda _s: None,
            poll_every=0,
        )

    def test_request_id_replays_result_and_http_error_after_restart(self):
        rid_ok = 'a' * 32
        rid_err = 'b' * 32
        calls = []

        app1 = self._app()
        out1 = app1.once(rid_ok, lambda: calls.append('ok') or {'ok': True, 'group': 'g1'}, '/api/new')
        self.assertEqual(out1, {'ok': True, 'group': 'g1'})
        with self.assertRaises(server_mod.HttpError) as ctx1:
            app1.once(rid_err, lambda: (_ for _ in ()).throw(server_mod.HttpError(409, 'Already done.')), '/api/new')
        self.assertEqual(ctx1.exception.code, 409)

        # Simulate server restart: fresh App reading state_dir/onces.json
        app2 = self._app()
        out2 = app2.once(rid_ok, lambda: calls.append('duplicate') or {'ok': True, 'group': 'g2'})
        self.assertEqual(out2, {'ok': True, 'group': 'g1'})
        self.assertEqual(calls, ['ok'])

        with self.assertRaises(server_mod.HttpError) as ctx2:
            app2.once(rid_err, lambda: calls.append('err-dup') or {'ok': True})
        self.assertEqual(ctx2.exception.code, 409)
        self.assertEqual(str(ctx2.exception), 'Already done.')
        self.assertEqual(calls, ['ok'])

        # After ONCE_KEEP expires, the same id is no longer replayed
        self.now += server_mod.ONCE_KEEP + 5
        app3 = self._app()
        out3 = app3.once(rid_ok, lambda: calls.append('fresh') or {'ok': True, 'group': 'g3'})
        self.assertEqual(out3, {'ok': True, 'group': 'g3'})
        self.assertEqual(calls, ['ok', 'fresh'])

    def test_answers_that_can_hold_a_secret_or_a_file_are_never_written_down(self):
        app = self._app()
        app.once('c' * 32, lambda: {'code': 'pairing-code-1'}, '/api/pair')
        app.once('d' * 32, lambda: {'text': 'x' * 9000}, '/api/action')
        app.once('e' * 32, lambda: {'ok': True}, '/api/new')
        saved = (self.state_dir / 'onces.json').read_text(encoding='utf-8')
        self.assertNotIn('pairing-code-1', saved)
        self.assertNotIn('xxxx', saved)
        self.assertIn('e' * 32, saved)
        self.assertEqual(app.once('c' * 32, lambda: {'code': 'other'}, '/api/pair'), {'code': 'pairing-code-1'})

    def test_restart_during_delivery_and_after_large_reply(self):
        rid = '9' * 32
        def retry():
            with self.assertRaises(server_mod.HttpError) as ctx:
                self._app().once(rid, lambda: self.fail('duplicate delivery'), '/api/message')
            self.assertEqual(ctx.exception.code, 504)

        def send():
            retry()
            return {'text': 'x' * 9000}

        self._app().once(rid, send, '/api/message')
        retry()

    def test_late_open_preserves_in_flight_and_in_memory_request_ids(self):
        import json
        import threading
        from unittest import mock

        persisted = 'f' * 32
        (self.state_dir / 'onces.json').write_text(
            json.dumps({persisted: {'at': self.now, 'out': {'ok': True, 'from': 'disk'}}}),
            encoding='utf-8',
        )
        # First open fails transiently (file locked at startup), so once_mem.loaded starts False
        orig_read = server_mod.durable._read
        locked = {'on': True}

        def flaky_read(path, waits):
            if locked['on'] and path.name == 'onces.json':
                return False
            return orig_read(path, waits)

        with mock.patch.object(server_mod.durable, '_read', side_effect=flaky_read):
            app = self._app()
            self.assertFalse(app.once_mem.loaded)

            with self.assertRaises(server_mod.HttpError) as ctx:
                app.once(persisted, lambda: self.fail('unreadable existing request ran again'), '/api/new')
            self.assertEqual(ctx.exception.code, 503)
            rid_inflight = '1' * 32
            rid_second = '2' * 32
            entered = threading.Event()
            release = threading.Event()
            calls = []

            def slow_first():
                calls.append('first')
                entered.set()
                release.wait(5)
                return {'ok': True, 'chat': 'only-one'}

            first_out = []
            t1 = threading.Thread(target=lambda: first_out.append(app.once(rid_inflight, slow_first, '/api/unsaved')))
            t1.start()
            self.assertTrue(entered.wait(5))

            # File becomes readable while rid_inflight is still running; another request triggers once_mem.open()
            locked['on'] = False
            out2 = app.once(rid_second, lambda: {'ok': True, 'chat': 'second'}, '/api/message')
            self.assertEqual(out2, {'ok': True, 'chat': 'second'})
            self.assertTrue(app.once_mem.loaded)

            # Retry of rid_inflight must wait for t1 and NOT run a duplicate!
            dup_out = []
            t_dup = threading.Thread(
                target=lambda: dup_out.append(app.once(rid_inflight, lambda: calls.append('dup') or {'ok': True, 'chat': 'DUP'}, '/api/new'))
            )
            t_dup.start()
            release.set()
            t1.join(5)
            t_dup.join(5)
            self.assertEqual(calls, ['first'])
            self.assertEqual(first_out, [{'ok': True, 'chat': 'only-one'}])
            self.assertEqual(dup_out, [{'ok': True, 'chat': 'only-one'}])
            # And the persisted record from disk was still loaded!
            self.assertEqual(app.once(persisted, lambda: {'ok': False}, '/api/new'), {'ok': True, 'from': 'disk'})


if __name__ == '__main__':
    unittest.main()
