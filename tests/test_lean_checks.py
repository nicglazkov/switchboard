import unittest
from pathlib import Path

if not (Path(__file__).resolve().parents[1] / 'scripts/checks/repeat_suites.py').is_file():
    raise unittest.SkipTest('Private suite checks are absent from the export')

from scripts.checks.repeat_suites import outcomes, recoveries
from scripts.checks.tries.diagnostics import installer_reason


class LeanChecks(unittest.TestCase):
    def test_list_time_is_the_mean_of_ten_calls(self):
        from unittest import mock
        from scripts.checks.tries import run
        result = mock.Mock(returncode=0, stdout='TRY_LIST_NS 12340000\nTRY_OK\n')
        with mock.patch.object(run, 'child', return_value=result):
            status, detail = run.python_checks(['example'], 'idle', 1)
        self.assertEqual(status, 'PASS')
        self.assertIn('ten list calls 12.34 ms, mean 1.234 ms per list', detail)

    def test_only_known_installer_reasons_leave_the_fixture(self):
        self.assertEqual(installer_reason('--- logs: /private/path [Errno 98] Address already in use'), 'address_in_use')
        self.assertEqual(installer_reason('Permission denied before logs: /private/path'), 'unknown')
        self.assertEqual(installer_reason('--- logs: /private/path Permission denied'), 'permission_denied')

    def test_a_skip_or_other_test_cannot_clear_a_failure(self):
        runs = [outcomes([line], False) for line in (
            'test_link (tests.node.Link) ... FAIL',
            "test_link (tests.node.Link) ... skipped 'offline'",
            'test_link (tests.other.Link) ... ok',
            'test_link (tests.node.Link.test_link) ... ok')]
        self.assertEqual(list(recoveries(runs)), [('tests.node.Link.test_link', 1, 4)])

    def test_output_between_the_test_name_and_verdict_does_not_hide_a_retry(self):
        name = 'test_upload (tests.chat.Image.test_upload) ... message from fixture'
        runs = [outcomes([name, 'details', 'ERROR'], False), outcomes([name, 'ok'], False)]
        self.assertEqual(list(recoveries(runs)), [('tests.chat.Image.test_upload', 1, 2)])

    def test_removal_can_use_the_windows_load_fixture_without_delaying_the_link(self):
        from unittest import mock
        from scripts.checks.tries import run
        binary = str(Path.cwd() / 'switchboard_node-abc.exe')
        listing = mock.Mock(returncode=0, stdout='keys::tests::remove: test\n')
        passed = mock.Mock(returncode=0, stdout='test result: ok. 1 passed; 0 failed; 0 ignored;')
        with mock.patch.dict(run.os.environ, SB_NODE_TEST_BIN=binary, SB_TRY_CPU='1'), \
                mock.patch.object(run, 'SYSTEM', 'windows'), mock.patch.object(Path, 'is_file', return_value=True), \
                mock.patch.object(run, 'child', side_effect=[listing] + [passed] * 12) as child, \
                mock.patch.object(run, 'ThreadPoolExecutor') as pool, mock.patch.object(run.threading, 'Thread') as busy, \
                mock.patch('builtins.print'):
            pool.return_value.__enter__.return_value.map.side_effect = map
            status, detail = run.rust_checks(713, 'node', ['remove'], 'removal')
        self.assertEqual(status, 'PASS')
        self.assertIn('12 runs', detail)
        busy.return_value.start.assert_called_once()
        busy.return_value.join.assert_called_once()
        self.assertEqual(child.call_count, 13)
        self.assertTrue(all(not call.kwargs['delay_link'] for call in child.call_args_list[1:]))

    def test_rust_retry_must_be_in_the_same_binary(self):
        def run(binary, result):
            return outcomes([f'Running unittests src/lib.rs ({binary})', f'test tests::link ... {result}'], True)
        runs = [run('node', 'FAILED'), run('core', 'ok'), run('node', 'ok')]
        self.assertEqual(list(recoveries(runs)), [('node tests::link', 1, 3)])
