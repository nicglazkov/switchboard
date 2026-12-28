"""Who started a chat (features.Started): each way a chat comes to exist says "you" or "claude", the answer is kept
and follows the thread, the person can correct it, and with "Show all chats" off the chats Claude started are in no
list and no count."""
import json, sys, time, unittest
from pathlib import Path
from tempfile import mkdtemp
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import features, fleet, server  # noqa: E402
from tests.helpers import fresh_sb, hub_says, job_app, job_over  # noqa: E402
from tests.test_dispatch import CHILD, FROM, Box  # noqa: E402
from tests.test_server import MACH  # noqa: E402

A = 'a1' * 4 + '-1111-2222-3333-444444444444'
B = 'b2' * 4 + '-1111-2222-3333-444444444444'
C = 'c3' * 4 + '-1111-2222-3333-444444444444'


class Rows(Box):
    """Box, with more chats than the one a start made."""
    def __init__(self):
        super().__init__()
        self.more = []  # (machine, row)

    def __call__(self, target, req, timeout):
        r = super().__call__(target, req, timeout)
        if req['verb'] == 'list':
            name = 'desk' if target == 'me@x' else 'tower'
            r['sessions'] = r['sessions'] + [dict(row) for m, row in self.more if m == name]
        return r


class Base(unittest.TestCase):
    def make(self, state=None):
        self.now = [1_000_000.0]
        self.f, self.pushes = getattr(self, 'f', None) or Rows(), []
        self.state, cfg = state or Path(mkdtemp()), Path(mkdtemp())
        (cfg / 'caps.json').write_text(json.dumps({'desk': True, 'tower': True}))
        app = job_app(fleet.Fleet(MACH, self.f, clock=lambda: self.now[0]), state_dir=self.state, web_dir=self.state, sleep=lambda s: None, poll_every=0,
                      retry_waits=(0, 0), cfg_dir=cfg, pusher=lambda *a: self.pushes.append(a[:3]), clock=lambda: self.now[0])
        app._refresh_soon = lambda *a, **k: None
        hub_says(app.feat.reaper)  # not the hub that may run on this computer
        app.check_folder = lambda *a, **k: None
        app.fleet.poll()
        app.feat.dispatch._poll_soon = lambda name: app.fleet.poll_one(name)
        self.app = app
        return app

    def chat(self, sid, machine='desk', **kw):
        row = dict({'sid': sid, 'title': 'Chat ' + sid[:2], 'status': 'idle', 'ctx': 5, 'mtime': self.now[0] - 50,
                    'kind': 'interactive'}, **kw)
        self.f.more.append((machine, row))
        return row

    def rows(self, all=False):
        snap = self.app.sessions(all=all)
        return {s['sid']: s for m in snap['machines'] for s in m['sessions'] + (m.get('replaced') or [])}

    def by(self, sid):
        return self.rows(all=True)[sid]['started_by']

    def new(self, ua='', **kw):
        r = self.app.post('/api/new', dict({'machine': 'desk', 'folder': 'p', 'prompt': 'go'}, **kw), ua)
        self.assertTrue(job_over(self.app, r['job']), 'the start never finished')
        self.app.fleet.poll()
        return r

    def stored(self):
        return json.loads((self.state / 'started.json').read_text())


class StartPaths(Base):
    def test_an_app_start_is_yours(self):
        self.make()
        for ua in ('SwitchboardDesktop/0.9', 'SwitchboardApp/2', 'SwitchboardAndroid/2'):
            self.new(ua)
            self.assertEqual(self.by(CHILD), 'you', ua)
            self.assertEqual(self.stored()[f'desk/{CHILD}']['src'], 'job')
            self.app.feat.started.d.clear()

    def test_a_bare_api_call_is_claudes(self):
        self.make()
        self.new()
        self.assertEqual(self.by(CHILD), 'claude')
        self.assertEqual(self.stored()[f'desk/{CHILD}'], {'by': 'claude', 'src': 'job', 'at': self.now[0], 'why': 'api'})
        self.assertNotIn(CHILD, self.rows(), 'and it is not on the board')

    def test_by_in_the_body_says_it_outright(self):
        self.make()
        self.new(by='you')
        self.assertEqual(self.by(CHILD), 'you')
        self.app.feat.started.d.clear()
        self.new('SwitchboardApp/2', by='claude')
        self.assertEqual(self.by(CHILD), 'claude')
        with self.assertRaises(server.HttpError) as e:
            self.app.post('/api/new', {'machine': 'desk', 'folder': 'p', 'by': 'nobody'})
        self.assertEqual(e.exception.code, 400)

    def test_run_on_is_claudes(self):
        app = self.make()
        self.chat(FROM, 'tower')
        r = app.post('/api/dispatch', {'from': {'machine': 'tower', 'sid': FROM}, 'machine': 'desk', 'task': 'Build it.', 'folder': 'p'})
        for _ in range(300):
            with app.feat.dispatch.lock:
                if app.feat.dispatch.d[r['id']].get('sid'):
                    break
            time.sleep(0.01)
        app.fleet.poll()
        self.assertEqual(self.by(CHILD), 'claude')
        self.assertEqual(self.by(FROM), 'you', 'the chat that sent it is a terminal chat')
        app.post('/api/action', {'verb': 'adopt', 'machine': 'desk', 'sid': CHILD})
        self.assertEqual(self.by(CHILD), 'you', '"This is my chat now" makes it the person\'s')

    def test_a_terminal_chat_is_yours_and_sure_signs_say_claude(self):
        app = self.make()
        self.chat(A, launch={'flags': [], 'other': ['--allowed-tools'], 'from': 'ps'})
        self.chat(B, spawn='sdk', kind=None)
        self.chat(C, title='switchboard-wake', kind='background')
        app.fleet.poll()
        self.assertEqual((self.by(A), self.by(B), self.by(C)), ('you', 'claude', 'claude'))
        self.assertEqual(self.stored()[f'desk/{B}']['why'], 'sdk')
        self.assertEqual(self.stored()[f'desk/{A}']['src'], 'seen')

    def test_a_guess_of_you_yields_to_a_sure_sign_and_never_the_other_way(self):
        app = self.make()
        row = self.chat(A)
        app.fleet.poll()
        self.assertEqual(self.by(A), 'you')
        row['spawn'] = 'sdk'  # its helper was updated and now says so
        app.fleet.poll()
        self.assertEqual(self.by(A), 'claude')
        del row['spawn']
        app.fleet.poll()
        self.assertEqual(self.by(A), 'claude', 'decided once')

    def test_a_chat_appearing_while_claudes_start_is_on_its_way_is_held_back(self):
        app = self.make()
        with app.jobs_lock:
            app.jobs['s-000000000001'] = {'kind': 'start', 'machine': 'desk', 'state': 'queued', 'created': self.now[0],
                                          'plan': {'req': {'origin': 'web'}, 'by': 'claude'}}
        self.chat(A, started=self.now[0] + 2)
        self.chat(B, started=self.now[0] - 500)
        app.fleet.poll()
        self.assertNotIn(A, self.rows())
        self.assertIn(B, self.rows(), 'a chat from before the request is not its chat')
        self.assertNotIn(f'desk/{A}', app.feat.started.d, 'nothing is written down on that guess')
        with app.jobs_lock:
            app.jobs['s-000000000001']['state'] = 'error'
        self.assertEqual(self.by(A), 'you')

    def test_a_codex_chat_named_after_its_start_was_over_is_still_claudes(self):
        app, run = self.make(), 'ab' * 10
        with app.jobs_lock:
            app.jobs['s-000000000005'] = {'kind': 'start', 'machine': 'desk', 'state': 'done', 'bg_id': run, 'created': self.now[0],
                                          'finished': self.now[0], 'plan': {'req': {'origin': 'web'}, 'by': 'claude', 'tools': ['maps']}}
        row = self.chat('abababab-abab-abab-abab-000000000000', agent='codex', kind='background', bg_id=run)
        other = self.chat(B, agent='codex', kind='background', bg_id='cd' * 10)
        app.fleet.poll()
        app.feat.after_poll()
        self.assertEqual((self.by(row['sid']), self.by(B)), ('claude', 'you'))
        self.assertNotIn('sid', app.jobs['s-000000000005'], 'the stand-in is not its id')
        row['sid'] = A  # Codex has named it
        app.fleet.poll()
        self.assertEqual(self.by(A), 'claude', 'also before the next look at the jobs')
        app.feat.after_poll()
        self.assertEqual(app.jobs['s-000000000005']['sid'], A)
        self.assertEqual(self.stored()[f'desk/{A}']['by'], 'claude')
        self.assertEqual(app.feat.library.d['chats'][f'desk/{A}'], ['maps'])
        self.assertNotIn(A, self.rows())
        self.assertIn(other['sid'], self.rows())

    def test_late_codex_id_guards_and_backfills_dispatch_subs_activity_later_and_schedules(self):
        app, run = self.make(), 'ef' * 10
        stand_in = 'efefefef-efef-efef-efef-000000000000'
        jid_a, jid_b, jid_nom = 's-000000000006', 's-000000000007', 's-000000000008'
        with app.jobs_lock:
            # Two jobs sharing the same run on desk, plus a job without a machine.
            app.jobs[jid_a] = {'kind': 'start', 'machine': 'desk', 'state': 'done', 'bg_id': run, 'title': 'Nightly',
                               'created': self.now[0], 'finished': self.now[0],
                               'plan': {'req': {'origin': 'web'}, 'by': 'claude', 'parent': {'machine': 'desk', 'sid': B}}}
            app.jobs[jid_b] = {'kind': 'relaunch', 'machine': 'desk', 'state': 'done', 'bg_id': run,
                               'created': self.now[0] + 1, 'finished': self.now[0] + 1,
                               'plan': {'req': {'sid': B}}}
            app.jobs[jid_nom] = {'kind': 'start', 'machine': None, 'state': 'done', 'bg_id': run,
                                 'created': self.now[0], 'finished': self.now[0], 'plan': {'req': {'origin': 'web'}}}
        # Record an activity entry before sid is known.
        app.feat.activity.record_job(app.jobs[jid_a], jid=jid_a)
        self.assertIsNone(app.feat.activity.view()['items'][0].get('sid'))
        # Seed a waiting dispatch record with bg_id, a Later item, and a Schedule run without sid.
        with app.feat.dispatch.lock:
            app.feat.dispatch.d['d-111111111111'] = {
                'id': 'd-111111111111', 'job': jid_a, 'machine': 'desk', 'state': 'starting',
                'bg_id': run, 'launched': self.now[0], 'from': {'machine': 'desk', 'sid': B}, 'sub': True, 'created': self.now[0],
            }
        with app.feat.later.schedules.lock:
            app.feat.later.schedules.items.append({
                'id': 'sch-111111111111', 'name': 'Nightly', 'machine': 'desk', 'enabled': True,
                'plan': {'req': {'prompt': 'Check', 'agent': 'codex'}}, 'rule': {'kind': 'daily', 'hour': 9, 'minute': 0},
                'history': [{'id': 'r-1111111111', 'later': 'q-111111111111', 'state': 'started', 'at': self.now[0]}],
            })
        with app.feat.later.lock:
            app.feat.later.items.append({
                'id': 'q-111111111111', 'kind': 'start', 'machine': 'desk', 'state': 'started', 'job': jid_a, 'bg_id': run,
                'plan': {'req': {'prompt': 'Check', 'agent': 'codex'}}, 'when': {'kind': 'on'}, 'created': self.now[0],
                'schedule': {'id': 'sch-111111111111', 'run': 'r-1111111111'},
            })
        # Stand-in ID must NOT be grabbed by Dispatch._find or _late_ids.
        row = self.chat(stand_in, agent='codex', kind='background', bg_id=run)
        app.fleet.poll()
        task = app.feat.dispatch.d['d-111111111111']
        task['without'] = 10
        app.feat.dispatch._find(task, self.now[0])
        self.assertNotIn('without', task)
        self.assertIsNone(app.feat.dispatch.d['d-111111111111'].get('sid'))
        app.feat.after_poll()
        self.assertNotIn('sid', app.jobs[jid_a])
        # Ambiguous run (two different real SIDs for the same bg_id) must not assign either.
        clash_row = self.chat(C, agent='codex', kind='background', bg_id=run)
        row['sid'] = A
        app.fleet.poll()
        app.feat.after_poll()
        self.assertNotIn('sid', app.jobs[jid_a])
        task = app.feat.dispatch.d['d-111111111111']
        app.feat.dispatch._find(task, self.now[0])
        self.assertIsNone(task.get('sid'))
        conflict = task['note']
        self.assertFalse(features._codex_id_moves(app.fleet.snapshot()['machines']))
        # Once unambiguous, both desk jobs get the real sid; machine=None does not; all consumers backfill.
        self.f.more.remove(('desk', clash_row))
        app.fleet.poll()
        app.feat.after_poll()
        self.assertEqual(app.jobs[jid_a]['sid'], A)
        self.assertEqual(app.jobs[jid_b]['sid'], A)
        self.assertNotIn('sid', app.jobs[jid_nom])
        self.assertEqual(app.feat.dispatch.d['d-111111111111'].get('sid'), A)
        self.assertNotEqual(task.get('note'), conflict)
        self.assertIn(f'desk/{A}', app.feat.subs.links)
        act = app.feat.activity.view()['items'][0]
        self.assertEqual((act.get('sid'), act.get('url')), (A, f'/s/desk/{A}'))
        later_it = next(x for x in app.feat.later.items if x['id'] == 'q-111111111111')
        self.assertEqual(later_it.get('sid'), A)
        sch = app.feat.later.schedules.items[-1]
        self.assertEqual(sch.get('active_chat'), {'machine': 'desk', 'sid': A})
        self.assertEqual(sch['history'][-1].get('sid'), A)

        # Restart after jobs.json, then after later.json. Neither needs a new start.
        later_it.pop('sid')
        for _ in range(2):
            sch.pop('active_chat')
            sch['active_later'] = later_it['id']
            sch['history'][-1].pop('sid')
            app.feat.later.schedules.tick()
            self.assertEqual(later_it.get('sid'), A)
            self.assertNotIn('active_later', sch)
            self.assertEqual(sch.get('active_chat'), {'machine': 'desk', 'sid': A})
            self.assertEqual(sch['history'][-1].get('sid'), A)
            self.assertEqual(len(sch['history']), 1)

    def test_start_jobs_on_record_from_before_say_it_too(self):
        app = self.make()
        with app.jobs_lock:
            app.jobs['s-000000000002'] = {'kind': 'start', 'machine': 'desk', 'state': 'done', 'sid': A, 'created': 1.0,
                                          'plan': {'req': {'origin': 'web'}}}
            app.jobs['s-000000000003'] = {'kind': 'start', 'machine': 'desk', 'state': 'done', 'sid': B, 'created': 1.0,
                                          'plan': {'req': {'origin': 'iPhone'}}}
            app.jobs['s-000000000004'] = {'kind': 'start', 'machine': 'desk', 'state': 'done', 'sid': C, 'created': 1.0,
                                          'plan': {'req': {}}}
        app.feat.started.backfill()
        d = app.feat.started.d
        self.assertEqual((d[f'desk/{A}']['by'], d[f'desk/{B}']['by']), ('claude', 'you'))
        self.assertNotIn(f'desk/{C}', d, 'a start that names no origin (a new tool) says nothing')


class Kept(Base):
    def test_it_outlives_a_restart(self):
        self.make()
        self.new()
        self.chat(A)
        self.app.fleet.poll()
        self.by(A)
        again = self.make(self.state)
        self.assertEqual(again.feat.started.d[f'desk/{CHILD}']['by'], 'claude')
        self.assertEqual((self.by(CHILD), self.by(A)), ('claude', 'you'))

    def test_start_fresh_resume_and_continue_keep_the_first_chats_answer(self):
        app = self.make()
        self.new()
        self.chat(A, title='Part two')
        self.chat(B, 'tower', title='Moved')
        self.chat(C, title='Holiday plans')
        app.fleet.poll()
        self.assertEqual(self.by(A), 'you', 'before anything links them')
        app.feat.threads.record(f'desk/{A}', f'desk/{CHILD}', 'fresh')
        app.feat.threads.record(f'tower/{B}', f'desk/{A}', 'continued')
        self.assertEqual((self.by(A), self.by(B), self.by(C)), ('claude', 'claude', 'you'))
        self.assertEqual(self.stored()[f'tower/{B}'], {'by': 'claude', 'src': 'thread', 'at': self.now[0]})
        # the links are forgotten one day: the answer stays with each chat
        (self.state / 'threads.json').unlink()
        app.feat.threads._version += 1
        self.assertEqual((self.by(A), self.by(B)), ('claude', 'claude'))

    def test_continue_on_keeps_your_chat_yours(self):
        app = self.make()
        self.chat(A)
        self.chat(B, 'tower', spawn=None, kind='background')
        app.fleet.poll()
        app.feat.threads.record(f'tower/{B}', f'desk/{A}', 'continued')
        self.assertEqual((self.by(A), self.by(B)), ('you', 'you'))

    def test_a_same_topic_guess_carries_nothing(self):
        app = self.make()
        self.chat(A, spawn='sdk', title='Nightly report', started=10.0, cwd='/p', kind=None, status=None)
        self.chat(B, title='Nightly report', started=self.now[0] - 60, cwd='/p')
        app.fleet.poll()
        self.assertEqual((self.by(A), self.by(B)), ('claude', 'you'))


class Mark(Base):
    def test_mark_corrects_a_wrong_guess_and_the_thread_follows(self):
        app = self.make()
        self.chat(A)
        self.chat(B)
        app.fleet.poll()
        self.rows()
        app.feat.threads.record(f'desk/{B}', f'desk/{A}', 'resumed')
        r = app.post('/api/action', {'verb': 'mark', 'machine': 'desk', 'sid': B, 'by': 'claude'})
        self.assertEqual(r, {'ok': True, 'started_by': 'claude'})
        self.assertEqual((self.by(A), self.by(B)), ('claude', 'claude'))
        self.assertEqual(self.stored()[f'desk/{B}']['src'], 'mark')
        app.post('/api/action', {'verb': 'mark', 'machine': 'desk', 'sid': B, 'by': 'you'})
        self.assertEqual((self.by(A), self.by(B)), ('you', 'you'))
        self.assertIn(B, self.rows())

    def test_mark_beats_what_the_start_said(self):
        app = self.make()
        self.new()
        app.post('/api/action', {'verb': 'mark', 'machine': 'desk', 'sid': CHILD, 'by': 'you'})
        self.assertEqual(self.by(CHILD), 'you')
        app.feat.started.put(f'desk/{CHILD}', 'claude', 'seen')
        self.assertEqual(self.by(CHILD), 'you', 'a guess never replaces it')

    def test_mark_takes_only_you_or_claude(self):
        app = self.make()
        self.chat(A)
        app.fleet.poll()
        for bad in (None, 'me', True, 3):
            with self.assertRaises(server.HttpError) as e:
                app.post('/api/action', {'verb': 'mark', 'machine': 'desk', 'sid': A, 'by': bad})
            self.assertEqual(e.exception.code, 400)
        with self.assertRaises(server.HttpError):
            app.post('/api/action', {'verb': 'mark', 'machine': 'desk', 'sid': 'nope', 'by': 'you'})


class Hidden(Base):
    def both(self):
        app = self.make()
        self.chat(A, status='busy', kind='background', bg_id='bg1', mtime=self.now[0])
        self.chat(B, status='busy', kind='background', bg_id='bg2', mtime=self.now[0], spawn='sdk')
        app.fleet.poll()
        return app

    def test_the_setting_is_off_at_first_and_is_kept_on_the_server(self):
        app = self.both()
        self.assertIs(app.sessions()['prefs']['show_all_chats'], False)
        self.assertIs(app.get('/api/prefs')['show_all_chats'], False)
        self.assertEqual(sorted(self.rows()), [A])
        app.post('/api/prefs', {'show_all_chats': True})
        self.assertIs(app.sessions()['prefs']['show_all_chats'], True)
        self.assertEqual(sorted(self.rows()), sorted([A, B]))
        self.assertIs(self.make(self.state).get('/api/prefs')['show_all_chats'], True)
        with self.assertRaises(server.HttpError):
            app.post('/api/prefs', {'show_all_chats': 'yes'})

    def test_hidden_chats_are_in_no_count(self):
        app = self.both()
        sm = app.sessions()['summary']
        self.assertEqual((sm['sessions'], sm['running']), (1, 1))
        self.assertEqual(app.get('/api/summary')['running'], 1)
        self.assertEqual([m['running'] for m in sm['machine_list']], [1, 0])
        app.post('/api/prefs', {'show_all_chats': True})
        sm = app.sessions()['summary']
        self.assertEqual((sm['sessions'], sm['running']), (2, 2))

    def test_all_asks_for_every_chat_whatever_the_setting(self):
        app = self.both()
        got = app.get('/api/sessions', {'all': ['1']})
        self.assertEqual(sorted(s['sid'] for m in got['machines'] for s in m['sessions']), sorted([A, B]))
        self.assertEqual({s['sid']: s['started_by'] for m in got['machines'] for s in m['sessions']}, {A: 'you', B: 'claude'})
        self.assertIs(got['prefs']['show_all_chats'], False)

    def test_one_that_waits_at_a_prompt_surfaces_and_goes_again(self):
        app = self.both()
        row = next(r for _, r in self.f.more if r['sid'] == B)
        row.update(status='waiting')
        app.fleet.poll()
        self.assertEqual(self.rows()[B]['started_by'], 'claude')
        self.assertEqual(app.sessions()['summary']['note']['sid'], B, 'and the top line says it needs you')
        row.update(status='idle', state='blocked')  # its turn is over with a question at the end: not the person's
        app.fleet.poll()
        self.assertNotIn(B, self.rows())
        self.assertNotEqual((app.sessions()['summary']['note'] or {}).get('sid'), B)

    def test_a_held_message_surfaces_it_too(self):
        app = self.both()
        self.assertNotIn(B, self.rows())
        app.guard.held_set[('desk', B)] = time.time()
        self.assertIn(B, self.rows())
        self.assertEqual(app.sessions()['summary']['sessions'], 2, 'and it counts while it is there')

    def test_the_cleanup_card_and_its_notification_leave_them_out(self):
        app = self.make()
        old = self.now[0] - 100 * 3600
        for sid, extra in ((A, {}), (B, {'spawn': 'sdk'})):
            self.chat(sid, status='idle', kind='background', bg_id='bg' + sid[:2], mtime=old, active=old, mb=300, **extra)
        app.fleet.poll()
        self.assertEqual([d['sid'] for d in app.sessions()['cleanup']['items']], [A])
        self.assertEqual([d['sid'] for d in app.get('/api/cleanup')['items']], [A])
        self.assertEqual(sorted(d['sid'] for d in app.sessions(all=True)['cleanup']['items']), sorted([A, B]))
        app.feat.reaper._log({'at': self.now[0], 'machine': 'desk', 'sid': B, 'reason': 'idle', 'title': 'x', 'by': 'auto'})
        self.assertEqual(app.get('/api/cleanup')['stopped'], [], 'nor in what was put to sleep today')

    def test_no_notification_for_a_start_claude_made(self):
        grace = server.WATCH_GRACE
        self.addCleanup(setattr, server, 'WATCH_GRACE', grace)
        server.WATCH_GRACE = -1  # nobody is looking at the job, so a finished one is said by notification
        self.make()
        self.new()
        self.assertEqual(self.pushes, [])
        self.app.post('/api/prefs', {'show_all_chats': True, 'notify': {'jobs': True}})
        self.app.feat.started.d.clear()
        self.new()
        time.sleep(0.3)  # the push would follow the record on the job's thread
        self.assertEqual(self.pushes, [], 'nor with every chat shown: chats working together send no alerts (#965)')

    def test_history_and_the_link_picker_leave_them_out(self):
        app = self.both()
        app.feat.after_poll()  # what the server does after every poll: each chat's answer is written down
        self.assertEqual(sorted(r['sid'] for r in app.feat.browse.query({})['rows']), [A])
        self.assertEqual([c['sid'] for c in app.get('/api/chats')['chats']], [A])
        app.post('/api/prefs', {'show_all_chats': True})
        self.assertEqual(sorted(r['sid'] for r in app.feat.browse.query({})['rows']), sorted([A, B]))

    def test_replaced_rows_go_with_them(self):
        app = self.make()
        self.f.extra = {'replaced': [{'sid': C, 'title': 'old', 'how': 'fresh', 'by': {'sid': B}, 'active': 5.0, 'mtime': 5.0,
                                      'spawn': 'sdk'}]}
        self.chat(B, spawn='sdk')
        app.fleet.poll()
        desk = app.sessions()['machines'][0]
        self.assertEqual((desk['sessions'], desk['replaced']), ([], []))
        desk = app.sessions(all=True)['machines'][0]
        self.assertEqual([r['started_by'] for r in desk['replaced']], ['claude'])


class Helper(unittest.TestCase):
    """What the helper reports about a chat nobody started by hand (sb.spawned_how)."""
    def setUp(self):
        self.sb = fresh_sb(mkdtemp())

    def test_headless_runs_and_the_wake_chat_say_so(self):
        sb = self.sb
        self.assertEqual(sb.spawned_how({'entrypoint': 'sdk-cli'}), 'sdk')
        self.assertEqual(sb.spawned_how({'entrypoint': 'sdk-py', 'cwd': '/home/you/p'}), 'sdk')
        self.assertEqual(sb.spawned_how({'entrypoint': 'cli'}, 'switchboard-wake'), 'wake')
        self.assertEqual(sb.spawned_how({'entrypoint': 'cli', 'cwd': str(sb.SB_HOME / 'wake')}, 'x'), 'wake')

    def test_a_persons_chat_says_nothing(self):
        sb = self.sb
        for c in ({'entrypoint': 'cli', 'cwd': '/home/you/p'}, {}, {'entrypoint': None, 'cwd': str(sb.SB_HOME)},
                  {'entrypoint': 'claude-desktop'}):
            self.assertIsNone(sb.spawned_how(c, 'Fix the build'))


if __name__ == '__main__':
    unittest.main()
