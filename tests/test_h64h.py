"""Regression checks for the helper's probes, launcher questions and remote runs."""
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

from tests.helpers import fresh_sb


class HelperRecovery(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.sb = fresh_sb(folder.name)

    def test_adb_reads_one_frame_and_does_not_count_incomplete_answers(self):
        with mock.patch.object(self.sb.socket, 'create_connection') as connect:
            sock = connect.return_value.__enter__.return_value
            body = b'one\tdevice\n'
            sock.recv.side_effect = [b'OK', b'AY000b', body]
            self.assertEqual(self.sb._adb_devices(), 1)
            sock.recv.side_effect = [b'OKAY0020', body, b'']
            self.assertIsNone(self.sb._adb_devices())
            sock.recv.side_effect = [TimeoutError()]
            self.assertIsNone(self.sb._adb_devices())

    def test_repo_discovery_checks_time_before_probing_children(self):
        root, cut = mock.Mock(), []
        root.iterdir.return_value = [Path('one'), Path('two')]
        with mock.patch.object(self.sb, '_asks_first', return_value=False) as probe:
            self.assertEqual(self.sb._repos(root, budget=-1, cut=cut), [])
            probe.assert_not_called()
        self.assertTrue(cut)
        root.iterdir.side_effect = PermissionError()
        cut.clear()
        self.assertEqual(self.sb._repos(root, cut=cut), [])
        self.assertTrue(cut)

    def test_unreadable_child_does_not_hide_later_checkouts(self):
        sb = self.sb
        root, cut = Path('projects'), []
        children = [root / 'busy', root / 'locked', root / 'working']
        with mock.patch.object(Path, 'iterdir', return_value=children), \
                mock.patch.object(sb, '_asks_first', return_value=False), \
                mock.patch.object(sb, '_follow', return_value=None), \
                mock.patch.object(sb, 'entry_is_dir', side_effect=[PermissionError(), True, True]), \
                mock.patch.object(Path, 'lstat', side_effect=[PermissionError(), None]), mock.patch.object(Path, 'stat'):
            self.assertEqual(sb._repos(root, cut=cut), ['working'])
        self.assertEqual(cut, [True, True])

    def test_failed_result_write_never_asks_the_same_question_again(self):
        sb = self.sb
        path = sb._asks_dir() / '123456789abc.json'
        sb._jput(path, {'prompt': 'p', 'system': 's', 'created': time.time()})
        ask = mock.Mock(return_value='ok')
        stop = threading.Event()
        with mock.patch.object(sb, '_jput', side_effect=OSError()), \
                mock.patch.object(sb.threading, 'Thread') as thread:
            def inline(*, target, args, daemon):
                return mock.Mock(start=lambda: target(*args))
            thread.side_effect = inline
            sb.ask_worker(stop, ask=ask, wait=mock.Mock(side_effect=[False, True]))
        ask.assert_called_once_with('p', 's')

    def test_remote_run_zero_wait_and_lost_poll_keep_the_id(self):
        sb = self.sb
        args = {'machine': 'work', 'command': 'echo ok', 'folder': 'app', 'wait_s': 0}
        rid = 'r-123456789abc'
        with mock.patch.object(sb, 'hub') as call:
            call.return_value = {'state': 'running'}
            out, bad = sb.mcp_tool('run_cmd', args, me='personal', sid='chat')
            self.assertFalse(bad)
            self.assertEqual(call.call_count, 1)
            self.assertEqual(out['run_id'], call.call_args.args[2]['run_id'])
            args.update(wait_s=60, run_id=rid)
            call.side_effect = [call.return_value, sb.RpcError('offline')]
            out, bad = sb.mcp_tool('run_cmd', args, me='personal', sid='chat')
            self.assertTrue(bad)
            self.assertEqual(out['run_id'], rid)
            self.assertGreater(call.call_args.kwargs['timeout'], 60)
            self.assertTrue(call.call_args_list[-2].args[2]['reattach'])
            for response in (None, {}, {'run_id': 'r-0123456789ab'}):
                call.side_effect = [call.return_value, response]
                out, bad = sb.mcp_tool('run_cmd', args, me='personal', sid='chat')
                self.assertTrue(bad)
                self.assertEqual(out['run_id'], rid)
