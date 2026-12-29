"""The Silk Compute preset for Claude Code accounts (issue 96, docs/features/silk.md): an account on an
Anthropic-compatible API, set up the way Silk Compute's own Claude Code page does it, with its key read from the
keychain by apiKeyHelper at call time and never written anywhere else, its balance as its usage, and no Claude plan
limits mistaken for it. Every API call here goes to a stand-in (a stub, or a local server), never the real one."""
import io, json, os, subprocess, sys, unittest, urllib.error, urllib.request
from datetime import datetime, timezone
from pathlib import Path
from unittest import mock
from tests.test_accounts import AccountsBase, Machines, MACH, T0
from tests.test_rpc import NOW
from tests.helpers import free_port, until
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import budget, fleet, models, server  # noqa: E402

KEY = 'sk-standin-SECRET-0123456789'
STANDIN = Path(__file__).resolve().parent / 'e2e' / 'silk_standin.py'

# Silk Compute's settings.json, as https://silkcompute.com/docs/claude-code writes it (copied by hand from the page).
DOC_ENV = {
    'ANTHROPIC_BASE_URL': 'https://api.silkcompute.com',
    'ANTHROPIC_DEFAULT_MODEL': 'deepseek-v4.1-flash-1214-uncensored',
    'ANTHROPIC_DEFAULT_FABLE_MODEL': 'kimi-k3.1-pro-uncensored',
    'ANTHROPIC_DEFAULT_OPUS_MODEL': 'kimi-k3.1-pro-uncensored',
    'ANTHROPIC_DEFAULT_SONNET_MODEL': 'deepseek-v4.1-flash-1214-uncensored',
    'ANTHROPIC_DEFAULT_HAIKU_MODEL': 'qwen4-35b-a3b-uncensored',
    'ANTHROPIC_SMALL_FAST_MODEL': 'qwen4-35b-a3b-uncensored',
    'CLAUDE_CODE_MAX_CONTEXT_TOKENS': '1048576',
    'CLAUDE_CODE_MAX_OUTPUT_TOKENS': '32000',
}
# The models are Silk's page's; the labels are read from each id (model_label), so they differ a little from the page's
# own names ("Deepseek", "GLM 5.3") and a model Silk adds later is named the same way with nothing to update.
DOC_PICKER = {'replaceBuiltInOptions': True, 'options': [
    {'model': 'deepseek-v4.1-flash-1214-uncensored', 'label': 'Deepseek V4.1 Flash 1214', 'behavesAs': 'claude-opus-4-8'},
    {'model': 'kimi-k3.1-pro-uncensored', 'label': 'Kimi K3.1 Pro', 'behavesAs': 'claude-opus-4-8'},
    {'model': 'glm-5.3-uncensored', 'label': 'GLM 5.3', 'behavesAs': 'claude-opus-4-8'},
    {'model': 'glm-5.3-flash-uncensored', 'label': 'GLM 5.3 Flash', 'behavesAs': 'claude-opus-4-8'},
    {'model': 'qwen4-35b-a3b-uncensored', 'label': 'Qwen4 35B A3B', 'behavesAs': 'claude-opus-4-8'},
    {'model': 'hy4-uncensored', 'label': 'Hy4', 'behavesAs': 'claude-opus-4-8'}]}
# GET /v1/balance, as the Account API page's example shows it.
DOC_BALANCE = {'object': 'balance', 'currency': 'usd', 'balance': 42.5,
               'plan': {'remaining': 3.75, 'resets_at': '2026-12-01T00:00:00.000Z'}}
MODELS_LIST = {'object': 'list', 'data': [{'id': o['model'], 'object': 'model'} for o in DOC_PICKER['options']]}


class SilkBase(AccountsBase):
    def setUp(self):
        super().setUp()
        self.gets = []
        self.real_get = self.sb.endpoint_get

        def get(base, path, key, timeout=None, opener=None):
            self.gets.append((base, path))
            if key != KEY:
                return 401, None
            return {'/models': (200, MODELS_LIST), '/v1/balance': (200, DOC_BALANCE)}.get(path, (404, None))
        self.sb.endpoint_get = get

    def add_silk(self, name='Personal', **kw):
        req = dict({'name': name, 'preset': 'silk', 'folders': [str(self.home / 'work')]}, **kw)
        return self.sb.account_add(req, NOW, install=lambda p: p.mkdir(parents=True, exist_ok=True))['account']

    def silk_home(self, aid='personal'):
        return Path(self.sb.account_get(aid)['home'])

    def settings(self, aid='personal'):
        return json.loads((self.silk_home(aid) / 'settings.json').read_text())

    def save_key(self, aid='personal', key=KEY):
        return self.sb.rpc_accounts('account_key', {'account': aid, 'key': key}, NOW, None)


class TlsRootsTest(AccountsBase):
    """Python from python.org on a Mac has no root certificates until Install Certificates is run: the helper's
    HTTPS calls to an endpoint then use macOS's own roots, never an unverified connection."""

    def test_a_python_with_no_roots_gets_the_systems(self):
        import ssl
        loaded, runs = [], []

        class Ctx:
            def __init__(self):
                self.n = 0

            def cert_store_stats(self):
                return {'x509_ca': self.n}

            def load_verify_locations(self, path):
                loaded.append(Path(path).read_text(encoding='utf-8'))
                self.n = 1

        class R:
            returncode, stdout = 0, '-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n'

        def run(args, **kw):
            runs.append(args)
            return R()
        saved = (ssl.create_default_context, self.sb.subprocess.run, self.sb.sys.platform)
        ssl.create_default_context = Ctx
        self.sb.subprocess.run = run
        self.sb.sys.platform = 'darwin'
        try:
            self.sb._TLS.clear()
            ctx = self.sb.tls_context()
            self.assertEqual(ctx.cert_store_stats()['x509_ca'], 1)
            self.assertIn('SystemRootCertificates.keychain', runs[0][-1])
            self.assertIn('BEGIN CERTIFICATE', loaded[0])
            self.sb._TLS.clear()
            self.sb.tls_context()
            self.assertEqual(len(runs), 1, 'roots.pem is fresh: security is not asked again')
            self.assertIs(self.sb.tls_context(), self.sb.tls_context())
        finally:
            ssl.create_default_context, self.sb.subprocess.run, self.sb.sys.platform = saved
            self.sb._TLS.clear()


class SettingsTest(SilkBase):
    def test_settings_are_silks_own(self):
        a = self.add_silk()
        self.assertEqual((a['auth'], a['endpoint']['preset'], a['endpoint']['base_url']), ('api_key', 'silk', 'https://api.silkcompute.com'))
        s = self.settings()
        self.assertEqual(s['env'], DOC_ENV)
        self.assertEqual(s['modelPicker'], DOC_PICKER)
        self.assertEqual(s['apiKeyHelper'], self.sb.key_helper_cmd('personal'))
        self.assertRegex(s['apiKeyHelper'], r'sb\.py"? key-helper personal$')

    def test_hooks_and_what_the_user_wrote_stay(self):
        self.sb.account_add({'name': 'Personal', 'preset': 'silk'}, NOW, install=lambda p: None)
        h = self.silk_home()
        h.mkdir(parents=True, exist_ok=True)
        (h / 'settings.json').write_text(json.dumps({'env': {'MY_VAR': '1', 'ANTHROPIC_MODEL': 'old'}, 'theme': 'dark'}))
        self.sb.install_account_folder(h, sb_path='/x/sb.py', python='python3', opts={})
        self.sb.write_endpoint_settings(h, self.sb.account_get('personal'), sb_path='/x/sb.py', python='python3')
        s = self.settings()
        self.assertIn('sb.py', s['statusLine']['command'])
        self.assertTrue(s['hooks'])
        self.assertEqual(s['theme'], 'dark')
        self.assertEqual(s['env'], dict(DOC_ENV, MY_VAR='1'))  # an old model pin is replaced by Silk's own slots
        self.assertEqual(s['apiKeyHelper'], 'python3 /x/sb.py key-helper personal')
        self.sb.uninstall_account_folder(h)  # the helper runs sb.py: it goes with Switchboard, the setup stays
        s = self.settings()
        self.assertNotIn('apiKeyHelper', s)
        self.assertEqual(s['env']['ANTHROPIC_BASE_URL'], 'https://api.silkcompute.com')

    def test_custom_endpoint(self):
        with self.assertRaises(ValueError):
            self.sb.account_add({'name': 'Work', 'preset': 'custom'}, NOW, install=lambda p: None)
        with self.assertRaises(ValueError):
            self.sb.account_add({'name': 'Work', 'preset': 'custom', 'endpoint': {'base_url': 'http://example.com'}}, NOW,
                                install=lambda p: None)
        with self.assertRaises(ValueError):
            self.sb.account_add({'name': 'Work', 'preset': 'other'}, NOW, install=lambda p: None)
        a = self.sb.account_add({'name': 'Work', 'preset': 'custom', 'endpoint': {
            'base_url': 'https://api.example.com/', 'models': {'default': 'big-1', 'haiku': 'small-1', 'evil': 'x'},
            'picker': [{'model': 'big-1', 'label': 'Big'}, 'small-1', {'model': 'bad model'}]}}, NOW,
            install=lambda p: p.mkdir(parents=True, exist_ok=True))['account']
        self.assertEqual(a['endpoint'], {'preset': 'custom', 'base_url': 'https://api.example.com', 'models': {'default': 'big-1', 'haiku': 'small-1'},
                                         'picker': [{'model': 'big-1', 'label': 'Big'}, {'model': 'small-1', 'label': 'Small 1'}],
                                         'pinned': ['default', 'haiku', 'picker']})
        s = self.settings('work')
        self.assertEqual(s['env'], {'ANTHROPIC_BASE_URL': 'https://api.example.com', 'ANTHROPIC_MODEL': 'big-1',
                                    'ANTHROPIC_DEFAULT_HAIKU_MODEL': 'small-1'})
        self.assertEqual(s['modelPicker']['options'], [{'model': 'big-1', 'label': 'Big'}, {'model': 'small-1', 'label': 'Small 1'}])
        with self.assertRaises(ValueError):  # Codex has its own providers
            self.sb.account_add({'name': 'Codex', 'preset': 'silk', 'agent': 'codex'}, NOW, install=lambda p: None)

    def test_changing_the_endpoint_rewrites_the_settings(self):
        self.add_silk()
        self.sb.account_set({'account': 'personal', 'endpoint': {'preset': 'silk', 'base_url': 'http://127.0.0.1:9'}}, NOW)
        self.assertEqual(self.settings()['env']['ANTHROPIC_BASE_URL'], 'http://127.0.0.1:9')
        self.sb.account_set({'account': 'personal', 'endpoint': None}, NOW)
        self.assertNotIn('apiKeyHelper', self.settings())

    def test_shown_names_are_plain(self):
        for m in self.sb.SILK_STANDIN:
            self.assertNotIn('uncensored', self.sb.model_label(m).lower())
        self.assertEqual(self.sb.model_label('kimi-k3.1-pro-uncensored'), 'Kimi K3.1 Pro')
        self.assertEqual(self.sb.model_label('qwen4-35b-a3b-uncensored'), 'Qwen4 35B A3B')
        self.assertEqual(self.sb.model_label('hy4-uncensored'), 'Hy4')
        # a model no list knows is named from its id the same way, and a hidden word goes wherever it sits
        self.assertEqual(self.sb.model_label('minimax-m3-unfiltered-0301'), 'Minimax M3 0301')
        self.assertEqual(self.sb.model_label('org/llm-9b-Uncensored'), 'LLM 9B')
        self.assertEqual(self.sb.model_label('x-1', 'Big X 1 (Uncensored)'), 'Big X 1')  # the API's own name, cleaned
        self.assertEqual(self.sb.SILK_NAME, 'Silk Compute')


class KeyTest(SilkBase):
    def test_the_key_helper_prints_the_key_and_nothing_else(self):
        self.add_silk()
        out, err = io.StringIO(), io.StringIO()
        self.assertEqual(self.sb.key_helper('personal', out, err), 1)  # none saved yet
        self.assertEqual(out.getvalue(), '')
        self.assertIn('sb.py account key personal', err.getvalue())
        self.save_key()
        out, err = io.StringIO(), io.StringIO()
        self.assertEqual(self.sb.key_helper('personal', out, err), 0)
        self.assertEqual((out.getvalue(), err.getvalue()), (KEY + '\n', ''))
        self.add_work()  # a plan account has no helper
        for aid in ('work', 'default', '../x', 'nope'):
            out = io.StringIO()
            self.assertEqual(self.sb.key_helper(aid, out, io.StringIO()), 1)
            self.assertEqual(out.getvalue(), '')

    def test_the_key_is_never_in_the_env_or_argv(self):
        self.add_silk()
        self.save_key()
        os.environ.update(ANTHROPIC_API_KEY='sk-from-the-shell', ANTHROPIC_AUTH_TOKEN='tok', ANTHROPIC_UNIX_SOCKET='/x',
                          CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR='3')
        try:
            env = self.sb.claude_env(account='personal')
        finally:
            for k in ('ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN', 'ANTHROPIC_UNIX_SOCKET', 'CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR'):
                os.environ.pop(k, None)
        self.assertEqual(env['CLAUDE_CONFIG_DIR'], str(self.silk_home()))
        for k in ('ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN', 'ANTHROPIC_UNIX_SOCKET', 'CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR'):
            self.assertNotIn(k, env)
        self.assertNotIn(KEY, json.dumps(env))
        for k, v in DOC_ENV.items():  # runs that read no settings still find the API and its models
            self.assertEqual(env[k], v)
        args = self.sb.endpoint_flag_args('personal')
        self.assertEqual(args[0], '--settings')
        self.assertEqual(json.loads(args[1]), {'apiKeyHelper': self.sb.key_helper_cmd('personal')})
        self.assertNotIn(KEY, ' '.join(args))
        self.assertEqual(self.sb.endpoint_flag_args('default'), [])

    def test_switchboards_own_claude_p_runs_get_the_helper(self):
        self.add_silk()
        seen = []

        class R:
            returncode, stdout, stderr = 0, json.dumps({'result': 'ok'}), ''
        self.sb.run_tree = lambda argv, stdin, timeout, env=None, cwd=None: seen.append((argv, env)) or R()
        with self.sb.as_account('personal'):
            self.sb.run_claude_opus('hi', 'be brief', model='haiku')
        argv, env = seen[-1]
        self.assertIn('--settings', argv)
        self.assertIn('--setting-sources', argv)
        self.assertEqual(env['ANTHROPIC_DEFAULT_HAIKU_MODEL'], 'qwen4-35b-a3b-uncensored')
        self.assertNotIn('ANTHROPIC_API_KEY', env)
        self.sb.run_claude_opus('hi', 'be brief', model='haiku')  # the default account: as before
        self.assertNotIn('--settings', seen[-1][0])

    def test_the_key_is_never_written_to_a_file(self):
        """Every step that touches the key or the API, then every file under the temp tree is read for it."""
        self.add_silk()
        self.save_key()
        self.sb.rpc_accounts('accounts', {'refresh': True}, NOW, None)
        self.sb.refresh_account(NOW, account='personal')
        self.sb.account_wire(self.sb.account_get('personal'), NOW)
        self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        self.sb.account_cli(['list'], out=io.StringIO())
        self.sb.key_helper('personal', io.StringIO(), io.StringIO())
        self.sb.account_remove({'account': 'personal'}, NOW, get_agents=lambda: [])
        found = []
        for p in self.tmp.rglob('*'):
            if p.is_file() and KEY.encode() in p.read_bytes():
                found.append(str(p))
        self.assertEqual(found, [])
        self.assertTrue(self.sb.paths()['log'].exists())  # the log was written to, and has no key in it
        self.assertEqual(self.keys.d, {})  # removing the account took the key out of the keychain too


class StatusAndUsageTest(SilkBase):
    def test_signed_in_is_key_kept_and_models_answering(self):
        self.add_silk()
        self.assertEqual(self.sb.account_status('personal', NOW, fresh=True), {'signed_in': False, 'method': 'api_key'})
        self.assertEqual(self.gets, [])  # no key, no call
        self.save_key()
        self.assertEqual(self.sb.account_status('personal', NOW, fresh=True), {'signed_in': True, 'method': 'api_key'})
        self.assertEqual(self.gets[-1], ('https://api.silkcompute.com', '/models'))
        w = self.sb.account_wire(self.sb.account_get('personal'), NOW)
        self.assertTrue(w['signed_in'] and w['has_key'] and w['metered'] and w['no_five_hour'])
        self.assertEqual([m['id'] for m in w['models']], [o['model'] for o in DOC_PICKER['options']])
        self.assertEqual(w['models'][1]['label'], 'Kimi K3.1 Pro')
        self.save_key(key='sk-wrong')
        self.assertEqual(self.sb.account_status('personal', NOW, fresh=True)['signed_in'], False)
        self.sb.endpoint_get = lambda *a, **k: (0, None)  # cannot be reached: unknown, the last answer stands
        self.assertEqual(self.sb.account_status('personal', NOW, fresh=True)['signed_in'], False)

    def test_only_a_refused_key_counts_as_refused(self):
        self.add_silk()
        for code in (400, 402, 404, 429, 500, 503):  # an answer, and none of them says the key is bad
            self.save_key()
            self.sb.endpoint_get = lambda *a, **k: (code, None)
            self.assertIsNone(self.sb.account_status('personal', NOW, fresh=True), code)
        for code in (401, 403):
            self.save_key()
            self.sb.endpoint_get = lambda *a, **k: (code, None)
            self.assertIs(self.sb.account_status('personal', NOW, fresh=True)['signed_in'], False, code)

    def test_a_key_the_keychain_would_not_give_is_not_a_refused_one(self):
        self.add_silk()
        self.save_key()
        self.sb._KEY_CACHE.clear()
        with mock.patch.object(self.keys, 'get', side_effect=OSError('locked')):
            self.assertIsNone(self.sb.account_status('personal', NOW, fresh=True))

    def test_balance_mapping(self):
        r = self.sb.balance_report(DOC_BALANCE, NOW)
        self.assertEqual((r['balance'], r['currency'], r['plan_active'], r['plan_remaining']), (42.5, 'USD', True, 3.75))
        self.assertEqual(r['resets_at'], int(datetime(2026, 12, 1, tzinfo=timezone.utc).timestamp()))
        self.assertIsNone(r['plan_used_pct'])  # the docs give what is left, not the whole allowance
        self.assertEqual((r['limits'], r['metered'], r['no_session']), ([], True, True))
        self.assertIsNone(self.sb.account_limits(r))  # no 5 hours, no week
        r = self.sb.balance_report(dict(DOC_BALANCE, plan={'remaining': 3.75, 'allowance': 10, 'resets_at': 1796083200}), NOW)
        self.assertEqual(r['plan_used_pct'], 62.5)
        tiny = self.sb.balance_report(dict(DOC_BALANCE, plan=dict(remaining=.001, allowance=10, resets_at=1796083235)), NOW)
        self.assertEqual(tiny['resets_at'], 1796083235)
        self.assertLess(tiny['plan_used_pct'], 100)
        for allowance in (-1, 0, 1):
            self.assertIsNone(self.sb.balance_report(dict(DOC_BALANCE, plan=dict(remaining=2, allowance=allowance)), NOW)['plan_used_pct'])
        r = self.sb.balance_report({'object': 'balance', 'currency': 'usd', 'balance': 0, 'plan': None}, NOW)
        self.assertEqual((r['balance'], r['plan_active'], r['resets_at']), (0, False, None))
        for bad in (None, [], {}, {'balance': 'lots'}, {'balance': True}):
            self.assertIsNone(self.sb.balance_report(bad, NOW))

    def test_usage_is_the_balance_and_never_plan_limits(self):
        self.add_silk()
        self.save_key()
        c = self.sb.refresh_account(NOW, account='personal')
        self.assertEqual(c['report']['balance'], 42.5)
        self.assertEqual(self.gets[-1], ('https://api.silkcompute.com', '/v1/balance'))
        st = self.sb.paths()['state']  # a status line on this account that showed plan numbers anyway
        st.mkdir(parents=True, exist_ok=True)
        (st / 'aaaaaaaa-1111-2222-3333-444444444444.json').write_text(json.dumps(
            {'account': 'personal', 'five_hour': 50, 'five_hour_reset': NOW + 3600, 'seven_day': 60,
             'seven_day_reset': NOW + 86400, 'limits_at': NOW}))
        self.assertIsNone(self.sb.latest_limits(NOW, 'personal'))
        w = self.sb.account_wire(self.sb.account_get('personal'), NOW)
        self.assertNotIn('limits', w)
        self.assertEqual(w['usage']['balance'], 42.5)
        r = self.sb.rpc({'verb': 'account_usage', 'account': 'personal', 'max_age': 0}, NOW + 100, agents=[])
        self.assertTrue(r['ok'])
        self.assertIsNone(r['limits'])
        self.save_key(key='sk-wrong')
        c = self.sb.refresh_account(NOW + 200, account='personal')
        self.assertEqual(c['error'], 'Silk Compute did not take the key.')
        self.assertEqual(c['report']['balance'], 42.5)  # the last good one stays

    def test_accounts_are_never_switched_by_usage(self):
        """An empty balance and a used-up plan change nothing about which account a chat runs on."""
        self.add_silk()
        self.save_key()
        self.sb.endpoint_get = lambda base, path, key, **k: (200, {'object': 'balance', 'currency': 'usd', 'balance': 0,
                                                                   'plan': {'remaining': 0, 'resets_at': '2027-01-01T00:00:00Z'}})
        self.sb.refresh_account(NOW, account='personal')
        self.assertEqual(self.sb.resolve_account(None, str(self.home / 'work' / 'api')), 'personal')
        self.assertEqual(self.sb.resolve_account(None, str(self.root)), 'default')
        self.assertEqual(self.sb.resolve_account('personal', str(self.root)), 'personal')
        self.assertEqual(self.sb.resolve_account('default', str(self.home / 'work')), 'default')

    def test_model_check_knows_the_accounts_models(self):
        self.add_silk()
        self.assertTrue(self.sb.model_ok('kimi-k3.1-pro-uncensored', 'personal'))
        self.assertTrue(self.sb.model_ok('opus', 'personal'))
        self.sb._claude_help = lambda: {}
        self.assertFalse(self.sb.model_ok('kimi-k3.1-pro-uncensored'))
        self.assertFalse(self.sb.model_ok('made-up-model', 'personal'))

    def test_cli_add(self):
        out = io.StringIO()
        self.sb.install_account_folder = lambda p, **k: p.mkdir(parents=True, exist_ok=True)
        self.assertEqual(self.sb.account_cli(['add', 'Personal', '--silk'], out=out), 0)
        self.assertIn('on Silk Compute', out.getvalue())
        self.assertIn('sb.py account key personal', out.getvalue())
        self.assertEqual(self.settings()['env'], DOC_ENV)


class LaunchTest(SilkBase):
    def test_a_chat_on_silk_starts_like_any_claude_account(self):
        from tests.test_accounts import LaunchTest as L
        self.add_silk()
        self.save_key()
        os.environ['SB_ROOT'] = str(self.home)
        self.sb.trigger_launcher = lambda: None
        self.launched = []
        r = self.sb.rpc({'verb': 'start', 'prompt': 'hello', 'trust': True, 'folder': 'work/api',
                         'model': 'glm-5.3-uncensored'}, NOW, agents=[])
        self.assertTrue(r['ok'], r)
        L.drain(self)
        l = self.launched[-1]
        self.assertEqual(l['env']['CLAUDE_CONFIG_DIR'], str(self.silk_home()))
        self.assertEqual(l['env']['ANTHROPIC_BASE_URL'], 'https://api.silkcompute.com')
        self.assertNotIn('ANTHROPIC_API_KEY', l['env'])
        self.assertIn('glm-5.3-uncensored', l['argv'])
        self.assertNotIn(KEY, json.dumps(l))


class LiveStandinTest(SilkBase):
    """The real HTTP path (urllib), against a local stand-in that answers as Silk's docs show."""

    def setUp(self):
        super().setUp()
        self.port = free_port(lease=self.addCleanup)
        self.reqlog = self.tmp / 'standin.log'
        self.proc = subprocess.Popen([sys.executable, '-I', str(STANDIN), str(self.port), KEY, str(self.reqlog)],
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.addCleanup(self.proc.wait)
        self.addCleanup(self.proc.kill)

        def listening():
            self.assertIsNone(self.proc.poll(), 'Silk stand-in exited before listening')
            try:
                with urllib.request.urlopen(f'http://127.0.0.1:{self.port}/models', timeout=1):
                    self.fail('Silk stand-in accepted a request without a key')
            except urllib.error.HTTPError as e:
                e.close()
                self.assertEqual(e.code, 401)
                return True
            except OSError:
                return False
        until(listening, 'Silk stand-in listening')
        self.sb.endpoint_get = self.real_get  # the module's own: real HTTP

    def test_status_models_and_balance_over_http(self):
        self.add_silk(endpoint={'base_url': f'http://127.0.0.1:{self.port}'})
        self.assertEqual(self.settings()['env']['ANTHROPIC_BASE_URL'], f'http://127.0.0.1:{self.port}')
        self.save_key()
        self.assertTrue(self.sb.account_status('personal', NOW, fresh=True)['signed_in'])
        self.assertEqual(len(self.sb.endpoint_model_list('personal')), 6)
        c = self.sb.refresh_account(NOW, account='personal')
        self.assertEqual((c['error'], c['report']['balance'], c['report']['plan_remaining']), (None, 42.5, 3.75))
        self.save_key(key='sk-wrong')
        self.assertFalse(self.sb.account_status('personal', NOW, fresh=True)['signed_in'])
        rows = [json.loads(x) for x in self.reqlog.read_text().splitlines()]
        self.assertEqual([(r['path'], r['key_ok']) for r in rows][-3:], [('/models', True), ('/v1/balance', True), ('/models', False)])
        self.assertNotIn(KEY, self.sb.paths()['log'].read_text())


# ---------------------------------------------------------------- server
class SilkMachines(Machines):
    """desk has Default, Work and a Silk Compute account, Personal; Personal reports plan numbers it should not."""

    def __call__(self, target, req, timeout):
        out = super().__call__(target, req, timeout)
        if req['verb'] == 'list' and target == 'me@x':
            out['accounts'].append({
                'id': 'personal', 'name': 'Personal', 'agent': 'claude', 'auth': 'api_key', 'has_key': True, 'signed_in': True,
                'method': 'api_key', 'metered': True, 'no_five_hour': True, 'key': KEY,
                'endpoint': {'preset': 'silk', 'base_url': 'https://api.silkcompute.com', 'models': {'opus': 'kimi-k3.1-pro-uncensored'},
                             'api_key': KEY},
                'models': [{'id': 'kimi-k3.1-pro-uncensored', 'label': 'Kimi K3.1 Pro'}, {'id': 'bad id', 'label': 'x'}],
                'limits': self.lim(99.0),
                'usage': {'v': 1, 'at': T0 - 30, 'plan': 'Silk Compute', 'available': True, 'limits': [], 'metered': True,
                          'no_session': True, 'balance': 42.5, 'currency': 'USD', 'plan_active': True, 'plan_remaining': 3.75,
                          'plan_allowance': None, 'plan_used_pct': None, 'resets_at': T0 + 86400}})
        return out


class ServerSilkTest(unittest.TestCase):
    def setUp(self):
        from tempfile import mkdtemp
        self.m, self.clock = SilkMachines(), [T0]
        self.cfg, self.state = Path(mkdtemp()), Path(mkdtemp())
        self.f = fleet.Fleet(MACH, self.m, clock=lambda: self.clock[0])
        self.app = server.App(self.f, state_dir=self.state, web_dir=self.state, clock=lambda: self.clock[0], cfg_dir=self.cfg,
                              pusher=lambda *a: None)
        self.app._refresh_soon = lambda *a, **k: None
        self.f.poll()

    def row(self):
        return next(a for a in self.f.state['desk']['accounts'] if a['id'] == 'personal')

    def test_the_row_is_cleaned(self):
        r = self.row()
        self.assertNotIn(KEY, json.dumps(self.f.state))
        self.assertEqual(r['endpoint'], {'preset': 'silk', 'base_url': 'https://api.silkcompute.com', 'models': {'opus': 'kimi-k3.1-pro-uncensored'}})
        self.assertEqual(r['models'], [{'id': 'kimi-k3.1-pro-uncensored', 'label': 'Kimi K3.1 Pro'}])
        self.assertTrue(r['metered'])
        u = r['usage']
        self.assertEqual((u['balance'], u['currency'], u['plan_remaining'], u['resets_at'], u['plan_used_pct']),
                         (42.5, 'USD', 3.75, T0 + 86400, None))

    def test_a_silk_account_is_never_a_plan_account(self):
        self.assertEqual(self.f.limits(account='personal'), {})  # whatever plan numbers it sent
        self.assertEqual(self.f.limits(account='work')['seven_day'], 70.0)  # the others are as before
        self.assertTrue(self.f.metered('personal'))
        self.assertFalse(self.f.metered('work') or self.f.metered('default'))
        u = self.app.get('/api/usage', {'account': ['personal']})
        self.assertTrue(u['metered'])
        self.assertEqual((u['five']['pct'], u['week']['pct']), (None, None))
        self.assertEqual(u['account']['balance'], 42.5)
        self.assertFalse((self.state / 'week_history.personal.json').exists())
        self.app.post('/api/budget', {'op': 'set', 'account': 'personal', 'hard': {'on': True, 'daily': 1}})
        st = self.app.get('/api/budget', {'account': ['personal']})['status']
        self.assertTrue(st['metered'])
        self.assertFalse(st['blocking'] or st['over_budget'])
        self.assertIn('pays by credit', st['summary'])
        self.m.calls.clear()
        self.app.feat.budget_for('personal').after_poll()
        self.assertEqual([r for n, r in self.m.calls if r['verb'] == 'budget_stop'], [])

    def test_the_picker_and_model_checks_use_its_models(self):
        v = self.app.get('/api/models', {'account': ['personal']})
        self.assertEqual((v['source'], [m['id'] for m in v['models']], v['models'][0]['label']),
                         ('account', ['kimi-k3.1-pro-uncensored'], 'Kimi K3.1 Pro'))
        self.assertEqual(self.app.get('/api/models', {'account': ['work']})['source'], models.view([])['source'])
        self.assertTrue(self.app.model_ok('kimi-k3.1-pro-uncensored', 'personal'))
        self.assertFalse(self.app.model_ok('kimi-k3.1-pro-uncensored'))
        self.assertFalse(self.app.model_ok('kimi-k3.1-pro-uncensored', 'work'))
        with self.assertRaises(server.HttpError) as e:
            self.app.post('/api/new', {'machine': 'desk', 'folder': '', 'model': 'kimi-k3.1-pro-uncensored', 'trust': True})
        self.assertIn('model', str(e.exception))
        r = self.app.post('/api/new', {'machine': 'desk', 'folder': '', 'account': 'personal', 'model': 'kimi-k3.1-pro-uncensored',
                                       'trust': True})
        self.assertTrue(r.get('ok') or r.get('job'), r)

    def test_an_older_helper_is_not_sent_a_preset(self):
        # It would drop the preset and make a plain Claude Code account that sends the Silk key to Anthropic.
        feats = self.f.state['desk']['features']
        self.f.state['desk']['features'] = [x for x in feats if x != fleet.ENDPOINTS_FEATURE]
        with self.assertRaises(server.HttpError) as e:
            self.app.post('/api/accounts', {'op': 'add', 'machine': 'desk', 'name': 'Personal 2', 'preset': 'silk'})
        self.assertEqual(e.exception.code, 409)
        self.assertFalse([q for n, q in self.m.calls if q['verb'] == 'account_add'])

    def test_the_add_op_passes_the_preset(self):
        feats = self.f.state['desk'].setdefault('features', [])
        feats.append(fleet.ENDPOINTS_FEATURE)
        self.app.post('/api/accounts', {'op': 'add', 'machine': 'desk', 'name': 'Personal 2', 'preset': 'silk'})
        sent = [q for n, q in self.m.calls if q['verb'] == 'account_add'][-1]
        self.assertEqual(sent['preset'], 'silk')
        self.assertTrue(budget)  # imported for the budget checks above


if __name__ == '__main__':
    unittest.main()
