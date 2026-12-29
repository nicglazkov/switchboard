"""Tests for durable X-Request-Id deduplication across server restarts."""
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if not (ROOT / 'server/server.py').is_file():
    raise unittest.SkipTest('Server source missing')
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

    def test_start_lookup_never_reserves_or_repeats(self):
        app = self._app()
        body = {'prompt': 'hello'}
        rid = '1' * 32
        lookup = {'id': rid, 'start': body}
        ticket = {'ok': True, 'machine': 'server', 'job': 's-0123456789ab'}
        self.assertEqual(app.post('/api/start-receipt', lookup), {'ok': True})
        self.assertNotIn(rid, app.onces)
        app.once(rid, lambda: ticket, '/api/new', body)
        again = self._app()
        self.assertEqual(again.post('/api/start-receipt', lookup), ticket)
        self.assertEqual(again.post('/api/start-receipt', dict(lookup, start={})), {'ok': True})

    def test_voice_upload_reused_after_restart(self):
        uploads = []
        body = dict(machine='desk', sid='a' * 36, id='c' * 32, op='next', message_id='message1', text='x' * 20001)

        def prepare():
            app = self._app()
            app._answerable = lambda body, asleep_ok: ('desk', body['sid'])
            app.upload = lambda query, data: uploads.append(len(data)) or {'path': f'/up/{len(uploads)}.txt'}
            return app.post('/api/voice_mode', body, 'SwitchboardApp')['send']

        first = prepare()
        self.assertEqual(first, prepare())
        self.assertEqual(uploads, [20001])
        body['text'] += 'y'
        with self.assertRaises(server_mod.HttpError):
            prepare()

    def test_move_consent_is_part_of_the_request_and_queue(self):
        app = self._app()
        old = dict(dst='desk', carry_work=True, allow_ignored=['private.cache'])
        for newer in (dict(old, allow_ignored=[]), dict(old, carry_work=False, allow_ignored=[])):
            self.assertNotEqual(app._continued(old), app._continued(newer))
            _, _, plan, _ = app._add_up({'kind': 'continue', 'plan': old}, 'continue', 'desk', newer)
            self.assertEqual(plan['allow_ignored'], [])
            self.assertEqual(plan['carry_work'], newer['carry_work'])

    def test_different_route_does_not_replay_success(self):
        self._app().once('1' * 32, lambda: {'ok': True}, '/api/new')
        with self.assertRaises(server_mod.HttpError):
            self._app().once('1' * 32, lambda: self.fail(), '/api/message')

    def test_changed_target_is_not_the_same_delivery(self):
        self._app().once('2' * 32, lambda: {'ok': True}, '/api/message', {'sid': 'first'})
        with self.assertRaises(server_mod.HttpError):
            self._app().once('2' * 32, lambda: self.fail(), '/api/message', {'sid': 'second'})

    def test_start_recovers_the_saved_ticket_from_an_unfinished_reservation(self):
        from unittest import mock
        app, body = self._app(), {'machine': 'desk'}
        receipt = self.state_dir / 'onces.json'

        def start():
            self.reservation = receipt.read_bytes()
            with mock.patch.object(app.feat.library, 'plan_tools'), mock.patch.object(server_mod.threading.Thread, 'start'):
                return app._submit('start', 'desk', {'req': {'verb': 'start'}}, 'New session')
        ticket = app.once('d' * 32, start, '/api/new', body)
        receipt.write_bytes(self.reservation)
        recovered = self._app()
        self.assertEqual(recovered.once('d' * 32, lambda: self.fail(), '/api/new', body), ticket)
        self.assertIn((recovered._drive, ticket['job']), recovered._resume)
        recovered._set(ticket['job'], out=self.now, want='0123456789ab')
        sent = self._app()
        sent.need_jobs()
        self.assertIn((sent._rewatch, ticket['job']), sent._resume)
        self.assertNotIn((sent._drive, ticket['job']), sent._resume)

        # Even in memory when clock advances before an uncertain failure, reserved matches request_receipt.
        t = [self.now]
        app2 = self._app()
        app2.clock = lambda: t[0]

        def fail_after_submit():
            with mock.patch.object(app2.feat.library, 'plan_tools'), mock.patch.object(server_mod.threading.Thread, 'start'):
                app2._submit('start', 'desk', {'req': {'verb': 'start'}}, 'New session')
            t[0] += 5
            err = server_mod.HttpError(504, 'uncertain')
            err.maybe_delivered = True
            raise err

        with self.assertRaises(server_mod.HttpError):
            app2.once('e' * 32, fail_after_submit, '/api/new', body)
        replay = app2.once('e' * 32, lambda: self.fail(), '/api/new', body)
        self.assertTrue(replay['ok'] and replay['job'])

    def test_large_start_reply_keeps_only_the_ticket(self):
        ticket = {'ok': True, 'job': 's-0123456789ab', 'machine': 'server'}
        self._app().once('3' * 32, lambda: dict(ticket, detail='x' * 5000), '/api/new')
        self.assertEqual(self._app().once('3' * 32, lambda: self.fail(), '/api/new'), ticket)

    def test_prep_reservation_survives_restart_without_command_output(self):
        body = {'op': 'run'}
        self._app().once('4' * 32, lambda: {'results': ['private output']}, '/api/prep', body)
        with self.assertRaises(server_mod.HttpError):
            self._app().once('4' * 32, lambda: self.fail(), '/api/prep', body)
        self.assertNotIn('private output', (self.state_dir / 'onces.json').read_text())

    def test_oversized_error_becomes_a_receipt(self):
        with self.assertRaises(server_mod.HttpError):
            self._app().once('5' * 32, lambda: self._failed('x' * 5000), '/api/action')
        self.assertNotIn('xxxx', (self.state_dir / 'onces.json').read_text())

    def _failed(self, message):
        error = server_mod.HttpError(502, message)
        error.maybe_delivered = True
        raise error

    def test_restart_preserves_delivery_uncertainty(self):
        for _ in range(2):
            with self.assertRaises(server_mod.HttpError) as caught:
                self._app().once('6' * 32, lambda: self._failed('No answer'), '/api/message')
            self.assertTrue(caught.exception.maybe_delivered)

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
                target=lambda: dup_out.append(app.once(rid_inflight, lambda: calls.append('dup') or {'ok': True, 'chat': 'DUP'}, '/api/unsaved'))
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

    def test_mutating_routes_persist_request_ids_across_restart(self):
        for i, route in enumerate(('/api/later', '/api/groups', '/api/projects', '/api/pr', '/api/answer',
                                   '/api/shared_files/apply', '/api/shared_files/undo', '/api/subchats', '/api/master')):
            rid = f'{i + 1:032x}'
            body = {'op': 'create', 'n': i}
            out1 = self._app().once(rid, lambda r=route: {'ok': True, 'route': r}, route, body)
            out2 = self._app().once(rid, lambda: self.fail(f'{route} ran twice after restart'), route, body)
            self.assertEqual(out2, out1)

    def test_replay_keeps_the_actionable_error_without_private_fields(self):
        rid = '7' * 32
        def refuse():
            raise server_mod.HttpError(409, 'Review the folder.', {'need': 'trust', 'declined': True, 'token': 'private-token'})
        with self.assertRaises(server_mod.HttpError):
            self._app().once(rid, refuse, '/api/new', {})
        with self.assertRaises(server_mod.HttpError) as caught:
            self._app().once(rid, lambda: self.fail('ran twice'), '/api/new', {})
        self.assertEqual(caught.exception.extra, {'need': 'trust', 'declined': True})
        self.assertNotIn('private-token', (self.state_dir / 'onces.json').read_text())

    def test_private_routes_never_write_replies(self):
        app = self._app()
        for i, route in enumerate(('/api/pair', '/api/pair_device', '/api/accounts', '/api/shared_files/diff')):
            app.once(f'{i + 1:032x}', lambda: {'secret': 'private material'}, route, {})
        app.once('a' * 32, lambda: {'ok': True}, '/api/message', {})
        self.assertNotIn('private material', (self.state_dir / 'onces.json').read_text())

    def test_unsaved_route_rejects_reused_id_with_different_body(self):
        app = self._app()
        rid = '9' * 32
        out = app.once(rid, lambda: {'ok': True, 'x': 1}, '/api/unsaved', {'a': 1})
        self.assertEqual(out, {'ok': True, 'x': 1})
        self.assertEqual(app.once(rid, lambda: self.fail('same body ran twice'), '/api/unsaved', {'a': 1}), out)
        with self.assertRaises(server_mod.HttpError) as ctx:
            app.once(rid, lambda: self.fail('different body ran'), '/api/unsaved', {'a': 2})
        self.assertEqual(ctx.exception.code, 409)


if __name__ == '__main__':
    unittest.main()
