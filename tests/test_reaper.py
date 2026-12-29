"""Cleanup (was the reaper): which background chats it suggests stopping, what it never suggests, that
nobody is told about them (#645), and that only a person's click stops anything."""
import json, os, subprocess, sys, threading, unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import mkdtemp
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import features, fleet, server  # noqa: E402
from tests.helpers import hub_says, settled, until  # noqa: E402
from tests.test_server import MACH  # noqa: E402

NOW = 2_000_000_000.0
H = 3600


def sid(n):
    return f'{n:08x}-1111-2222-3333-444444444444'


def bg(n, status='idle', quiet_h=0.0, kind='background', bg_id=True, **kw):
    t = NOW - quiet_h * H
    d = {'sid': sid(n), 'title': f'chat {n}', 'kind': kind, 'status': status, 'bg_id': sid(n)[:8] if bg_id else None,
         'mtime': t, 'active': t, 'ctx': 1000, 'folder': 'p', 'cwd': '/p'}
    d.update(kw)
    return d


class Machine:
    def __init__(self):
        self.sessions, self.replaced, self.mem, self.calls, self.fail_stop = {}, {}, {}, [], False
        self.features, self.in_use = (), set()  # what the helper says it can do; chats it finds something running in
        self.notes, self.retry, self.sched, self.kills = {}, {}, {}, {501}  # 0.9.6: what a newer helper answers
        self.stop_lies = False  # the stop goes through, but its answer says it did not (or never arrives)

    def __call__(self, target, req, timeout):
        name = 'desk' if target == 'me@x' else 'tower'
        self.calls.append((name, req))
        v = req['verb']
        if v == 'list':
            return {'ok': True, 'sessions': self.sessions.get(name, []), 'replaced': self.replaced.get(name, []),
                    'mem': self.mem.get(name), 'limits': None, 'features': list(self.features)}
        if v == 'stop':
            if self.fail_stop:
                return {'ok': False, 'error': 'claude stop failed'}
            if req.get('if_idle') and req['sid'] in self.in_use:
                return dict({'ok': False, 'error': '1 background command is still running.'},
                            **({'retry_s': self.retry[req['sid']]} if req['sid'] in self.retry else {}))
            for s in self.sessions.get(name, []) + self.replaced.get(name, []):
                if s['sid'] == req['sid']:
                    s['status'] = 'stopped'
            if self.stop_lies:
                return {'ok': False, 'error': 'Claude Code could not confirm it stopped. Try again in a moment.'}
            return dict({'ok': True}, **({'note': self.notes[req['sid']]} if req['sid'] in self.notes else {}))
        if v == 'reap_orphans':
            return {'ok': True, 'killed': [{'pid': p, 'mb': 410, 'age_h': 30.0} for p in req.get('pids') or [] if p in self.kills],
                    'failed': []}
        if v == 'sched_check':
            return dict({'ok': True, 'action': 'none', 'text': ''}, **self.sched.get(req['sid'], {}))
        return {'ok': True}


def hub(opened=(), up=3600):
    """The answer of a hub that has run for an hour."""
    return features.Open(opened, up)


class CleanupTest(unittest.TestCase):
    def make(self, cfg=None, opened=()):
        self.m, self.pushes = Machine(), []
        self.state, self.cfg = Path(mkdtemp()), Path(mkdtemp())
        if cfg is not None:
            (self.cfg / 'reaper.json').write_text(cfg if isinstance(cfg, str) else json.dumps(cfg))
        self.now = [NOW]
        app = server.App(fleet.Fleet(MACH, self.m, clock=lambda: self.now[0]), state_dir=self.state, web_dir=self.state,
                         clock=lambda: self.now[0], cfg_dir=self.cfg, pusher=lambda *a: self.pushes.append(a[:3]))
        app._refresh_soon = lambda *a, **k: None
        hub_says(app.feat.reaper, opened)
        self.app = app
        return app

    def calls(self, verb):
        return [r for n, r in self.m.calls if r['verb'] == verb]

    def test_the_rules(self):
        app = self.make()
        self.m.sessions['desk'] = [
            bg(1, 'idle', 80, mb=365), bg(2, 'waiting', 75), bg(3, 'idle', 70),          # idle: three days at least (2 asked you)
            bg(4, 'busy', 13), bg(5, 'busy', 11),                                         # stalled: 12 h busy, nothing written
            bg(6, 'idle', 999, kind='interactive'), bg(7, 'stopped', 99),                 # a terminal chat / already stopped
            bg(8, 'idle', 99, bg_id=False), bg(9, None, 99),                              # no bg id / status unknown
            bg(12, 'busy', 0, archived=NOW - 2 * H, last_ts=NOW - 2.5 * H, mb=432, turn_open=False),  # archived in the Claude app
            bg(13, 'idle', 200, child_ts=NOW - 60),                                       # its subagent is working
            bg(14, 'idle', 0, last_ts=NOW - 100 * H),                                     # bookkeeping lines are not use
            bg(15, 'busy', 0, archived=NOW - 2 * H, last_ts=NOW - 10),                   # used again after it was archived
        ]
        self.m.replaced['desk'] = [bg(10, 'idle', 1.5), bg(11, 'idle', 0.5)]  # replaced: idle an hour
        app.fleet.poll()
        got = {d['sid']: d['reason'] for d in app.feat.reaper.decisions()}
        self.assertEqual(got, {sid(1): 'idle', sid(4): 'stalled', sid(10): 'replaced', sid(12): 'archived', sid(14): 'idle'})
        ds = app.feat.reaper.decisions()
        self.assertEqual([d['sid'] for d in ds[:2]], [sid(12), sid(1)], 'the most memory first')
        d = next(d for d in ds if d['sid'] == sid(1))
        self.assertEqual((d['machine'], d['label'], d['bg_id'], d['idle_h'], d['mb'], d['why']),
                         ('desk', 'Desk', sid(1)[:8], 80, 365, 'Idle 3 days'))
        self.assertEqual(next(d for d in ds if d['sid'] == sid(14))['why'], 'Idle 4 days')

    def test_why_texts(self):
        os.environ['SWITCHBOARD_TZ'] = 'America/Los_Angeles'
        archived = 1790713899.0  # 2026-09-29 20:11:39 UTC
        self.assertEqual(features.why_text('archived', {'archived': archived}, archived + 86400 * 13),
                         'Archived in the Claude app Sep 29')
        self.assertEqual(features.span(19 * 86400 + 5), '19 days')
        self.assertEqual(features.span(3600), '1 hour')
        self.assertEqual(features.mb_text(797), '797 MB')
        self.assertEqual(features.mb_text(2048), '2.0 GB')

    def test_config_file(self):
        app = self.make({'idle_h': 48, 'dry_run': False})
        c = app.feat.reaper.config()
        self.assertEqual((c['enabled'], c['idle_h'], c['stalled_h']), (True, 72, 12), 'never under three days')
        self.assertNotIn('dry_run', c)
        app = self.make('{not json')
        self.assertFalse(app.feat.reaper.config()['enabled'], 'a broken reaper.json must not suggest anything')
        app = self.make({'enabled': False})
        self.m.sessions['desk'] = [bg(1, 'idle', 99)]
        app.fleet.poll()
        self.assertEqual(app.feat.reaper.decisions(), [])
        self.assertEqual(app.get('/api/cleanup')['count'], 0)

    def test_a_suggestion_never_stops_by_itself(self):
        # What does stop by itself is AutoStopTest's: a finished, cold chat, checked by its own machine. Not these
        # (no last message known, one still busy, a bare process), and never on a helper that cannot check.
        app = self.make({'enabled': True, 'dry_run': False})
        self.m.sessions['desk'] = [bg(1, 'idle', 99, mb=365), bg(2, 'busy', 30, mb=432)]
        self.m.mem['desk'] = {'claude_mb': 3100, 'procs': 7, 'orphans': [{'pid': 501, 'mb': 410, 'age_h': 30.0}]}
        app.fleet.poll()
        for _ in range(3):
            app.feat.after_poll()
        self.assertEqual(self.calls('stop'), [])
        self.assertEqual(self.calls('reap_orphans'), [])

    def test_stop_on_click(self):
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99, mb=365), bg(2, 'idle', 1)]
        app.fleet.poll()
        lists = len(self.calls('list'))
        r = app.post('/api/cleanup', {'action': 'stop', 'items': [{'machine': 'desk', 'sid': sid(1)}]})
        self.assertEqual((r['ok'], r['stopped'], r['skipped'], r['failed']), (True, [f'desk/{sid(1)}'], [], []))
        self.assertEqual([c['sid'] for c in self.calls('stop')], [sid(1)])
        self.assertGreater(len(self.calls('list')), lists, 'the machine is asked again before anything stops')
        log = json.loads((self.state / 'reaped.json').read_text())
        self.assertEqual((log[-1]['sid'], log[-1]['by'], log[-1]['reason'], log[-1]['mb']), (sid(1), 'user', 'idle', 365))
        app.fleet.poll()
        snap = app.sessions()
        s = next(s for s in snap['machines'][0]['sessions'] if s['sid'] == sid(1))
        self.assertEqual((s['status'], s['reaped']['reason']), ('stopped', 'idle'))
        self.assertEqual([x['sid'] for x in snap['cleanup']['stopped']], [sid(1)], 'stopped ones stay on the card, with Resume')
        self.assertEqual(snap['cleanup']['count'], 0)

    def test_batch_checks_finish_before_parallel_stops_and_results_keep_order(self):
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99), bg(2, 'idle', 99)]
        app.fleet.poll()
        items = [dict(machine='desk', sid=sid(i)) for i in (2, 1)]
        checked = set()
        checking, stopping = threading.Barrier(2, timeout=5), threading.Barrier(2, timeout=5)
        original = app._call

        def busy(name, chat):
            checking.wait()
            checked.add(chat)
            return {'live': False}

        def call(name, req, timeout=40):
            if req['verb'] == 'stop':
                self.assertEqual(checked, {sid(1), sid(2)})
                stopping.wait()
            return original(name, req, timeout)

        app.busy, app._call = busy, call
        result = app.post('/api/cleanup', {'action': 'stop', 'items': items})
        self.assertEqual(result['failed'], [])
        self.assertEqual(result['stopped'], ['desk/' + sid(i) for i in (2, 1)])
        self.assertCountEqual([c['sid'] for c in self.calls('stop')], [sid(1), sid(2)])

    def test_a_duplicate_chat_in_a_batch_is_stopped_only_once(self):
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99)]
        app.fleet.poll()
        item = dict(machine='desk', sid=sid(1))
        result = app.post('/api/cleanup', {'action': 'stop', 'items': [item, item], 'when': 'now'})
        self.assertEqual(result['stopped'], ['desk/' + sid(1)])
        self.assertEqual(len(self.calls('stop')), 1)

    def test_a_chat_used_since_is_skipped(self):
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99)]
        app.fleet.poll()
        self.m.sessions['desk'] = [bg(1, 'busy', 0)]  # someone typed into it a moment ago
        r = app.post('/api/cleanup', {'action': 'stop', 'items': [{'machine': 'desk', 'sid': sid(1)}]})
        self.assertEqual((r['stopped'], r['skipped']), ([], [f'desk/{sid(1)}']))
        self.assertEqual(self.calls('stop'), [])

    def test_a_stop_that_fails(self):
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99)]
        self.m.fail_stop = True
        app.fleet.poll()
        r = app.post('/api/cleanup', {'action': 'stop', 'items': [{'machine': 'desk', 'sid': sid(1)}]})
        self.assertIn('claude stop failed', r['failed'][0]['error'])
        log = json.loads((self.state / 'reaped.json').read_text())
        self.assertIn('claude stop failed', log[0]['error'])
        self.assertNotIn('reaped', app.sessions()['machines'][0]['sessions'][0])

    def test_bad_requests(self):
        app = self.make()
        bad = [{'action': 'stop'}, {'action': 'stop', 'items': []}, {'action': 'stop', 'items': [{'machine': 'nope', 'sid': sid(1)}]},
               {'action': 'stop', 'items': [{'machine': 'desk', 'sid': '../x'}]},
               {'action': 'stop', 'items': [{'machine': 'desk', 'sid': sid(1), 'pid': 5}]},
               {'action': 'stop', 'items': [{'machine': 'desk', 'pid': 1}]}, {'action': 'stop', 'items': [{'machine': 'desk'}]},
               {'action': 'stop', 'items': [{'machine': 'desk', 'pid': True}]},
               {'action': 'keep', 'machine': 'desk'}, {'action': 'keep', 'machine': 'desk', 'sid': 'x; rm'},
               {'action': 'nuke'}]
        for b in bad:
            with self.assertRaises(server.HttpError, msg=b) as cm:
                app.post('/api/cleanup', b)
            self.assertEqual(cm.exception.code, 400, b)
        self.assertEqual(self.calls('stop') + self.calls('reap_orphans'), [])

    def test_keep_and_open_terminals_and_offline_are_never_suggested(self):
        app = self.make(opened=[('desk', sid(1)[:8])])
        self.m.sessions['desk'] = [bg(1, 'idle', 99), bg(2, 'idle', 99), bg(5, 'idle', 99)]
        self.m.sessions['tower'] = [bg(3, 'idle', 99)]
        self.m.mem['desk'] = {'orphans': [{'pid': 501, 'mb': 410, 'age_h': 30.0}]}
        app.fleet.poll()
        self.assertEqual(app.post('/api/cleanup', {'action': 'keep', 'machine': 'desk', 'sid': sid(2)}), {'ok': True, 'keep': True})
        app.post('/api/action', {'machine': 'desk', 'verb': 'keep', 'sid': sid(5)})
        app.post('/api/cleanup', {'action': 'keep', 'machine': 'desk', 'pid': 501})
        app.fleet.state['tower']['online'] = False
        self.assertEqual(app.feat.reaper.decisions(), [])
        self.assertTrue(next(s for s in app.sessions()['machines'][0]['sessions'] if s['sid'] == sid(2))['keep'])

    def test_what_would_not_stop_by_itself_for_its_users_sake_is_never_suggested(self):
        # Audit of 0.8.21: the card had its own, older rules, and offered starred chats and ones waiting on an answer.
        app = self.make()
        self.m.sessions['desk'] = [
            bg(1, 'idle', 99), bg(2, 'idle', 99),                                      # starred / a message held for it
            bg(3, 'idle', 99, needs='say which one'), bg(4, 'idle', 99, state='blocked'),  # it asked for something
            bg(5, 'waiting', 99),                                                      # a permission prompt
            bg(6, 'busy', 0, archived=NOW - 2 * H, last_ts=NOW - 2.5 * H),            # archived, but in a turn right now
            bg(7, 'idle', 99), bg(8, 'busy', 30),                                      # the card's own: idle, stalled
        ]
        self.m.replaced['desk'] = [bg(9, 'idle', 5), bg(10, 'idle', 5, turn_open=True), bg(11, 'idle', 5)]  # 10 works, 11 held
        app.fleet.poll()
        app.post('/api/action', {'machine': 'desk', 'verb': 'star', 'sid': sid(1)})
        app.guard.held = lambda machine, s: s in (sid(2), sid(11))
        want = {sid(7): 'idle', sid(8): 'stalled', sid(9): 'replaced'}
        self.assertEqual({d['sid']: d['reason'] for d in app.feat.reaper.decisions()}, want)
        self.assertEqual({d['sid'] for d in app.get('/api/cleanup')['items']}, set(want))
        snap = app.sessions()
        self.assertEqual({d['sid'] for d in snap['cleanup']['items']}, set(want))
        self.assertEqual({s['sid'] for s in snap['machines'][0]['sessions'] if s.get('cleanup')}, {sid(7), sid(8)})
        r = app.post('/api/cleanup', {'action': 'stop', 'items': [{'machine': 'desk', 'sid': sid(n)} for n in (1, 2, 3, 5, 7)]})
        self.assertEqual((r['stopped'], sorted(r['skipped'])), ([f'desk/{sid(7)}'], [f'desk/{sid(n)}' for n in (1, 2, 3, 5)]))
        self.assertEqual([c['sid'] for c in self.calls('stop')], [sid(7)], 'a click on an old card stops none of them either')
        app.post('/api/action', {'machine': 'desk', 'verb': 'star', 'sid': sid(1), 'on': False})
        self.assertIn(sid(1), {d['sid'] for d in app.feat.reaper.decisions()}, 'the star came off: its age speaks again')

    def test_a_tab_in_an_app_no_longer_keeps_a_chat_up(self):
        # 0.9.6: only a terminal attached to the chat does (the tab in front). The apps' lists are still taken.
        app = self.make(opened=[('desk', sid(3)[:8])])
        self.m.sessions['desk'] = [bg(1, 'idle', 99), bg(2, 'idle', 99), bg(3, 'idle', 99)]
        app.fleet.poll()
        self.assertEqual(app.post('/api/tabs', {'device': 'studio', 'tabs': [f'desk:{sid(1)}']}), {'ok': True, 'tabs': 1})
        self.assertEqual(app.feat.reaper.tab_keys(), {f'desk/{sid(1)}'})
        self.assertEqual(sorted(d['sid'] for d in app.feat.reaper.decisions()), [sid(1), sid(2)], 'the one with a terminal on it is left')
        r = app.post('/api/cleanup', {'action': 'stop', 'items': [{'machine': 'desk', 'sid': sid(1)}], 'when': 'now'})
        self.assertEqual((r['stopped'], r['skipped']), ([f'desk/{sid(1)}'], []))
        self.assertEqual(app.post('/api/tabs', {'device': 'studio', 'tabs': ['desk:../x', f'desk:{sid(1)}']})['tabs'], 1)
        for b in ({'device': 'Bad!', 'tabs': []}, {'device': 'studio', 'tabs': 'x'}):
            with self.assertRaises(server.HttpError) as cm:
                app.post('/api/tabs', b)
            self.assertEqual(cm.exception.code, 400, b)

    def test_a_hub_that_does_not_answer_forgets_no_open_terminal(self):
        # Audit, server 18: while the hub restarted, "which terminals are open" came back empty, and a chat open in
        # a terminal was offered for stopping.
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99), bg(2, 'idle', 99)]
        app.fleet.poll()
        r, said = app.feat.reaper, [hub({('desk', sid(1)[:8])})]
        r.opened = lambda: said[0]
        again = lambda: setattr(r, '_open', (features.NEVER, r._open[1]))  # the 10 s between two questions have passed
        self.assertEqual([d['sid'] for d in r.decisions()], [sid(2)])
        said[0] = None
        again()
        self.assertEqual([d['sid'] for d in r.decisions()], [sid(2)], 'no answer: what it said last still counts')
        r._open_at -= features.OPEN_TRUST + 1
        again()
        self.assertEqual(r.decisions(), [], 'after that any chat may be open, so none is offered')
        said[0] = hub()
        settled(r)
        again()
        self.assertEqual(len(r.decisions()), 2)
        self.assertIsNone(features.hub_open_known('http://127.0.0.1:9/internal/open', timeout=0.5))

    def test_first_chat_list_does_not_wait_for_a_hub(self):
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99)]
        app.fleet.poll()
        later, asked = [], []
        r = app.feat.reaper = features.Reaper(app, self.cfg / 'reaper.json',
                                               opened=lambda: asked.append(1), has_hub=lambda: True)
        r.spawn = later.append
        for _ in range(2):
            card = app.sessions()['cleanup']
            self.assertEqual((card['items'], card['note']), ([], features.OPEN_UNKNOWN))
        self.assertEqual((asked, len(later)), ([], 1))
        later.pop()()
        self.assertEqual(asked, [1])
        self.assertFalse(r.open_known(listing=True))

    def test_a_hub_reply_during_cleanup_cannot_make_an_old_empty_list_count(self):
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99), bg(2, 'idle', 99)]
        app.fleet.poll()
        r = app.feat.reaper = features.Reaper(app, self.cfg / 'reaper.json',
                                               opened=lambda: hub({('desk', sid(1)[:8])}), has_hub=lambda: True)
        r.mono = lambda: NOW
        r._heard(NOW - features.OPEN_SETTLE, hub())
        later = []
        r.spawn = later.append
        read = r.open_now

        def reply_before_return(listing=False):
            old = read(listing)
            if later:
                later.pop()()
            return old

        r.open_now = reply_before_return
        self.assertEqual([d['sid'] for d in app.sessions()['cleanup']['items']], [sid(2)])

    def test_a_chat_list_does_not_wait_again_for_a_hub_that_did_not_answer(self):
        # On Windows a port nobody listens on takes 1.5 s to say so, and a hub that hangs does everywhere.
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99)]
        app.fleet.poll()
        r, asked, go = app.feat.reaper, [], threading.Event()
        self.addCleanup(go.set)
        r.opened = lambda: asked.append(1)
        later = lambda: setattr(r, '_open', (r._open[0] - 11, r._open[1]))  # the 10 s between two questions have passed
        self.assertEqual(app.sessions()['cleanup']['note'], features.OPEN_UNKNOWN)
        r.opened = lambda: asked.append(1) or go.wait(20) and hub()
        later()
        got = []
        t = threading.Thread(target=lambda: got.extend(app.sessions()['cleanup'].get('note') for _ in range(3)), daemon=True)
        t.start(); t.join(10)
        self.assertEqual((got, len(asked)), ([features.OPEN_UNKNOWN] * 3, 2), 'three lists at once, and one question beside them')
        go.set()
        until(lambda: not r._asking)
        self.assertIn('note', app.sessions()['cleanup'], 'the hub is back, and the apps may not be')
        settled(r)
        later()
        app.sessions()
        until(lambda: not r._asking)
        self.assertNotIn('note', app.sessions()['cleanup'])
        # What was asked beside a list never replaces a newer answer: that one decides about a stop.
        r._heard(r._open[0], None)
        was = r._open
        r._open = (0, {('desk', 'x')})
        r._ask(1, was)
        self.assertEqual(r._open, (0, {('desk', 'x')}))

    def test_after_a_restart_of_the_hub_the_card_waits_for_the_apps(self):
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99), bg(2, 'idle', 99)]
        app.fleet.poll()
        r, wall, said = app.feat.reaper, [NOW], [hub(up=3)]
        r.mono, r.opened, r.has_hub = (lambda: wall[0]), (lambda: said[0]), (lambda: True)

        def offered(more, opened=(), up=3600):
            wall[0] += more
            said[0] = hub(opened, up)
            card = app.get('/api/cleanup')
            return sorted(d['sid'] for d in card['items']), 'note' in card
        self.assertEqual(offered(0, up=3), ([], True), 'the server and the hub just started: nobody knows yet')
        one = {('desk', sid(1)[:8])}
        self.assertEqual(offered(31, one, up=34), ([sid(2)], False))
        self.assertEqual(offered(11, up=2), ([sid(2)], False), 'restarted: what was open before still counts')
        self.assertEqual(offered(11, one, up=13), ([sid(2)], False), 'the app is back')
        self.assertEqual(offered(31, up=44), ([sid(2)], False), 'one answer that leaves it out')
        self.assertEqual(offered(31, up=75), ([sid(1), sid(2)], False), 'closed for real')

    def test_the_apps_hear_of_a_late_answer_that_changes_the_list(self):
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99)]
        app.fleet.poll()
        r, wall, said, later = app.feat.reaper, [NOW], [None], []
        r.mono, r.opened, r.has_hub, r.spawn = (lambda: wall[0]), (lambda: said[0]), (lambda: True), later.append
        app.sessions()

        def late():
            wall[0] += 11
            app.sessions()
            v = app.version
            later.pop()()
            return app.version - v
        self.assertEqual(late(), 0, 'still silent: nothing to tell')
        said[0] = hub()
        settled(r)
        self.assertEqual(late(), 1, 'the hub is back: the card has chats to offer again')
        r._heard(wall[0], None)
        r._open_at -= 1  # silent the last time, and what it said before still counts
        self.assertEqual(late(), 0, 'the same answer as before')

        def none(fn):
            raise RuntimeError("can't start new thread")
        said[0], r.spawn = None, none
        r._heard(wall[0], None)
        r._open_at -= 1
        wall[0] += 11
        app.sessions()
        self.assertFalse(r._asking, 'the next list asks')

    def test_with_the_hub_down_the_card_says_it_cannot_tell_and_offers_no_chat(self):
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99), bg(2, 'busy', 30)]
        self.m.mem['desk'] = {'orphans': [{'pid': 501, 'mb': 410, 'age_h': 30.0}]}
        app.fleet.poll()
        r, said = app.feat.reaper, [hub({('desk', sid(1)[:8])})]
        r.opened = lambda: said[0]
        r.run()
        self.assertNotIn('note', app.get('/api/cleanup'))
        said[0] = None
        r._open, r._open_at = (0, r._open[1]), r._open_at - 360  # it has not answered for six minutes
        card = app.get('/api/cleanup')
        self.assertEqual([(d.get('sid'), d.get('pid')) for d in card['items']], [(None, 501)], 'only the leftover process')
        self.assertEqual(card['note'], features.OPEN_UNKNOWN)
        snap = app.sessions()
        self.assertEqual(snap['cleanup']['note'], features.OPEN_UNKNOWN)
        self.assertFalse([s for s in snap['machines'][0]['sessions'] if s.get('cleanup')])
        got = app.post('/api/cleanup', {'action': 'stop', 'items': [{'machine': 'desk', 'sid': sid(n)} for n in (1, 2)], 'when': 'now'})
        self.assertEqual((got['stopped'], len(got['skipped'])), ([], 2), 'a click on a card from before stops none either')
        self.assertEqual(self.calls('stop'), [])
        r.run()
        said[0] = hub()
        settled(r)
        r._open = (features.NEVER, r._open[1])  # (not 0: with Python 3.9 on a Mac the clock starts with the process)
        self.assertEqual(len(app.get('/api/cleanup')['items']), 3, 'the hub is back')
        self.assertNotIn('note', app.get('/api/cleanup'))
        self.assertEqual(self.pushes, [])

    def test_a_server_without_a_hub_still_suggests_and_tells_nobody(self):
        for has_hub, offered in ((False, [sid(1)]), (True, [])):  # none by choice (--no-hub), and one that is down
            with self.subTest(has_hub=has_hub):
                app = self.make()
                self.m.sessions['desk'] = [bg(1, 'idle', 99)]
                app.fleet.poll()
                r = app.feat.reaper
                r.opened, r.has_hub = lambda: None, lambda: has_hub
                r.run()
                card = app.get('/api/cleanup')
                self.assertEqual([d['sid'] for d in card['items']], offered)
                self.assertEqual('note' in card, has_hub)
                self.assertEqual(self.pushes, [])

    def test_an_app_gone_for_a_month_is_dropped_from_the_tabs_file(self):
        app = self.make()
        app.post('/api/tabs', {'device': 'laptop', 'tabs': [f'desk/{sid(2)}']})
        (self.state / 'tabs.json').write_text(json.dumps(dict(json.loads((self.state / 'tabs.json').read_text()), odd='x')))
        self.now[0] += 31 * 86400
        app.post('/api/tabs', {'device': 'studio', 'tabs': []})
        self.assertEqual(list(json.loads((self.state / 'tabs.json').read_text())), ['studio'])

    def test_star_toggles_and_shows_on_the_row(self):
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 1), bg(2, 'idle', 1)]
        app.fleet.poll()
        self.assertEqual(app.post('/api/action', {'machine': 'desk', 'verb': 'star', 'sid': sid(1)})['star'], True)
        rows = {s['sid']: s for s in app.sessions()['machines'][0]['sessions']}
        self.assertTrue(rows[sid(1)].get('star'))
        self.assertNotIn('star', rows[sid(2)])
        self.assertEqual(app.post('/api/action', {'machine': 'desk', 'verb': 'star', 'sid': sid(1), 'on': False})['star'], False)
        self.assertNotIn('star', next(s for s in app.sessions()['machines'][0]['sessions'] if s['sid'] == sid(1)))

    def test_orphans(self):
        app = self.make()
        self.m.mem['desk'] = {'claude_mb': 3100, 'procs': 7, 'orphans': [{'pid': 501, 'mb': 410, 'age_h': 30.0},
                                                                          {'pid': 502, 'mb': 90, 'age_h': 2.0}]}
        app.fleet.poll()
        self.assertEqual(app.sessions()['machines'][0]['mem']['claude_mb'], 3100)
        ds = app.feat.reaper.decisions()
        self.assertEqual([(d['pid'], d['reason'], d['mb']) for d in ds], [(501, 'orphan', 410)], 'young ones are left alone')
        app.feat.after_poll()
        self.assertEqual(self.calls('reap_orphans'), [])
        r = app.post('/api/cleanup', {'action': 'stop', 'items': [{'machine': 'desk', 'pid': 501}, {'machine': 'desk', 'pid': 502}]})
        self.assertEqual(self.calls('reap_orphans'), [{'verb': 'reap_orphans', 'min_age_h': 6, 'pids': [501]}])
        self.assertEqual((r['stopped'], r['skipped']), (['desk/pid:501'], ['desk/pid:502']))

    def test_report_and_snapshot(self):
        app = self.make()
        self.m.sessions['desk'] = [bg(1, 'idle', 99, mb=365), bg(2, 'idle', 1)]
        app.fleet.poll()
        rep = app.get('/api/cleanup')
        self.assertEqual((rep['count'], rep['mb'], rep['items'][0]['sid']), (1, 365, sid(1)))
        self.assertEqual(app.get('/api/reaper')['count'], 1, 'the old address still answers')
        snap = app.sessions()
        self.assertEqual((snap['cleanup']['count'], snap['cleanup']['mb']), (1, 365))
        s1, s2 = snap['machines'][0]['sessions']
        self.assertEqual(s1['cleanup'], {'reason': 'idle', 'why': 'Idle 4 days'})
        self.assertNotIn('cleanup', s2)


def cold(n, quiet_h, **kw):
    """A background chat that finished its turn quiet_h hours ago and whose cache ran out an hour after that."""
    t = NOW - quiet_h * H
    return bg(n, kw.pop('status', 'idle'), quiet_h, **dict({'last_ts': t, 'state': 'done', 'cache_expires_at': t + H, 'mb': 600}, **kw))


class AutoStopTest(unittest.TestCase):
    """"Stop idle chats": a finished, cold chat left alone for hours stops by itself, and nothing else ever does."""
    make, calls = CleanupTest.make, CleanupTest.calls

    def auto(self, prefs=None, features=('busy', 'stop_if_idle', 'wake_check'), **kw):
        app = self.make(**kw)
        self.m.features = features
        # a server that has been set up: a new one puts nothing to sleep (test_sleep.NewServerTest)
        app._save_json('prefs.json', {k: v for k, v in app._prefs_raw().items() if k != 'auto_stop_unset'}, force=True)
        if prefs is not None:
            app.post('/api/prefs', prefs)
        return app

    def look(self, app, later=features.AUTO_EVERY + 1):
        self.now[0] += later
        app.fleet.poll()
        app.feat.after_poll()
        return [c['sid'] for c in self.calls('stop')]

    def test_partial_inventory_still_allows_a_confirmed_idle_row_to_be_checked(self):
        machine = dict(online=True, agents_ok=False, features=['stop_if_idle', 'wake_check'])
        row = bg(1, quiet_h=7, cache='cold', cold_at=NOW - H, activity='quiet')
        self.assertIsNone(features.Reaper.auto_refusal(machine, row, NOW))
        for change in [dict(bg_id=None), dict(status=None), dict(status='busy')]:
            self.assertTrue(features.Reaper.auto_refusal(machine, dict(row, **change), NOW))

    def test_an_idle_cold_chat_stops_after_the_wait_and_says_so(self):
        app = self.auto()
        self.assertEqual(app.prefs()['auto_stop_h'], 0.5, 'on, half an hour after it goes cold, with no setting touched')
        app.post('/api/prefs', {'auto_stop_h': 6})
        self.m.sessions['desk'] = [cold(1, 7), cold(2, 5)]
        self.assertEqual(self.look(app), [sid(1)])
        self.assertEqual(self.calls('stop'), [{'verb': 'stop', 'sid': sid(1), 'if_idle': True, 'idle_s': 6 * H}],
                         'the machine has the last word, and is told the wait so it can check it on its own clock')
        self.assertEqual(self.pushes, [], 'quietly')
        log = json.loads((self.state / 'reaped.json').read_text())
        self.assertEqual((log[-1]['sid'], log[-1]['by'], log[-1]['reason'], log[-1]['idle_h']), (sid(1), 'auto', 'idle', 7))
        snap = app.sessions()
        row = next(x for x in snap['machines'][0]['sessions'] if x['sid'] == sid(1))
        self.assertEqual((row['status'], row['reaped']['reason'], row['reaped']['by']), ('stopped', 'idle', 'auto'))
        self.assertEqual([(x['sid'], x['by']) for x in snap['cleanup']['stopped']], [(sid(1), 'auto')], 'listed with Resume')
        self.assertEqual(snap['prefs']['auto_stop_h'], 6)
        self.assertEqual(self.look(app), [sid(1)], 'and only once')

    def test_the_card_marks_what_goes_by_itself(self):
        app = self.auto()
        app.post('/api/prefs', {'auto_stop_h': 24})
        self.m.sessions["desk"] = [cold(1, 99), bg(2, "idle", 99, last_ts=NOW - 99 * H, state="done", mb=600)]
        app.fleet.poll()
        marks = {d['sid']: d.get('auto') for d in app.sessions()['cleanup']['items']}
        self.assertEqual(marks.get(sid(1)), True, 'cold and finished: it stops when its wait is over, nobody has to click')
        if sid(2) in marks:
            self.assertIsNone(marks[sid(2)], 'cache not known to be cold: it never stops by itself, so the card keeps it')
        self.m.features = ('busy',)
        app.fleet.poll()
        marks = {d['sid']: d.get('auto') for d in app.sessions()['cleanup']['items']}
        self.assertIsNone(marks.get(sid(1)), 'its machine cannot check a stop: only a click stops it')
        app.post('/api/prefs', {'auto_stop_h': 0})
        self.m.features = ('busy', 'stop_if_idle', 'wake_check')
        app.fleet.poll()
        self.assertEqual([d.get('auto') for d in app.sessions()['cleanup']['items'] if d.get('sid')][:1], [None], 'off: nothing goes by itself')

    def test_the_wait_counts_from_when_the_cache_went_cold(self):
        app = self.auto()
        t = NOW - 0.7 * H
        self.m.sessions['desk'] = [
            cold(1, 1.6),                                    # cold for 36 minutes
            cold(2, 1.3),                                    # cold for 18 minutes: not yet
            cold(3, 0.7, cache_expires_at=t + 300),          # a five minute cache: cold for 37 minutes
            bg(4, 'idle', 1.6, last_ts=NOW - 1.6 * H, state='done', cold=True, mb=600),  # an older agent: cold, not since when
            bg(5, 'idle', 1.3, last_ts=NOW - 1.3 * H, state='done', cold=True, mb=600),
        ]
        self.assertEqual(sorted(self.look(app)), [sid(1), sid(3)], 'two in one look')
        self.assertEqual({c['idle_s'] for c in self.calls('stop')}, {0.5 * H})
        self.assertEqual(self.look(app)[2:], [sid(4)], 'with no time given, the cache is taken to last an hour')
        self.assertEqual(sorted(self.look(app, 0.3 * H)[3:]), [sid(2), sid(5)])

    def test_a_machine_that_cannot_see_a_wake_up_timer_keeps_the_old_two_hours(self):
        # 0.9.4's helper stops whatever it is told to, and knows nothing of a chat's "wake me in an hour"
        app = self.auto(features=('busy', 'stop_if_idle'))
        t = NOW - 0.7 * H
        self.m.sessions['desk'] = [cold(1, 1.6), cold(3, 0.7, cache_expires_at=t + 300), cold(4, 3.1)]
        self.assertEqual(self.look(app), [sid(4)])
        self.assertEqual(self.look(app, 0.9 * H)[1:], [], 'neither has been cold for two hours')
        self.assertEqual(sorted(self.look(app, 0.6 * H)[1:]), [sid(1), sid(3)], 'two hours after they went cold')

    def test_what_never_stops_by_itself(self):
        app = self.auto(opened=[('desk', sid(20)[:8])])
        t = NOW - 30 * H
        rows = [
            cold(1, 30, status='busy'), cold(2, 30, status='waiting'),          # working / a permission prompt
            cold(3, 30, state='blocked'), cold(4, 30, needs='say which one'),   # it asked for something
            cold(5, 30, turn_open=True), cold(6, 30, child_ts=NOW - 60),        # a turn or a subagent still going
            cold(7, 30, cache_expires_at=NOW + 600),                            # warm: stopping would cost a re-read
            bg(8, 'idle', 30, last_ts=t, state='done'),                         # cache not known
            cold(9, 30, kind='interactive'), cold(10, 30, bg_id=False),         # a terminal chat
            cold(11, 30), cold(12, 30), cold(14, 30),                           # starred, kept, held
            cold(20, 30),                                                       # open in a terminal on the hub
            cold(21, 30, status='busy', last_ts=NOW - 13 * H),                  # "stalled" for half a day
            cold(22, 30, sched=True),                                           # a scheduled task lives in it
        ]
        self.m.sessions['desk'] = rows
        self.m.mem['desk'] = {'orphans': [{'pid': 501, 'mb': 410, 'age_h': 30.0}]}
        app.fleet.poll()
        app.post('/api/action', {'machine': 'desk', 'verb': 'star', 'sid': sid(11)})
        app.post('/api/action', {'machine': 'desk', 'verb': 'keep', 'sid': sid(12)})
        app.guard.held = lambda machine, s: s == sid(14)
        for _ in range(4):
            self.assertEqual(self.look(app), [])
        self.assertEqual(self.calls('reap_orphans'), [])

    def test_a_tab_does_not_keep_a_chat_up(self):
        app = self.auto()
        self.m.sessions['desk'] = [cold(13, 30)]
        app.fleet.poll()
        app.post('/api/tabs', {'device': 'studio', 'tabs': [f'desk:{sid(13)}']})
        self.assertEqual(self.look(app), [sid(13)])

    def test_a_replaced_chat_with_a_message_held_for_it_is_left(self):
        # a replaced chat is listed raw, without the guard's word on it: a message typed into the old chat was not seen
        app = self.auto()
        self.m.replaced['desk'] = [cold(1, 9), cold(2, 9)]
        app.guard.held = lambda machine, s: s == sid(1)
        self.assertEqual(self.look(app), [sid(2)])
        self.assertEqual(self.look(app), [sid(2)])

    def test_a_hub_that_just_started_stops_nothing(self):
        for up in (2, None):  # None: an older hub, which does not say when it started
            app = self.auto()
            t0, r = self.now[0], app.feat.reaper
            r.opened = lambda: hub(up=None if up is None else up + self.now[0] - t0)
            r.mono, r.has_hub, r._since, r._heard_at = (lambda: self.now[0]), (lambda: True), None, features.NEVER
            self.m.sessions['desk'] = [cold(1, 99)]
            self.assertEqual(self.look(app, 0), [], up)
            self.assertEqual(self.look(app, 20), [], up)
            self.assertEqual(self.look(app, 45), [sid(1)], 'and then it does')
            self.m.calls.clear()

    def test_an_uncertain_recheck_on_the_same_clock_tick_prevents_an_automatic_stop(self):
        for answer in (None, hub(up=1)):
            with self.subTest(answer=answer):
                app = self.auto()
                self.m.sessions['desk'] = [cold(1, 99)]
                r, asked = app.feat.reaper, []
                r.mono, r.has_hub = lambda: NOW, lambda: True

                def reply():
                    asked.append(1)
                    return hub() if len(asked) == 1 else answer

                r.opened = reply
                self.assertEqual(self.look(app), [])
                self.assertEqual(len(asked), 2)

    def test_off_or_an_older_helper_or_a_silent_hub_stops_nothing(self):
        for kw in ({'prefs': {'auto_stop_h': 0}}, {'features': ('busy',)}, {'cfg': {'enabled': False}}):
            app = self.auto(**kw)
            self.m.sessions['desk'] = [cold(1, 99)]
            self.assertEqual(self.look(app), [], kw)
        app = self.auto()
        app.feat.reaper.opened = lambda: None  # the hub does not answer: a terminal may be open on that chat
        self.m.sessions['desk'] = [cold(1, 99)]
        self.assertEqual(self.look(app), [])
        self.m.sessions['tower'] = [cold(2, 99)]
        app = self.auto()
        self.m.sessions['desk'] = []
        app.fleet.poll()
        app.fleet.state['tower']['online'] = False
        app.feat.after_poll()
        self.assertEqual(self.calls('stop'), [], 'an offline machine')

    def test_the_wait_is_the_setting(self):
        app = self.auto({'auto_stop_h': 24})
        self.m.sessions['desk'] = [cold(1, 7)]
        self.assertEqual(self.look(app), [])
        self.assertEqual(app.post('/api/prefs', {'auto_stop_h': 2})['auto_stop_h'], 2)
        self.assertEqual(self.look(app), [sid(1)])
        for bad in (0.25, -3, 'soon', True, 100000, None):
            with self.assertRaises(server.HttpError, msg=bad) as cm:
                app.post('/api/prefs', {'auto_stop_h': bad})
            self.assertEqual(cm.exception.code, 400, bad)
        self.assertEqual(app.prefs()['auto_stop_h'], 2)
        self.assertEqual([features.auto_hours(v) for v in (None, 'x', True, 0.25, 0, 12, 9999)], [0.5, 0.5, 0.5, 0.5, 0, 12, 0.5])

    def test_a_machine_that_finds_something_running_is_believed_and_not_asked_again_at_once(self):
        app = self.auto()
        self.m.sessions['desk'] = [cold(1, 9)]
        self.m.in_use = {sid(1)}
        self.assertEqual(len(self.look(app)), 1, 'asked once')
        self.assertNotIn('status', [x.get('status') for x in self.m.sessions['desk'] if x['status'] == 'stopped'])
        self.assertFalse((self.state / 'reaped.json').exists(), 'nothing is written down as stopped')
        self.assertNotIn('reaped', app.sessions()['machines'][0]['sessions'][0])
        self.assertEqual(len(self.look(app)), 1, 'left alone for a while')
        self.m.in_use = set()
        self.assertEqual(len(self.look(app, features.AUTO_RETRY + 1)), 2, 'then asked again')

    def test_a_chat_used_between_the_two_looks_is_left(self):
        app = self.auto()
        self.m.sessions['desk'] = [cold(1, 9)]
        app.fleet.poll()
        self.m.sessions['desk'] = [cold(1, 0, status='busy')]  # the machine's fresh list, asked just before the stop
        self.now[0] += features.AUTO_EVERY + 1
        app.feat.after_poll()
        self.assertEqual(self.calls('stop'), [])

    def test_a_task_someone_waits_on_and_a_job_on_its_way_are_left(self):
        app = self.auto()
        self.m.sessions['desk'] = [cold(1, 9), cold(2, 9), cold(3, 9)]
        app.feat.dispatch.d['d-1'] = {'machine': 'desk', 'sid': sid(1), 'state': 'working', 'created': NOW}
        app.feat.dispatch.d['d-2'] = {'machine': 'other', 'sid': sid(9), 'state': 'working', 'created': NOW,
                                      'from': {'machine': 'desk', 'sid': sid(3)}}  # the chat that sent a task and waits for it
        app.jobs['s-1'] = {'kind': 'resume', 'machine': 'desk', 'state': 'queued', 'plan': {'req': {'verb': 'resume', 'sid': sid(2)}}}
        self.assertEqual(self.look(app), [])
        app.feat.dispatch.d['d-1']['state'] = 'done'
        app.jobs['s-1'].update(state='done', finished=self.now[0])
        self.assertEqual(self.look(app), [sid(1)], 'a chat just resumed was just used: its transcript says nothing of it')
        app.feat.dispatch.d['d-2']['state'] = 'failed'
        self.assertEqual(self.look(app)[1:], [sid(3)])

    def test_a_chat_resumed_or_relaunched_is_left_for_the_whole_wait_again(self):
        for kind in ('resume', 'relaunch', 'start'):
            app = self.auto({'auto_stop_h': 6})
            self.m.sessions['desk'] = [cold(1, 9)]
            job = {'kind': kind, 'machine': 'desk', 'state': 'done', 'finished': self.now[0], 'plan': {'req': {'verb': kind}}}
            job.update({'sid': sid(1)} if kind == 'start' else {'plan': {'req': {'verb': kind, 'sid': sid(1)}}})
            app.jobs['s-1'] = job
            self.assertEqual(self.look(app), [], kind)
            del app.jobs['s-1']  # the server forgets a finished job after an hour; the chat is still left
            self.assertEqual(self.look(app, 5 * H), [], kind)
            self.assertEqual(self.look(app, H), [sid(1)], kind)
        app = self.auto()
        self.m.sessions['desk'] = [cold(1, 9), cold(2, 9)]
        app.jobs['s-1'] = {'kind': 'stop', 'machine': 'desk', 'state': 'error', 'finished': self.now[0],
                           'plan': {'req': {'verb': 'stop', 'sid': sid(1)}}}  # a stop that did not happen is not use
        app.jobs['s-2'] = {'kind': 'resume', 'machine': 'desk', 'state': 'error', 'finished': self.now[0],
                           'plan': {'req': {'verb': 'resume', 'sid': sid(2)}}}  # nor a resume that failed
        self.assertEqual(sorted(self.look(app)), [sid(1), sid(2)])

    def test_a_stop_that_went_through_but_said_it_failed_is_still_written_down(self):
        app = self.auto()
        self.m.sessions['desk'] = [cold(1, 9)]
        self.m.stop_lies = True
        self.assertEqual(self.look(app), [sid(1)])
        log = json.loads((self.state / 'reaped.json').read_text())
        self.assertEqual((log[-1]['sid'], log[-1]['by'], log[-1]['reason']), (sid(1), 'auto', 'idle'))
        row = app.sessions()['machines'][0]['sessions'][0]
        self.assertEqual((row['status'], row['reaped']['by']), ('stopped', 'auto'), 'its card says why it stopped')

    def test_replaced_and_archived_chats_wait_as_long_as_the_setting(self):
        app = self.auto({'auto_stop_h': 24})
        self.m.sessions['desk'] = [cold(1, 9, archived=NOW - 8 * H)]
        self.m.replaced['desk'] = [cold(2, 9)]
        self.assertEqual(self.look(app), [])
        self.assertEqual(sorted(self.look(app, 16 * H)), [sid(1), sid(2)])
        self.assertEqual({c['idle_s'] for c in self.calls('stop')}, {24 * H})

    def test_a_few_at_a_time_and_replaced_and_archived_ones_too(self):
        app = self.auto({'auto_stop_h': 6})
        self.m.sessions['desk'] = [cold(n, 9, mb=100 * n) for n in (1, 2, 3)] + [cold(4, 7, archived=NOW - 6.5 * H)]
        self.m.replaced['desk'] = [cold(5, 7, mb=50), cold(6, 5, mb=50)]
        self.assertEqual(self.look(app), [sid(4), sid(3)], 'two in one look, the most memory first')
        self.assertEqual(sorted(self.look(app)[2:]), [sid(1), sid(2)])
        self.assertEqual(self.look(app)[4:], [sid(5)], 'a replaced one, but not inside the wait')

    def test_a_chat_stopped_by_itself_stays_on_the_board_as_long_as_a_running_one(self):
        app = self.auto()
        self.m.sessions['desk'] = [cold(1, 60), cold(2, 60, status='stopped')]
        self.assertEqual(self.look(app), [sid(1)])
        rows = {x['sid']: x for x in app.sessions()['machines'][0]['sessions']}
        self.assertEqual((rows[sid(1)]['status'], rows[sid(1)]['stale']), ('stopped', False), 'not moved to Older by the stop')
        self.assertTrue(rows[sid(2)]['stale'], 'one the user stopped goes after two days, as before')



NEW = ('busy', 'stop_if_idle', 'wake_check', 'stop_notes', 'proc_by', 'sched_check', 'sleep_check')
OLD = ('busy', 'stop_if_idle', 'wake_check')


class StopRulesTest(unittest.TestCase):
    """0.9.6, the owner's six rules: what else stops by itself on a machine whose helper saves a note first, what
    is only looked at, and that an older helper is asked exactly what it always was."""
    make, calls, auto, look = CleanupTest.make, CleanupTest.calls, AutoStopTest.auto, AutoStopTest.look

    def new(self, prefs=None, **kw):
        app = self.auto(dict({'ai_stop_check': True}, **(prefs or {})), features=NEW, **kw)
        app.feat.reaper.spawn = lambda fn: fn()  # the day's look, made at once
        return app

    def row(self, app, n):
        return next(x for x in app.sessions()['machines'][0]['sessions'] if x['sid'] == sid(n))

    def asked(self, app, n=1, ago=30, **more):
        """A chat that an earlier version put to sleep with its question still open: its note is kept, and shown."""
        app.fleet.poll()
        self.m.sessions['desk'].append(cold(n, ago, status='stopped', ctx=300_000))
        app.feat.reaper._log({'at': self.now[0], 'machine': 'desk', 'sid': sid(n), 'title': 't', 'reason': 'idle', 'mb': 1, 'idle_h': ago, 'by': 'auto'})
        app.feat.reaper.note_put(f'desk/{sid(n)}', features.clean_note(dict({'kind': 'asked', 'text': 'Which of the two?', 'needs': 'Which of the two?',
                                                                         'last': 'I found two.\n\nWhich of the two?'}, **more), self.now[0]))
        app.fleet.poll()

    def test_a_chat_that_asked_stops_and_its_row_still_carries_the_question(self):
        app = self.new()
        ask = {'kind': 'open', 'summary': 'Which one?', 'source': 'claude_code'}
        self.m.sessions['desk'] = [cold(1, 30, state='blocked', needs='Which of the two?'), cold(2, 30, state='blocked'),
                                   cold(3, 0.2, state='blocked'), cold(4, 30, state='blocked')]
        self.m.notes[sid(1)] = {'kind': 'asked', 'at': 5.0, 'text': 'Which  of the two?', 'last': 'I found two.\n\nWhich of the two?',
                                'ask': ask, 'needs': 'Which of the two?', 'tail': ['x'], 'odd': 1}
        app.fleet.poll()
        app.post('/api/action', {'machine': 'desk', 'verb': 'star', 'sid': sid(4)})
        self.assertEqual(sorted(self.look(app)), [sid(1), sid(2)], 'not one used a moment ago, not a starred one')
        req = next(c for c in self.calls('stop') if c['sid'] == sid(1))
        self.assertEqual(req, {'verb': 'stop', 'sid': sid(1), 'if_idle': True, 'idle_s': 0.5 * H, 'asked_ok': True, 'cmd_s': 24 * H})
        row = self.row(app, 1)
        self.assertEqual((row['status'], row['activity'], row['needs'], row['ask']), ('stopped', 'parked', 'Which of the two?', ask))
        self.assertEqual(row['stop_note'], {'kind': 'asked', 'at': self.now[0], 'text': 'Which of the two?',
                                            'last': 'I found two.\n\nWhich of the two?'})
        self.assertEqual((row['reaped']['by'], row['reaped']['reason']), ('auto', 'idle'))
        two = self.row(app, 2)  # its machine sent no note: the server keeps what it knew, so the question is not lost
        self.assertEqual((two['stop_note']['kind'], two['stop_note']['text'], two['activity']), ('asked', 'It was waiting for your answer.', 'parked'))
        self.assertEqual(app.feat.reaper.decisions(), [], 'the card never offers a chat that asked')
        # kept over a restart, and gone with the chat's next message
        again = server.App(fleet.Fleet(MACH, self.m, clock=lambda: self.now[0]), state_dir=self.state, web_dir=self.state,
                           clock=lambda: self.now[0], cfg_dir=self.cfg)
        again.fleet.poll()
        self.assertEqual(again.sessions()['machines'][0]['sessions'][0]['stop_note']['kind'], 'asked')
        self.m.sessions['desk'][0].update(status='idle', last_ts=self.now[0] + 300, mtime=self.now[0] + 300)
        self.now[0] += 400
        app.fleet.poll()
        row = self.row(app, 1)
        self.assertNotIn('stop_note', row)
        self.assertNotIn('ask', row)
        self.assertEqual(list(json.loads((self.state / 'stop_notes.json').read_text())), [f'desk/{sid(2)}'])

    def test_an_older_helper_is_asked_what_it_always_was(self):
        app = self.auto({'ai_stop_check': True}, features=OLD)
        self.m.sessions['desk'] = [cold(1, 30, status='waiting'), cold(2, 30, state='blocked'), cold(3, 30, status='busy'),
                                   cold(4, 30), cold(5, 30, sched=True)]
        self.m.mem['desk'] = {'orphans': [{'pid': 501, 'mb': 410, 'age_h': 30.0, 'by': 'claude', 'cmd': 'claude -p'}]}
        self.m.notes[sid(4)] = {'kind': 'asked', 'at': 1.0, 'text': 'x', 'last': 'y'}
        for _ in range(3):
            self.look(app)
        self.assertEqual(self.calls('stop'), [{'verb': 'stop', 'sid': sid(4), 'if_idle': True, 'idle_s': 0.5 * H}])
        self.assertEqual(self.calls('reap_orphans') + self.calls('sched_check'), [])
        d = app.feat.reaper.decisions()
        self.assertEqual([(x['title'], x['why']) for x in d if x.get('pid')], [('Leftover Claude process', 'No chat owns it. Started 1 day ago')])
        self.assertNotIn('by', next(x for x in d if x.get('pid')))

    def test_a_leftover_command_in_use_is_left_and_not_asked_about_again_for_a_day(self):
        app = self.new()
        self.m.sessions['desk'] = [cold(1, 30)]
        self.m.in_use, self.m.retry = {sid(1)}, {sid(1): 86400}
        self.assertEqual(self.look(app), [sid(1)])
        self.assertEqual(self.calls('stop')[0], {'verb': 'stop', 'sid': sid(1), 'if_idle': True, 'idle_s': 0.5 * H, 'cmd_s': 24 * H})
        for _ in range(11):
            self.look(app, 2 * H)
        self.assertEqual(len(self.calls('stop')), 1, 'its machine looked today')
        self.look(app, 2 * H)
        self.assertEqual(len(self.calls('stop')), 2)
        self.assertEqual(self.row(app, 1)['status'], 'idle')

    def test_a_leftover_command_not_in_use_goes_and_the_row_says_what_it_was(self):
        app = self.new({'cmd_stop_h': 48})
        self.m.sessions['desk'] = [cold(1, 60)]
        self.m.notes[sid(1)] = {'kind': 'command', 'at': 1.0, 'text': 'npm run dev', 'last': 'Started it.'}
        self.assertEqual(self.look(app), [sid(1)])
        self.assertEqual(self.calls('stop')[0]['cmd_s'], 48 * H)
        row = self.row(app, 1)
        self.assertEqual((row['status'], row['activity'], row['stop_note']['kind'], row['stop_note']['text']),
                         ('stopped', 'quiet', 'command', 'npm run dev'))
        self.assertNotIn('ask', row)
        self.assertEqual(json.loads((self.state / 'reaped.json').read_text())[-1]['note'], 'command')

    def test_with_the_check_off_or_the_wait_at_never_no_model_is_asked(self):
        for prefs in ({'ai_stop_check': False}, {'cmd_stop_h': 0}):
            app = self.new(prefs)
            self.m.sessions['desk'] = [cold(1, 30), cold(2, 30, sched=True)]
            self.look(app)
            self.assertEqual(self.calls('stop'), [{'verb': 'stop', 'sid': sid(1), 'if_idle': True, 'idle_s': 0.5 * H}], prefs)
        self.assertEqual(self.calls('sched_check'), [{'verb': 'sched_check', 'sid': sid(2)}], 'the wait for commands is not the check')
        app = self.new({'ai_stop_check': False})
        self.m.sessions['desk'] = [cold(2, 30, sched=True)]
        self.look(app)
        self.assertEqual(self.calls('sched_check'), [])

    def test_the_settings(self):
        app = self.auto()
        p = app.prefs()
        self.assertEqual((p['cmd_stop_h'], p['show_claude_procs']), (24, False))
        r = app.post('/api/prefs', {'cmd_stop_h': 0, 'show_claude_procs': True})
        self.assertEqual((r['cmd_stop_h'], r['show_claude_procs']), (0, True))
        snap = app.sessions()['prefs']
        self.assertEqual((snap['cmd_stop_h'], snap['show_claude_procs'], snap['auto_stop_h']), (0, True, 0.5))
        self.assertEqual(app.post('/api/prefs', {'cmd_stop_h': 720})['cmd_stop_h'], 720)
        for bad in ({'cmd_stop_h': 0.5}, {'cmd_stop_h': 721}, {'cmd_stop_h': -1}, {'cmd_stop_h': '24'}, {'cmd_stop_h': True},
                    {'cmd_stop_h': None}, {'show_claude_procs': 1}, {'show_claude_procs': 'yes'}):
            with self.assertRaises(server.HttpError) as cm:
                app.post('/api/prefs', bad)
            self.assertEqual(cm.exception.code, 400, bad)
        self.assertEqual(app.prefs()['cmd_stop_h'], 720)
        self.assertEqual(features.cmd_hours('x'), 24)

    def test_a_chat_that_says_it_is_working_stops_after_a_day_of_nothing(self):
        app = self.new()
        self.m.sessions['desk'] = [cold(1, 30, status='busy'), cold(2, 13, status='busy'), cold(3, 30, status='busy')]
        self.m.notes[sid(1)] = {'kind': 'working', 'at': 1.0, 'text': 'Running the tests', 'last': 'Let me run them.'}
        self.m.in_use = {sid(3)}  # its machine found a process of it at work
        app.fleet.poll()
        self.assertEqual({d['sid'] for d in app.feat.reaper.decisions()}, {sid(1), sid(2), sid(3)}, 'the card offers them sooner')
        self.assertEqual(sorted(self.look(app)), [sid(1), sid(3)])
        req = next(c for c in self.calls('stop') if c['sid'] == sid(1))
        self.assertEqual(req, {'verb': 'stop', 'sid': sid(1), 'if_idle': True, 'idle_s': 24 * H, 'stalled_s': 24 * H})
        row = self.row(app, 1)
        self.assertEqual((row['status'], row['stop_note']['kind'], row['reaped']['reason'], row['reaped']['by']),
                         ('stopped', 'working', 'stalled', 'auto'))
        self.assertEqual(self.row(app, 3)['status'], 'busy')
        self.assertEqual(sorted(self.look(app)), [sid(1), sid(3)], 'and the one left is not asked again at once')

    def test_leftover_processes_say_who_started_them_and_only_claudes_own_go_by_themselves(self):
        app = self.new()
        self.m.mem['desk'] = {'orphans': [
            {'pid': 501, 'mb': 410, 'age_h': 30.0, 'by': 'claude', 'cmd': 'claude -p --model haiku'},
            {'pid': 502, 'mb': 300, 'age_h': 50.0, 'by': 'outside', 'cmd': 'claude --resume ' + 'x' * 200},
            {'pid': 503, 'mb': 90, 'age_h': 2.0, 'by': 'claude', 'cmd': 'claude -p'}]}
        self.m.kills = {501, 502}
        app.fleet.poll()
        d = app.feat.reaper.decisions()
        self.assertEqual([(x['pid'], x['by'], x['title'], x['why']) for x in d],
                         [(502, 'outside', 'Claude started outside Switchboard', 'Its terminal is gone. Started 2 days ago')])
        self.assertEqual((len(d[0]['cmd']), 'auto' in d[0]), (120, False))
        app.post('/api/prefs', {'show_claude_procs': True})
        d = {x['pid']: x for x in app.feat.reaper.decisions()}
        self.assertEqual((d[501]['title'], d[501]['why'], d[501]['auto'], d[501]['cmd']),
                         ('Leftover Claude helper', 'Claude started it and no chat owns it. Started 1 day ago', True, 'claude -p --model haiku'))
        self.assertEqual(sorted(d), [501, 502], 'never a young one')
        app.post('/api/prefs', {'show_claude_procs': False})
        self.look(app)
        self.assertEqual(self.calls('reap_orphans'), [{'verb': 'reap_orphans', 'min_age_h': 6, 'pids': [501], 'by_user': False}])
        log = json.loads((self.state / 'reaped.json').read_text())
        self.assertEqual([(x['pid'], x['by'], x['reason']) for x in log], [(501, 'auto', 'orphan')])
        self.m.mem['desk']['orphans'].pop(0)
        for _ in range(3):
            self.look(app)
        self.assertEqual(len(self.calls('reap_orphans')), 1, 'the one a person started waits for a click')
        r = app.post('/api/cleanup', {'action': 'stop', 'items': [{'machine': 'desk', 'pid': 502}]})
        self.assertEqual(r['stopped'], ['desk/pid:502'])
        self.assertEqual(self.calls('reap_orphans')[-1], {'verb': 'reap_orphans', 'min_age_h': 6, 'pids': [502], 'by_user': True})

    def test_with_nothing_stopping_by_itself_claudes_own_leftovers_are_listed(self):
        app = self.new({'auto_stop_h': 0})
        self.m.mem['desk'] = {'orphans': [{'pid': 501, 'mb': 410, 'age_h': 30.0, 'by': 'claude', 'cmd': 'claude -p'}]}
        self.look(app)
        self.assertEqual(self.calls('reap_orphans'), [])
        self.assertEqual([x['pid'] for x in app.feat.reaper.decisions()], [501])

    def test_a_kept_leftover_is_left(self):
        app = self.new()
        self.m.mem['desk'] = {'orphans': [{'pid': 501, 'mb': 410, 'age_h': 30.0, 'by': 'claude', 'cmd': 'claude -p'}]}
        app.fleet.poll()
        app.post('/api/cleanup', {'action': 'keep', 'machine': 'desk', 'pid': 501})
        self.look(app)
        self.assertEqual(self.calls('reap_orphans'), [])

    def test_a_chat_with_a_scheduled_task_is_looked_at_once_a_day_and_the_user_told_once(self):
        app = self.new()
        app.post('/api/prefs', {'notify': {'jobs': True}})  # off unless the person turns it on (#965)
        self.m.sessions['desk'] = [cold(1, 30, sched=True), cold(2, 5, sched=True)]
        self.m.sched[sid(1)] = {'action': 'tell_user', 'text': 'The nightly check failed  three times: the token expired.'}
        for _ in range(5):
            self.look(app, H)
        self.assertEqual(self.calls('stop'), [], 'never stopped')
        self.assertEqual(self.calls('sched_check'), [{'verb': 'sched_check', 'sid': sid(1)}], 'one look, and not at one used today')
        self.assertEqual(self.pushes, [('chat 1', 'The nightly check failed three times: the token expired.', f'/s/desk/{sid(1)}')])
        row = self.row(app, 1)
        self.assertEqual((row['check']['kind'], row['check']['text'], row['status']),
                         ('schedule', 'The nightly check failed three times: the token expired.', 'idle'))
        self.assertNotIn('check', self.row(app, 2))
        self.assertEqual(app.feat.reaper.decisions(), [], 'nor offered')
        self.look(app, 20 * H)
        self.assertEqual([c['sid'] for c in self.calls('sched_check')], [sid(1), sid(2)], 'the other one, quiet for a day now')
        for _ in range(3):
            self.look(app, H)
        self.assertEqual([c['sid'] for c in self.calls('sched_check')], [sid(1), sid(2), sid(1)], 'and the first again, a day on')
        self.assertEqual(len(self.pushes), 1, 'still the same thing to hear: no second notification')
        self.assertIn('check', self.row(app, 1))
        # the user wrote to it: what was said is behind it
        self.m.sessions['desk'][0].update(last_ts=self.now[0] + 30, mtime=self.now[0] + 30)
        self.now[0] += 100
        app.fleet.poll()
        self.assertNotIn('check', self.row(app, 1))

    def test_a_task_the_helper_calls_finished_changes_nothing_here(self):
        app = self.new()
        self.m.sessions['desk'] = [cold(1, 30, sched=True)]
        self.m.sched[sid(1)] = {'action': 'done', 'text': ''}  # no helper sends it; one that did would release nothing
        for _ in range(3):
            self.look(app, H)
        self.assertEqual((self.calls('stop'), self.pushes), ([], []))
        self.assertEqual(self.row(app, 1)['status'], 'idle')

    def test_the_days_look_is_made_with_stop_idle_chats_off_and_nothing_else_is(self):
        app = self.new({'auto_stop_h': 0})
        app.post('/api/prefs', {'notify': {'jobs': True}})  # off unless the person turns it on (#965)
        self.m.sessions['desk'] = [cold(1, 30, sched=True), cold(2, 30), cold(3, 30, status='busy', state='blocked', turn_open=False)]
        self.m.mem['desk'] = {'orphans': [{'pid': 501, 'mb': 410, 'age_h': 30.0, 'by': 'claude', 'cmd': 'claude --bg-spare'}]}
        self.m.sched[sid(1)] = {'action': 'tell_user', 'text': 'Its scheduled tasks look finished. Stop it if you no longer need it.'}
        for _ in range(3):
            self.look(app, H)
        self.assertEqual(self.calls('sched_check'), [{'verb': 'sched_check', 'sid': sid(1)}])
        self.assertEqual(self.calls('stop') + self.calls('reap_orphans'), [])
        self.assertEqual(self.row(app, 1)['check']['text'], 'Its scheduled tasks look finished. Stop it if you no longer need it.')
        self.assertEqual(len([x for x in self.pushes if x[2].startswith('/s/')]), 1)

    # As the owner's machine reports a chat a leftover command holds: Claude Code says busy for as long as the shell
    # runs, and blocked; the turn is over and the cache cold.
    HELD = {'status': 'busy', 'state': 'blocked', 'turn_open': False}

    def test_a_chat_claude_code_calls_busy_for_its_leftover_command_is_the_command_rules(self):
        app = self.new()
        self.m.sessions['desk'] = [cold(1, 30, **self.HELD), cold(2, 13, **self.HELD)]
        self.m.notes[sid(1)] = {'kind': 'command', 'at': 1.0, 'text': 'npm run dev', 'last': 'Started it.'}
        app.fleet.poll()
        row = self.row(app, 1)
        self.assertEqual((row['status'], row['state'], row['activity'], row['turn_open'], row['cache']), ('busy', 'blocked', 'quiet', False, 'cold'))
        d = {x['sid']: x for x in app.feat.reaper.decisions()}
        self.assertEqual((d[sid(1)]['reason'], d[sid(1)]['why']), ('command', 'A command has been running in it for 1 day'))
        self.assertEqual(d[sid(2)]['reason'], 'command', 'the card offers it as soon as it offered it before')
        self.assertEqual(self.look(app), [sid(1)], 'by itself only after the wait for commands')
        self.assertEqual(self.calls('stop'), [{'verb': 'stop', 'sid': sid(1), 'if_idle': True, 'idle_s': 24 * H, 'cmd_s': 24 * H}],
                         'never as a stalled chat, and with no question to save')
        row = self.row(app, 1)
        self.assertEqual((row['status'], row['stop_note']['kind'], row['stop_note']['text'], row['reaped']['reason'], row['reaped']['by']),
                         ('stopped', 'command', 'npm run dev', 'command', 'auto'))
        self.assertNotIn('ask', row)

    def test_the_wait_for_commands_is_the_setting_from_the_last_message(self):
        app = self.new({'cmd_stop_h': 48})
        self.m.sessions['desk'] = [cold(1, 30, **self.HELD), cold(2, 60, **self.HELD), cold(3, 60, child_ts=NOW - 2 * H, **self.HELD)]
        self.assertEqual(self.look(app), [sid(2)], 'not one younger than the wait, not one whose command wrote since')
        self.assertEqual(self.calls('stop'), [{'verb': 'stop', 'sid': sid(2), 'if_idle': True, 'idle_s': 48 * H, 'cmd_s': 48 * H}])

    def test_a_real_question_in_it_is_saved_and_a_bare_blocked_is_none(self):
        app = self.new()
        ask = {'kind': 'open', 'summary': 'Restart it?', 'source': 'claude_code'}
        self.m.sessions['desk'] = [cold(1, 30, needs='Shall I restart the server?', **self.HELD), cold(2, 30, ask=ask, **self.HELD)]
        app.fleet.poll()
        self.assertEqual(app.feat.reaper.decisions(), [], 'the card never offers a chat that asked')
        self.assertEqual(sorted(self.look(app)), [sid(1), sid(2)])
        for c in self.calls('stop'):
            self.assertEqual(c, {'verb': 'stop', 'sid': c['sid'], 'if_idle': True, 'idle_s': 24 * H, 'cmd_s': 24 * H, 'asked_ok': True})
        # no note came back with either stop: the question as the apps showed it is kept
        one, two = self.row(app, 1), self.row(app, 2)
        self.assertEqual((one['stop_note']['kind'], one['stop_note']['text'], one['needs'], one['activity']),
                         ('asked', 'Shall I restart the server?', 'Shall I restart the server?', 'parked'))
        self.assertEqual((two['stop_note']['text'], two['ask']), ('Restart it?', ask))

    def test_such_a_chat_is_left_whenever_anything_speaks_for_it(self):
        cases = [('the wait at never', {'cmd_stop_h': 0}, NEW, {}), ('the check off', {'ai_stop_check': False}, NEW, {}),
                 ('an older helper', {}, OLD, {}), ('a warm cache', {}, NEW, {'cache_expires_at': NOW + H}),
                 ('held', {}, NEW, {'held': True}), ('a scheduled task', {}, NEW, {'sched': True}),
                 ('a turn that is open', {}, NEW, {'turn_open': True, 'last_ts': NOW - 2 * H}),
                 ('a terminal chat', {}, NEW, {'kind': 'interactive'})]
        for why, prefs, feats, more in cases:
            app = self.auto(dict({'ai_stop_check': True}, **prefs), features=feats)
            self.m.sessions['desk'] = [cold(1, 30, **dict(self.HELD, **more))]
            for _ in range(3):
                self.look(app)
            self.assertEqual(self.calls('stop'), [], why)
        for how in ('star', 'keep'):
            app = self.new()
            self.m.sessions['desk'] = [cold(1, 30, **self.HELD)]
            app.fleet.poll()
            if how == 'star':
                app.post('/api/action', {'machine': 'desk', 'verb': 'star', 'sid': sid(1)})
            else:
                app.post('/api/cleanup', {'action': 'keep', 'machine': 'desk', 'sid': sid(1)})
            self.look(app)
            self.assertEqual(self.calls('stop'), [], how)
        app = self.new(opened=[('desk', sid(1)[:8])])
        self.m.sessions['desk'] = [cold(1, 30, **self.HELD)]
        self.look(app)
        self.assertEqual(self.calls('stop'), [], 'open in a terminal')

    def test_one_its_machine_finds_in_use_is_left_for_the_day(self):
        app = self.new()
        self.m.sessions['desk'] = [cold(1, 30, **self.HELD)]
        self.m.in_use, self.m.retry = {sid(1)}, {sid(1): 86400}
        for _ in range(6):
            self.look(app, 2 * H)
        self.assertEqual(len(self.calls('stop')), 1)
        self.assertEqual(self.row(app, 1)['status'], 'busy')

    def test_a_stop_that_went_through_without_an_answer_still_keeps_the_question(self):
        app = self.new()
        self.m.sessions['desk'] = [cold(1, 30, state='blocked', needs='Which of the two?'), cold(2, 30)]
        self.m.notes[sid(1)] = {'kind': 'asked', 'at': 5.0, 'text': 'never arrives', 'last': ''}
        self.m.stop_lies = True
        self.assertEqual(sorted(self.look(app)), [sid(1), sid(2)])
        row = self.row(app, 1)
        self.assertEqual((row['status'], row['stop_note']['kind'], row['stop_note']['text'], row['needs'], row['activity']),
                         ('stopped', 'asked', 'Which of the two?', 'Which of the two?', 'parked'))
        self.assertNotIn('stop_note', self.row(app, 2), 'a chat that asked nothing gets no note made up for it')

    def test_a_question_asked_today_still_needs_you_after_its_chat_stopped(self):
        app = self.new()
        self.m.sessions['desk'] = []
        self.asked(app, 1, 3, prompt=True)
        app.feat.reaper.note_put(f'desk/{sid(1)}', dict(app.feat.reaper.notes()[f'desk/{sid(1)}'], prompt=True))
        row, line = self.row(app, 1), lambda: ((app.get('/api/summary')['note'] or {}).get('kind'), app.fleet.summary()['cold'])
        self.assertEqual((row['status'], row['activity'], row['needs']), ('stopped', 'needs', 'Which of the two?'))
        self.assertEqual(line(), ('need', 0))
        self.assertEqual(app.sessions()['summary']['note']['sid'], sid(1))
        # one Claude started, stopped at a prompt, is still shown; a question that ended its reply is not the person's
        key = f'desk/{sid(1)}'
        app.feat.started.mark(key, 'claude')
        self.assertEqual((self.row(app, 1)['started_by'], line()), ('claude', ('need', 0)))
        note = app.feat.reaper.notes()[key]
        app.feat.reaper.note_put(key, {k: v for k, v in note.items() if k != 'prompt'})
        self.assertEqual(app.sessions()['machines'][0]['sessions'], [])
        app.feat.reaper.note_put(key, note)
        self.now[0] += 22 * H  # a day after it asked
        app.fleet.poll()
        self.assertEqual(line()[0] == 'need', False)

    def test_a_note_goes_when_its_chat_is_brought_back_or_moved(self):
        for n, (kind, job) in enumerate([('resume', {'plan': {'req': {'verb': 'resume', 'sid': sid(1)}}}),
                                         ('fresh', {'plan': {'req': {'verb': 'fresh', 'sid': sid(1)}}}),
                                         ('handoff', {'plan': {'req': {'verb': 'handoff', 'sid': sid(1)}}}),
                                         ('continue', {'machine': 'laptop', 'plan': {'src': 'desk', 'sid': sid(1), 'dst': 'laptop'}})]):
            app = self.new()
            self.m.sessions['desk'] = []
            self.asked(app)
            at = self.now[0]
            job = dict({'kind': kind, 'machine': 'desk', 'state': 'done'}, **job)
            app.jobs['s-0'] = dict(job, finished=at - 60)   # one from before the stop says nothing of this note
            app.jobs['s-1'] = dict(job, state='error', finished=at + 30)
            app.jobs['s-2'] = dict(job, kind='stop', finished=at + 30)
            self.look(app, 0.1 * H)
            self.assertEqual(self.row(app, 1)['stop_note']['kind'], 'asked', kind)
            app.jobs['s-3'] = dict(job, finished=self.now[0])
            self.look(app, 0.1 * H)
            self.assertNotIn('stop_note', self.row(app, 1), kind)
            self.assertEqual(json.loads((self.state / 'stop_notes.json').read_text()), {}, kind)

    def test_a_task_doing_its_job_says_nothing_and_a_failed_look_waits_a_day(self):
        app = self.new()
        self.m.sessions['desk'] = [cold(1, 30, sched=True)]
        self.look(app)
        self.assertEqual((len(self.calls('sched_check')), self.pushes), (1, []))
        self.assertNotIn('check', self.row(app, 1))
        self.m.sched[sid(1)] = {'ok': False, 'error': 'claude did not answer'}
        self.look(app, 25 * H)
        self.look(app, H)
        self.assertEqual(len(self.calls('sched_check')), 2)
        self.m.sched[sid(1)] = {'action': 'tell_user', 'text': ''}
        self.look(app, 25 * H)
        self.assertEqual(self.pushes, [], 'nothing to say is not said')


class HubOpenTest(unittest.TestCase):
    def test_reads_pairs_and_survives_a_down_hub(self):
        body = json.dumps({'open': [{'machine': 'desk', 'bg': 'abcd1234'}, {'machine': 'laptop', 'bg': 'ffff0000'}]}).encode()

        class H(BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *a):
                pass
        srv = ThreadingHTTPServer(('127.0.0.1', 0), H)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        try:
            got = features.hub_open(f'http://127.0.0.1:{srv.server_address[1]}/internal/open')
        finally:
            srv.shutdown()
        self.assertEqual(got, {('desk', 'abcd1234'), ('laptop', 'ffff0000')})
        self.assertEqual(features.hub_open('http://127.0.0.1:9/internal/open', timeout=0.5), set())

    def test_asks_the_hub_on_its_own_port(self):
        # A hub on SWITCHBOARD_HUB_PORT: the open list comes from that port, not 8132.
        code = ('import sys; sys.path.insert(0, "server"); import features\n'
                'seen = []\n'
                'def fake(url, timeout): seen.append(url); raise OSError("no hub")\n'
                'features.nodes_mod.direct_open = fake\n'
                'features.hub_open(); print(seen[0])')
        env = {k: v for k, v in os.environ.items() if k != 'SWITCHBOARD_HUB_URL'}
        env['SWITCHBOARD_HUB_PORT'] = '9000'
        out = subprocess.run([sys.executable, '-c', code], cwd=Path(__file__).resolve().parents[1], env=env,
                             capture_output=True, text=True, timeout=30)
        self.assertEqual(out.stdout.strip(), 'http://127.0.0.1:9000/internal/open', out.stderr)


if __name__ == '__main__':
    unittest.main()
