"""Continue at the reset (server/carryon.py in the queue, and agent/sb.py): a chat that stopped at a plan limit carries on
once, by itself, and never when the person has gone on with it. The chats, the clock and the usage numbers are made up."""
import json, sys, threading, time, unittest
from datetime import datetime, timezone
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock
from tests.helpers import assistant, entry, fresh_sb, user, write_transcript
from tests.test_jobs import JobBase, NOW, SID_A
from tests.test_server import MACH
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import carryon, fleet, server  # noqa: E402

T0 = 1_800_000_000.0
HOUR = 3600
SID = 'aaaaaaaa-1111-4222-8333-444444444444'
sid = lambda n: f'{n:08d}-1111-4222-8333-444444444444'  # noqa: E731
ACT = 'Mozilla/5.0 SwitchboardApp/1'


class Chats:
    """Two computers with chats. A chat that is resumed gets a new id, as Claude Code gives it."""
    def __init__(self):
        self.lock, self.calls, self.down = threading.Lock(), [], set()
        self.rows, self.gone, self.jobs, self.n = {'desk': {}, 'tower': {}}, {'desk': [], 'tower': []}, {}, 0
        self.lost = None        # what a resume raises after it went out, or answers with
        self.fails = None       # what its job says
        self.week, self.five = 40.0, 20.0
        self.clock = lambda: T0

    def add(self, sid_, machine='desk', at=T0 - 600, reset=T0 + HOUR, window='five', name='session', **row):
        self.rows[machine][sid_] = dict({'sid': sid_, 'title': f'Chat {sid_[:8]}', 'status': 'idle', 'kind': 'background', 'ctx': 0, 'cold': False,
                                         'mtime': at, 'active': at, 'last_ts': at, 'account': 'default', 'agent': 'claude',
                                         **({'limit_hit': {'at': at, 'name': name, 'window': window, 'reset': reset}} if reset else {})}, **row)

    def __call__(self, target, req, timeout):
        name = 'desk' if target == 'me@x' else 'tower'
        with self.lock:
            if name in self.down:
                raise OSError('No route to host')
            self.calls.append((name, json.loads(json.dumps(req))))
            v = req['verb']
            if v == 'list':
                now = self.clock()
                return {'ok': True, 'sessions': json.loads(json.dumps(list(self.rows[name].values()))), 'replaced': json.loads(json.dumps(self.gone[name])),
                        'limits': {'merged': True, 'five_hour': self.five, 'five_hour_reset': now - now % (5 * HOUR) + 5 * HOUR,
                                   'seven_day': self.week, 'seven_day_reset': T0 + 5 * 86400, 'updated': now},
                        'launcher': {'alive': True}, 'features': ['answer', 'relaunch', 'busy', 'budget_stop']}
            if v == 'busy':
                return {'ok': True, 'live': False, 'subagents': [], 'commands': [], 'replying': False, 'pending': [], 'summary': ''}
            if v == 'resume':
                if self.lost:
                    raise self.lost
                old = self.rows[name].get(req['sid']) or {}
                if 'still' in req and (old.get('limit_hit') or {}).get('at') != req['still']:
                    return {'ok': False, 'error': f'{carryon.WENT_ON}, so nothing was sent.'}
                self.n += 1
                jid = f'{self.n:012x}'
                self.jobs[jid] = self.fails or self.go_on(name, req['sid'], sid(900 + self.n), req.get('prompt'))
                return {'ok': True, 'job': jid}
            if v == 'job':
                return dict(self.jobs[req['id']], ok=True)
            return {'ok': True}

    def go_on(self, name, old, new, prompt):
        row = self.rows[name].pop(old)
        self.gone[name].append(dict(row, by={'machine': name, 'sid': new}))
        row = dict(row, sid=new)
        if prompt:
            row.pop('limit_hit', None)
            row.update(status='busy', last_ts=self.clock())
        self.rows[name][new] = row
        return {'state': 'done', 'sid': new, 'name': row['title']}

    def resumed(self):
        with self.lock:
            return [r for _, r in self.calls if r['verb'] == 'resume']


class Base(unittest.TestCase):
    def setUp(self):
        self.now, self.pushes = [T0], []
        self.f = Chats()
        self.f.clock = lambda: self.now[0]
        self.state, self.cfg = Path(mkdtemp()), Path(mkdtemp())
        self.app = self.boot()

    def boot(self):
        clock = lambda: self.now[0]  # noqa: E731
        app = server.App(fleet.Fleet(MACH, self.f, clock=clock), state_dir=self.state, web_dir=self.state, sleep=lambda s: None, poll_every=0,
                         retry_waits=(0, 0), cfg_dir=self.cfg, pusher=lambda *a: self.pushes.append(a), clock=clock)
        app.set_prefs({'notify': {'jobs': True}})
        app._refresh_soon = app._poll_soon = lambda *a, **k: None
        app.carry_on()
        app.fleet.poll()
        return app

    def poll(self, by=1):
        """The clock moves, the computers are asked again, and the queue looks."""
        self.now[0] += by
        self.app.fleet.poll()
        self.app.feat.later.tick()

    def click(self, s=SID, machine='desk'):
        return self.app.post('/api/later', {'op': 'continue', 'machine': machine, 'sid': s})

    def items(self):
        return self.app.get('/api/later')['items']

    def row(self, s=SID):
        return next(r for m in self.app.sessions()['machines'] for r in m['sessions'] if r['sid'] == s)

    def settle(self):
        for _ in range(500):
            if not any(i['state'] == 'starting' for i in self.items()):
                return self.items()
            time.sleep(0.01)
        self.fail(f'stuck: {self.items()}')

    def refused(self, code, fn, *a, **kw):
        with self.assertRaises(server.HttpError) as e:
            fn(*a, **kw)
        self.assertEqual(e.exception.code, code)
        return str(e.exception)


class CarryOnTest(Base):
    def test_a_click_makes_the_chat_carry_on_once_at_the_reset(self):
        self.f.add(SID)
        self.app.fleet.poll()
        self.assertEqual(self.row()['at_limit'], {'window': 'five', 'limit': '5-hour', 'at': T0 + HOUR + 60})
        r = self.click()
        self.assertEqual((r['item']['state'], r['item']['waiting'], r['item']['chat'], r['item']['can'], r['item']['by']),
                         ('waiting', 'Waiting for the 5-hour limit to reset.', SID, ['cancel', 'move'], 'you'))
        self.assertEqual(self.row()['at_limit']['later'], r['later'])
        self.assertEqual(self.click()['later'], r['later'])  # a second click is the same one
        self.poll(HOUR)
        self.assertEqual(self.f.resumed(), [])
        self.poll(61)
        it = self.settle()[0]
        self.assertEqual((it['state'], it['sid']), ('started', sid(901)))
        for _ in range(4):
            self.poll(60)
        sent, = self.f.resumed()
        self.assertEqual({k: sent.get(k) for k in ('sid', 'message', 'prompt', 'cut', 'still')},
                         {'sid': SID, 'message': True, 'prompt': carryon.SAY_RESET, 'cut': False, 'still': T0 - 600})
        self.assertIs(sent['agreed'], True)
        for _ in range(500):  # (the notification goes out right after the item is settled)
            if self.pushes:
                break
            time.sleep(0.01)
        self.assertEqual([p[0] for p in self.pushes], ['Chat carried on'])

    def test_unchecked_reset_does_not_announce_success(self):
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        self.f.fails = dict(state='done', unchecked=True, bg_id='abcd1234', note='Check Chats.')
        self.poll(2 * HOUR)
        self.settle()
        for _ in range(500):
            if self.pushes:
                break
            time.sleep(0.01)
        self.assertEqual([p[0] for p in self.pushes], ['Chat may not have carried on'])
        self.assertEqual(len(self.f.resumed()), 1)

    def test_only_a_chat_that_stands_at_a_limit_can_wait_for_it(self):
        self.f.add(SID, reset=None)
        self.f.add(sid(2), status='busy')
        self.f.add(sid(3), kind='interactive')
        self.f.add(sid(4), status='waiting')
        self.app.fleet.poll()
        for s in (SID, sid(2), sid(3), sid(4)):
            self.assertNotIn('at_limit', self.row(s))
            self.refused(409, self.click, s)
        self.refused(404, self.click, sid(9))
        self.refused(400, self.click, 'x', 'nowhere')
        self.assertEqual(self.items(), [])

    def test_it_goes_away_when_the_person_goes_on_with_the_chat(self):
        def says(app):
            app.post('/api/message', {'machine': 'desk', 'sid': SID, 'text': 'Go on.'}, ACT)
            for _ in range(500):
                if all(j['state'] in ('done', 'error') for j in list(app.jobs.values())):
                    return
                time.sleep(0.01)

        def elsewhere(app):  # typed in Claude's own app: the next poll says it
            self.f.rows['desk'][SID].pop('limit_hit')

        def again(app):  # it stopped once more: another stop, and nobody asked for that one
            self.f.rows['desk'][SID]['limit_hit'].update(at=T0 + 5, reset=T0 + 6 * HOUR)
        for way in (says, elsewhere, again):
            with self.subTest(way.__name__):
                self.setUp()
                self.f.add(SID)
                self.app.fleet.poll()
                self.click()
                way(self.app)
                n = len(self.f.resumed())
                self.poll(10)
                self.assertEqual(self.items(), [])
                self.poll(2 * HOUR)
                self.assertEqual(len(self.f.resumed()), n)

    def test_a_command_that_ends_at_the_limit_does_not_take_it_out(self):
        """The chat hears of its command, starts a turn and stops at the same limit once more. Nobody went on with it."""
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        row = self.f.rows['desk'][SID]
        hit = row.pop('limit_hit')
        row['status'] = 'busy'
        self.poll()
        self.assertEqual([i['state'] for i in self.items()], ['waiting'])
        row.update(status='idle', limit_hit=dict(hit, at=T0 + 5, reset=hit['reset'] + 30))
        self.poll()
        self.poll(hit['reset'] + 61 - self.app.clock())
        self.assertFalse(self.f.resumed())
        self.assertEqual([i['state'] for i in self.items()], ['waiting'])
        self.poll(2 * HOUR)
        self.assertEqual(self.settle()[0]['state'], 'started')
        self.assertEqual([r['still'] for r in self.f.resumed()], [T0 + 5])

    def test_a_message_that_went_along_and_was_not_sent_is_told(self):
        """The queue sends its own words again, not the person's."""
        later = self.app.feat.later
        for said, quiet in ((1, True), (2, False)):
            with self.subTest(said):
                it = {'id': 'q-1', 'kind': 'message', 'machine': 'desk', 'title': 'Shop', 'state': 'starting', 'job': 's-1', 'created': T0,
                      'when': {'kind': 'reset', 'window': 'five', 'at': T0}, 'chat': {'sid': SID, 'hit': T0, 'account': 'default'},
                      'plan': {'req': {'sid': SID, 'prompt': 'Go on.'}}}
                later.items = [it]
                self.assertEqual(later.finished('s-1', {'state': 'error', 'unsent': True, 'error': 'No route.', 'plan': {'said': [{}] * said}}), quiet)
                self.assertEqual(it['state'], 'waiting')

    def test_the_computer_has_the_last_word(self):
        """The person went on after the last poll: that computer refuses, and nothing is said about it."""
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        self.now[0] += HOUR + 61
        self.app.fleet.poll()
        self.f.rows['desk'][SID]['limit_hit']['at'] = T0 + 1
        self.app.feat.later.tick()
        self.assertEqual(self.settle(), [])
        self.assertEqual((len(self.f.resumed()), self.pushes), (1, []))

    def test_other_settings_keep_it_waiting_under_the_new_id(self):
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        with self.f.lock:
            self.f.go_on('desk', SID, sid(5), None)
        self.poll()
        self.assertEqual([(i['state'], i['chat']) for i in self.items()], [('waiting', sid(5))])
        self.poll(2 * HOUR)
        self.settle()
        self.assertEqual([r['sid'] for r in self.f.resumed()], [sid(5)])

    def test_no_answer_is_unclear_and_never_sent_again_by_itself(self):
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        self.f.lost = fleet.MaybeDelivered('no answer')
        self.poll(2 * HOUR)
        it, = self.settle()
        self.assertEqual((it['state'], it['can']), ('unclear', ['retry', 'clear']))
        self.f.lost = None
        for _ in range(3):
            self.poll(HOUR)
        self.assertEqual(len(self.f.resumed()), 1)
        self.app.post('/api/later', {'op': 'retry', 'id': it['id']})
        self.assertEqual(self.settle()[0]['state'], 'started')
        self.assertEqual(len(self.f.resumed()), 2)

    def test_a_start_that_failed_after_it_began_is_unclear(self):
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        self.f.fails = {'state': 'error', 'error': 'claude ended with an error'}
        self.poll(2 * HOUR)
        self.assertEqual(self.settle()[0]['state'], 'unclear')
        self.f.fails = dict(self.f.fails, unstarted=True)
        self.app.post('/api/later', {'op': 'retry', 'id': self.items()[0]['id']})
        self.assertEqual(self.settle()[0]['state'], 'failed')

    def test_a_restart_in_the_middle_never_sends_it_twice(self):
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        self.now[0] += 2 * HOUR
        self.app.fleet.poll()
        with mock.patch.object(self.app, 'message', side_effect=SystemExit):  # the server ends between the write and the send
            self.assertRaises(SystemExit, self.app.feat.later.tick)
        self.app = self.boot()
        self.poll()
        self.assertEqual([i['state'] for i in self.settle()], ['unclear'])
        self.assertEqual(self.f.resumed(), [])

    def test_a_computer_that_is_off_is_waited_for(self):
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        self.f.down.add('desk')
        self.poll(2 * HOUR)
        self.assertEqual(self.items()[0]['waiting'], 'Waiting for Desk to come online.')
        self.f.down.clear()
        self.poll()
        self.assertEqual(self.settle()[0]['state'], 'started')

    def test_a_chat_that_asks_something_is_left_alone(self):
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        self.f.rows['desk'][SID]['status'] = 'waiting'
        self.poll(2 * HOUR)
        self.assertEqual(self.items()[0]['waiting'], 'Waiting for your answer: this chat is asking something.')
        self.assertEqual(self.f.resumed(), [])

    def test_a_few_at_a_time(self):
        for n in range(1, 7):
            self.f.add(sid(n), machine='desk' if n % 2 else 'tower')
        self.app.fleet.poll()
        for n in range(1, 7):
            self.click(sid(n), 'desk' if n % 2 else 'tower')
        self.poll(2 * HOUR)
        for _ in range(4):
            self.settle()
            self.poll()
        self.assertEqual(len(self.f.resumed()), carryon.AT_ONCE)
        self.assertEqual({i['waiting'] for i in self.items() if i['state'] == 'waiting'}, {'Waiting for its turn. A few chats carry on at a time.'})
        self.poll(carryon.APART)
        for _ in range(4):
            self.settle()
            self.poll()
        self.assertEqual(sorted(r['sid'] for r in self.f.resumed()), [sid(n) for n in range(1, 7)])

    def test_failed_inventory_does_not_discard_a_continuation(self):
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        st = self.app.fleet.state['desk']
        st.update(agents_ok=False, sessions=[])
        self.now[0] += 2 * 86400
        self.app.feat.later.tick()
        self.assertEqual(self.items()[0]['state'], 'waiting')
        self.assertEqual(self.f.resumed(), [])

    def test_stale_inventory_waits_for_a_successful_poll(self):
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        self.now[0] += 2 * 86400
        st = self.app.fleet.state['desk']
        st['slow'] = True
        self.app.feat.later.tick()
        self.assertEqual(self.items()[0]['state'], 'waiting')
        st['sessions'] = []
        self.app.feat.later.tick()
        self.assertEqual(self.items()[0]['state'], 'waiting')
        self.poll()
        self.assertEqual(self.settle()[0]['state'], 'started')

    def test_another_account_or_a_chat_that_is_gone_ends_it_with_the_reason(self):
        self.f.add(SID)
        self.f.add(sid(2))
        self.app.fleet.poll()
        self.click(), self.click(sid(2))
        self.f.rows['desk'][SID]['account'] = 'work'
        del self.f.rows['desk'][sid(2)]
        self.poll()
        self.assertEqual([(i['state'], i.get('error')) for i in self.items()], [('waiting', None), ('failed', 'Its chat runs on another account now.')])
        self.poll(2 * HOUR)
        self.assertEqual(self.items()[0]['waiting'], 'Waiting for Desk to list this chat.')
        self.poll(2 * 86400)
        self.assertIn("Its chat isn't on the list anymore.", [i.get('error') for i in self.items()])
        self.assertEqual(self.f.resumed(), [])


class BudgetTest(Base):
    def budget(self, **kw):
        b = self.app.feat.budget
        real = b.status
        b.status = lambda now=None: dict(real(now), **kw)

    def waits(self, **kw):
        self.setUp()
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        self.budget(**kw)
        self.poll(2 * HOUR)
        it = self.settle()[0]
        return it.get('waiting') or it['state']

    def test_the_budget_and_the_hard_limit_hold_it_and_it_says_so(self):
        self.assertIn("today's budget is used up", self.waits(over_daily=True))
        self.assertIn('budget for the 5 hours', self.waits(over_five_hour=True))
        self.assertIn("today's hard limit is reached", self.waits(blocking=True, hard_reason='daily', over_daily=True))
        self.assertIn('hard limit for the 5 hours', self.waits(blocking=True, hard_reason='five_hour'))
        self.assertEqual(self.waits(week=100.0), 'Waiting for the weekly limit to reset.')
        self.assertEqual(self.f.resumed(), [])
        self.assertEqual(self.waits(lifted=True, over_daily=True), 'started')
        self.assertEqual(self.waits(metered=True, over_daily=True), 'started')

    def test_a_budget_that_cannot_be_read_holds_it(self):
        self.f.add(SID)
        self.app.fleet.poll()
        self.click()
        self.app.feat.budget.status = mock.Mock(side_effect=OSError)
        self.poll(2 * HOUR)
        self.assertEqual(self.items()[0]['waiting'], 'Waiting until Switchboard can read your usage budget.')

    def test_a_chat_the_hard_limit_stopped_carries_on_once_that_lets_go(self):
        self.f.add(SID, reset=None, status='stopped', at=T0)
        self.f.add(sid(2), reset=None, status='stopped', at=T0)
        self.app.fleet.poll()
        b = self.app.feat.budget
        day = b.status()['day']
        b._event({'kind': 'hard', 'day': day, 'stopped': [{'machine': 'desk', 'sid': SID, 'title': 'x'}]})
        self.assertNotIn('at_limit', self.row())
        self.budget(blocking=True, hard_reason='daily')
        a = self.row()['at_limit']
        self.assertEqual((a['window'], a['limit'], a['at'] > T0), ('day', 'daily', True))
        self.assertNotIn('at_limit', self.row(sid(2)))
        self.click()
        self.poll(HOUR)
        self.assertIn("today's hard limit", self.items()[0]['waiting'])
        self.budget(blocking=False)
        self.poll()
        self.assertEqual(self.settle()[0]['state'], 'started')
        self.assertEqual(self.f.resumed()[0]['prompt'], carryon.SAY['day'])


class AlwaysTest(Base):
    def on(self, on=True):
        self.app.post('/api/prefs', {'continue_at_reset': on})

    def test_it_is_off_until_someone_turns_it_on(self):
        self.assertIs(self.app.prefs()['continue_at_reset'], False)
        self.f.add(SID)
        self.poll()
        self.assertEqual(self.items(), [])
        self.refused(400, self.app.post, '/api/prefs', {'continue_at_reset': 'yes'})
        self.on()
        self.assertIs(self.app.sessions()['prefs']['continue_at_reset'], True)
        self.poll()
        self.assertEqual([(i['chat'], i['by']) for i in self.items()], [(SID, 'auto')])

    def test_cancel_while_auto_checks_the_starter(self):
        self.f.add(SID)
        self.app.fleet.poll()
        self.on()
        later = self.app.feat.later
        def resolve(*args, **kw):
            row, now = args[1], self.app.clock()
            with later.lock:
                item = later._put_chat('desk', row, later.carry.stop_of('desk', row, now), 'you', now)
                item['state'] = 'cancelled'
            return 'you'
        from unittest.mock import patch
        with patch.object(self.app.feat.started, 'resolve', side_effect=resolve):
            later._carry_all()
        self.assertEqual([i['state'] for i in self.items()], ['cancelled'])

    def test_one_that_was_cancelled_stays_cancelled_for_that_stop(self):
        self.f.add(SID)
        self.on()
        self.poll()
        lid = self.items()[0]['id']
        self.app.post('/api/later', {'op': 'cancel', 'id': lid})
        self.app.post('/api/later', {'op': 'clear', 'id': lid})
        self.poll()
        self.app = self.boot()
        self.poll()
        self.assertEqual(self.items(), [])
        self.click()  # the person can still ask for it
        self.assertEqual(len(self.items()), 1)
        self.app.post('/api/later', {'op': 'cancel', 'id': self.items()[0]['id']})
        self.f.rows['desk'][SID]['limit_hit'].update(at=T0 + 2)  # the next stop is another one
        self.poll()
        self.assertEqual([i['state'] for i in self.items()], ['waiting', 'cancelled'])

    def test_never_a_chat_claude_started_or_a_reset_that_passed(self):
        self.f.add(SID, spawn='sdk')
        self.f.add(sid(2), reset=T0 - 300)
        self.f.add(sid(3))
        self.on()
        self.app.feat.started.put(f'desk/{SID}', 'claude', 'job', 'api')
        self.poll()
        self.assertEqual([i['chat'] for i in self.items()], [sid(3)])


def said(text, ts='2026-12-07T18:00:00Z', **kw):
    return entry('assistant', ts, **dict({'isApiErrorMessage': True, 'error': 'rate_limit', 'apiErrorStatus': 429,
                                          'message': {'role': 'assistant', 'model': '<synthetic>', 'content': [{'type': 'text', 'text': text}]}}, **kw))


class LimitHitTest(unittest.TestCase):
    def setUp(self):
        self.tmp = mkdtemp()
        self.sb = fresh_sb(self.tmp)

    def hit(self, *rows):
        return self.sb.transcript_stats(write_transcript(self.tmp, [user('2026-12-07T17:00:00Z', 'Go'), *rows]))['hit']

    def test_what_claude_code_says_at_a_limit(self):
        utc = lambda *a: datetime(*a, tzinfo=timezone.utc).timestamp()  # noqa: E731
        for text, window, name, reset in (
                ("You've hit your session limit \u00b7 resets 3pm (America/Los_Angeles)", 'five', 'session', utc(2026, 12, 7, 23)),
                ("You've hit your monthly spend limit \u00b7 your weekly limit resets 1am (America/Los_Angeles)", 'week', 'weekly', utc(2026, 12, 8, 9)),
                ("You've hit your Fable limit \u00b7 resets Dec 8 at 1pm (America/Los_Angeles). /model to switch models.", 'other', 'Fable', utc(2026, 12, 8, 21)),
                ("You've hit your monthly spend limit \u00b7 your Fable limit resets Jan 2 at 1:30pm (UTC)", 'other', 'Fable', utc(2027, 1, 2, 13, 30)),
                ('5-hour limit reached \u2219 resets 19:15 (UTC)', 'five', '5-hour', utc(2026, 12, 7, 19, 15)),
                ('5-hour limit reached \u2219 resets 19:15 (America/Los_Angeles)', 'five', '5-hour', utc(2026, 12, 8, 3, 15)),
                ("You've hit your weekly limit \u00b7 resets Dec 8 at 13:00 (America/Los_Angeles)", 'week', 'weekly', utc(2026, 12, 8, 21)),
                ("You've hit your limit \u00b7 resets 3am (UTC)", 'other', '', utc(2026, 12, 8, 3))):
            with self.subTest(text):
                self.assertEqual(self.hit(said(text)), {'at': utc(2026, 12, 7, 18), 'name': name, 'window': window, 'reset': reset})

    def test_other_errors_are_no_limit(self):
        ok = "You've hit your session limit \u00b7 resets 3pm (UTC)"
        for r in (said('Too many requests. Try again in a moment.'), said("You've hit your monthly spend limit."), said(ok, isApiErrorMessage=None),
                  said('Login reached its time limit \u00b7 Please run /login', error='authentication_failed'), said(ok, isSidechain=True),
                  assistant('2026-12-07T18:00:00Z', ok)):
            self.assertIsNone(self.hit(r))
        self.assertIsNone(self.hit(said("You've hit your session limit \u00b7 resets 99pm (UTC)"))['reset'])

    def test_it_is_over_when_the_chat_goes_on(self):
        s = said("You've hit your session limit \u00b7 resets 3pm (UTC)")
        self.assertIsNone(self.hit(s, user('2026-12-07T18:01:00Z', 'Again')))
        self.assertIsNone(self.hit(s, assistant('2026-12-07T18:01:00Z', 'Sure')))
        self.assertTrue(self.hit(s, user('2026-12-07T18:01:00Z', '<command-name>/usage</command-name>'),
                                 user('2026-12-07T18:01:00Z', 'a note', isMeta=True), assistant('2026-12-07T18:01:00Z', 'No response requested.')))


class StillTest(JobBase):
    def test_a_start_that_waited_is_refused_once_the_chat_went_on(self):
        p = self.transcript(SID_A, str(self.root / 'proj'), NOW - 60)
        with open(p, 'a') as f:
            f.write(json.dumps(said("You've hit your session limit \u00b7 resets 3pm (UTC)")) + '\n')
        hit = self.sb.transcript_stats(p)['hit']['at']
        a = {'sessionId': SID_A, 'id': 'aaaaaaaa', 'kind': 'background', 'status': 'idle', 'pid': 5}
        req = {'verb': 'resume', 'sid': SID_A, 'relaunch': True, 'message': True, 'prompt': 'Carry on.', 'still': hit}
        r = self.sb.rpc(dict(req, still=hit - 1), NOW, agents=[a])
        self.assertIn(self.sb.WENT_ON, r['error'])
        self.assertEqual(self.sb.WENT_ON, carryon.WENT_ON)
        r = self.sb.rpc(dict(verb='busy_send', sid=SID_A, text='Carry on.', still=hit - 1), NOW, agents=[a])  # nor typed into it
        self.assertIn(self.sb.WENT_ON, r['error'])
        self.assertTrue(self.sb.rpc(dict(req, agreed=True), NOW, agents=[a])['ok'])
        with mock.patch.object(self.sb, 'claude_agents', lambda: [a]):
            self.drain()
        self.assertEqual(self.launched.pop()['argv'][-1], 'Carry on.')
        self.assertEqual((self.sb.agreed_take('Carry on.', NOW + 5), self.sb.agreed_take('Carry on.', NOW + 5)), (True, False))
        jid = self.sb.rpc(req, NOW, agents=[a])['job']
        with open(p, 'a') as f:  # the person typed something while it was on its way
            f.write(json.dumps(user('2026-12-07T18:02:00Z', 'Never mind.')) + '\n')
        with mock.patch.object(self.sb, 'claude_agents', lambda: [a]):
            self.drain()
        r = self.sb.rpc({'verb': 'job', 'id': jid}, NOW + 6, agents=[a])
        self.assertEqual((r['state'], self.launched), ('error', []))
        self.assertIn(self.sb.WENT_ON, r['error'])
        self.assertTrue(r.get('unstarted'))


if __name__ == '__main__':
    unittest.main()
