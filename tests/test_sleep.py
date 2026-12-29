"""Putting chats to sleep and waking them (#645): how long one stays up, every reason to leave it alone, that nothing in it
is lost, and that waking asks once and starts once."""
import json, sys, threading, unittest
from pathlib import Path
from unittest import mock
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import features, fleet, server, sleep as sleep_mod  # noqa: E402
from tests import test_reaper  # noqa: E402  (not its test classes by name: they would run here again)
from tests.test_reaper import H, NOW, bg, cold, sid  # noqa: E402

GB = 1024
FEATS = ('busy', 'stop_if_idle', 'wake_check', 'sleep_check')


class WaitTest(unittest.TestCase):
    def test_how_long_a_finished_chat_stays_up(self):
        plenty, low, tight = (40 * GB, 64 * GB), (12 * GB, 64 * GB), (3 * GB, 64 * GB)
        for name, limit, (free, total), kw, want in (
                ('plenty of memory: the setting', 8, plenty, {}, 8),
                ('getting low: a quarter of it', 8, low, {}, 2),
                ('short of memory: as soon as it is cold', 8, tight, {}, 0),
                ('a small computer with little left', 8, (0.7 * GB, 8 * GB), {}, 0),
                ('a small computer, half free', 8, (4 * GB, 8 * GB), {}, 8),
                ('a small computer, nearly all of it free', 8, (7.5 * GB, 8 * GB), {}, 8),
                ('a big chat', 8, plenty, {'mb': 2300}, 2),
                ('an ordinary one', 8, plenty, {'mb': 600}, 8),
                ('it came back the last time', 8, low, {'back': True}, 8),
                ('... and memory is short', 8, tight, {'back': True}, 0),
                ('nobody can say if something is typed in it', 8, low, {'sure': False}, 8),
                ('... and memory is short', 8, tight, {'sure': False}, 8),
                ('a quarter is never under 15 minutes', 0.5, low, {}, 0.25),
                ('Never is never', 0, tight, {}, None),
                ('an older helper does not say', 8, (None, None), {'mb': 9000}, 8),
                ('half an answer is none', 8, (100, None), {}, 8),
                ('nothing free is no answer either', 8, (0, 64 * GB), {}, 8),
                ('nonsense is none', 8, ('1', True), {'mb': 'x'}, 8)):
            with self.subTest(name):
                self.assertEqual(sleep_mod.wait_h(limit, free, total, **kw), want)

    def test_nothing_waits_longer_than_the_setting(self):
        for limit in (0.5, 1, 6, 72):
            for free in (None, 1, 3000, 9000, 60000):
                for back in (False, True):
                    self.assertLessEqual(sleep_mod.wait_h(limit, free, 65536, 700, back), limit)


class OffersTest(unittest.TestCase):
    def pick(self, *a, **kw):
        out, why = sleep_mod.offers(*a, **kw)
        self.assertEqual(sum(o['recommended'] for o in out), 1 if out else 0)
        self.assertTrue(why and len(why) < 130 and '\u2014' not in why, why)
        return next((o['how'] for o in out if o['recommended']), None), [o['how'] for o in out], why

    def test_what_is_recommended(self):
        cost = lambda pick: {'pick': {'cold': pick, 'warm': 'resume'}, 'resume': {'cold': 300000, 'warm': 16500}, 'fresh': {'total': 93000}}
        both = ['whole', 'summary']
        for name, a, kw, want in (
                ('short', ('claude', 30_000, 200_000), {}, 'whole'),
                ('long and cold', ('claude', 165_000, 1_000_000), {'cost': cost('fresh')}, 'summary'),
                ('long, still warm', ('claude', 165_000, 1_000_000), {'warm': True, 'cost': cost('fresh')}, 'whole'),
                ('nearly full, even warm', ('claude', 185_000, 200_000), {'warm': True}, 'summary'),
                ('about as much either way', ('claude', 90_000, 200_000), {'cost': cost('resume')}, 'whole'),
                ('no costs known', ('claude', 120_000, 200_000), {}, 'summary'),
                ('costs that make no sense', ('claude', 120_000, None), {'cost': {'pick': 3, 'resume': [], 'fresh': None}}, 'summary')):
            with self.subTest(name):
                self.assertEqual(self.pick(*a, **kw)[:2], (want, both))
        self.assertIn('165k', self.pick('claude', 165_000, 1_000_000)[2])
        out, _ = sleep_mod.offers('claude', 165_000, 1_000_000, cost=cost('fresh'))
        self.assertEqual([o['tokens'] for o in out], [300000, 93000])

    def test_what_an_agent_cannot_do_is_not_offered(self):
        self.assertEqual(self.pick('codex', 200_000, 250_000)[:2], ('whole', ['whole']))
        self.assertEqual(self.pick('claude', 0)[:2], ('whole', ['whole']))
        self.assertEqual(self.pick(fleet.AGY, 5)[:2], (None, []))


class SleepTest(unittest.TestCase):
    make, calls, auto, look = test_reaper.CleanupTest.make, test_reaper.CleanupTest.calls, test_reaper.AutoStopTest.auto, test_reaper.AutoStopTest.look

    def start(self, prefs=None, mem=(40 * GB, 64 * GB), apps=True, **kw):
        app = self.auto(dict({'auto_stop_h': 8}, **(prefs or {})), features=FEATS, **kw)
        self.m.mem['desk'] = {'free_mb': mem[0], 'total_mb': mem[1], 'orphans': []}
        if apps:  # an app that reports drafts, as the shorter waits need
            app.post('/api/tabs', {'device': 'studio', 'tabs': [], 'drafts': []})
        return app

    def test_partial_terminal_list_is_unknown(self):
        with mock.patch.object(features.nodes_mod, 'direct_open') as fetch:
            for raw in (b'', b'{}', b'{"ok":false,"open":[]}', b'[null]', b'[{"machine":"desk"}]'):
                fetch.return_value.__enter__.return_value.read.return_value = raw
                self.assertIsNone(features.hub_open_known())
            fetch.return_value.__enter__.return_value.read.return_value = b'[]'
            self.assertEqual(features.hub_open_known(), set())

    def test_twenty_idle_chats_sleep_in_batches_without_repeated_stops(self):
        app = self.start()
        rows = [cold(i, 24) for i in range(1, 21)]
        self.m.sessions['desk'] = rows
        for _ in range(12):
            self.look(app)
        self.assertCountEqual([r['sid'] for r in self.calls('stop')], [sid(i) for i in range(1, 21)])
        self.assertTrue(all(row['status'] == 'stopped' for row in rows))

    def test_unreadable_stars_prevent_automatic_sleep(self):
        app = self.start()
        self.m.sessions['desk'] = [cold(1, 99)]
        app.feat.stars.path.write_bytes(b'bad')
        self.assertEqual(self.look(app), [])

    def test_failed_draft_read_is_not_cached(self):
        app = self.start()
        r = app.feat.reaper
        r._drafts = None
        with mock.patch.object(features.durable, '_read', return_value=False):
            r.drafts()
        self.assertIsNone(r._drafts)
        self.assertIn('studio', r._reports())

    def test_memory_decides_how_soon(self):
        rows = lambda: [cold(1, 1.3), cold(2, 4), cold(3, 9.5), cold(4, 1.1)]  # cold for 18 min, 3 h, 8.5 h, 6 min
        for mem, want, waits in (((40 * GB, 64 * GB), [3], {8 * H}), ((12 * GB, 64 * GB), [2, 3], {2 * H}),
                                 ((3 * GB, 64 * GB), [1, 2, 3, 4], {0.25 * H})):
            with self.subTest(mem=mem):
                app = self.start(mem=mem)
                self.m.sessions['desk'] = rows()
                for _ in range(3):
                    got = self.look(app)
                self.assertEqual(sorted(got), [sid(n) for n in want])
                self.assertEqual({c['idle_s'] for c in self.calls('stop')}, waits, 'its computer checks the same wait')

    def test_short_of_memory_still_leaves_what_must_be_left(self):
        app = self.start(mem=(500, 64 * GB))
        self.m.sessions['desk'] = [cold(1, 0.1, cache_expires_at=NOW - 60), cold(2, 9, cache_expires_at=NOW + 5 * H), cold(3, 9, status='busy', turn_open=True),
                                   cold(4, 9, child_ts=NOW - 60)]
        self.assertEqual(self.look(app), [], 'used a moment ago / still warm / working / its sub-agent is')
        app = self.start({'auto_stop_h': 0}, mem=(500, 64 * GB))
        self.m.sessions['desk'] = [cold(1, 99)]
        self.assertEqual(self.look(app), [], 'Never means never')

    def test_one_that_was_woken_soon_after_gets_the_whole_wait(self):
        app = self.start(mem=(12 * GB, 64 * GB))
        app.feat.reaper._log({'at': NOW - 10 * H, 'machine': 'desk', 'sid': sid(1), 'reason': 'idle', 'by': 'auto'})
        app.feat.reaper._log({'at': NOW - 40 * H, 'machine': 'desk', 'sid': sid(2), 'reason': 'idle', 'by': 'auto'})
        self.m.sessions['desk'] = [cold(1, 4), cold(2, 4)]
        self.assertEqual(self.look(app), [sid(2)])

    def test_every_reason_to_leave_a_chat_alone(self):
        ok, m = features.Reaper.auto_refusal, {'online': True, 'features': list(FEATS)}
        idle = {'reason': 'idle'}
        self.assertIsNone(ok(m, cold(1, 9), NOW, 0, idle))
        for name, mm, kw in (
                ('its computer is off', {'online': False}, {}),
                ('its computer cannot check a stop', {'features': ['busy']}, {}),
                ('replying', {}, {'status': 'busy'}), ('asking permission', {}, {'status': 'waiting'}),
                ('it asked something', {}, {'needs': 'Which one?'}), ('it asked a day ago', {}, {'state': 'blocked'}),
                ('a turn is open', {}, {'turn_open': True}), ('its state is not known', {}, {'status': None}),
                ('open in a terminal', {}, {'kind': 'interactive'}),
                ('warm', {}, {'cache_expires_at': NOW + 60}), ('nobody knows if it is warm', {}, {'cache_expires_at': None}),
                ('a scheduled task lives in it', {}, {'sched': True}),
                ('a message is held', {}, {'held': True}), ('something is typed', {}, {'draft': True}),
                ('a chat under it works', {}, {'subs': {'total': 2, 'working': 1, 'asking': 0}}),
                ('a chat under it asks', {}, {'subs': {'total': 2, 'working': 0, 'asking': 1}})):
            with self.subTest(name):
                self.assertTrue(ok(dict(m, **mm), dict(cold(1, 9), **kw), NOW, 0, idle))
        self.assertIsNone(ok(m, cold(1, 9, subs={'total': 3, 'working': 0, 'asking': 0}), NOW, 0, idle))

    def test_codex(self):
        ok, m = features.Reaper.auto_refusal, {'online': True, 'features': list(FEATS)}
        s = cold(1, 9, agent='codex')
        self.assertIsNone(ok(m, s, NOW, 0, {'reason': 'idle'}))
        self.assertTrue(ok(m, s, NOW, 0, {'reason': 'stalled'}))
        self.assertTrue(ok(m, dict(s, status='waiting'), NOW, 0, {'reason': 'idle'}))
        self.assertTrue(ok(m, s, NOW, 0, {'reason': 'idle', 'asked': True}))
        self.assertIn('only stopped when you ask', ok(dict(m, features=list(FEATS[:3])), s, NOW, 0, {'reason': 'idle'}))

    def test_starred_kept_and_open_ones_stay(self):
        app = self.start(mem=(500, 64 * GB), opened=[('desk', sid(3)[:8])])
        self.m.sessions['desk'] = [cold(1, 99), cold(2, 99), cold(3, 99)]
        app.fleet.poll()
        app.post('/api/action', {'machine': 'desk', 'verb': 'star', 'sid': sid(1)})
        app.post('/api/action', {'machine': 'desk', 'verb': 'keep', 'sid': sid(2)})
        self.assertEqual(self.look(app), [])

    def test_a_draft_keeps_a_chat_up_until_its_device_was_not_seen_for_a_week(self):
        app = self.start()
        self.m.sessions['desk'] = [cold(1, 99), cold(2, 99)]
        app.fleet.poll()
        app.post('/api/tabs', {'device': 'studio', 'tabs': [], 'drafts': [f'desk:{sid(1)}', 'odd']})
        self.assertEqual(self.look(app), [sid(2)])
        app.post('/api/tabs', {'device': 'studio', 'tabs': [f'desk/{sid(2)}']})  # an older app on the same device says nothing of them
        self.assertEqual(self.look(app), [sid(2)])
        app.feat.reaper._drafts = None  # a restart
        self.assertEqual(self.look(app), [sid(2)])
        self.assertEqual(self.look(app, 5 * 86400), [sid(2)], 'closed over a long weekend')
        app.post('/api/tabs', {'device': 'studio', 'tabs': []})
        self.assertEqual(self.look(app, 6 * 86400), [sid(2)], 'its device was seen since')
        self.assertEqual(self.look(app, 86400), [sid(2), sid(1)], 'a device that is gone for good holds nothing up')

    def test_a_chat_whose_drafts_nobody_can_report_waits_as_long_as_ever(self):
        old, new = {'tabs': [f'desk/{sid(1)}']}, {'tabs': [f'desk/{sid(1)}'], 'drafts': []}
        for free, quiet in ((12, 4.2), (3, 2.3)):  # cold for 3.2 h with memory getting low; for 1.3 h with it short
            for name, reports, want in (
                    ('no app says', [], []), ('an older app has it open', [('studio', old)], []),
                    ('... beside a new one', [('studio', new), ('laptop', old)], []),
                    ('the app that has it open says', [('studio', new)], [sid(1)]),
                    ('an older app has another one open', [('studio', new), ('laptop', {'tabs': [f'desk/{sid(2)}']})], [sid(1)]),
                    ('its app was replaced by an older one', [('studio', new), ('studio', old)], [])):
                with self.subTest(name, free=free):
                    app = self.start(mem=(free * GB, 64 * GB), apps=False)
                    self.m.sessions['desk'] = [cold(1, quiet)]
                    app.fleet.poll()
                    for device, body in reports:
                        app.post('/api/tabs', dict(body, device=device))
                    self.assertEqual(self.look(app), want)
        app = self.start(mem=(3 * GB, 64 * GB), apps=False)
        self.m.sessions['desk'] = [cold(1, 9.5)]
        self.assertEqual(self.look(app), [sid(1)], 'the whole wait is still a wait')

    def test_a_codex_chats_own_computer_sees_what_is_typed(self):
        app = self.start(mem=(3 * GB, 64 * GB), apps=False)
        self.m.sessions['desk'] = [cold(1, 2.3, agent='codex')]
        self.assertEqual(self.look(app), [sid(1)])

    def test_an_open_call_never_sleeps(self):
        for mem in ((40 * GB, 64 * GB), (12 * GB, 64 * GB), (500, 64 * GB)):
            app = self.start({'ai_stop_check': True}, mem=mem)
            self.m.features = FEATS + ('stop_notes',)
            asks = {'kind': 'questions', 'summary': 'Which?', 'source': 'question_tool'}
            self.m.sessions['desk'] = [cold(1, 99, status='waiting', needs='Run it?'), cold(2, 99, state='blocked', turn_open=True),
                                       cold(3, 99, state='blocked', ask=asks), cold(4, 99, state='blocked', asks=[{'id': 'q-1'}]),
                                       cold(5, 99, status='waiting', state='blocked', turn_open=False), cold(6, 99, status='waiting', agent='codex')]
            for _ in range(4):
                self.assertEqual(self.look(app), [], mem)

    def test_an_older_helper_keeps_the_waits_from_before(self):
        for mem in ((40 * GB, 64 * GB), (3 * GB, 64 * GB)):
            app = self.start({'ai_stop_check': True}, mem=mem)
            self.m.features = tuple(f for f in FEATS if f != 'sleep_check') + ('stop_notes',)
            # idle with a question or a permission: such a helper wouldn't look which, and would stop it either way
            self.m.sessions['desk'] = [cold(1, 4), cold(2, 9.5), cold(3, 99, state='blocked', needs='Allow Bash?'), cold(4, 99, agent='codex')]
            for _ in range(3):
                got = self.look(app)
            self.assertEqual(got, [sid(2)], mem)
            self.assertEqual([(c['sid'], c['idle_s'], 'asked_ok' in c) for c in self.calls('stop')], [(sid(2), 8 * H, False)])

    def test_a_question_in_a_finished_reply_sleeps_by_the_usual_waits(self):
        for free, want in ((40, [sid(3)]), (12, [sid(2), sid(3)]), (3, [sid(1), sid(2), sid(3)])):
            app = self.start(mem=(free * GB, 64 * GB))
            self.m.features = FEATS + ('stop_notes',)
            self.m.sessions['desk'] = [cold(1, 1.3, state='blocked', needs='Which?'), cold(2, 4, needs='Which?'), cold(3, 9.5, state='blocked')]
            for _ in range(2):
                got = self.look(app)
            self.assertEqual(sorted(got), want)
            self.assertTrue(all(c['asked_ok'] for c in self.calls('stop')))
            row = {r['sid']: r for r in app.sessions()['machines'][0]['sessions']}[want[0]]
            self.assertEqual((row['status'], row['activity'], row['stop_note']['kind']), ('stopped', 'needs', 'asked'), 'still in Needs you')

    def test_each_chat_is_looked_at_again_right_before_its_stop(self):
        def draft(app):
            app.post('/api/tabs', {'device': 'studio', 'tabs': [], 'drafts': [f'desk/{sid(2)}']})

        def act(verb):
            return lambda app: app.post('/api/action', {'machine': 'desk', 'verb': verb, 'sid': sid(2)})

        def job(app):
            app.jobs['s-1'] = {'kind': 'message', 'machine': 'desk', 'sid': sid(2), 'state': 'running', 'plan': {'req': {'sid': sid(2)}}}

        def terminal(app):
            app.feat.reaper.opened = lambda: test_reaper.hub([('desk', sid(2)[:8])])

        def said(app):
            self.m.sessions['desk'][1].update(last_ts=self.now[0], mtime=self.now[0])
        for name, change in (('typed in', draft), ('starred', act('star')), ('kept', act('keep')), ('a message on its way', job),
                             ('opened in a terminal', terminal), ('written to', said), ('held', lambda app: setattr(app.guard, 'held', lambda m, s: s == sid(2))),
                             ('nothing', None)):
            with self.subTest(name):
                app = self.start()
                self.m.sessions['desk'] = [cold(1, 99, mb=900), cold(2, 99, mb=100)]
                call = app._call

                def during(machine, req, *a, **kw):
                    r = call(machine, req, *a, **kw)
                    if req['verb'] == 'stop' and req['sid'] == sid(1) and change:
                        change(app)
                    return r
                app._call = during
                self.assertEqual(self.look(app), [sid(1)] if change else [sid(1), sid(2)])

    def test_a_repaired_report_keeps_what_the_other_devices_said(self):
        def damaged(app, restart):
            for n in ('tabs.json', 'tabs.json.bak'):
                (self.state / n).write_text('{"laptop": {"dra')
            if restart:
                app.feat.reaper._drafts = None
            self.look(app)
            app.post('/api/tabs', {'device': 'studio', 'tabs': [], 'drafts': []})
        app = self.start(apps=False)
        self.m.sessions['desk'] = [cold(1, 99)]
        app.fleet.poll()
        app.post('/api/tabs', {'device': 'laptop', 'tabs': [], 'drafts': [f'desk/{sid(1)}']})
        app.feat.reaper.drafts()
        damaged(app, False)
        self.assertEqual(self.look(app), [], 'the server still knows them')
        app = self.start(mem=(3 * GB, 64 * GB), apps=False)
        damaged(app, True)
        self.assertEqual(set(json.loads((self.state / 'tabs.json').read_text())), {'-lost', 'studio'}, 'and it is written down')
        self.m.sessions['desk'] = [cold(1, 2.3), cold(2, 9.5)]
        self.assertEqual(self.look(app), [sid(2)], 'what they said is lost: nothing sleeps sooner')
        self.m.sessions['desk'] = [cold(1, 2.3)]
        self.now[0] += 7 * 86400
        app.post('/api/tabs', {'device': 'studio', 'tabs': [], 'drafts': []})
        self.m.sessions['desk'] = [cold(1, 2.3, last_ts=self.now[0] - 2.3 * H, mtime=self.now[0] - 2.3 * H, cache_expires_at=self.now[0] - 1.3 * H)]
        self.assertIn(sid(1), self.look(app), 'a week later it no longer matters')

    def test_a_draft_that_was_sent_or_cleared_holds_nothing(self):
        app = self.start()
        self.m.sessions['desk'] = [cold(1, 99)]
        for d in ([f'desk/{sid(1)}'], []):
            app.post('/api/tabs', {'device': 'studio', 'tabs': [], 'drafts': d})
        self.assertEqual(self.look(app), [sid(1)])
        for bad in ('x', {}, ['a'] * 201):
            with self.assertRaises(server.HttpError):
                app.post('/api/tabs', {'device': 'studio', 'tabs': [], 'drafts': bad})

    def test_with_the_reports_unreadable_nothing_sleeps(self):
        app = self.start()
        for n in ('tabs.json', 'tabs.json.bak'):
            (self.state / n).write_text('{"studio": {"dra')
        app.feat.reaper._drafts = None  # a restart
        self.m.sessions['desk'] = [cold(1, 99)]
        self.assertEqual(self.look(app), [])

    def test_without_a_hub_chats_still_sleep_and_with_one_down_none_do(self):
        for has_hub, want in ((False, [sid(1)]), (True, [])):
            app = self.start()
            app.feat.reaper.opened, app.feat.reaper.has_hub = (lambda: None), (lambda h=has_hub: h)
            self.m.sessions['desk'] = [cold(1, 99)]
            self.assertEqual(self.look(app), want)

    def test_nobody_is_told_and_new_apps_show_no_card(self):
        app = self.start({'auto_stop_h': 0})
        self.m.sessions['desk'] = [bg(1, 'idle', 99, mb=365)]
        self.look(app)
        self.assertEqual(self.pushes, [])
        card = app.get('/api/cleanup')
        self.assertEqual((card['show'], card['count']), (False, 1), 'an older app still gets what it reads')
        self.assertIs(app.sessions()['cleanup']['show'], False)
        self.assertNotIn('cleanup', app.post('/api/prefs', {'notify': {'cleanup': False}})['notify'])


class NewServerTest(unittest.TestCase):
    """#598: a server that lost its data must not end the chats of computers it finds."""
    make, calls, look = test_reaper.CleanupTest.make, test_reaper.CleanupTest.calls, test_reaper.AutoStopTest.look

    def test_nothing_sleeps_until_it_is_set_up(self):
        for said in ({'options_seen': True}, {'auto_stop_h': 0.5}):
            app = self.make()
            self.m.features = FEATS
            self.m.sessions['desk'] = [cold(1, 99)]
            self.assertEqual(self.look(app), [])
            app.post('/api/prefs', {'last': {}})
            self.assertEqual(self.look(app), [], 'another setting says nothing of it')
            app.post('/api/prefs', said)
            self.assertEqual(self.look(app), [sid(1)])


class Quiet(test_reaper.Machine):
    """A computer that says nothing runs in a sleeping chat, as a real one does."""
    def __call__(self, target, req, timeout):
        r = super().__call__(target, req, timeout)
        return dict(r, live=False, subagents=[], commands=[], pending=[], summary='') if req['verb'] == 'busy' else r


class WakeTest(unittest.TestCase):
    make, calls = test_reaper.CleanupTest.make, test_reaper.CleanupTest.calls

    def asleep(self, **kw):
        with mock.patch.object(test_reaper, 'Machine', Quiet):
            app = self.make()
        self.m.features = ('answer', 'relaunch', 'busy')
        self.go = threading.Event()  # what drives a job waits: this is about what is started, not about the start
        self.addCleanup(self.go.set)
        app._drive = lambda jid: self.go.wait(10)
        self.m.sessions['desk'] = [cold(1, 30, status='stopped', limit=1_000_000, **dict({'ctx': 165_000}, **kw))]
        app.fleet.poll()
        return app

    def ask(self, app, **kw):
        return app.post('/api/wake', dict({'machine': 'desk', 'sid': sid(1)}, **kw))

    def test_what_is_offered(self):
        app = self.asleep()
        r = self.ask(app)
        self.assertEqual((r['asleep'], r['recommend'], [o['label'] for o in r['offers']], r['question']),
                         (True, 'summary', ['Resume', 'Start fresh'], 'This chat is asleep. How would you like to continue?'))
        self.assertTrue(r['message_wakes'])
        self.assertEqual(app.jobs, {}, 'asking starts nothing')

    def test_two_clicks_start_it_once_whichever_way(self):
        app = self.asleep()
        got, ts = [], []
        for how in ('whole', 'summary', 'whole', 'whole'):
            ts.append(threading.Thread(target=lambda h=how: got.append(self.ask(app, how=h))))
            ts[-1].start()
        for t in ts:
            t.join(10)
        self.assertEqual((len(got), len({r['job'] for r in got}), len(app.jobs)), (4, 1, 1))
        now = self.ask(app)
        self.assertEqual((now['asleep'], now['offers'], now['job']), (False, [], got[0]['job']))

    def test_whole_after_summary_starts_the_requested_chat(self):
        app = self.asleep()
        jid = self.ask(app, how='summary')['job']
        app.jobs[jid].update(state='done', finished=self.now[0])
        self.now[0] += 90
        self.assertTrue(self.ask(app)['asleep'])
        other = self.ask(app, how='whole')['job']
        self.assertNotEqual(other, jid)
        self.assertEqual(app.jobs[other]['kind'], 'resume')

    def test_lost_summary_receipt_after_a_minute(self):
        app = self.asleep()
        jid = self.ask(app, how='summary')['job']
        app.jobs[jid].update(state='done', finished=self.now[0])
        self.now[0] += 90
        self.assertEqual(self.ask(app, how='summary')['job'], jid)

    def test_a_click_just_after_it_started_is_the_same_start(self):
        app = self.asleep()
        jid = self.ask(app, how='whole')['job']
        app.jobs[jid].update(state='done', finished=self.now[0])
        self.assertEqual(self.ask(app, how='whole')['job'], jid)
        self.now[0] += sleep_mod.JUST + 1
        self.assertNotEqual(self.ask(app, how='whole')['job'], jid, 'it went to sleep again since')

    def test_one_put_to_sleep_again_right_after_is_a_new_start(self):  # (#727)
        app = self.asleep()
        jid = self.ask(app, how='whole')['job']
        app.jobs[jid].update(state='done', finished=self.now[0])
        self.now[0] += 5
        app.fleet.mark_stopped('desk', sid(1))
        for _ in range(2):  # its computer's own list says so too by now
            self.now[0] += 5
            app.fleet.poll()
            app.fleet.snapshot()
        self.assertTrue(self.ask(app)['asleep'])
        again = self.ask(app, how='whole')['job']
        self.assertNotEqual(again, jid)
        self.assertEqual(self.ask(app, how='whole')['job'], again, 'and two clicks are still one start')

    def test_a_copy_or_a_failed_start_leaves_it_asleep(self):  # (#733)
        for req, state in (({'fork': True}, 'done'), ({}, 'error')):
            app = self.asleep()
            jid = self.ask(app, how='whole')['job']
            app.jobs[jid].update(state='done', finished=self.now[0])
            self.now[0] += 5
            app.fleet.mark_stopped('desk', sid(1))
            other = 'ef' * 6
            app.jobs[other] = {'kind': 'resume', 'machine': 'desk', 'state': 'running', 'started': self.now[0],
                               'plan': {'req': dict(req, sid=sid(1), verb='resume')}}
            app._finish(other, {'state': state})
            self.now[0] += 5
            self.assertNotIn(self.ask(app, how='whole')['job'], (jid, other))

    def test_one_that_failed_can_be_tried_again(self):
        app = self.asleep()
        jid = self.ask(app, how='whole')['job']
        app.jobs[jid].update(state='error', finished=self.now[0])
        self.assertTrue(self.ask(app)['asleep'])
        self.assertNotEqual(self.ask(app, how='whole')['job'], jid)

    def test_one_that_is_up(self):
        app = self.asleep()
        self.m.sessions['desk'][0]['status'] = 'idle'
        app.fleet.poll()
        self.assertEqual(self.ask(app, how='whole'), {'ok': True, 'asleep': False})
        self.assertEqual(app.jobs, {})

    def test_what_cannot_be_started_from_here_says_why(self):
        app = self.asleep(agent=fleet.AGY)
        r = self.ask(app)
        self.assertEqual((r['asleep'], r['offers'], r['recommend'], r['message_wakes']), (True, [], None, True))
        with self.assertRaises(server.HttpError) as cm:
            self.ask(app, how='whole')
        self.assertEqual(cm.exception.code, 409)
        app = self.asleep(agent='codex')
        self.assertEqual([o['how'] for o in self.ask(app)['offers']], ['whole'])
        with self.assertRaises(server.HttpError) as cm:
            self.ask(app, how='summary')
        self.assertEqual(cm.exception.code, 409)
        app.fleet.state['desk']['online'] = False
        r = self.ask(app)
        self.assertEqual((r['offers'], r['message_wakes']), ([], False))
        self.assertIn('offline', r['why'])

    def test_while_nobody_can_tell_what_runs_a_message_is_held(self):
        for agent in ('claude', 'codex', fleet.AGY):
            app = self.asleep(agent=agent)
            app.fleet.state['desk']['agents_ok'] = False
            r = self.ask(app)
            self.assertEqual((r['asleep'], r['offers'], r['message_wakes']), (True, [], False), agent)
            self.assertNotIn('asleep', r['question'].lower(), agent)
            self.assertIn("couldn't check whether this chat is running", r['why'])
            with self.assertRaises(server.HttpError) as cm:
                self.ask(app, how='whole')
            self.assertEqual((cm.exception.code, app.jobs), (409, {}))
            app.fleet.state['desk']['agents_ok'] = True
            self.assertTrue(self.ask(app)['message_wakes'], agent)

    def test_bad_requests(self):
        app = self.asleep()
        for body, code in (({'machine': 'desk'}, 400), ({'machine': 'desk', 'sid': '../x'}, 400), ({'machine': 'desk', 'sid': sid(9)}, 404),
                           ({'machine': 'desk', 'sid': sid(1), 'how': 'now'}, 400), ({'machine': 'nope', 'sid': sid(1)}, 400)):
            with self.assertRaises(server.HttpError, msg=body) as cm:
                app.post('/api/wake', body)
            self.assertEqual(cm.exception.code, code, body)

    def test_idle_message_without_wake_waits_for_the_person(self):
        app = self.asleep(agent='codex')
        msg = dict(machine='desk', sid=sid(1), text='Later', id='message-q', when='idle', wake=False)
        with self.assertRaises(server.HttpError):
            app.message(msg, None, '127.0.0.1')
        machine = app.fleet.state['desk']
        machine['features'] = [*machine['features'], 'wait_awake']
        jid = app.message(msg, None, '127.0.0.1')['job']
        self.assertTrue(app.jobs[jid]['plan']['wait_awake'])
        self.assertEqual(app.message(msg, None, '127.0.0.1')['job'], jid)
        self.assertTrue(self.ask(app)['asleep'])
        machine = app.fleet.state['desk']
        row = machine['sessions'][0]
        for status in ('waiting', 'busy', 'stopped', None):
            row['status'] = status
            self.assertTrue(app._message_hold('desk', sid(1)))
        row.update(status='idle', asks=[{}])
        self.assertTrue(app._message_hold('desk', sid(1)))
        row.update(asks=[])
        self.assertIsNone(app._message_hold('desk', sid(1)))
        machine['online'] = False
        self.assertTrue(app._message_hold('desk', sid(1)))

    def test_waiting_message_needs_a_complete_list_and_a_current_helper(self):
        app = self.asleep(agent='codex')
        machine = app.fleet.state['desk']
        machine['features'] = [*machine['features'], 'wait_awake']
        row = machine['sessions'][0]
        hold = lambda: app._message_hold('desk', sid(1))
        self.assertIn('start this chat', hold())
        row.update(status='idle')
        for flag, bad in [('agents_ok', False), ('online', False)]:
            machine[flag] = bad
            self.assertTrue(hold())
            with self.assertRaises(server.HttpError) as exc:
                app._session('desk', sid(9))
            self.assertEqual(exc.exception.code, 409)
            machine[flag] = not bad
        row['state'] = 'running'
        self.assertTrue(hold())
        row['state'] = 'done'
        self.assertIsNone(hold())
        machine['features'].remove('wait_awake')
        self.assertIn('helper update', hold())

    def test_old_acp_helper_holds_a_waiting_message_until_updated(self):
        app = self.asleep(agent=fleet.AGY)
        machine = app.fleet.state['desk']
        machine['features'] = [*machine['features'], 'wait_awake']
        machine['sessions'][0]['status'] = 'idle'
        msg = dict(machine='desk', sid=sid(1), text='Later', id='message-q', when='idle', wake=False)
        jid = app.message(msg, None, '127.0.0.1')['job']
        with mock.patch.object(app, '_wait_on', side_effect=StopIteration), self.assertRaises(StopIteration):
            app._wait_idle(jid, 'desk', sid(1))
        self.assertEqual(app.jobs[jid]['state'], 'queued')
        self.assertIn('helper update', app.jobs[jid]['note'])
        with mock.patch.object(server, 'RELAUNCH_WAIT', -1), self.assertRaisesRegex(server.HttpError, 'Nothing was sent'):
            app._wait_idle(jid, 'desk', sid(1))
        req = dict(app.jobs[jid]['plan']['req'], wait_awake=True)
        with self.assertRaises(server.HttpError):
            app._reach(jid, 'desk', req)
        self.assertFalse(app.jobs[jid].get('out'))
        self.assertEqual(self.calls('say'), [])
        machine['features'].append('acp_wait_awake')
        self.assertIsNone(app._message_hold('desk', sid(1)))
        app._reach(jid, 'desk', req)
        self.assertEqual(self.calls('say'), [req])

    def test_a_message_wakes_it_without_a_question(self):
        for agent, verb in ((None, 'resume'), ('codex', 'resume'), (fleet.AGY, 'say')):
            with self.subTest(agent=agent):
                app = self.asleep(**({'agent': agent} if agent else {}))
                r = app.message({'machine': 'desk', 'sid': sid(1), 'text': 'Go on', 'id': 'message-1'}, None, '127.0.0.1')
                self.assertNotIn('need', r)
                req = app.jobs[r['job']]['plan']['req']
                self.assertEqual((req['verb'], req.get('prompt') or req.get('text')), (verb, 'Go on'))
                self.assertEqual(self.ask(app, how='whole')['job'] if agent != fleet.AGY else self.ask(app)['job'], r['job'], 'a click then is no second start')
                self.assertEqual(app.message({'machine': 'desk', 'sid': sid(1), 'text': 'Go on', 'id': 'message-1'}, None, '127.0.0.1')['job'], r['job'])

    def test_a_running_codex_chat_takes_it_when_its_turn_is_over(self):
        app = self.asleep(agent='codex')
        self.m.sessions['desk'][0]['status'] = 'idle'
        app.fleet.poll()
        plan = app.jobs[app.message({'machine': 'desk', 'sid': sid(1), 'text': 'Go on'}, None, '127.0.0.1')['job']]['plan']
        self.assertEqual((plan['wait_idle'], plan['req']['verb'], plan['req']['prompt']), (True, 'resume', 'Go on'))

    def test_a_message_waits_for_a_start_that_was_clicked(self):
        app = self.asleep()
        first = self.ask(app, how='whole')['job']
        msg = app.message({'machine': 'desk', 'sid': sid(1), 'text': 'Go on', 'id': 'message-2'}, None, '127.0.0.1')['job']
        self.assertNotEqual(first, msg)
        waiting = app.feat.wakes.starting('desk', sid(1), msg)
        self.assertTrue(waiting['live'])
        self.assertEqual(waiting['starting_job'], first)
        self.assertIsNone(app.feat.wakes.starting('desk', sid(1), first), 'the start itself waits for nothing')
        app.jobs[first]['state'] = 'done'
        self.assertIsNone(app.feat.wakes.starting('desk', sid(1), msg))


if __name__ == '__main__':
    unittest.main()
