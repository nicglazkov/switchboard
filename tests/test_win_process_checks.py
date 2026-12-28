"""Only a concrete denial of the requested Windows operation can skip a check."""
import ctypes
import subprocess
import unittest
from unittest import mock

from tests import helpers


class WindowsProcessChecks(unittest.TestCase):
    @mock.patch('subprocess.run')
    def test_tasklist_denial_is_specific_to_the_listener(self, run):
        run.return_value = subprocess.CompletedProcess([], 1, b'', b'ERROR: Access is denied.\r\n')
        with self.assertRaises(unittest.SkipTest):
            helpers.require_process_list(413)
        self.assertIn('PID eq 413', run.call_args.args[0])
        run.return_value = subprocess.CompletedProcess([], 1, b'', b'ERROR: Invalid query')
        with self.assertRaises(subprocess.CalledProcessError):
            helpers.require_process_list(413)
        run.return_value = subprocess.CompletedProcess([], 0, b'', b'')
        helpers.require_process_list(413)  # Caller must still assert it got a name.

    @mock.patch('subprocess.run')
    def test_cim_denial_and_a_missing_command_are_different(self, run):
        run.return_value = subprocess.CompletedProcess([], 73)
        with self.assertRaises(unittest.SkipTest):
            helpers.require_wmi(415)
        self.assertIn("ProcessId=415'", run.call_args.args[0][-1])
        run.return_value = subprocess.CompletedProcess([], 1)
        with self.assertRaises(subprocess.CalledProcessError):
            helpers.require_wmi(415)
        run.return_value = subprocess.CompletedProcess([], 0)
        helpers.require_wmi(415)

    @mock.patch('subprocess.run')
    def test_job_probe_uses_the_matching_host(self, run):
        run.return_value = subprocess.CompletedProcess([], 0)
        helpers.require_job()
        self.assertEqual(run.call_args.args[0][-1], '')
        self.assertEqual(run.call_args.kwargs['creationflags'], 0)
        run.return_value = subprocess.CompletedProcess([], 73)
        with self.assertRaises(unittest.SkipTest):
            helpers.require_job(codex=True)
        self.assertTrue(run.call_args.args[0][-1].startswith('Global\\SwitchboardCodex-'))
        self.assertEqual(run.call_args.kwargs['creationflags'], 0x208)
        run.return_value = subprocess.CompletedProcess([], 1)
        with self.assertRaises(subprocess.CalledProcessError):
            helpers.require_job(codex=True)

    def test_enum_windows_needs_access_denied(self):
        with mock.patch.multiple(ctypes, create=True, WINFUNCTYPE=mock.DEFAULT, WinDLL=mock.DEFAULT,
                                 set_last_error=mock.DEFAULT, get_last_error=mock.DEFAULT, WinError=mock.DEFAULT) as api:
            enum = api['WinDLL'].return_value.EnumWindows
            enum.return_value = 0
            api['get_last_error'].return_value = 5
            with self.assertRaises(unittest.SkipTest):
                helpers.require_window_list()
            api['get_last_error'].return_value = 0
            api['WinError'].return_value = OSError('unknown error')
            with self.assertRaises(OSError):
                helpers.require_window_list()
            enum.return_value = 1
            helpers.require_window_list()

    @mock.patch('multiprocessing.connection.Client')
    @mock.patch('multiprocessing.connection.Listener')
    def test_pipe_denial_during_open_only(self, listener, client):
        denied = PermissionError()
        denied.winerror = 5
        client.side_effect = denied
        with self.assertRaises(unittest.SkipTest):
            helpers.require_named_pipe()
        self.assertEqual(listener.call_args.args[0], client.call_args.args[0])
        client.side_effect = PermissionError()
        with self.assertRaises(PermissionError):
            helpers.require_named_pipe()
        client.side_effect = None
        listener.return_value.__exit__.side_effect = denied
        with self.assertRaises(PermissionError):
            helpers.require_named_pipe()
