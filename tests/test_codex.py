"""Codex CLI as a second agent (issue 94): Codex accounts (each its own CODEX_HOME), sign-in state from `codex login
status`, chats in Switchboard's own tmux, hooks and transcripts, usage from app-server, budgets, the reaper, the server
side. Shapes of Codex's own data come from its public source and docs (codex-rs app-server protocol v2, rollout
format, hooks docs) and from a signed-out run of Codex 0.178.0; nothing here ever signs in.

The rules that never bend are tested too: no sign-in file is read, no key leaves the keychain except into the one codex
it is for, and no account is picked by usage."""
import datetime, io, json, os, sys, tempfile, threading, unittest
from pathlib import Path
from tempfile import mkdtemp
from tests.helpers import fresh_sb
from tests.test_library import FakeKeys
from tests.test_rpc import NOW
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import features, fleet, server, flags  # noqa: E402

SID_X = '01a281a7-9056-7752-a151-c2a76d1ed775'  # Codex thread ids are UUIDs (v7)
SID_Y = '01a281ac-c1cb-7a61-80c1-0123456789ab'
SECRET = 'sk-test-never-anywhere-0123456789'
AUTH_SECRET = 'refresh-token-that-must-never-be-read'

_opened = []


def _audit(event, args):  # every file this process opens, so a test can say auth.json never was
    if event == 'open' and args and isinstance(args[0], (str, bytes, os.PathLike)):
        _opened.append(os.fsdecode(args[0]))


sys.addaudithook(_audit)

FAKE_CODEX = r'''#!/usr/bin/env python3
import os, sys
a = sys.argv[1:]
if a == ['--version']:
    print('codex-cli 0.178.0')
elif a == ['login', 'status']:
    if os.path.exists(os.path.join(os.environ.get('CODEX_HOME', '/nope'), 'signed-in-marker')):
        sys.stderr.write('Logged in using ChatGPT\n')
        sys.exit(0)
    sys.stderr.write('Not logged in\n')
    sys.exit(1)
'''

# What account/rateLimits/read answers for a Plus plan (GetAccountRateLimitsResponse, app-server protocol v2)
RL_PLUS = {'rateLimits': {'limitId': 'codex', 'limitName': None, 'primary': {'usedPercent': 12, 'windowDurationMins': 300, 'resetsAt': NOW + 3600},
                          'secondary': {'usedPercent': 40, 'windowDurationMins': 10080, 'resetsAt': NOW + 3 * 86400},
                          'credits': {'hasCredits': True, 'unlimited': False, 'balance': '12.50'}, 'planType': 'plus',
                          'rateLimitReachedType': None},
           'rateLimitsByLimitId': {'codex': {'limitId': 'codex', 'primary': {'usedPercent': 12, 'windowDurationMins': 300, 'resetsAt': NOW + 3600}},
                                   'codex_other': {'limitId': 'codex_other', 'limitName': 'GPT-5.5-Codex-Spark',
                                                   'primary': {'usedPercent': 7, 'windowDurationMins': 10080, 'resetsAt': NOW + 86400}}}}
# A plan with only a weekly window (the 5-hour one is absent)
RL_WEEK_ONLY = {'rateLimits': {'limitId': 'codex', 'primary': {'usedPercent': 55, 'windowDurationMins': 10080, 'resetsAt': NOW + 86400},
                               'secondary': None, 'credits': None, 'planType': 'free'}}
ACCT_CHATGPT = {'account': {'type': 'chatgpt', 'email': 'someone@example.com', 'planType': 'plus', 'workspaceName': None},
                'requiresOpenaiAuth': True}
ACCT_NONE = {'account': None, 'userId': None, 'requiresOpenaiAuth': True, 'workspaceRouting': None}  # signed out (seen live)


class FakeServer:
    """CodexAppServer's stand-in: answers by method, writes down every call."""
    calls = []
    answers = {}

    def __init__(self, home, *a, **k):
        self.home = home

    def __enter__(self):
        return self

    def __exit__(self, *e):
        return False

    def call(self, method, params=None):
        FakeServer.calls.append((str(self.home), method, params))
        a = FakeServer.answers.get(method)
        if isinstance(a, Exception):
            raise a
        return a(params) if callable(a) else a


def hooks_list(params):
    """hooks/list as Codex answers it: every hook in the account's hooks.json, untrusted."""
    out = []
    home = FakeServer.calls[-1][0]
    doc = json.loads((Path(home) / 'hooks.json').read_text())
    for ev, groups in doc['hooks'].items():
        for gi, g in enumerate(groups):
            for hi, h in enumerate(g['hooks']):
                out.append({'key': f'{home}/hooks.json:{ev}:{gi}:{hi}', 'currentHash': f'sha256:{abs(hash(h["command"]))}',
                            'trustStatus': 'untrusted', 'source': 'user', 'command': h['command'], 'eventName': ev})
    return {'data': [{'cwd': params['cwds'][0], 'hooks': out}]}


class Run:
    """subprocess.run's stand-in for tmux: writes down argv and env, answers list-sessions with `alive`."""

    def __init__(self):
        self.calls, self.alive = [], set()

    def __call__(self, argv, **kw):
        self.calls.append((list(argv), kw.get('env')))
        out = ''
        if 'list-sessions' in argv:
            out = '\n'.join(f'sb-{r}' for r in self.alive)
        if 'kill-session' in argv:
            self.alive.discard(argv[-1][3:])
        if 'new-session' in argv:
            self.alive.add(argv[argv.index('-s') + 1][3:])

        class R:
            returncode, stdout, stderr = 0, out, ''
        return R()


class CodexBase(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp()).resolve()
        self.home = self.tmp / 'home'
        self.root = self.home / 'Claude'
        (self.root / 'proj').mkdir(parents=True)
        (self.home / 'work' / 'api').mkdir(parents=True)
        self.cdir = self.home / '.claude'
        self.cdir.mkdir(parents=True)
        keys = ('SB_ROOT', 'SB_CLAUDE_DIR', 'SB_CLAUDE_JSON', 'SB_USER_HOME', 'CLAUDE_CONFIG_DIR', 'SB_CODEX_EXE', 'SB_TMUX_EXE',
                'OPENAI_API_KEY', 'CODEX_HOME', 'SB_CODEX_RUN')
        self.saved = {k: os.environ.get(k) for k in keys}
        exe = self.tmp / 'bin' / 'codex'
        exe.parent.mkdir()
        exe.write_text(FAKE_CODEX.replace('/usr/bin/env python3', sys.executable))
        exe.chmod(0o755)
        tmux = self.tmp / 'bin' / 'tmux'
        tmux.write_text('#!/bin/sh\nexit 0\n')
        tmux.chmod(0o755)
        os.environ.update(SB_ROOT=str(self.root), SB_CLAUDE_DIR=str(self.cdir), SB_CLAUDE_JSON=str(self.home / '.claude.json'),
                          SB_USER_HOME=str(self.home), SB_CODEX_EXE=str(exe), SB_TMUX_EXE=str(tmux))
        for k in ('CLAUDE_CONFIG_DIR', 'OPENAI_API_KEY', 'CODEX_HOME', 'SB_CODEX_RUN'):
            os.environ.pop(k, None)
        self.sb = fresh_sb(self.tmp)
        self.keys = FakeKeys()
        self.sb.KEYCHAIN = self.keys
        self.sb.CodexAppServer = FakeServer
        FakeServer.calls, FakeServer.answers = [], {'hooks/list': hooks_list, 'config/batchWrite': {'status': 'ok'}}
        self.sb.ping_server = lambda *a, **k: None
        self.pings = []
        self.run = Run()

    def tearDown(self):
        for k, v in self.saved.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    def add(self, name='Personal', **kw):
        return self.sb.account_add(dict({'name': name, 'agent': 'codex'}, **kw), NOW)['account']

    def chome(self, aid):
        return Path(self.sb.any_account(aid)['home'])


class RegistryTest(CodexBase):
    def test_a_codex_account_is_its_own_codex_home(self):
        a = self.add()
        self.assertEqual((a['id'], a['agent'], a['auth']), ('personal', 'codex', 'plan'))
        self.assertEqual(a['home'], str(self.home / '.codex-personal'))
        h = self.chome('personal')
        self.assertTrue(h.is_dir())
        self.assertEqual(oct(h.stat().st_mode & 0o777), '0o700')
        cfg = (h / 'config.toml').read_text()
        self.assertIn('cli_auth_credentials_store = "file"', cfg)
        self.assertNotIn('model_provider', cfg)
        self.assertTrue(cfg.startswith(self.sb.CODEX_MARK_A))  # before any table: a top-level key
        hooks = json.loads((h / 'hooks.json').read_text())['hooks']
        self.assertEqual(set(hooks), set(self.sb.CODEX_HOOK_EVENTS))
        for ev, groups in hooks.items():
            h0 = groups[0]['hooks'][0]
            self.assertTrue(h0['command'].endswith('codex-hook'))
            self.assertEqual(h0['timeout'], 3 if ev in ('Interrupt', 'SessionEnd') else 10)

    def test_its_hooks_are_trusted_and_nothing_else(self):
        h = self.home / '.codex-personal'
        h.mkdir()
        (h / 'hooks.json').write_text(json.dumps({'hooks': {'Stop': [{'hooks': [{'type': 'command', 'command': 'echo mine'}]}]}}))
        self.add()
        writes = [p for _, m, p in FakeServer.calls if m == 'config/batchWrite']
        self.assertEqual(len(writes), 1)
        trusted = writes[0]['edits'][0]
        self.assertEqual((trusted['keyPath'], trusted['mergeStrategy']), ('hooks.state', 'upsert'))
        self.assertEqual(len(trusted['value']), 6)
        self.assertTrue(all('trusted_hash' in v for v in trusted['value'].values()))
        doc = json.loads((h / 'hooks.json').read_text())
        self.assertEqual(doc['hooks']['Stop'][0]['hooks'][0]['command'], 'echo mine')  # the user's own hook stays...
        self.assertNotIn(':Stop:0:0', ' '.join(trusted['value']))  # ...and is never trusted by Switchboard

    def test_codex_accounts_stay_out_of_claude_codes_loops(self):
        self.add()
        self.assertEqual(self.sb.account_ids(), ['default'])
        self.assertIsNone(self.sb.account_get('personal'))
        self.assertEqual([a['id'] for a in self.sb.all_accounts()], ['default', 'personal'])
        self.assertEqual([a['id'] for a in self.sb.codex_accounts()], ['personal'])
        self.assertEqual(len(self.sb.account_folders()), 1)
        self.assertIsNone(self.sb.account_home('personal'))
        self.assertEqual(self.sb.account_agent('personal'), 'codex')
        env = self.sb.claude_env()
        self.assertNotIn('CODEX_HOME', env)
        wire = self.sb.accounts_wire(NOW)
        self.assertEqual([(a['id'], a['agent']) for a in wire], [('default', 'claude'), ('personal', 'codex')])
        self.assertTrue(wire[1]['installed'])

    def test_the_users_own_codex_folder_is_never_an_account(self):
        (self.home / '.codex').mkdir()
        with self.assertRaises(ValueError):
            self.add(home=str(self.home / '.codex'))
        self.assertEqual(self.sb.codex_accounts(), [])

    def test_no_endpoint_for_codex(self):
        with self.assertRaises(ValueError):
            self.add(endpoint={'base_url': 'https://example.com'})

    def test_the_account_a_chat_runs_on_is_never_picked_by_usage(self):
        with self.assertRaises(ValueError):  # none yet
            self.sb.resolve_account(None, str(self.root), 'codex')
        self.add()
        self.assertEqual(self.sb.resolve_account(None, str(self.root), 'codex'), 'personal')  # the only one
        self.add('Work', folders=[str(self.home / 'work')])
        self.sb.codex_sighting_put('personal', {'primary': {'used_percent': 100, 'window_minutes': 300, 'resets_at': NOW + 60}}, NOW)
        with self.assertRaises(ValueError):  # two and no tie: the person picks, usage never does
            self.sb.resolve_account(None, str(self.root), 'codex')
        self.assertEqual(self.sb.resolve_account(None, str(self.home / 'work' / 'api'), 'codex'), 'work')
        self.assertEqual(self.sb.resolve_account('personal', str(self.home / 'work'), 'codex'), 'personal')
        with self.assertRaises(ValueError):
            self.sb.resolve_account('personal', str(self.root))  # a Codex account for a Claude chat
        with self.assertRaises(ValueError):
            self.sb.resolve_account('default', str(self.root), 'codex')
        self.assertEqual(self.sb.resolve_account(None, str(self.home / 'work')), 'default')  # Claude Code: as before

    def test_config_toml_keeps_everything_else_and_is_stable(self):
        old = ('model = "gpt-5.5"\ncli_auth_credentials_store = "keyring"\n\n[projects."/a"]\ntrust_level = "trusted"\n\n'
               '[hooks.state."/x/hooks.json:stop:0:0"]\ntrusted_hash = "sha256:1"\n')
        t1 = self.sb.codex_config_text(old, 'plan')
        self.assertEqual(t1.count('cli_auth_credentials_store'), 1)
        self.assertIn('cli_auth_credentials_store = "file"', t1)
        for keep in ('model = "gpt-5.5"', '[projects."/a"]', 'trusted_hash = "sha256:1"'):
            self.assertIn(keep, t1)
        self.assertEqual(self.sb.codex_config_text(t1, 'plan'), t1)
        t2 = self.sb.codex_config_text(t1, 'api_key')
        self.assertIn(f'model_provider = "{self.sb.CODEX_PROVIDER}"', t2)
        self.assertIn('env_key = "OPENAI_API_KEY"', t2)
        self.assertEqual(self.sb.codex_config_text(t2, 'api_key'), t2)
        self.assertLess(t2.index('model_provider ='), t2.index('[projects'))  # a top-level key, before the tables
        t3 = self.sb.codex_config_text(t2, 'plan')
        self.assertNotIn('model_providers', t3)
        self.assertNotIn('model_provider =', t3)
        self.assertIn('[projects."/a"]', t3)

    def test_what_codex_wrote_between_the_markers_stays(self):
        # seen live: Codex 0.178.0 put its [hooks.state] tables after the first block's last key, before its end marker
        live = (self.sb.CODEX_MARK_A + '\ncli_auth_credentials_store = "file"\n\n[hooks.state]\n\n'
                '[hooks.state."/h/hooks.json:stop:0:0"]\ntrusted_hash = "sha256:af1"\n' + self.sb.CODEX_MARK_B + '\n')
        for auth in ('plan', 'api_key'):
            t = self.sb.codex_config_text(live, auth)
            self.assertIn('trusted_hash = "sha256:af1"', t)
            self.assertEqual(t.count('cli_auth_credentials_store'), 1)
            self.assertLess(t.index('cli_auth_credentials_store'), t.index('[hooks.state]'))
            self.assertEqual(self.sb.codex_config_text(t, auth), t)

    def test_switching_to_a_key_rewrites_the_provider(self):
        self.add()
        self.sb.account_set({'account': 'personal', 'auth': 'api_key'}, NOW)
        self.assertIn('env_key = "OPENAI_API_KEY"', (self.chome('personal') / 'config.toml').read_text())
        self.sb.account_set({'account': 'personal', 'auth': 'plan'}, NOW)
        self.assertNotIn('model_providers', (self.chome('personal') / 'config.toml').read_text())

    def test_cli_add_and_list(self):
        out = io.StringIO()
        self.assertEqual(self.sb.account_cli(['add', 'Work', '--codex'], out=out), 0)
        self.assertIn('CODEX_HOME=', out.getvalue())
        out = io.StringIO()
        self.sb.account_cli(['list'], out=out)
        self.assertIn('work: Work (Codex) (not signed in)', out.getvalue())


class FindCodexTest(CodexBase):
    """codex installed with npm under a Node version manager is found though a background PATH never has it (a Mac
    with Codex under nvm showed "Codex is not installed")."""

    def setUp(self):
        super().setUp()
        self.saved_mgr = {k: os.environ.get(k) for k in ('NVM_DIR', 'FNM_DIR', 'N_PREFIX')}
        for k in self.saved_mgr:
            os.environ.pop(k, None)

    def tearDown(self):
        for k, v in self.saved_mgr.items():
            if v is not None:
                os.environ[k] = v
        super().tearDown()

    def put(self, rel):
        p = self.home / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text('#!/bin/sh\n')
        p.chmod(0o755)
        return p

    def test_nvm_newest_node_first(self):
        (self.home / '.nvm/versions/node/v20.5.0/bin').mkdir(parents=True)  # a version without codex
        old = self.put('.nvm/versions/node/v9.11.2/bin/codex')
        new = self.put('.nvm/versions/node/v24.19.0/bin/codex')
        self.assertEqual(self.sb._codex_node_installs(self.home), [new, old])

    def test_nvm_dir_fnm_and_mise(self):
        os.environ['NVM_DIR'] = str(self.tmp / 'nvm')
        a = self.tmp / 'nvm/versions/node/v22.1.0/bin/codex'
        a.parent.mkdir(parents=True)
        a.write_text('')
        b = self.put('.local/share/fnm/node-versions/v23.0.0/installation/bin/codex')
        c = self.put('.local/share/mise/installs/node/21.7.1/bin/codex')
        self.assertEqual(self.sb._codex_node_installs(self.home), [a, b, c])

    def test_found_without_path_and_its_node_goes_first(self):
        exe = self.put('.nvm/versions/node/v24.19.0/bin/codex')
        os.environ.pop('SB_CODEX_EXE')
        saved = os.environ.get('PATH')
        os.environ['PATH'] = str(self.tmp / 'empty')
        try:
            if any(Path(p).is_file() for p in ('/opt/homebrew/bin/codex', '/usr/local/bin/codex')):
                self.skipTest('this computer has a codex in a fixed place, which is found first')
            self.assertEqual(self.sb.codex_exe(), str(exe))
            env = self.sb.codex_env_home(None)
            self.assertEqual(env['PATH'].split(os.pathsep)[0], str(exe.parent))
            a = self.add('Work')
            self.assertTrue(self.sb.codex_wire_extra(self.sb.any_account(a['id']), {})['installed'])
        finally:
            os.environ['PATH'] = saved

    def test_an_install_that_does_not_run_is_passed_over(self):
        if any(Path(p).is_file() for p in ('/opt/homebrew/bin/codex', '/usr/local/bin/codex')):
            self.skipTest('this computer has a codex in a fixed place, which is tried first')
        broken = self.put('.nvm/versions/node/v24.19.0/bin/codex')  # its node was removed: env: node: No such file
        broken.write_text('#!/bin/sh\necho "env: node: No such file or directory" >&2\nexit 127\n')
        good = self.put('.nvm/versions/node/v22.22.3/bin/codex')
        good.write_text('#!/bin/sh\necho codex-cli 0.179.0\n')
        os.environ.pop('SB_CODEX_EXE')
        saved = os.environ.get('PATH')
        os.environ['PATH'] = '/usr/bin:/bin'
        try:
            self.assertEqual(self.sb.codex_exe(), str(good))
            self.assertEqual(self.sb.codex_version(), '0.179.0')
            self.sb._CODEX_PROBE.clear()  # a new process: the answer comes from the file, nothing is run again
            broken.write_text('#!/bin/sh\nexit 127\n')
            os.utime(broken, (1, 1))
            self.assertEqual(self.sb.codex_exe(), str(good))
        finally:
            os.environ['PATH'] = saved

    def test_not_installed_error_goes_once_installed(self):
        a = self.add('Work')
        os.environ['SB_CODEX_EXE'] = str(self.tmp / 'nope')

        def missing():
            raise ValueError(self.sb.CODEX_MISSING)
        self.sb.refresh_account(NOW, asker=missing, account=a['id'])  # tried while Codex was missing
        self.assertEqual(self.sb.account_view(a['id'])['error'], self.sb.CODEX_MISSING)
        os.environ['SB_CODEX_EXE'] = str(self.tmp / 'bin' / 'codex')  # now installed
        wire = {'usage': self.sb.account_view(a['id'])}
        extra = self.sb.codex_wire_extra(self.sb.any_account(a['id']), wire)
        self.assertTrue(extra['installed'])
        self.assertIsNone(extra['usage']['error'])
        self.assertIsNone(self.sb.account_view(a['id']))  # the kept failure is gone, and the next poll asks again
        self.assertTrue(self.sb.account_due(NOW + 1, 60, a['id']))


class SecretsTest(CodexBase):
    def test_a_key_lives_in_the_keychain_and_only_reaches_its_own_codex(self):
        self.add(auth='api_key')
        self.sb.rpc_accounts('account_key', {'verb': 'account_key', 'account': 'personal', 'key': SECRET}, NOW, lambda: [])
        self.assertEqual(self.keys.d, {'account-personal/OPENAI_API_KEY': SECRET})
        os.environ['OPENAI_API_KEY'] = 'sk-from-the-shell'
        os.environ['CLAUDE_CONFIG_DIR'] = '/elsewhere'
        env = self.sb.codex_env('personal')
        self.assertEqual(env['OPENAI_API_KEY'], SECRET)
        self.assertEqual(env['CODEX_HOME'], str(self.chome('personal')))
        self.assertNotIn('CLAUDE_CONFIG_DIR', env)
        self.assertNotIn('OPENAI_API_KEY', self.sb.codex_env('personal', with_key=False))
        self.assertNotIn('OPENAI_API_KEY', self.sb.codex_env_home(self.chome('personal')))
        files = ' '.join(p.read_text(errors='ignore') for p in (self.tmp / 'sbhome').rglob('*') if p.is_file())
        files += ' '.join(p.read_text(errors='ignore') for p in self.chome('personal').rglob('*') if p.is_file())
        self.assertNotIn(SECRET, files)
        w = self.sb.account_wire(self.sb.any_account('personal'), NOW)
        self.assertEqual((w['has_key'], w['signed_in'], w['method']), (True, True, 'api_key'))
        self.assertNotIn(SECRET, json.dumps(w))

    def test_the_sign_in_file_is_never_opened(self):
        self.add()
        h = self.chome('personal')
        (h / 'auth.json').write_text(json.dumps({'tokens': {'refresh_token': AUTH_SECRET}}))
        (h / 'signed-in-marker').write_text('')
        _opened.clear()
        st = self.sb.account_status('personal', NOW, fresh=True)
        self.assertEqual(st, {'signed_in': True, 'method': 'chatgpt'})
        FakeServer.answers.update({'account/read': ACCT_CHATGPT, 'account/rateLimits/read': RL_PLUS})
        self.sb.refresh_account(NOW, account='personal')
        self.sb.accounts_wire(NOW)
        self.sb.codex_rows(NOW, alive=set())
        self.sb.codex_install_home(h)
        self.assertFalse([p for p in _opened if p.endswith('auth.json')])
        dump = ' '.join(p.read_text(errors='ignore') for p in (self.tmp / 'sbhome').rglob('*') if p.is_file())
        self.assertNotIn(AUTH_SECRET, dump)
        self.assertNotIn('someone@example.com', dump)  # the account's email is never kept
        self.assertNotIn('Logged in using', dump)  # nor the line `codex login status` printed

    def test_signed_out_says_so(self):
        self.add()
        self.assertEqual(self.sb.account_status('personal', NOW, fresh=True), {'signed_in': False, 'method': None})

    def test_login_runs_codex_login_in_that_accounts_home(self):
        self.add()
        r = self.sb.account_login({'account': 'personal'}, NOW, 'login')
        d = self.sb.login_take(r['token'], NOW)
        self.assertEqual(self.sb.login_argv(d, exe='codex'), ['codex', 'login'])
        r = self.sb.account_login({'account': 'personal', 'method': 'device'}, NOW, 'login')
        self.assertEqual(self.sb.login_argv(self.sb.login_take(r['token'], NOW), exe='codex'), ['codex', 'login', '--device-auth'])
        r = self.sb.account_login({'account': 'personal'}, NOW, 'logout')
        self.assertEqual(self.sb.login_argv(self.sb.login_take(r['token'], NOW), exe='codex'), ['codex', 'logout'])
        with self.assertRaises(ValueError):
            self.sb.account_login({'account': 'personal', 'method': 'console'}, NOW, 'login')
        self.sb.account_set({'account': 'personal', 'auth': 'api_key'}, NOW)
        with self.assertRaises(ValueError):  # a key account saves its key instead
            self.sb.account_login({'account': 'personal'}, NOW, 'login')

    def test_the_login_terminal_gets_that_accounts_codex_home(self):
        self.add()
        import time
        tok = self.sb.account_login({'account': 'personal'}, time.time(), 'login')['token']
        got = {}
        rc = self.sb.run_term(f'term {tok}', isatty=lambda: True,
                              execve=lambda exe, argv, env: got.update(argv=argv, env=env))
        self.assertEqual(rc, 0)
        self.assertEqual(got['argv'][1:], ['login'])
        self.assertEqual(got['env']['CODEX_HOME'], str(self.chome('personal')))
        self.assertNotIn('CLAUDE_CONFIG_DIR', got['env'])


class UsageTest(CodexBase):
    def test_a_plus_plan_report(self):
        rep = self.sb.codex_report({'account': ACCT_CHATGPT, 'rate': RL_PLUS}, NOW)
        self.assertEqual(rep['plan'], 'plus')
        rows = {(r['kind'], r['label']): r for r in rep['limits']}
        self.assertEqual(rows[('session', None)]['pct'], 12)
        self.assertEqual(rows[('session', None)]['reset'], self.sb._acct_time(NOW + 3600))
        self.assertEqual(rows[('weekly_all', None)]['pct'], 40)
        self.assertEqual(rows[('weekly_scoped', 'GPT-5.5-Codex-Spark')]['pct'], 7)
        self.assertEqual(rep['credits'], {'has': True, 'unlimited': False, 'balance': '12.5'})
        self.assertNotIn('no_session', rep)
        self.assertNotIn('someone@example.com', json.dumps(rep))
        lim = self.sb.account_limits(rep)
        self.assertEqual((lim['five_hour'], lim['seven_day']), (12, 40))

    def test_a_plan_without_the_five_hour_window(self):
        rep = self.sb.codex_report({'account': ACCT_CHATGPT, 'rate': RL_WEEK_ONLY}, NOW)
        self.assertTrue(rep['no_session'])
        self.assertEqual([r['kind'] for r in rep['limits']], ['weekly_all'])

    def test_signed_out_and_key_accounts(self):
        with self.assertRaises(RuntimeError):
            self.sb.codex_report({'account': ACCT_NONE, 'rate': {'error': 'codex account authentication required to read rate limits'}}, NOW)
        rep = self.sb.codex_report({'account': {'account': {'type': 'apiKey'}, 'requiresOpenaiAuth': True},
                                    'rate': {'error': 'no limits'}}, NOW)
        self.assertEqual((rep['plan'], rep['available'], rep['limits']), ('api_key', False, []))

    def test_refresh_keeps_the_report_and_the_account_shows_it(self):
        self.add()
        FakeServer.answers.update({'account/read': ACCT_WEEK, 'account/rateLimits/read': RL_WEEK_ONLY})
        self.sb.refresh_account(NOW, account='personal')
        w = self.sb.account_wire(self.sb.any_account('personal'), NOW)
        self.assertEqual(w['usage']['limits'][0]['kind'], 'weekly_all')
        self.assertEqual(w['limits']['seven_day'], 55)
        self.assertIsNone(w['limits']['five_hour'])
        self.assertTrue(w['limits']['no_five_hour'])
        self.assertTrue(w['no_five_hour'])
        methods = [m for _, m, _ in FakeServer.calls]
        self.assertIn('account/rateLimits/read', methods)

    def test_a_signed_out_refresh_says_so(self):
        self.add()
        FakeServer.answers.update({'account/read': ACCT_NONE,
                                   'account/rateLimits/read': self.sb.CodexRpcError({'code': -32600, 'message': 'codex account authentication required to read rate limits'})})
        c = self.sb.refresh_account(NOW, account='personal')
        self.assertEqual(c['error'], 'Not signed in.')

    def test_a_replys_limits_join_the_account(self):
        self.add()
        rl = {'limit_id': 'codex', 'primary': {'used_percent': 12.5, 'window_minutes': 300, 'resets_at': NOW + 3600},
              'secondary': {'used_percent': 40.0, 'window_minutes': 10080, 'resets_at': NOW + 86400}, 'plan_type': None}
        self.sb.codex_sighting_put('personal', rl, NOW)
        lim = self.sb.latest_limits(NOW, 'personal')
        self.assertEqual((lim['five_hour'], lim['seven_day']), (12.5, 40.0))
        self.assertNotIn('no_five_hour', lim)
        self.assertIsNone(self.sb.latest_limits(NOW, 'default'))  # never another account's
        other = dict(rl, limit_id='codex_other')
        self.assertIsNone(self.sb.codex_sighting_put('personal', other, NOW))  # another limit is not the plan's

    def test_the_list_asks_each_codex_account_in_turn(self):
        self.add()
        spawned = []
        self.sb.spawn_account_refresh = lambda now, aid=None: spawned.append(aid)
        self.sb.claude_agents = lambda: []
        self.sb.tend_launcher = lambda: None
        self.sb.codex_alive = lambda runner=None: set()
        r = self.sb.rpc({'verb': 'list', 'usage_by': {'personal': 60}, 'budgets': {'personal': {'blocking': True}}}, NOW, agents=[])
        self.assertTrue(r['ok'])
        self.assertEqual(spawned, ['personal'])
        self.assertIn('codex', r['features'])
        self.assertEqual(r['versions']['codex'], '0.178.0')

    def test_the_usage_verb_answers_for_a_codex_account(self):
        self.add()
        FakeServer.answers.update({'account/read': ACCT_CHATGPT, 'account/rateLimits/read': RL_PLUS})
        r = self.sb.rpc({'verb': 'account_usage', 'account': 'personal', 'max_age': 0}, NOW, agents=[])
        self.assertTrue(r['ok'])
        self.assertEqual((r['account']['plan'], r['account_id'], r['limits']['five_hour']), ('plus', 'personal', 12))


ACCT_WEEK = {'account': {'type': 'chatgpt', 'email': 'someone@example.com', 'planType': 'free'}, 'requiresOpenaiAuth': True}


def rollout(path, sid, cwd, prompt='Fix the tests', rl=None, done=True, model='gpt-5.5-codex', effort='high'):
    """A rollout in the format Codex 0.178.0 writes (seen on a signed-out run against a local stand-in server)."""
    lines = [{'timestamp': '2026-12-17T01:39:32.109Z', 'type': 'session_meta',
              'payload': {'id': sid, 'session_id': sid, 'cwd': cwd, 'timestamp': '2026-12-17T01:39:32.109Z', 'cli_version': '0.178.0',
                          'source': 'cli', 'model_provider': 'openai', 'originator': 'codex-tui'}},
             {'timestamp': '2026-12-17T01:39:32.193Z', 'type': 'event_msg', 'payload': {'type': 'task_started', 'turn_id': 't1'}},
             {'timestamp': '2026-12-17T01:39:32.200Z', 'type': 'event_msg', 'payload': {'type': 'user_message', 'message': prompt}},
             {'timestamp': '2026-12-17T01:39:32.232Z', 'type': 'turn_context',
              'payload': {'turn_id': 't1', 'cwd': cwd, 'approval_policy': 'on-request', 'model': model, 'effort': effort}},
             {'timestamp': '2026-12-17T01:39:32.343Z', 'type': 'event_msg',
              'payload': {'type': 'token_count', 'info': {'total_token_usage': {'total_tokens': 15},
                                                          'last_token_usage': {'input_tokens': 9000, 'total_tokens': 9100},
                                                          'model_context_window': 258400},
                          'rate_limits': rl}}]
    if done:
        lines.append({'timestamp': '2026-12-17T01:39:32.393Z', 'type': 'event_msg', 'payload': {'type': 'task_complete', 'turn_id': 't1'}})
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text('\n'.join(json.dumps(x) for x in lines) + '\n')
    return str(path)


class ChatsTest(CodexBase):
    def start(self, signed_in=True, **kw):
        self.sb.codex_alive = lambda runner=None: self.run.alive
        for a in self.sb.codex_accounts() if signed_in else ():
            (Path(a['home']) / 'signed-in-marker').write_text('')
        req = dict({'verb': 'start', 'agent': 'codex', 'folder': 'proj', 'prompt': 'Fix the tests'}, **kw)
        return self.sb.codex_start(req, NOW, runner=self.run, trust=lambda home, folder: None, wait_sid=0)

    def test_a_signed_out_account_is_asked_to_sign_in_first(self):
        self.add()
        with self.assertRaises(ValueError) as e:
            self.start(signed_in=False)
        self.assertIn("isn't signed in", str(e.exception))
        self.assertEqual(self.run.calls, [])  # no tmux, no Codex login screen in a background terminal
        (self.chome('personal') / 'signed-in-marker').write_text('')  # signed in since: the kept "no" is asked again
        self.assertTrue(self.start(signed_in=False)['ok'])

    def test_a_start_runs_codex_in_switchboards_own_tmux(self):
        self.add()
        r = self.start(codex={'model': 'gpt-5.5-codex', 'effort': 'high', 'sandbox': 'workspace-write', 'search': True})
        res = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())
        self.assertEqual(res['state'], 'done')
        self.assertTrue(self.sb.CODEX_RUN_RE.fullmatch(res['bg_id']))
        self.assertTrue(self.sb.TERM_RE.fullmatch(f'term {res["bg_id"]}'))  # the hub's terminal takes it as is
        argv, env = self.run.calls[-1]
        self.assertIn('-S', argv)
        self.assertEqual(argv[argv.index('-S') + 1], str(self.tmp / 'sbhome' / 'codex' / 'tmux.sock'))
        self.assertEqual(argv[-2:], ['codex-run', res['bg_id']])
        self.assertNotIn('OPENAI_API_KEY', env)
        rec = self.sb.codex_run_get(res['bg_id'])
        self.assertEqual((rec['account'], rec['cwd'], rec['prompt']), ('personal', str(self.root / 'proj'), 'Fix the tests'))
        self.assertEqual(self.sb.codex_argv(rec, 'codex'),
                         ['codex', '--no-daemon', '-C', str(self.root / 'proj'), '-m', 'gpt-5.5-codex', '-c',
                          'model_reasoning_effort="high"', '-s', 'workspace-write', '--search', '--', 'Fix the tests'])
        conf = (self.tmp / 'sbhome' / 'codex' / 'tmux.conf').read_text()
        self.assertIn('set -g prefix None', conf)
        self.assertIn('set -g status off', conf)
        self.assertIn('set -g mouse on', conf.splitlines())

    def test_a_folder_outside_the_claude_folder_is_asked_about_first(self):
        self.add()
        with self.assertRaises(self.sb.TrustNeeded):
            self.start(folder='~/work')
        self.start(folder='~/work', trust=True)
        self.start(folder='~/work')  # asked once

    def test_start_needs_codex_and_tmux(self):
        self.add()
        os.environ['SB_CODEX_EXE'] = str(self.tmp / 'nope')
        with self.assertRaises(ValueError) as e:
            self.start()
        self.assertIn('npm i -g @openai/codex', str(e.exception))

    def test_the_run_wrapper_brings_the_key_from_the_keychain(self):
        self.add(auth='api_key')
        self.sb.codex_alive = lambda runner=None: self.run.alive
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        out = io.StringIO()
        self.sb.sys.stdin = io.StringIO('\n')
        try:
            self.assertEqual(self.sb.codex_run_main(run, out=out), 1)  # no key yet: says so, runs nothing
        finally:
            self.sb.sys.stdin = sys.__stdin__
        self.assertIn('no API key', out.getvalue())
        self.keys.set('account-personal', 'OPENAI_API_KEY', SECRET)
        self.sb._KEY_CACHE.clear()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        got = {}

        def proc(argv, env, cwd):
            got.update(argv=argv, env=env, cwd=cwd)

            class R:
                returncode = 0
            return R()
        self.assertEqual(self.sb.codex_run_main(run, out=io.StringIO(), run_proc=proc), 0)
        self.assertEqual(got['env']['OPENAI_API_KEY'], SECRET)
        self.assertEqual(got['env']['SB_CODEX_RUN'], run)
        self.assertNotIn(SECRET, ' '.join(got['argv']))
        self.assertEqual(self.sb.codex_run_get(run)['status'], 'stopped')
        self.assertNotIn(SECRET, (self.tmp / 'sbhome' / 'state' / 'codex' / 'runs' / f'{run}.json').read_text())

    def hook(self, ev, run=None, home=None, **kw):
        env = {'CODEX_HOME': str(home or self.chome('personal'))}
        if run:
            env['SB_CODEX_RUN'] = run
        inp = dict({'session_id': SID_X, 'hook_event_name': ev, 'cwd': str(self.root / 'proj'), 'model': 'gpt-5.5-codex',
                    'transcript_path': None, 'permission_mode': 'default'}, **kw)
        return self.sb.codex_hook(inp, NOW, env=env, ping=self.pings.append, budget={'blocking': False, 'block': None})

    def test_a_turn_that_ended_in_an_error_is_not_left_busy(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        tp = rollout(self.chome('personal') / 'sessions' / '2026' / '12' / '18' / f'rollout-x-{SID_X}.jsonl', SID_X, str(self.root / 'proj'))
        self.hook('SessionStart', run, source='startup', transcript_path=tp)
        self.hook('UserPromptSubmit', run, prompt='Fix the tests', transcript_path=tp)
        os.utime(tp, (NOW - 5, NOW - 5))  # the transcript is from before the prompt: the turn is still starting
        self.assertEqual(self.sb.codex_rows(NOW, alive={run})[0]['status'], 'busy')
        rec = self.sb.codex_run_get(run)
        self.assertTrue(self.sb.rpc_codex('busy', {}, NOW, rec, alive={run})['live'])
        os.utime(tp, (NOW + 5, NOW + 5))  # then task_complete with no Stop hook (a 401 from the API, seen live)
        self.assertEqual(self.sb.codex_rows(NOW + 6, alive={run})[0]['status'], 'idle')
        self.assertFalse(self.sb.rpc_codex('busy', {}, NOW + 6, rec, alive={run})['live'])  # so Stop just stops it

    def test_the_server_says_codex_for_a_codex_reply(self):
        b = {'live': True, 'replying': True, 'subagents': [], 'commands': [], 'pending': [], 'lasting': [],
             'summary': 'Codex is still replying.'}
        me = type('M', (), {'busy': lambda self, *a: b, '_stays_up': staticmethod(lambda b: False)})()
        r = server.App.busy_need(me, 'm', SID_X, None, server.BUSY_THEN['stop'])
        self.assertEqual(r['error'], 'Codex is still replying. Stop it when Codex finishes, or now, which cuts the reply off.')

    def test_hooks_say_what_a_chat_is_doing(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        tp = rollout(self.chome('personal') / 'sessions' / '2026' / '12' / '16' / f'rollout-x-{SID_X}.jsonl', SID_X, str(self.root / 'proj'),
                     rl={'limit_id': 'codex', 'primary': {'used_percent': 20.0, 'window_minutes': 300, 'resets_at': NOW + 600},
                         'secondary': None})
        self.assertIsNone(self.hook('SessionStart', run, source='startup', transcript_path=tp))
        self.assertEqual(self.sb.codex_run_get(run)['sid'], SID_X)
        self.hook('UserPromptSubmit', run, prompt='Fix the tests', transcript_path=tp)
        rows = self.sb.codex_rows(NOW, alive={run})
        self.assertEqual((rows[0]['sid'], rows[0]['status'], rows[0]['kind'], rows[0]['bg_id'], rows[0]['agent']),
                         (SID_X, 'busy', 'background', run, 'codex'))
        self.hook('PermissionRequest', run, transcript_path=tp)
        self.assertEqual(self.sb.codex_rows(NOW, alive={run})[0]['status'], 'waiting')
        self.assertEqual(self.hook('Stop', run, transcript_path=tp, stop_hook_active=False), {})  # Codex wants JSON there
        row = self.sb.codex_rows(NOW, alive={run})[0]
        self.assertEqual((row['status'], row['model'], row['ctx'], row['limit'], row['title']),
                         ('idle', 'gpt-5.5-codex', 9100, 258400, 'Fix the tests'))
        self.assertEqual(row['flags']['effort'], 'high')
        self.assertEqual(row['last_ts'], self.sb._ts('2026-12-17T01:39:32.393Z'))  # a number, as in a Claude row
        self.assertEqual(self.sb.codex_sighting('personal')['five_hour'], 20.0)
        self.assertEqual(self.sb.codex_rows(NOW, alive=set())[0]['status'], 'stopped')  # its tmux went away
        self.assertEqual([p['why'] for p in self.pings], ['start', 'prompt', 'wait', 'stop'])
        self.assertTrue(all(p['agent'] == 'codex' and p['account'] == 'personal' for p in self.pings))

    def chat(self, model='gpt-6.3-astra', **opts):
        """A running chat mid-turn: its run, its transcript, and a way to add lines to it (seconds after NOW)."""
        self.add()
        r = self.start(**({'codex': opts} if opts else {}))
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        tp = rollout(self.chome('personal') / 'sessions' / '2026' / '12' / '18' / f'rollout-x-{SID_X}.jsonl', SID_X,
                     str(self.root / 'proj'), done=False, model=model)
        self.hook('SessionStart', run, source='startup', transcript_path=tp)
        self.hook('UserPromptSubmit', run, prompt='Fix the tests', transcript_path=tp)

        def write(at, typ, **p):
            stamp = datetime.datetime.fromtimestamp(NOW + at, datetime.timezone.utc).isoformat().replace('+00:00', 'Z')
            with open(tp, 'a') as f:
                f.write(json.dumps({'timestamp': stamp, 'type': typ, 'payload': p}) + '\n')
            os.utime(tp, (NOW + at, NOW + at))
        return run, tp, write

    def row(self, run, at, **kw):
        return self.sb.codex_rows(NOW + at, alive={run}, **kw)[0]

    def tokens(self, write, at, total):
        write(at, 'event_msg', type='token_count', info={'total_token_usage': {'total_tokens': total},
              'last_token_usage': {'input_tokens': 9000, 'total_tokens': 9100}, 'model_context_window': 258400}, rate_limits=None)

    def test_its_cache_lives_half_an_hour_from_the_last_request(self):
        run, tp, write = self.chat()
        self.tokens(write, 10, 500)
        self.tokens(write, 60, 500)  # the same totals again: only the limits were read, no request
        row = self.row(run, 70)
        self.assertEqual((row['cache_expires_at'], row['cache_ttl'], row['cold'], row['cache_left']), (NOW + 10 + 1800, 1800, False, 1740))
        row = self.row(run, 1811)
        self.assertEqual((row['cold'], row['cache_left']), (True, 0))

    def test_an_older_models_cache_is_not_guessed(self):
        for m, want in (('gpt-6.3-astra', 1800), ('gpt-5.6', 1800), ('gpt-6', 1800), ('gpt-5.5-codex', None), ('gpt-5', None),
                        ('o4-mini', None), (None, None)):
            self.assertEqual(self.sb.codex_cache_ttl(m), want, m)

    def test_a_turn_says_when_it_began(self):
        run, tp, write = self.chat()
        write(3, 'event_msg', type='task_started', turn_id='t2', started_at=int(NOW) + 3)
        self.assertEqual(self.row(run, 4)['turn_started'], int(NOW) + 3)
        write(9, 'event_msg', type='task_complete', turn_id='t2')
        row = self.row(run, 10)
        self.assertEqual((row['status'], row['turn_started']), ('idle', None))

    def test_a_granted_permission_is_no_longer_waiting(self):
        run, tp, write = self.chat()
        write(1, 'response_item', type='function_call', call_id='c1', name='shell')
        self.hook('PermissionRequest', run, transcript_path=tp, tool_name='Bash', tool_input={'command': 'npm  test'})
        self.assertEqual(self.pings[-1]['kind'], 'permission_prompt')  # the server shows it at once
        row = self.row(run, 2)
        self.assertEqual((row['status'], row['needs']), ('waiting', 'OK to run npm test'))
        write(5, 'response_item', type='function_call_output', call_id='c1', output='ok')
        row = self.row(run, 6)
        self.assertEqual((row['status'], row.get('needs')), ('busy', None))
        write(7, 'event_msg', type='turn_aborted', turn_id='t1')
        self.assertEqual(self.row(run, 8)['status'], 'idle')

    def test_a_cold_one_is_never_stopped_by_itself(self):
        why = features.Reaper.auto_refusal({'online': True, 'features': ['stop_if_idle']}, {'agent': 'codex'}, NOW)
        self.assertEqual(why, 'Codex chats are only stopped when you ask')

    def test_it_waits_while_another_tool_still_does(self):
        run, tp, write = self.chat()
        write(1, 'response_item', type='function_call', call_id='c1', name='shell')
        write(1, 'response_item', type='function_call', call_id='c2', name='shell')
        self.hook('PermissionRequest', run, transcript_path=tp)
        write(5, 'response_item', type='function_call_output', call_id='c1', output='ok')
        self.assertEqual(self.row(run, 6)['status'], 'waiting')

    def test_approvals_are_what_its_last_turn_ran_with(self):
        run, tp, write = self.chat()
        self.assertEqual(self.row(run, 1)['now']['perm'], 'default')
        write(2, 'turn_context', turn_id='t2', approval_policy='never', model='gpt-6.3-astra', effort='medium')
        row = self.row(run, 3)
        self.assertEqual(row['now']['perm'], 'dontAsk')
        self.assertEqual(flags.view(row)['summary'], 'GPT-6.3-Astra · Medium · Never asks')

    def test_its_memory_is_everything_under_it(self):
        procs = {10: {'ppid': 1, 'mb': 5}, 11: {'ppid': 10, 'mb': 100}, 12: {'ppid': 11, 'mb': 20.5}, 13: {'ppid': 1, 'mb': 900}}
        self.assertEqual(self.sb.codex_mb(10, procs), 125)
        self.assertIsNone(self.sb.codex_mb(99, procs))
        self.assertIsNone(self.sb.codex_mb(10, None))

    def test_credits_lose_the_zeros_that_say_nothing(self):
        for raw, want in (('2500.0000000000', '2500'), ('12.50', '12.5'), ('0.0000', '0'), ('100', '100'), ('lots', 'lots'), (None, None)):
            self.assertEqual((self.sb.plain_count(raw), fleet.plain_count(raw)), (want, want))

    def test_the_name_codex_gave_it_is_the_title(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        (self.chome('personal') / 'session_index.jsonl').write_text(json.dumps({'id': SID_X, 'thread_name': 'Flaky test fix'}) + '\n')
        self.hook('SessionStart', run)
        self.assertEqual(self.sb.codex_rows(NOW, alive={run})[0]['title'], 'Flaky test fix')

    def test_a_chat_switchboard_did_not_start_is_a_terminal_chat(self):
        self.add()
        self.hook('SessionStart')
        self.hook('UserPromptSubmit', prompt='hi')
        row = self.sb.codex_rows(NOW, alive=set())[0]
        self.assertEqual((row['kind'], row['status'], row['bg_id']), ('interactive', 'busy', None))
        self.hook('SessionEnd')
        self.assertEqual(self.sb.codex_rows(NOW, alive=set())[0]['status'], 'stopped')

    def test_a_folder_that_is_not_an_accounts_is_left_alone(self):
        self.add()
        out = self.hook('Stop', home=self.home / '.codex')
        self.assertEqual(out, {})
        self.assertEqual(list((self.tmp / 'sbhome' / 'state' / 'codex' / 'ext').glob('*')), [])
        self.assertEqual(self.pings, [])

    def test_the_hard_limit_blocks_a_prompt(self):
        self.add()
        b = {'blocking': True, 'block': 'Over the daily budget.', 'over_budget': True, 'day': '2026-12-16'}
        self.sb.budget_put(b, NOW, 'personal')
        out = self.sb.codex_hook({'session_id': SID_X, 'hook_event_name': 'UserPromptSubmit', 'prompt': 'more'}, NOW,
                                 env={'CODEX_HOME': str(self.chome('personal'))}, ping=self.pings.append)
        self.assertEqual(out['decision'], 'block')
        self.assertIn('budget', out['reason'])
        self.assertEqual(self.pings, [])  # a held prompt is not news
        self.assertIsNone(self.sb.budget_status(NOW, account='default', fetch=lambda: None))  # another account is not held

    def test_verbs_on_a_codex_chat(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.hook('SessionStart', run)
        self.hook('UserPromptSubmit', run, prompt='x')
        rec = self.sb.codex_find(SID_X)
        self.assertTrue(self.sb.rpc_codex('busy', {'sid': SID_X}, NOW, rec, runner=self.run)['live'])
        with self.assertRaises(self.sb.RpcError):
            self.sb.rpc_codex('stop', {'sid': SID_X, 'if_idle': True}, NOW, rec, runner=self.run)
        with self.assertRaises(ValueError):
            self.sb.rpc_codex('fresh', {'sid': SID_X}, NOW, rec, runner=self.run)
        self.assertEqual(self.sb.rpc_codex('rename', {'sid': SID_X, 'name': 'Tests'}, NOW, rec, runner=self.run)['name'], 'Tests')
        self.assertTrue(self.sb.rpc_codex('stop', {'sid': SID_X}, NOW, rec, runner=self.run)['ok'])
        self.assertIn(['kill-session', '-t', f'sb-{run}'], [c[0][-3:] for c in self.run.calls])
        self.assertNotIn(run, self.run.alive)
        r2 = self.sb.rpc_codex('resume', {'sid': SID_X}, NOW + 5, self.sb.codex_find(SID_X), runner=self.run)
        new = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r2["job"]}.result.json').read_text())
        self.assertNotEqual(new['bg_id'], run)
        self.assertEqual(new['sid'], SID_X)
        rec2 = self.sb.codex_run_get(new['bg_id'])
        self.assertEqual(self.sb.codex_argv(rec2, 'codex')[:2], ['codex', 'resume'])
        self.assertEqual(self.sb.codex_argv(rec2, 'codex')[-2:], ['--', SID_X])
        self.assertEqual(rec2['name'], 'Tests')
        rows = self.sb.codex_rows(NOW + 10, alive=self.run.alive)
        self.assertEqual([r['bg_id'] for r in rows], [new['bg_id']])  # one row a chat: its newest run

    def test_fork_starts_codex_fork_and_leaves_the_chat_as_it_was(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.hook('SessionStart', run)
        self.sb.rpc_codex('rename', {'sid': SID_X, 'name': 'Tests'}, NOW, self.sb.codex_find(SID_X), runner=self.run)
        r2 = self.sb.rpc_codex('resume', {'sid': SID_X, 'fork': True}, NOW + 5, self.sb.codex_find(SID_X), runner=self.run)
        res = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r2["job"]}.result.json').read_text())
        self.assertNotEqual(res['bg_id'], run)  # a new run, even with the first one still running
        self.assertNotIn('sid', res)  # its own id comes from its hooks
        self.assertIn(run, self.run.alive)
        rec = self.sb.codex_run_get(res['bg_id'])
        self.assertTrue(rec['name'].endswith('Tests (fork)'))
        argv = self.sb.codex_argv(rec, 'codex')
        self.assertEqual(argv[:5], ['codex', 'fork', '--no-daemon', '-C', str(self.root / 'proj')])
        self.assertEqual(argv[-2:], ['--', SID_X])
        self.assertNotIn('--worktree', argv)
        self.assertEqual(self.sb.codex_find(SID_X)['run'], run)  # the original chat is still its first run
        self.hook('SessionStart', res['bg_id'], session_id=SID_Y)
        self.assertEqual(self.sb.codex_find(SID_Y)['run'], res['bg_id'])
        self.assertIn('codex_fork', self.sb.AGENT_FEATURES)

    def test_rpc_routes_codex_ids_to_codex(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.hook('SessionStart', run)
        self.sb.codex_alive = lambda runner=None: set()
        self.assertEqual(self.sb.rpc({'verb': 'stop', 'sid': SID_X}, NOW, agents=[]), {'ok': True, 'note': 'not running'})
        self.assertFalse(self.sb.rpc({'verb': 'compact', 'sid': SID_X}, NOW, agents=[])['ok'])

    def test_the_hard_limit_stops_only_that_accounts_busy_chats(self):
        self.add()
        self.add('Work')
        r1 = self.start(account='personal')
        r2 = self.start(account='work')
        q = self.tmp / 'sbhome' / 'queue'
        a, b = (json.loads((q / f'{r["job"]}.result.json').read_text())['bg_id'] for r in (r1, r2))
        self.sb.codex_run_update(a, {'status': 'busy', 'sid': SID_X})
        self.sb.codex_run_update(b, {'status': 'busy', 'sid': SID_Y})
        out = self.sb.codex_budget_stop('personal', runner=self.run)
        self.assertEqual([s['bg_id'] for s in out['stopped']], [a])
        self.assertIn(b, self.run.alive)

    def test_the_reaper_keeps_switchboards_codex_chats(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.sb.codex_run_update(run, {'pid': 500})
        procs = {1: {'ppid': 0, 'name': 'launchd'}, 400: {'ppid': 1, 'name': 'tmux'}, 500: {'ppid': 400, 'name': 'python3'},
                 501: {'ppid': 500, 'name': 'codex'}, 502: {'ppid': 501, 'name': 'claude'}, 900: {'ppid': 1, 'name': 'codex'}}
        keep = self.sb.protected_pids([], procs, {})
        self.assertTrue({400, 500, 501, 502} <= keep)
        self.assertNotIn(900, keep)  # a codex Switchboard did not start is not its to keep or end...
        self.assertFalse(self.sb.is_claude_cli('codex'))  # ...and is never a candidate either

    def test_removing_an_account_with_a_running_chat_is_refused(self):
        self.add(auth='api_key')
        self.keys.set('account-personal', 'OPENAI_API_KEY', SECRET)
        r = self.start()
        with self.assertRaises(ValueError):
            self.sb.account_remove({'account': 'personal'}, NOW)
        self.run.alive.clear()
        h = self.chome('personal')
        out = self.sb.account_remove({'account': 'personal'}, NOW)
        self.assertEqual((out['removed'], out['deleted']), ('personal', False))
        self.assertTrue(h.is_dir())
        self.assertEqual(json.loads((h / 'hooks.json').read_text())['hooks'], {})
        self.assertEqual(self.keys.d, {})
        self.assertEqual(self.sb.codex_accounts(), [])
        self.assertTrue(r['ok'])

    def test_the_hubs_terminal_attaches_to_the_tmux_session(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        got = {}
        rc = self.sb.run_term(f'term {run}', isatty=lambda: True, execve=lambda exe, argv, env: got.update(argv=argv))
        self.assertEqual(rc, 0)
        self.assertEqual(got['argv'][-3:], ['attach-session', '-t', f'sb-{run}'])
        self.run.alive.clear()
        self.assertEqual(self.sb.run_term(f'term {run}', isatty=lambda: True, execve=lambda *a: None), self.sb.TERM_LEFT)

    def test_lean_start_for_the_long_lived_wrapper(self):
        self.assertIn("'codex-run'", Path(self.sb.__file__).read_text().split('def lean_argv', 1)[1].split('\n\n')[0])


class OptionsTest(CodexBase):
    GOOD = [{}, {'model': 'gpt-5.5-codex'}, {'effort': 'xhigh'}, {'approval': 'never', 'sandbox': 'read-only'},
            {'approval': 'auto'}, {'approval': 'auto', 'sandbox': 'workspace-write'}, {'bypass': True}, {'search': True},
            {'profile': 'deep-work'}, {'worktree': True}, {'model': None, 'search': False}]
    BAD = [{'model': '-rf'}, {'model': 'a b'}, {'effort': 'ultracode'}, {'approval': 'untrusted'}, {'sandbox': 'none'},
           {'bypass': 'yes'}, {'profile': '../x'}, {'bypass': True, 'sandbox': 'read-only'},
           {'approval': 'auto', 'sandbox': 'danger-full-access'}, {'shell': 'rm'}, 'x']

    def test_the_machine_and_the_server_agree(self):
        for o in self.GOOD:
            self.assertEqual(self.sb.codex_opts(o), flags.parse_codex(o), o)
        for o in self.BAD:
            with self.assertRaises(ValueError, msg=o):
                self.sb.codex_opts(o)
            with self.assertRaises(flags.FlagError, msg=o):
                flags.parse_codex(o)
        self.assertEqual(self.sb.CODEX_EFFORTS, flags.CODEX_EFFORTS)
        self.assertEqual(self.sb.CODEX_APPROVALS, flags.CODEX_APPROVALS)
        self.assertEqual(self.sb.CODEX_SANDBOXES, flags.CODEX_SANDBOXES)
        self.assertEqual(self.sb.CODEX_MODEL_RE.pattern, flags.CODEX_MODEL_RE.pattern)

    def test_flags(self):
        f = self.sb.codex_flags({'approval': 'auto', 'bypass': False, 'profile': 'p', 'add_dirs': ['/a', '/b'], 'worktree': True})
        self.assertEqual(f, ['--approve-for-me', '-p', 'p', '--add-dir', '/a', '--add-dir', '/b', '--worktree'])
        self.assertEqual(self.sb.codex_flags({'bypass': True}), ['--dangerously-bypass-approvals-and-sandbox'])
        self.assertEqual(self.sb.codex_flags({'approval': 'never'}), ['-a', 'never'])
        rec = {'cwd': '/w', 'resume': SID_X, 'opts': {'worktree': True, 'model': 'm'}}
        self.assertEqual(self.sb.codex_argv(rec, 'codex'), ['codex', 'resume', '--no-daemon', '-C', '/w', '-m', 'm', '--', SID_X])
        self.assertEqual(self.sb.codex_argv({'cwd': '/w', 'opts': {}, 'prompt': '-x'}, 'codex'),
                         ['codex', '--no-daemon', '-C', '/w', '--', '-x'])  # a message that looks like a flag stays a message
        self.assertEqual(flags.parse_codex({'add_dirs': ['notes/a']}), {'add_dirs': ['notes/a']})
        with self.assertRaises(flags.FlagError):
            flags.parse_codex({'add_dirs': ['/etc']})
        with self.assertRaises(flags.FlagError):
            flags.parse_codex({'model': 'a'}, 'b')


class AppServerTest(unittest.TestCase):
    def test_json_rpc_over_stdio(self):
        """CodexAppServer against a stand-in that answers the way app-server does (one JSON message a line)."""
        sb = fresh_sb(Path(mkdtemp()))
        script = Path(mkdtemp()) / 'fake_app_server.py'
        script.write_text(
            'import json, sys\n'
            'for line in sys.stdin:\n'
            '    m = json.loads(line)\n'
            '    if "id" not in m: continue\n'
            '    print(json.dumps({"method": "configWarning", "params": {}}), flush=True)\n'
            '    if m["method"] == "account/rateLimits/read":\n'
            '        print(json.dumps({"id": m["id"], "error": {"code": -32600, "message": "codex account authentication required to read rate limits"}}), flush=True)\n'
            '    else:\n'
            '        print(json.dumps({"id": m["id"], "result": {"echo": m["method"]}}), flush=True)\n')
        os.environ['SB_CODEX_EXE'] = sys.executable
        try:
            def popen(argv, **kw):
                return sb.subprocess.Popen([sys.executable, str(script)], **kw)
            with sb.CodexAppServer(Path(mkdtemp()), popen=popen, timeout=20) as c:
                self.assertEqual(c.call('account/read', {}), {'echo': 'account/read'})
                with self.assertRaises(sb.CodexRpcError) as e:
                    c.call('account/rateLimits/read')
                self.assertEqual(e.exception.code, -32600)
        finally:
            os.environ.pop('SB_CODEX_EXE', None)


# ---- the server

MACH = [{'name': 'desk', 'label': 'Desk', 'target': 'me@x', 'os': 'mac'}]
T0 = 1_800_000_000.0


class Machines:
    def __init__(self):
        self.calls = []

    def __call__(self, target, req, timeout):
        self.calls.append(req)
        if req['verb'] == 'list':
            return {'ok': True, 'sessions': [], 'features': ['accounts', 'account_usage', 'codex', 'flags'],
                    'accounts': [{'id': 'default', 'name': 'Default', 'default': True},
                                 {'id': 'personal', 'name': 'Personal', 'agent': 'codex', 'installed': True, 'no_five_hour': True,
                                  'limits': {'five_hour': None, 'seven_day': 55, 'seven_day_reset': T0 + 86400, 'updated': T0,
                                             'no_five_hour': True},
                                  'usage': {'v': 1, 'at': T0, 'plan': 'free', 'limits': [{'kind': 'weekly_all', 'pct': 55, 'reset': T0 + 86400}],
                                            'no_session': True, 'credits': {'has': False, 'unlimited': False, 'balance': None}}}]}
        if req['verb'] == 'start':
            return {'ok': True, 'job': 'abcdefabcdef'}
        if req['verb'] == 'job':
            return {'ok': True, 'state': 'done', 'bg_id': 'ab' * 10}
        return {'ok': True}


class ServerCodexTest(unittest.TestCase):
    def setUp(self):
        self.m, self.clock = Machines(), [T0]
        self.cfg, self.state = Path(mkdtemp()), Path(mkdtemp())
        self.f = fleet.Fleet(MACH, self.m, clock=lambda: self.clock[0])
        self.app = server.App(self.f, state_dir=self.state, web_dir=self.state, clock=lambda: self.clock[0], cfg_dir=self.cfg,
                              pusher=lambda *a: None)
        self.app._refresh_soon = lambda *a, **k: None
        self.f.poll()

    def test_a_codex_account_reaches_the_apps_with_its_own_fields(self):
        a = next(x for x in self.f.state['desk']['accounts'] if x['id'] == 'personal')
        self.assertEqual((a['agent'], a['installed'], a['no_five_hour']), ('codex', True, True))
        self.assertTrue(a['limits']['no_five_hour'])
        self.assertTrue(a['usage']['no_session'])
        self.assertEqual(a['usage']['credits'], {'has': False, 'unlimited': False, 'balance': None})

    def wait_start(self):
        for _ in range(200):
            sent = [r for r in self.m.calls if r['verb'] == 'start']
            if sent:
                return sent[-1]
            threading.Event().wait(0.02)
        self.fail('no start went out')

    def test_new_with_codex_options(self):
        r = self.app.post('/api/new', {'machine': 'desk', 'folder': 'proj', 'agent': 'codex', 'model': 'gpt-5.5-codex',
                                       'codex': {'effort': 'high', 'sandbox': 'workspace-write'}, 'prompt': 'hi'})
        self.assertTrue(r['ok'])
        sent = self.wait_start()
        self.assertEqual(sent['agent'], 'codex')
        self.assertEqual(sent['codex'], {'model': 'gpt-5.5-codex', 'effort': 'high', 'sandbox': 'workspace-write'})
        self.assertNotIn('flags', sent)
        self.assertNotIn('mode', sent)

    def test_new_codex_chat_with_chrome(self):
        # the New sheet's Claude in Chrome switch, sent at the top as for a Claude chat, or among the Codex options
        for body in ({'chrome': True}, {'codex': {'chrome': True}}):
            self.m.calls.clear()
            r = self.app.post('/api/new', dict({'machine': 'desk', 'folder': 'proj', 'agent': 'codex', 'prompt': 'hi'}, **body))
            self.assertTrue(r['ok'])
            self.assertEqual(self.wait_start()['codex'], {'chrome': True})

    def test_a_codex_account_makes_it_a_codex_chat(self):
        self.app.post('/api/new', {'machine': 'desk', 'folder': '', 'account': 'personal'})
        sent = self.wait_start()
        self.assertEqual((sent['agent'], sent['account']), ('codex', 'personal'))

    def test_bad_codex_requests(self):
        for body in ({'machine': 'desk', 'agent': 'codex', 'codex': {'sandbox': 'none'}},
                     {'machine': 'desk', 'agent': 'codex', 'account': 'default'},
                     {'machine': 'auto', 'agent': 'codex'},
                     {'machine': 'desk', 'agent': 'gemini'}):
            with self.assertRaises(server.HttpError, msg=body):
                self.app.post('/api/new', body)

    def test_accounts_add_passes_the_agent(self):
        self.app.post('/api/accounts', {'op': 'add', 'machine': 'desk', 'name': 'Work', 'agent': 'codex'})
        sent = [r for r in self.m.calls if r['verb'] == 'account_add'][-1]
        self.assertEqual(sent['agent'], 'codex')


if __name__ == '__main__':
    unittest.main()
