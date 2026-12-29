"""Agent discovery, ACP transport and model lists without starting any program."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest import mock

from tests.helpers import fresh_sb


class AgentRecovery(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name)
        self.sb = fresh_sb(self.path)

    def test_broken_input_ends_a_turn_even_if_the_agent_stays_alive(self):
        c = self.sb.AcpClient(['fake'], self.path)
        c.p = mock.Mock()
        c.p.stdin.flush.side_effect = BrokenPipeError
        n = c._ask_for('session/prompt', {})
        with mock.patch.object(self.sb, '_acp_end_own') as end:
            c._write()
        end.assert_called_once_with(c.p)
        with self.assertRaises(self.sb.AcpGone):
            c._wait_for(n, 'session/prompt', 0)

    def test_a_full_pipe_ends_a_stuck_prompt_but_a_long_reply_can_continue(self):
        for flush in (False, True):
            c = self.sb.AcpClient(['fake'], self.path)
            c.p = mock.Mock()
            c.p.poll.return_value = None
            n = c._ask_for('session/prompt', {})
            if flush:
                c.out.put(None)
                c._write()
            with mock.patch.object(self.sb, '_acp_end_own') as end, \
                    mock.patch.object(self.sb.time, 'monotonic', return_value=float('inf')), \
                    mock.patch.object(self.sb.time, 'sleep', side_effect=StopIteration):
                if flush:
                    with self.assertRaises(StopIteration):
                        c._watch()
                    end.assert_not_called()
                    self.assertIsNone(c.why)
                else:
                    c._watch()
                    end.assert_called_once_with(c.p)
                    with self.assertRaisesRegex(self.sb.AcpGone, 'Check the chat'):
                        c._wait_for(n, 'session/prompt', None)

    def test_empty_config_update_retires_old_choices(self):
        c = self.sb.AcpClient(['fake'], self.path)
        c._set('s', {'configOptions': [{'id': 'model', 'currentValue': 'old', 'options': [{'value': 'old'}]}]})
        c._got({'method': 'session/update', 'params': {'sessionId': 's', 'update': {
            'sessionUpdate': 'config_option_update', 'configOptions': []}}}, 100)
        self.assertEqual(c.choices('s', 'model'), (None, []))
        self.assertIsNone(c.runs('s'))

    def test_null_or_missing_settings_preserve_choices(self):
        c = self.sb.AcpClient(['fake'], self.path)
        c._set('s', {'configOptions': [{'id': 'model', 'currentValue': 'old', 'options': [{'value': 'old'}]}]})
        for fields in ({}, {'configOptions': None}):
            c._got({'method': 'session/update', 'params': {'sessionId': 's', 'update': {
                'sessionUpdate': 'config_option_update', **fields}}}, 100)
            self.assertEqual(c.choices('s', 'model'), ('old', ['old']))

    def test_missing_or_old_cli_cannot_check_login(self):
        sb = self.sb
        with mock.patch.object(sb, '_agy_quiet', return_value=True), mock.patch.object(sb, '_agy_shut', return_value=False), \
                mock.patch.object(sb.subprocess, 'run') as run:
            for found in ((None, None), ('fake', '1.0.0')):
                with mock.patch.object(sb, 'agy_find', return_value=found):
                    self.assertEqual(sb.agy_now(), (None, True))
            run.assert_not_called()

    def test_failed_model_refresh_after_upgrade_retries_in_an_hour(self):
        sb, now = self.sb, 1000000
        sb._jput(sb._oc_models_file(), {'version': '2.6.7', 'at': now - 10, 'models': [{'id': 'old', 'label': 'Old'}]})
        with mock.patch.object(sb, 'oc_find', return_value=('fake', '2.6.8')), mock.patch.object(sb.time, 'time', return_value=now), \
                mock.patch.object(sb, 'oc_models_look') as look:
            sb.OpenCode().look()
            look.assert_called_once_with('fake', '2.6.8')
        self.assertFalse(sb.oc_models_due(now + 1, '2.6.8'))
        self.assertTrue(sb.oc_models_due(now + sb.AGY_MODELS_AGAIN_S, '2.6.8'))
        self.assertEqual(sb._jdict(sb._oc_models_file())['version'], '2.6.7')
