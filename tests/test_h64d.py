from pathlib import Path
from unittest.mock import patch

from tests.test_spend import SpendBase, NOW, HOUR, SID_A, SID_B, reply
from tests.test_supersede import ChatsBase


class ChatRows(ChatsBase):
    def test_replacement_never_hides_a_question(self):
        self.chat(SID_A, 'Plan', NOW - 900, NOW - 600)
        self.chat(SID_B, 'Plan (fresh)', NOW - 300, NOW - 100)
        agent = dict(sessionId=SID_A, id='12345678', kind='background', pid=9, status='waiting')
        shown, hidden, _ = self.listing(agents=[agent])
        self.assertIn(SID_A, shown)
        self.assertNotIn(SID_A, hidden)

    def test_prompt_after_separator_never_becomes_relaunch_flags(self):
        args = ['claude', '--model', 'opus', '--', '--chrome', '--effort=max']
        self.assertEqual(self.sb.flags_from_args(args), {'model': 'opus'})
        self.assertEqual(self.sb.flag_list(args), ([['--model', 'opus']], []))

    def test_recent_transcripts_indexed_once_for_old_live_chats(self):
        for i in range(6):
            self.chat(str(i), 'Plan', NOW - 100, NOW - 50)
        for sid in (SID_A, SID_B):
            old = NOW - (self.sb.LIST_DAYS + 1) * 86400
            self.chat(sid, 'Plan', old, old)
        path_type = type(self.cdir)
        stem = path_type.stem
        calls = []

        def track(path):
            calls.append(path)
            return stem.__get__(path)

        with patch.object(path_type, 'stem', property(track)):
            files = self.sb._transcripts(NOW, {SID_A, SID_B})
        self.assertEqual(len(files), 8)
        self.assertEqual(sum(len(p.stem) == 1 for p in calls), 6)


class WeeklyUsage(SpendBase):
    def test_closed_window_without_reset_keeps_other_window(self):
        report = {'limits': [{'kind': 'session', 'pct': 0}, {'kind': 'weekly_all', 'pct': 60, 'reset': NOW}]}
        limits = self.sb.account_limits(report)
        self.assertEqual((limits['five_hour'], limits['five_hour_reset'], limits['seven_day']), (0, None, 60))

    def test_scan_makes_progress_even_when_one_line_exceeds_budget(self):
        self.sb.SPEND_CHUNK = 32
        self.chat(SID_A, [reply(NOW - HOUR, 'm', input_tokens=12)])
        self.assertTrue(self.report(budget=0)['more'])
        self.assertEqual(self.report(budget=0)['total'], 12)

    def test_unreadable_transcript_does_not_report_zero(self):
        self.chat(SID_A, [reply(NOW - HOUR, 'm', input_tokens=12)])
        with patch.object(self.sb, '_spend_read', side_effect=PermissionError):
            self.assertTrue(self.report()['more'])
        self.assertEqual(self.used(), {SID_A: 12})

    def test_unreadable_project_keeps_the_scan_incomplete_and_preserves_offsets(self):
        line = reply(NOW - HOUR, 'first', input_tokens=12)
        self.chat(SID_A, [line])
        self.assertEqual(self.used(), {SID_A: 12})
        state = self.sb.paths()['state'] / 'spend.json'
        before = state.read_bytes()
        scandir = self.sb.os.scandir

        def denied(path):
            if Path(path) == self.proj:
                raise PermissionError
            return scandir(path)

        self.chat(SID_A, [reply(NOW, 'second', input_tokens=3)], mode='a')
        with patch.object(self.sb.os, 'scandir', denied):
            report = self.report()
        self.assertTrue(report['more'])
        self.assertNotIn('total', report)
        self.assertEqual(state.read_bytes(), before)
        self.assertEqual(self.used(), {SID_A: 15})

    def test_torn_id_append_then_a_resumed_copy(self):
        line = reply(NOW - HOUR, 'm', input_tokens=12)
        self.chat(SID_A, [line])
        self.assertEqual(self.used(), {SID_A: 12})
        ids = self.sb.paths()['state'] / 'spend.ids'
        ids.write_bytes(ids.read_bytes()[:3])
        self.chat(SID_B, [line])
        self.assertEqual(self.used(), {SID_A: 12})
        self.assertEqual(ids.stat().st_size, 8)

    def test_read_after_lock_sees_previous_poll(self):
        self.chat(SID_A, [reply(NOW - HOUR, 'first', input_tokens=7)])
        self.assertEqual(self.used(), {SID_A: 7})
        self.chat(SID_A, [reply(NOW - HOUR, 'next', input_tokens=9)], mode='a')
        take = self.sb.lock_take

        def finish_previous(*args, **kw):
            with patch.object(self.sb, 'lock_take', take):
                self.assertEqual(self.used(), {SID_A: 16})
            return take(*args, **kw)

        with patch.object(self.sb, 'lock_take', finish_previous):
            self.assertEqual(self.used(), {SID_A: 16})

    def test_busy_state_preserves_count_for_deleted_transcript(self):
        path = self.chat(SID_A, [reply(NOW - HOUR, 'first', input_tokens=7)])
        self.assertEqual(self.used(), {SID_A: 7})
        path.unlink()
        original = Path.open

        def busy(p, *args, **kw):
            if p.name == 'spend.json':
                raise PermissionError
            return original(p, *args, **kw)

        with patch.object(Path, 'open', busy):
            self.assertTrue(self.report()['more'])
        self.assertEqual(self.used(), {SID_A: 7})

    def test_busy_cleanup_allows_aligned_id_appends(self):
        self.sb.SPEND_IDS_TIDY = 1
        line = reply(NOW - HOUR, 'first', input_tokens=7)
        self.chat(SID_A, [line])
        self.assertEqual(self.used(), {SID_A: 7})
        ids = self.sb.paths()['state'] / 'spend.ids'
        ids.write_bytes(bytes(8) + ids.read_bytes())
        self.chat(SID_B, [line, reply(NOW, 'second', input_tokens=8)])
        replace = self.sb._write_then_replace

        def busy(path, *args, **kwargs):
            if path == ids:
                raise PermissionError
            return replace(path, *args, **kwargs)

        with patch.object(self.sb, '_write_then_replace', busy):
            self.assertEqual(self.used(), {SID_A: 7, SID_B: 8})
        self.assertEqual(ids.stat().st_size, 24)
