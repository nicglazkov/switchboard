"""The plan's week or 5 hours reset early (#443): the percent drops inside a window whose end stays, or moves earlier.
The account's own report settles it (settle_limits), on one computer, across computers, and for what counts from it."""
import json, sys, tempfile, unittest
from pathlib import Path
from tests.helpers import fresh_sb
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import budget, fleet, notes  # noqa: E402
from tests.test_week_history import LA, MIN, HOUR, DAY, RESET, START, NOW, MACH  # noqa: E402

SIDS = [f'{c * 8}-1111-2222-3333-444444444444' for c in 'abcdef']


def rep(at, week=None, end=RESET, five=None, five_end=None, **kw):
    """An account usage report, as a helper sends it."""
    rows = [{'kind': k, 'pct': p, 'reset': e, 'label': None, 'severity': None, 'active': k == 'weekly_all'}
            for k, p, e in (('session', five, five_end), ('weekly_all', week, end)) if p is not None]
    return dict({'v': 1, 'at': at, 'tried': at, 'error': None, 'plan': 'max', 'available': True, 'limits': rows,
                 'extra': None, 'products': None}, **kw)


def lim(week, at, end=RESET, five=None, five_end=None, **kw):
    return dict({'seven_day': week, 'seven_day_reset': end, 'five_hour': five, 'five_hour_reset': five_end,
                 'updated': at, 'merged': True}, **kw)


class HelperTest(unittest.TestCase):
    def setUp(self):
        self.sb = fresh_sb(Path(tempfile.mkdtemp()).resolve())
        self.sb.paths()['state'].mkdir(parents=True, exist_ok=True)

    def chat(self, i, week, at, end=RESET, five=None, five_end=None):
        self.sb._jput(self.sb.paths()['state'] / f'{SIDS[i]}.json',
                      {'seven_day': week, 'seven_day_reset': end, 'five_hour': five, 'five_hour_reset': five_end,
                       'limits_at': at, 'updated': NOW})

    def report(self, r, account='default'):
        self.sb._jput(self.sb._account_file(account), {'v': 1, 'report': r, 'tried': r['at'], 'error': None})

    def week(self, now=NOW):
        got = self.sb.latest_limits(now)
        return got['seven_day'], got['seven_day_reset']

    def test_a_report_after_the_reset_replaces_what_was_seen_before_it(self):
        for i, (pct, ago) in enumerate(((90, 2 * HOUR), (88, 4 * HOUR), (30, 2 * DAY), (4, HOUR / 2))):
            self.chat(i, pct, NOW - ago)
        self.assertEqual(self.week()[0], 90)
        self.report(rep(NOW - MIN, 4))
        self.assertEqual(self.week(), (4, RESET))
        self.chat(4, 6, NOW)                     # a reply since: more use is counted at once
        self.chat(5, 1, NOW - 3 * DAY)           # an idle chat's old low number is not
        self.assertEqual(self.week()[0], 6)

    def test_a_reset_that_moves_the_end_earlier(self):
        self.chat(0, 90, NOW - 2 * HOUR)
        self.report(rep(NOW - MIN, 4, RESET - DAY))
        self.assertEqual(self.week(), (4, RESET - DAY))
        self.chat(1, 5, NOW, RESET - DAY)
        self.assertEqual(self.week(), (5, RESET - DAY))

    def test_the_five_hours_too_and_a_report_that_says_none_is_open(self):
        end = NOW + 2 * HOUR
        self.chat(0, 40, NOW - HOUR, five=80, five_end=end)
        self.report(rep(NOW - MIN, 40, five=2, five_end=end))
        got = self.sb.latest_limits(NOW)
        self.assertEqual((got['five_hour'], got['seven_day']), (2, 40))
        self.report(rep(NOW - MIN, 40, five=0, five_end=None))
        got = self.sb.latest_limits(NOW)
        self.assertLessEqual(got['five_hour_reset'], NOW, 'that window is over')

    def test_a_point_of_rounding_is_not_a_reset(self):
        self.chat(0, 41, NOW - HOUR)
        self.report(rep(NOW - MIN, 40))
        self.assertEqual(self.week()[0], 41)

    def test_an_old_number_a_point_higher_is_not_rounding(self):
        # Seen before the reset, three days ago. Use has climbed back to a point under it (#847).
        self.chat(0, 55, NOW - 3 * DAY)
        self.chat(1, 53, NOW - 10)               # a reply since the report, a point behind it
        self.report(rep(NOW - 6 * MIN, 54))
        got = self.sb.latest_limits(NOW)
        self.assertEqual((got['seven_day'], got['updated']), (54, NOW - 6 * MIN))

    def test_a_report_confirms_a_number_rounded_up(self):
        self.chat(0, 41, NOW - HOUR)
        self.report(rep(NOW - MIN, 40))
        got = self.sb.latest_limits(NOW)
        self.assertEqual((got['seven_day'], got['updated']), (41, NOW - MIN))

    def test_a_computer_that_does_not_ask_learns_it_from_the_poll(self):
        self.chat(0, 90, NOW - 2 * HOUR)
        self.chat(1, 5, NOW - MIN)
        said = {'default': {'seven_day': 3, 'seven_day_reset': RESET, 'updated': NOW - HOUR}, 'gone': {'updated': NOW}, 'x': 7}
        r = self.sb.rpc({'verb': 'list', 'said': said}, NOW, agents=[])
        self.assertEqual(r['limits']['seven_day'], 5)
        self.sb.rpc({'verb': 'list'}, NOW, agents=[])                      # an old server says nothing: it is kept
        self.assertEqual(self.week()[0], 5)
        self.sb.said_put({'default': dict(said['default'], seven_day=99, updated=NOW - 2 * HOUR)}, NOW)
        self.assertEqual(self.week()[0], 5, 'an older report never replaces a newer one')
        for odd in ('x', [], {'default': None}, {'default': {'updated': 'x'}}, {'default': {'updated': NOW + DAY}}):
            self.assertTrue(self.sb.rpc({'verb': 'list', 'said': odd}, NOW, agents=[])['ok'])
        self.assertEqual(self.week()[0], 5)

    def test_an_idle_chats_own_status_line_follows(self):
        self.chat(0, 90, NOW - 2 * HOUR)
        own = {'seven_day': 90, 'seven_day_reset': RESET, 'five_hour': None, 'five_hour_reset': None}
        self.assertEqual(self.sb.chat_limits(SIDS[0], own, 'default', NOW)['seven_day'], 90)
        self.report(rep(NOW - MIN, 4))
        self.assertEqual(self.sb.chat_limits(SIDS[0], own, 'default', NOW)['seven_day'], 4)
        self.assertEqual(self.sb.chat_limits('odd', own, 'default', NOW), own)

    def test_a_codex_account(self):
        self.sb.account_agent = lambda aid: self.sb.AGENT_CODEX
        self.sb.is_endpoint = lambda aid: False
        self.sb.codex_sighting = lambda aid: {'five_hour': None, 'seven_day': 88, 'five_hour_reset': None,
                                              'seven_day_reset': RESET, 'updated': NOW - HOUR}
        self.report(rep(NOW - MIN, 2), 'cx')
        self.assertEqual(self.sb.latest_limits(NOW, 'cx')['seven_day'], 2)


class ServerTest(unittest.TestCase):
    def setUp(self):
        self.clock, self.said, self.reqs, self.skew = [NOW], {}, {}, {}
        names = {'me@x': 'desk', 'me@m': 'laptop', 'me@y': 'tower'}

        def transport(target, req, timeout):
            n = names[target]
            self.reqs[n] = req
            if self.said.get(n) is None:
                raise OSError('down')
            return dict({'ok': True, 'sessions': [], 'clock': self.clock[0] - self.skew.get(n, 0)}, **self.said[n])
        self.path = Path(tempfile.mkdtemp()) / 'week_history.json'
        self.transport = transport
        self.f = self.server()

    def server(self):
        f = fleet.Fleet(MACH, self.transport, clock=lambda: self.clock[0])
        f.history = fleet.WeekHistory(self.path, tz=LA)
        return f

    def poll(self, at, **said):
        self.clock[0] = at
        self.said.update(said)
        self.f.poll()
        return self.f.summary()

    def test_a_computer_off_since_before_the_reset_cannot_bring_it_back(self):
        old = {'limits': lim(90, NOW - HOUR), 'account': rep(NOW - HOUR, 90), 'features': ['account_usage']}
        self.assertEqual(self.poll(NOW, desk=old, laptop=old)['seven_day'], 90)
        new = {'limits': lim(3, NOW + HOUR), 'account': rep(NOW + HOUR, 3), 'features': ['account_usage']}
        s = self.poll(NOW + HOUR, desk=new, laptop=None)                     # the laptop is off
        self.assertEqual((s['seven_day'], s['limits_updated']), (3, NOW + HOUR))
        self.assertEqual(self.poll(NOW + 2 * HOUR, laptop=old)['seven_day'], 3)   # and comes back
        self.assertEqual(self.f.usage()['week']['pct'], 3)

    def test_a_number_from_before_the_reset_a_point_higher(self):
        # What two helpers sent: one still has the 55 from before the reset (#847).
        s = self.poll(NOW, desk={'limits': lim(55, NOW - 3 * DAY), 'account': rep(NOW - 6 * MIN, 54)},
                      laptop={'limits': lim(54, NOW - 6 * MIN)})
        self.assertEqual((s['seven_day'], s['limits_updated']), (54, NOW - 6 * MIN))

    def test_another_accounts_newer_report_wins_whatever_the_clocks_say(self):
        for skew in (-20 * MIN, 0, 20 * MIN):         # the desk's clock is ahead, right, behind
            self.skew = {'desk': skew}
            at = NOW - 10 * MIN - skew
            self.poll(NOW, desk={'limits': None, 'accounts': [{'id': 'work', 'name': 'Work', 'limits': lim(90, at), 'usage': rep(at, 90)}]},
                      laptop={'limits': None, 'accounts': [{'id': 'work', 'name': 'Work', 'limits': lim(3, NOW), 'usage': rep(NOW, 3)}]})
            got = self.f.limits(account='work')
            with self.subTest(skew):
                self.assertEqual((got['seven_day'], got['updated']), (3, NOW))

    def test_old_numbers_give_no_pace_and_no_today(self):
        s = self.poll(NOW, desk={'limits': lim(50, NOW - 90 * MIN)})
        self.assertIsNotNone(s['week_projected'])
        self.assertIsNotNone(self.f.usage()['week']['pace'])
        s = self.poll(NOW, desk={'limits': lim(50, NOW - 2 * DAY)})
        self.assertEqual((s['seven_day'], s['week_projected']), (50, None))
        self.assertEqual(notes.pick([], s, NOW)['text'], 'Your usage numbers are from 2 days ago. New ones come only with a reply, because no computer here can ask for a usage report.')
        away = notes.pick([], self.poll(NOW, desk={'limits': lim(50, NOW - 2 * DAY), 'account': rep(None, error='Not signed in.'), 'features': ['account_usage']}), NOW)
        self.assertEqual(away['text'], 'Your usage numbers are from 2 days ago. The last try to get new ones failed: Not signed in.')
        u = self.f.usage()
        self.assertEqual((u['week']['pct'], u['week']['pace'], u['days'][-1]['used']), (50, None, None))

    def test_an_old_helper_that_still_takes_the_highest(self):
        # It asked for the report itself, and its own merged number is still the one from before.
        s = self.poll(NOW, desk={'limits': lim(90, NOW - HOUR), 'account': rep(NOW - MIN, 3, RESET - DAY)})
        self.assertEqual((s['seven_day'], s['seven_day_reset']), (3, RESET - DAY))

    def test_a_helper_from_before_merged_limits_redraws_the_old_number(self):
        draw = lambda pct, at: {'limits': {'seven_day': pct, 'seven_day_reset': RESET, 'updated': at}}
        self.poll(NOW, tower=draw(90, NOW))
        for k, pct in enumerate((90, 3, 90, 33)):
            t = NOW + HOUR + k * MIN
            s = self.poll(t, tower=draw(pct, t), desk={'limits': lim(3, NOW + HOUR - MIN), 'account': rep(NOW + HOUR - MIN, 3)})
            self.assertEqual(s['seven_day'], 3)

    def test_each_poll_passes_the_report_on_in_that_computers_time(self):
        self.skew = {'laptop': 300}          # its clock is five minutes behind
        acct = {'id': 'work', 'name': 'Work', 'limits': lim(90, NOW - HOUR), 'usage': rep(NOW - MIN, 2)}
        self.poll(NOW, desk={'limits': lim(3, NOW), 'account': rep(NOW - MIN, 3)}, laptop={'limits': lim(90, NOW - HOUR), 'accounts': [acct]})
        self.poll(NOW + 15)
        got = self.reqs['laptop']['said']
        self.assertEqual({k: v['seven_day'] for k, v in got.items()}, {'default': 3, 'work': 2})
        self.assertAlmostEqual(got['default']['updated'], NOW - MIN - 300, delta=1)
        self.assertEqual(list(self.reqs['desk']['said']), ['default'], 'only the accounts it has')
        json.dumps(got)

    def test_another_account_and_the_row_the_apps_read(self):
        acct = {'id': 'work', 'name': 'Work', 'limits': lim(90, NOW - HOUR), 'usage': rep(NOW - MIN, 2)}
        self.poll(NOW, desk={'limits': lim(50, NOW), 'accounts': [acct]})
        self.assertEqual(self.f.limits(account='work')['seven_day'], 2)
        self.assertEqual(self.f.limits()['seven_day'], 50, 'one account never settles another')
        row = next(m for m in self.f.snapshot()['machines'] if m['name'] == 'desk')['accounts'][0]
        self.assertEqual((row['limits']['seven_day'], row['limits']['updated']), (2, NOW - MIN))

    def climb(self, top=90, n=24):
        """A day of polls every hour up to `top`, the report in step."""
        for k in range(n):
            t, pct = NOW - (n - 1 - k) * HOUR, top - (n - 1 - k)
            self.poll(t, desk={'limits': lim(pct, t), 'account': rep(t, pct)})

    def test_today_the_days_and_the_pace_count_from_the_reset(self):
        self.climb()
        before = self.f.history.usage(90, RESET, NOW)[0]
        t = NOW + 10 * MIN                     # inside the 15 minutes between samples: a reset is written down at once
        s = self.poll(t, desk={'limits': lim(2, t), 'account': rep(t, 2)})
        self.assertEqual(self.f.history.today(2, RESET, t), 2.0)
        self.assertEqual((s['week_projected'], s['week_since']), (None, t), 'too early to say')
        self.assertEqual(self.f.history.samples[-1], [t, 2.0])
        t2 = t + 30 * HOUR
        s = self.poll(t2, desk={'limits': lim(17, t2), 'account': rep(t2, 17)})
        self.assertEqual(s['week_projected'], round(17 * (RESET - t) / (t2 - t)))
        days = self.f.usage()['days']
        self.assertEqual([d['used'] for d in days][:-2], [d['used'] for d in before][:-1], 'the days before it stand')
        again = self.server()                  # a restart keeps when it was
        self.assertEqual(again.history.since(RESET), t)
        self.assertEqual(again.history.today(17, RESET, t2), self.f.history.today(17, RESET, t2))
        nxt = RESET + fleet.WEEK
        self.poll(RESET + HOUR, desk={'limits': lim(1, RESET + HOUR, nxt), 'account': rep(RESET + HOUR, 1, nxt)})
        self.assertIsNone(self.f.history.since(nxt), 'the next week is a plain one')
        self.assertEqual(self.f.history.weeks[0]['pct'], 17)

    def test_a_history_that_already_holds_the_drop(self):
        # An older server wrote the low number down as a plain sample, so an update starts with it in the file.
        T = lambda h: NOW - h * HOUR
        for name, samples, cut in (
                ('start', [(T(20), 90), (T(19), 3), (T(9), 3), (T(8), 3)], T(19)),
                ('middle', [(T(30), 60), (T(20), 90), (T(10), 2), (T(5), 3)], T(10)),
                ('end', [(T(30), 60), (T(20), 90), (T(1), 3)], T(1)),
                ('end, low before it too', [(T(40), 2), (T(30), 60), (T(20), 90), (T(1), 3)], T(1)),
                ('twice', [(T(40), 80), (T(30), 1), (T(20), 50), (T(10), 2), (T(5), 3)], T(10)),
                ('not yet', [(T(40), 2), (T(30), 60), (T(1), 90)], NOW),
                ('a wrong reading after it', [(T(20), 90), (T(10), 3), (T(9), 97), (T(8.5), 3)], T(10)),
                ('one sample, high', [(T(1), 90)], NOW),
                ('one sample, low', [(T(1), 3)], None),
                ('empty', [], None)):
            with self.subTest(name):
                self.path.write_text(json.dumps({'account': 'default', 'reset': RESET, 'samples': samples}))
                self.f = self.server()
                ran = []
                for k in range(4):                          # the same report, then a new one
                    t = NOW + k * 10 * MIN
                    s = self.poll(t, desk={'limits': lim(3, NOW), 'account': rep(NOW if k < 2 else t, 3)})
                    ran.append((s['seven_day'], s['week_since']))
                self.assertEqual(ran, [(3, cut)] * 4)
                self.assertGreater(len(self.f.history.samples), 0)
                self.assertIsNotNone(self.f.usage()['days'])
                self.assertEqual(self.server().history.since(RESET), cut, 'a restart keeps it')
                if cut:
                    self.assertLessEqual(self.f.history.today(3, RESET, self.clock[0]), 3)

    def test_the_last_high_sample_a_little_newer_than_the_report(self):
        self.climb()
        t = NOW + HOUR
        self.poll(t + 5, desk={'limits': lim(90, t + 5), 'account': rep(NOW, 90)})
        self.poll(t + 20, desk={'limits': lim(2, t), 'account': rep(t, 2)})
        low = t + 20 * MIN
        self.poll(low)
        for k in (40, 41):
            s = self.poll(t + k * MIN, desk={'limits': lim(2, t + k * MIN), 'account': rep(t + k * MIN, 2)})
            self.assertEqual((s['week_since'], self.f.history.today(2, RESET, t + k * MIN)), (low, 2.0))

    def test_an_error_in_the_history_never_stops_the_poll_or_the_five_hour_limit(self):
        def broken(*a, **kw):
            raise ValueError('odd history')
        end = NOW + 2 * HOUR
        acct = {'id': 'work', 'name': 'Work', 'limits': lim(20, NOW), 'usage': rep(NOW, 20)}
        h = self.f.history
        h.record = h.today = h.since = broken
        self.clock[0], self.said['desk'] = NOW, {'limits': lim(30, NOW, five=70, five_end=end), 'accounts': [acct]}
        self.f.poll()                              # returns, so the poller goes on to after_poll
        self.assertEqual(self.f.history_for('work').last(), (RESET, 20.0), "another account's week is still kept")

        class App:
            state_dir, fleet, clock = Path(tempfile.mkdtemp()), self.f, staticmethod(lambda: NOW)
        b = budget.Budget(App, App.state_dir, ValueError)
        budget._jsave(b.path, {'hard': {'on': True, 'five_hour': 60}})
        self.assertTrue(b.status()['blocking'])
        self.f.limits = broken
        self.f.poll()

    def test_a_reset_that_moves_the_end_earlier_is_taken_only_from_the_report(self):
        self.climb()
        h, t, end = self.f.history, NOW + HOUR, RESET - DAY
        self.assertFalse(h.record(3, end, t), "another account's numbers")
        self.assertEqual(h.reset, RESET)
        self.poll(t, desk={'limits': lim(3, t, end), 'account': rep(t, 3, end)})
        self.assertEqual((h.reset, h.today(3, end, t), h.since(end)), (end, 3.0, t))

    def test_a_computer_that_goes_away_is_not_a_reset(self):
        self.climb(60)
        h, n = self.f.history, len(self.f.history.samples)
        h.record(30, RESET, NOW + HOUR, {'seven_day': 60, 'seven_day_reset': RESET, 'updated': NOW - HOUR})
        self.assertIsNone(h.since(RESET))
        self.assertLess(h.today(60, RESET, NOW + 2 * HOUR), 30)
        self.assertEqual(len(h.samples), n + 1)

    def test_one_wrong_reading_never_makes_a_heavy_day(self):
        self.climb(40)
        h, today = self.f.history, self.f.history.today(40, RESET, NOW)
        t = NOW + 20 * MIN                     # one chat says 97, until the next report
        self.assertEqual(self.poll(t, laptop={'limits': lim(97, t)}, desk={'limits': lim(40, NOW), 'account': rep(NOW, 40)})['seven_day'], 97)
        t += 15 * MIN
        self.assertEqual(self.poll(t, desk={'limits': lim(40, t), 'account': rep(t, 40)})['seven_day'], 40)
        self.assertEqual((h.today(40, RESET, t), h.since(RESET)), (today, None))
        t += 15 * MIN                          # and a report that says 0, until the next one
        self.poll(t, desk={'limits': lim(0, t), 'account': rep(t, 0)}, laptop=None)
        self.assertEqual(h.since(RESET), t)
        t += 15 * MIN
        self.poll(t, desk={'limits': lim(40, t), 'account': rep(t, 40)})
        self.assertEqual((h.today(40, RESET, t), h.since(RESET)), (today, None))

    def test_the_budget_lets_go_after_a_reset(self):
        class App:
            state_dir, fleet, clock = Path(tempfile.mkdtemp()), self.f, staticmethod(lambda: self.clock[0])
        b = budget.Budget(App, App.state_dir, ValueError)
        budget._jsave(b.path, {'daily': 5, 'five_hour': 50, 'hard': {'on': True, 'daily': 6, 'five_hour': 60}})
        self.climb()
        end = NOW + 2 * HOUR
        self.poll(NOW + MIN, desk={'limits': lim(90, NOW, five=70, five_end=end), 'account': rep(NOW, 90, five=70, five_end=end)})
        self.assertTrue(b.status()['blocking'])
        t = NOW + HOUR
        self.poll(t, desk={'limits': lim(90, NOW, five=70, five_end=end), 'account': rep(t, 1, five=1, five_end=end)})
        st = b.status()
        self.assertEqual((st['blocking'], st['over_budget'], st['week'], st['today'], st['five_hour'], st['projected']),
                         (False, False, 1, 1.0, 1, None))


class TextTest(unittest.TestCase):
    def test_reset_times_name_their_zone(self):
        self.assertEqual(budget.when(NOW, NOW, 'UTC')[-4:], ' UTC')
        self.assertRegex(budget.when(RESET, NOW, LA), r'^[A-Z][a-z]{2} [0-9:]+[ap]m P[DS]T$')

    def test_the_note_counts_the_shortfall_from_the_reset(self):
        sm = {'seven_day': 50, 'seven_day_reset': NOW + DAY, 'week_projected': 200, 'week_since': NOW - DAY / 3}
        self.assertIn("run out 16 h before the week resets", notes.pick([], sm, NOW)['text'])


if __name__ == '__main__':
    unittest.main()
