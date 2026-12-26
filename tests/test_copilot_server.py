"""GitHub Copilot through the server, on a made-up computer: the setting, that only a helper which knows it gets one, its models, its folder
question and its switch for answers. What it shares with the others over ACP is in test_agy_server.py and test_opencode_server.py."""
import unittest
from tests import test_agy_server as agy
from tests.test_server_jobs import SID
import fleet

ME = 'copilot'
MODELS = [{'id': 'auto', 'label': 'Auto'}, {'id': 'large-1', 'label': 'Large'}]
OK = {'state': 'ok', 'version': '1.0.129', 'need': '1.0.129', 'signed_in': None, 'checked': None, 'brew': None, 'can_sign_in': True, 'models': MODELS}
NEW = dict(machine='desk', agent=ME, folder='p', prompt='hi')


class Computer(agy.Agy):
    def __init__(self):
        super().__init__()
        self.features, self.cop = self.features + [ME, 'handover', 'sub_chats'], dict(OK)

    def __call__(self, target, req, timeout):
        r = super().__call__(target, req, timeout)
        if req['verb'] == 'list':
            return dict(r, copilot=self.cop)
        return {'ok': True, ME: self.cop} if req['verb'] == 'accounts' and req.get('agent') == ME else r


class CopilotServerTest(agy.AgyServerTest):
    """Only what is below: Antigravity's own tests don't run again."""
    def app(self, on=True, old=False):
        m = Computer()
        if old:
            m.features.remove(ME)
            m.cop = None
        app = self.make(m)
        app._poll_soon = lambda *a, **k: None
        app.post('/api/prefs', {ME: on})
        app.fleet.poll()
        return app

    def test_an_older_helper_never_gets_one(self):
        app = self.app(old=True)
        self.assertNotIn(ME, self.desk(app))
        self.assertFalse({ME, 'copilot_model'} & set(self.desk(app)['features']))
        for path, body in (('/api/new', NEW), ('/api/handover', dict(machine='desk', sid=SID, agent=ME)), ('/api/new', dict(NEW, model='large-1'))):
            self.assertIn('Update Switchboard on', str(self.fails(app, 409, path, **body)))
        for op in ('install', 'update', 'login', 'status'):
            self.fails(app, 409, '/api/accounts', op=op, machine='desk', agent=ME)
        self.assertEqual([r['verb'] for r in self.m.calls if r['verb'] != 'list'], [])
        app._os = lambda name: 'windows'
        self.assertEqual(str(self.fails(app, 409, '/api/new', **NEW)), 'GitHub Copilot chats run on macOS and Linux for now.')

    def test_off_and_on(self):
        app = self.app(on=False)
        self.assertNotIn(ME, self.desk(app))
        self.assertEqual(str(self.fails(app, 409, '/api/new', **NEW)), 'GitHub Copilot is turned off in Switchboard.')
        self.assertIs(self.m.got('list')[-1]['options']['copilot_chats'], False)
        app.post('/api/prefs', {ME: True})
        self.assertIs(app.sessions()['prefs'][ME], True)
        self.assertEqual({k: v for k, v in OK.items() if k not in ('brew', 'models')}, self.desk(app)[ME])
        self.assertIs(self.m.got('list')[-1]['options']['copilot_chats'], True)
        self.wait(app, app.post('/api/new', dict(NEW, model='large-1'))['job'])
        self.assertEqual([self.m.got('start')[-1][k] for k in ('agent', 'model')], [ME, 'large-1'])

    def test_the_question_about_a_folder_comes_before_the_start(self):
        app = self.app()
        self.m.said['folder_check'] = {'ok': False, 'error': 'It has settings.', 'need': 'trust', 'folder_shown': '~/p', 'declined': False, 'own': 'new'}
        self.assertEqual(self.fails(app, 409, '/api/new', **NEW).extra['own'], 'new')
        self.assertEqual((self.m.got('folder_check')[-1]['agent'], self.m.got('start')), (ME, []))

    def test_its_models(self):
        app = self.app()
        r = app.get('/api/models', {'agent': [ME]})
        self.assertEqual(([(m['id'], m['label']) for m in r['models']], r['source']), ([('auto', 'Auto'), ('large-1', 'Large')], ME))
        self.assertIn('copilot_model', self.desk(app)['features'])
        for bad in (dict(model='large'), dict(model='large-1', effort='high')):
            self.fails(app, 400, '/api/new', **dict(NEW, **bad))

    def test_install_and_update(self):
        for have, want in (({'state': 'missing', 'version': None}, 'curl -fsSL https://gh.io/copilot-install | bash'), ({'state': 'old', 'version': '1.0.9'}, 'copilot update')):
            self.assertEqual(fleet.acp_view(fleet.clean_acp(dict(OK, **have), ME), 'mac', ME)['install']['command'], want)

    def test_its_answers_have_a_switch_of_their_own(self):
        app = self.app()
        asked = lambda: {k: v for k, v in app.fleet._list_req(app.fleet.machines['desk']).items() if k in fleet.ANSWERS}  # noqa: E731
        self.assertEqual(asked(), {})
        app.post('/api/machines', dict(op='copilot_answers', machine='desk', copilot_answers=True))
        self.assertEqual(asked(), {'copilot_answers': True})


for name in [n for n in dir(agy.AgyServerTest) if n.startswith('test_') and n not in vars(CopilotServerTest)]:
    setattr(CopilotServerTest, name, None)
del name


if __name__ == '__main__':
    unittest.main()
