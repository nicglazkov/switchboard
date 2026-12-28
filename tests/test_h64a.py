"""Regressions for helper state, transcript reads and restart messages."""
import errno
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from tests.helpers import fresh_sb


class HelperState(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.sb = fresh_sb(self.root)

    def test_disk_error_does_not_replace_last_good_state(self):
        p = self.root / 'state.json'
        p.write_bytes(b'{}')
        for code in (errno.EIO, errno.ENOSPC):
            with mock.patch.object(self.sb.os, 'fsync', side_effect=OSError(code, 'write failed')):
                with self.assertRaises(OSError):
                    self.sb._jput(p, {'new': True})
            self.assertEqual(p.read_bytes(), b'{}')
            self.assertFalse(list(self.root.glob('*.tmp')))
        with mock.patch.object(self.sb.os, 'fsync', side_effect=OSError(errno.EINVAL, 'unsupported')):
            self.sb._jput(p, {'new': True})
        self.assertEqual(self.sb._jget(p), {'new': True})

    def test_flush_error_is_not_an_unsupported_sync(self):
        stream = mock.Mock()
        stream.flush.side_effect = OSError(errno.EINVAL, 'flush failed')
        with self.assertRaises(OSError):
            self.sb._to_disk(stream)
        stream.fileno.assert_not_called()

    def test_takeover_cannot_replace_a_new_owner_after_disappearance(self):
        p = self.root / 'queue.lock'
        p.write_bytes(b'1')
        read = self.sb._lock_read
        def race(path):
            if path.with_name(path.name + '.takeover').exists():
                path.unlink()
                self.assertTrue(self.sb.lock_take(path, 100, 10, mine=False))
                return None  # the second read saw the gap just before the new owner arrived
            return read(path)
        with mock.patch.object(self.sb, '_lock_read', side_effect=race):
            self.assertFalse(self.sb.lock_take(p, 100, 10))
        self.assertIsNone(read(p)['pid'])

    def test_retry_waiting_question_after_read_failure_without_a_new_write(self):
        p = self.root / 'chat.jsonl'
        with mock.patch.object(self.sb, '_tail_lines', return_value=(b'', [])):
            self.assertEqual(self.sb.waiting_tail(p, 100), [])
        p.write_bytes(b'{"type":"assistant","message":{"content":"Which folder?"}}')
        self.assertEqual(self.sb.waiting_tail(p, 100), ['Which folder?'])

    def test_carry_read_and_remove_must_both_succeed(self):
        for method in ('read_bytes', 'unlink'):
            self.sb.carry_set('chat', 'continue', 100)
            original = getattr(Path, method)
            def fail(p, *a, **kw):
                if p.name == 'chat.carry.json':
                    raise OSError(errno.EIO, 'busy')
                return original(p, *a, **kw)
            with mock.patch.object(Path, method, fail):
                with self.assertRaises(OSError):
                    self.sb.carry_take('chat', 101)
            self.assertEqual(self.sb.carry_take('chat', 102), 'continue')
            self.assertIsNone(self.sb.carry_take('chat', 103))

    def test_busy_restart_claim_keeps_the_original_message(self):
        sb = self.sb
        sb.carry_set('chat', 'continue', 100)
        with sb.held(sb.paths()['state'] / 'chat.carry.json') as claim, mock.patch.object(sb, '_hook_wait', 0):
            self.assertTrue(claim.got)
            with self.assertRaises(OSError):
                sb.carry_set('chat', 'new', 101)
            with self.assertRaises(OSError):
                sb.carry_take('chat', 101)
        self.assertEqual(sb.carry_take('chat', 102), 'continue')

    def test_chrome_delta_with_incomplete_names(self):
        p = self.root / 'chat.jsonl'
        for names, expected in [({}, None), ({'addedNames': [1]}, None), ({'addedNames': 'claude-in-chrome'}, True),
                                ({'removedNames': ['claude-in-chrome']}, False)]:
            row = dict(type='attachment', attachment=dict(type='mcp_instructions_delta', **names))
            p.write_text(json.dumps(row), encoding='utf-8')
            self.assertIs(self.sb.transcript_stats(p)['chrome_loaded'], expected)

    def test_unusual_records_do_not_hide_the_next_message(self):
        p = self.root / 'chat.jsonl'
        rows = [
            {'type': 'assistant', 'timestamp': 1, 'message': {'usage': 'unknown'}},
            {'type': 'attachment', 'attachment': 1},
            {'type': 'attachment', 'attachment': {'type': 'mcp_instructions_delta', 'addedNames': 1}},
            {'type': 'system', 'subtype': 'compact_boundary', 'compactMetadata': 'unknown'},
            {'type': 'assistant', 'message': {'usage': {'input_tokens': 'unknown'}}},
            {'type': 'user', 'message': {'content': 'continue'}},
            {'type': 'assistant', 'message': {'usage': {'input_tokens': 12}}},
        ]
        p.write_text('\n'.join(map(json.dumps, rows)), encoding='utf-8')
        stats = self.sb.transcript_stats(p)
        self.assertIsNone(stats['chrome_loaded'])
        self.assertEqual(stats['last_prompt'], 'continue')
        self.assertEqual(stats['ctx_tokens'], 12)
