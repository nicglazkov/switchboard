"""Windows child temp refusals are local to the failing test's environment."""
import errno
import os
import subprocess
import sys
import unittest
from unittest import mock

from tests import helpers


class ChildTempChecks(unittest.TestCase):
    @mock.patch('subprocess.run')
    def test_only_a_confirmed_denial_skips_and_each_parent_is_checked(self, run):
        with mock.patch.object(helpers, 'os', name='os') as system:
            system.name = 'posix'
            helpers.require_child_temp({})
            run.assert_not_called()
            system.name = 'nt'
            run.return_value = subprocess.CompletedProcess([], 0, stdout='child temp denied\n')
            with self.assertRaises(unittest.SkipTest):
                helpers.require_child_temp({'TEMP': 'one'}, owner=True)
            self.assertEqual(run.call_args.kwargs['env'], {'TEMP': 'one'})
            self.assertEqual(run.call_args.args[0][-1], 'owner')
            run.return_value = subprocess.CompletedProcess([], 0, stdout='')
            helpers.require_child_temp({'TEMP': 'two'})
            self.assertEqual(run.call_args.kwargs['env'], {'TEMP': 'two'})
            self.assertEqual(run.call_args.args[0][-1], 'export')
            self.assertTrue(run.call_args.kwargs['check'])
            run.side_effect = subprocess.CalledProcessError(73, 'python')
            with self.assertRaises(subprocess.CalledProcessError):
                helpers.require_child_temp({})

    def test_probe_distinguishes_access_from_cleanup_and_other_errors(self):
        refused = PermissionError(errno.EACCES, 'denied')
        output = mock.Mock()
        opening = mock.mock_open(read_data=b'1')
        scope = {'open': opening, 'print': output}
        with mock.patch.object(sys, 'argv', ['-c', 'owner']), mock.patch('tempfile.mkdtemp', return_value='root'), \
                mock.patch('shutil.rmtree') as remove:
            opening.side_effect = refused
            exec(helpers._CHILD_TEMP, scope)
            opening.assert_called_once_with(os.path.join('root', '.sbt-pid'), 'wb')
            output.assert_called_once_with('child temp denied')
            output.reset_mock()
            opening.side_effect = PermissionError(errno.EPERM, 'other')
            with self.assertRaises(PermissionError):
                exec(helpers._CHILD_TEMP, scope)
            opening.side_effect = None
            remove.side_effect = refused
            with self.assertRaises(PermissionError):
                exec(helpers._CHILD_TEMP, scope)
            output.assert_not_called()
