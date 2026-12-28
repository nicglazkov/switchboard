"""Helper file sharing and prompt handoff when a file changes or is busy."""
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from tests.helpers import fresh_sb


class HelperFiles(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        home = Path(tmp.name)
        self.sb = fresh_sb(home)
        self.sb._sync_roots = lambda: {'claude': home}
        self.path = home / 'CLAUDE.md'
        self.fid = 'claude:CLAUDE.md'

    def test_windows_copy_can_be_previewed_again(self):
        sb = self.sb
        with patch.object(os, 'linesep', '\r\n'):
            text = 'a\n' * (sb.SYNC_FILE_MAX // 2)
            write = sb.rpc_sync_file_write(dict(id=self.fid, text=text, expected_sha256=None), 100)
        self.assertGreater(self.path.stat().st_size, sb.SYNC_FILE_MAX)
        preview = sb._sync_read_entry(self.fid)
        self.assertEqual(preview['sha256'], write['sha256'])
        self.assertEqual(preview['text'], text)
        sb.rpc_sync_file_undo(dict(id=self.fid, backup_id=write['backup_id']), 101)
        self.assertFalse(self.path.exists())
        self.path.write_bytes(b'a' * (sb.SYNC_FILE_MAX + 1))
        self.assertTrue(sb._sync_read_entry(self.fid)['refused'])

    def test_file_changed_to_invalid_text_after_preview(self):
        sb = self.sb
        self.path.write_bytes('note \ufffd'.encode())
        previous = sb._sync_read_entry(self.fid)['sha256']
        self.path.write_bytes(b'note \xff')
        with self.assertRaises(sb.RpcError):
            sb.rpc_sync_file_write(dict(id=self.fid, text='new', expected_sha256=previous), 100)
        self.assertEqual(self.path.read_bytes(), b'note \xff')
        self.assertTrue(sb._sync_read_entry(self.fid)['refused'])

    def test_busy_answer_is_kept_and_busy_rename_waits(self):
        result, seen = self._busy_answer()
        self.assertEqual(result['hookSpecificOutput']['decision']['behavior'], 'allow')
        tick = self.sb.GATE_TICK
        self.assertEqual(seen, [100, 100 + tick, 100 + 2 * tick])

    def test_busy_rename_still_checks_if_the_terminal_answered(self):
        result, seen = self._busy_answer(stuck=True)
        self.assertIsNone(result)
        self.assertEqual(seen[-1], 100 + self.sb.GATE_SHOWN * 1.5)

    def _busy_answer(self, stuck=False):
        sb = self.sb
        sb.paths()['state'].mkdir(parents=True, exist_ok=True)
        sid, qid = 'a' * 36, 'q-' + 'b' * 32
        inp = dict(session_id=sid, tool_name='Read', tool_input={})
        digest = sb.gate_digest('Read', {})
        record = dict(sb.gate_card('Read', {}), sid=sid, id=qid, digest=digest, had=[], expires=120)
        answer = sb._gate_file(qid, '.answer')
        self.assertTrue(sb._gate_put(answer, dict(sid=sid, id=qid, digest=digest, choice='allow', at=100)))
        clock = [100]
        read, rename = sb._gate_read, os.rename
        seen = []

        def busy_read(path):
            if path == answer and not seen:
                seen.append(clock[0])
                raise PermissionError()
            return read(path)

        def busy_rename(src, dst):
            if src == answer:
                seen.append(clock[0])
                self.assertLess(len(seen), 100)
                if stuck or len(seen) == 2:
                    raise PermissionError()
            return rename(src, dst)

        sb.gate_open = lambda *args: record
        sb.claude_gate_on = lambda: True
        sb.process_table = dict
        sb._gate_read = busy_read
        with patch.object(os, 'rename', busy_rename):
            result = sb.gate_hook(inp, clock=lambda: clock[0], ping=lambda: None,
                                  agents=lambda: [dict(sessionId=sid, kind='background', status='idle')],
                                  sleep=lambda seconds: clock.__setitem__(0, clock[0] + seconds))
        return result, seen

    def test_preview_limits_read_if_file_grows_after_stat(self):
        self.path.write_bytes(b'short')
        limit = self.sb.SYNC_FILE_MAX * 2 + 1
        with patch.object(Path, 'open') as opened:
            read = opened.return_value.__enter__.return_value.read
            read.return_value = b'a' * limit
            self.assertTrue(self.sb._sync_read_entry(self.fid)['refused'])
            read.assert_called_once_with(limit)
