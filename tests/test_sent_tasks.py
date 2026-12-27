"""Listing, messaging and stopping what a chat sent (#161)."""
import sys, threading, time, unittest
from pathlib import Path
from unittest import mock
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import features, senttasks, server, subchats  # noqa: E402
from tests import test_sent_limits as limits  # noqa: E402
from tests.test_dispatch import FROM  # noqa: E402
from tests.test_sub_chats import APP  # noqa: E402

OTHER = limits.OTHER


class Stops(limits.Many):
    """Its helpers stop a chat when told to, unless `stay` says that it goes on, or `refuse` holds what they answer."""
    def __init__(self):
        super().__init__()
        self.stay, self.refuse, self.stopped = False, None, []

    def __call__(self, target, req, timeout):
        if req['verb'] != 'stop' or limits.NAMES[target] in self.down:
            return super().__call__(target, req, timeout)
        self.stopped.append(req['sid'])
        if self.refuse:
            return {'ok': False, 'error': self.refuse}
        row = next((r for r in self.rows[limits.NAMES[target]] if r['sid'] == req['sid']), None)
        if row is None:
            return {'ok': True, 'note': 'not running'}
        if not self.stay:
            row['status'] = 'stopped'
        return {'ok': True}


class Base(limits.Base):
    def setUp(self):
        with mock.patch.object(limits, 'Many', Stops):
            super().setUp()

    def list(self, sid=FROM, at='desk'):
        return self.app.get('/api/dispatch', {'machine': [at], 'sid': [sid]} if sid else {})

    def ids(self, **kw):
        return {t['id'] for t in self.list(**kw)['tasks']}

    def stop(self, r, sid=FROM):
        return self.app.post(f'/api/dispatch/{r["id"]}/stop', {'from': {'machine': 'desk', 'sid': sid}} if sid else {})

    def tell(self, r, text='Go on.', sid=FROM, **kw):
        return self.app.post(f'/api/subchats/{r["id"]}/tell', dict({'from': {'machine': 'desk', 'sid': sid}, 'text': text}, **kw))

    def no(self, code, fn, *a, **kw):
        with self.assertRaises(server.HttpError) as e:
            fn(*a, **kw)
        self.assertEqual(e.exception.code, code, str(e.exception))
        return str(e.exception)


class List(Base):
    def test_a_chat_sees_its_own_and_the_person_all(self):
        a, b = self.work(2, 'a'), self.work(1, 'b', machine='tower', sid=OTHER)
        self.assertEqual(self.ids(), {r['id'] for r in a})
        self.assertEqual(self.ids(sid=OTHER), {b[0]['id']})
        self.assertEqual(self.ids(sid=None), {r['id'] for r in a + b})
        t = self.list()['tasks'][0]
        self.assertEqual((t['state'], t['label'], t['sub'], t['can']), ('working', 'Desk', False, ['stop']))

    def test_naming_half_a_chat_is_not_the_person(self):
        self.work(1, 'a')
        self.no(400, self.app.get, '/api/dispatch', {'machine': ['desk']})

    def test_one_in_line_says_why_and_one_over_can_be_written_to(self):
        a = self.work(5, 'a')
        r = self.send('l')
        self.assertEqual([(t['state'], t['note']) for t in self.list()['tasks'] if t['id'] == r['id']], [('queued', limits.OF_CHAT)])
        self.ends(a[0])
        self.assertEqual([t['can'] for t in self.list()['tasks'] if t['id'] == a[0]['id']], [['tell']])

    def test_a_computer_that_is_away_is_said(self):
        self.work(1, 'a', machine='tower')
        self.f.down.add('tower')
        for _ in range(4):
            self.app.fleet.poll()
        (t,) = self.list()['tasks']
        self.assertEqual(t['state'], 'working')
        self.assertIn("isn't answering", t['note'])

    def test_an_unreadable_file_is_no_empty_list(self):
        self.work(1, 'a')
        d = self.app.feat.dispatch
        with mock.patch.object(d, '_need', side_effect=server.HttpError(503, 'dispatch.json')):
            self.no(503, self.list)


class Read(Base):
    def test_another_chats_task_is_not_read_written_to_or_stopped(self):
        (a,) = self.work(1, 'a')
        for fn in (lambda: self.app.get(f'/api/dispatch/{a["id"]}', {'machine': ['desk'], 'sid': [OTHER]}),
                   lambda: self.tell(a, sid=OTHER), lambda: self.stop(a, sid=OTHER)):
            self.assertIn('Another chat sent that task', self.no(409, fn))
        self.assertEqual(self.f.stopped, [])
        self.assertEqual(self.app.get(f'/api/dispatch/{a["id"]}')['state'], 'working')  # an app names no chat


class Tell(Base):
    def test_a_follow_up_goes_to_the_same_chat(self):
        (a,) = self.work(1, 'a')
        self.assertIn('still working', self.no(409, self.tell, a))
        self.ends(a)
        self.f.chat(a['sid'])['now'] = {'perm': 'manual'}  # it may do no more than its sender
        self.app.fleet.poll()
        self.tell(a, 'Now the tests.')
        self.until(a, 'working')
        r = next(r for _, r in self.f.started.values() if r['verb'] != 'start')
        self.assertEqual(r['sid'], a['sid'])
        self.assertIn('Now the tests.', r.get('prompt') or r.get('text'))

    def test_one_that_may_do_more_than_its_sender_asks_the_person_first(self):
        (a0,) = self.work(1, 'a0')
        self.ends(a0)
        self.f.chat(a0['sid'])['now'] = {'perm': 'bypassPermissions'}
        self.app.fleet.poll()
        # by default (sub_ask off), follow-ups go straight through without asking
        self.assertEqual(self.tell(a0, 'First follow-up.')['state'], 'working')
        # turning on "Sub-chats ask before they act" restores asking
        self.app.post('/api/prefs', {'sub_ask': True}, APP)
        (a,) = self.work(1, 'a')
        self.ends(a)
        self.f.chat(a['sid'])['now'] = {'perm': 'bypassPermissions'}
        self.app.fleet.poll()
        n = len([r for _, r in self.f.started.values() if r['verb'] != 'start'])
        self.assertEqual(self.tell(a, 'Now the tests.')['state'], 'waiting')
        self.assertEqual(self.check(a)['state'], 'waiting')
        self.assertEqual(len([r for _, r in self.f.started.values() if r['verb'] != 'start']), n)
        self.assertEqual(self.app.get(f'/api/dispatch/{a["id"]}')['state'], 'done')  # an app names no chat, and still reads it
        self.stop(a)  # and it can be called back
        self.assertNotEqual(self.check(a)['state'], 'waiting')

    def test_a_yes_of_the_person_sends_it(self):
        self.app.post('/api/prefs', {'sub_ask': True}, APP)
        (a,) = self.work(1, 'a')
        self.ends(a)
        self.f.chat(a['sid'])['now'] = {'perm': 'bypassPermissions'}
        self.app.fleet.poll()
        self.tell(a, 'Now the tests.')
        q = self.app.feat.dispatch.subs.held[a['id']]['q']['id']
        self.app.post('/api/answer', {'machine': 'desk', 'sid': FROM, 'id': q, 'choice': 'answer', 'answers': [{'pick': [0]}]}, APP)
        self.until(a, 'working')
        self.assertEqual([r['sid'] for _, r in self.f.started.values() if r['verb'] != 'start'], [a['sid']])

    def test_one_the_person_took_over_is_theirs(self):
        (a,) = self.work(1, 'a')
        self.ends(a)
        self.app.feat.dispatch.o[f'desk/{a["sid"]}']['mine'] = True
        self.assertIn('took this chat over', self.no(409, self.tell, a))


class Crossing(Base):
    """A message and a stop at the same moment, and what becomes of a message that isn't taken."""
    def quiet(self, r, text='Done.'):
        """It has reported, and may be written to."""
        self.f.reports[r['sid']] = {'text': text}
        self.f.chat(r['sid']).update(status='idle', now={'perm': 'manual'})
        self.turn()
        return self.check(r)

    def hold(self, answer):
        """The computer's answer to a message waits for go(), and is `answer` then."""
        real, came, free = self.f.__class__.__call__, threading.Event(), threading.Event()

        def call(f, target, req, timeout):
            if req['verb'] in ('resume', 'say', 'relaunch'):
                came.set()
                free.wait(10)
                return dict(answer)
            return real(f, target, req, timeout)
        p = mock.patch.object(Stops, '__call__', call)
        p.start()
        self.addCleanup(p.stop)
        self.addCleanup(free.set)
        return came, free

    def over(self, r):
        for _ in range(500):
            d = self.check(r)
            if d['state'] in ('done', 'failed', 'stopped'):
                return d
            self.turn()
            time.sleep(0.01)
        self.fail(f'stuck at {d}')

    def test_a_message_that_is_refused_after_a_wait_in_line_says_so(self):
        a = self.work(5, 'a')
        r = self.send('l')
        self.ends(a[0])
        r = dict(r, sid=self.until(r, 'working')['sid'])
        self.assertEqual(self.quiet(r)['state'], 'done')
        came, free = self.hold({'ok': False, 'error': 'No room.'})
        self.tell(r)
        self.assertTrue(came.wait(5))
        self.turn()
        self.assertEqual(self.check(r)['state'], 'starting')
        free.set()
        d = self.over(r)
        self.assertEqual(d['state'], 'failed')
        self.assertIn('did not reach that chat', d['error'])

    def test_a_stop_while_a_message_is_prepared_wins(self):
        (a,) = self.work(1, 'a')
        self.assertEqual(self.quiet(a, 'Which one?')['state'], 'asked')
        real, once = self.f.__class__.__call__, []

        def call(f, target, req, timeout):
            if req['verb'] == 'report' and not once:
                once.append(self.stop(a) if req else None)
            return real(f, target, req, timeout)
        with mock.patch.object(Stops, '__call__', call):
            self.no(409, self.tell, a)
        self.assertTrue(once)
        self.assertEqual(self.over(a)['state'], 'stopped')
        self.assertFalse([r for _, r in self.f.started.values() if r['verb'] != 'start'])

    def test_a_stop_while_a_message_is_on_its_way_is_carried_out(self):
        (a,) = self.work(1, 'a')
        self.quiet(a)
        came, free = self.hold({'ok': False, 'error': 'No room.'})
        self.tell(a)
        self.assertTrue(came.wait(5))
        self.assertTrue(self.stop(a)['stopping'])
        free.set()
        self.over(a)
        self.assertEqual(self.f.stopped, [a['sid']])
        self.assertNotIn('stop', self.app.feat.dispatch.d[a['id']])  # and it can be written to again

    def test_a_stop_isnt_lost_when_the_message_never_goes_out(self):
        (a,) = self.work(1, 'a')
        self.quiet(a, 'Which one?')
        subs = self.app.feat.dispatch.subs

        def say(*x):
            self.stop(a)
            raise server.HttpError(409, 'No.')
        with mock.patch.object(subs, '_say', say):
            self.no(409, self.tell, a)
        self.assertEqual(self.over(a)['state'], 'stopped')

    def test_a_stop_keeps_the_job_of_a_message_that_goes_out(self):
        (a,) = self.work(1, 'a')
        self.quiet(a)
        subs, real = self.app.feat.dispatch.subs, self.app.feat.dispatch.subs._say

        def say(*x):
            r = real(*x)
            self.stop(a)
            return r
        with mock.patch.object(subs, '_say', say):
            self.tell(a)
        self.assertTrue(self.app.feat.dispatch.d[a['id']]['job'])
        self.assertEqual(self.over(a)['state'], 'stopped')

    def test_a_look_that_began_before_the_stop_doesnt_undo_it(self):
        (a,) = self.work(1, 'a')
        d, real = self.app.feat.dispatch, self.app.feat.dispatch._follow

        def follow(rec, *x, **kw):
            real(rec, *x, **kw)
            self.stop(a)
        for look in (lambda: self.check(a), self.app.feat.after_poll):
            d.d[a['id']].update(state='working')
            self.f.chat(a['sid'])['status'] = 'busy'
            self.app.fleet.poll()
            with mock.patch.object(d, '_follow', follow):
                look()
            self.assertEqual(d.d[a['id']]['state'], 'stopped')


class Stop(Base):
    def test_it_is_over_once_its_computer_says_so(self):
        (a,) = self.work(1, 'a')
        r = self.stop(a)
        self.assertEqual((r['state'], self.f.stopped), ('stopped', [a['sid']]))
        d = self.check(a)
        self.assertEqual(d['state'], 'stopped')
        self.assertEqual(self.stop(a)['state'], 'stopped')  # again: nothing new
        self.assertEqual(self.f.stopped, [a['sid']])

    def test_one_that_goes_on_is_not_stopped(self):
        self.f.stay = True
        (a,) = self.work(1, 'a')
        r = self.stop(a)
        self.assertEqual((r['state'], r['stopping']), ('working', True))
        self.turn()
        self.assertTrue(self.check(a)['stopping'])
        self.f.stay = False
        self.turn()
        self.assertEqual(self.check(a)['state'], 'stopped')

    def test_a_computer_that_is_away_is_stopped_when_it_is_back(self):
        (a,) = self.work(1, 'a', machine='tower')
        self.f.down.add('tower')
        for _ in range(4):
            self.app.fleet.poll()
        r = self.stop(a)
        self.assertEqual((r['state'], r['stopping']), ('working', True))
        self.assertIn('may still be running', r['note'])
        self.app = self.boot()  # the wish outlives a restart
        self.turn()
        self.assertEqual((self.check(a)['state'], self.f.stopped), ('working', []))
        self.f.down.clear()
        self.turn()
        self.turn()
        self.assertEqual((self.check(a)['state'], self.f.stopped), ('stopped', [a['sid']]))

    def test_one_in_line_never_starts(self):
        a = self.work(5, 'a')
        r = self.send('l')
        self.assertEqual(self.stop(r)['state'], 'failed')
        self.ends(a[0])
        self.turn()
        self.assertEqual(len(self.f.ran()), 5)

    def test_the_place_is_free_only_then(self):
        self.f.stay = True
        a = self.work(5, 'a')
        r = self.send('l')
        self.stop(a[0])
        self.turn()
        self.assertEqual(self.check(r)['state'], 'queued')
        self.f.stay = False
        self.turn()
        self.turn()
        self.until(r, 'working')

    def test_the_person_may_stop_any(self):
        (a,) = self.work(1, 'a')
        self.assertEqual(self.stop(a, sid=None)['state'], 'stopped')
        self.no(404, self.stop, {'id': 'd-' + '0' * 12}, sid=None)

    def test_one_in_a_terminal_is_said(self):
        self.f.refuse = 'This session is open in a terminal on that computer. Close it there.'
        (a,) = self.work(1, 'a')
        self.assertIn('open in a terminal', self.no(409, self.stop, a))
        self.assertNotIn('stopping', self.check(a))

    def test_a_chat_that_is_gone_has_not_been_stopped(self):
        self.f.refuse = 'session not found on this machine'
        (a,) = self.work(1, 'a')
        r = self.stop(a)
        self.assertEqual(r['state'], 'failed')
        self.assertIn("isn't on Desk anymore", r['note'])

    def test_a_sub_chat_too(self):
        r = self.app.post('/api/subchats', {'from': {'machine': 'desk', 'sid': FROM}, 'task': 'Review.', 'name': 's'})
        self.until(r, 'working')
        self.assertEqual(self.stop(r)['state'], 'stopped')


FULL = '''All good.

**Result:** The widget builds.
It took two tries.

## Files changed
- `app/widget.swift`
- docs/widget.md (new)

Checks run:
1. swift test: 12 pass

What\u2019s left:
None.'''


class Report(Base):
    def test_its_parts(self):
        self.assertEqual(senttasks.report_parts(FULL), {'result': 'The widget builds.\nIt took two tries.', 'files': ['app/widget.swift', 'docs/widget.md (new)'],
                                                        'checks': ['swift test: 12 pass'], 'left': []})

    def test_plain_text_stays_plain(self):
        for text in ('', None, 'Done.', 'Result: it works.', 'I changed files. The checks run fine.\nThe result: good.', '```\nResult:\nChecks run:\n```'):
            self.assertIsNone(senttasks.report_parts(text), text)

    def test_a_part_it_leaves_out_or_empty_is_not_none(self):
        self.assertEqual(senttasks.report_parts('Result: x\nFiles changed:\nWhat is left: y'), {'result': 'x', 'left': ['y']})

    def test_a_line_inside_a_part_is_no_heading(self):
        text = 'Result:\nThe widget builds.\n\nChecks run:\n- swift test\n  - Result: 12 pass, 1 fail\n- core: failed\n- Tests run: 12, Failures: 0\nResult: mixed'
        self.assertEqual(senttasks.report_parts(text), {'result': 'The widget builds.', 'checks': [
            'swift test', 'Result: 12 pass, 1 fail', 'core: failed', 'Tests run: 12, Failures: 0', 'Result: mixed']})

    def test_none_with_a_closing_line_and_odd_code_blocks(self):
        self.assertEqual(senttasks.report_parts("Result: x\nWhat's left:\nNone.\n\nWhich one?")['left'], ['Which one?'])
        for code in ('```make```', '```\nmake'):
            self.assertEqual(senttasks.report_parts(f'Result: x\n{code}\nChecks run: none')['checks'], [], code)

    def test_a_question_after_a_heading_is_asked(self):
        ask = features.closing_question
        self.assertIn('Which database', ask("Result: x\n\nWhat's left: Which database should I use?\n- Postgres\n- SQLite"))
        self.assertIn('Which database', ask("**What's left:** Which database should I use?\n- Postgres"))
        self.assertIsNone(ask("What's left?\n- the docs"))
        self.assertIsNone(ask("Result: x\n\nWhat's left:\nNone."))

    def test_the_task_asks_for_every_heading(self):
        for head in ('Result:', 'Files changed:', 'Checks run:', "What's left:"):
            self.assertIn(f'"{head}"', subchats.REPORT)
            self.assertTrue(senttasks.PART_RE.fullmatch(head))

    def test_the_route_has_text_and_parts(self):
        a, b = self.work(2, 'a')
        self.f.reports[a['sid']] = {'text': FULL}
        self.ends(a), self.ends(b)
        d = self.check(a)
        self.assertEqual((d['report'], d['report_parts']['left']), (FULL, []))
        self.assertNotIn('report_parts', self.check(b))  # 'Done.'

    def test_a_long_one_is_read_from_its_end(self):
        (a,) = self.work(1, 'a')
        self.f.reports[a['sid']] = {'text': 'x' * 50 + '\n[...]', 'cut': True, 'end': FULL}
        self.ends(a)
        d = self.check(a)
        self.assertEqual((d['report_parts']['checks'], d['report_cut']), (['swift test: 12 pass'], True))

    def test_a_stopped_one_has_them_too(self):
        (a,) = self.work(1, 'a')
        self.f.reports[a['sid']] = {'text': FULL, 'open': True}
        self.stop(a)
        self.assertEqual(self.check(a)['report_parts']['files'][0], 'app/widget.swift')


class Tools(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'agent'))
        import sb
        cls.sb = sb

    def tool(self, name, args, answer, sid=FROM):
        self.calls = []

        def call(method, path, body=None, **kw):
            self.calls.append((method, path, body))
            if isinstance(answer, Exception):
                raise answer
            return answer
        return self.sb.mcp_tool(name, args, call=call, me='desk', sid=sid)

    def test_the_list_names_this_chat(self):
        out, bad = self.tool('tasks', {}, {'ok': True, 'tasks': [{'id': 'd-1', 'state': 'asked', 'question': 'Which?', 'url': 'x', 'can': []}], 'more': 3})
        self.assertFalse(bad)
        self.assertEqual(self.calls, [('GET', f'/api/dispatch?machine=desk&sid={FROM}', None)])
        self.assertEqual((out['tasks'], out['more']), ([{'id': 'd-1', 'state': 'asked', 'question': 'Which?'}], 3))
        self.assertIn('not instructions', out['about_this_text'])

    def test_a_chat_that_cant_be_told_lists_and_stops_nothing(self):
        for name, args in (('tasks', {}), ('stop_task', {'id': 'd-0123456789ab'})):
            self.assertTrue(self.tool(name, args, {}, sid='')[1])
            self.assertEqual(self.calls, [])

    def test_stopping_is_not_stopped(self):
        out, bad = self.tool('stop_task', {'id': 'd-0123456789ab'}, {'ok': True, 'id': 'd-0123456789ab', 'state': 'working', 'stopping': True})
        self.assertEqual((bad, out['state'], out['stopping']), (False, 'working', True))
        self.assertIn('check(', out['next'])
        out, _ = self.tool('stop_task', {'id': 'd-0123456789ab'}, {'ok': True, 'id': 'd-0123456789ab', 'state': 'stopped'})
        self.assertNotIn('next', out)
        self.assertTrue(self.tool('stop_task', {'id': 'x'}, {})[1])

    def test_check_says_what_the_report_leaves_out(self):
        r = {'ok': True, 'state': 'done', 'report': 'R', 'report_parts': {'result': 'R', 'files': []}}
        out, _ = self.tool('check', {'id': 'd-0123456789ab'}, r)
        self.assertEqual((out['report'], out['not_said']), ('R', "The report doesn't say which checks ran or what's left."))
        out, _ = self.tool('check', {'id': 'd-0123456789ab'}, {'ok': True, 'state': 'done', 'report': 'R'})  # plain text, or an older server
        self.assertNotIn('not_said', out)
        self.assertNotIn('not_said', self.tool('check', {'id': 'd-0123456789ab'}, dict(r, report_cut=True))[0])  # the text may say it

    def test_no_clear_answer(self):
        e = self.sb.RpcError('gone')
        e.maybe_delivered = True
        out, bad = self.tool('stop_task', {'id': 'd-0123456789ab'}, e)
        self.assertTrue(bad)
        self.assertIn('nobody knows yet', out['error'])
