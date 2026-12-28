"""End-to-end tests for carrying uncommitted work in Continue on another computer (#179)."""
import hashlib
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'agent'))
sys.path.insert(0, str(ROOT / 'server'))
import sb  # noqa: E402
import server as srv  # noqa: E402
import workspace as ws_mod  # noqa: E402


def _git(cwd, *args):
    e = {k: v for k, v in os.environ.items() if not k.upper().startswith('GIT_')}
    e.update(
        GIT_AUTHOR_NAME='Test', GIT_AUTHOR_EMAIL='test@example.com',
        GIT_COMMITTER_NAME='Test', GIT_COMMITTER_EMAIL='test@example.com',
        GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull,
    )
    r = subprocess.run(['git', *args], cwd=str(cwd), env=e, capture_output=True, text=True)
    if r.returncode != 0:
        if args[0] in ('push', 'clone'):
            from tests.helpers import check_shell_denial
            check_shell_denial(r, 'the Git shell')
        raise RuntimeError(f'git {args} failed ({r.returncode}): {r.stderr}')
    return r.stdout


def _tree_digest(root):
    root = Path(root)
    out = {}
    for cur, dirs, files in os.walk(root):
        dirs.sort()
        files.sort()
        for name in dirs + files:
            p = Path(cur) / name
            rel = p.relative_to(root).as_posix()
            st = os.lstat(p)
            if stat.S_ISLNK(st.st_mode):
                out[rel] = ('L', os.readlink(p))
            elif stat.S_ISREG(st.st_mode):
                out[rel] = ('F', st.st_mode & 0o777, hashlib.sha256(p.read_bytes()).hexdigest())
            elif stat.S_ISDIR(st.st_mode):
                out[rel] = ('D',)
    return out


class _FakeFleet:
    def __init__(self, states):
        self.state = states
        self.machines = {k: {'label': k.title()} for k in states}

    def poll_one(self, name):
        return self.state.get(name)

    def accounts_of(self, name):
        return ['default']


class _FakeLibrary:
    def ready(self, dst, p, req, jid):
        return req


class _FakeApp:
    """Minimal harness wiring real Workspace + real Server._continue_steps against two real helper roots."""

    def __init__(self, states, dispatch_rpc):
        self.fleet = _FakeFleet(states)
        self.dispatch_rpc = dispatch_rpc
        self.jobs = {}
        self.started_reqs = []
        self.workspace = ws_mod.Workspace(self, Path(tempfile.gettempdir()), srv.HttpError)
        self.feat = types.SimpleNamespace(workspace=self.workspace, library=_FakeLibrary())

    def _machine(self, name):
        if not isinstance(name, str) or name not in self.fleet.machines:
            raise srv.HttpError(400, 'unknown machine')
        return name

    def _label(self, name):
        return self.fleet.machines[name]['label']

    def _has_accounts(self, dst):
        return False

    def _carried_flags(self, dst, flags):
        return []

    def _set(self, jid, **kw):
        self.jobs.setdefault(jid, {}).update(kw)

    def _call(self, machine, req, timeout=30):
        res = self.dispatch_rpc(machine, req)
        if not res.get('ok'):
            raise srv.HttpError(400, res.get('error') or 'rpc failed')
        return res

    def _reach(self, jid, machine, req):
        return self._call(machine, req)

    def _watch(self, jid, machine, hj, step=None):
        return {'state': 'done'}


class ContinueWithWorkTests(unittest.TestCase):
    SID = '11111111-2222-3333-4444-555555555555'

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-cont-test-')).resolve()
        self._old_sb_home = sb.SB_HOME
        self._old_env = {k: os.environ.get(k) for k in ('HOME', 'SWITCHBOARD_HUB_URL', 'SWITCHBOARD_NODE_CONTROL')}
        self.addCleanup(self._restore_environment)
        os.environ['SWITCHBOARD_HUB_URL'] = 'http://127.0.0.1:1'
        os.environ['SWITCHBOARD_NODE_CONTROL'] = '127.0.0.1:1'

        # Two separate simulated machines: Laptop (src) and Studio (dst)
        self.machines = {}
        for m in ('laptop', 'studio'):
            h = self.tmp / m / 'home'
            c = h / 'Claude'
            s = h / '.switchboard'
            c.mkdir(parents=True)
            s.mkdir(parents=True)
            self.machines[m] = {'home': h, 'claude': c, 'sb_home': s}

        origin = self.tmp / 'origin.git'
        origin.mkdir()
        _git(origin, 'init', '--bare', '-b', 'main')

        self.src = self.machines['laptop']['claude'] / 'demo'
        self.src.mkdir()
        _git(self.src, 'init', '-b', 'main')
        _git(self.src, 'remote', 'add', 'origin', str(origin))
        (self.src / 'app.py').write_text('print("v0")\n', encoding='utf-8')
        (self.src / '.gitignore').write_text('*.cache\n.env\n', encoding='utf-8')
        _git(self.src, 'add', '.')
        _git(self.src, 'commit', '-m', 'init')
        _git(self.src, 'push', '-u', 'origin', 'main')

        self.dst = self.machines['studio']['claude'] / 'demo'
        _git(self.machines['studio']['claude'], 'clone', str(origin), str(self.dst))

        # Unrelated repo on Studio for mismatch preview test
        self.other = self.machines['studio']['claude'] / 'other'
        self.other.mkdir()
        _git(self.other, 'init', '-b', 'main')
        (self.other / 'x.txt').write_text('other\n', encoding='utf-8')
        _git(self.other, 'add', '.')
        _git(self.other, 'commit', '-m', 'other')

    def _restore_environment(self):
        sb.SB_HOME = self._old_sb_home
        for k, v in self._old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _run_on_machine(self, machine, req, fail_start=False):
        verb = req.get('verb')
        if verb == 'handoff':
            return {'ok': True, 'job': 'h-1'}
        if verb == 'handoff_text':
            return {'ok': True, 'text': 'Continue working on demo.', 'carry': {}}
        if verb == 'start':
            if fail_start:
                return {'ok': False, 'error': 'simulated start failure'}
            self.last_start = dict(req)
            return {'ok': True, 'job': 'j-start-1'}
        info = self.machines[machine]
        sb.SB_HOME = info['sb_home']
        with (
            mock.patch.object(sb, 'machine_root', return_value=info['claude']),
            mock.patch.object(sb, 'user_home', return_value=info['home']),
            mock.patch.object(sb, 'look_root', return_value=info['claude']),
            mock.patch.object(sb, 'codex_find', return_value=None),
            mock.patch.object(sb, 'find_session', return_value=(None, {'cwd': str(self.src)})),
        ):
            return sb.rpc(req, 0)

    def _make_app(self, studio_ok=True, fail_start=False):
        states = {
            'laptop': {'ok': True, 'updated': 1, 'platform': 'darwin', 'features': ['workspace_snap', 'flags']},
            'studio': {'ok': studio_ok, 'updated': 1, 'platform': 'darwin', 'features': ['workspace_snap', 'flags']},
        }
        return _FakeApp(states, lambda m, req: self._run_on_machine(m, req, fail_start=fail_start))

    def test_move_checks_an_older_helpers_actual_ignored_list_before_apply(self):
        app = self._make_app()
        calls = []

        def dispatch(machine, req):
            calls.append(req['verb'])
            if req['verb'] == 'ws_have':
                return {'ok': True}
            if req['verb'] == 'ws_snapshot':
                return {'ok': True, 'snap_id': 's-000000000001', 'bundle_b64': 'bundle',
                        'included_ignored': ['extra.cache']}
            self.fail('unreviewed snapshot reached destination')

        app.dispatch_rpc = dispatch
        with self.assertRaisesRegex(srv.HttpError, 'Review the copy'):
            app.workspace.transfer('job', 'laptop', 'studio', {'sid': self.SID}, 'demo', ['approved.cache'])
        self.assertEqual(calls, ['ws_have', 'ws_snapshot'])

    def test_preview_lists_secrets_ignored_and_detects_wrong_repo_or_offline(self):
        (self.src / 'app.py').write_text('print("v1")\n', encoding='utf-8')
        (self.src / 'new.py').write_text('x = 1\n', encoding='utf-8')
        (self.src / '.env').write_text('SECRET_TOKEN=abc1234567\n', encoding='utf-8')
        (self.src / 'local.cache').write_text('cached\n', encoding='utf-8')

        app = self._make_app()
        prev = app.workspace.preview_continue({'machine': 'laptop', 'to': 'studio', 'sid': self.SID, 'folder': 'demo'})
        self.assertTrue(prev['ok'] and prev['can_carry'], prev)
        self.assertIn('.env', prev['excluded_secrets'])
        self.assertIn('local.cache', prev['ignored_files'])
        self.assertEqual(prev['counts']['unstaged'], 1)
        self.assertEqual(prev['counts']['untracked'], 1)

        # Wrong repo on destination
        bad = app.workspace.preview_continue({'machine': 'laptop', 'to': 'studio', 'sid': self.SID, 'folder': 'other'})
        self.assertTrue(bad['ok'])
        self.assertFalse(bad['can_carry'])
        self.assertIn('different git repository', bad['reason'].lower())

        # Offline destination
        off_app = self._make_app(studio_ok=False)
        off = off_app.workspace.preview_continue({'machine': 'laptop', 'to': 'studio', 'sid': self.SID, 'folder': 'demo'})
        self.assertFalse(off['can_carry'])
        self.assertIn('offline', off['reason'].lower())

    def test_continue_carries_work_into_isolated_worktree_and_leaves_both_checkouts_intact(self):
        # Unpushed commit + staged + unstaged + untracked + secret + opted-in ignored on Laptop
        (self.src / 'committed.py').write_text('c = 1\n', encoding='utf-8')
        _git(self.src, 'add', 'committed.py')
        _git(self.src, 'commit', '-m', 'local commit')
        (self.src / 'app.py').write_text('print("staged")\n', encoding='utf-8')
        _git(self.src, 'add', 'app.py')
        (self.src / 'extra.py').write_text('untracked = True\n', encoding='utf-8')
        (self.src / '.env').write_text('API_KEY=do-not-send\n', encoding='utf-8')
        (self.src / 'local.cache').write_text('bring me\n', encoding='utf-8')

        # Studio already has dirty edits in its main checkout
        (self.dst / 'app.py').write_text('print("studio dirty")\n', encoding='utf-8')

        src_before = _tree_digest(self.src)
        self.last_start = None
        app = self._make_app()
        plan = {
            'src': 'laptop', 'dst': 'studio', 'sid': self.SID, 'folder': 'demo',
            'account': 'default', 'carry_work': True, 'allow_ignored': ['local.cache'],
        }
        dst, job = srv.App._continue_steps(app, 'j-1', plan)
        self.assertEqual(dst, 'studio')
        self.assertEqual(job, 'j-start-1')

        # Source repo untouched
        self.assertEqual(_tree_digest(self.src), src_before)
        # Studio's main checkout untouched
        self.assertEqual((self.dst / 'app.py').read_text(encoding='utf-8'), 'print("studio dirty")\n')

        # Started chat runs inside the new isolated worktree
        work = app.jobs['j-1']['work']
        self.assertTrue(self.last_start['folder'].startswith('snap:s-'))
        self.assertEqual(self.last_start['folder'], work['folder'])
        self.assertIn('.env', work['excluded_secrets'])
        self.assertIn('local.cache', work['included_ignored'])
        self.assertIn('.env', self.last_start['handoff_text'])

        wt = Path(work['path'])
        self.assertEqual((wt / 'committed.py').read_text(encoding='utf-8'), 'c = 1\n')
        self.assertEqual((wt / 'app.py').read_text(encoding='utf-8'), 'print("staged")\n')
        self.assertEqual((wt / 'extra.py').read_text(encoding='utf-8'), 'untracked = True\n')
        self.assertEqual((wt / 'local.cache').read_text(encoding='utf-8'), 'bring me\n')
        self.assertFalse((wt / '.env').exists())

    def test_failed_start_rolls_back_destination_worktree_and_keeps_source_intact(self):
        (self.src / 'app.py').write_text('print("unsaved")\n', encoding='utf-8')
        src_before = _tree_digest(self.src)

        app = self._make_app(fail_start=True)
        plan = {'src': 'laptop', 'dst': 'studio', 'sid': self.SID, 'folder': 'demo', 'account': 'default', 'carry_work': True}
        with self.assertRaises(srv.HttpError):
            srv.App._continue_steps(app, 'j-2', plan)

        # Source repo untouched
        self.assertEqual(_tree_digest(self.src), src_before)
        # Destination snapshot worktree & ref rolled back cleanly
        work = app.jobs['j-2']['work']
        self.assertFalse(Path(work['path']).exists())
        self.assertEqual(_git(self.dst, 'for-each-ref', 'refs/switchboard/snap/').strip(), '')

    def test_whole_chat_move_also_carries_uncommitted_work_and_rolls_back(self):
        import threading
        (self.src / 'app.py').write_text('print("whole-mode-edit")\n', encoding='utf-8')
        src_before = _tree_digest(self.src)
        imports = []

        def rpc_whole(machine, req):
            v = req.get('verb')
            if v == 'export_chat':
                if req.get('cleanup'):
                    return {'ok': True}
                return {
                    'ok': True, 'agent': 'claude', 'done': True, 'offset': 0,
                    'data': '', 'sha256': '', 'carry': {}, 'uncommitted': 1, 'src_sid': self.SID,
                }
            if v == 'import_chat':
                imports.append(dict(req))
                return {'ok': True, 'job': 'j-imp-1'}
            return self._run_on_machine(machine, req)

        states = {
            'laptop': {'ok': True, 'updated': 1, 'platform': 'darwin', 'features': ['workspace_snap', 'move_whole', 'start_id']},
            'studio': {'ok': True, 'updated': 1, 'platform': 'darwin', 'features': ['workspace_snap', 'move_whole', 'start_id']},
        }
        app = _FakeApp(states, rpc_whole)
        app.jobs_lock = threading.Lock()
        app.jobs['j-w1'] = {'plan': {}}
        app._jobs_save = lambda: None
        app.busy = lambda m, s: {'live': False}
        app._chat_account = lambda m, s: 'default'
        app._save_move_details = lambda jid, p: None
        app._attach_move_opts = lambda dst, da, sa, p, req, carry, jid, work=None: srv.App._attach_move_opts(app, dst, da, sa, p, req, carry, jid, work=work)

        plan = {
            'src': 'laptop', 'dst': 'studio', 'sid': self.SID, 'folder': 'demo',
            'account': 'default', 'mode': 'whole', 'src_agent': 'claude', 'dst_agent': 'claude',
            'carry_work': True,
        }
        dst, job = srv.App._continue_steps(app, 'j-w1', plan)
        self.assertEqual(dst, 'studio')
        self.assertEqual(job, 'j-imp-1')
        self.assertEqual(_tree_digest(self.src), src_before)
        self.assertEqual(len(imports), 1)
        self.assertTrue(imports[0]['folder'].startswith('snap:s-'))
        self.assertTrue(imports[0]['trust'])
        wt = Path(app.jobs['j-w1']['work']['path'])
        self.assertEqual((wt / 'app.py').read_text(encoding='utf-8'), 'print("whole-mode-edit")\n')


if __name__ == '__main__':
    unittest.main()
