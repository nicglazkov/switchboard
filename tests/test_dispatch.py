"""Dispatch: a chat on one machine sends work to another and gets its report; the MCP server Claude uses for it."""
import io, json, os, shutil, socket, subprocess, sys, tempfile, threading, time, unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import mkdtemp
from tests.helpers import ROOT, assistant, fresh_sb, until, user, write_transcript
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import features, fleet, server  # noqa: E402
from tests.test_auto import DESK, PC, Fake  # noqa: E402
from tests.test_server import MACH  # noqa: E402

FROM = 'aa' * 4 + '-1111-2222-3333-444444444444'
CHILD = 'cc' * 4 + '-1111-2222-3333-444444444444'


class Box(Fake):
    """Fake machines where the started chat shows up in the Desk's list and can be moved along by the test."""
    def __init__(self):
        super().__init__()
        self.row, self.extra = None, {}
        self.busy = None  # what the busy verb says; None: an agent from before it had one
        self.no_report = None  # what the report verb raises, or the error it answers with
        self.said = {}  # what else the report verb says (open, end)
        self.report = 'Did it.\n\nChanged: app/Widget.swift\n\nLeft: nothing.'

    def __call__(self, target, req, timeout):
        name = 'desk' if target == 'me@x' else 'tower'
        if name in self.down:
            raise OSError('No route to host')
        if req['verb'] == 'list':
            with self.lock:
                self.calls.append((name, req))
            rows = [dict(self.row)] if self.row and name == self.row['_m'] else []
            return {'ok': True, 'sessions': [{k: v for k, v in r.items() if k != '_m'} for r in rows], 'limits': None,
                    'launcher': {'alive': True} if name == 'desk' else {'alive': None},
                    'features': ['busy'] if self.busy is not None else [], **self.extra}
        if req['verb'] == 'busy' and self.busy is not None:
            with self.lock:
                self.calls.append((name, req))
            if isinstance(self.busy, Exception):
                raise self.busy
            return dict(self.busy, ok=True)
        if req['verb'] == 'report':
            with self.lock:
                self.calls.append((name, req))
            if isinstance(self.no_report, Exception):
                raise self.no_report
            if self.no_report:
                return {'ok': False, 'error': self.no_report}
            return {'ok': True, 'text': self.report, **self.said} if req['sid'] == CHILD else {'ok': False, 'error': 'session not found on this computer'}
        if req['verb'] == 'job':
            with self.lock:
                self.calls.append((name, req))
            self.row = {'_m': name, 'sid': CHILD, 'title': 'x', 'status': 'busy', 'ctx': 0, 'cold': False, 'mtime': 1.0, 'kind': 'background'}
            return {'ok': True, 'state': 'done', 'sid': CHILD, 'url': 'https://claude.ai/code/session_CHILD', 'name': 'x'}
        return super().__call__(target, req, timeout)


class ProviderTurns(unittest.TestCase):
    def test_only_explicit_provider_errors_count(self):
        with tempfile.TemporaryDirectory() as tmp:
            sb = fresh_sb(tmp)
            reply = {'type': 'assistant', 'message': {'content': 'Usage limit reached.'}}
            bad = dict(reply, isApiErrorMessage=True, error='rate_limit')
            read = lambda rows: sb.transcript_stats(write_transcript(tmp, rows)).get('turn_error')
            self.assertEqual(read([bad]), 'Usage limit reached.')
            self.assertIsNone(read([bad, reply]))
            self.assertEqual(read([dict(bad, error='authentication_failed')]), 'Sign in again.')
            self.assertEqual(sb.turn_failure(-32603, 'INVALID_ARGUMENT media data is empty'), 'The picture was empty.')

    def test_codex_error_clears_on_retry(self):
        with tempfile.TemporaryDirectory() as tmp:
            sb = fresh_sb(tmp)
            event = lambda kind: dict(type='event_msg', payload=dict(type=kind, message='401 token expired'))
            rows = [event('task_started'), event('error'), event('task_complete')]
            info = lambda: sb.codex_tail_info(write_transcript(tmp, rows))
            self.assertEqual(info()['turn_error'], 'Sign in again.')
            rows.extend([event('task_started'), event('agent_message'), event('task_complete')])
            self.assertNotIn('turn_error', info())


class DispatchServer(unittest.TestCase):
    def test_no_fleet_copies_for_empty_dispatch(self):
        from unittest.mock import patch
        app = self.make()
        with patch.object(app.fleet, 'snapshot', wraps=app.fleet.snapshot) as snapshot:
            for _ in range(3):
                app.feat.dispatch.after_poll()
            snapshot.assert_not_called()

    def make(self, clock=time.time):
        self.f = Box()
        self.state, cfg = Path(mkdtemp()), Path(mkdtemp())
        (cfg / 'caps.json').write_text(json.dumps({'desk': True, 'tower': True}))
        app = server.App(fleet.Fleet(MACH, self.f), state_dir=self.state, web_dir=self.state, sleep=lambda s: None, poll_every=0,
                         retry_waits=(0, 0), cfg_dir=cfg, pusher=lambda *a: None, clock=clock)
        app._refresh_soon = lambda *a, **k: None
        app.post('/api/prefs', {'ai_auto_machine': True})
        app.fleet.poll()
        app.feat.auto.refresh(app.fleet.snapshot()['machines'], wait=5)
        app.feat.dispatch._poll_soon = lambda name: app.fleet.poll_one(name)
        self.app = app
        return app

    def send(self, **kw):
        body = {'from': {'machine': 'tower', 'sid': FROM}, 'machine': 'desk', 'task': 'Build the iOS widget and run its tests.',
                'folder': 'switchboard', 'mode': 'normal'}
        body.update(kw)
        return self.app.post('/api/dispatch', body)

    def started(self):
        for _ in range(300):  # the launch goes out on its own thread
            if self.f.verbs('start'):
                break
            time.sleep(0.01)
        return self.f.verbs('start')

    def until(self, did, want):
        for _ in range(300):
            r = self.app.get(f'/api/dispatch/{did}')
            if r['state'] == want:
                return r
            time.sleep(0.01)
        self.fail(f'stuck at {r}')

    def test_provider_failure_is_not_a_previous_report(self):
        app = self.make()
        did = self.send()['id']
        self.started()
        self.until(did, 'working')
        self.f.row.update(status='idle', state='failed', turn_error='Sign in again.')
        app.fleet.poll()
        result = self.until(did, 'failed')
        self.assertEqual(result['error'], 'Sign in again.')
        self.assertIsNone(result['report'])

    def test_the_whole_trip(self):
        app = self.make()
        r = self.send()
        self.assertRegex(r['id'], r'^d-[0-9a-f]{12}$')
        self.assertEqual((r['machine'], r['ok']), ('desk', True))
        self.assertTrue(r['job'].startswith('s-'))
        (_, start), = self.started()
        self.assertEqual(start['name'], 'Build the iOS widget and run its tests (for Tower)')
        self.assertEqual(start['folder'], 'switchboard')
        self.assertTrue(start['prompt'].startswith('Build the iOS widget and run its tests.\n\n'))
        self.assertIn('You were sent this by a Claude Code session on Tower. Do the work here, then end with a short report ', start['prompt'])
        w = self.until(r['id'], 'working')
        self.assertEqual((w['sid'], w['url'], w['report']), (CHILD, 'https://claude.ai/code/session_CHILD', None))
        self.f.row.update(status='idle', ctx=0)  # idle before any reply: not done yet
        app.fleet.poll()
        self.assertEqual(app.get(f'/api/dispatch/{r["id"]}')['state'], 'working')
        self.f.row.update(status='waiting', ctx=9000)
        app.fleet.poll()
        self.assertIn('Waiting at a prompt on', app.get(f'/api/dispatch/{r["id"]}')['note'])
        self.f.row.update(status='idle', ctx=21000)
        app.fleet.poll()
        d = self.until(r['id'], 'done')
        self.assertEqual(d['report'], self.f.report)
        self.assertEqual(d['label'], 'Desk')
        self.assertIsInstance(d['elapsed'], int)
        n = len(self.f.verbs('report'))
        self.assertEqual(app.get(f'/api/dispatch/{r["id"]}')['report'], self.f.report)
        self.assertEqual(len(self.f.verbs('report')), n)  # read once, kept
        saved = json.loads((self.state / 'dispatch.json').read_text())[r['id']]
        self.assertEqual((saved['state'], saved['from']), ('done', {'machine': 'tower', 'sid': FROM}))

    def test_a_check_that_comes_after_the_launch_was_forgotten_still_finds_the_chat(self):
        # Audit, server 2: launches are kept an hour, tasks a week. A first check() later than that answered
        # "Switchboard lost track of the launch" for a chat that was running fine.
        now = [1_800_000_000.0]
        app = self.make(clock=lambda: now[0])
        r = self.send()
        for _ in range(300):
            if app.jobs[r['job']]['state'] == 'done':
                break
            time.sleep(0.01)
        for _ in range(300):  # the task takes the chat as the launch ends, with nobody asking
            if json.loads((self.state / 'dispatch.json').read_text())[r['id']].get('sid') == CHILD:
                break
            time.sleep(0.01)
        now[0] += server.JOB_KEEP + 100
        with app.jobs_lock:
            app._jobs_save()  # any later job saves, and the old one goes
        self.assertNotIn(r['job'], json.loads((self.state / 'jobs.json').read_text()))
        app.jobs.pop(r['job'], None)
        self.f.row.update(status='busy', mtime=now[0], last_ts=now[0])
        app.fleet.poll()
        w = app.get(f'/api/dispatch/{r["id"]}')
        self.assertEqual((w['state'], w['sid'], w['url']), ('working', CHILD, 'https://claude.ai/code/session_CHILD'))
        self.f.row.update(status='idle', ctx=21000)
        app.fleet.poll()
        self.assertEqual(self.until(r['id'], 'done')['report'], self.f.report)

    def test_a_failed_launch_is_kept_with_the_task_too(self):
        app = self.make()
        real = self.f.__call__
        app.fleet.transport = lambda t, req, to: {'ok': True, 'state': 'error', 'error': 'folder does not exist'} if req['verb'] == 'job' else real(t, req, to)
        r = self.send()
        for _ in range(300):
            if json.loads((self.state / 'dispatch.json').read_text())[r['id']]['state'] == 'failed':
                break
            time.sleep(0.01)
        app.jobs.clear()
        self.assertEqual(app.get(f'/api/dispatch/{r["id"]}')['error'], 'folder does not exist')

    def unchecked(self, bg='abcd1234'):
        """A task whose computer started the chat and could not say whether it runs: only its background id is known."""
        self.now = [time.time()]
        app = self.make(clock=lambda: self.now[0])
        app.fleet.clock = lambda: self.now[0]
        self.unseen(app, bg)
        did = self.send()['id']
        for _ in range(300):
            if app.jobs[app.feat.dispatch.d[did]['job']]['state'] == 'done':
                break
            time.sleep(0.01)
        return app, did

    def unseen(self, app, bg):
        app.feat.dispatch._poll_soon = lambda name: None
        app.fleet.transport = lambda t, req, to: {'ok': True, 'state': 'done', 'sid': None, 'bg_id': bg, 'unchecked': True} \
            if req['verb'] == 'job' else self.f(t, req, to)

    def pass_(self, app, s=20):
        self.now[0] += s
        app.fleet.poll()
        app.feat.dispatch.after_poll()

    def came(self, **kw):
        self.f.row = dict({'_m': 'desk', 'sid': CHILD, 'title': 'x', 'status': 'busy', 'ctx': 0, 'cold': False, 'mtime': 1.0,
                           'kind': 'background', 'bg_id': 'abcd1234', 'url': 'https://claude.ai/code/session_CHILD'}, **kw)

    def test_a_launch_nobody_could_check_is_followed_once_its_chat_shows_up(self):
        app, did = self.unchecked()
        w = app.get(f'/api/dispatch/{did}')
        self.assertEqual((w['state'], w.get('error')), ('starting', None))  # "failed" would have the task sent twice
        self.assertIn('Desk', w['note'])
        self.came(sid='ee' + CHILD[2:], bg_id='99999999')  # someone else's chat
        self.pass_(app)
        self.assertEqual(app.get(f'/api/dispatch/{did}')['state'], 'starting')
        app.jobs.clear()  # jobs are forgotten after an hour
        self.assertEqual(app.get(f'/api/dispatch/{did}')['state'], 'starting')
        self.came()
        self.pass_(app)
        w = app.get(f'/api/dispatch/{did}')
        self.assertEqual((w['state'], w['sid'], w['url']), ('working', CHILD, 'https://claude.ai/code/session_CHILD'))
        self.assertEqual(app.feat.dispatch.origin(f'desk/{CHILD}')['sid'], FROM)
        self.came(status='idle', ctx=21000)
        self.pass_(app)
        self.assertEqual(app.get(f'/api/dispatch/{did}')['report'], self.f.report)

    def test_a_repeat_of_an_unchecked_launch_gets_the_same_task(self):
        app, _ = self.unchecked()
        body = {'from': {'machine': 'tower', 'sid': FROM}, 'machine': 'desk', 'task': 'Build it.', 'id': 'd-0123456789ab'}
        first = app.post('/api/dispatch', body)
        for _ in range(300):
            if app.jobs[first['job']]['state'] == 'done':
                break
            time.sleep(0.01)
        app.jobs.clear()  # the job is forgotten: the task goes on by its background id, and is not a lost launch
        self.pass_(app)
        n = len(self.f.verbs('start'))
        self.assertEqual(app.post('/api/dispatch', body), first)
        self.assertEqual(app.get('/api/dispatch/d-0123456789ab')['state'], 'starting')
        self.assertEqual(len(self.f.verbs('start')), n)
        self.came()
        self.pass_(app)
        self.assertEqual(app.get('/api/dispatch/d-0123456789ab')['sid'], CHILD)

    def test_an_unchecked_launch_already_finished_when_it_shows_up(self):
        for status in ('idle', 'stopped'):
            app, did = self.unchecked()
            self.came(status=status, ctx=21000)
            app.fleet.poll()
            w = app.get(f'/api/dispatch/{did}')  # the sender's own check finds it too
            self.assertEqual((w['state'], w['report']), ('done', self.f.report), status)
            self.assertTrue(app.feat.dispatch.origin(f'desk/{CHILD}'))

    def test_an_unchecked_launch_that_never_shows_up_fails_after_its_computer_answered_a_while(self):
        app, did = self.unchecked()
        state = lambda: app.get(f'/api/dispatch/{did}')['state']
        self.pass_(app)
        self.f.down.add('desk')  # away for hours: that says nothing
        for _ in range(20):
            self.pass_(app, 600)
        self.assertIn("isn't answering", app.get(f'/api/dispatch/{did}')['note'])
        self.f.down.clear()
        self.f.extra = {'agents_ok': False}  # there, and Claude Code can't say what runs
        for _ in range(20):
            self.pass_(app)
        self.f.extra = {}
        for _ in range(4):
            self.pass_(app)
            for _ in range(5):  # looking more often is not more answers
                self.assertEqual(state(), 'starting')
        for _ in range(4):
            self.pass_(app)
        w = app.get(f'/api/dispatch/{did}')
        self.assertEqual(w['state'], 'failed')
        self.assertIn('may still have run', w['error'])
        self.assertIn('Ask the user before', w['error'])

    def test_an_unchecked_launch_outlives_a_server_restart(self):
        app, did = self.unchecked()
        for _ in range(3):
            self.pass_(app)
        app = self.app = server.App(fleet.Fleet(MACH, self.f), state_dir=self.state, web_dir=self.state, sleep=lambda s: None, poll_every=0,
                                    retry_waits=(0, 0), cfg_dir=Path(mkdtemp()), pusher=lambda *a: None, clock=lambda: self.now[0])
        app._refresh_soon = lambda *a, **k: None
        app.fleet.clock = lambda: self.now[0]
        self.unseen(app, 'abcd1234')
        app.jobs.clear()
        self.now[0] += 3600
        self.assertEqual(app.get(f'/api/dispatch/{did}')['state'], 'starting')  # it has not asked Desk yet
        self.pass_(app)
        self.assertEqual(app.get(f'/api/dispatch/{did}')['state'], 'starting')
        self.came(status='idle', ctx=21000)
        self.pass_(app)
        self.assertEqual(app.get(f'/api/dispatch/{did}')['report'], self.f.report)

    def test_an_unchecked_launch_without_an_id_asks_before_it_is_sent_again(self):
        app, did = self.unchecked(bg=None)
        w = app.get(f'/api/dispatch/{did}')
        self.assertEqual(w['state'], 'failed')
        self.assertIn('Ask the user before', w['error'])

    def test_done_waits_for_its_subagents_and_commands(self):
        # Audit, server 4: the turn ended, so check() said done and handed over a report written before the
        # subagents finished.
        app = self.make()
        self.f.busy = {'live': False}
        r = self.send()
        self.until(r['id'], 'working')
        self.f.busy = {'live': True, 'subagents': ['Audit'], 'commands': [], 'replying': False, 'pending': [],
                       'summary': '1 subagent is still running.'}
        self.f.row.update(status='idle', ctx=21000)
        app.fleet.poll()
        w = app.get(f'/api/dispatch/{r["id"]}')
        self.assertEqual((w['state'], w['note'], w['report']), ('working', '1 subagent is still running.', None))
        self.assertEqual(self.f.verbs('report'), [])
        self.f.busy = {'live': False}
        self.assertEqual(self.until(r['id'], 'done')['report'], self.f.report)

    def test_a_machine_that_does_not_say_is_still_working_for_a_while(self):
        now = [1_800_000_000.0]
        app = self.make(clock=lambda: now[0])
        self.f.busy = {'live': False}
        r = self.send()
        self.until(r['id'], 'working')
        self.f.row.update(status='idle', ctx=21000)
        app.fleet.poll()
        self.f.busy = fleet.MaybeDelivered('The link to Desk dropped before it answered.')
        w = app.get(f'/api/dispatch/{r["id"]}')
        self.assertEqual(w['state'], 'working')
        self.assertIn("Desk isn't answering", w['note'])
        now[0] += fleet.CHILD_WORK + 5  # it never is "working" for good
        self.assertEqual(app.get(f'/api/dispatch/{r["id"]}')['state'], 'done')

    def test_a_command_left_running_does_not_hold_the_report_for_ever(self):
        now = [1_800_000_000.0]
        app = self.make(clock=lambda: now[0])
        self.f.busy = {'live': True, 'subagents': [], 'commands': ['npm run dev'], 'replying': False, 'pending': [],
                       'summary': '1 command is still running.'}
        r = self.send()
        self.until(r['id'], 'working')
        self.f.row.update(status='idle', ctx=21000, mtime=now[0], last_ts=now[0], child_ts=now[0])
        app.fleet.poll()
        self.assertEqual(app.get(f'/api/dispatch/{r["id"]}')['state'], 'working')
        now[0] += fleet.CHILD_WORK + 5  # a dev server: nothing written for 15 minutes
        self.assertEqual(self.until(r['id'], 'done')['report'], self.f.report)

    def test_stopped_counts_as_done(self):
        app = self.make()
        r = self.send()
        self.until(r['id'], 'working')
        self.f.row.update(status='stopped', ctx=4000)
        app.fleet.poll()
        self.assertEqual(self.until(r['id'], 'done')['report'], self.f.report)

    def test_a_machine_that_cannot_say_what_runs_has_not_stopped_it(self):
        # Claude Code there could not be asked: its rows carry no kind or status. That is not "stopped".
        app = self.make()
        r = self.send()
        self.until(r['id'], 'working')
        self.f.extra = {'agents_ok': False}
        self.f.row.update(status=None, kind=None, ctx=4000)
        app.fleet.poll()
        self.assertIs({m['name']: m for m in app.sessions()['machines']}['desk']['agents_ok'], False)
        for _ in range(3):
            self.assertEqual(app.get(f'/api/dispatch/{r["id"]}')['state'], 'working')
        b = app.busy('desk', CHILD)
        self.assertTrue(b['live'] and b['unknown'], 'and nothing is cut off on the strength of its list')
        self.f.extra = {}
        self.f.row.update(status='idle', kind='background')
        app.fleet.poll()
        self.assertIs({m['name']: m for m in app.sessions()['machines']}['desk']['agents_ok'], True)
        self.assertEqual(self.until(r['id'], 'done')['report'], self.f.report)

    def missing(self):
        """A task whose chat left its machine's list, well past the time it takes to show up there."""
        self.now = [1_800_000_000.0]
        app = self.make(clock=lambda: self.now[0])
        self.f.busy = {'live': True, 'summary': 'Claude is still replying.'}
        r = self.send()
        self.until(r['id'], 'working')
        self.was, self.f.row = self.f.row, None
        self.now[0] += 3600
        app.fleet.poll()
        return app, r['id']

    def test_a_chat_missing_from_the_list_has_not_failed(self):
        app, did = self.missing()
        w = app.get(f'/api/dispatch/{did}')
        self.assertEqual((w['state'], w['note'], w.get('error')), ('working', 'Claude is still replying.', None))
        app.feat.dispatch.after_poll()
        self.assertEqual(app.feat.dispatch.d[did]['state'], 'working')
        self.f.busy = {'live': False, 'status': 'stopped'}  # and once it stopped, its report is there
        d = app.get(f'/api/dispatch/{did}')
        self.assertEqual((d['state'], d['report']), ('done', self.f.report))

    def test_a_missing_chat_that_waits_for_a_permission_is_not_done(self):
        app, did = self.missing()
        for busy, state, note in (({'live': False}, 'working', "It isn't in Desk's list"),  # an older helper: no status
                                  ({'live': False, 'status': 'waiting', 'state': 'blocked'}, 'asked', 'Waiting at a prompt on'),
                                  ({'live': False}, 'asked', 'Waiting at a prompt on'),
                                  ({'live': True, 'summary': 'Claude is still replying.'}, 'working', 'still replying')):
            self.f.busy = busy
            app.feat.dispatch.after_poll()
            w = app.get(f'/api/dispatch/{did}')
            self.assertEqual((w['state'], w['report']), (state, None))
            self.assertIn(note, w['note'])

    def test_it_fails_once_its_machine_says_there_is_no_such_chat(self):
        app, did = self.missing()
        with app.feat.dispatch.lock:
            app.feat.dispatch.d[did]['sid'] = 'dd' + CHILD[2:]
        w = app.get(f'/api/dispatch/{did}')
        self.assertEqual((w['state'], w['error']), ('failed', "The chat isn't on Desk anymore."))

    def test_a_chat_that_was_replaced_hands_over_its_report(self):
        app, did = self.missing()
        self.f.extra = {'replaced': [{'sid': CHILD, 'title': 'x', 'status': 'stopped', 'ctx': 9, 'mtime': 1.0}]}
        app.fleet.poll()
        self.assertEqual(app.get(f'/api/dispatch/{did}')['state'], 'done')

    def test_a_server_restart_while_the_machine_is_offline_fails_nothing(self):
        _, did = self.missing()
        self.f.down.add('desk')
        app = server.App(fleet.Fleet(MACH, self.f), state_dir=self.state, web_dir=self.state, sleep=lambda s: None, poll_every=0,
                         retry_waits=(0, 0), cfg_dir=Path(mkdtemp()), pusher=lambda *a: None, clock=lambda: self.now[0])
        app._refresh_soon = lambda *a, **k: None
        app.feat.dispatch._poll_soon = lambda name: None
        for polled in (False, True):  # before its first answer, and after it was found to be away
            if polled:
                app.fleet.poll()
            app.feat.dispatch.after_poll()
            w = app.get(f'/api/dispatch/{did}')
            self.assertEqual((w['state'], w.get('error')), ('working', None))
            self.assertIn("Desk isn't answering", w['note'])
        self.f.down.clear()
        self.f.row = dict(self.was, status='idle', ctx=21000)
        self.f.busy = {'live': False}
        app.fleet.poll()
        self.assertEqual(app.get(f'/api/dispatch/{did}')['report'], self.f.report)

    def test_auto_dispatch_says_where_and_why(self):
        app = self.make()
        self.f.answer = {'machine': 'desk', 'folder': 'switchboard', 'why': 'Has Xcode 26'}
        r = self.send(machine='auto', folder='')
        self.assertEqual((r['machine'], r['why']), ('desk', 'Has Xcode 26.'))
        (_, start), = self.started()
        self.assertEqual(start['folder'], 'switchboard')
        job = app.job('server', r['job'])
        self.assertEqual(job['picked'], 'Auto picked Desk. Has Xcode 26.')

    def test_a_launch_that_fails_is_failed(self):
        app = self.make()
        real = self.f.__call__

        def broken(target, req, timeout):
            if req['verb'] == 'job':
                return {'ok': True, 'state': 'error', 'error': 'folder does not exist'}
            return real(target, req, timeout)
        app.fleet.transport = broken
        r = self.send()
        f = self.until(r['id'], 'failed')
        self.assertEqual(f['error'], 'folder does not exist')

    def test_bad_requests(self):
        app = self.make()
        for kw, msg in [({'task': ''}, 'The task is empty.'), ({'machine': 'mars'}, 'unknown computer'),
                        ({'from': {'machine': 'x'}}, 'Choose a listed computer for from.machine.'), ({'mode': 'turbo'}, 'unknown mode'),
                        ({'from': {'machine': 'desk', 'sid': 'nope'}}, 'bad from.sid'), ({'task': 'x' * 20000}, 'too long')]:
            with self.assertRaises(server.HttpError) as e:
                self.send(**kw)
            self.assertIn(msg, str(e.exception))
        with self.assertRaises(server.HttpError) as e:
            app.get('/api/dispatch/d-000000000000')
        self.assertEqual(e.exception.code, 404)

    def test_long_tasks_get_a_name_that_fits(self):
        self.make()
        self.send(task='Refactor: the whole (very) long-winded module into smaller parts please, now!\nmore')
        (_, start), = self.started()
        self.assertLessEqual(len(start['name']), 64)
        self.assertEqual(start['name'], 'Refactor: the whole very long-winded module into (for Tower)')


class Report(unittest.TestCase):
    def test_the_last_words_not_the_tool_calls(self):
        tmp = tempfile.mkdtemp()
        sb = fresh_sb(tmp)
        tp = write_transcript(tmp, [user('2026-10-12T10:00:00Z', 'go'), assistant('2026-10-12T10:00:05Z', 'Working on it.'),
                                    assistant('2026-10-12T10:01:00Z', None, tools=[('Bash', {'command': 'ls'})]),
                                    assistant('2026-10-12T10:02:00Z', 'Done.\n\nChanged: a.py'),
                                    assistant('2026-10-12T10:02:30Z', 'side', side=True),
                                    assistant('2026-10-12T10:03:00Z', None, tools=[('Read', {'file_path': 'x'})])])
        text, at = sb.last_reply(tp)
        self.assertEqual(text, 'Done.\n\nChanged: a.py')
        self.assertIsNotNone(at)

    def test_it_says_when_the_turn_never_finished(self):
        tmp = tempfile.mkdtemp()
        sb = fresh_sb(tmp)
        for last, is_open in ((assistant('2026-10-12T10:01:00Z', 'Done. Merge it?'), False),
                              (assistant('2026-10-12T10:01:00Z', None, tools=[('Bash', {'command': 'ls'})]), True)):
            last['message']['stop_reason'] = 'tool_use' if is_open else 'end_turn'
            tp = write_transcript(tmp, [user('2026-10-12T10:00:00Z', 'go'), last])
            sb.find_session = lambda sid: (tp, None)
            self.assertIs(sb.rpc_report({'sid': CHILD})['open'], is_open)
        typed = [user('2026-10-12T10:02:00Z', '<bash-input>ls</bash-input>'),
                 user('2026-10-12T10:02:01Z', '<bash-stdout>a.txt</bash-stdout><bash-stderr></bash-stderr>')]
        for stop, origin, is_open in (('end_turn', None, False), ('tool_use', None, True), ('end_turn', 'human', True)):  # (#938)
            last['message']['stop_reason'] = stop
            typed[1].update({'turnOrigin': origin} if origin else {})  # Claude answers this one by itself
            for n in (1, 2):
                tp = write_transcript(tmp, [user('2026-10-12T10:00:00Z', 'go'), last] + typed[:n])
                if not origin:
                    self.assertIsNone(sb._turn_open(Path(tp).read_bytes().splitlines(), None, board=True))
                self.assertIs(sb.rpc_report({'sid': CHILD})['open'], is_open if n == 2 else stop == 'tool_use', (stop, origin, n))
        tp = write_transcript(tmp, [user('2026-10-12T10:00:00Z', 'go'), assistant('2026-10-12T10:01:00Z', 'x' * 30_000 + ' Merge it?')])
        self.assertTrue(sb.rpc_report({'sid': CHILD})['end'].endswith('Merge it?'), 'the end of a long report is kept')


class Mcp(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.sb = fresh_sb(self.tmp)

    def rpc(self, method, params=None, mid=1, tool=None):
        return self.sb.mcp_handle({'jsonrpc': '2.0', 'id': mid, 'method': method, 'params': params or {}}, tool=tool)

    def test_handshake_and_tools(self):
        r = self.rpc('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 't', 'version': '1'}})
        self.assertEqual(r['result']['protocolVersion'], '2025-06-18')
        self.assertEqual(r['result']['serverInfo']['name'], 'switchboard')
        self.assertIn('tools', r['result']['capabilities'])
        self.assertIsNone(self.sb.mcp_handle({'jsonrpc': '2.0', 'method': 'notifications/initialized'}))
        names = [t['name'] for t in self.rpc('tools/list')['result']['tools']]
        self.assertEqual(names, ['machines', 'run_on', 'start_chat', 'tell_chat', 'tell_parent', 'check', 'tasks', 'stop_task', 'user_todo', 'run_cmd', 'continue_on', 'computer_use', 'publish_tool', 'library', 'usage'])
        self.assertEqual(self.rpc('ping')['result'], {})
        self.assertEqual(self.rpc('nope')['error']['code'], -32601)
        self.assertEqual(self.rpc('tools/call', {'name': 'rm_rf'})['error']['code'], -32602)
        self.assertEqual(self.sb.mcp_handle({'id': 3})['error']['code'], -32600)

    def test_errors_come_back_as_tool_results(self):
        def tool(name, args):
            raise self.sb.RpcError('Switchboard is not reachable from here (URLError).')
        r = self.rpc('tools/call', {'name': 'machines', 'arguments': {}}, tool=tool)['result']
        self.assertTrue(r['isError'])
        self.assertEqual(r['structuredContent'], {'error': 'Switchboard is not reachable from here (URLError).'})
        self.assertIn('not reachable', r['content'][0]['text'])

    def test_machines(self):
        snap = {'machines': [{'name': 'desk', 'label': 'Desk', 'online': True, 'can': 'iOS',
                              'sessions': [{'status': 'busy', 'stalled': False}, {'status': 'busy', 'stalled': True}, {'status': 'idle'}]},
                             {'name': 'tower', 'label': 'Tower', 'online': False, 'can': None, 'sessions': []}]}
        out, bad = self.sb.mcp_tool('machines', {}, call=lambda m, p, b=None: snap, me='tower')
        self.assertFalse(bad)
        self.assertEqual(out['machines'], [
            {'name': 'desk', 'label': 'Desk', 'online': True, 'can': 'iOS', 'running_chats': 1, 'this_machine': False},
            {'name': 'tower', 'label': 'Tower', 'online': False, 'can': '', 'running_chats': 0, 'this_machine': True}])

    def test_run_on_defaults_to_auto(self):
        schema = next(t['inputSchema'] for t in self.rpc('tools/list')['result']['tools'] if t['name'] == 'run_on')
        self.assertEqual(schema['required'], ['task'])
        posted = []
        def call(method, path, body):
            posted.append(body)
            return {'ok': True, 'id': 'd-0123456789ab', 'machine': 'desk', 'job': 's-1'}
        _, bad = self.sb.mcp_tool('run_on', {'task': 'Build it'}, call=call, me='desk', sid=FROM)
        self.assertFalse(bad)
        self.assertEqual(posted[0]['machine'], 'auto')

    def test_run_on_and_check(self):
        sent, states = [], iter(['starting', 'working', 'working', 'done'])

        def call(method, path, body=None):
            sent.append((method, path, body))
            if path == '/api/dispatch':
                return {'ok': True, 'id': 'd-0123456789ab', 'machine': 'laptop', 'job': 's-1', 'why': 'Has Xcode 26.'}
            st = next(states)
            return {'ok': True, 'state': st, 'machine': 'laptop', 'label': 'Laptop', 'elapsed': 30,
                    'report': 'R' if st == 'done' else None, 'url': 'https://claude.ai/code/x'}
        out, bad = self.sb.mcp_tool('run_on', {'machine': 'auto', 'task': 'Build it', 'folder': 'sb'}, call=call, me='desk', sid=FROM)
        self.assertEqual((out['id'], out['machine'], out['why'], bad), ('d-0123456789ab', 'laptop', 'Has Xcode 26.', False))
        self.assertRegex(sent[0][2].pop('id'), r'^d-[0-9a-f]{12}$')
        self.assertEqual(sent[0], ('POST', '/api/dispatch', {'from': {'machine': 'desk', 'sid': FROM}, 'machine': 'auto',
                                                             'task': 'Build it', 'folder': 'sb', 'mode': 'normal',
                                                         'account': 'default'}))
        clock, slept = [0.0], []
        out, bad = self.sb.mcp_tool('check', {'id': 'd-0123456789ab', 'wait_s': 999}, call=call,
                                    sleep=lambda s: (slept.append(s), clock.__setitem__(0, clock[0] + s)), clock=lambda: clock[0])
        self.assertEqual((out['state'], out['report'], bad), ('done', 'R', False))
        self.assertEqual(slept, [5, 5, 5])
        out, bad = self.sb.mcp_tool('check', {'id': 'bad'}, call=call)
        self.assertTrue(bad)

    def test_computer_use_relaunches_this_chat_with_it_on_and_carries_on(self):
        sent = []

        def call(method, path, body=None):
            sent.append((method, path, body))
            return {'ok': True, 'job': 's-1'}
        out, bad = self.sb.mcp_tool('computer_use', {'next': 'Install SlimeVR\nthen pair'}, call=call, me='tower', sid=FROM)
        self.assertFalse(bad)
        method, path, body = sent[0]
        self.assertEqual((method, path, body), ('POST', '/api/action', {
            'verb': 'relaunch', 'machine': 'tower', 'sid': FROM, 'when': 'idle', 'flags': {'computer': ['on']}}))
        self.assertIn('end your turn', out['note'].lower())
        # the message waits here, for the relaunch this machine runs (a 0.8.16 server knows nothing of it)
        now = self.sb.time.time()
        msg = self.sb.carry_take(FROM, now + 1)
        self.assertIn('Install SlimeVR then pair', msg, 'one line, so it is safe on any command line')
        self.assertIn('computer use', msg.lower())
        self.assertIsNone(self.sb.carry_take(FROM, now + 1), 'used once')
        self.sb.mcp_tool('computer_use', {}, call=call, me='tower', sid=FROM)
        self.assertIsNone(self.sb.carry_take(FROM, now + self.sb.CARRY_TTL + 60), 'a stale one is dropped')
        self.sb.mcp_tool('computer_use', {}, call=call, me='tower', sid=FROM)
        self.assertIn('carry on', self.sb.carry_take(FROM, self.sb.time.time()).lower(), 'without a next step it still picks up')

    def test_computer_use_says_why_when_it_cannot(self):
        def call(method, path, body=None):
            raise self.sb.RpcError('Computer use is not available on Linux box.')
        out, bad = self.sb.mcp_tool('computer_use', {}, call=call, me='tower', sid=FROM)
        self.assertTrue(bad)
        self.assertIn('not available', out['error'])
        self.assertIsNone(self.sb.carry_take(FROM, self.sb.time.time()), 'nothing left behind for a later relaunch')
        self.sb.my_session = lambda *a, **k: None
        out, bad = self.sb.mcp_tool('computer_use', {}, call=call, me='tower')
        self.assertTrue(bad)

    def test_check_returns_a_question_at_once_and_only_the_first_time(self):
        clock, sent = [0.0], []
        states = iter([('asked', False), ('asked', True), ('asked', True), ('working', None), ('stopped', None)])

        def call(method, path, body=None):
            sent.append((method, path))
            if method == 'POST':
                return {'ok': True}
            st, read = next(states)
            return {'ok': True, 'state': st, 'question': 'Which one?' if st == 'asked' else None, 'question_read': read}
        go = lambda **kw: self.sb.mcp_tool('check', dict({'id': 'd-0123456789ab', 'wait_s': 60}, **kw), call=call,
                                           sleep=lambda s: clock.__setitem__(0, clock[0] + s), clock=lambda: clock[0])
        self.assertEqual(go(), ({'state': 'asked', 'question': 'Which one?'}, False))
        self.assertEqual(clock[0], 0)
        out, bad = go(pass_on=True)  # known already: it waits for something new
        self.assertEqual((out, bad, clock[0]), ({'state': 'stopped'}, False, 15))
        self.assertEqual([x for x in sent if x[0] == 'POST'], [('POST', '/api/dispatch/d-0123456789ab/pass_on')])

    def test_run_on_says_how_to_check_when_no_answer_came(self):
        sent = []

        def call(method, path, body=None):
            sent.append(body)
            e = self.sb.RpcError("Switchboard didn't answer in time.")
            e.maybe_delivered = True
            raise e
        out, bad = self.sb.mcp_tool('run_on', {'machine': 'auto', 'task': 'Build it'}, call=call, me='desk', sid=FROM)
        self.assertTrue(bad)
        self.assertIn('may have started', out['error'])
        self.assertIn(f'check("{sent[0]["id"]}"', out['error'])
        out, bad = self.sb.mcp_tool('computer_use', {}, call=call, me='tower', sid=FROM)
        self.assertTrue(bad)
        self.assertTrue(self.sb.carry_take(FROM, self.sb.time.time()), 'the restart may still come, and picks its message up')

    def test_check_gives_up_at_the_wait(self):
        clock = [0.0]

        def call(method, path, body=None):
            return {'ok': True, 'state': 'working', 'machine': 'desk', 'elapsed': 10}
        out, bad = self.sb.mcp_tool('check', {'id': 'd-0123456789ab', 'wait_s': 12}, call=call,
                                    sleep=lambda s: clock.__setitem__(0, clock[0] + s), clock=lambda: clock[0])
        self.assertEqual((out['state'], bad), ('working', False))
        self.assertEqual(clock[0], 12)
        clock[0] = 0
        self.sb.mcp_tool('check', {'id': 'd-0123456789ab', 'wait_s': 10_000}, call=call,
                         sleep=lambda s: clock.__setitem__(0, clock[0] + s), clock=lambda: clock[0])
        self.assertEqual(clock[0], 240)  # never more than 240 s

    def test_continue_on_moves_this_chat_into_the_same_repo(self):
        sent = []

        def call(method, path, body=None):
            sent.append((method, path, body))
            if path == '/api/caps':
                return {'laptop': {'repos': ['work/Switchboard', 'other']}}
            return {'ok': True, 'job': 's-0123456789ab', 'machine': 'server'}
        out, bad = self.sb.mcp_tool('continue_on', {'machine': 'laptop'}, call=call, me='desk', sid=FROM, cwd='/Users/you/x/switchboard')
        self.assertFalse(bad)
        self.assertEqual(sent[-1], ('POST', '/api/continue', {'machine': 'desk', 'sid': FROM, 'to': 'laptop', 'folder': 'work/Switchboard',
                                                      'account': 'default'}))
        self.assertEqual(out['job'], 's-0123456789ab')
        out, bad = self.sb.mcp_tool('continue_on', {'machine': 'desk'}, call=call, me='desk', sid=FROM)
        self.assertTrue(bad)
        self.sb.my_session = lambda: None
        out, bad = self.sb.mcp_tool('continue_on', {'machine': 'laptop'}, call=call, me='desk')
        self.assertIn('Could not tell which chat', out['error'])

    def test_continue_on_busy_does_not_tell_agent_to_stop(self):
        def call(*args):
            return {'ok': False, 'need': 'busy', 'error': 'Still working'}
        result, bad = self.sb.mcp_tool('continue_on', {'machine': 'laptop', 'mode': 'whole'},
                                       call=call, me='desk', sid=FROM)
        self.assertTrue(bad)
        self.assertEqual(result, {'error': 'Still working'})

    def test_continue_on_accepts_mode_summary_or_whole(self):
        sent = []

        def call(method, path, body=None):
            sent.append((method, path, body))
            if path == '/api/caps':
                return {}
            return {'ok': True, 'job': 's-0123456789ab', 'machine': 'server'}
        out, bad = self.sb.mcp_tool('continue_on', {'machine': 'laptop', 'mode': 'whole'}, call=call, me='desk', sid=FROM)
        self.assertFalse(bad)
        self.assertEqual(sent[-1][2]['mode'], 'whole')
        self.assertEqual(out['mode'], 'whole')
        self.assertIn('whole chat', out['note'])
        out_bad, is_err = self.sb.mcp_tool('continue_on', {'machine': 'laptop', 'mode': 'partial'}, call=call, me='desk', sid=FROM)
        self.assertTrue(is_err)
        self.assertIn('summary', out_bad['error'])

    def test_which_chat_this_is(self):
        sb = self.sb
        self.assertEqual(sb.my_session({'CLAUDE_SESSION_ID': FROM}), FROM)
        me = os.getpid()
        table = {me: (4242, 'python3'), 4242: (1, 'claude'), 1: (0, 'launchd')}
        self.assertIsNone(sb.my_session({}, table))
        sb.seen_put(4242, FROM, '/t.jsonl', 100.0)
        self.assertEqual(sb.my_session({}, table), FROM)
        sb.seen_put(4242, CHILD, '/u.jsonl', 101.0)  # /clear or a resume in the same terminal
        self.assertEqual(sb.my_session({}, table), CHILD)

    def test_the_hook_remembers_the_chat(self):
        sb = self.sb
        sb.handle_hook({'hook_event_name': 'SessionStart', 'session_id': FROM, 'transcript_path': '/t.jsonl', 'source': 'resume'},
                       100.0, 777, spawn=lambda *a: None, notify=lambda e: None)
        self.assertEqual(json.loads((sb.paths()['state'] / 'seen' / '777.json').read_text())['sid'], FROM)

    def test_stdio_serves_lines_and_answers_pings_during_a_long_call(self):
        gate = threading.Event()

        def handle(msg):
            if msg.get('method') == 'tools/call':
                gate.wait(5)
            return self.sb.mcp_handle(msg, tool=lambda n, a: ({'ok': 1}, False))

        class Feed(io.StringIO):
            pass
        lines = [json.dumps({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call', 'params': {'name': 'machines'}}),
                 'not json', json.dumps({'jsonrpc': '2.0', 'id': 2, 'method': 'ping'}), '']
        out = io.StringIO()
        t = threading.Thread(target=self.sb.mcp_serve, args=(iter([l + '\n' for l in lines]), out, handle))
        t.start()
        for _ in range(200):
            if '"id": 2' in out.getvalue():
                break
            time.sleep(0.01)
        got = [json.loads(l) for l in out.getvalue().splitlines()]
        self.assertEqual([g.get('id') for g in got], [None, 2])  # the parse error and the ping, while the call waits
        gate.set()
        t.join(5)
        got = [json.loads(l) for l in out.getvalue().splitlines()]
        self.assertEqual(got[-1]['id'], 1)
        self.assertEqual(got[-1]['result']['structuredContent'], {'ok': 1})

    def test_real_process_over_pipes(self):
        env = dict(os.environ, SB_HOME=str(Path(self.tmp) / 'h'), PYTHONDONTWRITEBYTECODE='1')
        msgs = [{'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {'protocolVersion': '2025-06-18', 'capabilities': {},
                                                                                'clientInfo': {'name': 'test', 'version': '0'}}},
                {'jsonrpc': '2.0', 'method': 'notifications/initialized'},
                {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/list'},
                {'jsonrpc': '2.0', 'id': 3, 'method': 'tools/call', 'params': {'name': 'check', 'arguments': {'id': 'nope'}}}]
        p = subprocess.run([sys.executable, str(ROOT / 'agent' / 'sb.py'), 'mcp'], input=''.join(json.dumps(m) + '\n' for m in msgs),
                           capture_output=True, text=True, timeout=20, env=env)
        got = {r['id']: r for r in map(json.loads, p.stdout.splitlines())}
        self.assertEqual(sorted(got), [1, 2, 3])
        self.assertEqual(got[1]['result']['protocolVersion'], '2025-06-18')
        self.assertEqual(len(got[2]['result']['tools']), 15)
        self.assertTrue(got[3]['result']['isError'])
        self.assertEqual(p.stderr, '')


class SlowServer(unittest.TestCase):
    """run_on when the server takes its time: one request starts one chat (#301)."""
    make, until = DispatchServer.make, DispatchServer.until

    def serve(self, takes):
        app, self.sb = self.make(), fresh_sb(tempfile.mkdtemp())
        start = app.feat.dispatch.start

        def slow(body):
            time.sleep(takes)
            return start(body)
        app.feat.dispatch.start = slow
        urls = []
        for _ in range(2):  # the same server at two addresses
            srv = server.make_server('127.0.0.1', 0, app)
            threading.Thread(target=srv.serve_forever, daemon=True).start()
            self.addCleanup(srv.server_close)
            self.addCleanup(srv.shutdown)
            urls.append(f'http://127.0.0.1:{srv.server_port}')
        return urls
    BODY = {'from': {'machine': 'tower', 'sid': FROM}, 'machine': 'desk', 'task': 'Build it.', 'id': 'd-0123456789ab'}

    def launched(self):
        for _ in range(300):
            if self.f.row:
                break
            time.sleep(0.01)
        return len(self.f.verbs('start'))

    def test_a_slow_first_address(self):
        urls = self.serve(3)
        r = self.sb.hub('POST', '/api/dispatch', self.BODY, timeout=2.5, servers=urls)
        self.assertEqual((r['id'], r['machine']), ('d-0123456789ab', 'desk'))
        self.assertEqual(self.launched(), 1)
        self.assertEqual(len(self.app.feat.dispatch.d), 1)

    def test_no_answer_at_all_is_not_called_unreachable(self):
        urls = self.serve(1.5)
        with self.assertRaises(self.sb.RpcError) as e:
            self.sb.hub('POST', '/api/dispatch', self.BODY, timeout=0.3, servers=urls)
        self.assertTrue(e.exception.maybe_delivered)
        self.assertNotIn('not reachable', str(e.exception))
        self.assertEqual(self.launched(), 1)
        self.assertEqual(self.until('d-0123456789ab', 'working')['sid'], CHILD, 'check() finds it by the id run_on made')

    def raw(self, answer):
        """An address that reads a whole request, then answers with these bytes. None: it says nothing until the test ends."""
        srv, over = socket.create_server(('127.0.0.1', 0)), threading.Event()
        self.addCleanup(srv.close)
        self.addCleanup(over.set)

        def one(c):
            with c:
                got = b''
                while b'\r\n\r\n' not in got or not got.endswith(b'}'):
                    d = c.recv(65536)
                    if not d:
                        return  # only a look at whether anything is there
                    got += d
                if answer is None:
                    over.wait(20)
                else:
                    c.sendall(answer)

        def run():
            while True:
                try:
                    c = srv.accept()[0]
                except OSError:
                    return
                threading.Thread(target=one, args=(c,), daemon=True).start()
        threading.Thread(target=run, daemon=True).start()
        return f'http://127.0.0.1:{srv.getsockname()[1]}'

    @staticmethod
    def http(code, body=b''):
        return b'HTTP/1.1 %d X\r\nContent-Length: %d\r\nConnection: close\r\n\r\n%s' % (code, len(body), body)

    def test_once_an_address_took_it_no_later_answer_says_it_was_not_delivered(self):
        sb = fresh_sb(tempfile.mkdtemp())
        silent, down = self.raw(None), 'http://127.0.0.1:1'
        no = self.raw(self.http(400, b'{"ok": false, "error": "unknown computer"}'))
        for why, servers, maybe in (
                ('silent, then a proxy with nothing behind it', (silent, self.raw(self.http(502))), True),
                ('silent, then a refusal', (silent, no), True),
                ('silent, then down', (silent, down), True),
                ('down, then silent', (down, silent), True),
                ('hung up on after it was read', (self.raw(b''),), True),
                ('an answer that is not from Switchboard', (self.raw(self.http(200, b'<html>')),), True),
                ('a proxy that gave up waiting', (self.raw(self.http(504)),), True),
                ('an error on the server halfway', (self.raw(self.http(500, b'{"ok": false, "error": "server error"}')),), True),
                ('a refusal', (no, silent), False),
                ('down, then a refusal', (down, no), False)):
            with self.subTest(why):
                with self.assertRaises(sb.RpcError) as e:
                    sb.hub('POST', '/api/dispatch', self.BODY, timeout=0.3, servers=servers)
                self.assertEqual(e.exception.maybe_delivered, maybe, str(e.exception))
                self.assertEqual('may have gone through' in str(e.exception), maybe, str(e.exception))
        with self.assertRaises(sb.RpcError) as e:  # reading changes nothing, so there is nothing to warn about
            sb.hub('GET', '/api/sessions', body={}, timeout=0.3, servers=(silent, self.raw(self.http(502))))
        self.assertFalse(e.exception.maybe_delivered)

    def test_a_task_still_being_sent_is_not_an_unknown_one(self):
        app = self.make()
        go, submit = threading.Event(), app._submit
        app._submit = lambda *a: go.wait(10) and submit(*a)
        t = threading.Thread(target=app.post, args=('/api/dispatch', self.BODY))
        t.start()
        try:
            for _ in range(300):
                if app.feat.dispatch.arriving:
                    break
                time.sleep(0.01)
            r = app.get('/api/dispatch/d-0123456789ab')  # "no such task" would have it sent again
            self.assertEqual((r['state'], r['id']), ('starting', 'd-0123456789ab'))
        finally:
            go.set()
            t.join(10)
        self.assertEqual(self.until('d-0123456789ab', 'working')['sid'], CHILD)
        self.assertFalse(app.feat.dispatch.arriving)

    def test_one_task_id_starts_once_whatever_asks_at_the_same_moment(self):
        app = self.make()
        go, submit, out = threading.Event(), app._submit, []
        app._submit = lambda *a: go.wait(10) and submit(*a)
        ask = lambda rid: out.append(app.once(rid * 32, lambda: app.post('/api/dispatch', self.BODY)))
        ts = [threading.Thread(target=ask, args=(c,)) for c in 'abc']
        for t in ts:
            t.start()
        until(lambda: 'd-0123456789ab' in app.feat.dispatch.d, 'it is saved')
        app.feat.dispatch.after_poll()  # saved, and with no job yet: that is not a lost launch
        self.assertEqual(app.get('/api/dispatch/d-0123456789ab')['state'], 'starting')
        go.set()
        for t in ts:
            t.join(10)
        self.assertEqual([o['id'] for o in out], ['d-0123456789ab'] * 3)
        self.assertEqual(len({o['job'] for o in out}), 1)
        self.assertEqual(self.until('d-0123456789ab', 'working')['sid'], CHILD)
        self.assertEqual(self.launched(), 1)

    def test_a_launch_that_was_refused_leaves_no_task(self):
        app = self.make()
        submit = app._submit

        def no(*a):
            raise server.HttpError(400, 'no')
        app._submit = no
        with self.assertRaises(server.HttpError):
            app.post('/api/dispatch', self.BODY)
        with self.assertRaises(server.HttpError) as e:
            app.get('/api/dispatch/d-0123456789ab')
        self.assertEqual(e.exception.code, 404)
        app._submit = submit
        app.post('/api/dispatch', self.BODY)
        self.assertEqual(self.launched(), 1)

    def test_an_address_that_is_down_got_nothing(self):
        sb = fresh_sb(tempfile.mkdtemp())
        with self.assertRaises(sb.RpcError) as e:
            sb.hub('POST', '/api/dispatch', {}, servers=('http://127.0.0.1:1',))
        self.assertIn('not reachable', str(e.exception))
        self.assertFalse(e.exception.maybe_delivered)

    def test_it_waits_as_long_as_auto_may_take(self):
        self.assertGreater(fresh_sb(tempfile.mkdtemp()).START_WAIT, features.CAPS_FRESH_S + features.ASK_TIMEOUT + 10)

    def test_a_repeat_gets_the_first_answer(self):
        app, ran = self.make(), []

        def go(v):
            ran.append(v)
            if v == 'bad':
                raise server.HttpError(400, 'no')
            return {'n': len(ran)}
        self.assertEqual([app.once('a' * 32, lambda: go('x')) for _ in range(2)], [{'n': 1}] * 2)
        self.assertEqual(app.once('b' * 32, lambda: go('x')), {'n': 2})
        self.assertEqual([app.once(None, lambda: go('x')) for _ in range(2)], [{'n': 3}, {'n': 4}])
        for _ in range(2):
            with self.assertRaises(server.HttpError):
                app.once('c' * 32, lambda: go('bad'))
        self.assertEqual(ran.count('bad'), 1)

    def test_a_task_id_that_was_used_starts_nothing(self):
        self.make()  # also after a restart, when the server remembers no requests
        a, b = self.app.post('/api/dispatch', self.BODY), self.app.post('/api/dispatch', self.BODY)
        self.assertEqual({k: a[k] for k in ('id', 'job', 'machine')}, {k: b[k] for k in ('id', 'job', 'machine')})
        self.assertEqual(self.launched(), 1)


class Hub(unittest.TestCase):
    def test_lan_then_tailscale_and_errors_in_plain_words(self):
        sb = fresh_sb(tempfile.mkdtemp())
        seen = []

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_GET(self):
                seen.append((self.path, self.headers.get('X-Switchboard')))
                if self.path == '/api/dispatch/d-000000000000':
                    body, code = b'{"ok": false, "error": "No task with that id."}', 404
                else:
                    body, code = b'{"ok": true, "machines": []}', 200
                self.send_response(code)
                self.send_header('Content-Type', 'application/json')
                self.end_headers()
                self.wfile.write(body)
        srv = ThreadingHTTPServer(('127.0.0.1', 0), H)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        try:
            up = f'http://127.0.0.1:{srv.server_port}'
            self.assertEqual(sb.hub('GET', '/api/sessions', servers=('http://127.0.0.1:1', up)), {'ok': True, 'machines': []})
            self.assertEqual(seen, [('/api/sessions', '1')])
            with self.assertRaises(sb.RpcError) as e:
                sb.hub('GET', '/api/dispatch/d-000000000000', servers=(up,))
            self.assertEqual(str(e.exception), 'No task with that id.')
            with self.assertRaises(sb.RpcError) as e:
                sb.hub('GET', '/x', servers=('http://127.0.0.1:1',), timeout=1)
            self.assertIn('not reachable', str(e.exception))
        finally:
            srv.shutdown()
            srv.server_close()


class InstallMcp(unittest.TestCase):
    def test_merge_is_idempotent_backed_up_and_reversible(self):
        sb = fresh_sb(tempfile.mkdtemp())
        home = Path(tempfile.mkdtemp())
        cj = home / '.claude.json'
        cj.write_text(json.dumps({'numStartups': 9, 'mcpServers': {'other': {'type': 'stdio', 'command': 'x'}}, 'projects': {'/p': {}}}))
        self.assertTrue(sb.install_mcp(home, 'C:\\Users\\you\\.claude\\switchboard\\sb.py', 'python'))
        d = json.loads(cj.read_text())
        self.assertEqual(d['mcpServers']['switchboard'], {'type': 'stdio', 'command': 'python',
                                                          'args': ['-c', sb.LEAN_BOOT, 'C:/Users/you/.claude/switchboard/sb.py', 'mcp'], 'env': {}})
        self.assertEqual((d['numStartups'], d['projects'], d['mcpServers']['other']), (9, {'/p': {}}, {'type': 'stdio', 'command': 'x'}))
        backups = list(home.glob('.claude.json.bak-sb-*'))
        self.assertEqual(len(backups), 1)
        self.assertNotIn('switchboard', json.loads(backups[0].read_text())['mcpServers'])
        self.assertFalse(sb.install_mcp(home, 'C:\\Users\\you\\.claude\\switchboard\\sb.py', 'python'))  # nothing to change
        self.assertEqual(len(list(home.glob('.claude.json.bak-sb-*'))), 1)
        self.assertTrue(sb.uninstall_mcp(home))
        d = json.loads(cj.read_text())
        self.assertEqual(d['mcpServers'], {'other': {'type': 'stdio', 'command': 'x'}})
        self.assertFalse(sb.uninstall_mcp(home))

    def test_an_entry_from_before_is_updated_alone(self):
        sb = fresh_sb(tempfile.mkdtemp())
        home = Path(tempfile.mkdtemp())
        other = {'type': 'stdio', 'command': 'x', 'args': ['y'], 'env': {'K': 'v'}}
        old = {'type': 'stdio', 'command': 'python3', 'args': ['/Users/you/.claude/switchboard/sb.py', 'mcp'], 'env': {}}
        was = {'numStartups': 9, 'mcpServers': {'a': other, 'switchboard': old, 'z': other}, 'projects': {'/p': {'mcpServers': {'q': other}}}}
        (home / '.claude.json').write_text(json.dumps(was))
        self.assertTrue(sb.install_mcp(home, '/Users/you/.claude/switchboard/sb.py', 'python3'))
        d = json.loads((home / '.claude.json').read_text())
        self.assertEqual(d['mcpServers'].pop('switchboard')['args'], ['-c', sb.LEAN_BOOT, '/Users/you/.claude/switchboard/sb.py', 'mcp'])
        del was['mcpServers']['switchboard']
        self.assertEqual(d, was)
        shown = sb.mcp_server_info('switchboard', sb.mcp_entry('python3', '/Users/you/.claude/switchboard/sb.py'), 'user')
        self.assertEqual(shown['args'], ['/Users/you/.claude/switchboard/sb.py', 'mcp'], 'Settings shows it short')

    def test_the_entry_starts_the_server(self):
        tmp = Path(tempfile.mkdtemp())
        sb = fresh_sb(str(tmp))
        (tmp / 'a b').mkdir()
        shutil.copy(ROOT / 'agent' / 'sb.py', tmp / 'a b' / 'sb.py')
        e = sb.mcp_entry(sys.executable, str(tmp / 'a b' / 'sb.py'))
        for told in (False, True):  # including an old launch environment
            env = dict({k: v for k, v in os.environ.items() if k != 'SB_TODO_SAID'}, SB_HOME=str(tmp / 'home'), **({'SB_TODO_SAID': '1'} if told else {}))
            p = subprocess.run([e['command'], *e['args']], input=''.join(json.dumps({'jsonrpc': '2.0', 'id': n, 'method': m}) + '\n' for n, m in enumerate(('initialize', 'tools/list'))),
                               capture_output=True, text=True, env=env, timeout=60)
            first, tools = (json.loads(x)['result'] for x in p.stdout.splitlines())
            self.assertNotIn('user_todo', first['instructions'], p.stderr)
            self.assertIn('user_todo', [t['name'] for t in tools['tools']])

    def test_no_file_yet(self):
        sb = fresh_sb(tempfile.mkdtemp())
        home = Path(tempfile.mkdtemp())
        self.assertTrue(sb.install_mcp(home, '/Users/you/.claude/switchboard/sb.py', 'python3'))
        self.assertEqual(json.loads((home / '.claude.json').read_text())['mcpServers']['switchboard']['args'],
                         ['-c', sb.LEAN_BOOT, '/Users/you/.claude/switchboard/sb.py', 'mcp'])
        self.assertFalse(sb.uninstall_mcp(Path(tempfile.mkdtemp())))


if __name__ == '__main__':
    unittest.main()
