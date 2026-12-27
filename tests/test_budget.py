"""The usage budget (spec 2026-10-13-usage-budget): settings, status, the snapshot field, what chats see, the hard limit."""
import json, os, sys, tempfile, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from tests.helpers import Waits, fresh_sb, user, assistant, write_transcript
from tests.test_week_history import LA, MIN, HOUR, DAY, at
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import budget, fleet, server  # noqa: E402

RESET = at(2026, 10, 19, 9)            # next Monday 9 AM: six days to share what is left
NOW = at(2026, 10, 13, 15)             # Tuesday 3 PM
MACH = [{'name': 'desk', 'label': 'Desk', 'target': 'me@x', 'os': 'mac'},
        {'name': 'tower', 'label': 'Tower', 'target': 'me@y', 'os': 'windows'}]
SID1 = 'aaaaaaaa-1111-2222-3333-444444444444'


class Machines:
    def __init__(self):
        self.week, self.five, self.calls, self.down = 40.0, 4.0, [], set()
        self.clock = [NOW]
        self.five_reset = NOW + 2 * HOUR
        self.features = ['budget_stop']

    def __call__(self, target, req, timeout):
        name = 'desk' if target == 'me@x' else 'tower'
        self.calls.append((name, req))
        if name in self.down:
            raise OSError('down')
        if req['verb'] == 'list':
            return {'ok': True, 'sessions': [{'sid': SID1, 'title': 'Build it', 'mtime': NOW, 'status': 'busy'}] if name == 'desk' else [],
                    'features': self.features,
                    'limits': {'five_hour': self.five, 'five_hour_reset': self.five_reset if self.five is not None else None,
                               'seven_day': self.week, 'seven_day_reset': RESET, 'updated': self.clock[0] - 10, 'merged': True}}
        if req['verb'] == 'budget_stop':
            return {'ok': True, 'stopped': [{'sid': SID1, 'bg_id': 'abcd1234'}] if name == 'desk' else [], 'failed': []}
        return {'ok': True}


class Base(unittest.TestCase):
    def setUp(self):
        self.m, self.pushes = Machines(), []
        self.clock = self.m.clock
        self.cfg, self.state = Path(mkdtemp()), Path(mkdtemp())
        self.f = fleet.Fleet(MACH, self.m, clock=lambda: self.clock[0])
        self.app = server.App(self.f, state_dir=self.state, web_dir=self.state, clock=lambda: self.clock[0], cfg_dir=self.cfg,
                              pusher=lambda *a: self.pushes.append(a[:3]))
        self.app._refresh_soon = lambda *a, **k: None
        self.f.history.tz = LA
        self.b = self.app.feat.budget

    def sample(self, t, pct):
        self.clock[0] = t
        self.m.week = pct
        self.f.poll()

    def post(self, **body):
        return self.app.post('/api/budget', body)


class SettingsTest(Base):
    def test_defaults(self):
        g = self.app.get('/api/budget')
        self.assertEqual(g['settings'], {'daily': 14.3, 'five_hour': None, 'hard': {'on': False, 'daily': 20.0, 'five_hour': None},
                                         'lifted_until': None})
        self.assertEqual(set(g), {'ok', 'settings', 'status', 'events'})

    def test_set_is_partial_and_saved(self):
        r = self.post(op='set', daily=10, hard={'on': True})
        self.assertEqual(r['settings']['daily'], 10.0)
        self.assertEqual(r['settings']['hard'], {'on': True, 'daily': 20.0, 'five_hour': None})
        self.post(op='set', five_hour=30.04, hard={'daily': None, 'five_hour': 50})
        s = json.loads((self.cfg / 'budget.json').read_text())
        self.assertEqual((s['daily'], s['five_hour'], s['hard']), (10.0, 30.0, {'on': True, 'daily': None, 'five_hour': 50.0}))
        self.post(op='set', daily=None)
        self.assertIsNone(self.app.get('/api/budget')['settings']['daily'])

    def test_bad_values_are_refused_whole(self):
        for body in ({'daily': 0}, {'daily': 101}, {'daily': True}, {'daily': '14'}, {'daily': float('nan')},
                     {'five_hour': -1}, {'hard': {'on': 1}}, {'hard': {'daily': 0}}, {'hard': {'x': 1}}, {'hard': True},
                     {'hard': {}}, {'lifted_until': 5}, {'weekly': 3}, {}):
            with self.assertRaises(server.HttpError, msg=body) as cm:
                self.post(op='set', **body)
            self.assertEqual(cm.exception.code, 400, body)
        self.assertEqual(self.app.get('/api/budget')['settings']['daily'], 14.3)
        for op in ('nope', None):
            with self.assertRaises(server.HttpError):
                self.post(op=op)
        with self.assertRaises(server.HttpError):
            self.post(op='lift', until=1)

    def test_a_broken_file_falls_back_field_by_field(self):
        (self.cfg / 'budget.json').write_text(json.dumps({'daily': 'x', 'five_hour': 25, 'hard': {'on': 'yes', 'daily': 30}}))
        s = self.b.settings()
        self.assertEqual((s['daily'], s['five_hour'], s['hard']), (14.3, 25.0, {'on': False, 'daily': 30.0, 'five_hour': None}))
        (self.cfg / 'budget.json').write_text('not json')
        self.assertEqual(self.b.settings()['daily'], 14.3)

    def test_lift_until_the_end_of_today_and_unlift(self):
        r = self.post(op='lift')
        self.assertEqual(r['settings']['lifted_until'], at(2026, 10, 14))
        self.assertTrue(r['status']['lifted'])
        self.assertEqual(r['events'][0]['kind'], 'lift')
        self.clock[0] = at(2026, 10, 14, 0, 1)
        self.assertIsNone(self.app.get('/api/budget')['settings']['lifted_until'], 'over at midnight')
        self.assertFalse(self.app.get('/api/budget')['status']['lifted'])
        self.clock[0] = NOW
        self.post(op='lift')
        self.assertIsNone(self.post(op='unlift')['settings']['lifted_until'])


class StatusMathTest(Base):
    def test_today_is_the_week_now_minus_the_week_at_midnight(self):
        self.sample(at(2026, 10, 12, 23), 21)
        self.sample(at(2026, 10, 13, 1), 23)         # 2 points over 2 hours: 22 at midnight
        self.sample(NOW, 40)
        st = self.app.get('/api/budget')['status']
        self.assertEqual(st['today'], 18.0)
        self.assertEqual(st['day'], '2026-10-13')
        self.assertTrue(st['over_daily'] and st['over_budget'])
        self.assertFalse(st['over_hard'])
        self.assertEqual(st['week'], 40.0)
        self.assertEqual(st['projected'], fleet._projected(40, RESET, NOW))
        self.assertEqual(st['five_hour'], 4.0)
        self.assertEqual(st['summary'], 'Today used 18% of the weekly limit (daily budget 14%, over). '
                                        f'Week: 40% used, on pace for {st["projected"]}%, resets Mon 9am PDT. '
                                        '5 hours: 4% used, resets 5pm PDT. Hard limit: off.')
        self.assertIn('over their daily usage budget (today used 18% of the weekly limit, daily budget 14%; week on pace for',
                      st['notice'])
        self.assertTrue(st['notice'].endswith('Mention this to them once, briefly, then carry on.'))
        self.assertIsNone(st['block'])

    def test_near_the_reset_the_day_can_use_what_is_left(self):
        # 2026-10-19: 55% of the week used, 15% of it today, the reset under a day away. 45% would go unused, so
        # 15% is not over a 14% budget, and a 20% hard limit does not stop anything.
        self.post(op='set', hard={'on': True, 'daily': 20})
        reset = NOW + 20 * 3600
        st = budget.compute(self.b.settings(), 55.0, reset, 4.0, None, 15.0, NOW, LA)
        self.assertEqual(st['room'], 60.0)
        self.assertEqual((st['daily'], st['hard_daily']), (60.0, 60.0))
        self.assertFalse(st['over_budget'] or st['over_hard'])
        self.assertIsNone(st['notice'])
        # The summary names the limits as they are enforced, the hard limit too.
        self.assertIn('(daily budget 60%, raised to use what is left before the reset)', st['summary'])
        self.assertIn('Hard limit: 60% a day, raised to use what is left before the reset.', st['summary'])
        # A day and a half away, the rest is shared over two days; early in the week the settings stand.
        self.assertEqual(budget.room_today(55.0, 15.0, NOW + 36 * 3600, NOW), 30.0)
        st = budget.compute(self.b.settings(), 40.0, NOW + 6 * 86400, 4.0, None, 15.0, NOW, LA)  # 75% over 6 days
        self.assertEqual(st['daily'], 14.3)
        self.assertTrue(st['over_daily'])

    def test_away_from_the_reset_the_budget_and_the_hard_limit_are_what_was_set(self):
        # Day 3 of the week, well under an even pace: 70% left over five days is 16.8% a day of room. A budget of 8%
        # and a hard limit of 10% still mean 8 and 10, or setting them low to save the week would do nothing.
        self.post(op='set', daily=8, hard={'on': True, 'daily': 10})
        st = budget.compute(self.b.settings(), 30.0, NOW + 4.5 * DAY, None, None, 14.0, NOW, LA)
        self.assertEqual((st['daily'], st['hard_daily'], st['room']), (8.0, 10.0, None))
        self.assertTrue(st['over_daily'] and st['over_hard'] and st['blocking'])
        self.assertIn('Hard limit: 10% a day, reached; new prompts are blocked.', st['summary'])
        # Two days out the caps give way: 84% left when today began, over two days.
        st = budget.compute(self.b.settings(), 30.0, NOW + 47 * HOUR, None, None, 14.0, NOW, LA)
        self.assertEqual((st['daily'], st['hard_daily']), (42.0, 42.0))
        self.assertFalse(st['over_budget'] or st['blocking'])
        st = budget.compute(self.b.settings(), 30.0, NOW + 49 * HOUR, None, None, 14.0, NOW, LA)
        self.assertEqual((st['daily'], st['hard_daily']), (8.0, 10.0))

    def test_reached_is_not_over(self):
        st = budget.compute(self.b.settings(), 30.0, NOW + 4 * DAY, None, None, 14.3, NOW, LA)
        self.assertTrue(st['over_daily'])
        self.assertIn('(daily budget 14%, reached)', st['summary'])

    def test_days_follow_switchboard_tz_not_utc(self):
        # 4 PM in LA is 11 PM UTC; the LA day started at 07:00 UTC, when the week was at 30
        self.sample(at(2026, 10, 12, 23, 45), 29)
        self.sample(at(2026, 10, 13, 0, 15), 30)
        self.sample(at(2026, 10, 13, 16), 33)
        self.assertAlmostEqual(self.b.status()['today'], 3.5, delta=0.1)
        self.sample(at(2026, 10, 14, 0, 30), 34)     # just past the next local midnight
        st = self.b.status()
        self.assertEqual(st['day'], '2026-10-14')
        self.assertLess(st['today'], 1.0)
        self.assertFalse(st['over_budget'])

    def test_the_week_starting_today_counts_from_the_reset(self):
        reset = at(2026, 10, 20, 9)                  # the week began at 9 AM today
        days = fleet.today_used([(at(2026, 10, 13, 10), 1.0)], 3.0, reset, at(2026, 10, 13, 12), LA)
        self.assertEqual(days, 3.0)

    def test_a_gap_across_midnight_uses_the_first_sample_of_the_day(self):
        s = [(at(2026, 10, 12, 18), 10.0), (at(2026, 10, 13, 6), 20.0)]   # 12 hours and 10 points: cannot tell midnight
        self.assertEqual(fleet.today_used(s, 25.0, RESET, NOW, LA), 5.0)
        self.assertIsNone(fleet.today_used([], None, RESET, NOW, LA))
        self.assertIsNone(fleet.today_used([], 5.0, NOW - 1, NOW, LA), 'numbers from a week that is over')

    def test_nothing_known(self):
        self.m.down = {'desk', 'tower'}
        self.f.poll()
        st = self.b.status()
        self.assertFalse(st['known'] or st['over_budget'] or st['blocking'])
        self.assertIn('cannot tell', st['summary'])

    def test_five_hour_cap(self):
        self.post(op='set', daily=None, five_hour=3)
        self.sample(NOW, 40)
        st = self.b.status()
        self.assertTrue(st['over_five_hour'] and st['over_budget'])
        self.assertFalse(st['over_daily'])
        self.assertIn('over their 5-hour usage cap (5-hour window at 4%, cap 3%', st['notice'])
        self.assertTrue(st['summary'].startswith('Today: not known yet.'), 'one sample: the day start cannot be told')
        self.assertIn('5 hours: 4% used (cap 3%, over), resets 5pm PDT.', st['summary'])

    def test_a_five_hour_number_from_a_window_that_reset_trips_nothing(self):
        # 85% when the last reply came, and the window closed three hours ago. A blocked prompt brings no reply, so
        # if this still counted, waiting could never clear it.
        self.post(op='set', five_hour=50, hard={'on': True, 'five_hour': 80})
        st = budget.compute(self.b.settings(), 40.0, RESET, 85.0, NOW - 3 * HOUR, 5.0, NOW, LA)
        self.assertFalse(st['over_five_hour'] or st['over_budget'] or st['over_hard'] or st['blocking'])
        self.assertEqual((st['five_hour'], st['five_hour_reset'], st['five_hour_state']), (None, None, 'reset'))
        self.assertIn('5 hours: no 5-hour window open; the next reply starts a new one.', st['summary'])
        self.assertIsNone(st['block'])
        open_ = budget.compute(self.b.settings(), 40.0, RESET, 85.0, NOW + 30 * MIN, 5.0, NOW, LA)
        self.assertTrue(open_['over_five_hour'] and open_['blocking'])
        self.assertEqual(open_['block'], 'Switchboard hard limit: your 5-hour window is at 85% (limit 80%). Lift it for today '
                                         'in Switchboard Settings, or wait for the window to reset at 3:30pm PDT.')
        # The same through the fleet: the machines' last 5-hour number is from a window that is over.
        self.m.five, self.m.five_reset = 85.0, NOW - 3 * HOUR
        self.sample(NOW, 40)
        self.assertFalse(self.b.status()['blocking'])

    def test_a_plan_that_reports_no_five_hour_window_says_so(self):
        self.post(op='set', five_hour=50, hard={'on': True, 'daily': 20, 'five_hour': 80})
        st = budget.compute(self.b.settings(), 40.0, RESET, None, None, 5.0, NOW, LA)
        self.assertEqual(st['five_hour_state'], 'none')
        self.assertIn('5 hours: not reported on this plan, so the 50% cap cannot be checked.', st['summary'])
        self.assertIn('Hard limit: 20% a day, 80% of 5 hours (cannot be checked).', st['summary'])
        self.assertFalse(st['over_budget'] or st['blocking'])
        nothing = budget.compute(self.b.settings(), None, None, None, None, None, NOW, LA)
        self.assertEqual(nothing['five_hour_state'], 'unknown')

    def test_the_summary_says_how_old_the_numbers_are_and_when_they_reset(self):
        st = budget.compute(self.b.settings(), 40.0, RESET, 4.0, NOW + 70 * MIN, 5.0, NOW, LA, updated=NOW - 5 * MIN)
        self.assertIn('Week: 40% used, on pace for', st['summary'])
        self.assertIn('resets Mon 9am PDT.', st['summary'])
        self.assertIn('5 hours: 4% used, resets 4:10pm PDT.', st['summary'])
        self.assertNotIn('These numbers are from', st['summary'])
        st = budget.compute(self.b.settings(), 40.0, RESET, 4.0, NOW + 70 * MIN, 5.0, NOW, LA, updated=NOW - 40 * MIN)
        self.assertTrue(st['summary'].endswith('These numbers are from 40 min ago. ' + budget.WHY_OLD))
        # Older still: no pace, and "at least". From before today: nothing about today either.
        st = budget.compute(self.b.settings(), 40.0, RESET, None, None, 5.0, NOW, LA, updated=NOW - 3 * HOUR)
        self.assertEqual((st['today'], st['projected']), (5.0, None))
        self.assertIn('Today used at least 5% of the weekly limit', st['summary'])
        self.assertIn('Week: at least 40% used, resets', st['summary'])
        self.assertIn('These numbers are from 3 h ago, too old to work out a pace. ', st['summary'])
        gone = fleet.why_old({'error': None}, {'able': 2, 'online': 0})
        st = budget.compute(self.b.settings(), 40.0, RESET, None, None, 5.0, NOW, LA, updated=NOW - 3 * DAY, why=gone)
        self.assertEqual((st['today'], st['projected'], st['over_budget']), (None, None, False))
        self.assertIn('Today: not known, the numbers are from before today', st['summary'])
        self.assertTrue(st['summary'].endswith('from 3 days ago, too old to work out a pace. ' + gone))
        self.assertEqual(fleet.why_old({'error': 'Not signed in.'}, {'able': 1, 'online': 1}),
                         'The last try to get new ones failed: Not signed in.')
        self.assertIsNone(fleet.why_old(None, {'able': 1, 'online': 1}))
        self.assertIn('only with a reply', fleet.why_old(None, {'able': 0, 'online': 0}))
        over = budget.compute(self.b.settings(), 91.0, NOW - HOUR, None, None, None, NOW, LA, updated=NOW - DAY)
        self.assertFalse(over['known'])
        self.assertTrue(over['summary'].startswith('The week has reset and no chat has replied since'))

    def test_close_numbers_keep_a_decimal(self):
        self.assertEqual(budget.fmt_pair(14.4, 14.3), ('14.4%', '14.3%'))
        self.assertEqual(budget.fmt_pair(18.2, 14.3), ('18%', '14%'))
        self.assertEqual(budget.fmt(0.4), '0.4%')


class SnapshotTest(Base):
    def test_sessions_carry_budget_and_polls_carry_it_to_agents(self):
        self.sample(NOW, 40)
        snap = self.app.sessions()
        self.assertEqual(set(snap['budget']), {'settings', 'status'})
        self.assertEqual(snap['budget']['settings']['daily'], 14.3)
        self.assertIn('over_budget', snap['budget']['status'])
        json.dumps(snap)
        lists = [r for n, r in self.m.calls if r['verb'] == 'list']
        self.assertEqual(set(lists[-1]['budget']), {'known', 'day', 'over_budget', 'blocking', 'summary', 'notice', 'block'})


class HardLimitTest(Base):
    def over(self):
        self.app.post('/api/prefs', {'notify': {'budget': True}})  # off unless the person turns it on (#965)
        self.post(op='set', hard={'on': True, 'daily': 20})
        self.sample(at(2026, 10, 13, 0, 5), 18)
        self.sample(NOW, 40)                         # 22 today

    def test_block_text_and_stop_fan_out_once(self):
        self.over()
        st = self.b.status()
        self.assertTrue(st['over_hard'] and st['blocking'])
        self.assertEqual(st['block'], "Switchboard hard limit: you've used 22% of your weekly limit today (daily limit 20%). "
                                      'Lift it for today in Switchboard Settings, or wait until tomorrow.')
        r = self.b.after_poll()
        self.assertEqual(r['stopped'], [{'machine': 'desk', 'sid': SID1, 'title': 'Build it'}])
        self.assertEqual(sorted(n for n, q in self.m.calls if q['verb'] == 'budget_stop'), ['desk', 'tower'])
        self.assertEqual(self.pushes, [('Hard limit hit', "Stopped 1 chat. You've used 22% of your weekly limit today.", '/?usage=1')])
        ev = self.app.get('/api/budget')['events'][0]
        self.assertEqual((ev['kind'], ev['text']),
                         ('hard', "Hard limit hit: Stopped 1 chat. You've used 22% of your weekly limit today."))
        self.assertIsNone(self.b.after_poll(), 'once a day')
        self.assertEqual(len([1 for n, q in self.m.calls if q['verb'] == 'budget_stop']), 2)
        self.sample(at(2026, 10, 14, 0, 30), 41)     # the next day, over again: once more
        self.sample(at(2026, 10, 14, 12), 70)
        self.assertTrue(self.b.after_poll())
        self.assertEqual(len(self.pushes), 2)

    def test_a_chat_that_did_not_stop_is_named_and_told(self):
        self.over()
        call = self.app._call
        self.app._call = lambda name, req, timeout=None: (
            {'ok': True, 'stopped': [], 'failed': [{'sid': SID1, 'bg_id': 'abcd1234', 'error': 'no'}]}
            if req['verb'] == 'budget_stop' and name == 'desk' else call(name, req, timeout=timeout))
        r = self.b.after_poll()
        self.assertEqual(r, {'stopped': [], 'failed': [{'machine': 'desk', 'sid': SID1, 'title': 'Build it', 'error': 'no'}]})
        self.assertEqual(self.pushes[0][1], "Couldn't stop 1 chat, which may still be running. You've used 22% of your weekly limit today.")

    def test_a_point_of_rounding_never_lets_the_limit_go(self):
        self.post(op='set', hard={'on': True, 'daily': 22, 'five_hour': 50})
        self.sample(at(2026, 10, 13, 0, 5), 18)
        blocking = lambda: self.b.status()['blocking']
        self.sample(NOW, 39)
        self.assertFalse(blocking())
        self.sample(NOW, 40)                         # 22 today: reached by exactly the point that was rounded up
        self.assertTrue(blocking())
        self.sample(NOW + 3 * HOUR, 39)              # the point goes
        self.assertTrue(blocking())
        self.b = budget.Budget(self.app, self.cfg, server.HttpError)
        self.assertTrue(blocking(), 'also after a restart')
        self.sample(NOW + 3 * HOUR + MIN, 38)        # a number that is really lower
        self.assertFalse(blocking())
        self.sample(NOW + 3 * HOUR + 2 * MIN, 39)
        self.assertFalse(blocking(), 'and what was reached before is forgotten')
        self.sample(NOW + 4 * HOUR, 40)
        self.assertTrue(blocking())
        self.sample(at(2026, 10, 14, 0, 30), 39)     # the next day starts over
        self.assertFalse(blocking())

    def test_the_same_for_the_five_hours_until_they_reset(self):
        self.post(op='set', hard={'on': True, 'daily': None, 'five_hour': 50})
        self.m.five = 50
        self.sample(NOW, 40)
        self.assertTrue(self.b.status()['blocking'])
        self.m.five = 49
        self.sample(NOW + HOUR, 40)
        self.assertTrue(self.b.status()['blocking'])
        self.m.five_reset = NOW + 7 * HOUR           # a new window
        self.sample(NOW + 2 * HOUR + MIN, 40)
        self.assertFalse(self.b.status()['blocking'])

    def test_a_lift_stops_nothing_that_day_even_after_unlift(self):
        self.over()
        self.post(op='lift')
        self.assertFalse(self.b.status()['blocking'])
        self.assertIsNone(self.b.after_poll())
        self.post(op='unlift')
        self.assertTrue(self.b.status()['blocking'])
        self.assertIsNone(self.b.after_poll(), 'never again after a lift that day')
        self.assertEqual([q for n, q in self.m.calls if q['verb'] == 'budget_stop'], [])
        self.assertEqual(self.pushes, [])

    def test_off_or_under_does_nothing(self):
        self.sample(NOW, 40)
        self.assertFalse(self.b.status()['blocking'], 'hard limit off')
        self.assertIsNone(self.b.after_poll())
        self.post(op='set', hard={'on': True, 'daily': 90})
        self.assertIsNone(self.b.after_poll())

    def test_older_agents_and_offline_machines_are_skipped(self):
        self.m.features = []
        self.over()
        r = self.b.after_poll()
        self.assertEqual(r['stopped'], [])
        self.assertEqual(self.pushes[0][1], "No background chats were running. You've used 22% of your weekly limit today.")


# ---------------------------------------------------------------- the agent

STATUS = {'known': True, 'day': '2026-10-13', 'over_budget': True, 'blocking': False,
          'summary': 'Today used 18% of the weekly limit.',
          'notice': 'Switchboard: the user is over their daily usage budget.', 'block': None}


class AgentBudgetTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.sb = fresh_sb(self.tmp)
        self.t = write_transcript(self.tmp, [user('2026-10-13T20:00:00Z', 'hi'), assistant('2026-10-13T20:00:05Z', 'ok')])
        self.now = time.time()

    def ups(self, prompt='fix it', sid='S1'):
        return {'hook_event_name': 'UserPromptSubmit', 'session_id': sid, 'transcript_path': self.t, 'prompt': prompt, 'cwd': '/w'}

    def hook(self, inp, now=None):
        return self.sb.handle_hook(inp, now or self.now, 777, spawn=lambda *a: None, notify=lambda e: None)

    def keep(self, st, now=None):
        self.sb.budget_put(st, now or self.now)

    def test_the_poll_keeps_the_status(self):
        r = self.sb.rpc({'verb': 'list', 'budget': dict(STATUS, extra='x', summary='y' * 2000)}, self.now, agents=[])
        self.assertTrue(r['ok'])
        kept = json.loads((self.sb.paths()['state'] / 'budget.json').read_text())
        self.assertEqual(kept['at'], self.now)
        self.assertNotIn('extra', kept['status'])
        self.assertEqual(len(kept['status']['summary']), self.sb.BUDGET_TEXT_MAX)
        self.assertIn('budget_stop', self.sb.AGENT_FEATURES)

    def test_soft_notice_once_per_chat_per_day(self):
        self.keep(STATUS)
        out = self.hook(self.ups())
        self.assertEqual(out['hookSpecificOutput']['additionalContext'], STATUS['notice'])
        self.assertIsNone(self.hook(self.ups('again')), 'once a day')
        self.assertIn('over', self.hook(self.ups(sid='S2'))['hookSpecificOutput']['additionalContext'], 'each chat once')
        self.keep(dict(STATUS, day='2026-10-14'))
        self.assertIsNotNone(self.hook(self.ups()), 'a new day: once more')

    def test_no_notice_when_under_or_unknown(self):
        self.keep(dict(STATUS, over_budget=False))
        self.assertIsNone(self.hook(self.ups()))
        self.keep(None)
        self.assertIsNone(self.hook(self.ups()))

    def test_injected_prompts_and_seeds_never_get_it(self):
        self.keep(dict(STATUS, blocking=True, block='Switchboard hard limit: ...'))
        self.assertIsNone(self.hook(self.ups('<task-notification>done</task-notification>')))
        self.assertEqual(self.hook(self.ups('<div> is broken'))['decision'], 'block')  # typed: it meets the limit

    def test_notice_joins_other_context(self):
        out = self.sb.budget_merge(self.sb._ctx_out('UserPromptSubmit', 'GO'), 'S1', self.sb.budget_clean(STATUS))
        self.assertEqual(out['hookSpecificOutput']['additionalContext'], 'GO\n\n' + STATUS['notice'])
        blk = {'decision': 'block', 'reason': 'held'}
        self.assertEqual(self.sb.budget_merge(dict(blk), 'S2', self.sb.budget_clean(STATUS)), blk)
        self.assertIsNotNone(self.sb.budget_notice_due('S2', self.sb.budget_clean(STATUS)), 'not spent on a block')

    def test_hard_limit_blocks_typed_prompts(self):
        text = ("Switchboard hard limit: you've used 22% of your weekly limit today (daily limit 20%). Lift it for today in "
                'Switchboard Settings, or wait until tomorrow.')
        self.keep(dict(STATUS, blocking=True, block=text))
        out = self.hook(self.ups())
        self.assertEqual(out, {'decision': 'block', 'reason': text})
        self.assertFalse(self.sb.hook_ping(self.ups(), out, self.now, ping=lambda e: None))
        os.environ['SB_INTERNAL'] = '1'
        try:
            self.assertIsNone(self.hook(self.ups()), "Switchboard's own runs go through")
        finally:
            os.environ.pop('SB_INTERNAL')

    def test_stale_cache_asks_the_server_quickly_then_remembers(self):
        self.keep(STATUS, now=self.now - 120)
        asked = []
        st = self.sb.budget_status(self.now, fetch=lambda: asked.append(1) or dict(STATUS, over_budget=False))
        self.assertFalse(st['over_budget'])
        self.assertEqual(asked, [1])
        self.sb.budget_status(self.now + 5, fetch=lambda: asked.append(2))
        self.assertEqual(asked, [1], 'kept for a minute')

    def test_missing_cache_and_no_server_adds_nothing_fast(self):
        with Waits(self.sb) as waits:
            self.assertIsNone(self.sb.budget_status(self.now))
        self.assertEqual(waits, [], 'nobody to ask: nothing to wait for')
        self.assertIsNone(self.hook(self.ups()))
        go = threading.Event()
        self.addCleanup(go.set)
        with Waits(self.sb) as waits:  # neither answers before this is over
            self.assertIsNone(self.sb.budget_fetch(servers=['http://a', 'http://b'], get=lambda base: go.wait(30)))
        self.assertEqual(waits, [(self.sb.BUDGET_WAIT, False)], 'one wait for both')
        self.assertLessEqual(self.sb.BUDGET_WAIT, 0.3, 'never holds the hook longer')
        self.assertEqual(self.sb.budget_fetch(wait=30, servers=['http://a'], get=lambda b: {'status': STATUS})['day'], '2026-10-13')

    def test_budget_stop_stops_busy_background_chats_only(self):
        ran = []
        ags = [{'kind': 'background', 'status': 'busy', 'id': 'abcd1234', 'sessionId': SID1},
               {'kind': 'background', 'status': 'idle', 'id': 'bbbb1234', 'sessionId': SID1},
               {'kind': 'interactive', 'status': 'busy', 'id': 'cccc1234'},
               {'kind': 'background', 'status': 'busy', 'id': '../x'}]
        self.sb.run_claude_cmd = lambda args, **kw: ran.append(args) or f'stopped {args[1]}'
        r = self.sb.budget_stop(ags)
        self.assertEqual(ran, [['stop', 'abcd1234']])
        self.assertEqual(r, {'ok': True, 'stopped': [{'sid': SID1, 'bg_id': 'abcd1234'}], 'failed': []})
        calls = []
        self.sb.run_claude_cmd = lambda args, **kw: calls.append(args) or ''
        self.assertTrue(self.sb.rpc({'verb': 'budget_stop'}, self.now, agents=ags[:1])['ok'])
        self.assertEqual(calls, [['stop', 'abcd1234']])

    def test_usage_tool(self):
        out, bad = self.sb.mcp_tool('usage', {}, call=lambda m, p, b=None: {'status': {'summary': 'Today used 18% of the weekly limit.'}})
        self.assertEqual((out, bad), ('Today used 18% of the weekly limit.', False))

        def down(*a, **k):
            raise self.sb.RpcError('Switchboard is not reachable from here (URLError).')
        out, bad = self.sb.mcp_tool('usage', {}, call=down)
        self.assertFalse(bad)
        self.assertIn('cannot tell', out)
        r = self.sb.mcp_handle({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call', 'params': {'name': 'usage', 'arguments': {}}},
                               tool=lambda n, a: ('Today used 18% of the weekly limit.', False))
        self.assertEqual(r['result']['content'], [{'type': 'text', 'text': 'Today used 18% of the weekly limit.'}])
