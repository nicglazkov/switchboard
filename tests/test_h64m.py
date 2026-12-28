"""Helper regressions for Codex board rows, handoff, idle checks and account removal."""
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from tests.helpers import fresh_sb


class CodexRecovery(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.sb = fresh_sb(self.root)

    def test_handoff_includes_latest_request_and_answer(self):
        sb = self.sb
        sid = '11111111-2222-3333-4444-555555555555'
        with mock.patch.object(sb, 'codex_files', return_value={sid: {'path': 'unused', 'size': 1}}), \
                mock.patch.object(sb, 'codex_head', return_value=dict(first_prompt='Goal', first_ts=1, style='messages', cwd='')), \
                mock.patch.object(sb, 'codex_tail_info', return_value=dict(last_ts=3, ctx=0, model='', tokens=None)), \
                mock.patch.object(sb, 'codex_names', return_value={}), \
                mock.patch.object(sb, 'codex_tail_items', return_value=[
                    dict(k='user', text='Leave the draft alone'), dict(k='text', text='Saved a separate copy')]):
            note = sb._codex_handoff_text(sid, {})
        self.assertIn('Leave the draft alone', note)
        self.assertIn('Saved a separate copy', note)

    def test_disappearing_transcript_keeps_hook_status(self):
        row = dict(status='idle', event='Stop', transcript=str(self.root / 'gone'))
        self.assertEqual(self.sb.codex_status_now(row, 1, dict(turn_open=None)), 'idle')

    def test_bad_run_does_not_break_pruning(self):
        with mock.patch.object(self.sb, 'codex_state', return_value=self.root):
            runs = self.root / 'runs'
            runs.mkdir()
            bad = runs / 'bad.json'
            bad.write_text('[1]', encoding='utf-8')
            self.sb.codex_prune(123)
            self.assertTrue(bad.exists())

    def test_unknown_run_prevents_removal(self):
        sb = self.sb
        (self.root / 'runs').mkdir()
        with mock.patch.object(sb, 'codex_alive', return_value={'1' * 20}), \
                mock.patch.object(sb, 'codex_state', return_value=self.root), \
                mock.patch.object(sb, 'codex_is_own', return_value=False), \
                mock.patch.object(sb, 'codex_uninstall_home', side_effect=AssertionError), \
                mock.patch.object(sb, 'account_key_put') as key, \
                mock.patch.object(sb, 'accounts_update', side_effect=AssertionError):
            with self.assertRaises(sb.RpcError):
                sb.codex_account_remove(dict(id='work', home=str(self.root)), {}, 0)
            key.assert_not_called()

    def test_live_run_without_account_prevents_removal(self):
        sb = self.sb
        run = '1' * 20
        sb._jput(sb._codex_run_path(run), {'run': run})
        with mock.patch.multiple(sb, codex_alive=lambda *a: {run}, codex_is_own=lambda a: False,
                                 codex_uninstall_home=mock.DEFAULT, account_key_put=mock.DEFAULT,
                                 accounts_update=mock.DEFAULT, search_tidy=mock.DEFAULT) as calls:
            with self.assertRaises(sb.RpcError):
                sb.codex_account_remove(dict(id='work', home=str(self.root)), {}, 0)
            calls['codex_uninstall_home'].assert_not_called()
            calls['accounts_update'].assert_not_called()

    def test_unrelated_json_does_not_block_removal(self):
        sb = self.sb
        run = '1' * 20
        sb._jput(sb._codex_run_path(run), {'run': run, 'account': 'other'})
        (sb.codex_state() / 'runs' / 'notes.json').write_bytes(b'[]')
        with mock.patch.multiple(sb, codex_alive=lambda *a: {run}, codex_is_own=lambda a: False,
                                 codex_uninstall_home=mock.DEFAULT, account_key_put=mock.DEFAULT,
                                 accounts_update=mock.DEFAULT, search_tidy=mock.DEFAULT):
            result = sb.codex_account_remove(dict(id='work', home=str(self.root)), {}, 0)
        self.assertEqual(result['removed'], 'work')

    def test_large_project_config_prevents_automatic_stop(self):
        sb = self.sb
        folder = self.root / '.codex'
        folder.mkdir()
        (folder / 'config.toml').write_bytes(b' ' * (sb.PLAIN_MAX + 1))
        with mock.patch.object(sb, 'codex_homes', return_value=[]), mock.patch.object(sb, '_is_codex', return_value=True):
            self.assertIsNone(sb._codex_work(dict(cwd=str(self.root)), 1, {2: dict(ppid=1)}))
