"""Tasks a chat sent (run_on) told apart from the person's own chats: who sent each, what counts as waiting for the
person, the pass that follows them after each poll, and the stop once one has reported."""
import json, sys, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import features, fleet, notes, server  # noqa: E402
from tests.test_dispatch import CHILD, FROM, Box  # noqa: E402
from tests.test_server import MACH  # noqa: E402
from tests.helpers import hub_says  # noqa: E402

OTHER = 'dd' * 4 + '-1111-2222-3333-444444444444'
MINE = 'ee' * 4 + '-1111-2222-3333-444444444444'


BG1 = {('desk', 'bg1')}  # the finished task's chat, open in a terminal


class Rows(Box):
    """Box, with more chats than the one the task started."""
    def __init__(self):
        super().__init__()
        self.more = []  # (machine, row)
        self.no_stop = None  # why the helper refuses a stop
        self.knows = True  # False: it has no job by the id it is asked for

    def __call__(self, target, req, timeout):
        if req['verb'] == 'job' and not self.knows:
            with self.lock:
                self.calls.append(('desk' if target == 'me@x' else 'tower', req))
            return {'ok': False, 'error': 'unknown job'}
        if req['verb'] == 'stop' and self.no_stop:
            with self.lock:
                self.calls.append(('desk' if target == 'me@x' else 'tower', req))
            return {'ok': False, 'error': self.no_stop}
        r = super().__call__(target, req, timeout)
        if req['verb'] == 'list':
            if 'features' not in self.extra:
                r['features'].extend(['stop_if_idle', 'sleep_check'])
            name = 'desk' if target == 'me@x' else 'tower'
            r['sessions'] = r['sessions'] + [dict(row) for m, row in self.more if m == name]
        return r


class SentBase(unittest.TestCase):
    def make(self):
        self.now = [1_000_000.0]
        self.f, self.pushes = Rows(), []
        self.state, cfg = Path(mkdtemp()), Path(mkdtemp())
        (cfg / 'caps.json').write_text(json.dumps({'desk': True, 'tower': True}))
        app = server.App(fleet.Fleet(MACH, self.f), state_dir=self.state, web_dir=self.state, sleep=lambda s: None, poll_every=0,
                         retry_waits=(0, 0), cfg_dir=cfg, pusher=lambda *a: self.pushes.append(a[:3]), clock=lambda: self.now[0])
        app._refresh_soon = lambda *a, **k: None
        hub_says(app.feat.reaper)  # not the hub that may run on this computer
        app.fleet.poll()
        app.feat.dispatch._poll_soon = lambda name: app.fleet.poll_one(name)
        # These are about the chats Claude sent, which are listed only with Show all chats on (tests/test_started.py).
        app.post('/api/prefs', {'show_all_chats': True})
        self.app = app
        return app

    def send(self, **kw):
        body = {'from': {'machine': 'tower', 'sid': FROM}, 'machine': 'desk', 'task': 'Build the iOS widget and run its tests.',
                'folder': 'switchboard', 'mode': 'normal'}
        body.update(kw)
        r = self.app.post('/api/dispatch', body)
        for _ in range(300):  # the launch job runs on its own thread
            if self.task(r['id']).get('sid'):
                return r
            time.sleep(0.01)
        self.fail('the task never got its chat')

    def task(self, did):
        with self.app.feat.dispatch.lock:
            return dict(self.app.feat.dispatch.d.get(did) or {})

    def row(self, sid=CHILD, machine='desk'):
        m = {m['name']: m for m in self.app.sessions()['machines']}[machine]
        return next(s for s in m['sessions'] if s['sid'] == sid)

    def poll(self, later=0):
        self.now[0] += later
        self.f.row and self.f.row.update(mtime=self.f.row.get('mtime', 1.0))
        self.app.fleet.poll()


class Sent(SentBase):
    def test_the_row_says_who_sent_it(self):
        app = self.make()
        self.f.more = [('tower', {'sid': FROM, 'title': 'Ship the widget', 'status': 'busy', 'ctx': 5, 'mtime': self.now[0], 'kind': 'interactive'})]
        r = self.send()
        app.fleet.poll()
        s = self.row()['sent']
        self.assertEqual((s['machine'], s['label'], s['sid'], s['title'], s['id']), ('tower', 'Tower', FROM, 'Ship the widget', r['id']))
        self.assertNotIn('sent', self.row(FROM, 'tower'), "the person's own chat carries nothing")
        self.assertEqual(json.loads((self.state / 'origins.json').read_text())[f'desk/{CHILD}']['sid'], FROM)

    def test_it_outlives_a_rename_the_week_and_a_restart(self):
        app = self.make()
        self.send()
        app.post('/api/action', {'verb': 'rename', 'machine': 'desk', 'sid': CHILD, 'name': 'Widget work'})
        app.fleet.poll()
        self.assertEqual(self.row()['title'], 'Widget work')
        self.assertEqual(self.row()['sent']['machine'], 'tower')
        d = app.feat.dispatch
        with d.lock:  # the task itself is forgotten after a week
            d.d.clear()
            d._save()
        self.assertEqual(self.row()['sent']['sid'], FROM)
        again = features.Dispatch(app, app.feat.auto, server.HttpError)  # a server that starts again reads the file
        self.assertEqual(again.origin(f'desk/{CHILD}')['machine'], 'tower')

    def test_tasks_sent_before_origins_were_kept_are_filled_in(self):
        app = self.make()
        r = self.send()
        (self.state / 'origins.json').unlink()
        again = features.Dispatch(app, app.feat.auto, server.HttpError)
        self.assertEqual(again.origin(f'desk/{CHILD}')['id'], r['id'])
        self.assertTrue((self.state / 'origins.json').exists())

    def test_start_fresh_and_resume_keep_it_and_a_same_topic_guess_does_not(self):
        app = self.make()
        self.send()
        base = {'status': 'idle', 'ctx': 5, 'mtime': self.now[0], 'kind': 'background'}
        self.f.more = [('desk', dict(base, sid=OTHER, title='Widget part 2')), ('desk', dict(base, sid=MINE, title='Holiday plans'))]
        app.fleet.poll()
        app.feat.threads.record(f'desk/{OTHER}', f'desk/{CHILD}', 'fresh')
        s = self.row(OTHER)['sent']
        self.assertEqual((s['machine'], s['sid']), ('tower', FROM))
        self.assertNotIn('id', s, 'the task and its report belong to the first chat')
        self.assertNotIn('sent', self.row(MINE))
        # the links threads guess from a name (same-topic) carry nothing
        self.assertEqual(features.Dispatch._origin_of({'a': {'machine': 'tower'}}, 'b', {'b': ('a', 'same-topic')}), (None, False))
        self.assertEqual(features.Dispatch._origin_of({'a': {'machine': 'tower'}}, 'b', {'b': ('a', 'resumed')})[0], {'machine': 'tower'})

    def test_taking_it_over_makes_it_the_persons_chat_and_back(self):
        app = self.make()
        self.send()
        self.f.row.update(title='Build the iOS widget (for Tower)')
        app.fleet.poll()
        self.assertEqual(app.post('/api/action', {'verb': 'adopt', 'machine': 'desk', 'sid': CHILD})['mine'], True)
        self.assertNotIn('sent', self.row(), 'not even from its old "(for Tower)" name')
        self.assertTrue(self.row()['title'].endswith('(for Tower)'))
        app.post('/api/action', {'verb': 'adopt', 'machine': 'desk', 'sid': CHILD, 'on': False})
        self.assertEqual(self.row()['sent']['sid'], FROM)

    def test_an_old_name_tag_counts_only_for_a_real_machine(self):
        app = self.make()
        base = {'status': 'idle', 'ctx': 5, 'mtime': self.now[0], 'kind': 'background'}
        self.f.more = [('desk', dict(base, sid=OTHER, title='Nov 3 2:10p Check the build (for Tower)')),
                       ('desk', dict(base, sid=MINE, title='Gift ideas (for Mum)'))]
        app.fleet.poll()
        self.assertEqual(self.row(OTHER)['sent'], {'machine': 'tower', 'label': 'Tower'})
        self.assertNotIn('sent', self.row(MINE))

    def test_it_is_followed_and_stopped_without_anyone_checking(self):
        app = self.make()
        r = self.send()
        d = app.feat.dispatch
        self.f.row.update(status='busy', ctx=9000, mtime=self.now[0])
        self.poll()
        d.after_poll()
        self.assertEqual(self.task(r['id'])['state'], 'working')
        self.assertEqual(self.f.verbs('stop'), [])
        self.f.row.update(status='idle', ctx=21000)
        self.poll(30)
        d.after_poll()
        t = self.task(r['id'])
        self.assertEqual((t['state'], t['report']), ('done', self.f.report))
        self.assertEqual(self.f.verbs('stop'), [], 'not the moment it finishes')
        self.assertEqual(self.row()['sent']['done_at'], t['done_at'])
        self.poll(features.SENT_STOP_AFTER + 1)
        d.after_poll()
        self.assertEqual([(n, q['sid']) for n, q in self.f.verbs('stop')], [('desk', CHILD)])
        self.assertEqual(self.row()['sent']['stopped_at'], self.now[0])
        self.assertEqual(self.row()['status'], 'stopped', 'and the board shows it at once')
        d.after_poll()
        self.assertEqual(len(self.f.verbs('stop')), 1, 'once')
        # the sender asks later: the report is the one kept, and now it counts as read
        self.assertNotIn('read_at', self.row()['sent'])
        got = app.get(f'/api/dispatch/{r["id"]}')
        self.assertEqual((got['state'], got['report']), ('done', self.f.report))
        self.assertEqual(self.row()['sent']['read_at'], self.now[0])
        self.assertEqual(len(self.f.verbs('report')), 1)

    def test_unreadable_stars_hold_report_cleanup(self):
        app = self.make()
        did = self.send()['id']
        self.f.row.update(status='idle', ctx=21000)
        self.poll(30)
        app.feat.dispatch.after_poll()
        self.assertEqual(self.task(did)['state'], 'done')
        app.feat.stars.path.write_bytes(b'bad')
        self.poll(features.SENT_STOP_AFTER + 1)
        app.feat.dispatch.after_poll()
        self.assertFalse(self.f.verbs('stop'))

    def test_a_report_taken_back_is_followed_by_the_real_one(self):  # (#938)
        for status in ('busy', 'waiting'):
            for by_check in (False, True):
                with self.subTest(status, by_check=by_check):
                    app = self.make()
                    app.fleet.clock = app.clock
                    did, began = self.send()['id'], self.now[0]
                    check = lambda: app.get(f'/api/dispatch/{did}')  # noqa: E731
                    look = check if by_check else app.feat.dispatch.after_poll
                    self.f.report = 'I will read the files first.'
                    self.f.row.update(status='idle', ctx=21000)
                    self.poll(30)
                    self.assertEqual(check()['report'], self.f.report)
                    self.poll(features.SENT_STOP_AFTER + 1)
                    app.feat.dispatch.after_poll()
                    self.assertTrue(self.task(did)['stopped'])
                    self.f.row.update(status=status, turn_started=began, needs='OK to run npm test')
                    self.poll(30)
                    look()
                    t = self.task(did)
                    self.assertEqual((t['state'], t.get('report'), t.get('read_at'), t.get('stopped')),
                                     ('working' if status == 'busy' else 'asked', None, None, None))
                    self.f.report = 'All read.'
                    self.f.row.update(status='idle', turn_started=None, needs=None, last_ts=self.now[0] + 30)
                    self.poll(30)
                    look()
                    t = self.task(did)
                    self.assertEqual((t['state'], t['report'], 'read_at' in t), ('done', 'All read.', by_check))
                    self.assertEqual(check()['report'], 'All read.')
                    read = self.task(did)['read_at']
                    self.poll(30)
                    check()
                    self.assertEqual(self.task(did)['read_at'], read, 'read once')
                    self.poll(features.SENT_STOP_AFTER + 1)
                    app.feat.dispatch.after_poll()
                    self.assertEqual(len(self.f.verbs('stop')), 2, 'and stopped after the real one')

    def early(self):
        """A task called done in the middle of a turn, with its row still idle: (its id, when the turn began)."""
        app = self.make()
        app.fleet.clock = app.clock
        did, began = self.send()['id'], self.now[0]
        self.f.report = 'I will read the files first.'
        self.f.row.update(status='idle', ctx=21000)
        self.poll(30)
        app.feat.dispatch.after_poll()
        self.assertEqual(self.task(did)['state'], 'done')
        return did, began

    def test_a_poll_during_the_pass_does_not_keep_the_early_report(self):  # (#938)
        for stopped in (False, True):
            with self.subTest(stopped=stopped):
                did, began = self.early()
                d = self.app.feat.dispatch
                if stopped:
                    self.poll(features.SENT_STOP_AFTER + 1)
                    d.after_poll()
                    self.assertTrue(self.task(did)['stopped'])
                self.f.row.update(status='busy', turn_started=began)
                self.poll(30)
                self.f.report, asked = 'All read.', d._too_early

                def then_over(*a):  # the turn ends, and a poll says so right after the first look
                    r = asked(*a)
                    self.f.row.update(status='idle', turn_started=None, last_ts=self.now[0])
                    self.poll()
                    return r
                with mock.patch.object(d, '_too_early', then_over):
                    d.after_poll()
                t = self.task(did)
                self.assertEqual((t['state'], t['report']), ('done', 'All read.'))

    def test_a_slow_look_does_not_put_an_early_report_back(self):  # (#938)
        did, began = self.early()
        d, call, seen = self.app.feat.dispatch, self.app._call, []
        self.poll(features.SENT_STOP_AFTER + 1)

        def slow(name, req, timeout=40):  # the pass asks if it may stop the chat; meanwhile it turns out to work, and a check takes the report back
            if req['verb'] == 'busy' and not seen:
                self.f.row.update(status='busy', turn_started=began)
                self.poll()
                seen.append(self.app.get(f'/api/dispatch/{did}')['state'])
                return {'ok': True, 'live': True}
            return call(name, req, timeout)
        self.app._call = slow
        d.after_poll()
        t = self.task(did)
        self.assertEqual((seen, t['state'], t.get('report')), (['working'], 'working', None))

    def finish(self):
        """A task that has reported and is old enough to stop."""
        r = self.send()
        self.f.row.update(status='idle', ctx=21000, mtime=self.now[0], bg_id='bg1')
        self.poll(30)
        self.app.feat.dispatch.after_poll()
        self.assertEqual(self.task(r['id'])['state'], 'done')
        self.poll(features.SENT_STOP_AFTER + 1)
        return r

    def test_a_task_someone_has_a_use_for_is_not_stopped(self):
        for why, setup in (
                ('marked Keep running', lambda app: app.post('/api/action', {'verb': 'keep', 'machine': 'desk', 'sid': CHILD, 'on': True})),
                ('taken over', lambda app: app.post('/api/action', {'verb': 'adopt', 'machine': 'desk', 'sid': CHILD})),
                ('starred', lambda app: app.post('/api/action', {'verb': 'star', 'machine': 'desk', 'sid': CHILD, 'on': True})),
                ('it has a scheduled task', lambda app: self.f.row.update(sched=True)),
                ('open in a terminal', lambda app: self.f.row.update(kind='interactive')),
                ('stopped at a prompt', lambda app: self.f.row.update(status='waiting')),
                ('working again', lambda app: self.f.row.update(status='busy')),
                ('used since', lambda app: self.f.row.update(last_ts=self.now[0] - 5)),
                ('its subagents still run', lambda app: setattr(self.f, 'busy', {'live': True, 'subagents': ['a'], 'summary': 'One subagent is running.'}))):
            with self.subTest(why):
                app = self.make()
                self.finish()
                setup(app)
                app.fleet.poll()
                app.feat.dispatch.after_poll()
                self.assertEqual(self.f.verbs('stop'), [], why)

    def hub(self, app):
        """A made-up hub for the finished task's chat (bg1), and a clock of its own. look(seconds, answer) is a poll that
        much later, and how many stops were sent by then."""
        rp, t, said = app.feat.reaper, [5000.0], [None]
        rp.mono, rp.opened, rp.has_hub = (lambda: t[0]), (lambda: said[0]), (lambda: True)
        rp._since, rp._heard_at, rp._out = None, features.NEVER, {}

        def look(later, answer):
            t[0] += later
            said[0] = answer
            self.poll(later)
            app.feat.dispatch.after_poll()
            return len(self.f.verbs('stop'))
        return look

    def settle(self, look, answer):
        for _ in range(4):
            self.assertEqual(look(11, answer), 0)

    def test_a_hub_that_does_not_say_what_is_open_stops_nothing(self):
        # After five minutes of silence nothing counted as open, and a chat open in a terminal was stopped.
        app = self.make()
        look, r = self.hub(app), self.finish()
        self.settle(look, BG1)
        for later in (11, 60, features.OPEN_TRUST, 3600):
            self.assertEqual(look(later, None), 0, f'{later} s more without an answer')
        self.assertNotIn('stopped', self.task(r['id']), 'it is not given up on')
        for _ in range(3):
            self.assertEqual(look(11, set()), 0, 'it has not answered for half a minute yet')
        self.assertEqual(look(11, set()), 1, 'the hub answers, and it is closed')

    def test_an_app_that_was_away_for_a_moment(self):
        app = self.make()
        look = self.hub(app)
        self.finish()
        self.settle(look, BG1)
        self.assertEqual(look(11, set()), 0, 'its link broke')
        self.assertEqual(look(11, BG1), 0, 'and it is back')
        for _ in range(3):
            self.assertEqual(look(11, set()), 0, 'the half minute starts over')
        self.assertEqual(look(11, set()), 1, 'closed for real')

    def test_a_clock_set_back_keeps_no_old_answer(self):
        app = self.make()
        self.assertIs(features.Reaper(app, self.state / 'r.json').mono, time.monotonic)
        look = self.hub(app)
        self.finish()
        self.settle(look, BG1)
        for _ in range(3):
            look(11, set())
        self.now[0] -= 3600
        self.assertEqual(look(11, BG1), 0, 'the hub is asked again all the same')
        self.now[0] += 3600
        self.assertEqual(look(11, BG1), 0)

    def test_the_server_restarted_while_an_app_is_away(self):
        app = self.make()
        look = self.hub(app)  # nothing was heard before
        self.finish()
        self.assertEqual(look(0, features.Open(up=9000)), 0, 'its first answer is one look, not half a minute')
        self.assertEqual(look(11, features.Open(up=9011)), 0)
        self.assertEqual(look(11, features.Open(BG1, 9022)), 0, 'the app is back')
        self.assertEqual(look(11, features.Open(BG1, 9033)), 0)

    def test_the_hub_restarted(self):
        for up in (True, False):  # an older hub does not say when it started
            with self.subTest(up=up):
                app = self.make()
                look = self.hub(app)
                self.finish()
                self.f.calls.clear()
                hub = lambda rows, secs: features.Open(rows, secs if up else None)
                self.settle(look, hub(BG1, 9000))
                self.assertEqual(look(50, hub((), 3)), 0, 'between two questions')
                self.assertEqual(look(20, hub((), 23)), 0)
                self.assertEqual(look(5, hub(BG1, 28)), 0, 'the app is back')

    def test_a_chat_opened_and_lost_to_a_restart_between_two_questions(self):
        app = self.make()  # the one case that needs the hub's `up`: no answer ever named the chat
        look = self.hub(app)
        self.finish()
        self.assertEqual(look(0, features.Open(up=9000)), 0)
        self.assertEqual(look(29, features.Open(up=9029)), 0)
        self.assertEqual(look(20, features.Open(up=2)), 0)
        self.assertEqual(look(20, features.Open(up=22)), 0)
        self.assertEqual(look(20, features.Open(up=42)), 1)

    def test_a_silence_between_two_questions(self):
        app = self.make()
        look = self.hub(app)
        self.finish()
        self.assertEqual(look(0, set()), 0)
        self.assertEqual(look(3600, set()), 0, 'nothing was asked for an hour')
        self.assertEqual(look(20, set()), 0)
        self.assertEqual(look(20, set()), 1)

    def test_without_a_hub_a_finished_task_is_still_stopped(self):
        app = self.make()
        app.feat.reaper.opened, app.feat.reaper.has_hub = lambda: None, lambda: False
        self.finish()
        app.feat.dispatch.after_poll()
        self.assertEqual(len(self.f.verbs('stop')), 1, 'no hub by choice: there are no terminals to ask about')

    def test_its_helper_has_the_last_word_on_the_stop(self):
        app = self.make()
        self.f.extra = {'features': ['stop_if_idle']}
        r = self.finish()
        self.f.no_stop = 'It is about to wake up on its own.'
        d = app.feat.dispatch
        for _ in range(5):
            d.after_poll()
            self.poll(20)
        (_, req), = self.f.verbs('stop')
        self.assertEqual((req['if_idle'], req['idle_s']), (True, features.SENT_STOP_AFTER))
        self.assertNotIn('stopped', self.task(r['id']))
        self.poll(features.AUTO_RETRY)
        self.f.no_stop = None
        d.after_poll()
        self.assertEqual(len(self.f.verbs('stop')), 2, 'asked again later, however often it said no')
        self.assertEqual(self.task(r['id'])['stopped'], self.now[0])

    def test_report_cleanup_waits_for_conditional_stop_support(self):
        for agent, old in (('claude', []), ('codex', ['stop_if_idle'])):
            with self.subTest(agent=agent):
                app = self.make()
                r = self.finish()
                self.f.row.update(agent=agent)
                self.f.extra = {'features': old}
                self.poll()
                app.feat.dispatch.after_poll()
                self.assertFalse(self.f.verbs('stop'))
                self.assertNotIn('stopped', self.task(r['id']))

                self.f.extra = {'features': ['stop_if_idle', 'sleep_check']}
                self.f.no_stop = 'The chat received another message.'
                self.poll()
                app.feat.dispatch.after_poll()
                (_, req), = self.f.verbs('stop')
                self.assertEqual((req['if_idle'], req['idle_s']), (True, features.SENT_STOP_AFTER))
                self.assertNotIn('stopped', self.task(r['id']))
                self.f.no_stop = None
                self.poll(features.AUTO_RETRY)
                app.feat.dispatch.after_poll()
                self.assertEqual(self.task(r['id'])['stopped'], self.now[0])

    def test_cleanup_does_not_repeatedly_ask_unsupported_helpers_to_stop(self):
        for agent, platform in (('codex', 'windows'), (fleet.AGY, 'linux')):
            with self.subTest(agent=agent):
                app = self.make()
                self.finish()
                self.f.extra = {'os': platform}
                self.f.row.update(agent=agent)
                self.poll()
                app.feat.dispatch.after_poll()
                self.assertFalse(self.f.verbs('stop'))

    def test_a_quiet_hour_writes_nothing(self):
        app = self.make()
        ids = [self.send()['id'] for _ in range(3)]
        app.post('/api/action', {'verb': 'keep', 'machine': 'desk', 'sid': CHILD, 'on': True})
        self.f.row.update(status='idle', ctx=21000, mtime=self.now[0])
        d, saves = app.feat.dispatch, []
        self.poll(30)
        d.after_poll()
        self.assertEqual({self.task(i)['state'] for i in ids}, {'done'})
        save = d._save
        d._save = lambda: (saves.append(1), save())
        for _ in range(180):
            self.poll(20)
            d.after_poll()
        self.assertEqual(len(saves), 0)
        with d.lock:
            for i in ids:
                d.d[i]['note'] = 'old'
                d.d[i].update(state='working')
        self.f.row.update(status='busy')  # news on all three that is no report and no stop
        self.poll(20)
        d.after_poll()
        self.assertEqual(len(saves), 1, 'one write for the pass')

    def test_a_star_taken_away_lets_it_stop(self):
        app = self.make()
        self.finish()
        star = lambda on: app.post('/api/action', {'verb': 'star', 'machine': 'desk', 'sid': CHILD, 'on': on})
        star(True)
        app.feat.dispatch.after_poll()
        self.assertEqual(self.f.verbs('stop'), [])
        star(False)
        app.feat.dispatch.after_poll()
        self.assertEqual(len(self.f.verbs('stop')), 1)

    def test_a_machine_that_is_away_is_asked_again_later(self):
        app = self.make()
        r = self.finish()
        self.f.down.add('desk')
        app.fleet.poll()
        app.feat.dispatch.after_poll()
        self.assertNotIn('stopped', self.task(r['id']))
        self.f.down.clear()
        app.fleet.poll()
        app.feat.dispatch.after_poll()
        self.assertEqual(len(self.f.verbs('stop')), 1)

    def test_its_launch_is_not_pushed_to_the_phone(self):
        self.make()
        self.send()
        time.sleep(0.05)
        self.assertEqual(self.pushes, [])

    def test_history_marks_and_filters_them(self):
        app = self.make()
        self.send()
        self.f.more = [('desk', {'sid': MINE, 'title': 'My chat', 'status': 'idle', 'ctx': 5, 'mtime': self.now[0], 'kind': 'interactive'})]
        app.fleet.poll()
        q = lambda **kw: app.feat.browse.query({k: [v] for k, v in kw.items()})
        both = q()
        self.assertEqual({r['sid']: bool(r.get('sent')) for r in both['rows']}, {CHILD: True, MINE: False})
        self.assertEqual(both['facets']['sent'], 1)
        self.assertEqual([r['sid'] for r in q(by='claude')['rows']], [CHILD])
        self.assertEqual([r['sid'] for r in q(by='you')['rows']], [MINE])
        with self.assertRaises(ValueError):
            q(by='robots')


class Restart(SentBase):
    """The server restarts in the middle of a launch: the task says how that ended, with nobody calling check()."""
    def cut(self, verb, features=(), knows=True, later=60, away=False):
        """A task whose launch hangs at `verb`, as the files on disk have it, and a server started on them `later`.
        verb 'submit': between the task and its job; 'drive': between its job and the call. knows: Desk has the job."""
        app, gate, at = self.make(), threading.Event(), threading.Event()
        self.addCleanup(gate.set)
        self.f.extra = {'features': list(features)}
        app.fleet.poll()
        state = Path(mkdtemp())  # a copy: the first server's thread goes on writing to its own

        def copy():
            for f in ('jobs.json', 'dispatch.json'):
                if (self.state / f).exists():
                    (state / f).write_text((self.state / f).read_text())
        submit = app._submit
        if verb == 'submit':
            app._submit = lambda *a: (copy(), submit(*a))[1]
        if verb == 'drive':
            app._drive = lambda jid: (copy(), at.set())

        def slow(target, req, timeout, box=self.f):
            if req['verb'] == verb:
                at.set()
                gate.wait(20)
            return box(target, req, timeout)
        app.fleet.transport = slow
        r = app.post('/api/dispatch', {'from': {'machine': 'tower', 'sid': FROM}, 'machine': 'desk', 'task': 'Build it.'})
        if verb != 'submit':
            self.assertTrue(at.wait(10))
        if verb not in ('submit', 'drive'):
            copy()
        self.sent, self.f, self.now[0] = self.f, Rows(), self.now[0] + later
        self.f.extra, self.f.knows = {'features': list(features)}, knows
        self.f.down.update(['desk'] if away else [])
        self.f.row = {'_m': 'desk', 'sid': CHILD, 'title': 'x', 'status': 'busy', 'ctx': 0, 'mtime': 1.0, 'kind': 'background'}
        self.app = server.App(fleet.Fleet(MACH, self.f), state_dir=state, web_dir=state, sleep=lambda s: None, poll_every=0,
                              retry_waits=(0, 0), cfg_dir=Path(mkdtemp()), clock=lambda: self.now[0])
        self.app._refresh_soon = lambda *a, **k: None
        self.app.fleet.poll()
        if away:
            self.retrying = threading.Event()
            resume = threading.Event()
            self.addCleanup(resume.set)
            self.app.sleep = lambda _: (self.retrying.set(), resume.wait(30))
            self.resume = resume
        self.app.carry_on()  # as main does once it is up
        return r

    def test_a_launch_the_restart_lost(self):
        r = self.cut('start')
        self.assertEqual(self.app.jobs[r['job']]['state'], 'error')
        self.app.feat.dispatch.after_poll()
        t = self.task(r['id'])
        self.assertEqual((t['state'], t['error'], t['done_at']), ('failed', self.app.jobs[r['job']]['error'], self.now[0]))
        self.assertIn('may have gone through. Ask the user', t['error'])  # Desk had the call, and its helper takes no id
        self.assertFalse(self.app.feat.reaper.auto_waited_on('tower', FROM), 'the chat that sent it may sleep again')
        self.assertEqual(json.loads((self.app.state_dir / 'dispatch.json').read_text())[r['id']]['state'], 'failed')

    def ends(self, r, want):
        for _ in range(500):
            self.app.feat.dispatch.after_poll()
            t = self.task(r['id'])
            if t['state'] == want:
                return t
            time.sleep(0.01)
        self.fail(f'stuck at {t}')

    def test_a_start_that_was_on_its_way_is_looked_up_on_its_computer(self):
        r = self.cut('start', ['start_id'])
        self.assertEqual(self.ends(r, 'working')['sid'], CHILD)
        want = {q['id'] for _, q in self.f.verbs('job')}
        self.assertEqual(want, {json.loads((self.app.state_dir / 'jobs.json').read_text())[r['job']]['want']})
        self.assertEqual(self.f.verbs('start'), [])

    def test_a_start_its_computer_never_got(self):
        r = self.cut('start', ['start_id'], knows=False, later=5)
        self.assertIn('restarted before this reached Desk', self.ends(r, 'failed')['error'])
        self.assertEqual([q.get('drop') for _, q in self.f.verbs('job')], [True], 'called off there, so once is enough')

    def test_dispatch_save_before_start_even_after_restart(self):
        for uncertain in (False, True):
            app = self.make()
            real = server.durable.put
            def fail(path, text, **kw):
                if Path(path).name == 'dispatch.json':
                    if uncertain:
                        real(path, text, **kw)
                        raise server.durable.Unsure('lost confirmation')
                    raise OSError('disk full')
                return real(path, text, **kw)
            body = {'id': 'd-0123456789ab', 'from': {'machine': 'tower', 'sid': FROM},
                    'machine': 'desk', 'task': 'Build it.', 'request_id': 'first-attempt'}
            with mock.patch.object(server.durable, 'put', fail), mock.patch.object(app, '_submit') as send, \
                    mock.patch.object(app.feat.later, 'add') as queue:
                with self.assertRaises(server.HttpError):
                    app.feat.dispatch.start(dict(body, when='on', id='d-111111111111'))
                with self.assertRaises(server.HttpError):
                    app.once('a' * 32, lambda: app.post('/api/dispatch', body))
                send.assert_not_called()
                queue.assert_not_called()
            old = app.feat.dispatch
            again = type(old)(app, old.auto, server.HttpError)
            again.later = old.later
            app.feat.dispatch = again
            with mock.patch.object(app, '_submit') as send:
                for key in ('b', 'c'):
                    app.once(key * 32, lambda: app.post('/api/dispatch', dict(body, request_id=key * 32)))
                self.assertEqual(send.call_count, 0 if uncertain else 1)

    def test_a_start_is_not_sent_when_that_cannot_be_saved(self):
        app = self.make()
        self.f.extra = {'features': ['start_id']}
        app.fleet.poll()
        real = server.durable.put

        def put(path, text, **kw):
            if Path(path).name == 'jobs.json' and '"want"' in text:
                raise OSError(28, 'No space left on device')
            return real(path, text, **kw)
        with mock.patch.object(server.durable, 'put', put):
            r = app.post('/api/dispatch', {'from': {'machine': 'tower', 'sid': FROM}, 'machine': 'desk', 'task': 'Build it.'})
            self.assertIn("couldn't save", self.ends(r, 'failed')['error'])
        self.assertEqual(self.f.verbs('start'), [])

    def test_a_computer_that_cannot_say_whether_it_got_the_start(self):
        r = self.cut('start', ['start_id'], knows=False, later=86400)  # it has thrown its old jobs away by now
        self.assertIn('Ask the user', self.ends(r, 'failed')['error'])
        r = self.cut('start', ['start_id'], later=5, away=True)
        self.assertTrue(self.retrying.wait(10))
        self.assertEqual(self.task(r['id'])['state'], 'starting')
        self.now[0] += server.WATCH_FOR + 1
        self.resume.set()
        self.assertIn('Ask the user', self.ends(r, 'failed')['error'])

    def test_a_restart_before_the_start_went_out(self):
        r = self.cut('drive', ['start_id'])
        self.assertIn('restarted before this reached the computer', self.ends(r, 'failed')['error'])
        self.assertEqual(self.sent.verbs('start'), [])

    def test_a_restart_between_the_task_and_its_job(self):
        r = self.cut('submit')
        self.assertIn('may have started', self.ends(r, 'failed')['error'])
        self.assertEqual(self.app.get(f'/api/dispatch/{r["id"]}')['state'], 'failed', 'known, not a 404')

    def test_a_launch_that_reached_its_computer_is_followed(self):
        r = self.cut('job')
        for _ in range(300):
            if self.task(r['id']).get('sid'):
                break
            time.sleep(0.01)
        self.app.feat.dispatch.after_poll()
        t = self.task(r['id'])
        self.assertEqual((t['state'], t['sid']), ('working', CHILD))
        self.assertTrue(self.app.feat.reaper.auto_waited_on('tower', FROM))

    def test_a_launch_nobody_remembers(self):
        r = self.cut('start')
        self.app.jobs.clear()
        self.app.feat.dispatch.after_poll()
        t = self.task(r['id'])
        self.assertEqual(t['state'], 'failed')
        self.assertIn('lost track', t['error'])


class Asked(SentBase):
    """A task that asked something is not done: its question goes to the chat that sent it, then to the person."""
    ASK = 'Built it.\n\nWhich icon should it use?\n- the round one\n- the square one'
    QUESTION = 'Which icon should it use?\n- the round one\n- the square one'

    def setUp(self):
        self.app = self.make()
        self.app.fleet.clock = self.app.clock
        self.app.post('/api/prefs', {'show_all_chats': False})  # as most people have it: listed only when it needs them
        self.boss = {'sid': FROM, 'title': 'Ship the widget', 'status': 'busy', 'ctx': 5, 'mtime': self.now[0], 'kind': 'interactive'}
        self.f.more = [('tower', self.boss)]
        self.id = self.send()['id']

    def turn(self, later=30, **row):
        self.now[0] += later
        self.f.row.update(dict({'ctx': 21000, 'last_ts': self.now[0], 'active': self.now[0], 'mtime': self.now[0]}, **row))
        self.look()

    def look(self, later=0):
        self.poll(later)
        self.app.feat.dispatch.after_poll()

    def asks(self, **row):
        self.f.report = self.ASK
        self.turn(status='idle', **row)

    def check(self):
        return self.app.get(f'/api/dispatch/{self.id}')

    def listed(self):
        rows = [s for m in self.app.sessions()['machines'] if m['name'] == 'desk' for s in m['sessions'] if s['sid'] == CHILD]
        return [(s['status'], s['activity']) for s in rows]

    def note(self):
        return (self.app.sessions()['summary']['note'] or {}).get('kind') == 'need'

    def test_a_question_in_plain_words(self):
        self.asks()
        self.assertEqual(self.task(self.id)['state'], 'asked')
        self.assertEqual(self.listed(), [], 'the chat that sent it is still working: it gets the question first')
        c = self.check()
        self.assertEqual((c['state'], c['question'], c['report'], c['question_read']), ('asked', self.QUESTION, self.ASK, False))
        self.assertIn('pass_on', c['note'])
        self.assertTrue(self.check()['question_read'])
        n = len(self.f.verbs('report'))
        self.look(7200)
        self.assertEqual(self.task(self.id)['state'], 'asked')
        self.assertEqual(self.f.verbs('stop'), [], 'never stopped by the 120 second rule')
        self.assertEqual(len(self.f.verbs('report')), n, 'nothing new, so its report is not read again')
        self.turn(status='busy')  # answered
        c = self.check()
        self.assertEqual((c['state'], c['report'], c.get('question')), ('working', None, None))
        self.f.report = 'All done.'
        self.turn(status='idle')
        self.assertEqual((self.check()['state'], self.check()['report']), ('done', 'All done.'))

    def test_a_report_that_cannot_be_read_is_not_done(self):
        self.f.no_report = OSError('timed out')
        self.asks()
        c = self.check()
        self.assertEqual((c['state'], c['report']), ('working', None))
        self.assertIn("couldn't be read", c['note'])
        n = len(self.f.verbs('report'))
        self.look()
        self.assertEqual(len(self.f.verbs('report')), n, 'not asked again at every look')
        for _ in range(12):  # an hour of no answer ends nothing
            self.look(features.UNREAD_MAX)
        self.assertGreater(len(self.f.verbs('report')), n + 8)
        self.assertEqual((self.task(self.id)['state'], self.f.verbs('stop')), ('working', []))
        self.f.no_report = None
        self.look(features.UNREAD_MAX)
        c = self.check()
        self.assertEqual((c['state'], c['question']), ('asked', self.QUESTION))
        self.assertNotIn('unread', self.task(self.id))
        self.look(features.SENT_STOP_AFTER + 1)
        self.assertEqual(self.f.verbs('stop'), [])

    def test_a_finish_read_at_the_second_try_is_done_and_stopped(self):
        self.f.report, self.f.no_report = 'All done.', OSError('timed out')
        self.turn(status='idle')
        self.f.no_report = None
        self.look(features.UNREAD_WAIT + 1)
        self.assertEqual((self.check()['state'], self.check()['report']), ('done', 'All done.'))
        self.look(features.SENT_STOP_AFTER + 1)
        self.assertEqual(len(self.f.verbs('stop')), 1)

    def test_a_question_stays_when_the_next_message_cannot_be_read(self):
        self.asks()
        self.check()
        self.f.no_report = OSError('timed out')
        self.turn(status='idle')
        c = self.check()
        self.assertEqual((c['state'], c['question'], c['question_read']), ('asked', self.QUESTION, True))
        self.f.no_report, self.f.report = None, 'All done.'
        self.look(features.UNREAD_WAIT + 1)
        self.assertEqual(self.check()['state'], 'done')

    def test_a_machine_that_answers_with_errors_fails_the_task_and_its_chat_is_left_alone(self):
        for error, tries in (('disk error', features.UNREAD_ERRORS), ('session not found on this computer', 1)):
            with self.subTest(error):
                self.setUp()
                self.f.no_report = error
                self.turn(status='idle')
                for i in range(tries - 1):
                    self.assertEqual(self.task(self.id)['state'], 'working', i)
                    self.look(features.UNREAD_MAX)
                c = self.check()
                self.assertEqual((c['state'], c['report']), ('failed', None))
                self.look(features.SENT_STOP_AFTER + 1)
                self.assertEqual(self.f.verbs('stop'), [])

    def test_two_looks_at_once_and_only_one_could_read_it(self):
        self.f.report = 'All done.'
        d, call = self.app.feat.dispatch, self.app._call
        self.turn(status='busy')
        self.now[0] += 30
        self.f.row.update(status='idle', last_ts=self.now[0])
        self.app.fleet.poll()

        def late(name, req, timeout=40):  # the pass reads it while this check waits in vain
            if req['verb'] == 'report':
                self.app._call = call
                d.after_poll()
                raise OSError('timed out')
            return call(name, req, timeout)
        self.app._call = late
        c = self.check()
        self.assertEqual((c['state'], c['report'], self.task(self.id)['state']), ('done', 'All done.', 'done'))

    def test_blocked_is_not_called_a_question(self):
        """Claude Code says blocked of a chat that wants something and of one that couldn't do everything. Only that is passed on."""
        left = '**Left:** the two calls. They need a chat the user started directly, or the user running them. '
        for end in (left + "Nothing needs the user's decision, so the to-do list is unchanged.",
                    left + 'I have nothing for the user to decide, so I added nothing to their to-do list.',
                    left + 'To get them, ask the chat that started this one to allow it.', left + 'Each call was made once.',
                    'Tell me which icon to use.', 'I need the API key to go on.', 'I can do A or B. Your call.', '- Tell me which port to use.\n- Send me the key.',
                    'Sag mir bitte, welches Symbol ich nehmen soll.', 'Should I go on?\n\nNothing is changed so far.'):
            with self.subTest(end):
                self.setUp()
                self.f.report = f'Built it.\n\n**Changed:** app/Widget.swift\n\n{end}'
                self.turn(status='idle', state='blocked')
                c = self.check()
                self.assertEqual((c['state'], c['asked'], c['question'], c['blocked'], c['report']), ('asked', 'report', None, True, self.f.report))
                for words in ('It may want something, or it may not have finished', 'Read the end of its report', "If it doesn't ask for anything, don't pass it on"):
                    self.assertIn(words, c['note'])
                self.assertNotIn('ended with a question', c['note'])
                self.assertTrue(self.check()['question_read'])
                self.look(features.SENT_STOP_AFTER + 1)
                self.assertEqual((self.check()['state'], self.f.verbs('stop')), ('asked', []))

    def test_blocked_with_a_question_at_the_end_is_one(self):
        self.asks(state='blocked')
        c = self.check()
        self.assertEqual((c['state'], c['question'], c.get('blocked')), ('asked', self.QUESTION, None))
        self.assertIn('ended with a question', c['note'])

    def test_a_second_report_after_a_blocked_one(self):
        for seen_working in (True, False):  # False: all of it between two looks
            with self.subTest(seen_working):
                self.setUp()
                self.f.report = 'Did one of two.\n\n**Left:** the other one.'
                self.turn(status='idle', state='blocked')
                self.assertTrue(self.check()['blocked'])
                if seen_working:
                    self.turn(status='busy', state='working')
                    c = self.check()
                    self.assertEqual((c['state'], c['report'], c.get('blocked')), ('working', None, None))
                self.f.report = 'All done.'
                self.turn(status='idle', state='done')
                c = self.check()
                self.assertEqual((c['state'], c['report'], c.get('blocked'), c.get('note')), ('done', 'All done.', None, None))

    def test_blocked_sub_chat_is_not_a_question(self):
        dispatch = self.app.feat.dispatch
        dispatch.d[self.id].update(sid=CHILD, sub=True, state='asked', blocked=True, seen_use=self.now[0])
        r = dispatch.d[self.id]
        row = {'sid': r['sid'], 'status': 'idle', 'state': 'blocked', 'activity': 'needs'}
        dispatch.surface([{'name': r['machine'], 'sessions': [row]}])
        self.assertEqual(row['activity'], 'quiet')
        self.assertNotIn('needs', row)

    def test_a_blocked_one_that_is_passed_on(self):
        """The person is told that it stopped, not that its last paragraph is a question."""
        self.f.report = 'Did one of two.\n\n**Left:** the other one.'
        self.turn(status='idle', state='blocked')
        self.check()
        self.app.post(f'/api/dispatch/{self.id}/pass_on', {})
        self.assertEqual(self.listed(), [('waiting', 'needs')])
        self.assertEqual((self.row()['needs'], self.row()['sent']['question']), (features.BLOCKED_NEEDS, ''))
        self.assertIn('The user sees it in Needs you', self.check()['note'])

    def test_what_the_chat_that_started_a_blocked_sub_chat_is_told(self):
        note = features.Dispatch._blocked_note
        self.assertIn("answer it yourself with tell_chat whenever you can; only ask the user as a last resort. If it doesn't, don't tell the user that it asked a question.", note({'sub': True}, 'Desk'))
        self.assertIn('you can still answer it with tell_chat', note({'sub': True, 'passed_on': 5}, 'Desk'))

    def test_an_agent_that_was_refused_permission_is_not_done(self):
        needs = 'Antigravity asked for permission and was refused without you. The chat says why.'
        for report in ('', 'I will run the tests now.'):
            self.f.report = report
            self.turn(status='idle', state='blocked', agent='antigravity', needs=needs)
            c = self.check()
            self.assertEqual((c['state'], c['question']), ('asked', needs), report)

    def test_it_needs_the_person_once_it_is_passed_on(self):
        self.asks()
        self.check()
        self.assertEqual((self.listed(), self.note()), ([], False))
        self.app.post(f'/api/dispatch/{self.id}/pass_on', {})
        self.assertEqual((self.listed(), self.note()), ([('waiting', 'needs')], True))
        self.assertEqual(self.row()['sent']['question'], self.QUESTION)
        self.assertIn('Needs you', self.check()['note'])
        self.look(60)
        self.assertEqual(self.listed(), [('waiting', 'needs')], 'and stays there')
        self.turn(status='busy')
        self.assertEqual(self.listed(), [])
        with self.assertRaises(server.HttpError) as e:
            self.app.post(f'/api/dispatch/{self.id}/pass_on', {})
        self.assertEqual(e.exception.code, 409)
        with self.assertRaises(server.HttpError) as e:
            self.app.post('/api/dispatch/d-000000000000/pass_on', {})
        self.assertEqual(e.exception.code, 404)

    def test_it_needs_the_person_when_the_chat_that_sent_it_is_gone(self):
        for why, go in (('stopped', lambda: self.boss.update(status='stopped')), ('off the list', lambda: self.f.more.clear()),
                        ('its computer is away', lambda: self.f.down.add('tower'))):
            with self.subTest(why):
                self.setUp()
                self.asks()
                self.assertEqual(self.listed(), [])
                go()
                self.look()
                self.assertEqual(self.listed(), [('waiting', 'needs')])

    def test_it_needs_the_person_when_nobody_reads_it(self):
        self.asks()
        self.boss.update(status='idle', last_ts=self.now[0])
        self.look(features.ASK_GRACE - 5)
        self.assertEqual(self.listed(), [])
        self.look(10)
        self.assertEqual(self.listed(), [('waiting', 'needs')])
        self.check()
        self.assertEqual(self.listed(), [], 'read after all: it is with that chat again')

    def test_a_structured_question(self):
        ask = {'kind': 'questions', 'summary': 'Which icon?', 'source': 'question_tool',
               'questions': [{'q': 'Which icon?', 'options': ['Round', 'Square']}]}
        self.turn(status='waiting', ask=ask)
        c = self.check()
        self.assertEqual((c['state'], c['question'], c['asked']), ('asked', 'Which icon?\n- Round\n- Square', 'question'))
        self.assertEqual(self.listed(), [('waiting', 'needs')])
        self.look(600)
        self.assertEqual(self.f.verbs('stop'), [])

    def test_a_permission_prompt(self):
        self.turn(status='waiting', needs='Run npm install')
        c = self.check()
        self.assertEqual((c['state'], c['question'], c['asked'], c['report']), ('asked', 'Run npm install', 'permission', None))
        self.assertEqual((self.listed(), self.note()), ([('waiting', 'needs')], True), 'only the person can allow it')
        self.turn(status='busy')
        self.assertEqual(self.check()['state'], 'working')
        self.f.report = 'All done.'
        self.turn(status='idle')
        self.assertEqual(self.check()['state'], 'done')

    def test_a_normal_finish(self):
        for text in ('Did it.\n\nChanged: a.py', 'Is it fast? Yes.', 'Did it.\n\nWhat changed?\n- a.py', 'Why?\n\nIt was slow.', ''):
            self.assertIsNone(features.closing_question(text), text)
        self.turn(status='idle', state='done')
        self.assertEqual(self.check()['state'], 'done')
        self.look(features.SENT_STOP_AFTER + 1)
        self.assertEqual(len(self.f.verbs('stop')), 1)
        self.assertEqual(self.listed(), [])

    def test_questions_in_plain_words(self):
        for text, q in (('Done.\n\nShall I merge it?', 'Shall I merge it?'), ('**Merge it?**', '**Merge it?**'),
                        ('Two ways.\n\nWhich one?\n\n1. Fast\n2. Safe\n', 'Which one?\n\n1. Fast\n2. Safe')):
            self.assertEqual(features.closing_question(text), q)

    def test_stopped_and_failed_are_not_done(self):
        self.f.said, self.f.report = {'open': True}, 'Running the tests.'
        self.turn(status='stopped', state='stopped')
        c = self.check()
        self.assertEqual((c['state'], c['report']), ('stopped', 'Running the tests.'))
        self.assertIn('stopped before it finished', c['note'])
        self.f.said = {'open': False}  # opened again by the person, and it finished
        self.turn(status='idle', state='done')
        self.assertEqual(self.check()['state'], 'done')
        self.setUp()
        self.f.report = 'API error.'
        self.turn(status='stopped', state='failed')
        self.assertEqual((self.check()['state'], self.check()['error']), ('failed', 'API error.'))

    def test_a_turn_that_was_killed_is_not_working_for_good(self):  # (#938)
        going = {'claude': {'live': True, 'commands': ['background command'], 'summary': 'A command is running.'},
                 'codex': {'live': True, 'subagents': [], 'commands': [], 'replying': True, 'pending': [], 'lasting': [], 'summary': 'Codex is still replying.'}}
        for agent, quiet in (('claude', 15 * 60), ('codex', 3600)):
            with self.subTest(agent):
                self.setUp()
                self.f.busy, self.f.said, self.f.report = {'live': False}, {'open': True}, 'Running the tests.'
                self.turn(status='idle', agent=agent)
                self.look(quiet - 60)
                self.assertEqual(self.check()['state'], 'working')
                self.f.busy = going[agent]
                self.look(120)  # a long tool call that writes nothing
                self.assertEqual(self.check()['state'], 'working')
                self.f.busy = {'live': False}
                self.look(1)
                c = self.check()
                self.assertEqual((c['state'], c['report']), ('stopped', 'Running the tests.'))
                self.assertIn('stopped before it finished', c['note'])
                self.turn(status='idle')  # only opened again
                self.assertEqual(self.task(self.id)['state'], 'stopped')
                self.assertEqual(self.check()['state'], 'stopped')
                self.f.said, self.f.report = {'open': False}, 'All pass.'
                self.turn(status='idle')
                self.assertEqual((self.check()['state'], self.check()['report']), ('done', 'All pass.'))

    def test_a_server_left_running_in_a_killed_turn(self):  # (#938)
        self.f.busy, self.f.said = {'live': True, 'commands': ['background command']}, {'open': True}
        self.turn(status='idle')
        self.look(5 * 3600)
        self.assertEqual(self.check()['state'], 'working')
        self.look(3600 + 1)
        self.assertEqual(self.check()['state'], 'stopped')

    def test_a_question_survives_its_process_and_its_computer(self):
        self.asks()
        self.f.row.update(status='stopped', state='stopped')
        self.look(60)
        self.assertEqual(self.check()['question'], self.QUESTION)
        self.f.down.add('desk')
        self.look(60)
        self.assertEqual(self.check()['state'], 'asked')


class Note(unittest.TestCase):
    """The top line: a task a chat sent waits for the person only at a prompt."""
    def pick(self, *rows):
        m = {'name': 'desk', 'label': 'Desk', 'online': True, 'sessions': [dict({'stale': False, 'active': 10}, **r) for r in rows]}
        return notes.pick([m], {}, now=100.0)

    def test_no_reply_is_not_a_read_error(self):
        import senttasks
        for reply, expected in [({}, 'no new reply'), (ValueError(), "couldn't be read")]:
            task = mock.Mock(HttpError=ValueError)
            task.app._call.side_effect = [reply]
            task._put.side_effect = lambda did, rec, change: change(rec)
            rec = dict(machine='work', sid=MINE, state='working')
            senttasks.Sent._ended(task, 'task', rec)
            self.assertIn(expected, rec['note'])

    def test_a_question_in_its_report_is_not_the_persons(self):
        sent = {'sent': {'machine': 'tower'}, 'title': 'Verify the build', 'sid': 'a'}
        n = self.pick(dict(sent, activity='needs', status='idle', state='blocked'))
        self.assertNotEqual((n or {}).get('kind'), 'need')
        n = self.pick(dict(sent, activity='needs', status='idle', state='blocked'),
                      {'title': 'My chat', 'sid': 'b', 'activity': 'needs', 'status': 'idle', 'state': 'blocked'})
        self.assertEqual(n['text'], 'My chat is waiting for you on Desk.')

    def test_one_stopped_at_a_prompt_is_said_as_what_it_is(self):
        sent = {'sent': {'machine': 'tower'}, 'title': 'Verify the build', 'sid': 'a', 'activity': 'needs', 'status': 'waiting'}
        self.assertEqual(self.pick(sent)['text'], 'A sub-chat needs you. Verify the build on Desk.')
        n = self.pick(dict(sent, active=99), {'title': 'My chat', 'sid': 'b', 'activity': 'needs', 'status': 'waiting'})
        self.assertEqual(n['text'], 'My chat is waiting for you on Desk. 1 more needs you too.')


if __name__ == '__main__':
    unittest.main()
