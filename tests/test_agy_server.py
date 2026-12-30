"""Antigravity through the server: the setting, what the apps get, starting, sending, installing and signing in. The computer is made up."""
import threading, unittest
from tests.test_server import sess
from tests import test_server_jobs as jobs
from tests.test_server_jobs import Machine, SID
import fleet, server

ME = 'antigravity'
OK = {'state': 'ok', 'version': '1.6.4', 'need': '1.5.28', 'signed_in': True, 'checked': 5, 'brew': None, 'can_sign_in': True}


class Agy(Machine):
    def __init__(self):
        super().__init__()
        self.features, self.agy, self.said, self.lost = [ME, 'start_id', 'accounts', 'answer', 'agent_setup', 'options_part'], dict(OK), {}, 0
        self.setup = {'claude': {'here': True, 'version': '2.1.300', 'update': 'claude update'}, 'codex': {'here': False, 'version': None, 'update': None}}
        self.accounts = []
        self.row = {'agent': ME, 'kind': 'background', 'status': 'idle'}

    def __call__(self, target, req, timeout):
        r = super().__call__(target, req, timeout)
        v = req['verb']
        if v == 'list':
            return dict(r, features=self.features, antigravity=self.agy, agent_setup=self.setup, accounts=self.accounts, sessions=[sess(SID, title='Lights', **self.row)])
        if v == 'say' and self.lost:
            self.lost -= 1
            raise TimeoutError('no answer')
        if v in ('start', 'say'):
            r = {'ok': True, 'job': req.get('job') or '0123456789ab'}
        if v == 'asks':  # the helper always lists what is open, also when nothing is
            r = {'ok': True, 'sid': SID, 'asks': []}
        if v == 'accounts':
            r = {'ok': True, 'antigravity': dict(self.agy, state='signed_out', signed_in=False)}
        if v in ('account_set', 'account_remove', 'account_key'):
            r = {'ok': True}
        if v in ('account_login', 'account_logout', 'agent_install', 'agent_update'):
            r = {'ok': True, 'token': 'ab' * 16, 'action': v.split('_')[1]}
        return dict(r, **self.said.get(v, {}))

    def got(self, verb):
        return [r for r in self.calls if r['verb'] == verb]


class AgyServerTest(unittest.TestCase):
    make, wait = jobs.ServerJobTest.make, jobs.ServerJobTest.wait

    def app(self, on=True):
        app = self.make(Agy())
        app._poll_soon = lambda *a, **k: None
        app.post('/api/prefs', {'antigravity': on})
        app.fleet.poll()  # (the next one knows what the helper can do, so it names the setting)
        return app

    def fails(self, app, code, path, **body):
        with self.assertRaises(server.HttpError) as e:
            app.post(path, body)
        self.assertEqual(e.exception.code, code, str(e.exception))
        return e.exception

    def desk(self, app):
        app.fleet.poll()
        return next(m for m in app.sessions()['machines'] if m['name'] == 'desk')

    def test_off_nothing_shows_and_nothing_starts(self):
        app = self.app(on=False)
        self.assertNotIn(ME, self.desk(app))
        self.assertIs(app.sessions()['prefs'][ME], False)
        said = self.m.got('list')[-1]['options']
        self.assertEqual((said['acp_chats'], said['acp_cards']), (False, False))
        self.fails(app, 409, '/api/new', machine='desk', agent=ME, folder='p', prompt='hi')
        self.fails(app, 409, '/api/accounts', op='install', machine='desk', agent=ME)
        self.fails(app, 409, '/api/accounts', op='login', machine='desk', account=ME)
        self.assertEqual([r['verb'] for r in self.m.calls if r['verb'] in ('start', 'agent_install', 'account_login')], [])

    def test_an_account_that_had_this_id_before_works_as_ever(self):
        app = self.app(on=False)
        app.terms.login_ticket = lambda name, token, host: {'ok': True, 'ws': 'ws://x', 'bg': token}
        self.m.accounts = [{'id': ME, 'name': 'Antigravity', 'agent': 'claude', 'signed_in': True}]
        app.fleet.poll()
        for op, verb in (('login', 'account_login'), ('logout', 'account_logout'), ('set', 'account_set'), ('key', 'account_key'), ('remove', 'account_remove')):
            self.assertTrue(app.post('/api/accounts', {'op': op, 'machine': 'desk', 'account': ME, 'name': 'New'}), op)
            self.assertEqual(self.m.got(verb)[-1]['account'], ME)
        self.fails(app, 409, '/api/accounts', op='install', machine='desk', agent=ME)

    def test_on_every_helper_hears_it_also_after_a_restart(self):
        app = self.app()
        self.fails(app, 400, '/api/prefs', antigravity='yes')
        m = self.desk(app)[ME]
        self.assertEqual({k: v for k, v in OK.items() if k != 'brew'}, m)
        for a in (app, self.make(self.m, state=self.state)):
            a.fleet.poll()
            a.fleet.poll()
            said = self.m.got('list')[-1]['options']
            self.assertEqual((said['acp_chats'], said['acp_cards']), (True, True))
        app.post('/api/prefs', {'antigravity': False})
        self.assertNotIn(ME, self.desk(app))

    def test_the_command_that_would_run_is_shown(self):
        app = self.app()
        for d, want in (({'state': 'missing', 'version': None}, 'curl -fsSL https://antigravity.google/cli/install.sh | bash'),
                        ({'state': 'old', 'version': '1.1.25'}, 'agy update'),
                        ({'state': 'old', 'brew': 'brew upgrade --cask antigravity-cli'}, 'brew upgrade --cask antigravity-cli'),
                        ({'state': 'old', 'brew': 'brew upgrade --cask x; rm -rf y'}, 'agy update')):
            self.m.agy = dict(OK, **d)
            self.assertEqual(self.desk(app)[ME]['install']['command'], want)
        self.m.agy = {'state': 'odd'}
        self.assertNotIn(ME, self.desk(app))

    def test_the_models_agy_listed(self):
        app = self.app()
        self.m.agy = dict(OK, models=[{'id': 'gemini-4-neon-high', 'label': 'Gemini Neon (High)'}])
        app.fleet.poll()
        r = app.get('/api/models', {'agent': [ME]})
        self.assertEqual(([m['id'] for m in r['models']], r['source']), (['gemini-4-neon'], 'antigravity'))
        self.assertNotIn('models', self.desk(app)[ME])
        on = lambda name: [m['id'] for m in app.get('/api/models', {'agent': [ME], 'machine': [name]})['models']]
        self.assertEqual((on('desk'), on('other')), (['gemini-4-neon'], []))
        app.post('/api/prefs', {'antigravity': False})
        self.assertEqual(app.get('/api/models', {'agent': [ME]})['models'], [])

    def test_a_new_chat(self):
        app = self.app()
        self.wait(app, app.post('/api/new', {'machine': 'desk', 'agent': ME, 'folder': 'p', 'prompt': 'hi', 'name': 'N', 'trust': True})['job'])
        r = self.m.got('start')[-1]
        self.assertEqual({k: r.get(k) for k in ('agent', 'folder', 'prompt', 'name', 'trust')},
                         {'agent': ME, 'folder': 'p', 'prompt': 'hi', 'name': 'N', 'trust': True})
        for more in ({'mode': 'plan'}, {'flags': ['--dangerously-skip-permissions']}, {'chrome': True}, {'machine': 'auto'},
                     {'account': 'work'}, {'prompt': 5}):
            self.fails(app, 400, '/api/new', **dict({'machine': 'desk', 'agent': ME, 'folder': 'p', 'prompt': 'hi'}, **more))
        self.assertEqual(len(self.m.got('start')), 1)
        self.m.features = ['answer']
        app.fleet.poll()
        self.assertIn('Update Switchboard', str(self.fails(app, 409, '/api/new', machine='desk', agent=ME, folder='p', prompt='hi')))

    MODELS = [{'id': i, 'label': i} for i in ('gemini-4-neon-high', 'gemini-4-neon-low', 'gemini-pro-orchestrator', 'claude-opus-5-5-low')]

    def pickable(self):
        app = self.app()
        self.m.features, self.m.agy = self.m.features + ['agy_pick', 'relaunch', 'busy'], dict(OK, models=self.MODELS)
        app.fleet.poll()
        return app

    def test_a_new_chat_with_a_model(self):
        app = self.pickable()
        new = {'machine': 'desk', 'agent': ME, 'folder': 'p', 'prompt': 'hi'}
        for more, want in (({'model': 'gemini-4-neon', 'effort': 'low'}, ('gemini-4-neon', 'low')), ({'model': 'gemini-4-neon-high'}, ('gemini-4-neon', 'high')),
                           ({'model': 'gemini-pro-orchestrator', 'effort': ''}, ('gemini-pro-orchestrator', None)), ({'model': '', 'effort': ''}, (None, None)), ({}, (None, None))):
            self.wait(app, app.post('/api/new', dict(new, **more))['job'])
            r = self.m.got('start')[-1]
            self.assertEqual((r.get('model'), r.get('effort')), want, more)
        n = len(self.m.got('start'))
        for more in ({'model': 'gemini-9'}, {'model': 'gemini-4-neon', 'effort': 'max'}, {'effort': 'low'}, {'model': ['x']}, {'model': 'gemini-4-neon-high', 'effort': 'low'},
                     {'model': 'gemini-pro-orchestrator', 'effort': 'low'}, {'model': 'gemini-4-neon', 'effort': 5}):
            self.fails(app, 400, '/api/new', **dict(new, **more))
        self.assertIn('gemini-4-neon, gemini-pro-orchestrator', str(self.fails(app, 400, '/api/new', **dict(new, model='gemini-9'))))
        self.assertEqual(len(self.m.got('start')), n)

    def test_the_apps_hear_when_a_model_can_be_picked(self):
        app = self.pickable()
        seen = lambda: [f for m in (self.desk(app), app.get('/api/machines', {})['machines'][0]) for f in m['features'] if f.startswith('agy_')]
        self.assertEqual(seen(), ['agy_model'] * 2)
        new = {'machine': 'desk', 'agent': ME, 'folder': 'p', 'prompt': 'hi', 'model': 'gemini-4-neon'}
        feats = self.m.features
        for features, agy, words in (([f for f in feats if f != 'agy_pick'], dict(OK, models=self.MODELS), 'Update Switchboard'), (feats, OK, 'Check again')):
            self.m.features, self.m.agy = features, dict(agy)
            self.assertEqual(seen(), [])
            self.assertIn(words, str(self.fails(app, 409, '/api/new', **new)))
        self.m.features, self.m.agy = ['agy_model', *feats], dict(OK, models=self.MODELS)
        self.assertEqual(seen(), ['agy_model'] * 2)
        app.post('/api/prefs', {'antigravity': False})
        self.assertEqual(seen(), [])
        self.assertEqual(self.m.got('start'), [])

    def test_start_requires_the_agents_own_action_even_for_auto_and_waiting_jobs(self):
        app = self.app()
        desk = app.fleet.state['desk']
        body = dict(machine='desk', agent=ME, folder='p', prompt='hi', trust=True)
        app.build_new_plan(body)
        desk['agent_features'] = {ME: ['transcript'], 'claude': ['start'], 'codex': []}
        self.assertTrue(fleet.allows_start(desk, 'claude'))
        self.assertFalse(fleet.allows_start(desk, 'codex'))
        self.assertFalse(app.feat.auto._agent_ok(desk, ME))
        self.assertIn("can't start", str(self.fails(app, 409, '/api/new', **body)))
        with self.assertRaisesRegex(server.HttpError, "can't start"):
            app._reach('waiting', 'desk', dict(verb='start', agent=ME))
        self.assertEqual(self.m.got('start'), [])
        desk['agent_features'][ME].append('start')
        self.assertTrue(app.feat.auto._agent_ok(desk, ME))
        app.build_new_plan(body)

    def test_session_controls_follow_model_availability_without_mutating_helper_state(self):
        app = self.pickable()
        desk = app.fleet.state['desk']
        desk['agent_features'] = {ME: ['summary', 'relaunch', 'model_once', 'transcript']}
        def controls():
            return next(m for m in app.sessions()['machines'] if m['name'] == 'desk')['agent_features'][ME]
        self.assertEqual(controls(), ['relaunch', 'transcript'])
        desk['features'] = [*desk['features'], 'model_once']
        self.assertEqual(controls(), ['relaunch', 'model_once', 'transcript'])
        stale = [f for f in desk['features'] if f != 'agy_pick'] + ['agy_model', 'opencode', 'copilot']
        windows = app._features('desk', stale, os_name='windows')
        self.assertFalse({'agy_model', 'agy_pick', 'opencode', 'copilot'} & set(windows))
        desk[ME]['models_why'] = 'prompt'
        self.assertEqual(controls(), ['transcript'])
        self.assertIn('summary', desk['agent_features'][ME])

    def test_windows_lists_starts_and_changes_the_model(self):
        app = self.pickable()
        app.fleet.machines['desk']['os'] = 'windows'
        st = app.fleet.state['desk']
        st['features'] = [*st['features'], 'model_once']
        st['agent_features'] = {ME: ['start', 'relaunch', 'model_once']}
        desk = next(m for m in app.sessions()['machines'] if m['name'] == 'desk')
        self.assertEqual(desk['os'], 'windows')
        self.assertIn('agy_model', desk['features'])
        self.assertNotIn('agy_pick', desk['features'])
        self.assertEqual(desk['agent_features'][ME], ['start', 'relaunch', 'model_once'])
        listing = app.get('/api/models', {'agent': [ME], 'machine': ['desk']})
        self.assertEqual(listing['source'], ME)
        self.assertEqual(listing['models'][0]['efforts'], ['low', 'high'])
        new = dict(machine='desk', agent=ME, folder='p', prompt='hi', model='gemini-4-neon')
        self.wait(app, app.post('/api/new', new)['job'])
        self.assertEqual(self.m.got('start')[-1]['model'], new['model'])
        change = dict(machine='desk', sid=SID, model='gemini-4-neon', effort='low')
        self.wait(app, app.post('/api/relaunch', change)['job'])
        r = self.m.got('resume')[-1]
        self.assertEqual((r['sid'], r['model'], r['effort']), (SID, new['model'], 'low'))
        self.assertNotIn('prompt', r)
        self.fails(app, 400, '/api/new', **dict(new, model='unknown'))

    def test_another_model_for_a_chat(self):
        app = self.pickable()
        self.m.row.update(status='busy', flags={'model': 'gemini-4-neon', 'effort': 'high'}, model='gemini-4-neon')
        app.fleet.poll()
        chat = {'machine': 'desk', 'sid': SID}
        for path, body, want in (('/api/relaunch', {'model': 'claude-opus-5-5'}, ('claude-opus-5-5', None, None)),
                                 ('/api/relaunch', {'effort': 'low', 'when': 'now', 'flags': []}, ('gemini-4-neon', 'low', True)),
                                 ('/api/action', {'verb': 'relaunch', 'flags': {'model': ['gemini-4-neon'], 'effort': ['low']}}, ('gemini-4-neon', 'low', None))):
            self.wait(app, app.post(path, dict(chat, **body))['job'])
            r = self.m.got('resume')[-1]
            self.assertEqual((r['sid'], r['relaunch'], r['model'], r['effort'], r.get('cut')), (SID, True, *want))
            self.assertNotIn('prompt', r)
        self.wait(app, app._acp_switch('desk', SID, 'gemini-4-neon', None, 'go on')['job'])
        self.assertEqual({k: self.m.got('resume')[-1].get(k) for k in ('model', 'prompt', 'cut')}, {'model': 'gemini-4-neon', 'prompt': 'go on', 'cut': None})
        self.assertEqual(self.m.got('busy'), [], 'it counts from the next message, so nothing is asked')
        n = len(self.m.got('resume'))
        for body in ({'model': 'opus'}, {'model': 'gemini-4-neon', 'flags': [['--chrome']]}, {'model': 'gemini-4-neon', 'computer': True}, {'model': 'gemini-4-neon', 'when': 'soon'}):
            self.fails(app, 400, '/api/relaunch', **dict(chat, **body))
        self.fails(app, 400, '/api/action', verb='relaunch', flags={'perm': ['plan']}, **chat)
        self.fails(app, 400, '/api/action', verb='relaunch', flags={}, **chat)
        self.assertEqual(len(self.m.got('resume')), n)
        self.m.row.update(agent='claude')
        app.fleet.poll()
        self.fails(app, 400, '/api/relaunch', **dict(chat, model='gemini-4-neon'))

    def test_once_requires_a_helper_that_can_restore_the_model(self):
        app = self.pickable()
        with self.assertRaises(server.HttpError):
            app._acp_switch('desk', SID, 'gemini-4-neon', None, when='once')
        self.m.features = self.m.features + ['model_once']
        app.fleet.poll()
        self.wait(app, app._acp_switch('desk', SID, 'gemini-4-neon', None, when='once')['job'])
        self.assertTrue(self.m.got('resume')[-1]['model_once'])

    def hold_retry(self, app):
        retry, waiting, release = threading.Event(), threading.Event(), threading.Event()

        def pause(seconds):
            if release.is_set():
                return
            # Only the first job exists until it asks to retry. Its successor
            # must wait for its turn before the retry can proceed.
            (waiting if retry.is_set() else retry).set()
            if not release.wait(30):
                raise AssertionError('Retry never released')
        app.sleep = pause
        self.addCleanup(release.set)
        return retry, waiting, release

    def test_cancel_and_dispatch_of_a_waiting_turn_are_exclusive(self):
        app = self.pickable()
        app._drive = lambda jid: None
        jid = self.send(app)
        app._set(jid, step='waiting')
        real = app._call
        def cancel():
            return app.post('/api/job/cancel', {'job': jid})
        calls = []
        def call(name, req):
            calls.append(req['verb'])
            with self.assertRaises(server.HttpError) as refused:
                cancel()
            self.assertEqual(refused.exception.code, 409)
            return {'job': 'accepted'}
        app._call = call
        app._reach(jid, 'desk', app.jobs[jid]['plan']['req'])
        self.assertEqual(calls, ['say'])

        app._call = real
        jid = self.send(app, mid='message-2')
        app._call = call
        app.sleep = lambda _: self.fail('Cancelled turn kept waiting')
        app._set(jid, step='waiting')
        cancel()
        with self.assertRaisesRegex(server.HttpError, 'Cancelled'):
            app._in_turn(jid)
        with self.assertRaisesRegex(server.HttpError, 'Cancelled'):
            app._reach(jid, 'desk', app.jobs[jid]['plan']['req'])
        self.assertEqual(calls, ['say'])

    def test_a_message_never_overtakes_a_change_of_the_model(self):
        app = self.pickable()
        order, real = [], app._call
        retry, waiting, gate = self.hold_retry(app)
        def call(name, req, timeout=40):
            if req['verb'] in ('say', 'resume'):
                order.append(req['verb'])
                if order == ['resume']:  # the first try doesn't get there, and the next one only after the message was given
                    raise server.HttpError(502, 'no route')
            return real(name, req, timeout)
        app._call = call
        first = app.post('/api/relaunch', {'machine': 'desk', 'sid': SID, 'model': 'gemini-4-neon', 'effort': 'low'})['job']
        self.assertTrue(retry.wait(10))
        second = self.send(app)
        self.assertTrue(waiting.wait(10))
        self.assertEqual(order, ['resume'])
        gate.set()
        self.assertEqual((self.wait(app, first)['state'], self.wait(app, second)['state'], order), ('done', 'done', ['resume', 'resume', 'say']))

    def test_two_messages_behind_a_change_keep_their_order(self):
        app = self.pickable()
        order, real = [], app._call
        first, waiting = threading.Event(), threading.Event()
        local = threading.local()
        in_turn = app._in_turn
        behind = {text: threading.Event() for text in ('one', 'two')}
        gate = threading.Event()
        self.addCleanup(gate.set)

        def observe(jid):
            local.text = app.jobs[jid]['plan']['req'].get('text')
            in_turn(jid)

        def pause(seconds):
            text = getattr(local, 'text', None)
            if text in behind:
                behind[text].set()
                gate.wait(30)
            if first.is_set() and text == 'two':
                waiting.set()

        def call(name, req, timeout=40):
            if req['verb'] in ('say', 'resume'):
                if req['verb'] == 'resume':
                    gate.wait(30)
                elif req['text'] == 'one':
                    first.set()
                    if not waiting.wait(10):
                        raise AssertionError('Second message never waited its turn')
                order.append(req.get('text') or req['verb'])
            return real(name, req, timeout)
        app._call, app._in_turn, app.sleep = call, observe, pause
        jobs = [app.post('/api/relaunch', {'machine': 'desk', 'sid': SID, 'model': 'gemini-4-neon'})['job']]
        jobs += [app.post('/api/message', {'machine': 'desk', 'sid': SID, 'text': t})['job'] for t in ('one', 'two')]
        for blocked in behind.values():
            self.assertTrue(blocked.wait(10))
        for jid in jobs[1:]:
            self.assertEqual(app.jobs[jid]['step'], 'waiting')
            self.assertIn('model change', app.jobs[jid]['note'])
        gate.set()
        self.assertEqual(([self.wait(app, j)['state'] for j in jobs], order), (['done'] * 3, ['resume', 'one', 'two']))

    def test_a_change_never_overtakes_a_message(self):
        app = self.pickable()
        order, real = [], app._call
        retry, waiting, gate = self.hold_retry(app)
        def call(name, req, timeout=40):
            if req['verb'] in ('say', 'resume'):
                order.append(req['verb'])
                if order == ['say']:
                    raise server.HttpError(502, 'no route')
            return real(name, req, timeout)
        app._call = call
        first = self.send(app)
        self.assertTrue(retry.wait(10))
        second = app.post('/api/relaunch', {'machine': 'desk', 'sid': SID, 'model': 'gemini-4-neon'})['job']
        self.assertTrue(waiting.wait(10))
        gate.set()
        self.wait(app, first), self.wait(app, second)
        self.assertEqual(order, ['say', 'say', 'resume'])

    def test_a_change_that_failed_takes_the_message_behind_it_along(self):
        app = self.pickable()
        gate, real = threading.Event(), app._call
        waiting = threading.Event()
        self.addCleanup(gate.set)
        app.sleep = lambda _: (waiting.set(), gate.wait(30))
        def call(name, req, timeout=40):
            if req['verb'] == 'resume':
                gate.wait(30)
                raise server.HttpError(409, 'no')
            return real(name, req, timeout)
        app._call = call
        first = app.post('/api/relaunch', {'machine': 'desk', 'sid': SID, 'model': 'gemini-4-neon'})['job']
        second = self.send(app)
        self.assertTrue(waiting.wait(10))
        gate.set()
        self.assertEqual(self.wait(app, first)['state'], 'error')
        j = self.wait(app, second)
        self.assertEqual((j['state'], self.m.got('say')), ('error', []))
        self.assertIn("wasn't sent", j['error'])
        self.assertEqual(self.wait(app, self.send(app))['state'], 'done')  # sent again by the person, it goes

    def test_a_model_change_can_fail_after_the_computer_accepts_it(self):
        app = self.pickable()
        accepted, release, waiting = threading.Event(), threading.Event(), threading.Event()
        self.addCleanup(release.set)

        def watch(*args, **kwargs):
            accepted.set()
            release.wait(30)
            return {'state': 'error', 'error': 'model unavailable'}

        app._watch = watch
        app.sleep = lambda _: (waiting.set(), release.wait(30))
        first = app.post('/api/relaunch', {'machine': 'desk', 'sid': SID, 'model': 'gemini-4-neon'})['job']
        self.assertTrue(accepted.wait(10))
        second = self.send(app)
        self.assertTrue(waiting.wait(10))
        release.set()
        self.assertEqual(self.wait(app, first)['state'], 'error')
        self.assertEqual((self.wait(app, second)['state'], self.m.got('say')), ('error', []))

    def test_a_message_that_gets_going_after_the_change_failed_is_not_sent_either(self):
        app = self.pickable()
        now = app.clock()
        app.clock = lambda: now  # failure, submission and the deliberate retry all have the same timestamp
        gate, late, real, turn = threading.Event(), threading.Event(), app._call, app._in_turn
        self.addCleanup(gate.set)
        self.addCleanup(late.set)
        def call(name, req, timeout=40):
            if req['verb'] == 'resume':
                gate.wait(30)
                raise server.HttpError(409, 'no')
            return real(name, req, timeout)
        def in_turn(jid):
            if app.jobs[jid]['plan']['req']['verb'] == 'say':
                late.wait(30)
            return turn(jid)
        app._call, app._in_turn = call, in_turn
        first = app.post('/api/relaunch', {'machine': 'desk', 'sid': SID, 'model': 'gemini-4-neon'})['job']
        second = self.send(app)
        gate.set()
        self.assertEqual(self.wait(app, first)['state'], 'error')
        late.set()
        self.assertEqual((self.wait(app, second)['state'], self.m.got('say')), ('error', []))
        self.assertEqual(self.wait(app, self.send(app))['state'], 'done')

    def test_a_message_with_a_new_model_waits_for_an_open_question(self):
        app = self.pickable()
        self.m.row.update(status='waiting')
        app.fleet.poll()
        with self.assertRaises(server.HttpError) as e:
            app._acp_switch('desk', SID, 'gemini-4-neon', None, 'go on')
        self.assertEqual((e.exception.code, 'Answer that first' in str(e.exception), self.m.got('resume')), (409, True, []))
        self.wait(app, app._acp_switch('desk', SID, 'gemini-4-neon', None)['job'])
        self.wait(app, app._acp_switch('desk', SID, 'gemini-4-neon', 'low', 'go on', 'now')['job'])
        self.assertEqual(len(self.m.got('resume')), 2)

    def test_one_that_macos_would_ask_about_says_what_to_do(self):
        app = self.pickable()
        self.m.agy = {'state': 'unknown', 'held': True}
        a = self.desk(app)[ME]
        self.assertEqual((a['state'], 'install' in a, 'held' in a), ('unknown', False, False))
        self.assertIn('open Terminal on that Mac, run agy once', a['why'])
        said = fleet.clean_setup({k: {'here': True, 'held': True, 'version': None, 'update': None} for k in ('claude', 'codex')})
        for k, v in fleet.setup_view(said, 'mac').items():
            self.assertEqual((v['state'], v['action'], v['command']), ('unknown', None, None))
            self.assertIn(f'run {k} once and choose Open', v['why'])

    def test_why_there_is_no_list(self):
        app = self.pickable()
        self.m.agy = dict(OK, models_why='prompt')
        self.assertIn('password prompt', self.desk(app)[ME]['models_note'])
        self.assertIn('password prompt', str(self.fails(app, 409, '/api/new', machine='desk', agent=ME, folder='p', prompt='hi', model='gemini-4-neon')))
        self.m.agy = dict(OK, models_why='<b>')
        self.assertNotIn('models_note', self.desk(app)[ME])

    def test_a_claude_model_in_antigravity_is_not_one_of_claude_code(self):
        app = self.pickable()
        before = app.get('/api/models', {})
        self.m.row.update(model='claude-opus-9-9')
        app.fleet.poll()
        self.assertEqual(app.get('/api/models', {}), before)

    def test_a_windows_computer_over_ssh_is_refused_before_a_chat_starts(self):
        app = self.app()
        for said in ({'state': 'ok', 'signed_in': None}, {'state': 'signed_out', 'signed_in': None}):  # (as an older helper says it, and a new one)
            self.m.agy = dict(OK, can_sign_in=False, **said)
            self.assertEqual(self.desk(app)['antigravity']['state'], 'signed_out')
            e = self.fails(app, 409, '/api/new', machine='desk', agent=ME, folder='', prompt='hi')
            self.assertIn("can't start on", str(e))
            self.assertIn('Link that computer with the Switchboard node', str(e))
        self.assertEqual(self.m.got('start'), [])
        self.m.agy = dict(OK, can_sign_in=False)  # somebody is signed in there all the same
        self.assertEqual(self.desk(app)['antigravity']['state'], 'ok')
        self.assertTrue(app.post('/api/new', {'machine': 'desk', 'agent': ME, 'folder': '', 'prompt': 'hi'})['ok'])

    def test_what_is_needed_first_reaches_the_app(self):
        app = self.app()
        self.m.said['start'] = {'ok': False, 'error': 'Sign in first.', 'need': 'sign_in'}
        jid = app.post('/api/new', {'machine': 'desk', 'agent': ME, 'folder': 'p', 'prompt': 'hi'})['job']
        self.wait(app, jid)
        self.assertEqual((app.jobs[jid]['need'], app.jobs[jid]['maybe_sent']), ('sign_in', False))

    def send(self, app, text='more', mid='message-1', **kw):
        return app.post('/api/message', dict({'machine': 'desk', 'sid': SID, 'text': text, 'id': mid}, **kw))['job']

    def test_voice_then_typing_do_not_cycle_behind_a_deferred_acp_turn(self):
        app = self.app()
        app._drive = lambda jid: None  # inspect the order before any helper call
        self.m.features.extend(['wait_awake', 'acp_wait_awake'])
        self.m.row['status'] = 'busy'
        app.fleet.poll()
        body = dict(machine='desk', sid=SID, text='Later', id='message-a', wake=False, when='idle')
        ua = 'Mozilla/5.0 SwitchboardApp/1'
        later = app.post('/api/message', body, ua)['job']
        voice = app.post('/api/message', dict(body, text='First', id='message-b', wake=True, voice=True), ua)['job']
        typed = app.post('/api/message', dict(body, text='Second', id='message-c', wake=True), ua)['job']
        self.assertEqual(app.jobs[later]['plan']['after_messages'], [voice, typed])
        app.sleep = lambda _: self.fail('an immediate send waited for the deferred message')
        app._in_turn(voice)
        app.jobs[voice]['state'] = 'done'
        app._in_turn(typed)

    def test_an_ordinary_send_passes_a_deferred_acp_turn(self):
        app = self.app()
        self.m.features.extend(['wait_awake', 'acp_wait_awake'])
        self.m.row['status'] = 'busy'
        app.fleet.poll()
        body = dict(machine='desk', sid=SID, text='Later', id='message-a', wake=False, when='idle')
        ua = 'Mozilla/5.0 SwitchboardApp/1'
        first = app.post('/api/message', body, ua)['job']
        second = app.post('/api/message', dict(body, text='Now', id='message-b', wake=True), ua)['job']
        self.wait(app, second)
        self.assertEqual([r['text'] for r in self.m.got('say')], ['Now'])
        self.m.row['status'] = 'idle'
        app.fleet.poll()
        self.wait(app, first)
        self.assertEqual([r['text'] for r in self.m.got('say')], ['Now', 'Later'])

    def test_a_message_goes_there_also_while_it_works(self):
        app = self.app()
        self.m.row['status'] = 'busy'
        app.fleet.poll()
        a = self.send(app)
        self.assertEqual(self.send(app), a, 'the same message')
        b = self.send(app, 'now', 'message-2', when='now')
        self.wait(app, a), self.wait(app, b)
        got = {r['text']: r for r in self.m.got('say')}
        self.assertEqual((len(self.m.got('say')), got['more'].get('cut'), got['now'].get('cut')), (2, None, True))
        self.assertNotEqual(got['more']['job'], got['now']['job'])
        self.assertEqual(self.m.got('resume'), [])
        self.m.row['status'] = 'waiting'
        app.fleet.poll()
        self.wait(app, self.send(app, 'x', 'message-3'))  # a question never locks a chat (#965)
        self.assertEqual([r['text'] for r in self.m.got('say')][-1], 'x')

    def test_sent_again_after_an_error_it_goes_under_the_same_id(self):
        app = self.app()
        self.m.said['say'] = {'ok': False, 'error': 'boom'}
        a = self.send(app)
        self.wait(app, a)
        self.assertIs(app.jobs[a]['maybe_sent'], False)
        del self.m.said['say']
        b = self.send(app)
        self.wait(app, b)
        self.assertNotEqual(a, b)
        self.assertEqual(app.jobs[b]['state'], 'done')
        self.assertEqual(len({r['job'] for r in self.m.got('say')}), 1)

    def test_tried_again_without_an_answer_it_keeps_its_id(self):
        app = self.app()
        self.m.lost = 1
        a = self.send(app)
        self.wait(app, a)
        self.assertEqual(app.jobs[a]['state'], 'done')
        self.assertEqual({r['job'] for r in self.m.got('say') + [dict(r, job=r['id']) for r in self.m.got('job')]}, {self.m.got('say')[0]['job']})

    def test_a_terminal_for_install_update_and_sign_in(self):
        app = self.app()
        app.terms.login_ticket = lambda name, token, host: {'ok': True, 'ws': 'ws://x', 'bg': token}
        for op in ('install', 'update'):
            r = app.post('/api/accounts', {'op': op, 'machine': 'desk', 'agent': ME, 'command': 'rm x', 'name': 'x', 'method': 'y'})
            self.assertEqual((r['action'], r['ws']), (op, 'ws://x'))
            self.assertEqual(self.m.got(f'agent_{op}'), [{'verb': f'agent_{op}', 'agent': ME, 'running': 0}])
        app.post('/api/accounts', {'op': 'login', 'machine': 'desk', 'account': ME, 'method': 'device'})
        self.assertEqual(self.m.got('account_login')[-1]['method'], 'device')
        r = app.post('/api/accounts', {'op': 'status', 'machine': 'desk', 'account': ME, 'refresh': True})
        self.assertEqual((r[ME]['state'], r[ME]['signed_in']), ('signed_out', False))
        self.assertNotIn('brew', r[ME])

    def test_claude_code_and_codex_with_antigravity_off(self):
        app = self.app(on=False)
        app.terms.login_ticket = lambda name, token, host: {'ok': True, 'ws': 'ws://x', 'bg': token}
        self.assertEqual(self.desk(app)['agent_setup'], {
            'claude': {'version': '2.1.300', 'action': 'update', 'command': 'claude update', 'page': 'https://code.claude.com/docs/en/setup'},
            'codex': {'version': None, 'action': 'install', 'command': 'curl -fsSL https://chatgpt.com/codex/install.sh | sh',
                      'page': 'https://learn.chatgpt.com/docs/codex/cli'}})
        self.m.setup = {'codex': {'here': True, 'version': '0.1.0', 'update': 'codex update; rm x'}, 'x': 1}
        self.assertEqual({k: (v['action'], v['command']) for k, v in self.desk(app)['agent_setup'].items()}, {'codex': (None, None)})
        self.assertEqual(app.post('/api/accounts', {'op': 'install', 'machine': 'desk', 'agent': 'codex'})['ws'], 'ws://x')
        self.fails(app, 400, '/api/accounts', op='install', machine='desk', agent='gemini')
        self.fails(app, 400, '/api/accounts', op='install', machine='desk')
        self.m.features = ['accounts']
        app.fleet.poll()
        self.assertIn('Update Switchboard', str(self.fails(app, 409, '/api/accounts', op='update', machine='desk', agent='claude')))

    def test_one_that_has_not_answered_is_unknown(self):
        app = self.app()
        self.m.agy = {'state': 'unknown', 'version': None}
        a = self.desk(app)[ME]
        self.assertEqual((a['state'], a['version']), ('unknown', None))
        self.assertIn('antigravity.google/cli/install', a['install']['command'])

    def test_claude_code_that_was_slow_is_unknown_and_asked_again_on_a_press(self):
        app = self.app(on=False)
        slow = {'here': True, 'version': None, 'update': None, 'slow': True}
        gone = {'here': False, 'version': None, 'update': None}
        self.m.setup = {'claude': slow, 'codex': gone}
        a = self.desk(app)['agent_setup']
        self.assertEqual((a['claude']['state'], a['claude']['action'], 'state' in a['codex']), ('unknown', 'install', False))
        self.m.said['accounts'] = {'agent_setup': {'claude': {'here': True, 'version': '2.1.300', 'update': 'claude update'}}}
        body = {'op': 'status', 'machine': 'desk', 'agent': 'claude', 'refresh': True}
        r = app.post('/api/accounts', body)
        self.assertEqual((r['agent_setup']['claude']['version'], 'state' in r['agent_setup']['claude']), ('2.1.300', False))
        self.assertEqual(self.m.got('accounts'), [{'verb': 'accounts', 'agent': 'claude', 'refresh': True}])
        self.m.features = ['accounts']
        app.fleet.poll()
        self.fails(app, 409, '/api/accounts', **body)

    def test_a_message_right_after_the_chat_started(self):
        new, sid = {'agent': ME, 'kind': 'background', 'status': 'idle'}, SID.replace('4', '5')
        for agent in (ME, 'claude'):
            app = self.app()
            rows = []
            call = self.m.__call__
            app.fleet.transport = lambda target, req, timeout: dict(call(target, req, timeout), sessions=rows) if req['verb'] == 'list' else call(target, req, timeout)
            app.fleet.poll()
            lists = len(self.m.got('list'))
            body = {'machine': 'desk', 'sid': sid, 'text': 'hi', 'id': 'message-9'}
            self.assertEqual(str(self.fails(app, 404, '/api/message', **body)), "That chat isn't on the list anymore.")
            self.assertEqual(len(self.m.got('list')), lists + 1, 'it looked once more')
            rows.append(sess(sid, title='New', **dict(new, agent=agent)))
            self.assertTrue(app.post('/api/message', body).get('job') if agent == ME else app.flags_view('desk', sid)['ok'], agent)
            rows.clear()
            app.fleet.poll()
            app.fleet.state['desk']['online'] = False
            lists = len(self.m.got('list'))
            self.fails(app, 409, '/api/message', **dict(body, id='message-10'))  # (off: nobody can say the chat is gone)
            self.assertEqual(len(self.m.got('list')), lists, 'one that is off is not waited for')

    def test_an_update_under_a_running_chat_asks_first(self):
        app = self.app(on=False)
        app.terms.login_ticket = lambda name, token, host: {'ok': True, 'ws': 'ws://x', 'bg': token}
        self.m.row = {'agent': 'codex', 'kind': 'background', 'status': 'idle'}
        app.fleet.poll()
        body = {'op': 'update', 'machine': 'desk', 'agent': 'codex'}
        r = app.post('/api/accounts', body)
        self.assertEqual((r['ok'], r['need'], r['running']), (False, 'running', 1))
        self.assertIn('1 Codex chat is running', r['error'])
        self.assertEqual(self.m.got('agent_update'), [])
        self.assertEqual(app.post('/api/accounts', dict(body, anyway=True))['ws'], 'ws://x')
        self.assertEqual(self.m.got('agent_update'), [{'verb': 'agent_update', 'agent': 'codex', 'running': 1}])
        self.assertEqual(app.post('/api/accounts', dict(body, agent='claude'))['ws'], 'ws://x', 'no Claude Code chat runs')
        # one that gave no version can be installed again, and that asks as well
        self.m.setup = {'codex': {'here': True, 'version': None, 'update': None}}
        self.assertEqual(self.desk(app)['agent_setup']['codex']['action'], 'install')
        self.assertEqual(app.post('/api/accounts', dict(body, op='install'))['need'], 'running')
        self.assertEqual(self.m.got('agent_install'), [])

    def test_whether_codex_is_signed_in_at_its_normal_place(self):
        for yes in (True, False, None):  # (#915) None: nobody can say
            x = fleet.setup_view(fleet.clean_setup({'codex': {'here': True, 'version': '0.179.0', 'update': None, **({} if yes is None else {'signed_in': yes})}}), 'macos')
            self.assertIs(x['codex'].get('signed_in'), yes)

    def test_windows_codex_install_update_and_check_again(self):
        app = self.app(on=False)
        call = app.fleet.transport
        def windows(target, req, timeout):
            reply = call(target, req, timeout)
            return dict(reply, os='windows', sessions=[]) if req['verb'] == 'list' else reply
        app.fleet.transport = windows
        app.terms.login_ticket = lambda name, token, host: {'ok': True, 'ws': 'ws://x', 'bg': token}
        body = {'machine': 'desk', 'agent': 'codex'}
        for action, version in [('install', '0.180.0'), ('update', '0.181.0')]:
            row = self.desk(app)['agent_setup']['codex']
            self.assertEqual(row['action'], action)
            if action == 'install':
                self.assertIn('install.ps1', row['command'])
            self.assertEqual(app.post('/api/accounts', dict(body, op=action))['ws'], 'ws://x')
            self.assertEqual(len(self.m.got('agent_' + action)), 1)
            self.m.setup['codex'] = {'here': True, 'version': version, 'update': 'codex update'}
            self.m.said['accounts'] = {'agent_setup': {'codex': dict(self.m.setup['codex'])}}
            checked = app.post('/api/accounts', dict(body, op='status', refresh=True))
            for view in (checked, self.desk(app)):
                row = view['agent_setup']['codex']
                self.assertEqual((row['version'], row['action']), (version, 'update'))

    def test_codex_installs_on_windows(self):
        said = lambda **x: fleet.setup_view(fleet.clean_setup({'codex': dict({'here': False, 'version': None, 'update': None}, **x)}), 'windows')['codex']
        self.assertEqual((said()['action'], said()['command'], 'state' in said()), ('install', 'irm https://chatgpt.com/codex/install.ps1 | iex', False))
        there = said(here=True, version='0.180.0', update='codex update')
        self.assertEqual((there['version'], there['action'], there['command']), ('0.180.0', 'update', 'codex update'))
        old = said(here=True, version='0.130.0', update='codex update', old_copy=True)
        self.assertEqual((old['version'], old['action'], old['command']), ('0.130.0', None, None))
        self.assertIn('irm https://chatgpt.com/codex/install.ps1 | iex and answer y', old['why'])
        unseen = said(here=True)
        self.assertEqual(unseen['state'], 'unknown')
        self.assertIn("Can't tell whether Codex", unseen['why'])
        slow = said(here=True, slow=True)
        self.assertEqual((slow['state'], 'why' in slow), ('unknown', False))

    def test_an_older_helper_on_windows_is_asked_to_update_first(self):
        app = self.app(on=False)
        app._os = lambda name: 'windows'
        self.m.setup = {'claude': {'here': True, 'version': '2.1.300', 'update': 'claude update'}}
        app.fleet.poll()
        with self.assertRaisesRegex(Exception, 'Update Switchboard on'):
            app.post('/api/accounts', {'op': 'install', 'machine': 'desk', 'agent': 'codex'})
        self.m.setup = {}

    def test_codex_on_windows_has_a_row_that_says_so_with_an_older_helper(self):
        said = fleet.clean_setup({'claude': {'here': True, 'version': '2.1.300', 'update': 'claude update'}})
        a = fleet.setup_view(said, 'windows')
        self.assertEqual({k: v for k, v in a['codex'].items() if k != 'why'}, {'version': None, 'action': None, 'command': None, 'page': fleet.SETUP_PAGES['codex'], 'state': 'unsupported'})
        self.assertIn('Update Switchboard there first', a['codex']['why'])
        self.assertEqual(a['claude']['action'], 'update')
        self.assertEqual([list(fleet.setup_view(*x)) for x in ((said, 'mac'), ({}, 'windows'), (None, 'windows'))], [['claude'], [], []])

    def test_a_key_set_for_every_program_reaches_the_apps(self):
        says = lambda k: fleet.setup_view(fleet.clean_setup({'claude': {'here': True, 'version': '2.1.300', 'update': 'claude update', 'key_set': k}}), 'windows')['claude']
        self.assertIs(says(True)['key_set'], True)
        self.assertEqual([k in says(v) for k, v in (('key_set', False), ('key_set', 'sk-1'))], [False, False])

    def test_the_first_install_of_claude_code_does_not_ask(self):
        app = self.app(on=False)
        app.terms.login_ticket = lambda name, token, host: {'ok': True, 'ws': 'ws://x', 'bg': token}
        rows = [sess(SID, title='Old')]
        call = app.fleet.transport  # `claude agents` can't start where there is no Claude Code
        app.fleet.transport = lambda target, req, timeout: dict(call(target, req, timeout), **({'agents_ok': False, 'sessions': rows} if req['verb'] == 'list' else {}))
        body = {'op': 'install', 'machine': 'desk', 'agent': 'claude'}
        self.m.setup = {'claude': {'here': False, 'version': None, 'update': None}}
        app.fleet.poll()
        self.assertEqual(app.post('/api/accounts', body).get('need'), 'running', 'chats of it are there, so it may be somewhere else')
        rows.clear()
        app.fleet.poll()
        self.assertEqual(app.post('/api/accounts', body).get('ws'), 'ws://x')
        self.m.setup = {}
        app.fleet.poll()
        self.assertEqual(app.post('/api/accounts', body).get('need'), 'running', 'the look failed')
        self.m.setup = {'claude': {'here': True, 'version': None, 'update': None}}
        app.fleet.poll()
        r = app.post('/api/accounts', body)
        self.assertEqual((r['need'], r['running']), ('running', None), 'there, and it gave no version')
        self.assertIn('An install can disturb', r['error'])


if __name__ == '__main__':
    unittest.main()
