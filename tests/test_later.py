"""The queue (server/later.py): work that waits for a computer, a time or the plan's reset, and starts exactly once."""
import json, sys, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock
from tests.helpers import fresh_sb, until
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import durable, fleet, server  # noqa: E402
from tests.test_dispatch import CHILD, FROM, Box  # noqa: E402
from tests.test_server import MACH  # noqa: E402

T0 = 1_800_000_000.0
ON = {'kind': 'on'}


class Asked(Box):
    """Box, asked after a restart about a start it never got."""
    def __call__(self, target, req, timeout):
        return {'ok': False, 'error': 'unknown job'} if req['verb'] == 'job' and req.get('drop') else super().__call__(target, req, timeout)


class Later(unittest.TestCase):
    def setUp(self):
        self.now, self.pushes = [T0], []
        self.f = Box()
        self.state, self.cfg = Path(mkdtemp()), Path(mkdtemp())
        (self.cfg / 'caps.json').write_text(json.dumps({'desk': True, 'tower': True}))
        self.f.down.add('desk')
        self.app = self.boot()

    def test_incomplete_fleet_does_not_fail_waiting_start(self):
        lid = self.new()['later']
        with mock.patch.object(self.app.fleet, 'machines', {}):
            for shut, closed in ((True, False), (False, True)):
                self.app._fleet_shut, self.app.fleet.closed = shut, closed
                self.app.feat.later.tick()
                self.assertEqual(self.item(lid)['state'], 'waiting')
            self.app.fleet.closed = False
            self.app.feat.later.tick()
            self.assertEqual(self.item(lid)['state'], 'failed')

    def boot(self):
        app = server.App(fleet.Fleet(MACH, self.f), state_dir=self.state, web_dir=self.state, sleep=lambda s: time.sleep(0.001), poll_every=0,
                         retry_waits=(0, 0), cfg_dir=self.cfg, pusher=lambda *a: self.pushes.append(a), clock=lambda: self.now[0])
        app._refresh_soon = lambda *a, **k: None
        app.feat.dispatch._poll_soon = lambda name: None
        app.carry_on()  # as main does once it is up
        app.fleet.poll()
        return app

    def new(self, when=ON, prompt='Fix the login page.', machine='desk', **kw):
        return self.app.post('/api/new', dict({'machine': machine, 'folder': 'switchboard', 'prompt': prompt, 'when': when}, **kw))

    def items(self):
        return self.app.get('/api/later')['items']

    def item(self, lid):
        return self.app.get(f'/api/later/{lid}')['item']

    def op(self, op, lid, **kw):
        return self.app.post('/api/later', dict(kw, op=op, id=lid))

    def refused(self, code, fn, *a, **kw):
        with self.assertRaises(server.HttpError) as e:
            fn(*a, **kw)
        self.assertEqual(e.exception.code, code)
        return str(e.exception)

    def until(self, lid, state):
        for _ in range(400):
            it = self.item(lid)
            if it['state'] == state:
                return it
            time.sleep(0.01)
        self.fail(f'stuck at {it}')

    def back(self, name='desk'):
        """The computer is on again, and the pass after a poll sees it."""
        self.f.down.discard(name)
        self.app.fleet.poll()
        self.app.feat.later.tick()

    def starts(self):
        return [r['prompt'] for _, r in self.f.verbs('start')]

    def saved(self):
        return json.loads((self.state / 'later.json').read_text())['items']

    # ---- waiting for a computer
    def test_work_for_a_computer_that_is_off_waits_and_starts_once_when_it_is_on(self):
        r = self.new()
        self.assertEqual((r['ok'], r['queued'], r.get('job')), (True, True, None))
        it = self.item(r['later'])
        self.assertEqual((it['state'], it['waiting'], it['when'], it['label']), ('waiting', 'Waiting for Desk to come online.', ON, 'Desk'))
        self.assertEqual((it['prompt'], it['folder'], it['can']), ('Fix the login page.', 'switchboard', ['cancel', 'move', 'change']))
        self.assertEqual([x['id'] for x in self.app.get('/api/sessions')['later']], [r['later']])
        self.app.feat.later.tick()
        self.assertEqual(self.starts(), [])
        self.back()
        it = self.until(r['later'], 'started')
        self.assertEqual((it['sid'], it['url']), (CHILD, 'https://claude.ai/code/session_CHILD'))
        for _ in range(3):
            self.app.fleet.poll()
            self.app.feat.later.tick()
        self.assertEqual(self.starts(), ['Fix the login page.'])

    def test_the_pass_after_a_poll_starts_it(self):
        r = self.new()
        self.f.down.clear()
        self.app.fleet.poll()
        self.app.feat.after_poll()
        self.until(r['later'], 'started')

    def test_without_a_rule_nothing_waits(self):
        for when in (None, 'now', {'kind': 'now'}):
            self.assertIn('job', self.new(when=when, machine='tower'))
        self.assertEqual(self.items(), [])

    def test_a_computer_that_is_on_starts_at_once(self):
        self.f.down.clear()
        self.app.fleet.poll()
        self.until(self.new()['later'], 'started')

    def test_two_passes_at_once_start_it_once(self):
        r = self.new()
        self.f.down.clear()
        self.app.fleet.poll()
        ts = [threading.Thread(target=self.app.feat.later.tick) for _ in range(8)]
        [t.start() for t in ts], [t.join() for t in ts]
        self.until(r['later'], 'started')
        self.assertEqual(len(self.starts()), 1)

    def test_one_at_a_time_per_computer_in_the_order_of_the_list(self):
        a, b, c = (self.new(prompt=p)['later'] for p in ('one', 'two', 'three'))
        self.op('move', c, before=a)
        self.assertEqual([i['id'] for i in self.items()], [c, a, b])
        self.op('move', a)
        self.assertEqual([i['id'] for i in self.items()], [c, b, a])
        self.f.down.clear()
        self.app.fleet.poll()
        with self.app.feat.later.lock:  # nothing can finish while this looks
            self.app.feat.later.tick()
            self.assertEqual([i['state'] for i in self.items()], ['starting', 'waiting', 'waiting'])
            self.assertEqual(self.items()[1]['waiting'], 'Next to start on Desk.')
        for lid in (c, b, a):
            self.app.feat.later.tick()
            self.until(lid, 'started')
        self.assertEqual(self.starts(), ['three', 'two', 'one'])

    def test_one_that_goes_off_again_before_it_got_the_work_is_waited_for(self):
        r = self.new()
        self.f.down.clear()
        self.app.fleet.poll()
        self.f.down.add('desk')  # off again, and no poll has noticed
        self.app.feat.later.tick()
        for _ in range(400):
            if self.item(r['later'])['state'] == 'waiting':
                break
            time.sleep(0.01)
        self.assertEqual(self.item(r['later'])['state'], 'waiting')
        self.assertEqual((self.starts(), self.pushes), ([], []))
        self.now[0] += 61
        self.back()
        self.until(r['later'], 'started')
        self.assertEqual(len(self.starts()), 1)

    def test_a_computer_that_was_removed_fails_it(self):
        r = self.new()
        self.assertTrue(self.app.fleet.drop_machine('desk', save=False))
        self.app.feat.later.tick()
        it = next(i for i in self.items() if i['id'] == r['later'])
        self.assertEqual((it['state'], it['error']), ('failed', 'Its computer was removed from Switchboard.'))

        self.assertIn('clear', self.refused(409, self.op, 'retry', r['later']))
        self.op('clear', r['later'])
        self.assertFalse(self.items())

    def test_unlinked_retry_can_be_cleared_without_starting(self):
        lid = self.cut_off()
        fleet = self.app.fleet
        fleet.machines['desk']['target'] = 'node:desk'
        fleet.unlinked.add('desk')
        self.assertIn('clear', self.refused(409, self.op, 'retry', lid))
        self.assertEqual(self.item(lid)['state'], 'unclear')
        self.op('clear', lid)
        self.assertEqual(self.items(), [])
        self.assertFalse(self.starts())

    # ---- exactly once
    def test_edited_waiting_order_survives_reconnect(self):
        a, b, c = (self.new(prompt=p)['later'] for p in ('one', 'two', 'three'))
        self.op('change', a, prompt='edited')
        self.op('move', a, before=c)
        self.app = self.boot()
        self.assertEqual([i['id'] for i in self.items()], [b, a, c])
        self.back()
        for lid in (b, a, c):
            self.app.feat.later.tick()
            self.until(lid, 'started')
        self.assertEqual(self.starts(), ['two', 'edited', 'three'])

    def test_it_waits_through_a_restart(self):
        r = self.new()
        for _ in range(2):
            self.app = self.boot()
            self.app.feat.later.tick()
            self.assertEqual(self.item(r['later'])['state'], 'waiting')
            self.assertEqual(self.starts(), [])
        self.back()
        self.until(r['later'], 'started')
        self.assertEqual(self.starts(), ['Fix the login page.'])
        self.app = self.boot()
        self.app.feat.later.tick()
        self.assertEqual((self.item(r['later'])['state'], len(self.starts())), ('started', 1))

    def cut_off(self):
        """The server goes away between writing `starting` and any word from the computer."""
        r = self.new()
        self.app._submit = lambda *a, **k: None
        self.back()
        self.assertEqual(self.saved()[0]['state'], 'starting')
        self.app = self.boot()
        return r['later']

    def test_a_restart_in_the_middle_of_a_start_is_unclear_and_is_never_sent_again_by_itself(self):
        lid = self.cut_off()
        it = self.item(lid)
        self.assertEqual((it['state'], it['can']), ('unclear', ['retry', 'clear']))
        self.assertIn('before it could confirm the chat started', it['error'])
        for _ in range(3):
            self.back()
        self.assertEqual(self.starts(), [])
        self.op('retry', lid)  # a person says so
        self.until(lid, 'started')
        self.assertEqual(len(self.starts()), 1)

    def test_retry_checks_unclear_start_id_before_sending_a_second_start(self):
        # 1. Computer already finished the unclear start: retry settles it as started without a second start.
        lid = self.cut_off()
        self.f.extra = {'features': ['start_id']}
        self.back()
        self.assertEqual(self.item(lid)['state'], 'unclear')
        self.op('retry', lid)
        it = self.item(lid)
        self.assertEqual((it['state'], it.get('sid'), len(self.starts())), ('started', CHILD, 0))

        self.app = self.boot()
        self.app.feat.later.tick()
        self.assertEqual((self.item(lid)['state'], self.starts()), ('started', []))

        # 2. Computer is still running the unclear start: retry refuses with 409 and sends no second start.
        self.op('clear', lid)
        self.f.down.add('desk')
        self.app.fleet.poll()
        lid2 = self.cut_off()
        self.f.extra = {'features': ['start_id']}
        real_call = self.f.__call__

        def still_running(target, req, timeout):
            if req['verb'] == 'job':
                return {'ok': True, 'state': 'running'}
            return real_call(target, req, timeout)

        self.app.fleet.transport = still_running
        self.back()
        msg = self.refused(409, self.op, 'retry', lid2)
        self.assertIn('already starting', msg)
        self.assertEqual(self.item(lid2)['state'], 'unclear')
        self.assertEqual(len(self.starts()), 0)

        def cannot_confirm(target, req, timeout):
            if req['verb'] == 'job':
                return {'ok': False, 'error': 'This start is just coming in. Ask again.'}
            return real_call(target, req, timeout)

        self.app.fleet.transport = cannot_confirm
        self.refused(409, self.op, 'retry', lid2)
        self.assertEqual(self.item(lid2)['state'], 'unclear')
        self.assertEqual(len(self.starts()), 0)

        # 3. Computer confirms unknown job: retry proceeds normally and starts once.
        def unknown_job(target, req, timeout):
            if req['verb'] == 'job' and req.get('drop'):
                return {'ok': False, 'error': 'unknown job'}
            return real_call(target, req, timeout)

        self.app.fleet.transport = unknown_job
        self.op('retry', lid2)
        self.until(lid2, 'started')
        self.assertEqual(len(self.starts()), 1)

    def test_a_restart_that_finds_the_launch_done_says_started(self):
        r = self.new()
        self.app._submit = lambda *a, **k: None
        self.back()
        jid = self.saved()[0]['job']
        (self.state / 'jobs.json').write_text(json.dumps({jid: {'kind': 'start', 'machine': 'desk', 'plan': {'req': {}}, 'title': 'x',
                                                                'state': 'done', 'created': T0, 'finished': T0, 'sid': CHILD}}))
        self.app = self.boot()
        self.assertEqual((self.item(r['later'])['state'], self.item(r['later'])['sid']), ('started', CHILD))

    def test_a_restart_with_the_launch_on_record_but_never_answered_is_unclear(self):
        r = self.new()
        self.app._submit = lambda *a, **k: None
        self.back()
        jid = self.saved()[0]['job']
        (self.state / 'jobs.json').write_text(json.dumps({jid: {'kind': 'start', 'machine': 'desk', 'plan': {'req': {}}, 'title': 'x',
                                                                'state': 'queued', 'created': T0}}))
        self.app = self.boot()
        self.assertEqual(self.item(r['later'])['state'], 'unclear')

    def test_no_answer_from_the_computer_is_unclear(self):
        r = self.new()
        real = self.f.__class__.__call__

        def slow(box, target, req, timeout):
            if req['verb'] == 'start':
                box.calls.append(('desk', req))
                raise fleet.MaybeDelivered('timed out')
            return real(box, target, req, timeout)
        self.app.fleet.transport = lambda *a: slow(self.f, *a)
        self.back()
        it = self.until(r['later'], 'unclear')
        self.assertIn('check the list', it['error'])
        self.back()
        self.assertEqual(len(self.starts()), 1)

    def passes(self, lid, n=12):
        """Passes of the queue with the computer on, until the item is over."""
        for _ in range(n):
            self.now[0] += 61
            self.back()
            for _ in range(400):
                if self.item(lid)['state'] != 'starting':
                    break
                time.sleep(0.01)
            if self.item(lid)['state'] != 'waiting':
                break
        return self.item(lid)

    def answers(self, start, job=None, features=('start_id',)):
        """Desk hears every call; start(n) and job(req) say what becomes of its answer to the n-th start and to a question."""
        self.f.extra, starts = {'features': list(features)}, []

        def call(t, req, to, box=self.f):
            r = box(t, req, to)
            if req['verb'] == 'start':
                starts.append(req)
                r = start(len(starts)) or r
            elif req['verb'] == 'job' and job:
                r = job(req) or r
            if isinstance(r, Exception):
                raise r
            return r
        self.app.fleet.transport = call
        return starts

    ODD = mock.Mock(stdout='', stderr='words of ssh nobody knows', returncode=255)

    def over_ssh(self, ends, ssh_log=None):
        """answers(), where a start ends the way ssh said it did (writing ssh's own -E log)."""
        def run(argv, *a, **k):
            if '-E' in argv:
                Path(argv[argv.index('-E') + 1]).write_text(ends.stderr if ssh_log is None else ssh_log, encoding='utf-8')
            return ends

        def start(n):
            with mock.patch.object(fleet.subprocess, 'run', run):
                try:
                    return fleet.ssh_transport('me@x', {'verb': 'start'}, 5)
                except OSError as e:
                    return e
        return start

    def test_a_computer_that_cannot_say_gets_one_start_that_may_have_arrived(self):
        self.app.post('/api/prefs', {'notify': {'jobs': True}})  # off unless the person turns it on (#965)
        lid = self.new(by='you')['later']
        starts = self.answers(self.over_ssh(self.ODD), features=())
        it = self.passes(lid)
        self.assertEqual((it['state'], it['can'], len(starts)), ('unclear', ['retry', 'clear'], 1))
        self.assertIn('may have gone through', it['error'])
        for _ in range(400):
            if self.pushes:
                break
            time.sleep(0.01)
        self.assertIn('may have gone through', str(self.pushes), 'the user is told')
        self.passes(lid)
        self.assertEqual(len(starts), 1)
        self.op('retry', lid)  # and can send it again
        self.passes(lid)
        self.assertEqual(len(starts), 2)

    def test_a_start_that_surely_did_not_arrive_goes_again(self):
        lid = self.new()['later']
        no = mock.Mock(stdout='', stderr='ssh: connect to host x port 22: No route to host', returncode=255)
        starts = self.answers(lambda n: self.over_ssh(no)(n) if n <= 20 else None, features=())
        self.assertEqual(self.passes(lid)['state'], 'started')
        self.assertEqual(len(starts), 21)

    def test_queued_auto_start_keeps_first_pick_across_retries(self):
        self.f.down.clear()
        asks = []

        def route(*a, **k):
            asks.append(self.now[0])
            return {'machine': 'desk', 'folder': '', 'why': 'Claude picked it.', 'by': 'claude', 'label': 'Desk', 'create': False}

        self.app.feat.auto.route = route
        self.app.feat.auto.candidates = lambda *a, **k: (['desk', 'tower'], None)
        no = mock.Mock(stdout='', stderr='ssh: connect to host x port 22: No route to host', returncode=255)
        self.answers(lambda n: self.over_ssh(no)(n) if n <= 5 else None, features=())
        lid = self.new(machine='auto', when={'kind': 'at', 'at': self.now[0] + 1})['later']
        self.assertEqual(self.passes(lid)['state'], 'started')
        self.assertEqual(len(asks), 1, f'Auto should reuse first pick across retries, asked {len(asks)} times')

    def test_auto_stays_with_the_computer_that_may_have_it(self):
        self.f.down.clear()
        self.app.feat.auto.route = lambda *a, **k: {'machine': picks[min(len(used), 1)], 'folder': '', 'why': 'x', 'by': 'rules',
                                                    'label': 'x', 'create': False}
        self.app.feat.auto.candidates = lambda *a, **k: (['desk', 'tower'], None)
        picks = ['desk', 'tower']
        for says, state, used_by in (('unknown job', 'started', ['desk', 'tower']), (None, 'started', ['desk']),
                                     (fleet.MaybeDelivered('timed out'), 'unclear', ['desk'])):
            with self.subTest(says=says):
                used = []
                self.f.extra = {'features': ['start_id']}

                def call(t, req, to, box=self.f):
                    name = 'desk' if t == 'me@x' else 'tower'
                    if req['verb'] == 'start':
                        used.append(name)
                        if name == 'desk':
                            r = self.over_ssh(self.ODD)(1)
                            raise r
                    if req['verb'] == 'job' and req.get('drop'):
                        self.assertEqual(name, 'desk')
                        if isinstance(says, Exception):
                            self.now[0] += 600  # it stays quiet
                            raise says
                        if says:
                            return {'ok': False, 'error': says}
                    return box(t, req, to)
                self.app.fleet.transport = call
                self.app.fleet.poll()
                lid = self.new(machine='auto', when={'kind': 'at', 'at': self.now[0] + 1})['later']
                self.assertEqual(self.passes(lid)['state'], state)
                self.assertEqual(used, used_by)

    def test_a_start_without_an_answer_is_asked_about(self):
        lid = self.new()['later']
        starts = self.answers(lambda n: fleet.MaybeDelivered('the helper ended'))
        self.assertEqual(self.passes(lid)['state'], 'started')
        self.assertEqual(len(starts), 1)

    def test_a_start_the_computer_never_got_goes_again_with_a_new_id(self):
        lid = self.new()['later']
        starts = self.answers(lambda n: fleet.MaybeDelivered('the helper ended') if n == 1 else None,
                              lambda req: {'ok': False, 'error': 'unknown job'} if req.get('drop') else None)
        self.assertEqual(self.passes(lid)['state'], 'started')
        self.assertEqual((len(starts), len({r['job'] for r in starts})), (2, 2))  # the first id was called off

    # ---- a computer that is off since before the server started
    ABOUT = {'features': ['accounts', 'flags'], 'accounts': [{'id': 'default', 'name': 'Personal'}, {'id': 'work', 'name': 'Work'}]}

    def test_what_a_computer_can_do_is_known_after_a_restart(self):
        self.f.down.clear()
        self.f.extra = self.ABOUT
        self.app.fleet.poll()
        self.f.down.add('desk')
        self.app = self.boot()
        ids = [self.send(task=f'Task {a}', account=a)['later'] for a in ('default', 'work')]
        ids.append(self.new(account='work', flags=[['--permission-mode', 'plan']])['later'])
        for lid in ids:
            self.back()
            self.until(lid, 'started')
        got = [r for _, r in self.f.verbs('start')]
        self.assertEqual([r.get('account') for r in got], ['default', 'work', 'work'])
        self.assertEqual(got[2]['flags'], [['--permission-mode', 'plan']])
        self.assertNotIn('limits', (self.state / 'known.json').read_text())

    def test_a_computer_nothing_is_known_of(self):
        self.assertFalse((self.app.fleet.state['desk']).get('updated'))
        lid = self.send(account='default')['later']
        for kw in ({'account': 'work'}, {'flags': [['--permission-mode', 'plan']]}):
            self.assertIn("Desk hasn't responded yet", self.refused(409, self.new, **kw))
        self.assertIn("Desk hasn't responded yet", self.refused(409, self.send, account='work'))
        self.f.extra = self.ABOUT
        self.back()
        self.until(lid, 'started')
        self.assertEqual(self.f.verbs('start')[0][1].get('account'), 'default')  # not a tied folder's

    def test_lost_submit_reply_is_unclear_and_not_repeated(self):
        lid = self.new()['later']
        with mock.patch.object(self.app, '_submit', side_effect=TimeoutError('lost')) as submit:
            self.back()
            self.app.feat.later.tick()
            self.assertEqual(self.item(lid)['state'], 'unclear')
            self.assertIn('Check the chat list', self.item(lid)['error'])
            submit.assert_called_once()

    def test_uncertain_queue_save_does_not_promise_nothing_changed(self):
        with mock.patch.object(self.app.feat.later, '_save', side_effect=durable.Unsure('disk')), self.assertRaises(server.HttpError) as ex:
            self.new()
        self.assertTrue(ex.exception.maybe_delivered)
        self.assertEqual(self.starts(), [])

    def test_error_at_second_computer_undoes_first_reservation(self):
        q = self.app.feat.later
        self.new()
        self.f.down.add('tower')
        self.app.fleet.poll()
        self.new(machine='tower')
        go = []
        with mock.patch.object(q, '_waits', side_effect=[None, ValueError('bad row')]), self.assertRaises(ValueError):
            q._pick(self.now[0], None, go, [])
        self.assertFalse(go)
        self.assertEqual([it['state'] for it in q.items], ['waiting', 'waiting'])
        self.assertEqual(self.starts(), [])

    def test_nothing_starts_when_it_could_not_be_written_down(self):
        r = self.new()
        real, durable.put = durable.put, lambda path, *a, **k: (_ for _ in ()).throw(OSError('disk full')) \
            if Path(path).name == 'later.json' else real(path, *a, **k)
        try:
            self.back()
            self.assertEqual((self.item(r['later'])['state'], self.starts()), ('waiting', []))
            self.refused(500, self.new, prompt='another')  # nor is new work taken
            self.refused(500, self.op, 'cancel', r['later'])
            self.assertEqual([i['state'] for i in self.items()], ['waiting'])
        finally:
            durable.put = real
        self.app.feat.later.tick()
        self.until(r['later'], 'started')

    def test_rows_that_make_no_sense_are_left_out(self):
        r = self.new()
        d = json.loads((self.state / 'later.json').read_text())
        d['items'] += [None, {'id': 'q-1'}, dict(d['items'][0], when={'kind': 'at', 'at': 'soon'}), dict(d['items'][0], state='odd')]
        (self.state / 'later.json').write_text(json.dumps(d))
        self.app = self.boot()
        self.assertEqual([i['id'] for i in self.items()], [r['later']])

    def test_a_damaged_file_does_not_stop_the_server_and_the_queue_starts_over(self):
        self.new()
        (self.state / 'later.json').write_text('{"items": [')
        self.app = self.boot()
        self.assertEqual(self.items(), [])
        self.new()
        self.assertEqual(len(self.boot().get('/api/later')['items']), 1)

    # ---- times
    def test_a_time(self):
        self.f.down.clear()
        self.app.fleet.poll()
        r = self.new(when={'kind': 'at', 'at': T0 + 600})
        self.assertEqual(self.item(r['later'])['waiting'], 'Waiting for its start time.')
        self.app.feat.later.tick()
        self.assertEqual(self.starts(), [])
        self.now[0] += 601
        self.app.feat.later.tick()
        self.until(r['later'], 'started')

    def test_a_time_that_comes_while_the_computer_is_off_waits_for_it(self):
        r = self.new(when={'kind': 'at', 'at': T0 + 600})
        self.now[0] += 601
        self.app.feat.later.tick()
        self.assertEqual(self.item(r['later'])['waiting'], 'Waiting for Desk to come online.')
        self.back()
        self.until(r['later'], 'started')

    def test_confirmed_reset_edit_survives_reconnect_and_only_starts_once(self):
        lid = self.new(prompt='Check the build')['later']
        usage = dict(five=dict(reset=T0 + 900, pct=80), updated=T0)
        self.app.fleet.usage = lambda account=None: usage
        when = dict(kind='reset', window='five', at=T0 + 960)
        self.refused(409, self.op, 'change', lid, when=dict(when, at=T0 + 959))
        self.assertEqual(self.item(lid)['when']['kind'], 'on')
        self.op('change', lid, when=when)
        self.app = self.boot()
        self.app.fleet.usage = lambda account=None: usage
        self.assertEqual([it['id'] for it in self.items()], [lid])
        self.now[0] += 961
        usage.update(updated=self.now[0], five=dict(reset=T0 + 1200, pct=100))
        self.back()
        self.assertEqual(self.starts(), [])
        self.assertIn('5-hour', self.item(lid)['waiting'])
        self.now[0] += 320
        usage.update(updated=self.now[0], five=dict(reset=T0 + 19000, pct=1))
        for _ in range(2):
            self.app.feat.later.tick()
        self.until(lid, 'started')
        self.assertEqual(self.starts(), ['Check the build'])
        self.app = self.boot()
        self.app.fleet.usage = lambda account=None: usage
        self.back()
        self.app.feat.later.tick()
        self.assertEqual(self.starts(), ['Check the build'])

    def test_late_reconnect_honours_a_fresh_exhausted_window(self):
        usage = dict(five=dict(reset=T0 + 900, pct=80), updated=T0)
        self.app.fleet.usage = lambda account=None: usage
        lid = self.new(prompt='After reset', when=dict(kind='reset'))['later']
        self.now[0] += 2000
        usage.update(updated=self.now[0], five=dict(reset=T0 + 3000, pct=100))
        self.back()
        self.assertEqual(self.starts(), [])
        self.assertIn('5-hour', self.item(lid)['waiting'])
        usage['five']['pct'] = 1
        usage['week'] = dict(reset=T0 + 8000, pct=100)
        self.app.feat.later.tick()
        self.assertIn('weekly', self.item(lid)['waiting'])
        self.now[0] += 6100
        usage.update(updated=self.now[0], week=dict(reset=T0 + 610000, pct=1))
        self.app.feat.later.tick()
        self.until(lid, 'started')
        self.app.feat.later.tick()
        self.assertEqual(self.starts(), ['After reset'])

    def test_reset_deadline_starts_once_without_another_report(self):
        self.f.down.clear()
        self.app.fleet.poll()
        self.app.fleet.usage = lambda account=None: {'five': {'reset': T0 + 900}}
        lid = self.new(prompt='Check the build', when={'kind': 'reset'})['later']
        self.app.fleet.usage = lambda account=None: {}
        self.now[0] += 960 + 899
        self.app.feat.later.tick()
        self.assertEqual(self.starts(), [])
        self.now[0] += 1
        self.app.feat.later.tick()
        self.until(lid, 'started')
        self.app.feat.later.tick()
        self.assertEqual(self.starts(), ['Check the build'])

    def test_the_plans_reset(self):
        self.f.down.clear()
        self.app.fleet.poll()
        self.assertIn('Choose a specific time instead', self.refused(400, self.new, when={'kind': 'reset'}))
        self.app.fleet.usage = lambda account=None: {'five': {'reset': T0 + 900}, 'week': {'reset': T0 + 9000}}
        a, b = self.new(when={'kind': 'reset'})['later'], self.new(when={'kind': 'reset', 'window': 'week'})['later']
        self.assertEqual([self.item(x)['waiting'] for x in (a, b)],
                         ['Waiting for the 5-hour limit to reset.', 'Waiting for the weekly limit to reset.'])
        self.now[0] += 901
        self.app.feat.later.tick()
        self.assertEqual(self.starts(), [])  # the numbers get a minute to catch up
        self.now[0] += 60
        self.app.feat.later.tick()
        self.assertEqual(self.starts(), [])
        self.app.fleet.usage = lambda account=None: {'five': {'reset': T0 + 5000, 'pct': 0}, 'updated': self.now[0]}
        self.app.feat.later.tick()
        self.until(a, 'started')
        self.assertEqual(self.item(b)['state'], 'waiting')

    def test_rules_that_make_no_sense(self):
        for when in ('soon', 5, [], {'kind': []}, {'kind': 'at'}, {'kind': 'at', 'at': 'noon'}, {'kind': 'at', 'at': True}, {'kind': 'at', 'at': T0 - 1},
                     {'kind': 'at', 'at': T0 + 400 * 86400}, {'kind': 'at', 'at': float('nan')}, {'kind': 'reset', 'window': 'month'}):
            self.refused(400, self.new, when=when)
        self.refused(400, self.new, machine='auto')
        self.refused(400, self.new, prompt=' ')
        self.assertEqual(self.items(), [])

    # ---- changing one's mind
    def test_cancel(self):
        r = self.new()
        self.op('cancel', r['later'])
        self.op('cancel', r['later'])  # a second tap is not an error
        self.assertEqual(self.item(r['later'])['state'], 'cancelled')
        self.back()
        self.app = self.boot()
        self.app.feat.later.tick()
        self.assertEqual((self.item(r['later'])['state'], self.starts()), ('cancelled', []))
        self.op('clear', r['later'])
        self.assertEqual(self.items(), [])
        self.refused(404, self.item, r['later'])

    def test_too_late_to_cancel(self):
        r = self.new()
        self.app._submit = lambda *a, **k: None
        self.back()
        for op in ('cancel', 'change', 'move', 'clear', 'retry'):
            self.refused(409, self.op, op, r['later'])
        self.assertEqual(self.item(r['later'])['state'], 'starting')

    def test_concurrent_edit_and_lost_receipt(self):
        lid = self.new()['later']
        old = self.item(lid)['prompt']
        for _ in range(2):
            self.op('change', lid, previous_prompt=old, prompt='Newest')
        self.refused(409, self.op, 'change', lid, previous_prompt=old, prompt='Stale')
        self.assertEqual(self.item(lid)['prompt'], 'Newest')
        # Null or omitted previous_prompt (older clients) still succeeds; non-string is 400.
        self.op('change', lid, previous_prompt=None, prompt='From null')
        self.assertEqual(self.item(lid)['prompt'], 'From null')
        self.refused(400, self.op, 'change', lid, previous_prompt=123, prompt='Bad')

    def test_change(self):
        r = self.new()
        self.op('change', r['later'], prompt='Fix the sign-up page.', name='Sign-up', when={'kind': 'at', 'at': T0 + 60})
        it = self.item(r['later'])
        self.assertEqual((it['prompt'], it['name'], it['when']), ('Fix the sign-up page.', 'Sign-up', {'kind': 'at', 'at': T0 + 60}))
        self.refused(400, self.op, 'change', r['later'], prompt='')
        self.refused(400, self.op, 'change', r['later'], prompt='Kept out', when={'kind': 'at', 'at': 1})  # all or nothing
        self.assertEqual(self.item(r['later'])['prompt'], 'Fix the sign-up page.')
        self.op('change', r['later'], when='on')
        self.back()
        self.until(r['later'], 'started')
        (_, start), = self.f.verbs('start')
        self.assertEqual((start['prompt'], start['name']), ('Fix the sign-up page.', 'Sign-up'))

    def test_bad_calls(self):
        r = self.new()
        self.refused(400, self.op, 'explode', r['later'])
        self.refused(400, self.op, ['cancel'], r['later'])
        self.refused(404, self.op, 'cancel', 'q-000000000000')
        self.refused(404, self.op, 'cancel', None)
        self.refused(404, self.op, 'move', r['later'], before='q-000000000000')
        self.assertEqual([i['id'] for i in self.items()], [r['later']])

    def test_a_long_first_message_is_cut_in_the_list_only(self):
        r = self.new(prompt='x' * 900)
        self.assertEqual((len(self.items()[0]['prompt']), self.items()[0]['prompt_cut']), (300, True))
        self.assertEqual(len(self.item(r['later'])['prompt']), 900)

    # ---- tasks a chat sent
    def send(self, **kw):
        return self.app.post('/api/dispatch', dict({'from': {'machine': 'tower', 'sid': FROM}, 'machine': 'desk',
                                                    'task': 'Build the widget.', 'folder': 'switchboard', 'when': ON}, **kw))

    def test_sender_and_reason_survive_until_stop(self):
        task = self.send()
        lid = task['later']
        other = self.send(task='Check the guide.')['later']
        self.assertNotEqual(lid, other)
        before = self.item(other)
        row = self.item(lid)
        self.assertEqual(row['dispatch'], task['id'])
        self.assertTrue(row['sender'].endswith(' on ' + self.app._label('tower')))
        self.assertIn('Desk', row['waiting'])
        self.op('change', lid, when={'kind': 'at', 'at': self.now[0] + 3600})
        moved = self.item(lid)
        self.assertEqual((moved['sender'], moved['prompt']), (row['sender'], row['prompt']))
        self.assertEqual(moved['when']['kind'], 'at')
        self.op('cancel', lid)
        self.assertEqual(self.item(lid)['state'], 'cancelled')

        after = self.item(other)
        for key in ('prompt', 'state', 'when', 'sender'):
            self.assertEqual(after[key], before[key], key)

    def test_cancel_one_of_two_and_run_the_other(self):
        self.back()
        self.app.post('/api/prefs', {'sub_limits': {'chat': 5, 'computer': 1, 'all': 5}}, ua='SwitchboardDesktop/1.0')
        active = self.app.post('/api/dispatch', {'from': {'machine': 'tower', 'sid': FROM},
                                                  'machine': 'desk', 'task': 'Active task.'})
        self.until_job(active['job'])
        first, second = self.send(), self.send(task='Check the guide.')
        for task in (first, second):
            row = self.item(task['later'])
            self.assertTrue(row['sender'].endswith(' on ' + self.app._label('tower')))
            self.assertIn('Desk', row['waiting'])
            self.assertIn('the most at a time', row['waiting'])
        self.op('cancel', first['later'])
        with self.app.feat.dispatch.lock:
            self.app.feat.dispatch.d[active['id']].update(state='done', done_at=self.now[0])
            self.app.feat.dispatch._save()
        self.app.feat.later.tick()
        self.until(second['later'], 'started')
        self.assertEqual(len(self.starts()), 2)
        self.assertEqual(self.task(second)['sid'], CHILD)
        self.assertEqual(self.task(first)['state'], 'failed')
        self.assertEqual(self.item(first['later'])['state'], 'cancelled')

    def test_a_sent_task_waits_and_then_runs(self):
        r = self.send()
        self.assertEqual((r['state'], r['job'], r['note']), ('queued', None, 'Waiting for Desk to come online.'))
        d = self.app.get(f'/api/dispatch/{r["id"]}')
        self.assertEqual((d['state'], d['note']), ('queued', 'Waiting for Desk to come online.'))
        it = self.item(r['later'])
        self.assertEqual((it['by'], it['fixed']), ('claude', ['prompt', 'name']))
        self.refused(400, self.op, 'change', r['later'], prompt='Something else')
        self.now[0] += 9 * 86400  # longer than a finished task is kept
        self.app = self.boot()
        self.send(task='Another one.')
        self.back()
        self.until(r['later'], 'started')
        d = self.app.get(f'/api/dispatch/{r["id"]}')
        self.assertEqual((d['state'], d['sid']), ('working', CHILD))
        self.assertLess(d['elapsed'], 60)  # from its start, not from when it was sent

    def test_a_sent_task_that_is_cancelled_says_so_to_its_sender(self):
        r = self.send()
        self.op('cancel', r['later'])
        d = self.app.get(f'/api/dispatch/{r["id"]}')
        self.assertEqual((d['state'], d['error']), ('failed', 'It was cancelled before it started.'))
        self.op('retry', r['later'])
        self.assertEqual(self.app.get(f'/api/dispatch/{r["id"]}')['state'], 'queued')

    def test_a_sent_task_whose_computer_went_off_again_is_queued_not_failed(self):
        r = self.send()
        self.f.down.clear()
        self.app.fleet.poll()
        self.f.down.add('desk')
        self.app.feat.later.tick()
        until(lambda: self.app.feat.later._get(r['later']).get('after'), 'a start was tried')  # it waits before that too
        # (the queue knows first, and tells the task right after)
        until(lambda: self.item(r['later'])['state'] == 'waiting' and self.task(r)['state'] == 'queued', 'it waits again')

    def test_a_task_that_missed_that_it_waits_again_hears_it_after_a_restart(self):
        r = self.send()
        rec = self.app.feat.dispatch.d[r['id']]
        rec.update(state='starting', job='s-0123456789ab')  # the server ended after the queue was written, and before this
        self.app.feat.dispatch._save()
        self.app = self.boot()
        self.app.feat.dispatch.after_poll()
        d = self.task(r)
        self.assertEqual((d['state'], d['note']), ('queued', 'Waiting for Desk to come online.'))

    def task(self, r):
        return self.app.get(f'/api/dispatch/{r["id"]}')

    def test_the_queue_tells_the_task_that_it_waits_again(self):
        r = self.send()
        self.f.down.clear()
        self.app.fleet.poll()
        self.f.down.add('desk')
        self.app.feat.later.tick()
        until(lambda: self.app.feat.later._get(r['later']).get('after'), 'a start was tried')  # it waits before that too
        # (the record itself: asking for the task could put it right on the way)
        until(lambda: self.item(r['later'])['state'] == 'waiting' and self.app.feat.dispatch.d[r['id']]['state'] == 'queued', 'told')

    def test_a_launch_that_could_not_be_checked_is_looked_for(self):
        r, real = self.send(), self.f.__class__.__call__
        self.app.fleet.transport = lambda t, req, to: {'ok': True, 'state': 'done', 'sid': None, 'bg_id': 'abcd1234', 'unchecked': True} \
            if req['verb'] == 'job' else real(self.f, t, req, to)
        self.back()
        self.until(r['later'], 'started')
        d = self.task(r)
        self.assertEqual((d['state'], d.get('error')), ('starting', None))
        self.assertIn('Checking that the chat started', d['note'])

    def test_a_task_is_not_lost_while_its_job_is_being_made(self):
        r, real = self.send(), self.app._submit

        def submit(*a, **kw):  # a poll and a check come just before the job is there
            self.app.feat.dispatch._settle(self.now[0])
            self.assertEqual(self.task(r)['state'], 'starting')
            return real(*a, **kw)
        self.app._submit = submit
        self.back()
        self.until(r['later'], 'started')
        self.assertEqual(self.task(r)['state'], 'working')

    def test_a_retry_that_starts_at_once_does_not_leave_the_task_queued(self):
        r, later, told = self.send(), self.app.feat.later, threading.Event()
        self.op('cancel', r['later'])
        self.f.down.clear()
        self.app.fleet.poll()
        tell, finished, once = later._tell, later.finished, []
        later.finished = lambda *a: (told.wait(10), finished(*a))[1]

        def late(it):  # a poll starts it before the task hears that it waits
            if not once:
                once.append(1)
                later.tick()
                tell(it)
                told.set()
            else:
                tell(it)
        later._tell = late
        self.op('retry', r['later'])
        self.until(r['later'], 'started')
        self.assertEqual((self.task(r)['state'], self.task(r)['sid']), ('working', CHILD))

    def test_the_same_task_sent_twice_still_says_it_waits(self):
        did = 'd-0123456789ab'
        a, b = self.send(id=did), self.send(id=did)
        self.assertEqual(a, b)
        self.assertEqual((b['state'], b['note']), ('queued', 'Waiting for Desk to come online.'))
        self.assertEqual(len(self.items()), 1)

    def test_a_task_whose_item_is_gone_is_not_queued_for_ever(self):
        r = self.send()
        (self.state / 'later.json').unlink()  # the server ended after it saved the task and before it saved the item
        self.app = self.boot()
        self.app.feat.dispatch._settle(self.now[0])
        self.assertEqual(self.task(r)['state'], 'failed')

    def test_waiting_auto_dispatch_picks_computer_with_free_place_and_holds_limit(self):
        self.f.down.clear()
        self.app.fleet.poll()
        self.app.post('/api/prefs', {'sub_limits': {'chat': 5, 'computer': 1, 'all': 5}}, ua='SwitchboardDesktop/1.0')
        # Both desk and tower are Auto candidates; without filtering, rules prefer desk.
        def route(prompt, folder='', only=None, **kw):
            allowed = list(only) if only is not None else ['desk', 'tower']
            pick = 'desk' if 'desk' in allowed else allowed[0]
            return {'machine': pick, 'folder': folder or 'switchboard', 'why': 'test', 'by': 'rules',
                    'label': self.app._label(pick), 'create': False}
        self.app.feat.auto.route = route
        self.app.feat.auto.candidates = lambda *a, **k: ([('desk', 'Desk', {'os': 'mac'}), ('tower', 'Tower', {'os': 'linux'})], self.app.fleet.snapshot())
        # Fill both desk and tower with 1 working task each (hitting the per-computer limit of 1).
        d1 = self.app.post('/api/dispatch', {'from': {'machine': 'tower', 'sid': FROM}, 'machine': 'desk', 'task': 'Work on desk.'})
        self.until_job(d1['job'])
        t1 = self.app.post('/api/dispatch', {'from': {'machine': 'tower', 'sid': FROM}, 'machine': 'tower', 'task': 'Work on tower.'})
        self.until_job(t1['job'])
        # Send two tasks to auto while both computers are full: both must wait as auto (not pinned to desk).
        a1 = self.app.post('/api/dispatch', {'from': {'machine': 'tower', 'sid': FROM}, 'machine': 'auto', 'task': 'Auto one.'})
        a2 = self.app.post('/api/dispatch', {'from': {'machine': 'tower', 'sid': FROM}, 'machine': 'auto', 'task': 'Auto two.'})
        self.assertEqual((a1['state'], a1['machine']), ('queued', 'auto'))
        self.assertEqual((a2['state'], a2['machine']), ('queued', 'auto'))
        # Free ONLY tower (desk is still busy/full): a1 must pick tower and start; a2 must stay queued (limit=1 holds).
        with self.app.feat.dispatch.lock:
            self.app.feat.dispatch.d[t1['id']].update(state='done', done_at=self.now[0])
            self.app.feat.dispatch._save()
        self.app.feat.later.tick()
        self.until(a1['later'], 'started')
        self.assertEqual(self.task(a1)['machine'], 'tower')
        self.assertEqual(self.item(a2['later'])['state'], 'waiting')
        self.assertEqual(self.task(a2)['machine'], 'auto')
        # Restart while an auto item is in starting: settles to unclear and never starts a second time.
        it = self.app.feat.later._get(a2['later'])
        it.update(state='starting', job='s-dead00000001', want='w1')
        self.app.feat.later._save()
        self.app = self.boot()
        self.assertEqual(self.item(a2['later'])['state'], 'unclear')

    def until_job(self, jid):
        # Job completion is published before Dispatch.launched attaches the sid.
        # Marking a sid-less launch done manufactures a slot that cannot be freed.
        dispatch = self.app.feat.dispatch
        def attached():
            with dispatch.lock:
                return any(r.get('job') == jid and r.get('sid') for r in dispatch.d.values())
        until(lambda: self.app.jobs.get(jid, {}).get('state') in ('done', 'error'), f'job {jid}')
        until(attached, f'chat for {jid}')

    def restarted(self, knows):
        """The server ends while the start is on its way to Desk, and a new one asks Desk about it."""
        r, state, gate, at = self.send(), Path(mkdtemp()), threading.Event(), threading.Event()
        self.addCleanup(gate.set)
        self.f.extra = {'features': ['start_id']}

        def slow(t, req, to, box=self.f):
            if req['verb'] == 'start':
                at.set()
                gate.wait(20)
            return box(t, req, to)
        self.app.fleet.transport = slow
        self.back()
        self.assertTrue(at.wait(10))
        for f in ('jobs.json', 'dispatch.json', 'later.json'):  # (the first server's thread goes on writing to its own)
            (state / f).write_text((self.state / f).read_text())
        self.f, self.state = Asked() if not knows else Box(), state
        self.f.extra = {'features': ['start_id']}
        self.app = self.boot()
        return r

    def test_a_restart_follows_a_start_that_got_there(self):
        r = self.restarted(True)
        self.until(r['later'], 'started')
        self.assertEqual((self.task(r)['state'], self.starts()), ('working', []))

    def test_a_restart_sends_one_that_never_got_there_again(self):
        r = self.restarted(False)
        for _ in range(400):
            self.now[0] += 100
            self.app.feat.later.tick()
            if self.item(r['later'])['state'] == 'started':
                break
            time.sleep(0.01)
        self.assertEqual((self.task(r)['state'], len(self.starts())), ('working', 1))

    def test_a_sent_task_that_cannot_be_kept_leaves_nothing_behind(self):
        self.refused(400, self.send, when='soon')
        self.app.feat.later._save = lambda: (_ for _ in ()).throw(OSError('disk full'))
        self.refused(500, self.send)
        self.assertEqual(self.app.feat.dispatch.d, {})


class World:
    """Two computers that remember which starts they have, as agent/sb.py does: one id, one chat."""
    def __init__(self, ids, how):
        self.ids, self.how, self.lock = ids, how, threading.Lock()
        self.ran, self.off, self.quiet = [], set(), True  # quiet: the first start gets no answer, or never comes

    def copy(self):
        w = World(self.ids, self.how)
        w.ran, w.off, w.quiet = list(self.ran), set(self.off), self.quiet
        return w

    def __call__(self, target, req, timeout):
        name = 'desk' if target == 'me@x' else 'tower'
        with self.lock:
            if req['verb'] == 'list':
                return {'ok': True, 'sessions': [], 'features': ['start_id'] if self.ids else []}
            if req['verb'] == 'start':
                jid = req.get('job')
                if (name, jid) in self.off:
                    return {'ok': False, 'error': 'This start was called off, because it came too late. Try again.'}
                quiet, self.quiet = self.quiet, False
                if (jid is None or (name, jid) not in self.ran) and not (quiet and self.how == 'lost'):
                    self.ran.append((name, jid))
                if quiet:
                    raise fleet.MaybeDelivered('words of ssh nobody knows')
                return {'ok': True, 'job': jid or 'aaaaaaaaaaaa'}
            if req['verb'] == 'job':
                if self.ids and (name, req['id']) not in self.ran:
                    if req.get('drop'):
                        self.off.add((name, req['id']))
                    return {'ok': False, 'error': 'unknown job'}
                return {'ok': True, 'state': 'done', 'sid': CHILD}
        return {'ok': True}


class Endings(unittest.TestCase):
    """The server ends after any write of its state, and a new one goes on from what was on disk."""
    FILES = ('later.json', 'jobs.json')

    def boot(self, state, world, now):
        cfg = Path(mkdtemp())
        (cfg / 'caps.json').write_text(json.dumps({'desk': True, 'tower': True}))

        def sleep(s):
            now[0] += 60
        app = server.App(fleet.Fleet(MACH, world), state_dir=state, web_dir=state, sleep=sleep, poll_every=0, retry_waits=(0, 0),
                         cfg_dir=cfg, clock=lambda: now[0])
        app._refresh_soon = lambda *a, **k: None
        turn = [0]

        def route(*a, **k):  # Auto would take the other computer the next time
            turn[0] += 1
            return {'machine': ('desk', 'tower')[(turn[0] + len(world.ran)) % 2], 'folder': '', 'why': 'x', 'by': 'rules', 'label': 'x', 'create': False}
        app.feat.auto.route, app.feat.auto.candidates = route, lambda *a, **k: (['desk', 'tower'], None)
        app.carry_on()
        app.fleet.poll()
        return app

    def settle(self, app, now):
        for _ in range(6):
            now[0] += 100
            app.feat.later.tick()
            for _ in range(500):
                if all(i['state'] != 'starting' for i in app.get('/api/later')['items']):
                    break
                time.sleep(0.005)
        return [i['state'] for i in app.get('/api/later')['items']]

    def test_no_ending_makes_work_run_twice_or_get_lost(self):
        real, checked = durable.put, 0
        for machine in ('desk', 'auto'):
            for ids in (True, False):
                for how in ('arrives', 'lost'):  # its first start, which gets no answer
                    world, state, now, kept, seen = World(ids, how), Path(mkdtemp()), [T0], [], threading.Lock()

                    def keep():
                        with seen:
                            kept.append(({f: (state / f).read_text() for f in self.FILES if (state / f).exists()}, world.copy(), now[0]))

                    def put(path, *a, **k):
                        out = real(path, *a, **k)
                        if Path(path).parent == state and Path(path).name in self.FILES:
                            keep()
                        return out

                    def call(target, req, timeout):  # also right after a start left, before the server hears anything
                        try:
                            return world(target, req, timeout)
                        finally:
                            if req['verb'] == 'start':
                                keep()
                    with mock.patch.object(durable, 'put', put):
                        call.ran = world.ran
                        app = self.boot(state, call, now)
                        app.post('/api/new', {'machine': machine, 'folder': 'switchboard', 'prompt': 'Go.', 'when': {'kind': 'at', 'at': T0 + 50}})
                        ends = self.settle(app, now)
                    self.over(machine, ids, how, 'no ending', world, ends)
                    for n, (files, then, at) in enumerate(kept):
                        if 'later.json' not in files:
                            continue  # nothing was queued yet
                        again, at = Path(mkdtemp()), [at]
                        for f, text in files.items():
                            (again / f).write_text(text)
                        self.over(machine, ids, how, n, then, self.settle(self.boot(again, then, at), at))
                        checked += 1
        self.assertGreater(checked, 50)

    def over(self, machine, ids, how, n, world, ends):
        with self.subTest(machine=machine, ids=ids, how=how, ending=n):
            self.assertLessEqual(len(world.ran), 1, 'started twice')
            self.assertEqual(len(ends), 1, 'lost')
            self.assertIn(ends[0], ('started', 'unclear'))
            if ends[0] == 'started' or (ids and n == 'no ending'):
                self.assertEqual((ends[0], len(world.ran)), ('started', 1))


class Tool(unittest.TestCase):
    def test_run_on_can_wait_for_the_computer(self):
        sb, sent = fresh_sb(Path(mkdtemp())), []

        def call(method, path, body=None, *a, **k):
            sent.append(body)
            return {'ok': True, 'id': 'd-0123456789ab', 'machine': 'desk', 'state': 'queued' if 'when' in body else None,
                    'note': 'Waiting for Desk to come online.'}
        ask = {'machine': 'desk', 'task': 'Build it'}
        out, bad = sb.mcp_tool('run_on', dict(ask, wait_for_computer=True), call=call, me='tower', sid=FROM)
        self.assertEqual((bad, out['state'], out['note']), (False, 'queued', 'Waiting for Desk to come online.'))
        out, bad = sb.mcp_tool('run_on', ask, call=call, me='tower', sid=FROM)
        self.assertEqual((bad, out['state']), (False, 'starting'))
        self.assertEqual([b.get('when') for b in sent], [ON, None])

    def test_refresh_does_not_wait_for_queue_and_coalesces_ticks(self):
        app = server.App(fleet.Fleet([], lambda *args: None), state_dir=Path(mkdtemp()),
                         web_dir=Path(mkdtemp()), poll_every=0)
        entered, release, again = threading.Event(), threading.Event(), threading.Event()
        calls = []

        def tick():
            calls.append(1)
            if len(calls) == 1:
                entered.set()
                release.wait(5)
            else:
                again.set()

        with mock.patch.object(app.feat.later, 'tick', tick):
            first = threading.Thread(target=app.refresh, daemon=True)
            first.start()
            try:
                self.assertTrue(entered.wait(2))
                first.join(1)
                self.assertFalse(first.is_alive())
                app.refresh()
                app.refresh()
                self.assertEqual(len(calls), 1)
            finally:
                release.set()
            self.assertTrue(again.wait(2))
            self.assertEqual(len(calls), 2)

    def test_refresh_starts_waiting_work_when_computer_comes_online(self):
        online, started = [False], []

        def call(target, req, timeout):
            if not online[0]:
                raise OSError('offline')
            if req['verb'] == 'list':
                return {'ok': True, 'sessions': [], 'features': ['start_id']}
            if req['verb'] == 'start':
                started.append(req['prompt'])
                return {'ok': True, 'job': 'j-1', 'sid': '11111111-1111-4111-8111-111111111111'}
            return {'ok': True}

        app = server.App(fleet.Fleet([{'name': 'tower', 'label': 'Tower', 'target': 't'}], call),
                         state_dir=Path(mkdtemp()), web_dir=Path(mkdtemp()), sleep=lambda s: None,
                         poll_every=0, retry_waits=(0, 0), clock=lambda: T0)
        app.fleet.poll()
        app.post('/api/new', {'machine': 'tower', 'folder': 'demo', 'prompt': 'Run when back', 'when': ON})
        self.assertEqual([i['state'] for i in app.get('/api/later')['items']], ['waiting'])
        online[0] = True
        app.post('/api/refresh', {})
        until(lambda: started, 'queued start')
        self.assertEqual(started, ['Run when back'])


if __name__ == '__main__':
    unittest.main()
