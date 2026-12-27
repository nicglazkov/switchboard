"""Connection setup with a fake control API. No listeners or network access."""
import importlib.util
import sys
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
import nodes, server  # noqa: E402

spec = importlib.util.spec_from_file_location('connection_setup', ROOT / 'scripts/install/setup.py')
setup = importlib.util.module_from_spec(spec)
spec.loader.exec_module(setup)


class Connections(unittest.TestCase):
    def test_home_view_only_exposes_public_fields(self):
        app = Mock()
        app.feat.get.return_value = None
        row = dict(method='custom', url='https://relay.example', available=False,
                   source='settings', active=True)
        with patch.object(nodes, 'control_call', return_value=dict(row, private='hidden')) as call:
            self.assertEqual(server.App.get(app, '/api/connections'), dict(row, ok=True))
            call.assert_called_once_with('GET', '/connection', timeout=5, control=None)
        with patch.object(nodes, 'control_call', return_value={}):
            with self.assertRaises(server.HttpError):
                server.App.get(app, '/api/connections')

    def test_local_choices(self):
        with patch.object(nodes, 'control_call') as call:
            for method in ('tailscale', 'same_network', 'switchboard', 'custom'):
                nodes.set_connection(method, 'https://relay.example')
                value = 'https://relay.example' if method == 'custom' else method
                call.assert_called_with('POST', '/relay', {'url': value}, control=None)
            for url in ('http://relay.example', 'https://name@relay.example', ''):
                with self.assertRaises(ValueError):
                    nodes.set_connection('custom', url)
            self.assertEqual(call.call_count, 4)

    def test_quiet_later_back_and_unavailable(self):
        helper = Mock()
        helper.connection.return_value = {'available': False}
        setup.step_connection(setup.Ask(yes=True), helper)
        helper.connection.assert_not_called()
        output = []
        for inputs in ([''], ['2', '1', '1']):
            setup.step_connection(setup.Ask(inp=Mock(side_effect=inputs), out=output.append), helper)
        helper.set_connection.assert_not_called()
        self.assertIn("Switchboard relay isn't available yet. Use Tailscale or connect on the same network.", output)
        setup.step_connection(setup.Ask(inp=Mock(side_effect=['3', 'https://relay.example', '2']), out=output.append), helper)
        helper.set_connection.assert_called_once_with('custom', 'https://relay.example')
        helper.connection.return_value = {'available': True}
        setup.step_connection(setup.Ask(inp=Mock(side_effect=['5', '2']), out=output.append), helper)
        helper.set_connection.assert_called_with('switchboard', None)

    def test_file_boundaries_and_bypass(self):
        slow, stop = nodes.RELAY_SLOW_BYTES, nodes.RELAY_STOP_BYTES
        for mode in ('same_network', 'tailscale', 'custom'):
            self.assertTrue(nodes.relay_file(mode, stop, 1, available=True)['fits'])
        self.assertTrue(nodes.relay_file('switchboard', stop, 1)['fits'])
        def decision(used, size):
            return nodes.relay_file('switchboard', used, size, available=True)
        self.assertFalse(decision(slow - 1, 1)['slow'])
        self.assertTrue(decision(slow - 1, 2)['slow'])
        self.assertTrue(decision(stop - 1, 1)['fits'])
        self.assertFalse(decision(stop - 1, 2)['fits'])
        with self.assertRaises(ValueError):
            decision(None, 1)
