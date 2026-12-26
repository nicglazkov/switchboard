"""OpenCode through the server: the setting, that only a computer whose helper knows it gets one, its models and its switch for answers.
The computer is made up; what Antigravity shares with it is in test_agy_server.py."""
import unittest
from tests import test_agy_server as agy
from tests.test_server_jobs import SID
import fleet, models, server

ME = 'opencode'
MODELS = [{'id': 'opencode/free-one', 'label': 'Free One'}, {'id': 'acme/large-high', 'label': 'Large'}]
OK = {'state': 'ok', 'version': '2.6.7', 'need': '2.6.7', 'signed_in': None, 'checked': None, 'brew': None, 'can_sign_in': True, 'models': MODELS}


class Computer(agy.Agy):
    def __init__(self):
        super().__init__()
        self.features, self.oc = self.features + [ME, 'handover', 'sub_chats'], dict(OK)

    def __call__(self, target, req, timeout):
        r = super().__call__(target, req, timeout)
        if req['verb'] == 'list':
            return dict(r, opencode=self.oc)
        return {'ok': True, 'opencode': self.oc} if req['verb'] == 'accounts' and req.get('agent') == ME else r


class OpenCodeServerTest(agy.AgyServerTest):
    """Only what is below: Antigravity's own tests don't run again."""
    def app(self, on=True, old=False):
        m = Computer()
        if old:  # 0.9.29: it starts Claude Code for an agent it doesn't know
            m.features.remove(ME)
            m.oc = None
        app = self.make(m)
        app._poll_soon = lambda *a, **k: None
        app.post('/api/prefs', {ME: on})
        app.fleet.poll()
        return app

    def test_an_older_helper_never_gets_one(self):
        app = self.app(old=True)
        self.assertNotIn(ME, self.desk(app))
        self.assertFalse({ME, 'opencode_model'} & set(self.desk(app)['features']))
        for path, body in (('/api/new', dict(folder='p', prompt='hi')), ('/api/handover', dict(sid=SID)), ('/api/handover', dict(sid=SID, preview=True)),
                           ('/api/new', dict(folder='p', prompt='hi', when={'at': 9e9})), ('/api/new', dict(folder='p', prompt='hi', model='acme/large-high'))):
            self.assertIn('Update Switchboard on', str(self.fails(app, 409, path, machine='desk', agent=ME, **body)))
        for op in ('install', 'update', 'login', 'status'):
            self.fails(app, 409, '/api/accounts', op=op, machine='desk', agent=ME)
        self.fails(app, 409, '/api/machines', op='opencode_answers', machine='desk', opencode_answers=True)
        self.assertEqual([r['verb'] for r in self.m.calls if r['verb'] != 'list'], [])

    def test_one_that_waited_is_not_sent_to_an_older_helper(self):
        app = self.app()
        drive, app._drive = app._drive, lambda jid: None
        jid = app.post('/api/new', dict(machine='desk', agent=ME, folder='p', prompt='hi'))['job']
        self.m.features.remove(ME)
        app.fleet.poll()
        drive(jid)
        self.assertEqual((app.jobs[jid]['state'], self.m.got('start')), ('error', []))
        self.assertIn('Update Switchboard on', app.jobs[jid]['error'])

    def test_off_and_on(self):
        app = self.app(on=False)
        self.assertNotIn(ME, self.desk(app))
        self.assertIs(app.sessions()['prefs'][ME], False)
        self.assertIn('turned off', str(self.fails(app, 409, '/api/new', machine='desk', agent=ME, folder='p', prompt='hi')))
        said = lambda: {k: v for k, v in self.m.got('list')[-1]['options'].items() if k in ('acp_chats', 'acp_cards', 'opencode_chats')}
        self.assertEqual(said(), {'opencode_chats': False})
        app.post('/api/prefs', {ME: True})
        self.assertEqual({k: v for k, v in OK.items() if k not in ('brew', 'models')}, self.desk(app)[ME])
        self.assertEqual(said(), {'opencode_chats': True}, 'nobody chose Antigravity, so its questions are no cards either')
        self.wait(app, app.post('/api/new', dict(machine='desk', agent=ME, folder='p', prompt='hi', model='acme/large-high'))['job'])
        r = self.m.got('start')[-1]
        self.assertEqual((r['agent'], r['model'], 'effort' in r), (ME, 'acme/large-high', False))

    def test_the_question_about_a_folder_comes_before_the_start(self):
        app = self.app()
        body = dict(machine='desk', agent=ME, folder='p', prompt='hi')
        no = {'ok': False, 'error': 'p has OpenCode settings of its own.', 'need': 'trust', 'folder_shown': '~/p', 'declined': False, 'own': 'new'}
        self.m.said['folder_check'] = no
        e = self.fails(app, 409, '/api/new', **body)
        self.assertEqual((str(e), e.extra), (no['error'], {k: no[k] for k in ('need', 'folder_shown', 'declined', 'own')}))
        self.assertEqual((self.m.got('folder_check')[-1]['agent'], self.m.got('start')), (ME, []))
        self.wait(app, app.post('/api/new', dict(body, trust=True))['job'])
        self.assertIs(self.m.got('start')[-1]['trust'], True)
        self.m.said['handover'] = no
        self.assertEqual(self.fails(app, 409, '/api/handover', machine='desk', sid=SID, agent=ME, say='go on').extra['own'], 'new')

    def test_not_on_windows(self):
        app = self.app(old=True)
        app._os = lambda name: 'windows'
        self.assertIn('run on macOS and Linux', str(self.fails(app, 409, '/api/new', machine='desk', agent=ME, folder='p', prompt='hi')))

    def test_its_models(self):
        app = self.app()
        r = app.get('/api/models', {'agent': [ME]})
        self.assertEqual([(m['id'], m['label'], m.get('efforts')) for m in r['models']], [('opencode/free-one', 'Free One', None), ('acme/large-high', 'Large', None)])
        self.assertEqual((r['agent'], r['source'], r['efforts']), (ME, ME, []))
        self.assertEqual(app.get('/api/models', {'agent': ['antigravity']})['models'], [])
        self.assertIn('opencode_model', self.desk(app)['features'])
        for bad in (dict(model='gpt'), dict(model='acme/large'), dict(model='acme/large-high', effort='high'), dict(effort='high')):
            self.fails(app, 400, '/api/new', machine='desk', agent=ME, folder='p', prompt='hi', **bad)
        self.m.row = {'agent': ME, 'kind': 'background', 'status': 'idle'}
        app.fleet.poll()
        self.wait(app, app.post('/api/relaunch', dict(machine='desk', sid=SID, model='opencode/free-one'))['job'])
        self.assertEqual(self.m.got('resume')[-1]['model'], 'opencode/free-one')

    def test_what_a_computer_says_is_checked(self):
        d = fleet.clean_acp(dict(OK, models=MODELS + [{'id': '--x', 'label': 'x'}, {'id': 'a b', 'label': 'x'}], brew='brew upgrade x; y'), ME)
        self.assertEqual((d['models'], d['brew']), (MODELS, None))
        self.assertEqual(models.acp_view([{ME: d}, {}], ME)['models'][0]['version'], 'opencode/free-one')
        for have, want in (({'state': 'missing', 'version': None}, 'curl -fsSL https://opencode.ai/v2/install | bash'), ({'state': 'old', 'version': '1.0.150'}, 'curl -fsSL https://opencode.ai/v2/install | bash'),
                           ({'state': 'old', 'version': '2.1.0'}, 'opencode upgrade')):
            self.assertEqual(fleet.acp_view(fleet.clean_acp(dict(OK, **have), ME), 'mac', ME)['install']['command'], want)

    def test_its_page_and_an_account_of_the_same_name(self):
        app = self.app()
        app.terms.login_ticket = lambda name, token, host: {'ok': True, 'ws': 'ws://x', 'bg': token}
        self.m.accounts = [{'id': ME, 'name': 'Mine', 'agent': 'claude', 'signed_in': True}]
        app.fleet.poll()
        self.assertEqual(app.post('/api/accounts', dict(op='status', machine='desk', agent=ME, refresh=True))[ME]['state'], 'ok')
        app.post('/api/accounts', dict(op='login', machine='desk', agent=ME))
        self.assertEqual(self.m.got('account_login')[-1]['agent'], ME)
        app.post('/api/prefs', {ME: False})
        app.post('/api/accounts', dict(op='login', machine='desk', account=ME))
        self.assertNotIn('agent', self.m.got('account_login')[-1], 'their own account works also while OpenCode is off')

    def test_its_answers_have_a_switch_of_their_own(self):
        app = self.app()
        asked = lambda: {k: v for k, v in app.fleet._list_req(app.fleet.machines['desk']).items() if k in fleet.ANSWERS}
        self.assertEqual(asked(), {})
        app.post('/api/machines', dict(op='opencode_answers', machine='desk', opencode_answers=True))
        self.assertEqual(asked(), {'opencode_answers': True})
        self.assertNotIn('opencode_answers', fleet.limited(app.fleet.machines['desk']))
        app.post('/api/machines', dict(op='opencode_answers', machine='desk', opencode_answers=False))
        self.assertEqual(asked(), {})

    def test_no_other_agent_is_taken(self):
        app = self.app()
        for agent in ('grok', 5, [ME]):
            with self.assertRaises(server.HttpError):
                app.post('/api/new', dict(machine='desk', agent=agent, folder='p', prompt='hi'))
        self.assertEqual(self.m.got('start'), [])


for name in [n for n in dir(agy.AgyServerTest) if n.startswith('test_') and n not in vars(OpenCodeServerTest)]:
    setattr(OpenCodeServerTest, name, None)
del name


if __name__ == '__main__':
    unittest.main()
