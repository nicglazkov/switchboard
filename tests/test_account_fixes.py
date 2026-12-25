"""Account fixes from an audit (docs/features/accounts.md, silk.md): ids that always pass their own check, the
default account carried across computers, endpoint leftovers that never reach a plain account, usage asked again
right after a sign-in or a saved key, no silent fall back to the default account, and custom APIs that work and say
nothing alarming about their balance."""
import json, os, sys, unittest
from pathlib import Path
from tempfile import mkdtemp
from tests.test_accounts import AccountsBase, Machines, MACH, T0, SID_W
from tests.test_rpc import NOW, SID_A
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, server  # noqa: E402

KEY = 'sk-standin-SECRET-0123456789'
INSTALL = dict(install=lambda p: p.mkdir(parents=True, exist_ok=True))


class IdTest(AccountsBase):
    def test_a_long_name_gets_an_id_that_passes_its_own_check(self):
        for name in ('Personal Anthropic plan Work', 'abcdefghijklmnopqrstuvw x', 'a' * 23 + ' b'):
            aid = self.sb.account_new_id(name, {'default'})
            self.assertTrue(self.sb.ACCOUNT_ID_RE.fullmatch(aid), (name, aid))
        a = self.sb.account_add({'name': 'Personal Anthropic plan Work'}, NOW, **INSTALL)['account']
        self.assertEqual([r['id'] for r in self.sb.accounts()], ['default', a['id']])
        taken = {'default', 'abcdefghijklmnopqrstu-x'}  # the -2 form cuts the base, and still passes
        aid = self.sb.account_new_id('abcdefghijklmnopqrstu-x', taken)
        self.assertTrue(self.sb.ACCOUNT_ID_RE.fullmatch(aid), aid)
        self.assertNotIn(aid, taken)
        self.assertTrue(self.sb.ACCOUNT_ID_RE.fullmatch(self.sb.account_new_id('abcdefghijklmnopqrst-uvwxyz', {'abcdefghijklmnopqrst-uvw'})))

    def test_the_default_name_is_refused_on_rename_as_on_add(self):
        self.add_work()
        with self.assertRaises(ValueError):
            self.sb.account_set({'account': 'work', 'name': 'default'}, NOW)
        self.assertEqual(self.sb.account_get('work')['name'], 'Work')
        self.sb.account_set({'account': 'default', 'name': 'Default'}, NOW)  # the default account keeps its own name


class DefaultCarriedTest(AccountsBase):
    def test_run_on_and_continue_on_name_the_default_account(self):
        self.add_work()
        got = []

        def call(method, path, body=None):
            got.append((method, path, body))
            return {'id': 'd-0123456789ab', 'machine': 'tower', 'job': 'j'}
        self.sb.mcp_tool('run_on', {'machine': 'auto', 'task': 'do it'}, call=call, me='desk', sid=SID_A)
        self.assertEqual(got[-1][2]['account'], 'default')  # a Default chat's task stays on Default there
        self.sb.mcp_tool('continue_on', {'machine': 'tower'}, call=call, me='desk', sid=SID_A, cwd=str(self.home))
        self.assertEqual(got[-1][2]['account'], 'default')
        os.environ['CLAUDE_CONFIG_DIR'] = str(self.work_home())
        try:
            self.sb.mcp_tool('continue_on', {'machine': 'tower', 'account': 'default'}, call=call, me='desk', sid=SID_W,
                             cwd=str(self.home))
            self.assertEqual(got[-1][2]['account'], 'default')  # a Work chat asking for Default gets Default
        finally:
            os.environ.pop('CLAUDE_CONFIG_DIR')


class EndpointLeftoversTest(AccountsBase):
    def setUp(self):
        super().setUp()
        self.sb.endpoint_get = lambda base, path, key, **k: (404, None)

    def test_a_plain_account_in_an_old_silk_folder_talks_to_anthropic(self):
        self.sb.account_add({'name': 'Work', 'preset': 'silk'}, NOW, **INSTALL)
        home = self.work_home()
        sp = home / 'settings.json'
        s = json.loads(sp.read_text())
        s['env']['MY_OWN'] = '1'
        sp.write_text(json.dumps(s), encoding='utf-8')
        self.sb.account_remove({'account': 'work'}, NOW, get_agents=lambda: [])
        self.assertTrue(home.is_dir())
        self.sb.account_add({'name': 'Work'}, NOW, **INSTALL)
        self.assertEqual(self.work_home(), home)
        s = json.loads(sp.read_text())
        self.assertEqual(s.get('env'), {'MY_OWN': '1'})
        self.assertNotIn('apiKeyHelper', s)
        self.assertNotIn('modelPicker', s)

    def test_dropping_the_endpoint_takes_its_settings_out(self):
        self.sb.account_add({'name': 'Work', 'preset': 'silk'}, NOW, **INSTALL)
        self.sb.account_set({'account': 'work', 'endpoint': None}, NOW)
        s = json.loads((self.work_home() / 'settings.json').read_text())
        self.assertNotIn('ANTHROPIC_BASE_URL', s.get('env') or {})
        self.assertNotIn('apiKeyHelper', s)

    def test_a_silk_env_is_never_passed_to_a_plain_chat(self):
        self.sb.account_add({'name': 'Personal', 'preset': 'silk'}, NOW, **INSTALL)
        self.add_work()
        silk = self.sb.account_env('personal', {})
        inherited = dict(silk, PATH='/bin', ANTHROPIC_BASE_URL_OTHER='x')
        for aid in ('default', 'work'):
            env = self.sb.account_env(aid, dict(inherited))
            for k in silk:
                if k != 'CLAUDE_CONFIG_DIR':
                    self.assertNotIn(k, env, (aid, k))
            self.assertEqual(env['PATH'], '/bin')
        # the user's own setting for the default account (a proxy, say) is not Silk's: it stays
        env = self.sb.account_env('default', {'ANTHROPIC_BASE_URL': 'https://proxy.example.com'})
        self.assertEqual(env['ANTHROPIC_BASE_URL'], 'https://proxy.example.com')

    def test_the_launcher_from_a_silk_hook_starts_clean(self):
        self.sb.account_add({'name': 'Personal', 'preset': 'silk'}, NOW, **INSTALL)
        silk = self.sb.account_env('personal', {})
        saved = {k: os.environ.get(k) for k in silk}
        os.environ.update(silk)
        spawned = []
        real = self.sb.subprocess.Popen
        self.sb.subprocess.Popen = lambda argv, **kw: spawned.append(kw['env'])
        try:
            self.sb._spawn_launcher()
        finally:
            self.sb.subprocess.Popen = real
            for k, v in saved.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
        for k in silk:
            self.assertNotIn(k, spawned[0], k)


class UsageSoonTest(AccountsBase):
    def failed(self, aid):
        self.sb._jput(self.sb._account_file(aid), {'v': self.sb.ACCOUNT_V, 'report': None, 'tried': NOW, 'error': 'no key'})

    def test_a_saved_key_asks_for_usage_at_the_next_poll(self):
        self.sb.endpoint_get = lambda base, path, key, **k: (404, None)
        self.sb.account_add({'name': 'Personal', 'preset': 'silk'}, NOW, **INSTALL)
        self.failed('personal')
        self.assertFalse(self.sb.account_due(NOW + 60, 900, 'personal'))
        self.sb.rpc_accounts('account_key', {'account': 'personal', 'key': KEY}, NOW + 60, None)
        self.assertTrue(self.sb.account_due(NOW + 61, 900, 'personal'))
        self.assertEqual(self.sb.account_cached('personal').get('error'), 'no key')  # kept until the next try

    def test_signing_in_asks_for_usage_at_the_next_poll(self):
        self.add_work()
        self.failed('work')
        self.sb.account_status('work', NOW, ask=lambda aid: {'signed_in': False, 'method': 'none'})
        self.sb.rpc({'verb': 'account_login', 'account': 'work'}, NOW + 30, agents=[])
        self.assertFalse(self.sb.account_due(NOW + 60, 900, 'work'))
        self.sb.account_status('work', NOW + 60, ask=lambda aid: {'signed_in': True, 'method': 'claude.ai'})
        self.assertTrue(self.sb.account_due(NOW + 61, 900, 'work'))
        self.sb._jput(self.sb._account_file('work'), {'v': self.sb.ACCOUNT_V, 'report': None, 'tried': NOW + 61, 'error': 'x'})
        self.sb.account_status('work', NOW + 62, fresh=True, ask=lambda aid: {'signed_in': True, 'method': 'claude.ai'})
        self.assertFalse(self.sb.account_due(NOW + 63, 900, 'work'))  # only the first signed-in answer


class GoneAccountTest(AccountsBase):
    def test_a_job_whose_account_is_gone_fails_and_never_runs_on_default(self):
        ran = []
        r = self.sb._run_job({'verb': 'start', 'account': 'gone', 'cwd': str(self.root), 'prompt': 'hi'},
                             runner=lambda *a: ran.append(a) or (0, ''), find_url=lambda bg: None,
                             make_handoff=lambda tp, sid: None, now=NOW)
        self.assertEqual(r['state'], 'error')
        self.assertIn("isn't on this computer", r['error'])
        self.assertEqual(ran, [])

    def test_a_question_for_a_gone_account_is_not_answered_by_default(self):
        import threading
        d = self.sb._asks_dir()
        self.sb._jput(d / 'q1.json', {'prompt': 'p', 'system': 's', 'created': __import__('time').time(), 'account': 'gone'})
        asked, stop = [], threading.Event()

        def wait(t):
            if (d / 'q1.result.json').exists():
                stop.set()
            return stop.wait(0.05)
        self.sb.ask_worker(stop, ask=lambda p, s: asked.append(self.sb.current_account()) or 'ok', wait=wait)
        r = json.loads((d / 'q1.result.json').read_text())
        self.assertFalse(r['ok'])
        self.assertIn("isn't on this computer", r['error'])
        self.assertEqual(asked, [])


class CustomApiTest(AccountsBase):
    LIST = {'data': [{'id': 'big-1'}, {'id': 'small-1'}]}

    def setUp(self):
        super().setUp()
        self.sb.endpoint_get = lambda base, path, key, **k: (200, self.LIST) if path == '/models' else (404, None)

    def add(self, **models):
        ep = {'base_url': 'https://api.example.com'}
        if models:
            ep['models'] = models
        return self.sb.account_add({'name': 'Work', 'preset': 'custom', 'endpoint': ep}, NOW, **INSTALL)['account']

    def test_unset_slots_get_the_first_listed_model(self):
        self.add()
        self.sb.rpc_accounts('account_key', {'account': 'work', 'key': KEY}, NOW, None)
        self.sb.endpoint_models_refresh('work', now=NOW)
        ep = self.sb.account_get('work')['endpoint']
        self.assertEqual((ep['models'].get('default'), ep['models'].get('small_fast')), ('big-1', 'big-1'))
        env = json.loads((self.work_home() / 'settings.json').read_text())['env']
        self.assertEqual((env['ANTHROPIC_MODEL'], env['ANTHROPIC_SMALL_FAST_MODEL']), ('big-1', 'big-1'))
        # Claude Code's background calls use the haiku alias: it must not reach the API as a Claude model id
        self.assertEqual({env[v] for v in ('ANTHROPIC_DEFAULT_HAIKU_MODEL', 'ANTHROPIC_DEFAULT_OPUS_MODEL',
                                           'ANTHROPIC_DEFAULT_SONNET_MODEL', 'ANTHROPIC_DEFAULT_FABLE_MODEL')}, {'big-1'})
        self.assertNotIn('default', ep.get('pinned') or [])  # it follows the list from here, as Silk's slots do

    def test_the_users_own_slots_stay(self):
        self.add(default='small-1')
        self.sb.rpc_accounts('account_key', {'account': 'work', 'key': KEY}, NOW, None)
        self.sb.endpoint_models_refresh('work', now=NOW)
        m = self.sb.account_get('work')['endpoint']['models']
        self.assertEqual((m['default'], m['small_fast']), ('small-1', 'big-1'))

    def refresh_with(self, ids, now=NOW, **models):
        self.LIST = {'data': [{'id': i} for i in ids]}
        self.add(**models)
        self.sb.rpc_accounts('account_key', {'account': 'work', 'key': KEY}, NOW, None)
        return self.sb.endpoint_models_refresh('work', now=now)

    def test_a_pick_past_the_picker_limit_stays_and_is_shown(self):
        notes = self.refresh_with([f'model-{chr(97 + i // 26)}{chr(97 + i % 26)}' for i in range(60)], default='model-bx')
        a = self.sb.account_get('work')
        self.assertEqual((notes, a['endpoint']['models']['default']), ([], 'model-bx'))
        env = json.loads((self.work_home() / 'settings.json').read_text())['env']
        self.assertEqual(env['ANTHROPIC_MODEL'], 'model-bx')
        for shown in ([p['model'] for p in a['endpoint']['picker']], [m['id'] for m in self.sb.account_wire(a, NOW)['models']]):
            self.assertEqual((len(shown), shown[0], shown[-1]), (self.sb.ENDPOINT_PICKER_MAX, 'model-aa', 'model-bx'))
        self.assertTrue(self.sb.model_ok('model-ca', 'work'))  # offered, though the picker has no room for it

    def test_the_version_counts_before_the_date(self):
        old, new = 'deepseek-v4-flash-0915', 'deepseek-v4.1-flash-1214'
        self.assertEqual(self.sb.endpoint_newer(old, [old, new]), new)
        self.assertIsNone(self.sb.endpoint_newer(new, [old, new]))
        self.assertEqual(self.sb.endpoint_closest('deepseek-v3-flash-0101', [old, new]), new)
        self.assertEqual(self.sb.endpoint_newer(old, [old, 'deepseek-v4-flash-1001']), 'deepseek-v4-flash-1001')
        self.assertIsNone(self.sb.endpoint_newer('gpt-5.1-2025-01-02', ['gpt-5-2025-12-14']))
        self.assertEqual(self.sb.endpoint_newer('gpt-5-2025-08-07', ['gpt-5-2025-12-01']), 'gpt-5-2025-12-01')

    def test_no_balance_is_not_an_error(self):
        self.add()
        self.sb.rpc_accounts('account_key', {'account': 'work', 'key': KEY}, NOW, None)
        c = self.sb.refresh_account(NOW, account='work')
        self.assertIsNone(c['error'])
        u = self.sb.account_wire(self.sb.account_get('work'), NOW)['usage']
        self.assertIsNone(u.get('error'))
        self.assertEqual((u['at'], u['available'], u['metered'], u['no_balance'], u['balance']), (NOW, False, True, True, None))
        clean = fleet.clean_account(u)
        self.assertEqual((clean['available'], clean['no_balance'], clean['error']), (False, True, None))


class ServerFixesTest(unittest.TestCase):
    def setUp(self):
        self.m, self.clock = Machines(), [T0]
        self.cfg, self.state = Path(mkdtemp()), Path(mkdtemp())
        self.f = fleet.Fleet(MACH, self.m, clock=lambda: self.clock[0])
        self.app = server.App(self.f, state_dir=self.state, web_dir=self.state, clock=lambda: self.clock[0], cfg_dir=self.cfg,
                              pusher=lambda *a: None)
        self.app._refresh_soon = lambda *a, **k: None
        self.f.poll()

    def test_a_reported_default_row_beats_the_made_up_one(self):
        orig = self.m.__call__

        def call(target, req, timeout):
            out = orig(target, req, timeout)
            if req['verb'] == 'list' and target == 'me@x':
                out['accounts'][0].update(name='Personal', color='#aa3355')
            return out
        self.f = fleet.Fleet(list(reversed(MACH)), call, clock=lambda: self.clock[0])  # tower (no rows) first
        self.app.fleet = self.f
        self.f.poll()
        d = next(a for a in self.app.get('/api/accounts')['accounts'] if a['id'] == 'default')
        self.assertEqual((d['name'], d['color']), ('Personal', '#aa3355'))
        self.assertEqual(sorted(d['machines']), ['desk', 'tower'])

    def test_continue_and_dispatch_name_the_default_account(self):
        sent = []
        self.app._submit = lambda kind, machine, plan, title, jid=None: sent.append(plan) or {'ok': True, 'job': 'j1'}
        self.app.post('/api/dispatch', {'from': {'machine': 'desk', 'sid': SID_A}, 'machine': 'desk', 'task': 'x',
                                        'account': 'default'})
        self.assertEqual(sent[-1]['req']['account'], 'default')
        reached = []

        def reach(jid, name, req, wait=None):
            reached.append((name, req))
            return {'job': 'h', 'text': 'note', 'carry': {}}
        self.app._reach = reach
        self.app._watch = lambda *a, **k: {'state': 'done'}
        self.app._set = lambda *a, **k: None
        self.app._continue_steps('j', {'src': 'tower', 'dst': 'desk', 'sid': SID_A, 'folder': '', 'account': 'default'})
        start = [r for n, r in reached if r['verb'] == 'start'][-1]
        self.assertEqual(start['account'], 'default')


if __name__ == '__main__':
    unittest.main()
