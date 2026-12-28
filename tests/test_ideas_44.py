"""Offline fixtures for the forecast, grouped answers and pull request watches."""
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[1]
for folder in ('agent', 'server'):
    sys.path.insert(0, str(ROOT / folder))
import sb
import changes
import fleet
import later
import server


class ForecastTest(unittest.TestCase):
    def test_window_uses_real_seconds_and_never_rounds_to_exhaustion(self):
        noon = 1800000000
        book = fleet.Forecast()

        def point(hours, pct, account='a', end=5, age=0):
            at = noon + hours * 3600
            return book.read(account, dict(five_hour=pct, five_hour_reset=noon + end * 3600,
                                           updated=at), at + age)

        self.assertIsNone(point(0, 60))
        self.assertIsNone(point(0, 60, 'b', 3))
        self.assertIsNone(point(2, 80, 'b', 3))
        self.assertEqual(point(2, 80)['at'], noon + 4 * 3600)
        self.assertIsNone(point(2, 80, age=601))
        self.assertFalse(point(3, 99.96)['reached'])
        self.assertTrue(point(4, 100)['reached'])
        self.assertIsNone(point(4, 10, end=8))
        self.assertIsNone(point(5, 10, end=8))

    def test_earlier_week_wins(self):
        book = fleet.Forecast()
        for at, five, week in [(100000, 60, 80), (107200, 80, 95)]:
            result = book.read('a', dict(updated=at, five_hour=five, seven_day=week,
                               five_hour_reset=118000, seven_day_reset=200000), at)
        self.assertEqual(result['window'], 'week')
        self.assertEqual(result['at'], 109600)

    def test_boolean_pct_is_ignored(self):
        book = fleet.Forecast()
        self.assertIsNone(book.read('a', dict(updated=100000, five_hour=False, five_hour_reset=118000), 100000))
        self.assertIsNone(book.read('a', dict(updated=107200, five_hour=True, five_hour_reset=118000), 107200))
        self.assertEqual(book.rows, {})

    def test_moved_reset_and_other_limit(self):
        queue = later.Later.__new__(later.Later)
        queue.app = Mock()
        queue._online = lambda name: True
        item = dict(machine='node', when=dict(kind='reset', window='five', at=1060, before_pct=80),
                    plan=dict(req=dict(account='a')))
        usage = dict(five=dict(reset=2000, pct=90), updated=1100)
        queue.app.fleet.usage.return_value = usage
        self.assertIn('moved', queue._due(item, 1100))
        usage['five'].update(pct=1)
        usage['week'] = dict(reset=5000, pct=100)
        self.assertIn('weekly', queue._due(item, 1100))
        usage['week']['pct'] = 99.96
        self.assertIsNone(queue._due(item, 1100))
        queue.app.fleet.usage.assert_called_with(account='a')
        zero = dict(machine='node', when=dict(kind='reset', window='five', at=1060, before_pct=0),
                    plan=dict(req=dict(account='a')))
        usage['five'].update(pct=0)
        self.assertIsNone(queue._due(zero, 1100))


class PermissionTest(unittest.TestCase):
    def test_only_complete_identical_commands(self):
        def record(i, command='make test', folder='/project'):
            inp = dict(command=command)
            return dict(sb.gate_card('Bash', inp), tool='Bash', id='q-' + str(i) * 32,
                        review_folder=folder, digest=sb.gate_digest('Bash', inp), sid=str(i))

        records = [record(i) for i in range(5)] + [record(6, 'make'), record(7, folder='/elsewhere')]
        rows = [dict(kind='background', sid=r['sid'], asks=[sb.gate_short(r)]) for r in records]
        rows.append(dict(kind='interactive', sid='8', asks=rows[0]['asks']))
        machine = dict(name='node', online=True, features=['answer'], sessions=rows)
        group, = fleet.matching_permissions([machine])
        self.assertEqual([r['sid'] for r in group], list('01234'))
        with self.assertRaises(sb.RpcError):
            sb.gate_answer(record(0, 'make'), dict(id=group[0]['id'], sid='0', choice='allow',
                           review=group[0]['review']), 0, lambda: [])
        machine['online'] = False
        self.assertEqual(fleet.matching_permissions([machine]), [])


    def test_selected_questions_are_sent_individually(self):
        app = Mock()
        app._answerable.side_effect = lambda b: (b['machine'], b['sid'])
        app.feat.subs.asked.return_value = False
        app._call.side_effect = [server.HttpError(409, 'Offline'), {'ok': True}]
        frozen = [dict(machine='node', sid=str(i), id='q-' + str(i) * 32, choice='allow', review='scope')
                  for i in range(5)]
        selected = [frozen[0], frozen[2], frozen[4]]
        selected.remove(frozen[2])
        with self.assertRaises(server.HttpError):
            server.App.answer(app, selected[0], 'desktop', None)
        self.assertTrue(server.App.answer(app, selected[1], 'iPhone', None)['ok'])
        self.assertEqual([args[0][1]['sid'] for args in app._call.call_args_list], ['0', '4'])
        self.assertTrue(all(args[0][1]['review'] == 'scope' for args in app._call.call_args_list))


class Refused(Exception):
    pass


class WatchTest(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.app = Mock()
        self.app._machine.return_value = 'node'
        self.app.jobs = {}
        self.app.message.return_value = dict(ok=True, job='j')
        self.service = changes.Changes(self.app, home.name, Refused)
        self.url = 'https://github.com/example/shop/pull/4'
        self.body = dict(machine='node', sid='a' * 36, url=self.url)
        self.pr = dict(url=self.url, state='open')
        self.batch = dict(head='a' * 40, events=['check-2', 'check-2', 'comment-1'])
        self.local = dict(branch='work', checkout='abcdefabcdef', pr=self.pr, head='a' * 40, sent='a' * 40)
        self.service.pr = Mock(return_value=self.local)
        self.service._row = Mock(return_value=dict(status='idle', kind='background'))
        self.service._ask = Mock(return_value=dict(pr=self.pr, gh='ok', watch=self.batch))
        self.act('watch')
        self.watch = self.service.watches[self.url]
        self.token, = self.watch['events']

    def act(self, action, **kw):
        return self.service.watch_action(dict(self.body, watch_action=action, **kw), 'desktop', None)

    def test_restart_and_late_event(self):
        self.batch['events'] = ['review-3', 'check-2', 'comment-1']
        self.service._scan_watch(self.url, self.watch)
        self.batch['events'].reverse()
        self.service._scan_watch(self.url, self.watch)
        self.assertEqual(self.app._push.call_count, 2)
        reopened = changes.Changes(self.app, self.service.path.parent, Refused)
        self.assertEqual(len(reopened.watches[self.url]['events']), 2)
        self.act('stop')
        self.assertFalse(self.service.watches)

    def test_sleep_changed_revision_and_resolved(self):
        self.service._row.return_value = dict(status='stopped')
        with self.assertRaises(Refused):
            self.act('fix', event=self.token)
        self.service._row.return_value = dict(status='idle')
        self.local['checkout'] = 'b' * 12
        with self.assertRaises(Refused):
            self.act('fix', event=self.token)
        self.local['checkout'] = 'abcdefabcdef'
        self.batch['events'] = []
        with self.assertRaises(Refused):
            self.act('fix', event=self.token)
        self.app.message.assert_not_called()

    def test_access_failure_preserves_events_and_close_disables_fixes(self):
        self.service._ask.return_value = dict(gh='limit')
        with self.assertRaises(Refused):
            self.act('fix', event=self.token)
        self.assertIn(self.token, self.watch['events'])
        self.service._ask.return_value = dict(gh='ok', pr=dict(self.pr, state='merged'))
        self.service._scan_watch(self.url, self.watch)
        self.assertTrue(self.watch['stopped'])
        self.assertFalse(self.watch['active'])
        self.app.message.assert_not_called()

    def test_new_head_and_failed_job(self):
        self.batch['head'] = 'b' * 40
        with self.assertRaises(Refused):
            self.act('fix', event=self.token)
        self.local.update(head='b' * 40, sent='b' * 40)
        self.act('fix', event=self.watch['active'][0])
        self.app.jobs['j'] = dict(state='error')
        view = self.service.watch_view(self.local, 'node', self.body['sid'])
        self.assertIn('failed', view['watch_events'][0]['result'])
        self.app.message.assert_called_once()

    def test_lost_reply_never_repeats(self):
        self.app.message.side_effect = Refused()
        for _ in range(2):
            with self.assertRaises(Refused):
                self.act('fix', event=self.token)
        self.app.message.assert_called_once()
        self.act('stop')
        self.act('watch')
        with self.assertRaises(Refused):
            self.act('fix', event=self.token)
        self.app.message.assert_called_once()

    def test_clean_pre_send_refusal_can_be_retried_and_job_state_persists(self):
        before = Refused('Wait until idle.')
        before.extra = {'before_send': True}
        self.app.message.side_effect = [before, dict(ok=False, need='busy'), dict(ok=True, job='j')]
        with self.assertRaises(Refused):
            self.act('fix', event=self.token)
        self.assertNotIn('result', self.watch['events'][self.token])
        self.assertEqual(self.act('fix', event=self.token)['need'], 'busy')
        self.assertNotIn('result', self.watch['events'][self.token])
        self.assertTrue(self.act('fix', event=self.token)['ok'])
        self.assertEqual(self.app.message.call_count, 3)
        self.app.jobs['j'] = dict(state='done')
        view = self.service.watch_view(self.local, 'node', self.body['sid'])
        self.assertIn('Delivered', view['watch_events'][0]['result'])
        reopened = changes.Changes(self.app, self.service.path.parent, Refused)
        self.app.jobs.clear()
        view2 = reopened.watch_view(self.local, 'node', self.body['sid'])
        self.assertIn('Delivered', view2['watch_events'][0]['result'])

    def test_no_remote_body_and_all_pages(self):
        pages = [{'check_runs': []}, [], [dict(id=i, body='untrusted') for i in range(100)], [dict(id=101)], []]
        with patch.object(sb, '_gh', side_effect=pages):
            got = sb._watch_events('example/shop', 4, 'a' * 40, 0)
        self.assertIn('comment-101', got['events'])
        self.assertNotIn('untrusted', str(got))

    def test_malformed_watch_json_and_page_cap(self):
        with patch.object(sb, '_gh', return_value=['not-a-dict']):
            with self.assertRaises(sb.GhError):
                sb._watch_events('example/shop', 4, 'a' * 40, 0)
        pages = [{'check_runs': ['bad', dict(id=7, conclusion='failure')]}, [], [], []]
        with patch.object(sb, '_gh', side_effect=pages):
            got = sb._watch_events('example/shop', 4, 'a' * 40, 0)
        self.assertEqual(got['events'], ['check-7'])
        full_page = {'check_runs': [dict(id=i, conclusion='failure') for i in range(100)]}
        with patch.object(sb, '_gh', return_value=full_page) as mock_gh:
            with self.assertRaises(sb.GhError):
                sb._watch_events('example/shop', 4, 'a' * 40, 0)
        self.assertEqual(mock_gh.call_count, sb.WATCH_PAGES)
