"""Resource checks with a fake helper home and a fake fleet."""
import json
import os
import unittest
from pathlib import Path
from unittest.mock import patch

from tests.test_supersede import ChatsBase, NOW, SID_A, SID_B
from tests.test_live_state import fleet, MACH


class WarmList(ChatsBase):
    def test_process_and_account_indexes_last_one_list(self):
        sb = self.sb
        agents = []
        for pid, sid in enumerate((SID_A, SID_B), 1):
            self.chat(sid, sid, NOW - 100, NOW - 60)
            agents.append(dict(sessionId=sid, kind='background', status='idle', pid=pid))
        procs = {1: dict(ppid=3, mb=10), 2: dict(ppid=0, mb=20), 3: dict(ppid=1, mb=5)}
        with patch.object(sb, '_task_roots', return_value=([], [])), \
                patch.object(sb, '_process_children', wraps=sb._process_children) as index, \
                patch.object(sb, '_account_roots', wraps=sb._account_roots) as roots:
            for n in (1, 2):
                if n == 2:
                    procs[3]['ppid'] = 2
                rows = sb.list_sessions(NOW, agents, procs=procs)
                expected = {SID_A: 15, SID_B: 20} if n == 1 else {SID_A: 10, SID_B: 35}
                self.assertEqual({r['sid']: r['mb'] for r in rows}, expected)
                self.assertEqual((index.call_count, roots.call_count), (n, n))

    def test_task_lookup_keeps_siblings_and_never_counts_the_same_folder_twice(self):
        names = ['00000000-a', '00000000-b', '00000001-c', 'other']
        find = self.sb._task_names
        self.assertEqual(list(find(names, names[0], '00000000-')), names[:2])
        self.assertEqual(list(find(names, 'other', '00000000-')), ['other'] + names[:2])
        self.assertEqual(list(find(names, 'absent', None)), [])

    def test_replaced_and_current_chats_share_roots_only_within_a_list(self):
        sb = self.sb
        self.chat(SID_A, 'Lights', NOW - 9000, NOW - 8000)
        self.chat(SID_B, 'Lights (from Laptop)', NOW - 7000, NOW - 100)
        with patch.object(sb, '_account_roots', wraps=sb._account_roots) as roots:
            for count in (1, 2):
                replaced = []
                rows = sb.list_sessions(NOW, [], replaced, procs={})
                self.assertEqual([s['sid'] for s in rows], [SID_B])
                self.assertEqual([s['sid'] for s in replaced], [SID_A])
                self.assertEqual(roots.call_count, count)

    def test_lookup_matches_the_original_scan_including_order(self):
        raw = ['c0ffee00-z', 'c0ffee00-abc', 'extra-long', 'extra', 'c0ffee00-a', 'c0ffee001', 'c0ffee00-']
        names, order = self.sb._task_index([Path(n) for n in raw])
        for sid in raw + ['absent', 'ex', 'c0ffee00']:
            for prefix in (None, 'c0ffee00-', 'c0ffee01-'):
                expected = [n for n in raw if n == sid or (prefix and n.startswith(prefix))]
                self.assertEqual(list(self.sb._task_names(names, sid, prefix, order)), expected)

    def test_only_the_changed_chat_is_read_again(self):
        sb = self.sb
        path = Path(self.chat(SID_A, 'First', NOW - 100, NOW - 60))
        self.chat(SID_B, 'Second', NOW - 120, NOW - 80)
        agents = [dict(sessionId=k, id=k[:8], kind='background', status='busy') for k in (SID_A, SID_B)]

        def board():
            return {r['sid']: r for r in sb.list_sessions(NOW, agents, procs={})}

        with patch.object(sb, '_task_roots', return_value=([], [])), \
                patch.object(sb, '_sched_keep', wraps=sb._sched_keep) as writes, \
                patch.object(sb, 'model_catalog', return_value=None) as catalog:
            self.assertEqual(set(board()), {SID_A, SID_B})
            self.assertEqual(writes.call_count, 1)
            self.assertLessEqual(catalog.call_count, 1)
            with patch.object(sb, '_tail_lines', wraps=sb._tail_lines) as tails, \
                    patch.object(sb, '_sched_scan', wraps=sb._sched_scan) as scans:
                self.assertEqual(set(board()), {SID_A, SID_B})
                self.assertEqual((tails.call_count, scans.call_count, writes.call_count), (0, 0, 1))
                with path.open('a') as f:
                    f.write(json.dumps(dict(type='assistant', message=dict(stop_reason='end_turn',
                                                                           content=[dict(name='CronCreate')]))) + '\n')
                row = board()[SID_A]
                self.assertIs(row['turn_open'], False)
                self.assertTrue(row['sched'])
                self.assertEqual((tails.call_count, scans.call_count, writes.call_count), (1, 1, 2))
                self.assertTrue(sb.has_schedule(path))
                self.assertEqual(scans.call_count, 2, 'a direct check always verifies the file')

    def test_replacement_with_identical_size_and_mtime_changes_title_and_turn(self):
        sb = self.sb
        path = Path(self.chat(SID_A, 'First', NOW - 100, NOW - 60))
        agents = [dict(sessionId=SID_A, id=SID_A[:8], kind='background', status='busy')]
        line = b'{"type":"assistant","message":{"stop_reason":"tool_use"}}\n'
        path.write_bytes(path.read_bytes() + line)
        os.utime(path, (NOW - 60, NOW - 60))
        before = path.stat()
        with patch.object(sb, '_task_roots', return_value=([], [])):
            self.assertTrue(sb.list_sessions(NOW, agents, procs={})[0]['turn_open'])
            other = path.with_suffix('.tmp')
            other.write_bytes(path.read_bytes().replace(b'First', b'Later').replace(b'tool_use', b'end_turn'))
            os.utime(other, ns=(before.st_atime_ns, before.st_mtime_ns))
            other.replace(path)
            row = sb.list_sessions(NOW, agents, procs={})[0]
            self.assertEqual(row['title'], 'Later')
            self.assertIs(row['turn_open'], False)

    def test_unknown_change_time_does_not_reuse_a_finished_turn(self):
        path = Path(self.chat(SID_A, 'First', NOW - 100, NOW - 60))
        path.write_bytes(b'{"type":"assistant","message":{"stop_reason":"end_turn"}}\n')
        meta = dict(mtime=path.stat().st_mtime, size=path.stat().st_size)
        self.assertIs(self.sb._board_turn(path, meta), False)
        with patch.object(self.sb, '_live_stamp', return_value=None), patch.object(
                self.sb, '_tail_lines', return_value=(b'new', [b'{"type":"user","message":{"content":"new"}}'])):
            self.assertIs(self.sb._board_turn(path, meta), True)

    def test_rewritten_schedule_with_identical_suffix_recounts_before_stop_and_poll(self):
        sb = self.sb
        path = self.tmp / 'scheduled.jsonl'
        suffix = b'x' * 128 + b'\n'
        path.write_bytes(b'{"name":"CronDelete"}\n' + suffix)
        cache = {}
        self.assertFalse(sb.has_schedule(path, cache))
        sb._sched_keep(sb.paths()['state'] / sb.SCHED_FILE, cache)
        other = path.with_suffix('.tmp')
        other.write_bytes(b'{"name":"CronCreate"}\n' + suffix)
        other.replace(path)
        self.assertTrue(sb.has_schedule(path))
        self.assertTrue(sb.has_schedule(path, cache))
        with path.open('ab') as f:
            f.write(b'{"name":"CronDelete"}')
        self.assertTrue(sb.has_schedule(path, cache))
        with path.open('ab') as f:
            f.write(b'\n')
        self.assertFalse(sb.has_schedule(path, cache))
        self.assertEqual((cache[str(path)]['made'], cache[str(path)]['gone']), (1, 1))

    def test_growing_rewrite_with_the_same_cursor_cannot_hide_a_task_at_stop(self):
        sb = self.sb
        path = self.tmp / 'scheduled.jsonl'
        suffix = b'x' * 128 + b'\n'
        path.write_bytes(b'{"name":"CronDelete"}\n' + suffix)
        self.assertFalse(sb.has_schedule(path))
        path.write_bytes(b'{"name":"CronCreate"}\n' + suffix + b'{}\n')
        self.assertTrue(sb.has_schedule(path))

    def test_partial_schedule_tail_is_read_once_until_it_grows(self):
        path = self.tmp / 'scheduled.jsonl'
        path.write_bytes(b'{}\n' * 10000 + b'{"name":"CronCreate"}')
        os.utime(path, (1, 1))
        cache = {}
        with patch.object(self.sb, '_sched_scan', wraps=self.sb._sched_scan) as scan:
            for _ in range(5):
                self.assertFalse(self.sb.has_schedule(path, cache))
            self.assertEqual(scan.call_count, 1)
            self.assertTrue(self.sb.has_schedule(path))
            with path.open('ab') as f:
                f.write(b'\n')
            self.assertTrue(self.sb.has_schedule(path, cache))
            self.assertEqual(scan.call_args.args[1]['at'], 30000)

    def test_growth_during_poll_keeps_only_the_completed_prefix(self):
        path = self.tmp / 'scheduled.jsonl'
        path.write_bytes(b'{}\n' * 10000)
        cache = {}
        scan = self.sb._sched_scan
        def growing(p, old):
            result = scan(p, old)
            with path.open('ab') as f:
                f.write(b'{"name":"CronCreate"}\n')
            return result
        with patch.object(self.sb, '_sched_scan', growing):
            self.assertTrue(self.sb.has_schedule(path, cache))
        self.assertEqual(cache[str(path)]['at'], 30000)
        self.assertTrue(self.sb.has_schedule(path, cache))
        self.assertEqual(cache[str(path)]['made'], 1)

    def test_unsettled_equal_stamp_rechecks_the_whole_file(self):
        path = self.tmp / 'scheduled.jsonl'
        cache = {}
        suffix = b'x' * 128 + b'\n'
        path.write_bytes(b'{"name":"CronDelete"}\n' + suffix)
        stamp = self.sb._file_stamp(path.stat())
        with patch.object(self.sb, '_live_stamp', return_value=stamp), patch.object(
                self.sb.time, 'time', return_value=path.stat().st_mtime):
            self.assertFalse(self.sb.has_schedule(path, cache))
            path.write_bytes(b'{"name":"CronCreate"}\n' + suffix)
            self.assertTrue(self.sb.has_schedule(path, cache))

    def test_schedule_replaced_during_read_is_retried(self):
        sb = self.sb
        path = self.tmp / 'scheduled.jsonl'
        path.write_bytes(b'{}\n')
        cache = {}
        with patch.object(sb, '_live_stamp', side_effect=[[1, 1, 1, 1, 3], [1, 2, 1, 1, 3]]):
            self.assertTrue(sb.has_schedule(path, cache))
        self.assertFalse(cache)
        self.assertFalse(sb.has_schedule(path, cache))

    def test_short_tail_read_during_truncation_is_not_remembered(self):
        path = Path(self.chat(SID_A, 'First', NOW - 100, NOW - 60))
        meta = dict(mtime=path.stat().st_mtime, size=path.stat().st_size)
        with patch.object(self.sb, '_tail_lines', return_value=(b'{', [])):
            self.assertIsNone(self.sb._board_turn(path, meta))
        self.assertNotIn('turn_stamp', meta)
        self.assertIsInstance(self.sb._board_turn(path, meta), bool)

    def test_read_failure_does_not_stick(self):
        path = Path(self.chat(SID_A, 'First', NOW - 100, NOW - 60))
        meta = dict(mtime=path.stat().st_mtime, size=path.stat().st_size)
        with patch.object(self.sb, '_tail_lines', return_value=(b'', [])):
            self.assertIsNone(self.sb._board_turn(path, meta))
        self.assertNotIn('turn_stamp', meta)
        self.assertIsInstance(self.sb._board_turn(path, meta), bool)

    def test_the_waiting_preview_and_question_share_one_read(self):
        sb = self.sb
        path = Path(self.chat(SID_A, 'Question', NOW - 100, NOW - 60))
        with patch.object(sb, '_tail_lines', wraps=sb._tail_lines) as read, \
                patch.object(sb, 'question_tool_ask', return_value={'kind': 'open'}) as question:
            sample = sb._tail_lines(path, sb.TAIL_READ)
            self.assertEqual(sb.waiting_tail(path, sample=sample), ['ok'])
            self.assertEqual(sb.session_ask(SID_A, path, NOW, None, None, NOW, sample=sample), {'kind': 'open'})
            question.assert_called_once_with(sample[1], NOW, None)
            read.assert_called_once()

    def test_ask_queue_prioritizes_voice_in_one_scan(self):
        with patch.object(self.sb.os, 'listdir', return_value=['b.json', 'b.result.json', 'z.voice', 'a.json']) as scan:
            self.assertEqual([p.name for p in self.sb._pending_asks(self.tmp)], ['z.voice', 'a.json', 'b.json'])
            scan.assert_called_once_with(self.tmp)

    def test_live_schedules_make_progress_past_the_cache_target(self):
        sb = self.sb
        self.chat(SID_A, 'First', NOW - 100, NOW - 60)
        self.chat(SID_B, 'Second', NOW - 120, NOW - 80)
        agents = [dict(sessionId=k, id=k[:8], kind='background', status='busy') for k in (SID_A, SID_B)]
        with patch.object(sb, '_task_roots', return_value=([], [])), patch.object(sb, 'SCHED_KEEP', 1), \
                patch.object(sb, '_sched_scan', wraps=sb._sched_scan) as scans:
            for _ in range(3):
                sb.list_sessions(NOW, agents, procs={})
            self.assertEqual(scans.call_count, 2)

    def test_schedule_cache_evicts_old_scans_but_keeps_a_recent_check(self):
        sb = self.sb
        p = sb.paths()['state'] / sb.SCHED_FILE
        check = dict(action='none', at=sb.time.time())
        sb._jput(p, {'a': dict(checked=check), 'b': dict(at=1)})
        with patch.object(sb, 'SCHED_KEEP', 2):
            sb._sched_keep(p, {'c': dict(at=3)})
        self.assertEqual(sb._jdict(p), {'a': dict(checked=check), 'c': dict(at=3)})

    def test_mac_memory_counter_falls_back_only_when_needed(self):
        import ctypes

        def counter(name, result, size, new, length):
            self.assertEqual(name, b'hw.memsize')
            ctypes.cast(result, ctypes.POINTER(ctypes.c_uint64))[0] = 16 << 30
            return 0

        with patch.object(ctypes, 'CDLL') as lib, patch.object(self.sb, '_out', return_value='123') as command:
            lib.return_value.sysctlbyname.side_effect = counter
            self.assertEqual(self.sb._mac_memory_bytes(), 16 << 30)
            command.assert_not_called()
            lib.return_value.sysctlbyname.side_effect = AttributeError
            self.assertEqual(self.sb._mac_memory_bytes(), 123)

    def test_unused_repo_locks_are_released(self):
        import gc
        lock = self.sb._wt_repo_lock(self.tmp)
        with lock:
            self.assertIs(lock, self.sb._wt_repo_lock(self.tmp))
        del lock
        gc.collect()
        self.assertFalse(self.sb._WT_REPO_LOCKS)

    def test_no_orphan_scan_without_a_candidate(self):
        with patch.object(self.sb, 'find_orphans') as scan:
            self.assertEqual(self.sb.claude_mem([], {}), dict(claude_mb=0, procs=0, orphans=[]))
            scan.assert_not_called()


class QuietBoard(unittest.TestCase):
    def test_replacing_the_fleet_drops_old_computer_caches(self):
        f = fleet.Fleet(MACH[:1])
        name = MACH[0]['name']
        for cache in (f._held, f._published, f._late, f._looked, f._full_list_due):
            cache[name] = 1
        f.replace([])
        for cache in (f._held, f._published, f._late, f._looked, f._full_list_due):
            self.assertFalse(cache)

    def test_account_poll_groups_replies_once_and_keeps_scopes_separate(self):
        class Rows(list):
            scans = 0

            def __iter__(self):
                self.scans += 1
                return super().__iter__()

        f = fleet.Fleet(MACH[:1])
        name = MACH[0]['name']
        chats = Rows(dict(account='work', last_ts=NOW) for _ in range(100))
        accounts = [dict(id=k, limits=dict(updated=NOW - 500), usage=dict(at=NOW - 400)) for k in ('work', 'other')]
        f.state[name].update(online=True, features=[fleet.ACCOUNTS_FEATURE], accounts=accounts, sessions=chats)
        self.assertEqual(f._account_ask_others(name), {'work': fleet.ACCOUNT_EVERY, 'other': fleet.ACCOUNT_IDLE})
        self.assertEqual(chats.scans, 1)
        chats.clear()
        self.assertEqual(f._account_ask_others(name)['work'], fleet.ACCOUNT_IDLE)

    def test_stop_overlay_is_only_scanned_with_a_stop_pending(self):
        f = fleet.Fleet(MACH[:1])
        name = MACH[0]['name']
        with patch.object(f, '_overlay', wraps=f._overlay) as overlay:
            f.store(name, dict(sessions=[dict(sid=SID_A)]))
            overlay.assert_not_called()
            f.mark_stopped(name, SID_A)
            f.store(name, dict(sessions=[dict(sid=SID_A, status='stopped')]))
            self.assertTrue(overlay.called)
            self.assertNotIn((name, SID_A), f._stopped)

    def test_a_missing_stop_row_cannot_keep_every_machine_scanning(self):
        clock = [NOW]
        f = fleet.Fleet(MACH, clock=lambda: clock[0])
        f.mark_stopped('desk', SID_A)
        with patch.object(f, '_overlay', wraps=f._overlay) as overlay:
            f.store('tower', dict(sessions=[dict(sid=SID_A)]))
            overlay.assert_not_called()
            f.store('desk', dict(sessions=[], agents_ok=False))
            self.assertIn(('desk', SID_A), f._stopped)
            clock[0] += f.STOP_HOLD + 1
            f.store('desk', dict(sessions=[dict(sid=SID_B)]))
            overlay.assert_not_called()
            self.assertNotIn(('desk', SID_A), f._stopped)
            self.assertEqual(f.stopped_at('desk', SID_A), NOW)

    def test_direct_and_grouped_replies_agree_across_agents_and_clock_skew(self):
        f = fleet.Fleet(MACH)
        lim = dict(updated=NOW - 100)
        f.state['desk'].update(skew=-15, sessions=[
            dict(agent='codex', last_ts=NOW), dict(agent='claude', last_ts=NOW - 30),
            dict(account='work', last_ts=NOW - 10), dict(account='work', last_ts=NOW - 50)])
        with f.lock:
            replies = {}
            for account, expected in (('default', NOW - 45), ('work', NOW - 25), ('other', NOW - 115)):
                self.assertEqual(f._replied('desk', lim, account), expected)
                self.assertEqual(f._replied('desk', lim, account, replies), expected)
                self.assertEqual(f._replied('desk', None, account, replies), 0)

    def test_grouped_replies_follow_changes_to_the_first_online_reporter(self):
        f = fleet.Fleet(MACH)
        for name in ('desk', 'tower'):
            f.state[name].update(online=True, features=[fleet.ACCOUNTS_FEATURE],
                                 accounts=[dict(id='work', limits=dict(updated=NOW - 500), usage=dict(at=NOW - 400))])
        f.state['tower'].update(skew=600, sessions=[dict(account='work', last_ts=NOW)])
        self.assertEqual(f._account_ask_others('desk'), {'work': fleet.ACCOUNT_EVERY})
        self.assertIsNone(f._account_ask_others('tower'))
        f.store('desk', dict(online=False))
        f.store('tower', dict(sessions=[dict(account='other', last_ts=NOW)]))
        self.assertEqual(f._account_ask_others('tower'), {'work': fleet.ACCOUNT_IDLE})

    def test_one_computer_needs_no_executor(self):
        f = fleet.Fleet(MACH[:1])
        with patch.object(fleet, 'ThreadPoolExecutor') as pool, patch.object(f, '_poll_one') as poll, \
                patch.object(f, 'record_week') as record:
            f.poll(8)
            pool.assert_not_called()
            poll.assert_called_once_with(MACH[0]['name'], 8)
            record.assert_called_once_with()

    def test_clock_ticks_are_stored_without_notifying_and_real_changes_wake(self):
        f = fleet.Fleet(MACH[:1])
        name = MACH[0]['name']
        changes = []
        f.on_change = changes.append

        def send(t, alive=True, expiry=NOW + 100, title='First'):
            row = dict(sid=SID_A, title=title, cache_expires_at=expiry, cache_left=100 - t)
            f.store(name, dict(sessions=[row], launcher=dict(alive=alive, beat=t)))

        send(1)
        send(2)
        self.assertEqual(changes, [name])
        self.assertEqual(len(f._digest[name]), 32)
        self.assertEqual(f.state[name]['sessions'][0]['cache_left'], 98)
        self.assertEqual(f.state[name]['launcher']['beat'], 2)
        send(3, alive=False)
        send(4, title='Changed')
        send(5, expiry=None)
        send(6, expiry=None)
        self.assertEqual(changes, [name] * 5)


class MainChecks(unittest.TestCase):
    def test_each_main_push_has_its_own_pending_slot(self):
        workflow = (Path(__file__).resolve().parents[1] / '.github/workflows/ci.yml').read_text(encoding='utf-8')
        group = next(line for line in workflow.splitlines() if line.strip().startswith('group:'))
        self.assertIn("github.ref == 'refs/heads/main' && github.run_id", group)
        self.assertIn("cancel-in-progress: ${{ github.ref != 'refs/heads/main' }}", workflow)
