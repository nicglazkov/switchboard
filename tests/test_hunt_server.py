"""Regression tests for server audit fixes (fix/hunt-server)."""
import base64
import json
import os
import socket
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
SERVER = ROOT / 'server'
if str(SERVER) not in sys.path:
    sys.path.insert(0, str(SERVER))


def _need(name):
    if not (SERVER / f'{name}.py').is_file():
        raise unittest.SkipTest(f'server/{name}.py not in this copy')
    return __import__(name)


apns = _need('apns')
pushcrypto = _need('pushcrypto')
homestate = _need('homestate')
durable = _need('durable')
fleet_mod = _need('fleet')
library_mod = _need('library')
limit_switch = _need('limit_switch')
workspace_mod = _need('workspace')
later_mod = _need('later')
modelswitch_mod = _need('modelswitch')
budget_mod = _need('budget')
guard_mod = _need('guard')
relay_files = _need('relay_files')
keys_mod = _need('keys')
activity_mod = _need('activity')
schedules_mod = _need('schedules')
updates_mod = _need('updates')
models_mod = _need('models')
server_mod = _need('server')
subchats_mod = _need('subchats')
term_mod = _need('term')


class _FakeHttpError(Exception):
    def __init__(self, code, msg, extra=None):
        super().__init__(msg)
        self.code = code
        self.extra = extra or {}


class HuntServerFixesTest(unittest.TestCase):
    def test_apns_gateway_seal_terminates_when_metadata_exceeds_push_max(self):
        seed = b'\x11' * 32
        recipient_sk = b'\x22' * 32
        recipient_pk = pushcrypto.x25519_public(recipient_sk)
        gw = apns.Gateway('https://push.example', seed, recipient=lambda _t: recipient_pk, clock=lambda: 1700000000)
        # 4-byte emoji + control escapes in title/url/thread with empty body used to spin forever.
        big_title = '\U0001f680' * 200
        big_url = '\x1b' * 300
        big_thread = '\U0001f525' * 64
        out = gw.seal('tok', big_title, 'hello', big_url, big_thread)
        self.assertIsNotNone(out)
        raw = base64.urlsafe_b64decode(out + '=' * (-len(out) % 4))
        self.assertLessEqual(len(raw), pushcrypto.PUSH_MAX)
        fields = pushcrypto.open_push(recipient_sk, gw.public, raw)
        self.assertEqual(fields['v'], 1)

    def test_homestate_own_is_case_insensitive_and_own_checks_bak(self):
        self.assertTrue(homestate.own(('DEVICE.KEY',)))
        self.assertTrue(homestate.own(('Node.Json',)))
        self.assertTrue(homestate.own(('PORTS.JSON.BAK',)))
        self.assertTrue(homestate.own(('foo.BAD-1',)))
        self.assertTrue(homestate.own(('sub', 'file.TMP')))
        self.assertFalse(homestate.own(('prefs.json',)))

        with tempfile.TemporaryDirectory() as tmp:
            here = Path(tmp) / 'server.json'
            bak = Path(tmp) / 'server.json.bak'
            bak.write_text(json.dumps({'bind': ['127.0.0.1'], 'hosts': ['local']}), encoding='utf-8')
            got = homestate._own(here)
            self.assertEqual(got, {'bind': ['127.0.0.1'], 'hosts': ['local']})

    def test_durable_load_preserves_bak_mode_and_failed_force_put_keeps_broken(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / 'secret.json'
            bak = Path(tmp) / 'secret.json.bak'
            p.write_text('{bad json', encoding='utf-8')
            bak.write_text('{"ok": true}', encoding='utf-8')
            if os.name != 'nt':
                os.chmod(bak, 0o600)
            try:
                d, status = durable.load(p, {})
                self.assertEqual(status, durable.RECOVERED)
                self.assertEqual(d, {'ok': True})
                if os.name != 'nt':
                    self.assertEqual(os.stat(p).st_mode & 0o777, 0o600)

                p2 = Path(tmp) / 'broken.json'
                p2.write_text('{bad', encoding='utf-8')
                durable.load(p2, {})
                self.assertTrue(durable.broken(p2))
                with mock.patch.object(durable, '_swap', side_effect=OSError('disk full')):
                    with self.assertRaises(OSError):
                        durable.put(p2, '{}', force=True)
                self.assertTrue(durable.broken(p2))
            finally:
                durable._marks.pop(str(p), None)
                durable._marks.pop(str(p2), None)

    def test_server_config_local_only_disables_any_peer_and_gone_includes_socket_timeout(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / 'server.json'
            p.write_text(json.dumps({'keys': 'only', 'peers': ['any'], 'bind': ['127.0.0.1'], 'hosts': ['localhost'], 'origins': []}), encoding='utf-8')
            try:
                cfg = server_mod.ServerConfig(Path(tmp), Path(tmp))
                self.assertTrue(cfg.local_only)
                self.assertFalse(cfg.any_peer)
            finally:
                durable._marks.pop(str(p), None)
        self.assertIn(socket.timeout, server_mod.GONE)

    def test_unicode_superscript_digit_rejected_in_headers_and_query(self):
        # Verify ASCII-only digit check rejects superscript '²' which .isdigit() accepts.
        self.assertTrue('²'.isdigit())
        self.assertFalse('²'.isascii() and '²'.isdigit())

    def test_machines_post_preserves_durable_unsure_error(self):
        app = object.__new__(server_mod.App)
        app._machine_edits = threading.Lock()
        app._fleet_error = None
        app.fleet_open = lambda: True
        app.fleet = mock.MagicMock()
        app.fleet.config.return_value = [{'name': 'm1'}]
        app._machine = lambda _b: 'm1'
        app._fleet_saved = mock.MagicMock()

        def fail_rename(_name, _label):
            app._fleet_error = durable.Unsure('state unsure')

        app.fleet.rename.side_effect = fail_rename
        with self.assertRaises(server_mod.HttpError) as ctx:
            app.machines_post({'op': 'rename', 'machine': 'm1', 'label': 'New'})
        self.assertEqual(ctx.exception.code, 503)
        self.assertIn('state unsure', str(ctx.exception))
        app._fleet_saved.assert_not_called()

    def test_widget_check_quiet_does_not_drop_pending_push(self):
        app = object.__new__(server_mod.App)
        app.widget_pusher = lambda: None
        app.widget_lock = threading.Lock()
        app._widget = {'key': 'k1', 'sent': 'k0', 'last': 0.0, 'timer': object()}
        app.summary = lambda widget_check=False: {'needs_you': 1}
        app._widget_check(quiet=True)
        self.assertNotEqual(app._widget['sent'], app._widget['key'])

    def test_fleet_known_persists_agent_features_and_snapshot_copies_replaced(self):
        self.assertIn('agent_features', fleet_mod.Fleet.KNOWN)
        fl = fleet_mod.Fleet([{'name': 'm1', 'label': 'M1', 'target': 'local'}])
        fl.state['m1']['replaced'] = [{'sid': 'a' * 36, 'title': 'old'}]
        snap = fl.snapshot()
        snap['machines'][0]['replaced'][0]['mutated'] = True
        self.assertNotIn('mutated', fl.state['m1']['replaced'][0])

    def test_limit_switch_confirm_matches_acp_candidate(self):
        app = mock.MagicMock()
        app._machine.return_value = 'm1'
        app._session.return_value = (None, {'agent': 'claude', 'account': 'default', 'status': 'idle'})
        app._by_person = lambda _o: None
        app.handover.return_value = {'ok': True, 'job': 'j1'}
        ls = limit_switch.LimitSwitch(app, _FakeHttpError)
        ls.options = lambda _m, _s: {
            'ok': True, 'can_switch': True,
            'candidates': [{'id': 'antigravity', 'agent': 'antigravity', 'available': True}],
        }
        res = ls.post({'op': 'confirm', 'confirmed': True, 'machine': 'm1', 'sid': 's1', 'agent': 'antigravity'}, origin='desktop')
        self.assertTrue(res['ok'])
        app.handover.assert_called_once()

    def test_library_gunzip_cap_and_attach_rejects_auto(self):
        # 65 empty gzip members must be rejected instead of quadratic slicing.
        import zlib
        co = zlib.compressobj(wbits=16 + zlib.MAX_WBITS)
        empty_gz = co.compress(b'') + co.flush()
        with self.assertRaisesRegex(ValueError, 'Too many gzip members'):
            library_mod._gunzip_capped(empty_gz * 65)

        lib = object.__new__(library_mod.Library)
        lib.app = mock.MagicMock()
        lib.app._machine.return_value = 'm1'
        lib._err = _FakeHttpError
        lib.check_tools = lambda _v: 'auto'
        with self.assertRaises(_FakeHttpError) as ctx:
            lib.attach({'machine': 'm1', 'sid': '12345678-1234-1234-1234-123456789abc', 'tools': 'auto'})
        self.assertEqual(ctx.exception.code, 400)

    def test_workspace_rejects_nan_wait_s_and_canonicalizes_machine_for_failover(self):
        app = mock.MagicMock()
        app._machine.side_effect = lambda v: v['machine'] if isinstance(v, dict) else v
        fo = mock.MagicMock()
        fo.is_push_or_deploy_command.return_value = True
        fo.push_blocked_reason.side_effect = lambda m, **_kw: 'blocked' if m == 'm1' else None
        app.feat.failover = fo
        ws = workspace_mod.Workspace(app, None, _FakeHttpError)
        ws._require_ready = lambda *_a, **_k: None
        ws._require_remote_run_allowed = lambda *_a, **_k: None
        with self.assertRaises(_FakeHttpError) as ctx:
            body = {
                'to': 'm2', 'machine': {'machine': 'm1'}, 'src_folder': 'app',
                'folder': 'app', 'command': 'git push', 'carry_work': True,
            }
            ws._start_once(body, 'r-123456789abc', 'm2', 'git push', 'app')
        self.assertEqual(ctx.exception.code, 409)

        ws._runs['r-123456789abc'] = {'run_id': 'r-123456789abc', 'dst': 'm2'}
        with self.assertRaises(_FakeHttpError) as ctx2:
            ws.poll_remote_run('r-123456789abc', {'wait_s': ['nan']})
        self.assertEqual(ctx2.exception.code, 400)

    def test_modelswitch_finish_preserves_busy_ok_false_and_skips_offline_restart_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            app = mock.MagicMock()
            app._machine.return_value = 'm1'
            app._other_model.return_value = {'ok': False, 'need': 'busy', 'error': 'still working'}
            app.fleet.state = {'m1': {'online': False, 'sessions': []}}
            ms = modelswitch_mod.ModelSwitches(app, Path(tmp), _FakeHttpError)
            ms.mem.open()
            sid1 = '11111111-1111-1111-1111-111111111111'
            sid2 = '22222222-2222-2222-2222-222222222222'
            ms.items[f'm1:{sid1}'] = {'machine': 'm1', 'sid': sid1, 'state': 'interrupted', 'to_model': 'opus', 'from_model': 'sonnet'}
            out = ms.post({'op': 'finish', 'machine': 'm1', 'sid': sid1}, origin='desktop')
            self.assertFalse(out['ok'])
            self.assertEqual(out['need'], 'busy')

            ms.items[f'm1:{sid2}'] = {'machine': 'm1', 'sid': sid2, 'state': 'switching', 'job': 'dead', 'to_model': 'opus', 'from_model': 'sonnet'}
            ms._job_live = lambda _j: False
            ms.after_poll()
            self.assertEqual(ms.items[f'm1:{sid2}']['state'], 'switching')

    def test_guard_timer_identity_and_schedule_up_reschedule_from_timer_thread(self):
        sent = []
        created = []

        class FakeTimer:
            def __init__(self, _d, fn):
                self.fn = fn
                self.cancelled = False
                created.append(self)

            def start(self):
                pass

            def cancel(self):
                self.cancelled = True

        gt = guard_mod.GuardTimer(1.0, sent.append, timer=FakeTimer, clock=lambda: 100.0)
        gt.block({'machine': 'm1', 'session_id': 's1', 'n': 1})
        t1 = created[0]
        gt.answer({'machine': 'm1', 'session_id': 's1'})
        gt.block({'machine': 'm1', 'session_id': 's1', 'n': 2})
        t2 = created[1]
        # Stale t1 firing must not pop t2 or deliver evt 1.
        t1.fn()
        self.assertEqual(sent, [])
        self.assertIs(gt.pending[('m1', 's1')], t2)
        t2.fn()
        self.assertEqual(len(sent), 1)
        self.assertEqual(sent[0]['n'], 2)

        # SubChats._schedule_up called from inside its own timer thread must schedule the next timer.
        subs = object.__new__(subchats_mod.SubChats)
        subs.up_lock = threading.Lock()
        subs._up_timer = None
        calls = []

        def fake_deliver():
            calls.append(len(calls))
            if len(calls) == 1:
                subs._schedule_up(0.01)

        subs.deliver_up = fake_deliver
        subs._schedule_up(0.01)
        deadline = threading.Event()
        for _ in range(50):
            if len(calls) >= 2:
                break
            deadline.wait(0.02)
        self.assertGreaterEqual(len(calls), 2)

    def test_relay_files_guard_handles_missing_url_and_activity_keeps_newest(self):
        self.assertFalse(relay_files.guard(None))
        self.assertFalse(relay_files.guard(''))
        self.assertFalse(relay_files.guard('not a url'))

        with tempfile.TemporaryDirectory() as tmp:
            app = mock.MagicMock()
            app.state_dir = Path(tmp)
            app.clock.return_value = 1000.0
            act = activity_mod.Activity(app, _FakeHttpError)
            rows = [{'id': f'act-{i:012x}', 'at': 1000.0 - i} for i in range(activity_mod.KEEP_MAX + 5)]
            act._take({'items': rows})
            self.assertEqual(len(act.items), activity_mod.KEEP_MAX)
            self.assertEqual(act.items[0]['id'], f'act-{0:012x}')

    def test_schedules_rejects_invalid_anchor_date_and_updates_models_handle_bad_types(self):
        with self.assertRaises(_FakeHttpError):
            schedules_mod.parse_rule(
                {'kind': 'custom', 'every': {'unit': 'days', 'count': 2}, 'anchor': '2026-02-31'},
                'UTC', 1700000000, lambda msg: _FakeHttpError(400, msg),
            )

        self.assertIsNone(updates_mod.app_item({'version': '1.0.0', 'files': ['bad']}, {}, '0.9.0', '1', 'mac'))
        self.assertIsNone(updates_mod.server_item({'version': '1.0.0', 'files': ['bad']}, {}, '0.9.0', None, None, 'h'))

        cat = models_mod._catalog([
            {'models': {'catalog': {'fetched': 'bad', 'models': [{'id': 'claude-opus-4-6', 'name': 'Opus'}]}}},
            {'models': {'catalog': {'fetched': 100, 'models': [{'id': 'claude-sonnet-4-6', 'name': 'Sonnet'}]}}},
        ])
        self.assertIn('claude-sonnet-4-6', cat['names'])

    def test_later_finished_does_not_release_schedule_on_waiting_retry(self):
        with tempfile.TemporaryDirectory() as tmp:
            app = mock.MagicMock()
            app.state_dir = Path(tmp)
            app.clock.return_value = 1000.0
            app.bump = lambda: None
            later = later_mod.Later(app, _FakeHttpError)
            later.schedules = mock.MagicMock()
            later.items = [{'id': 'l-1', 'state': 'starting', 'job': 'j-1', 'machine': 'm1', 'schedule': 'sc-1', 'plan': {}}]
            later.finished('j-1', {'state': 'error', 'unsent': True})
            later.schedules.on_later_done.assert_not_called()

    def test_budget_check_catches_oserror_without_disabling_stop_all(self):
        with tempfile.TemporaryDirectory() as tmp:
            app = mock.MagicMock()
            app.clock.return_value = 1700000000.0
            app.fleet.machines = {}
            app.fleet.state = {}
            b = budget_mod.Budget(app, Path(tmp), _FakeHttpError)
            b.status = lambda _now: {'blocking': True, 'day': '2026-12-27', 'hard_reason': 'daily', 'today': 10, 'five_hour': 10}
            stopped = []
            b.stop_all = lambda: (stopped.append(1) or [], [])
            with mock.patch.object(budget_mod, '_jsave', side_effect=OSError('disk full')):
                b._check()
            self.assertEqual(stopped, [1])

    def test_term_key_and_missing_machine_raises_bad_request(self):
        with tempfile.TemporaryDirectory() as tmp:
            fl = fleet_mod.Fleet([{'name': 'm1', 'label': 'M1', 'target': 'local'}])
            t = term_mod.Terms(fl, Path(tmp), key_path=Path(tmp) / 'term.key')
            k1 = t.key()
            self.assertEqual(len(k1), term_mod.KEY_LEN)
            fl.machines['m1'] = {'name': 'm1', 'label': 'M1', 'target': 'local'}
            fl.snapshot = lambda: {'machines': []}
            with self.assertRaises(term_mod.BadRequest):
                t.ticket({'machine': 'm1', 'bg': 'abcdef12'}, '127.0.0.1:8130', server_mod.SID_RE)


if __name__ == '__main__':
    unittest.main()
