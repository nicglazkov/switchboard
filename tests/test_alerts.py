"""#158: an alert when a chat asks something or finishes. Nothing here reaches Apple: the pushes go to a list."""
import datetime, json, sys, time, unittest
from pathlib import Path
from tempfile import mkdtemp

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'agent'))
import alerts, apns, features, fleet, options, sb, server  # noqa: E402
from tests.test_live_state import Fake, s  # noqa: E402
from tests.test_rpc import NOW, SID_A, SID_B  # noqa: E402
from tests.test_server import MACH  # noqa: E402

ALLOW = {'summary': 'Allow Bash to run the tests?'}
PHONE, OLD_PHONE = 'ab' * 32, 'cd' * 32


def asks(**kw):
    return s(**dict({'status': 'waiting', 'title': 'Fix the login page', 'ask': ALLOW}, **kw))


class Base(unittest.TestCase):
    def setUp(self):
        self.f, self.now, self.state, self.cfg = Fake(), [NOW], Path(mkdtemp()), Path(mkdtemp())
        self.sent = []
        self.app = self.make()
        self.where = self.app._label('desk')

    def make(self):
        app = server.App(fleet.Fleet(MACH, self.f, clock=lambda: self.now[0]), state_dir=self.state, web_dir=self.state,
                         clock=lambda: self.now[0], cfg_dir=self.cfg, retry_waits=(0, 0),
                         pusher=lambda title, body, url, kind, group: self.sent.append((kind, title, body, url, group)))
        app._poll_soon = lambda *a, **k: None
        app.clear_pusher = lambda group, before: self.sent.append(('clear', group))
        return app

    def look(self, after=0, *rows, app=None):
        """`after` seconds later the computer answers with these rows, and the server looks at them."""
        self.now[0] += after
        self.f.clock, self.f.rows = self.now[0], list(rows)
        (app or self.app).fleet.poll()
        self.again = (app or self.app).alerts.check()

    def blind(self, after, *rows):
        """The computer answers, but its Claude Code could not say what runs."""
        self.now[0] += after
        self.f.clock, self.f.rows = self.now[0], list(rows)
        self.app.fleet.poll()
        self.app.fleet.state['desk']['agents_ok'] = False
        self.app.alerts.check()

    def told(self):
        out, self.sent[:] = list(self.sent), []
        return out

    def kinds(self):
        return [x[0] for x in self.told()]


class QuestionTest(Base):
    def test_partial_computer_list_keeps_question(self):
        from unittest.mock import patch
        self.look(0, asks())
        self.look(11, asks())
        self.assertEqual(self.kinds(), ['ask'])
        with patch.object(self.app, 'sessions', return_value={'machines': []}):
            self.app._fleet_shut = True
            self.app.alerts.check()
            self.assertEqual(self.kinds(), [])
            self.app._fleet_shut = False
            self.app.alerts.check()
            self.assertEqual(self.kinds(), ['clear'])

    def test_failed_timer_start_can_be_retried(self):
        from unittest.mock import patch
        a = self.app.alerts
        a.on = True
        with patch.object(alerts.threading, 'Timer') as timer:
            timer.return_value.start.side_effect = [RuntimeError(), None]
            with self.assertRaises(RuntimeError):
                a.soon(1)
            a.soon(2)
            self.assertEqual(timer.call_count, 2)

    def test_unreadable_alerts_keep_the_last_list(self):
        alerts = self.app.alerts
        alerts.open['chat'] = {'at': 1}
        alerts.mem.loaded = False
        alerts._take(None, 'unreadable')
        self.assertIn('chat', alerts.open)

    def test_one_alert_that_says_which_chat_and_what_it_wants(self):
        row = asks()
        self.look(0, row)
        self.assertEqual((self.told(), self.again), ([], 10), 'not at once: it may be answered right away')
        self.look(11, row)
        self.assertEqual(self.told(), [('ask', 'Fix the login page', f'{self.where}: Allow Bash to run the tests?',
                                        f'/s/desk/{SID_A}', self.app.alerts.listed()[0]['id'])])
        for _ in range(5):
            self.look(20, row)
        self.look(20, dict(row, ask={'summary': 'May it run the tests? (a better summary)'}))
        self.assertEqual(self.told(), [], 'one question, one alert')

    def test_answered_at_once_is_never_sent(self):
        self.look(0, asks())
        self.look(5, s(status='busy'))
        self.look(20, s(status='busy'))
        self.assertEqual(self.told(), [])

    def test_a_ping_waits_for_the_computer_to_agree(self):
        self.look(0, s(status='busy'))
        self.now[0] += 1
        self.app.ping({'machine': 'desk', 'session_id': SID_A, 'why': 'wait', 'kind': 'permission_prompt'})
        self.app.alerts.check()
        self.now[0] += 11
        self.assertEqual(self.app.alerts.check(), 3, 'nothing heard since the ping: ask it, and look again')
        self.assertEqual(self.told(), [])
        self.look(1, asks())
        self.assertEqual(self.kinds(), ['ask'])

    def test_the_next_question_is_news(self):
        self.look(0, asks())
        self.look(11, asks())
        self.assertEqual(self.kinds(), ['ask'])
        self.look(60, asks(active=self.now[0] + 50))  # answered and asked again between two polls
        self.assertEqual((self.kinds(), self.app.alerts.listed()), (['clear'], []), 'the first one is answered')
        self.look(11, asks(active=self.now[0] - 10))
        self.assertEqual(self.kinds(), ['ask'])

    def test_a_row_that_flickers_is_not_news(self):
        self.look(0, asks())
        self.look(11, asks())
        original = self.app.alerts.listed()[0]['id']
        self.look(20, s(status='busy'))
        self.assertEqual(self.kinds(), ['ask', 'clear'])
        self.look(20, asks())
        self.look(20, asks())
        self.assertEqual((self.told(), len(self.app.alerts.listed())), ([], 1), 'on the list again, and no second push')
        self.assertEqual(self.app.alerts.listed()[0]['id'], original)
        self.look(5, s(status='busy'))
        self.look(5, asks(ask={'summary': 'Allow Edit?'}))  # the second of two permissions in one reply
        self.look(20, asks(ask={'summary': 'Allow Edit?'}))
        self.assertEqual(self.kinds(), ['clear', 'ask'])

    def test_a_dismissed_question_stays_dismissed_when_its_row_flickers(self):
        self.look(0, asks())
        self.look(11, asks())
        self.app.post('/api/alerts', {'machine': 'desk', 'sid': SID_A})
        self.look(20, s(status='busy'))
        self.look(20, asks())
        self.assertEqual(self.app.alerts.listed(), [])

    def test_a_computer_that_cannot_say_what_runs_changes_nothing(self):
        self.look(0, asks())
        self.look(11, asks())
        self.assertEqual(self.kinds(), ['ask'])
        a = self.app.alerts.listed()
        self.blind(20, s(status=None, title='Fix the login page'))
        self.assertEqual((self.told(), self.app.alerts.listed()), ([], a))
        self.look(20, asks(ask={'summary': 'May it run the tests? (a card in place of the plain line)'}))
        self.look(20, asks(ask={'summary': 'May it run the tests? (a card in place of the plain line)'}))
        self.assertEqual((self.told(), len(self.app.alerts.listed())), ([], 1))

    def test_answered_between_a_poll_and_the_alert(self):
        self.look(0, asks())
        self.look(2, asks())
        self.now[0] += 8  # answered 5 s in; the last answer from the computer is from before that
        self.assertEqual((self.app.alerts.check(), self.told()), (3, []))
        self.look(1, s(status='busy'))
        self.assertEqual(self.told(), [])

    def test_two_permissions_in_a_chat_claude_started(self):
        self.app.feat.started.put(f'desk/{SID_A}', 'claude', 'mark')  # listed only while it waits at a prompt
        self.look(0, asks())
        self.look(11, asks())
        self.assertEqual(self.kinds(), ['ask'])
        self.look(5, s(status='busy'))
        self.assertEqual([r for m in self.app.sessions()['machines'] for r in m['sessions']], [])
        self.look(5, asks(ask={'summary': 'Allow Edit?'}))
        self.look(11, asks(ask={'summary': 'Allow Edit?'}))
        self.assertEqual([(x[0], x[2]) for x in self.told() if x[0] == 'ask'], [('ask', f'{self.where}: Allow Edit?')])

    def test_two_permissions_with_nothing_seen_in_between(self):
        first, second = asks(last_ts=NOW - 60), asks(last_ts=NOW + 14, ask={'summary': 'Allow Edit?'})
        self.look(0, first)
        self.look(11, first)
        self.assertEqual(self.kinds(), ['ask'])
        self.look(5, second)  # the first one's result is in the transcript: it was answered
        self.look(11, second)
        self.assertEqual([x[0] for x in self.told()], ['clear', 'ask'])
        self.assertEqual([a['text'] for a in self.app.alerts.listed()], ['Allow Edit?'])

    def test_other_words_for_the_same_question_reach_the_open_alert(self):
        self.look(0, asks())
        self.look(11, asks())
        self.told()
        self.look(5, asks(ask={'summary': 'Allow Edit?'}))
        self.assertEqual((self.told(), [a['text'] for a in self.app.alerts.listed()]), ([], ['Allow Edit?']))

    def test_a_card_that_comes_after_another_tool_finished(self):
        plain = {'summary': 'Allow Bash?', 'source': 'claude_code'}
        card = {'summary': 'May it run the tests before the release?', 'source': 'haiku'}
        for needs in ({}, {'needs': 'Allow Bash?'}):  # with and without Claude Code's own line
            with self.subTest(needs=needs):
                self.sent.clear()
                self.app, t = self.make(), self.now[0]
                self.app.alerts.asked, self.app.alerts.open = {}, {}
                row = lambda ask, last: asks(ask=ask, last_ts=last, active=t - 60, **needs)  # noqa: E731
                self.look(0, row(plain, t - 60))
                self.look(11, row(plain, t - 60))
                self.look(5, row(plain, t + 14))  # another tool of that reply finished
                self.look(30, row(card, t + 14))
                self.look(11, row(card, t + 14))
                self.assertEqual(self.kinds(), ['ask'])
                self.assertEqual([a['text'] for a in self.app.alerts.listed()], [card['summary']])
                self.look(5, row(plain, t + 60), app=self.app)  # both at once, and the plain line again
                self.look(11, row(plain, t + 60))
                self.assertEqual(self.kinds(), [])

    def test_a_card_and_a_finished_tool_in_the_same_look(self):
        self.look(0, asks(needs='Allow Bash?', last_ts=NOW - 60))
        self.look(11, asks(needs='Allow Bash?', last_ts=NOW - 60))
        self.look(30, asks(needs='Allow Bash?', last_ts=NOW + 20, ask={'summary': 'Run the tests?', 'source': 'haiku'}))
        self.look(11, asks(needs='Allow Bash?', last_ts=NOW + 20, ask={'summary': 'Run the tests?', 'source': 'haiku'}))
        self.assertEqual(self.kinds(), ['ask'])

    def test_a_sentence_that_stands_in_for_no_line_is_not_the_questions_own(self):
        for said in alerts.NO_LINE if hasattr(alerts, 'NO_LINE') else ('Claude is waiting for your reply.',):
            for first in ({'ask': {'summary': said, 'source': 'claude_code'}}, {'needs': said, 'ask': None}):
                with self.subTest(said=said, first=first):
                    self.sent.clear()
                    self.app, t = self.make(), self.now[0]
                    self.app.alerts.asked, self.app.alerts.open = {}, {}
                    card = {'summary': 'Which layout do you want?', 'source': 'haiku'}
                    row = lambda **kw: asks(**dict({'active': t - 60, 'last_ts': t - 60}, **kw))  # noqa: E731
                    self.look(0, row(**first))
                    self.look(11, row(**first))
                    self.look(30, row(ask=card))
                    self.assertEqual(self.kinds(), ['ask'])
                    self.look(30, s(status='stopped', active=t - 60))  # the idle cleanup, before its note is kept
                    self.look(5, row(ask=card, needs=card['summary']))  # the note says the card's words are Claude Code's
                    self.look(11, row(ask=card, needs=card['summary']))
                    self.assertEqual(self.kinds(), ['clear'])

    def test_the_stand_in_sentences_are_the_ones_that_are_made(self):
        self.assertEqual(set(alerts.NO_LINE), {sb.ASK_DEFAULT, features.ASKED_TEXT})

    def test_a_reply_while_a_prompt_waits_is_not_news_once_its_id_is_gone(self):
        self.look(0, asks(asks=[{'id': 'q-1'}]))
        self.look(11, asks(asks=[{'id': 'q-1'}]))
        self.look(20, asks(asks=[{'id': 'q-1'}], active=NOW + 25))
        self.look(20, asks(active=NOW + 25))  # its request expired: only the terminal can answer now
        self.look(11, asks(active=NOW + 25))
        self.assertEqual(self.kinds(), ['ask'])

    def test_replacement_prompt_gets_its_own_wait(self):
        self.look(0, asks(asks=[{'id': 'first'}]))
        self.look(9, asks(asks=[{'id': 'second'}]))
        self.look(2, asks(asks=[{'id': 'second'}], needs='Changed words'))
        self.assertEqual(self.kinds(), [])
        self.look(8, asks(asks=[{'id': 'second'}]))
        self.assertEqual(self.kinds(), ['ask'])

    def test_a_prompt_with_an_id_is_told_by_it(self):
        row = lambda i, **kw: asks(asks=[{'id': i}], **kw)  # noqa: E731
        self.look(0, row('q-1'))
        self.look(11, row('q-1'))
        self.look(20, row('q-1', active=NOW + 25, ask={'summary': 'Other words'}))
        self.look(11, row('q-1', active=NOW + 25, ask={'summary': 'Other words'}))
        self.assertEqual(self.kinds(), ['ask'])
        self.look(5, row('q-2'))  # the same words, asked again
        self.look(11, row('q-2'))
        self.assertEqual(self.kinds(), ['clear', 'ask'])
        self.look(5, s(status='busy'))
        self.look(5, asks(ask={'summary': 'Allow Edit?'}))  # one that only the terminal can answer has none
        self.look(11, asks(ask={'summary': 'Allow Edit?'}))
        self.assertEqual(self.kinds(), ['clear', 'ask'])

    def test_a_file_that_cannot_be_saved_is_said_and_tried_again(self):
        said, save, full = [], self.app.alerts.mem.save, [True]

        def put(d):
            if full[0]:
                raise OSError('No space left on device')
            save(d)
        self.app.alerts.mem.save, self.app.alerts.log = put, said.append
        self.look(0, asks())
        self.look(11, asks())
        self.look(5, asks())
        self.assertEqual(self.kinds(), ['ask'], 'it is sent all the same')
        self.assertEqual(len([x for x in said if 'alerts.json' in x]), 1, said)
        self.assertIsNotNone(self.again, 'the save is tried again')
        full[0] = False
        self.look(5, asks())
        app = self.make()
        self.look(5, asks(), app=app)
        self.look(11, asks(), app=app)
        self.assertEqual(self.told(), [], 'a restart repeats nothing')

    def test_a_waiting_chat_does_not_write_the_file_on_every_look(self):
        self.look(0, asks())
        self.look(11, asks())
        saved, save = [], self.app.alerts.mem.save
        self.app.alerts.mem.save = lambda d: saved.append('alerts.json') or save(d)
        for _ in range(20):
            self.look(60, asks())
        self.assertEqual(saved.count('alerts.json'), 0)
        self.look(3600, asks())
        self.assertEqual(saved.count('alerts.json'), 1, 'when it was last seen waiting is kept, about hourly')

    def test_a_restart_repeats_nothing_and_old_questions_are_not_news(self):
        self.look(0, asks())
        self.look(11, asks())
        self.told()
        current = self.app.alerts.listed()[0]['id']
        app = self.make()
        self.assertEqual(len(app.alerts.listed()), 1, 'the open ones are kept')
        old = asks(sid=SID_B, active=NOW - 7200)
        self.look(30, asks(), old, app=app)
        self.look(30, asks(), old, app=app)
        self.assertEqual(self.told(), [])
        self.look(30, s(status='busy'), old, app=app)
        self.assertEqual(self.told(), [('clear', current)])

    def test_a_computer_that_is_offline_says_nothing(self):
        self.look(0, asks())
        self.look(11, asks())
        self.told()
        self.app.fleet.state['desk'].update(online=False, sessions=[])
        self.now[0] += 60
        self.app.alerts.check()
        self.assertEqual((self.told(), len(self.app.alerts.listed())), ([], 1))

    def test_a_chat_claude_started_asks_the_person_only_at_a_prompt(self):
        self.app.set_prefs({'show_all_chats': True})
        for sid, row, want in ((SID_A, asks(status='idle', state='blocked'), []), (SID_B, asks(sid=SID_B), ['ask'])):
            self.app.feat.started.put(f'desk/{sid}', 'claude', 'mark')
            self.look(0, row)
            self.look(11, row)
            self.assertEqual([k for k in self.kinds() if k != 'clear'], want)


class FinishedTest(Base):
    def setUp(self):
        super().setUp()
        self.app.set_prefs({'notify': {'finished': True}})

    def turn(self, secs, **kw):
        t0 = self.now[0]
        self.look(0, s(status='busy', title='Long job', turn_started=t0 - 30, **kw))
        self.look(secs, s(status='busy', title='Long job', turn_started=t0 - 30, active=self.now[0], **kw))
        self.look(1, s(title='Long job', active=self.now[0], **kw))
        self.look(11, s(title='Long job', active=self.now[0], **kw))

    def test_a_long_turn_alerts_once_and_a_short_one_never(self):
        self.turn(720)
        current = self.app.alerts.listed()[0]['id']
        self.assertEqual(self.told(), [('finished', 'Long job', f'{self.where}: Reply finished after 12 min.', f'/s/desk/{SID_A}', current)])
        self.look(60, s(title='Long job'))
        self.assertEqual(self.told(), [])
        self.turn(60)
        self.assertEqual(self.told(), [('clear', current)], 'it works again, so the old alert goes')

    def test_not_for_chats_other_chats_sent(self):
        self.app.set_prefs({'show_all_chats': True})
        self.app.feat.started.put(f'desk/{SID_A}', 'claude', 'mark')
        self.turn(900)
        self.assertEqual(self.told(), [])

    def test_failed_turn_does_not_send_finished(self):
        self.look(0, s(status='busy', turn_started=NOW - 900))
        self.look(20, s(status='idle', turn_error='Usage limit reached.'))
        self.look(20, s(status='idle', turn_error='Usage limit reached.'))
        self.assertEqual(self.told(), [])

    def test_a_chat_somebody_stopped_did_not_finish(self):
        self.look(0, s(status='busy', turn_started=NOW - 900))
        self.look(20, s(status='stopped'))
        self.look(20, s(status='stopped'))
        self.assertEqual(self.told(), [])

    def test_a_chat_that_left_a_command_running_finished(self):
        self.look(0, s(status='busy', turn_started=NOW - 30))
        self.look(900, s(status='busy', turn_started=NOW - 30, active=NOW + 900))
        done = s(status='busy', turn_open=False, active=NOW + 900)
        self.look(1, done)
        self.look(11, done)
        self.assertEqual(self.kinds(), ['finished'])

    def test_a_command_left_running_does_not_make_a_short_turn_long(self):
        self.look(0, s(status='busy', turn_started=NOW - 30))
        row = s(status='busy', turn_open=False, active=NOW + 30, child_ts=NOW + 40)
        for t in (60, 600, 400, 11):  # its first lines count as work for 15 minutes
            self.look(t, row)
        self.assertEqual(self.told(), [])

    def test_a_computer_that_cannot_say_what_runs_keeps_the_turn(self):
        self.look(0, s(status='busy', turn_started=NOW - 30))
        self.blind(600, s(status=None))
        self.look(300, s(active=NOW + 890))
        self.look(11, s(active=NOW + 890))
        self.assertEqual(self.kinds(), ['finished'])

    def test_its_own_switch(self):
        self.app.set_prefs({'notify': {'finished': False}})
        self.turn(900)
        self.assertEqual(self.told(), [])
        self.look(0, asks(active=self.now[0]))
        self.look(11, asks(active=self.now[0]))
        self.assertEqual(self.kinds(), ['ask'])


class SettingsTest(Base):
    def test_the_switch_for_questions(self):
        self.app.set_prefs({'notify': {'ask': False}})
        self.look(0, asks())
        self.look(11, asks())
        self.app.set_prefs({'notify': {'ask': True}})
        self.look(11, asks())
        self.assertEqual((self.told(), self.app.alerts.listed()), ([], []), 'turning it on does not bring up old ones')

    def test_quiet_hours_hold_a_question_until_they_end(self):
        tz = fleet._zone(fleet.DAY_TZ)
        hm = lambda t: datetime.datetime.fromtimestamp(t, tz).strftime('%H:%M')  # noqa: E731
        self.app.set_prefs({'quiet_hours': {'on': True, 'from': hm(NOW - 3600), 'to': hm(NOW + 3600)}})
        answered = asks(sid=SID_B)
        self.look(0, asks(), answered)
        self.look(30, asks(), answered)
        self.app._push('Task finished', 'x', '/', 'jobs')
        self.assertEqual((self.told(), self.app.get('/api/alerts')['quiet']), ([], True))
        self.look(3600, asks(), s(sid=SID_B))
        self.assertEqual([x[3] for x in self.told()], [f'/s/desk/{SID_A}'], 'only the one that still waits')

    def test_quiet_hours_over_midnight(self):
        q, utc = {'on': True, 'from': '22:00', 'to': '07:00'}, datetime.timezone.utc
        at = lambda h, m=0: datetime.datetime(2026, 12, 24, h, m, tzinfo=utc).timestamp()  # noqa: E731
        self.assertEqual([options.quiet_now(q, at(*x), utc) for x in ((21, 59), (22,), (3,), (6, 59), (7,))], [False, True, True, True, False])
        day = {'on': True, 'from': '09:00', 'to': '10:00'}
        self.assertEqual([options.quiet_now(day, at(*x), utc) for x in ((8, 59), (9,), (10,))], [False, True, False])
        self.assertFalse(options.quiet_now(dict(q, on=False), at(3), utc))

    def test_settings_are_checked(self):
        self.assertEqual(self.app.prefs()['quiet_hours'], {'on': False, 'from': '22:00', 'to': '07:00'})
        self.assertEqual(self.app.set_prefs({'quiet_hours': {'on': True}})['quiet_hours'], {'on': True, 'from': '22:00', 'to': '07:00'})
        for bad in ({'quiet_hours': {'from': '25:00'}}, {'quiet_hours': 'x'}, {'quiet_hours': {'on': 1}}, {'quiet_hours': {'to': '22:00'}},
                    {'hide_alert_text': 'yes'}):
            with self.assertRaises(server.HttpError) as e:
                self.app.set_prefs(bad)
            self.assertEqual(e.exception.code, 400, bad)

    def test_hidden_text_names_nothing(self):
        self.app.set_prefs({'hide_alert_text': True, 'notify': {'jobs': True}})
        self.look(0, asks())
        self.look(11, asks())
        self.app._push('Done on Studio', 'Secret plan', '/', 'jobs')
        told = self.told()
        self.assertEqual([x[1:3] for x in told], [('Switchboard', 'A chat needs your answer.'), ('Switchboard', 'A task finished or failed.')])
        self.assertEqual(told[0][3], f'/s/-/{SID_A}', 'Apple can read the link, and it names the computer')
        self.assertEqual(self.app.post('/api/alerts', {'machine': '-', 'sid': SID_A})['dismissed'], 1, 'a swipe on that push')
        self.assertIs(self.app.sessions()['prefs']['hide_alert_text'], True, 'an app hears it with every list')

    def test_done_notifications_default_off_for_new_and_existing_installs(self):
        # Fresh server: finished/jobs/budget off by default; ask/held on
        self.assertEqual(options.notify_clean({}), {'ask': True, 'finished': False, 'held': True, 'jobs': False, 'budget': False})
        # Existing install where earlier migration saved all True without notify_chosen -> finished/jobs/budget turned off
        self.state = Path(mkdtemp())
        (self.state / 'prefs.json').write_text(json.dumps({
            'notify': {k: True for k in options.NOTIFY_KEYS},
            'migrations': [options.MIGRATION, 'stop-check-2026-12'],
        }))
        app = self.make()
        self.assertEqual(app.prefs()['notify'], {'ask': True, 'finished': False, 'held': True, 'jobs': False, 'budget': False})
        # Explicit user opt-in in Settings is preserved across restart
        app.set_prefs({'notify': {'finished': True}})
        app2 = self.make()
        self.assertTrue(app2.prefs()['notify']['finished'])

    def test_hidden_text_in_a_live_activity(self):
        jobs = [{'kind': 'continue', 'machine': 'desk', 'sid': SID_A, 'state': 'done'},
                {'kind': 'start', 'machine': 'desk', 'sid': SID_A, 'state': 'done', 'name': 'Secret plan'},
                {'kind': 'start', 'machine': 'desk', 'state': 'error', 'error': 'No folder Secret plan on desk'},
                {'kind': 'start', 'machine': 'desk', 'state': 'running', 'step': 'x', 'note': 'Waiting for Secret plan'}]
        shown = lambda: json.dumps([self.app.live_state(j) for j in jobs])  # noqa: E731
        self.assertEqual(shown().count('Secret plan'), 3)
        self.app.set_prefs({'hide_alert_text': True})
        for name in ('Secret plan', 'desk', self.where):
            self.assertNotIn(name, shown())


class ClearTest(Base):
    def flushed(self):
        for _ in range(200):
            if self.sent:
                break
            time.sleep(0.01)
        return self.told()

    def test_same_second_copies_have_independent_alerts_and_clears(self):
        a = self.app.alerts
        for machine in ('personal', 'work'):
            a._tell(f'{machine}/{SID_A}', {'name': machine}, asks(), alerts.ASK, 'Question', NOW)
        a._flush()
        first, second = [item[-1] for item in self.told()]
        self.assertNotEqual(first, second)
        self.assertNotIn('personal', first)
        self.assertLessEqual(len(first), 64)
        self.assertEqual(a.post({'machine': '-', 'sid': SID_A})['dismissed'], 0)
        self.assertEqual(a.post({'dismiss': a.open[f'personal/{SID_A}']['id']})['dismissed'], 1)
        self.assertEqual(self.flushed(), [('clear', first)])
        self.assertEqual(a.listed()[0]['machine'], 'work')
        self.assertEqual(a.post({'machine': 'work', 'sid': SID_A})['dismissed'], 1)
        self.assertEqual(self.flushed(), [('clear', second)])

    def test_old_swipe_cannot_close_next_question_even_in_same_second(self):
        a = self.app.alerts
        key = f'desk/{SID_A}'
        a._tell(key, {'name': 'desk'}, asks(), alerts.ASK, 'First', NOW)
        first = a.open[key]['id']
        a._close(key, NOW)
        a._tell(key, {'name': 'desk'}, asks(), alerts.ASK, 'Second', NOW)
        second = a.open[key]['id']
        a._flush()
        self.assertEqual([event[-1] for event in self.told()], [first, first, second])
        self.assertNotEqual(first, second)
        self.assertEqual(a.post({'dismiss': first})['dismissed'], 0)
        self.assertEqual(a.open[key]['id'], second)

    def test_pre_upgrade_alert_keeps_its_original_clear_group(self):
        self.look(0, asks())
        self.look(11, asks())
        self.told()
        a = self.app.alerts
        old = f'ask-{SID_A}-{int(NOW + 11)}'
        a.open[f'desk/{SID_A}']['id'] = old
        self.assertEqual(a.post({'dismiss': old})['dismissed'], 1)
        self.assertEqual(self.flushed(), [('clear', f'chat-{SID_A}')])

    def test_dismissing_anywhere_clears_it_everywhere(self):
        self.look(0, asks())
        self.look(11, asks())
        self.told()
        a, = self.app.get('/api/alerts')['alerts']
        self.assertEqual((a['kind'], a['title'], a['text'], a['where'], a['sid']), ('ask', 'Fix the login page', ALLOW['summary'], self.where, SID_A))
        self.assertEqual(self.app.sessions()['alerts'], [a])
        v = self.app.version
        self.assertEqual(self.app.post('/api/alerts', {'dismiss': a['id']}), {'ok': True, 'dismissed': 1})
        self.assertGreater(self.app.version, v, 'open apps hear about it')
        self.assertEqual(self.flushed(), [('clear', a['id'])])
        self.assertEqual(self.app.post('/api/alerts', {'dismiss': a['id']}), {'ok': True, 'dismissed': 0}, 'a second device')
        self.look(20, asks())
        self.assertEqual((self.told(), self.app.sessions()['alerts']), ([], []), 'it does not come back')
        self.app = self.make()
        self.look(30, asks())
        self.assertEqual((self.told(), self.app.sessions()['alerts']), ([], []), 'still dismissed on reconnect')
        with self.assertRaises(server.HttpError):
            self.app.post('/api/alerts', {})

    def test_a_chat_that_is_gone_has_no_alert(self):
        self.look(0, asks())
        self.look(11, asks())
        self.told()
        current = self.app.alerts.listed()[0]['id']
        self.look(20)
        self.assertEqual((self.told(), self.app.alerts.listed()), ([('clear', current)], []))

    def test_only_phones_that_can_clear_are_told(self):
        got = []

        class Apple:
            sandbox = True

            def push_clear(self, token, group, before, sandbox=None):
                got.append((token, group, before))
                return 200, ''
        push = server.Pushers(Apple(), sleep=lambda s: None)
        push.attach(self.app)
        self.app.post('/api/devices', {'token': PHONE, 'can': ['clear', 'fly']})
        self.app.post('/api/devices', {'token': OLD_PHONE})
        self.app.clear_pusher('chat-x', 5)
        self.assertEqual(got, [(PHONE, 'chat-x', 5)])
        self.assertEqual(self.app.devices()[PHONE]['can'], ['clear'])

    def test_what_apple_is_sent(self):
        ran = []

        class Out:
            stdout, stderr = '\n200', ''

        a = apns.Apns.__new__(apns.Apns)
        a.topic, a.sandbox, a.clock, a._auth = 'com.example.app', True, lambda: 100, lambda: ''
        a.runner = lambda args, **k: ran.append((args, k['input'].splitlines())) or Out  # curl reads the rest on stdin
        a.push_clear(PHONE, 'chat-x', 7.9)
        a.push(PHONE, 't', 'b', '/', thread='ask', collapse='chat-x')
        a.push(PHONE, 't', 'b', '/', thread='jobs')
        data = [json.loads(json.loads(x[7:])) for _, lines in ran for x in lines if x.startswith('data = ')]
        self.assertEqual(data[0], {'aps': {'content-available': 1}, 'clear': 'chat-x', 'before': 7})
        self.assertIn('header = "apns-push-type: background"', ran[0][1])
        self.assertIn('header = "apns-priority: 5"', ran[0][1])
        self.assertFalse([x for args, _ in ran for x in args if 'chat-x' in x or PHONE in x], 'every local user can read the command line')
        self.assertEqual([d['aps'].get('category') for d in data[1:]], ['chat', None])

    def test_the_gateway_names_the_alert_as_it_did_when_it_was_sent(self):
        g = apns.Gateway('https://gateway.example', b'\x01' * 32)
        out = []
        g._run = lambda body: out.append(body) or (200, '')
        g.push(PHONE, 't', 'b', '/', thread='ask', collapse='chat-x')
        g.push_clear(PHONE, 'chat-x', 7)
        self.assertEqual((out[1]['kind'], out[1]['collapse'], out[1]['before']), ('clear', out[0]['collapse'], 7))
        self.assertNotIn('chat-x', json.dumps(out))
        exact = 'chat3-' + 'ba' * 16
        g.push(PHONE, 't', 'b', '/', thread='ask', collapse=exact)
        g.push_clear(PHONE, exact, 9)
        self.assertEqual([x['collapse'] for x in out[-2:]], [exact, exact])
        self.assertNotEqual(g._collapse('chat3-studio'), 'chat3-studio')


class SubChatNotifyTest(Base):
    """Rule B: no phone alerts, desktop alerts or status-line badges from sub-chats by default, also on existing installs."""
    APP = 'SwitchboardDesktop/1'

    def _link_sub(self, child=SID_B, parent=SID_A, by='chat'):
        self.app.feat.subs._link(f'desk/{child}', {'machine': 'desk', 'sid': parent, 'by': by, 'at': self.now[0]})

    def test_sub_chat_does_not_alert_by_default_even_on_existing_install(self):
        # existing install: every notify kind explicitly on, no sub_notify key saved
        (self.state / 'prefs.json').write_text(json.dumps({
            'notify': {k: True for k in options.NOTIFY_KEYS},
            'migrations': list(options.MIGRATIONS),
        }))
        self.app = self.make()
        self.assertFalse(self.app.prefs()['sub_notify'])
        self.assertFalse(self.app.sessions()['prefs']['sub_notify'])
        self.assertFalse(self.app.alerts.view()['settings']['sub_notify'])
        self._link_sub(SID_B, SID_A)
        parent = s(sid=SID_A, status='idle', title='Parent chat')
        child = asks(sid=SID_B, title='Sub chat')
        # sub-chat waits at a permission prompt -> shows quietly on parent row, NO alert
        self.look(0, parent, child)
        self.look(15, parent, child)
        self.assertEqual((self.told(), self.app.alerts.listed()), ([], []))
        snap = self.app.sessions()
        p_row = next(r for r in snap['machines'][0]['sessions'] if r['sid'] == SID_A)
        self.assertEqual(p_row['subs']['asking'], 1, 'question only the person can answer still shows quietly on parent row')
        self.assertNotEqual((snap['summary'].get('note') or {}).get('kind'), 'need', 'sub-chat does not take over status line')
        # ordinary chat still alerts as usual
        self.look(0, asks(sid=SID_A, title='Parent chat'), child)
        self.look(15, asks(sid=SID_A, title='Parent chat'), child)
        self.assertEqual(self.kinds(), ['ask'])
        self.assertEqual([a['sid'] for a in self.app.alerts.listed()], [SID_A])

    def test_sub_chat_finish_held_and_job_pushes_suppressed_by_default(self):
        self._link_sub(SID_B, SID_A)
        parent = s(sid=SID_A, status='idle', title='Parent')
        # long turn finishing on sub-chat -> no finished alert
        self.look(0, parent, s(sid=SID_B, status='busy', title='Sub'))
        self.look(400, parent, s(sid=SID_B, status='idle', title='Sub'))
        self.look(15, parent, s(sid=SID_B, status='idle', title='Sub'))
        self.assertEqual(self.told(), [])
        # held message on sub-chat -> no guard push
        self.app._push_guard({'machine': 'desk', 'session_id': SID_B, 'title': 'Sub', 'ctx': 200_000, 'idle': 3600})
        self.assertEqual(self.told(), [])
        # job finishing on sub-chat (e.g. a message sent to it) -> no job push
        self.app._tell({'kind': 'message', 'machine': 'desk', 'sid': SID_B, 'state': 'done', 'title': 'Sub', 'plan': {'req': {'sid': SID_B}}})
        self.assertEqual(self.told(), [])
        # ordinary chat job and guard still push
        self.app._push_guard({'machine': 'desk', 'session_id': SID_A, 'title': 'Parent', 'ctx': 200_000, 'idle': 3600})
        self.assertEqual(self.kinds(), ['held'])

    def test_turning_sub_notify_on_and_off_again(self):
        self._link_sub(SID_B, SID_A)
        # only a person in an app can change sub_notify
        for ua in ('', 'Python-urllib/3.12', 'curl/8'):
            with self.assertRaises(server.HttpError) as e:
                self.app.post('/api/prefs', {'sub_notify': True}, ua)
            self.assertEqual(e.exception.code, 403)
        with self.assertRaises(server.HttpError) as e:
            self.app.post('/api/prefs', {'sub_notify': 'yes'}, self.APP)
        self.assertEqual(e.exception.code, 400)
        # turn on -> sub-chat ask and finish now alert
        self.app.post('/api/prefs', {'sub_notify': True}, self.APP)
        self.assertTrue(self.app.prefs()['sub_notify'])
        parent = s(sid=SID_A, status='idle', title='Parent')
        child = asks(sid=SID_B, title='Sub')
        self.look(0, parent, child)
        self.look(15, parent, child)
        self.assertEqual(self.kinds(), ['ask'])
        self.assertEqual([a['sid'] for a in self.app.alerts.listed()], [SID_B])
        # turn off -> existing open sub-chat alert is cleared right away
        self.app.post('/api/prefs', {'sub_notify': False}, self.APP)
        self.app.alerts.check()
        self.assertEqual((self.kinds(), self.app.alerts.listed()), (['clear'], []))

    def test_unreadable_sub_notify_and_notify_ask_defaults(self):
        (self.state / 'prefs.json').write_text(json.dumps({'sub_notify': 'corrupt', 'notify': {'ask': 'corrupt'}}))
        self.app = self.make()
        p = self.app.prefs()
        self.assertFalse(p['sub_notify'], 'unreadable sub_notify falls back to product default False')
        self.assertTrue(p['notify']['ask'], 'unreadable notify.ask is never taken for ask turned off')

    def test_manually_nested_chat_preserves_normal_alerts(self):
        # Manually nested chat (by == 'you', started via POST /api/new with parent) keeps normal alerts when sub_notify is off
        self._link_sub(SID_B, SID_A, by='you')
        parent = s(sid=SID_A, status='idle', title='Parent chat')
        child = asks(sid=SID_B, title='Manual nested chat')
        self.look(0, parent, child)
        self.look(15, parent, child)
        self.assertEqual(self.kinds(), ['ask'])
        self.assertEqual([a['sid'] for a in self.app.alerts.listed()], [SID_B])
        snap = self.app.sessions()
        self.assertEqual((snap['summary'].get('note') or {}).get('kind'), 'need', 'manually nested chat still shows in status line')


class ChatNotifyTest(Base):
    """Messages between chats never push, Live Activity, or alert unless chat_notify is explicitly confirmed on."""
    APP = 'SwitchboardDesktop/1'
    IPHONE = 'SwitchboardApp/1'

    def test_chat_to_chat_messages_never_push_or_live_activity_by_default(self):
        # Even if notify.jobs and sub_notify are both ON, chat-to-chat / server messages stay silent while chat_notify is off
        self.app.post('/api/prefs', {'notify': {'jobs': True}, 'sub_notify': True}, self.APP)
        self.assertFalse(self.app.prefs()['chat_notify'])
        self.assertFalse(self.app.sessions()['prefs']['chat_notify'])
        self.assertFalse(self.app.alerts.view()['settings']['chat_notify'])
        live_pushes = []
        self.app.live_pusher = lambda *a: live_pushes.append(a) or False
        chat_jobs = [
            # send / run_on dispatch
            {'kind': 'start', 'machine': 'desk', 'sid': SID_B, 'state': 'done', 'title': 'Dispatched', 'plan': {'sent': True, 'req': {'sid': SID_B}}},
            # tell_chat (parent -> sub-chat)
            {'kind': 'message', 'machine': 'desk', 'sid': SID_B, 'state': 'done', 'title': 'Sub',
             'plan': {'req': {'sid': SID_B}, 'said': [{'text': 'hi', 'id': 'm1', 'by': {'app': 'chat'}}]}},
            # tell_parent / automatic upward report (sub-chat -> main chat!)
            {'kind': 'message', 'machine': 'desk', 'sid': SID_A, 'state': 'done', 'title': 'Main chat',
             'plan': {'req': {'sid': SID_A}, 'said': [{'text': 'report', 'id': 'u1', 'by': {'app': 'subchat'}}]}},
            # server-sent message
            {'kind': 'message', 'machine': 'desk', 'sid': SID_A, 'state': 'done', 'title': 'Main chat',
             'plan': {'req': {'sid': SID_A}, 'said': [{'text': 'go on', 'id': 'q1', 'by': {'app': 'server'}}]}},
            # continue sent by a chat
            {'kind': 'continue', 'machine': 'desk', 'sid': SID_A, 'state': 'done', 'title': 'Moved by chat',
             'plan': {'src': 'desk', 'sid': SID_A, 'dst': 'desk', 'by': 'chat'}},
            # handover sent by a chat
            {'kind': 'handover', 'machine': 'desk', 'sid': SID_A, 'state': 'done', 'title': 'Handover by chat',
             'plan': {'req': {'sid': SID_A, 'origin': 'chat'}}},
        ]
        tok = 'a' * 64
        for idx, j in enumerate(chat_jobs):
            jid = f's-chat{idx:08d}'
            with self.app.jobs_lock:
                self.app.jobs[jid] = dict(j)
            self.app._tell(j)
            r = self.app.post('/api/live', {'job': jid, 'token': tok}, self.IPHONE)
            self.assertTrue(r.get('suppressed'), f'Live Activity must be suppressed for {j["kind"]}')
            # Even if a live token were somehow already attached, _live refuses to push
            with self.app.jobs_lock:
                self.app.jobs[jid]['live'] = tok
            self.app._live(jid)
        self.assertEqual(self.told(), [])
        self.assertEqual(live_pushes, [])
        self.assertEqual(self.app.alerts.listed(), [])

        # A message a person typed that failed to arrive still alerts as before
        person_fail = {
            'kind': 'message', 'machine': 'desk', 'sid': SID_A, 'state': 'error', 'title': 'Main chat',
            'error': 'Desk is not reachable.',
            'plan': {'req': {'sid': SID_A}, 'said': [{'text': 'hello', 'id': 'p1', 'by': {'app': 'iPhone'}}]},
        }
        self.app._tell(person_fail)
        told = self.told()
        self.assertEqual(len(told), 1)
        self.assertEqual(told[0][0], 'jobs')
        self.assertEqual(told[0][1], "Message wasn't sent")

    def test_chat_notify_requires_confirm_person_only_and_logs(self):
        # Non-app callers (empty UA, urllib, curl, helper, chat's own token/from) are refused with 403 even with confirm
        for ua, extra in (
            ('', {}),
            ('Python-urllib/3.12', {}),
            ('curl/8.5.0', {}),
            ('Switchboard', {}),
            ('claude-code/1.0', {'from': {'machine': 'desk', 'sid': SID_A}, 'token': 'chat-token-123'}),
        ):
            with self.assertRaises(server.HttpError) as ctx:
                self.app.post('/api/prefs', dict({'chat_notify': True, 'chat_notify_confirm': True}, **extra), ua)
            self.assertEqual(ctx.exception.code, 403, ua)
        self.assertFalse(self.app.prefs()['chat_notify'])

        # App caller without explicit chat_notify_confirm: true is refused with 400
        for bad in (
            {'chat_notify': True},
            {'chat_notify': True, 'chat_notify_confirm': False},
            {'chat_notify': True, 'chat_notify_confirm': 'yes'},
            {'chat_notify': True, 'chat_notify_confirm': 1},
            {'chat_notify': 'yes'},
        ):
            with self.assertRaises(server.HttpError) as ctx:
                self.app.post('/api/prefs', bad, self.APP)
            self.assertEqual(ctx.exception.code, 400, bad)
        self.assertFalse(self.app.prefs()['chat_notify'])

        # Explicit confirm from an app turns it on and logs who turned it on
        logged = []
        orig_log = server.log
        server.log = lambda msg: logged.append(msg)
        try:
            r = self.app.post('/api/prefs', {'chat_notify': True, 'chat_notify_confirm': True}, self.IPHONE)
            self.assertTrue(r['chat_notify'])
        finally:
            server.log = orig_log
        self.assertTrue(any('messages between chats' in m and 'iPhone' in m for m in logged), logged)

        # With chat_notify ON, a subchat -> main chat message now sends a push even while notify.jobs is off
        self.app.post('/api/prefs', {'notify': {'jobs': False}}, self.APP)
        j = {'kind': 'message', 'machine': 'desk', 'sid': SID_A, 'state': 'done', 'title': 'Main chat',
             'plan': {'req': {'sid': SID_A}, 'said': [{'text': 'report', 'id': 'u2', 'by': {'app': 'subchat'}}]}}
        self.app._tell(j)
        self.assertEqual([x[1] for x in self.told()], ['Message sent'])

        # Turning off needs no confirm
        r_off = self.app.post('/api/prefs', {'chat_notify': False}, self.APP)
        self.assertFalse(r_off['chat_notify'])
        self.app._tell(j)
        self.assertEqual(self.told(), [])

    def test_upgrade_from_0_9_35_keeps_chat_notify_off_and_preserves_notify_jobs_false(self):
        # Realistic 0.9.35 prefs.json: notify.jobs explicitly False, no notify_chosen, no chat_notify
        prefs_0935 = {
            'notify': {'ask': True, 'finished': True, 'held': True, 'jobs': False, 'budget': True},
            'migrations': [options.MIGRATION, 'stop-check-2026-12'],
            'options_seen': list(options.SEEN_FIRST),
            'opt_in_answered': True,
        }
        self.assertFalse(options.notify_clean(prefs_0935['notify'])['jobs'])
        self.state = Path(mkdtemp())
        (self.state / 'prefs.json').write_text(json.dumps(prefs_0935))
        app = self.make()
        p = app.prefs()
        self.assertFalse(p['chat_notify'], 'upgrade never turns chat_notify on')
        self.assertFalse(p['notify']['jobs'], 'existing notify.jobs: false stays false after migration')
        self.assertTrue(p['notify']['ask'])
        self.assertTrue(p['notify']['held'])
        self.assertFalse(p['notify']['finished'])
        self.assertFalse(p['notify']['budget'])
        # Turning another notify kind on (populates notify_chosen) still leaves notify.jobs false across restart
        app.post('/api/prefs', {'notify': {'finished': True}}, self.APP)
        app2 = self.make()
        self.assertFalse(app2.prefs()['chat_notify'])
        self.assertFalse(app2.prefs()['sub_notify'])
        self.app = app2
        self.app.feat.subs._link(f'desk/{SID_B}', dict(machine='desk', sid=SID_A, by='chat', at=self.now[0]))
        parent = s(sid=SID_A, status='idle', title='Parent')
        child = asks(sid=SID_B, title='Sub')
        self.look(0, parent, child)
        self.look(15, parent, child)
        self.assertEqual(self.app.alerts.listed(), [])
        self.assertFalse(app2.prefs()['notify']['jobs'])
        self.assertTrue(app2.prefs()['notify']['finished'])


if __name__ == '__main__':
    unittest.main()
