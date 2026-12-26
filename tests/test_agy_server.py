"""Antigravity through the server: the setting, what the apps get, starting, sending, installing and signing in. The computer is made up."""
import unittest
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

    def test_a_new_chat(self):
        app = self.app()
        self.wait(app, app.post('/api/new', {'machine': 'desk', 'agent': ME, 'folder': 'p', 'prompt': 'hi', 'name': 'N', 'trust': True})['job'])
        r = self.m.got('start')[-1]
        self.assertEqual({k: r.get(k) for k in ('agent', 'folder', 'prompt', 'name', 'trust')},
                         {'agent': ME, 'folder': 'p', 'prompt': 'hi', 'name': 'N', 'trust': True})
        for more in ({'model': 'm'}, {'mode': 'plan'}, {'flags': ['--dangerously-skip-permissions']}, {'chrome': True}, {'machine': 'auto'},
                     {'account': 'work'}, {'prompt': 5}):
            self.fails(app, 400, '/api/new', **dict({'machine': 'desk', 'agent': ME, 'folder': 'p', 'prompt': 'hi'}, **more))
        self.assertEqual(len(self.m.got('start')), 1)
        self.m.features = ['answer']
        app.fleet.poll()
        self.assertIn('Update Switchboard', str(self.fails(app, 409, '/api/new', machine='desk', agent=ME, folder='p', prompt='hi')))

    def test_what_is_needed_first_reaches_the_app(self):
        app = self.app()
        self.m.said['start'] = {'ok': False, 'error': 'Sign in first.', 'need': 'sign_in'}
        jid = app.post('/api/new', {'machine': 'desk', 'agent': ME, 'folder': 'p', 'prompt': 'hi'})['job']
        self.wait(app, jid)
        self.assertEqual((app.jobs[jid]['need'], app.jobs[jid]['maybe_sent']), ('sign_in', False))

    def send(self, app, text='more', mid='message-1', **kw):
        return app.post('/api/message', dict({'machine': 'desk', 'sid': SID, 'text': text, 'id': mid}, **kw))['job']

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
        self.fails(app, 409, '/api/message', machine='desk', sid=SID, text='x', id='message-3')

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
        none = {'here': True, 'version': None, 'update': None}
        self.m.setup = {'claude': dict(none, slow=True), 'codex': none}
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
            self.fails(app, 404, '/api/message', **dict(body, id='message-10'))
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

    def test_codex_on_windows_has_a_row_that_says_so(self):
        said = fleet.clean_setup({'claude': {'here': True, 'version': '2.1.300', 'update': 'claude update'}})
        a = fleet.setup_view(said, 'windows')
        self.assertEqual(a['codex'], {'version': None, 'action': None, 'command': None, 'page': fleet.SETUP_PAGES['codex'], 'state': 'unsupported'})
        self.assertEqual(a['claude']['action'], 'update')
        self.assertEqual([list(fleet.setup_view(*x)) for x in ((said, 'mac'), ({}, 'windows'), (None, 'windows'))], [['claude'], [], []])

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
