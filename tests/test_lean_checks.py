import unittest
from pathlib import Path

if not (Path(__file__).resolve().parents[1] / 'scripts/checks/repeat_suites.py').is_file():
    raise unittest.SkipTest('Private suite checks are absent from the export')

from scripts.checks.repeat_suites import outcomes, recoveries
from scripts.checks.tries.diagnostics import installer_reason


class LeanChecks(unittest.TestCase):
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

    def test_rust_retry_must_be_in_the_same_binary(self):
        def run(binary, result):
            return outcomes([f'Running unittests src/lib.rs ({binary})', f'test tests::link ... {result}'], True)
        runs = [run('node', 'FAILED'), run('core', 'ok'), run('node', 'ok')]
        self.assertEqual(list(recoveries(runs)), [('node tests::link', 1, 3)])
