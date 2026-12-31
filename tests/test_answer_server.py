"""The server's side of answering a chat (#159): it passes answers on, sends messages and stops turns."""
import json, threading, time, unittest, urllib.error, urllib.request
from tests.test_server import sess
from tests.test_server_jobs import Machine, ServerJobTest, SID
import features, fleet, server

QID = 'q-' + 'a' * 32
APP = 'Mozilla/5.0 SwitchboardApp/1'


class Chat(Machine):
    def __init__(self, **row):
        super().__init__()
        self.row, self.features, self.said = row, ['answer', 'relaunch', 'busy'], {}

    def __call__(self, target, req, timeout):
        r = super().__call__(target, req, timeout)
        if req['verb'] == 'list':
            return dict(r, features=self.features, sessions=[sess(SID, title='Lights', **self.row)])
        if req['verb'] == 'busy':
            return dict({'ok': True, 'live': False, 'subagents': [], 'commands': [], 'replying': False, 'pending': [], 'summary': ''},
                        **self.said.get('busy', {}))
        return dict(r, **self.said.get(req['verb'], {}))

    def got(self, verb):
        return [c for c in self.calls if c['verb'] == verb]


class AnswerServerTest(unittest.TestCase):
    make, wait = ServerJobTest.make, ServerJobTest.wait

    def chat(self, **row):
        app = self.make(Chat(**dict({'kind': 'background', 'status': 'idle'}, **row)))
        app._poll_soon = lambda *a, **k: None
        return app

    def fails(self, code, *a, **k):
        with self.assertRaises(server.HttpError) as e:
            a[0].post(*a[1:], **k)
        self.assertEqual(e.exception.code, code)
        return str(e.exception)

    def test_asks_and_model_validation_skip_other_chats(self):
        from unittest import mock
        app = self.chat(status='busy')
        with mock.patch.object(app.fleet, '_live', wraps=app.fleet._live) as live:
            app.fleet.state['desk']['sessions'].extend(sess(f'other{i}') for i in range(999))
            self.assertTrue(app.get(f'/api/asks/desk/{SID}')['ok'])
            self.assertTrue(app.model_ok(None))
            app.reported()
            self.assertEqual(live.call_count, 1)

    def test_one_machine_keeps_offline_controls_and_leaves_unknown_to_the_helper(self):
        app = self.chat(agent='codex')
        state = app.fleet.state['desk']
        state['online'] = False
        body = dict(machine='desk', sid=SID)
        with self.assertRaises(server.HttpError) as denied:
            app._answerable(body)
        self.assertEqual(denied.exception.code, 409)
        with self.assertRaises(server.HttpError) as offline:
            app.post('/api/message', dict(body, text='Next', id='message-a', wake=True), APP)
        self.assertEqual(offline.exception.extra['kind'], 'computer_offline')
        self.assertFalse(self.m.got('resume'))
        state['replaced'], state['sessions'] = state['sessions'], []
        self.assertEqual(app._answerable(body), ('desk', SID))
        state['replaced'] = []
        self.assertEqual(app._answerable(body), ('desk', SID))
        self.assertEqual(app.reported(), (server.models_mod.reported_names(app.fleet.snapshot()['machines']),
                                         server.models_mod.reported_efforts(app.fleet.snapshot()['machines'])))

    def test_phone_retries_during_first_poll_after_restart(self):
        app = self.chat(agent='codex')
        ready = app.fleet.state['desk']
        app.fleet.state['desk'] = app.fleet._blank()
        body = dict(machine='desk', sid=SID, text='Next', id='first-poll', wake=True)
        with self.assertRaises(server.HttpError) as offline:
            app.post('/api/message', body, APP)
        self.assertEqual(offline.exception.code, 503)
        self.assertEqual(offline.exception.extra, dict(before_send=True, kind='computer_offline'))
        self.assertFalse(self.m.got('resume'))
        app.fleet.state['desk'] = ready
        job = app.post('/api/message', body, APP)['job']
        self.assertEqual(app.post('/api/message', body, APP)['job'], job)
        self.wait(app, job)
        self.assertEqual(len(self.m.got('resume')), 1)

    def test_an_answer_goes_on_with_its_id_and_who_sent_it(self):
        app = self.chat(status='waiting', asks=[{'id': QID}])
        row = next(s for m in app.sessions()['machines'] for s in m['sessions'] if s['sid'] == SID)
        self.assertEqual(row['asks'], [{'id': QID}])
        body = {'machine': 'desk', 'sid': SID, 'id': QID, 'choice': 'deny', 'message': 'no', 'device': ' My\nphone ', 'by': {'app': 'x'}, 'verb': 'stop'}
        app.post('/api/answer', body, APP, peer='192.0.2.7')
        self.assertEqual(self.m.got('answer'), [{'verb': 'answer', 'sid': SID, 'id': QID, 'choice': 'deny', 'message': 'no',
                                                 'by': {'app': 'iPhone', 'device': 'My phone', 'from': '192.0.2.7'}}])
        self.assertTrue(app.get(f'/api/asks/desk/{SID}')['ok'])
        for bad in ({'id': None}, {'choice': None}, {'id': 5}, {'sid': '../x'}, {'machine': 'nope'}):
            self.fails(400, app, '/api/answer', dict(body, **bad))
        self.m.said['answer'] = {'ok': False, 'error': "That isn't open anymore, so nothing was sent."}
        self.assertIn("isn't open", self.fails(400, app, '/api/answer', body))

    def test_a_card_from_an_older_helper_carries_no_keys_and_no_command(self):
        keys = 'Go on.\x1b[201~\x15!pwd\x9b0m\ra\tb\nc'
        clean = 'Go on.[201~!pwd0m\na\tb\nc'
        for bad in ('!pwd', '\x1b!pwd', '\r!pwd', '\x9b!pwd', '\u200b!pwd'):
            app = self.chat(agent='codex', ask={'kind': 'choose', 'summary': 'Pick', 'options': [{'label': 'Look', 'reply': bad}, {'label': 'Go', 'reply': keys}],
                                                'done_reply': bad, 'fix': {'action': 'x', 'alt_reply': bad}, 'questions': [{'q': 'Which?', 'options': [keys]}]})
            row = next(s for m in app.sessions()['machines'] for s in m['sessions'] if s['sid'] == SID)
            a = row['ask']
            self.assertEqual([o['reply'] for o in a['options']], [clean], ascii(bad))
            self.assertEqual((a['done_reply'], a['fix'], a['questions'][0]['options']), ('Done.', {'action': 'x'}, [clean]))
            self.assertIn('would run it as a command: !pwd)', a['summary'])
        fine = {'kind': 'choose', 'summary': 'Pick', 'options': [{'label': 'Go on!', 'reply': 'Go on!'}]}
        self.assertEqual(fleet.clean_ask(fine), fine)
        self.assertIsNone(fleet.clean_ask('text'))
        self.assertEqual(features.clean_note({'kind': 'asked', 'text': 'x', 'ask': {'kind': 'open', 'done_reply': keys}}, 1)['ask']['done_reply'], clean)

    def test_a_message_carries_no_keys(self):
        app = self.chat(status='stopped')
        r = app.post('/api/message', {'machine': 'desk', 'sid': SID, 'text': 'one\r\ntwo\rthree\tx\x1b[201~\x15!pwd\x9b'}, APP)
        self.wait(app, r['job'])
        sent = next(json.dumps(c) for c in self.m.calls if 'three' in json.dumps(c))
        self.assertIn(json.dumps('one\ntwo\nthree\tx[201~!pwd'), sent)
        self.fails(400, app, '/api/message', {'machine': 'desk', 'sid': SID, 'text': '\x1b'})

    def test_a_message_for_a_chats_old_id_goes_to_the_chat_that_took_its_place(self):
        app = self.chat(status='stopped')
        old, older = 'aaaaaaaa-0000-4000-8000-000000000001', 'aaaaaaaa-0000-4000-8000-000000000002'
        app.fleet.state['desk']['replaced'] = [sess(old, by={'machine': 'desk', 'sid': SID}), sess(older, by={'machine': 'desk', 'sid': old})]
        self.assertEqual(app._goes_on('desk', older), ('desk', SID))
        body = {'machine': 'desk', 'sid': older, 'text': 'For the old id', 'id': 'message-old'}
        r = app.post('/api/message', body, APP)
        self.wait(app, r['job'])
        self.assertEqual([c['sid'] for c in self.m.got('resume')], [SID])
        for sid in (older, SID):  # sent again, under either id: still one message
            self.assertEqual(app.post('/api/message', dict(body, sid=sid), APP)['job'], r['job'])
            self.assertEqual(app.post('/api/message_receipt', {'machine': 'desk', 'sid': sid, 'id': 'message-old'}, APP)['job'], r['job'])
        app.fleet.state['desk']['replaced'] = [sess(old, by={'machine': 'desk', 'sid': older}), sess(older, by={'machine': 'desk', 'sid': old})]
        self.assertIn(app._goes_on('desk', old)[1], (old, older))  # a circle ends
        self.assertEqual(app._goes_on('gone', old), ('gone', old))

    def moved(self, new):
        """A chat whose computer has already resumed it under `new`, before the server's next list says so."""
        app = self.chat(status='idle')
        m, call = self.m, type(self.m).__call__

        def moves(target, req, timeout):
            r = call(m, target, req, timeout)
            resumed = [c['sid'] for c in m.got('resume')]
            if req['verb'] == 'list' and resumed:
                r['sessions'] = [dict(r['sessions'][0], sid=new, launch={'flags': [], 'model': 'opus'})]
                r['replaced'] = [sess(SID, by={'machine': 'desk', 'sid': new})]
            if req['verb'] == 'job' and resumed[-1:] == [SID]:
                return {'ok': True, 'state': 'error', 'unstarted': True, 'before_send': True, 'moved': {'machine': 'desk', 'sid': new},
                        'error': 'This chat has moved. Open its latest copy.'}
            return r
        app.fleet.transport = moves
        return app

    def test_a_message_to_an_id_the_server_does_not_know_is_old_goes_on_to_the_new_chat(self):
        new = 'bbbbbbbb-0000-4000-8000-000000000001'
        app = self.moved(new)
        body = {'machine': 'desk', 'sid': SID, 'text': 'Right after the restart', 'id': 'message-moved'}
        self.assertEqual(app._goes_on('desk', SID), ('desk', SID))  # the list the server has is from before
        r = app.post('/api/message', body, APP)
        job = self.wait(app, r['job'])
        self.assertEqual(job['state'], 'done', job)
        self.assertEqual([(c['sid'], c['prompt']) for c in self.m.got('resume')], [(SID, body['text']), (new, body['text'])])
        app.fleet.state['desk']['replaced'] = []  # sent again under either id, also with no row left for the old one
        for sid in (SID, new):
            self.assertEqual(app.post('/api/message', dict(body, sid=sid), APP)['job'], r['job'])
            self.assertEqual(app.post('/api/message_receipt', {'machine': 'desk', 'sid': sid, 'id': body['id']}, APP)['job'], r['job'])
        self.assertEqual(len(self.m.got('resume')), 2)

    def test_what_switchboard_sends_by_itself_does_not_follow_a_moved_chat(self):
        app = self.moved('bbbbbbbb-0000-4000-8000-000000000001')
        r = app.message({'machine': 'desk', 'sid': SID, 'text': 'A report', 'when': 'idle'}, 'subchat', '')
        self.assertIn('This chat has moved', self.wait(app, r['job'])['error'])
        self.assertEqual([c['sid'] for c in self.m.got('resume')], [SID])

    def test_an_older_helper_or_a_codex_chat_is_refused(self):
        app = self.chat(agent='codex')
        for path in ('/api/answer', '/api/interrupt'):
            self.assertIn('Codex', self.fails(409, app, path, {'machine': 'desk', 'sid': SID}))
        # An idle Codex chat accepts messages
        body = {'machine': 'desk', 'sid': SID, 'text': 'Keep going', 'id': 'message-1'}
        r = app.post('/api/message', body, APP)
        self.assertTrue(r['ok'])
        self.assertEqual(app.post('/api/message', body, APP)['job'], r['job'])
        self.fails(409, app, '/api/message', dict(body, text='Another request'), APP)
        app.fleet.state['desk']['features'] = []
        self.assertIn('Update Switchboard', self.fails(409, app, '/api/answer', {'machine': 'desk', 'sid': SID}))

    def test_disabled_answer_and_replayed_native_approval_never_reach_a_chat(self):
        for agent, controls in [('claude', []), ('codex', ['answer', 'interrupt'])]:
            app = self.chat(agent=agent, status='waiting', asks=[{'id': QID}])
            app.fleet.state['desk']['agent_features'] = {agent: controls}
            for key in (QID, QID, 'old-request'):
                self.fails(409, app, '/api/answer', {'machine': 'desk', 'sid': SID, 'id': key, 'choice': 'allow'}, APP)
            self.fails(409, app, '/api/message', {'machine': 'desk', 'sid': SID, 'text': 'yes', 'id': 'message-1'}, APP)
            for verb in ('answer', 'resume', 'asks'):
                self.assertFalse(self.m.got(verb))

    def test_a_waiting_codex_prompt_never_becomes_a_new_turn(self):
        app = self.chat(agent='codex', status='waiting')
        for _ in range(2):
            self.assertIn('Terminal', self.fails(409, app, '/api/message',
                          {'machine': 'desk', 'sid': SID, 'text': 'yes', 'id': 'message-1'}, APP))
        for verb in ('resume', 'asks', 'answer'):
            self.assertFalse(self.m.got(verb))

    def test_a_fresh_codex_wait_ping_blocks_messages_before_the_next_poll(self):
        app = self.chat(agent='codex', status='idle')
        app.ping({'machine': 'desk', 'session_id': SID, 'why': 'wait', 'kind': 'permission_prompt'})
        self.assertIn('Terminal', self.fails(409, app, '/api/message',
                      {'machine': 'desk', 'sid': SID, 'text': 'yes', 'id': 'message-2'}, APP))
        self.assertFalse(self.m.got('resume'))

    def test_personal_send_wakes_with_whole_chat_and_passes_cold_guard(self):
        for ua in (APP, 'SwitchboardDesktop/1'):
            app = self.chat(status='stopped')
            body = dict(machine='desk', sid=SID, text='Keep going', id='message-1', wake=True)
            receipt = app.post('/api/message', body, ua)
            self.assertEqual(self.wait(app, receipt['job'])['state'], 'done')
            req, = self.m.got('resume')
            self.assertEqual((req['sid'], req['prompt'], req['agreed'], req['cut']), (SID, 'Keep going', True, False))
            app.fleet.state['desk']['online'] = False
            self.assertEqual(app.post('/api/message', body, ua)['job'], receipt['job'])
            self.fails(503, app, '/api/message', dict(body, id='message-2'), ua)

    def test_personal_receipt_survives_normal_job_cleanup(self):
        app = self.chat()
        body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.wait(app, job)
        now = app.clock() + 22 * 3600
        app.clock = lambda: now
        app.feat.told_since = lambda: 0
        with app.jobs_lock:
            self.assertTrue(app._jobs_save())
        self.assertEqual(app.post('/api/message', body, APP)['job'], job)
        self.assertEqual(len(self.m.got('resume')), 1)

    def test_personal_receipt_read_only_and_after_move(self):
        app = self.chat()
        key = dict(machine='desk', sid=SID, id='message-1')
        self.fails(404, app, '/api/message_receipt', key, APP)
        body = dict(key, text='One', wake=True)
        ticket = app.post('/api/message', body, APP)
        job = ticket['job']
        self.wait(app, job)
        self.assertEqual(app.post('/api/message_receipt', key, APP)['job'], job)
        self.fails(404, app, '/api/message_receipt', dict(key, sid='other'), APP)
        from unittest import mock
        moved = dict(body, machine='work', sid='bb' + SID[2:])
        with mock.patch.dict(app.fleet.machines, work=app.fleet.machines['desk']):
            self.assertEqual(app.post('/api/message', moved, 'SwitchboardAndroid/1')['job'], job)
            self.fails(409, app, '/api/message', dict(moved, text='Other'), APP)
        self.assertEqual(len(self.m.got('resume')), 1)
        reopened = self.make(Chat(kind='background', status='idle'), state=self.state)
        self.assertEqual(reopened.post('/api/message', body, APP)['job'], job)
        self.assertFalse(self.m.got('resume'))

    def test_unclear_send_survives_new_helper_and_model(self):
        app = self.busy_chat()
        self.m.said['busy_send'] = dict(delivery='unclear')
        body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.assertTrue(self.wait(app, job)['maybe_sent'])
        self.assertEqual(len(self.m.got('busy_send')), 1)
        reopened = self.make(Chat(kind='background', status='idle', model='other'), state=self.state)
        self.assertEqual(reopened.post('/api/message', body, APP)['job'], job)
        self.assertFalse(self.m.got('busy_send') or self.m.got('resume'))

    def test_restart_either_side_of_dispatch_marker(self):
        for dispatched in (False, True):
            app = self.chat()
            app._drive = lambda jid: None
            body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
            job = app.post('/api/message', body, APP)['job']
            if dispatched:
                self.assertTrue(app._set(job, out=app.clock(), started=True))
            reopened = self.make(self.m, state=self.state)
            self.assertEqual(reopened.post('/api/message', body, APP)['job'], job)
            if dispatched:
                self.assertEqual(reopened.jobs[job]['state'], 'error')
                self.assertTrue(reopened.jobs[job]['maybe_sent'])
            else:
                self.assertEqual(self.wait(reopened, job)['state'], 'done')
            self.assertEqual(len(self.m.got('resume')), 0 if dispatched else 1)

    def busy_chat(self):
        app = self.chat(status='busy')
        self.m.features.append('busy_send')
        app.fleet.poll()
        self.m.said['busy'] = dict(status='busy', replying=True, live=True)
        return app

    def test_personal_send_passes_deferred_message_then_both_arrive(self):
        app = self.busy_chat()
        self.m.features.append('wait_awake')
        app.fleet.poll()
        self.m.said['busy_send'] = dict(delivery='sent')
        body = dict(machine='desk', sid=SID, text='Later', id='message-a', wake=False, when='idle')
        first = app.post('/api/message', body, APP)['job']
        second = app.post('/api/message', dict(body, text='Now', id='message-b', wake=True), APP)['job']
        self.assertEqual(self.wait(app, second)['state'], 'done')
        self.assertEqual([r['text'] for r in self.m.got('busy_send')], ['Now'])
        self.assertFalse(self.m.got('resume'))
        self.m.row['status'] = 'idle'
        self.m.said['busy'] = dict(status='idle', live=False)
        app.fleet.poll()
        self.assertEqual(self.wait(app, first)['state'], 'done')
        self.assertEqual([r['prompt'] for r in self.m.got('resume')], ['Later'])

    def test_restart_repairs_the_old_deferred_order(self):
        app = self.busy_chat()
        self.m.features.append('wait_awake')
        app.fleet.poll()
        app._drive = lambda jid: None
        body = dict(machine='desk', sid=SID, text='Later', id='message-a', wake=False, when='idle')
        first = app.post('/api/message', body, APP)['job']
        second = app.post('/api/message', dict(body, text='Now', id='message-b', wake=True), APP)['job']
        with app.jobs_lock:
            app.jobs[first]['plan'].pop('after_messages', None)
            app.jobs[second]['plan']['after_messages'] = [first]
            self.assertTrue(app._jobs_save())
        self.m.said['busy_send'] = dict(delivery='sent')
        reopened = self.make(self.m, state=self.state)
        self.assertEqual(self.wait(reopened, second)['state'], 'done')
        self.assertEqual([r['text'] for r in self.m.got('busy_send')], ['Now'])
        self.m.row['status'] = 'idle'
        self.m.said['busy'] = dict(status='idle', live=False)
        reopened.fleet.poll()
        self.assertEqual(self.wait(reopened, first)['state'], 'done')

    def test_definite_disconnect_after_idle_does_not_lose_the_send(self):
        app = self.chat()
        call, attempts = app._call, []
        def offline(name, req, **kw):
            if req['verb'] == 'resume':
                attempts.append(req)
                if len(attempts) <= len(app.retry_waits) + 1:
                    raise server.HttpError(502, 'Offline')
            return call(name, req, **kw)
        app._call = offline
        body = dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertEqual(len(self.m.got('resume')), 1)

    def test_watcher_never_needs_to_exit_for_a_message(self):
        for status in ('idle', 'busy'):
            app = self.chat(status=status)
            self.m.features.extend(['busy_send', 'idle_send'])
            app.fleet.poll()
            self.m.said['busy'] = dict(status=status, live=True, commands=['watch'])
            self.m.said['busy_send'] = dict(delivery='sent')
            body = dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True)
            job = app.post('/api/message', body, APP)['job']
            self.assertEqual(self.wait(app, job)['state'], 'done')
            self.assertEqual(len(self.m.got('busy_send')), 1)
            self.assertFalse(self.m.got('resume') or self.m.got('stop'))

    def test_resume_race_attaches_once_without_resuming_again(self):
        app = self.chat()
        self.m.features.append('busy_send')
        app.fleet.poll()
        self.m.said['busy_send'] = dict(delivery='sent')
        call, attempts = app._call, []
        def race(name, req, **kw):
            if req['verb'] == 'resume':
                attempts.append(req)
                self.m.row['status'] = 'busy'
                self.m.said['busy'] = dict(status='busy', live=True, replying=True)
                app.fleet.poll()
                return dict(ok=True, still_busy=True, before_send=True)
            return call(name, req, **kw)
        app._call = race
        body = dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertEqual((len(attempts), len(self.m.got('busy_send'))), (1, 1))

    def test_only_a_proven_unstarted_launch_can_go_to_the_running_turn(self):
        for proven in (True, False):
            app = self.chat()
            self.m.features.append('busy_send')
            app.fleet.poll()
            self.m.said['busy_send'] = dict(delivery='sent')
            def result(*args):
                self.m.row['status'] = 'busy'
                self.m.said['busy'] = dict(status='busy', live=True, replying=True)
                app.fleet.poll()
                return dict(state='error', still_busy=True, before_send=True, unstarted=proven)
            app._watch = result
            body = dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True)
            job = app.post('/api/message', body, APP)['job']
            self.assertEqual(self.wait(app, job)['state'], 'done' if proven else 'error')
            self.assertEqual(len(self.m.got('resume')), 1)
            self.assertEqual(len(self.m.got('busy_send')), int(proven))

    def test_personal_message_survives_long_loss_of_busy_checks(self):
        app = self.chat()
        now, checks = [time.time()], []
        app.clock = lambda: now[0]
        def busy(*args):
            checks.append(1)
            if len(checks) < 4:
                return dict(unknown=True, live=True)
            return dict(live=False)
        app._waiting_busy = busy
        app._wait_on = lambda *args: now.__setitem__(0, now[0] + server.RELAUNCH_WAIT + 1)
        body = dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertEqual(len(self.m.got('resume')), 1)

    def test_two_busy_messages_reach_the_turn_in_order(self):
        app = self.busy_chat()
        entered, release = threading.Event(), threading.Event()
        call = app._call

        def send(name, req, **kw):
            if req['verb'] == 'busy_send' and req['text'] == 'One':
                entered.set()
                release.wait(5)
            return call(name, req, **kw)

        app._call = send
        self.m.said['busy_send'] = dict(delivery='sent')
        body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
        first = app.post('/api/message', body, APP)['job']
        try:
            self.assertTrue(entered.wait(5))
            second = app.post('/api/message', dict(body, text='Two\nlines', id='message-2', when='now'), APP)['job']
            self.assertEqual(app.jobs[second]['plan']['after_messages'], [first])
            self.assertFalse(self.m.got('busy_send'))
        finally:
            release.set()
        for job in (first, second):
            self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertEqual([r['text'] for r in self.m.got('busy_send')], ['One', 'Two\nlines'])
        self.assertEqual(app.post('/api/message', body, APP)['job'], first)
        self.assertFalse(self.m.got('resume') or self.m.got('interrupt') or self.m.got('stop'))

    def test_busy_attach_failure_falls_back_once(self):
        app = self.busy_chat()
        self.m.said['busy_send'] = dict(delivery='queue')
        self.m.said['busy'] = dict(status='idle', replying=False, live=False)
        body = dict(machine='desk', sid=SID, text='One\ntwo', id='message-1', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertEqual(len(self.m.got('busy_send')), 1)
        req, = self.m.got('resume')
        self.assertEqual((req['prompt'], req['cut']), (body['text'], False))

    def test_an_idle_chat_with_a_command_still_running_gets_the_message_at_once(self):
        app = self.chat(status='idle')
        self.m.features += ['busy_send', 'idle_send']
        app.fleet.poll()
        self.m.said['busy'] = dict(status='idle', replying=False, live=True, commands=['sleep 9999'], subagents=[], pending=[])
        self.m.said['busy_send'] = dict(delivery='sent')
        job = app.post('/api/message', dict(machine='desk', sid=SID, text='One', id='message-1', wake=True), APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertEqual(len(self.m.got('busy_send')), 1)
        self.assertFalse(self.m.got('resume') or self.m.got('stop'))

    def idle_chat(self, delivery):
        app = self.chat(status='idle')
        self.m.features += ['busy_send', 'idle_send']
        app.fleet.poll()
        self.m.said['busy'] = dict(status='idle', replying=False, live=False)
        self.m.said['busy_send'] = dict(delivery=delivery)
        return app

    def test_messages_to_an_awake_idle_chat_never_restart_it(self):
        app = self.idle_chat('sent')
        for n in ('1', '2', '3'):
            job = app.post('/api/message', dict(machine='desk', sid=SID, text='Turn ' + n, id='message-' + n, wake=True), APP)['job']
            done = self.wait(app, job)
            self.assertEqual((done['state'], done['sid']), ('done', SID))
        self.assertEqual([r['text'] for r in self.m.got('busy_send')], ['Turn 1', 'Turn 2', 'Turn 3'])
        self.assertFalse(self.m.got('resume') or self.m.got('stop'))

    def carried(self, app, origin='chat', mid='message-c', text='From a chat'):
        """A message that Switchboard carries for another chat, with a clock that runs on its own while it waits."""
        now = [time.time()]
        app.clock = app.fleet.clock = lambda: now[0]
        began = now[0]
        app.sleep = lambda s: now.__setitem__(0, now[0] + (1 if now[0] - began < 200 else 60))
        body = dict(machine='desk', sid=SID, text=text, when='idle', id=mid)
        job = (app.post('/api/message', dict(body, wake=True), APP) if origin == 'app' else app.message(body, origin, None))['job']
        return dict(self.wait(app, job)), now[0] - began

    def test_a_message_from_another_chat_goes_into_the_running_chat(self):
        for origin in ('chat', 'subchat'):
            for busy in (dict(status='idle', live=True, commands=['sleep 9999']), dict(status='idle', live=True, subagents=['Look']),
                         dict(status='busy', live=True, replying=True)):
                with self.subTest(origin=origin, busy=busy):
                    app = self.idle_chat('sent')
                    self.m.row['status'] = busy['status']
                    app.fleet.poll()
                    self.m.said['busy'] = dict(dict(replying=False, commands=[], subagents=[], pending=[]), **busy)
                    done, took = self.carried(app, origin)
                    self.assertEqual((done['state'], done.get('sid')), ('done', SID), done.get('error'))
                    self.assertLess(took, 5)
                    self.assertEqual([r['text'] for r in self.m.got('busy_send')], ['From a chat'])
                    self.assertFalse(self.m.got('resume') or self.m.got('stop') or self.m.got('answer'))

    def test_messages_from_other_chats_each_go_in_and_say_why_when_they_cannot(self):
        app = self.idle_chat('sent')
        self.m.said['busy'] = dict(replying=False, commands=['sleep 9999'], subagents=[], pending=[], live=True, status='idle')
        jobs = [app.message(dict(machine='desk', sid=SID, text=f'Part {i}', when='idle', id=f'message-{i}'), 'subchat', None)['job'] for i in (1, 2)]
        self.assertEqual([self.wait(app, j)['state'] for j in jobs], ['done', 'done'])
        self.assertEqual([r['text'] for r in self.m.got('busy_send')], ['Part 1', 'Part 2'])
        app = self.idle_chat('later')
        self.m.said['busy'] = dict(replying=False, commands=['sleep 9999'], subagents=[], pending=[], live=True, status='idle')
        self.m.said['busy_send'] = dict(delivery='later', why='draft')
        done, took = self.carried(app, mid='message-3')
        self.assertEqual(done['state'], 'error')
        self.assertIn(server.ATTACH_WHY['draft'], done['error'])
        self.assertIn('after 4 hours, so the message was not sent', done['error'])
        self.assertLess(took, server.CHILD_WAIT + 60)
        self.assertFalse(self.m.got('resume') or self.m.got('stop'))

    def test_a_spoken_message_stays_in_the_same_running_chat(self):
        app = self.idle_chat('sent')
        job = app.post('/api/message', dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True, voice=True), APP)['job']
        done = self.wait(app, job)
        self.assertEqual((done['state'], done['sid']), ('done', SID))
        sent, = self.m.got('busy_send')
        self.assertEqual((sent['text'], sent['voice_mid']), ('Next', 'message-a'))
        self.assertFalse(self.m.got('resume') or self.m.got('stop'))

    def test_an_idle_chat_that_cannot_take_the_text_still_gets_the_message(self):
        for refused, why in (('later', 'echo'), ('later', None), ('queue', None), ('later', 'menu')):
            with self.subTest(refused=refused, why=why):
                app = self.idle_chat(refused)
                self.m.said['busy_send'] = dict(delivery=refused, **({'why': why} if why else {}))
                done, took = self.carried(app, 'app')
                self.assertEqual(done['state'], 'done')
                self.assertTrue(server.BOX_PATIENCE <= took < server.BOX_PATIENCE + 60, took)
                self.assertGreater(len(self.m.got('busy_send')), 4)
                self.assertEqual([bool(r.get('close_menu')) for r in self.m.got('busy_send')][-2:], [False, why == 'menu'])
                self.assertEqual(len(self.m.got('resume')), 1)

    def test_an_idle_chat_with_a_persons_words_in_its_box_is_never_restarted(self):
        for why in server.BOX_KEEPS:
            with self.subTest(why=why):
                app = self.idle_chat('later')
                self.m.said['busy_send'] = dict(delivery='later', why=why)
                now, notes = [time.time()], set()
                began = now[0]
                app.clock = app.fleet.clock = lambda: now[0]

                def sleep(s):
                    now[0] += 1 if now[0] - began < 100 else 600
                    notes.update(j.get('note') for j in app.jobs.values())
                    if now[0] - began > 5 * 3600:
                        self.m.said['busy_send'] = dict(delivery='sent')
                app.sleep = sleep
                job = app.post('/api/message', dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True), APP)['job']
                self.assertEqual(self.wait(app, job)['state'], 'done')
                self.assertIn(server.ATTACH_WHY[why], notes)
                self.assertFalse(self.m.got('resume') or self.m.got('stop'))
                app = self.idle_chat('later')
                self.m.said['busy_send'] = dict(delivery='later', why=why)
                done, took = self.carried(app)  # another chat's: its sender hears why in the end
                self.assertIn(server.ATTACH_WHY[why], done['error'])
                self.assertFalse(self.m.got('resume') or self.m.got('stop'))

    def test_a_chat_that_falls_asleep_while_its_box_is_waited_for_starts_with_the_message(self):
        app = self.idle_chat('later')
        self.m.said['busy_send'] = dict(delivery='later', why='draft')
        now = [time.time()]
        app.clock = app.fleet.clock = lambda: now[0]
        began = now[0]

        def sleep(s):
            now[0] += max(s, 1)
            if now[0] - began > 20:
                self.m.row['status'] = 'stopped'
                self.m.said['busy'] = dict(status='stopped', replying=False, live=False)
        app.sleep = sleep
        job = app.post('/api/message', dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True), APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertEqual(len(self.m.got('resume')), 1)
        self.assertLess(now[0] - began, 120)

    def test_spoken_and_queued_words_wait_as_long_as_typed_ones(self):
        for origin in ('voice', 'queue'):
            with self.subTest(origin=origin):
                app = self.idle_chat('later')
                self.m.features.append('busy_still')
                app.fleet.poll()
                self.m.said['busy'] = dict(replying=False, commands=['sleep 9999'], subagents=[], pending=[], live=True, status='idle')
                self.m.said['busy_send'] = dict(delivery='later', why='draft')
                now = [time.time()]
                began = now[0]
                app.clock = app.fleet.clock = lambda: now[0]

                def sleep(s):
                    now[0] += 600
                    if now[0] - began > server.CHILD_WAIT + 3600:
                        self.m.said['busy_send'] = dict(delivery='sent')
                app.sleep = sleep
                body = dict(machine='desk', sid=SID, text='Next')
                job = (app.post('/api/message', dict(body, id='message-a', wake=True, voice=True), APP) if origin == 'voice' else app.message(
                    dict(body, when='idle'), origin, None, queue=dict(jid='s-000000000001', start_id='0' * 12, still=None)))['job']
                self.assertEqual(self.wait(app, job)['state'], 'done')

    def codex_chat(self, status, delivery, why=None, feature=True):
        app = self.chat(status=status, agent='codex')
        self.m.features += ['busy_send', 'idle_send', *(['codex_send'] if feature else [])]
        app.fleet.poll()
        self.m.said['busy'] = dict(status=status, replying=status == 'busy', live=status == 'busy')
        self.m.said['busy_send'] = dict(delivery=delivery, **({'why': why} if why else {}))
        return app

    def test_messages_go_into_a_running_codex_chat_without_a_restart(self):
        for status in ('busy', 'idle'):
            for when in ({}, {'when': 'now'}):
                app = self.codex_chat(status, 'sent')
                for n in ('1', '2', '3'):
                    job = app.post('/api/message', dict(machine='desk', sid=SID, text='Turn ' + n, id='message-' + n, wake=True, **when), APP)['job']
                    self.assertEqual(self.wait(app, job)['state'], 'done')
                self.assertEqual([r['text'] for r in self.m.got('busy_send')], ['Turn 1', 'Turn 2', 'Turn 3'])
                self.assertFalse(self.m.got('resume') or self.m.got('stop'))

    def test_an_older_helper_or_a_codex_chat_that_sleeps_starts_with_the_message(self):
        for feature, asked in ((False, 0), (True, 1)):
            app = self.codex_chat('idle', 'queue', feature=feature)
            job = app.post('/api/message', dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True), APP)['job']
            self.assertEqual(self.wait(app, job)['state'], 'done')
            self.assertEqual((len(self.m.got('busy_send')), len(self.m.got('resume'))), (asked, 1))

    def test_an_idle_codex_chat_is_not_restarted_while_its_box_is_in_use(self):
        for why, restarts in (('typing', 0), ('menu', 1)):
            app = self.codex_chat('idle', 'later', why)
            now, notes = [time.time()], []
            app.clock = lambda now=now: now[0]

            def again(jid, *args):
                notes.append(app.jobs[jid]['note'])
                now[0] += 40
                if why == 'typing' and len(notes) == 3:
                    self.m.said['busy_send'] = dict(delivery='sent')
            app._wait_on = again
            job = app.post('/api/message', dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True), APP)['job']
            self.assertEqual(self.wait(app, job)['state'], 'done')
            self.assertEqual(len(self.m.got('resume')), restarts)
            self.assertEqual(notes[0], server.ATTACH_WHY[why])

    def test_a_refused_message_says_why_and_is_tried_again_soon(self):
        for why, words in (('draft', "Waiting for a draft in the chat's terminal to be sent or cleared."),
                           ('menu', "Waiting for a menu or question in the chat's terminal to be closed."),
                           (None, 'Waiting for the terminal input to be clear.'), ('new word', 'Waiting for the terminal input to be clear.')):
            with self.subTest(why=why):
                app = self.busy_chat()
                self.m.said['busy_send'] = dict(delivery='later', **({'why': why} if why else {}))
                waits = []

                def again(jid, *args):
                    job = app.jobs[jid]
                    waits.append(job['attach_at'] - app.clock())
                    if len(waits) == 1:
                        self.assertEqual(job['note'], words)
                    if len(waits) == 3:
                        self.m.said['busy_send'] = dict(delivery='sent')
                    job['attach_at'] = 0
                app._wait_on = again
                job = app.post('/api/message', dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True), APP)['job']
                self.assertEqual(self.wait(app, job)['state'], 'done')
                self.assertLess(sum(waits), 6)

    def menu_wait(self, seen, closes, says='idle'):
        """A message to a chat with a menu open that nobody hears of but Claude Code's own list. seen: whether the last
        list had it. Gives (seconds from its closing to the send, lists asked for, what was sent before it closed)."""
        app = self.idle_chat('sent')
        now, shut, early = [time.time()], [None], []
        app.clock = app.fleet.clock = lambda: now[0]
        app.poll_every = 3
        self.m.row['status'] = 'waiting'
        self.m.said['busy'] = dict(status='waiting', replying=False, live=False)
        self.m.said['busy_send'] = dict(delivery='later', why='question')
        if seen:
            app.fleet.poll()
        start, lists = now[0], len(self.m.got('list'))

        def sleep(s):
            now[0] += s
            if shut[0] is None and now[0] - start >= closes:
                early.extend(self.m.got('busy_send') + self.m.got('resume'))
                self.m.said['busy_send'] = dict(delivery='sent')
                shut[0] = now[0]
                self.m.row['status'] = says
                self.m.said['busy'] = dict(status=says, replying=says == 'busy', live=says == 'busy')
        app.sleep = sleep
        job = app.post('/api/message', dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True), APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertEqual((len(self.m.got('busy_send')) - len(early), len(self.m.got('resume'))), (1, 0))
        return now[0] - shut[0], len(self.m.got('list')) - lists, early

    def test_a_message_goes_in_soon_after_a_menu_is_closed(self):
        for seen in (True, False):
            for says in ('idle', 'busy'):
                with self.subTest(seen=seen, says=says):
                    took, _, early = self.menu_wait(seen, 50, says)
                    self.assertLess(took, 4)
                    self.assertFalse(early, 'nothing goes in while the menu is open')

    def test_a_menu_left_open_for_hours_is_not_asked_about_all_the_time(self):
        took, lists, early = self.menu_wait(True, 3 * 3600)
        self.assertLess(took, 61)
        self.assertLess(lists, 520)
        self.assertTrue(0 < len(early) < 20 and all(r.get('close_menu') for r in early), 'a look every ten minutes, which never answers')

    def test_a_list_of_running_commands_left_open_is_closed_but_not_during_a_reply(self):
        for replying in (False, True):
            app = self.idle_chat('later')
            now = [time.time()]
            app.clock = app.fleet.clock = lambda: now[0]
            self.m.row['status'] = 'busy'
            self.m.said['busy'] = dict(status='busy', live=True, replying=replying, commands=['sleep 900'])
            self.m.said['busy_send'] = dict(delivery='later', why='menu')
            app.fleet.poll()
            begun = now[0]

            def again(jid, *args):
                now[0] += 10
                if any(r.get('close_menu') for r in self.m.got('busy_send')) or now[0] - begun > 400:
                    self.m.said['busy_send'] = dict(delivery='sent')
                    app.jobs[jid]['attach_at'] = 0
            app._wait_on = again
            job = app.post('/api/message', dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True), APP)['job']
            self.assertEqual(self.wait(app, job)['state'], 'done')
            self.assertEqual(any(r.get('close_menu') for r in self.m.got('busy_send')), not replying)
            self.assertFalse(self.m.got('resume'))

    def test_a_change_in_the_chat_tries_a_refused_message_at_once(self):
        app = self.busy_chat()
        app.jobs['m'] = dict(kind='message', plan={}, attach_at=app.clock() + 1000)
        app._ended[('desk', SID)] = app.clock()
        app._wait_on('m', 'desk', SID, app.clock(), None, 'busy')
        self.assertLessEqual(app.jobs['m']['attach_at'], app.clock())

    def test_an_unconfirmed_idle_send_is_never_sent_twice(self):
        app = self.idle_chat('unclear')
        job = app.post('/api/message', dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True), APP)['job']
        self.assertTrue(self.wait(app, job)['unclear'])
        self.assertEqual((len(self.m.got('busy_send')), len(self.m.got('resume'))), (1, 0))

    def test_a_sleeping_chat_is_started(self):
        app = self.idle_chat('sent')
        self.m.said['busy'] = dict(status='stopped', replying=False, live=False)
        job = app.post('/api/message', dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True), APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertEqual((len(self.m.got('busy_send')), len(self.m.got('resume'))), (0, 1))

    def test_a_message_that_was_refused_once_gets_another_chance_after_a_restart(self):
        app = self.busy_chat()
        self.m.said['busy_send'] = dict(delivery='queue')
        body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
        # Stop the first server at the refusal so it cannot race the restarted one.
        app._drive = lambda jid: None
        job = app.post('/api/message', body, APP)['job']
        self.assertFalse(app._send_during_turn(job, 'desk', SID))
        self.assertIsNone(app.jobs[job]['out'])
        self.assertFalse(app.jobs[job]['started'])
        self.assertTrue(app.jobs[job]['attach_at'])
        self.m.said['busy_send'] = dict(delivery='sent')
        reopened = self.make(self.m, state=self.state)
        reopened.carry_on()
        self.assertEqual(self.wait(reopened, job)['state'], 'done')
        self.assertFalse(self.m.got('resume'))

    def test_legacy_queue_retries_without_an_idle_transition(self):
        app = self.busy_chat()
        self.m.said['busy_send'] = dict(delivery='queue')
        def again(jid, *args):
            self.m.said['busy_send'] = dict(delivery='sent')
            app.clock = lambda: app.jobs[jid]['attach_at'] + 1
        app._wait_on = again
        body = dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertEqual(len(self.m.got('busy_send')), 2)
        self.assertFalse(self.m.got('resume'))

    def test_start_completion_releases_send_even_if_row_has_not_changed(self):
        app = self.chat()
        app.jobs['start'] = dict(state='running')
        app.jobs['msg'] = dict(kind='message', plan=dict(said=[dict(owned_send=True)]))
        app.poll_every = 3
        ticks = []
        def finish(delay):
            ticks.append(delay)
            app.jobs['start']['state'] = 'done'
        app.sleep = finish
        app.feat.wakes.starting = lambda *args: (dict(live=True, replying=True, commands=[], pending=[], subagents=[],
                                                     starting_job='start') if not ticks else None)
        app._wait_idle('msg', 'desk', SID)
        self.assertEqual(ticks, [1])

    def test_helper_upgrade_wakes_a_busy_send_at_the_next_check(self):
        app = self.chat(status='busy')
        app.jobs['queued'] = dict(plan=dict(said=[dict(owned_send=True)]))
        app.poll_every = 3
        def upgrade(delay):
            self.m.features.append('busy_send')
            app.fleet.poll()
        app.sleep = upgrade
        app._wait_on('queued', 'desk', SID, app.clock(), None, 'busy')
        self.assertEqual(self.m.features.count('busy_send'), 1)

    def test_helper_upgrade_wakes_an_idle_chat_with_a_running_command(self):
        app = self.chat(status='idle')
        self.m.features.append('busy_send')
        app.fleet.poll()
        app.jobs['queued'] = dict(plan=dict(said=[dict(owned_send=True, busy_send=True)]))
        app.poll_every = 3

        def upgrade(delay):
            self.assertNotIn('idle_send', self.m.features)
            self.m.features.append('idle_send')
            app.fleet.poll()

        app.sleep = upgrade
        app._wait_on('queued', 'desk', SID, app.clock(), None, 'idle')
        self.assertIn('idle_send', self.m.features)

    def test_a_draft_in_the_box_only_delays_the_message(self):
        app = self.busy_chat()
        call, asked = app._call, []

        def send(name, req, **kw):
            if req['verb'] == 'busy_send':
                asked.append(req['text'])
                return dict(ok=True, delivery='sent' if len(asked) == 3 else 'later')
            return call(name, req, **kw)

        app._call = send
        start, began = app.clock, time.monotonic()
        app.clock = lambda: start() + (time.monotonic() - began) * 20
        body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertEqual(asked, ['One'] * 3)
        self.assertFalse(self.m.got('resume') or self.m.got('stop'))

    def test_busy_unconfirmed_never_resumes_even_after_restart(self):
        app = self.busy_chat()
        self.m.said['busy_send'] = dict(delivery='unclear')
        body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
        job = app.post('/api/message', body, APP)['job']
        result = self.wait(app, job)
        self.assertTrue(result['maybe_sent'] and result['unclear'])
        reopened = self.make(self.m, state=self.state)
        self.assertEqual(reopened.post('/api/message', body, APP)['job'], job)
        self.assertEqual(len(self.m.got('busy_send')), 1)
        self.assertFalse(self.m.got('resume'))

    def test_busy_lost_reply_is_not_an_invitation_to_resume(self):
        app = self.busy_chat()
        body = dict(machine='desk', sid=SID, text='Continue', id='message-1', wake=True)
        call = app._call

        def lose(name, req, **kwargs):
            if req['verb'] == 'busy_send':
                call(name, req, **kwargs)
                error = server.HttpError(502, 'Connection lost')
                error.maybe_delivered = True
                raise error
            return call(name, req, **kwargs)

        app._call = lose
        job = app.post('/api/message', body, APP)['job']
        result = self.wait(app, job)
        self.assertTrue(result['unclear'])
        self.assertEqual(app.post('/api/message', body, APP)['job'], job)
        self.assertEqual(len(self.m.got('busy_send')), 1)
        self.assertFalse(self.m.got('resume'))

    def test_busy_old_helper_uses_the_original_queue(self):
        app = self.chat(status='busy')
        body = dict(machine='desk', sid=SID, text='Continue', id='message-1', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertFalse(self.m.got('busy_send'))
        self.assertEqual(len(self.m.got('resume')), 1)

    def test_phone_posts_again_while_first_job_is_launching(self):
        app = self.chat(status='busy')
        app._drive = lambda jid: None
        body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
        first = app.post('/api/message', body, APP)['job']
        app.jobs[first]['started'] = True
        second = app.post('/api/message', dict(body, text='Two', id='message-2'), APP)['job']
        self.assertNotEqual(first, second)
        self.assertEqual(app.jobs[second]['plan']['after_messages'], [first])
        self.assertTrue(app.jobs[second]['plan']['wait_idle'])
        self.assertFalse(self.m.got('resume'))

    def test_a_closed_question_refreshes_the_stale_waiting_row(self):
        app = self.chat(status='waiting', asks=[dict(id=QID)])
        self.m.said['asks'] = dict(asks=[])
        refresh = []
        def poll(name, delay):
            refresh.append((name, delay))
            self.m.row.update(status='idle', asks=[])
            app.fleet.poll()
        app._poll_soon = poll
        body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertIn(('desk', 0), refresh)
        self.assertEqual(len(self.m.got('resume')), 1)
        self.assertFalse(self.m.got('answer'))

    def test_only_one_typed_message_claims_the_displayed_question(self):
        app = self.chat(status='waiting', asks=[dict(id=QID)])
        app._drive = lambda jid: None
        body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
        first = app.post('/api/message', body, APP)['job']
        second = app.post('/api/message', dict(body, id='message-2', text='Two'), APP)['job']
        self.assertIn('answer_first', app.jobs[first]['plan']['said'][0])
        plan = app.jobs[second]['plan']
        self.assertNotIn('answer_first', plan['said'][0])
        self.assertTrue(plan['said'][0]['busy_send'])
        self.assertEqual(plan['after_messages'], [first])

    def test_an_older_relaunch_helper_can_take_ordinary_text_without_answer(self):
        app = self.chat()
        self.m.features.remove('answer')
        app.fleet.poll()
        body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertEqual(len(self.m.got('resume')), 1)
        self.assertFalse(self.m.got('answer'))

    def test_a_question_or_terminal_closing_wakes_the_job_on_the_next_tick(self):
        for was, terminal in [('waiting', False), ('idle', True)]:
            app = self.chat(status='idle')
            app.jobs['j'] = dict(plan=dict(said=[dict(owned_send=True)]), terminal_hold=terminal)
            app.poll_every = 3
            ticks = []
            app.clock = lambda: 100 + len(ticks)
            app.sleep = ticks.append
            app.fleet.poll_one = lambda name: None
            app._wait_on('j', 'desk', SID, 100, None, was)
            self.assertEqual(ticks, [1])

    def test_personal_text_behind_an_active_switch_or_compact_keeps_its_own_receipt(self):
        for kind in ('relaunch', 'compact'):
            app = self.chat()
            drive = app._drive
            app._drive = lambda jid: None
            req = dict(sid=SID, verb='resume', flags=[], model='new')
            app.jobs['first'] = dict(machine='desk', kind=kind, started=True, state='running',
                                     created=app.clock(), plan=dict(req=req))
            body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
            job = app.post('/api/message', body, APP)['job']
            self.assertEqual(app.jobs[job]['plan']['after_messages'], ['first'])
            app.jobs['first']['state'] = 'done'
            drive(job)
            sent, = self.m.got('resume')
            self.assertEqual((sent['sid'], sent['prompt']), (SID, 'One'))
            if kind == 'relaunch':
                self.assertEqual(sent['model'], 'new')

    def test_codex_became_busy_after_idle_check_only_retry_if_proven_unsent(self):
        app = self.chat(agent='codex')
        call, attempts = app._call, []

        def race(name, req, **kwargs):
            if req['verb'] == 'resume':
                attempts.append(req)
                if len(attempts) == 1:
                    return dict(ok=True, still_busy=True, before_send=True)
            return call(name, req, **kwargs)

        app._call = race
        body = dict(machine='desk', sid=SID, text='One', id='message-1', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertTrue(attempts[0]['queue_if_busy'])
        self.assertEqual(len(self.m.got('resume')), 1)

    def test_phone_answer_receipt_even_when_the_question_has_gone(self):
        for kind in ('permission', 'question'):
            app = self.chat(status='waiting', asks=[dict(id=QID)])
            self.m.said['asks'] = dict(asks=[dict(id=QID, kind=kind, questions=[{}])])
            body = dict(machine='desk', sid=SID, id='message-1', text='yes', wake=True, when='idle')
            first = app.post('/api/message', body, APP)
            self.assertEqual(self.wait(app, first['job'])['state'], 'done')
            self.assertIs(app.job('server', first['job'])['answered'], True)
            self.m.said['asks'] = dict(asks=[])
            self.assertEqual(app.post('/api/message', body, APP)['job'], first['job'])
            answer, = self.m.got('answer')
            if kind == 'permission':
                self.assertEqual((answer['choice'], answer['message']), ('deny', 'yes'))
            else:
                self.assertEqual(answer['answers'], [dict(pick=[], text='yes')])
            self.assertFalse(self.m.got('resume'))

    def test_three_phone_posts_keep_order_across_a_refusal(self):
        for agent in ('claude', 'codex'):
            app = self.chat(agent=agent)
            drive, app._drive = app._drive, lambda jid: None
            jobs = [app.post('/api/message', dict(machine='desk', sid=SID, text=text, wake=True,
                                                   id='message-' + text), APP)['job'] for text in ('one', 'two', 'three')]
            self.assertEqual(app.jobs[jobs[2]]['plan']['after_messages'], jobs[:2])
            call, attempts = app._call, []
            def submit(name, req, **kw):
                if req['verb'] == 'resume':
                    attempts.append(req['prompt'])
                    if req['prompt'] == 'two':
                        raise server.HttpError(400, 'Rejected', {'before_send': True})
                return call(name, req, **kw)
            app._call = submit
            for jid in jobs:
                drive(jid)
            self.assertEqual(attempts, ['one', 'two', 'three'])
            self.assertEqual([app.jobs[j]['state'] for j in jobs], ['done', 'error', 'done'])

    def test_slow_message_ticket_explains_progress_without_reposting(self):
        app = self.chat()
        now, notes = [time.time()], []
        app.clock = lambda: now[0]
        self.m.said['job'] = dict(state='running')
        def poll(delay):
            now[0] += 16
            job = app.job('server', next(iter(app.jobs)))
            if job.get('step') == 'waiting':
                notes.append(job['note'])
                self.m.said['job'] = (dict(state='running', note='Waiting for a tool.') if len(notes) == 1
                                      else dict(state='done', sid=SID))
        app.sleep = poll
        body = dict(machine='desk', sid=SID, text='Hello', id='message-1', wake=True)
        jid = app.post('/api/message', body, APP)['job']
        self.assertEqual(self.wait(app, jid)['state'], 'done')
        self.assertEqual(notes, ['Waiting for the computer to confirm delivery.', 'Waiting for a tool.'])
        self.assertNotIn('answered', app.job('server', jid))
        self.assertEqual(len(self.m.got('resume')), 1)

    def test_lost_helper_poll_explains_the_wait_without_resending(self):
        app = self.chat()
        seen, call = [], app._call
        def drop(name, req, **kw):
            if req['verb'] == 'job' and not seen:
                seen.append('lost')
                raise server.HttpError(502, 'offline')
            return call(name, req, **kw)
        app._call = drop
        def inspect(delay):
            seen.extend(j['note'] for j in app.jobs.values() if j.get('step') == 'waiting')
        app.sleep = inspect
        body = dict(machine='desk', sid=SID, text='Hello', id='message-1', wake=True, when='idle')
        job = app.post('/api/message', body, APP)['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        self.assertIn('Waiting for the computer to confirm delivery.', seen)
        self.assertFalse(app.job('server', job).get('note'))
        self.assertEqual(len(self.m.got('resume')), 1)

    def test_a_long_wait_says_why_and_never_gives_up(self):
        for status, kind, reason in [('idle', 'interactive', 'another terminal'),
                                     ('busy', 'background', 'current reply')]:
            app = self.chat(status=status, kind=kind)
            self.m.said['busy'] = dict(live=True, replying=True)
            now, seen = [time.time()], []
            app.clock = lambda: now[0]
            def advance(jid, *args):
                seen.append(app.job('server', jid)['note'])
                if len(seen) == 3:
                    self.m.said['busy'] = dict(live=False)
                    self.m.row.update(status='idle', kind='background')
                    app.fleet.poll()
                now[0] += server.RELAUNCH_WAIT + 1
            app._wait_on = advance
            body = dict(machine='desk', sid=SID, text='Hello', id='message-1', wake=True, when='idle')
            result = self.wait(app, app.post('/api/message', body, APP)['job'])
            self.assertEqual((result['state'], len(seen)), ('done', 3))
            self.assertIn(reason, seen[0])

    def test_a_turn_that_began_after_the_check_gets_the_message_again(self):
        for agent in ('claude', 'codex'):
            app = self.chat(agent=agent)
            self.m.features.append('busy_send')
            app.fleet.poll()
            call, attempts = app._call, []
            def race(name, req, **kw):
                if req['verb'] == 'resume':
                    attempts.append(req)
                    if len(attempts) < 3:
                        return dict(ok=True, still_busy=True, before_send=True)
                return call(name, req, **kw)
            app._call, app.sleep = race, lambda delay: None
            body = dict(machine='desk', sid=SID, text='Hello', id='message-1', wake=True, when='idle')
            job = app.post('/api/message', body, APP)['job']
            self.assertEqual(self.wait(app, job)['state'], 'done')
            self.assertTrue(attempts[0]['queue_if_busy'])
            self.assertEqual((len(attempts), len(self.m.got('resume'))), (3, 1))

    def test_declined_typed_answer_falls_through_once_only_when_definitely_unsent(self):
        for before in (True, False):
            app = self.chat(status='idle', asks=[dict(id=QID)])
            self.m.said['asks'] = dict(asks=[dict(id=QID, kind='permission', choices=['allow', 'deny'])])
            self.m.said['answer'] = dict(ok=False, error='Question closed', before_send=before)
            body = dict(machine='desk', sid=SID, id='message-1', text='Use a copy', wake=True, when='idle')
            first = app.post('/api/message', body, APP)['job']
            job = self.wait(app, first)
            self.assertEqual(job['state'], 'done' if before else 'error')
            self.assertEqual(app.post('/api/message', body, APP)['job'], first)
            self.assertEqual(len(self.m.got('answer')), 1)
            self.assertEqual(len(self.m.got('resume')), int(before))

    def test_phone_queues_at_a_native_question_without_pressing_a_key(self):
        app = self.chat(status='waiting', agent='codex')
        app._drive = lambda jid: None
        body = dict(machine='desk', sid=SID, id='message-1', text='yes', wake=True, when='idle')
        plan = app.jobs[app.post('/api/message', body, APP)['job']]['plan']
        self.assertTrue(plan['wait_idle'])
        self.assertNotIn('answer_first', plan['said'][0])
        self.assertFalse(self.m.got('answer'))

    def test_a_message_resumes_the_chat_once(self):
        app = self.chat(launch={'flags': [['--permission-mode', 'plan']]})
        body = {'machine': 'desk', 'sid': SID, 'text': 'One\nTwo', 'id': 'message-1'}
        a = app.post('/api/message', body, APP)
        self.assertEqual(self.wait(app, a['job'])['state'], 'done')
        b = app.post('/api/message', body, APP)
        self.assertEqual(a['job'], b['job'])
        sent = self.m.got('resume')
        self.assertEqual(len(sent), 1)
        self.assertEqual({k: sent[0][k] for k in ('relaunch', 'message', 'prompt', 'cut', 'flags')},
                         {'relaunch': True, 'message': True, 'prompt': 'One\nTwo', 'cut': False, 'flags': [['--permission-mode', 'plan']]})
        self.fails(409, app, '/api/message', dict(body, text='Other'))
        for bad in ({'text': ' '}, {'text': 5}, {'text': 'x' * 20_001}, {'id': 'a b'}, {'when': 'soon'}):
            self.fails(400, app, '/api/message', dict(body, **bad))

    def test_the_same_message_at_the_same_moment_is_one(self):
        app = self.chat()
        app._drive = lambda jid: None
        got, body = [], {'machine': 'desk', 'sid': SID, 'text': 'Hello', 'id': 'message-1'}
        ts = [threading.Thread(target=lambda: got.append(app.post('/api/message', body, APP)['job'])) for _ in range(8)]
        [t.start() for t in ts]
        [t.join(10) for t in ts]
        self.assertEqual((len(got), len(set(got))), (8, 1))

    def test_a_message_asks_before_it_cuts_anything_off(self):
        app, body = self.chat(status='busy'), {'machine': 'desk', 'sid': SID, 'text': 'Hello'}
        self.m.said['busy'] = {'live': True, 'replying': True, 'summary': 'Claude is still replying.'}
        self.assertEqual(app.post('/api/message', body)['need'], 'busy')
        self.assertEqual(self.m.got('resume'), [])
        self.wait(app, app.post('/api/message', dict(body, when='now'))['job'])
        self.assertTrue(self.m.got('resume')[0]['cut'])
        # Typing while waiting answers the open prompt (permission -> deny with message, never yes)
        wapp = self.chat(status='waiting')
        self.m.said['asks'] = {'asks': [{'id': QID, 'kind': 'permission', 'choices': ['allow', 'deny']}]}
        r = wapp.post('/api/message', body, APP)
        self.assertTrue(r['ok'] and r['answered'])
        self.assertEqual(self.m.got('answer')[0]['choice'], 'deny')
        self.assertEqual(self.m.got('answer')[0]['message'], 'Hello')
        # A stale decision cannot become a reply to a second, identical question.
        self.m.said['answer'] = {'ok': False, 'error': 'That was already answered from Phone. Nothing was changed.'}
        count = len(self.m.got('asks'))
        with self.assertRaisesRegex(server.HttpError, 'Already answered'):
            wapp.post('/api/answer', {'machine': 'desk', 'sid': SID, 'id': QID, 'choice': 'deny', 'message': 'Also check tests'}, APP)
        self.assertEqual(len(self.m.got('asks')), count)
        self.assertEqual(len(self.m.got('answer')), 2)

        # cancel_card is person-only (app origin) and checks sid before forwarding.
        cancel_body = {'machine': 'desk', 'verb': 'cancel_card', 'sid': SID, 'ticket': 'a' * 24}
        with self.assertRaises(server.HttpError) as ctx:
            wapp.post('/api/action', cancel_body)
        self.assertEqual(ctx.exception.code, 403)
        with self.assertRaises(server.HttpError):
            wapp.post('/api/action', dict(cancel_body, by='chat'), APP)
        self.assertEqual(self.m.got('cancel_card'), [])
        self.m.said['cancel_card'] = {'ok': True}
        self.assertTrue(wapp.post('/api/action', cancel_body, APP)['ok'])
        self.assertEqual(len(self.m.got('cancel_card')), 1)
        self.assertEqual(self.chat(kind='interactive').post('/api/message', body)['need'], 'terminal')

    def test_typed_text_waits_only_when_the_question_cannot_be_read(self):
        app = self.chat(status='waiting')
        body = dict(machine='desk', sid=SID, text='Try the second one')
        self.m.said['asks'] = {'ok': False, 'error': 'Offline'}
        self.assertIn('Nothing was sent', self.fails(502, app, '/api/message', body, APP))
        self.m.said['asks'] = {'asks': [dict(id=QID, kind='permission')]}
        self.m.said['answer'] = {'already': True}
        self.fails(409, app, '/api/message', body, APP)
        self.assertFalse(self.m.got('resume'))
        for said in ({'ok': True, 'asks': []}, {'ok': False, 'error': "unknown verb 'asks'"},
                     {'ok': False, 'error': 'Unknown verb: asks'}):
            app = self.chat(status='waiting')
            app._drive = lambda jid: None
            self.m.said['asks'] = said
            self.assertIn('job', app.post('/api/message', body, APP), said)

    def test_card_alone_does_not_block_a_typed_message(self):
        for agent in ('claude', 'codex'):
            app = self.chat(status='idle', agent=agent, ask={'kind': 'open', 'summary': 'Old question'})
            app._drive = lambda jid: None
            body = dict(machine='desk', sid=SID, text='Use the second version')
            self.assertIn('job', app.post('/api/message', body, APP))
            self.assertFalse(self.m.got('asks'))
            self.assertFalse(self.m.got('answer'))

    def test_blocked_card_still_answers_the_live_question(self):
        app = self.chat(status='idle', state='blocked', ask={'kind': 'open', 'summary': 'Pick'})
        self.m.said['asks'] = {'asks': [dict(id=QID, kind='question', questions=[{}])]}
        body = dict(machine='desk', sid=SID, text='Use the second version')
        self.assertTrue(app.post('/api/message', body, APP)['answered'])
        self.assertEqual(self.m.got('answer')[0]['answers'][0]['text'], body['text'])
        self.assertFalse(self.m.got('resume'))

    def test_unreadable_lookup_is_not_an_empty_question_list(self):
        app = self.chat(status='waiting')
        body = dict(machine='desk', sid=SID, text='Use the second version')
        for reply in ({'ok': True}, {'asks': None}, {'asks': False}, {'asks': {}}):
            self.m.said['asks'] = reply
            self.fails(409, app, '/api/message', body, APP)
        self.assertFalse(self.m.got('answer'))
        self.assertFalse(self.m.got('resume'))

    def test_new_question_cannot_consume_a_reply_to_the_previous_one(self):
        app = self.chat(status='waiting', asks=[dict(id=QID)])
        self.m.said['asks'] = {'asks': [dict(id='q-' + 'b' * 32, kind='permission')]}
        self.fails(409, app, '/api/message', dict(machine='desk', sid=SID, text='Try again'), APP)
        self.assertFalse(self.m.got('answer'))
        self.assertFalse(self.m.got('resume'))

    def test_waiting_reply_reaches_the_helper_in_full(self):
        app = self.chat(status='waiting')
        text = 'a' * 2300 + ' final instruction'
        for kind in ('permission', 'question'):
            self.m.said['asks'] = {'asks': [dict(id=QID, kind=kind, questions=[{}])]}
            app.post('/api/message', dict(machine='desk', sid=SID, text=text), APP)
            req = self.m.got('answer')[-1]
            self.assertEqual(req['message'] if kind == 'permission' else req['answers'][0]['text'], text)

    def test_an_earlier_acp_denial_does_not_confirm_message_delivery(self):
        app = self.chat(status='waiting', agent='antigravity')
        self.m.said['asks'] = {'asks': [dict(id=QID, kind='permission')]}
        self.m.said['answer'] = {'already': True}
        self.fails(409, app, '/api/message', dict(machine='desk', sid=SID, text='try elsewhere'), APP)
        self.assertEqual(len(self.m.got('answer')), 1)
        self.assertFalse(self.m.got('say'))

    def test_voice_stop_requires_a_guarded_helper_and_checks_running_work(self):
        app = self.chat(status='busy')
        body = dict(machine='desk', sid=SID, when='voice')
        self.fails(409, app, '/api/interrupt', body, APP)
        self.assertFalse(self.m.got('interrupt'))
        app.fleet.state['desk']['features'] = ['answer', 'busy', 'voice_interrupt']
        self.m.said.update(interrupt={'how': 'stop'}, busy={'live': True, 'subagents': ['Look']})
        self.assertEqual(app.post('/api/interrupt', body, APP)['need'], 'busy')
        self.assertTrue(self.m.got('interrupt')[0]['voice'])
        self.assertFalse(self.m.got('stop'))

    def test_interrupt(self):
        app, body = self.chat(status='busy'), {'machine': 'desk', 'sid': SID}
        self.m.said['interrupt'] = {'how': 'prompt'}
        self.assertEqual(app.post('/api/interrupt', body)['how'], 'prompt')
        self.assertEqual(self.m.got('stop'), [])
        self.m.said.update(interrupt={'how': 'stop'}, busy={'live': True, 'replying': True, 'subagents': ['Look'], 'summary': 'A subagent is running.'})
        self.assertEqual(app.post('/api/interrupt', body)['need'], 'busy')
        self.assertEqual(self.m.got('stop'), [])
        self.assertEqual(app.post('/api/interrupt', dict(body, when='now'))['how'], 'stop')
        self.m.said['busy'] = {'live': True, 'replying': True}
        app.post('/api/interrupt', body)
        self.assertEqual(len(self.m.got('stop')), 2)

    def test_over_http_it_needs_the_header_and_gives_the_address(self):
        app = self.chat()
        s = server.make_server('127.0.0.1', 0, app)
        threading.Thread(target=s.serve_forever, daemon=True).start()
        self.addCleanup(s.server_close)
        self.addCleanup(s.shutdown)

        def send(**h):
            req = urllib.request.Request(f'http://127.0.0.1:{s.server_port}/api/answer', method='POST',
                                         data=json.dumps({'machine': 'desk', 'sid': SID, 'id': QID, 'choice': 'allow'}).encode(),
                                         headers=dict({'Content-Type': 'application/json'}, **h))
            return json.load(urllib.request.urlopen(req, timeout=10))
        with self.assertRaises(urllib.error.HTTPError) as e:
            send()
        e.exception.close()
        self.assertEqual(self.m.got('answer'), [])
        self.assertTrue(send(**{'X-Switchboard': '1'})['ok'])
        self.assertEqual(self.m.got('answer')[0]['by']['from'], '127.0.0.1')

    def test_a_send_can_pass_during_the_idle_probe(self):
        app = self.busy_chat()
        self.m.features.append('wait_awake')
        app.fleet.poll()
        app._drive = lambda jid: None
        body = dict(machine='desk', sid=SID, text='Later', id='message-a', wake=False, when='idle')
        first = app.post('/api/message', body, APP)['job']
        order = tuple(app.jobs[first]['plan'].get('after_messages', []))
        second = app.post('/api/message', dict(body, text='Now', id='message-b', wake=True), APP)['job']
        self.assertIs(app._go(first, order), False)
        self.assertFalse(app.jobs[first].get('started'))
        self.assertEqual(app.jobs[first]['plan']['after_messages'], [second])

    def test_a_plain_answer_timeout_does_not_resend(self):
        app = self.chat(asks=[dict(id=QID)])
        self.m.said['asks'] = dict(asks=[dict(id=QID, kind='question', questions=[{}])])
        call = app._call
        def timeout(name, req, **kw):
            result = call(name, req, **kw)
            if req['verb'] == 'answer':
                raise server.HttpError(502, 'No response (timed out)')
            return result
        app._call = timeout
        body = dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True, when='idle')
        job = app.post('/api/message', body, APP)['job']
        self.assertTrue(self.wait(app, job)['maybe_sent'])
        self.assertEqual(app.post('/api/message', body, APP)['job'], job)
        self.assertEqual(len(self.m.got('answer')), 1)
        self.assertFalse(self.m.got('resume'))

    def test_a_plain_attach_timeout_does_not_resend(self):
        app = self.busy_chat()
        call = app._call
        def timeout(name, req, **kw):
            result = call(name, req, **kw)
            if req['verb'] == 'busy_send':
                raise server.HttpError(502, 'No response (timed out)')
            return result
        app._call = timeout
        body = dict(machine='desk', sid=SID, text='Next', id='message-a', wake=True)
        job = app.post('/api/message', body, APP)['job']
        self.assertTrue(self.wait(app, job)['maybe_sent'])
        self.assertEqual(len(self.m.got('busy_send')), 1)
        self.assertFalse(self.m.got('resume'))

    def test_menu_queue_is_not_retried_as_an_ordinary_paste(self):
        for text in ('/compact', '!echo'):
            app = self.busy_chat()
            self.m.said['busy_send'] = dict(delivery='queue')
            def idle(jid, *args):
                self.assertFalse(app.jobs[jid].get('attach_at'))
                self.m.said['busy'] = dict(live=False, status='idle')
                self.m.row['status'] = 'idle'
                app.fleet.poll()
            app._wait_on = idle
            body = dict(machine='desk', sid=SID, text=text, id='message-a', wake=True)
            job = app.post('/api/message', body, APP)['job']
            self.assertEqual(self.wait(app, job)['state'], 'done')
            self.assertEqual(len(self.m.got('busy_send')), 1)
            self.assertEqual([r['prompt'] for r in self.m.got('resume')], [text])

    def test_review_answer_and_watch_enforce_person_sender_and_live_state(self):
        old_app = self.chat(status='waiting', asks=[{'id': QID}])
        base = {'machine': 'desk', 'sid': SID, 'id': QID, 'choice': 'allow', 'review': 'scope'}
        self.fails(409, old_app, '/api/answer', base, APP)
        self.assertEqual(self.m.got('answer'), [])

        ask = dict(id=QID, review='scope', kind='permission', tool='Bash', choices=['allow', 'deny'],
                   line='make test', folder='/project')
        for asks in ([ask, ask], [dict(ask, hidden=True)], [dict(ask, choices=['allow', 'always', 'deny'])]):
            changed = self.chat(status='waiting', asks=asks)
            self.fails(409, changed, '/api/answer', base, APP)
            self.assertEqual(self.m.got('answer'), [])
        app = self.chat(status='waiting', asks=[ask])
        for bad_body, bad_ua in (
            (dict(base, by='chat'), APP),
            (base, 'curl/8.0 SwitchboardDesktop/1'),
            (base, 'Python-urllib/3.9 SwitchboardDesktop/1'),
            (dict(base, review=''), APP),
            (dict(base, review=None), APP),
            (dict(base, review='other'), APP),
            (dict(base, message='extra'), APP),
            (dict(base, answers=[]), APP),
        ):
            self.fails(409, app, '/api/answer', bad_body, bad_ua)
        self.assertEqual(self.m.got('answer'), [])
        self.assertTrue(app.post('/api/answer', base, APP)['ok'])
        self.assertEqual(self.m.got('answer')[0]['review'], 'scope')

        pr_body = {'machine': 'desk', 'sid': SID, 'url': 'https://github.com/example/shop/pull/4', 'watch_action': 'watch'}
        self.fails(403, app, '/api/pr', dict(pr_body, by='chat'), APP)
        self.fails(403, app, '/api/pr', pr_body, 'curl/8.0 SwitchboardDesktop/1')

        idle_app = self.chat(status='idle')
        idle_app.ping({'machine': 'desk', 'session_id': SID, 'why': 'prompt'})
        with self.assertRaises(server.HttpError) as ctx:
            idle_app.post('/api/message',
                          {'machine': 'desk', 'sid': SID, 'text': 'Fix it', 'id': 'watch-fix-1', 'watch_fix': True}, APP)
        self.assertEqual(ctx.exception.code, 409)
        self.assertTrue(ctx.exception.extra.get('before_send'))
        self.assertEqual(self.m.got('resume'), [])

        idle_app.fleet.state['desk']['features'] = ['answer', 'changes', 'chat_evidence']
        ev_body = {'machine': 'desk', 'sid': SID, 'op': 'preview', 'summary': 'Check button'}
        self.fails(403, idle_app, '/api/chat-evidence', dict(ev_body, by='chat'), APP)
        self.fails(403, idle_app, '/api/chat-evidence', ev_body, 'curl/8.0 SwitchboardDesktop/1')
        self.assertIn('Claude Code', self.fails(409, idle_app, '/api/chat-evidence', ev_body, APP))
        codex_app = self.chat(agent='codex', status='idle')
        codex_app.fleet.state['desk']['features'] = ['answer', 'changes', 'chat_evidence']
        codex_app.ping({'machine': 'desk', 'session_id': SID, 'why': 'prompt'})
        self.assertIn('finish', self.fails(409, codex_app, '/api/chat-evidence', ev_body, APP))
        self.assertEqual(self.m.got('chat_evidence'), [])


del ServerJobTest  # its own tests run in test_server_jobs, not here too


if __name__ == '__main__':
    unittest.main()
