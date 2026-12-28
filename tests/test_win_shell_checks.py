"""Only a refused shell in the actual fixture permits a Windows skip."""
import subprocess
import unittest
from unittest import mock

from tests import helpers


DENIAL = "fatal error - couldn't create signal pipe, Win32 error 5"


class ShellChecks(unittest.TestCase):
    def test_only_the_exact_failed_signal_pipe_denial_skips(self):
        with mock.patch.object(helpers.os, 'name', 'nt'):
            for err in (DENIAL, (DENIAL + '\r\nfatal: child failed').encode()):
                with self.assertRaisesRegex(unittest.SkipTest, 'Git shell'):
                    helpers.check_shell_denial(subprocess.CalledProcessError(1, 'git', stderr=err), 'Git shell')
            for code, err in ((0, DENIAL), (1, DENIAL + '0'), (1, 'access denied'),
                              (1, "couldn't create signal pipe\nWin32 error 5"), (1, None)):
                helpers.check_shell_denial(subprocess.CompletedProcess('git', code, stderr=err), 'Git shell')
        with mock.patch.object(helpers.os, 'name', 'posix'):
            helpers.check_shell_denial(subprocess.CompletedProcess('git', 1, stderr=DENIAL), 'Git shell')

    @mock.patch.object(helpers, 'installer_bash', return_value='git/bin/bash.exe')
    @mock.patch('subprocess.run')
    def test_runs_the_requested_command_and_keeps_other_failures(self, run, bash):
        with mock.patch.object(helpers.os, 'name', 'nt'):
            run.return_value = subprocess.CompletedProcess('bash', 3, stderr='script failed')
            result = helpers.run_installer_bash('hook', text=True)
            run.assert_called_once_with([bash.return_value, '-c', 'hook'], text=True)
            self.assertEqual(result.returncode, 3)
            run.return_value = subprocess.CompletedProcess('bash', 1, stderr=DENIAL)
            with self.assertRaisesRegex(unittest.SkipTest, 'Bash'):
                helpers.run_installer_bash('hook')
            run.side_effect = FileNotFoundError
            with self.assertRaises(FileNotFoundError):
                helpers.run_installer_bash('hook')
            bash.return_value = 'bash'
            with self.assertRaisesRegex(unittest.SkipTest, 'find Bash'):
                helpers.run_installer_bash('hook')
            run.assert_called_with(['bash', '-c', 'hook'])
