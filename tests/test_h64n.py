"""Helper handovers and moves under interrupted saves and overlapping calls."""
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

if not (Path(__file__).resolve().parents[1] / 'agent' / 'sb.py').is_file():
    raise unittest.SkipTest('Helper source is missing')
from tests.helpers import fresh_sb

SID = '12345678-1111-4222-8333-444444444444'
JOB = '123456789abc'


class HandoverRecovery(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.sb = fresh_sb(tmp.name)

    def test_retry_during_checks_preserves_first_launch(self):
        sb = self.sb
        d = sb._handover_dir(JOB)

        def first_finishes_checks(*args):
            self.assertFalse(sb.came_before(JOB))
            d.mkdir()
            sb._jput(d / 'info.json', {'began': 1})
            sb._handover_put(d / 'start.json', 'first')
            return None

        with mock.patch.multiple(sb, _handover_old=lambda *a: {'cwd': '.', 'agent': 'claude'},
                                 _handover_can=lambda *a, **kw: 'default', handover_apart=lambda *a: None,
                                 _handover_works=first_finishes_checks, acp_spawn=mock.DEFAULT) as mocks:
            reply = sb.handover_start({'job': JOB, 'handover': {'sid': SID}}, 1)
            mocks['acp_spawn'].assert_not_called()
        self.assertEqual(reply['job'], JOB)
        self.assertEqual((d / 'start.json').read_text(), 'first')
        self.assertEqual(sb._jget(d / 'info.json'), {'began': 1})

    def test_native_move_keeps_unicode_separators_inside_message(self):
        text = 'A\u2028B\u2029C\u0085D'
        for rewrite, row in [(self.sb._rewrite_claude_jsonl, {'sessionId': SID}),
                             (self.sb._rewrite_codex_jsonl, {'type': 'session_meta', 'payload': {'id': SID}})]:
            raw = json.dumps(dict(row, text=text), ensure_ascii=False).encode()
            self.assertEqual(json.loads(rewrite(raw, SID, 'new', '', ''))['text'], text)

    def test_failed_export_leaves_no_uncollectable_directory(self):
        sb = self.sb
        p = self.root / 'source'
        p.write_bytes(os.urandom(100000))
        with mock.patch.multiple(sb, _handover_old=lambda *a: {'agent': 'codex'},
                                 _native_chat_info=lambda *a: {'ok': True, 'path': p, 'cwd': '.', 'agent': 'codex'},
                                 _uncommitted_count=lambda *a: (0, None), codex_find=lambda *a: {'sid': SID}):
            for writer in ('_jput', '_handover_put_bytes'):
                with self.subTest(writer=writer), mock.patch.object(sb, writer, side_effect=OSError('disk full')) as save:
                    with self.assertRaisesRegex(OSError, 'disk full'):
                        sb.rpc_export_chat({'sid': SID, 'kind': 'native', 'chunk_size': 65536}, 1)
                    save.assert_called_once()
                    self.assertEqual(list(sb._exports_dir().iterdir()), [])

    def test_unreadable_project_keeps_handover(self):
        sb = self.sb
        projects = self.root / 'projects'
        hidden = projects / 'private'
        hidden.mkdir(parents=True)
        (hidden / (SID + '.jsonl')).touch()
        (projects / 'other.jsonl').touch()
        scan = os.scandir

        def unreadable(path):
            if Path(path) == hidden:
                raise PermissionError()
            return scan(path)

        with mock.patch.multiple(sb, any_account=lambda *a: {'id': 'default'}, claude_dir=lambda *a: self.root), \
                mock.patch.object(os, 'scandir', unreadable):
            self.assertFalse(sb._handover_gone(SID, {'agent': 'claude', 'account': 'default'}))

    def test_missing_archive_and_broken_archive_link_are_different(self):
        sb = self.sb
        sessions = self.root / 'sessions'
        sessions.mkdir()
        (sessions / 'other.jsonl').touch()
        info = {'agent': 'codex', 'account': 'work'}
        with mock.patch.multiple(sb, any_account=lambda *a: {'home': str(self.root)}, codex_runs=lambda: []):
            self.assertTrue(sb._handover_gone(SID, info))
            try:
                (self.root / 'archived_sessions').symlink_to(self.root / 'offline', target_is_directory=True)
            except OSError:
                self.skipTest('Cannot make a folder link here')
            self.assertFalse(sb._handover_gone(SID, info))
