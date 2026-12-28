"""Offline checks for per-home file accounting and the shared egress gate."""
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import Mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
import relay_files as files  # noqa: E402
try:
    from scripts.relay import guard  # noqa: E402
except ImportError:
    raise unittest.SkipTest('the public copy does not have the shared service guard')


class RelayFiles(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.meter = files.Meter(self.root)
        self.nodes = Mock()
        self.state = dict(method='switchboard', path='relay', url='https://relay.example')
        self.nodes.control_call.return_value = self.state
        self.nodes.devices.return_value = {'devices': []}
        self.gate = Mock(return_value=True)

    def admit(self, size, commit=True):
        return files.admit(self.root, self.nodes, 1234, 'work', size, commit, self.gate)

    def test_exact_limit_and_restart(self):
        self.admit(files.HARD - 1)
        self.admit(1, False)
        self.assertEqual(files.Meter(self.root).take()['left'], 1)
        self.admit(1)
        self.assertEqual(files.Meter(self.root).take()['left'], 0)
        for commit in (True, False):
            with self.assertRaisesRegex(files.Refused, '1 GB'):
                self.admit(1, commit)

    def test_throttle_only_bytes_above_soft_limit(self):
        self.assertEqual(self.admit(files.SOFT - 7)[1], 0)
        meter, slow = self.admit(files.RATE + 7)
        self.assertEqual(slow, files.RATE)
        meter.clock = lambda: 1
        meter.sleep = Mock()
        meter.pace(slow)
        meter.sleep.assert_called_once_with(1)
        self.assertEqual(self.admit(1)[1], 1)

    def test_new_month_and_separate_home(self):
        m = files.Meter(self.root, lambda: '2026-12')
        m.take(files.HARD, True)
        second = self.root / 'other'
        second.mkdir()
        self.assertEqual(files.Meter(second, lambda: '2026-12').take(1, True)['used'], 1)
        jan = files.Meter(self.root, lambda: '2027-01')
        self.assertEqual(jan.take()['left'], files.HARD)
        self.assertEqual(jan.take(1, True)['used'], 1)

    def test_last_byte_cannot_be_claimed_twice(self):
        self.admit(files.HARD - 1)

        def claim(_):
            try:
                files.Meter(self.root).take(1, True)
                return True
            except files.Refused:
                return False

        with ThreadPoolExecutor(2) as workers:
            self.assertEqual(sum(workers.map(claim, range(2))), 1)

    def test_direct_private_and_local_traffic_never_count(self):
        for path, method in [('direct', 'switchboard'), ('local', 'switchboard'), ('relay', 'custom'),
                             ('direct', 'tailscale'), ('direct', 'same_network')]:
            self.state.update(path=path, method=method)
            self.assertEqual(self.admit(files.HARD + 1), (None, 0))
        self.gate.assert_not_called()
        self.assertFalse(self.meter.db.exists())

    def test_second_leg_uses_the_actual_transport(self):
        import server
        from unittest.mock import patch
        app = Mock(state_dir=self.root)
        app.fleet.machines = {'work': {'target': 'me@work'}, 'other': {'target': 'node:work'}}
        handler = object.__new__(server.make_handler(app))
        handler.client_address = ('127.0.0.1', 1234)
        with patch.object(files, 'admit', return_value=(None, 0)) as check:
            handler._file('work', 3)
            self.assertIsNone(check.call_args.args[3])
            handler._file('other', 3)
            self.assertEqual(check.call_args.args[3], 'work')
            app.fleet.own_machine.return_value = 'work'
            handler._file('other', 3)
            self.assertIsNone(check.call_args.args[3])

    def test_second_leg_and_guard(self):
        self.state['path'] = 'direct'
        self.nodes.devices.return_value = {'devices': [{'machine': 'work', 'path': 'relay'}]}
        self.gate.return_value = False
        with self.assertRaisesRegex(files.Refused, 'Chats still work'):
            self.admit(9)
        self.assertFalse(self.meter.db.exists())
        self.gate.return_value = True
        self.admit(9)
        self.state['path'] = 'relay'
        self.admit(9)
        self.assertEqual(self.meter.take()['used'], 18)
        self.gate.assert_called_with(self.state['url'])

    def test_unknown_path_waits(self):
        self.state['path'] = 'checking'
        with self.assertRaisesRegex(files.Refused, 'checking'):
            self.admit(1)
        self.gate.assert_not_called()

    def test_egress_restart_reboot_and_month_boundary(self):
        state = guard.advance(None, '2026-12', 'a', guard.LIMIT - 2)
        state = guard.advance(state, '2026-12', 'a', guard.LIMIT - 1)
        self.assertEqual(state['total'], guard.LIMIT - 1)
        state = guard.advance(state, '2026-12', 'b', 1)
        self.assertEqual(state['total'], guard.LIMIT)
        self.assertEqual(guard.advance(state, '2027-01', 'b', 7)['total'], 6)
