"""Limits for tasks that chats send (#161): the rest waits in line, nothing in it starts twice, and no open task is forgotten."""
import json, sys, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import durable, features, fleet, server, subchats  # noqa: E402
from tests.test_dispatch import CHILD, FROM  # noqa: E402
from tests.test_server import MACH  # noqa: E402
from tests.test_sub_chats import Three, chat  # noqa: E402

T0, DAY = 1_800_000_000.0, 86400
LAP = {'name': 'lap', 'label': 'Laptop', 'target': 'me@z', 'os': 'linux'}
NAMES = {'me@x': 'desk', 'me@y': 'tower', 'me@z': 'lap'}
OTHER, THIRD = 'bb' * 4 + FROM[8:], 'dd' * 4 + FROM[8:]
OF_CHAT = 'Waiting for a place: the chat that sent it has 5 chats working or waiting for an answer, the most at a time.'
ON_DESK = 'Waiting for a place on Desk: 5 chats that other chats started work there, the most at a time.'
OF_ALL = 'Waiting for a place: 12 chats that other chats started work on your computers, the most at a time.'


class SmallLimits(unittest.TestCase):
    """The rules are the same at any number: these tests use small ones instead of the shipped 100."""

    def setUp(self):
        super().setUp()
        for name, n in dict(WORK_MAX=5, COMPUTER_MAX=5, ALL_MAX=12, LINE_MAX=20, LINES_MAX=80).items():
            p = mock.patch.object(subchats, name, n)
            p.start()
            self.addCleanup(p.stop)


class Many(Three):
    """Three computers. Every start makes a chat of its own, and what it was asked is known by its id."""
    def __init__(self):
        super().__init__()
        self.rows = {'desk': [chat(), chat(OTHER)], 'tower': [chat(THIRD)], 'lap': []}
        self.at_once = False  # a chat that starts is done right away

    def __call__(self, target, req, timeout):
        name = NAMES[target]
        if name in self.down:
            raise OSError('No route to host')
        if req['verb'] == 'job':
            with self.lock:
                self.calls.append((name, req))
                _, r = self.started.get(req['id']) or (None, None)
                if r is None:
                    return {'ok': False, 'error': 'unknown job'}
                if 'made' not in r:
                    self.n += 1
                    r['made'] = f'{self.n:08x}' + CHILD[8:]
                    self.rows[name].append(chat(r['made'], title=r.get('name'), status='idle' if self.at_once else 'busy'))
                    self.reports[r['made']] = {'text': 'Done.'}
            return {'ok': True, 'state': 'done', 'sid': r['made'], 'name': 'x'}
        if name == 'lap' and req['verb'] == 'list':
            return dict(super().__call__('me@x', req, timeout), sessions=[dict(r) for r in self.rows['lap']])
        if req['verb'] == 'start':
            with self.lock:
                self.calls.append((name, req))
                self.started.setdefault(req['job'], (name, req))
            return {'ok': True, 'job': req['job']}
        return super().__call__('me@x' if name == 'lap' else target, req, timeout)

    def ran(self):
        """What was asked of each chat there is, in the order they started."""
        return [r['prompt'].split('\n')[0] for _, r in list(self.started.values())]


class Base(SmallLimits):
    def setUp(self):
        super().setUp()
        self.now, self.f, self.state = [T0], Many(), Path(mkdtemp())
        self.app = self.boot()

    def boot(self, state=None, f=None):
        app = server.App(fleet.Fleet(MACH + [LAP], f or self.f), state_dir=state or self.state, web_dir=self.state, sleep=lambda s: None, poll_every=0,
                         retry_waits=(0, 0), cfg_dir=Path(mkdtemp()), pusher=lambda *a: None, clock=lambda: self.now[0])
        app._refresh_soon = app._poll_soon = lambda *a, **k: None
        app.feat.dispatch._poll_soon = lambda name: None
        app.carry_on()
        app.fleet.poll()
        app.fleet.poll()
        return app

    def send(self, task, machine='desk', sid=FROM, at='desk', **kw):
        return self.app.post('/api/dispatch', dict({'from': {'machine': at, 'sid': sid}, 'machine': machine, 'task': task}, **kw))

    def check(self, r):
        up = (self.app.feat.dispatch.d.get(r['id']) or {'from': {'machine': 'desk', 'sid': FROM}})['from']  # only its sender may
        return self.app.get(f'/api/dispatch/{r["id"]}', {'machine': [up['machine']], 'sid': [up['sid']]})

    def until(self, r, state):
        for _ in range(500):
            d = self.check(r)
            if d['state'] == state:
                return d
            time.sleep(0.01)
        self.fail(f'stuck at {d}')

    def work(self, n, tag, **kw):
        """n tasks that work now."""
        out = [self.send(f'{tag}{i}', **kw) for i in range(n)]
        return [dict(r, sid=self.until(r, 'working')['sid']) for r in out]

    def ends(self, r):
        self.f.chat(r['sid']).update(status='idle')
        self.turn()
        self.assertEqual(self.check(r)['state'], 'done')

    def turn(self):
        self.now[0] += 1
        self.app.fleet.poll()
        self.app.feat.after_poll()


class Limits(Base):
    def test_five_of_one_chat_work_and_the_next_waits_and_says_why(self):
        first = self.work(5, 'a')
        r = self.send('a5', machine='tower')
        self.assertEqual((r['state'], r['job'], r['note']), ('queued', None, OF_CHAT))
        self.assertEqual((self.check(r)['state'], self.check(r)['note']), ('queued', OF_CHAT))
        (it,) = self.app.get('/api/later')['items']
        self.assertEqual((it['waiting'], it['by'], it['machine'], it['can']), (OF_CHAT, 'claude', 'tower', ['cancel', 'move', 'change']))
        self.turn()
        self.assertEqual(len(self.f.ran()), 5)
        self.ends(first[0])  # and the same pass gives its place to the next
        self.assertEqual(self.until(r, 'working')['machine'], 'tower')
        for _ in range(3):
            self.turn()
        ran = self.f.ran()
        self.assertEqual(sorted(ran[:5]), ['a0', 'a1', 'a2', 'a3', 'a4'])
        self.assertEqual(ran[5:], ['a5'])

    def test_the_limit_of_one_chat_holds_up_no_other(self):
        self.work(5, 'a')
        self.send('a5', machine='tower')
        self.assertEqual(self.until(self.send('b0', machine='tower', sid=OTHER), 'working')['machine'], 'tower')
        self.assertEqual(self.check({'id': next(iter(self.app.feat.dispatch.d))})['state'], 'working')

    def test_five_on_one_computer(self):
        self.work(3, 'a')
        b = self.work(2, 'b', sid=OTHER)
        r = self.send('b2', sid=OTHER)
        self.assertEqual((r['state'], r['note']), ('queued', ON_DESK))
        self.until(self.send('b3', machine='tower', sid=OTHER), 'working')  # the other one has places
        self.ends(b[0])
        self.until(r, 'working')

    def test_twelve_on_all_of_them(self):
        self.work(4, 'a', machine='desk')
        self.work(4, 'b', machine='tower', sid=OTHER)
        c = self.work(4, 'c', machine='lap', sid=THIRD, at='tower')
        r = self.send('a4', machine='lap')
        self.assertEqual((r['state'], r['note']), ('queued', OF_ALL))
        self.ends(c[0])
        self.until(r, 'working')

    def test_the_line_is_kept_in_order_and_nobody_new_goes_first(self):
        first = self.work(5, 'a')
        line = [self.send(f'l{i}') for i in range(3)]
        self.f.chat(first[0]['sid']).update(status='idle')
        self.f.chat(first[1]['sid']).update(status='idle')
        self.app.fleet.poll()
        self.check(first[0]), self.check(first[1])  # two places, and the queue hasn't looked yet
        new = self.send('new')
        for _ in range(4):
            self.turn()
        self.assertEqual(self.f.ran()[5:], ['l0', 'l1'])
        self.assertEqual([self.check(r)['state'] for r in (*line, new)], ['working', 'working', 'queued', 'queued'])

    def test_sub_chats_and_tasks_share_the_places_of_a_chat(self):
        self.work(3, 'a')
        sub = lambda n: self.app.post('/api/subchats', {'from': {'machine': 'desk', 'sid': FROM}, 'task': f'Review {n}.', 'name': f's{n}'})
        self.until(sub(0), 'working'), self.until(sub(1), 'working')
        self.assertEqual(self.send('a3', machine='tower')['note'], OF_CHAT)
        with self.assertRaises(server.HttpError) as e:
            sub(2)
        self.assertEqual(e.exception.code, 409)
        self.assertIn('5 chats', str(e.exception))

    def test_one_that_asked_in_its_report_takes_no_place_and_one_at_a_prompt_does(self):
        a = self.work(5, 'a')
        self.f.chat(a[0]['sid']).update(status='waiting')
        self.turn()
        self.assertEqual(self.check(a[0])['state'], 'asked')
        r = self.send('a5')
        self.assertEqual(r['state'], 'queued')
        self.f.reports[a[1]['sid']] = {'text': 'Half done.\n\nWhich one do you want?'}
        self.f.chat(a[1]['sid']).update(status='idle')
        self.turn()
        self.assertEqual(self.check(a[1])['state'], 'asked')
        self.until(r, 'working')

    def test_a_computer_that_is_away_has_not_finished_its_tasks(self):
        self.work(5, 'a', machine='tower')
        self.f.down.add('tower')
        for _ in range(6):
            self.turn()
        self.now[0] += 2 * DAY
        self.turn()
        self.assertEqual(self.send('a5')['note'], OF_CHAT)

    def test_many_at_the_same_moment(self):
        out, go = [], threading.Barrier(9)

        def one(i):
            go.wait()
            out.append(self.send(f't{i}'))
        ts = [threading.Thread(target=one, args=(i,)) for i in range(9)]
        [t.start() for t in ts], [t.join() for t in ts]
        for _ in range(4):
            time.sleep(0.05)
            self.turn()
        self.assertEqual(len(self.f.ran()), 5)
        self.assertEqual(sorted(self.check(r)['state'] for r in out), ['queued'] * 4 + ['working'] * 5)

    def test_one_that_waits_for_its_computer_needs_a_place_too(self):
        self.f.down.add('tower')
        for _ in range(6):
            self.turn()
        r = self.send('later', machine='tower', when={'kind': 'on'})
        self.assertEqual(r['note'], 'Waiting for Tower to come online.')
        a = self.work(5, 'a')
        self.f.down.clear()
        self.turn()
        self.assertEqual(self.check(r)['note'], OF_CHAT)
        self.ends(a[0])
        self.until(r, 'working')

    def test_what_a_person_starts_never_waits_for_a_place(self):
        self.work(5, 'a')
        self.send('a5')
        self.assertIn('job', self.app.post('/api/new', {'machine': 'desk', 'folder': 'p', 'prompt': 'Mine.'}))
        r = self.app.post('/api/new', {'machine': 'desk', 'folder': 'p', 'prompt': 'Mine too.', 'when': {'kind': 'on'}})
        for _ in range(200):
            if self.app.get(f'/api/later/{r["later"]}')['item']['state'] == 'started':
                break
            time.sleep(0.01)
        self.assertIn('Mine too.', self.f.ran())

    def test_a_task_that_sends_one_is_told_not_to_wait_for_it(self):
        a = self.work(5, 'a')
        r = self.send('more', sid=a[0]['sid'])
        # whole-tree counting: a[0] belongs to FROM's tree, which already has 5 working
        self.assertTrue(r['note'].startswith(OF_CHAT))
        self.assertIn("don't wait for this one", r['note'])
        self.assertEqual(self.app.get('/api/later')['items'][0]['waiting'], OF_CHAT)  # the person reads the reason alone

    def test_one_that_may_have_started_keeps_its_place_for_an_hour(self):
        self.work(4, 'a')
        r = self.send('a4', when={'kind': 'at', 'at': T0 + 10})
        with mock.patch.object(self.app, '_submit', lambda *a, **k: None):  # it goes out, and no answer ever comes
            self.now[0] += 20
            self.turn()
        self.app = self.boot()
        self.turn()
        self.assertEqual(self.check(r)['state'], 'failed')
        last = self.send('a5')
        self.assertEqual(last['note'], OF_CHAT)
        self.now[0] += 3700
        self.turn()
        self.until(last, 'working')

    def test_cancelled_in_line(self):
        self.work(5, 'a')
        r = self.send('a5')
        self.app.post('/api/later', {'op': 'cancel', 'id': r['later']})
        self.assertEqual((self.check(r)['state'], self.check(r)['error']), ('failed', 'It was cancelled before it started.'))


class Kept(Base):
    def test_a_task_that_is_not_over_is_never_dropped(self):
        a = self.work(2, 'a')
        self.f.chat(a[1]['sid']).update(status='waiting')
        self.turn()
        self.now[0] += 40 * DAY
        d = self.app.feat.dispatch
        with d.lock:
            for i in range(400):
                d.d[f'd-{i:012x}'] = {'job': None, 'from': {'machine': 'desk', 'sid': FROM}, 'machine': 'desk', 'task': 'x', 'folder': '', 'name': 'x',
                                      'created': self.now[0], 'done_at': self.now[0], 'state': 'failed', 'error': 'x'}
            d._save()
        self.app = self.boot()
        self.assertEqual([self.check(r)['state'] for r in a], ['working', 'asked'])
        self.assertEqual(sum(1 for r in self.app.feat.dispatch.d.values() if r['state'] == 'failed'), features.DISPATCH_MAX)

    def test_the_week_counts_from_its_end(self):
        (a,) = self.work(1, 'a')
        self.now[0] += 9 * DAY
        self.ends(a)
        self.assertEqual(self.check(a)['report'], 'Done.')
        self.now[0] += 6 * DAY
        self.turn()
        self.app.feat.dispatch._save()
        self.assertEqual(self.check(a)['state'], 'done')
        self.now[0] += 2 * DAY
        self.app.feat.dispatch._save()
        with self.assertRaises(server.HttpError) as e:
            self.check(a)
        self.assertEqual(e.exception.code, 404)


    def test_a_removed_computer_ends_its_tasks_without_saying_they_finished(self):
        (a,) = self.work(1, 'a', machine='tower')
        row = dict(self.app.fleet.machines['tower'])
        self.app.fleet.replace([m for m in self.app.fleet.config() if m['name'] != 'tower'])
        self.turn()
        self.assertEqual(self.check(a)['state'], 'working')  # it may only be linking again
        self.app.fleet.replace(self.app.fleet.config() + [row])
        self.now[0] += 4000
        self.turn()
        self.assertEqual(self.check(a)['state'], 'working')
        self.app.fleet.replace([m for m in self.app.fleet.config() if m['name'] != 'tower'])
        self.turn()
        self.now[0] += 4000
        self.turn()
        d = self.check(a)
        self.assertEqual((d['state'], d['error']), ('failed', 'Its computer was removed from Switchboard, so nobody knows how this task went. '
                                                              'It may still be running there.'))

    def test_a_list_of_computers_that_was_lost_ends_nothing(self):
        (a,) = self.work(1, 'a', machine='tower')
        self.app.fleet.closed = True
        self.app.fleet.replace([m for m in self.app.fleet.config() if m['name'] != 'tower'])
        for _ in range(3):
            self.now[0] += 4000
            self.turn()
        self.assertEqual(self.check(a)['state'], 'working')

    def test_tasks_on_a_computer_that_is_away_hold_up_no_other(self):
        away = self.work(3, 'a', machine='tower')
        here = self.work(1, 'b', sid=OTHER)[0]
        self.f.down.add('tower')
        self.turn()
        self.f.chat(here['sid']).update(status='idle')
        d = self.app.feat.dispatch
        with d.lock:
            for r in away:
                d.d[r['id']]['followed'] = 0
            d.d[here['id']]['followed'] = self.now[0]
        with mock.patch.object(features, 'SENT_PER_PASS', 1):
            self.turn()
        self.assertEqual(d.d[here['id']]['state'], 'done')


class Line(Base):
    def test_one_chat_cant_fill_the_line(self):
        self.work(5, 'a')
        for i in range(subchats.LINE_MAX):
            self.assertEqual(self.send(f'l{i}')['state'], 'queued')
        with self.assertRaises(server.HttpError) as e:
            self.send('over')
        self.assertEqual(e.exception.code, 409)
        self.assertIn('20 tasks of this chat are waiting already', str(e.exception))
        self.assertEqual(sum(1 for r in self.app.feat.dispatch.d.values() if r['task'] == 'over'), 0)  # nothing is kept of it
        self.assertEqual(self.send('b', machine='tower', sid=OTHER)['state'], 'starting')

    def test_all_chats_together_leave_the_person_places(self):
        self.work(5, 'a')
        self.app.post('/api/prefs', {'sub_limits': {'lines': 2}}, 'SwitchboardDesktop/1')
        self.send('l0'), self.send('l1')
        with self.assertRaises(server.HttpError) as e:
            self.send('l2')
        self.assertIn('2 tasks of all chats are waiting', str(e.exception))


class Restart(Base):
    FILES = ('dispatch.json', 'later.json', 'jobs.json', 'origins.json')

    def test_the_line_and_the_places_outlive_a_restart(self):
        a = self.work(5, 'a')
        line = [self.send('l0'), self.send('l1')]
        self.app = self.boot()
        self.turn()
        self.assertEqual([self.check(r)['note'] for r in line], [OF_CHAT] * 2)
        self.ends(a[0])
        self.until(line[0], 'working')
        self.assertEqual(self.check(line[1])['state'], 'queued')
        self.assertEqual(self.f.ran()[5:], ['l0'])

    def test_no_moment_to_end_at_starts_one_twice_or_loses_one(self):
        """The server ends after any write of its state, and a new one goes on from what was on disk. The computers remember
        which starts they have, as agent/sb.py does."""
        real, kept, seen = durable.put, [], threading.Lock()
        self.f.features.append('start_id')
        self.f.at_once = True

        def copy(f):
            g = Many()
            with f.lock:
                g.features, g.at_once, g.n, g.reports = f.features, True, f.n, dict(f.reports)
                g.started = {k: (n, dict(r)) for k, (n, r) in f.started.items()}
                g.rows = {n: [dict(r) for r in rows] for n, rows in f.rows.items()}
            return g

        def text(path):
            for _ in range(100):
                try:
                    return path.read_text()
                except PermissionError:  # (Windows, while another thread is replacing this very file)
                    time.sleep(0.01)
            return path.read_text()

        def put(path, *a, **k):
            out = real(path, *a, **k)
            if Path(path).parent == self.state and Path(path).name in self.FILES:
                with seen:
                    kept.append(({x: text(self.state / x) for x in self.FILES if (self.state / x).exists()}, copy(self.f), self.now[0]))
            return out

        def settle(app):
            for _ in range(60):
                self.now[0] += 5  # (one that was not reached is tried again after a minute)
                app.fleet.poll()
                app.feat.after_poll()
                tasks = app.feat.dispatch.d.values()
                if all(t['state'] in features.ENDED for t in tasks):
                    break
                time.sleep(0.01)
            return {t['task']: (t['state'], t.get('error') or t.get('note')) for t in app.feat.dispatch.d.values()}
        want = [f't{i}' for i in range(8)]
        with mock.patch.object(durable, 'put', put):
            for t in want:
                self.send(t)
            ends = settle(self.app)
        self.assertEqual(ends, {t: ('done', None) for t in want})
        self.assertEqual(sorted(self.f.ran()), want)
        checked = 0
        for n, (files, f, at) in enumerate(kept):
            if 'dispatch.json' not in files:
                continue
            state, self.now[0] = Path(mkdtemp()), at
            for x, text in files.items():
                (state / x).write_text(text)
            known = {r['task'] for r in json.loads(files['dispatch.json']).values()}
            ends = settle(self.boot(state, f))
            with self.subTest(ending=n):
                self.assertEqual(set(ends), known, 'lost')
                self.assertEqual(len(f.ran()), len(set(f.ran())), 'started twice')
                for t, (s, error) in ends.items():
                    if s != 'done':  # its launch was written down and never went out, or nobody can say: it says so
                        self.assertEqual(s, 'failed', (t, error))
                        self.assertTrue(error, t)
            checked += 1
        self.assertGreater(checked, 20)


if __name__ == '__main__':
    unittest.main()
