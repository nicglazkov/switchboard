"""Helper command, project and worker recovery. No real commands."""
import io
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'agent'))
import sb


class HelperRecovery(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.replace('SB_HOME', self.root)
        self.replace('resolve_folder', mock.Mock(return_value=self.root))
        self.replace('remote_run_granted', mock.Mock(return_value=True))

    def replace(self, key, value):
        patch = mock.patch.object(sb, key, value)
        patch.start()
        self.addCleanup(patch.stop)

    def test_unreadable_rules(self):
        for text in ('{', '{"remote_run":{"deny_patterns":"invalid"}}'):
            (self.root / 'config.json').write_text(text)
            with self.assertRaises(sb.RpcError):
                sb._cmd_policy_check('echo', self.root)

    def test_save_before_start(self):
        rid = 'r-123456789abc'
        with mock.patch.object(sb, '_run_meta_write', side_effect=OSError), mock.patch.object(sb.subprocess, 'Popen') as start:
            with self.assertRaises(sb.RpcError):
                sb.cmd_run(dict(run_id=rid, command='echo'))
            start.assert_not_called()
        self.assertFalse((self.root / 'runs' / rid).exists())

    def test_worker_pipe_closed_on_pid_save_failure(self):
        worker = mock.Mock(pid=123, stdin=io.BytesIO())
        with mock.patch.object(sb, '_run_meta_write', side_effect=[None, OSError(), None]), \
                mock.patch.object(sb.subprocess, 'Popen', return_value=worker), mock.patch.object(sb.threading, 'Thread') as thread:
            with self.assertRaises(sb.RpcError):
                sb.cmd_run(dict(run_id='r-123456789abc', command='echo'))
            self.assertTrue(worker.stdin.closed)
            thread.return_value.start.assert_called_once()

    def test_no_wait_thread_does_not_leave_a_running_reservation(self):
        rid = 'r-123456789abc'
        worker = mock.Mock(pid=123, stdin=io.BytesIO())
        with mock.patch.object(sb.subprocess, 'Popen', return_value=worker) as start, \
                mock.patch.object(sb.threading, 'Thread') as thread:
            thread.return_value.start.side_effect = RuntimeError("no threads")
            with self.assertRaises(sb.RpcError):
                sb.cmd_run(dict(run_id=rid, command='echo'))
            self.assertTrue(worker.stdin.closed)
            worker.wait.assert_called_once_with(timeout=1)
            again = sb.cmd_run(dict(run_id=rid, command='echo'))
            self.assertTrue(again['done'])
            self.assertEqual(again['state'], 'failed')
            start.assert_called_once()

    def test_growing_output(self):
        (self.root / 'result.txt').write_bytes(b'a')
        self.replace('_run_meta_read', lambda _: {'cwd': str(self.root)})
        self.replace('_ws_is_secret', lambda *a, **kw: False)
        self.replace('WS_MAX_FILE', 4)
        with mock.patch.object(Path, 'open', return_value=io.BytesIO(b'abcde')):
            with self.assertRaises(sb.RpcError):
                sb.cmd_fetch_file(dict(run_id='r-123456789abc', path='result.txt'))

    def test_preview_reads_only_prefix(self):
        dc = self.root / '.devcontainer'
        dc.mkdir()
        (dc / 'devcontainer.json').write_text('{}')
        stream = io.BytesIO(b'{}')
        with mock.patch.object(Path, 'open', return_value=stream), mock.patch.object(stream, 'read', wraps=stream.read) as read:
            sb.project_prep_plan(dict(folder='app'))
            read.assert_called_once_with(256 * 1024)

    def test_existing_worker_behind_base(self):
        repo = self.root / 'repo'
        for name, result in (('_wt_repo', repo), ('_wt_dir', self.root), ('outside_root', False),
                             ('_wt_default_base', 'stage'), ('_wt_commit', 'a' * 40), ('_worktree_main', repo),
                             ('_wt_status_info', dict(branch='sb/job/task', unsaved=False, head='b' * 40))):
            self.replace(name, mock.Mock(return_value=result))
        with self.assertRaises(sb.RpcError):
            sb.wt_create(dict(job_id='job', worker_id='task', branch='sb/job/task'))

    def test_bundle_read_limit(self):
        self.replace('_wt_repo', lambda _: self.root)
        self.replace('_git_run', lambda *a, **kw: (0, 'a' * 40, ''))
        self.replace('WT_BUNDLE_MAX', 4)
        stream = io.BytesIO(b'abcde')
        with mock.patch.object(Path, 'open', return_value=stream), mock.patch.object(stream, 'read', wraps=stream.read) as read:
            with self.assertRaises(sb.RpcError):
                sb.wt_bundle(dict(branch='sb/job/task'))
            read.assert_called_once_with(5)
