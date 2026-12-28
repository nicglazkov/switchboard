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
                'features': ['workspace_snap', 'remote_run', 'start_id'],
                'sessions': [{
                    'sid': SID1, 'folder': 'app', 'title': 'Build checkout',
                    'status': 'idle', 'active': 1000.0, 'mtime': 1000.0,
                    'last_say': 'Tests pass', 'agent': 'claude',
                }],
            },
            'studio': {
                'online': True,
                'features': ['workspace_snap', 'remote_run', 'start_id'],
                'sessions': [],
            },
        }
        self.busy_map = {}

        def call_fn(machine, req):
            self.calls.append((machine, req))
            verb = req.get('verb')
            if verb == 'ws_snapshot':
                return {
                    'ok': True, 'snap_id': 's-0123456789ab', 'manifest': {'files': {}, 'deleted': []},
                    'repo': {'root': 'abc123'}, 'head': 'abc123', 'branch': 'feat/work',
                    'bundle_b64': 'QkFTRTY0', 'patch': 'diff --git a/x b/x',
                    'untracked': [], 'file_count': 2,
                    'excluded_secrets': ['.env'],
                }
            if verb == 'summary':
                return {'ok': True, 'summary': 'Finished checkout form and tests.'}
            if verb == 'ws_apply':
                self.assertEqual(req['snap_id'], 's-0123456789ab')
                self.assertEqual(req['repo'], {'root': 'abc123'})
                self.assertIn('files', req['manifest'])
                return {'ok': True, 'folder': 'snap:' + req['snap_id'], 'snap_id': req['snap_id']}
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

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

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
        self.fo.post({'op': 'setting', 'machine': 'laptop', 'enabled': True}, origin='web')
        asked = []

        def broken(machine, req):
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
        self.fo.post({'op': 'setting', 'machine': 'laptop', 'enabled': True}, origin='web')
        self.fo.after_poll()
        self.state['laptop']['sessions'][0]['last_say'] = 'Finished another step'
        self.fo.after_poll()
        self.fo.after_poll()
        self.assertEqual(sum(r['verb'] == 'ws_snapshot' for _, r in self.calls), 2)

    def test_automatic_copy_needs_a_fresh_offline_report_for_a_linked_machine(self):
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

        # Person picks keep_both (primary=original) -> Laptop unblocked, Studio stays blocked
        res2 = self.fo.post({'op': 'resolve', 'fork_id': fork_id, 'choice': 'keep_both', 'primary': 'original'}, origin='desktop')
        self.assertEqual(res2['fork']['resolution'], 'keep_both')
        self.assertIsNone(self.fo.push_blocked_reason('laptop', sid=SID1))
        self.assertIsNotNone(self.fo.push_blocked_reason('studio', sid=DST_SID))

        # Invalid primary is rejected with 400 instead of silently defaulting to moved
        with self.assertRaises(FakeHttpError) as ctx:
            self.fo.post({'op': 'resolve', 'fork_id': fork_id, 'choice': 'keep_both', 'primary': 'both'}, origin='desktop')
        self.assertEqual(ctx.exception.code, 400)
        self.assertIsNone(self.fo.push_blocked_reason('laptop', sid=SID1))
        self.assertIsNotNone(self.fo.push_blocked_reason('studio', sid=DST_SID))


if __name__ == '__main__':
    unittest.main()
