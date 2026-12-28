"""Helper review. Only temporary local projects and fake replies."""
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from tests import test_workspace as ws
from tests import test_changes

sb = ws.sb


class ChangeFailures(test_changes.ChangesBase):
    def test_inaccessible_directory_keeps_tracked_changes(self):
        self.put('a.txt', 'changed')
        hidden = self.top / 'hidden'
        hidden.mkdir()
        scan = sb.os.scandir

        def selective(path):
            if str(path) == str(hidden):
                raise PermissionError
            return scan(path)

        with mock.patch.object(sb.os, 'scandir', selective):
            reply = self.ask()
        self.assertIn('a.txt', self.files(reply))
        self.assertIn('new_skipped', reply['notes'])


class ReadFailures(unittest.TestCase):
    def test_incomplete_remote_settings_or_addresses_stop_pr_selection(self):
        g = mock.Mock(cut=True)
        g.run.return_value = (0, b'remote.origin.url\nhttps://github.com/example/demo\0', '')
        with self.assertRaises(sb.RpcError):
            sb._git_config(g)
        g.cut = False
        g.run.side_effect = [g.run.return_value, (1, b'', '')]
        with self.assertRaises(sb.RpcError):
            sb._pr_where(g, 'topic')

    def test_bad_picture_record_is_not_an_empty_pair(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / 'pictures.json'
            self.assertEqual(sb._idea_read(p), {})
            for data in ('{', '[]'):
                p.write_text(data)
                with self.assertRaises(sb.RpcError):
                    sb._idea_read(p)

    def test_missing_snapshot_record_keeps_directory(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.object(sb, 'SB_HOME', Path(d)):
            folder = sb._snap_root() / 's-123456789abc'
            folder.mkdir(parents=True)
            with self.assertRaises(sb.RpcError):
                sb.ws_drop({'snap_id': folder.name}, Path(d))
            self.assertTrue(folder.exists())

    def test_failed_removal_keeps_directory_and_record(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.object(sb, 'SB_HOME', Path(d)):
            folder = sb._snap_root() / 's-123456789abc'
            folder.mkdir(parents=True)
            sb._ws_meta_dir().mkdir()
            marker = sb._ws_meta_dir() / (folder.name + '.json')
            marker.write_text(json.dumps(dict(snap_id=folder.name, wt_dir=str(folder.resolve()), dest_repo=d)))
            g = mock.Mock(gdir=Path(d))
            g.run.return_value = (1, b'', 'locked')
            with mock.patch.object(sb, 'folder_of', return_value='project'), mock.patch.object(
                    sb, '_ws_open', return_value=(g, Path(d), {})), self.assertRaises(sb.RpcError):
                sb.ws_drop({'snap_id': folder.name}, Path(d))
            self.assertTrue(marker.exists() and folder.exists())
            self.assertEqual(g.run.call_count, 1)

    def test_reference_cleanup_at_shared_root(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.object(sb, 'SB_HOME', Path(d)):
            folder = sb._snap_root() / 's-123456789abc'
            sb._ws_meta_dir().mkdir(parents=True)
            marker = sb._ws_meta_dir() / (folder.name + '.json')
            marker.write_text(json.dumps(dict(snap_id=folder.name, wt_dir=str(folder.resolve()), dest_repo=d)))
            g = mock.Mock(gdir=Path(d), cut=False)
            g.run.return_value = (0, b'', '')
            with mock.patch.object(sb, 'folder_of', return_value=''), mock.patch.object(
                    sb, '_ws_open', return_value=(g, Path(d), {})) as opened:
                sb.ws_drop({'snap_id': folder.name}, Path(d))
            opened.assert_called_once_with({'folder': ''}, Path(d))
            self.assertEqual(g.run.call_args.args[:2], ('update-ref', '-d'))
            self.assertFalse(marker.exists())

    def test_drop_retry_keeps_record_if_repo_is_unavailable(self):
        with tempfile.TemporaryDirectory() as d, mock.patch.object(sb, 'SB_HOME', Path(d)):
            folder = sb._snap_root() / 's-123456789abc'
            sb._ws_meta_dir().mkdir(parents=True)
            marker = sb._ws_meta_dir() / (folder.name + '.json')
            marker.write_text(json.dumps(dict(snap_id=folder.name, wt_dir=str(folder.resolve()), dest_repo=d)))
            with mock.patch.object(sb, 'folder_of', return_value='project'), mock.patch.object(
                    sb, '_ws_open', return_value=(None, 'privacy', 'locked')), self.assertRaises(sb.RpcError):
                sb.ws_drop({'snap_id': folder.name}, Path(d))
            self.assertTrue(marker.exists())

    def test_partial_status_is_unknown(self):
        g = mock.Mock(gdir=Path('.'), cut=True)
        g.run.return_value = (0, b'', '')
        with mock.patch.object(sb, '_ws_open', return_value=(g, None, {})), mock.patch.object(
                sb, 'plain_text', return_value=''), mock.patch.object(sb, '_git_new', return_value=[]):
            self.assertFalse(sb.project_status({}, None)['known'])
            g.cut = False
            with mock.patch.object(sb, '_git_new', side_effect=sb._NewFilesUnreadable('check access')):
                self.assertFalse(sb.project_status({}, None)['known'])

    def test_unreadable_directory_is_not_empty(self):
        g = mock.Mock(top=Path('.'), files=set())
        g.text.return_value = ''
        g.ignored.return_value = set()
        with mock.patch.object(sb.os, 'scandir', side_effect=PermissionError), self.assertRaises(sb.RpcError):
            sb._git_new(g, float('inf'))

    def test_missing_repo_evidence_blocks_copy(self):
        g = mock.Mock(raw_conf={'remote.origin.promisor': 'true'}, cut=True)
        g.run.return_value = (0, b'', '')
        with self.assertRaises(sb.RpcError):
            sb._ws_is_partial_missing(g)
        with mock.patch.object(sb, 'git_project', return_value={}), self.assertRaises(sb.RpcError):
            sb._ws_repo_info(g, None)


class SnapshotFailures(unittest.TestCase):
    setUp = ws.WorkspaceSnapshotTests.setUp
    tearDown = ws.WorkspaceSnapshotTests.tearDown
    _make_pair = ws.WorkspaceSnapshotTests._make_pair
    _rpc = ws.WorkspaceSnapshotTests._rpc

    def test_failed_or_short_lists_and_blobs_block_copy(self):
        src, _, _ = self._make_pair()
        (src / 'both.txt').write_text('changed')
        ws._git(src, 'add', 'both.txt')
        original = sb._Git.run
        for verb, prefix, message in (
                ('ws_probe', ('ls-files', '-u'), 'merge conflicts'),
                ('ws_probe', ('diff-index', '--cached'), 'staged changes'),
                ('ws_snapshot', ('diff-files',), 'unstaged changes'),
                ('ws_snapshot', ('ls-files', '-s', '-z', '--'), 'staged entry'),
                ('ws_snapshot', ('cat-file', 'blob'), 'staged file')):
            def fail(g, *args, **kw):
                if args[:len(prefix)] == prefix:
                    g.cut = verb == 'ws_snapshot'
                    return (0 if g.cut else 1), b'', ''
                return original(g, *args, **kw)
            with self.subTest(prefix=prefix), mock.patch.object(sb._Git, 'run', fail):
                reply = self._rpc(verb, folder=src.name)
                if prefix == ('ls-files', '-u'):
                    self.assertFalse(reply['can_snapshot'])
                    self.assertIn(message, reply['reason'])
                else:
                    self.assertIn(message, reply.get('error', ''))

    def test_large_complete_partial_clone_can_be_verified(self):
        src, _, _ = self._make_pair()
        ws._git(src, 'config', 'remote.origin.promisor', 'true')
        original = sb._Git.run

        def small_cap(g, *args, **kw):
            if args[:3] == ('rev-list', '--objects', '--missing=print'):
                kw['cap'] = 1
            return original(g, *args, **kw)

        with mock.patch.object(sb._Git, 'run', small_cap):
            reply = self._rpc('ws_probe', folder=src.name)
        self.assertTrue(reply.get('can_snapshot'), reply)

    def test_rollback_preserves_changed_reference(self):
        src, dst, _ = self._make_pair()
        snap = self._rpc('ws_snapshot', folder=src.name)
        ref = 'refs/switchboard/snap/' + snap['snap_id']

        def mismatch(*args):
            ws._git(dst, 'update-ref', ref, 'HEAD')
            return 0, ['bad'], []

        with mock.patch.object(sb, '_ws_verify_tree', side_effect=mismatch):
            reply = self._rpc('ws_apply', folder=dst.name, **{k: snap[k] for k in (
                'snap_id', 'bundle_b64', 'ignored_b64', 'repo', 'branch', 'head', 'detached', 'unborn', 'manifest')})
        self.assertIn('verification failed', reply.get('error', ''))
        self.assertEqual(ws._git(dst, 'rev-parse', ref), ws._git(dst, 'rev-parse', 'HEAD'))

    def test_oversize_bundle_rejected_before_read(self):
        src, _, _ = self._make_pair()
        read = Path.read_bytes

        def guarded(p):
            self.assertNotEqual(p.name, 'snap.bundle')
            return read(p)

        with mock.patch.object(Path, 'read_bytes', guarded):
            reply = self._rpc('ws_snapshot', folder=src.name, max_bytes=1)
        self.assertIn('too large', reply.get('error', ''))

    def test_existing_snapshot_ref_is_not_replaced(self):
        src, dst, _ = self._make_pair()
        snap = self._rpc('ws_snapshot', folder=src.name)
        ref = 'refs/switchboard/snap/' + snap['snap_id']
        ws._git(dst, 'update-ref', ref, 'HEAD')
        reply = self._rpc('ws_apply', folder=dst.name, **{k: snap[k] for k in (
            'snap_id', 'bundle_b64', 'ignored_b64', 'repo', 'branch', 'head', 'detached', 'unborn', 'manifest')})
        self.assertFalse(reply['ok'])
        self.assertEqual(ws._git(dst, 'rev-parse', ref), ws._git(dst, 'rev-parse', 'HEAD'))

    def test_unborn_drop_does_not_touch_a_project_reference(self):
        _, dst, _ = self._make_pair()
        folder = sb._snap_root() / 's-123456789abc'
        folder.mkdir(parents=True)
        sb._ws_meta_dir().mkdir()
        marker = sb._ws_meta_dir() / (folder.name + '.json')
        marker.write_text(json.dumps(dict(snap_id=folder.name, wt_dir=str(folder), dest_repo=str(dst), unborn=True)))
        ref = 'refs/switchboard/snap/' + folder.name
        ws._git(dst, 'update-ref', ref, 'HEAD')
        reply = self._rpc('ws_drop', snap_id=folder.name)
        self.assertTrue(reply['ok'], reply)
        self.assertFalse(folder.exists() or marker.exists())
        self.assertEqual(ws._git(dst, 'rev-parse', ref), ws._git(dst, 'rev-parse', 'HEAD'))
