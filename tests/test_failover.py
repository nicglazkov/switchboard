"""Tests for carrying on somewhere else when a computer sleeps (#227)."""
import os
import shutil
import stat
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
import changes as changes_mod  # noqa: E402
import failover as failover_mod  # noqa: E402
import workspace as workspace_mod  # noqa: E402

SID1 = '11111111-2222-3333-4444-555555555555'
SID2 = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee'
DST_SID = '99999999-8888-7777-6666-555555555555'


class FakeHttpError(Exception):
    def __init__(self, code, msg, extra=None):
        super().__init__(msg)
        self.code = code
        self.msg = msg
        self.extra = extra or {}


class FakeApp:
    def __init__(self, machines, state, call_fn, busy_map=None):
        self.fleet = SimpleNamespace(machines=machines, state=state)
        self._call_fn = call_fn
        self._busy_map = {} if busy_map is None else busy_map
        self._now = 1_700_000_000.0
        self.bumped = 0
        self.feat = SimpleNamespace(projects=None, failover=None)

    def clock(self):
        return self._now

    def bump(self):
        self.bumped += 1

    def _label(self, m):
        return (self.fleet.machines.get(m) or {}).get('label') or m

    def _machine(self, m):
        if isinstance(m, dict):
            m = m.get('machine')
        if isinstance(m, str) and m in self.fleet.machines:
            return m
        raise FakeHttpError(404, 'unknown computer')

    def _by_person(self, origin):
        if origin not in ('web', 'app', 'desktop', 'phone', 'person'):
            raise FakeHttpError(403, 'Only a person in Switchboard can do that.')

    def busy(self, machine, sid):
        return {'live': bool(self._busy_map.get((machine, sid)))}

    def _call(self, machine, req, timeout=30):
        return self._call_fn(machine, req)


class FailoverTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-failover-test-')).resolve()
        self.cfg_dir = self.tmp / 'cfg'
        self.cfg_dir.mkdir(parents=True)
        self.calls = []
        self.machines = {
            'laptop': {'name': 'laptop', 'label': 'Laptop', 'remote_run': True},
            'studio': {'name': 'studio', 'label': 'Studio', 'remote_run': True},
        }
        self.state = {
            'laptop': {
                'online': True,
                'features': ['workspace_snap', 'remote_run', 'start_id', 'carry_guard', 'busy'],
                'sessions': [{
                    'sid': SID1, 'folder': 'app', 'title': 'Build checkout',
                    'status': 'idle', 'active': 1000.0, 'mtime': 1000.0,
                    'last_say': 'Tests pass', 'agent': 'claude',
                }],
            },
            'studio': {
                'online': True,
                'features': ['workspace_snap', 'remote_run', 'start_id', 'carry_guard', 'busy'],
                'sessions': [],
            },
        }
        self.busy_map = {}

        def call_fn(machine, req):
            self.calls.append((machine, req))
            verb = req.get('verb')
            if verb == 'ws_snapshot':
                return {
                    'reply': dict(request='Build checkout', answer='Tests pass'),
                    'ok': True, 'snap_id': 's-0123456789ab', 'manifest': {'files': {}, 'deleted': []},
                    'repo': {'root': 'abc123'}, 'head': 'abc123', 'branch': 'feat/work',
                    'bundle_b64': 'QkFTRTY0', 'patch': 'diff --git a/x b/x',
                    'untracked': [], 'file_count': 2,
                    'excluded_secrets': ['.env'],
                }
            if verb == 'ws_guard':
                return dict(ok=True, paused=not req.get('release'))
            if verb == 'summary':
                return {'ok': True, 'summary': 'Finished checkout form and tests.'}
            if verb == 'ws_apply':
                self.assertEqual(req['snap_id'], 's-0123456789ab')
                self.assertEqual(req['repo'], {'root': 'abc123'})
                self.assertIn('files', req['manifest'])
                return {'ok': True, 'paused': True, 'folder': 'snap:' + req['snap_id'], 'snap_id': req['snap_id']}
            if verb == 'start':
                self.assertEqual(req['folder'], 'snap:s-0123456789ab')
                return {'ok': True, 'job': req['job']}
            if verb == 'job':
                return {'ok': True, 'state': 'done', 'sid': DST_SID}
            if verb == 'cmd_run':
                return {'ok': True, 'run_id': req['run_id'], 'state': 'running', 'done': False}
            return {'ok': True}

        self.app = FakeApp(self.machines, self.state, call_fn, busy_map=self.busy_map)
        self.fo = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
        self.app.feat.failover = self.fo

    def enable(self):
        self.fo.post(dict(op='reply_saves', machine='laptop', sid=SID1, enabled=True), origin='desktop')

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_rollback_preserves_newer_sections(self):
        import json
        path = self.cfg_dir / 'failover.json'
        future = {'generation': 4, 'policy': [None, {'flag': False}], 'reserved': 'later'}
        path.write_text(json.dumps(dict(future, forks=[], pending={'other': True})), encoding='utf-8')
        self.fo.post(dict(op='setting', machine='laptop', enabled=True), origin='desktop')
        saved = json.loads(path.read_text(encoding='utf-8'))
        self.assertEqual({k: saved[k] for k in future}, future)
        self.assertTrue(saved['enabled_machines']['laptop'])
        self.assertEqual(saved['forks'], {})
        self.assertEqual(saved['pending'], {'other': True})

    def test_off_by_default_and_person_only_controls(self):
        snap = {}
        self.fo.decorate(snap)
        self.assertEqual(snap['failover']['enabled_machines'], {})
        self.assertEqual(snap['failover']['safe_to_repeat'], [])

        # Non-person origins cannot enable failover or mark safe_to_repeat
        for bad in ('mcp', 'tool', 'chat', 'agent'):
            with self.assertRaises(FakeHttpError) as ctx:
                self.fo.post({'op': 'setting', 'machine': 'laptop', 'enabled': True}, origin=bad)
            self.assertEqual(ctx.exception.code, 403)
            with self.assertRaises(FakeHttpError) as ctx:
                self.fo.post({'op': 'mark_safe', 'machine': 'laptop', 'sid': SID1, 'safe': True}, origin=bad)
            self.assertEqual(ctx.exception.code, 403)

        # Person can enable in Settings
        r = self.fo.post({'op': 'setting', 'machine': 'laptop', 'enabled': True}, origin='desktop')
        self.assertTrue(r['ok'])
        self.assertTrue(r['enabled'])
        self.assertTrue(self.fo.summary()['enabled_machines']['laptop'])

    def test_stop_hook_saves_without_a_poll_and_filters_the_note(self):
        from unittest.mock import patch
        self.fo.after_poll()
        self.assertFalse(self.calls)
        self.enable()
        self.state['laptop']['sessions'][0].update(status='busy', title='password: private')
        original = self.app._call_fn

        def reply(machine, req):
            result = original(machine, req)
            result['reply'] = dict(request='Finish the form', answer='API_KEY=private')
            return result

        self.app._call_fn = reply
        with patch.object(failover_mod.threading, 'Thread') as worker:
            self.fo.replied('laptop', SID1)
            self.fo.replied('laptop', SID1)
            worker.assert_called_once()
            self.assertFalse(self.calls)
            worker.call_args.kwargs['target']()
        point, = self.fo.summary()['checkpoints']
        self.assertEqual(point['note'], 'Finish the form')
        self.assertNotIn('private', str(point))
        self.assertFalse(point['safe_to_repeat'])
        self.assertEqual(sum(req['verb'] == 'ws_snapshot' for _, req in self.calls), 1)
        self.state['laptop']['online'] = False
        self.fo.carry_on(dict(machine='laptop', sid=SID1))
        applied, = [r for _, r in self.calls if r['verb'] == 'ws_apply']
        self.assertEqual(applied['bundle_b64'], 'QkFTRTY0')
        self.assertEqual(sum(r['verb'] == 'start' for _, r in self.calls), 1)

    def test_cut_or_full_disk_keeps_the_previous_point_and_stops_auto(self):
        from unittest.mock import patch
        self.enable()
        self.fo.after_poll()
        key = self.fo._key('laptop', SID1)
        old = self.fo.data['checkpoints'][key]
        self.fo.set_machine(dict(machine='laptop', enabled=True))
        self.fo.mark_safe(dict(machine='laptop', sid=SID1, safe=True))
        for target, field, error in ((self.app, '_call', ConnectionError()), (self.fo, '_write_payload', OSError(28, 'full'))):
            with patch.object(target, field, side_effect=error), self.assertRaises(OSError):
                self.fo.checkpoint('laptop', SID1)
            restored = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
            restored.summary()
            self.assertEqual(restored.data['checkpoints'][key], old)
            self.assertTrue(restored._read_payload(old['snap_id']))
            self.assertTrue(restored.data['pending'][key])
            self.state['laptop']['online'] = False
            restored.away['laptop'] = 0
            restored.after_poll()
            self.assertFalse(any(req['verb'] == 'start' for _, req in self.calls))
            self.state['laptop']['online'] = True

    def test_queued_reply_blocks_old_auto_copy_across_restart(self):
        from unittest.mock import patch
        self.fo.set_machine(dict(machine='laptop', enabled=True))
        self.fo.mark_safe(dict(machine='laptop', sid=SID1, safe=True))
        self.fo.after_poll()
        key = self.fo._key('laptop', SID1)
        previous = self.fo.data['checkpoints'][key]['snap_id']
        with patch.object(failover_mod.threading, 'Thread'):
            self.fo.replied('laptop', SID1)
        self.state['laptop']['online'] = False
        restored = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
        restored.away['laptop'] = self.app.clock() - failover_mod.ASLEEP_AFTER - 1
        restored.after_poll()
        self.assertFalse(any(req['verb'] == 'start' for _, req in self.calls))
        self.assertIn(key, restored.summary()['pending_saves'])
        self.state['laptop']['online'] = True
        restored.after_poll()
        self.assertNotIn(key, restored.summary()['pending_saves'])
        self.assertNotEqual(previous, restored.data['checkpoints'][key]['snap_id'])

    def test_reply_during_snapshot_survives_first_save(self):
        from unittest.mock import patch
        original = self.app._call_fn
        self.enable()

        def reply(machine, req):
            result = original(machine, req)
            if req['verb'] == 'ws_snapshot':
                self.fo.replied(machine, SID1)
            return result

        self.app._call_fn = reply
        with patch.object(failover_mod.threading, 'Thread'):
            self.assertTrue(self.fo.checkpoint('laptop', SID1)['ok'])
        restored = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
        self.assertIn(restored._key('laptop', SID1), restored.summary()['pending_saves'])

    def test_machine_setting_survives_upgrade_and_chat_opt_out(self):
        self.fo.set_machine(dict(machine='laptop', enabled=True))
        self.fo = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
        self.fo.after_poll()
        self.assertEqual(self.fo.summary()['reply_saves'], ['laptop:' + SID1])
        self.fo.set_saves(dict(machine='laptop', sid=SID1, enabled=False))
        self.fo = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
        self.state['laptop']['sessions'][0]['active'] += 1
        self.fo.replied('laptop', SID1)
        self.fo.after_poll()
        self.assertFalse(self.fo.summary()['reply_saves'])
        self.assertEqual(len(self.fo.summary()['checkpoints']), 1)
        self.assertEqual(len([r for _, r in self.calls if r['verb'] == 'ws_snapshot']), 1)
        self.assertFalse(any('guard' in r or r['verb'] == 'ws_guard' for _, r in self.calls))

    def test_old_checkpoint_and_custom_hooks_still_allow_a_move(self):
        self.state['laptop']['features'].remove('carry_guard')
        self.enable()
        self.fo.after_poll()
        self.assertEqual(len(self.fo.summary()['checkpoints']), 1)
        self.state['laptop']['online'] = False
        real = self.app._call_fn

        def custom(machine, req):
            result = real(machine, req)
            if req['verb'] == 'ws_apply':
                result.pop('paused')
            return result

        self.app._call_fn = custom
        self.fo.carry_on(dict(machine='laptop', sid=SID1))
        self.state['laptop']['online'] = True
        self.fo.after_poll()
        fork, = self.fo.summary()['forks']
        for machine, sid in [('laptop', SID1), ('studio', DST_SID)]:
            self.assertIn('Direct pushes from ' + machine.title() + ' are not paused', fork['warning'])
            self.assertTrue(self.fo.push_blocked_reason(machine, sid=sid))

    def test_reconnect_retries_before_choice_and_manual_release_keeps_board_block(self):
        self.fo.checkpoint('laptop', SID1, explicit=True)
        self.state['laptop']['online'] = False
        self.fo.carry_on(dict(machine='laptop', sid=SID1))
        self.state['laptop']['online'] = True
        real = self.app._call_fn
        attempts = []

        def offline(machine, req):
            if req['verb'] == 'ws_guard' and not req.get('release'):
                self.assertEqual(req.get('sid'), SID1)
                attempts.append(req['guard'])
                if len(attempts) == 1:
                    raise OSError('disconnected')
            return real(machine, req)

        self.app._call_fn = offline
        self.fo.after_poll()
        self.assertEqual(self.fo.summary()['forks'][0]['state'], 'active')
        self.fo.after_poll()
        self.assertEqual(self.fo.summary()['forks'][0]['state'], 'diverged')
        self.assertEqual(attempts, [attempts[0]] * 2)
        self.state['laptop']['sessions'] = []
        body = dict(op='release_guard', machine='laptop', sid=SID1)
        with self.assertRaises(FakeHttpError):
            self.fo.post(body, origin='tool')
        self.fo.post(body, origin='desktop')
        self.assertTrue(any(req.get('release') and req.get('folder') == 'app' for _, req in self.calls))
        self.assertTrue(self.fo.push_blocked_reason('laptop', sid=SID1))

    def test_offline_release_is_confirmed_only_after_the_helper_answers(self):
        self.fo.checkpoint('laptop', SID1, explicit=True)
        self.state['laptop']['online'] = False
        fork = self.fo.carry_on(dict(machine='laptop', sid=SID1))['fork']
        body = dict(op='release_guard', machine='laptop', sid=SID1, fork_id=fork['id'])
        self.assertFalse(self.fo.post(dict(body, fork_id='other'), origin='app')['ok'])
        receipt = self.fo.post(body, origin='app')['fork']
        self.assertTrue(receipt['orig_released'])
        self.assertFalse(receipt.get('orig_release_confirmed'))
        self.state['laptop']['online'] = True
        self.fo.after_poll()
        current = self.fo.summary()['forks'][0]
        self.assertTrue(current['orig_release_confirmed'])
        self.assertFalse(current.get('dst_release_confirmed'))
        self.assertTrue(current['push_blocked_orig'] and current['push_blocked_dst'])
        self.state['laptop']['online'] = False
        again = self.fo.post(body, origin='app')['fork']
        self.assertTrue(again['orig_release_confirmed'])
        chosen = self.fo.resolve(dict(fork_id=fork['id'], choice='keep_original'))['fork']
        self.assertTrue(chosen['orig_release_confirmed'])
        self.assertNotIn(self.fo._token(fork['id'], 'orig'), self.fo.data['releases'])

    def test_release_uses_the_guarded_checkout_when_the_old_folder_was_reused(self):
        self.fo.checkpoint('laptop', SID1, explicit=True)
        self.state['laptop']['online'] = False
        self.fo.carry_on(dict(machine='laptop', sid=SID1))
        self.state['laptop']['online'] = True
        self.state['laptop']['sessions'][0]['folder'] = 'moved'
        real = self.app._call_fn

        def moved(machine, req):
            if req['verb'] == 'ws_guard' and not req.get('release'):
                return dict(ok=True, paused=True, folder='moved')
            return real(machine, req)  # Both folders still contain valid checkouts.

        self.app._call_fn = moved
        self.fo.after_poll()
        self.state['laptop']['sessions'] = []
        receipt = self.fo.post(dict(op='release_guard', machine='laptop', sid=SID1), origin='app')['fork']
        self.assertTrue(receipt['orig_release_confirmed'])
        self.assertEqual([r.get('folder') for m, r in self.calls if m == 'laptop' and r.get('release')], ['moved'])

    def test_release_finds_the_original_by_chat_after_a_folder_move(self):
        self.fo.checkpoint('laptop', SID1, explicit=True)
        self.state['laptop']['online'] = False
        self.fo.carry_on(dict(machine='laptop', sid=SID1))
        self.state['laptop']['online'] = True
        self.fo.after_poll()
        real = self.app._call_fn

        def moved(machine, req):
            if req.get('release') and 'folder' in req:
                raise FakeHttpError(400, 'Folder changed')
            return real(machine, req)

        self.app._call_fn = moved
        self.fo.post(dict(op='release_guard', machine='laptop', sid=SID1), origin='desktop')
        self.assertTrue(any(req.get('release') and req.get('sid') == SID1 for _, req in self.calls))
        self.assertFalse(self.fo.data['releases'])

    def test_save_size_failure_is_visible_before_a_move(self):
        self.enable()
        real = self.app._call_fn

        def large(machine, req):
            if req['verb'] == 'ws_snapshot':
                raise FakeHttpError(400, 'Snapshot is too large')
            return real(machine, req)

        self.app._call_fn = large
        self.fo.after_poll()
        self.assertEqual(self.fo.summary()['large_saves'], ['laptop:' + SID1])
        self.assertFalse(any(req['verb'] == 'ws_apply' for _, req in self.calls))

    def test_both_return_and_choose_at_once(self):
        from concurrent.futures import ThreadPoolExecutor
        self.enable()
        self.fo.after_poll()
        self.state['laptop']['online'] = False
        request = dict(machine='laptop', sid=SID1, to='studio')
        fork = self.fo.carry_on(request)['fork']
        self.assertTrue(self.fo.carry_on(request)['again'])
        self.assertEqual(sum(r['verb'] == 'start' for _, r in self.calls), 1)
        self.state['studio']['online'] = False
        self.fo.after_poll()
        for row in self.state.values():
            row['online'] = True

        def choose(side):
            try:
                return self.fo.resolve(dict(fork_id=fork['id'], choice='keep_both', primary=side))['ok']
            except FakeHttpError:
                return False

        with ThreadPoolExecutor(2) as pool:
            list(pool.map(lambda _: self.fo.after_poll(), range(2)))
            self.assertEqual(self.fo.summary()['forks'][0]['state'], 'diverged')
            self.assertEqual(sum(pool.map(choose, ('original', 'moved'))), 1)
        self.fo.after_poll()
        self.assertEqual(sum(bool(r.get('release')) for _, r in self.calls), 2)

    def test_reply_during_transfer_cancels_automatic_start(self):
        from unittest.mock import patch
        self.fo.set_machine(dict(machine='laptop', enabled=True))
        self.fo.mark_safe(dict(machine='laptop', sid=SID1, safe=True))
        self.fo.after_poll()
        self.state['laptop']['online'] = False
        self.fo.away['laptop'] = self.app.clock() - failover_mod.ASLEEP_AFTER
        original = self.app._call_fn

        def reply(machine, req):
            if req['verb'] == 'ws_apply':
                self.fo.replied('laptop', SID1)
            return original(machine, req)

        self.app._call_fn = reply
        with patch.object(failover_mod.threading, 'Thread'):
            self.fo.after_poll()
        self.assertIn(('laptop', SID1), self.fo.waiting)
        self.assertTrue(any(r['verb'] == 'ws_drop' for _, r in self.calls))
        self.assertFalse(any(r['verb'] == 'start' for _, r in self.calls))

    def test_destination_must_support_the_saved_agent(self):
        self.state['studio']['agent_features'] = {'claude': []}
        self.machines['other'] = {'name': 'other'}
        self.state['other'] = dict(self.state['studio'], agent_features={'claude': ['start']})
        saved = {'agent': 'claude', 'folder': 'app'}
        self.assertEqual(self.fo._pick_destination('laptop', saved), ('other', 'app'))
        with self.assertRaises(FakeHttpError):
            self.fo._pick_destination('laptop', saved, 'studio')

    def test_agent_disabled_during_transfer_releases_copy_without_starting(self):
        self.fo.checkpoint('laptop', SID1, explicit=True)
        self.state['laptop']['online'] = False
        original = self.app._call_fn

        def rpc(machine, req):
            result = original(machine, req)
            if req['verb'] == 'ws_apply':
                self.state['studio']['agent_features'] = {'claude': []}
            return result

        self.app._call_fn = rpc
        with self.assertRaises(FakeHttpError):
            self.fo.carry_on(dict(machine='laptop', sid=SID1))
        self.assertTrue(any(r['verb'] == 'ws_drop' for _, r in self.calls))
        self.assertFalse(any(r['verb'] == 'start' for _, r in self.calls))
        self.assertFalse(self.fo.data['forks'])

    def test_first_full_save_can_start_without_a_destination_project(self):
        original = self.app._call_fn

        def rpc(machine, req):
            reply = original(machine, req)
            if req['verb'] == 'ws_snapshot':
                reply['incremental'] = False
            if req['verb'] == 'start':
                self.fo.after_poll()
                self.assertFalse(any(r['verb'] == 'job' for _, r in self.calls))
            return reply

        self.app._call_fn = rpc
        self.fo.checkpoint('laptop', SID1, explicit=True)
        self.state['laptop']['online'] = False
        self.fo.carry_on(dict(machine='laptop', sid=SID1))
        apply, = [r for _, r in self.calls if r['verb'] == 'ws_apply']
        self.assertTrue(apply['standalone'])
        self.assertEqual(apply['bundle_b64'], 'QkFTRTY0')
        self.assertEqual(sum(r['verb'] == 'start' for _, r in self.calls), 1)
        self.assertFalse(self.fo.data['releases'])

    def test_lost_apply_releases_guard_after_restart_without_starting(self):
        self.fo.checkpoint('laptop', SID1, explicit=True)
        original = self.app._call_fn

        def lost(machine, req):
            result = original(machine, req)
            if req['verb'] == 'ws_apply':
                self.fo._release()
                raise OSError('lost')
            return result

        self.app._call_fn = lost
        with self.assertRaises(OSError):
            self.fo.carry_on(dict(machine='laptop', sid=SID1))
        self.assertFalse(any(r.get('release') for _, r in self.calls))
        restored = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
        restored.after_poll()
        apply, = [r for _, r in self.calls if r['verb'] == 'ws_apply']
        release, = [r for _, r in self.calls if r.get('release')]
        self.assertEqual(release['guard'], apply['guard'])
        self.assertFalse(any(r['verb'] == 'start' for _, r in self.calls))

    def test_confirmed_unused_ticket_removes_block_without_replaying(self):
        self.fo.checkpoint('laptop', SID1, explicit=True)
        original = self.app._call_fn

        def unused(machine, req):
            if req['verb'] == 'job':
                raise FakeHttpError(400, 'unknown job')
            return original(machine, req)

        self.app._call_fn = unused
        with self.assertRaises(FakeHttpError):
            self.fo.carry_on(dict(machine='laptop', sid=SID1))
        self.fo.after_poll()
        self.assertFalse(self.fo.push_blocked_reason('laptop', sid=SID1))
        self.assertFalse(self.fo.summary()['forks'])
        self.assertEqual(sum(r['verb'] == 'start' for _, r in self.calls), 1)
        self.assertTrue(any(r.get('release') for _, r in self.calls))

    def test_ninety_daily_saves_keep_only_the_current_payload(self):
        sizes = []
        for day in range(90):
            self.app._now += 86400
            if day == 45:
                self.fo = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
                self.app.feat.failover = self.fo
            point = self.fo.checkpoint('laptop', SID1, explicit=True)['checkpoint']
            files = list(self.fo.ckpt_dir.glob('ck-*.json'))
            self.assertEqual([p.name for p in files], [point['snap_id'] + '.json'])
            sizes.append(files[0].stat().st_size)
        self.assertGreater(sizes[0], 0)
        self.assertEqual(min(sizes), max(sizes))

    def test_locked_old_save_is_retired_after_restart(self):
        from unittest.mock import patch
        first = self.fo.checkpoint('laptop', SID1, explicit=True)['checkpoint']
        path = self.fo.ckpt_dir / (first['snap_id'] + '.json')
        unlink = Path.unlink

        def locked(p, *args, **kwargs):
            if p == path:
                raise PermissionError()
            return unlink(p, *args, **kwargs)

        with patch.object(Path, 'unlink', locked):
            latest = self.fo.checkpoint('laptop', SID1, explicit=True)['checkpoint']
        self.assertTrue(path.exists())
        restored = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
        restored.after_poll()
        self.assertFalse(path.exists())
        self.assertTrue(restored._read_payload(latest['snap_id']))

    def test_many_chats_share_the_destination_probe_and_save_separately(self):
        self.state['laptop']['sessions'].append(dict(self.state['laptop']['sessions'][0], sid=SID2))
        self.fo.set_machine(dict(machine='laptop', enabled=True))
        self.fo.after_poll()
        self.assertEqual(sum(r['verb'] == 'ws_have' for _, r in self.calls), 1)
        self.assertEqual({r['sid'] for _, r in self.calls if r['verb'] == 'ws_snapshot'}, {SID1, SID2})
        self.assertEqual(len(self.fo.summary()['checkpoints']), 2)

    def test_mismatched_payload_never_reaches_destination(self):
        point = self.fo.checkpoint('laptop', SID1, explicit=True)['checkpoint']
        payload = self.fo._read_payload(point['snap_id'])
        self.fo._write_payload(point['snap_id'], dict(payload, sid=SID2))
        with self.assertRaises(FakeHttpError):
            self.fo.carry_on(dict(machine='laptop', sid=SID1))
        self.assertFalse(any(r['verb'] == 'ws_apply' for _, r in self.calls))

    def test_failed_checkpoint_index_keeps_only_original_payload(self):
        from unittest.mock import patch
        self.fo.checkpoint('laptop', SID1, explicit=True)
        before = set(self.fo.ckpt_dir.glob('*.json'))
        with patch.object(self.fo.mem, 'save', side_effect=OSError()), self.assertRaises(failover_mod.durable.Broken):
            self.fo.checkpoint('laptop', SID1, explicit=True)
        self.assertEqual(set(self.fo.ckpt_dir.glob('*.json')), before)

    def test_never_checkpoints_mid_step(self):
        # Busy status
        self.state['laptop']['sessions'][0]['status'] = 'busy'
        with self.assertRaises(FakeHttpError) as ctx:
            self.fo.post({'op': 'checkpoint', 'machine': 'laptop', 'sid': SID1}, origin='web')
        self.assertEqual(ctx.exception.code, 409)
        self.assertEqual(self.fo.summary()['checkpoints'], [])

        # Waiting status
        self.state['laptop']['sessions'][0]['status'] = 'waiting'
        res = self.fo.checkpoint('laptop', SID1, explicit=False)
        self.assertFalse(res['ok'])
        self.assertEqual(res['skipped'], 'mid_step')

        # Idle row, but app.busy reports live tool/subagent
        self.state['laptop']['sessions'][0]['status'] = 'idle'
        self.busy_map[('laptop', SID1)] = True
        res2 = self.fo.checkpoint('laptop', SID1, explicit=False)
        self.assertFalse(res2['ok'])
        self.assertEqual(res2['skipped'], 'mid_step')

        # Truly between steps -> succeeds and writes owner-only 0o600 checkpoint payload
        self.busy_map[('laptop', SID1)] = False
        res3 = self.fo.checkpoint('laptop', SID1, explicit=False)
        self.assertTrue(res3['ok'])
        ckpts = self.fo.summary()['checkpoints']
        self.assertEqual(len(ckpts), 1)
        self.assertEqual(ckpts[0]['excluded_secrets'], ['.env'])
        snap_id = res3['checkpoint']['snap_id']
        p = self.cfg_dir / 'checkpoints' / f'{snap_id}.json'
        self.assertTrue(p.is_file())
        if os.name != 'nt':
            self.assertEqual(stat.S_IMODE(p.stat().st_mode), 0o600)
            self.assertEqual(stat.S_IMODE(self.cfg_dir.joinpath('checkpoints').stat().st_mode), 0o700)

    def test_a_start_whose_answer_is_lost_is_never_sent_again_by_itself(self):
        self.enable()
        self.fo.post({'op': 'setting', 'machine': 'laptop', 'enabled': True}, origin='web')
        self.fo.after_poll()
        self.fo.post({'op': 'mark_safe', 'machine': 'laptop', 'sid': SID1, 'safe': True}, origin='web')
        self.state['laptop']['online'] = False
        self.fo.after_poll()
        self.fo.away['laptop'] -= failover_mod.ASLEEP_AFTER
        real = self.fo.app._call_fn
        starts = []

        def lost(machine, req):
            if req.get('verb') == 'start':
                starts.append(machine)
                raise OSError('timed out')
            return real(machine, req)
        self.fo.app._call_fn = lost
        for _ in range(3):
            self.fo.after_poll()
        restored = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
        self.assertTrue(restored.push_blocked_reason('laptop', sid=SID1))
        self.assertTrue(restored.push_blocked_reason('studio', sid=DST_SID))
        self.assertTrue(restored.carry_on({'machine': 'laptop', 'sid': SID1})['again'])
        self.assertEqual(starts, ['studio'])

    def test_failed_apply_is_not_repeated_and_a_wake_cancels_start(self):
        self.enable()
        self.fo.set_machine({'machine': 'laptop', 'enabled': True})
        self.fo.mark_safe({'machine': 'laptop', 'sid': SID1, 'safe': True})
        self.fo.after_poll()
        self.state['laptop']['online'] = False
        self.fo.away['laptop'] = self.app.clock() - failover_mod.ASLEEP_AFTER
        real = self.app._call_fn
        attempts = []

        def lost(machine, req):
            if req['verb'] == 'ws_apply':
                attempts.append(req['snap_id'])
                raise OSError('lost')
            return real(machine, req)

        self.app._call_fn = lost
        self.fo.after_poll()
        self.fo.after_poll()
        self.assertEqual(len(attempts), 1)
        self.app._call_fn = real
        self.state['laptop']['online'] = True
        self.fo.checkpoint('laptop', SID1, explicit=True)
        self.state['laptop']['online'] = False

        def wake(machine, req):
            if req['verb'] == 'ws_apply':
                self.state['laptop']['online'] = True
            return real(machine, req)

        self.app._call_fn = wake
        self.fo.after_poll()
        self.assertEqual(sum(req['verb'] == 'ws_drop' for _, req in self.calls), 1)
        self.assertTrue(any(req['verb'] == 'ws_apply' for _, req in self.calls))
        self.assertFalse(any(req['verb'] == 'start' for _, req in self.calls))

    def test_a_checkpoint_that_fails_waits_before_the_next_try(self):
        self.enable()
        self.fo.post({'op': 'setting', 'machine': 'laptop', 'enabled': True}, origin='web')
        asked = []

        def broken(machine, req):
            if req['verb'] != 'ws_have':
                asked.append(req.get('verb'))
            raise OSError('timed out')
        self.fo.app._call_fn = broken
        for _ in range(3):
            self.fo.after_poll()
        self.assertEqual(asked, ['ws_snapshot'])

        self.state['laptop']['sessions'][0]['last_say'] = 'Another reply in the same second'
        self.fo.after_poll()
        self.assertEqual(asked, ['ws_snapshot', 'ws_snapshot'])

    def test_unknown_busy_state_is_not_a_checkpoint(self):
        self.app.busy = lambda *args: {'unknown': True, 'live': False}
        self.assertFalse(self.fo.checkpoint('laptop', SID1)['ok'])
        self.assertFalse(self.calls)

    def test_failed_new_checkpoint_does_not_auto_start_an_old_copy(self):
        self.enable()
        self.fo.post({'op': 'setting', 'machine': 'laptop', 'enabled': True}, origin='web')
        self.fo.after_poll()
        key = self.fo._key('laptop', SID1)
        self.assertIn(key, self.fo.data['checkpoints'])
        self.fo.data['safe_to_repeat'][key] = True
        self.fo.failed[key] = (self.app.clock(), (1001, 'New work'))
        self.state['laptop']['online'] = False
        self.fo.away['laptop'] = self.app.clock() - failover_mod.ASLEEP_AFTER - 1
        attempts = []
        self.fo.carry_on = lambda *a, **kw: attempts.append(a)
        self.fo.after_poll()
        self.assertFalse(attempts)

    def test_reply_with_unchanged_timestamp_gets_checkpoint(self):
        self.enable()
        self.fo.post({'op': 'setting', 'machine': 'laptop', 'enabled': True}, origin='web')
        self.fo.after_poll()
        self.state['laptop']['sessions'][0]['last_say'] = 'Finished another step'
        self.fo.after_poll()
        self.fo.after_poll()
        self.assertEqual(sum(r['verb'] == 'ws_snapshot' for _, r in self.calls), 2)

    def test_automatic_copy_needs_a_fresh_offline_report_for_a_linked_machine(self):
        self.enable()
        self.machines['laptop']['target'] = 'node:laptop'
        self.fo.post({'op': 'setting', 'machine': 'laptop', 'enabled': True}, origin='web')
        self.fo.after_poll()
        self.fo.mark_safe({'machine': 'laptop', 'sid': SID1, 'safe': True})
        for status, report in ((None, {}), (False, {}), (False, {'laptop': 0})):
            self.state['laptop']['online'] = status
            self.app.fleet.node_offline = report
            self.fo.away['laptop'] = self.app.clock() - failover_mod.ASLEEP_AFTER
            self.fo.after_poll()
            self.assertNotIn('laptop', self.fo.away)
            self.assertFalse(any(req['verb'] == 'ws_apply' for _, req in self.calls))

        self.app.fleet.node_offline = {'laptop': float('inf')}
        self.fo.after_poll()
        self.fo.away['laptop'] -= failover_mod.ASLEEP_AFTER
        self.fo.after_poll()
        self.assertEqual(sum(req['verb'] == 'start' for _, req in self.calls), 1)

    def test_auto_carry_on_requires_both_setting_and_safe_to_repeat(self):
        self.enable()
        # Take checkpoint while online & idle
        self.fo.post({'op': 'setting', 'machine': 'laptop', 'enabled': True}, origin='web')
        self.fo.after_poll()
        self.assertEqual(len(self.fo.summary()['checkpoints']), 1)

        # Laptop sleeps WITHOUT safe_to_repeat -> must NOT auto carry on!
        self.state['laptop']['online'] = False
        self.fo.after_poll()
        self.assertEqual(self.fo.summary()['forks'], [])

        # Mark safe_to_repeat=True, turn machine setting OFF -> must NOT auto carry on!
        self.fo.post({'op': 'mark_safe', 'machine': 'laptop', 'sid': SID1, 'safe': True}, origin='web')
        self.fo.post({'op': 'setting', 'machine': 'laptop', 'enabled': False}, origin='web')
        self.fo.after_poll()
        self.assertEqual(self.fo.summary()['forks'], [])

        # Turn BOTH on while Laptop is asleep -> auto carries on to Studio in isolated copy!
        self.fo.post({'op': 'setting', 'machine': 'laptop', 'enabled': True}, origin='web')
        self.fo.after_poll()
        self.assertEqual(self.fo.summary()['forks'], [], 'a short drop of the connection is not sleep')
        self.fo.away['laptop'] -= failover_mod.ASLEEP_AFTER
        self.fo.after_poll()
        forks = self.fo.summary()['forks']
        self.assertEqual(len(forks), 1)
        f = forks[0]
        self.assertTrue(f['auto'])
        self.assertEqual(f['orig_machine'], 'laptop')
        self.assertEqual(f['dst_machine'], 'studio')
        self.assertEqual(f['state'], 'active')
        self.assertTrue(f['push_blocked_orig'])
        self.assertTrue(f['push_blocked_dst'])
        self.assertIn('newer work', f['warning'].lower())
        # Continuation prompt warns about sleeping computer
        new_calls = [req for m, req in self.calls if m == 'studio' and req.get('verb') == 'start']
        self.assertEqual(len(new_calls), 1)
        self.assertIn('Laptop', new_calls[0]['prompt'])
        self.assertIn('newer work', new_calls[0]['prompt'])

    def test_wake_keeps_both_copies_and_blocks_push_pr_and_deploy_until_resolved(self):
        # Save checkpoint while Laptop is online
        self.fo.checkpoint('laptop', SID1, explicit=True)

        # Refuses carry-on if Laptop is online AND chat is running there
        self.state['laptop']['sessions'][0]['status'] = 'busy'
        with self.assertRaises(FakeHttpError) as ctx:
            self.fo.post({'op': 'carry_on', 'machine': 'laptop', 'sid': SID1, 'to': 'studio'}, origin='web')
        self.assertEqual(ctx.exception.code, 409)

        # Laptop goes to sleep -> person carries on to Studio
        self.state['laptop']['sessions'][0]['status'] = 'idle'
        self.state['laptop']['online'] = False
        out = self.fo.post({'op': 'carry_on', 'machine': 'laptop', 'sid': SID1, 'to': 'studio'}, origin='web')
        self.assertTrue(out['ok'])
        fork_id = out['fork']['id']
        dst_folder = out['fork']['dst_folder']
        self.assertIn('Laptop may have newer work', out['fork']['warning'])
        start, = [r for _, r in self.calls if r['verb'] == 'start']
        self.assertEqual(start['folder'], dst_folder)
        self.assertIn('Last progress: Tests pass', start['prompt'])
        self.assertIn('Note: Build checkout', start['prompt'])
        self.assertIn('may have newer work', start['prompt'])

        # Laptop wakes back up -> after_poll marks fork diverged, BOTH copies kept, BOTH push-blocked!
        self.state['laptop']['online'] = True
        self.fo.after_poll()
        f = self.fo.summary()['forks'][0]
        self.assertTrue(f['orig_woke'])
        self.assertEqual(f['state'], 'diverged')
        self.assertTrue(f['push_blocked_orig'])
        self.assertTrue(f['push_blocked_dst'])

        # Reconnect without either computer's cached sessions.
        self.fo = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
        self.app.feat.failover = self.fo
        self.assertTrue(self.fo.push_blocked_reason('laptop', sid=SID1))
        self.assertTrue(self.fo.push_blocked_reason('studio', folder=dst_folder + '/./src'))
        self.assertTrue(self.fo.push_blocked_reason('studio', sid=DST_SID))

        # Changes.open_pr is blocked on BOTH Laptop and Studio while unresolved!
        chg = changes_mod.Changes(self.app, self.cfg_dir, FakeHttpError, lambda: (lambda _: False))
        for m, s in (('laptop', SID1), ('studio', DST_SID)):
            with self.assertRaises(FakeHttpError) as ctx:
                chg.open_pr({'machine': m, 'sid': s, 'title': 'My PR'})
            self.assertEqual(ctx.exception.code, 409)
            self.assertEqual(ctx.exception.extra.get('need'), 'resolve_failover')

        # Workspace.start_remote_run blocks git push & deploy on BOTH copies, while tests still run!
        ws = workspace_mod.Workspace(self.app, self.cfg_dir, FakeHttpError)
        for cmd in ('git push origin feat/work', ['git', '-C', '.', 'push'], ['fly', 'deploy']):
            with self.assertRaises(FakeHttpError) as ctx:
                ws.start_remote_run({'to': 'studio', 'folder': dst_folder, 'command': cmd, 'carry_work': False})
            self.assertEqual(ctx.exception.code, 409)
            self.assertEqual(ctx.exception.extra.get('need'), 'resolve_failover')

        # Non-push command (pytest) is NOT blocked
        ok_run = ws.start_remote_run({'to': 'studio', 'folder': dst_folder, 'command': 'pytest', 'carry_work': False})
        self.assertTrue(ok_run['ok'])

        # Non-person cannot resolve
        with self.assertRaises(FakeHttpError) as ctx:
            self.fo.post({'op': 'resolve', 'fork_id': fork_id, 'choice': 'keep_moved'}, origin='mcp')
        self.assertEqual(ctx.exception.code, 403)

        # Person picks keep_moved -> Studio unblocked, Laptop STAYS blocked (two copies never both push!)
        res = self.fo.post({'op': 'resolve', 'fork_id': fork_id, 'choice': 'keep_moved'}, origin='desktop')
        self.assertEqual(res['fork']['state'], 'resolved')
        self.assertIsNone(self.fo.push_blocked_reason('studio', sid=DST_SID))
        self.assertIsNotNone(self.fo.push_blocked_reason('laptop', sid=SID1))

        # A late conflicting choice cannot release the other guard.
        with self.assertRaises(FakeHttpError):
            self.fo.resolve(dict(fork_id=fork_id, choice='keep_both', primary='original'))
        self.fo.resolve(dict(fork_id=fork_id, choice='keep_moved'))
        self.fo.after_poll()
        self.assertEqual([m for m, r in self.calls if r.get('release')], ['laptop', 'studio'])

        # A new person action can switch the primary. An old request cannot switch it back.
        change = dict(op='resolve', fork_id=fork_id, choice='keep_both', primary='original')
        with self.assertRaises(FakeHttpError):
            self.fo.post(change, origin='tool')
        self.fo.post(change, origin='desktop')
        self.fo = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
        self.fo.post(dict(op='resolve', fork_id=fork_id, choice='keep_moved'), origin='desktop')
        self.assertIsNone(self.fo.push_blocked_reason('laptop', sid=SID1))
        self.assertTrue(self.fo.push_blocked_reason('studio', sid=DST_SID))
        moved = dict(change, primary='moved', _choice_request='a' * 32)
        self.fo.post(moved, origin='desktop')
        self.assertTrue(self.fo.push_blocked_reason('laptop', sid=SID1))
        self.fo.post(dict(change, _choice_request='b' * 32), origin='desktop')
        self.fo = failover_mod.Failover(self.app, self.cfg_dir, FakeHttpError)
        self.fo.post(moved, origin='desktop')
        self.assertIsNone(self.fo.push_blocked_reason('laptop', sid=SID1))
        self.assertTrue(self.fo.push_blocked_reason('studio', sid=DST_SID))

        # Invalid primary is rejected with 400 instead of silently defaulting to moved
        with self.assertRaises(FakeHttpError) as ctx:
            self.fo.post({'op': 'resolve', 'fork_id': fork_id, 'choice': 'keep_both', 'primary': 'both'}, origin='desktop')
        self.assertEqual(ctx.exception.code, 400)
        self.assertIsNone(self.fo.push_blocked_reason('laptop', sid=SID1))
        self.assertIsNotNone(self.fo.push_blocked_reason('studio', sid=DST_SID))


if __name__ == '__main__':
    unittest.main()
