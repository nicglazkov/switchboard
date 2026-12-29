"""Tests for durable model/effort switches, one-message switches, and restart recovery (#176)."""
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
import modelswitch as ms_mod  # noqa: E402

SID1 = '11111111-2222-3333-4444-555555555555'
SID2 = '22222222-3333-4444-5555-666666666666'


class FakeHttpError(Exception):
    def __init__(self, code, msg):
        super().__init__(msg)
        self.code = code
        self.msg = msg


class FakeApp:
    def __init__(self, state):
        self.fleet = SimpleNamespace(state=state, machines={k: {'name': k} for k in state})
        self.jobs = {}
        self.other_calls = []
        self._now = 1_700_000_000.0
        self.bumped = 0

    def clock(self):
        return self._now

    def bump(self):
        self.bumped += 1

    def _machine(self, m):
        if isinstance(m, str) and m in self.fleet.machines:
            return m
        raise FakeHttpError(404, 'unknown computer')

    def _by_person(self, origin):
        if origin not in ('web', 'app', 'desktop', 'phone', 'person'):
            raise FakeHttpError(403, 'Only a person in Switchboard can do that.')

    def _other_model(self, name, sid, agent, model, effort, say, when, by, track=True):
        self.other_calls.append((name, sid, agent, model, effort, when))
        jid = f'j-{len(self.other_calls):04d}'
        self.jobs[jid] = {'state': 'running'}
        return {'ok': True, 'job': jid}


class ModelSwitch176Tests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-ms176-test-')).resolve()
        self.cfg_dir = self.tmp / 'cfg'
        self.cfg_dir.mkdir(parents=True)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_initial_switch_that_finished_before_registration_follows_new_chat(self):
        app = FakeApp({'m': {}})
        ms = ms_mod.ModelSwitches(app, self.cfg_dir, FakeHttpError)
        app.jobs['fast'] = dict(state='done', machine='m', sid=SID2, plan=dict(req=dict(sid=SID1)))
        ms.begin('m', SID1, 'claude', 'one', '', 'two', '', once=True, job='fast')
        self.assertEqual(ms.items[ms._key('m', SID2)]['state'], 'waiting_reply')
        self.assertNotIn(ms._key('m', SID1), ms.items)

    def test_one_message_switch_follows_new_sid_and_restores_after_reply(self):
        state = {
            'studio': {
                'online': True,
                'sessions': [
                    {'sid': SID1, 'agent': 'claude', 'model': 'sonnet', 'status': 'idle', 'active': 100.0, 'flags': {'effort': 'medium'}},
                ],
            }
        }
        app = FakeApp(state)
        ms = ms_mod.ModelSwitches(app, self.cfg_dir, FakeHttpError)
        app.jobs['j-start'] = {'state': 'running'}

        ms.begin('studio', SID1, 'claude', 'sonnet', 'medium', 'opus', 'high', once=True, job='j-start')
        # Relaunch finishes and gives Claude chat a new session id (SID2)
        state['studio']['sessions'] = [
            {'sid': SID2, 'agent': 'claude', 'model': 'opus', 'status': 'busy', 'active': 110.0, 'flags': {'effort': 'high'}},
        ]
        ms.job_done({'state': 'done', 'machine': 'studio', 'sid': SID2, 'plan': {'req': {'sid': SID1}}}, jid='j-start')

        # While busy, does NOT restore yet
        ms.after_poll()
        self.assertEqual(app.other_calls, [])
        snap = {'machines': [{'name': 'studio', 'sessions': [dict(state['studio']['sessions'][0])]}]}
        ms.decorate(snap)
        self.assertEqual(snap['machines'][0]['sessions'][0]['model_switch']['state'], 'waiting_reply')

        # Reply completes (status=idle, active advanced) -> automatically restores sonnet (medium)!
        state['studio']['sessions'][0]['status'] = 'idle'
        state['studio']['sessions'][0]['active'] = 150.0
        ms.after_poll()
        self.assertEqual(app.other_calls, [('studio', SID2, 'claude', 'sonnet', 'medium', 'idle')])

        # Restore job completes -> switch entry cleared!
        ms.job_done({'state': 'done', 'machine': 'studio', 'sid': SID2, 'plan': {'req': {'sid': SID2}}}, jid='j-0001')
        snap2 = {'machines': [{'name': 'studio', 'sessions': [dict(state['studio']['sessions'][0])]}]}
        ms.decorate(snap2)
        self.assertNotIn('model_switch', snap2['machines'][0]['sessions'][0])

    def test_switch_cut_off_by_server_restart_is_shown_and_recoverable(self):
        state = {
            'studio': {
                'online': True,
                'sessions': [
                    {'sid': SID1, 'agent': 'codex', 'model': 'gpt-5.2', 'status': 'idle', 'active': 100.0, 'flags': {'effort': 'medium'}},
                ],
            }
        }
        app1 = FakeApp(state)
        ms1 = ms_mod.ModelSwitches(app1, self.cfg_dir, FakeHttpError)
        app1.jobs['j-lost'] = {'state': 'running'}
        ms1.begin('studio', SID1, 'codex', 'gpt-5.2', 'medium', 'gpt-5.3', 'high', once=False, job='j-lost')

        # Simulate server restart: new App (empty jobs) + new ModelSwitches reading model_switches.json
        app2 = FakeApp(state)
        ms2 = ms_mod.ModelSwitches(app2, self.cfg_dir, FakeHttpError)
        ms2.after_poll()

        snap = {'machines': [{'name': 'studio', 'sessions': [dict(state['studio']['sessions'][0])]}]}
        ms2.decorate(snap)
        info = snap['machines'][0]['sessions'][0].get('model_switch')
        self.assertIsNotNone(info)
        self.assertEqual(info['state'], 'interrupted')
        self.assertIn('interrupted', info['note'].lower())
        self.assertIn('gpt-5.3', info['note'])

        # Non-person cannot finish or dismiss
        with self.assertRaises(FakeHttpError) as ctx:
            ms2.post({'op': 'finish', 'machine': 'studio', 'sid': SID1}, origin='mcp')
        self.assertEqual(ctx.exception.code, 403)

        for op in ('finish', 'dismiss'):
            with self.assertRaises(FakeHttpError) as changed:
                ms2.post(dict(op=op, machine='studio', sid=SID1, revision='older'), origin='desktop')
            self.assertEqual(changed.exception.code, 409)
        self.assertFalse(app2.other_calls)

        original = app2._other_model
        def waiting(*args, **kwargs):
            raise FakeHttpError(409, 'Answer the question first.')
        app2._other_model = waiting
        before = app2.bumped
        with self.assertRaises(FakeHttpError):
            ms2.post(dict(op='finish', machine='studio', sid=SID1, revision=info['revision']), origin='desktop')
        app2._other_model = original
        self.assertGreater(app2.bumped, before)
        previous = info['revision']
        ms2.decorate(snap)
        info = snap['machines'][0]['sessions'][0]['model_switch']
        self.assertNotEqual(info['revision'], previous)

        # Person clicks Finish switch -> submits switch to gpt-5.3 (high)
        r = ms2.post({'op': 'finish', 'machine': 'studio', 'sid': SID1, 'revision': info['revision']}, origin='desktop')
        self.assertTrue(r['ok'])
        self.assertEqual(app2.other_calls, [('studio', SID1, 'codex', 'gpt-5.3', 'high', 'idle')])

        with self.assertRaises(FakeHttpError) as busy:
            ms2.post({'op': 'finish', 'machine': 'studio', 'sid': SID1}, origin='desktop')
        self.assertEqual(busy.exception.code, 409)

        with self.assertRaises(FakeHttpError) as changed:
            ms2.post(dict(op='dismiss', machine='studio', sid=SID1, revision=info['revision']), origin='desktop')
        self.assertEqual(changed.exception.code, 409)
        # Legacy clients omit the revision.
        ms2.post({'op': 'dismiss', 'machine': 'studio', 'sid': SID1}, origin='desktop')
        snap2 = {'machines': [{'name': 'studio', 'sessions': [dict(state['studio']['sessions'][0])]}]}
        ms2.decorate(snap2)
        self.assertNotIn('model_switch', snap2['machines'][0]['sessions'][0])

    def test_switch_already_completed_before_restart_clears_automatically(self):
        state = {
            'studio': {
                'online': True,
                'sessions': [
                    {'sid': SID1, 'agent': 'codex', 'model': 'gpt-5.2', 'status': 'idle', 'active': 100.0},
                ],
            }
        }
        app1 = FakeApp(state)
        ms1 = ms_mod.ModelSwitches(app1, self.cfg_dir, FakeHttpError)
        ms1.begin('studio', SID1, 'codex', 'gpt-5.2', None, 'gpt-5.3', None, once=False, job='j-gone')

        # Before restart finished, Codex actually moved to gpt-5.3
        state['studio']['sessions'][0]['model'] = 'gpt-5.3'
        app2 = FakeApp(state)
        ms2 = ms_mod.ModelSwitches(app2, self.cfg_dir, FakeHttpError)
        ms2.after_poll()

        snap = {'machines': [{'name': 'studio', 'sessions': [dict(state['studio']['sessions'][0])]}]}
        ms2.decorate(snap)
        self.assertNotIn('model_switch', snap['machines'][0]['sessions'][0])

    def test_the_way_back_keeps_the_first_model_although_the_restart_is_written_down_too(self):
        row = {'sid': SID1, 'agent': 'claude', 'status': 'idle', 'model': 'haiku', 'active': 100}
        app = FakeApp({'desk': {'online': True, 'sessions': [row]}})
        sw = ms_mod.ModelSwitches(app, self.cfg_dir, FakeHttpError)
        plain = app._other_model

        def like_the_server(name, sid, agent, model, effort, say, when, by, track=True):
            r = plain(name, sid, agent, model, effort, say, when, by)
            self.assertFalse(track)
            if track:
                sw.begin(name, sid, agent, row['model'], '', model, effort, job=r['job'])
            return r
        app._other_model = like_the_server
        sw.begin('desk', SID1, 'claude', 'opus', '', 'haiku', '', once=True, job='j-first')
        sw.job_done({'machine': 'desk', 'state': 'done', 'sid': SID1, 'plan': {'req': {'sid': SID1}}}, jid='j-first')
        row['active'] = 200
        sw.after_poll()
        e = sw.items[f'desk:{SID1}']
        self.assertEqual((e['state'], e['from_model'], e['once'], e['note']), ('restoring', 'opus', True, 'Returning to opus.'))
        sw.job_done({'machine': 'desk', 'state': 'error', 'error': 'No answer.', 'plan': {'req': {'sid': SID1}}}, jid=e['job'])
        self.assertEqual(sw.items[f'desk:{SID1}']['note'], 'Returning to opus did not finish: No answer.')
        sw.post({'op': 'finish', 'machine': 'desk', 'sid': SID1}, origin='desktop')
        self.assertEqual(app.other_calls[-1][3], 'opus')
        self.assertEqual(sw.items[f'desk:{SID1}']['from_model'], 'opus')

    def test_same_model_rejects_prefix_substrings_and_matches_claude_aliases(self):
        self.assertFalse(ms_mod._same_model('gpt-5', 'gpt-5-mini'))
        self.assertFalse(ms_mod._same_model('gpt-5.2', 'gpt-5.2-codex'))
        self.assertFalse(ms_mod._same_model('o3', 'o3-mini'))
        self.assertFalse(ms_mod._same_model('claude-opus-4-6', 'claude-opus-4-5'))
        self.assertTrue(ms_mod._same_model('opus', 'claude-opus-4-6'))
        self.assertTrue(ms_mod._same_model('claude-sonnet-4-6', 'sonnet'))
        self.assertFalse(ms_mod._same_model('opus[1m]', 'claude-opus-4-6'))
        self.assertTrue(ms_mod._same_model('opus[1m]', 'claude-opus-4-6[1m]'))

    def test_finish_after_failed_trigger_restore_returns_to_from_model(self):
        row = {'sid': SID1, 'agent': 'codex', 'status': 'idle', 'model': 'gpt-5-mini', 'active': 200.0}
        app = FakeApp({'studio': {'online': True, 'sessions': [row]}})
        sw = ms_mod.ModelSwitches(app, self.cfg_dir, FakeHttpError)
        sw.begin('studio', SID1, 'codex', 'gpt-5', 'medium', 'gpt-5-mini', 'low', once=True, job='j-start')
        sw.job_done({'machine': 'studio', 'state': 'done', 'sid': SID1, 'plan': {'req': {'sid': SID1}}}, jid='j-start')

        # Simulate _trigger_restore failing (returns None)
        real_other = app._other_model
        app._other_model = lambda *a, **kw: (_ for _ in ()).throw(RuntimeError('offline'))
        row['active'] = 250.0
        sw.after_poll()
        self.assertEqual(sw.items[f'studio:{SID1}']['state'], 'interrupted')
        self.assertTrue(sw.items[f'studio:{SID1}']['returning'])

        # Person clicks Finish switch -> must return to gpt-5 (medium), NOT switch back to gpt-5-mini!
        app._other_model = real_other
        sw.post({'op': 'finish', 'machine': 'studio', 'sid': SID1}, origin='desktop')
        self.assertEqual(app.other_calls[-1], ('studio', SID1, 'codex', 'gpt-5', 'medium', 'idle'))

    def test_effort_only_switch_checks_effort_on_restart_and_restore(self):
        row = {'sid': SID1, 'agent': 'codex', 'status': 'idle', 'model': 'gpt-5.3', 'active': 100.0, 'flags': {'effort': 'medium'}}
        app1 = FakeApp({'studio': {'online': True, 'sessions': [row]}})
        sw1 = ms_mod.ModelSwitches(app1, self.cfg_dir, FakeHttpError)
        sw1.begin('studio', SID1, 'codex', 'gpt-5.3', 'medium', 'gpt-5.3', 'high', once=True, job='j-lost')

        # Restart while effort is still medium -> must be interrupted, NOT treated as target_hit!
        app2 = FakeApp({'studio': {'online': True, 'sessions': [row]}})
        sw2 = ms_mod.ModelSwitches(app2, self.cfg_dir, FakeHttpError)
        sw2.after_poll()
        self.assertEqual(sw2.items[f'studio:{SID1}']['state'], 'interrupted')

        # Restoring back to medium must NOT clear while still on high!
        sw2.items[f'studio:{SID1}']['state'] = 'restoring'
        sw2.items[f'studio:{SID1}']['returning'] = True
        sw2.items[f'studio:{SID1}']['job'] = 'j-gone'
        sw2.items[f'studio:{SID1}']['retried'] = True
        row['flags']['effort'] = 'high'
        sw2.after_poll()
        self.assertEqual(sw2.items[f'studio:{SID1}']['state'], 'interrupted')

        # Once effort actually returns to medium, restart recovery clears it!
        sw2.items[f'studio:{SID1}']['state'] = 'restoring'
        row['flags']['effort'] = 'medium'
        sw2.after_poll()
        self.assertNotIn(f'studio:{SID1}', sw2.items)

    def test_unrelated_job_does_not_corrupt_waiting_reply_or_interrupted_entry(self):
        row = {'sid': SID1, 'agent': 'claude', 'status': 'busy', 'model': 'opus', 'active': 100.0}
        app = FakeApp({'studio': {'online': True, 'sessions': [row]}})
        sw = ms_mod.ModelSwitches(app, self.cfg_dir, FakeHttpError)
        sw.begin('studio', SID1, 'claude', 'sonnet', '', 'opus', '', once=True, job='j-switch')
        sw.job_done({'machine': 'studio', 'state': 'done', 'sid': SID1, 'plan': {'req': {'sid': SID1}}}, jid='j-switch')
        self.assertEqual(sw.items[f'studio:{SID1}']['state'], 'waiting_reply')

        # Unrelated job fails on the same session -> must NOT turn waiting_reply into interrupted!
        sw.job_done({'machine': 'studio', 'state': 'error', 'error': 'unrelated', 'plan': {'req': {'sid': SID1}}}, jid='j-other')
        self.assertEqual(sw.items[f'studio:{SID1}']['state'], 'waiting_reply')

    def test_restart_never_relaunches_a_chat_to_return_to_an_old_model(self):
        row = {'sid': SID1, 'agent': 'codex', 'status': 'idle', 'model': 'gpt-5.3', 'active': 100.0}
        app = FakeApp({'studio': {'online': True, 'sessions': [row]}})
        key = f'studio:{SID1}'
        for state, status in [('waiting_reply', 'stopped'), ('waiting_reply', 'idle'), ('restoring', 'idle')]:
            with self.subTest(state=state, status=status):
                sw = ms_mod.ModelSwitches(app, self.cfg_dir, FakeHttpError)
                sw.begin('studio', SID1, 'codex', 'gpt-5.2', '', 'gpt-5.3', '', once=True, job='gone', had_message=True)
                sw.items[key]['state'] = state
                sw._save()
                row['status'] = status
                reopened = ms_mod.ModelSwitches(app, self.cfg_dir, FakeHttpError)
                reopened.after_poll()
                reopened.after_poll()
                self.assertEqual(app.other_calls, [])
                self.assertEqual(reopened.items[key]['state'], 'interrupted')
                self.assertTrue(reopened.items[key]['returning'])

    def test_fast_one_message_switch_with_message_restores_even_without_active_bump(self):
        row = {'sid': SID1, 'agent': 'codex', 'status': 'idle', 'model': 'gpt-5.3', 'active': 100.0}
        app = FakeApp({'studio': {'online': True, 'sessions': [row]}})
        sw = ms_mod.ModelSwitches(app, self.cfg_dir, FakeHttpError)
        sw.begin('studio', SID1, 'codex', 'gpt-5.2', '', 'gpt-5.3', '', once=True, job='j-msg', had_message=True)
        # Reply finishes in the exact same timestamp second before job_done runs!
        sw.job_done({'machine': 'studio', 'state': 'done', 'sid': SID1, 'plan': {'req': {'sid': SID1, 'message': True}}}, jid='j-msg')
        sw.after_poll()
        self.assertEqual(app.other_calls, [('studio', SID1, 'codex', 'gpt-5.2', None, 'idle')])


if __name__ == '__main__':
    unittest.main()
