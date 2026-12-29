"""Tests for server/limit_switch.py (#167): manual, confirmed account switch at a plan limit."""
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / 'server'))

import limit_switch as limit_switch_mod


class HttpError(Exception):
    def __init__(self, code, msg):
        super().__init__(msg)
        self.code, self.msg = code, msg


class FakeFleet:
    def __init__(self, machines, limits_by_acct):
        self._machines = machines
        self._limits = limits_by_acct

    def snapshot(self):
        return {'machines': self._machines}

    def limits(self, now, snap, account='default'):
        return self._limits.get(account, {})


class FakeApp:
    def __init__(self, now=1_790_000_000.0):
        self.now = now
        self.handover_calls = []
        self.model_calls_on_old = 0
        self.sid = 'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa'
        self.session = {
            'sid': self.sid,
            'title': 'Refactor API',
            'agent': 'claude',
            'account': 'default',
            'status': 'idle',
            'limit_hit': {'at': now - 60, 'reset': now + 7200, 'window': 'five'},
        }
        self.machines = [{
            'name': 'studio',
            'label': 'Studio',
            'online': True,
            'features': ['handover', 'accounts'],
            'sessions': [self.session],
            'accounts': [
                {'id': 'default', 'name': 'Personal', 'agent': 'claude', 'auth': 'plan', 'signed_in': True},
                {'id': 'work', 'name': 'Work', 'agent': 'claude', 'auth': 'plan', 'signed_in': True},
                {'id': 'backup', 'name': 'Backup', 'agent': 'claude', 'auth': 'plan', 'signed_in': True},
                {'id': 'silk', 'name': 'Silk', 'agent': 'claude', 'auth': 'api_key', 'metered': True,
                 'has_key': True, 'signed_in': True, 'balance': {'credits': 14.5}},
                {'id': 'codex-1', 'name': 'Codex', 'agent': 'codex', 'auth': 'plan', 'signed_in': True},
                {'id': 'out', 'name': 'SignedOut', 'agent': 'claude', 'auth': 'plan', 'signed_in': False},
            ],
        }]
        self.fleet = FakeFleet(self.machines, {
            'default': {'five_hour': 100.0, 'five_hour_reset': now + 7200, 'seven_day': 85.0, 'seven_day_reset': now + 86400},
            'work': {'five_hour': 18.0, 'five_hour_reset': now + 10800, 'seven_day': 32.0, 'seven_day_reset': now + 200000},
            'backup': {'five_hour': 100.0, 'five_hour_reset': now + 3600, 'seven_day': 40.0, 'seven_day_reset': now + 200000},
            'codex-1': {'five_hour': 10.0, 'five_hour_reset': now + 9000, 'seven_day': 22.0, 'seven_day_reset': now + 300000},
        })

    def clock(self):
        return self.now

    def prefs(self):
        return {}

    def _label(self, name):
        return 'Studio' if name == 'studio' else name

    def _machine(self, body):
        m = body.get('machine') if isinstance(body, dict) else body
        if m != 'studio':
            raise HttpError(404, 'unknown machine')
        return m

    def _session(self, name, sid, look=False):
        if name == 'studio' and sid == self.sid:
            return self.machines[0], self.session
        raise HttpError(404, 'no such chat')

    def _by_person(self, origin):
        if origin != 'desktop':
            raise HttpError(403, 'Only a person can switch accounts.')

    def handover(self, req, origin, peer):
        self.handover_calls.append(dict(req))
        if req.get('preview'):
            return {
                'ok': True,
                'note': 'Summary of local transcript.',
                'messages': 42,
                'tokens_guess': 12500,
                'carries': ['The full chat transcript as a file to read', 'Git status and branch'],
                'lost': ['2 pictures from the chat', "Claude Code's settings for this chat"],
            }
        return {'ok': True, 'job': 'j-handover-1', 'machine': req['machine']}


class LimitSwitchTest(unittest.TestCase):
    def setUp(self):
        self.app = FakeApp()
        self.ls = limit_switch_mod.LimitSwitch(self.app, HttpError)

    def test_options_lists_other_accounts_with_limits_resets_and_cost(self):
        res = self.ls.options('studio', self.app.sid)
        self.assertTrue(res['can_switch'])
        self.assertTrue(res['at_limit'])
        ids = [c['id'] for c in res['candidates']]
        # Exhausted current account is excluded
        self.assertNotIn('default', ids)
        # Available same-provider accounts come before other providers and unavailable ones
        self.assertEqual(ids[0], 'work')
        work = res['candidates'][0]
        self.assertTrue(work['available'])
        self.assertEqual(work['five_pct'], 18.0)
        self.assertEqual(work['week_pct'], 32.0)
        self.assertIsNotNone(work['five_reset'])
        self.assertNotIn('full transcript', work['cost_note'])

        by_id = {c['id']: c for c in res['candidates']}
        # Metered account exposes credit balance
        self.assertTrue(by_id['silk']['available'])
        self.assertEqual(by_id['silk']['credits'], 14.5)
        self.assertIn('API credits', by_id['silk']['cost_note'])
        # Account also at limit is shown with clear reason, marked unavailable
        self.assertFalse(by_id['backup']['available'])
        self.assertTrue(by_id['backup']['at_limit'])
        self.assertIn('limit', by_id['backup']['why'])
        # Signed-out account is shown with reason
        self.assertFalse(by_id['out']['available'])
        self.assertIn('Signed out', by_id['out']['why'])

    def test_matching_ids_on_other_computers_do_not_exhaust_local_codex_or_claude(self):
        self.app.fleet.limits = limit_switch_mod.fleet_mod.Fleet().limits
        local = self.app.machines[0]['accounts']
        for a in local:
            a['limits'] = {'five_hour': 8, 'five_hour_reset': self.app.now + 600}
        self.app.machines.append({'name': 'other', 'accounts': [
            {'agent': 'codex', 'id': aid, 'limits': {'five_hour': 100, 'five_hour_reset': self.app.now + 600}}
            for aid in ('codex-1', 'work')]})
        candidates = {c['id']: c for c in self.ls.options('studio', self.app.sid)['candidates']}
        for aid in ('codex-1', 'work'):
            self.assertEqual(candidates[aid]['five_pct'], 8)
            self.assertTrue(candidates[aid]['available'])

    def test_manual_choice_keeps_its_account_and_reset_times_through_confirmation(self):
        def work():
            return next(c for c in self.ls.options('studio', self.app.sid)['candidates'] if c['id'] == 'work')

        selected = work()
        self.assertEqual((selected['five_reset'], selected['week_reset']),
                         (self.app.now + 10800, self.app.now + 200000))
        self.assertIn('plan', selected['cost_note'])
        choice = dict(machine='studio', sid=self.app.sid, agent=selected['agent'], account=selected['id'])
        self.ls.post(dict(choice, op='preview'), origin='desktop')
        self.assertEqual([c.get('preview') for c in self.app.handover_calls], [True])
        self.ls.post(dict(choice, op='confirm', confirmed=True), origin='desktop')
        self.assertEqual([c['account'] for c in self.app.handover_calls], ['work', 'work'])
        self.assertEqual(self.app.model_calls_on_old, 0)
        again = work()
        for field in ('five_reset', 'week_reset', 'cost_note'):
            self.assertEqual(again[field], selected[field])

    def test_preview_returns_carries_lost_and_cost_without_starting(self):
        res = self.ls.post({
            'op': 'preview',
            'machine': 'studio',
            'sid': self.app.sid,
            'agent': 'claude',
            'account': 'work',
        })
        self.assertTrue(res['ok'])
        self.assertEqual(res['messages'], 42)
        self.assertEqual(res['tokens_guess'], 12500)
        self.assertTrue(res['carries'])
        self.assertTrue(res['lost'])
        self.assertEqual(len(self.app.handover_calls), 1)
        self.assertTrue(self.app.handover_calls[0]['preview'])
        self.assertEqual(self.app.model_calls_on_old, 0)

    def test_confirm_requires_explicit_confirmation_and_never_auto_switches(self):
        with self.assertRaises(HttpError) as ctx:
            self.ls.post({'op': 'confirm', 'machine': 'studio', 'sid': self.app.sid, 'agent': 'claude', 'account': 'work'})
        self.assertEqual(ctx.exception.code, 400)
        self.assertEqual(self.app.handover_calls, [])

        with self.assertRaises(HttpError) as ctx:
            self.ls.post({'op': 'confirm', 'confirmed': False, 'machine': 'studio', 'sid': self.app.sid, 'agent': 'claude', 'account': 'work'})
        self.assertEqual(ctx.exception.code, 400)

        with self.assertRaises(HttpError) as ctx:
            self.ls.post({'op': 'confirm', 'confirmed': True, 'auto': True, 'machine': 'studio', 'sid': self.app.sid, 'agent': 'claude', 'account': 'work'})
        self.assertEqual(ctx.exception.code, 400)
        self.assertEqual(self.app.handover_calls, [])

    def test_no_login_method_on_this_computer(self):
        self.app.machines[0]['accounts'][1].update(method='none')
        with self.assertRaises(HttpError):
            self.ls.post(dict(op='confirm', confirmed=True, machine='studio', sid=self.app.sid,
                              agent='claude', account='work'), origin='desktop')
        self.assertFalse(self.app.handover_calls)

    def test_confirm_rechecks_permission_and_availability(self):
        body = {'op': 'confirm', 'confirmed': True, 'machine': 'studio', 'sid': self.app.sid,
                'agent': 'claude', 'account': 'work'}
        with self.assertRaises(HttpError) as ctx:
            self.ls.post(body, origin='mcp')
        self.assertEqual(ctx.exception.code, 403)
        with self.assertRaises(HttpError) as ctx:
            self.ls.post(dict(body, account='out'), origin='desktop')
        self.assertEqual(ctx.exception.code, 409)
        self.assertFalse(self.app.handover_calls)

    def test_confirm_works_when_old_account_is_at_limit_and_rejects_same_account(self):
        with self.assertRaises(HttpError) as ctx:
            self.ls.post({'op': 'confirm', 'confirmed': True, 'machine': 'studio', 'sid': self.app.sid, 'agent': 'claude', 'account': 'default'})
        self.assertEqual(ctx.exception.code, 400)

        res = self.ls.post({
            'op': 'confirm',
            'confirmed': True,
            'machine': 'studio',
            'sid': self.app.sid,
            'agent': 'claude',
            'account': 'work',
        }, origin='desktop')
        self.assertTrue(res['ok'])
        self.assertEqual(res['job'], 'j-handover-1')
        self.assertEqual(len(self.app.handover_calls), 1)
        call = self.app.handover_calls[0]
        self.assertEqual(call['account'], 'work')
        self.assertEqual(call['agent'], 'claude')
        self.assertNotIn('preview', call)
        self.assertEqual(self.app.model_calls_on_old, 0)

        # Summary/whole transfer mode (#966) is forwarded on confirm
        res2 = self.ls.post({
            'op': 'confirm',
            'confirmed': True,
            'machine': 'studio',
            'sid': self.app.sid,
            'agent': 'claude',
            'account': 'work',
            'mode': 'whole',
        }, origin='desktop')
        self.assertTrue(res2['ok'])
        self.assertEqual(self.app.handover_calls[-1]['mode'], 'whole')


if __name__ == '__main__':
    unittest.main()
