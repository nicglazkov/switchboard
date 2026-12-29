import json, sys, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, server  # noqa: E402
from tests.helpers import job_app, job_over, until  # noqa: E402
from tests.test_server import MACH, sess  # noqa: E402

SID = 'aa' * 4 + '-1111-2222-3333-444444444444'


class Machine:
    """A scripted machine: queues a job, then reports queued, running, done."""
    def __init__(self):
        self.calls, self.down, self.lock = [], 0, threading.Lock()
        self.progress = ['queued', 'running', 'done']
        self.result = {'url': 'https://claude.ai/code/session_NEW', 'name': 'tA (fresh)', 'sid': 'cc' * 4 + '-1111-2222-3333-444444444444'}

    def __call__(self, target, req, timeout):
        with self.lock:
            self.calls.append(req)
            if self.down > 0:
                self.down -= 1
                raise OSError('ssh: connect to host x port 22: No route to host')
        v = req['verb']
        if v == 'list':
            return {'ok': True, 'sessions': [sess(SID, title='Lights')], 'limits': None}
        if v in ('fresh', 'resume', 'handoff', 'start'):
            return {'ok': True, 'job': '0123456789ab'}
        if v == 'mkdir':
            return {'ok': True, 'folder': req['folder']}
        if v == 'handoff_text':
            return {'ok': True, 'text': 'NOTES'}
        if v == 'job':
            st = self.progress.pop(0) if len(self.progress) > 1 else self.progress[0]
            return dict({'ok': True, 'state': st}, **(self.result if st == 'done' else {'error': 'boom'} if st == 'error' else {}))
        return {'ok': True}


def unwatched_fresh(app, **extra):
    """Let the job run only after the client has closed."""
    closed, drive = threading.Event(), app._drive

    def after_close(jid):
        if closed.wait(30):
            drive(jid)
    try:
        with mock.patch.object(app, '_drive', after_close):
            result = app.post('/api/action', dict(machine='desk', verb='fresh', sid=SID, **extra), 'Mozilla/5.0 SwitchboardApp/1')
            with app.jobs_lock:
                app.jobs[result['job']]['watched'] = 0
            return result
    finally:
        closed.set()


class ServerJobTest(unittest.TestCase):
    def make(self, m=None, state=None):
        self.m = m or Machine()
        self.pushes = []
        self.state = state or Path(mkdtemp())
        app = job_app(fleet.Fleet(MACH, self.m), state_dir=self.state, web_dir=self.state, pusher=lambda *a: self.pushes.append(a[:3]),
                      sleep=lambda s: None, poll_every=0, retry_waits=(0, 0))
        app.set_prefs({'notify': {'jobs': True}})
        app._refresh_soon = lambda *a, **k: None
        app.fleet.poll()
        app.carry_on()
        return app

    def wait(self, app, jid, state=None):
        """The job, once the server is through with it, or with `state`, once it is in one of those (a job that a
        restart ends was never run, so nothing gets through with it)."""
        if not state:
            return job_over(app, jid) or self.fail(f'job stuck: {app.jobs[jid]}')
        for _ in range(1000):
            with app.jobs_lock:  # so what it became is saved too
                if app.jobs[jid]['state'] in state:
                    return app.jobs[jid]
            time.sleep(0.01)
        self.fail(f'job stuck: {app.jobs[jid]}')

    def test_a_second_resume_click_while_the_first_runs_gets_the_same_job(self):
        app = self.make()
        app._drive = lambda jid: None  # both clicks land while the first is still on its way
        a = app.post('/api/action', {'machine': 'desk', 'verb': 'resume', 'sid': SID}, 'SwitchboardDesktop/1')
        b = app.post('/api/action', {'machine': 'desk', 'verb': 'resume', 'sid': SID}, 'SwitchboardDesktop/1')
        self.assertEqual(a['job'], b['job'])
        app.jobs[a['job']]['state'] = 'done'
        c = app.post('/api/action', {'machine': 'desk', 'verb': 'resume', 'sid': SID}, 'SwitchboardDesktop/1')
        self.assertNotEqual(a['job'], c['job'])

    def test_start_fresh_answers_at_once_and_finishes_without_the_app(self):
        app = self.make()
        r = unwatched_fresh(app)
        self.assertTrue(r['job'].startswith('s-'))
        self.assertEqual(r['machine'], 'server')
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'done')
        until(lambda: self.pushes, 'the notification')
        self.assertEqual(len(self.pushes), 1)
        title, body, url = self.pushes[0]
        self.assertEqual(title, 'Fresh chat ready')
        self.assertIn('tA (fresh) on Desk', body)
        self.assertEqual(url, '/s/desk/' + 'cc' * 4 + '-1111-2222-3333-444444444444')
        self.assertEqual(json.loads((self.state / 'jobs.json').read_text())[r['job']]['state'], 'done')

    def test_no_push_while_the_app_is_watching(self):
        app = self.make()
        r = app.post('/api/action', {'machine': 'desk', 'verb': 'fresh', 'sid': SID})
        until(lambda: app.job('server', r['job'])['state'] in ('done', 'error'), 'the watched job')
        self.wait(app, r['job'])
        self.assertEqual(self.pushes, [])
        self.assertEqual(app.job('server', r['job'])['name'], 'tA (fresh)')

    def test_unreachable_machine_is_retried(self):
        m = Machine()
        m.down = 2
        app = self.make(m)
        m.down = 2  # after the first poll
        r = app.post('/api/action', {'machine': 'desk', 'verb': 'fresh', 'sid': SID, 'when': 'now'})
        self.assertEqual(self.wait(app, r['job'])['state'], 'done')
        self.assertEqual(sum(1 for c in m.calls if c['verb'] == 'fresh'), 3)  # two refused connections, then queued once

    def test_machine_down_for_good_fails_with_a_push(self):
        app = self.make()
        self.m.down = 99
        r = unwatched_fresh(app, when='now')
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'error')
        self.assertIn('not reachable', j['error'])
        self.assertEqual(self.pushes[0][0], "Start fresh didn't finish")
        self.assertEqual(self.pushes[0][2], f'/s/desk/{SID}')

    def test_launch_error_reported(self):
        app = self.make()
        self.m.progress = ['running', 'error']
        r = app.post('/api/action', {'machine': 'desk', 'verb': 'resume', 'sid': SID})
        j = self.wait(app, r['job'])
        self.assertEqual((j['state'], j['error']), ('error', 'boom'))

    def test_bad_model_offers_a_different_choice_before_launch(self):
        app = self.make()
        with self.assertRaisesRegex(server.HttpError, 'Choose another model'):
            app.post('/api/new', {'machine': 'desk', 'model': 'bad model', 'prompt': 'go'})
        self.assertFalse(any(c['verb'] == 'start' for c in self.m.calls))

    def test_new_session_carries_origin_and_mode(self):
        app = self.make()
        r = app.post('/api/new', {'machine': 'desk', 'folder': 'x', 'create': True, 'prompt': 'go', 'mode': 'ultracode'},
                     'Mozilla/5.0 (iPhone) SwitchboardApp/1')
        self.wait(app, r['job'])
        start = [c for c in self.m.calls if c['verb'] == 'start'][0]
        self.assertEqual((start['origin'], start['mode'], start['folder']), ('iPhone', 'ultracode', 'x'))
        self.assertEqual([c['verb'] for c in self.m.calls if c['verb'] in ('mkdir', 'start')], ['mkdir', 'start'])
        with self.assertRaises(server.HttpError):
            app.post('/api/new', {'machine': 'desk', 'folder': 'x', 'mode': 'turbo'})
        r = app.post('/api/new', {'machine': 'desk', 'folder': 'x'}, 'Mozilla/5.0 Safari')
        self.wait(app, r['job'])
        self.assertEqual([c for c in self.m.calls if c['verb'] == 'start'][-1]['origin'], 'web')
        r = app.post('/api/new', {'machine': 'desk', 'folder': 'x'}, 'SwitchboardDesktop/0.1.0')  # the native app
        self.wait(app, r['job'])
        self.assertEqual([c for c in self.m.calls if c['verb'] == 'start'][-1]['origin'], 'desktop')
        r = app.post('/api/new', {'machine': 'desk', 'folder': 'x'}, 'Mozilla/5.0 (Linux; Android 16) SwitchboardAndroid/1')
        self.wait(app, r['job'])
        self.assertEqual([c for c in self.m.calls if c['verb'] == 'start'][-1]['origin'], 'Android')

    def test_continue_names_the_source(self):
        app = self.make()
        r = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved'})
        self.wait(app, r['job'])
        start = [c for c in self.m.calls if c['verb'] == 'start'][0]
        self.assertEqual((start['from'], start['topic'], start['handoff_text']), ('Desk', 'Lights', 'NOTES'))
        self.assertEqual(app.jobs[r['job']]['machine'], 'tower')

    def test_restart_keeps_watching_a_handed_off_launch(self):
        st = Path(mkdtemp())
        now = time.time()
        (st / 'jobs.json').write_text(json.dumps({
            's-aaaaaaaaaaaa': {'kind': 'fresh', 'machine': 'desk', 'plan': {'req': {'verb': 'fresh', 'sid': SID}}, 'title': 'Lights',
                               'state': 'running', 'step': 'running', 'created': now - 30, 'watched': 0, 'inner': '0123456789ab'},
            's-bbbbbbbbbbbb': {'kind': 'start', 'machine': 'desk', 'plan': {'req': {'verb': 'start'}}, 'title': 'New session',
                               'state': 'queued', 'step': 'sent', 'created': now - 30, 'watched': 0}}))
        app = self.make(state=st)
        self.assertEqual(self.wait(app, 's-aaaaaaaaaaaa')['state'], 'done')
        self.assertEqual(app.jobs['s-bbbbbbbbbbbb']['state'], 'error')
        self.assertIn('restarted', app.jobs['s-bbbbbbbbbbbb']['error'])

    def test_a_job_is_asked_about_every_second_at_first_then_less_often(self):
        m = Machine()
        m.progress = ['running'] * 30 + ['done']
        now, slept = [1000.0], []

        def sleep(s):
            slept.append(s)
            now[0] += s
        app = server.App(fleet.Fleet(MACH, m), state_dir=Path(mkdtemp()), web_dir=Path(mkdtemp()), clock=lambda: now[0],
                         sleep=sleep, poll_every=3, retry_waits=(0, 0))
        app.jobs['s-0123456789ab'] = {'kind': 'resume', 'machine': 'desk', 'state': 'queued', 'created': now[0]}
        self.assertEqual(app._watch('s-0123456789ab', 'desk', '0123456789ab')['state'], 'done')
        self.assertEqual(slept[:server.QUICK_FOR], [1] * server.QUICK_FOR, 'a resume that is up in a few seconds opens then')
        self.assertTrue(slept[server.QUICK_FOR:] and set(slept[server.QUICK_FOR:]) == {3}, 'a long job is not asked every second')


OLD = 'bb' * 4 + '-1111-2222-3333-444444444444'


class CompactMachine(Machine):
    """Two chats of one thread on one machine, with the compact verbs."""
    def __call__(self, target, req, timeout):
        v = req['verb']
        if v == 'list':
            with self.lock:
                self.calls.append(req)
            return {'ok': True, 'features': ['compact'], 'limits': None,
                    'sessions': [sess(OLD, title='Lights', mtime=time.time() - 9000), sess(SID, title='Lights (fresh)', mtime=time.time() - 100)]}
        if v == 'thread_pieces':
            with self.lock:
                self.calls.append(req)
            return {'ok': True, 'pieces': [{'sid': x, 'kind': 'handoff' if x == OLD else 'condensed', 'tokens': 10_000,
                                            **({} if req.get('measure') else {'text': 'T' + x[:2], 'title': 't'})} for x in req['sids']]}
        if v == 'thread_cost':
            with self.lock:
                self.calls.append(req)
            return {'ok': True, 'tokens': req['tokens'], 'summary': 1, 'first': 2, 'total': 3, 'each': 4, 'text': 'About 3 up front.'}
        if v == 'compact':
            with self.lock:
                self.calls.append(req)
            return {'ok': True, 'job': '0123456789ab'}
        return super().__call__(target, req, timeout)


class CompactTest(unittest.TestCase):
    make, wait = ServerJobTest.make, ServerJobTest.wait

    def thread(self):
        app = self.make(CompactMachine())
        app.feat.threads.observe(app.sessions()['machines'])
        app.feat.threads.record(f'desk/{SID}', f'desk/{OLD}', 'fresh')
        return app

    def test_cost_first_and_nothing_written(self):
        app = self.thread()
        r = app.post('/api/compact', {'machine': 'desk', 'sid': OLD})
        self.assertEqual((r['chats'], r['found'], r['notes'], r['sid']), (2, 2, 1, SID))
        self.assertEqual(r['cost']['text'], 'About 3 up front.')
        cost = [c for c in self.m.calls if c['verb'] == 'thread_cost'][0]
        self.assertEqual(cost['tokens'], 20_120)          # both chats plus their headings
        self.assertFalse([c for c in self.m.calls if c['verb'] == 'compact'])

    def test_confirmed_it_sends_every_piece_oldest_first_and_links_the_new_chat(self):
        app = self.thread()
        r = app.post('/api/compact', {'machine': 'desk', 'sid': SID, 'confirm': True})
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'done', j)
        c = [c for c in self.m.calls if c['verb'] == 'compact'][0]
        self.assertEqual((c['sid'], [p['sid'] for p in c['pieces']]), (SID, [OLD, SID]))
        new = self.m.result['sid']
        link = app.feat.threads.store()['auto'][f'desk/{new}']
        self.assertEqual((link['to'], link['how']), (f'desk/{SID}', 'compacted'))

    def test_an_earlier_chats_summary_can_be_read(self):
        app = self.thread()
        self.assertEqual(app.get(f'/api/handoff/desk/{OLD}'), {'ok': True, 'text': 'NOTES'})

    def test_a_summary_is_only_missing_when_its_computer_says_so(self):
        # #284: a laptop that was asleep read as a chat that was never summarized
        app = self.make()
        for said, code, words in ((OSError('no route'), 502, "Desk can't be reached right now, so this summary can't be shown. Try again when it's back."),
                                  ({'ok': False, 'error': 'no handoff yet'}, 404, 'That chat has no summary yet.'),
                                  ({'ok': False, 'error': 'disk error'}, 400, 'disk error')):
            def answer(target, req, timeout):
                if isinstance(said, Exception):
                    raise said
                return said
            app.fleet.transport = answer
            with self.assertRaises(server.HttpError) as e:
                app.get(f'/api/handoff/desk/{OLD}')
            self.assertEqual((e.exception.code, str(e.exception)), (code, words))

    def test_a_lone_chat_has_nothing_to_compact(self):
        app = self.make(CompactMachine())
        with self.assertRaises(server.HttpError):
            app.post('/api/compact', {'machine': 'desk', 'sid': SID})

    def test_an_old_agent_is_named(self):
        m = CompactMachine()
        base = m.__call__
        m2 = lambda t, req, timeout: dict(base(t, req, timeout), features=[]) if req['verb'] == 'list' else base(t, req, timeout)
        app = self.make(m2)
        self.m = m
        app.feat.threads.observe(app.sessions()['machines'])
        app.feat.threads.record(f'desk/{SID}', f'desk/{OLD}', 'fresh')
        with self.assertRaises(server.HttpError) as e:
            app.post('/api/compact', {'machine': 'desk', 'sid': SID})
        self.assertIn('Update Switchboard on Desk', str(e.exception))


class Lost(Machine):
    """A machine that takes the named verbs and never answers them: the hub's 504, or a link that dropped mid-call."""
    def __init__(self, verbs, err=None, times=99):
        super().__init__()
        self.lost, self.err, self.times = verbs, err or fleet.MaybeDelivered('Desk did not answer in 40 s.'), times

    def __call__(self, target, req, timeout):
        if req['verb'] in self.lost and self.times > 0:
            self.times -= 1
            with self.lock:
                self.calls.append(req)
            raise self.err
        return super().__call__(target, req, timeout)


class NeverTwiceTest(unittest.TestCase):
    make, wait = ServerJobTest.make, ServerJobTest.wait

    """Audit, server 1: a call that went out and got no answer was sent again, up to three times, and each copy that
    did arrive started its own chat."""
    def sent(self, verb):
        return sum(1 for c in self.m.calls if c['verb'] == verb)

    def failed(self, app, r, verb):
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'error')
        self.assertEqual(self.sent(verb), 1, f'{verb} went out once')
        self.assertIn('did not answer in 40 s', j['error'])
        self.assertIn('It may have gone through anyway: check the list before trying again.', j['error'])

    def test_move_status_thread_failure_keeps_uncertain_job(self):
        app = self.make()
        plan = dict(src='desk', dst='other', sid=SID)
        old = dict(kind='continue', state='error', unclear=True, want='ab'*6, out=1, plan=plan, machine='other')
        app.jobs['move'] = dict(old)
        with mock.patch.object(server.threading.Thread, 'start', side_effect=RuntimeError()):
            self.assertEqual(app._submit('continue', 'other', plan, 'Move')['job'], 'move')
        self.assertEqual(app.jobs['move'], old)

    def test_late_rename_ack_keeps_new_name(self):
        app = self.make()
        key = 'desk/' + SID
        app.set_name(key, 'Lights')
        forget = app.forget_names
        def race(*args):
            app.set_name(key, 'New title')
            forget(*args)
        with mock.patch.object(app, 'forget_names', side_effect=race) as ack:
            app.sessions()
            ack.assert_called_once()
        self.assertEqual(app.names()[key], 'New title')

    def test_timer_start_failure_allows_next_update(self):
        app = self.make()
        app.widget_pusher = mock.Mock()
        with mock.patch.object(app, 'summary', side_effect=[{}, {'running': 1}, {'running': 1}]), mock.patch.object(server.threading, 'Timer') as timer:
            timer.return_value.start.side_effect = [RuntimeError(), None, RuntimeError(), None]
            app._poll_soon('desk', 0)
            app._poll_soon('desk', 0)
            for _ in range(3):
                app._widget_check()
            self.assertEqual(timer.call_count, 4)

    def test_bad_optional_settings_keep_the_board_readable(self):
        app = self.make()
        app._save_json('prefs.json', {'migrations': 1, 'notify_chosen': [[]], 'appearance': {'term': {'scheme': []}}})
        self.assertEqual(app.prefs()['appearance']['term']['scheme'], 'converge-dark')
        app.set_prefs({'notify': {'jobs': True}})

    def test_short_request_and_conflicting_lengths_are_rejected(self):
        from email.message import Message
        from io import BytesIO
        handler = server.make_handler(self.make())
        request = object.__new__(handler)
        request.rfile = BytesIO(b'{}')
        with self.assertRaises(server.HttpError):
            request._body(3)
        for values in (['2', '3'], ['1' * 5000]):
            request.headers = Message()
            for value in values:
                request.headers['Content-Length'] = value
            with self.assertRaises(server.HttpError) as failure:
                request._length()
            self.assertEqual(failure.exception.code, 400)

    def test_unconfirmed_say_keeps_the_message_id(self):
        app = self.make()
        plan = dict(req=dict(verb='say', sid=SID), said=[dict(id='same', text='hello')])
        j = app.jobs['old'] = dict(kind='message', state='error', machine='desk', plan=plan)
        for field in ('unclear', 'maybe_sent'):
            j[field] = True
            self.assertEqual(app._sent_before('desk', SID, 'same', 'hello')['job'], 'old')
            del j[field]
        self.assertIsNone(app._sent_before('desk', SID, 'same', 'hello'))

    def test_missing_launch_ticket_is_not_completion_or_a_retry(self):
        app = self.make()
        call = app.fleet.call

        def no_ticket(name, req, *args, **kwargs):
            if req['verb'] == 'start':
                return {'ok': True}
            return call(name, req, *args, **kwargs)

        with mock.patch.object(app.fleet, 'call', side_effect=no_ticket) as calls:
            reply = app.post('/api/new', {'machine': 'desk', 'folder': '', 'prompt': 'hi'})
            job = self.wait(app, reply['job'])
            self.assertEqual(job['state'], 'error')
            self.assertTrue(job['unclear'])
            self.assertEqual(sum(c.args[1]['verb'] == 'start' for c in calls.call_args_list), 1)

    def test_only_queued_actions_need_a_ticket(self):
        app = self.make()
        with mock.patch.object(app, '_set', return_value=True), mock.patch.object(app, '_call', return_value={'ok': True}):
            for verb in ('stop', 'say'):
                self.assertEqual(app._reach('old', 'desk', {'verb': verb}), {'ok': True})
            app.fleet.state['desk']['features'] = ['start_id']
            self.assertTrue(app._reach('old', 'desk', {'verb': 'import_chat', 'stage': 'chunk'})['ok'])
            for verb in ('resume', 'fresh', 'handoff', 'compact', 'say', 'import_chat'):
                with self.assertRaises(server.HttpError) as err:
                    app._reach('old', 'desk', {'verb': verb})
                self.assertTrue(err.exception.maybe_delivered)

    def test_missing_result_is_uncertain(self):
        app = self.make()
        for result in ({}, {'ok': 'no'}):
            with mock.patch.object(app.fleet, 'call', return_value=result), self.assertRaises(server.HttpError) as err:
                app._call('desk', dict(verb='start'))
            self.assertTrue(err.exception.maybe_delivered)

    def test_transport_text_cannot_confirm_a_missing_job(self):
        app = self.make()
        with mock.patch.object(app, '_call', side_effect=server.HttpError(502, 'link: unknown job')), \
                mock.patch.object(server, 'WATCH_FOR', -1), mock.patch.object(app, '_set') as save:
            with self.assertRaises(server.HttpError) as failure:
                app._landed('test', {'machine': 'desk', 'want': 'a' * 12, 'out': app.clock()})
            self.assertTrue(failure.exception.maybe_delivered)
            save.assert_not_called()

    def test_repeat_timeout_is_uncertain(self):
        app = self.make()
        rid = 'a' * 32
        def first():
            with mock.patch.object(server, 'ONCE_WAIT', 0):
                with self.assertRaises(server.HttpError) as failure:
                    app.once(rid, lambda: self.fail('repeated'), '/api/new', {})
                self.assertTrue(failure.exception.maybe_delivered)
            return {'ok': True}
        app.once(rid, first, '/api/new', {})

    def test_a_new_chat_is_asked_for_once(self):
        app = self.make(Lost({'start'}))
        self.failed(app, app.post('/api/new', {'machine': 'desk', 'folder': '', 'prompt': 'hi'}), 'start')

    def test_resume_and_start_fresh_are_asked_for_once(self):
        for verb in ('resume', 'fresh'):
            app = self.make(Lost({verb}))
            self.failed(app, app.post('/api/action', {'machine': 'desk', 'verb': verb, 'sid': SID}), verb)

    def test_a_handoff_is_asked_for_once(self):
        app = self.make(Lost({'handoff'}))
        self.failed(app, app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved'}), 'handoff')
        app = self.make(Lost({'start'}))  # and so is the chat it starts on the other machine
        self.failed(app, app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved'}), 'start')

    def test_an_ssh_call_that_timed_out_is_asked_for_once(self):
        import subprocess
        app = self.make(Lost({'start'}, subprocess.TimeoutExpired('ssh', 40)))
        r = app.post('/api/new', {'machine': 'desk', 'folder': '', 'prompt': 'hi'})
        self.assertEqual(self.wait(app, r['job'])['state'], 'error')
        self.assertEqual(self.sent('start'), 1)

    def test_a_machine_that_was_never_reached_is_still_tried_again(self):
        app = self.make(Lost({'start'}, OSError('Desk is not linked to the hub right now.'), times=2))
        r = app.post('/api/new', {'machine': 'desk', 'folder': '', 'prompt': 'hi'})
        self.assertEqual(self.wait(app, r['job'])['state'], 'done')
        self.assertEqual(self.sent('start'), 3)

    def test_asking_again_is_fine_for_steps_that_change_nothing(self):
        app = self.make(Lost({'mkdir'}, times=1))
        r = app.post('/api/new', {'machine': 'desk', 'folder': 'x', 'create': True, 'prompt': 'hi'})
        self.assertEqual(self.wait(app, r['job'])['state'], 'done')
        self.assertEqual((self.sent('mkdir'), self.sent('start')), (2, 1))

    def test_one_slow_call_does_not_mark_the_machine_offline(self):
        # Audit, server 10: a verb that timed out showed the whole machine as offline until the next poll.
        app = self.make(Lost({'stop'}))
        with self.assertRaises(server.HttpError):
            app._call('desk', {'verb': 'stop', 'sid': SID})
        self.assertTrue(app.fleet.state['desk']['online'])
        self.m.lost, self.m.err = {'stop'}, OSError('ssh: connect to host x port 22: No route to host')
        with self.assertRaises(server.HttpError):
            app._call('desk', {'verb': 'stop', 'sid': SID})
        self.assertFalse(app.fleet.state['desk']['online'], 'not reached at all: that is offline')


class Working(Machine):
    """A chat with a subagent running. `script` says what each busy check gets: 'live', 'idle', or an error."""
    LIVE = {'ok': True, 'live': True, 'subagents': ['build'], 'commands': [], 'pending': [], 'replying': False,
            'summary': '1 subagent is still running.'}

    def __init__(self, script, features=('busy',)):
        super().__init__()
        self.script, self.features = list(script), list(features)

    def __call__(self, target, req, timeout):
        if req['verb'] == 'list':
            return dict(super().__call__(target, req, timeout), features=self.features)
        if req['verb'] == 'busy':
            with self.lock:
                self.calls.append(req)
                step = self.script.pop(0) if len(self.script) > 1 else self.script[0]
            if isinstance(step, Exception):
                raise step
            return self.LIVE if step == 'live' else {'ok': True, 'live': False} if step == 'idle' else step
        return super().__call__(target, req, timeout)


class BusyUnknownTest(unittest.TestCase):
    make, wait = ServerJobTest.make, ServerJobTest.wait

    """Audit, server 3: a busy check that failed was read as "nothing is running", so "when its work finishes"
    stopped the chat in the middle of it."""
    DROP = fleet.MaybeDelivered('The link to Desk dropped before it answered.')

    def order(self):
        return [c['verb'] for c in self.m.calls if c['verb'] in ('busy', 'stop')]

    def test_omitted_chat_still_checks_for_work(self):
        app = self.make(Working(['live', 'idle']))
        app.fleet.state['desk']['sessions'] = []
        with mock.patch.object(app.fleet, 'poll_one'):
            result = app._submit('stop', 'desk', {'req': {'verb': 'stop', 'sid': SID}, 'wait_idle': True}, 'Stop')
            self.assertEqual(self.wait(app, result['job'])['state'], 'done')
        self.assertEqual(self.order(), ['busy', 'busy', 'stop'])

    def test_a_closed_chat_that_is_not_listed_is_not_running(self):
        app = self.make(Working([{'ok': False, 'error': 'unknown verb'}], features=()))
        app.fleet.state['desk']['sessions'] = []
        self.assertFalse(app.busy('desk', SID)['live'], 'its computer answered: Stop and moves ask nothing')

    def test_a_failed_check_keeps_waiting(self):
        for hiccup in (self.DROP, OSError('ssh: connect to host x port 22: No route to host'), {'ok': True}, {'ok': True, 'live': 'yes'}):
            app = self.make(Working(['live', 'live', hiccup, 'live', 'idle']))
            r = app.post('/api/action', {'machine': 'desk', 'verb': 'stop', 'sid': SID, 'when': 'idle'})
            self.assertEqual(self.wait(app, r['job'])['state'], 'done')
            self.assertEqual(self.order(), ['busy'] * 5 + ['stop'], f'{hiccup!r}: stopped only once it said nothing is running')

    def test_a_machine_that_cannot_be_asked_asks_the_user(self):
        app = self.make(Working([self.DROP]))
        r = app.post('/api/action', {'machine': 'desk', 'verb': 'stop', 'sid': SID})
        self.assertEqual((r['ok'], r['need']), (False, 'busy'))
        self.assertTrue(r['busy']['live'] and r['busy']['unknown'])
        self.assertEqual(r['error'], "Desk didn't answer, so its subagents or commands may still be running. " + server.BUSY_THEN['stop'])
        self.assertEqual(self.order(), ['busy'])

    def test_it_gives_up_after_fifteen_minutes_without_an_answer_and_changes_nothing(self):
        now = [1_800_000_000.0]
        self.m = Working([self.DROP])
        self.pushes, self.state = [], Path(mkdtemp())
        app = job_app(fleet.Fleet(MACH, self.m), state_dir=self.state, web_dir=self.state, pusher=lambda *a: None,
                      sleep=lambda s: now.__setitem__(0, now[0] + 60), poll_every=0, retry_waits=(0, 0), clock=lambda: now[0])
        app._refresh_soon = lambda *a, **k: None
        app.fleet.poll()
        r = app.post('/api/action', {'machine': 'desk', 'verb': 'stop', 'sid': SID, 'when': 'idle'})
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'error')
        self.assertIn("hasn't answered for 15 minutes, so nothing changed", j['error'])
        self.assertNotIn('stop', self.order())

    def test_a_machine_that_answers_no_is_not_waited_on_blind(self):
        # reached, and it refused the question (a chat it does not know): the list answers, as before
        app = self.make(Working([{'ok': False, 'error': 'no such session'}], features=('busy',)))
        b = app.busy('desk', SID)
        self.assertEqual((b['live'], b.get('unknown')), (False, None))
        r = app.post('/api/action', {'machine': 'desk', 'verb': 'stop', 'sid': SID, 'when': 'idle'})
        self.assertEqual(self.wait(app, r['job'])['state'], 'done')

    def test_an_agent_without_the_busy_verb_still_answers_from_its_list(self):
        app = self.make(Working([{'ok': False, 'error': 'unknown verb'}], features=()))
        self.assertEqual(app.busy('desk', SID)['live'], False)
        r = app.post('/api/action', {'machine': 'desk', 'verb': 'stop', 'sid': SID})
        self.assertTrue(r['ok'])


class OneJobTest(unittest.TestCase):
    """#277: one relaunch, move or compact of a chat at a time. Two that waited both went, and made two copies."""
    make, wait = ServerJobTest.make, ServerJobTest.wait

    def setUp(self):
        self.app = self.make(Working(['live'], features=('busy', 'relaunch', 'compact')))
        self.app.sleep = lambda s: time.sleep(0.005)

    def relaunch(self, model='sonnet', when='idle', **kw):
        return self.app.post('/api/relaunch', dict({'machine': 'desk', 'sid': SID, 'model': model, 'flags': [], 'when': when}, **kw))

    def move(self, to='tower', when='idle', **kw):
        return self.app.post('/api/continue', dict({'machine': 'desk', 'sid': SID, 'to': to, 'folder': 'moved', 'when': when}, **kw))

    def waiting(self, r):
        until(lambda: self.app.jobs[r['job']].get('step') == 'waiting', 'the wait')

    def sent(self, verb):
        with self.m.lock:
            return [c for c in self.m.calls if c['verb'] == verb]

    def test_the_newest_of_two_relaunches_is_the_one_that_goes(self):
        a = self.relaunch('sonnet')
        self.waiting(a)
        b = self.relaunch('opus')
        self.assertEqual(a['job'], b['job'])
        self.m.script = ['idle']
        self.assertEqual(self.wait(self.app, a['job'])['state'], 'done')
        self.assertEqual([c['model'] for c in self.sent('resume')], ['opus'])
        self.assertEqual(len(self.app.jobs), 1)

    def test_two_at_the_same_moment_are_one(self):
        go = threading.Barrier(6)
        got = []

        def ask(model):
            go.wait()
            got.append(self.relaunch(model)['job'])
        ts = [threading.Thread(target=ask, args=(m,)) for m in ('sonnet', 'opus') * 3]
        [t.start() for t in ts]
        [t.join() for t in ts]
        self.assertEqual(len(set(got)), 1)
        self.m.script = ['idle']
        self.wait(self.app, got[0])
        self.assertEqual(len(self.sent('resume')), 1)

    def test_now_ends_the_wait_with_the_settings_it_came_with(self):
        for model in ('sonnet', 'opus'):
            with self.subTest(model):
                self.setUp()
                a = self.relaunch('sonnet')
                self.waiting(a)
                self.assertEqual(self.relaunch(model, when='now')['job'], a['job'])
                self.assertEqual(self.wait(self.app, a['job'])['state'], 'done')
                self.assertEqual([c['model'] for c in self.sent('resume')], [model])

    def test_two_moves_make_one_new_chat_where_the_last_one_said(self):
        a = self.move(folder='one')
        self.waiting(a)
        self.assertEqual(self.move(folder='one')['job'], a['job'])
        self.assertEqual(self.move(folder='two')['job'], a['job'])
        self.m.script = ['idle']
        self.assertEqual(self.wait(self.app, a['job'])['state'], 'done')
        self.assertEqual((len(self.sent('handoff')), [c['folder'] for c in self.sent('start')]), (1, ['two']))

    def test_a_move_takes_the_place_of_a_relaunch_that_waits(self):
        a = self.relaunch()
        self.waiting(a)
        b = self.move()
        self.assertEqual(a['job'], b['job'])
        self.m.script = ['idle']
        j = self.wait(self.app, a['job'])
        self.assertEqual((j['state'], j['kind'], j['machine']), ('done', 'continue', 'tower'))
        self.assertEqual((len(self.sent('resume')), len(self.sent('start'))), (0, 1))

    def test_one_that_is_under_way_is_not_joined_by_another(self):
        self.m.progress = ['running']
        a = self.relaunch('sonnet', when='now')
        until(lambda: self.app.jobs[a['job']].get('inner'), 'the launch')
        self.assertEqual(self.relaunch('sonnet', when='now')['job'], a['job'], 'the same again is the same job')
        for more in (lambda: self.relaunch('opus', when='now'), lambda: self.move(when='now')):
            with self.assertRaises(server.HttpError) as e:
                more()
            self.assertEqual((e.exception.code, str(e.exception)), (409, "This chat is already being relaunched. Try again when that's done."))
        self.m.progress = ['done']
        self.wait(self.app, a['job'])
        self.assertEqual((len(self.sent('resume')), len(self.sent('start'))), (1, 0))

    def test_a_cancelled_one_is_out_of_the_way(self):
        a = self.relaunch()
        self.waiting(a)
        self.app.post('/api/job/cancel', {'job': a['job']})
        b = self.relaunch('opus')
        self.assertNotEqual(a['job'], b['job'])
        self.m.script = ['idle']
        self.assertEqual((self.wait(self.app, a['job'])['state'], self.wait(self.app, b['job'])['state']), ('error', 'done'))
        self.assertEqual([c['model'] for c in self.sent('resume')], ['opus'])

    def test_compacting_twice_is_one_job(self):
        self.app._drive = lambda jid: None
        plan = lambda: {'chats': [{'machine': 'desk', 'sid': OLD}, {'machine': 'desk', 'sid': SID}], 'req': {'sid': SID}}
        self.assertEqual(self.app._submit('compact', 'desk', plan(), 'x'), self.app._submit('compact', 'desk', plan(), 'x'))

    def test_other_chats_and_other_actions_are_left_alone(self):
        self.app._drive = lambda jid: None
        jobs = {self.app._submit(k, 'desk', {'req': {'verb': 'resume', 'sid': sid}, 'wait_idle': True}, 'x')['job']
                for k, sid in (('relaunch', SID), ('relaunch', OLD), ('resume', SID), ('fresh', SID))}
        self.assertEqual(len(jobs), 4)


class Chatty(Working):
    """Every computer here takes everything, and the chat runs with a mode, a folder, Sonnet and high effort."""
    FLAGS = [['--permission-mode', 'acceptEdits'], ['--add-dir', 'one']]
    knows = True  # the job it is asked about

    def __init__(self, script):
        super().__init__(script, features=('busy', 'relaunch', 'compact', 'answer', 'computer_use', 'flags', 'places', 'accounts'))

    def __call__(self, target, req, timeout):
        r = super().__call__(target, req, timeout)
        if req['verb'] == 'job' and not self.knows:
            return {'ok': False, 'error': 'unknown job'}
        if req['verb'] == 'list':
            return dict(r, sessions=[sess(SID, title='Lights', kind='background', status='busy', launch={'flags': self.FLAGS},
                                          now={'model': 'sonnet', 'effort': 'high', 'perm': 'acceptEdits'})],
                        models={'perms': ['manual', 'acceptEdits', 'plan']})
        if req['verb'] == 'handoff_text':
            return dict(r, carry={'model': 'sonnet', 'effort': 'high', 'flags': self.FLAGS})
        return r


class AddUpTest(unittest.TestCase):
    """What is asked of a chat while it works adds up to one start of it, also when the server restarts meanwhile."""
    wait = ServerJobTest.wait

    def start(self, jobs='{}', knows=True):
        st = Path(mkdtemp())
        (st / 'jobs.json').write_text(jobs)
        self.m = Chatty(['live'])
        self.m.knows = knows
        self.app = job_app(fleet.Fleet(MACH, self.m), state_dir=st, web_dir=st, pusher=lambda *a: None,
                           sleep=lambda s: time.sleep(0.005), poll_every=0, retry_waits=(0, 0))
        self.app._refresh_soon = self.app._poll_soon = lambda *a, **k: None
        self.app.fleet.poll()
        self.app.carry_on()

    def edit(self, when='idle', **flags):
        return self.app.post('/api/action', {'machine': 'desk', 'sid': SID, 'verb': 'relaunch', 'when': when, 'flags': flags})

    def full(self, when='idle', **want):
        """The desktop app: it sends the whole set, made from what the chat runs with now."""
        have = {'model': 'sonnet', 'effort': 'high', 'perm': 'acceptEdits', 'flags': [['--add-dir', 'one']]}
        body = self.app.post('/api/flags', {'machine': 'desk', 'sid': SID, 'want': dict(have, **want)})['body']
        return self.app.post('/api/relaunch', dict(body, machine='desk', sid=SID, when=when))

    def move(self, to='tower', when='idle', **kw):
        return self.app.post('/api/continue', dict({'machine': 'desk', 'sid': SID, 'to': to, 'folder': 'moved', 'when': when}, **kw))

    def waiting(self, r):
        until(lambda: self.app.jobs[r['job']].get('step') == 'waiting', 'the wait')

    def say(self, text, when='idle', **kw):
        return self.app.post('/api/message', dict({'machine': 'desk', 'sid': SID, 'text': text, 'when': when}, **kw))

    def both(self, *asks):
        """Runs the asks while the chat works, with and without a restart after them: [the one start that was sent]."""
        out = []
        for restart in (False, True):
            self.start()
            got = [a() for a in asks]
            self.assertEqual(len({r['job'] for r in got}), 1, got)
            jid = got[0]['job']
            until(lambda: self.app.jobs[jid].get('step') == 'waiting', 'the wait')
            if restart:
                with self.app.jobs_lock:
                    text = (self.app.state_dir / 'jobs.json').read_text()
                self.app.post('/api/job/cancel', {'job': jid})  # the first server is gone
                self.start(text)
            self.m.script = ['idle']
            j = self.wait(self.app, jid)
            self.assertEqual(j['state'], 'done', j)
            with self.m.lock:
                sent = [c for c in self.m.calls if c['verb'] in ('resume', 'start')]
            self.assertEqual(len(sent), 1, sent)
            out.append(sent[0])
        self.assertEqual({k: v for k, v in out[0].items() if k != 'by'}, {k: v for k, v in out[1].items() if k != 'by'}, 'the same after a restart')
        self.job, self.answers = j, got
        return out[0]

    def test_computer_use_then_a_model(self):
        for second in (lambda: self.edit(model=['opus']), lambda: self.full(model='opus')):
            r = self.both(lambda: self.edit(computer=['on']), second)
            self.assertEqual((r['computer'], r['model'], r['effort']), (True, 'opus', 'high'))
            self.assertEqual(sorted(r['flags']), sorted(Chatty.FLAGS))

    def test_a_mode_then_an_effort(self):
        for ask in (lambda **kw: self.edit(**{k: [v] for k, v in kw.items()}), self.full):
            r = self.both(lambda: ask(perm='plan'), lambda: ask(effort='low'))
            self.assertEqual((sorted(r['flags']), r['effort'], r['model']), ([['--add-dir', 'one'], ['--permission-mode', 'plan']], 'low', 'sonnet'))

    def test_a_move_then_a_model(self):
        for second in (lambda: self.edit(model=['opus']), lambda: self.full(model='opus')):
            r = self.both(self.move, second)
            self.assertEqual((r['verb'], r['folder'], r['model'], r['effort']), ('start', 'moved', 'opus', 'high'))
            self.assertEqual((self.job['kind'], self.job['machine']), ('continue', 'tower'))

    def test_a_model_and_a_mode_then_a_move(self):
        r = self.both(lambda: self.edit(model=['opus'], perm=['plan']), self.move)
        self.assertEqual((r['verb'], r['model'], sorted(r['flags'])), ('start', 'opus', [['--add-dir', 'one'], ['--permission-mode', 'plan']]))
        r = self.both(lambda: self.edit(model=['opus'], effort=['low'], chrome=['on'], computer=['on']), lambda: self.move(model='haiku'))
        self.assertEqual((r['model'], r['effort'], r['chrome'], r['computer']), ('haiku', 'low', True, True))

    def test_the_newest_wins_only_for_the_same_setting(self):
        r = self.both(lambda: self.edit(model=['opus'], effort=['low']), lambda: self.edit(model=['haiku']), lambda: self.edit(perm=['plan']),
                      lambda: self.edit(remove=['perm']))
        self.assertEqual((r['model'], r['effort'], sorted(r['flags'])), ('haiku', 'low', [['--add-dir', 'one'], ['--permission-mode', 'manual']]))
        r = self.both(lambda: self.edit(model=['opus']), lambda: self.edit(model=['sonnet']))
        self.assertEqual(r['model'], 'sonnet', 'back to what it runs on')
        r = self.both(lambda: self.edit(computer=['on']), lambda: self.edit(computer=['off']))
        self.assertIs(r['computer'], False)

    def test_folders_add_to_each_other(self):
        dirs = lambda r: [f[1] for f in r['flags'] if f[0] == '--add-dir']
        self.assertEqual(dirs(self.both(lambda: self.edit(dirs=['two']), lambda: self.edit(dirs=['three']))), ['one', 'two', 'three'])
        self.assertEqual(dirs(self.both(lambda: self.edit(dirs=['two']), lambda: self.full(flags=[['--add-dir', 'three']]))), ['two', 'three'])
        self.assertEqual(dirs(self.both(lambda: self.edit(dirs=['two']), lambda: self.edit(remove=['dirs']))), [])

    def test_a_message_and_a_change_are_one_resume(self):
        for asks in ((lambda: self.say('One\nTwo'), lambda: self.edit(model=['opus'])), (lambda: self.edit(model=['opus']), lambda: self.say('One\nTwo'))):
            r = self.both(*asks)
            self.assertEqual((r['verb'], r['message'], r['prompt'], r['model'], r['cut']), ('resume', True, 'One\nTwo', 'opus', False))
            self.assertNotIn('carry_at', r)

    def test_messages_go_in_the_order_they_were_sent(self):
        r = self.both(lambda: self.say('First.', id='message-1'), lambda: self.edit(computer=['on']), lambda: self.say('Second.', id='message-2'),
                      lambda: self.say('First.', id='message-1'))
        self.assertEqual((r['prompt'], r['computer']), ('First.\n\nSecond.', True))
        self.assertEqual(r['prompt'][:r['carry_at']], 'First.', 'where the chat hears that computer use is on')
        self.assertEqual(self.say('Second.', id='message-2')['job'], self.answers[0]['job'], 'sent already')

    def test_a_message_goes_along_with_a_move(self):
        for asks in ((self.move, lambda: self.say('Go on.')), (lambda: self.say('Go on.'), self.move)):
            r = self.both(*asks)
            self.assertEqual((r['verb'], r['prompt'], r['handoff_text']), ('start', 'Go on.', 'NOTES'))

    def test_now_sends_all_of_it_at_once(self):
        self.start()
        a = self.say('Go on.')
        until(lambda: self.app.jobs[a['job']].get('step') == 'waiting', 'the wait')
        self.assertEqual(self.edit(when='now', model=['opus'])['job'], a['job'])
        self.assertEqual(self.wait(self.app, a['job'])['state'], 'done')
        r, = [c for c in self.m.calls if c['verb'] == 'resume']
        self.assertEqual((r['prompt'], r['model'], r['cut']), ('Go on.', 'opus', True))

    def test_too_much_text_is_refused_and_what_waits_stays(self):
        self.start()
        a = self.say('a' * 15_000)
        with self.assertRaises(server.HttpError) as e:
            self.say('b' * 15_000)
        self.assertEqual(e.exception.code, 409)
        self.assertIn('too long', str(e.exception))
        self.m.script = ['idle']
        self.wait(self.app, a['job'])
        self.assertEqual([c['prompt'] for c in self.m.calls if c['verb'] == 'resume'], ['a' * 15_000])

    def test_what_added_up_is_looked_up_when_a_restart_cuts_its_start(self):
        """Two restarts: one while it waits (it goes on), one while the one start is on its way (never sent again, #457)."""
        def files():
            with self.app.jobs_lock:
                return (self.app.state_dir / 'jobs.json').read_text()
        for took in (True, False):
            self.start()
            jid = self.edit(model=['opus'])['job']
            self.assertEqual([self.say('Go on.')['job'], self.move()['job']], [jid, jid])
            until(lambda: self.app.jobs[jid].get('step') == 'waiting', 'the wait')
            text = files()
            self.app.post('/api/job/cancel', {'job': jid})  # the first server is gone
            self.start(text)
            gate, at, box = threading.Event(), threading.Event(), self.m
            self.addCleanup(gate.set)

            def slow(target, req, timeout):
                if req['verb'] == 'start':
                    at.set()
                    gate.wait(20)
                r = box(target, req, timeout)
                return dict(r, features=[*r['features'], 'start_id']) if req['verb'] == 'list' else r
            self.app.fleet.transport = slow
            self.app.fleet.poll()
            box.script = ['idle']
            self.assertTrue(at.wait(10))
            want, text = self.app.jobs[jid]['want'], files()
            self.start(text, knows=took)  # the second server is gone, with its call still on its way
            j = self.wait(self.app, jid, state=('done', 'error'))
            gate.set()
            self.assertEqual(j['state'], 'done' if took else 'error', j)
            until(lambda: any(c['verb'] == 'start' for c in box.calls), 'the call that was held')
            start, = [c for c in box.calls if c['verb'] == 'start']
            self.assertEqual((start['job'], start['model'], start['prompt']), (want, 'opus', 'Go on.'))
            self.assertEqual([c for c in self.m.calls if c['verb'] in ('start', 'resume', 'stop')], [])
            self.assertEqual([(c['id'], c.get('drop')) for c in self.m.calls if c['verb'] == 'job'][0], (want, True))
            if not took:
                self.assertIn('Switchboard restarted before this reached', j['error'])

    def test_one_that_fails_says_what_became_of_its_message(self):
        boom = {'ok': True, 'state': 'error', 'error': 'boom'}
        never = dict(boom, unstarted=True)  # its helper knows that Claude never started
        lost = fleet.MaybeDelivered('The link to Tower dropped before it answered.')
        for asks, verb, answer, words in (((self.move, self.say), 'job', boom, 'Your message may not have been sent. boom'),
                                          ((self.move, self.say), 'job', never, "Your message wasn't sent. boom"),
                                          ((self.move, self.say), 'notes', boom, "Your message wasn't sent. boom"),
                                          ((self.move, self.say, self.say), 'start', OSError('No route to host'), "Your messages weren't sent. "),
                                          ((self.edit, self.say), 'job', boom, 'Your message may not have been sent. boom'),
                                          ((self.edit, self.say), 'job', never, "Your message wasn't sent. boom"),
                                          ((self.edit, self.say), 'resume', lost, 'Your message may not have been sent. Desk is not reachable'),
                                          ((self.edit, self.say), 'resume', OSError('No route to host'), "Your message wasn't sent. "),
                                          ((self.say,), 'job', boom, 'Your message may not have been sent. boom'),
                                          ((self.move, self.say), 'start', lost, 'Your message may not have been sent. '),
                                          ((self.move, self.say), 'handoff', lost, "Your message wasn't sent. "),  # the old chat's notes come first
                                          ((self.move,), 'job', boom, 'boom')):
            self.start()
            pushes, box = [], self.m
            self.app._push = lambda *a: pushes.append(a)
            texts = iter(('One', 'Two'))
            got = [self.say(next(texts)) if a == self.say else a(model=['opus']) if a == self.edit else a() for a in asks]
            jid = got[0]['job']
            self.assertEqual({r['job'] for r in got}, {jid})
            self.waiting(got[0])
            handoff = []

            def fail(target, req, timeout):
                if req['verb'] == 'handoff':
                    handoff.append(1)
                what = 'notes' if req['verb'] == 'job' and handoff and handoff.pop() else req['verb']  # (the notes for a move are a job as well)
                if what == verb:
                    if isinstance(answer, Exception):
                        raise answer
                    return answer
                return dict(box(target, req, timeout), **({'state': 'done'} if req['verb'] == 'job' else {}))
            self.app.fleet.transport = fail
            self.app.jobs[jid]['watched'] = 0
            box.script = ['idle']
            j = self.wait(self.app, jid)
            self.assertEqual(j['state'], 'error', j)
            self.assertTrue(j['error'].startswith(words), j['error'])
            until(lambda: pushes, 'the notification')
            if self.move in asks:
                self.assertIn(words, pushes[0][1])
                self.assertEqual(pushes[0][0], "Couldn't continue on the other computer")
            else:  # its title says it, and it isn't told twice
                self.assertEqual(pushes[0][0], 'Message may not have been sent' if answer in (boom, lost) else "Message wasn't sent", (verb, answer))
                self.assertNotIn('Your message', pushes[0][1])
                self.assertIn('boom' if verb == 'job' else 'not reachable', pushes[0][1])
            # an app that follows the job gets no notification: the job's own answer says it
            for ago, told in ((0, []), (9999, pushes[:1])):
                pushes.clear()
                with self.app.jobs_lock:
                    self.app.jobs[jid].update(state='running', step='starting', watched=self.app.clock() - ago)
                self.app._finish(jid, {'state': 'error', 'error': 'boom', 'unclear': True})
                self.assertEqual(len(pushes), len(told))
                got = self.app.job('server', jid)
                self.assertEqual((got['error'].startswith('Your message'), got['maybe_sent']), (self.say in asks, True))

    def test_three_waiters_share_an_hour_of_checks(self):
        self.start()
        app, calls = self.app, []
        app.poll_every = 3
        app.busy = lambda *args: calls.append(args) or {'live': True}
        app.clock = lambda: now
        for now in range(0, 3600, 60):
            for jid in ('a', 'b', 'c'):
                app._waiting_busy('desk', SID, jid, 0, 'busy')
        self.assertEqual(len(calls), 60)
        app._waiting_busy('desk', SID, 'a', 1, 'busy')
        self.assertEqual(len(calls), 61)

    def test_waiting_busy_never_caches_unknown_or_shares_all_clear(self):
        self.start()
        app, calls = self.app, []
        app.poll_every = 3
        app.clock = lambda: 100
        # 1. An unknown (unreachable) busy answer must not be cached for later waiters.
        answers = [
            {'live': True, 'unknown': True, 'summary': 'offline'},
            {'live': True, 'summary': 'still replying'},
        ]
        app.busy = lambda *args: calls.append(args) or answers.pop(0)
        r1 = app._waiting_busy('desk', SID, 'a', 0, 'busy')
        r2 = app._waiting_busy('desk', SID, 'b', 0, 'busy')
        self.assertTrue(r1.get('unknown'))
        self.assertFalse(r2.get('unknown'))
        self.assertEqual(len(calls), 2)

        # 2. A follower joining an in-flight check that returns all-clear must re-check
        # rather than letting two waiting jobs proceed on one all-clear.
        app._busy_checks.clear()
        calls.clear()
        entered, release = threading.Event(), threading.Event()

        def slow_busy(*args):
            calls.append(args)
            if len(calls) == 1:
                entered.set()
                if not release.wait(10):
                    raise AssertionError('the first busy check was never released')
                return {'live': False}
            return {'live': True, 'summary': 'first waiter started'}

        app.busy = slow_busy
        out = {}
        t1 = threading.Thread(target=lambda: out.setdefault('a', app._waiting_busy('desk', SID, 'a', 0, 'busy')))
        t1.start()
        self.assertTrue(entered.wait(2))
        t2 = threading.Thread(target=lambda: out.setdefault('b', app._waiting_busy('desk', SID, 'b', 0, 'busy')))
        future = app._busy_checks[('desk', SID, 0, 'busy')][1]
        joined = threading.Event()
        result = future.result
        def wait_for_result():
            joined.set()
            return result()

        with mock.patch.object(future, 'result', side_effect=wait_for_result):
            t2.start()
            try:
                self.assertTrue(joined.wait(2), 'the follower joined the outstanding check')
            finally:
                release.set()
        t1.join(2)
        t2.join(2)
        self.assertEqual(len(calls), 2)
        self.assertFalse(out['a']['live'])
        self.assertTrue(out['b']['live'])

    def test_a_wait_writes_to_its_job_only_under_the_lock(self):
        self.start()
        app, seen = self.app, []

        class Job(dict):
            def __setitem__(self, k, v):
                seen.append((k, app.jobs_lock.locked()))
                super().__setitem__(k, v)
        app.jobs['x'] = Job(state='queued')
        app._ended[('desk', SID)] = 2
        app._wait_on('x', 'desk', SID, app.clock(), 1, 'busy')
        del app.jobs['x']
        self.assertEqual(seen, [('check_soon', True)])

    def test_a_restart_that_ends_one_says_so_of_its_message_too(self):
        self.start()
        jid = self.move()['job']
        self.say('Go on.')
        self.waiting({'job': jid})
        with self.app.jobs_lock:
            jobs = json.loads((self.app.state_dir / 'jobs.json').read_text())
        self.app.post('/api/job/cancel', {'job': jid})
        for more, words in (({'started': True, 'out': 5, 'step': 'starting'}, 'Your message may not have been sent. '), ({'started': True, 'out': None}, "Your message wasn't sent. "),
                            ({'started': True, 'out': 5, 'step': 'handoff'}, "Your message wasn't sent. "),
                            ({'wait_to': 5}, "Your message wasn't sent. "), ({'cancel': True}, 'Cancelled.')):
            self.start(json.dumps({jid: dict(jobs[jid], **more)}))
            self.assertTrue(self.app.jobs[jid]['error'].startswith(words), (more, self.app.jobs[jid]['error']))

    def test_a_second_move_says_what_it_replaced(self):
        r = self.both(lambda: self.edit(effort=['low']), self.move, lambda: self.move(folder='other'))
        self.assertEqual((r['folder'], r['effort']), ('other', 'low'))
        self.assertIn('replaces the move to Tower', self.answers[2]['note'])
        self.assertNotIn('note', self.answers[1])

    def test_compacting_waits_its_turn(self):
        self.start()
        a = self.say('Go on.')
        with self.assertRaises(server.HttpError) as e:
            self.app._submit('compact', 'desk', {'chats': [], 'req': {'sid': SID}}, 'x')
        self.assertEqual(e.exception.code, 409)
        self.m.script = ['idle']
        self.assertEqual(self.wait(self.app, a['job'])['state'], 'done')

    def test_computer_use_is_left_out_where_there_is_none(self):
        self.start()
        self.app.feat.auto.detected = lambda name: {'computer_use': {'supported': name == 'desk', 'why': 'No screen.'}}
        a = self.edit(computer=['on'])
        self.move()
        self.m.script = ['idle']
        j = self.wait(self.app, a['job'])
        self.assertNotIn('computer', next(c for c in self.m.calls if c['verb'] == 'start'))
        self.assertIn('Computer use is unavailable on Tower', j['note'])


class WaitRestartTest(unittest.TestCase):
    """#278: an action that waits for a chat goes on waiting after a restart, never runs twice, and one that is lost says so."""
    make, wait = ServerJobTest.make, ServerJobTest.wait
    WAIT = 's-aaaaaaaaaaaa'

    def before(self, script=('live',), when='idle', verb='fresh'):
        """A server with one action, stopped as a crash stops it: what is on disk is all there is."""
        app = self.make(Working(script))
        app.sleep = lambda s: time.sleep(0.005)
        r = app.post('/api/action', {'machine': 'desk', 'verb': verb, 'sid': SID, 'when': when})
        return app, r['job']

    def restart(self, script=('live',), jobs=None, carry_on=True):
        st = Path(mkdtemp())
        (st / 'jobs.json').write_text(json.dumps(jobs) if isinstance(jobs, dict) else jobs)
        self.m, self.pushes = Working(script), []
        app = job_app(fleet.Fleet(MACH, self.m), state_dir=st, web_dir=st, pusher=lambda *a: self.pushes.append(a[:3]),
                      sleep=lambda s: time.sleep(0.005), poll_every=0, retry_waits=(0, 0))  # not polled yet, as in main
        app.set_prefs({'notify': {'jobs': True}})
        app._refresh_soon = lambda *a, **k: None
        if carry_on:
            app.carry_on()
        return app

    def disk(self, app):
        with app.jobs_lock:
            return (app.state_dir / 'jobs.json').read_text()

    def sent(self, verb='fresh'):
        with self.m.lock:
            return sum(1 for c in self.m.calls if c['verb'] == verb)

    def test_a_waiting_action_goes_on_waiting_and_runs_once(self):
        old, jid = self.before()
        until(lambda: old.jobs[jid].get('step') == 'waiting', 'the wait')
        text = self.disk(old)
        old.post('/api/job/cancel', {'job': jid})  # the first server is gone
        app = self.restart(jobs=text)
        until(lambda: sum(1 for c in self.m.calls if c['verb'] == 'busy') > 2, 'the checks')
        self.assertEqual((app.jobs[jid]['state'], app.jobs[jid]['step'], self.sent()), ('queued', 'waiting', 0))
        self.m.script = ['idle']
        self.assertEqual(self.wait(app, jid)['state'], 'done')
        self.assertEqual(self.sent(), 1)

    def test_a_computer_that_has_not_answered_since_the_start_is_not_taken_for_idle(self):
        old, jid = self.before()
        text = self.disk(old)
        old.post('/api/job/cancel', {'job': jid}) if old.jobs[jid].get('step') == 'waiting' else None
        app = self.restart([OSError('ssh: connect to host x port 22: No route to host')], jobs=text)
        until(lambda: app.jobs[jid].get('step') == 'waiting', 'the wait')
        until(lambda: self.sent('busy') >= 2, 'the restarted job rechecks after the first failure')
        self.assertEqual(self.sent(), 0)
        app.post('/api/job/cancel', {'job': jid})
        self.assertIn('Cancelled', self.wait(app, jid)['error'])

    def test_the_time_it_waited_counts(self):
        jobs = json.loads(self.waiting_on_disk())
        jobs[self.WAIT]['wait_from'] = time.time() - server.CHILD_WAIT + 1.0
        app = self.restart(jobs=jobs)
        self.assertIn('after 4 hours', self.wait(app, self.WAIT)['error'])
        jobs[self.WAIT]['wait_from'] = time.time() - server.CHILD_WAIT - 60  # the server was off
        app = self.restart(('idle',), jobs=jobs)
        self.assertIn('nothing changed', self.wait(app, self.WAIT, ('error',))['error'])
        self.assertEqual(self.sent(), 0, 'too late: the user has long moved on')
        until(lambda: self.pushes, 'the notification')

    def waiting_on_disk(self, **kw):
        now = time.time()
        return json.dumps({self.WAIT: dict({'kind': 'fresh', 'machine': 'desk', 'plan': {'req': {'verb': 'fresh', 'sid': SID}, 'wait_idle': True},
                                           'title': 'Lights', 'state': 'queued', 'step': 'waiting', 'created': now - 60, 'watched': 0,
                                           'wait_from': now - 60}, **kw)})

    def test_one_that_had_gone_ahead_is_never_sent_again(self):
        # stopped at each moment from the end of the wait to the computer's answer: the call may have arrived
        old, jid = self.before()
        until(lambda: old.jobs[jid].get('step') == 'waiting', 'the wait')
        seen = []
        real = old._reach

        def reach(j, name, req):
            seen.append(self.disk(old))
            return real(j, name, req)
        old._reach = reach
        self.m.script = ['idle']
        self.wait(old, jid)
        app = self.restart(('idle',), jobs=seen[0])
        j = self.wait(app, jid, ('error',))
        self.assertEqual((j['state'], self.sent()), ('error', 0))
        self.assertIn('restarted', j['error'])

    def test_one_from_a_server_before_this_or_cancelled_is_not_run(self):
        for kw in ({'wait_from': None}, {'cancel': True}, {'started': True}):
            app = self.restart(('idle',), jobs=self.waiting_on_disk(**kw))
            self.assertEqual(self.wait(app, self.WAIT, ('error',))['state'], 'error', kw)
            if not kw.get('cancel'):
                until(lambda: bool(self.pushes), 'the failure notification')
            time.sleep(0.05)  # retain the observation window for duplicate notifications
            self.assertEqual((self.sent(), len(self.pushes)), (0, 0 if kw.get('cancel') else 1), kw)

    def test_unsaved_cancel_is_not_confirmed(self):
        app, jid = self.before()
        until(lambda: app.jobs[jid].get('step') == 'waiting', 'the wait')
        try:
            with mock.patch.object(app, '_jobs_save', return_value=False), self.assertRaises(server.HttpError):
                app.post('/api/job/cancel', {'job': jid})
            self.assertFalse(app.jobs[jid].get('cancel'))
        finally:
            app.post('/api/job/cancel', {'job': jid})

    def test_a_cancel_and_a_now_are_on_disk_before_they_are_answered(self):
        app, jid = self.before()
        until(lambda: app.jobs[jid].get('step') == 'waiting', 'the wait')
        app._set = lambda *a, **k: None  # nothing else writes
        app._finish = lambda *a: None
        app.post('/api/job/cancel', {'job': jid})
        self.assertTrue(json.loads(self.disk(app))[jid]['cancel'])

    def test_it_does_not_go_when_that_cannot_be_written_down(self):
        app, jid = self.before()
        until(lambda: app.jobs[jid].get('step') == 'waiting', 'the wait')
        app._jobs_save = lambda: False
        self.m.script = ['idle']
        j = self.wait(app, jid)
        self.assertIn('nothing changed', j['error'])
        self.assertEqual(self.sent(), 0)

    def test_a_lost_one_tells_the_phone_and_ends_its_live_activity_once_notifications_work(self):
        tok = 'ab' * 32
        app = self.restart(jobs=self.waiting_on_disk(wait_from=None, step='sent', live=tok), carry_on=False)
        self.assertEqual((app.jobs[self.WAIT]['state'], self.pushes), ('error', []))
        text = self.disk(app)
        ended = []
        for _ in range(2):  # also when the server stops again before it could say so
            app = self.restart(jobs=text, carry_on=False)
            app.live_pusher = lambda t, state, end, after: ended.append((t, end, state['failed'])) or False
            app.carry_on()
            until(lambda: self.pushes and ended, 'the notification')
            self.assertEqual((self.pushes[0][0], self.pushes[0][2]), ("Start fresh didn't finish", f'/s/desk/{SID}'))
            self.assertEqual(ended.pop(), (tok, True, True))
        until(lambda: 'untold' not in app.jobs[self.WAIT] and 'live' not in app.jobs[self.WAIT], 'the end')
        app = self.restart(jobs=self.disk(app))
        time.sleep(0.05)
        self.assertEqual(self.pushes, [], 'said once')

    def test_a_launch_handed_over_after_a_long_wait_is_still_watched(self):
        app = self.restart(jobs=self.waiting_on_disk(created=time.time() - 3 * 3600, started=True, step='running', state='running',
                                                     inner='0123456789ab', inner_at=time.time() - 20))
        self.assertEqual(self.wait(app, self.WAIT)['state'], 'done')

    def test_a_copy_of_the_home_state_waits_for_nothing(self):
        # restored or moved, it may be from before the action ran
        import homestate
        d, to = Path(mkdtemp()), Path(mkdtemp())
        for n in ('cfg', 'state'):
            (d / n).mkdir()
            (to / n).mkdir()
        (d / 'state' / 'jobs.json').write_text(self.waiting_on_disk())
        homestate.pack(d / 'cfg', d / 'state', d / 'home.tar')
        homestate.stage(to / 'cfg', to / 'state', d / 'home.tar')
        homestate.swap(to / 'cfg', to / 'state')
        app = self.restart(('idle',), jobs=(to / 'state' / 'jobs.json').read_text())
        self.assertEqual((self.wait(app, self.WAIT, ('error',))['state'], self.sent()), ('error', 0))
        self.assertIn('wait_from', (d / 'state' / 'jobs.json').read_text(), 'the original is as it was')


class WaitChecksTest(unittest.TestCase):
    """#281: a waiting action asked its computer for everything every 3 seconds, for up to 4 hours."""
    wait = ServerJobTest.wait

    def setUp(self):
        self.now, self.at = [1_800_000_000.0], {}  # `at`: what happens at which second of the wait
        self.t0 = self.now[0]
        self.m = Working(['live'])
        st = Path(mkdtemp())
        self.app = job_app(fleet.Fleet(MACH, self.m, clock=lambda: self.now[0]), state_dir=st, web_dir=st, clock=lambda: self.now[0],
                              sleep=self.sleep, poll_every=3, retry_waits=(0, 0))
        self.app._refresh_soon = self.app._poll_soon = lambda *a, **k: None
        self.app.fleet.poll()
        self.m.calls.clear()

    def sleep(self, s):
        for t in [t for t in self.at if self.t0 + t <= self.now[0]]:
            self.at.pop(t, lambda: None)()
        self.now[0] += s
        time.sleep(0)

    def count(self, verb):
        with self.m.lock:
            return sum(1 for c in self.m.calls if c['verb'] == verb)

    def order(self, verb='stop'):
        return self.app.post('/api/action', {'machine': 'desk', 'verb': verb, 'sid': SID, 'when': 'idle'})['job']

    def ping(self, why='stop'):
        self.app.post('/api/event', {'event': 'ping', 'machine': 'desk', 'session_id': SID, 'why': why})

    def test_an_hour_of_waiting_asks_about_once_a_minute(self):
        self.at[3600] = lambda: self.m.script.__setitem__(slice(None), ['idle'])
        self.assertEqual(self.wait(self.app, self.order())['state'], 'done')
        self.assertLessEqual(self.count('busy'), 65)
        self.assertLessEqual(self.count('list'), 65)
        self.assertGreaterEqual(self.count('busy'), 55, 'the slow check is still made')

    def test_the_normal_poll_is_enough_for_the_list(self):
        for t in range(20, 3600, 20):
            self.at[t] = self.app.fleet.poll
        polls = len(self.at) * len(MACH)
        self.at[3600] = lambda: self.m.script.__setitem__(slice(None), ['idle'])
        self.wait(self.app, self.order())
        self.assertLessEqual(self.count('list'), polls + 2)

    def test_two_that_wait_on_one_computer_share_the_list(self):
        self.at[3600] = lambda: self.m.script.__setitem__(slice(None), ['idle'])
        a, b = self.order(), self.order('fresh')
        self.wait(self.app, a), self.wait(self.app, b)
        self.assertLessEqual(self.count('list'), 70)
        self.assertLessEqual(self.count('busy'), 70)

    def test_it_goes_a_few_seconds_after_the_reply_ends(self):
        def ends():
            self.m.script = ['live', 'idle']  # the hook runs a moment before Claude is done
            self.ping()
            self.ended = self.now[0]
        self.at[100] = ends
        self.wait(self.app, self.order())
        went = self.now[0] - self.ended
        self.assertLessEqual(went, 10)

    def test_a_computer_whose_hooks_say_nothing_is_seen_by_its_list(self):
        def ends():
            self.m.script = ['idle']
            self.app.fleet.state['desk']['sessions'][0]['status'] = 'idle'
            self.ended = self.now[0]
        self.app.fleet.state['desk']['sessions'][0]['status'] = 'busy'
        self.app.fleet.poll_one = lambda name: None
        self.at[100] = ends
        self.wait(self.app, self.order())
        self.assertLessEqual(self.now[0] - self.ended, 5)

    def test_cancel_and_now_do_not_wait_for_the_next_check(self):
        for what in ('cancel', 'now'):
            with self.subTest(what):
                self.setUp()

                def act():
                    self.acted = self.now[0]
                    if what == 'cancel':
                        self.app.post('/api/job/cancel', {'job': jid[0]})
                    else:
                        self.app.post('/api/action', {'machine': 'desk', 'verb': 'fresh', 'sid': SID, 'when': 'now'})
                    self.asked = self.count('busy')
                self.at[100], jid = act, [None]
                hold, real = threading.Event(), self.app._drive
                self.app._drive = lambda j: (hold.wait(5), real(j))
                jid[0] = self.order('fresh')
                hold.set()
                self.assertEqual(self.wait(self.app, jid[0])['state'], 'error' if what == 'cancel' else 'done')
                self.assertEqual(self.count('busy'), self.asked)


class RecoverTest(unittest.TestCase):
    make, wait = ServerJobTest.make, ServerJobTest.wait

    """Audit, server 8: a jobs.json that is not what the server wrote stopped it from starting at all."""
    def test_a_jobs_file_that_is_not_jobs_is_put_aside(self):
        for text in ('[]', '{"s-aaaaaaaaaaaa": null}', '"x"', '{"s-aaaaaaaaaaaa": {"kind": "fresh"}}', '{"s-a": {"kind": 7, "machine": "desk"}}',
                     '{"s-aaaaaaaaaaaa": {"kind": "fresh", "machine": "desk", "plan": 4}}', '{not json'):
            st = Path(mkdtemp())
            (st / 'jobs.json').write_text(text)
            app = self.make(state=st)
            self.assertEqual(app.jobs, {}, text)
            self.assertEqual([p.read_text() for p in st.glob('jobs.json.bad-*')], [text])
            r = app.post('/api/action', {'machine': 'desk', 'verb': 'resume', 'sid': SID})  # and it works from there
            self.assertEqual(self.wait(app, r['job'])['state'], 'done')

    def test_what_can_be_read_is_kept(self):
        st, now = Path(mkdtemp()), time.time()
        good = {'kind': 'fresh', 'machine': 'desk', 'plan': {'req': {'verb': 'fresh', 'sid': SID}}, 'title': 'Lights',
                'state': 'running', 'step': 'running', 'created': now - 30, 'watched': 0, 'inner': '0123456789ab'}
        (st / 'jobs.json').write_text(json.dumps({'s-aaaaaaaaaaaa': good, 's-bbbbbbbbbbbb': None, 's-cccccccccccc': {'kind': 'start', 'machine': 'desk', 'created': 'x', 'inner': 5, 'state': 'running'}}))
        app = self.make(state=st)
        self.assertEqual(self.wait(app, 's-aaaaaaaaaaaa')['state'], 'done')
        self.assertNotIn('s-bbbbbbbbbbbb', app.jobs)
        self.assertEqual(app.jobs['s-cccccccccccc']['state'], 'error')

    def test_a_continue_found_running_after_a_restart_still_retires_the_old_chat(self):
        # Audit, server 16: both the old chat and the continued one stayed on the board.
        st, now = Path(mkdtemp()), time.time()
        (st / 'jobs.json').write_text(json.dumps({'s-aaaaaaaaaaaa': {
            'kind': 'continue', 'machine': 'tower', 'plan': {'src': 'desk', 'sid': SID, 'dst': 'tower', 'folder': 'moved'},
            'title': 'Lights', 'state': 'running', 'step': 'running', 'created': now - 30, 'watched': 0, 'inner': '0123456789ab'}}))
        app = self.make(state=st)
        self.assertEqual(self.wait(app, 's-aaaaaaaaaaaa')['state'], 'done')
        until(lambda: any(c['verb'] == 'supersede' for c in self.m.calls), 'the old chat is retired')
        mark, = [c for c in self.m.calls if c['verb'] == 'supersede']
        self.assertEqual((mark['sid'], mark['by']), (SID, {'machine': 'tower', 'sid': self.m.result['sid']}))

    UNCHECKED = {'url': None, 'name': 'tA (fresh)', 'sid': None, 'bg_id': 'abcd1234', 'unchecked': True,
                 'note': "Started, but Switchboard couldn't check that it's running."}

    def test_a_launch_that_could_not_be_checked_says_so(self):
        app = self.make()
        self.m.result = dict(self.UNCHECKED)
        r = unwatched_fresh(app)
        self.wait(app, r['job'])
        self.assertTrue(app.job("server", r["job"])["unchecked"])
        activity = app.live_state(app.jobs[r['job']])
        self.assertTrue(activity['unchecked'])
        self.assertIn('Check Chats', activity['step'])
        self.assertIn("couldn't check", app.jobs[r['job']]['note'])
        (title, body, _), = self.pushes
        self.assertNotEqual(title, 'Fresh chat ready')
        self.assertIn("couldn't check", body)

    def test_a_continue_that_could_not_be_checked_leaves_the_old_chat_on_the_board(self):
        app = self.make()
        self.m.result = dict(self.UNCHECKED)
        r = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved'})
        self.assertEqual(self.wait(app, r['job'])['state'], 'done')
        self.assertEqual([c for c in self.m.calls if c['verb'] == 'supersede'], [])
        st, now = Path(mkdtemp()), time.time()  # the same when the server restarted meanwhile
        (st / 'jobs.json').write_text(json.dumps({'s-aaaaaaaaaaaa': {
            'kind': 'continue', 'machine': 'tower', 'plan': {'src': 'desk', 'sid': SID, 'dst': 'tower', 'folder': 'moved'},
            'title': 'Lights', 'state': 'running', 'step': 'running', 'created': now - 30, 'watched': 0, 'inner': '0123456789ab'}}))
        m = Machine()
        m.result = dict(self.UNCHECKED)
        app = self.make(m, state=st)
        self.assertEqual(self.wait(app, 's-aaaaaaaaaaaa')['state'], 'done')
        self.assertEqual([c for c in self.m.calls if c['verb'] == 'supersede'], [])


class SshWordsTest(unittest.TestCase):
    """ssh's last line decides whether a send may have arrived (never sent twice) or never left (tried again)."""
    def test_a_hello_that_failed_never_left(self):
        for msg in ('kex_exchange_identification: Connection closed by remote host',
                    'kex_exchange_identification: read: Connection reset by peer',
                    'ssh_exchange_identification: Connection closed by remote host',
                    'Connection timed out during banner exchange',
                    'ssh: connect to host x port 22: No route to host'):
            self.assertFalse(fleet.ssh_midway(msg), msg)

    def test_a_session_that_went_away_may_have_delivered(self):
        for msg in ('Connection to x closed by remote host.', 'client_loop: send disconnect: Broken pipe',
                    'Timeout, server x not responding.', 'Connection reset by 10.0.0.2 port 22',
                    'Read from remote host x: Connection timed out', 'words nobody knows', 'ssh exited 255'):
            self.assertTrue(fleet.ssh_midway(msg), msg)

    def test_an_exit_that_is_not_sshs_own_is_from_the_helper_there(self):
        cases = (
            # OpenSSH 8.2 wording (surely never arrived)
            (255, 'OpenSSH_8.2p1 Ubuntu-4ubuntu0.11\ndebug1: Connecting to x [10.0.0.2] port 22.\nssh: connect to host x port 22: No route to host\n', '', False),
            (255, 'OpenSSH_8.2p1\ndebug1: Connection established.\nkex_exchange_identification: Connection closed by remote host\n', '', False),
            # OpenSSH 9.6 adds a final Connection closed line after kex failure (still surely never arrived)
            (255, 'OpenSSH_9.6p1 Ubuntu-3ubuntu13\ndebug1: Connecting to x [10.0.0.2] port 22.\ndebug1: Connection established.\nkex_exchange_identification: Connection closed by remote host\nConnection closed by UNKNOWN port 65535\n', '', False),
            # Dead shared ControlMaster connection (may have arrived)
            (255, 'OpenSSH_9.6p1\ndebug1: auto-mux: Trying existing master\nmux_client_request_session: read from master failed: Broken pipe\n', '', True),
            (255, 'OpenSSH_9.6p1\ndebug1: auto-mux: Trying existing master\nControl socket connect(/tmp/mux): Connection refused\n', 'ssh: connect to host fake port 22: No route to host', True),
            # Remote exit 255 printing ssh-like words on remote stderr (remote stderr is ignored; -E log shows session ran)
            (255, 'OpenSSH_9.6p1\ndebug1: Authentication succeeded (publickey).\ndebug1: Entering interactive session.\ndebug1: Exit status 255\n', 'ssh: connect to host inner port 22: No route to host', True),
            # Remote exit 127 (command ran or remote shell failed after connecting; never treated as surely unsent)
            (127, 'OpenSSH_9.6p1\ndebug1: Authentication succeeded (publickey).\ndebug1: Entering interactive session.\ndebug1: Exit status 127\n', 'python3: command not found', True),
            # Ordinary helper errors / midway disconnects
            (1, 'debug1: Entering interactive session.\ndebug1: Exit status 1\n', 'Traceback: boom', True),
            (137, '', '', True),
            (-9, '', '', True),
            (255, 'client_loop: Broken pipe\n', '', True),
        )
        for code, ssh_log, stderr, maybe in cases:
            seen_argv = []

            def run(argv, *a, **k):
                seen_argv.append(list(argv))
                self.assertIn('-E', argv)
                self.assertIn('LogLevel=VERBOSE', argv)
                Path(argv[argv.index('-E') + 1]).write_text(ssh_log, encoding='utf-8')
                return mock.Mock(stdout='', stderr=stderr, returncode=code)

            with self.subTest(code=code, ssh_log=ssh_log[:40]), mock.patch.object(fleet.subprocess, 'run', run), \
                    self.assertRaises(OSError) as e:
                fleet.ssh_transport('me@x', {'verb': 'start'}, 5)
            self.assertEqual(isinstance(e.exception, fleet.MaybeDelivered), maybe, (code, ssh_log, stderr))
            self.assertFalse(Path(seen_argv[0][seen_argv[0].index('-E') + 1]).exists(), 'temp -E log is removed')


class QuietJobTest(unittest.TestCase):
    """A job with nothing new to say is not written down again (#256)."""
    make = ServerJobTest.make

    def quiet(self):
        app = self.make()
        self.now, self.saves, put = 1000.0, [], server.durable.put
        app.clock = lambda: self.now
        app.poll_every = 3
        app.jobs.update({f's-{n}': {'id': f's-{n}', 'state': 'queued', 'step': 'sent', 'created': 1000.0} for n in range(100)})

        def counted(path, *a, **k):
            if Path(path).name == 'jobs.json':
                self.saves.append(1)
            return put(path, *a, **k)
        p = mock.patch.object(server.durable, 'put', counted)
        p.start()
        self.addCleanup(p.stop)
        return app

    def disk(self):
        return json.loads((self.state / 'jobs.json').read_text())

    def test_a_hundred_jobs_waiting_an_hour_are_saved_only_when_something_changes(self):
        app = self.quiet()
        looks = [0]
        for jid in list(app.jobs):
            began, last = self.now, [None]

            def call(name, req, timeout=0):
                looks[0] += 1
                if last[0]:
                    self.assertEqual(self.disk()[jid]['step'], last[0], 'a change is on the disk before the next look')
                t = self.now - began
                last[0] = 'queued' if t < 3600 else 'running'
                return {'state': 'done' if t > 3620 else last[0]}
            app._call, app.sleep = call, lambda s: setattr(self, 'now', self.now + s)
            before = len(self.saves)
            with mock.patch.object(server, 'WATCH_FOR', 7200):
                self.assertEqual(app._watch(jid, 'desk', 'x')['state'], 'done')
            self.assertEqual(len(self.saves) - before, 2, 'queued, then running')
        self.assertGreater(looks[0], 100 * 1000)

    def test_a_save_that_failed_is_tried_again_though_nothing_changed(self):
        app = self.quiet()
        with mock.patch.object(server.durable, 'put', side_effect=OSError('disk full')):
            app._set('s-1', step='queued')
        app._set('s-1', step='queued')
        self.assertEqual(self.disk()['s-1']['step'], 'queued')
        app._set('s-1', step='queued')
        self.assertEqual(len(self.saves), 1)

    def test_a_live_activity_token_is_saved_at_once(self):
        app = self.quiet()
        app._live = lambda jid: None
        app.post('/api/live', {'job': 's-1', 'token': 'ab' * 32})
        self.assertEqual(self.disk()['s-1']['live'], 'ab' * 32)


if __name__ == '__main__':
    unittest.main()
