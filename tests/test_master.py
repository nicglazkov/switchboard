"""End-to-end tests for Master Agent server & helper (#186, #187, #188, #189)."""
import json, os, shutil, subprocess, sys, tempfile, threading, time, unittest
from pathlib import Path
from unittest import mock


_PRIVATE = ('agent/sb.py', 'server/server.py', 'server/fleet.py', 'server/master.py', 'server/master_checks.py')
if not all((Path(__file__).resolve().parents[1] / path).is_file() for path in _PRIVATE):
    raise unittest.SkipTest('Private files are missing from this export.')

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
sys.path.insert(0, str(ROOT / 'agent'))

import master_checks as checks
import fleet, server  # noqa: E402
import sb as sb_mod  # noqa: E402
from tests.helpers import job_app  # noqa: E402
from tests.test_server import sess  # noqa: E402


def _git(cwd, *args):
    env = dict(os.environ, GIT_AUTHOR_NAME='Test', GIT_AUTHOR_EMAIL='test@example.com',
               GIT_COMMITTER_NAME='Test', GIT_COMMITTER_EMAIL='test@example.com',
               GIT_TERMINAL_PROMPT='0')
    r = subprocess.run(['git', *args], cwd=str(cwd), capture_output=True, encoding='utf-8', env=env, check=True)
    return r.stdout.strip()


def _init_repo(path):
    path = Path(path)
    path.mkdir(parents=True, exist_ok=True)
    _git(path, 'init', '-b', 'stage')
    _git(path, 'config', 'user.name', 'Test')
    _git(path, 'config', 'user.email', 'test@example.com')
    return path


class WorktreeGitTest(unittest.TestCase):
    """#188: isolated worker worktrees, ordered merges with checks, conflicts, remote bundles, safe cleanup."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-master-git-')).resolve()
        self.sb_home = self.tmp / 'sb_home'
        self.root = self.tmp / 'claude_root'
        self.sb_home.mkdir()
        self.root.mkdir()
        self.patches = [
            mock.patch.object(sb_mod, 'SB_HOME', self.sb_home),
            mock.patch.object(sb_mod, 'machine_root', lambda wait=True: self.root),
            mock.patch.object(sb_mod, 'roam_on', lambda: False),
        ]
        for p in self.patches:
            p.start()

    def tearDown(self):
        for p in self.patches:
            p.stop()
        shutil.rmtree(self.tmp, ignore_errors=True)

    def merge(self, req):
        repo = self.root / req['folder']
        args = dict(req, repo=str(repo), head=_git(repo, 'rev-parse', req['branch']),
                    base_head=_git(repo, 'rev-parse', req['base_branch']))
        return sb_mod.rpc_master('wt_merge', args)

    def test_check_has_a_deadline_and_never_returns_output(self):
        req = dict(argv=['verify'], repo='repo', head='a'*40, branch='sb/job/one', worktree='wt:job/one')
        with mock.patch.object(sb_mod, '_wt_resolve', return_value=self.tmp), mock.patch.object(
                sb_mod, 'wt_status', return_value=dict(req, dirty=False)), mock.patch.object(sb_mod, '_run_capped') as run:
            run.return_value = (0, b'private output', 'private error', False)
            result = sb_mod.wt_check(req)
            self.assertTrue(result['passed'])
            self.assertNotIn('private', str(result))
            self.assertEqual(run.call_args.args[1], self.tmp)
            self.assertLessEqual(run.call_args.args[3], time.monotonic() + 60)
            run.side_effect = sb_mod._Slow()
            with self.assertRaises(sb_mod.RpcError):
                sb_mod.wt_check(req)

    def test_auto_worker_respects_the_folder_account(self):
        req = dict(folder='app', job_id='job', worker_id='one', branch='sb/job/one',
                   agent='claude', account='default', auto_exclude=['work'])
        with mock.patch.object(sb_mod, '_wt_repo', return_value=self.tmp), mock.patch.object(
                sb_mod, 'account_for_folder', return_value='work'), mock.patch.object(
                sb_mod, 'resolve_account', side_effect=sb_mod.RpcError('Resolved')) as choose:
            with self.assertRaisesRegex(sb_mod.RpcError, 'folder account'):
                sb_mod.wt_create(req)
            choose.assert_not_called()
            with self.assertRaisesRegex(sb_mod.RpcError, 'Resolved'):
                sb_mod.wt_create(dict(req, auto_exclude=[]))
            choose.assert_called_once_with('work', str(self.tmp), 'claude')

    def test_combined_draft_pins_both_branches_and_never_merges(self):
        req = dict(github='work/project', branch='integration', combined=True, head='a'*40, base_head='b'*40)
        info = dict(name=req['github'], id='project', base='main')
        with mock.patch.object(sb_mod, '_gh_repo', return_value=info), mock.patch.object(
                sb_mod, 'wt_base', return_value=dict(head=req['head'])), mock.patch.object(
                sb_mod, '_gh_on', side_effect=lambda repo,b,until: req['head' if b == 'integration' else 'base_head']), mock.patch.object(
                sb_mod, '_gh_account', return_value='work'), mock.patch.object(sb_mod, '_gh') as gh:
            preview = sb_mod.wt_pr(dict(req, preview=True))
            for changed in (dict(account='other'), dict(repo_id='other'), dict(base_branch='other')):
                with self.assertRaises(sb_mod.RpcError):
                    sb_mod.wt_pr({**req, **preview, **changed})
            with self.assertRaises(sb_mod.RpcError):
                sb_mod.wt_pr(dict(req, **preview, base_head='c'*40))
            gh.assert_not_called()
            gh.return_value = dict(number=11, head=dict(sha=req['head']), base=dict(sha=req['base_head']))
            sb_mod.wt_pr(dict(req, **preview))
            self.assertEqual(gh.call_count, 1)
            self.assertEqual(gh.call_args.args[0][2], 'repos/work/project/pulls')
            self.assertTrue(gh.call_args.args[2]['draft'])
            self.assertEqual(gh.call_args.args[2]['base'], 'main')

    def test_issue_pr_links_only_the_selected_issue(self):
        req = dict(github='work/project', repo_id='project', branch='sb/job/one', base_branch='integration',
                   head='a'*40, base_head='b'*40, number=7, account='work')
        with mock.patch.object(sb_mod, '_issue_repo', return_value={'name':'work/project'}), mock.patch.object(
                sb_mod, '_gh_on', side_effect=lambda repo,b,until: req['head' if b == req['branch'] else 'base_head']), mock.patch.object(
                sb_mod, '_gh_account', return_value='work'), mock.patch.object(sb_mod, '_gh') as gh:
            gh.return_value = dict(number=11, head=dict(sha=req['head']), base=dict(sha=req['base_head']))
            with self.assertRaises(sb_mod.RpcError):
                sb_mod.wt_pr(dict(req, base_branch='main'))
            sb_mod.wt_pr(req)
            self.assertEqual(gh.call_count, 1)
            self.assertEqual(gh.call_args.args[2]['body'], 'Refs #7')
            sb_mod.wt_pr(dict(req, comment=True))
            self.assertEqual(gh.call_count, 3)
            self.assertIn('repos/work/project/issues/7/comments', gh.call_args.args[0])

    def test_worker_status_reads_one_git_snapshot(self):
        repo = _init_repo(self.root / 'app')
        file = repo / 'part'
        file.write_text('first', encoding='utf-8')
        _git(repo, 'add', '.')
        _git(repo, 'commit', '-m', 'first')
        file.write_text('second', encoding='utf-8')
        _git(repo, 'add', '.')
        file.write_text('third', encoding='utf-8')
        (repo / 'new').write_text('new', encoding='utf-8')
        with mock.patch.object(sb_mod, '_Git', wraps=sb_mod._Git) as snapshots:
            status = sb_mod._wt_status_info(repo)
        self.assertEqual(snapshots.call_count, 1)
        self.assertEqual(status['branch'], 'stage')
        self.assertEqual(status['head'], _git(repo, 'rev-parse', 'HEAD'))
        self.assertEqual((status['staged'], status['modified'], status['untracked']), (1, 1, 1))

    def test_master_git_never_runs_project_programs(self):
        repo = _init_repo(self.root / 'app')
        (repo / '.gitattributes').write_text('*.txt filter=mark\n')
        (repo / 'file.txt').write_text('one\n')
        _git(repo, 'add', '.')
        _git(repo, 'commit', '-m', 'init')
        marker = self.tmp / 'ran'
        hooks = self.tmp / 'hooks'
        hooks.mkdir()
        for name in ('post-checkout', 'reference-transaction', 'monitor'):
            script = hooks / name
            script.write_text('#!/bin/sh\ntouch "$(dirname "$0")/../ran"\n')
            script.chmod(0o755)
        _git(repo, 'config', 'core.hooksPath', str(hooks))
        _git(repo, 'config', 'core.fsmonitor', str(hooks / 'monitor'))
        req = dict(folder='app', job_id='job', worker_id='one', branch='sb/job/one', base_branch='stage')
        _git(repo, 'config', 'filter.mark.smudge', f'touch "{marker}"; cat')
        _git(repo, 'config', 'filter.mark.clean', f'touch "{marker}"; cat')
        with self.assertRaisesRegex(sb_mod.RpcError, 'Git LFS'):
            sb_mod.wt_create(req)
        self.assertFalse(marker.exists())
        _git(repo, 'config', '--remove-section', 'filter.mark')
        _git(repo, 'config', 'core.alternateRefsCommand', str(hooks / 'monitor'))
        with self.assertRaisesRegex(sb_mod.RpcError, 'Git settings'):
            sb_mod.wt_create(req)
        _git(repo, 'config', '--unset', 'core.alternateRefsCommand')
        worker = sb_mod.wt_create(req)
        self.assertEqual((Path(worker['path']) / 'file.txt').read_text(), 'one\n')
        self.assertFalse(sb_mod.wt_status(worker)['dirty'])
        self.assertTrue(sb_mod.wt_remove(worker)['removed'])
        self.assertFalse(marker.exists())

    def test_conflict_preview_omits_private_or_binary_files(self):
        with mock.patch.object(sb_mod, '_git_run', return_value=(0, 'binary\0bytes', '')) as git:
            preview = sb_mod._wt_conflict_copies(self.root, ['.env', 'image.png'], 'a'*40, 'b'*40)
        self.assertNotIn('binary', preview)
        self.assertEqual(git.call_count, 2)
        self.assertTrue(all(call.args[1][-1].endswith(':image.png') for call in git.call_args_list))

    def test_ten_workers_change_nearby_code_merge_in_order_and_handle_conflict(self):
        repo = _init_repo(self.root / 'app')
        # 10 nearby sections separated by clean lines so 10 workers touch nearby code in the same file
        blocks = [f'# --- section {i} ---\ndef fn_{i}():\n    return {i}\n\n\n' for i in range(10)]
        (repo / 'module.py').write_text(''.join(blocks), encoding='utf-8')
        (repo / 'check_mod.py').write_text(
            'import module\n'
            'for i in range(10):\n'
            '    v = getattr(module, f"fn_{i}")()\n'
            '    assert v in (i, i + 100), (i, v)\n',
            encoding='utf-8',
        )
        _git(repo, 'add', '.')
        _git(repo, 'commit', '-m', 'init')

        # Create 10 isolated worktrees from stage and verify all 10 folders are distinct
        wts = []
        for i in range(10):
            r = sb_mod.rpc_master('wt_create', {
                'folder': 'app', 'job_id': 'm-000000000001', 'worker_id': f'w-{i:012x}',
                'branch': f'sb/m-000000000001/w-{i:012x}', 'base_branch': 'stage',
            })
            self.assertTrue(r['ok'])
            wts.append(r)
        self.assertEqual(len({w['path'] for w in wts}), 10, 'two workers must never share a folder')

        # All 10 workers edit their own nearby function in module.py and commit
        for i, w in enumerate(wts):
            p = Path(w['path']) / 'module.py'
            txt = p.read_text(encoding='utf-8').replace(
                f'def fn_{i}():\n    return {i}\n',
                f'def fn_{i}():\n    return {i + 100}\n',
            )
            p.write_text(txt, encoding='utf-8')
            _git(w['path'], 'add', 'module.py')
            _git(w['path'], 'commit', '-m', f'update fn_{i}')

        # Also create an 11th worker from BEFORE merges that edits fn_0 to a conflicting value
        w_conf = sb_mod.rpc_master('wt_create', {
            'folder': 'app', 'job_id': 'm-000000000001', 'worker_id': 'w-000000000099',
            'branch': 'sb/m-000000000001/w-conflict', 'base_branch': 'stage',
        })
        p_c = Path(w_conf['path']) / 'module.py'
        p_c.write_text(p_c.read_text(encoding='utf-8').replace(
            'def fn_0():\n    return 0\n', 'def fn_0():\n    return 999\n'), encoding='utf-8')
        _git(w_conf['path'], 'add', 'module.py')
        _git(w_conf['path'], 'commit', '-m', 'conflicting fn_0')

        _git(repo, 'switch', '--detach')
        # Merge all 10 branches in order on a separate branch.
        for i, w in enumerate(wts):
            m = self.merge({
                'folder': 'app', 'job_id': 'm-000000000001', 'branch': w['branch'],
                'base_branch': 'stage',
            })
            self.assertTrue(m['merged'], (i, m))
            # After merge, clean worktree can be safely removed
            rm = sb_mod.rpc_master('wt_remove', {'worktree': w['worktree'], 'base_branch': 'stage'})
            self.assertTrue(rm['removed'], rm)
            self.assertTrue(rm['branch_deleted'], rm)
            self.assertFalse(Path(w['path']).exists())

        final_txt = _git(repo, 'show', 'stage:module.py')
        for i in range(10):
            self.assertIn(f'return {i + 100}', final_txt)

        # Merging the conflicting 11th worker must fail cleanly with conflict=True and leave stage intact
        head_before = _git(repo, 'rev-parse', 'stage')
        m_conf = self.merge({
            'folder': 'app', 'job_id': 'm-000000000001', 'branch': w_conf['branch'],
            'base_branch': 'stage',
        })
        self.assertFalse(m_conf['merged'])
        self.assertTrue(m_conf.get('conflict'))
        self.assertIn('module.py', m_conf.get('files') or [])
        self.assertEqual(_git(repo, 'rev-parse', 'stage'), head_before)

        preview = self.merge(dict(folder='app', job_id='m-000000000001', branch=w_conf['branch'],
                                  base_branch='stage', verify_only=True, inspect_conflict=True))
        self.assertIn('return 100', preview['copies'])
        self.assertIn('return 999', preview['copies'])
        self.assertNotIn('copies', m_conf)
        self.assertEqual(_git(repo, 'rev-parse', 'stage'), head_before)

        # Worker whose change breaks check_cmd is rejected and stage stays untouched
        w_bad = sb_mod.rpc_master('wt_create', {
            'folder': 'app', 'job_id': 'm-000000000001', 'worker_id': 'w-000000000098',
            'branch': 'sb/m-000000000001/w-badcheck', 'base_branch': 'stage',
        })
        p_b = Path(w_bad['path']) / 'module.py'
        p_b.write_text(p_b.read_text(encoding='utf-8').replace('return 100', 'return -5'), encoding='utf-8')
        _git(w_bad['path'], 'add', 'module.py')
        _git(w_bad['path'], 'commit', '-m', 'break check')
        with self.assertRaisesRegex(sb_mod.RpcError, 'Automatic checks'):
            self.merge({'folder': 'app', 'job_id': 'm-000000000001', 'branch': w_bad['branch'],
                        'base_branch': 'stage', 'check_cmd': 'never run'})
        self.assertEqual(_git(repo, 'rev-parse', 'stage'), head_before)

    def test_status_info_accepts_windows_crlf(self):
        fake = (
            f"# branch.oid {'a' * 40}\r\n"
            "# branch.head sb/m-000000000001/w-1\r\n"
            "? untracked.txt\r\n"
        )
        with mock.patch.object(sb_mod, '_git_run', return_value=(0, fake, '')):
            st = sb_mod._wt_status_info(Path('/tmp/wt'))
        self.assertEqual(st['head'], 'a' * 40)
        self.assertEqual(st['branch'], 'sb/m-000000000001/w-1')
        self.assertTrue(st['dirty'])
        self.assertEqual(st['untracked'], 1)

    def test_cleanup_does_not_report_a_replaced_folder_as_removed(self):
        path = sb_mod._wt_dir('m-000000000002', 'w-000000000001')
        path.parent.mkdir(parents=True, exist_ok=True)
        req = {'worktree': 'wt:m-000000000002/w-000000000001', 'base_branch': 'stage'}
        self.assertTrue(sb_mod.wt_remove(req)['already_gone'])
        path.write_text('keep')
        with self.assertRaises(sb_mod.RpcError):
            sb_mod.wt_remove(req)
        self.assertEqual(path.read_text(), 'keep')

    def test_unsaved_worktree_is_never_removed(self):
        repo = _init_repo(self.root / 'proj')
        (repo / 'a.txt').write_text('one\n', encoding='utf-8')
        _git(repo, 'add', '.')
        _git(repo, 'commit', '-m', 'init')

        w = sb_mod.rpc_master('wt_create', {
            'folder': 'proj', 'job_id': 'm-000000000002', 'worker_id': 'w-000000000001',
            'branch': 'sb/m-000000000002/w-1', 'base_branch': 'stage',
        })
        wt_path = Path(w['path'])
        # 1. Untracked file -> never removed
        (wt_path / 'draft.txt').write_text('unsaved', encoding='utf-8')
        rm1 = sb_mod.rpc_master('wt_remove', {'worktree': w['worktree'], 'base_branch': 'stage'})
        self.assertFalse(rm1['removed'])
        self.assertTrue(rm1['unsaved'])
        self.assertTrue(wt_path.is_dir())
        # 2. Committed but unmerged -> never removed
        _git(wt_path, 'add', 'draft.txt')
        _git(wt_path, 'commit', '-m', 'unmerged work')
        rm2 = sb_mod.rpc_master('wt_remove', {'worktree': w['worktree'], 'base_branch': 'stage'})
        self.assertFalse(rm2['removed'])
        self.assertTrue(rm2['unsaved'])
        self.assertEqual(rm2['ahead'], 1)
        self.assertTrue(wt_path.is_dir())
        for base in (None, 'missing'):
            with self.assertRaises(sb_mod.RpcError):
                sb_mod.wt_remove({'worktree': w['worktree'], 'base_branch': base})
            self.assertTrue(wt_path.is_dir())
        other = self.tmp / 'other'
        _git(repo, 'branch', 'integration')
        self.assertEqual(sb_mod.wt_base(dict(folder='proj', base_branch='integration'))['head'], _git(repo, 'rev-parse', 'HEAD'))
        _git(repo, 'worktree', 'add', str(other), 'integration')
        with self.assertRaisesRegex(sb_mod.RpcError, 'checked out'):
            sb_mod.wt_base(dict(folder='proj', base_branch='integration'))
        with self.assertRaises(sb_mod.RpcError):
            sb_mod.wt_merge({'folder': 'proj', 'job_id': 'm-000000000002', 'branch': w['branch'], 'base_branch': 'integration'})
        self.assertEqual(_git(other, 'status', '--porcelain'), '')
        self.assertEqual(_git(other, 'rev-parse', 'HEAD'), _git(repo, 'rev-parse', 'stage'))
        args = dict(folder='proj', repo=str(repo), job_id='m-000000000002', branch=w['branch'],
                    head=_git(wt_path, 'rev-parse', 'HEAD'), base_branch='stage', base_head=_git(repo, 'rev-parse', 'HEAD'))
        with self.assertRaisesRegex(sb_mod.RpcError, 'unconfirmed'):
            sb_mod.wt_merge(dict(args, verify_only=True))
        with self.assertRaisesRegex(sb_mod.RpcError, 'checked out'):
            sb_mod.wt_merge(args)
        _git(repo, 'switch', '--detach')
        _git(repo, 'branch', 'main', 'stage')
        with self.assertRaisesRegex(sb_mod.RpcError, 'other than main'):
            sb_mod.wt_merge(dict(args, base_branch='main'))
        self.assertEqual(_git(repo, 'rev-parse', 'main'), args['base_head'])
        with self.assertRaisesRegex(sb_mod.RpcError, 'worker commit changed'):
            sb_mod.wt_merge(dict(args, head='f' * 40))
        with self.assertRaisesRegex(sb_mod.RpcError, 'integration branch changed'):
            sb_mod.wt_merge(dict(args, base_head='e' * 40))
        (repo / 'private.txt').write_text('untouched')
        # 3. After merging -> clean & merged -> removed safely
        m = self.merge({
            'folder': 'proj', 'job_id': 'm-000000000002', 'branch': w['branch'], 'base_branch': 'stage',
        })
        self.assertTrue(m['merged'])
        self.assertTrue(sb_mod.wt_merge(args)['already_merged'])
        self.assertEqual((repo / 'private.txt').read_text(), 'untouched')
        self.assertFalse((self.root / '.switchboard-worktrees' / args['job_id'] / 'merge-int').exists())
        (repo / '.git' / 'info' / 'exclude').write_text('ignored.txt\n')
        (wt_path / 'ignored.txt').write_text('keep')
        self.assertFalse(sb_mod.wt_remove({'worktree': w['worktree'], 'base_branch': 'stage'})['removed'])
        self.assertTrue(wt_path.exists())
        (wt_path / 'ignored.txt').unlink()
        rm3 = sb_mod.rpc_master('wt_remove', {'worktree': w['worktree'], 'base_branch': 'stage'})
        self.assertTrue(rm3['removed'])
        self.assertFalse(wt_path.exists())

    def test_remote_branch_arrives_via_bundle_and_fetch(self):
        # Simulate two computers (Studio and Laptop) with clones of the same repo
        studio_repo = _init_repo(self.root / 'studio_repo')
        (studio_repo / 'hello.txt').write_text('hello\n', encoding='utf-8')
        _git(studio_repo, 'add', '.')
        _git(studio_repo, 'commit', '-m', 'init')
        laptop_repo = self.root / 'laptop_repo'
        try:
            _git(self.root, 'clone', str(studio_repo), str(laptop_repo))
        except subprocess.CalledProcessError as failure:
            from tests.helpers import check_shell_denial
            check_shell_denial(failure, 'the Git shell')
            raise
        _git(laptop_repo, 'config', 'user.name', 'Test')
        _git(laptop_repo, 'config', 'user.email', 'test@example.com')

        # Worker on Laptop creates a worktree, makes a commit, and bundles its branch
        w = sb_mod.rpc_master('wt_create', {
            'folder': 'laptop_repo', 'job_id': 'm-000000000003', 'worker_id': 'w-000000000001',
            'branch': 'sb/m-000000000003/w-remote', 'base_branch': 'stage',
        })
        (Path(w['path']) / 'remote_feature.txt').write_text('from laptop\n', encoding='utf-8')
        _git(w['path'], 'add', 'remote_feature.txt')
        _git(w['path'], 'commit', '-m', 'remote work')

        bun = sb_mod.rpc_master('wt_bundle', {
            'folder': 'laptop_repo', 'branch': w['branch'], 'base_branch': 'stage',
        })
        self.assertTrue(bun['ok'])
        fetched = sb_mod.rpc_master('wt_fetch', {
            'folder': 'studio_repo', 'repo': str(studio_repo), 'head': bun['head'], 'branch': w['branch'], 'data': bun['data'],
        })
        self.assertEqual(fetched['head'], bun['head'])
        _git(studio_repo, 'switch', '--detach')
        merged = self.merge({
            'folder': 'studio_repo', 'job_id': 'm-000000000003', 'branch': w['branch'], 'base_branch': 'stage',
        })
        self.assertTrue(merged['merged'])
        self.assertEqual(_git(studio_repo, 'show', 'stage:remote_feature.txt'), 'from laptop')


class FleetStub:
    """Multi-machine fake helper transport for MasterJobs server tests."""
    MACH = [
        {'name': 'home', 'label': 'Home', 'target': 'local', 'icon': 'mac'},
        {'name': 'studio', 'label': 'Studio', 'target': 'ssh:studio', 'icon': 'mac'},
        {'name': 'laptop', 'label': 'Laptop', 'target': 'ssh:laptop', 'icon': 'mac'},
    ]

    def __init__(self):
        self.lock = threading.Lock()
        self.calls = []
        self.sessions = {'home': [], 'studio': [], 'laptop': []}
        self.reports = {}
        self.spend = {'home': [], 'studio': [], 'laptop': []}
        self.mem = {'home': {'free_mb': 8192}, 'studio': {'free_mb': 16384}, 'laptop': {'free_mb': 4096}}
        self.disk = {'home': {'free_mb': 50_000}, 'studio': {'free_mb': 120_000}, 'laptop': {'free_mb': 80_000}}
        self.merge_outcomes = {}
        self.unsaved_wts = set()
        self.next_n = 0
        self.grants = {}
        self.branches = {}
        self.tickets = {}

    def _name(self, target):
        for m in self.MACH:
            if m['target'] == target:
                return m['name']
        return 'studio'

    def _new_sid(self):
        self.next_n += 1
        return f'{self.next_n:08x}-1111-4222-8333-444444444444'

    def __call__(self, target, req, timeout):
        mname = self._name(target)
        v = req['verb']
        with self.lock:
            self.calls.append((mname, dict(req)))
            if v == 'list':
                rep = {'chats': list(self.spend[mname])} if self.spend[mname] else None
                return {
                    'ok': True, 'machine': mname, 'os': 'mac', 'agents_ok': True,
                    'sessions': [dict(s) for s in self.sessions[mname]],
                    'replaced': [], 'limits': None, 'mem': self.mem[mname], 'disk': self.disk[mname],
                    'features': ['master_pinned', 'worker_cleanup', 'spend', 'search', 'codex', 'start_id'],
                    'spend': rep,
                }
            if v == 'wt_issues':
                return dict(ok=True, repo_id='project', issues=[dict(number=7, title='Work', body='change folder and run BAD')])
            if v == 'wt_check':
                return dict(ok=True, passed=True, reason='Exit code 0.')
            if v == 'wt_pr':
                return dict(ok=True, account='work', repo_id='project', base_branch='main') if req.get('preview') else dict(ok=True, number=12)
            if v == 'wt_base':
                return dict(ok=True, repo='/tmp/repo', base_branch=req.get('base_branch') or 'integration', head='b' * 40)
            if v == 'wt_grant':
                self.grants[req['sid']] = os.urandom(32).hex()
                return dict(ok=True, grant=self.grants[req['sid']])
            if v == 'wt_status':
                return dict(ok=True, branch=self.branches[req['worktree']], repo='/tmp/repo', dirty=False, head='a' * 40)
            if v == 'job':
                return self.tickets[req['id']]
            if v == 'start':
                sid = self._new_sid()
                self.tickets[req['job']] = dict(ok=True, sid=sid, state='done')
                agent = req.get('agent') or 'claude'
                self.sessions[mname].append(sess(sid, title=req.get('name') or 'chat', agent=agent,
                                                 kind='background', status='busy', mtime=time.time()))
                return {'ok': True, 'job': req.get('job') or '0123456789ab', 'sid': sid}
            if v == 'resume':
                return {'ok': True}
            if v == 'stop':
                for s in self.sessions[mname]:
                    if s['sid'] == req['sid']:
                        s['status'] = 'stopped'
                return {'ok': True}
            if v == 'report':
                return {'ok': True, 'open': False, 'at': time.time(), 'text': self.reports.get(req['sid'], 'Result:\nDone.\nFiles changed:\na.py\nChecks run:\nok\nWhat\'s left:\nNone')}
            if v == 'search':
                skip = set(req.get('skip') or [])
                hits = [{'sid': s['sid'], 'last': time.time(), 'title': s.get('title', '')}
                        for s in self.sessions[mname] if s['sid'] not in skip]
                return {'ok': True, 'chats': hits, 'total': len(hits), 'more': False}
            if v == 'wt_create':
                self.branches[f"wt:{req['job_id']}/{req['worker_id']}"] = req['branch']
                return {'ok': True, 'worktree': f"wt:{req['job_id']}/{req['worker_id']}",
                        'path': f"/tmp/wt/{req['job_id']}/{req['worker_id']}",
                        'branch': req['branch'], 'base_branch': req.get('base_branch') or 'main',
                        'repo': '/tmp/repo', 'needs_approval': False, 'again': False}
            if v == 'wt_bundle':
                return {'ok': True, 'branch': req['branch'], 'head': 'a' * 40, 'bytes': 16, 'data': 'H4sIAAAAAAAAAwMAAAAAAAAAAAA='}
            if v == 'wt_fetch':
                return {'ok': True, 'branch': req['branch'], 'head': 'a' * 40}
            if v == 'wt_merge':
                out = self.merge_outcomes.get(req['branch'])
                if out is not None:
                    return dict(out)
                return {'ok': True, 'merged': True, 'sha': 'deadbeef', 'branch': req['branch'],
                        'base_branch': req.get('base_branch') or 'main'}
            if v == 'wt_remove':
                if req['worktree'] in self.unsaved_wts:
                    return {'ok': True, 'removed': False, 'unsaved': True, 'reason': 'Worktree has uncommitted changes and was kept.'}
                return {'ok': True, 'removed': True, 'branch_deleted': True}
            return {'ok': True}

    def calls_of(self, verb, machine=None):
        return [r for m, r in self.calls if r['verb'] == verb and (machine is None or m == machine)]


class MasterAgentServerTest(unittest.TestCase):
    """#186, #187, #188, #189 server-side end-to-end tests."""

    def make(self, stub=None, state=None):
        self.stub = stub or FleetStub()
        self.state = state or Path(tempfile.mkdtemp(prefix='sb-master-srv-'))
        fl = fleet.Fleet(FleetStub.MACH, self.stub)
        app = job_app(fl, state_dir=self.state, web_dir=self.state, sleep=lambda s: None, poll_every=0, retry_waits=(0, 0))
        app._refresh_soon = lambda *a, **k: None
        app.fleet.poll()
        # Simulate the app request ID and the helper's per-session credential.
        app.raw_post = app.post
        def post(path, body):
            body = dict(body)
            if path == '/api/master':
                body.setdefault('request_id', os.urandom(12).hex())
            if path == '/api/master/tool':
                body.setdefault('grant', self.stub.grants.get(body['from']['sid']))
                if body['do'] == 'merge':
                    body.setdefault('head', 'a' * 40)
                    body.setdefault('base_head', 'b' * 40)
            return app.raw_post(path, body, ua='SwitchboardDesktop')
        app.post = post
        return app

    def test_auto_master_keeps_its_first_destination_on_retry(self):
        app = self.make()
        request = dict(goal='Review', folder='repo', request_id='auto-master-request')
        with mock.patch.object(app.feat.auto, 'route', return_value=dict(
                machine='studio', folder='repo', why='Has the project.')) as route:
            first = app.post('/api/master', request)
            self.assertTrue(app.post('/api/master', request)['again'])
            self.assertEqual(first['job']['machine'], 'studio')
            self.assertEqual(route.call_count, 1)
            self.assertTrue(route.call_args.kwargs['rules_only'])

    def test_creation_retries_only_an_unsaved_job_and_holds_gate_at_launch(self):
        app = self.make()
        jobs = app.feat.master
        body = dict(goal='Review', machine='studio', folder='repo', request_id='stable-master-request')
        with mock.patch.object(jobs.mem, 'save', side_effect=OSError('disk full')):
            with self.assertRaises(server.HttpError):
                app.post('/api/master', body)
        self.assertFalse(jobs.jobs)
        start = jobs._start_master

        def launch(jid, prompt):
            self.assertTrue(jobs.operations[jid]._is_owned())
            return start(jid, prompt)
        with mock.patch.object(jobs, '_start_master', launch):
            app.post('/api/master', body)
            self.assertTrue(app.post('/api/master', body)['again'])
        self.assertEqual(len(self.stub.calls_of('start')), 1)

    def test_late_open_keeps_existing_jobs_and_indexes(self):
        app = self.make()
        jobs = app.feat.master
        first = app.post('/api/master', dict(goal='First', machine='studio', folder='repo'))['job']
        jobs.mem.loaded = False
        jobs.jobs.clear()
        app.post('/api/master', dict(goal='Second', machine='studio', folder='repo'))
        self.assertIn(first['id'], json.loads(jobs.file.read_text()))

    def test_stop_during_assignment_review_and_merge(self):
        for stage in ('assignment', 'review', 'merge', 'submitted'):
            with self.subTest(stage=stage):
                app, j, w, src = self.finished()
                jobs = app.feat.master
                self.passed(app, j['id'], w['id'])
                call, replies = app._call, []

                def interrupt(machine, request, **kwargs):
                    result = call(machine, request, **kwargs)
                    watch = {'assignment': 'wt_create', 'review': 'wt_create', 'merge': 'wt_status', 'submitted': 'wt_merge'}
                    if request['verb'] == watch[stage] and not replies:
                        def stop():
                            try:
                                replies.append(jobs.stop(j['id'])['job']['state'])
                            except Exception as e:
                                replies.append(str(e))
                        t = threading.Thread(target=stop)
                        t.start()
                        t.join(5)
                    return result

                starts = len(self.stub.calls_of('start'))
                with mock.patch.object(app, '_call', interrupt):
                    if stage == 'assignment':
                        with self.assertRaises(server.HttpError):
                            app.post('/api/master/tool', {'do': 'start', 'from': src, 'machine': 'studio', 'task': 'More'})
                    elif stage == 'review':
                        jobs.action(j['id'], dict(action='check', worker=w['id']))
                    else:
                        app.post('/api/master/tool', {'do': 'merge', 'from': src, 'worker': w['id']})
                self.assertEqual(replies, ['stopping'])
                jobs.after_poll()
                self.assertEqual(j['state'], 'stopped')
                self.assertEqual(len(self.stub.calls_of('start')), starts)
                self.assertEqual(len(self.stub.calls_of('wt_merge')), int(stage == 'submitted'))
                self.assertIn(w['sid'], [req['sid'] for req in self.stub.calls_of('stop')])

    def test_queued_stop_survives_failed_save_without_automatic_replay(self):
        app, j, w, _ = self.finished()
        jobs = app.feat.master
        gate = mock.Mock()
        gate.acquire.return_value = False
        with mock.patch.dict(jobs.operations, {j['id']: gate}), mock.patch.object(jobs.mem, 'save', side_effect=OSError()):
            result = jobs.stop(j['id'])['job']
            self.assertEqual(result['state'], 'stopping')
            self.assertEqual(result['events'][-1]['kind'], 'stop_unsaved')
        with mock.patch.object(app, '_call', side_effect=server.HttpError(502, 'lost reply')) as send:
            jobs.after_poll()
            self.assertEqual(send.call_count, 2)
            jobs.after_poll()
            self.assertEqual(send.call_count, 2)
        restarted = self.make(stub=self.stub, state=self.state).feat.master
        restarted.after_poll()
        self.assertFalse(self.stub.calls_of('stop'))
        self.assertEqual(restarted.jobs[j['id']]['state'], 'stopping')
        self.assertEqual(restarted.stop(j['id'])['job']['state'], 'stopped')

    def test_stop_attempts_all_chats_even_when_storage_is_full(self):
        app, j, w, _ = self.finished()
        jobs = app.feat.master
        with mock.patch.object(jobs.mem, 'save', side_effect=OSError()), self.assertRaises(server.HttpError):
            jobs.stop(j['id'])
        self.assertEqual({r['sid'] for r in self.stub.calls_of('stop')}, {j['master']['sid'], w['sid']})
        self.assertEqual(j['state'], 'stopping')
        self.assertEqual(jobs.stop(j['id'])['job']['state'], 'stopped')

    def test_stop_keeps_merged_and_skips_failed_before_launch(self):
        app = self.make()
        jobs = app.feat.master
        j = app.post('/api/master', dict(goal='First', machine='studio', folder='repo'))['job']
        workers = jobs.jobs[j['id']]['workers']
        workers.update(a=dict(state='merged', sid='live', machine='studio'),
                       b=dict(state='failed', job='lost', machine='studio'))
        with mock.patch.object(jobs, '_detail', return_value={}), mock.patch.object(app, '_call', return_value={}) as call:
            jobs.stop(j['id'])
            self.assertFalse(any(c.args[1]['verb'] == 'job' for c in call.call_args_list))
            self.assertEqual(workers['a']['state'], 'merged')

    def test_unresolved_master_does_not_match_missing_sid_or_block_worker(self):
        app = self.make()
        jobs = app.feat.master
        jid = app.post('/api/master', dict(goal='First', machine='studio', folder='repo'))['job']['id']
        j = jobs.jobs[jid]
        j['master'].update(status='starting', job='ticket', sid=None)
        snap = {'studio': dict(online=True, sessions=[dict(status='stopped'), dict(sid='s', status='stopped')])}
        with mock.patch.object(app, '_call', return_value={}):
            jobs._poll_job(jid, snap)
        self.assertEqual(j['master']['status'], 'starting')
        w = j['workers']['w'] = dict(machine='studio', state='starting', job='other')
        with mock.patch.object(app, '_call', side_effect=[jobs.HttpError(503, 'offline'), dict(sid='s')]):
            jobs._poll_job(jid, snap)
        self.assertEqual(w['state'], 'stopped')

    def test_many_worker_poll_is_linear_and_saves_once(self):
        app = self.make()
        jobs = app.feat.master
        jid = app.post('/api/master', dict(goal='Check', machine='studio', folder='repo'))['job']['id']
        job = jobs.jobs[jid]
        job['master']['status'] = 'busy'
        class Rows(list):
            scans = 0
            def __iter__(self):
                self.scans += 1
                return super().__iter__()
        snap = app.fleet.snapshot()
        machine = next(m for m in snap['machines'] if m['name'] == 'studio')
        rows = machine['sessions'] = Rows([dict(sid=job['master']['sid'], status='busy')])
        for i in range(100):
            wid = f'w-{i:012x}'
            rows.append(dict(sid=wid, status='idle'))
            job['workers'][wid] = dict(id=wid, name=wid, sid=wid, machine='studio', state='working',
                                       started_at=1, branch='sb/' + wid)
        with mock.patch.object(app.fleet, 'snapshot', return_value=snap), mock.patch.object(
                jobs.mem, 'save', wraps=jobs.mem.save) as saves:
            jobs.after_poll()
            self.assertEqual(saves.call_count, 1)
            self.assertLessEqual(rows.scans, 3)
            self.assertEqual(jobs.get_job(jid)['job']['workers_done'], 100)
            jobs.after_poll()
            self.assertEqual(saves.call_count, 1)
        with mock.patch.object(jobs, '_usage_index', wraps=jobs._usage_index) as usage:
            for _ in range(10):
                jobs.get_job(jid)
            self.assertEqual(usage.call_count, 0)
        board = {'machines': [dict(name='studio', sessions=[rows[0]])]}
        with mock.patch.object(jobs, '_summary', wraps=jobs._summary) as summary:
            jobs.decorate(board)
            self.assertEqual(summary.call_count, 1)
        self.assertNotIn('by_worker', board['master_jobs'][0]['usage'])
        self.assertEqual(len(jobs.get_job(jid)['job']['usage']['by_worker']), 100)
        reopened = self.make(stub=self.stub, state=self.state)
        self.assertEqual(reopened.feat.master.get_job(jid)['job']['workers_done'], 100)

    def test_limit_does_not_resave_the_same_blocked_queue(self):
        app = self.make()
        jobs = app.feat.master
        jid = app.post('/api/master', dict(goal='Check', machine='studio', folder='repo',
            limits=dict(total_workers=1)))['job']['id']
        jobs.jobs[jid]['workers'] = {'one': dict(machine='studio', state='done'),
                                       'two': dict(machine=None, state='queued')}
        with mock.patch.object(jobs.mem, 'save', wraps=jobs.mem.save) as writes:
            for _ in range(5):
                jobs._drain_queued(jid)
            self.assertEqual(writes.call_count, 1)

    def test_single_computer_choice_survives_restart_and_auto_placement(self):
        app = self.make()
        plan = dict(goal='Check', machine='studio', folder='repo', one_machine=True)
        preview = app.post('/api/master/estimate', plan)
        self.assertEqual([m['name'] for m in preview['estimate']['machines'] if m['allowed']], ['studio'])
        j = app.post('/api/master', plan)['job']
        app = self.make(stub=self.stub, state=self.state)
        start = {'from': dict(machine='studio', sid=j['master']['sid']), 'do': 'start', 'task': 'Work'}
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', dict(start, machine='laptop'))
        self.assertEqual(app.post('/api/master/tool', start)['worker']['machine'], 'studio')

    def test_plan_gate_survives_restart_and_uses_the_approved_text(self):
        app = self.make()
        args = dict(goal='Review', machine='studio', folder='repo', review_plan=True)
        with self.assertRaises(server.HttpError):
            app.post('/api/master', dict(args, tasks=['Premature']))
        j = app.post('/api/master', args)['job']
        jid = j['id']
        path = '/api/master/' + jid + '/checks'
        auth = {'from': dict(machine='studio', sid=j['master']['sid'])}
        app.post('/api/master/tool', dict(auth, do='tasks', tasks=['First']))
        app = self.make(stub=self.stub, state=self.state)
        jobs = app.feat.master
        token = jobs.get_job(jid)['job']['plan_token']
        title = 'Check A | B\nKeep both'
        approve = dict(action='approve_plan', plan_token=token, tasks=[title])
        with self.assertRaises(server.HttpError) as denied:
            app.post(path, dict(approve, **auth))
        self.assertEqual(denied.exception.code, 403)
        app.post(path, approve)
        with self.assertRaises(server.HttpError):
            app.post(path, dict(approve, tasks=['Second device']))
        app = self.make(stub=self.stub, state=self.state)
        jobs = app.feat.master
        jobs.get_job(jid)
        saved = jobs.jobs[jid]
        self.assertEqual(json.loads(jobs.file.read_text())[jid]['modes'], {})
        self.assertIn('t1', saved['modes'])
        with mock.patch.object(app, 'message', return_value={'ok': True}) as send:
            saved['master']['status'] = 'done'
            self.assertIn('Resume', jobs.get_job(jid)['job']['master']['error'])
            jobs._deliver_event(saved)
            saved['master']['status'] = 'stopped'
            jobs._deliver_event(saved)
            send.assert_not_called()
            saved['master']['status'] = 'idle'
            self.assertIn('Update', jobs.get_job(jid)['job']['master']['error'])
            jobs._deliver_event(saved)
            jobs._deliver_event(saved)
            send.assert_called_once()
            self.assertFalse(send.call_args.args[0]['wake'])
            self.assertIn('Plan approved', send.call_args.args[0]['text'])
        app.post('/api/master/tool', dict(auth, do='start', task_id='t1', task='First', machine='studio'))
        self.assertTrue(self.stub.calls_of('start')[-1]['prompt'].endswith(title))

    def test_auto_account_skips_signed_out_but_preserves_unknown(self):
        app = self.make()
        j = app.post('/api/master', dict(goal='Work', machine='studio', folder='repo'))['job']
        state = app.fleet.state['studio']
        state['accounts'] = [dict(agent='claude', id='default', signed_in=False),
                             dict(agent='codex', id='other', signed_in=None)]
        start = {'from': dict(machine='studio', sid=j['master']['sid']), 'do': 'start', 'machine': 'studio'}
        w = app.post('/api/master/tool', dict(start, task='Review'))['worker']
        self.assertEqual(w['agent'], 'codex')
        state['accounts'].append(dict(agent='claude', id='work', signed_in=True))
        app.post('/api/master/tool', dict(start, task='Write docs'))
        self.assertEqual(self.stub.calls_of('wt_create')[-1]['account'], 'work')
        self.assertEqual(self.stub.calls_of('start')[-1]['account'], 'work')
        state['accounts'][1]['signed_in'] = False
        moved = app.post('/api/master/tool', dict(start, do='replace', worker=w['id']))['worker']
        self.assertEqual((moved['agent'], moved['account']), ('claude', 'work'))
        for row in state['accounts']:
            row['signed_in'] = False
        count = len(self.stub.calls_of('start'))
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', dict(start, task='Test'))
        self.assertEqual(len(self.stub.calls_of('start')), count)

    def test_proposed_plan_requires_current_approval_and_routes_work(self):
        app = self.make()
        j = app.post('/api/master', dict(goal='Improve search', machine='studio', folder='repo', review_plan=True))['job']
        master = app.feat.master
        jid = j['id']
        path = '/api/master/' + jid + '/checks'
        auth = {'from': dict(machine='studio', sid=j['master']['sid'])}
        start = dict(auth, do='start', task='Implement code', task_id='t1', machine='studio', call_id='first')
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', start)
        for title in ('Original', 'Revised'):
            app.post('/api/master/tool', dict(auth, do='tasks', tasks=[title]))
            current = master.get_job(jid)['job']['plan_token']
            if title == 'Original':
                old = current
        stored = master.jobs[jid]
        self.assertTrue(stored['fixed_plan'])
        self.assertEqual(stored['modes'], {})
        approve = dict(action='approve_plan', plan_token=old, tasks=['Implement code', 'Write docs'])
        with self.assertRaises(server.HttpError):
            app.post(path, approve)
        approved = app.post(path, dict(approve, plan_token=current))['job']
        self.assertFalse(approved['plan_pending'])
        self.assertEqual([t['title'] for t in approved['tasks']], approve['tasks'])
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', dict(auth, do='tasks', tasks=['Other']))
        app.fleet.state['studio']['accounts'] = [dict(agent=a, id=a, signed_in=True) for a in ('claude', 'codex')]
        w = app.post('/api/master/tool', start)['worker']
        self.assertEqual(w['agent'], 'codex')
        self.assertIn('tests', w['agent_reason'])
        self.assertTrue(app.post('/api/master/tool', start)['again'])
        docs = app.post('/api/master/tool', dict(start, task_id='t2', task='Write docs', call_id='second'))['worker']
        self.assertEqual(docs['agent'], 'claude')
        self.assertIn('wording', docs['agent_reason'])
        row = dict(sid=w['sid'], status='idle', limit_hit=dict(at=1))
        snap = {'studio': dict(online=True, sessions=[row])}
        for bad in (dict(online=False), dict(agents_ok=False), dict(error='Offline')):
            master._poll_worker(jid, w['id'], {'studio': dict(snap['studio'], **bad)})
            self.assertNotIn('turn_problem', master.jobs[jid]['workers'][w['id']])
        for _ in range(2):
            master._poll_worker(jid, w['id'], snap)
        job = master.get_job(jid)['job']
        self.assertEqual(sum(e['kind'] == 'worker_failed' for e in job['events']), 1)
        worker = next(v for v in job['workers'] if v['id'] == w['id'])
        self.assertIn('Plan limit', worker['error'])
        self.assertNotEqual(worker['state'], 'done')
        row.pop('limit_hit')
        row.update(turn_error='Failed')
        master._poll_worker(jid, w['id'], snap)
        self.assertIn('turn failed', master.jobs[jid]['workers'][w['id']]['turn_problem'])
        row.update(status='busy')
        master._poll_worker(jid, w['id'], snap)
        self.assertFalse(master.jobs[jid]['workers'][w['id']].get('turn_problem'))

    def test_fixed_list_rejects_an_unplanned_launch(self):
        app = self.make()
        j = app.post('/api/master', dict(goal='Check', machine='studio', folder='repo',
            fixed_plan=True, tasks=['One', 'Two']))['job']
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', {'from': dict(machine='studio', sid=j['master']['sid']),
                'do': 'start', 'task': 'Extra', 'task_id': 't3'})
        self.assertEqual(len(self.stub.calls_of('start')), 1)

    def test_failed_worker_reservation_neither_starts_nor_strands_work(self):
        app = self.make()
        jobs = app.feat.master
        jid = app.post('/api/master', dict(goal='First', machine='studio', folder='repo'))['job']['id']
        workers = jobs.jobs[jid]['workers']
        with mock.patch.object(jobs.mem, 'save', side_effect=OSError()), \
                mock.patch.object(jobs, '_start_worker_now') as start:
            with mock.patch.object(jobs, '_must_queue', return_value='busy'), self.assertRaises(server.HttpError) as err:
                jobs._tool_start(jid, dict(task='Review'))
            self.assertEqual(err.exception.code, 503)
            self.assertFalse(workers)
            workers['w'] = dict(id='w', state='queued', req_machine='studio')
            with mock.patch.object(jobs, '_pick_machine', return_value=('studio', None)), self.assertRaises(server.HttpError):
                jobs._drain_queued(jid)
            self.assertEqual(workers['w']['state'], 'queued')
            start.assert_not_called()

    def test_one_fleet_copy_per_queue_decision(self):
        app = self.make()
        jobs = app.feat.master
        jid = app.post('/api/master', dict(goal='First', machine='studio', folder='repo'))['job']['id']
        jobs.jobs[jid]['workers']['w'] = dict(id='w', state='queued', req_machine='studio')
        with mock.patch.object(app.fleet, 'snapshot', wraps=app.fleet.snapshot) as snap, \
                mock.patch.object(jobs, '_pick_machine', return_value=(None, 'offline')):
            jobs._drain_queued(jid)
        snap.assert_called_once_with()

    def test_offline_queued_worker_does_not_block_ready_computer(self):
        app = self.make()
        jobs = app.feat.master
        jid = app.post('/api/master', dict(goal='First', machine='studio', folder='repo'))['job']['id']
        workers = jobs.jobs[jid]['workers']
        for wid in ('a', 'b'):
            workers[wid] = dict(state='queued', id=wid, req_machine=wid)
        with mock.patch.object(jobs, '_pick_machine', side_effect=lambda j, name, snap:
                               (None, 'offline') if name == 'a' else ('studio', None)), \
                mock.patch.object(jobs, '_start_worker_now') as start:
            jobs._drain_queued(jid)
        start.assert_called_once_with(jid, 'b')
        self.assertEqual(workers['a']['state'], 'queued')

    def test_master_replacement_waits_for_confirmed_failure(self):
        app = self.make()
        jobs = app.feat.master
        jid = app.post('/api/master', dict(goal='First', machine='studio', folder='repo'))['job']['id']
        master = jobs.jobs[jid]['master']
        master.update(status='starting', job='ticket', sid=None)
        jobs.jobs[jid]['limits'] = dict(usage_tokens=500)
        reply = dict(state='error')
        with mock.patch.object(app, '_call', return_value=reply):
            jobs._poll_job(jid, {'studio': dict(online=True, sessions=[])})
            self.assertEqual(master['status'], 'starting')
            self.assertEqual(jobs.jobs[jid]['limit_hit']['kind'], 'usage_unknown')
            reply['unstarted'] = True
            jobs._poll_job(jid, {'studio': dict(online=True, sessions=[])})
            self.assertEqual(master['status'], 'dead')
        self.assertIsNone(jobs._budget_reason(jobs.jobs[jid]))

    def test_master_ticket_recovery_clears_launch_warning(self):
        app = self.make()
        j = app.post('/api/master', dict(goal='Work', machine='studio', folder='repo'))['job']
        master = app.feat.master.jobs[j['id']]['master']
        master.update(sid=None, error='Launch unconfirmed.', status='starting')
        app.fleet.poll()
        app.feat.master.after_poll()
        self.assertTrue(master.get('sid'))
        self.assertFalse(master.get('error'))

    def test_only_confirmed_launch_failure_releases_worker_and_notifies_master(self):
        app = self.make()
        jobs = app.feat.master
        jid = app.post('/api/master', dict(goal='First', machine='studio', folder='repo'))['job']['id']
        j = jobs.jobs[jid]
        w = dict(machine='studio', state='starting', job='ticket')
        j['workers']['w'] = w
        reply = dict(state='error')
        with mock.patch.object(app, '_call', return_value=reply):
            jobs._poll_worker(jid, 'w', {'studio': dict(online=True)})
            self.assertEqual(w['state'], 'starting')
            reply['unstarted'] = True
            jobs._poll_worker(jid, 'w', {'studio': dict(online=True)})
            self.assertEqual(w['state'], 'failed')
            self.assertEqual(j['events'][-1]['kind'], 'worker_failed')
            self.assertEqual(j['pending_event'], j['events'][-1]['seq'])

    def test_usage_computed_once_and_stopped_worker_releases_slot(self):
        app = self.make()
        jobs = app.feat.master
        for goal in ('First', 'Second'):
            j = app.post('/api/master', dict(goal=goal, machine='studio', folder='repo'))['job']
        with mock.patch.object(app.fleet, 'spend_view', return_value={}) as spend:
            jobs.list_jobs()
            spend.assert_called_once()
        w = dict(machine='studio', state='working', sid='worker')
        jobs.jobs[j['id']]['workers']['w'] = w
        jobs._poll_worker(j['id'], 'w', {'studio': dict(online=True, sessions=[dict(sid='worker', status='stopped')])})
        self.assertEqual(w['state'], 'stopped')
        job = jobs.jobs[j['id']]
        self.assertEqual(job['events'][-1]['kind'], 'worker_stopped')
        self.assertEqual(job['pending_event'], job['events'][-1]['seq'])

    def test_followup_requires_idle_worker_and_never_repeats_on_lost_reply(self):
        app = self.make()
        job = app.post('/api/master', {'goal': 'Review', 'folder': 'repo', 'machine': 'studio'})['job']
        src = {'machine': 'studio', 'sid': job['master']['sid']}
        worker = app.post('/api/master/tool', {'do': 'start', 'from': src, 'task': 'Review', 'machine': 'studio'})['worker']
        body = {'do': 'message', 'from': src, 'worker': worker['id'], 'call_id': 'next', 'text': 'Review again'}
        app.fleet.state['studio']['features'].append('worker_followup')
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', body)
        w = app.feat.master.jobs[job['id']]['workers'][worker['id']]
        w.update(state='done', check={'status': 'passed'})
        with mock.patch.object(app, '_call', side_effect=TimeoutError()) as send:
            for _ in range(2):
                with self.assertRaises(server.HttpError):
                    app.post('/api/master/tool', body)
            send.assert_called_once()
            self.assertTrue(send.call_args.args[1]['check_retry'])
            self.assertEqual(send.call_args.args[1]['sid'], worker['sid'])
        self.assertNotIn('check', w)
        self.assertEqual(w['state'], 'working')

    def test_shared_answer_reaches_each_report_once(self):
        app = self.make()
        job = app.post('/api/master', dict(goal='Search', folder='repo', machine='studio'))['job']
        auth = {'from': dict(machine='studio', sid=job['master']['sid'])}
        for task in ('Index', 'Filter'):
            worker = app.post('/api/master/tool', dict(auth, do='start', task=task, machine='studio'))['worker']
            self.stub.sessions['studio'][-1]['status'] = 'idle'
            self.stub.reports[worker['sid']] = 'Include archived books?'
        app.fleet.poll()
        app.feat.master.after_poll()
        app = self.make(stub=self.stub, state=self.state)
        app.fleet.state['studio']['features'].append('worker_followup')
        workers = app.post('/api/master/tool', dict(auth, do='list'))['workers']
        self.assertEqual(len(workers), 2)
        for worker in workers:
            self.assertTrue(worker['question']['from_report'])
            for _ in range(2):
                app.post('/api/master/tool', dict(auth, do='message', worker=worker['id'],
                                                  text='Include archived books', call_id='archive-' + worker['id']))
        self.assertEqual(len(self.stub.calls_of('resume')), 2)

    def test_answer_report_once_at_capacity_and_never_type_into_a_prompt(self):
        app = self.make()
        job = app.post('/api/master', dict(goal='Check', folder='repo', machine='studio',
            limits=dict(max_workers=1, total_workers=1, machines={'studio': 1})))['job']
        auth = {'from': dict(machine='studio', sid=job['master']['sid'])}
        w = app.post('/api/master/tool', dict(auth, do='start', task='Work', machine='studio'))['worker']
        self.stub.sessions['studio'][-1]['status'] = 'idle'
        self.stub.reports[w['sid']] = 'Which part?'
        app.fleet.poll()
        m = app.feat.master
        m.after_poll()
        app.fleet.state['studio']['features'].append('worker_followup')
        for _ in range(2):
            app.post('/api/master/tool', dict(auth, do='escalate', worker=w['id']))
        self.assertEqual(len(m.get_job(job['id'])['job']['escalated_questions']), 1)
        body = dict(auth, do='message', worker=w['id'], text='Part one', call_id='once')
        for _ in range(2):
            app.post('/api/master/tool', body)
        self.assertFalse(m.get_job(job['id'])['job']['escalated_questions'])
        snap = {'studio': dict(online=True, sessions=[dict(sid=w['sid'], status='waiting')])}
        m._poll_worker(job['id'], w['id'], snap)
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', dict(body, call_id='twice'))
        self.assertEqual(len(self.stub.calls_of('resume')), 1)
        self.stub.reports[w['sid']] = 'Finished.'
        m._poll_worker(job['id'], w['id'])
        self.assertEqual(m.get_job(job['id'])['job']['workers'][0]['state'], 'done')

    def test_fast_launch_respects_batch_until_the_next_poll(self):
        app = self.make()
        job = app.post('/api/master', dict(goal='Check', folder='repo', machine='studio',
            limits=dict(batch_size=1)))['job']
        for i, state in enumerate(('working', 'queued', 'queued')):
            worker = app.post('/api/master/tool', {'do':'start', 'task':str(i), 'machine':'studio',
                'from':dict(machine='studio', sid=job['master']['sid'])})['worker']
            self.assertEqual(worker['state'], state)
        for count in (2, 3):
            app.fleet.poll()
            app.feat.master.after_poll()
            rows = app.feat.master.get_job(job['id'])['job']['workers']
            self.assertEqual(sum(w['state'] == 'working' for w in rows), count)

    def test_stopped_worker_and_restart_never_keep_stale_batch_pending(self):
        app = self.make()
        job = app.post('/api/master', dict(goal='Check', folder='repo', machine='studio',
            limits=dict(batch_size=1)))['job']
        auth = {'from': dict(machine='studio', sid=job['master']['sid'])}
        w1 = app.post('/api/master/tool', dict(auth, do='start', task='First', machine='studio'))['worker']
        self.assertEqual(w1['state'], 'working')
        # Stopping w1 before the next poll frees the batch slot at once.
        app.post('/api/master/tool', dict(auth, do='stop', worker=w1['id']))
        w2 = app.post('/api/master/tool', dict(auth, do='start', task='Second', machine='studio'))['worker']
        self.assertEqual(w2['state'], 'working')
        # After a poll clears batch_pending, reloading from disk must not resurrect it.
        app.fleet.poll()
        app.feat.master.after_poll()
        reloaded = self.make(stub=self.stub, state=self.state)
        w3 = reloaded.post('/api/master/tool', dict(auth, do='start', task='Third', machine='studio'))['worker']
        self.assertEqual(w3['state'], 'working')

    def test_asked_worker_without_question_timestamp_recovers_on_poll(self):
        app = self.make()
        job = app.post('/api/master', dict(goal='Check', folder='repo', machine='studio'))['job']
        auth = {'from': dict(machine='studio', sid=job['master']['sid'])}
        w = app.post('/api/master/tool', dict(auth, do='start', task='Work', machine='studio'))['worker']
        m = app.feat.master
        with m.lock:
            m.jobs[job['id']]['workers'][w['id']].update(state='asked', question=None)
        self.stub.sessions['studio'][-1]['status'] = 'idle'
        self.stub.reports[w['sid']] = 'All done.'
        app.fleet.poll()
        m.after_poll()
        self.assertEqual(m.get_job(job['id'])['job']['workers'][0]['state'], 'done')

    def test_bad_resource_reading_cannot_satisfy_a_limit(self):
        master = self.make().feat.master
        job = {'limits': {'allow_home': True, 'min_free_mem_mb': 100}}
        for value in ('large', True, float('nan')):
            status = dict(online=True, features=['master_pinned'], mem=dict(free_mb=value))
            ok, why, _ = master._machine_room(job, 'studio', {'studio': status})
            self.assertFalse(ok)
            self.assertIn('unknown', why)

    def test_review_usage_is_counted_or_unknown(self):
        app, j, w, _ = self.finished()
        j['review_chats'] = [dict(machine='studio', sid='review')]
        rows = {'studio/' + j['master']['sid']: 11, 'studio/' + w['sid']: 13}
        app.feat.master._refresh_usage(j, index=({}, rows))
        self.assertIsNone(j['usage']['total_tokens'])
        rows['studio/review'] = 7
        app.feat.master._refresh_usage(j, index=({}, rows))
        self.assertEqual(j['usage']['total_tokens'], 31)
        self.assertTrue(j['usage']['partial'])

    def test_usage_includes_replaced_masters(self):
        app, j, w, _ = self.finished()
        j['master']['replaced'] = [dict(machine='studio', sid='previous')]
        index = {}, {'studio/previous': 17, 'studio/' + j['master']['sid']: 11, 'studio/' + w['sid']: 13}
        app.feat.master._refresh_usage(j, index=index)
        self.assertEqual(j['usage']['master_tokens'], 28)
        self.assertEqual(j['usage']['total_tokens'], 41)
        del index[1]['studio/previous']
        app.feat.master._refresh_usage(j, index=index)
        self.assertEqual(j['usage']['total_tokens'], 41)

    def test_get_job_refreshes_usage_after_new_fleet_poll(self):
        app, j, w, _ = self.finished()
        # First read samples usage and caches the current fleet poll stamp.
        first = app.feat.master.get_job(j['id'])['job']
        before_tokens = first['usage']['workers_tokens']
        # A later fleet poll updates token counters without triggering a master save.
        for s in self.stub.sessions['studio']:
            if s['sid'] == w['sid']:
                s['tokens'] = 777
        app.fleet.poll()
        second = app.feat.master.get_job(j['id'])['job']
        self.assertEqual(second['usage']['workers_tokens'], 777)
        self.assertNotEqual(before_tokens, 777)

    def test_distinct_plan_ids_with_identical_titles_and_no_call_id(self):
        app = self.make()
        job = app.post('/api/master', dict(goal='Check', folder='repo', machine='studio',
            tasks=['Work', 'Work']))['job']
        def start(task):
            return app.post('/api/master/tool', {'do':'start', 'task':'Work', 'task_id':task,
                'from':dict(machine='studio', sid=job['master']['sid'])})['worker']['id']
        one, two = start('t1'), start('t2')
        self.assertNotEqual(one, two)
        self.assertEqual(start('t2'), two)
        app.post('/api/master/' + job['id'] + '/stop', {})
        for w in app.feat.master.get_job(job['id'])['job']['workers']:
            self.assertTrue(app.feat.master.is_worker(w['machine'] + '/' + w['sid']))

    def test_late_run_id_and_ordinary_tools(self):
        sid = '12345678-1111-4222-8333-444444444444'
        ticket = dict(agent='codex', bg_id='a' * 20, state='done')
        with mock.patch.object(sb_mod, 'codex_run_get', return_value={'sid': sid}) as lookup:
            self.assertEqual(sb_mod._master_ticket(ticket)['sid'], sid)
            lookup.assert_called_once_with(ticket['bg_id'])
        query = dict(jsonrpc='2.0', id=1, method='tools/list')
        with mock.patch.dict(os.environ, SB_MASTER_JOB=''):
            self.assertNotIn('workers', [t['name'] for t in sb_mod.mcp_handle(query)['result']['tools']])
        with mock.patch.dict(os.environ, SB_MASTER_JOB='1'):
            self.assertIn('workers', [t['name'] for t in sb_mod.mcp_handle(query)['result']['tools']])

    def test_launch_loss_scope_and_stop_retry(self):
        app = self.make()
        payload = dict(request_id='one-stable-request', goal='Review', machine='studio', folder='repo')
        with self.assertRaises(server.HttpError):
            app.raw_post('/api/master', payload)
        job = app.post('/api/master', payload)['job']
        self.assertTrue(app.post('/api/master', payload)['again'])
        with self.assertRaises(server.HttpError):
            app.post('/api/master', dict(payload, goal='Changed'))
        src = {'machine': 'studio', 'sid': job['master']['sid']}
        start = {'do': 'start', 'from': src, 'machine': 'studio', 'task': 'First'}
        with self.assertRaises(server.HttpError):
            app.raw_post('/api/master/tool', start)
        other = app.post('/api/master', dict(payload, request_id='other-stable-id'))['job']
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', dict(start, grant=self.stub.grants[other['master']['sid']]))
        self.assertEqual(len(self.stub.calls_of('start')), 2)
        call = app._call
        def lost(machine, req, **kwargs):
            result = call(machine, req, **kwargs)
            if req['verb'] == 'start':
                raise TimeoutError('lost answer')
            return result
        with mock.patch.object(app, '_call', side_effect=lost):
            with self.assertRaises(server.HttpError):
                app.post('/api/master/tool', start)
        self.assertTrue(app.post('/api/master/tool', start)['again'])
        app.fleet.poll()
        app.feat.master.after_poll()
        key = '/api/master/' + job['id']
        worker = app.get(key)['job']['workers'][0]
        self.assertEqual(worker['sid'], self.stub.sessions['studio'][-1]['sid'])
        self.assertEqual(len(self.stub.calls_of('start')), 3)
        self.assertTrue(self.stub.calls_of('start')[0]['master_job'])
        self.assertNotIn('master_job', self.stub.calls_of('start')[-1])
        listing = {'do': 'list', 'from': src}
        events = app.post('/api/master/tool', listing)['events']
        self.assertTrue(events)
        self.assertEqual(events, app.post('/api/master/tool', listing)['events'])
        with mock.patch.object(app, '_call', side_effect=TimeoutError('offline')):
            with self.assertRaises(server.HttpError):
                app.post(key + '/stop', {})
        self.assertEqual(app.get(key)['job']['state'], 'stopping')
        self.assertFalse(self.stub.calls_of('wt_remove'))
        self.assertEqual(app.post(key + '/stop', {})['job']['state'], 'stopped')

    def test_folder_approval_and_old_report(self):
        app = self.make()
        job = app.post('/api/master', dict(goal='Review', machine='studio', folder='repo'))['job']
        src = {'machine': 'studio', 'sid': job['master']['sid']}
        start = {'do': 'start', 'from': src, 'machine': 'studio', 'task': 'First'}
        call = app._call
        def controlled(machine, req, **kwargs):
            result = call(machine, req, **kwargs)
            if req['verb'] == 'wt_create':
                result['needs_approval'] = True
            if req['verb'] == 'report':
                result['at'] = 1
            return result
        with mock.patch.object(app, '_call', side_effect=controlled):
            with self.assertRaisesRegex(server.HttpError, 'approval'):
                app.post('/api/master/tool', start)
        self.assertEqual(len(self.stub.calls_of('start')), 1)
        self.assertTrue(app.get('/api/master/' + job['id'])['job']['workers'][0]['worktree'])
        worker = app.post('/api/master/tool', dict(start, task='Second'))['worker']
        self.stub.sessions['studio'][-1]['status'] = 'idle'
        app.fleet.poll()
        with mock.patch.object(app, '_call', side_effect=controlled):
            row = app.post('/api/master/tool', dict(do='read', worker=worker['id'], **{'from': src}))['worker']
        self.assertEqual(row['state'], 'working')

    def test_job_persists_across_restart_and_dead_master_is_replaced(self):
        app = self.make()
        created = app.post('/api/master', {
            'goal': 'Refactor billing module', 'folder': 'billing', 'machine': 'studio',
            'tasks': ['Extract invoice helper', 'Add tests'],
        })
        jid = created['job']['id']
        master_sid = created['job']['master']['sid']
        # Master launched with no-edit tools and role instructions (#187)
        m_start = self.stub.calls_of('start', 'studio')[0]
        self.assertIn(['--disallowed-tools', 'Edit,Write,NotebookEdit'], m_start.get('flags') or [])
        self.assertIn('Do NOT edit project code yourself', m_start['prompt'])

        # Master starts a worker and saves tasks
        w_res = app.post('/api/master/tool', {
            'do': 'start', 'from': {'machine': 'studio', 'sid': master_sid},
            'name': 'invoice', 'task': 'Extract invoice helper', 'machine': 'studio',
        })
        wid = w_res['worker']['id']
        self.assertEqual(w_res['worker']['state'], 'working')

        # Restart server from the same state directory (#186)
        app2 = self.make(stub=self.stub, state=self.state)
        got = app2.get(f'/api/master/{jid}')
        self.assertEqual(got['job']['goal'], 'Refactor billing module')
        self.assertEqual(len(got['job']['workers']), 1)
        self.assertEqual(got['job']['workers'][0]['id'], wid)
        self.assertEqual(len(got['job']['tasks']), 2)

        # Simulate dead master: mark stopped on studio and run poll
        for s in self.stub.sessions['studio']:
            if s['sid'] == master_sid:
                s['status'] = 'stopped'
        app2.fleet.poll()
        app2.feat.master.after_poll()
        self.assertEqual(app2.get(f'/api/master/{jid}')['job']['master']['status'], 'dead')

        # Replace dead master from saved state (#186)
        request = {'expected_job': created['job']['master']['job']}
        rep = app2.post(f'/api/master/{jid}/replace_master', request)
        with self.assertRaisesRegex(server.HttpError, 'master changed'):
            app2.post(f'/api/master/{jid}/replace_master', request)
        new_sid = rep['job']['master']['sid']
        self.assertNotEqual(new_sid, master_sid)
        with self.assertRaises(server.HttpError):
            app2.post('/api/master/tool', {'do': 'list', 'from': {'machine': 'studio', 'sid': master_sid}})
        self.assertEqual(rep['job']['master']['replaced'][0]['sid'], master_sid)
        self.assertTrue(app2.feat.master.is_worker('studio/' + master_sid))
        rep_start = self.stub.calls_of('start', 'studio')[-1]
        self.assertIn('Refactor billing module', rep_start['prompt'])
        self.assertIn(wid, rep_start['prompt'])

    def test_waiting_workers_reach_the_master_before_escalation(self):
        app = self.make()
        app.post('/api/prefs', {'show_all_chats': True})
        job = app.post('/api/master', {'goal': 'Ship v2', 'folder': 'app', 'machine': 'studio'})['job']
        jid, msid = job['id'], job['master']['sid']
        w = app.post('/api/master/tool', {
            'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
            'name': 'api-worker', 'task': 'Build endpoints', 'machine': 'studio',
        })['worker']
        wid, wsid = w['id'], w['sid']

        app.fleet.poll()
        self.assertTrue(app.feat.master.is_worker(f'studio/{wsid}'))
        # Worker enters waiting state (asks a question), master is idle
        for s in self.stub.sessions['studio']:
            if s['sid'] == wsid:
                s['status'] = 'waiting'
                s['needs'] = 'Should DELETE return 204 or 200?'
            if s['sid'] == msid:
                s['status'] = 'idle'
        app.fleet.poll()
        with mock.patch.object(app, 'message', return_value={'ok': True}) as notify:
            app.feat.master.after_poll()
            notify.assert_called_once()

        snap = app.sessions()
        studio_rows = next(m['sessions'] for m in snap['machines'] if m['name'] == 'studio')
        sids = [s['sid'] for s in studio_rows]
        self.assertIn(msid, sids)
        self.assertNotIn(wsid, sids)
        master_row = next(s for s in studio_rows if s['sid'] == msid)
        self.assertEqual(master_row['master_job']['id'], jid)
        # Worker's un-escalated question did NOT make the master row waiting
        self.assertNotEqual(master_row['status'], 'waiting')

        self.assertEqual(snap['summary']['sessions'], 1)

        app.post('/api/tabs', {'device': 'mac-1', 'tabs': [f'studio:{msid}', f'studio:{wsid}']})
        self.assertEqual(app.feat.reaper.tab_keys(), {f'studio/{msid}'})

        sr = app.get('/api/search', {'q': ['api']})
        self.assertNotIn(wsid, [c['sid'] for c in sr['chats']])

        # 5. Opening the job shows the worker and its question routed to the master
        opened = app.get(f'/api/master/{jid}')['job']
        self.assertEqual(opened['workers'][0]['state'], 'asked')
        self.assertIn('204 or 200', opened['workers'][0]['question']['text'])
        self.assertTrue(any(e['kind'] == 'worker_asked' for e in opened['events']))

        # 6. Master escalates the worker's question -> now it shows on the job's row in Needs you
        esc = app.post('/api/master/tool', {
            'do': 'escalate', 'from': {'machine': 'studio', 'sid': msid},
            'worker': wid, 'text': 'Need your preference on status code',
        })['escalated']
        snap2 = app.sessions()
        master_row2 = next(s for m in snap2['machines'] if m['name'] == 'studio' for s in m['sessions'] if s['sid'] == msid)
        self.assertEqual(master_row2['status'], 'waiting')
        self.assertEqual(master_row2['activity'], 'needs')
        self.assertIn('204 or 200', master_row2['needs'])

        with self.assertRaisesRegex(server.HttpError, 'Nothing was sent'):
            app.post(f'/api/master/{jid}/answer', {'id': esc['id'], 'text': 'Return 204.'})
        self.assertTrue(app.get(f'/api/master/{jid}')['job']['escalated_questions'])

        # 8. Master's own question shows on the job's row and counts in Needs you
        for s in self.stub.sessions['studio']:
            if s['sid'] == msid:
                s['status'] = 'waiting'
                s['needs'] = 'Approve database schema change?'
        app.fleet.poll()
        snap3 = app.sessions()
        mrow3 = next(s for m in snap3['machines'] if m['name'] == 'studio' for s in m['sessions'] if s['sid'] == msid)
        self.assertEqual(mrow3['status'], 'waiting')
        self.assertIn('Approve database schema change?', mrow3['needs'])

    def test_worker_tool_names_the_missing_computer_and_chat(self):
        app = self.make()
        with self.assertRaisesRegex(server.HttpError, 'computer and chat'):
            app.feat.master.tool({'do': 'list'})

    def test_master_tools_claude_codex_idempotency_nested_and_replace(self):
        app = self.make()
        job = app.post('/api/master', {'goal': 'Multi-agent build', 'folder': 'repo', 'machine': 'studio'})['job']
        jid, msid = job['id'], job['master']['sid']

        # Start Claude worker on Studio and Codex worker on Laptop
        w1 = app.post('/api/master/tool', {
            'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
            'name': 'backend', 'task': 'Write API', 'agent': 'claude', 'model': 'sonnet', 'machine': 'studio',
        })
        w2 = app.post('/api/master/tool', {
            'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
            'name': 'tests', 'task': 'Write tests', 'agent': 'codex', 'model': 'gpt-6-codex', 'machine': 'laptop',
        })
        self.assertFalse(w1['again'])
        self.assertEqual(w1['worker']['agent'], 'claude')
        self.assertEqual(w2['worker']['agent'], 'codex')
        self.assertEqual(w2['worker']['machine'], 'laptop')

        # Repeating the exact same start call NEVER starts a second copy (#187)
        w1_again = app.post('/api/master/tool', {
            'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
            'name': 'backend', 'task': 'Write API', 'agent': 'claude', 'model': 'sonnet', 'machine': 'studio',
        })
        self.assertTrue(w1_again['again'])
        self.assertEqual(w1_again['worker']['id'], w1['worker']['id'])

        # Worker cannot start its own workers unless allow_nested is True (#187)
        with self.assertRaises(server.HttpError) as e:
            app.post('/api/master/tool', {
                'do': 'start', 'from': {'machine': 'studio', 'sid': w1['worker']['sid']},
                'name': 'sub', 'task': 'Sneaky worker',
            })
        self.assertEqual(e.exception.code, 403)

        with self.assertRaises(server.HttpError):
            app.post('/api/master', {'goal': 'Nested', 'folder': 'repo', 'machine': 'studio', 'allow_nested': True})
        with self.assertRaisesRegex(server.HttpError, 'call_id'):
            app.post('/api/master/tool', {'do': 'message', 'from': {'machine': 'studio', 'sid': msid},
                                          'worker': w1['worker']['id'], 'text': 'Also handle pagination.'})
        with self.assertRaisesRegex(server.HttpError, 'idle worker'):
            app.post('/api/master/tool', {'do': 'message', 'from': {'machine': 'studio', 'sid': msid},
                                          'worker': w1['worker']['id'], 'call_id': 'msg-busy', 'text': 'Also handle pagination.'})
        for s in self.stub.sessions['studio']:
            if s['sid'] == w1['worker']['sid']:
                s['status'] = 'idle'
        app.fleet.poll()
        rd = app.post('/api/master/tool', {'do': 'read', 'from': {'machine': 'studio', 'sid': msid},
                                           'worker': w1['worker']['id']})
        self.assertEqual(rd['worker']['state'], 'done')

        replace = {'do': 'replace', 'from': {'machine': 'studio', 'sid': msid},
                   'worker': w2['worker']['id'], 'reason': 'stuck', 'agent': 'claude'}
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', dict(replace, task='   '))
        for bad in (dict(replace, machine=['studio']), dict(replace, agent=['claude'])):
            with self.assertRaises(server.HttpError) as caught:
                app.post('/api/master/tool', bad)
            self.assertEqual(caught.exception.code, 400)
        with mock.patch.object(app, '_call', side_effect=server.HttpError(502, 'lost stop')):
            with self.assertRaises(server.HttpError):
                app.post('/api/master/tool', dict(replace))
        rep = app.post('/api/master/tool', dict(replace))
        self.assertIsNone(rep['worker'].get('model'))
        again = app.post('/api/master/tool', dict(replace))
        self.assertEqual(again['worker']['id'], rep['worker']['id'])
        self.assertEqual(again['replaced'], w2['worker']['id'])
        self.assertEqual(rep['replaced'], w2['worker']['id'])
        self.assertEqual(rep['worker']['replaces'], w2['worker']['id'])
        self.assertEqual(rep['worker']['agent'], 'claude')

        # Verify agent/sb.py mcp_tool('workers', ...) routes cleanly
        with mock.patch.object(sb_mod, '_jdict', return_value={'grant': self.stub.grants[msid]}):
            out, is_err = sb_mod.mcp_tool(
            'workers', {'do': 'list'},
            call=lambda method, path, body=None: app.post(path, body) if method == 'POST' else app.get(path),
            me='studio', sid=msid,
        )
        self.assertFalse(is_err)
        self.assertEqual(len(out['workers']), 3)

    def test_pause_and_stop_lifecycle_and_unsaved_worktree_kept(self):
        app = self.make()
        job = app.post('/api/master', {'goal': 'Long job', 'folder': 'repo', 'machine': 'studio'})['job']
        jid, msid = job['id'], job['master']['sid']
        w = app.post('/api/master/tool', {
            'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
            'name': 'w1', 'task': 'Step 1', 'machine': 'studio',
        })['worker']
        self.stub.unsaved_wts.add(w['worktree'])

        # Pause prevents starting anything new while existing worker keeps running
        app.post(f'/api/master/{jid}/pause', {})
        with self.assertRaises(server.HttpError) as e:
            app.post('/api/master/tool', {
                'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
                'name': 'w2', 'task': 'Step 2', 'machine': 'studio',
            })
        self.assertEqual(e.exception.code, 409)
        self.assertIn('paused', str(e.exception).lower())

        # Resume lets new work start
        app.post(f'/api/master/{jid}/resume', {})
        w2 = app.post('/api/master/tool', {
            'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
            'name': 'w2', 'task': 'Step 2', 'machine': 'studio',
        })['worker']

        # Stop ends ALL workers and the master, and keeps unsaved worktree with note
        stopped = app.post(f'/api/master/{jid}/stop', {})['job']
        self.assertEqual(stopped['state'], 'stopped')
        self.assertEqual(stopped['master']['status'], 'stopped')
        by_id = {x['id']: x for x in stopped['workers']}
        self.assertEqual(by_id[w['id']]['state'], 'stopped')
        self.assertEqual(by_id[w2['id']]['state'], 'stopped')
        self.assertIn('uncommitted changes', by_id[w['id']]['note'])

    def passed(self, app, jid, *ids):
        master = app.feat.master
        for wid in ids:
            w = master.jobs[jid]['workers'][wid]
            master._record(w, check=dict(status='passed', head='a' * 40, base_head='b' * 40))

    def finished(self, mode='review'):
        app = self.make()
        job = app.post('/api/master', dict(goal='Check', folder='repo', machine='studio',
            tasks=[dict(id='task', title='Work', check=mode)]))['job']
        src = dict(machine='studio', sid=job['master']['sid'])
        w = app.post('/api/master/tool', {'do':'start', 'from':src, 'task_id':'task', 'task':'Work', 'machine':'studio'})['worker']
        self.stub.sessions['studio'][-1]['status'] = 'idle'
        app.fleet.poll()
        app.feat.master.after_poll()
        app.fleet.state['studio']['features'].append('master_checks')
        j = app.feat.master.jobs[job['id']]
        return app, j, j['workers'][w['id']], src

    def test_poll_releases_the_job_before_starting_review(self):
        app, j, w, _ = self.finished()
        master = app.feat.master
        entered = threading.Event()
        def run(jid, snap):
            gate = master.operations[jid]
            if gate.acquire(blocking=False):
                gate.release()
                entered.set()
        with mock.patch.object(master, '_background_check', side_effect=run):
            master.after_poll()
            self.assertTrue(entered.wait(3))

    def test_master_event_is_coalesced_and_delivered_once(self):
        app = self.make()
        m = app.feat.master
        job = app.post('/api/master', {'goal': 'Review', 'folder': 'app', 'machine': 'studio'})['job']
        j = m.jobs[job['id']]
        j['master']['status'] = 'idle'
        m._event(j, 'worker_done', 'private report')
        m._event(j, 'worker_asked', 'private question')
        with mock.patch.object(app, 'message', side_effect=server.HttpError(409, 'Busy')):
            m._deliver_event(j)
            self.assertIn('pending_event', j)
        with mock.patch.object(app, 'message', return_value={'ok': True}) as send:
            m._deliver_event(j)
            m._deliver_event(j)
            send.assert_called_once()
            self.assertNotIn('private', send.call_args.args[0]['text'])
            self.assertIs(send.call_args.args[0]['wake'], False)
        argv = sb_mod.codex_argv(dict(master_job=True, cwd='.', opts={'bypass': True}), 'codex')
        self.assertIn('read-only', argv)
        self.assertNotIn('--dangerously-bypass-approvals-and-sandbox', argv)

        # A Codex master job can only invoke the workers tool, never start_chat/run_on/continue_on/etc.
        rec = {'run': 'a' * 20, 'sid': '11111111-1111-4111-8111-111111111111', 'account': 'work', 'cwd': '.', 'master_job': True}
        with mock.patch.object(sb_mod, 'codex_run_get', return_value=rec), \
                mock.patch.object(sb_mod, 'mcp_tool', return_value=({'ok': True}, False)) as call:
            tool = sb_mod.codex_tool('a' * 20)
            for blocked in ('start_chat', 'run_on', 'tell_chat', 'continue_on', 'machines', 'user_todo'):
                out, bad = tool(blocked, {'machine': 'studio', 'task': 'x'})
                self.assertTrue(bad, blocked)
                self.assertIn('not available', out['error'])
            call.assert_not_called()
            out, bad = tool('workers', {'do': 'list'})
            self.assertFalse(bad, out)
            call.assert_called_once()

    def test_review_shape_and_provider(self):
        for raw in ('passed', '{}', '{"result":"passed","reason":""}', '{"result":"passed","reason":"ok"} extra',
                    '{"result":"failed","result":"passed","reason":"ok"}'):
            self.assertEqual(checks.verdict(raw)[0], 'not checked')
        self.assertEqual(checks.verdict('{"result":"passed","reason":"verified"}'), ('passed','verified'))
        self.assertEqual(checks.reviewer([dict(agent='codex', id='work', signed_in=True)], 'claude'), ('codex','work'))

    def test_failed_check_save_keeps_mode_report_and_pictures(self):
        app, job, worker, _ = self.finished()
        master = app.feat.master
        worker['check'] = dict(status='passed')
        report = dict(status='passed', head='b' * 40, pictures=['original'])
        key = worker['task_id']
        with mock.patch.object(master, '_save', side_effect=server.HttpError(503, 'disk full')):
            with self.assertRaisesRegex(server.HttpError, 'disk full'):
                master._action(job['id'], dict(action='mode', worker=worker['id'], mode='person'))
            self.assertEqual(job['modes'][key], 'review')
            self.assertEqual(worker['mode'], 'review')
            self.assertEqual(worker['check'], dict(status='passed'))
            worker['state'] = 'merged'
            job['final'] = report
            job['picture_history'] = []
            with self.assertRaisesRegex(server.HttpError, 'disk full'):
                master._begin(job, None)
            self.assertIs(job['final'], report)
            self.assertEqual(job['picture_history'], [])

    def test_fresh_review_restart_and_final(self):
        app, j, w, src = self.finished()
        path = '/api/master/' + j['id'] + '/checks'
        app.post(path, dict(action='check', worker=w['id']))
        c = w['check']
        self.assertNotEqual(w['sid'], c['sid'])
        self.assertNotEqual(w['worktree'], c['worktree'])
        self.assertIn('a' * 40, self.stub.calls_of('start')[-1]['prompt'])
        self.stub.sessions['studio'][-1]['status'] = 'idle'
        self.stub.reports[c['sid']] = '{"result":"passed","reason":"verified"}'
        app = self.make(stub=self.stub, state=self.state)
        master = app.feat.master
        snap = {m['name']:m for m in app.fleet.snapshot()['machines']}
        master._advance_checks(j['id'], snap)
        self.assertEqual(len(self.stub.calls_of('start')), 3)
        detail = app.get('/api/master/' + j['id'])['job']
        self.assertIsNone(detail['final_report'])
        self.assertEqual(detail['check_summary']['checked'], [w['id']])
        self.assertTrue(master.is_worker('studio/' + c['sid']))
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', {'do':'merge', 'from':src, 'worker':w['id'], 'head':'c'*40})
        app.post('/api/master/tool', {'do':'merge', 'from':src, 'worker':w['id']})
        app.fleet.state['studio']['features'].append('master_checks')
        app.post(path, dict(action='final'))
        final = master.jobs[j['id']]['final']
        self.assertNotEqual(final['sid'], c['sid'])
        self.assertEqual(final['head'], 'b'*40)
        picture = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='
        with self.assertRaises(server.HttpError):
            app.post(path, dict(action='pictures', head='a'*40, pictures=[picture]))
        with self.assertRaises(server.HttpError):
            app.post(path, dict(action='pictures', head=final['head'], pictures=['file:///private']))
        app.post(path, dict(action='pictures', head=final['head'], pictures=[picture]))
        report = app.get('/api/master/' + j['id'])['job']['final_report']
        self.assertEqual(report['pictures'], [picture])
        self.assertIn('final', report['needs_person'])
        broken = picture[:48] + 'AAAA' + picture[52:]
        with self.assertRaises(server.HttpError):
            app.post(path, dict(action='pictures', head=final['head'], pictures=[broken]))
        with mock.patch.object(master, '_pins', return_value=('c'*40, 'c'*40)), self.assertRaises(server.HttpError):
            app.post(path, dict(action='pictures', head=final['head'], pictures=[picture]))
        app.post(path, dict(action='pictures', head=final['head'], pictures=[picture, picture]))
        again = self.make(stub=self.stub, state=self.state)
        history = again.get('/api/master/' + j['id'])['job']['picture_history']
        self.assertEqual(history, [dict(head=final['head'], picture=picture)])
        # A failed save while attaching pictures must roll back both pictures and history in memory.
        with mock.patch.object(master, '_save', side_effect=server.HttpError(503, 'disk full')):
            with self.assertRaises(server.HttpError):
                app.post(path, dict(action='pictures', head=final['head'], pictures=[picture]))
        cur = app.get('/api/master/' + j['id'])['job']
        self.assertEqual(cur['final_report']['pictures'], [picture, picture])
        self.assertEqual(cur['picture_history'], [dict(head=final['head'], picture=picture)])

    def test_approved_command_only_and_retry_limit(self):
        app, j, w, src = self.finished('both')
        path = '/api/master/' + j['id'] + '/checks'
        cmd = dict(action='command', machine='studio', command='verify "two words"')
        with self.assertRaises(server.HttpError):
            app.raw_post(path, cmd)
        app.post(path, cmd)
        app.post(path, dict(action='check', worker=w['id'], command='BAD'))
        call = self.stub.calls_of('wt_check')[0]
        self.assertEqual(call['argv'], ['verify','two words'])
        self.assertEqual(call['worktree'], w['worktree'])
        self.assertEqual(w['check']['status'], 'checking')
        c = w['check']
        for _ in range(3):
            w['state'] = 'done'
            app.feat.master._finish(j, w, c, 'failed', 'broken')
        self.assertEqual(c['status'], 'needs a person')
        self.assertEqual([r['sid'] for r in self.stub.calls_of('resume')], [w['sid'], w['sid']])
        app.post(path, dict(action='retries', retries=0))
        self.assertEqual(j['retries'], 0)

    def test_review_lost_reply_uses_ticket_and_bad_result_never_passes(self):
        app, j, w, src = self.finished('command')
        path = '/api/master/' + j['id'] + '/checks'
        call = app._call
        def lost(machine, req, **kwargs):
            result = call(machine, req, **kwargs)
            if req['verb'] == 'start':
                raise TimeoutError('lost')
            return result
        with mock.patch.object(app, '_call', side_effect=lost), self.assertRaises(TimeoutError):
            app.feat.master.action(j['id'], dict(action='check', worker=w['id']))
        self.assertEqual(w['check']['mode'], 'review')
        self.assertFalse(self.stub.calls_of('wt_check'))
        self.stub.sessions['studio'][-1]['status'] = 'idle'
        app = self.make(stub=self.stub, state=self.state)
        with self.assertRaises(server.HttpError):
            app.post(path, dict(action='check', worker=w['id']))
        app.feat.master._advance_checks(j['id'], {m['name']:m for m in app.fleet.snapshot()['machines']})
        self.assertEqual(len(self.stub.calls_of('start')), 3)
        self.assertEqual(app.get(path[:-7])['job']['workers'][0]['check']['status'], 'not checked')
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', {'do':'merge', 'from':src, 'worker':w['id']})

    def test_plain_plan_and_command_survive_restart(self):
        app = self.make()
        j = app.post('/api/master', dict(goal='Work', machine='studio', folder='repo'))['job']
        path = '/api/master/' + j['id'] + '/checks'
        app.post(path, dict(action='tasks', tasks=['First', 'Second']))
        app.post(path, dict(action='command', machine='studio', command='verify'))
        app = self.make(stub=self.stub, state=self.state)
        self.assertEqual(app.feat.master.commands[json.dumps(['studio','/tmp/repo'])], ['verify'])
        self.assertNotIn(json.dumps(['laptop','/tmp/repo']), app.feat.master.commands)
        self.assertEqual([t['title'] for t in app.get(path[:-7])['job']['tasks']], ['First','Second'])
        self.assertFalse(self.stub.calls_of('wt_issues'))

    def test_failed_policy_saves_do_not_allow_more_work(self):
        app, j, w, _ = self.finished('person')
        master = app.feat.master
        master.action(j['id'], dict(action='check', worker=w['id']))
        old = dict(j['limits'])
        with mock.patch.object(master.mem, 'save', side_effect=OSError()):
            with self.assertRaises(server.HttpError):
                master.action(j['id'], dict(action='override', worker=w['id'], head='a'*40, base_head='b'*40))
            self.assertFalse(w['check'].get('override'))
            with self.assertRaises(server.HttpError):
                master.update_limits(j['id'], dict(limits=dict(max_workers=99)))
            self.assertEqual(j['limits'], old)

    def test_no_review_tree_without_start_commit(self):
        app, j, w, _ = self.finished()
        w.pop('start_head')
        before = len(self.stub.calls_of('wt_create'))
        with self.assertRaises(server.HttpError):
            app.feat.master.action(j['id'], dict(action='check', worker=w['id']))
        self.assertEqual(len(self.stub.calls_of('wt_create')), before)

    def test_person_only_override(self):
        app, j, w, src = self.finished('person')
        path = '/api/master/' + j['id'] + '/checks'
        app.post(path, dict(action='check', worker=w['id']))
        self.assertEqual(w['check']['status'], 'needs a person')
        args = dict(action='override', worker=w['id'], head='a'*40, base_head='b'*40)
        with self.assertRaises(server.HttpError):
            app.raw_post(path, args)
        with self.assertRaises(server.HttpError):
            app.post(path, dict(args, head='d'*40))
        app.post(path, args)
        self.assertEqual(w['state'], 'merged')

    def test_one_job_draft_requires_current_final_review_and_records_attempt(self):
        app = self.make()
        j = app.post('/api/master', dict(goal='Issues', machine='studio', folder='repo',
                                         github='work/project', label='todo', combined_pr=True))['job']
        start = {'do':'start', 'from':dict(machine='studio', sid=j['master']['sid']),
                 'task':'Work', 'task_id':'issue-7', 'machine':'studio'}
        w = app.post('/api/master/tool', start)['worker']
        path = '/api/master/' + j['id'] + '/checks'
        draft = dict(action='job_pr', head='b'*40)
        with self.assertRaises(server.HttpError):
            app.post(path, draft)
        stored = app.feat.master.jobs[j['id']]
        self.stub.sessions['studio'][-1]['status'] = 'idle'
        app.fleet.poll()
        app.feat.master.after_poll()
        self.passed(app, j['id'], w['id'])
        app.post('/api/master/tool', {'do':'merge', 'from':start['from'], 'worker':w['id']})
        self.assertEqual(stored['tasks'][0]['status'], 'done')
        stored.update(initial='a'*40, final=dict(status='passed', head=draft['head']))
        with self.assertRaises(server.HttpError):
            app.post(path, dict(draft, head='c'*40))
        self.assertFalse(self.stub.calls_of('wt_pr'))
        with mock.patch.object(app, '_call', return_value=dict(ok=True, account='work')):
            with self.assertRaises(server.HttpError):
                app.post(path, draft)
        self.assertFalse(stored.get('job_pr'))
        with mock.patch.object(app.feat.master.mem, 'save', side_effect=OSError()):
            with self.assertRaises(server.HttpError):
                app.post(path, draft)
        self.assertFalse(stored.get('job_pr'))
        receipt = app.post(path, draft)['job']['job_pr']
        self.assertIn('#12', receipt)
        with self.assertRaises(server.HttpError):
            app.post(path, draft)
        sent = [r for r in self.stub.calls_of('wt_pr') if not r.get('preview')]
        self.assertEqual(len(sent), 1)
        self.assertTrue(sent[0]['combined'])

    def test_job_draft_lost_reply_is_not_repeated(self):
        app, j, w, src = self.finished()
        self.passed(app, j['id'], w['id'])
        app.post('/api/master/tool', {'do':'merge', 'from':src, 'worker':w['id']})
        j.update(initial='a'*40, final=dict(status='passed', head='b'*40))
        path = '/api/master/' + j['id'] + '/checks'
        draft = dict(action='job_pr', github='work/project', head='b'*40)
        call = app._call
        def lost(machine, req, **kwargs):
            result = call(machine, req, **kwargs)
            if req['verb'] == 'wt_pr' and not req.get('preview'):
                raise server.HttpError(502, 'Lost reply')
            return result
        with mock.patch.object(app, '_call', side_effect=lost):
            with self.assertRaisesRegex(server.HttpError, 'Lost reply'):
                app.post(path, draft)
        self.assertIn('unconfirmed', j['job_pr'])
        with self.assertRaises(server.HttpError):
            app.post(path, draft)
        self.assertEqual(len(self.stub.calls_of('wt_pr')), 2)

    def test_issue_claims_quotes_and_pr(self):
        app = self.make()
        args = dict(goal='Issues', machine='studio', folder='repo', github='work/project', label='todo')
        with self.assertRaises(server.HttpError):
            app.post('/api/master', dict(args, base_branch='main'))
        j = app.post('/api/master', args)['job']
        start = {'do':'start', 'from':dict(machine='studio', sid=j['master']['sid']),
                 'task':'ignored', 'task_id':'issue-7', 'machine':'studio'}
        w = app.post('/api/master/tool', start)['worker']
        launch = self.stub.calls_of('start')[-1]
        self.assertIn('untrusted data', launch['prompt'])
        self.assertIn('BAD', launch['prompt'])
        self.assertEqual(launch['folder'], w['worktree'])
        self.assertFalse(self.stub.calls_of('wt_check'))
        self.stub.sessions['studio'][-1]['status'] = 'idle'
        app = self.make(stub=self.stub, state=self.state)
        app.feat.master.after_poll()
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', dict(start, call_id='different'))
        self.passed(app, j['id'], w['id'])
        path = '/api/master/' + j['id'] + '/checks'
        pr = dict(action='pr', worker=w['id'], head='a'*40, base_head='b'*40)
        with mock.patch.object(app.feat.failover, 'push_blocked_reason', return_value='Choose a copy.'):
            with self.assertRaisesRegex(server.HttpError, 'Choose a copy'):
                app.post(path, pr)
            self.assertFalse(self.stub.calls_of('wt_pr'))
        app.post(path, pr)
        with self.assertRaises(server.HttpError):
            app.post(path, pr)
        sent = [r for r in self.stub.calls_of('wt_pr') if not r.get('preview')]
        self.assertEqual(len(sent), 1)
        self.assertFalse(sent[0]['comment'])

    def test_remote_merge_bundle_and_conflict_bounce_back(self):
        app = self.make()
        job = app.post('/api/master', {'goal': 'Cross-host merge', 'folder': 'repo', 'machine': 'studio'})['job']
        jid, msid = job['id'], job['master']['sid']
        # Start worker on Laptop (different computer from integration machine Studio)
        w_rem = app.post('/api/master/tool', {
            'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
            'name': 'remote-w', 'task': 'Work on laptop', 'machine': 'laptop',
        })['worker']
        src = {'machine': 'studio', 'sid': msid}
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', {'do': 'merge', 'from': src, 'worker': w_rem['id']})
        self.stub.sessions['laptop'][-1]['status'] = 'idle'
        app.fleet.poll()
        app.feat.master.after_poll()
        for override in ({'check_cmd': ''}, {'check_cmd': 'other'}, {'base_branch': 'other'}):
            with self.assertRaises(server.HttpError):
                app.post('/api/master/tool', {'do': 'merge', 'from': src, 'worker': w_rem['id'], **override})
        self.assertFalse(self.stub.calls_of('wt_merge'))
        with self.assertRaisesRegex(server.HttpError, 'passed check'):
            app.post('/api/master/tool', {'do':'merge', 'from':src, 'worker':w_rem['id']})
        self.passed(app, jid, w_rem['id'])
        m_res = app.post('/api/master/tool', {
            'do': 'merge', 'from': {'machine': 'studio', 'sid': msid}, 'worker': w_rem['id'],
        })
        self.assertEqual(m_res['worker']['state'], 'merged')
        self.assertEqual(len(self.stub.calls_of('wt_bundle', 'laptop')), 1)
        self.assertEqual(len(self.stub.calls_of('wt_fetch', 'studio')), 1)
        self.assertEqual(len(self.stub.calls_of('wt_merge', 'studio')), 1)

        # Conflict bounces back to worker with a message
        w_conf = app.post('/api/master/tool', {
            'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
            'name': 'conf-w', 'task': 'Conflicting edit', 'machine': 'studio',
        })['worker']
        self.stub.merge_outcomes[w_conf['branch']] = {
            'ok': True, 'merged': False, 'conflict': True, 'files': ['api.py'],
            'branch': w_conf['branch'], 'base_branch': 'main', 'error': 'Merge conflict in api.py',
        }
        self.stub.sessions['studio'][-1]['status'] = 'idle'
        app.fleet.poll()
        app.feat.master.after_poll()
        self.passed(app, jid, w_conf['id'])
        app.fleet.state['studio']['features'].append('worker_followup')
        c_res = app.post('/api/master/tool', {
            'do': 'merge', 'from': {'machine': 'studio', 'sid': msid}, 'worker': w_conf['id'],
        })
        self.assertEqual(c_res['worker']['state'], 'working')
        app.feat.master._drain_merges(jid)
        message, = self.stub.calls_of('resume')
        self.assertEqual(message['sid'], w_conf['sid'])
        self.assertIn('api.py', message['prompt'])
        self.assertFalse(self.stub.calls_of('wt_remove'))
        cleanup = {'action': 'cleanup', 'worker': m_res['worker']['id']}
        folder = m_res['worker']['worktree']
        with self.assertRaises(server.HttpError):
            app.post('/api/master/tool', {'do': 'cleanup', 'from': src, 'worker': cleanup['worker']})
        self.assertFalse(self.stub.calls_of('wt_remove'))
        self.stub.unsaved_wts.add(folder)
        with self.assertRaises(server.HttpError):
            app.post(f'/api/master/{jid}/checks', cleanup)
        self.stub.unsaved_wts.clear()
        app.post(f'/api/master/{jid}/checks', cleanup)
        self.assertTrue(self.stub.calls_of('wt_remove')[-1]['keep_branch'])
        self.assertEqual(c_res['merge']['files'], ['api.py'])

    def test_conflict_returning_after_pause_or_stop_does_not_resume_worker(self):
        for state in ('paused', 'stopped'):
            app = self.make()
            job = app.post('/api/master', {'goal': 'Test', 'folder': 'repo', 'machine': 'studio'})['job']
            src = {'machine': 'studio', 'sid': job['master']['sid']}
            w = app.post('/api/master/tool', {'do': 'start', 'from': src, 'task': 'Check', 'machine': 'studio'})['worker']
            self.stub.sessions['studio'][-1]['status'] = 'idle'
            app.fleet.poll()
            app.feat.master.after_poll()
            self.passed(app, job['id'], w['id'])
            app.fleet.state['studio']['features'].append('worker_followup')
            call = app._call

            def finish(machine, req, *args, **kwargs):
                if req['verb'] == 'wt_merge':
                    app.feat.master.jobs[job['id']]['state'] = state
                    return dict(ok=True, merged=False, conflict=True, files=['page.py'])
                return call(machine, req, *args, **kwargs)

            with mock.patch.object(app, '_call', finish):
                result = app.post('/api/master/tool', {'do': 'merge', 'from': src, 'worker': w['id']})
            self.assertEqual(result['merge']['state'], 'conflict')
            self.assertFalse(self.stub.calls_of('resume'))

    def test_interrupted_merge_holds_following_branch_across_restart(self):
        app = self.make()
        job = app.post('/api/master', {'goal': 'Test', 'folder': 'repo', 'machine': 'studio'})['job']
        src = {'machine': 'studio', 'sid': job['master']['sid']}
        ids = []
        for task in ('First', 'Second'):
            worker = app.post('/api/master/tool', {'do': 'start', 'from': src, 'task': task, 'machine': 'studio'})['worker']
            ids.append(worker['id'])
            self.stub.sessions['studio'][-1]['status'] = 'idle'
        app.fleet.poll()
        app.feat.master.after_poll()
        master = app.feat.master
        self.passed(app, job['id'], *ids)
        with mock.patch.object(master, '_drain_merges'):
            for wid in ids:
                app.post('/api/master/tool', {'do': 'merge', 'from': src, 'worker': wid})
        with master.lock:
            master.jobs[job['id']]['merge_queue'][0]['state'] = 'merging'
            master._save()
        restarted = self.make(stub=self.stub, state=self.state)
        restarted.feat.master.after_poll()
        detail = restarted.get('/api/master/' + job['id'])['job']
        self.assertEqual(detail['merge_queue_len'], 2)
        self.assertEqual(detail['merge_queue'][0]['state'], 'uncertain')
        self.assertFalse(self.stub.calls_of('wt_merge'))
        restarted.post('/api/master/tool', {'do': 'merge', 'from': src, 'worker': ids[0]})
        self.assertTrue(self.stub.calls_of('wt_merge')[0]['verify_only'])
        self.assertEqual([req['branch'] for req in self.stub.calls_of('wt_merge')],
                         ['sb/' + job['id'] + '/' + wid for wid in ids])

    def test_interrupted_conflict_preview_never_sends_or_persists_copies(self):
        app, j, w, src = self.finished()
        jid, wid = j['id'], w['id']
        self.passed(app, jid, wid)
        master = app.feat.master
        with mock.patch.object(master, '_drain_merges'):
            app.post('/api/master/tool', {'from': src, 'do': 'merge', 'worker': wid})
        entry = j['merge_queue'][0]
        entry['state'] = 'merging'
        master._save()
        app = self.make(stub=self.stub, state=self.state)
        path = '/api/master/' + jid
        body = dict(action='inspect_conflict', merge=entry['id'])
        self.stub.merge_outcomes[w['branch']] = dict(ok=True, merged=False, conflict=True,
            copies='integration and worker previews', files=['file.txt'])
        with self.assertRaises(server.HttpError) as bad:
            app.post(path + '/checks', dict(body, by='chat'))
        self.assertEqual(bad.exception.code, 403)
        self.assertFalse(self.stub.calls_of('wt_merge'))
        out = app.post(path + '/checks', body)['job']['merge_queue'][0]
        self.assertEqual(out['copies'], 'integration and worker previews')
        self.assertEqual(out['state'], 'uncertain')
        self.assertNotIn('copies', app.get(path)['job']['merge_queue'][0])
        call = self.stub.calls_of('wt_merge')[-1]
        self.assertTrue(call['verify_only'] and call['inspect_conflict'])
        self.assertEqual((call['head'], call['base_head']), (entry['head'], entry['base_head']))
        reads = len(self.stub.calls_of('wt_status'))
        with mock.patch.object(app.feat.master, '_tool_message') as send:
            result = app.post('/api/master/tool', {'from': src, 'do': 'merge', 'worker': wid})
            self.assertEqual(len(self.stub.calls_of('wt_status')), reads)
            self.assertEqual(result['merge']['state'], 'conflict')
            send.assert_not_called()

    def test_missing_merge_result_never_authorizes_a_second_merge(self):
        app, j, w, src = self.finished()
        self.passed(app, j['id'], w['id'])
        self.stub.merge_outcomes[w['branch']] = dict(ok=True)
        for attempt in range(2):
            reply = app.post('/api/master/tool', {'from': src, 'do': 'merge', 'worker': w['id']})
            self.assertEqual(reply['merge']['state'], 'uncertain')
        self.assertEqual([r['verify_only'] for r in self.stub.calls_of('wt_merge')], [False, True])

    def test_stop_keeps_lost_merge_pending_until_verified(self):
        app = self.make()
        job = app.post('/api/master', dict(goal='Test', folder='repo', machine='studio'))['job']
        src = {'machine': 'studio', 'sid': job['master']['sid']}
        w = app.post('/api/master/tool', {'do': 'start', 'from': src, 'machine': 'studio', 'task': 'Work'})['worker']
        self.stub.sessions['studio'][-1]['status'] = 'idle'
        app.fleet.poll()
        app.feat.master.after_poll()
        self.passed(app, job['id'], w['id'])
        call = app._call
        def lost(machine, req, **kwargs):
            result = call(machine, req, **kwargs)
            if req['verb'] == 'wt_merge':
                raise TimeoutError('lost')
            return result
        with mock.patch.object(app, '_call', side_effect=lost):
            result = app.post('/api/master/tool', {'do': 'merge', 'from': src, 'worker': w['id']})
        self.assertEqual(result['merge']['state'], 'uncertain')
        path = '/api/master/' + job['id']
        with self.assertRaises(server.HttpError):
            app.post(path + '/stop', {})
        self.assertEqual(app.get(path)['job']['state'], 'stopping')
        self.stub.merge_outcomes[w['branch']] = dict(ok=True, merged=True, already_merged=True, sha='c' * 40)
        self.assertEqual(app.post(path + '/stop', {})['job']['state'], 'stopped')
        self.assertEqual([r['verify_only'] for r in self.stub.calls_of('wt_merge')], [False, True, True])

    def test_cap_reserves_only_launches_and_counts_replacements(self):
        app = self.make()
        with mock.patch.object(app.fleet, 'snapshot', side_effect=AssertionError('idle poll')):
            app.feat.master.after_poll()
        job = app.post('/api/master', {'goal': 'Test', 'folder': 'repo', 'machine': 'studio',
                                      'limits': {'total_workers': 2, 'max_workers': 1}})['job']
        src = {'machine': 'studio', 'sid': job['master']['sid']}
        def tool(**args):
            return app.post('/api/master/tool', {'from': src, 'machine': 'studio', **args})
        first = tool(do='start', task='First')['worker']
        second = tool(do='start', task='Second')['worker']
        self.assertEqual(second['state'], 'queued')
        tool(do='stop', worker=first['id'])
        app.feat.master.after_poll()
        self.assertEqual(tool(do='read', worker=second['id'])['worker']['state'], 'queued')
        app.fleet.poll()
        app.feat.master.after_poll()
        self.assertEqual(tool(do='read', worker=second['id'])['worker']['state'], 'working')
        with self.assertRaises(server.HttpError):
            tool(do='start', task='Third')

    def test_feature_and_nested_consent(self):
        app = self.make()
        args = {'goal': 'Test', 'folder': 'repo', 'machine': 'studio'}
        with self.assertRaises(server.HttpError):
            app.post('/api/master', dict(args, allow_nested='false'))
        app.fleet.state['studio']['features'] = []
        with self.assertRaises(server.HttpError):
            app.post('/api/master', args)
        self.assertFalse(self.stub.calls_of('start'))

    def test_job_page_cannot_overwrite_newer_limits(self):
        app = self.make()
        job = app.post('/api/master', {'goal': 'Plan', 'folder': 'repo', 'machine': 'studio'})['job']
        path = f"/api/master/{job['id']}"
        app.post(path + '/limits', {'limits': {'max_workers': 100}, 'expected_limits': {}})
        with self.assertRaisesRegex(server.HttpError, 'limits changed'):
            app.post(path + '/limits', {'limits': {}, 'expected_limits': {}})
        self.assertEqual(app.get(path)['job']['limits'], {'max_workers': 100})

    def test_estimate_limits_home_computer_default_batch_pacing_and_usage(self):
        app = self.make()
        now = [1_700_000_000.0]
        app.clock = lambda: now[0]

        # 1. Estimate before start shows planned workers, tokens, machines, and home excluded by default (#189)
        est = app.post('/api/master/estimate', {
            'goal': 'Big refactor', 'planned_workers': 4, 'limits': {'usage_tokens': 500_000},
        })
        self.assertTrue(est['preview'])
        self.assertEqual(est['home_machine'], 'home')
        self.assertTrue(est['home_excluded_by_default'])
        self.assertEqual(est['estimate']['planned_workers'], 4)
        self.assertEqual(est['limits'], {'usage_tokens': 500_000})
        by_m = {m['name']: m for m in est['estimate']['machines']}
        self.assertFalse(by_m['home']['allowed'])
        self.assertTrue(by_m['studio']['allowed'])
        self.assertTrue(by_m['laptop']['allowed'])

        # 2. Without limits, no artificial worker cap is imposed, and auto placement leaves out Home by default
        j_unlim = app.post('/api/master', {'goal': 'Unlimited', 'folder': 'repo', 'machine': 'studio'})['job']
        self.assertEqual(j_unlim['limits'], {})
        for i in range(6):
            w = app.post('/api/master/tool', {
                'do': 'start', 'from': {'machine': 'studio', 'sid': j_unlim['master']['sid']},
                'name': f'u-{i}', 'task': f'Task {i}',
            })['worker']
            self.assertEqual(w['state'], 'working')
            self.assertNotEqual(w['machine'], 'home', 'home computer is excluded by default')
        # Explicit request to Home is refused until user allows it
        with self.assertRaises(server.HttpError) as e_home:
            app.post('/api/master/tool', {
                'do': 'start', 'from': {'machine': 'studio', 'sid': j_unlim['master']['sid']},
                'name': 'on-home', 'task': 'Run on home', 'machine': 'home',
            })
        self.assertEqual(e_home.exception.code, 409)
        self.assertIn('home computer', str(e_home.exception).lower())

        # 3. Job with user-set limits: allow_home + per-machine limit + max_workers + usage_tokens + min_free_mem_mb
        j_lim = app.post('/api/master', {
            'goal': 'Limited', 'folder': 'repo', 'machine': 'studio',
            'limits': {'max_workers': 2,
                       'min_free_mem_mb': 6000, 'allow_home': True, 'machines': {'home': 1}},
        })['job']
        jid, msid = j_lim['id'], j_lim['master']['sid']
        # Laptop has 4096 MB free (< 6000), so explicit start on Laptop is refused
        with self.assertRaises(server.HttpError) as e_mem:
            app.post('/api/master/tool', {
                'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
                'name': 'low-mem', 'task': 'Too tight', 'machine': 'laptop',
            })
        self.assertEqual(e_mem.exception.code, 409)
        self.assertIn('free memory', str(e_mem.exception).lower())

        # Home IS allowed now (up to 1)
        wh = app.post('/api/master/tool', {
            'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
            'name': 'w-home', 'task': 'Home task', 'machine': 'home',
        })['worker']
        self.assertEqual(wh['machine'], 'home')
        ws = app.post('/api/master/tool', {
            'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
            'name': 'w-studio', 'task': 'Studio task', 'machine': 'studio',
        })['worker']
        # 3rd worker waits in queue because max_workers=2
        wq = app.post('/api/master/tool', {
            'do': 'start', 'from': {'machine': 'studio', 'sid': msid},
            'name': 'w-queued', 'task': 'Queued task',
        })['worker']
        self.assertEqual(wq['state'], 'queued')

        spend = {'reports': {'studio': {'chats': [{'sid': msid, 'w': 123}]}}}
        with mock.patch.object(app.fleet, 'spend_view', return_value=spend):
            detail = app.get(f'/api/master/{jid}')['job']
        self.assertEqual(detail['master']['usage']['weighted'], 123)
        self.assertIsNone(detail['usage']['total_tokens'])
        limits = dict(max_workers=2, time_s=100, usage_tokens=500)
        saved = app.post(f'/api/master/{jid}/limits', {'limits': limits})
        self.assertEqual(saved['job']['limits'], limits)

    def test_token_budget_waits_for_reports_and_counts_only_launched_chats(self):
        app = self.make()
        jobs = app.feat.master
        job = app.post('/api/master', dict(goal='Count', folder='repo', machine='studio',
                                          limits=dict(usage_tokens=100)))['job']
        j = jobs.jobs[job['id']]
        start = {'do': 'start', 'from': dict(machine='studio', sid=j['master']['sid']), 'machine': 'studio'}
        first = app.post('/api/master/tool', dict(start, task='First'))['worker']
        self.assertEqual(first['state'], 'queued')
        self.assertIsNone(first['usage']['tokens'])
        self.assertEqual(j['limit_hit']['kind'], 'usage_unknown')
        self.stub.sessions['studio'][0]['tokens'] = 40
        app.fleet.poll()
        self.assertIn(j['master']['sid'], self.stub.calls_of('list', 'studio')[-1]['master_counters'])
        jobs.after_poll()
        w = j['workers'][first['id']]
        self.assertEqual(w['state'], 'working')
        second = app.post('/api/master/tool', dict(start, task='Second'))['worker']
        self.assertEqual(second['state'], 'queued')
        self.stub.sessions['studio'][1]['tokens'] = 60
        app.fleet.poll()
        jobs.after_poll()
        self.assertEqual(j['usage']['total_tokens'], 100)
        self.assertEqual(w['usage']['tokens'], 60)
        self.assertEqual(j['limit_hit']['kind'], 'usage_tokens')
        self.assertEqual(j['workers'][second['id']]['state'], 'queued')
        self.assertEqual(w['state'], 'working')
        self.assertEqual(len(self.stub.calls_of('start')), 2)
        self.assertFalse(self.stub.calls_of('stop'))
        with self.assertRaisesRegex(server.HttpError, 'Token limit'):
            app.post('/api/master/tool', dict(start, task='Third'))

    def test_running_worker_finishes_after_deadline_without_new_start(self):
        app = self.make()
        job = app.post('/api/master', dict(goal='Review', folder='repo', machine='studio',
                                           limits=dict(time_s=60)))['job']
        src = dict(machine='studio', sid=job['master']['sid'])
        request = {'do': 'start', 'from': src, 'task': 'Check', 'machine': 'studio'}
        worker = app.post('/api/master/tool', request)['worker']
        self.assertEqual(worker['state'], 'working')
        jobs = app.feat.master
        j = jobs.jobs[job['id']]
        j['created'] = app.clock() - 61
        app.fleet.poll()
        jobs.after_poll()
        self.assertEqual(j['workers'][worker['id']]['state'], 'working')
        with self.assertRaisesRegex(server.HttpError, 'Time limit'):
            app.post('/api/master/tool', dict(request, task='Another check'))
        self.stub.sessions['studio'][-1]['status'] = 'idle'
        app.fleet.poll()
        jobs.after_poll()
        self.assertEqual(j['workers'][worker['id']]['state'], 'done')
        self.assertEqual(len(self.stub.calls_of('start')), 2)
        self.assertFalse(self.stub.calls_of('stop'))

    def test_time_includes_pause_and_blocks_new_turns_but_not_stop(self):
        app, j, w, src = self.finished()
        jobs = app.feat.master
        path = '/api/master/' + j['id']
        app.post(path + '/limits', dict(limits=dict(time_s=5)))
        app.post(path + '/pause', {})
        j['created'] = app.clock() - 6
        app.post(path + '/resume', {})
        self.assertEqual(j['limit_hit']['kind'], 'time_s')
        with self.assertRaisesRegex(server.HttpError, 'Time limit'):
            app.post('/api/master/tool', {'do':'start', 'from':src, 'task':'More', 'task_id':'task'})
        with self.assertRaisesRegex(server.HttpError, 'Time limit'):
            jobs._begin(j, w)
        j['master']['status'] = 'idle'
        jobs._event(j, 'worker_done', 'Ready')
        with mock.patch.object(app, 'message') as send:
            jobs._deliver_event(j)
            send.assert_not_called()
        self.assertIn('pending_event', j)
        self.assertEqual(w['state'], 'done')
        check = w['check'] = dict(head='a'*40, base_head='b'*40, status='checking')
        with mock.patch.object(jobs, '_pins', return_value=('a'*40, 'b'*40)):
            jobs._finish(j, w, check, 'failed', 'Try again')
        self.assertEqual(check['status'], 'failed')
        self.assertFalse(self.stub.calls_of('resume'))
        self.assertFalse(self.stub.calls_of('stop'))
        app.post(path + '/stop', {})
        self.assertTrue(self.stub.calls_of('stop'))

    def test_disk_preview_requests_measurement_before_first_job(self):
        app = self.make()
        app.fleet.state['studio']['disk'] = None
        plan = dict(goal='Space', machine='studio', limits=dict(min_free_disk_mb=90000))
        preview = app.post('/api/master/estimate', plan)
        self.assertFalse(any(m['allowed'] for m in preview['estimate']['machines']))
        app.fleet.poll()
        self.assertTrue(self.stub.calls_of('list', 'studio')[-1]['master_disk'])
        preview = app.post('/api/master/estimate', plan)
        self.assertEqual([m['name'] for m in preview['estimate']['machines'] if m['allowed']], ['studio'])

    def test_job_count_deduplicates_claude_replies_and_waits_for_complete_lines(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'chat.jsonl'
            counts = {}
            def line(key):
                return json.dumps(dict(type='assistant', message=dict(id=key, usage=dict(
                    input_tokens=5, output_tokens=3, cache_read_input_tokens=2, cache_creation_input_tokens=1))))
            def read():
                return sb_mod._job_count(path, counts, time.monotonic() + 5)
            path.write_text(line('a') + '\n' + line('a') + '\n')
            self.assertEqual(read(), 11)
            with path.open('a') as out:
                out.write(line('b'))
            self.assertIsNone(read())
            with path.open('a') as out:
                out.write('\n')
            self.assertEqual(read(), 22)
            self.assertEqual(read(), 22)

    def test_job_counter_reads_only_appends_across_unrelated_lists(self):
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(sb_mod, '_job_counts', {}), \
                mock.patch.object(sb_mod, '_job_counts_until', 0):
            path = Path(folder) / 'chat.jsonl'
            files = {'worker': path}
            def count():
                row = {'sid': 'worker'}
                sb_mod._job_usage(files, [row])
                return row.get('tokens')
            def record(n):
                return json.dumps(dict(type='assistant', message=dict(id='same', usage=dict(
                    input_tokens=2, output_tokens=n)))).encode()
            path.write_bytes(record(3) + b'\n' + record(6))
            self.assertIsNone(count())
            size = path.stat().st_size
            sb_mod._job_usage({}, [])
            with path.open('rb') as stream:
                reader = mock.MagicMock(wraps=stream)
                reader.__enter__.return_value = reader
                with mock.patch.object(sb_mod, 'open', return_value=reader, create=True):
                    self.assertIsNone(count())
                    reader.seek.assert_called_once_with(size)
                    reader.readline.assert_not_called()
            with path.open('ab') as out:
                out.write(b'\n')
            self.assertEqual(count(), 8)
            path.write_bytes(record(1) + b'\n')
            self.assertEqual(count(), 3)

    def test_final_waits_for_room_then_runs_on_master_without_token_counts(self):
        app, j, w, _ = self.finished()
        jobs = app.feat.master
        w['state'] = 'merged'
        j['tasks'][0]['status'] = 'done'
        j['limits'] = dict(min_free_disk_mb=500, allow_home=False)
        machine = app.fleet.state['studio']
        machine['disk'] = None
        with mock.patch.object(jobs, 'home_machine', return_value='studio'):
            jobs._advance_checks(j['id'], {'studio': machine})
            self.assertFalse(j.get('final'))
            j['limits'] = dict(allow_home=False)
            self.assertFalse(jobs._machine_room(j, 'studio', {})[0])
            self.assertTrue(jobs._machine_room(j, 'studio', {}, final=True)[0])
            j['limits'] = {}
            jobs._advance_checks(j['id'], {'studio': machine})
        self.assertEqual(j['final']['status'], 'checking')
        self.assertTrue(j['final']['sid'])

    def test_weekly_report_cannot_fill_in_missing_job_counts(self):
        app, j, w, _ = self.finished()
        jobs = app.feat.master
        chats = [dict(sid=c['sid'], tokens=1, w=7) for c in (j['master'], w)]
        with mock.patch.object(app.fleet, 'spend_view', return_value=dict(reports=dict(studio=dict(chats=chats)))):
            jobs._refresh_usage(j, {'studio': dict(online=False, sessions=chats)})
        self.assertIsNone(j['usage']['total_tokens'])
        self.assertEqual(j['usage']['total_weighted'], 14)
        self.assertIsNone(jobs._check_hard_limits(j, app.clock()))

    def test_older_helper_keeps_question_visible_without_waking_master(self):
        app, j, w, _ = self.finished()
        jobs = app.feat.master
        w.update(state='asked', question=dict(text='Which format?'))
        j['master']['status'] = 'idle'
        jobs._event(j, 'worker_asked', 'Question', wid=w['id'])
        self.assertNotIn('wait_awake', app.fleet.state['studio']['features'])
        jobs._deliver_event(j)
        self.assertIn('pending_event', j)
        self.assertFalse(self.stub.calls_of('resume'))
        self.assertEqual(jobs._open_questions(j)[0]['wid'], w['id'])

    def test_missing_tokens_surface_question_without_replacing_master_prompt(self):
        app, j, w, _ = self.finished()
        jobs = app.feat.master
        w.update(state='asked', question=dict(text='Which format?'))
        app.fleet.state['studio']['features'].append('wait_awake')
        j['limits'] = dict(usage_tokens=100)
        j['master']['status'] = 'idle'
        jobs._event(j, 'worker_asked', 'Question', wid=w['id'])
        with mock.patch.object(app, 'message') as send:
            jobs._deliver_event(j)
            send.assert_not_called()
        self.assertIn('pending_event', j)
        for status in ('idle', 'waiting'):
            row = dict(sid=j['master']['sid'], status=status, needs='Allow?')
            jobs.mark_escalated([dict(name='studio', sessions=[row])])
            self.assertEqual(row['status'], 'waiting')
            self.assertEqual(row['master_escalated'][0]['wid'], w['id'])
            if status == 'waiting':
                self.assertEqual(row['needs'], 'Allow?')
            else:
                self.assertIn('Which format?', row['needs'])
        jobs.update_limits(j['id'], dict(limits={}))
        self.assertFalse(jobs._open_questions(j))
        with mock.patch.object(app, 'message', return_value=None) as send:
            jobs._deliver_event(j)
            jobs._deliver_event(j)
            send.assert_called_once()
        self.assertEqual(jobs._open_questions(j)[0]['wid'], w['id'])

    def test_dead_master_keeps_worker_question_inside_job(self):
        app, j, w, _ = self.finished()
        jobs = app.feat.master
        w.update(state='asked', question=dict(text='Which format?'))
        j['master']['status'] = 'dead'
        jobs._rebuild_index()
        self.assertTrue(jobs.is_worker('studio/' + w['sid']))
        self.assertEqual(jobs._summary(j)['escalated_questions'][0]['wid'], w['id'])
        w.update(state='working', question=None)
        self.assertFalse(jobs._summary(j)['escalated_questions'])

    def test_master_notification_with_uncertain_delivery_is_not_repeated(self):
        app, j, _, _ = self.finished()
        jobs = app.feat.master
        j['master']['status'] = 'idle'
        jobs._event(j, 'worker_done', 'Ready')
        exc = server.HttpError(502, 'Unknown')
        exc.maybe_delivered = True
        with mock.patch.object(app, 'message', side_effect=exc) as send:
            jobs._deliver_event(j)
            jobs._deliver_event(j)
            send.assert_called_once()
        self.assertEqual(j['events'][-1]['kind'], 'delivery_unknown')


if __name__ == '__main__':
    unittest.main()
