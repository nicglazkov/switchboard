"""Scheduled chats (server/schedules.py, #165): once, daily, weekly, custom, DST, missed, no-overlap, budget, history."""
from datetime import datetime, timezone
import json
from pathlib import Path
import sys
from tempfile import mkdtemp
import time
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
if not all((ROOT / path).is_file() for path in ('server/server.py', 'server/fleet.py', 'server/schedules.py',
                                               'tests/test_dispatch.py', 'tests/test_server.py')):
    raise unittest.SkipTest('Schedule sources or fixtures are missing')
sys.path.insert(0, str(ROOT / 'server'))
import fleet  # noqa: E402
import schedules as sch_mod  # noqa: E402
import server  # noqa: E402
from tests.test_dispatch import Box  # noqa: E402
from tests.test_server import MACH  # noqa: E402

LA = sch_mod._get_zone('America/Los_Angeles')


def ts(y, mo, d, h, mi, tz=LA, fold=0):
    return datetime(y, mo, d, h, mi, tzinfo=tz, fold=fold).timestamp()


class MissingZoneTest(unittest.TestCase):
    def test_without_zone_data_uses_local_for_default_only(self):
        from unittest.mock import patch
        with patch.object(sch_mod, '_get_zone', return_value=None):
            rule = sch_mod.parse_rule({'kind': 'daily', 'time': '08:00'}, 'UTC', 0, ValueError)
            self.assertEqual(rule['tz'], 'local')
            self.assertEqual(datetime.fromtimestamp(sch_mod.next_run(rule, 1700000000)).hour, 8)
            with self.assertRaisesRegex(ValueError, 'Time zone data'):
                sch_mod.parse_rule(dict(rule, tz='Europe/London'), 'UTC', 0, ValueError)


@unittest.skipUnless(LA, 'Needs named time zones')
class TimeMathTest(unittest.TestCase):
    def test_daily_crosses_spring_forward_at_same_wall_time(self):
        # 2026-03-08 is US spring-forward in America/Los_Angeles (02:00 -> 03:00).
        rule = {'kind': 'daily', 'time': '09:00', 'tz': 'America/Los_Angeles'}
        sat = ts(2026, 3, 7, 9, 0)
        sun = sch_mod.next_run(rule, sat)
        loc = datetime.fromtimestamp(sun, LA)
        self.assertEqual((loc.year, loc.month, loc.day, loc.hour, loc.minute), (2026, 3, 8, 9, 0))
        self.assertEqual(sun - sat, 23 * 3600)

        client = sch_mod.parse_rule(rule, 'UTC', sat, ValueError)
        self.assertEqual(sch_mod.next_run(client, sat), sun)

    def test_spring_forward_nonexistent_wall_time_runs_at_first_valid_minute(self):
        rule = {'kind': 'daily', 'time': '02:30', 'tz': 'America/Los_Angeles'}
        sat = ts(2026, 3, 7, 2, 30)
        sun = sch_mod.next_run(rule, sat)
        loc = datetime.fromtimestamp(sun, LA)
        self.assertEqual((loc.year, loc.month, loc.day, loc.hour, loc.minute), (2026, 3, 8, 3, 0))

    def test_fall_back_ambiguous_hour_runs_once_not_twice(self):
        # 2026-11-01 is US fall-back in America/Los_Angeles (01:00..01:59 occurs twice).
        rule = {'kind': 'daily', 'time': '01:30', 'tz': 'America/Los_Angeles'}
        before = ts(2026, 11, 1, 0, 30)
        first = sch_mod.next_run(rule, before)
        self.assertEqual(first, ts(2026, 11, 1, 1, 30, fold=0))
        # Advancing from the first 01:30 must go to Monday, never the second 01:30.
        nxt = sch_mod.next_run(rule, first)
        loc = datetime.fromtimestamp(nxt, LA)
        self.assertEqual((loc.year, loc.month, loc.day, loc.hour, loc.minute), (2026, 11, 2, 1, 30))

    def test_daily_crosses_fall_back_25_hours(self):
        rule = {'kind': 'daily', 'time': '09:00', 'tz': 'America/Los_Angeles'}
        sat = ts(2026, 10, 31, 9, 0)
        sun = sch_mod.next_run(rule, sat)
        self.assertEqual(sun - sat, 25 * 3600)

    def test_future_anchor_and_epoch_anchor(self):
        rule = {'kind': 'custom', 'every': {'unit': 'days', 'count': 2}, 'anchor': '2026-06-11',
                'time': '09:00', 'tz': 'America/Los_Angeles'}
        self.assertEqual(sch_mod.next_run(rule, ts(2026, 6, 1, 8, 0)), ts(2026, 6, 11, 9, 0))
        rule.update(every={'unit': 'hours', 'count': 1}, anchor_ts=0)
        self.assertEqual(sch_mod.next_run(rule, 120), 3600)
        rule['anchor_ts'] = None
        self.assertEqual(sch_mod.next_run(rule, 120), 3720)

    def test_leap_day_across_century(self):
        rule = {'kind': 'custom', 'cron': '0 9 29 2 *', 'tz': 'America/Los_Angeles'}
        self.assertEqual(sch_mod.next_run(rule, ts(2096, 2, 29, 9, 0)), ts(2104, 2, 29, 9, 0))

    def test_extreme_date_is_a_bad_request(self):
        with self.assertRaisesRegex(ValueError, 'within a year'):
            sch_mod.parse_rule({'kind': 'once', 'date': '9999-12-31', 'time': '23:59'},
                               'America/Los_Angeles', ts(2026, 1, 1, 0, 0), ValueError)

    def test_custom_anchor_outside_utc_range(self):
        rule = {'kind': 'custom', 'every': {'unit': 'days', 'count': 2}, 'anchor': '9999-12-31',
                'time': '23:59', 'tz': 'America/Los_Angeles'}
        now = ts(2026, 1, 1, 0, 0)
        with self.assertRaises(ValueError):
            sch_mod.parse_rule(rule, rule['tz'], now, ValueError)
        self.assertIsNone(sch_mod.next_run(rule, now))

    def test_weekly_and_custom_rules(self):
        # 2026-06-01 is Monday.
        mon_8 = ts(2026, 6, 1, 8, 0)
        w = {'kind': 'weekly', 'days': [0, 2, 4], 'time': '09:00', 'tz': 'America/Los_Angeles'}
        r1 = sch_mod.next_run(w, mon_8)
        self.assertEqual(datetime.fromtimestamp(r1, LA).weekday(), 0)
        r2 = sch_mod.next_run(w, r1)
        self.assertEqual(datetime.fromtimestamp(r2, LA).weekday(), 2)

        ev = {'kind': 'custom', 'every': {'unit': 'hours', 'count': 6}, 'anchor_ts': mon_8, 'tz': 'America/Los_Angeles'}
        self.assertEqual(sch_mod.next_run(ev, mon_8), mon_8 + 6 * 3600)

        cr = {'kind': 'custom', 'cron': '30 14 * * 1-5', 'tz': 'America/Los_Angeles'}
        rc = sch_mod.next_run(cr, ts(2026, 6, 5, 15, 0))  # Friday 15:00 -> Monday 14:30
        loc = datetime.fromtimestamp(rc, LA)
        self.assertEqual((loc.weekday(), loc.hour, loc.minute), (0, 14, 30))


@unittest.skipUnless(LA, 'Needs named time zones')
class SchedulesServerTest(unittest.TestCase):
    def setUp(self):
        self.now = [ts(2026, 6, 1, 8, 0)]  # Monday 08:00 LA
        self.f = Box()
        self.state, self.cfg = Path(mkdtemp()), Path(mkdtemp())
        (self.cfg / 'caps.json').write_text(json.dumps({'desk': True, 'tower': True}))
        self.app = self.boot()

    def boot(self):
        app = server.App(fleet.Fleet(MACH, self.f), state_dir=self.state, web_dir=self.state, sleep=lambda s: None,
                         poll_every=0, retry_waits=(0, 0), cfg_dir=self.cfg, clock=lambda: self.now[0])
        app._refresh_soon = lambda *a, **k: None
        app.feat.dispatch._poll_soon = lambda name: None
        app.carry_on()
        app.fleet.poll()
        return app

    def wait_started(self, sch_id, count=1):
        for _ in range(300):
            sc = next(s for s in self.app.get('/api/schedules')['schedules'] if s['id'] == sch_id)
            if sum(1 for h in sc['history'] if h['state'] == 'started') >= count:
                return sc
            time.sleep(0.01)
        self.fail('scheduled run did not reach started')

    def create(self, **kw):
        body = {'op': 'create', 'machine': 'desk', 'folder': 'work', 'prompt': 'Check build health.',
                'rule': {'kind': 'daily', 'time': '09:00', 'tz': 'America/Los_Angeles'}, 'missed': 'skip'}
        body.update(kw)
        return self.app.post('/api/schedules', body)['schedule']

    def test_once_runs_at_time_and_disables_itself(self):
        sc = self.create(rule={'kind': 'once', 'date': '2026-06-01', 'time': '09:00', 'tz': 'America/Los_Angeles'})
        self.assertTrue(sc['enabled'])
        self.assertIn('schedules', self.app.sessions())
        self.now[0] = ts(2026, 6, 1, 9, 0)
        self.app.feat.later.tick()
        sc = self.wait_started(sc['id'])
        self.assertFalse(sc['enabled'])
        self.assertIsNone(sc['next_at'])
        self.assertTrue(sc['history'][0].get('sid'))

    def test_missed_skip_vs_run_late(self):
        s_skip = self.create(name='Skipper', missed='skip')
        s_run = self.create(name='Runner', missed='run')
        # Jump 3 days ahead (missed 3 slots: Jun 1, Jun 2, Jun 3 at 09:00).
        self.now[0] = ts(2026, 6, 3, 12, 0)
        self.app.feat.later.tick()
        # Runner fires ONE late run (not 3), Skipper records skipped and advances to Jun 4 09:00.
        r = self.wait_started(s_run['id'])
        self.assertTrue(r['history'][0].get('late'))
        self.assertEqual(len(r['history']), 1)
        sk = next(s for s in self.app.get('/api/schedules')['schedules'] if s['id'] == s_skip['id'])
        self.assertEqual(sk['history'][0]['state'], 'skipped')
        self.assertEqual(datetime.fromtimestamp(sk['next_at'], LA).day, 4)

    def test_missing_schedule_callback_uses_confirmed_start(self):
        later = self.app.feat.later
        sc = dict(id='schedule', active_later='q')
        later.items.append(dict(id='q', state='started', schedule={'id': 'schedule'}, machine='desk', sid='chat'))
        st = self.app.fleet.state['desk']
        st.update(online=True, agents_ok=False, slow=False, error=None, sessions=[dict(sid='chat', status='idle')])
        self.assertTrue(later.schedules._is_running(sc))
        st.update(agents_ok=True)
        self.assertFalse(later.schedules._is_running(sc))
        for signals in (dict(turn_open=True), dict(state='blocked'), dict(asks=['question']), dict(status='busy')):
            st['sessions'][0] = dict({'sid': 'chat', 'status': 'idle'}, **signals)
            self.assertTrue(later.schedules._is_running(sc))

    def test_unconfirmed_launch_keeps_its_place(self):
        sc = self.create(rule={'kind': 'daily', 'time': '09:00', 'tz': 'America/Los_Angeles'})
        schedules = self.app.feat.later.schedules
        saved = next(s for s in schedules.items if s['id'] == sc['id'])
        for state in ('unclear', 'started'):
            saved['active_later'] = 'missing'
            schedules.on_later_done({'id': 'missing', 'state': state, 'schedule': {'id': sc['id']}})
            self.assertTrue(schedules._is_running(saved))
            self.assertIn('Starts later', schedules.view(saved)['hold_reason'])

    def test_retry_holds_next_occurrence_even_after_restart(self):
        sc = self.create()
        later = self.app.feat.later
        self.app.fleet.state['desk']['online'] = False
        later.schedules.run_now(sc['id'])
        lid = later.items[0]['id']
        later.post({'op': 'cancel', 'id': lid})
        cancelled = dict(later.items[0])
        self.assertFalse(later.schedules.all()[0]['running'])
        later.post({'op': 'retry', 'id': lid, 'when': {'kind': 'at', 'at': self.now[0] + 7200}})
        later.schedules.on_later_done(cancelled)
        self.assertTrue(later.schedules.all()[0]['running'])
        self.app = self.boot()
        later = self.app.feat.later
        self.now[0] += 3600
        later.tick()
        self.assertEqual([(x['id'], x['state']) for x in later.items], [(lid, 'waiting')])
        self.assertEqual(later.schedules.all()[0]['history'][0]['state'], 'skipped')

    def test_clearing_a_cancelled_item_after_a_failed_retry_save_releases_the_schedule(self):
        sc = self.create()
        later = self.app.feat.later
        self.app.fleet.state['desk']['online'] = False
        later.schedules.run_now(sc['id'])
        lid = later.items[0]['id']
        later.post({'op': 'cancel', 'id': lid})
        with mock.patch.object(later, '_save', side_effect=OSError):
            with self.assertRaises(server.HttpError):
                later.post({'op': 'retry', 'id': lid, 'when': {'kind': 'at', 'at': self.now[0] + 7200}})
        self.assertEqual(later.items[0]['state'], 'cancelled')
        later.post({'op': 'clear', 'id': lid})
        self.assertFalse(later.schedules.all()[0]['running'])
        self.assertFalse(self.boot().feat.later.schedules.all()[0]['running'])

    def test_interrupted_retry_releases_only_confirmed_non_starts(self):
        sc = self.create()
        later = self.app.feat.later
        saved = later.schedules.items[0]
        for state in ('unclear', 'failed', 'cancelled'):
            saved['active_later'] = 'interrupted'
            later.items[:] = [dict(id='interrupted', state=state, schedule={'id': sc['id']})]
            later.schedules._recover_started()
            self.assertEqual('active_later' in saved, state == 'unclear')

    def test_saved_start_without_callback_releases_only_when_idle(self):
        sc = self.create()
        later = self.app.feat.later
        saved = next(s for s in later.schedules.items if s['id'] == sc['id'])
        saved['active_later'] = 'interrupted'
        later.items.append(dict(id='interrupted', state='started', machine='desk', sid='chat'))
        machine = self.app.fleet.state['desk']
        machine.update(online=True, sessions=[dict(sid='chat', status='busy')])
        self.assertTrue(later.schedules._is_running(saved))
        machine['sessions'][0]['status'] = 'idle'
        self.assertFalse(later.schedules._is_running(saved))
        machine['online'] = False
        self.assertTrue(later.schedules._is_running(saved))

    def test_incomplete_last_run_neither_releases_nor_breaks_schedule(self):
        self.create()
        schedules = self.app.feat.later.schedules
        for malformed in ({}, {'machine': 'desk'}, {'machine': ['desk'], 'sid': 'previous'}):
            schedules.items[0]['active_chat'] = malformed
            row = schedules.all()[0]
            self.assertTrue(row['running'])
            self.assertIn('Check Chats', row['hold_reason'])

    def test_missing_chat_explains_skips_once_across_restart(self):
        self.create(name='Daily check')
        schedules = self.app.feat.later.schedules
        saved = schedules.items[0]
        saved.update(active_chat=dict(machine='desk', sid='previous'), last_run=self.now[0])
        for day in (1, 2):
            self.now[0] = ts(2026, 6, day, 9, 0)
            schedules = self.app.feat.later.schedules
            machine = self.app.fleet.state['desk']
            machine.update(online=True, sessions=[], agents_ok=True, slow=False, error=None)
            schedules.tick()
            row = schedules.all()[0]
            self.assertTrue(row['running'])
            self.assertIn('Check Chats', row['hold_reason'])
            self.assertEqual(row['history'][0]['reason'], row['hold_reason'])
            self.assertEqual(row['history'][0]['state'], 'skipped')
            self.assertFalse(self.app.feat.later.items)
            notices = self.app.feat.activity.view()['items']
            self.assertEqual(sum('Daily check' in n['title'] for n in notices), 1)
            if day == 1:
                self.app = self.boot()
        machine.update(online=False, sessions=[dict(sid='previous', status='idle')])
        self.assertIn('connection', schedules.all()[0]['hold_reason'])
        machine.update(online=True)
        self.assertNotIn('hold_reason', schedules.all()[0])
        self.assertFalse(schedules.all()[0]['running'])

    def test_never_runs_two_at_once(self):
        sc = self.create(rule={'kind': 'daily', 'time': '09:00', 'tz': 'America/Los_Angeles'})
        self.now[0] = ts(2026, 6, 1, 9, 0)
        self.app.feat.later.tick()
        sc = self.wait_started(sc['id'], count=1)
        sid = sc['history'][0]['sid']
        self.f.row = None
        self.app.fleet.poll()
        with self.assertRaises(server.HttpError) as missing:
            self.app.post('/api/schedules', {'op': 'run', 'id': sc['id']})
        self.assertEqual(missing.exception.code, 409)
        # Mark that chat as still busy on desk.
        self.f.row = {'_m': 'desk', 'sid': sid, 'title': 'Check build health.', 'kind': 'background', 'status': 'busy',
                      'active': self.now[0], 'mtime': self.now[0], 'ctx': 5000}
        self.app.fleet.poll()
        # Next day 09:00: previous run is still busy, so skip and do NOT launch a second chat.
        self.now[0] = ts(2026, 6, 2, 9, 0)
        self.app.feat.later.tick()
        sc = next(s for s in self.app.get('/api/schedules')['schedules'] if s['id'] == sc['id'])
        self.assertEqual(sc['history'][0]['state'], 'skipped')
        self.assertIn('still be going', sc['history'][0]['reason'])
        # Manual run now must also refuse with 409 while still going.
        with self.assertRaises(server.HttpError) as cm:
            self.app.post('/api/schedules', {'op': 'run', 'id': sc['id']})
        self.assertEqual(cm.exception.code, 409)
        # Once idle, next day runs normally.
        self.f.row['status'] = 'idle'
        self.app.fleet.poll()
        self.now[0] = ts(2026, 6, 3, 9, 0)
        self.app.feat.later.tick()
        self.wait_started(sc['id'], count=2)

    def test_unreadable_budget_blocks_manual_and_queued_runs(self):
        from unittest.mock import patch
        sc = self.create(missed='run')
        later = self.app.feat.later
        with patch.object(self.app.feat.budget_for('default'), 'status', side_effect=OSError()):
            with self.assertRaises(server.HttpError) as cm:
                later.schedules.run_now(sc['id'])
            self.assertEqual(cm.exception.code, 409)
            item = dict(later.schedules.items[0], schedule={'id': sc['id']}, when={'kind': 'on'})
            self.assertIn('hard limit', later._waits(item, self.now[0], later._once()))

    def test_locked_budget_retries_once_inside_grace(self):
        from unittest.mock import patch
        sc = self.create(rule={'kind': 'once', 'date': '2026-06-01', 'time': '09:00', 'tz': 'America/Los_Angeles'})
        budget = self.app.feat.budget_for('default')
        budget.path.write_text('{}')
        original = Path.read_bytes

        def busy(path):
            if path == budget.path:
                raise PermissionError
            return original(path)

        self.now[0] = sc['next_at']
        with patch.object(Path, 'read_bytes', busy):
            self.app.feat.later.tick()
            self.assertFalse(self.app.feat.later.items)
            self.assertEqual(self.app.feat.later.schedules.items[0]['next_at'], sc['next_at'])
        self.now[0] += 1
        self.app.feat.later.tick()
        self.wait_started(sc['id'])

    def test_respects_budget_hard_limit(self):
        sc = self.create(missed='run')
        # Simulate a blocking hard limit on the default account.
        b = self.app.feat.budget_for('default')
        orig = b.status
        blocked = [True]
        b.status = lambda now=None: {'blocking': blocked[0], 'block': 'Daily hard limit reached.'}
        try:
            self.now[0] = ts(2026, 6, 1, 9, 0)
            self.app.feat.later.tick()
            cur = next(s for s in self.app.get('/api/schedules')['schedules'] if s['id'] == sc['id'])
            self.assertEqual(cur['history'][0]['state'], 'blocked')
            self.assertTrue(cur.get('blocked'))
            # Lift hard limit -> missed=='run' starts now.
            blocked[0] = False
            self.now[0] = ts(2026, 6, 1, 9, 10)
            self.app.feat.later.tick()
            self.wait_started(sc['id'], count=1)
        finally:
            b.status = orig

    def test_persists_across_restart_and_supports_pause_resume_delete(self):
        sc = self.create(name='Morning check')
        self.app.post('/api/schedules', {'op': 'pause', 'id': sc['id']})
        app2 = self.boot()
        got = app2.get('/api/schedules')['schedules']
        self.assertEqual(len(got), 1)
        self.assertFalse(got[0]['enabled'])
        app2.post('/api/schedules', {'op': 'resume', 'id': sc['id']})
        self.assertTrue(app2.get('/api/schedules')['schedules'][0]['enabled'])
        app2.post('/api/schedules', {'op': 'delete', 'id': sc['id']})
        self.assertEqual(app2.get('/api/schedules')['schedules'], [])

    def test_get_full_prompt_update_model_account_and_refuse_past_once_resume(self):
        long_prompt = 'Check every service. ' * 25
        sc = self.create(prompt=long_prompt, model='sonnet')
        self.assertTrue(sc['prompt_cut'])
        self.assertEqual(sc['model'], 'sonnet')
        full = self.app.get(f"/api/schedules/{sc['id']}")['schedule']
        self.assertFalse(full['prompt_cut'])
        self.assertEqual(full['prompt'], long_prompt)

        # Update model, machine and folder cleanly
        upd = self.app.post('/api/schedules', {
            'op': 'update', 'id': sc['id'], 'machine': 'tower', 'folder': 'site', 'model': 'opus',
        })
        cur = next(x for x in upd['schedules'] if x['id'] == sc['id'])
        self.assertEqual(cur['machine'], 'tower')
        self.assertEqual(cur['folder'], 'site')
        self.assertEqual(cur['model'], 'opus')

        # Resuming a one-time schedule whose time has passed refuses cleanly instead of enabling a dead schedule
        once = self.create(rule={'kind': 'once', 'date': '2026-06-01', 'time': '09:00', 'tz': 'America/Los_Angeles'})
        self.now[0] = ts(2026, 6, 1, 9, 5)
        self.app.post('/api/schedules', {'op': 'pause', 'id': once['id']})
        with self.assertRaises(server.HttpError) as cm:
            self.app.post('/api/schedules', {'op': 'resume', 'id': once['id']})
        self.assertEqual(cm.exception.code, 400)
        self.assertIn('already passed', str(cm.exception).lower())

    def test_monthly_tool_watch_schedule_preset_validates_and_runs_on_the_first(self):
        import json
        preset_path = Path(__file__).resolve().parent.parent / 'docs' / 'specs' / '2026-12-24-feature-push' / 'tool-watch-schedule.json'
        if not preset_path.exists():
            self.skipTest('the public copy does not have this preset')
        body = json.loads(preset_path.read_text(encoding='utf-8'))
        # Validate the actual preset, including the part of the prompt hidden in the list.
        preview = self.app.post('/api/schedules', dict(body, enabled=False))['schedule']
        self.assertEqual((preview['machine'], preview['folder'], preview['enabled']), ('auto', 'switchboard', False))
        full = self.app.get(f"/api/schedules/{preview['id']}")['schedule']
        self.assertEqual(full['prompt'], body['prompt'])
        self.assertIn('direct links', full['prompt'])
        self.assertIn('issue per worthwhile change', full['prompt'])
        # Exercise dispatch with a concrete machine. Auto has no candidates in this fixture.
        body['machine'] = 'desk'
        # Base clock is 2026-06-01 08:00 America/Los_Angeles (15:00 UTC), so next 09:00 UTC on the 1st is 2026-07-01.
        r = self.app.post('/api/schedules', body)
        self.assertTrue(r['ok'])
        sc = r['schedule']
        self.assertEqual(sc['name'], 'Monthly tool watch')
        for tool in ('Claude Code', 'Codex', 'Antigravity', 'Copilot', 'OpenCode'):
            self.assertIn(tool, sc['prompt'])
        self.assertEqual(sc['rule'], {'kind': 'custom', 'cron': '0 9 1 * *', 'tz': 'UTC'})
        want = datetime(2026, 7, 1, 9, 0, tzinfo=timezone.utc).timestamp()
        self.assertEqual(sc['next_at'], want)
        self.now[0] = want
        self.app.feat.later.tick()
        self.wait_started(sc['id'], count=1)


if __name__ == '__main__':
    unittest.main()
