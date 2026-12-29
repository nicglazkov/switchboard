"""Claude Code accounts (docs/specs/2026-12-16-accounts-and-agents.md, issue 91): the registry, each account's own
Claude folder, launches and look-ups routed by account, per-account limits, week and budget on the server, and the
rules that never bend: no secret is ever read or written outside the keychain, and nothing picks an account by usage."""
import contextlib, io, json, os, subprocess, sys, tempfile, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock
if not all((Path(__file__).resolve().parents[1] / f).is_file() for f in ('agent/sb.py', 'server/server.py')):
    raise unittest.SkipTest('Account sources missing')
from tests.helpers import fresh_sb, user, assistant, entry, write_transcript
from tests.test_library import FakeKeys
from tests.test_rpc import NOW, SID_A, SID_B
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, server  # noqa: E402

SID_W = 'cccccccc-1111-2222-3333-444444444444'


class AccountsBase(unittest.TestCase):
    """A home folder with the default Claude folder and a second account, Work, tied to ~/work."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp()).resolve()
        self.home = self.tmp / 'home'
        self.root = self.home / 'Claude'
        (self.root / 'proj').mkdir(parents=True)
        (self.home / 'work' / 'api').mkdir(parents=True)
        self.cdir = self.home / '.claude'
        (self.cdir / 'projects' / 'p1').mkdir(parents=True)
        self.cjson = self.home / '.claude.json'
        self.saved = {k: os.environ.get(k) for k in ('SB_ROOT', 'SB_CLAUDE_DIR', 'SB_CLAUDE_JSON', 'SB_USER_HOME', 'CLAUDE_CONFIG_DIR')}
        os.environ.update(SB_ROOT=str(self.root), SB_CLAUDE_DIR=str(self.cdir), SB_CLAUDE_JSON=str(self.cjson),
                          SB_USER_HOME=str(self.home))
        os.environ.pop('CLAUDE_CONFIG_DIR', None)
        self.sb = fresh_sb(self.tmp)
        self.keys = FakeKeys()
        self.sb.KEYCHAIN = self.keys
        self.calls = []

        def run(args, timeout=30, rc=None, account=None):
            aid = account or self.sb.current_account()
            self.calls.append((aid, list(args)))
            if rc is not None:
                rc.append(0)
            if args[0] == 'agents':
                return json.dumps(self.agents.get(aid, []))
            if args[:2] == ['auth', 'status']:
                return json.dumps({'loggedIn': aid == 'default', 'authMethod': 'claude.ai' if aid == 'default' else 'none',
                                   'apiProvider': 'firstParty', 'email': 'someone@example.com', 'orgName': 'Example'})
            return f'stopped {args[1]}' if args[0] == 'stop' else ''
        self.agents = {}
        self.sb.run_claude_cmd = run

    def tearDown(self):
        for k, v in self.saved.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    def add_work(self, **kw):
        req = dict({'name': 'Work', 'color': '#3a7bd5', 'folders': [str(self.home / 'work')]}, **kw)
        return self.sb.account_add(req, NOW, install=lambda p: p.mkdir(parents=True, exist_ok=True))['account']

    def work_home(self):
        return Path(self.sb.account_get('work')['home'])


class RegistryTest(AccountsBase):
    def test_incomplete_folder_install_retries_on_save(self):
        sb = self.sb
        with self.assertRaises(sb.RpcError):
            sb.account_add(dict(name='Work'), NOW, install=mock.Mock(side_effect=OSError()))
        self.assertTrue(sb.account_get('work')['setup'])
        with mock.patch.object(sb, 'install_account_folder') as install:
            sb.account_set(dict(account='work'), NOW)
        install.assert_called_once_with(self.work_home())
        self.assertNotIn('repair', sb.account_get('work'))

    def test_failed_endpoint_write_is_repaired_on_save(self):
        sb = self.sb
        self.add_work()
        with mock.patch.object(sb, 'write_endpoint_settings', side_effect=OSError()):
            with self.assertRaises(sb.RpcError):
                sb.account_set(dict(account='work', endpoint=dict(preset='silk')), NOW)
        with self.assertRaises(sb.RpcError):
            sb.resolve_account('work')
        sb.account_set(dict(account='work'), NOW)
        self.assertNotIn('repair', sb.account_get('work'))
        self.assertIn('ANTHROPIC_BASE_URL', json.loads((self.work_home() / 'settings.json').read_text())['env'])

    def test_failed_endpoint_cleanup_blocks_launch_until_saved_again(self):
        sb = self.sb
        with mock.patch.object(sb, 'drop_endpoint_settings', side_effect=OSError()):
            with self.assertRaises(sb.RpcError):
                self.add_work()
            with self.assertRaises(sb.RpcError):
                sb.account_set(dict(account='work', endpoint=None), NOW)
        self.assertTrue(sb.account_wire(sb.account_get('work'), NOW)['repair'])
        with self.assertRaises(sb.RpcError):
            sb.resolve_account(None, str(self.home / 'work'))
        with self.assertRaises(sb.RpcError):
            sb.account_env('work', {})
        self.assertEqual(sb.account_env('work', {}, management=True)['CLAUDE_CONFIG_DIR'], str(self.work_home()))
        sb.account_set(dict(account='work'), NOW)
        self.assertEqual(sb.resolve_account('work'), 'work')


    def test_no_registry_is_exactly_today(self):
        self.assertEqual(self.sb.account_ids(), ['default'])
        self.assertEqual(self.sb.claude_dir(), self.cdir)
        self.assertEqual(self.sb.claude_json_path(), self.cjson)
        env = self.sb.claude_env()
        self.assertNotIn('CLAUDE_CONFIG_DIR', env)
        self.assertEqual(self.sb.accounts_wire(NOW), [])
        self.assertEqual(self.sb.resolve_account(None, str(self.root)), 'default')

    def test_add_makes_a_folder_and_routes_by_it(self):
        w = self.add_work()
        self.assertEqual(w['id'], 'work')
        self.assertEqual(w['home'], str(self.home / '.claude-work'))
        self.assertTrue(self.work_home().is_dir())
        self.assertEqual(self.sb.claude_dir('work'), self.work_home())
        self.assertEqual(self.sb.claude_json_path('work'), self.work_home() / '.claude.json')
        self.assertEqual(self.sb.claude_dir(), self.cdir)  # the default account is untouched
        env = self.sb.claude_env(account='work')
        self.assertEqual(env['CLAUDE_CONFIG_DIR'], str(self.work_home()))
        self.assertTrue(os.path.isabs(env['CLAUDE_CONFIG_DIR']))
        with self.sb.as_account('work'):
            self.assertEqual(self.sb.claude_dir(), self.work_home())
            self.assertEqual(self.sb.claude_env()['CLAUDE_CONFIG_DIR'], str(self.work_home()))
        self.assertNotIn('CLAUDE_CONFIG_DIR', self.sb.claude_env())

    def test_a_process_started_under_an_account_knows_it(self):
        self.add_work()
        os.environ['CLAUDE_CONFIG_DIR'] = str(self.work_home())
        self.assertEqual(self.sb.current_account(), 'work')
        self.assertEqual(self.sb.claude_dir(), self.work_home())
        # asked for the default account, the inherited folder is dropped (the launcher, started from a Work hook)
        self.assertNotIn('CLAUDE_CONFIG_DIR', self.sb.claude_env(account='default'))
        os.environ['CLAUDE_CONFIG_DIR'] = str(self.tmp / 'somewhere-else')  # not one of ours: left as it is
        self.assertEqual(self.sb.current_account(), 'default')

    def test_bad_requests_are_refused(self):
        self.add_work()
        for req in ({'name': ''}, {'name': 'Work'}, {'name': 'Default'}, {'name': 'X', 'color': 'blue'}, {'name': 'X', 'auth': 'token'},
                    {'name': 'X', 'home': '/etc/x'}, {'name': 'X', 'home': str(self.cdir)}, {'name': 'X', 'home': str(self.home)},
                    {'name': 'X', 'id': 'default'}, {'name': 'X', 'folders': ['/etc']}):
            with self.assertRaises(ValueError, msg=req):
                self.sb.account_add(req, NOW, install=lambda p: None)
        self.assertEqual(self.sb.account_ids(), ['default', 'work'])

    def test_bindings_pick_the_account_and_a_request_overrides(self):
        self.add_work()
        self.sb.account_add({'name': 'Personal'}, NOW, install=lambda p: p.mkdir(parents=True, exist_ok=True))
        self.assertEqual(self.sb.resolve_account(None, str(self.home / 'work' / 'api')), 'work')
        self.assertEqual(self.sb.resolve_account(None, str(self.root / 'proj')), 'default')
        self.assertEqual(self.sb.resolve_account('personal', str(self.home / 'work')), 'personal')
        with self.assertRaises(ValueError):
            self.sb.resolve_account('nope', str(self.root))
        # a folder is tied to one account: tying it to another moves it
        self.sb.account_set({'account': 'personal', 'folders': [str(self.home / 'work' / 'api')]}, NOW)
        self.assertEqual(self.sb.resolve_account(None, str(self.home / 'work' / 'api')), 'personal')
        self.assertEqual(self.sb.resolve_account(None, str(self.home / 'work')), 'work')

    def test_home_folder_start_uses_account_tied_to_launch_dir(self):
        self.add_work()
        self.sb.account_add({'name': 'Personal'}, NOW, install=lambda p: p.mkdir(parents=True, exist_ok=True))
        standin = self.home / 'Desktop' / 'Claude'
        # 1. One tied folder (~/Claude, which is machine_root)
        self.sb.account_set({'account': 'work', 'folders': [str(self.root)]}, NOW)
        with mock.patch.object(self.sb, 'signed_in_now', lambda *a: True), \
                mock.patch.object(self.sb, 'trigger_launcher', lambda: None):
            r = self.sb.rpc_jobs('start', {'folder': '~', 'prompt': 'hi'}, NOW, lambda: [])
            job = json.loads((self.sb.paths_q()['queue'] / f"{r['job']}.json").read_text(encoding='utf-8'))
            self.assertEqual(job['account'], 'work')
            # Explicit account picked by the person always wins
            r2 = self.sb.rpc_jobs('start', {'folder': '~', 'prompt': 'hi', 'account': 'personal'}, NOW, lambda: [])
            job2 = json.loads((self.sb.paths_q()['queue'] / f"{r2['job']}.json").read_text(encoding='utf-8'))
            self.assertEqual(job2['account'], 'personal')
        # 2. Two tied folders (~/Claude -> work, ~/Desktop/Claude -> personal) when root == home
        standin.mkdir(parents=True, exist_ok=True)
        self.sb.account_set({'account': 'personal', 'folders': [str(standin)]}, NOW)
        with mock.patch.object(self.sb, 'machine_root', lambda wait=True: self.home), \
                mock.patch.object(self.sb, 'signed_in_now', lambda *a: True), \
                mock.patch.object(self.sb, 'trigger_launcher', lambda: None):
            r3 = self.sb.rpc_jobs('start', {'folder': '', 'prompt': 'hi'}, NOW, lambda: [])
            job3 = json.loads((self.sb.paths_q()['queue'] / f"{r3['job']}.json").read_text(encoding='utf-8'))
            self.assertEqual(job3['account'], 'personal')
        # 3. Home folder itself tied (stand-in untied) -> still resolves to home's tied account
        self.sb.account_set({'account': 'personal', 'folders': []}, NOW)
        self.sb.account_set({'account': 'work', 'folders': [str(self.home)]}, NOW)
        with mock.patch.object(self.sb, 'machine_root', lambda wait=True: self.home), \
                mock.patch.object(self.sb, 'signed_in_now', lambda *a: True), \
                mock.patch.object(self.sb, 'trigger_launcher', lambda: None):
            r4 = self.sb.rpc_jobs('start', {'folder': '', 'prompt': 'hi'}, NOW, lambda: [])
            job4 = json.loads((self.sb.paths_q()['queue'] / f"{r4['job']}.json").read_text(encoding='utf-8'))
            self.assertEqual(job4['account'], 'work')

    def test_tied_folders_are_trusted_in_that_accounts_own_file(self):
        self.add_work()
        cj = json.loads((self.work_home() / '.claude.json').read_text())
        self.assertTrue(cj['projects'][self.sb.trust_key(self.home / 'work')]['hasTrustDialogAccepted'])
        self.assertFalse(self.cjson.exists())  # the default account's file was never written
        with self.sb.as_account('work'):
            self.assertTrue(self.sb.pretrust(self.root / 'proj'))
        self.assertIn(self.sb.trust_key(self.root / 'proj'), json.loads((self.work_home() / '.claude.json').read_text())['projects'])
        self.assertFalse(self.cjson.exists())

    def test_required_registry_write_never_runs_without_the_claim(self):
        change = mock.Mock(return_value={'accounts': []})
        with mock.patch.object(self.sb, 'lock_take', return_value=False), mock.patch.object(self.sb, 'UPDATE_LOCK_WAIT', 0):
            with self.assertRaises(OSError):
                self.sb.locked_update(self.sb.accounts_file(), change, must=True)
        change.assert_not_called()

    def test_remove_preserves_a_second_account_inside_the_folder(self):
        self.add_work()
        nested = self.work_home() / 'nested'
        self.sb.account_add({'name': 'Other', 'home': str(nested)}, NOW,
                            install=lambda p: p.mkdir(parents=True, exist_ok=True))
        (nested / 'keep').touch()
        result = self.sb.account_remove({'account': 'work', 'delete': True}, NOW, lambda: [])
        self.assertFalse(result['deleted'])
        self.assertTrue((nested / 'keep').exists())

    def test_remove_keeps_the_folder_unless_asked(self):
        self.add_work()
        with self.assertRaises(ValueError):
            self.sb.account_remove({'account': 'default'}, NOW, lambda: [])
        busy = [{'id': 'abcd1234', 'kind': 'background', 'status': 'busy', 'account': 'work'}]
        with self.assertRaises(ValueError):
            self.sb.account_remove({'account': 'work'}, NOW, lambda: busy)
        r = self.sb.account_remove({'account': 'work'}, NOW, lambda: [])
        self.assertEqual((r['removed'], r['deleted']), ('work', False))
        self.assertTrue(Path(r['home']).is_dir())
        self.assertEqual(self.sb.account_ids(), ['default'])
        self.add_work()
        r = self.sb.account_remove({'account': 'work', 'delete': True}, NOW, lambda: [])
        self.assertTrue(r['deleted'])
        self.assertFalse(Path(r['home']).exists())
        self.assertTrue(self.cdir.is_dir())


class SecretsTest(AccountsBase):
    def test_an_api_key_lives_only_in_the_keychain(self):
        self.add_work(auth='api_key')
        secret = 'sk-test-' + 'x' * 30
        r = self.sb.rpc({'verb': 'account_key', 'account': 'work', 'key': secret}, NOW, agents=[])
        self.assertEqual(r, {'ok': True, 'account': 'work', 'has_key': True})
        self.assertEqual(self.keys.get('account-work', 'ANTHROPIC_API_KEY'), secret)
        env = self.sb.claude_env(account='work')
        self.assertEqual(env['ANTHROPIC_API_KEY'], secret)
        self.assertNotIn('ANTHROPIC_API_KEY', self.sb.claude_env())  # never the default account's
        wire = json.dumps(self.sb.accounts_wire(NOW))
        self.assertNotIn(secret, wire)
        self.assertIn('"has_key": true', wire)
        for f in [p for p in self.tmp.rglob('*') if p.is_file()]:
            self.assertNotIn(secret, f.read_text(errors='replace'), f)  # no file anywhere, logs included

    def test_a_replaced_key_is_used_at_once_and_a_miss_is_not_kept(self):
        self.add_work(auth='api_key')
        self.assertIsNone(self.sb.account_key_get('work'))  # asked before the key was saved
        self.keys.set('account-work', 'ANTHROPIC_API_KEY', 'sk-old-' + 'a' * 20)
        self.assertEqual(self.sb.account_key_get('work'), 'sk-old-' + 'a' * 20)  # the miss was not cached
        # Another process (the rpc) replaces it: this long-lived one sees the stamp move and asks again.
        self.keys.set('account-work', 'ANTHROPIC_API_KEY', 'sk-new-' + 'b' * 20)
        os.utime(self.sb.SB_HOME / 'keys.stamp', ns=(1, 1)) if (self.sb.SB_HOME / 'keys.stamp').exists() else None
        self.sb._keys_touch()
        self.assertEqual(self.sb.account_key_get('work'), 'sk-new-' + 'b' * 20)

    def test_no_keychain_means_no_key_is_saved(self):
        self.add_work(auth='api_key')
        self.sb.KEYCHAIN = self.sb.FileSecrets(self.tmp / 'secrets.json')
        with self.assertRaises(ValueError) as e:
            self.sb.account_key_put('work', 'sk-test-' + 'x' * 30)
        self.assertIn('no keychain', str(e.exception))
        self.assertFalse((self.tmp / 'secrets.json').exists())

    def test_a_removed_account_says_when_a_copy_of_its_key_is_left(self):
        self.add_work(auth='api_key')
        self.sb.KEYCHAIN = mock.Mock(kind='test')
        self.sb.KEYCHAIN.rm.side_effect = self.sb.SecretLeft('Delete ~/secrets.json.bak.')
        with self.assertRaises(ValueError) as e:
            self.sb.account_remove({'account': 'work'}, NOW, lambda: [])
        self.assertEqual(str(e.exception), 'The account is removed. Delete ~/secrets.json.bak.')
        self.assertNotIn('work', [a['id'] for a in self.sb.accounts()])

    def test_linux_saves_an_account_key_only_in_the_secret_service(self):
        self.add_work(auth='api_key')
        ls = self.sb.LinuxSecrets(self.tmp / 'secrets.json')
        ls.tool, ls.bus, ls.kind = 'secret-tool', True, 'Secret Service'
        store = {}

        class R:
            def __init__(self, rc, out=''):
                self.returncode, self.stdout, self.stderr = rc, out, 'no keyring' if rc else ''

        def st(args, stdin=None, up=[True]):
            k = args[-1]
            if args[0] == 'store':
                if not up[0]:
                    return R(1)
                store[k] = stdin
                return R(0)
            if args[0] == 'lookup':
                return R(0, store[k] + '\n') if k in store else R(1)
            store.pop(k, None)
            return R(0)
        ls._st = st
        self.sb.KEYCHAIN = ls
        # An old copy in the file (saved once over SSH) is dropped when the Secret Service takes the new one.
        self.sb.FileSecrets.set(ls, 'account-work', 'ANTHROPIC_API_KEY', 'sk-old-' + 'a' * 20)
        self.sb.account_key_put('work', 'sk-new-' + 'b' * 20)
        self.assertEqual(ls.get('account-work', 'ANTHROPIC_API_KEY'), 'sk-new-' + 'b' * 20)
        self.assertIsNone(self.sb.FileSecrets.get(ls, 'account-work', 'ANTHROPIC_API_KEY'))
        st.__defaults__[1][0] = False  # the Secret Service will not save: no file fallback for an account key
        with self.assertRaises(ValueError):
            self.sb.account_key_put('work', 'sk-third-' + 'c' * 20)
        self.assertIsNone(self.sb.FileSecrets.get(ls, 'account-work', 'ANTHROPIC_API_KEY'))

    def test_key_helper_tells_a_keychain_error_from_no_key(self):
        import io
        self.add_work(auth='api_key')
        acct = self.sb.account_get('work')
        acct.setdefault('endpoint', {})['preset'] = 'silk'
        self.sb.account_get = lambda aid: acct

        class Locked(FakeKeys):
            def get(self, tool, name):
                raise ValueError('The keychain did not answer in 30 seconds.')
        self.sb.KEYCHAIN = Locked()
        err = io.StringIO()
        self.assertEqual(self.sb.key_helper('work', out=io.StringIO(), err=err), 1)
        self.assertIn('did not give the key', err.getvalue())

    def test_sign_in_state_keeps_only_whether_and_how(self):
        self.add_work()
        r = self.sb.rpc({'verb': 'accounts'}, NOW, agents=[])
        by = {a['id']: a for a in r['accounts']}
        self.assertEqual((by['default']['signed_in'], by['work']['signed_in']), (True, False))
        self.assertIn(('work', ['auth', 'status', '--json']), self.calls)
        text = json.dumps(r) + ''.join(p.read_text(errors='replace') for p in self.tmp.rglob('*.json') if p.is_file())
        for leak in ('someone@example.com', 'Example', 'oauthAccount'):
            self.assertNotIn(leak, text)

    def test_nothing_reads_credentials(self):
        src = (Path(__file__).resolve().parents[1] / 'agent' / 'sb.py').read_text(encoding='utf-8')
        for word in ('.credentials.json', 'oauthAccount', "'accessToken'", "'refreshToken'"):
            self.assertNotIn(word, src)


class AgentsAndTranscriptsTest(AccountsBase):
    def test_removed_account_does_not_list_default_chats_as_its_own(self):
        with self.assertRaises(self.sb.RpcError):
            self.sb.account_env('removed', {}, management=True)

    def test_missing_logs_only_read_the_launch_accounts_transcript(self):
        self.add_work()
        for root in (self.cdir, self.work_home()):
            folder = root / 'projects' / 'one'
            folder.mkdir(parents=True, exist_ok=True)
            (folder / (SID_W + '.jsonl')).touch()
        expected = self.work_home() / 'projects' / 'one' / (SID_W + '.jsonl')
        with self.sb.as_account('work'), mock.patch.object(self.sb, 'run_claude_cmd', side_effect=OSError()), \
                mock.patch.object(self.sb, 'transcript_stats', return_value={}) as read:
            self.sb.find_url('abcd1234', wait=0, sid=SID_W)
            read.assert_called_once_with(expected)

    def test_single_account_read_does_not_inherit_a_removed_account(self):
        with self.sb.as_account('removed'), mock.patch.object(
                self.sb, '_account_agents', side_effect=lambda aid: [self.sb.current_account()]):
            self.assertEqual(self.sb.claude_agents(), ['default'])
            self.assertEqual(self.sb.current_account(), 'removed')

    def test_independent_account_reads_overlap_in_registry_order(self):
        import threading
        self.add_work()
        both = threading.Barrier(2, timeout=5)
        def read(aid):
            both.wait()
            return [dict(account=self.sb.current_account(), id=aid)]
        with mock.patch.object(self.sb, '_account_agents', read):
            rows = self.sb.claude_agents()
        self.assertEqual([r['account'] for r in rows], ['default', 'work'])

    def test_every_account_is_asked_and_rows_say_whose(self):
        self.add_work()
        self.agents = {'default': [{'id': 'aaaa1111', 'kind': 'background', 'status': 'idle', 'sessionId': SID_A}],
                       'work': [{'id': 'bbbb2222', 'kind': 'background', 'status': 'busy', 'sessionId': SID_W}]}
        rows = self.sb.claude_agents()
        self.assertTrue(self.sb.agents_known(rows))
        self.assertEqual({(a['id'], a['account']) for a in rows}, {('aaaa1111', 'default'), ('bbbb2222', 'work')})
        self.assertEqual(self.sb.bg_account('bbbb2222'), 'work')

    def test_one_account_failing_makes_the_answer_unknown(self):
        self.add_work()
        self.agents = {'default': [{'id': 'aaaa1111', 'kind': 'background', 'status': 'idle', 'sessionId': SID_A}]}
        real = self.sb.run_claude_cmd

        def run(args, timeout=30, rc=None, account=None):
            if args[0] == 'agents' and (account or self.sb.current_account()) == 'work':
                raise RuntimeError('no answer')
            return real(args, timeout=timeout, rc=rc, account=account)
        self.sb.run_claude_cmd = run
        rows = self.sb.claude_agents()
        self.assertFalse(self.sb.agents_known(rows))
        self.assertEqual([a['id'] for a in rows], ['aaaa1111'])

    def test_transcripts_of_every_account_are_found(self):
        self.add_work()
        rows = [dict(user('2026-10-01T00:00:01Z', 'hi'), cwd=str(self.home / 'work'), sessionId=SID_W)]
        (self.work_home() / 'projects' / 'w1').mkdir(parents=True)
        p = write_transcript(self.work_home() / 'projects' / 'w1', rows, name=f'{SID_W}.jsonl')
        self.assertEqual(self.sb.account_of_path(p), 'work')
        self.assertEqual(self.sb.account_of_path(str(self.cdir / 'projects' / 'x.jsonl')), 'default')
        tp, _ = self.sb.find_session(SID_W)
        self.assertEqual(Path(tp), Path(p))
        self.assertEqual(self.sb.spend_accounts(), {SID_W: 'work'})

    def test_moved_account_keeps_its_transcript_and_subagents_on_the_next_list(self):
        self.add_work()
        old = self.work_home()
        project = old / 'projects' / 'one'
        sub = project / SID_W / 'subagents'
        sub.mkdir(parents=True)
        rows = [dict(user('2026-10-01T00:00:01Z', 'hi'), cwd=str(self.home / 'work'), sessionId=SID_W)]
        path = write_transcript(project, rows, name=f'{SID_W}.jsonl')
        os.utime(path, (NOW - 60, NOW - 60))
        moved = old.with_name(old.name + '-moved')
        sb = self.sb
        with mock.patch.object(sb, 'TASK_ROOTS_KEEP', 3600):
            for home in (old, moved):
                if home == moved:
                    old.rename(moved)
                    sb.accounts_update(lambda accounts: [dict(a, home=str(moved)) if a['id'] == 'work' else a for a in accounts])
                listing = sb.list_sessions(NOW, [], procs={})
                self.assertEqual({s['sid']: s['account'] for s in listing}.get(SID_W), 'work')
                self.assertIn(home / sub.relative_to(old), list(sb._task_dirs(SID_W)))

    def test_stop_and_the_hard_limit_stay_in_their_account(self):
        self.add_work()
        rows = [{'id': 'aaaa1111', 'kind': 'background', 'status': 'busy', 'sessionId': SID_A, 'account': 'default'},
                {'id': 'bbbb2222', 'kind': 'background', 'status': 'busy', 'sessionId': SID_W, 'account': 'work'}]
        r = self.sb.budget_stop(rows, account='work')
        self.assertEqual([s['bg_id'] for s in r['stopped']], ['bbbb2222'])
        self.assertEqual(self.calls, [('work', ['stop', 'bbbb2222'])])
        self.calls.clear()
        r = self.sb.budget_stop(rows)
        self.assertEqual(self.calls, [('default', ['stop', 'aaaa1111'])])

    def test_each_accounts_budget_reaches_only_its_hooks(self):
        self.add_work()
        over = {'known': True, 'day': '2026-12-16', 'over_budget': True, 'blocking': True, 'summary': 's', 'notice': 'n', 'block': 'Stop.'}
        fine = dict(over, over_budget=False, blocking=False, block=None, notice=None)
        self.sb.rpc({'verb': 'list', 'budget': fine, 'budgets': {'work': over, 'nope': over}}, NOW, agents=[])
        self.assertTrue(self.sb.budget_status(NOW, fetch=lambda: None, account='work')['blocking'])
        self.assertFalse(self.sb.budget_status(NOW, fetch=lambda: None)['blocking'])


class ReaperTest(AccountsBase):
    def test_a_second_accounts_background_chat_is_never_reaped(self):
        self.add_work()
        P = lambda ppid, name, age_h=10: {'ppid': ppid, 'name': 'claude.exe' if self.sb.IS_WIN else name, 'age': age_h * 3600, 'mb': 100, 'tty': '??'}
        (self.cdir / 'daemon').mkdir()
        (self.cdir / 'daemon' / 'roster.json').write_text(json.dumps({'supervisorPid': 100, 'workers': {'w1': {'pid': 110}}}))
        (self.work_home() / 'daemon').mkdir()
        (self.work_home() / 'daemon' / 'roster.json').write_text(json.dumps({'supervisorPid': 200, 'workers': {'w1': {'pid': 210}}}))
        procs = {100: P(1, 'claude'), 110: P(100, 'claude bg-pty-host'), 111: P(110, 'claude bg-spare'),
                 200: P(1, 'claude'), 210: P(200, 'claude bg-pty-host'), 211: P(210, 'claude bg-spare'),
                 220: P(1, 'claude bg-pty-host', 40), 221: P(220, 'claude bg-spare', 40),  # re-adopted Work worker
                 300: P(1, 'claude', 30)}                                                  # a real stray
        args = {100: ['claude', 'daemon', 'run'], 200: ['claude', 'daemon', 'run'], 110: ['claude', '--bg-pty-host'],
                210: ['claude', '--bg-pty-host'], 111: ['claude', '--bg-spare'], 211: ['claude', '--bg-spare'],
                220: ['claude', '--bg-pty-host'], 221: ['claude', '--bg-spare'], 300: ['claude', '-p']}
        agents = [{'kind': 'background', 'pid': 221, 'account': 'work'}]  # Work's claude agents knows its chat
        roster = self.sb._roster()
        self.assertEqual(sorted(roster['supervisorPids']), [100, 200])
        keep = self.sb.protected_pids(agents, procs, roster)
        for pid in (100, 110, 111, 200, 210, 211, 220, 221):
            self.assertIn(pid, keep)
        found = self.sb.find_orphans(agents, procs, roster, cmdlines=lambda pids: {p: args[p] for p in pids if p in args})
        self.assertEqual([o['pid'] for o in found], [300])

    def test_an_unreadable_roster_of_any_account_means_no_reaping_helpers(self):
        self.add_work()
        (self.cdir / 'daemon').mkdir()
        (self.cdir / 'daemon' / 'roster.json').write_text(json.dumps({'supervisorPid': 100, 'workers': {}}))
        (self.work_home() / 'daemon').mkdir()
        (self.work_home() / 'daemon' / 'roster.json').write_text('{broken')
        self.assertIsNone(self.sb._roster())


class LaunchTest(AccountsBase):
    def setUp(self):
        super().setUp()
        self.sb.trigger_launcher = lambda: None
        self.sb.signed_in_now = lambda *a: True

        def no_claude(*a, **kw):
            raise RuntimeError('no claude in tests')
        self.sb.run_claude_opus = no_claude
        self.launched = []

    def drain(self):
        def run(argv, cwd, env):
            self.launched.append({'argv': argv, 'cwd': cwd, 'env': env})
            return 0, '  claude stop 3022c163    stop this session\n'
        self.sb.launch_queue(runner=run, find_url=lambda bg: 'https://claude.ai/code/session_X',
                             make_handoff=lambda tp, sid: None, now=NOW + 5, live=lambda bg: 'ready')

    def start(self, **req):
        r = self.sb.rpc(dict({'verb': 'start', 'prompt': 'hello', 'trust': True}, **req), NOW, agents=[])
        self.assertTrue(r['ok'], r)
        self.drain()
        return self.launched[-1]

    def test_a_tied_folder_launches_in_its_account(self):
        self.add_work()
        os.environ['SB_ROOT'] = str(self.home)
        l = self.start(folder='work/api')
        self.assertEqual(l['env']['CLAUDE_CONFIG_DIR'], str(self.work_home()))
        l = self.start(folder='Claude/proj')
        self.assertNotIn('CLAUDE_CONFIG_DIR', l['env'])
        l = self.start(folder='work/api', account='default')  # a request that names one wins over the tie
        self.assertNotIn('CLAUDE_CONFIG_DIR', l['env'])
        r = self.sb.rpc({'verb': 'start', 'folder': 'Claude/proj', 'account': 'nope'}, NOW, agents=[])
        self.assertFalse(r['ok'])

    def test_limits_never_change_the_account(self):
        """However full an account is, a launch stays in the account asked for (or tied, or the default)."""
        self.add_work()
        os.environ['SB_ROOT'] = str(self.home)
        full = {'five_hour': 100, 'seven_day': 100, 'five_hour_reset': NOW + 3600, 'seven_day_reset': NOW + 86400, 'updated': NOW}
        for aid in ('default', 'work'):
            self.sb._jput(self.sb.paths()['state'] / f'{aid}.json', dict(limits=full, account=aid))
        self.sb.budget_put({'known': True, 'blocking': True, 'over_budget': True, 'day': 'd', 'block': 'x'}, NOW)
        self.assertNotIn('CLAUDE_CONFIG_DIR', self.start(folder='Claude/proj')['env'])
        self.assertEqual(self.start(folder='work/api')['env']['CLAUDE_CONFIG_DIR'], str(self.work_home()))
        # and no code reads limits or usage when it picks one
        import inspect
        for fn in (self.sb.resolve_account, self.sb.account_for_folder, self.sb.mcp_account):
            src = inspect.getsource(fn)
            for word in ('limits', 'budget', 'usage', 'seven_day', 'five_hour'):
                self.assertNotIn(word, src.split('"""')[-1], (fn.__name__, word))

    def test_non_token_never_opens_a_login_record(self):
        with mock.patch.object(self.sb, '_jget') as read:
            self.assertIsNone(self.sb.login_take('z' * 32, NOW))
            read.assert_not_called()

    def test_sign_in_opens_claude_codes_own_login_for_that_account(self):
        self.add_work()
        import time
        r = self.sb.rpc({'verb': 'account_login', 'account': 'work', 'method': 'claudeai'}, time.time(), agents=[])
        tok = r['token']
        self.assertRegex(tok, r'^[0-9a-f]{32}$')
        ran = []
        os.environ['SSH_ORIGINAL_COMMAND'] = f'term {tok}'
        try:
            rc = self.sb.run_term(f'term {tok}', isatty=lambda: True, execve=lambda exe, argv, env: ran.append((argv, env)),
                                  run=lambda argv, env, cwd: ran.append((argv, env)) or subprocess.CompletedProcess(argv, 0))  # Windows
        finally:
            os.environ.pop('SSH_ORIGINAL_COMMAND', None)
        self.assertEqual(rc, 0)
        argv, env = ran[0]
        self.assertEqual(argv[1:], ['auth', 'login', '--claudeai'])
        self.assertEqual(env['CLAUDE_CONFIG_DIR'], str(self.work_home()))
        self.assertIsNone(self.sb.login_take(tok))  # one use only
        self.assertIsNone(self.sb.login_take('0' * 32))

    def test_a_sign_in_from_another_computer_opens_no_browser_here(self):
        import time
        self.add_work()
        for win in (False, True):
            tok = self.sb.rpc({'verb': 'account_login', 'account': 'work', 'method': 'device'}, time.time(), agents=[])['token']
            ran = []
            with mock.patch.object(self.sb, 'IS_WIN', win), mock.patch.object(self.sb.os, 'chdir'):
                self.assertEqual(self.sb.run_term(f'term {tok}', isatty=lambda: True, watch=lambda argv, env: ran.append((argv, env)) or 0,
                                                  run=lambda argv, env, cwd: ran.append((argv, env)) or subprocess.CompletedProcess(argv, 0)), 0)
            argv, env = ran[0]
            self.assertEqual(argv[1:], ['auth', 'login', '--claudeai'])
            self.assertTrue(env['BROWSER'].endswith('where.exe' if win else 'true'), env['BROWSER'])
            self.assertEqual(env['FORCE_HYPERLINK'], '0')
            self.assertEqual(env['CLAUDE_CONFIG_DIR'], str(self.work_home()))
        here = self.sb.login_env({'account': 'work', 'action': 'login', 'method': None})
        self.assertEqual(here.get('BROWSER'), os.environ.get('BROWSER'), 'a sign-in at the computer itself still opens its page')
        self.assertIn('sign_in_far', self.sb.AGENT_FEATURES)

    def test_old_tokens_do_not_open(self):
        self.add_work()
        tok = self.sb.rpc({'verb': 'account_logout', 'account': 'work'}, NOW, agents=[])['token']
        self.assertIsNone(self.sb.login_take(tok, now=NOW + self.sb.LOGIN_TTL + 1))

    def test_attach_runs_under_the_chats_account(self):
        self.add_work()
        self.agents = {'work': [{'id': 'bbbb2222', 'kind': 'background', 'status': 'busy', 'sessionId': SID_W}]}
        ran = []
        self.sb.run_term('term bbbb2222', isatty=lambda: True, execve=lambda exe, argv, env: ran.append((argv, env)),
                         run=lambda argv, env, cwd: ran.append((argv, env)) or subprocess.CompletedProcess(argv, 0))  # Windows
        self.assertEqual(ran[0][0][1:], ['attach', 'bbbb2222'])
        self.assertEqual(ran[0][1]['CLAUDE_CONFIG_DIR'], str(self.work_home()))


class InstallTest(AccountsBase):
    def test_every_account_folder_gets_hooks_and_tools_and_loses_them_on_uninstall(self):
        self.sb.account_add({'name': 'Work'}, NOW, install=lambda p: None)
        wh = self.work_home()
        self.sb.install_account_folder(wh, sb_path='/x/sb.py', python='python3', opts={})
        s = json.loads((wh / 'settings.json').read_text())
        self.assertIn('sb.py', s['statusLine']['command'])
        self.assertTrue(s['hooks'])
        cj = json.loads((wh / '.claude.json').read_text())
        self.assertEqual(cj['mcpServers']['switchboard']['env'], {'CLAUDE_CONFIG_DIR': str(wh)})
        self.assertFalse((self.cdir / 'settings.json').exists())  # the default account's folder is not touched
        (wh / '.credentials.json').write_text('{"not": "read"}')
        self.sb.uninstall_account_folder(wh)
        s = json.loads((wh / 'settings.json').read_text())
        self.assertNotIn('statusLine', s)
        self.assertFalse(s.get('hooks'))
        self.assertNotIn('switchboard', json.loads((wh / '.claude.json').read_text()).get('mcpServers') or {})
        self.assertEqual((wh / '.credentials.json').read_text(), '{"not": "read"}')

    def uninstall(self):
        err = io.StringIO()
        with contextlib.redirect_stderr(err), contextlib.redirect_stdout(err):
            code = self.sb.uninstall(home=self.home)
        return code, err.getvalue()

    def test_uninstall_says_which_account_it_could_not_clean_and_cleans_the_rest(self):
        """A hook left behind runs a sb.py that is gone: Claude Code takes its exit code 2 as "block this message"."""
        homes = {}
        for name in ('Work', 'Other'):
            homes[name] = Path(self.sb.account_add({'name': name}, NOW, install=lambda p: None)['account']['home'])
        for d in (*homes.values(), self.cdir):
            self.sb.install_account_folder(d, sb_path='/x/sb.py', python='python3', opts={})
        good = (homes['Work'] / 'settings.json').read_text()
        (homes['Work'] / 'settings.json').write_text(good + '}')
        code, err = self.uninstall()
        self.assertEqual(code, 1, err)
        self.assertIn(str(homes['Work'] / 'settings.json'), err)
        self.assertNotIn(str(homes['Other']), err)
        self.assertNotIn('Traceback', err)
        for d in (homes['Other'], self.cdir):
            self.assertNotIn('sb.py', (d / 'settings.json').read_text())
        self.assertNotIn('switchboard', json.loads((homes['Work'] / '.claude.json').read_text()).get('mcpServers') or {})
        (homes['Work'] / 'settings.json').write_text(good)
        self.assertEqual(self.uninstall(), (0, ''))
        self.assertNotIn('sb.py', (homes['Work'] / 'settings.json').read_text())

    def test_uninstall_cleans_the_other_accounts_when_the_default_one_fails(self):
        wh = Path(self.sb.account_add({'name': 'Work'}, NOW, install=lambda p: None)['account']['home'])
        self.sb.install_account_folder(wh, sb_path='/x/sb.py', python='python3', opts={})
        (self.cdir / 'settings.json').write_text('{')
        code, err = self.uninstall()
        self.assertEqual(code, 1, err)
        self.assertIn(str(self.cdir / 'settings.json'), err)
        self.assertNotIn('sb.py', (wh / 'settings.json').read_text())

    def test_uninstall_without_a_readable_list_of_accounts(self):
        """It takes the accounts it can find by their folder's name, and says that it can't be sure."""
        wh = Path(self.sb.account_add({'name': 'Work'}, NOW, install=lambda p: None)['account']['home'])
        self.sb.install_account_folder(wh, sb_path='/x/sb.py', python='python3', opts={})
        mine = self.home / '.claude-mine'
        mine.mkdir()
        (mine / 'settings.json').write_text('{"model": "opus"}')
        self.sb.accounts_file().write_text('{')
        code, err = self.uninstall()
        self.assertEqual(code, 1, err)
        self.assertIn(str(self.sb.accounts_file()), err)
        self.assertNotIn('sb.py', (wh / 'settings.json').read_text())
        self.assertEqual([p.name for p in mine.iterdir()], ['settings.json'])

    def test_uninstall_deletes_the_search_index_and_names_it_when_it_cannot(self):
        """It holds the text of chats, so it is never left behind without a word."""
        d, off = self.sb.search_dir(), self.sb._search_off()
        d.mkdir(parents=True)
        (d / 'said.db').write_text('words')
        self.assertEqual(self.uninstall(), (0, ''))
        self.assertFalse(d.exists() or off.exists())
        d.mkdir()
        (d / 'said.db-wal').write_text('words')  # (what is left when only the main file could go)
        real, now = self.sb.shutil.rmtree, self.sb.time.monotonic
        late = iter(range(0, 10000, 3))

        def stuck(p, *a, **kw):
            if Path(p) == d:
                raise PermissionError(13, 'in use', str(p))
            return real(p, *a, **kw)
        with mock.patch.object(self.sb.shutil, 'rmtree', stuck), mock.patch.object(self.sb.time, 'monotonic', lambda: next(late)), \
                mock.patch.object(self.sb.time, 'sleep', lambda s: self.assertTrue(off.exists(), 'a pass at work is told to stop')):
            code, err = self.uninstall()
        self.assertEqual(code, 1, err)
        self.assertIn(f'{d} could not be deleted (in use)', err)
        self.assertFalse(off.exists(), 'search is not off after a new install')
        self.assertEqual(self.uninstall(), (0, ''))
        self.assertFalse(d.exists())

    def test_uninstall_names_a_codex_account_it_could_not_clean(self):
        ch = self.home / '.codex-work'
        ch.mkdir()
        self.sb.accounts_file().parent.mkdir(parents=True, exist_ok=True)
        self.sb.accounts_file().write_text(json.dumps({'accounts': [{'id': 'cx', 'name': 'Cx', 'agent': 'codex', 'home': str(ch)}]}))
        (ch / 'hooks.json').write_text('{"hooks": "mine"')
        code, err = self.uninstall()
        self.assertEqual(code, 1, err)
        self.assertIn(str(ch / 'hooks.json'), err)
        self.assertEqual((ch / 'hooks.json').read_text(), '{"hooks": "mine"')

    def test_a_status_line_the_user_had_comes_back(self):
        self.sb.account_add({'name': 'Work'}, NOW, install=lambda p: None)
        wh = self.work_home()
        wh.mkdir(parents=True, exist_ok=True)
        (wh / 'settings.json').write_text(json.dumps({'statusLine': {'type': 'command', 'command': 'my-line'}}))
        self.sb.install_account_folder(wh, sb_path='/x/sb.py', python='python3', opts={})
        self.assertTrue((wh / 'switchboard' / 'statusline.prev.json').exists())
        self.sb.uninstall_account_folder(wh)
        self.assertEqual(json.loads((wh / 'settings.json').read_text())['statusLine']['command'], 'my-line')


class HooksAndToolsTest(AccountsBase):
    def test_pings_and_state_say_whose_chat(self):
        self.add_work()
        os.environ['CLAUDE_CONFIG_DIR'] = str(self.work_home())
        sent = []
        self.sb.hook_ping({'hook_event_name': 'UserPromptSubmit', 'session_id': SID_W}, {}, NOW, ping=sent.append)
        self.assertEqual((sent[0]['account'], sent[0]['agent']), ('work', 'claude'))

    def test_run_on_and_continue_on_carry_the_callers_account(self):
        self.add_work()
        os.environ['CLAUDE_CONFIG_DIR'] = str(self.work_home())
        got = []

        def call(method, path, body=None):
            got.append((method, path, body))
            return {'id': 'd-0123456789ab', 'machine': 'tower', 'job': 'j'}
        self.sb.mcp_tool('run_on', {'machine': 'auto', 'task': 'do it'}, call=call, me='desk', sid=SID_W)
        self.assertEqual(got[-1][2]['account'], 'work')
        self.sb.mcp_tool('run_on', {'machine': 'auto', 'task': 'do it', 'account': 'default'}, call=call, me='desk', sid=SID_W)
        self.assertEqual(got[-1][2]['account'], 'default')
        self.sb.mcp_tool('continue_on', {'machine': 'tower'}, call=call, me='desk', sid=SID_W, cwd=str(self.home))
        self.assertEqual(got[-1][2]['account'], 'work')
        self.sb.mcp_tool('usage', {}, call=lambda m, p, b=None: got.append((m, p, b)) or {'status': {'summary': 'ok'}}, me='desk', sid=SID_W)
        self.assertEqual(got[-1][1], '/api/budget?account=work')
        os.environ.pop('CLAUDE_CONFIG_DIR')
        self.sb.mcp_tool('run_on', {'machine': 'auto', 'task': 'do it'}, call=call, me='desk', sid=SID_A)
        self.assertEqual(got[-1][2]['account'], 'default')
        r, err = self.sb.mcp_tool('run_on', {'machine': 'auto', 'task': 'x', 'account': '../x'}, call=call, me='desk', sid=SID_A)
        self.assertTrue(err)

    def test_the_list_carries_accounts_and_asks_for_their_usage(self):
        self.add_work()
        spawned = []
        self.sb.spawn_account_refresh = lambda now, account=None: spawned.append(account)
        r = self.sb.rpc({'verb': 'list', 'usage_by': {'work': 900, 'nope': 900}}, NOW, agents=[])
        self.assertIn('accounts', r['features'])
        self.assertEqual([a['id'] for a in r['accounts']], ['default', 'work'])
        self.assertEqual(spawned, ['work'])


# ---------------------------------------------------------------- server
MACH = [{'name': 'desk', 'label': 'Desk', 'target': 'me@x', 'os': 'mac'},
        {'name': 'tower', 'label': 'Tower', 'target': 'me@y', 'os': 'windows'}]
T0 = 1_800_000_000.0


class Machines:
    """desk has Default and Work; tower has Default only."""

    def __init__(self):
        self.calls = []
        self.week = {'desk': 30.0, 'tower': 32.0}
        self.work = 70.0

    def lim(self, pct):
        return {'five_hour': 5, 'five_hour_reset': T0 + 3600, 'seven_day': pct, 'seven_day_reset': T0 + 3 * 86400,
                'updated': T0 - 5, 'merged': True}

    def __call__(self, target, req, timeout):
        name = 'desk' if target == 'me@x' else 'tower'
        self.calls.append((name, req))
        if req['verb'] == 'list':
            out = {'ok': True, 'sessions': [], 'features': ['budget_stop', 'accounts', 'account_usage'], 'limits': self.lim(self.week[name])}
            if name == 'desk':
                out['accounts'] = [{'id': 'default', 'name': 'Default', 'default': True},
                                   {'id': 'work', 'name': 'Work', 'color': '#3a7bd5', 'limits': self.lim(self.work),
                                    'token': 'never-kept', 'signed_in': True}]
            return out
        if req['verb'] == 'budget_stop':
            return {'ok': True, 'stopped': [], 'failed': []}
        if req['verb'] == 'account_login':
            return {'ok': True, 'token': 'ab' * 16, 'account': req['account'], 'action': 'login'}
        return {'ok': True}


class ServerAccountsTest(unittest.TestCase):
    def test_refresh_reads_all_sign_ins_and_auto_tries_the_next_computer(self):
        calls = []
        def read(target, req, timeout):
            calls.append((req['as'], req.get('account') or req.get('provider') or 'default', req['max_age']))
            return dict(ok=True, account=dict(at=T0, usage_id='a'*32, limits=[]))
        f = fleet.Fleet(MACH, read, clock=lambda: T0)
        for name in ('desk', 'tower'):
            f.state[name].update(online=True, features=['accounts', 'account_usage', 'agy_refresh'],
                                 accounts=[dict(id='default', signed_in=True), dict(id='out', signed_in=False),
                                           dict(id='codex-default', agent='codex', signed_in=True)],
                                 antigravity=dict(state='ok', signed_in=True),
                                 sessions=[dict(agent='antigravity', last_ts=T0 if name == 'tower' else T0-100)])
        self.assertTrue(f.refresh_usage())
        self.assertCountEqual(calls, [(n, a, 0) for n in ('desk', 'tower')
                                      for a in ('codex-default', 'default', 'antigravity')])
        self.assertEqual(f._account_ask_others('tower')['antigravity'], 600)
        self.assertNotIn('antigravity', f._account_ask_others('desk') or {})
        f.state['tower']['antigravity']['usage']['error'] = 'unavailable'
        f.usage_open_until = 0
        self.assertEqual(f._account_ask_others('desk')['antigravity'], 1800)
        f.state['tower']['sessions'][0]['status'] = 'busy'
        self.assertEqual(f._account_ask_others('desk')['antigravity'], 600)


    def setUp(self):
        self.m, self.clock = Machines(), [T0]
        self.cfg, self.state = Path(mkdtemp()), Path(mkdtemp())
        self.f = fleet.Fleet(MACH, self.m, clock=lambda: self.clock[0])
        self.app = server.App(self.f, state_dir=self.state, web_dir=self.state, clock=lambda: self.clock[0], cfg_dir=self.cfg,
                              pusher=lambda *a: None)
        self.app._refresh_soon = lambda *a, **k: None
        self.f.poll()

    def test_pages_follow_ids_across_reorder_and_refuse_stale_edits(self):
        page = {'limit': ['1']}
        first = self.app.get('/api/machines', page)
        self.assertEqual(first['after'], 'desk')
        self.f.order.reverse()
        more = self.app.get('/api/machines', dict(page, after=[first['after']]))
        self.assertEqual([m['name'] for m in more['machines']], ['tower'])
        self.assertIsNone(more['after'])
        self.assertNotIn('after', self.app.get('/api/machines'))
        self.assertIn('accounts', self.app.get('/api/accounts'))
        pair = self.app.get('/api/accounts', dict(page, machine=['desk'], account=['work']))['rows'][0]
        self.assertEqual((pair['machine'], pair['account']), ('desk', 'work'))
        self.assertFalse(self.app.get('/api/accounts', dict(page, machine=['tower'], account=['work']))['rows'])
        before = self.f.machines['desk']['label']
        self.f.store('desk', {'online': False})
        self.f.store('desk', {'online': True})
        with self.assertRaises(server.HttpError) as err:
            self.app.machines_post(dict(op='rename', machine='desk', label='Changed',
                                        machine_version=first['machines'][0]['machine_version']))
        self.assertEqual(err.exception.code, 409)
        self.assertEqual(self.f.machines['desk']['label'], before)
        self.f.unlinked.add('desk')
        self.assertEqual(self.app.get('/api/machines', page)['machines'], more['machines'])
        for path in ('/api/machines', '/api/accounts'):
            with self.assertRaises(server.HttpError) as err:
                self.app.get(path, {'limit': ['101']})
            self.assertEqual(err.exception.code, 400)

    def test_reused_account_id_does_not_revive_a_selection(self):
        def selected():
            return self.app.get('/api/accounts', {'limit': ['1'], 'machine': ['desk'], 'account': ['work']})['rows'][0]
        old = selected()
        other = {'limit': ['1'], 'machine': ['desk'], 'account': ['default']}
        unchanged = self.app.get('/api/accounts', other)['rows'][0]
        rows = self.f.state['desk']['accounts']
        self.f.store('desk', {'accounts': [dict(a, limits={}) for a in reversed(rows)]})
        self.assertEqual(old, selected())
        self.f.store('desk', {'accounts': [a for a in rows if a['id'] != 'work']})
        self.f.store('desk', {'accounts': rows})
        self.assertEqual(self.app.get('/api/accounts', other)['rows'][0], unchanged)
        self.assertNotEqual(old['destination_version'], selected()['destination_version'])
        with self.assertRaises(server.HttpError) as err:
            self.app.post('/api/new', old)
        self.assertEqual(err.exception.code, 409)

    def test_reused_machine_name_cannot_revive_an_old_selection(self):
        def selected():
            return self.app.get('/api/accounts', {'limit': ['1'], 'machine': ['desk']})['rows'][0]
        old = selected()
        machine = self.f.machines['desk']
        state = self.f.state['desk']
        self.f.drop_machine('desk', save=False)
        self.f.add_machine(machine, save=False)
        self.f.state['desk'] = state
        self.assertNotEqual(old['destination_version'], selected()['destination_version'])
        with self.assertRaises(server.HttpError) as err:
            self.app.post('/api/new', old)
        self.assertEqual(err.exception.code, 409)

    def test_equal_labels_and_duplicate_ids_stay_in_their_own_scope(self):
        for name in ('desk', 'tower'):
            self.f.machines[name]['label'] = 'Studio'
            self.f.state[name]['accounts'] = [dict(id='research', name='Lab', agent='claude')]
        def choices(machine, client='phone'):
            return [(r['machine'], r['account']) for r in
                    self.app.destinations({'machine': [machine], 'q': ['Studio Lab']}, client)['rows']]
        self.assertEqual(choices('desk'), [('desk', 'research')])
        self.assertEqual(choices('tower'), [('tower', 'research')])
        self.f.state['tower']['accounts'] *= 2
        self.assertEqual(choices('tower'), [])
        self.assertEqual(choices('desk'), [('desk', 'research')])
        self.f.unlinked.add('desk')
        self.assertEqual(choices('desk'), [])
        self.f.state['tower']['accounts'] = self.f.state['tower']['accounts'][:1]
        self.assertEqual(choices('tower', 'desktop'), [('tower', 'research')])
        self.f.unlinked.remove('desk')
        self.f.state['desk']['accounts'][0]['id'] = 'replacement'
        self.assertEqual(choices('desk'), [('desk', 'replacement')])
        self.assertEqual(choices('tower', 'desktop'), [('tower', 'research')])

    def test_page_pressure_is_per_client_and_recovers_next_minute(self):
        for _ in range(120):
            self.app.destinations({}, 'one')
        with self.assertRaises(server.HttpError) as err:
            self.app.destinations({}, 'one')
        self.assertEqual(err.exception.code, 429)
        self.assertTrue(self.app.destinations({}, 'two')['rows'])
        self.clock[0] += 60
        self.assertTrue(self.app.destinations({}, 'one')['rows'])

    def test_find_one_destination_by_agent_name_and_computer(self):
        path = '/api/accounts/destinations'
        for m in ('desk', 'tower'):
            self.f.state[m]['accounts'] = [dict(id=i, name='Research', agent=a) for i, a in [('one', 'claude'), ('two', 'codex')]]
        query = {'q': ['CODEX research Desk']}
        rows = self.app.get(path, query)['rows']
        self.assertEqual([(r['machine'], r['account']) for r in rows], [('desk', 'two')])
        self.assertFalse(self.app.get(path, dict(query, account=['one']))['rows'])

    def test_codex_options_need_no_chat_snapshot(self):
        self.f.snapshot = lambda: self.fail('Codex options read the chat list')
        self.f.state['desk'].update(features=['codex'], os='linux')
        plan = self.app._new_codex('desk', {'folder': 'demo'}, 'desktop', go=lambda name, plan, when: plan)
        self.assertEqual(plan['req']['agent'], 'codex')

    def test_shallow_codex_snapshot_keeps_reported_models_efforts_and_windows_gate(self):
        self.f.snapshot = lambda: self.fail('Codex options read the chat list')
        opts = {'model': 'custom/provider', 'effort': 'careful'}
        row = dict(id='team', agent='codex', models=[dict(id=opts['model'], efforts=['careful'])])
        self.f.state['desk'].update(features=['codex'], accounts=[row])
        self.f.state['tower'].update(features=['codex'], accounts=[row])

        def plan(name):
            return self.app._new_codex(name, dict(account='team', codex=opts), 'desktop',
                                        go=lambda name, plan, when: plan)

        self.assertEqual(plan('desk')['req']['codex'], opts)
        with self.assertRaises(server.HttpError) as old:
            plan('tower')
        self.assertEqual(old.exception.code, 409)
        self.f.state['tower']['features'].append('codex_windows')
        self.assertEqual(plan('tower')['req']['codex'], opts)

    def test_menu_without_chat_reads_and_stale_destinations(self):
        path = '/api/accounts/destinations'
        orig_snap = self.f.snapshot
        self.f.snapshot = lambda: self.fail('menu read the chat list')
        self.f._record_week()
        self.assertEqual(self.f.usage('work')['week']['pct'], 70.0)
        self.assertEqual(len(self.app.get('/api/accounts')['machines']), 2)
        self.assertEqual(len(self.app.get('/api/machines')['machines']), 2)
        page = self.app.get(path, {'limit': ['1']})
        self.assertEqual(len(page['rows']), 1)
        rest = self.app.get(path, {'after': [page['after']]})
        self.assertEqual([(r['machine'], r['account']) for r in rest['rows']], [('desk', 'work'), ('tower', 'default')])
        self.assertFalse(self.app.get(path, {'machine': ['tower'], 'account': ['work']})['rows'])
        row = self.app.get(path, {'account': ['work'], 'q': ['Work']})['rows'][0]
        with self.assertRaises(server.HttpError) as mismatch:
            self.app.post('/api/new', dict(row, account='default'))
        self.assertEqual(mismatch.exception.code, 409)
        self.f.store('desk', {'online': False})
        self.f.store('desk', {'online': True})
        with self.assertRaises(server.HttpError) as caught:
            self.app.post('/api/new', row)
        self.assertEqual(caught.exception.code, 409)
        self.f.state['desk']['accounts'].append({'id': 'work'})
        self.assertFalse(self.app.get(path, {'account': ['work']})['rows'])
        self.f.unlinked.add('desk')
        self.assertFalse(self.app.get(path, {'machine': ['desk']})['rows'])
        for _ in range(120):
            self.app.get(path, peer='one')
        with self.assertRaises(server.HttpError) as caught:
            self.app.get(path, peer='one')
        self.assertEqual(caught.exception.code, 429)
        self.assertTrue(self.app.get(path, peer='two')['ok'])
        self.clock[0] += 60
        self.assertTrue(self.app.get(path, peer='one')['ok'])

        # Non-matching search skips _destination hashing under fleet.lock.
        with mock.patch.object(self.app, '_destination', side_effect=AssertionError('should not hash non-matching row')):
            self.assertEqual(self.app.get(path, {'q': ['nomatch-zzz']}, peer='three')['rows'], [])

        # An explicit null destination_version is ignored, and an offline destination allows scheduling for when online.
        self.f.snapshot = orig_snap
        self.f.unlinked.discard('desk')
        self.f.state['desk']['accounts'] = [a for a in self.f.state['desk']['accounts'] if a.get('name')]
        self.f.store('desk', {'online': False})
        off_row = self.app.get(path, {'machine': ['desk'], 'account': ['work']}, peer='four')['rows'][0]
        self.assertFalse(off_row['online'])
        sched = self.app.post('/api/new', dict(off_row, prompt='Hello', when={'kind': 'on'}))
        self.assertTrue(sched.get('ok'), sched)
        null_ver = self.app.post('/api/new', {'machine': 'desk', 'account': 'work', 'destination_version': None, 'prompt': 'Hi', 'when': {'kind': 'on'}})
        self.assertTrue(null_ver.get('ok'), null_ver)

    def test_each_account_has_its_own_limits_and_week(self):
        self.assertEqual(self.f.account_ids(), ['default', 'work'])
        self.assertEqual(self.f.limits()['seven_day'], 32.0)
        self.assertEqual(self.f.limits(account='work')['seven_day'], 70.0)
        self.assertEqual(self.f.accounts_of('tower'), ['default'])
        self.assertEqual(self.f.accounts_of('desk'), ['default', 'work'])
        w = json.loads((self.state / 'week_history.work.json').read_text())
        self.assertEqual((w['account'], w['samples'][-1][1]), ('work', 70.0))
        d = json.loads((self.state / 'week_history.json').read_text())
        self.assertEqual((d['account'], d['samples'][-1][1]), ('default', 32.0))
        self.assertEqual(self.app.get('/api/usage', {'account': ['work']})['week']['pct'], 70.0)
        self.assertEqual(self.app.get('/api/usage')['week']['pct'], 32.0)
        with self.assertRaises(server.HttpError):
            self.app.get('/api/usage', {'account': ['nope']})

    def test_what_a_machine_says_of_its_accounts_is_cleaned(self):
        rows = self.f.state['desk']['accounts']
        self.assertNotIn('token', json.dumps(rows))
        self.assertEqual(fleet.clean_accounts([{'id': '../x'}, {'id': 'ok', 'name': 'x' * 99, 'color': 'red'}, 'x']),
                         [{'id': 'ok', 'name': 'x' * 40, 'agent': 'claude', 'auth': 'plan', 'default': False}])

    def test_old_week_files_are_the_default_accounts(self):
        p = Path(mkdtemp()) / 'week_history.json'
        p.write_text(json.dumps({'reset': T0 + 3 * 86400, 'samples': [[T0 - 600, 12.0]]}))
        h = fleet.WeekHistory(p)
        self.assertEqual(h.last(), (T0 + 3 * 86400, 12.0))
        other = fleet.WeekHistory(p, account='work')  # never read as another account's
        self.assertIsNone(other.last())

    def test_the_poll_asks_only_the_machine_that_has_an_account(self):
        self.f.poll()
        desk = [r for n, r in self.m.calls if n == 'desk' and r['verb'] == 'list'][-1]
        tower = [r for n, r in self.m.calls if n == 'tower' and r['verb'] == 'list'][-1]
        self.assertEqual(set(desk.get('usage_by') or {}), {'work'})
        self.assertNotIn('usage_by', tower)
        self.assertIn('work', desk['budgets'])
        self.assertNotIn('budgets', tower)

    def test_an_accounts_hard_limit_stops_only_its_own_chats(self):
        self.app.post('/api/budget', {'op': 'set', 'account': 'work', 'hard': {'on': True, 'daily': 5}})
        self.assertTrue(json.loads((self.cfg / 'budget.work.json').read_text())['hard']['on'])
        self.assertFalse((self.cfg / 'budget.json').exists())
        self.m.calls.clear()
        self.app.feat.budget_for('work').stop_all()
        stops = [(n, r) for n, r in self.m.calls if r['verb'] == 'budget_stop']
        self.assertEqual(stops, [('desk', {'verb': 'budget_stop', 'account': 'work'})])

    def test_a_launch_names_an_account_the_machine_has(self):
        with self.assertRaises(server.HttpError):
            self.app.post('/api/new', {'machine': 'tower', 'folder': '', 'account': 'work', 'trust': True})
        with self.assertRaises(server.HttpError):
            self.app.post('/api/new', {'machine': 'desk', 'folder': '', 'account': 'nope', 'trust': True})

    def test_sign_in_comes_back_as_a_terminal(self):
        self.app.terms.key = lambda: b'k' * 32
        r = self.app.post('/api/accounts', {'op': 'login', 'machine': 'desk', 'account': 'work'})
        self.assertTrue(r['ws'].startswith('ws://'))
        self.assertEqual((r['bg'], r['account']), ('ab' * 16, 'work'))
        sent = [q for n, q in self.m.calls if q['verb'] == 'account_login'][-1]
        self.assertEqual(sent['account'], 'work')
        with self.assertRaises(server.HttpError):
            self.app.post('/api/accounts', {'op': 'steal', 'machine': 'desk'})
        g = self.app.get('/api/accounts')
        self.assertEqual({a['id']: a['machines'] for a in g['accounts']}, {'default': ['desk', 'tower'], 'work': ['desk']})
        self.assertEqual(r['machine'], 'desk')
        self.assertFalse([a for a in g['accounts'] if 'attention' in a])

    def test_the_computer_that_needs_a_sign_in_is_named_in_either_order(self):
        rows = lambda ok: [{'id': 'work', 'name': 'Work', 'signed_in': ok, 'auth': 'plan'},
                           {'id': 'key', 'name': 'Key', 'auth': 'api_key', 'has_key': ok}]
        for good, bad in (('desk', 'tower'), ('tower', 'desk')):
            for name in (good, bad):
                self.f.store(name, {'accounts': fleet.clean_accounts(rows(name == good))})
            g = {a['id']: a for a in self.app.get('/api/accounts')['accounts']}
            where = {'machine': bad, 'label': self.app._label(bad), 'online': True}
            self.assertEqual(g['work']['attention'], [dict(where, need='sign_in')])
            self.assertEqual(g['key']['attention'], [dict(where, need='key')])
            self.assertEqual(g['work']['machines'], ['desk', 'tower'])

    def test_each_kind_of_problem_has_its_own_need(self):
        key = {'auth': 'api_key', 'method': 'api_key'}
        rows = {'fine': dict(key, has_key=True, signed_in=True), 'unknown': dict(key, has_key=True),
                'no-key': dict(key, has_key=False, signed_in=False), 'refused': dict(key, has_key=True, signed_in=False),
                'out': {'signed_in': False}, 'none': {'method': 'none'},
                'no-codex': {'agent': 'codex', 'installed': False, 'signed_in': False},
                'no-codex-key': dict(key, agent='codex', installed=False, has_key=False, signed_in=False)}
        self.f.store('desk', {'accounts': fleet.clean_accounts([dict(r, id=i, name=i) for i, r in rows.items()])})
        needs = {a['id']: a['attention'][0]['need'] for a in self.app.get('/api/accounts')['accounts'] if 'attention' in a}
        self.assertEqual(needs, {'no-key': 'key', 'refused': 'replace_key', 'out': 'sign_in', 'none': 'sign_in',
                                 'no-codex': 'install', 'no-codex-key': 'install'})


if __name__ == '__main__':
    unittest.main()
