"""Tests for server/activity.py (#171): one synced activity feed, read/unread state, and expiry."""
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
if not all((ROOT / 'server' / f).is_file() for f in ('activity.py', 'durable.py')):
    raise unittest.SkipTest('Activity sources are missing')
sys.path.insert(0, str(ROOT / 'server'))

import activity as activity_mod


class HttpError(Exception):
    def __init__(self, code, msg):
        super().__init__(msg)
        self.code, self.msg = code, msg


class FakeApp:
    def __init__(self, state_dir, now=1_790_000_000.0):
        self.state_dir = Path(state_dir)
        self.now = now
        self.bumps = 0
        self.pushes = []
        self.labels = {'studio': 'Studio', 'laptop': 'Laptop'}

    def clock(self):
        return self.now

    def bump(self):
        self.bumps += 1

    def _label(self, name):
        return self.labels.get(name, name)

    def _title(self, machine, sid):
        return f'Chat {sid[:4]}'

    def _push(self, *args, **kwargs):
        self.pushes.append((args, kwargs))


class ActivityTest(unittest.TestCase):
    def setUp(self):
        self.td = tempfile.TemporaryDirectory()
        self.addCleanup(self.td.cleanup)
        self.app = FakeApp(self.td.name)
        self.act = activity_mod.Activity(self.app, HttpError)

    def test_one_save_for_a_poll_and_no_repeat_work(self):
        from unittest.mock import patch
        rows = {str(i): dict(state='done', done_at=self.app.now, sid=str(i), machine='studio')
                for i in range(300)}
        with patch.object(self.act.mem, 'save', wraps=self.act.mem.save) as save:
            self.act.observe_sent(rows)
            with patch.object(self.act, '_entry', side_effect=AssertionError('duplicate activity')):
                self.act.observe_sent(rows)
            save.assert_called_once()
        self.assertEqual(self.app.bumps, 1)
        self.assertEqual([x['sid'] for x in self.act.view()['items']], [str(i) for i in range(299, 99, -1)])

    def test_board_and_full_list_agree_past_forty_entries(self):
        for i in range(45):
            self.act.record('done', str(i), at=self.app.now + i)
        snap = {}
        self.act.decorate(snap)
        self.assertEqual(snap['activity']['items'], self.act.view()['items'])
        self.assertEqual(len(snap['activity']['items']), 45)

    def test_budget_stop_has_one_link_per_chat(self):
        a = dict(machine='desk', sid='a')
        b = dict(machine='desk', sid='b')
        self.act.record_budget_stop('default', 'Limit reached.', [a], [b, a])
        self.assertEqual(self.app.bumps, 1)
        self.assertEqual({row['sid'] for row in self.act.view()['items']}, {'a', 'b'})
        self.assertEqual(self.act.view()['unread'], 2)

    def test_failed_move_opens_original_and_restart_opens_existing_chat(self):
        failed = self.act.record_job(dict(kind='continue', state='error', machine='dest',
                                          plan={'src': 'source', 'sid': 'original'}))
        self.assertEqual(failed['url'], '/s/source/original')
        done = self.act.record_job(dict(kind='relaunch', state='done', machine='desk', plan={'req': {'sid': 'a'}}))
        self.assertEqual(done['url'], '/s/desk/a')

    def test_quiet_sub_chat_limit_is_not_unread_activity(self):
        self.app.prefs = lambda: {'sub_notify': False}
        self.act.observe([{'online': True, 'name': 'work', 'sessions': [
            {'sid': 'child', 'started_by': 'chat', 'limit_hit': {'at': self.app.now}}]}])
        self.assertEqual(self.act.view()['unread'], 0)

    def test_records_all_categories_without_pushing(self):
        sid = 'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa'
        self.act.record_alert({
            'id': 'ask-1', 'kind': 'ask', 'machine': 'studio', 'where': 'Studio',
            'sid': sid, 'title': 'Fix build', 'text': 'Run tests?', 'at': self.app.now,
        })
        self.act.record_alert({
            'id': 'fin-1', 'kind': 'finished', 'machine': 'studio', 'where': 'Studio',
            'sid': sid, 'title': 'Fix build', 'text': 'Finished after 4m.', 'at': self.app.now + 10,
        })
        self.act.record_job({
            'state': 'error', 'kind': 'start', 'machine': 'laptop', 'sid': sid,
            'title': 'Deploy', 'error': 'Computer offline.', 'finished': self.app.now + 20,
        }, jid='j-1')
        self.act.record_sent('d-000000000001', {
            'state': 'done', 'machine': 'studio', 'sid': sid,
            'name': 'Audit API', 'task': 'Check routes', 'done_at': self.app.now + 30,
        })
        self.act.record_budget_stop('default', 'Stopped 2 chats.', [{'machine': 'studio', 'sid': sid, 'title': 'Fix build'}], [], at=self.app.now + 40)

        v = self.act.view()
        self.assertEqual(v['unread'], 4)  # (what a sub-chat finished goes to the chat that asked, so it isn't news)
        self.assertEqual(len(v['items']), 5)
        self.assertEqual([it['kind'] for it in v['items']], ['limit', 'sent', 'failed', 'finished', 'ask'])
        for it in v['items']:
            self.assertEqual(it['sid'], sid)
            self.assertEqual(it['url'], f"/s/{it['machine']}/{sid}")
            self.assertEqual(it['read'], it['kind'] == 'sent')
        # Quiet: recording activity never sends a push notification
        self.assertEqual(self.app.pushes, [])

    def test_read_unread_sync_and_persistence(self):
        sid = 'bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb'
        e1 = self.act.record('ask', 'One', 'Question?', machine='studio', sid=sid, at=self.app.now)
        e2 = self.act.record('failed', 'Two', 'Failed.', machine='laptop', sid=sid, at=self.app.now + 5)
        self.assertEqual(self.act.view()['unread'], 2)

        before_bumps = self.app.bumps
        v = self.act.post({'op': 'read', 'id': e1['id']})
        self.assertEqual(v['unread'], 1)
        self.assertGreater(self.app.bumps, before_bumps)
        # A second device gets the read flag and both destinations, even with the same sid.
        for source in (self.act, activity_mod.Activity(self.app, HttpError)):
            snap = {}
            source.decorate(snap)
            self.assertEqual(snap['activity']['unread'], 1)
            items = {i['id']: i for i in snap['activity']['items']}
            for event, read in ((e1, True), (e2, False)):
                row = items[event['id']]
                self.assertEqual((row['read'], row['url']), (read, f"/s/{event['machine']}/{sid}"))

        v = self.act.post({'op': 'unread', 'id': e1['id']})
        self.assertEqual(v['unread'], 2)

        v = self.act.post({'op': 'read_all'})
        self.assertEqual(v['unread'], 0)
        self.assertTrue(all(it['read'] for it in v['items']))

        # Reload from disk (simulates restart or another device reading state)
        act2 = activity_mod.Activity(self.app, HttpError)
        v2 = act2.view()
        self.assertEqual(len(v2['items']), 2)
        self.assertEqual(v2['unread'], 0)
        self.assertEqual({it['id'] for it in v2['items']}, {e1['id'], e2['id']})

    def test_a_busy_sub_chat_has_one_row_and_does_not_push_out_the_rest(self):
        ask, worker, other = ('%s-1111-1111-1111-111111111111' % (c * 8) for c in 'abc')
        self.act.record('ask', 'Fix build', 'Run tests?', machine='studio', sid=ask, at=self.app.now)
        for n in range(activity_mod.KEEP_MAX + 20):
            self.act.record_sent(f'd-{n:012x}', {'state': 'done', 'machine': 'studio', 'sid': worker, 'name': 'Audit',
                                                 'done_at': self.app.now + n})
        self.act.record_sent('d-ffffffffffff', {'state': 'failed', 'machine': 'studio', 'sid': other, 'name': 'Docs',
                                                'error': 'Computer offline.', 'done_at': self.app.now + 500})
        v = self.act.view()
        self.assertEqual([(it['kind'], it['title'], it['read']) for it in v['items']],
                         [('sent', 'Docs', False), ('sent', 'Audit', True), ('ask', 'Fix build', False)])
        self.assertEqual(v['items'][1]['at'], self.app.now + activity_mod.KEEP_MAX + 19)

    def test_ninety_days_of_home_activity_levels_off_across_restarts(self):
        sizes = []
        for day in range(90):
            self.app.now += 86400
            self.act.record('done', f'Day {day:02}', 'Finished', machine='studio', at=self.app.now)
            sizes.append(self.act.path.stat().st_size)
            if day in (30, 60):
                self.act = activity_mod.Activity(self.app, HttpError)
        rows = self.act.view()['items']
        self.assertEqual(len(rows), self.act.keep_days + 1)
        self.assertEqual(rows[0]['title'], 'Day 89')
        self.assertLessEqual(max(sizes[60:]), max(sizes[30:60]) + 128)

    def test_old_entries_expire_after_keep_days(self):
        sid = 'cccccccc-cccc-cccc-cccc-cccccccccccc'
        self.act.record('done', 'Old', 'Happened earlier', machine='studio', sid=sid, at=self.app.now)
        self.app.now += 10 * 86400
        self.act.record('done', 'Recent', 'Happened today', machine='studio', sid=sid, at=self.app.now)
        self.assertEqual(len(self.act.view()['items']), 2)

        # Default keep_days is 14 -> advance 5 more days (Old is 15 days old, Recent is 5 days old)
        self.app.now += 5 * 86400
        v = self.act.view()
        self.assertEqual([it['title'] for it in v['items']], ['Recent'])

        # Shortening keep_days prunes immediately
        v = self.act.post({'op': 'keep', 'days': 3})
        self.assertEqual(v['keep_days'], 3)
        self.assertEqual(v['items'], [])

    def test_observe_records_plan_limit_once(self):
        sid = 'dddddddd-dddd-dddd-dddd-dddddddddddd'
        machines = [{
            'name': 'studio', 'label': 'Studio', 'online': True,
            'sessions': [{'sid': sid, 'title': 'Big refactor', 'limit_hit': {'at': self.app.now - 30, 'window': 'five'}}],
        }]
        self.act.observe(machines)
        self.act.observe(machines)
        v = self.act.view()
        self.assertEqual(len(v['items']), 1)
        self.assertEqual(v['items'][0]['kind'], 'limit')
        self.assertIn('5-hour', v['items'][0]['text'])
        self.assertEqual(v['items'][0]['url'], f'/s/studio/{sid}')

    def test_decorate_and_clear(self):
        sid = 'eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee'
        self.act.record('sent', 'Task A', 'Sent task finished.', machine='studio', sid=sid)
        snap = {}
        self.act.decorate(snap)
        self.assertEqual(snap['activity']['unread'], 1)
        self.assertEqual(len(snap['activity']['items']), 1)

        v = self.act.post({'op': 'clear'})
        self.assertEqual(v['items'], [])
        self.assertEqual(v['unread'], 0)

    def test_bad_requests_rejected(self):
        with self.assertRaises(HttpError) as ctx:
            self.act.post({'op': 'read', 'id': 'bad'})
        self.assertEqual(ctx.exception.code, 400)
        with self.assertRaises(HttpError) as ctx:
            self.act.post({'op': 'read', 'id': 'act-000000000000'})
        self.assertEqual(ctx.exception.code, 404)
        with self.assertRaises(HttpError) as ctx:
            self.act.post({'op': 'keep', 'days': 0})
        self.assertEqual(ctx.exception.code, 400)

    def test_unreadable_file_is_not_overwritten(self):
        self.act.record('done', 'Keep me', 'Important', machine='studio', sid='11111111-1111-1111-1111-111111111111')
        act2 = activity_mod.Activity(self.app, HttpError)
        # Simulate temporary open failure (mem.open() returns False)
        act2.mem.open = lambda: False
        self.assertIsNone(act2.record('done', 'New', 'Should not clobber'))
        # Real reload still has the original entry untouched
        act3 = activity_mod.Activity(self.app, HttpError)
        self.assertEqual([it['title'] for it in act3.view()['items']], ['Keep me'])


if __name__ == '__main__':
    unittest.main()
