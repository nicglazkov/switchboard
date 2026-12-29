"""Offline fixtures for the forecast, grouped answers and pull request watches."""
import sys
import tempfile
import unittest
from datetime import datetime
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
    def test_provider_and_model_pool_never_share_samples(self):
        app = fleet.Fleet()
        start = 1800000000

        def sample(provider, group, seconds, pct):
            usage = dict(at=start + seconds, limits=[dict(kind='weekly_scoped', label=group,
                                                          pct=pct, reset=start + 18000)])
            snap = [dict(name='desk', accounts=[dict(agent=provider, id='a', usage=usage)])]
            return app._forecasts(snap, start + seconds, {})

        self.assertEqual(sample('claude', 'One', 0, 60), [])
        self.assertEqual(sample('codex', 'One', 3600, 80), [])
        self.assertEqual(sample('claude', 'Two', 3600, 80), [])
        estimate, = sample('claude', 'One', 7200, 80)
        self.assertEqual((estimate['provider'], estimate['group'], estimate['at']), ('claude', 'One', start + 14400))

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

    def test_reset_across_both_clock_changes_uses_elapsed_hours(self):
        for day, start, second, limit, reset in [
            ("2026-03-08", "00:00-08:00", "03:00-07:00", "05:00-07:00", "06:00-07:00"),
            ("2026-11-01", "00:00-07:00", "01:00-08:00", "03:00-08:00", "04:00-08:00"),
        ]:
            with self.subTest(day=day):
                first, later, expected, end = (
                    int(datetime.fromisoformat(f"{day}T{clock}").timestamp())
                    for clock in (start, second, limit, reset)
                )
                book = fleet.Forecast()
                for at, used in [(first, 60), (later, 80)]:
                    result = book.read("a", dict(updated=at, five_hour=used, five_hour_reset=end), at)
                self.assertEqual(result["at"], expected)

    def test_frequent_readings_do_not_keep_a_flat_forecast_alive(self):
        book = fleet.Forecast()

        def point(minutes, pct):
            at = 100000 + minutes * 60
            return book.read('a', dict(five_hour=pct, five_hour_reset=118000, updated=at), at)

        self.assertIsNone(point(0, 60))
        self.assertIsNotNone(point(60, 80))
        for minute in (65, 70):
            self.assertIsNotNone(point(minute, 80))
        self.assertIsNone(point(75, 80))
        self.assertIsNone(point(75, 80))
        self.assertIsNotNone(point(90, 85))

    def test_earlier_week_wins(self):
        book = fleet.Forecast()
        for at, five, week in [(100000, 60, 80), (107200, 80, 95)]:
            result = book.read('a', dict(updated=at, five_hour=five, seven_day=week,
                               five_hour_reset=118000, seven_day_reset=200000), at)
        self.assertEqual(result['window'], 'week')
        self.assertEqual(result['at'], 109600)

    def test_zero_is_a_real_baseline(self):
        book = fleet.Forecast()
        self.assertIsNone(book.read('a', dict(updated=100000, five_hour=0, five_hour_reset=118000), 100000))
        self.assertEqual(book.read('a', dict(updated=103600, five_hour=50, five_hour_reset=118000), 103600)['at'], 107200)

    def test_boolean_pct_is_ignored(self):
        book = fleet.Forecast()
        self.assertIsNone(book.read('a', dict(updated=100000, five_hour=False, five_hour_reset=118000), 100000))
        self.assertIsNone(book.read('a', dict(updated=107200, five_hour=True, five_hour_reset=118000), 107200))
        self.assertEqual(book.rows, {})

    def test_reset_confirmation_and_stale_readings(self):
        queue = later.Later.__new__(later.Later)
        queue.app = Mock()
        queue.HttpError = server.HttpError
        queue.app.clock.return_value = 900
        queue._online = lambda _: True
        usage = dict(five=dict(reset=1000, pct=80), updated=900)
        queue.app.fleet.usage.return_value = usage
        with self.assertRaises(server.HttpError):
            queue.parse(dict(kind='reset', at=1020), 'node')
        item = dict(machine='node', plan=dict(req=dict(agent='codex')))
        item['when'] = queue._rule(item, dict(kind='reset', at=1060))
        self.assertIsNotNone(queue._due(item, 1061))
        usage['five'].update(reset=2000, pct=1, seen=1060)
        self.assertIsNone(queue._due(item, 1061))
        self.assertIsNotNone(queue._due(item, 1700))
        queue.app.fleet.usage.assert_called_with(account='codex-default')

    def test_closed_window_and_reset_deadline(self):
        queue = later.Later.__new__(later.Later)
        queue.app = Mock()
        queue._online = lambda _: True
        usage = dict(five=dict(reset=1000, pct=100), updated=900)
        queue.app.fleet.usage.return_value = usage
        for extra in ({}, dict(before_pct=100)):
            item = dict(machine='node', when=dict(kind='reset', window='five', at=1060, **extra),
                        plan=dict(req={}))
            self.assertIsNotNone(queue._due(item, 1061))
            usage['five']['seen'] = 1061
            self.assertIsNone(queue._due(item, 1061))
            usage['five']['seen'] = 900
            usage['account'] = dict(at=1061, no_session=True)
            self.assertIsNone(queue._due(item, 1061))
            usage['account'] = dict(at=1061, limits=[dict(kind='session', pct=0)])
            self.assertIsNone(queue._due(item, 1061))
            del usage['account']
            self.assertIsNotNone(queue._due(item, 1959))
            self.assertIsNone(queue._due(item, 1960))
            item['when']['window'] = 'week'
            usage['week'] = dict(reset=9000, pct=10, seen=1061)
            self.assertIsNone(queue._due(item, 1061))
            del usage['week']

    def test_started_item_shows_its_own_plan_limit(self):
        queue = later.Later.__new__(later.Later)
        queue.app = Mock()
        item = dict(id='one', state='started', machine='node', sid='s', created=1,
                    when=dict(kind='reset', window='five', at=1060), plan=dict(req={}))
        chat = dict(sid='other', limit_hit=True)
        queue.app.fleet.state = dict(node=dict(online=True, sessions=[chat]))
        self.assertNotIn('waiting', queue.view(item))
        chat.update(sid='s', stale=True)
        self.assertIn('plan limit', queue.view(item)['waiting'])

    def test_moved_reset_and_other_limit(self):
        queue = later.Later.__new__(later.Later)
        queue.app = Mock()
        queue._online = lambda name: True
        item = dict(machine='node', when=dict(kind='reset', window='five', at=1060, before_pct=80),
                    plan=dict(req=dict(account='a')))
        usage = dict(five=dict(reset=2000, pct=90), updated=1100)
        queue.app.fleet.usage.return_value = usage
        self.assertIsNone(queue._due(item, 1100))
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
        self.assertEqual(fleet.matching_permissions([dict(machine, sessions=[rows[0], rows[0]])]), [])
        self.assertEqual(len(fleet.matching_permissions([dict(machine, slow=True)])[0]), 5)  # late answers hide nothing
        self.assertEqual(fleet.matching_permissions([dict(machine, agents_ok=False)]), [])
        group, = fleet.matching_permissions([machine])
        self.assertEqual([r['sid'] for r in group], list('01234'))
        with self.assertRaises(sb.RpcError):
            sb.gate_answer(record(0, 'make'), dict(id=group[0]['id'], sid='0', choice='allow',
                           review=group[0]['review']), 0, lambda: [])
        machine['sessions'].append(dict(rows[0], asks=[]))
        self.assertEqual([r['sid'] for r in fleet.matching_permissions([machine])[0]], list('1234'))
        machine['online'] = False
        self.assertEqual(fleet.matching_permissions([machine]), [])


    def test_selected_questions_are_sent_individually(self):
        app = Mock()
        app._answerable.side_effect = lambda b: (b['machine'], b['sid'])
        app.feat.subs.asked.return_value = False
        app._call.side_effect = [server.HttpError(409, 'Offline'), {'ok': True}]
        frozen = [dict(machine='node', sid=str(i), id='q-' + str(i) * 32, choice='allow', review='scope')
                  for i in range(5)]
        import threading
        app.fleet.lock = threading.Lock()
        app.fleet.state = {'node': dict(online=True, sessions=[
            dict(sid=r['sid'], kind='background', asks=[dict(id=r['id'], review=r['review'], line='make test',
                 folder='/project', kind='permission', tool='Bash', choices=['allow', 'deny'])]) for r in frozen])}
        machine = app.fleet.state['node']
        sessions, first = machine['sessions'], dict(frozen[0])
        for flag, bad, rows, code in [('online', False, sessions, 409), ('online', False, [], 503), ('agents_ok', False, [], 503)]:
            machine.update({flag: bad, 'sessions': rows})
            with self.assertRaises(server.HttpError) as refused:
                server.App.answer(app, dict(first), 'desktop', None)
            self.assertEqual(refused.exception.code, code)
            machine.update({flag: not bad, 'sessions': sessions})
        app._call.assert_not_called()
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

    def test_one_action_per_event_and_no_assumed_delivery(self):
        self.assertEqual(self.watch['active'], [self.token])
        self.service._row.return_value = dict(status='idle', ask=True)
        with self.assertRaises(Refused):
            self.act('fix', event=self.token)
        self.app.message.assert_not_called()
        self.service._row.return_value = dict(status='idle')
        self.app.message.return_value = dict(ok=True)
        self.act('fix', event=self.token)
        self.assertIn('unclear', self.watch['events'][self.token]['result'])
        with self.assertRaises(Refused):
            self.act('fix', event=self.token)

    def test_sources_and_following_checks_survive_reordered_pages(self):
        self.act('fix', event=self.token)
        self.app.jobs['j'] = dict(state='done')
        self.batch['events'] = ['review-3', 'review-3', 'check-2']
        self.pr['checks'] = dict(state='running')
        self.service._scan_watch(self.url, self.watch)
        self.batch['events'].reverse()
        self.service._scan_watch(self.url, self.watch)
        events = self.service.watch_view(self.local, 'node', self.body['sid'])['watch_events']
        self.assertEqual(len(events), 2)
        self.assertEqual(events[0]['source'], self.url + '#discussion_r3')
        self.assertEqual(events[1]['source'], 'https://github.com/example/shop/runs/2')
        self.assertIn('running', events[1]['result'])

    def test_fix_outcome_follows_destination_and_new_revision_after_restart(self):
        self.act('fix', event=self.token)
        target = 'b' * 36
        self.app.jobs['j'] = dict(state='done', sid=target)
        prompt = self.app.message.call_args.args[0]['text']
        self.assertIn('Fix: changed', prompt)
        page = dict(ok=True, sid=target, items=[dict(k='user', text=prompt),
                                             dict(k='text', text='Private reply.\nFix: changed')])
        with patch.object(self.service, '_ask', return_value=page) as read:
            self.service._read_fixes(self.url, self.watch)
            read.assert_called_once_with('node', dict(verb='transcript', sid=target), timeout=20)
            self.assertNotIn('outcome', self.watch['events'][self.token])
            page['working'] = False
            self.service._read_fixes(self.url, self.watch)
            self.service._read_fixes(self.url, self.watch)
            self.assertEqual(read.call_count, 2)
        self.batch['head'] = 'c' * 40
        self.pr['checks'] = dict(state='passed')
        self.service._scan_watch(self.url, self.watch)
        self.app.jobs.clear()
        reopened = changes.Changes(self.app, self.service.path.parent, Refused)
        view = reopened.watch_view(self.local, 'node', self.body['sid'])
        event = next(e for e in view['watch_events'] if e['id'] == self.token)
        self.assertEqual(event['destination'], target)
        self.assertIn('local change', event['result'])
        self.assertIn('New revision cccccccc', event['result'])
        self.assertIn('passed', event['result'])
        self.assertNotIn('Private reply', str(reopened.watches))
        self.app.message.assert_called_once()

    def test_only_the_fix_reply_counts(self):
        def outcome(*rows):
            return self.service._outcomes(dict(working=False, items=list(rows)), {'fix': 'one'})
        prompt = dict(k='user', text='fix')
        unrelated = dict(k='user', text='something else')
        changed = dict(k='text', text='Fix: changed')
        self.assertEqual(outcome(prompt, unrelated, changed), {})
        self.assertIn('error', outcome(prompt, dict(k='note', what='error'), unrelated, changed)['one'])
        self.assertIn('interrupted', outcome(prompt, changed, dict(k='note', what='stopped'))['one'])
        self.assertIn('could not finish', outcome(prompt, dict(k='text', text='Fix: blocked'))['one'])
        self.assertNotIn('local change', outcome(prompt, dict(k='text', text='Fix: changed then reverted'))['one'])

    def test_maybe_sent_is_not_failed(self):
        self.act('fix', event=self.token)
        self.app.jobs['j'] = dict(state='error', maybe_sent=True)
        view = self.service.watch_view(self.local, 'node', self.body['sid'])
        self.assertIn('unclear', view['watch_events'][0]['result'])
        self.assertFalse(view['watch_events'][0]['preview'])

    def test_checks_match_the_revision(self):
        data = dict(statusCheckRollup=[], headRefOid='a' * 40)
        with patch.object(sb, '_gh', return_value=data):
            self.assertEqual(sb._pr_checks_of('example/shop', 4, 0, 'b' * 40)['state'], 'unknown')
            self.assertEqual(sb._pr_checks_of('example/shop', 4, 0, 'a' * 40)['state'], 'none')
            for broken in [None, {}, dict(name='check', status='COMPLETED'), dict(context='ci', state=[])]:
                data['statusCheckRollup'] = [dict(context='build', state='SUCCESS'), broken]
                self.assertEqual(sb._pr_checks_of('example/shop', 4, 0, 'a' * 40)['state'], 'unknown')
            data.pop('statusCheckRollup')
            self.assertEqual(sb._pr_checks_of('example/shop', 4, 0, 'a' * 40)['state'], 'unknown')

    def test_watch_reopens_before_stop(self):
        self.service.watch_store.loaded = False
        self.service.watches = {}
        self.act('stop')
        self.assertFalse(self.service.watches)

    def test_first_offline_view_reads_saved_watch(self):
        self.service.pr.side_effect = Refused()
        self.service.watch_store.loaded = False
        self.service.watches = {}
        self.assertTrue(self.service.get('/api/pr/node/' + self.body['sid'], {})['watching'])
        self.service.pr.side_effect = None
        self.service.pr.return_value = {}
        self.service.watch_store.loaded = False
        self.service.watches = {}
        self.assertTrue(self.service.get('/api/pr/node/' + self.body['sid'], {})['watching'])

    def test_slow_fix_lookup_cannot_overlap_the_next_watch_pass(self):
        with patch.object(changes.threading, 'Thread') as thread:
            self.service._poll_watches()
            self.service.watch_next = 0
            self.service._poll_watches()
            thread.assert_called_once()
            thread.call_args.kwargs['target']()
            self.service._poll_watches()
            self.assertEqual(thread.call_count, 2)

    def test_failed_watch_start_allows_next_poll(self):
        with patch.object(changes.threading.Thread, 'start', side_effect=RuntimeError()), self.assertRaises(RuntimeError):
            self.service.after_poll()
        with patch.object(changes.threading.Thread, 'start') as start:
            self.service._poll_watches()
            start.assert_called_once()

    def test_failed_worker_start_allows_next_poll(self):
        self.service.prs = {'key': {}}
        self.service.due = Mock(return_value=[('key', 'node', self.body['sid'])])
        self.service.watch_next = float('inf')
        with patch.object(changes.threading.Thread, 'start', side_effect=RuntimeError()), self.assertRaises(RuntimeError):
            self.service.after_poll()
        self.assertFalse(self.service.looking)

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

    def test_two_clients_keep_failed_fix_link_and_either_can_stop(self):
        def phone(action):
            return self.service.watch_action(dict(self.body, watch_action=action, event=self.token), 'iphone', None)

        def events():
            return self.service.watch_view(self.local, 'node', self.body['sid'])['watch_events']

        desktop = events()
        phone('watch')
        self.batch['events'] += ['comment-9', 'comment-9']
        self.service._scan_watch(self.url, self.watch)
        self.assertEqual(len(events()), 2)
        self.assertEqual(desktop[0]['id'], self.token)
        phone('fix')
        self.app.jobs['j'] = dict(state='error')
        self.batch['events'].reverse()
        with self.assertRaises(Refused):
            self.act('fix', event=self.token)
        for client in (events(), events()):
            self.assertEqual(len(client), 2)
            failed, = [event for event in client if event['id'] == self.token]
            self.assertIn('failed', failed['result'])
            self.assertEqual(failed['destination'], self.body['sid'])
            self.assertFalse(failed['preview'])
        phone('stop')
        self.assertFalse(self.service.watch_view(self.local, 'node', self.body['sid']).get('watching'))
        self.act('watch')
        self.act('stop')
        with self.assertRaises(Refused):
            phone('fix')
        self.app.message.assert_called_once()

    def test_revoked_access_preserves_watch_until_reconnected(self):
        self.service._ask.return_value = dict(gh='refused')
        with self.assertRaises(Refused):
            self.act('fix', event=self.token)
        self.app.message.assert_not_called()
        self.service._ask.return_value = dict(pr=self.pr, gh='ok', watch=self.batch)
        self.service._scan_watch(self.url, self.watch)
        self.assertEqual(self.watch['active'], [self.token])
        self.act('fix', event=self.token)
        self.app.message.assert_called_once()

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

    def test_late_poll_failure_does_not_hide_a_newer_success(self):
        def refresh(*args, **kwargs):
            self.service._ask.side_effect = None
            self.service._scan_watch(self.url, self.watch)
            return dict(gh='limit')

        self.service._ask.side_effect = refresh
        with patch.object(changes.threading, 'Thread') as thread:
            self.service._poll_watches()
            thread.call_args.kwargs['target']()
        self.assertEqual(self.watch['status'], 'Watching')
        self.assertEqual(self.watch['active'], [self.token])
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
        pending = self.service.watch_view(self.local, 'node', self.body['sid'])
        self.assertIn('unclear', pending['watch_events'][0]['result'])
        self.app.jobs['j'] = dict(state='done')
        view = self.service.watch_view(self.local, 'node', self.body['sid'])
        self.assertIn('Delivered', view['watch_events'][0]['result'])
        reopened = changes.Changes(self.app, self.service.path.parent, Refused)
        self.app.jobs.clear()
        view2 = reopened.watch_view(self.local, 'node', self.body['sid'])
        self.assertIn('Delivered', view2['watch_events'][0]['result'])

    def test_unopened_jobs_store_never_marks_sending_as_unclear(self):
        self.app.message.return_value = dict(ok=True, job='j-wait')
        self.act('fix', event=self.token)
        self.app.jobs_open = lambda: False
        view = self.service.watch_view(self.local, 'node', self.body['sid'])
        self.assertEqual(view['watch_events'][0]['result'], 'Sending to chat')
        self.app.jobs_open = lambda: True
        self.app.jobs['j-wait'] = dict(state='done')
        view2 = self.service.watch_view(self.local, 'node', self.body['sid'])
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
