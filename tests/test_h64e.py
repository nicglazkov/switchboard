import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tests.helpers import fresh_sb


class HelperReview(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name).resolve()
        self.sb = fresh_sb(tmp.name)

    def test_idle_check_only_stops_the_run_it_checked(self):
        sb = self.sb
        sid = '11111111-2222-3333-4444-555555555555'
        row = dict(sessionId=sid, id='aaaaaaaa', kind='background', status='idle', pid=123)
        req = dict(verb='stop', sid=sid, if_idle=True)
        with patch.object(sb, 'agent_dispatch', return_value=None), patch.object(sb, 'stop_bg') as stop, \
                patch.object(sb, '_wrote', return_value=1), patch.object(sb, 'stop_moved', return_value=None), \
                patch.object(sb, 'idle_stop_refusal', return_value=None), patch.object(sb, 'log_event'):
            for change in (dict(id='bbbbbbbb'), dict(pid=234), dict(account='work')):
                with patch.object(sb, 'claude_agents', side_effect=[[row], [dict(row, **change)]]):
                    self.assertFalse(sb.rpc(req, 100)['ok'])
            stop.assert_not_called()
            self.assertTrue(sb.rpc(dict(req, if_idle=False), 100, agents=[row])['ok'])
            stop.assert_called_once_with(row['id'])

    def test_non_object_trust_file_still_asks(self):
        with patch.object(self.sb, '_read_busy', return_value='[]'):
            self.assertEqual(self.sb.trust_state(self.base), 'ask')

    def test_failed_listing_is_not_an_empty_folder(self):
        sb = self.sb
        with patch.object(sb, 'machine_root', return_value=self.base), patch.object(sb, 'outside_root', return_value=False), \
                patch.object(Path, 'iterdir', side_effect=OSError):
            for read in (sb.list_files, sb.folder_children):
                with self.assertRaisesRegex(ValueError, 'Could not read'):
                    read('')

    def test_more_only_when_another_visible_entry_exists(self):
        sb = self.sb
        with patch.object(sb, 'machine_root', return_value=self.base), patch.object(sb, 'FILES_MAX', 1), \
                patch.object(sb, 'outside_root', return_value=False):
            (self.base / 'work').mkdir()
            for name in ('first', '.hidden'):
                (self.base / 'work' / name).touch()
            self.assertFalse(sb.list_files('work')['more'])
            (self.base / 'work' / 'second').touch()
            self.assertTrue(sb.list_files('work')['more'])

    def test_incomplete_preview_keeps_the_folder_expandable(self):
        root = self.base / 'root'
        child = root / 'work'
        child.mkdir(parents=True)
        with patch.object(self.sb, 'machine_root', return_value=root):
            for preview in (OSError(), iter([child / '.hidden'] * 401)):
                with patch.object(Path, 'iterdir', side_effect=[iter([child]), preview]):
                    self.assertTrue(self.sb.folder_children('')[0]['kids'])
