"""Tests for safe workspace snapshot and worktree apply (#224)."""
import base64
import hashlib
import json
from types import SimpleNamespace
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'agent'))
import sb  # noqa: E402


def _git(cwd, *args, env=None):
    e = {k: v for k, v in os.environ.items() if not k.upper().startswith('GIT_')}
    e.update(
        GIT_AUTHOR_NAME='Test', GIT_AUTHOR_EMAIL='test@example.com',
        GIT_COMMITTER_NAME='Test', GIT_COMMITTER_EMAIL='test@example.com',
        GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull,
    )
    if env:
        e.update(env)
    r = subprocess.run(['git', *args], cwd=str(cwd), env=e, capture_output=True, text=True)
    if r.returncode != 0:
        if args[0] in ('push', 'clone'):
            from tests.helpers import check_shell_denial
            check_shell_denial(r, 'the Git shell')
        raise RuntimeError(f'git {args} failed ({r.returncode}): {r.stderr}')
    return r.stdout


def _tree_digest(root):
    """Snapshot of all files and metadata under `root` (including .git) to prove byte-identical non-mutation."""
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


class WorkspaceSnapshotTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-ws-test-')).resolve()
        self.home = self.tmp / 'home'
        self.claude_dir = self.home / 'Claude'
        self.sb_home = self.home / '.switchboard'
        self.claude_dir.mkdir(parents=True)
        self.sb_home.mkdir(parents=True)
        self._old_sb_home = sb.SB_HOME
        self._old_env = {k: os.environ.get(k) for k in ('HOME', 'SWITCHBOARD_HUB_URL', 'SWITCHBOARD_NODE_CONTROL')}
        os.environ['HOME'] = str(self.home)
        os.environ['SWITCHBOARD_HUB_URL'] = 'http://127.0.0.1:1'
        os.environ['SWITCHBOARD_NODE_CONTROL'] = '127.0.0.1:1'
        sb.SB_HOME = self.sb_home
        self._patches = [
            mock.patch.object(sb, 'machine_root', return_value=self.claude_dir),
            mock.patch.object(sb, 'user_home', return_value=self.home),
            mock.patch.object(sb, 'look_root', return_value=self.claude_dir),
        ]
        for p in self._patches:
            p.start()

    def tearDown(self):
        for p in reversed(self._patches):
            p.stop()
        sb.SB_HOME = self._old_sb_home
        for k, v in self._old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _make_pair(self, name='app'):
        """Create a shared bare remote and two clones: src (Laptop) and dst (Studio)."""
        origin = self.tmp / f'{name}-origin.git'
        origin.mkdir()
        _git(origin, 'init', '--bare', '-b', 'main')
        src = self.claude_dir / f'{name}-src'
        src.mkdir()
        _git(src, 'init', '-b', 'main')
        _git(src, 'remote', 'add', 'origin', str(origin))
        (src / 'README.md').write_text('hello\n', encoding='utf-8')
        (src / 'keep.txt').write_text('base\n', encoding='utf-8')
        (src / 'del_staged.txt').write_text('gone staged\n', encoding='utf-8')
        (src / 'del_unstaged.txt').write_text('gone unstaged\n', encoding='utf-8')
        (src / 'both.txt').write_text('v0\n', encoding='utf-8')
        (src / 'crlf.txt').write_bytes(b'line1\r\nline2\r\n')
        (src / '.gitignore').write_text('build/\n*.cache\n.env\n', encoding='utf-8')
        _git(src, 'add', '.')
        _git(src, 'commit', '-m', 'initial')
        _git(src, 'push', '-u', 'origin', 'main')

        dst = self.claude_dir / f'{name}-dst'
        _git(self.claude_dir, 'clone', str(origin), str(dst))
        return src, dst, origin

    def _rpc(self, verb, **req):
        return sb.rpc({'verb': verb, **req}, 0)

    def test_windows_edit_keeps_the_index_executable_bit(self):
        path = self.tmp / 'run.cmd'
        path.write_bytes(b'edited')
        git = sb._Git.__new__(sb._Git)
        git.own, git.env, git.cut = self.tmp, {}, False
        git.run = mock.Mock()
        with mock.patch.object(sb, 'IS_WIN', True):
            for mode, length, disk_mode in [('100755', 40, 0o644), ('100644', 64, 0o755)]:
                git.run.return_value = (0, mode.encode() + b' ' + b'a' * length + b' 0\trun.cmd\0', '')
                git._index(keep_modes=True)
                with mock.patch.object(sb.os, 'lstat', return_value=SimpleNamespace(
                        st_mode=stat.S_IFREG | disk_mode, st_size=6)):
                    result = sb._ws_file_mode_and_bytes(self.tmp, path.name, 100, git)
                self.assertEqual(result, (mode, b'edited', False, None))
            for meta in (b'', b'100755 bad 0', b'100755 ' + b'a' * 40 + b' 1', b'120000 ' + b'a' * 40 + b' 0'):
                git.run.return_value = (0, meta + b'\trun.cmd\0', '')
                git._index(keep_modes=True)
                with self.assertRaises(sb.RpcError):
                    sb._ws_file_mode_and_bytes(self.tmp, path.name, 100, git)
            self.assertEqual(sb._ws_file_mode_and_bytes(self.tmp, path.name, 100)[1], b'edited')

    def test_drop_leaves_replaced_folder_alone(self):
        from tests.helpers import fixture_symlink
        root = sb._snap_root()
        root.mkdir(parents=True, exist_ok=True)
        target = self.claude_dir / 'keep'
        target.mkdir()
        fixture_symlink(target, root / 's-123456789abc', target_is_directory=True)
        self.assertFalse(self._rpc('ws_drop', snap_id='s-123456789abc')['ok'])
        self.assertTrue(target.is_dir())

    def test_old_command_checkout_must_be_clean_and_pushed(self):
        src, dst, _ = self._make_pair('aged')
        snap = self._rpc('ws_snapshot', folder=src.name)
        applied = self._rpc('ws_apply', folder=dst.name, **{k: snap[k] for k in (
            'snap_id', 'bundle_b64', 'ignored_b64', 'repo', 'branch', 'head', 'detached', 'unborn', 'manifest')})
        self.assertTrue(applied['ok'], applied)
        wt = Path(applied['path'])
        run = sb._runs_root() / 'r-000000000001'
        run.mkdir(parents=True)
        (run / 'meta.json').write_text(json.dumps(dict(snap_id=snap['snap_id'], done=True, ended_at=1, cwd=str(wt))))
        repo = SimpleNamespace(top=dst, gdir=dst / '.git', exe=sb._git_exe())
        later = sb.time.time() + 31 * 86400
        sb._tidy_snapshots(repo, later)
        self.assertTrue(wt.exists(), 'old records cannot confirm that writers exited')
        (run / 'meta.json').write_text(json.dumps(dict(snap_id=snap['snap_id'], done=True, keep_work=False,
                                                        ended_at=1, cwd=str(wt))))
        for name in ('new', 'private.cache'):
            (wt / name).write_text('keep')
            sb._tidy_snapshots(repo, later)
            self.assertTrue((wt / name).exists())
            (wt / name).unlink()
        sb._tidy_snapshots(repo, later)
        self.assertFalse(wt.exists())

    def test_old_unpushed_command_checkout_stays(self):
        src, dst, _ = self._make_pair('aged')
        snap = self._rpc('ws_snapshot', folder=src.name)
        applied = self._rpc('ws_apply', folder=dst.name, **{k: snap[k] for k in (
            'snap_id', 'bundle_b64', 'ignored_b64', 'repo', 'branch', 'head', 'detached', 'unborn', 'manifest')})
        self.assertTrue(applied['ok'], applied)
        wt = Path(applied['path'])
        run = sb._runs_root() / 'r-000000000001'
        run.mkdir(parents=True)
        repo = SimpleNamespace(top=dst, gdir=dst / '.git', exe=sb._git_exe())
        later = sb.time.time() + 31 * 86400
        (run / 'meta.json').write_text(json.dumps(dict(snap_id=snap['snap_id'], done=True, keep_work=False,
                                                        ended_at=1, cwd=str(wt))))
        _git(wt, 'commit', '--allow-empty', '-m', 'local')
        sb._tidy_snapshots(repo, later)
        self.assertTrue(wt.exists())
        _git(wt, 'checkout', '--detach', snap['head'])
        sb._tidy_snapshots(repo, later)
        self.assertTrue(wt.exists())

    def test_prepare_first_copy_preserves_head_and_checks_portable_plan(self):
        src, _, _ = self._make_pair('prepare')
        (src / 'package-lock.json').write_bytes(b'{}')
        plan = sb.project_prep_plan({'folder': src.name, 'copy_plan': True})
        snap = self._rpc('ws_snapshot', folder=src.name)
        self.assertTrue(snap['ok'], snap)
        copy = self._rpc('ws_apply', standalone=True, **snap)
        self.assertTrue(copy['ok'], copy)
        target = Path(copy['path'])
        self.assertEqual(_git(target, 'rev-parse', 'HEAD'), _git(src, 'rev-parse', 'HEAD'))
        req = {'folder': copy['folder'], 'copy_plan': True}
        self.assertEqual(sb.project_prep_plan(req)['plan_hash'], plan['plan_hash'])
        (target / 'package-lock.json').write_bytes(b'changed')
        res = sb.project_prep_run(dict(req, plan_hash=plan['plan_hash'],
                                       approved_commands=[s['command'] for s in plan['steps']]))
        self.assertEqual(res['need'], 'replan')

    def test_reply_save_allows_push_and_only_moving_and_reconnecting_install_hooks(self):
        src, dst, _ = self._make_pair('reply')
        token = 'a' * 32
        (src / 'keep.txt').write_text('updated')
        (src / '.env').write_text('private')
        have = self._rpc('ws_have', folder='reply-dst')['have']
        (src / 'local.txt').write_text('only here')
        _git(src, 'add', 'local.txt')
        _git(src, 'commit', '-m', 'unpublished')
        snap = self._rpc('ws_snapshot', folder='reply-src', checkpoint=True, have=have)
        hook = src / '.git/hooks/pre-push'
        self.assertFalse(hook.exists())
        self.assertFalse(list((src / '.git').glob('switchboard-carry-*')))
        _git(src, 'push', 'origin', 'HEAD:refs/heads/saving')
        _git(src, 'push', 'origin', 'HEAD:refs/heads/another-chat')
        self.assertTrue(snap['incremental'])
        self.assertNotIn('.env', snap['manifest']['files'])
        applied = self._rpc('ws_apply', folder='reply-dst', guard=token, **{k: snap[k] for k in
                            ('snap_id', 'bundle_b64', 'manifest', 'repo', 'head', 'branch')})
        work = Path(applied['path'])
        self.assertEqual((work / 'keep.txt').read_text(), 'updated')
        self.assertEqual((work / 'local.txt').read_text(), 'only here')
        self.assertTrue(applied['paused'])
        self.assertFalse(_git(dst, 'for-each-ref', 'refs/switchboard/snap').strip())
        unrelated = dst / '.git/switchboard-carry-notes'
        unrelated.touch()
        _git(src, 'push', 'origin', 'HEAD:refs/heads/before-reconnect')
        guard = self._rpc('ws_guard', folder='reply-src', guard=token)
        self.assertTrue(guard['paused'])
        self.assertEqual(guard['folder'], 'reply-src')
        for path in (src, work):
            with self.assertRaisesRegex(RuntimeError, 'paused pushes'):
                _git(path, 'push', 'origin', 'HEAD:refs/heads/guarded')
        _git(dst, 'push', 'origin', 'HEAD:refs/heads/other')
        self._rpc('ws_guard', folder=applied['folder'], guard=token, release=True)
        _git(work, 'push', 'origin', 'HEAD:refs/heads/selected')
        self.assertFalse((dst / '.git/hooks/pre-push').exists())
        self.assertTrue(unrelated.exists())
        self.assertIn(b'Release push guard', hook.read_bytes())
        second = 'b' * 32
        self._rpc('ws_guard', folder='reply-src', guard=second)
        self._rpc('ws_guard', folder='reply-src', guard=token, release=True)
        self.assertTrue(hook.exists())
        hook.write_bytes(b'custom')
        self._rpc('ws_guard', folder='reply-src', guard=second, release=True)
        self.assertFalse(self._rpc('ws_guard', folder='reply-src', guard=token)['paused'])
        self.assertEqual(hook.read_bytes(), b'custom')

    def test_guard_programming_error_is_not_a_custom_hook(self):
        self._make_pair('bug')
        with mock.patch.object(sb, '_carry_guard', side_effect=ValueError('bad unpack')):
            with self.assertRaisesRegex(ValueError, 'bad unpack'):
                sb.rpc_workspace('ws_guard', dict(folder='bug-src', guard='a' * 32))

    def test_failed_marker_creation_leaves_no_hook(self):
        src, _, _ = self._make_pair('locked')
        original = Path.open

        def locked(p, *args, **kwargs):
            if p.name.startswith('switchboard-carry-'):
                raise PermissionError()
            return original(p, *args, **kwargs)

        with mock.patch.object(Path, 'open', locked):
            result = self._rpc('ws_guard', folder='locked-src', guard='e' * 32)
        self.assertFalse(result['paused'])
        self.assertFalse((src / '.git/hooks/pre-push').exists())

    def test_carry_drop_releases_the_linked_checkout(self):
        src, dst, _ = self._make_pair('cancel')
        snap = self._rpc('ws_snapshot', folder='cancel-src', checkpoint=True)
        applied = self._rpc('ws_apply', folder='cancel-dst', guard='f' * 32, **{k: snap[k] for k in
                            ('snap_id', 'bundle_b64', 'manifest', 'repo', 'head', 'branch')})
        self.assertTrue(applied['paused'])
        self.assertTrue(self._rpc('ws_drop', snap_id=snap['snap_id'])['ok'])
        self.assertFalse((dst / '.git/hooks/pre-push').exists())
        self.assertFalse(Path(applied['path']).exists())

    def test_history_checks_each_name_even_for_a_reused_blob(self):
        src, _, _ = self._make_pair('alias')
        (src / '.env').write_bytes((src / 'README.md').read_bytes())
        _git(src, 'add', '-f', '.env')
        _git(src, 'commit', '-m', 'extra name')
        with self.assertRaisesRegex(sb.RpcError, 'secret'):
            sb.rpc_workspace('ws_snapshot', dict(folder='alias-src', checkpoint=True,
                                                 have=self._rpc('ws_have', folder='alias-dst')['have']))

    def test_checkpoint_detects_index_change_before_staging(self):
        src, _, _ = self._make_pair('during')
        def edit(_):
            (src / 'new.txt').write_text('new')
            _git(src, 'add', 'new.txt')
        with self.assertRaises(sb.RpcError):
            sb.rpc_workspace('ws_snapshot', dict(folder='during-src', checkpoint=True, _test_hook=edit))

    def test_custom_hooks_path_still_creates_the_copy(self):
        src, dst, _ = self._make_pair('custom')
        _git(dst, 'config', 'core.hooksPath', 'my-hooks')
        snap = self._rpc('ws_snapshot', folder='custom-src', checkpoint=True)
        applied = self._rpc('ws_apply', folder='custom-dst', guard='b' * 32, **{k: snap[k] for k in
                            ('snap_id', 'bundle_b64', 'manifest', 'repo', 'head', 'branch')})
        self.assertTrue(applied['ok'])
        self.assertFalse(applied['paused'])
        self.assertEqual(_git(dst, 'config', 'core.hooksPath').strip(), 'my-hooks')

    def test_unpublished_history_with_a_deleted_secret_is_not_saved(self):
        src, dst, _ = self._make_pair('history')
        (src / '.env').write_text('private')
        _git(src, 'add', '-f', '.env')
        _git(src, 'commit', '-m', 'first')
        _git(src, 'rm', '.env')
        _git(src, 'commit', '-m', 'second')
        with self.assertRaisesRegex(sb.RpcError, 'secret'):
            sb.rpc_workspace('ws_snapshot', dict(folder='history-src', checkpoint=True,
                                                 have=self._rpc('ws_have', folder='history-dst')['have']))

    def test_oversize_unpushed_commit_fails_at_save(self):
        src, dst, _ = self._make_pair('large')
        (src / 'data.bin').write_bytes(os.urandom(5 * 1024 * 1024))
        _git(src, 'add', 'data.bin')
        _git(src, 'commit', '-m', 'large')
        with self.assertRaisesRegex(sb.RpcError, 'too large'):
            sb.rpc_workspace('ws_snapshot', dict(folder='large-src', checkpoint=True,
                                                 have=self._rpc('ws_have', folder='large-dst')['have']))

    def test_full_roundtrip_preserves_source_and_dest_and_incremental_bundle(self):
        from tests.helpers import fixture_symlink
        src, dst, _ = self._make_pair('roundtrip')

        # Add a local unpushed commit on src
        (src / 'local_commit.txt').write_text('unpushed commit\n', encoding='utf-8')
        _git(src, 'add', 'local_commit.txt')
        _git(src, 'commit', '-m', 'local unpushed')
        src_head = _git(src, 'rev-parse', 'HEAD').strip()

        # Add a stash on src to confirm stashes are never touched
        (src / 'keep.txt').write_text('stashed\n', encoding='utf-8')
        _git(src, 'stash', 'push', '-m', 'keep-my-stash')

        # Staged edit, staged new, staged delete, staged+unstaged (MM), unstaged edit, unstaged delete
        (src / 'README.md').write_text('staged edit\n', encoding='utf-8')
        (src / 'added_staged.txt').write_text('new staged\n', encoding='utf-8')
        _git(src, 'add', 'README.md', 'added_staged.txt')
        _git(src, 'rm', 'del_staged.txt')

        (src / 'both.txt').write_text('v1 staged\n', encoding='utf-8')
        _git(src, 'add', 'both.txt')
        (src / 'both.txt').write_text('v2 unstaged\n', encoding='utf-8')

        (src / 'keep.txt').write_text('unstaged edit\n', encoding='utf-8')
        (src / 'del_unstaged.txt').unlink()
        (src / 'crlf.txt').write_bytes(b'a\r\nb\r\nc\r\n')

        # Untracked normal file, executable script, internal symlink
        (src / 'notes.md').write_text('brand new file\n', encoding='utf-8')
        script = src / 'run.sh'
        script.write_text('#!/bin/sh\necho hi\n', encoding='utf-8')
        os.chmod(script, 0o755)
        linked = False
        with self.subTest(link='README.md'):
            fixture_symlink('README.md', src / 'readme_link.md')
            linked = True

        # Dirty destination checkout with unrelated user work that must stay untouched
        (dst / 'keep.txt').write_text('studio local edits\n', encoding='utf-8')
        (dst / 'studio_only.txt').write_text('do not overwrite\n', encoding='utf-8')

        src_before = _tree_digest(src)
        dst_before_files = _tree_digest(dst)
        src_stash_before = _git(src, 'stash', 'list')

        have = self._rpc('ws_have', folder='roundtrip-dst')
        self.assertTrue(have['ok'], have)
        self.assertTrue(have['have'])

        snap = self._rpc('ws_snapshot', folder='roundtrip-src', have=have['have'])
        self.assertTrue(snap['ok'], snap)
        self.assertTrue(snap['incremental'])

        # Source repo must be byte-identical after snapshot
        self.assertEqual(_tree_digest(src), src_before)
        self.assertEqual(_git(src, 'stash', 'list'), src_stash_before)

        applied = self._rpc(
            'ws_apply', folder='roundtrip-dst', snap_id=snap['snap_id'],
            bundle_b64=snap['bundle_b64'], ignored_b64=snap['ignored_b64'],
            repo=snap['repo'], branch=snap['branch'], head=snap['head'],
            detached=snap['detached'], unborn=snap['unborn'], manifest=snap['manifest'],
        )
        self.assertTrue(applied['ok'], applied)
        self.assertEqual(applied['folder'], f"snap:{snap['snap_id']}")

        # Destination primary checkout must remain completely untouched
        self.assertEqual((dst / 'keep.txt').read_text(encoding='utf-8'), 'studio local edits\n')
        self.assertEqual((dst / 'studio_only.txt').read_text(encoding='utf-8'), 'do not overwrite\n')
        self.assertEqual(
            {k: v for k, v in _tree_digest(dst).items() if not k.startswith('.git/')},
            {k: v for k, v in dst_before_files.items() if not k.startswith('.git/')},
        )

        # New isolated worktree must match exact commit, files, staged/unstaged split, mode, symlink, CRLF
        wt = Path(applied['path'])
        self.assertEqual(_git(wt, 'rev-parse', 'HEAD').strip(), src_head)
        self.assertEqual((wt / 'local_commit.txt').read_text(encoding='utf-8'), 'unpushed commit\n')
        self.assertEqual((wt / 'README.md').read_text(encoding='utf-8'), 'staged edit\n')
        self.assertEqual((wt / 'added_staged.txt').read_text(encoding='utf-8'), 'new staged\n')
        self.assertFalse((wt / 'del_staged.txt').exists())
        self.assertFalse((wt / 'del_unstaged.txt').exists())
        self.assertEqual((wt / 'both.txt').read_text(encoding='utf-8'), 'v2 unstaged\n')
        self.assertEqual((wt / 'keep.txt').read_text(encoding='utf-8'), 'unstaged edit\n')
        self.assertEqual((wt / 'notes.md').read_text(encoding='utf-8'), 'brand new file\n')
        self.assertEqual((wt / 'crlf.txt').read_bytes(), b'a\r\nb\r\nc\r\n')
        if os.name != 'nt':  # Windows has no executable mode bit
            self.assertTrue(os.lstat(wt / 'run.sh').st_mode & 0o111)
        if linked:
            self.assertTrue(os.path.islink(wt / 'readme_link.md'))
            self.assertEqual(os.readlink(wt / 'readme_link.md'), 'README.md')

        st_lines = _git(wt, 'status', '--porcelain').splitlines()
        self.assertIn('M  README.md', st_lines)
        self.assertIn('A  added_staged.txt', st_lines)
        self.assertIn('D  del_staged.txt', st_lines)
        self.assertIn('MM both.txt', st_lines)
        self.assertIn(' M keep.txt', st_lines)
        self.assertIn(' D del_unstaged.txt', st_lines)
        self.assertIn('?? notes.md', st_lines)

        # Verify & drop worktree cleanly
        ver = self._rpc('ws_verify', snap_id=snap['snap_id'], manifest=snap['manifest'])
        self.assertTrue(ver['ok'] and ver['verified'], ver)
        self.assertEqual(sb.folder_of(str(wt)), f"snap:{snap['snap_id']}")
        self.assertTrue(sb.in_places(str(wt)))

        dropped = self._rpc('ws_drop', snap_id=snap['snap_id'])
        self.assertTrue(dropped['ok'], dropped)
        self.assertFalse(wt.exists())
        refs = _git(dst, 'for-each-ref', 'refs/switchboard/snap/')
        self.assertEqual(refs.strip(), '')

    def test_partial_transfer_and_lost_apply_reply(self):
        src, dst, _ = self._make_pair('retry')
        (src / 'local.txt').write_bytes(b'only in this commit')
        _git(src, 'add', 'local.txt')
        _git(src, 'commit', '-m', 'local change')
        payload = os.urandom(3 << 20)  # A repetitive buffer compresses to a tiny transfer.
        (src / 'large.bin').write_bytes(payload)
        (src / 'keep.txt').write_text('in progress')
        original = _tree_digest(src)
        sys.path.insert(0, str(ROOT / 'server'))
        import workspace
        body = {}

        def disconnect(machine, req, timeout):
            if req['verb'] != 'ws_apply':
                return sb.rpc(req, 0)
            body.update(req)
            encoded = req['bundle_b64']
            self.assertGreater(len(encoded), 3 << 20)
            partial = sb.rpc(dict(req, bundle_b64=encoded[:len(encoded) // 8 * 4]), 0)
            self.assertFalse(partial['ok'])
            raise ConnectionError('connection lost during transfer')

        ws = workspace.Workspace(SimpleNamespace(_call=disconnect), None, ValueError)
        with self.assertRaises(ConnectionError):
            ws.transfer(None, 'source', 'destination', {'folder': 'retry-src'}, 'retry-dst')
        self.assertEqual(_tree_digest(src), original)
        self.assertEqual(_git(dst, 'worktree', 'list', '--porcelain').count('worktree '), 1)
        first = sb.rpc(body, 0)
        self.assertTrue(first['ok'], first)
        replay = sb.rpc(body, 0)
        self.assertFalse(replay['ok'])
        self.assertIn('already exists', replay['error'])
        self.assertEqual(_git(dst, 'worktree', 'list', '--porcelain').count('worktree '), 2)
        self.assertEqual((Path(first['path']) / 'keep.txt').read_text(), 'in progress')
        self.assertEqual((Path(first['path']) / 'large.bin').read_bytes(), payload)
        self.assertEqual(_tree_digest(src), original)
        self.assertEqual((Path(first['path']) / 'local.txt').read_bytes(), b'only in this commit')
        self.assertEqual(_git(Path(first['path']), 'rev-parse', 'HEAD'), _git(src, 'rev-parse', 'HEAD'))
        self.assertEqual(_git(Path(first['path']), 'status', '--porcelain'), _git(src, 'status', '--porcelain'))
        self.assertEqual(_tree_digest(src), original)

    def test_matching_shallow_clones_exchange_only_new_work(self):
        seed, _, origin = self._make_pair('shallow')
        _git(seed, 'commit', '--allow-empty', '-m', 'second')
        _git(seed, 'push', 'origin', 'main')
        src, dst = (self.claude_dir / name for name in ('thin-src', 'thin-dst'))
        for folder in (src, dst):
            _git(self.claude_dir, 'clone', '--depth=1', origin.as_uri(), str(folder))
            self.assertEqual(_git(folder, 'rev-parse', '--is-shallow-repository').strip(), 'true')
        (src / 'keep.txt').write_bytes(b'local edit')
        before = _tree_digest(src)
        have = self._rpc('ws_have', folder=dst.name)
        self.assertTrue(have['ok'], have)
        snap = self._rpc('ws_snapshot', folder=src.name, have=have['have'])
        self.assertTrue(snap['ok'], snap)
        self.assertTrue(snap['incremental'])
        applied = self._rpc('ws_apply', folder=dst.name, **{k: snap[k] for k in (
            'snap_id', 'bundle_b64', 'ignored_b64', 'repo', 'branch', 'head', 'detached', 'unborn', 'manifest')})
        self.assertTrue(applied['ok'], applied)
        self.assertEqual((Path(applied['path']) / 'keep.txt').read_bytes(), b'local edit')
        self.assertEqual(_tree_digest(src), before)
        self.assertEqual((dst / 'keep.txt').read_bytes(), b'base\n')

    def test_two_checkouts_survive_gc_with_an_unrelated_index_lock(self):
        src, dst, _ = self._make_pair('parallel')
        _git(dst, 'config', 'core.autocrlf', 'true')
        lock = src / '.git' / 'index.lock'
        lock.write_bytes(b'left by another writer')
        copies = []
        for data in (b'one\n', b'two\r\n'):
            (src / 'notes.txt').write_bytes(data)
            snap = self._rpc('ws_snapshot', folder=src.name)
            self.assertTrue(snap['ok'], snap)
            applied = self._rpc('ws_apply', folder=dst.name, **{k: snap[k] for k in (
                'snap_id', 'bundle_b64', 'ignored_b64', 'repo', 'branch', 'head', 'detached', 'unborn', 'manifest')})
            self.assertTrue(applied['ok'], applied)
            copies.append(Path(applied['path']))
            _git(dst, 'gc', '--quiet')
        self.assertNotEqual(*copies)
        self.assertEqual([(p / 'notes.txt').read_bytes() for p in copies], [b'one\n', b'two\r\n'])
        self.assertEqual(lock.read_bytes(), b'left by another writer')

    def test_ignored_paths_are_literal(self):
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
        import workspace
        src, _, _ = self._make_pair('literal')
        for path in ('.notes.cache', 'notes.cache', ' notes.cache'):
            (src / path).write_text('plain')
        chosen = ['.notes.cache', ' notes.cache']
        self.assertEqual(workspace._clean_allow_ignored(chosen), chosen)
        probe = self._rpc('ws_probe', folder=src.name, allow_ignored=chosen)
        self.assertCountEqual(probe['included_ignored'], chosen)
        for bad in ('../notes.cache', '/notes.cache', 'a\\notes.cache', 'build/', 'a//b'):
            with self.assertRaises(ValueError):
                workspace._clean_allow_ignored([bad])
            self.assertFalse(self._rpc('ws_probe', folder=src.name, allow_ignored=[bad])['ok'])

    def test_secrets_excluded_and_named_and_ignored_opt_in(self):
        src, dst, _ = self._make_pair('secrets')
        # Secrets: ignored .env, untracked key file, staged key, file with secret content
        (src / '.env').write_text('API_KEY=supersecretvalue12345\n', encoding='utf-8')
        (src / 'deploy.key').write_text('PRIVATE', encoding='utf-8')
        fake_tok = 'ghp' + '_' + '1234567890abcdefghijklmnopqrstuvwx'
        (src / 'config_notes.txt').write_text(f'token = "{fake_tok}"\n', encoding='utf-8')
        (src / 'id_rsa').write_text('not a real key\n', encoding='utf-8')
        _git(src, 'add', '-f', 'id_rsa')
        # Normal ignored files + .worktreeinclude
        (src / 'local.cache').write_text('cached data\n', encoding='utf-8')
        (src / 'auto.cache').write_text('worktree included\n', encoding='utf-8')
        (src / 'build').mkdir()
        (src / 'build' / 'out.bin').write_bytes(b'\x00\x01\x02')
        (src / '.worktreeinclude').write_text('auto.cache\n.env\n', encoding='utf-8')
        (src / 'normal.txt').write_text('safe\n', encoding='utf-8')

        probe = self._rpc('ws_probe', folder='secrets-src')
        self.assertTrue(probe['ok'] and probe['can_snapshot'], probe)
        self.assertIn('.env', probe['excluded_secrets'])
        self.assertIn('deploy.key', probe['excluded_secrets'])
        self.assertIn('config_notes.txt', probe['excluded_secrets'])
        self.assertIn('id_rsa', probe['excluded_secrets'])
        self.assertIn('local.cache', probe['ignored_files'])
        self.assertIn('build/', probe['ignored_files'])
        self.assertIn('auto.cache', probe['included_ignored'])

        have = self._rpc('ws_have', folder='secrets-dst')
        changed = self._rpc('ws_snapshot', folder='secrets-src', have=have['have'], review_ignored=True,
                            allow_ignored=['local.cache'])
        self.assertFalse(changed['ok'])
        self.assertIn('Review the copy', changed['error'])
        snap = self._rpc('ws_snapshot', folder='secrets-src', have=have['have'], allow_ignored=['local.cache', '.env'])
        self.assertTrue(snap['ok'], snap)
        for sec in ('.env', 'deploy.key', 'config_notes.txt', 'id_rsa'):
            self.assertIn(sec, snap['excluded_secrets'])
        self.assertIn('local.cache', snap['included_ignored'])
        self.assertIn('auto.cache', snap['included_ignored'])
        self.assertNotIn('.env', snap['included_ignored'])

        applied = self._rpc(
            'ws_apply', folder='secrets-dst', snap_id=snap['snap_id'],
            bundle_b64=snap['bundle_b64'], ignored_b64=snap['ignored_b64'],
            repo=snap['repo'], branch=snap['branch'], head=snap['head'],
            detached=snap['detached'], unborn=snap['unborn'], manifest=snap['manifest'],
        )
        self.assertTrue(applied['ok'], applied)
        wt = Path(applied['path'])
        self.assertTrue((wt / 'normal.txt').exists())
        self.assertEqual((wt / 'local.cache').read_text(encoding='utf-8'), 'cached data\n')
        self.assertEqual((wt / 'auto.cache').read_text(encoding='utf-8'), 'worktree included\n')
        for sec in ('.env', 'deploy.key', 'config_notes.txt', 'id_rsa'):
            self.assertFalse((wt / sec).exists(), f'secret {sec} must never cross')
        self.assertFalse((wt / 'build').exists())
        # Ignored files remain ignored in git status
        status = _git(wt, 'status', '--porcelain')
        self.assertNotIn('local.cache', status)
        self.assertNotIn('auto.cache', status)

    def test_refuses_merge_rebase_and_conflicts(self):
        src, _, _ = self._make_pair('merge')
        (src / '.git' / 'MERGE_HEAD').write_text(_git(src, 'rev-parse', 'HEAD'), encoding='utf-8')
        r = self._rpc('ws_snapshot', folder='merge-src')
        self.assertFalse(r['ok'])
        self.assertIn('merge is in progress', r['error'].lower())
        (src / '.git' / 'MERGE_HEAD').unlink()

        (src / '.git' / 'rebase-merge').mkdir()
        r = self._rpc('ws_snapshot', folder='merge-src')
        self.assertFalse(r['ok'])
        self.assertIn('rebase is in progress', r['error'].lower())
        (src / '.git' / 'rebase-merge').rmdir()

    def test_cherry_pick_and_unmerged_index_without_a_merge_marker(self):
        src, _, _ = self._make_pair('conflict')
        marker = src / '.git' / 'CHERRY_PICK_HEAD'
        marker.write_text(_git(src, 'rev-parse', 'HEAD'), encoding='utf-8')
        result = self._rpc('ws_snapshot', folder='conflict-src')
        self.assertFalse(result['ok'])
        self.assertIn('cherry-pick', result['error'])
        marker.unlink()

        # Plumbing leaves a real unmerged index without a MERGE_HEAD marker.
        base = _git(src, 'rev-parse', 'HEAD').strip()
        for text in ('left', 'right'):
            (src / 'README.md').write_text(text, encoding='utf-8')
            _git(src, 'commit', '-am', text)
            if text == 'left':
                left = _git(src, 'rev-parse', 'HEAD').strip()
                _git(src, 'checkout', '-b', 'other', base)
        _git(src, 'read-tree', '-i', '-m', base, 'HEAD', left)
        self.assertTrue(_git(src, 'ls-files', '-u'))
        before = (src / '.git' / 'index').read_bytes()
        result = self._rpc('ws_snapshot', folder='conflict-src')
        self.assertFalse(result['ok'])
        self.assertIn('unresolved', result['error'])
        self.assertEqual(before, (src / '.git' / 'index').read_bytes())

    def test_refuses_submodules_lfs_bare_nested_and_partial_clone(self):
        # Submodule (.gitmodules)
        src, _, origin = self._make_pair('sub')
        (src / '.gitmodules').write_text('[submodule "x"]\n\tpath = x\n\turl = https://example.invalid/x.git\n', encoding='utf-8')
        r = self._rpc('ws_snapshot', folder='sub-src')
        self.assertFalse(r['ok'])
        self.assertIn('submodule', r['error'].lower())
        (src / '.gitmodules').unlink()

        # Git LFS (.gitattributes)
        (src / '.gitattributes').write_text('*.bin filter=lfs diff=lfs merge=lfs -text\n', encoding='utf-8')
        r = self._rpc('ws_snapshot', folder='sub-src')
        self.assertFalse(r['ok'])
        self.assertIn('lfs', r['error'].lower())
        (src / '.gitattributes').unlink()

        # Git LFS pointer file even without .gitattributes
        (src / 'model.bin').write_text('version https://git-lfs.github.com/spec/v1\noid sha256:0000\nsize 12\n', encoding='utf-8')
        r = self._rpc('ws_snapshot', folder='sub-src')
        self.assertFalse(r['ok'])
        self.assertIn('lfs', r['error'].lower())
        (src / 'model.bin').unlink()

        # Nested git repo
        nested = src / 'child-repo'
        nested.mkdir()
        _git(nested, 'init', '-b', 'main')
        (nested / 'a.txt').write_text('hi\n', encoding='utf-8')
        r = self._rpc('ws_snapshot', folder='sub-src')
        self.assertFalse(r['ok'])
        self.assertIn('another git repository', r['error'].lower())
        shutil.rmtree(nested)

        # Bare repository
        bare_in_root = self.claude_dir / 'bare.git'
        shutil.copytree(origin, bare_in_root)
        r = self._rpc('ws_snapshot', folder='bare.git')
        self.assertFalse(r['ok'])
        self.assertIn('bare', r['error'].lower())

        # Partial clone with missing objects (simulated promisor config + missing object in rev-list)
        _git(src, 'config', 'remote.origin.promisor', 'true')
        _git(src, 'config', 'remote.origin.partialclonefilter', 'blob:none')
        orig_run = sb._Git.run

        def fake_missing(self_g, *args, **kw):
            if args[:3] == ('rev-list', '--objects', '--missing=print'):
                return 0, b'?deadbeefdeadbeefdeadbeefdeadbeefdeadbeef\n', ''
            return orig_run(self_g, *args, **kw)

        with mock.patch.object(sb._Git, 'run', fake_missing):
            r = self._rpc('ws_snapshot', folder='sub-src')
        self.assertFalse(r['ok'])
        self.assertIn('partial clone', r['error'].lower())

    def test_refuses_outside_symlink_and_windows_and_case_paths(self):
        from tests.helpers import fixture_symlink
        src, _, _ = self._make_pair('paths')
        outside = self.tmp / 'outside.txt'
        outside.write_text('secret outside\n', encoding='utf-8')
        fixture_symlink(str(outside), src / 'escape_link')
        r = self._rpc('ws_snapshot', folder='paths-src')
        self.assertFalse(r['ok'])
        self.assertIn('outside the project', r['error'].lower())
        (src / 'escape_link').unlink()

    def test_snapshot_rejects_a_reserved_windows_name(self):
        src, _, _ = self._make_pair('paths')
        if os.name == 'nt':
            # Supply the name at the Git listing boundary without opening a Windows device.
            with mock.patch.object(sb, '_git_new', return_value=['CON.txt']):
                r = self._rpc('ws_snapshot', folder='paths-src', target_os='windows')
        else:
            (src / 'CON.txt').write_text('hi\n', encoding='utf-8')
            r = self._rpc('ws_snapshot', folder='paths-src', target_os='windows')
        self.assertFalse(r['ok'])
        self.assertIn('reserved windows name', r['error'].lower())

    @unittest.skipIf(os.name == 'nt', 'requires a source that permits reserved Windows names')
    def test_chosen_ignored_files_follow_destination_rules(self):
        src, _, _ = self._make_pair('ignored-path')
        (src / 'CON.cache').write_text('notes', encoding='utf-8')
        req = dict(folder=src.name, target_os='windows')
        self.assertTrue(self._rpc('ws_probe', **req)['can_snapshot'])
        req['allow_ignored'] = ['CON.cache']
        probe = self._rpc('ws_probe', **req)
        self.assertFalse(probe['can_snapshot'])
        self.assertIn('reserved Windows name', probe['reason'])
        snap = self._rpc('ws_snapshot', **req)
        self.assertFalse(snap['ok'])
        self.assertIn('reserved Windows name', snap['error'])

    def test_mac_names_clash_even_when_their_bytes_differ(self):
        paths = ['caf\u00e9/notes', 'cafe\u0301/notes']
        for os_name in ('macos', 'darwin'):
            self.assertIn('Unicode', sb._ws_path_issues(paths, os_name))
        self.assertIsNone(sb._ws_path_issues(paths, 'linux'))
        self.assertIsNone(sb._ws_path_issues(paths, 'windows'))
        self.assertIsNone(sb._ws_path_issues(paths[:1], 'macos'))

    def test_windows_reserved_names_and_case_collisions(self):
        self.assertIn('reserved Windows name', sb._ws_path_issues(['CON.txt'], target_os='windows'))
        # Case-only collision check
        issue = sb._ws_path_issues(['Foo.txt', 'foo.txt'], target_os='macos')
        self.assertIsNotNone(issue)
        self.assertIn('letter case', issue.lower())

        # Long path check for Windows
        long_issue = sb._ws_path_issues(['a/' * 125 + 'file.txt'], target_os='windows')
        self.assertIsNotNone(long_issue)
        self.assertIn('240', long_issue)

    def test_mid_snapshot_change_retries_and_refuses_if_still_changing(self):
        src, _, _ = self._make_pair('changing')
        (src / 'live.txt').write_text('v0\n', encoding='utf-8')

        # Mutate live.txt on every attempt inside _ws_build_once by wrapping _ws_stat_paths
        calls = {'n': 0}
        orig_stat = sb._ws_stat_paths

        def mutating_stat(top, rels):
            res = orig_stat(top, rels)
            calls['n'] += 1
            if calls['n'] % 2 == 1:  # mutate between before-stat and after-stat
                (Path(top) / 'live.txt').write_text(f'v{calls["n"]}\n', encoding='utf-8')
            return res

        with mock.patch.object(sb, '_ws_stat_paths', mutating_stat):
            r = self._rpc('ws_snapshot', folder='changing-src', retries=2)
        self.assertFalse(r['ok'])
        self.assertIn('changing right now', r['error'].lower())
        self.assertEqual(calls['n'], 4)

    def test_detached_head_and_unborn_branch(self):
        # Detached HEAD
        src, dst, _ = self._make_pair('detached')
        head = _git(src, 'rev-parse', 'HEAD').strip()
        _git(src, 'checkout', '--detach', head)
        (src / 'detached_edit.txt').write_text('on detached\n', encoding='utf-8')
        have = self._rpc('ws_have', folder='detached-dst')
        snap = self._rpc('ws_snapshot', folder='detached-src', have=have['have'])
        self.assertTrue(snap['ok'] and snap['detached'], snap)
        self.assertIsNone(snap['branch'])
        app = self._rpc(
            'ws_apply', folder='detached-dst', snap_id=snap['snap_id'],
            bundle_b64=snap['bundle_b64'], ignored_b64=snap['ignored_b64'],
            repo=snap['repo'], branch=snap['branch'], head=snap['head'],
            detached=snap['detached'], unborn=snap['unborn'], manifest=snap['manifest'],
        )
        self.assertTrue(app['ok'], app)
        self.assertEqual((Path(app['path']) / 'detached_edit.txt').read_text(encoding='utf-8'), 'on detached\n')

        # Unborn branch (zero commits)
        u_src = self.claude_dir / 'unborn-src'
        u_dst = self.claude_dir / 'unborn-dst'
        u_src.mkdir()
        u_dst.mkdir()
        _git(u_src, 'init', '-b', 'main')
        _git(u_dst, 'init', '-b', 'main')
        (u_src / 'first.txt').write_text('staged before first commit\n', encoding='utf-8')
        _git(u_src, 'add', 'first.txt')
        (u_src / 'untracked.txt').write_text('untracked too\n', encoding='utf-8')

        u_snap = self._rpc('ws_snapshot', folder='unborn-src')
        self.assertTrue(u_snap['ok'] and u_snap['unborn'], u_snap)
        u_app = self._rpc(
            'ws_apply', folder='unborn-dst', snap_id=u_snap['snap_id'],
            bundle_b64=u_snap['bundle_b64'], ignored_b64=u_snap['ignored_b64'],
            repo=u_snap['repo'], branch=u_snap['branch'], head=u_snap['head'],
            detached=u_snap['detached'], unborn=u_snap['unborn'], manifest=u_snap['manifest'],
        )
        self.assertTrue(u_app['ok'], u_app)
        u_wt = Path(u_app['path'])
        self.assertEqual((u_wt / 'first.txt').read_text(encoding='utf-8'), 'staged before first commit\n')
        self.assertEqual((u_wt / 'untracked.txt').read_text(encoding='utf-8'), 'untracked too\n')
        st = _git(u_wt, 'status', '--porcelain').splitlines()
        self.assertIn('A  first.txt', st)
        self.assertIn('?? untracked.txt', st)

    def test_destination_errors_wrong_repo_corrupt_bundle_disk_full_and_size_cap(self):
        src, dst, _ = self._make_pair('errors')
        (src / 'big.txt').write_text('x' * 4096, encoding='utf-8')

        # Size cap
        too_big = self._rpc('ws_snapshot', folder='errors-src', max_bytes=200)
        self.assertFalse(too_big['ok'])
        self.assertIn('too large', too_big['error'].lower())

        have = self._rpc('ws_have', folder='errors-dst')
        snap = self._rpc('ws_snapshot', folder='errors-src', have=have['have'])
        self.assertTrue(snap['ok'], snap)

        # Wrong repository on destination
        other = self.claude_dir / 'other-repo'
        other.mkdir()
        _git(other, 'init', '-b', 'main')
        (other / 'other.txt').write_text('unrelated\n', encoding='utf-8')
        _git(other, 'add', '.')
        _git(other, 'commit', '-m', 'unrelated')

        wrong = self._rpc(
            'ws_apply', folder='other-repo', snap_id=snap['snap_id'],
            bundle_b64=snap['bundle_b64'], ignored_b64='',
            repo=snap['repo'], branch=snap['branch'], head=snap['head'],
            detached=snap['detached'], unborn=snap['unborn'], manifest=snap['manifest'],
        )
        self.assertFalse(wrong['ok'])
        self.assertIn('different git repository', wrong['error'].lower())
        self.assertFalse((sb._snap_root() / snap['snap_id']).exists())

        # Corrupt bundle
        bad_b64 = base64.b64encode(b'not a valid git bundle at all').decode('ascii')
        corrupt = self._rpc(
            'ws_apply', folder='errors-dst', snap_id=snap['snap_id'],
            bundle_b64=bad_b64, ignored_b64='',
            repo=snap['repo'], branch=snap['branch'], head=snap['head'],
            detached=snap['detached'], unborn=snap['unborn'], manifest=snap['manifest'],
        )
        self.assertFalse(corrupt['ok'])
        self.assertIn('corrupt', corrupt['error'].lower())
        self.assertFalse((sb._snap_root() / snap['snap_id']).exists())
        self.assertEqual(_git(dst, 'for-each-ref', 'refs/switchboard/snap/').strip(), '')

        # Disk full
        full = self._rpc(
            'ws_apply', folder='errors-dst', snap_id=snap['snap_id'],
            bundle_b64=snap['bundle_b64'], ignored_b64='',
            repo=snap['repo'], branch=snap['branch'], head=snap['head'],
            detached=snap['detached'], unborn=snap['unborn'], manifest=snap['manifest'],
            min_free_bytes=10 ** 18,
        )
        self.assertFalse(full['ok'])
        self.assertIn('disk space', full['error'].lower())
        self.assertFalse((sb._snap_root() / snap['snap_id']).exists())

        # Verification mismatch triggers all-or-nothing rollback
        bad_manifest = {'files': {'big.txt': {'mode': '100644', 'sha256': '0' * 64}}, 'deleted': []}
        rollback = self._rpc(
            'ws_apply', folder='errors-dst', snap_id=snap['snap_id'],
            bundle_b64=snap['bundle_b64'], ignored_b64='',
            repo=snap['repo'], branch=snap['branch'], head=snap['head'],
            detached=snap['detached'], unborn=snap['unborn'], manifest=bad_manifest,
        )
        self.assertFalse(rollback['ok'])
        self.assertIn('rolled back', rollback['error'].lower())
        self.assertFalse((sb._snap_root() / snap['snap_id']).exists())
        self.assertEqual(_git(dst, 'for-each-ref', 'refs/switchboard/snap/').strip(), '')

    def test_repo_filters_and_hooks_never_run(self):
        src, dst, _ = self._make_pair('evil')
        marker = self.tmp / 'pwned'
        _git(src, 'config', 'filter.evil.clean', f'touch {marker}')
        _git(src, 'config', 'filter.evil.smudge', f'touch {marker}')
        (src / '.gitattributes').write_text('*.txt filter=evil\n', encoding='utf-8')
        (src / 'README.md').write_text('safe edit\n', encoding='utf-8')
        (src / 'x.txt').write_text('hello\n', encoding='utf-8')

        have = self._rpc('ws_have', folder='evil-dst')
        snap = self._rpc('ws_snapshot', folder='evil-src', have=have['have'])
        self.assertTrue(snap['ok'], snap)
        app = self._rpc(
            'ws_apply', folder='evil-dst', snap_id=snap['snap_id'],
            bundle_b64=snap['bundle_b64'], ignored_b64='',
            repo=snap['repo'], branch=snap['branch'], head=snap['head'],
            detached=snap['detached'], unborn=snap['unborn'], manifest=snap['manifest'],
        )
        self.assertTrue(app['ok'], app)
        self.assertFalse(marker.exists(), 'repo filter command must never execute')

    def test_staged_secret_deleted_or_edited_and_secret_symlink_never_leak(self):
        from tests.helpers import fixture_symlink
        src, dst, _ = self._make_pair('sec-edge')
        # 1. Stage a secret file then overwrite it with benign text on disk (secret still sits in staged blob)
        pem_hdr = '-----BEGIN ' + 'PRIVATE KEY-----\n'
        pem_ftr = '\n-----END ' + 'PRIVATE KEY-----\n'
        (src / 'cfg.txt').write_text(pem_hdr + ('A' * 48) + pem_ftr, encoding='utf-8')
        _git(src, 'add', 'cfg.txt')
        (src / 'cfg.txt').write_text('clean now\n', encoding='utf-8')
        # 2. Stage a secret file then delete it on disk (secret still sits in staged blob)
        tok = 'sk-' + 'ant-api03-' + '1234567890abcdefghijklmnopqrstuvwxyz1234567890'
        (src / 'deleted_key.txt').write_text('TOKEN=' + tok + '\n', encoding='utf-8')
        _git(src, 'add', 'deleted_key.txt')
        (src / 'deleted_key.txt').unlink()
        # 3. Untracked symlink pointing to .env inside the repo
        (src / '.env').write_text('FOO=bar\n', encoding='utf-8')
        linked = False
        with self.subTest(link='secret alias'):
            fixture_symlink('.env', src / 'env_alias.txt')
            linked = True

        have = self._rpc('ws_have', folder='sec-edge-dst')
        snap = self._rpc('ws_snapshot', folder='sec-edge-src', have=have['have'])
        self.assertTrue(snap['ok'], snap)
        self.assertIn('cfg.txt', snap['excluded_secrets'])
        self.assertIn('deleted_key.txt', snap['excluded_secrets'])
        if linked:
            self.assertIn('env_alias.txt', snap['excluded_secrets'])

        app = self._rpc(
            'ws_apply', folder='sec-edge-dst', snap_id=snap['snap_id'],
            bundle_b64=snap['bundle_b64'], ignored_b64=snap['ignored_b64'],
            repo=snap['repo'], branch=snap['branch'], head=snap['head'],
            detached=snap['detached'], unborn=snap['unborn'], manifest=snap['manifest'],
        )
        self.assertTrue(app['ok'], app)
        wt = Path(app['path'])
        staged_names = _git(wt, 'ls-files').splitlines()
        self.assertNotIn('deleted_key.txt', staged_names)
        if linked:
            self.assertFalse(os.path.lexists(wt / 'env_alias.txt'))
        if os.name != 'nt':
            self.assertEqual((self.sb_home / 'worktrees' / 'snap').stat().st_mode & 0o077, 0)
            self.assertEqual((self.sb_home / 'worktrees' / 'meta' / f"{snap['snap_id']}.json").stat().st_mode & 0o077, 0)

    def test_staged_deleted_then_recreated_untracked_and_secret_ignored_rejected_on_apply(self):
        import base64 as _b64, gzip as _gz, json as _json
        src, dst, _ = self._make_pair('del-recreate')
        _git(src, 'rm', 'README.md')
        (src / 'README.md').write_text('recreated\n', encoding='utf-8')
        have = self._rpc('ws_have', folder='del-recreate-dst')
        snap = self._rpc('ws_snapshot', folder='del-recreate-src', have=have['have'])
        self.assertTrue(snap['ok'], snap)
        app = self._rpc(
            'ws_apply', folder='del-recreate-dst', snap_id=snap['snap_id'],
            bundle_b64=snap['bundle_b64'], ignored_b64=snap['ignored_b64'],
            repo=snap['repo'], branch=snap['branch'], head=snap['head'],
            detached=snap['detached'], unborn=snap['unborn'], manifest=snap['manifest'],
        )
        self.assertTrue(app['ok'], app)
        self.assertEqual((Path(app['path']) / 'README.md').read_text(encoding='utf-8'), 'recreated\n')

        snap2 = self._rpc('ws_snapshot', folder='del-recreate-src', have=have['have'])
        self.assertTrue(snap2['ok'], snap2)
        evil_raw = (b'-----BEGIN ' + b'PRIVATE KEY-----\n') + (b'A' * 48) + (b'\n-----END ' + b'PRIVATE KEY-----\n')
        evil_ign = _b64.b64encode(_gz.compress(_json.dumps({'notes.txt': {'mode': '100644', 'b64': _b64.b64encode(evil_raw).decode()}}).encode())).decode()
        bad = self._rpc(
            'ws_apply', folder='del-recreate-dst', snap_id=snap2['snap_id'],
            bundle_b64=snap2['bundle_b64'], ignored_b64=evil_ign,
            repo=snap2['repo'], branch=snap2['branch'], head=snap2['head'],
            detached=snap2['detached'], unborn=snap2['unborn'], manifest=snap2['manifest'],
        )
        self.assertFalse(bad['ok'])
        self.assertIn('secret', bad['error'].lower())

    def test_failed_run_save_drops_only_the_unstarted_copy(self):
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
        import workspace as ws_mod
        ws = ws_mod.Workspace(mock.Mock(feat=None), self.tmp / 'ws-state', RuntimeError)
        ws._require_ready = ws._require_remote_run_allowed = mock.Mock()
        ws.transfer = mock.Mock(return_value=dict(folder='copy', snap_id='snapshot', excluded_secrets=[],
                                                 ignored_files=[], included_ignored=[]))
        with mock.patch.object(ws._runs_mem, 'save', side_effect=OSError), self.assertRaisesRegex(RuntimeError, 'Nothing started'):
            ws._start_once({'src_folder': 'src'}, 'r-000000000001', 'work', 'echo', '')
        ws.app._call.assert_called_once_with('work', {'verb': 'ws_drop', 'snap_id': 'snapshot'}, timeout=20)
        self.assertFalse(ws._runs)

    def test_workspace_runs_cache_is_bounded_in_memory(self):
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
        import workspace as ws_mod
        ws = ws_mod.Workspace(mock.Mock(), self.tmp / 'ws-state', RuntimeError)
        ws.state_dir.mkdir(exist_ok=True)
        for i in range(260):
            ws._runs[f'r-{i:012x}'] = {'dst': 'studio', 'started_at': float(i), 'done': i > 0}
        ws._runs['r-000000000001']['done'] = False
        ws._completed('r-000000000001', {'done': True})
        reopened = ws_mod.Workspace(mock.Mock(), ws.state_dir, RuntimeError)
        with self.assertRaisesRegex(RuntimeError, 'already finished'):
            reopened._start_once({}, 'r-000000000001', 'work', 'echo', '')
        reopened.app._call.assert_not_called()
        self.assertLessEqual(len(ws._runs), 201)
        self.assertIn('r-000000000000', ws._runs, 'active run stays in memory')
        self.assertNotIn('r-000000000001', ws._runs, 'oldest completed runs are trimmed')


if __name__ == '__main__':
    unittest.main()
