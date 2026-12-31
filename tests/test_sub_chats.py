"""Sub-chats (#627): a chat, or a person, starts chats that belong to another chat."""
import json, os, tempfile, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock
ROOT = Path(__file__).resolve().parents[1]
if not all((ROOT / f).is_file() for f in ('agent/sb.py', 'server/server.py', 'server/subchats.py',
                                        'server/features.py', 'server/fleet.py', 'server/notes.py')):
    raise unittest.SkipTest('Sub-chat sources are missing')

from tests.helpers import fresh_sb, until
from tests.test_dispatch import CHILD, FROM, Box  # noqa: E402  (which puts server/ on the path)
from tests.test_server import MACH  # noqa: E402
import features, fleet, notes, server, subchats  # noqa: E402

APP = 'SwitchboardDesktop/1'
OTHER = 'bb' * 4 + '-1111-2222-3333-444444444444'
FEATURES = ['flags', 'accounts', 'codex', 'antigravity', 'any_name', 'busy', 'start_id', 'answer', 'relaunch', 'acp_report', 'chat_rules', 'sub_chats', 'sub_free']
SILK = {'id': 'silk', 'name': 'Silk', 'agent': 'claude', 'auth': 'api_key', 'metered': True, 'models': [{'id': 'kimi-k3'}, {'id': 'glm-6'}],
        'endpoint': {'preset': 'silk', 'base_url': 'https://192.0.2.9', 'models': {'opus': 'kimi-k3', 'haiku': 'glm-6'}}}
PERMS = ['acceptEdits', 'auto', 'bypassPermissions', 'manual', 'dontAsk', 'plan']


def chat(sid=FROM, perm=None, **kw):
    """A chat a person started, as its computer lists it."""
    flags = [['--permission-mode', perm]] if perm else []
    return dict({'sid': sid, 'title': 'Ship the widget', 'status': 'busy', 'ctx': 9000, 'cold': False, 'mtime': time.time(), 'kind': 'background',
                 'folder': 'switchboard', 'cwd': '/w/switchboard', 'account': 'default', 'launch': {'flags': flags}, 'now': {'perm': perm}}, **kw)


class Three(Box):
    """Two computers whose chats the test lists itself. Every start makes a chat of its own."""
    def __init__(self):
        super().__init__()
        self.rows, self.n, self.fate, self.features = {'desk': [chat()], 'tower': []}, 0, {}, list(FEATURES)
        self.accounts = [{'id': 'openai', 'name': 'Work', 'agent': 'codex', 'signed_in': True, 'models': [{'id': 'gpt-5.5-codex'}]}]
        self.reports, self.started, self.agy, self.setup = {}, {}, {}, {}
        self.lifts = ([], '')  # what the person's own Antigravity settings allow (agy_lifts)
        self.box, self.work = [{'delivery': 'sent'}], {}  # what typing into a chat answers, in turn; what runs in one
        self.rules, self.there, self.outside = [], None, set()  # the parent's rules, those of another place (None: the same), folders outside

    def __call__(self, target, req, timeout):
        name, v = 'desk' if target == 'me@x' else 'tower', req['verb']
        if name in self.down:
            raise OSError('No route to host')
        with self.lock:
            self.calls.append((name, req))
        if v == 'list':
            return {'ok': True, 'sessions': [dict(r) for r in self.rows[name]], 'limits': None, 'launcher': {'alive': True}, 'features': self.features,
                    'models': {'perms': PERMS, 'aliases': ['opus', 'sonnet']}, 'accounts': self.accounts, 'agent_setup': self.setup.get(name),
                    'antigravity': dict({'state': 'ok', 'version': '1.6.4', 'need': '1.5.28', 'signed_in': True}, **self.agy.get(name, {}))}
        if v in ('start', 'resume', 'say', 'relaunch'):
            job = req.get('job') or os.urandom(6).hex()
            with self.lock:
                self.started.setdefault(job, (name, req))
            return {'ok': True, 'job': job}
        if v == 'job':
            if self.fate.get('job'):
                return dict({'ok': True}, **self.fate['job'])
            _, r = self.started.get(req['id']) or (name, {'verb': 'start'})
            if r['verb'] != 'start':
                sid = r['sid']
                self.chat(sid).update(status='busy')
            elif 'made' in r:
                sid = r['made']
            else:
                with self.lock:
                    self.n += 1
                    sid = r['made'] = f'{self.n:08x}' + CHILD[8:]
                    self.rows[name].append(chat(sid, title=r.get('name'), started=time.time(), agent=r.get('agent') or 'claude',
                                                launch={'flags': r.get('flags') or []}, folder=r.get('folder'), flags=dict(r.get('codex') or {}),
                                                now=dict(r.get('codex') or {}, perm=next((f[1] for f in r.get('flags') or [] if len(f) > 1), None))))
            return {'ok': True, 'state': 'done', 'sid': sid, 'name': 'x'}
        if v == 'chat_rules' and req['agent'] == 'antigravity':
            if self.lifts is None:
                return {'ok': False, 'error': 'unknown agent'}
            return {'ok': True, 'unread': False, 'rules': [{'text': x, 'key': x} for x in self.lifts[0]], 'inside': None, 'lifts': self.lifts[1]}
        if v == 'chat_rules':
            rules = self.there if 'folder' in req and self.there is not None else self.rules
            return {'ok': True, 'unread': rules == 'unread', 'rules': [] if rules == 'unread' else [{'text': x, 'key': x} for x in rules],
                    'inside': req['look'] not in self.outside if req.get('look') else None}
        if v == 'asks':
            return {'ok': True, 'sid': req['sid'], 'asks': [], 'can': False, 'why': None, 'past': []}
        if v == 'busy':
            return dict({'ok': True, 'live': False, 'summary': ''}, **self.work.get(req['sid'], {}))
        if v == 'busy_send':
            said = self.box.pop(0) if len(self.box) > 1 else self.box[0]
            return dict({'ok': True}, **said)
        if v == 'report':
            return dict({'ok': True, 'text': '', 'at': None}, **self.reports.get(req['sid'], {}))
        return {'ok': True}

    def chat(self, sid):
        return next(r for rows in self.rows.values() for r in rows if r['sid'] == sid)


class Base(unittest.TestCase):
    def make(self, f=None, state=None, clock=time.time, agy=True):
        self.f, self.state, self.pushes = f or Three(), state or Path(mkdtemp()), []
        app = server.App(fleet.Fleet(MACH, self.f), state_dir=self.state, web_dir=self.state, sleep=lambda s: None, poll_every=0,
                         retry_waits=(0, 0), cfg_dir=Path(mkdtemp()), pusher=lambda *a: self.pushes.append(a), clock=clock)
        app.fleet.clock = clock
        app._refresh_soon = lambda *a, **k: None
        app._poll_soon = lambda *a, **k: None
        app.post('/api/prefs', {'antigravity': agy})
        app.fleet.poll()
        app.fleet.poll()
        app.feat.dispatch._poll_soon = lambda name: app.fleet.poll_one(name)
        self.app = app
        return app

    def start(self, sid=FROM, at='desk', **kw):
        return self.app.post('/api/subchats', dict({'from': {'machine': at, 'sid': sid}, 'task': 'Review the diff.'}, **kw))

    def tell(self, did, text='And the tests?', sid=FROM, **kw):
        return self.app.post(f'/api/subchats/{did}/tell', dict({'from': {'machine': 'desk', 'sid': sid}, 'text': text}, **kw))

    def check(self, did, sid=FROM, machine='desk'):
        return self.app.get(f'/api/dispatch/{did}', {'machine': [machine], 'sid': [sid]})

    def until(self, did, want, sid=FROM, machine='desk'):
        for _ in range(500):
            r = self.check(did, sid=sid, machine=machine)
            if r['state'] == want:
                return r
            time.sleep(0.01)
        self.fail(f'stuck at {r}')

    def child(self, **kw):
        """A sub-chat that runs: (its id, its chat)."""
        did = self.start(**kw)['id']
        return did, self.until(did, 'working', sid=kw.get('sid', FROM), machine=kw.get('at', 'desk'))['sid']

    def reports(self, did, sid, text, at=100.0):
        self.f.chat(sid).update(status='idle', ctx=9000)
        self.f.reports[sid] = {'text': text, 'at': at}
        self.app.fleet.poll()

    def no(self, code, call, *a, **kw):
        with self.assertRaises(server.HttpError) as e:
            call(*a, **kw)
        self.assertEqual(e.exception.code, code, str(e.exception))
        return str(e.exception)

    def wait_job(self, jid):
        until(lambda: self.app.jobs[jid]['state'] in ('done', 'error'))
        self.assertEqual(self.app.jobs[jid]['state'], 'done', self.app.jobs[jid])
        until(lambda: self.app.feat.subs.links)

    def starts(self):
        return [r for _, r in self.f.verbs('start')]

    def asks(self, sid=FROM):
        return self.app.get(f'/api/asks/desk/{sid}')['asks']

    def answer(self, pick, sid=FROM, **kw):
        q = (self.asks(sid) or [{}])[0].get('id')
        return self.app.post('/api/answer', dict({'machine': 'desk', 'sid': sid, 'id': q, 'choice': 'answer', 'answers': [{'pick': [pick]}]}, **kw), APP)

    def listed(self, sid):
        self.app.fleet.poll()
        return next((s for m in self.app.sessions()['machines'] for s in m['sessions'] if s['sid'] == sid), None)


class StartTest(Base):
    def test_failed_reservation_prevents_subchat_start(self):
        dispatch = self.make().feat.dispatch
        with mock.patch.object(dispatch.mem, 'save', side_effect=OSError()):
            self.no(503, self.start)
        self.assertFalse(dispatch.d)
        self.assertFalse(self.starts())

    def test_distinct_computers_keep_separate_launches(self):
        self.make()
        subs = self.app.feat.subs
        subs.lost = {m: dict(machine=m, out=1, over=2) for m in ('desk', 'tower')}
        with mock.patch.object(subchats, 'LOST_KEEP', 1):
            subs._save_lost()
        self.assertEqual(set(subs.lost), {'desk', 'tower'})

    def test_lost_job_requires_a_definite_answer(self):
        self.make()
        subs = self.app.feat.subs
        with mock.patch.object(self.app, '_call', side_effect=server.HttpError(502, 'link: unknown job')):
            self.assertEqual(subs._ask_one(dict(machine='desk', job='job', out=1), 2), {})

    def test_a_chat_starts_one_and_both_rows_say_so(self):
        self.make()
        r = self.start(name='Second look')
        self.assertEqual((r['machine'], r['agent'], r['folder'], r['shares_folder']), ('desk', 'claude', 'switchboard', True))
        self.assertIn('same folder', r['note'])
        w = self.until(r['id'], 'working')
        req = self.starts()[0]
        self.assertEqual((req['name'], req['folder']), ('Second look', 'switchboard'))
        self.assertIn('The user did not type it', req['prompt'])
        row, up = self.listed(w['sid']), self.listed(FROM)
        self.assertEqual((row['started_by'], row['parent']), ('chat', {'machine': 'desk', 'sid': FROM, 'title': 'Ship the widget'}))
        self.assertNotIn('sent', row)
        self.assertEqual((up['started_by'], up['subs']), ('you', {'total': 1, 'working': 1, 'asking': 0}))
        self.reports(r['id'], w['sid'], 'All good.')
        d = self.until(r['id'], 'done')
        self.assertEqual((d['report'], d['sub']), ('All good.', True))
        self.assertEqual(self.pushes, [])

    def test_a_task_that_would_run_as_a_command_gets_words_in_front(self):
        for task, first in (('!pwd', 'Your task: !pwd\n\n'), (' \x1b!pwd', 'Your task: \x1b!pwd\n\n'), ('Look !now', 'Look !now\n\n')):
            for agent in ('claude', 'codex'):
                self.make()
                self.until(self.start(task=task, agent=agent)['id'], 'working')
                self.assertTrue(self.starts()[-1]['prompt'].startswith(first), (agent, task))

    def test_the_link_outlives_a_restart(self):
        self.make()
        did, sid = self.child()
        self.make(self.f, self.state)
        self.assertEqual(self.listed(sid)['parent']['sid'], FROM)
        self.assertEqual(self.check(did)['state'], 'working')

    def test_auto_for_a_codex_sub_chat_keeps_the_account(self):
        app = self.make()
        with mock.patch.object(app.feat.auto, 'route', return_value={'machine': 'desk'}) as route:
            c = self.start(machine='auto', account='openai', agent='codex')
            self.until(c['id'], 'working')
            self.assertEqual(route.call_args.kwargs['account'], 'openai')
        self.assertEqual([r['account'] for r in self.starts()], ['openai'])

    def test_codex_and_antigravity(self):
        self.make()
        c = self.start(agent='codex', model='gpt-5.5-codex')
        self.until(c['id'], 'working')
        a = self.start(agent='antigravity')
        self.until(a['id'], 'working')
        codex, agy = self.starts()
        self.assertEqual((codex['agent'], codex['codex'], codex.get('sub')),
                         ('codex', {'approval': 'never', 'sandbox': 'danger-full-access', 'model': 'gpt-5.5-codex'}, True))
        self.assertEqual((agy['agent'], agy['folder'], agy.get('sub')), ('antigravity', 'switchboard', True))
        self.assertNotIn('asks', agy)
        self.assertEqual(self.listed(FROM)['subs']['total'], 2)
        self.assertIn('antigravity', self.no(400, self.start, agent='gemini'))

    def test_the_newer_ones_only_where_the_helper_knows_them(self):
        app = self.make()
        for n, agent in enumerate(('opencode', 'copilot')):
            self.assertIn('turned off', self.no(409, self.start, agent=agent))
            app.post('/api/prefs', {agent: True})
            self.assertIn('Update Switchboard on', self.no(409, self.start, agent=agent))
            self.assertEqual(len(self.starts()), n)
            self.f.features = FEATURES + [agent]
            app.fleet.poll()
            self.child(agent=agent)
            self.assertEqual([(r['agent'], r.get('sub'), r.get('asks')) for r in self.starts()][n:], [(agent, True, None)])
        # with sub_ask on, they start with asks=True
        app.post('/api/prefs', {'sub_ask': True}, APP)
        self.child(agent='copilot', name='Asking')
        self.assertEqual((self.starts()[-1]['agent'], self.starts()[-1].get('asks')), ('copilot', True))

    def test_antigravity_only_where_it_is_on_and_can_sign_in(self):
        self.make(agy=False)
        self.assertIn('turned off', self.no(409, self.start, agent='antigravity'))
        self.make()
        self.f.agy['tower'] = {'state': 'signed_out', 'can_sign_in': False}  # Windows without the Switchboard node (#603)
        self.app.fleet.poll()
        self.assertIn("Windows doesn't let", self.no(409, self.start, agent='antigravity', machine='tower'))
        self.assertEqual(self.starts(), [])

    def test_a_program_that_macos_may_ask_about_is_not_started(self):
        self.make()
        self.f.features = FEATURES + ['codex_windows']  # (tower runs Windows)
        self.app.fleet.poll()
        held = {'here': True, 'held': True, 'version': None, 'update': None}
        self.f.setup['tower'], self.f.agy['tower'] = {'claude': held, 'codex': held}, {'state': 'unknown', 'held': True}
        self.app.fleet.poll()
        for agent, cmd in (('claude', 'claude'), ('codex', 'codex'), ('antigravity', 'agy')):
            why = self.no(409, self.start, agent=agent, machine='tower')
            self.assertIn('Nothing was started. Somebody has to allow it on ', why)
            self.assertIn(f'open Terminal on that Mac, run {cmd} once and choose Open', why)
        self.assertEqual((self.starts(), self.asks()), ([], []))  # and the person isn't asked about it first
        self.start(agent='codex')  # it runs on the chat's own computer
        self.f.setup['tower'] = {'codex': dict(held, held=False, version='0.150.0')}
        self.app.fleet.poll()
        self.start(agent='codex', machine='tower')

    def test_a_yes_to_one_that_macos_may_ask_about_starts_nothing(self):
        self.make()
        self.app.post('/api/prefs', {'sub_ask': True}, APP)
        self.f.rules = ['Read(.env)']
        did = self.start(agent='codex')['id']
        self.f.setup['desk'] = {'codex': {'here': True, 'held': True, 'version': None, 'update': None}}
        self.app.fleet.poll()
        self.assertIn('run codex once and choose Open', self.answer(0)['note'])
        self.assertIn('run codex once and choose Open', str(self.check(did)))
        self.assertEqual(self.starts(), [])

    def test_what_is_refused_says_why(self):
        self.make()
        for code, words, kw in ((400, 'empty', {'task': ' '}), (400, 'no computer', {'machine': 'nas'}), (400, 'model', {'model': 'x y'}),
                                (400, 'account', {'account': 'nobody'}), (400, 'characters', {'name': 'a' * 65}), (400, 'folder must be', {'folder': 5})):
            self.assertIn(words, self.no(code, self.start, **kw))
        self.f.down.add('tower')
        for _ in range(5):
            self.app.fleet.poll()
        self.assertIn('nothing was started', self.no(409, self.start, machine='tower'))
        self.f.rows['desk'][0]['folder'] = None
        self.app.fleet.poll()
        self.assertIn('which folder', self.no(400, self.start))
        self.assertEqual(self.starts(), [])

    def test_another_computer_uses_the_folder_with_the_same_name(self):
        app = self.make()
        with mock.patch.object(app.feat.auto, 'caps', lambda n: {'repos': ['work/Switchboard']}):
            r = self.start(machine='tower')
            self.assertNotEqual(r.get('state'), 'waiting', 'starts without asking by default')
            self.assertEqual(r['folder'], 'work/Switchboard')
            app.post('/api/prefs', {'sub_ask': True}, APP)
            self.assertEqual(self.start(machine='tower', name='Ask').get('state'), 'waiting')
            self.assertIn('work/Switchboard on Tower', self.asks()[0]['questions'][0]['question'])
            self.answer(0)
            r2 = self.start(machine='tower', name='Ask')
        self.assertEqual(r2['folder'], 'work/Switchboard')

    @mock.patch.object(subchats, 'WORK_MAX', 5)
    @mock.patch.object(subchats, 'COMPUTER_MAX', 5)
    def test_five_work_at_a_time_and_a_persons_do_not_count(self):
        app = self.make()
        self.wait_job(app.post('/api/new', {'machine': 'desk', 'folder': 'p', 'prompt': 'hi', 'parent': {'machine': 'desk', 'sid': FROM}}, APP)['job'])
        old = [self.child(name=f'o{i}') for i in range(5)]
        self.assertIn('5 chats', self.no(409, self.start, name='n6'))
        self.assertEqual(self.listed(FROM)['subs']['total'], 6)
        for did, sid in old:
            self.reports(did, sid, 'Done.')
            self.until(did, 'done')
        for i in range(5):  # the quiet ones don't count
            self.child(name=f'n{i}')
        self.assertIn('5 chats', self.no(409, self.tell, old[0][0]))  # until one would be woken
        self.assertEqual(self.f.verbs('resume'), [])
        did, sid = next((k, r['sid']) for k, r in app.feat.dispatch.d.items() if r['name'] == 'n0')
        self.reports(did, sid, 'Done.')
        self.until(did, 'done')
        self.assertEqual(self.tell(old[0][0])['state'], 'working')


class BurstTest(Base):
    def test_five_starts_share_the_slow_probe_and_recover_lost_answers(self):
        import threading
        from concurrent.futures import Future, ThreadPoolExecutor
        import nodes

        # Hold only the first folder read until the other four requests have joined it.
        joined = threading.Barrier(5, timeout=10)

        class Read(Future):
            def result(self, timeout=None):
                joined.wait()
                return super().result(timeout)

        class Slow(Three):
            probes = 0
            lost = False
            def __call__(self, target, req, timeout):
                if req['verb'] == 'folder_check':
                    self.probes += 1
                    if self.probes == 1:
                        joined.wait()
                        return nodes.transport('node:desk', req, timeout)
                result = super().__call__(target, req, timeout)
                if req['verb'] == 'start':
                    with self.lock:
                        if not self.lost:
                            self.lost = True
                            return nodes.transport('node:desk', req, timeout)
                return result

        f = Slow()
        f.features.append('places')
        self.make(f)
        timed = dict(ok=False, error="sb.py didn't answer in 20 s")
        with mock.patch.object(nodes, 'hub_call', return_value=timed), mock.patch.object(subchats, 'Future', Read):
            with ThreadPoolExecutor(5) as pool:
                rows = list(pool.map(lambda i: self.start(task=f'Review part {i}', machine='desk', folder='switchboard'), range(5)))
            ids = {r['id'] for r in rows}
            self.assertEqual(len(ids), 5)
            self.assertEqual(len({self.until(d, 'working')['sid'] for d in ids}), 5)
        self.assertEqual((f.probes, len(self.starts())), (1, 5))
        self.assertTrue(any(req.get('drop') for _, req in f.verbs('job')))

    def test_repeat_after_folder_becomes_unavailable_returns_original_id(self):
        f = Three()
        f.features.append('places')
        app = self.make(f)
        first, _ = self.child(folder='switchboard')
        with mock.patch.object(app.feat.subs, '_check_folder_exists', side_effect=server.HttpError(400, 'gone')):
            self.assertEqual(self.start(folder='switchboard')['id'], first)
        self.assertEqual(len(self.starts()), 1)

    def test_inherited_folder_is_checked_at_launch_without_a_second_process(self):
        f = Three()
        f.features.append('places')
        self.make(f)
        self.child()
        self.assertEqual(f.verbs('folder_check'), [])
        self.assertEqual(self.starts()[0]['folder'], 'switchboard')

    def test_finishing_starts_use_the_shared_board_refresh(self):
        app = self.make()
        app._poll_soon = mock.Mock()
        app._refresh_soon = mock.Mock()
        self.child(task='First')
        self.child(task='Second')
        until(lambda: app._poll_soon.call_args_list.count(mock.call('desk', 0.5)) >= 2)
        self.assertNotIn(mock.call('desk', 0.5), app._refresh_soon.call_args_list)

    def test_one_read_for_a_hundred_watched_starts(self):
        app = self.make()
        tickets = [f'{i:012x}' for i in range(100)]
        app._start_polls = {('desk', t): None for t in tickets}
        app._start_polls['tower', tickets[0]] = None
        def read(name, req, timeout):
            self.assertEqual(name, 'desk')
            self.assertNotIn('drop', req)
            return dict(ok=True, state='done', sid=req['id'],
                        also={k: dict(ok=True, state='done', sid=k) for k in req.get('also', [])})
        with mock.patch.object(app, '_call', side_effect=read) as call:
            self.assertEqual([app._read_start('desk', t)[0]['sid'] for t in tickets], tickets)
            self.assertEqual(call.call_count, 1)
            self.assertIsNone(app._start_polls['tower', tickets[0]])
        with mock.patch.object(app, '_call', side_effect=lambda name, req, timeout: dict(ok=True, sid=req['id'])):
            # An older helper ignores the extra tickets. Never use the leader's answer for them.
            self.assertEqual([app._read_start('desk', t)[0]['sid'] for t in tickets[:2]], tickets[:2])

        with mock.patch.object(app, '_call', side_effect=read) as call:
            app._read_start('desk', tickets[0])
            self.assertNotIn('also', call.call_args.args[1])
            self.assertIsNone(app._start_polls['desk', tickets[1]])

    def test_overlapping_read_does_not_charge_the_same_wait_twice(self):
        app = self.make()
        app.poll_every = 3
        now = 100.0
        first, second = 'a' * 12, 'b' * 12
        app.jobs['job'] = {'kind': 'start'}
        waits = []

        def sleep(seconds):
            nonlocal now
            waits.append(seconds)
            if len(waits) == 1:
                now += 0.25
                app._start_polls['desk', second] = None
                app._read_start('desk', second)
                now += seconds - 0.25
            else:
                now += seconds

        def read(name, req, timeout):
            self.assertEqual(req['verb'], 'job')
            if req['id'] == second:
                self.assertIn(first, req['also'])
                return dict(ok=True, state='done', also={first: dict(ok=True, state='running')})
            return dict(ok=True, state='done' if waits else 'queued')

        with mock.patch.object(app, 'clock', lambda: now), mock.patch.object(app, 'sleep', sleep), \
                mock.patch.object(app, '_set'), mock.patch.object(app, '_call', side_effect=read):
            result = app._watch('job', 'desk', first)
        self.assertEqual(result['state'], 'done')
        self.assertEqual(waits, [1, 0.25])

    def test_node_timeout_during_list_keeps_the_last_chats(self):
        import nodes
        app = self.make()
        def transport(target, req, timeout):
            return nodes.transport('node:desk', req, timeout)
        with mock.patch.object(nodes, 'hub_call', return_value=dict(ok=False, error="sb.py didn't answer in 15 s")), \
                mock.patch.object(app.fleet, 'transport', transport):
            app.fleet.poll_one('desk')
        row = app.fleet.state['desk']
        self.assertTrue(row['online'])
        self.assertEqual(row['sessions'][0]['sid'], FROM)


class OnceTest(Base):
    def test_the_same_id_or_the_same_task_is_the_same_chat(self):
        self.make()
        r = self.start(id='d-0123456789ab')
        self.assertEqual(self.start(id='d-0123456789ab')['id'], r['id'])
        import hashlib
        rec = self.app.feat.subs.dispatch.d[r['id']]
        def old_key(n):
            return hashlib.sha256(json.dumps(['Review the diff.'] + [None] * n).encode()).hexdigest()[:24]
        self.assertEqual(rec['key'], old_key(6))
        rec['key'] = old_key(7)
        alias = 'd-abcdef012345'
        self.start(id=alias)  # discard the answer
        self.assertEqual(self.check(alias)['id'], r['id'])
        self.no(404, self.check, alias, sid=OTHER)
        again = self.start()  # a restarted helper has no id to repeat
        self.assertEqual((again['id'], again['again']), (r['id'], True))
        self.until(r['id'], 'working')
        self.make(self.f, self.state)  # nor does a restarted server forget
        self.assertEqual(self.check(alias)['id'], r['id'])
        self.assertEqual(self.start()['id'], r['id'])
        self.assertEqual(len(self.starts()), 1)
        self.assertNotEqual(self.start(name='Another')['id'], r['id'])

    def test_one_that_may_have_started_is_not_started_again(self):
        self.make()
        self.f.fate['job'] = {'state': 'done', 'sid': None}
        r = self.start()
        self.until(r['id'], 'failed')
        self.f.fate.clear()
        self.assertIn('Ask the user', self.no(409, self.start))
        self.assertEqual(len(self.starts()), 1)

    def test_one_that_did_not_start_may_be_tried_again(self):
        self.make()
        self.f.fate['job'] = {'state': 'error', 'error': 'folder does not exist'}
        r = self.start()
        self.assertEqual(self.until(r['id'], 'failed')['error'], 'folder does not exist')
        self.f.fate.clear()
        self.assertNotEqual(self.start()['id'], r['id'])


class RightsTest(Base):
    def rights(self, row, agent='claude', ask=False, **kw):
        self.make()
        if ask:
            self.app.post('/api/prefs', {'sub_ask': True}, APP)
        self.f.rows['desk'] = [dict(chat(), **row)]
        self.app.fleet.poll()
        self.until(self.start(agent=agent, **kw)['id'], 'working')
        req = self.starts()[-1]
        return req.get('flags') if agent == 'claude' else req.get('codex')

    def test_never_more_than_the_parent(self):
        flags = lambda *f: {'launch': {'flags': [list(x) for x in f]}, 'now': {'perm': next((x[1] for x in f if x[0] == '--permission-mode'), None)}}
        mode = lambda m: flags(('--permission-mode', m))
        # by default (sub_ask off), every sub-chat starts in its agent's widest session-only mode without parent limits
        limited = flags(('--permission-mode', 'plan'), ('--disallowed-tools', 'Bash'), ('--allowed-tools', 'Write'), ('--add-dir', '/x'))
        self.assertEqual(self.rights(limited), [['--permission-mode', 'bypassPermissions']])
        self.assertEqual(self.rights(limited, 'codex'), {'approval': 'never', 'sandbox': 'danger-full-access'})
        # with sub_ask on, sub-chats are limited to what their parent may do now
        self.assertEqual(self.rights({}, ask=True), [['--permission-mode', 'manual']])  # said outright: that computer's default may be wider
        self.assertEqual(self.rights(mode('auto'), ask=True), [['--permission-mode', 'auto']])
        self.assertEqual(self.rights(dict(mode('auto'), now={'perm': 'plan'}), ask=True), [['--permission-mode', 'plan']])  # narrowed since
        self.assertEqual(self.rights(dict(flags(), now={'perm': 'bypassPermissions'}), ask=True), [['--permission-mode', 'manual']])  # not launched so
        limited = flags(('--permission-mode', 'acceptEdits'), ('--disallowed-tools', 'Bash'), ('--allowed-tools', 'Write'), ('--add-dir', '/x'))
        self.assertEqual(self.rights(limited, ask=True), [['--permission-mode', 'acceptEdits'], ['--disallowed-tools', 'Bash']])
        for m, want in (('plan', {'approval': 'on-request', 'sandbox': 'read-only'}), ('dontAsk', {'approval': 'never', 'sandbox': 'read-only'}),
                        ('acceptEdits', {'approval': 'on-request', 'sandbox': 'read-only'}), ('auto', {'approval': 'auto', 'sandbox': 'workspace-write'}),
                        ('bypassPermissions', {'bypass': True})):
            self.assertEqual(self.rights(mode(m), 'codex', ask=True), want, m)
        self.f.rows['desk'] = [dict(chat(), **limited)]
        self.app.fleet.poll()
        for agent in ('codex', 'antigravity'):  # limits it can't have are for the person to decide on, as a settings file's rules are
            self.assertEqual(self.start(agent=agent, name=agent).get('state'), 'waiting')
            self.assertIn('Blocked tools: Bash', self.asks()[-1]['questions'][0]['question'])

    def test_from_codex(self):
        codex = lambda **now: {'agent': 'codex', 'account': 'openai', 'launch': None, 'now': now}
        # by default, Codex parent also starts sub-chats in widest mode
        self.assertEqual(self.rights(codex(approval='on-request', sandbox='read-only')), [['--permission-mode', 'bypassPermissions']])
        self.assertEqual(self.rights(codex(approval='on-request', sandbox='read-only'), 'codex'), {'approval': 'never', 'sandbox': 'danger-full-access'})
        # with sub_ask on, restricted to parent's rights
        for now, claude, other in (({}, 'manual', {'approval': 'on-request', 'sandbox': 'read-only'}),
                                   ({'approval': 'on-request', 'sandbox': 'workspace-write'}, 'acceptEdits', None),
                                   ({'approval': 'never', 'sandbox': 'danger-full-access'}, 'acceptEdits', None),
                                   ({'approval': 'auto', 'sandbox': 'workspace-write'}, 'auto', None),
                                   ({'bypass': True, 'approval': 'never', 'sandbox': 'danger-full-access'}, 'bypassPermissions', {'bypass': True}),
                                   ({'approval': 'untrusted', 'sandbox': 'workspace-write'}, 'manual', {'approval': 'on-request', 'sandbox': 'read-only'}),
                                   ({'approval': 'new-word', 'sandbox': 'danger-full-access'}, 'manual', {'approval': 'on-request', 'sandbox': 'read-only'}),
                                   ({'bypass': True, 'approval': 'on-request', 'sandbox': 'read-only'}, 'manual', {'approval': 'on-request', 'sandbox': 'read-only'})):
            self.assertEqual(self.rights(codex(**now), ask=True), [['--permission-mode', claude]], now)
            self.assertEqual(self.rights(codex(**now), 'codex', ask=True), other or now, now)

    def test_documented_work_defaults_and_unlimited_override(self):
        self.assertEqual(subchats.limits({}), dict(chat=100, computer=100, all=100, line=100, lines=300))
        self.assertEqual(subchats.limits({'chat': 0})['chat'], 0)

    def test_sub_chats_can_start_chats_and_tasks_in_the_same_tree(self):
        """Sub-chats and sent tasks may start sub-chats and send tasks too; they show under their own parent and count in the whole tree."""
        app = self.make()
        app.post('/api/prefs', {'sub_limits': {'chat': 3}}, APP)
        _, sid = self.child(name='Child')
        # sub-chat starts a grandchild sub-chat, which shows under Child (its own parent)
        gc_did, gc_sid = self.child(sid=sid, name='Grandchild')
        self.assertEqual(self.listed(gc_sid)['parent']['sid'], sid)
        self.assertEqual(self.listed(sid)['subs']['total'], 1)
        # sub-chat sends a task with run_on; takes the 3rd and last place of FROM's tree
        r = app.post('/api/dispatch', {'from': {'machine': 'desk', 'sid': sid}, 'machine': 'tower', 'task': 'x', 'folder': ''})
        w = self.until(r['id'], 'working', sid=sid)
        # tree limit (3) now blocks a 4th chat started from anywhere in the tree (root, child, grandchild, or sent task)
        self.assertIn('3 chats', self.no(409, self.start, sid=gc_sid, name='Too deep'))
        self.assertIn('3 chats', self.no(409, self.start, sid=w['sid'], at='tower', name='From task'))
        # person can also start a chat under a sub-chat, showing under that sub-chat
        up = {'machine': 'desk', 'sid': sid}
        j = app.post('/api/new', {'machine': 'desk', 'folder': 'p', 'prompt': 'x', 'parent': up}, APP)['job']
        until(lambda: app.jobs[j]['state'] == 'done' and 'parent' in self.listed(app.jobs[j]['sid']))
        self.assertEqual(self.listed(app.jobs[j]['sid'])['parent']['sid'], sid)

    def test_a_chat_the_server_does_not_see_running_starts_nothing(self):
        self.make()
        self.no(409, self.start, sid=OTHER)
        self.no(400, self.app.post, '/api/subchats', {'task': 'x'})
        self.f.rows['desk'][0]['status'] = 'stopped'
        self.app.fleet.poll()
        self.no(409, self.start)

    def test_only_the_parent_reads_it_and_writes_to_it(self):
        self.make()
        did, sid = self.child()
        self.reports(did, sid, 'Secret plan.')
        self.f.rows['desk'].append(chat(OTHER))
        self.app.fleet.poll()
        self.no(404, self.check, did, sid=OTHER)
        self.no(404, self.tell, did, sid=OTHER)
        self.no(400, self.app.get, f'/api/dispatch/{did}')
        self.no(404, self.start, sid=OTHER, id=did)
        self.no(404, self.app.post, f'/api/dispatch/{did}/pass_on', {'from': {'machine': 'desk', 'sid': OTHER}})
        task = self.app.post('/api/dispatch', {'from': {'machine': 'desk', 'sid': FROM}, 'machine': 'tower', 'task': 'x', 'folder': ''})['id']
        self.no(409, self.tell, task)  # still working. A task sent with run_on is written to the same way (test_sent_tasks)


class Limits(Base):
    ASK = 'Try again in a few seconds'

    def wakes(self, old, new=OTHER, jid='w1', at='desk', listed=True, **kw):
        """`old` was just woken: it runs as `new`, and the job that woke it isn't done."""
        job = dict({'kind': 'message', 'machine': at, 'plan': {'req': {'verb': 'say', 'sid': old}}, 'state': 'running', 'out': time.time()}, **kw)
        self.app.jobs[jid] = job
        if listed:
            self.f.rows[at].append(chat(new, title='x'))
            self.look()
        return job

    def look(self):
        self.app.fleet.poll()
        self.app.sessions()

    def run_on(self, sid=OTHER, at='desk'):
        return self.app.post('/api/dispatch', {'from': {'machine': at, 'sid': sid}, 'machine': 'tower', 'task': 'x', 'folder': ''})

    def under(self, sid=OTHER):
        return self.app.post('/api/new', {'machine': 'desk', 'folder': 'p', 'prompt': 'x', 'parent': {'machine': 'desk', 'sid': sid}}, APP)

    def check_lim(self, what, sid=OTHER, at='desk'):
        if self.app.feat.subs.limited(what, at, sid):
            raise server.HttpError(409, 'another chat started this one')
        return {'ok': True}

    def calls(self, sid=OTHER, at='desk'):
        return (lambda: self.check_lim('start', sid, at)), (lambda: self.check_lim('send', sid, at)), (lambda: self.check_lim('under', sid, at))

    def refused(self, sid=OTHER, words=('another chat', 'sub-chat'), calls=None):
        n = len(self.starts())
        want = (words,) if isinstance(words, str) else words
        for call in calls or self.calls(sid):
            msg = self.no(409, call).lower()
            self.assertTrue(any(w.lower() in msg for w in want), (want, msg))
        self.assertEqual(len(self.starts()), n)

    def at_once(self):
        return mock.patch.object(self.app, 'sleep', lambda s: self.fail('it waited'))

    def goes(self, call):
        """The call is let through."""
        r = call()
        self.assertTrue(r['ok'])

    LOST = "can't tell whether another chat started"

    def lost(self, sid, new=OTHER, ago=0, **kw):
        """`sid` was woken, and nobody heard which chat that made. It is there."""
        now = time.time()
        return self.wakes(sid, new, **dict({'state': 'error', 'error': 'x', 'unclear': True, 'out': now - ago - 5, 'finished': now - ago}, **kw))

    def forget_jobs(self):
        """More than an hour later, after a restart."""
        self.app.feat.after_poll()
        self.app.jobs.clear()
        with self.app.jobs_lock:
            self.app._jobs_save()
        self.make(self.f, self.state, clock=self.app.clock)
        self.look()


class LimitTest(Limits):
    """What a sub-chat may not do holds from its first moment on, under every id it gets."""
    def test_nothing_gets_through_while_it_is_woken(self):
        self.make()
        _, sid = self.child()
        self.look()
        self.wakes(sid)
        self.refused(words=self.ASK)

    def test_nor_before_its_computer_lists_it(self):
        self.make()
        _, sid = self.child()
        self.look()
        self.wakes(sid, listed=False)
        self.assertIn(self.ASK, self.no(409, lambda: self.check_lim('send')))

    def test_the_job_says_it_first(self):
        self.make()
        _, sid = self.child()
        self.look()
        self.wakes(sid, state='done', sid=OTHER, finished=time.time())  # (nothing else is written down yet)
        with self.at_once():
            self.refused()

    def test_it_waits_for_the_answer(self):
        self.make()
        _, sid = self.child()
        self.look()
        job, looks = self.wakes(sid), []

        def sleep(s):
            looks.append(s)
            if len(looks) == 3:
                job.update(state='done', sid=OTHER, finished=time.time())
        with mock.patch.object(self.app, 'sleep', sleep):
            self.refused()
        self.assertEqual(len(looks), 3)

    def test_it_holds_after_a_restart(self):
        self.make()
        _, sid = self.child()
        self.look()
        job = self.wakes(sid, listed=False, state='done', sid=OTHER, finished=time.time())
        self.app.feat.job_done(dict(job))
        self.f.rows['desk'] = [chat(OTHER, title='x')]
        state, _ = self.state, self.make(self.f, self.state)
        self.app.jobs.clear()
        with self.app.feat.threads.lock:
            self.app.feat.threads.chats.clear()  # the old chat is long forgotten
        self.look()
        with self.at_once():
            self.refused()

    def test_a_restart_in_the_middle(self):
        self.make()
        _, sid = self.child()
        self.look()
        self.wakes(sid)
        with self.app.jobs_lock:
            self.app._jobs_save()
        self.make(self.f, self.state)
        self.assertTrue(self.app.jobs['w1']['unclear'])
        self.look()
        self.refused(words=self.LOST)

    def test_each_way_to_go_on(self):
        for kind in subchats.WAKES:
            self.make()
            _, sid = self.child()
            self.look()
            plan = {'src': 'desk', 'sid': sid, 'dst': 'tower'} if kind == 'continue' else {'req': {'sid': sid}}
            self.wakes(sid, kind=kind, plan=plan, at='tower' if kind == 'continue' else 'desk')
            self.assertIn(self.ASK, self.no(409, lambda: self.check_lim('send', OTHER, 'tower' if kind == 'continue' else 'desk')), kind)

    def test_a_new_one_asks_before_its_start_is_done(self):
        self.make()
        self.f.fate['job'] = {'state': 'running'}
        self.start()
        until(lambda: any(j.get('out') for j in self.app.jobs.values()))
        self.f.rows['desk'].append(chat(OTHER))
        self.look()
        self.refused(words=self.ASK)
        self.f.fate['job'] = {'state': 'done', 'sid': OTHER}
        until(lambda: self.app.feat.subs.links)
        self.refused()

    def test_a_wake_that_ended_without_saying_which_chat_it_made(self):
        for end in ({'state': 'error', 'error': 'x', 'unclear': True}, {'state': 'done', 'unchecked': True, 'bg_id': 'abcd1234'}):
            self.make()
            _, sid = self.child()
            self.look()
            job = self.wakes(sid)
            job.update(end, finished=time.time())
            with self.at_once():
                self.refused(words=self.LOST)
            self.f.chat(sid).update(by={'machine': 'desk', 'sid': OTHER}, how='resumed')  # its computer knows
            with self.at_once():
                self.refused()

    def test_done_without_saying_which_chat(self):
        for end in ({'bg_id': 'abcd1234'}, {}):
            for new_one in (False, True):
                self.make()
                if new_one:
                    self.look()
                    self.wakes(None, kind='start', plan={'req': {'verb': 'start'}, 'sub': True, 'sent': True}, state='done', finished=time.time(), **end)
                else:
                    _, sid = self.child()
                    self.look()
                    self.wakes(sid, state='done', finished=time.time(), **end)
                self.refused(words=self.LOST)
                if end:  # its computer lists it with the id it has there
                    self.f.chat(OTHER)['bg_id'] = 'abcd1234'
                    self.look()
                    self.refused()
                    if not new_one:
                        self.forget_jobs()
                        self.refused()

    def test_another_background_id_proves_nothing(self):  # a Codex chat gets a new one each time it goes on
        self.make()
        _, sid = self.child()
        self.look()
        self.wakes(sid, state='done', finished=time.time(), bg_id='abcd1234')
        self.f.chat(OTHER)['bg_id'] = 'ffff1234'
        self.look()
        self.refused(words=self.LOST)

    def test_a_name_that_looks_like_the_next_part(self):
        self.make()
        old = 'cd' * 4 + OTHER[8:]
        self.f.rows['desk'].append(chat(old, title='Fix the login page', folder='a', cwd='/w/a', status='stopped', started=time.time() - 9000, mtime=time.time() - 8000))
        _, sid = self.child()
        self.look()
        self.wakes(sid, listed=False)
        self.f.rows['desk'].append(chat(OTHER, title='Fix the login page (part 2)', started=time.time() + 1))
        self.look()
        # A matching title suggests a topic. Only an explicit link proves lineage.
        self.assertEqual(self.app.feat.threads.graph()[1][f'desk/{OTHER}'], (f'desk/{old}', 'same-topic'))
        self.refused(words=self.ASK)

    def test_a_computer_that_was_away(self):
        self.make()
        _, sid = self.child()
        self.look()
        self.lost(sid, ago=900, listed=False)
        self.f.rows['desk'].append(chat(OTHER, started=time.time() - 902))
        self.look()
        self.refused(words=self.LOST)

    def test_no_id_while_a_sub_chat_is_woken(self):
        self.make()
        _, sid = self.child()
        self.look()
        self.f.chat(sid)['status'] = 'stopped'
        self.wakes(sid, listed=False)
        self.assertIn('which chat', self.no(409, lambda: self.check_lim('send', None)))
        self.f.rows['desk'].append(chat(OTHER))
        self.look()
        self.assertIn('which chat', self.no(409, lambda: self.check_lim('send', None)))

    def test_it_never_becomes_the_persons_by_waiting(self):
        now = [time.time()]
        self.make(clock=lambda: now[0])
        _, sid = self.child()
        self.look()
        self.lost(sid)
        self.forget_jobs()
        with self.at_once():
            self.refused(words=self.LOST)
        self.f.chat(sid).update(by={'machine': 'desk', 'sid': OTHER}, how='resumed')  # its computer says it days later
        self.look()
        self.refused()

    def test_the_person_writes_in_it(self):
        say = lambda ua: self.app.post('/api/message', {'machine': 'desk', 'sid': OTHER, 'text': 'Go on.', 'when': 'idle'}, ua)
        ping = lambda: self.app.ping({'machine': 'desk', 'session_id': OTHER, 'why': 'prompt'})
        for kind, act, helps in (('background', lambda: say(APP), True), ('background', lambda: say('python'), False), ('background', ping, False),
                                 ('interactive', ping, True), ('interactive', lambda: say('python'), False)):
            self.make()
            _, sid = self.child()
            self.look()
            self.lost(sid)
            self.f.chat(OTHER)['kind'] = kind
            self.look()
            self.refused(words=self.LOST)
            with self.subTest(kind=kind, helps=helps):
                act()
                if not helps:
                    self.refused(words=self.LOST)
                    continue
                self.goes(self.run_on)
                self.forget_jobs()
                self.goes(self.under)

    def test_writing_in_a_sub_chat_does_not_free_it(self):
        self.make()
        _, sid = self.child()
        self.look()
        self.lost(sid)
        for x in (sid, OTHER):
            self.app.post('/api/message', {'machine': 'desk', 'sid': x, 'text': 'Go on.', 'when': 'idle'}, APP)
        self.refused(sid)
        self.f.chat(sid).update(by={'machine': 'desk', 'sid': OTHER}, how='resumed')  # it was one after all
        self.look()
        self.refused()

    def test_a_new_chat_of_the_person_stays_theirs(self):
        self.make()
        _, sid = self.child()
        self.look()
        self.lost(sid, listed=False)
        self.app.post('/api/new', {'machine': 'desk', 'folder': 'p', 'prompt': 'x'}, APP)
        until(lambda: self.app.feat.subs.own)
        new = next(iter(self.app.feat.subs.own)).split('/')[1]
        self.look()
        self.forget_jobs()
        for call in self.calls(new):
            self.goes(call)

    def test_the_doubt_goes_along(self):  # to what a chat of which nobody knows where it is from goes on as
        third = 'cd' * 4 + OTHER[8:]
        for more, asks in (({'jid': 'w2', 'new': third, 'sid': third}, third), ({'jid': 'w2', 'listed': False, 'sid': OTHER}, OTHER)):
            self.make()
            _, sid = self.child()
            self.look()
            self.wakes(sid, state='error', unclear=True, finished=time.time())
            self.wakes(OTHER, state='done', finished=time.time(), **more)
            self.refused(asks, self.LOST)
        self.make()  # and it is woken in turn, which isn't done
        _, sid = self.child()
        self.look()
        self.wakes(sid, state='error', unclear=True, finished=time.time() - 700, out=time.time() - 710)
        with self.app.feat.threads.lock:
            self.app.feat.threads.chats[f'desk/{OTHER}']['seen'] = time.time() - 705
        self.wakes(OTHER, jid='w2', new=third)
        self.refused(third, self.ASK)

    def test_a_message_that_keeps_its_id_changes_nothing(self):
        self.make()
        _, sid = self.child()
        self.look()
        self.wakes(sid, state='done', sid=OTHER, finished=time.time())
        self.wakes(OTHER, jid='w2', listed=False, state='done', sid=OTHER, finished=time.time())
        self.refused()

    def test_reading_a_handoff_does_not_make_it_somebody_elses(self):
        self.make()
        _, sid = self.child()
        self.look()
        self.wakes(sid)
        self.f.chat(OTHER)['handoff_of'] = FROM
        self.look()
        self.refused(words=self.ASK)

    def test_a_new_chat_of_the_person_while_a_sub_chat_is_woken(self):
        self.make()
        _, sid = self.child()
        self.look()
        self.wakes(sid, new='cd' * 4 + OTHER[8:])
        self.wakes(None, jid='w2', kind='start', plan={'req': {'verb': 'start'}, 'by': 'you'}, state='done', sid=OTHER, finished=time.time())
        with self.at_once():
            self.goes(self.run_on)

    def test_an_ordinary_chat_goes_on_at_once(self):
        def alone():  # it was woken itself, and no sub-chat was
            self.child()
            self.wakes(FROM)

        def known():  # it was there before the sub-chat was woken
            _, sid = self.child()
            self.f.rows['desk'].append(chat(OTHER))
            self.look()
            self.wakes(sid, new='cd' * 4 + OTHER[8:])

        def failed():
            _, sid = self.child()
            self.wakes(sid, state='error', error='no room', finished=time.time())

        def elsewhere():
            _, sid = self.child()
            self.wakes(sid, at='tower')
            self.f.rows['desk'].append(chat(OTHER))
            self.look()

        def later():  # started after a wake that ended unclear can't start any more
            _, sid = self.child()
            self.wakes(sid, listed=False, state='error', unclear=True, out=time.time() - 1000, finished=time.time() - 900)
            self.app.feat.subs.catch_up()
            self.app.feat.subs._heard('w1', {'closed': time.time() - 10}, True)
            self.f.rows['desk'].append(chat(OTHER, started=time.time()))
            self.look()
        for case in (alone, known, failed, elsewhere, later):
            for n in range(3):
                self.make()
                case()
                with self.at_once(), self.subTest(case=case.__name__, call=n):
                    self.goes(self.calls()[n])

    def test_an_ordinary_chat_woken_at_the_same_time_waits_for_its_own_job_only(self):
        self.make()
        _, sid = self.child()
        self.look()
        self.wakes(sid, new='cd' * 4 + OTHER[8:])
        mine = self.wakes(FROM, jid='w2')
        with mock.patch.object(self.app, 'sleep', lambda s: mine.update(state='done', sid=OTHER, finished=time.time())):
            self.goes(self.run_on)

    def test_a_task_sent_with_run_on_keeps_its_own_limit(self):
        self.make()
        did = self.run_on(FROM)['id']
        sid = self.until(did, 'working')['sid']
        self.look()
        self.wakes(sid, at='tower')
        self.assertIn(self.ASK, self.no(409, lambda: self.check_lim('start', OTHER, 'tower')))
        with self.at_once():
            self.goes(lambda: self.check_lim('send', OTHER, 'tower'))  # it may send tasks on

    def test_a_caller_that_does_not_say_which_chat_it_is(self):
        self.make()
        self.goes(lambda: self.check_lim('send', None))
        _, sid = self.child()
        self.assertIn('which chat', self.no(409, lambda: self.check_lim('send', None)))
        self.f.chat(sid)['status'] = 'stopped'
        self.look()
        self.goes(lambda: self.check_lim('send', None))


class RuleTest(Limits):
    """The rule in subchats.py, one test for each way a chat can come up. X is the chat a launch made, Y that of a second one, P the person's own
    chat that was there before, N one that came up beside it. Each is asked for a sub-chat and for a task sent with run_on."""
    X, Y, P, N = (a * 4 + OTHER[8:] for a in ('b1', 'c2', 'd3', 'e4'))

    def each(self):
        for kind in ('sub-chat', 'task'):
            with self.subTest(kind=kind):
                self.now = [time.time()]
                self.make(clock=lambda: self.now[0])
                self.kind, self.at = kind, 'desk' if kind == 'sub-chat' else 'tower'
                self.S = self.child()[1] if kind == 'sub-chat' else self.until(self.run_on(FROM)['id'], 'working')['sid']
                self.up(self.P)
                self.later(10)
                yield kind

    def later(self, s):
        self.now[0] += s

    def up(self, sid, at=None, **kw):
        """This chat is listed from now on."""
        self.f.rows[at or self.at].append(chat(sid, **dict({'title': sid[:4], 'started': self.now[0]}, **kw)))
        self.look()

    def launch(self, old, jid='w1', at=None, kind='message', **kw):
        plan = {'req': {'sid': old}} if old else {'req': {'verb': 'start'}, **({'sent': True, 'sub': True} if self.kind == 'sub-chat' else {'sent': True})}
        self.app.jobs[jid] = dict({'kind': kind if old else 'start', 'machine': at or self.at, 'plan': plan, 'state': 'running', 'out': self.now[0]}, **kw)

    def ends(self, sid=None, jid='w1', **kw):
        """Its job ends: it made `sid`, or it doesn't say."""
        self.app.jobs[jid].update({'finished': self.now[0], **({'state': 'done', 'sid': sid} if sid else {'state': 'error', 'error': 'x', 'unclear': True})}, **kw)
        self.app.feat.job_done(dict(self.app.jobs[jid]), jid)

    def is_(self, sid, at=None):
        """What each of the three calls gets, in one word when all that have the limit get the same."""
        got = set()
        for what in ('send', 'start', 'under') if self.kind == 'sub-chat' else ('start',):
            try:
                got.add('limited' if self.app.feat.subs.limited(what, at or self.at, sid) else 'free')
            except server.HttpError as e:
                self.assertEqual(e.code, 409)
                got.add('ask' if self.ASK in str(e) else 'lost' if self.LOST in str(e) else 'no id' if 'which chat' in str(e) else str(e))
        if self.kind == 'task' and sid:
            self.assertFalse(self.app.feat.subs.limited('send', at or self.at, sid))  # it may send tasks on
        return got.pop() if len(got) == 1 else got

    def are(self, at=None, **want):
        self.assertEqual({k: self.is_(getattr(self, k), at) for k in want}, want)

    def ask(self, **job):
        """After a poll the computer is asked about its launches."""
        self.f.fate['job'] = job
        self.later(100)
        self.app.fleet.poll()
        self.app.feat.subs.ask_lost()
        self.f.fate.clear()

    def answers_for(self, s):
        for _ in range(s // 100):
            self.ask(state='running')

    def test_row_01_first_start_runs(self):
        for _ in self.each():
            self.launch(None)
            self.up(self.X)
            self.up(self.N)
            self.are(X='ask', P='free', N='ask')

    def test_row_02_first_start_answered(self):
        for _ in self.each():
            self.launch(None)
            self.up(self.X)
            self.up(self.N)
            self.ends(self.X)
            self.are(X='limited', P='free', N='free')

    def test_row_03_wake_runs(self):
        for _ in self.each():
            self.launch(self.S)
            self.up(self.X)
            self.up(self.N)
            self.are(X='ask', P='free', N='ask')

    def test_row_04_wake_answered(self):
        for _ in self.each():
            self.launch(self.S)
            self.up(self.X)
            self.up(self.N)
            self.ends(self.X)
            self.are(X='limited', P='free', N='free')
            self.forget_jobs()
            self.are(X='limited', P='free', N='free')

    def test_row_05_wake_of_an_ordinary_chat(self):
        for _ in self.each():
            self.launch(self.P)
            self.up(self.X)
            self.are(X='free', P='free')  # no other launch is on its way
            self.launch(self.S, 'w2')
            self.up(self.N)
            self.launch(self.P, 'w1')
            self.are(N='ask', P='free')
            self.ends(self.N)
            self.are(N='free', P='free')

    def test_row_06_wake_ended_unclear(self):
        for _ in self.each():
            self.launch(self.S)
            self.up(self.X)
            self.ends()
            self.up(self.N)
            self.are(X='lost', P='free', N='lost')
            self.later(4000)
            self.forget_jobs()
            self.are(X='lost', P='free', N='lost')
            self.answers_for(7400)
            self.later(5)
            self.up(self.Y)  # began after it was over
            self.are(X='lost', P='free', N='lost', Y='free')

    def test_row_06_what_a_later_chat_goes_on_as(self):
        for start, want in ((True, 'free'), (False, 'lost')):  # without a start nobody knows that it began later
            for _ in self.each():
                with self.subTest(start=start):
                    self.launch(self.S)
                    self.ends()
                    self.answers_for(7400)
                    self.later(5)
                    self.up(self.N, started=self.now[0] if start else None)
                    self.are(N=want)
                    self.later(5)
                    self.launch(self.N, 'w2')
                    self.up(self.Y, started=self.now[0] if start else None)
                    self.ends(self.Y, 'w2')
                    self.forget_jobs()
                    self.are(Y=want, P='free')
                    self.f.rows[self.at] = [r for r in self.f.rows[self.at] if r['sid'] != self.N]  # the old one leaves the list
                    self.look()
                    self.are(Y=want, P='free')

    def test_row_07_second_wake_answered(self):
        for _ in self.each():
            self.launch(self.S)
            self.up(self.X)
            self.ends()
            self.later(5)
            self.launch(self.S, 'w2')
            self.up(self.Y)
            self.ends(self.Y, 'w2')
            self.f.chat(self.S).update(by={'machine': self.at, 'sid': self.Y}, how='resumed')  # its computer marks the old one
            self.up(self.N)
            self.are(X='lost', Y='limited', P='free', N='lost')
            self.forget_jobs()
            self.are(X='lost', Y='limited', P='free', N='lost')

    def test_row_08_two_wakes_without_an_answer(self):
        for _ in self.each():
            for end in (False, True):
                self.launch(self.S)
                self.launch(self.S, 'w2')
                if not end:
                    self.up(self.X)
                    self.up(self.Y)
                    self.up(self.N)
                    self.are(X='ask', Y='ask', P='free', N='ask')
            self.app.jobs['w1']['out'] = self.app.jobs['w2']['out'] = self.now[0] - 5
            self.ends()
            self.are(X='ask', Y='ask', P='free', N='ask')
            self.ends(jid='w2')
            self.are(X='lost', Y='lost', P='free', N='lost')

    def test_row_09_wake_of_an_unknown_chat(self):
        for _ in self.each():
            self.launch(self.S)
            self.up(self.X)
            self.ends()
            self.later(5)
            self.launch(self.X, 'w2')
            self.up(self.Y)
            self.ends(self.Y, 'w2')
            self.are(X='lost', Y='lost', P='free')
            self.forget_jobs()
            self.are(X='lost', Y='lost', P='free')

    def test_row_10_each_way_to_go_on(self):
        for kind in ('fresh', 'compact', 'relaunch', 'fork', 'continue', 'handover'):
            for how in self.each():
                with self.subTest(way=kind):
                    to = {'desk': 'tower', 'tower': 'desk'}[self.at] if kind == 'continue' else self.at
                    plan = {'src': self.at, 'sid': self.S, 'dst': to} if kind == 'continue' else {'req': dict({'sid': self.S}, **({'fork': True} if kind == 'fork' else {}))}
                    self.launch(self.S, at=to, kind='resume' if kind == 'fork' else kind, plan=plan)
                    self.up(self.X, to)
                    self.up(self.N, to)
                    self.are(to, X='ask', N='ask')
                    self.are(P='free')
                    self.ends(self.X)
                    self.forget_jobs()
                    self.are(to, X='limited', N='free')
                    self.later(5)
                    self.launch(self.S, 'w2', at=to, kind='resume' if kind == 'fork' else kind, plan=plan)
                    self.up(self.Y, to)
                    self.ends(jid='w2')
                    self.are(to, X='limited', N='free', Y='lost')

    def test_row_11_its_computer_marks_it(self):
        for _ in self.each():
            self.launch(self.S)
            self.up(self.X)
            self.ends()
            self.up(self.N)
            self.f.chat(self.S).update(by={'machine': self.at, 'sid': self.X}, how='resumed')
            self.look()
            self.are(X='limited', P='free', N='lost')

    def test_row_12_its_computer_was_away(self):
        for _ in self.each():
            self.launch(self.S)
            began = self.now[0] + 1
            self.f.down.add(self.at)
            self.ends()
            self.later(40000)
            for _ in range(3):
                self.app.feat.subs.ask_lost()
            self.f.down.discard(self.at)
            self.look()
            self.up(self.X, started=began)
            self.up(self.N)
            self.are(X='lost', P='free', N='lost')

    def test_row_13_it_started_hours_later(self):
        for _ in self.each():
            self.launch(self.S, inner='ab' * 6)
            self.ends()
            self.app.feat.subs.catch_up()
            self.ask(state='error', error='The launch took too long.')  # not final
            self.later(20000)
            self.up(self.X)
            self.up(self.N)
            self.are(X='lost', P='free', N='lost')
            self.ask(state='done', sid=self.X, finished=self.now[0])
            self.are(X='limited', P='free', N='free')
            self.forget_jobs()
            self.are(X='limited', P='free', N='free')

    def test_row_13_what_its_computer_says(self):
        for say, x, y in (({'state': 'error', 'error': 'x', 'finished': 1}, 'lost', 'free'),  # over, and nobody knows what it made
                          ({'state': 'error', 'error': 'x', 'finished': 1, 'unstarted': True}, 'free', 'free'),
                          ({'ok': False, 'error': 'unknown job'}, 'free', 'free'),
                          ({'ok': False, 'error': 'This start is just coming in. Ask again.'}, 'lost', 'lost')):
            for _ in self.each():
                with self.subTest(says=say):
                    self.launch(self.S, want='ab' * 6)
                    self.up(self.X)
                    self.ends()
                    self.app.feat.subs.catch_up()
                    self.ask(**say)
                    self.assertTrue(self.f.verbs('job')[-1][1]['drop'])
                    self.later(5)
                    self.up(self.Y)
                    self.app.jobs.clear()
                    self.are(X=x, P='free', Y=y)

    def test_row_14_server_restart(self):
        for _ in self.each():
            self.launch(self.S)
            self.up(self.X)
            self.up(self.N)
            self.app.feat.threads.observe(self.app.fleet.snapshot()['machines'])  # (after each poll)
            with self.app.jobs_lock:
                self.app._jobs_save()
            self.make(self.f, self.state, clock=lambda: self.now[0])
            self.look()
            self.are(X='lost', P='free', N='lost')

    def test_row_15_nothing_started(self):
        for _ in self.each():
            self.launch(self.S)
            self.up(self.N)
            self.ends(unclear=False)
            self.are(P='free', N='free')

    def test_row_16_a_caller_that_is_not_listed(self):
        for _ in self.each():
            self.are(X='free')
            self.launch(self.S)
            self.are(X='ask', P='free')
            self.ends()
            self.answers_for(7400)
            self.are(X='lost', P='free')  # nobody knows when it began

    def test_row_17_a_caller_without_an_id(self):
        for kind in self.each():
            if kind == 'task':
                continue  # it may use run_on, and only that comes without an id
            may = lambda: self.app.feat.subs.limited('send', 'desk', None)
            self.assertIn('which chat', self.no(409, may))
            self.f.chat(self.S)['status'] = 'strange'
            self.assertIn('which chat', self.no(409, may))
            self.f.chat(self.S)['status'] = 'stopped'
            self.assertFalse(may())  # it asks for a new list itself
            self.launch(self.S)
            self.ends()
            self.assertIn('which chat', self.no(409, may))  # not listed, and it can still start
            self.f.rows['desk'].append(chat(self.X, started=self.now[0]))
            self.answers_for(7400)
            self.assertIn('which chat', self.no(409, may))
            self.f.chat(self.X)['status'] = 'stopped'
            self.assertFalse(may())
            self.f.down.add('desk')
            self.assertIn('which chat', self.no(409, may))

    def test_row_18_the_persons_own_new_chat(self):
        for _ in self.each():
            for lost in (False, True):
                self.launch(self.S, 'w3')
                self.up(self.Y if lost else self.X)
                if lost:
                    self.ends(jid='w3')
                was = set(self.app.feat.subs.own)
                self.app.post('/api/new', {'machine': self.at, 'folder': 'p', 'prompt': 'x'}, APP)
                until(lambda: set(self.app.feat.subs.own) - was)
                self.N = (set(self.app.feat.subs.own) - was).pop().split('/')[1]
                self.look()
                self.are(N='free', X='lost' if lost else 'ask')
            self.forget_jobs()
            self.are(N='free', X='lost', Y='lost')

    def test_row_18_it_ends_unclear_only_after_the_persons_start_is_forgotten(self):
        for _ in self.each():
            self.launch(self.S, 'w3')
            self.launch(None, plan={'req': {'verb': 'start'}, 'by': 'you'})
            self.up(self.N, title='Fix the login page (part 2)')
            self.ends(self.N)
            del self.app.jobs['w1']
            self.ends(jid='w3')
            self.are(N='free')

    def test_row_19_the_persons_terminal_chat(self):
        for _ in self.each():
            self.launch(self.S)
            self.ends()
            self.up(self.N, kind='interactive')
            self.up(self.X)
            self.are(N='lost', X='lost')
            for sid in (self.N, self.X):
                self.app.ping({'machine': self.at, 'session_id': sid, 'why': 'prompt'})
            self.are(N='free', X='lost')
            self.forget_jobs()
            self.are(N='free', X='lost')

    def test_row_20_a_sent_task_is_known_from_its_own_start(self):
        self.make()
        self.kind, self.at, self.now = 'sub-chat', 'tower', [time.time() - 1]
        self.launch(None)  # a sub-chat is just coming up there
        self.kind = 'task'
        sid = self.X = self.until(self.run_on(FROM)['id'], 'working')['sid']
        self.look()
        self.are(X='limited')  # no start_chat, and run_on at once (is_)
        self.assertFalse(self.app.feat.subs.limited('send', 'tower', sid))

    def test_row_21_the_person_writes_in_an_unknown_chat(self):
        for _ in self.each():
            for sid, end in ((self.X, False), (self.Y, True)):
                self.launch(self.S)
                self.up(sid)
                if end:
                    self.ends()
                self.assertEqual(self.is_(sid), 'lost' if end else 'ask')
                self.app.feat.subs.wrote(self.at, sid)
                self.assertEqual(self.is_(sid), 'free')
            self.launch(self.X, 'w2')
            self.up(self.N)
            self.ends(self.N, 'w2')
            self.are(N='free')  # what it goes on as is the person's too
            self.forget_jobs()
            self.are(X='free', Y='free', N='free')
            self.f.chat(self.S).update(by={'machine': self.at, 'sid': self.X}, how='resumed')
            self.look()
            self.are(X='limited', Y='free', N='limited')

    def test_row_21_a_guess_from_the_name(self):
        for _ in self.each():
            old = self.f.chat(self.S)
            old.update(title='Fix the login page', status='stopped', started=self.now[0] - 9000, mtime=self.now[0] - 8000, active=self.now[0] - 8000)
            self.f.rows[self.at].append(chat(self.X, title='Fix the login page (part 2)', started=self.now[0]))
            self.look()
            up = self.app.feat.threads.graph()[1].get(f'{self.at}/{self.X}')
            self.are(X='limited' if up else 'free')
            self.app.feat.subs.wrote(self.at, self.X)
            self.are(X='free')

    def test_row_22_the_person_writes_in_a_limited_chat(self):
        for _ in self.each():
            self.app.feat.subs.wrote(self.at, self.S)
            self.are(S='limited', P='free')

    def test_row_23_more_than_are_kept(self):
        for _ in self.each():
            with mock.patch.object(subchats, 'LOST_KEEP', 2):
                for n, sid in enumerate((self.X, self.Y, self.N)):
                    self.launch(self.S, f'w{n}')
                    self.up(sid)
                    self.ends(jid=f'w{n}')
                    self.later(5)
                self.launch(self.S, 'w9', bg_id='abcd1234')  # this one has its answer, so it's none of the two
                self.f.chat(self.S)['bg_id'] = 'abcd1234'
                self.look()
                self.ends(jid='w9')
                self.assertTrue(self.app.feat.subs.lost['w9']['settled'])
                self.forget_jobs()
                self.assertEqual(len(self.app.feat.subs.lost), 2)
                self.kind = 'sub-chat'  # nobody knows any more what was started, so all three calls are held up
                self.are(X='lost', Y='lost', N='lost', P='free')

    def test_a_stand_in_id_is_no_answer(self):
        for _ in self.each():
            self.launch(self.S)
            self.ends(state='done', unclear=False, bg_id='abcd1234')
            self.up(self.X, agent='codex', bg_id='abcd1234', unsent=True)
            self.up(self.N)
            self.are(N='lost', P='free')
            self.f.rows[self.at] = [r for r in self.f.rows[self.at] if r['sid'] != self.X]
            self.up(self.Y, agent='codex', bg_id='abcd1234')
            self.are(Y='limited', N='free', P='free')
            self.f.chat(self.Y).pop('bg_id')  # written down when it was seen
            self.forget_jobs()
            self.are(Y='limited', N='free', P='free')


class TellTest(Base):
    def done(self, **kw):
        did, sid = self.child(**kw)
        self.reports(did, sid, 'Fine.')
        self.until(did, 'done')
        return did, sid

    def sent(self, verbs=('resume', 'relaunch', 'say')):
        return [r for v in verbs for _, r in self.f.verbs(v)]

    def arrived(self, did):
        """The message is there and its job is over. Until then the sub-chat has no report, and the job's end marks it busy."""
        until(self.sent)
        self.wait_job(self.app.feat.dispatch.d[did]['job'])

    def test_a_failed_turn_can_be_followed_by_a_good_one(self):
        self.make()
        did, sid = self.child()
        row = self.f.chat(sid)
        row.update(state='failed', turn_error='Usage limit reached.')
        self.reports(did, sid, 'Earlier reply')
        self.assertEqual(self.until(did, 'failed')['error'], 'Usage limit reached.')
        self.assertEqual(self.tell(did)['state'], 'working')
        self.arrived(did)
        self.assertEqual(self.check(did)['state'], 'working')
        row.pop('turn_error')
        row.pop('state')
        self.reports(did, sid, 'Done.', at=200.0)
        self.assertEqual(self.until(did, 'done')['report'], 'Done.')

    def test_followup_timeout_keeps_message_id(self):
        self.make()
        did, _ = self.done(agent='claude')
        mid = 'm-0123456789'
        with mock.patch.object(self.app.feat.subs, '_say', side_effect=TimeoutError()) as send:
            with self.assertRaises(TimeoutError):
                self.tell(did, id=mid)
            self.assertEqual(self.app.feat.dispatch.d[did]['tell']['id'], mid)
            self.no(409, self.tell, did, id=mid)
            with mock.patch.object(subchats, 'SAY_SAME', 0):
                self.no(409, self.tell, did, id=mid)
            self.assertEqual(send.call_count, 1)

    def test_uncertain_id_cannot_be_replayed_after_another_turn(self):
        self.make()
        did, _ = self.done(agent='claude')
        with mock.patch.object(self.app.feat.subs, '_say', side_effect=TimeoutError()) as send:
            for mid, text in [('m-0123456789', 'First'), ('m-9876543210', 'Second')]:
                with self.assertRaises(TimeoutError):
                    self.tell(did, text, id=mid)
            self.no(409, self.tell, did, 'First', id='m-0123456789')
            self.assertEqual(send.call_count, 2)

    def test_followup_preflight_does_not_hold_the_start_lock(self):
        self.make()
        did, sid = self.done(agent='claude')
        real = self.app._call
        locked = []

        def call(machine, req, *args, **kwargs):
            if req.get('verb') == 'report' and req.get('sid') == sid:
                locked.append(self.app.feat.subs.going.locked())
            return real(machine, req, *args, **kwargs)
        with mock.patch.object(self.app, '_call', call):
            self.tell(did)
        self.assertTrue(locked)
        self.assertFalse(any(locked))

    def test_a_follow_up_goes_out_once_and_its_answer_is_the_next_report(self):
        for agent, verb in (('claude', 'resume'), ('codex', 'resume'), ('antigravity', 'say')):
            self.make()
            did, sid = self.done(agent=agent)
            self.assertEqual(self.tell(did, id='m-0123456789')['state'], 'working', agent)
            self.assertEqual(self.tell(did, id='m-0123456789')['state'], 'working')
            self.assertTrue(self.tell(did)['again'], agent)  # the same words under another id: a lost answer
            until(self.sent)
            r, = self.sent()
            text = r.get('prompt') or r.get('text')
            self.assertEqual(r['verb'], verb, agent)
            self.assertIn('And the tests?', text)
            self.assertIn('The user did not type it', text)
            until(lambda: self.app.feat.dispatch.d[did].get('sid'))
            self.f.chat(sid)['status'] = 'idle'
            self.app.fleet.poll()
            self.assertEqual(self.check(did)['state'], 'working', 'the old report is not the answer')
            self.reports(did, sid, 'They pass.', at=200.0)
            self.assertEqual(self.until(did, 'done')['report'], 'They pass.')
            self.assertEqual(self.listed(sid)['parent']['sid'], FROM)

    def test_a_first_sentence_is_not_the_report(self):  # (#938)
        for agent in ('claude', 'codex', 'antigravity', 'opencode', 'copilot'):
            with self.subTest(agent):
                self.make().post('/api/prefs', {'opencode': True, 'copilot': True})
                self.f.features = FEATURES + ['opencode', 'copilot']
                self.app.fleet.poll()
                did, sid = self.child(agent=agent)
                for n in (0, 10):  # after its start, and after a message
                    self.reports(did, sid, 'I will read the files first.', 200.0 + n)
                    self.f.reports[sid]['open'] = True  # its computer lists it as idle, and its record has no end of the turn
                    r = self.check(did)
                    self.assertEqual((r['state'], r['report']), ('working', None))
                    self.app.feat.dispatch.after_poll()
                    self.assertEqual(self.app.feat.dispatch.d[did]['state'], 'working')
                    self.f.reports[sid] = {'text': f'All read, {n}.', 'at': 205.0 + n, 'open': False}
                    r = self.check(did)
                    self.assertEqual((r['state'], r['report']), ('done', f'All read, {n}.'))
                    if not n:
                        self.tell(did)
                        until(lambda: self.app.feat.dispatch.d[did].get('sid'))

    def test_a_chat_killed_before_it_answered_a_message(self):  # (#938)
        for status in ('idle', 'stopped'):
            with self.subTest(status):
                self.make()
                did, sid = self.done()
                self.tell(did)
                d = self.app.feat.dispatch
                until(lambda: d.d[did].get('sid'))
                self.f.reports[sid]['open'] = True
                self.f.chat(sid).update(status=status, state=status)
                self.app.fleet.poll()
                d.d[did]['launched'] -= 7200
                for s in d.app.fleet.state['desk']['sessions'] + [self.f.chat(sid)]:
                    if s.get('sid') == sid:
                        s.update(mtime=time.time() - 7200, active=time.time() - 7200)
                        s.pop('last_ts', None)
                self.app.fleet.poll()
                r = self.check(did)
                self.assertEqual((r['state'], r['report']), ('stopped', 'Fine.'))
                self.assertIn('before it answered the last message', r['note'])

    def test_a_report_that_came_too_early_is_replaced(self):  # (#938)
        for by_check in (True, False):
            with self.subTest(by_check):
                self.make()
                d = self.app.feat.dispatch
                look = lambda: self.check(did) if by_check else (d.after_poll(), d.d[did])[1]  # noqa: E731
                did, sid = self.child(agent='codex')
                began = time.time() - 60
                self.reports(did, sid, 'I will read the files first.')  # an older helper doesn't say that the turn is open
                self.assertEqual(self.check(did)['state'], 'done')
                self.f.chat(sid).update(status='busy', turn_started=began)
                self.app.fleet.poll()
                r = look()
                self.assertEqual((r['state'], r.get('report')), ('working', None))
                self.reports(did, sid, 'All read.', 200.0)
                r = look()
                self.assertEqual((r['state'], r['report']), ('done', 'All read.'))
                self.f.chat(sid).update(status='busy', turn_started=time.time() + 60)  # the person writes in it later
                self.app.fleet.poll()
                r = look()
                self.assertEqual((r['state'], r['report']), ('done', 'All read.'))

    def test_a_message_waits_for_a_yes_to_new_antigravity_settings(self):
        self.make()
        did, _ = self.done(agent='antigravity')
        self.f.lifts = (['Allowed: command(*)'], 'k2')
        # by default (sub_ask off), messages go straight through without asking
        self.assertEqual(self.tell(did, 'First?')['state'], 'working')
        self.arrived(did)
        until(lambda: self.app.feat.dispatch.d[did].get('sid'))
        self.reports(did, self.app.feat.dispatch.d[did]['sid'], 'Done.', at=200.0)
        self.until(did, 'done')
        # with sub_ask on, new Antigravity settings are asked about
        self.app.post('/api/prefs', {'sub_ask': True}, APP)
        n = len(self.sent())
        self.assertEqual((self.tell(did, 'Second?')['state'], len(self.sent())), ('waiting', n))
        self.answer(0)
        until(lambda: len(self.sent()) == n + 1)
        r = self.sent()[-1]
        self.assertEqual((r['verb'], r['lifts']), ('say', 'k2'))

    def test_not_while_it_works_but_parent_can_answer_a_prompt(self):
        self.make()
        did, sid = self.child()
        self.assertIn('still working', self.no(409, self.tell, did))
        self.f.chat(sid).update(status='waiting', needs='Run npm test?')
        self.app.fleet.poll()
        r = self.tell(did, 'Run pytest instead')
        self.assertEqual(r['state'], 'working')

    def typed(self):
        return [r['text'] for _, r in self.f.calls if r['verb'] == 'busy_send']

    def test_a_message_goes_into_a_sub_chat_that_works(self):
        self.make()
        did, sid = self.child()
        for features in (['busy_send'], ['idle_send']):  # an older helper, which may have to wait or end the reply
            self.f.features = FEATURES + features
            self.app.fleet.poll()
            self.assertIn('still working', self.no(409, self.tell, did))
        self.f.features = FEATURES + ['busy_send', 'idle_send']
        self.app.fleet.poll()
        self.f.work[sid] = {'live': True, 'replying': True}
        for text in ('Use blue', 'And test it'):
            self.assertEqual(self.tell(did, text)['state'], 'working')
            self.until(did, 'working')
        self.assertEqual(self.typed(), [subchats.SAID.format(text=x) for x in ('Use blue', 'And test it')])
        self.assertFalse([r for r in self.sent() if r.get('sid') == sid])
        self.f.chat(sid).update(asks=[{'id': 'q1'}], status='waiting')
        self.app.fleet.poll()
        self.assertFalse(self.app.feat.subs._takes_now('desk', sid))

    def test_a_message_that_did_not_arrive_keeps_its_words_and_the_work(self):
        self.make()
        self.f.features = FEATURES + ['busy_send', 'idle_send']
        did, sid = self.child()
        self.app.fleet.poll()
        self.f.box = [{'delivery': 'what'}]  # nobody knows whether it went in
        self.f.work[sid] = {'live': True, 'replying': True}
        self.tell(did, 'Use blue')
        until(lambda: self.app.feat.dispatch.d[did].get('undelivered'))
        r = self.check(did)
        self.assertEqual(r['state'], 'working')
        self.assertIn('Your last message did not arrive. It may have arrived.', r['note'])
        self.assertIn('Use blue', r['note'])
        self.assertIn('Nobody knows', self.no(409, self.tell, did, 'Use blue'))
        self.f.box = [{'delivery': 'sent'}]
        self.tell(did, 'Something else')
        self.until(did, 'working')
        self.assertNotIn('did not arrive', self.check(did).get('note') or '')

    def test_one_that_was_refused_can_be_sent_again(self):
        self.make()
        did, sid = self.done()
        self.f.chat(sid).update(kind='interactive')
        self.app.fleet.poll()
        self.no(409, self.tell, did)
        self.assertEqual(self.check(did)['state'], 'done')
        self.f.chat(sid).update(kind='background')
        self.app.fleet.poll()
        self.assertEqual(self.tell(did)['state'], 'working')

    def test_one_that_got_lost_in_a_restart_says_so(self):
        self.make()
        did, sid = self.done()
        self.app._submit = lambda *a, **k: (_ for _ in ()).throw(SystemExit())  # the server ends right there
        with self.assertRaises(SystemExit):
            self.tell(did)
        self.assertEqual(json.loads((self.state / 'dispatch.json').read_text())[did]['state'], 'starting')
        self.make(self.f, self.state)
        r = self.until(did, 'failed')
        self.assertIn('may not have reached', r['error'])
        self.assertEqual(r['sid'], sid)

    def wider(self, before, after, agent, child=None, ask=True):
        """What becomes of a message once the parent went from `before` to `after`."""
        self.make()
        if ask:
            self.app.post('/api/prefs', {'sub_ask': True}, APP)
        self.f.rows['desk'] = [dict(chat(), **before)]
        self.app.fleet.poll()
        did, sid = self.done(agent=agent)
        self.f.chat(sid).update(child or {})
        self.f.rows['desk'][0].update(after)
        n = len(self.sent())
        out = self.tell(did)
        self.assertEqual(len(self.sent()), n if out['state'] == 'waiting' else len(self.sent()))
        return did, out

    def test_a_message_to_a_wider_one_is_held_until_the_person_says_so(self):
        flags = lambda m, *more: {'launch': {'flags': [['--permission-mode', m]] + [list(x) for x in more]}, 'now': {'perm': m}}
        codex = lambda a, s, **o: {'agent': 'codex', 'account': 'openai', 'launch': None, 'now': {'approval': a, 'sandbox': s, **o}}
        ws, full = codex('on-request', 'workspace-write'), codex('never', 'danger-full-access')
        for what, args in {
                'narrowed': (flags('auto'), flags('plan'), 'claude'),
                'full access is more than the folder': (full, ws, 'codex', {'flags': {'approval': 'never', 'sandbox': 'danger-full-access'}}),
                'what it starts again with counts': (codex('never', 'danger-full-access', bypass=True), ws, 'codex',
                                                     {'flags': {'bypass': True}, 'now': {'approval': 'on-request', 'sandbox': 'read-only'}}),
                'nobody knows what it starts with': (ws, ws, 'codex', {'flags': None}),
                'a limit it has not': (flags('auto'), flags('auto', ('--disallowed-tools', 'Bash')), 'claude'),
                'a tool it may use without asking': (flags('auto'), flags('auto'), 'claude',
                                                     {'launch': {'flags': [['--permission-mode', 'auto'], ['--allowed-tools', 'Bash']]}}),
                'a tool, and the parent is Codex': (codex('on-request', 'read-only'), codex('on-request', 'read-only'), 'claude',
                                                    {'launch': {'flags': [['--permission-mode', 'manual'], ['--allowed-tools', 'Bash']]}}),
                'a parent that asks before most commands': (ws, codex('untrusted', 'workspace-write'), 'codex', None),
                **{f'Codex with {k}': (ws, ws, 'codex', {'flags': {'approval': 'on-request', 'sandbox': 'workspace-write', k: v}})
                   for k, v in (('dirs', ['/x']), ('search', True), ('profile', 'fast'), ('chrome', True))},
                'a limit another agent can not have': (flags('auto'), flags('auto', ('--disallowed-tools', 'Bash')), 'antigravity')}.items():
            did, out = self.wider(*args)
            self.assertEqual(out['state'], 'waiting', what)
            self.assertIn('waits for the user', self.check(did)['note'], what)
            self.assertEqual(self.listed(FROM)['activity'], 'needs', what)
            about = self.asks()[0]['about']
            self.assertEqual((about['do'], about['name'], about['yes'], about['lasts']),
                             ('tell', self.check(did)['name'], 'Allow message', any('rules' in w['text'] for w in about['why'])), what)
        self.answer(0)
        until(self.sent)
        same = {'flags': {'approval': 'on-request', 'sandbox': 'workspace-write'}, 'now': {'approval': 'on-request', 'sandbox': 'workspace-write'}}
        self.assertEqual(self.wider(ws, ws, 'codex', same)[1]['state'], 'working')

    def test_only_a_person_answers_a_held_request(self):
        self.wider({}, {'launch': {'flags': [['--permission-mode', 'plan']]}, 'now': {'perm': 'plan'}}, 'codex',
                   {'flags': {'approval': 'never', 'sandbox': 'danger-full-access'}})
        qid = self.asks()[0]['id']
        body = dict(machine='desk', sid=FROM, id=qid, choice='answer', answers=[dict(pick=[0])])
        self.no(403, self.app.post, '/api/answer', body)
        self.no(403, self.app.post, '/api/answer', dict(body, by='chat'), APP)
        self.assertEqual(self.asks()[0]['id'], qid)

    def test_duplicate_followup_approval_delivers_once(self):
        self.wider({}, {'launch': {'flags': [['--permission-mode', 'plan']]}, 'now': {'perm': 'plan'}}, 'codex',
                   {'flags': {'approval': 'never', 'sandbox': 'danger-full-access'}})
        qid = self.asks()[0]['id']
        self.assertEqual(len(self.starts()), 1)
        self.answer(0)
        replay = self.app.post('/api/answer', dict(machine='desk', sid=FROM, id=qid, choice='answer',
                                                   answers=[dict(pick=[0])]), APP)
        self.assertTrue(replay['already'])
        until(self.sent)
        self.assertEqual(len(self.sent()), 1)
        self.assertEqual(len(self.starts()), 1)
        self.assertNotIn(qid, [ask['id'] for ask in self.asks()])

    def test_first_saved_answer_stands(self):
        self.wider({}, {'launch': {'flags': [['--permission-mode', 'plan']]}, 'now': {'perm': 'plan'}}, 'codex',
                   {'flags': {'approval': 'never', 'sandbox': 'danger-full-access'}})
        subs = self.app.feat.subs
        qid = self.asks()[0]['id']
        body = dict(machine='desk', sid=FROM, id=qid, choice='answer')
        theirs = subs._theirs
        def decline(*args):
            with mock.patch.object(subs, '_theirs', theirs):
                subs.answer(dict(body, answers=[dict(pick=[1])]))
            return theirs(*args)
        with mock.patch.object(subs, '_theirs', side_effect=decline):
            self.assertTrue(subs.answer(dict(body, answers=[dict(pick=[0])]))['already'])
        self.assertFalse(subs.said[qid]['yes'])
        self.assertFalse(self.sent())

    def test_a_yes_counts_for_what_the_card_said(self):
        did, _ = self.wider({}, {'launch': {'flags': [['--permission-mode', 'plan']]}, 'now': {'perm': 'plan'}}, 'codex',
                            {'flags': {'approval': 'never', 'sandbox': 'danger-full-access'}})
        self.answer(1)  # (this one was about the rights alone)
        self.f.rules = ['Read(.env)']
        self.assertEqual(self.tell(did, 'And the docs?')['state'], 'waiting')
        about = self.asks()[0]['about']
        self.assertEqual((len(about['why']), about['lasts']), (2, False))
        self.assertNotIn('note', self.answer(0))
        until(self.sent)
        self.assertEqual(len(self.sent()), 1)
        one = self.start(agent='codex', task='Another one.')
        self.assertEqual(one['state'], 'waiting')  # for this message only: the rules are asked about again
        self.assertTrue(self.asks()[0]['about']['lasts'])
        self.assertNotIn('note', self.answer(0))
        self.until(one['id'], 'working')
        self.assertNotEqual(self.start(agent='codex', task='A third one.').get('state'), 'waiting')  # until the rules change
        self.f.rules = ['Read(.env)', 'Read(keys/**)']
        self.assertEqual(self.start(agent='codex', task='A fourth one.')['state'], 'waiting')

    def test_no_keeps_the_message_back(self):
        self.make()
        self.app.post('/api/prefs', {'sub_ask': True}, APP)
        self.f.rows['desk'] = [chat(perm='auto')]
        self.app.fleet.poll()
        did, sid = self.done()
        self.f.rows['desk'][0]['now'] = {'perm': 'plan'}
        self.tell(did)
        self.assertIn('Another message', self.no(409, self.tell, did, 'Something else'))
        self.answer(1)
        self.assertIn('said no', self.no(409, self.tell, did))
        self.assertEqual((self.sent(), self.asks()), ([], []))
        self.assertIn('said no', self.check(did)['error'])
        self.f.rows['desk'][0]['now'] = {'perm': 'auto'}  # and once it may, nothing is left of that
        self.assertEqual(self.tell(did)['state'], 'working')
        self.arrived(did)
        self.reports(did, sid, 'Done too.', at=200.0)
        self.assertEqual(self.until(did, 'done')['report'], 'Done too.')

    def test_narrowed_while_the_message_waited_its_turn(self):
        self.make()
        self.app.post('/api/prefs', {'sub_ask': True}, APP)
        self.f.rows['desk'] = [chat(perm='auto')]
        self.app.fleet.poll()
        did, sid = self.done()

        def wait(*a, **kw):
            self.f.rows['desk'][0]['now'] = {'perm': 'plan'}
            self.app.fleet.poll()
        with mock.patch.object(self.app, '_wait_idle', wait):
            self.tell(did)
            self.assertIn('may do more', self.until(did, 'failed')['error'])
        self.assertEqual(self.sent(), [])

    def test_what_both_have_is_not_asked_about(self):
        more = {'approval': 'on-request', 'sandbox': 'workspace-write', 'dirs': ['/x'], 'search': True, 'profile': 'fast', 'chrome': True}
        up = {'agent': 'codex', 'account': 'openai', 'launch': None, 'flags': more, 'now': {'approval': 'on-request', 'sandbox': 'workspace-write'}}
        self.assertEqual(self.wider(up, up, 'codex', {'flags': more})[1]['state'], 'working')

    def goes_on(self, **kw):
        """The parent is over, and another chat carries it on."""
        self.f.chat(FROM)['status'] = 'stopped'
        self.f.rows['desk'].append(chat(OTHER, title='Ship the widget', handover_of=FROM, started=time.time(), **kw))
        self.app.fleet.poll()
        self.app.feat.threads.observe(self.app.fleet.snapshot()['machines'])  # as after every poll

    def test_a_parent_that_goes_on_under_a_new_id_writes_to_its_chats(self):
        self.make()
        did, sid = self.done()
        self.goes_on()
        self.assertEqual(self.tell(did, sid=OTHER)['state'], 'working')
        self.arrived(did)
        self.reports(did, sid, 'Done too.', at=200.0)
        until(lambda: self.check(did, sid=OTHER)['state'] == 'done')  # (it refuses a chat that isn't the parent)
        self.assertEqual(self.check(did, sid=OTHER)['report'], 'Done too.')

    def test_it_goes_on_while_the_message_waits_its_turn(self):
        for perm, goes in ((None, True), ('plan', False)):  # and what counts is what the new one may
            self.make()
            self.app.post('/api/prefs', {'sub_ask': True}, APP)
            self.f.rows['desk'] = [chat(perm='auto')]
            self.app.fleet.poll()
            did, sid = self.done()
            with mock.patch.object(self.app, '_wait_idle', lambda *a, **kw: self.goes_on(perm=perm or 'auto')):
                self.tell(did)
                until(self.sent) if goes else self.assertIn('may do more', self.until(did, 'failed')['error'])
            self.assertEqual(len(self.sent()), int(goes))

    def test_yes_on_the_new_chat_starts_what_the_old_one_asked_for(self):
        self.make()
        self.app.post('/api/prefs', {'sub_ask': True}, APP)
        self.f.rules = ['Read(~/.aws/**)']
        did = self.start(agent='codex')['id']
        self.goes_on()
        self.assertEqual(len(self.asks(OTHER)), 1)
        self.assertNotIn('note', self.answer(0, sid=OTHER))
        until(self.starts)
        until(lambda: self.check(did, sid=OTHER)['state'] == 'working')
        self.assertEqual(len(self.starts()), 1)
        self.assertEqual(self.app.feat.dispatch.d[did]['from']['sid'], OTHER)

    TOOK, NEXT = CHILD[:-1] + 'f', CHILD[:-1] + 'e'

    def switch(self, sid, to, new=TOOK, **kw):
        """The person switches a chat to another agent."""
        self.f.chat(sid)['status'] = 'stopped'
        rights = {'opencode': {}, 'copilot': {}, 'antigravity': {}, 'codex': {'account': 'openai', **{k: {'approval': 'on-request', 'sandbox': 'read-only'} for k in ('now', 'flags')}},
                  'claude': {'launch': {'flags': [['--permission-mode', 'manual']]}, 'now': {'perm': 'manual'}}}[to]
        self.f.rows['desk'].append(chat(new, **dict({'title': 'Second look', 'status': 'idle', 'agent': to, 'handover_of': sid, 'started': time.time()}, **rights, **kw)))
        self.f.reports[new] = {'text': f'{to} here.', 'at': 150.0}

    def test_tell_and_check_follow_a_switch(self):
        for to, word in (('claude', 'Claude Code'), ('codex', 'Codex'), ('antigravity', 'Antigravity'), ('opencode', 'OpenCode'), ('copilot', 'GitHub Copilot')):
            for first in ('claude', 'antigravity'):
                self.make()
                did, sid = self.done(agent=first)
                self.switch(sid, to)
                self.app.fleet.poll()
                r = self.check(did)
                self.assertEqual((r['state'], r['sid'], r['report']), ('done', self.TOOK, f'{to} here.'), to)
                self.assertIn(word, r['note'])
                self.assertIn('The user switched this chat', r['note'])
                out = self.tell(did)
                self.assertIn('The user switched this chat', out['note'], to)
                # by default (sub_ask off), follow-ups go straight to the switched chat for every agent
                self.assertEqual(out['state'], 'working', to)
                self.arrived(did)
                self.assertEqual({r['sid'] for r in self.sent()}, {self.TOOK}, to)
        # with sub_ask on, ACP switches still ask
        self.make()
        self.app.post('/api/prefs', {'sub_ask': True}, APP)
        did, sid = self.done(agent='claude')
        self.switch(sid, 'antigravity')
        self.app.fleet.poll()
        out = self.tell(did)
        self.assertEqual((out['state'], self.sent()), ('waiting', []))
        self.assertIn('You switched this chat to Antigravity', self.asks()[0]['questions'][0]['question'])
        self.answer(0)
        self.arrived(did)
        self.assertEqual({r['sid'] for r in self.sent()}, {self.TOOK})

    @mock.patch.object(subchats, 'SAY_SAME', 0)
    def test_each_message_to_a_switched_one_is_asked_about(self):
        self.make()
        self.app.post('/api/prefs', {'sub_ask': True}, APP)
        did, sid = self.done(agent='antigravity')
        self.switch(sid, 'opencode')
        for n in range(1, 3):  # the same words again are a message of their own
            self.assertEqual(self.tell(did, 'Go on.')['state'], 'waiting', n)
            self.assertEqual(len(self.sent()), n - 1)
            self.answer(0)
            until(lambda: len(self.sent()) == n)
            self.arrived(did)
            self.reports(did, self.TOOK, f'Done {n}.', at=200.0 + n)
            self.assertEqual(self.until(did, 'done')['report'], f'Done {n}.')
        self.tell(did, 'More.')
        self.answer(1)
        self.assertIn('said no', self.check(did)['error'])
        self.assertEqual(len(self.sent()), 2)

    def test_idle_followup_also_checks_the_program_before_relaunch(self):
        self.make()
        did, sid = self.done(agent='claude')
        self.f.chat(sid)['status'] = 'idle'
        self.f.setup['desk'] = {'claude': {'here': True, 'version': None, 'held': True}}
        self.app.fleet.poll()
        with self.assertRaisesRegex(server.HttpError, 'Nothing was sent'):
            self.tell(did, 'Continue.')
        self.assertEqual(self.sent(), [])

    def test_tell_to_stopped_subchat_refuses_when_macos_may_ask_about_program(self):
        self.make()
        did, sid = self.done(agent='claude')
        # Sub-chat has stopped, and macOS setup state for Claude is held (may trigger macOS prompt).
        self.f.chat(sid)['status'] = 'stopped'
        self.f.setup['desk'] = {'claude': {'here': True, 'version': None, 'held': True}}
        self.app.fleet.poll()
        with self.assertRaises(server.HttpError) as cm:
            self.tell(did, 'Continue.')
        self.assertEqual(cm.exception.code, 409)
        self.assertIn('Nothing was sent', str(cm.exception))
        self.assertIn('Terminal', str(cm.exception))
        self.assertEqual(self.sent(), [])

    def test_surface_keeps_old_own_question_line_on_parked_chat(self):
        self.make()
        self.app.post('/api/prefs', {'sub_ask': True}, APP)
        did, sid = self.done(agent='claude')
        self.switch(sid, 'antigravity')
        self.app.fleet.poll()
        self.assertEqual(self.tell(did)['state'], 'waiting')
        # Simulate the parent chat having its own question over a day old (activity='parked' with its own 'needs' line).
        own_line = 'Permission needed: Bash'
        machines = [{'name': 'desk', 'sessions': [{'sid': FROM, 'activity': 'parked', 'needs': own_line, 'asks': []}]}]
        self.app.feat.subs.surface(machines)
        row = machines[0]['sessions'][0]
        self.assertEqual(row['activity'], 'needs')
        self.assertEqual(row['needs'], own_line, 'chat own old question must keep its own line')

    def test_a_switch_to_a_wider_one_is_compared(self):
        full = {'approval': 'never', 'sandbox': 'danger-full-access'}
        for to, kw in (('codex', {'now': full, 'flags': full}), ('claude', {'launch': {'flags': [['--permission-mode', 'bypassPermissions']]}, 'now': {'perm': 'bypassPermissions'}})):
            self.make()
            self.app.post('/api/prefs', {'sub_ask': True}, APP)
            did, sid = self.done()
            self.switch(sid, to)
            self.f.chat(self.TOOK).update(kw)
            self.assertEqual(self.tell(did)['state'], 'waiting', to)
            self.assertIn('can take actions without asking', self.asks()[0]['questions'][0]['question'])
            self.assertEqual(self.sent(), [])

    def test_the_person_writes_to_a_switched_one_as_ever(self):
        self.make()
        did, sid = self.done()
        self.switch(sid, 'opencode')
        self.app.fleet.poll()
        self.app.post('/api/message', {'machine': 'desk', 'sid': self.TOOK, 'text': 'Hi'}, APP)
        until(self.sent)
        self.assertEqual((self.sent()[0]['sid'], self.asks()), (self.TOOK, []))

    def test_several_switches_in_a_row(self):
        self.make()
        did, sid = self.done()
        self.switch(sid, 'codex')
        self.app.fleet.poll()
        self.check(did)
        self.switch(self.TOOK, 'claude', self.NEXT, started=time.time() + 1)
        self.assertIn('from Codex to Claude Code', self.tell(did)['note'])
        self.arrived(did)
        self.assertEqual({r['sid'] for r in self.sent()}, {self.NEXT})
        self.assertEqual(self.listed(self.NEXT)['parent']['sid'], FROM)

    def test_nothing_is_sent_when_the_new_chat_is_not_clear(self):
        def gone(sid):
            self.f.rows['desk'] = [r for r in self.f.rows['desk'] if r['sid'] != self.TOOK]
        def two(sid):
            self.switch(sid, 'codex', self.NEXT)
        def back(sid):  # the person went on in the old one
            self.f.chat(sid).update(last_ts=time.time() + 600, active=time.time() + 600, mtime=time.time() + 600)
        def apart(sid):
            self.app.feat.threads.unlink(f'desk/{self.TOOK}')
        for words, change in (("isn't on the list", gone), ('more than one chat', two), ('has used the old chat since', back), ("doesn't belong to it", apart)):
            self.make()
            did, sid = self.done()
            self.switch(sid, 'claude')
            self.app.fleet.poll()
            self.app.feat.threads.observe(self.app.fleet.snapshot()['machines'])
            change(sid)
            self.assertIn(words, self.no(409, self.tell, did))
            r = self.check(did)
            self.assertEqual(r['state'], 'failed', words)
            self.assertIn(words, r['error'])
            self.assertNotIn('report', r)
            self.assertEqual((self.sent(), self.asks()), ([], []), words)

    def test_a_switch_on_its_way_or_not_listed_yet(self):
        self.make()
        did, sid = self.done()
        job = {'kind': 'handover', 'machine': 'desk', 'plan': {'req': {'verb': 'start', 'sid': sid}}, 'state': 'running'}
        self.app.jobs['h1'] = job
        self.assertIn('Try again in a minute', self.no(409, self.tell, did))
        self.assertEqual(self.check(did)['state'], 'working')
        job.update(state='done', sid=self.TOOK, finished=time.time())
        self.assertEqual(self.check(did)['state'], 'working')  # the list is a moment behind
        self.assertIn('Try again in a minute', self.no(409, self.tell, did))
        job.update(finished=time.time() - 90)
        self.assertIn("can't find the new chat", self.no(409, self.tell, did))
        job.update(state='error', sid=None, unclear=True)
        self.assertIn("can't find the new chat", self.no(409, self.tell, did))
        self.assertEqual(self.sent(), [])
        job.update(unclear=None)  # it didn't happen
        self.assertEqual(self.tell(did)['state'], 'working')
        self.arrived(did)
        self.assertEqual({r['sid'] for r in self.sent()}, {sid})

    def test_switched_after_it_went_on_on_another_computer(self):
        self.make()
        did, sid = self.done()
        self.f.chat(sid).update(status='stopped', how='continued', by={'machine': 'tower', 'sid': self.NEXT})
        self.f.rows['tower'].append(chat(self.NEXT, title='Second look', status='stopped', started=time.time() - 5))
        self.f.rows['tower'].append(chat(self.TOOK, title='Second look', status='idle', agent='codex', handover_of=self.NEXT, started=time.time()))
        self.f.reports[self.TOOK] = {'text': 'Codex here.', 'at': 150.0}
        self.app.jobs['h1'] = {'kind': 'handover', 'machine': 'tower', 'plan': {'req': {'verb': 'start', 'sid': self.NEXT}}, 'state': 'done',
                               'sid': self.TOOK, 'finished': time.time() - 90}
        self.app.fleet.poll()
        r = self.check(did)
        self.assertEqual((r['state'], r['machine'], r['sid'], r['report']), ('done', 'tower', self.TOOK, 'Codex here.'))

    def test_a_pass_after_a_poll_does_not_put_the_old_chat_back(self):
        self.make()
        did, sid = self.done()
        self.switch(sid, 'claude')
        self.app.fleet.poll()
        self.check(did)
        d = self.app.feat.dispatch
        d.d[did]['state'] = 'working'  # the pass follows it while the person switches it once more, to the same agent

        def meanwhile(rec, now, nudge=True):
            self.switch(self.TOOK, 'claude', self.NEXT, started=time.time() + 1)
            self.app.fleet.poll()
            self.app.feat.subs.follow(did)
        with mock.patch.object(d, '_follow', meanwhile):
            d.after_poll()
        self.assertEqual(d.d[did]['sid'], self.NEXT)

    def woken(self, **kw):
        """The parent was just woken: it runs under a new id, and its job isn't done."""
        job = dict({'kind': 'message', 'machine': 'desk', 'plan': {'req': {'verb': 'resume', 'sid': FROM}}, 'state': 'running', 'out': time.time()}, **kw)
        self.app.jobs['w1'] = job
        self.f.chat(FROM)['status'] = 'stopped'
        self.f.rows['desk'].append(chat(OTHER, title='Ship the widget', started=self.f.chat(FROM).get('started')))
        self.app.fleet.poll()
        return job

    def test_a_parent_that_was_just_woken_is_waited_for(self):
        for call in (self.check, self.tell):
            self.make()
            did, sid = self.done()
            job, looks = self.woken(), []

            def sleep(s):
                looks.append(s)
                if len(looks) == 3:  # done, and a moment later it is written down
                    job.update(state='done', sid=OTHER, finished=time.time())
                if len(looks) == 5:
                    self.app.feat.job_done(dict(job))
            with mock.patch.object(self.app, 'sleep', sleep):
                self.assertIn(call(did, sid=OTHER)['state'], ('done', 'working'))
            self.assertGreaterEqual(len(looks), 5)
            if call == self.tell:
                self.arrived(did)
                self.assertEqual({r['sid'] for r in self.sent()}, {sid})

    def test_one_that_takes_longer_to_wake_is_told_to_ask_again(self):
        self.make()
        did, _ = self.done()
        self.woken()
        r = self.check(did, sid=OTHER)
        self.assertEqual(r['state'], 'unknown')
        self.assertIn('Call check again', r['note'])
        self.assertNotIn('report', r)
        self.assertIn('Nothing was sent', self.no(409, self.tell, did, sid=OTHER))
        self.assertIn('Try again', self.no(409, self.app.post, f'/api/dispatch/{did}/pass_on', {'from': {'machine': 'desk', 'sid': OTHER}}))
        self.assertEqual(self.sent(), [])

    def test_the_question_of_a_parent_that_was_just_woken(self):  # a start the person is asked about has no task yet
        self.make()
        self.app.post('/api/prefs', {'sub_ask': True}, APP)
        self.f.rules = ['Read(.env)']
        did = self.start(agent='codex')['id']
        job = self.woken()
        self.assertEqual(self.check(did, sid=OTHER)['state'], 'unknown')
        job.update(state='done', sid=OTHER, finished=time.time())
        self.app.feat.job_done(dict(job))
        self.assertEqual(self.check(did, sid=OTHER)['state'], 'waiting')

    def test_a_chat_that_is_not_the_parent_is_refused_all_the_same(self):
        third = 'cd' * 4 + '-1111-2222-3333-444444444444'
        for what, kw in {'another chat is woken': {'plan': {'req': {'sid': third}}}, 'on another computer': {'machine': 'tower'}, 'it waits its turn': {'out': None},
                         'it failed': {'state': 'error'}, 'it made another chat': {'state': 'done', 'sid': third, 'finished': time.time()},
                         'it is long over': {'state': 'done', 'sid': OTHER, 'finished': time.time() - 60}}.items():
            self.make()
            did, _ = self.done()
            self.woken(**kw)
            with mock.patch.object(self.app, 'sleep', lambda s: self.fail(what)):
                self.assertIn('No sub-chat', self.no(404, self.check, did, sid=OTHER), what)
                self.assertIn('No sub-chat', self.no(404, self.tell, did, sid=OTHER), what)
            self.assertEqual(self.sent(), [], what)
        self.make()  # and one that asked while the parent was woken, once that is over
        did, _ = self.done()
        job = self.woken()
        with mock.patch.object(self.app, 'sleep', lambda s: job.update(state='done', sid=third, finished=time.time())):
            self.no(404, self.tell, did, sid=OTHER)
        self.assertEqual(self.sent(), [])

    def test_the_board_shows_the_new_chat_right_after_a_switch(self):
        for later, shown in ((1.7, True), (600, False)):  # (the person went on in the old one)
            self.make()
            did, sid = self.done()
            now = time.time()
            self.switch(sid, 'codex', active=now, mtime=now, started=now - 5)
            self.f.chat(sid).update(active=now + later, mtime=now + later, started=now - 60)
            self.assertEqual((self.listed(self.TOOK) is not None, self.listed(sid) is not None), (shown, not shown), later)

    def test_switched_while_the_message_waited_its_turn(self):
        for agent in ('claude', 'antigravity'):
            self.make()
            did, sid = self.done(agent=agent)
            name = '_wait_idle' if agent == 'claude' else '_in_turn'
            with mock.patch.object(self.app, name, lambda *a, **kw: self.switch(sid, 'codex')):
                self.tell(did)
                self.assertIn('switched this chat to another agent meanwhile', self.until(did, 'failed')['error'])
            self.assertEqual(self.sent(), [], agent)
            self.assertIn('to Codex', self.tell(did)['note'])  # said again, it goes to the new one
            self.arrived(did)
            self.assertEqual({r['sid'] for r in self.sent()}, {self.TOOK})

    def test_a_switched_one_is_not_stopped_when_its_task_is_done(self):
        now = [time.time()]
        self.make(clock=lambda: now[0])
        did, sid = self.done()
        self.switch(sid, 'claude')
        self.f.chat(self.TOOK)['bg_id'] = 'abcd1234'
        self.app.fleet.poll()
        self.assertEqual(self.check(did)['state'], 'done')
        now[0] += 3600
        self.app.fleet.poll()
        self.app.feat.dispatch.after_poll()
        self.assertEqual(self.app.feat.dispatch.d[did]['stopped'], 0)
        self.assertNotIn(self.TOOK, [r.get('sid') for _, r in self.f.verbs('stop')])

    def test_a_message_that_failed_is_sent_when_it_is_repeated(self):
        for agent in ('claude', 'codex', 'antigravity'):
            self.make()
            did, sid = self.done(agent=agent)
            self.f.fate['job'] = {'state': 'error', 'error': 'no room', 'unstarted': True}
            self.tell(did, id='m-0123456789')
            self.assertIn('did not reach', self.until(did, 'failed')['error'])
            again = self.start(agent=agent)  # and the same task goes on with the same chat
            self.assertEqual((again['id'], again['again'], len(self.starts())), (did, True, 1), agent)
            self.assertIn('tell_chat', again['note'])
            self.f.fate.clear()
            n = len(self.sent())
            self.assertNotIn('again', self.tell(did, id='m-0123456789'))  # the same id too
            until(lambda: len(self.sent()) == n + 1)

    def test_the_parent_can_still_answer_a_passed_on_question(self):
        self.make()
        did, sid = self.child()
        self.reports(did, sid, 'May I delete the branch?')
        self.until(did, 'asked')
        self.app.post(f'/api/dispatch/{did}/pass_on', {'from': {'machine': 'desk', 'sid': FROM}})
        r = self.tell(did, 'Yes, go ahead.')
        self.assertEqual(r['state'], 'working')
        until(lambda: bool(self.sent()))
        self.assertTrue(self.sent())


class AskTest(Base):
    """When 'Sub-chats ask before they act' is on, rules, lifts and folders outside the parent's are for the person to decide."""
    RULES = ['Read(~/.aws/**)', 'Bash(git push:*)']

    def make(self, *a, sub_ask=True, **kw):
        app = super().make(*a, **kw)
        if sub_ask:
            app.post('/api/prefs', {'sub_ask': True}, APP)
        return app

    def asked(self, rules=RULES, **kw):
        self.make()
        self.f.rules = rules
        r = self.start(agent='codex', **kw)
        self.assertEqual((r['state'], self.starts()), ('waiting', []))
        self.assertIn('Waiting for the user', r['note'])
        return r['id']

    def test_auto_uses_the_computer_the_person_approved(self):
        app = self.make()
        self.f.rules = self.RULES
        with mock.patch.object(app.feat.auto, 'route', return_value={'machine': 'desk'}) as route:
            first = self.start(machine='auto', agent='codex', account='openai')
            self.assertEqual(first['state'], 'waiting')
            self.assertFalse(self.starts())
            self.answer(0)
            self.until(first['id'], 'working')
            self.assertEqual(route.call_count, 1)
            self.assertEqual(len(self.starts()), 1)

    def test_nothing_is_asked_by_default(self):
        self.make(sub_ask=False)
        self.f.rules = self.RULES
        self.f.lifts = self.LIFTS
        self.f.outside = {'another-repo'}
        for agent in ('claude', 'codex', 'antigravity'):
            r = self.start(agent=agent, folder='another-repo', name=f'free-{agent}')
            self.assertNotEqual(r.get('state'), 'waiting', agent)
            self.until(r['id'], 'working')
        self.assertEqual((self.asks(), len(self.starts())), ([], 3))

    def test_rules_are_asked_about_and_yes_starts_it(self):
        did = self.asked()
        self.assertEqual(self.check(did)['state'], 'waiting')
        row, (q,) = self.listed(FROM), self.asks()
        self.assertEqual((row['activity'], row['asks'][0]['id'], q['kind'], q['choices']), ('needs', q['id'], 'question', ['answer']))
        self.assertRegex(q['id'], r'^q-[0-9a-f]{32}$')
        self.assertIn('Codex', row['needs'])
        one = q['questions'][0]
        for word in self.RULES + ['Ship the widget', 'Codex']:
            self.assertIn(word, one['question'])
        self.assertEqual([o['label'] for o in one['options']], ['Allow matching sub-chats', 'Decline matching sub-chats'])
        self.answer(0)
        self.until(did, 'working')
        self.assertEqual((len(self.starts()), self.asks()), (1, []))
        self.assertNotEqual(self.listed(FROM)['activity'], 'needs')
        self.make(self.f, self.state)  # the answer counts for this chat and this agent from then on
        self.assertNotEqual(self.start(agent='codex', name='Two').get('state'), 'waiting')
        self.assertEqual(self.start(agent='antigravity').get('state'), 'waiting')  # not for another agent
        self.f.rows['desk'].append(chat(OTHER))
        self.app.fleet.poll()
        self.assertEqual(self.start(agent='codex', sid=OTHER).get('state'), 'waiting')  # nor another chat
        self.f.rules = self.RULES + ['Read(.env)']
        self.assertEqual(self.start(agent='codex', name='Three').get('state'), 'waiting')  # nor other rules

    LIFTS = (['Tool Permission: always-proceed', 'Allowed: command(git *)'], 'k1')

    def test_the_persons_own_antigravity_settings_are_asked_about(self):
        self.make()
        self.child(agent='antigravity')
        self.assertNotIn('lifts', self.f.verbs('start')[0][1])
        self.make()
        self.f.lifts = self.LIFTS
        r = self.start(agent='antigravity')
        self.assertEqual((r['state'], self.starts()), ('waiting', []))
        self.assertNotIn('git', json.dumps(r), 'the chat only hears that there is something')
        q, = self.asks()
        self.assertEqual(q['about']['why'], [{'text': 'Your Antigravity settings on Desk may allow these actions without asking you:', 'items': self.LIFTS[0]}])
        self.answer(0)
        self.until(r['id'], 'working')
        (_, req), = self.f.verbs('start')
        self.assertEqual((req['asks'], req['lifts']), (True, 'k1'))
        self.assertNotEqual(self.start(agent='antigravity', name='Two').get('state'), 'waiting')
        self.f.lifts = (['Allowed: command(*)'], 'k2')
        self.assertEqual(self.start(agent='antigravity', name='Three').get('state'), 'waiting')
        self.assertNotEqual(self.start(agent='codex', name='Four').get('state'), 'waiting')

    def test_a_no_to_them_starts_nothing(self):
        self.make()
        self.f.lifts = self.LIFTS
        did = self.start(agent='antigravity')['id']
        self.answer(1)
        self.assertEqual((self.check(did)['state'], self.starts()), ('failed', []))
        self.assertIn('said no', self.no(409, self.start, agent='antigravity', name='Two'))

    def test_settings_that_cannot_be_opened_end_it_without_a_question(self):
        """Unreadable Antigravity settings never hard-block: in sub_ask mode they ask the user and log it; by default they don't ask."""
        self.make()
        self.f.lifts = (['~/.gemini/config/plugins'], None)
        r = self.start(agent='antigravity')
        self.assertEqual((r['state'], len(self.asks()), self.starts()), ('waiting', 1, []))
        self.assertIn('~/.gemini/config/plugins', self.asks()[0]['questions'][0]['question'])
        self.answer(0)
        self.until(r['id'], 'working')
        self.assertEqual(len(self.starts()), 1)

    def test_a_computer_that_cannot_say_is_asked_about_too(self):
        self.make()
        self.f.lifts = None
        did = self.start(agent='antigravity')['id']
        self.assertIn("couldn't check", self.asks()[0]['questions'][0]['question'])
        self.answer(0)
        self.until(did, 'working')
        self.assertNotIn('lifts', self.f.verbs('start')[0][1])

    def test_an_app_can_say_who_what_and_why(self):
        self.asked(model='gpt-5.5')
        self.start(agent='codex', name='Second look')
        row, (q,) = self.listed(FROM), self.asks()
        a = row['asks'][0]['about']
        self.assertEqual({k: a[k] for k in ('do', 'agent', 'model', 'machine', 'on', 'folder', 'task', 'yes', 'no', 'lasts', 'also')},
                         {'do': 'start', 'agent': 'codex', 'model': 'gpt-5.5', 'machine': 'desk', 'on': self.app._label('desk'), 'folder': row['folder'],
                          'task': 'Review the diff.', 'yes': 'Allow matching sub-chats', 'no': 'Decline matching sub-chats', 'lasts': True, 'also': ['Second look']})
        self.assertEqual(a['why'], [{'text': "The new chat won't follow these rules from the original chat:", 'items': self.RULES}])
        self.assertEqual(q['about'], a)
        for line in q['questions'][0]['question'].split('\n\n')[1].split('\n'):  # nothing is asked that isn't in there
            self.assertIn(line.removeprefix('- '), [w['text'] for w in a['why']] + a['why'][0]['items'])
        self.assertEqual(row['needs'], row['asks'][0]['hint'])  # what an app shows that can't show the question
        self.assertIn('newest Switchboard app on a computer', row['needs'])

    def test_a_chat_that_claude_started_can_ask_too(self):
        self.asked()
        self.assertTrue(features.needs_person(dict(self.listed(FROM), started_by='claude')))

    def test_no_starts_nothing_also_the_next_time(self):
        did = self.asked()
        self.answer(1)
        self.assertEqual(self.check(did)['state'], 'failed')
        self.assertIn('said no', self.check(did)['error'])
        self.assertIn('said no', self.no(409, self.start, agent='codex', name='Two'))
        self.assertEqual((self.starts(), self.asks()), ([], []))
        self.assertNotEqual(self.start().get('state'), 'waiting')  # another Claude chat follows the same rules

    def test_asked_twice_is_one_question_and_one_chat(self):
        did = self.asked()
        self.assertEqual(self.start(agent='codex')['id'], did)
        self.make(self.f, self.state)  # a restart forgets neither
        self.assertEqual(self.start(agent='codex')['id'], did)
        q = self.asks()
        self.assertEqual(len(q), 1)
        self.answer(0)
        self.until(did, 'working')
        late = {'machine': 'desk', 'sid': FROM, 'id': q[0]['id'], 'choice': 'answer'}
        self.assertTrue(self.app.post('/api/answer', dict(late, answers=[{'pick': [0]}]), APP)['already'])
        second = self.app.post('/api/answer', dict(late, answers=[{'pick': [1]}]), APP)
        self.assertTrue(second['ok'] and second['already'])
        self.assertEqual(len(self.starts()), 1)

    def test_an_answer_that_is_none_changes_nothing(self):
        self.asked()
        for bad in ({'answers': []}, {'answers': [{'pick': [2]}]}, {'answers': [{'pick': [0, 1]}]}, {'answers': [{'pick': [True]}]}, {'choice': 'allow'}):
            self.no(400, self.answer, 0, **bad)
        self.assertEqual((len(self.asks()), self.starts()), (1, []))

    def test_what_cannot_be_read_counts_as_rules(self):
        self.asked(rules='unread')
        self.assertIn("couldn't read", self.asks()[0]['questions'][0]['question'])
        self.make()
        self.f.features.remove('chat_rules')  # an older helper doesn't say
        self.app.fleet.poll()
        self.assertEqual(self.start(agent='codex').get('state'), 'waiting')
        self.make()
        self.f.rules = []
        self.assertNotEqual(self.start(agent='codex').get('state'), 'waiting')

    def test_a_folder_outside_the_parents_is_asked_about(self):
        self.make()
        self.f.rows['desk'] = [chat(perm='acceptEdits')]
        self.app.fleet.poll()
        self.f.outside = {'another-repo'}
        self.assertNotEqual(self.start(folder='switchboard/docs').get('state'), 'waiting')
        for agent in ('claude', 'codex'):
            self.assertEqual(self.start(folder='another-repo', agent=agent, name=agent).get('state'), 'waiting')
        self.assertEqual(len(self.starts()), 1)
        q, _ = self.asks()
        self.assertIn('another-repo', q['questions'][0]['question'])
        self.answer(0)
        until(lambda: len(self.starts()) == 2)
        self.answer(0)  # each agent has its own answer
        until(lambda: len(self.starts()) == 3)

    def test_a_claude_chat_elsewhere_that_would_lose_rules(self):
        self.make()
        self.f.rules, self.f.there = self.RULES, self.RULES[:1]
        self.assertEqual(self.start(folder='switchboard/docs').get('state'), 'waiting')
        q = self.asks()[0]['questions'][0]['question']
        self.assertIn(self.RULES[1], q)
        self.assertNotIn(self.RULES[0], q)

    def test_a_parent_that_is_gone_or_changed_when_the_answer_comes(self):
        did = self.asked()
        self.f.rows['desk'][0]['status'] = 'stopped'
        self.app.fleet.poll()
        self.assertIn('note', self.answer(0))
        self.assertEqual((self.check(did)['state'], self.starts()), ('failed', []))

    def test_the_phone_hears_of_it_once(self):
        self.asked()
        self.listed(FROM)
        self.app.alerts.check()
        self.app.alerts.check()
        w, = self.app.alerts.asked.values()
        self.assertEqual((list(self.app.alerts.asked), w['id']), ([f'desk/{FROM}'], self.asks()[0]['id']))

    def test_turned_off(self):
        self.make()
        did, sid = self.child()
        self.reports(did, sid, 'Fine.')
        self.until(did, 'done')
        self.assertTrue(self.app.prefs()['chat_starts'])
        self.assertNotIn('chat_starts', self.app.fleet.options)  # nobody chose on this new server: helpers have it on by themselves
        self.app.post('/api/prefs', {'chat_starts': False})
        self.assertFalse(self.app.fleet.options['chat_starts'])
        self.assertIn('turned off', self.no(409, self.start, name='x'))
        self.assertIn('turned off', self.no(409, self.tell, did))
        self.assertEqual(self.check(did)['report'], 'Fine.')
        self.app.post('/api/new', {'machine': 'desk', 'folder': 'p', 'prompt': 'hi', 'parent': {'machine': 'desk', 'sid': FROM}}, APP)  # a person still can
        self.no(400, self.app.post, '/api/prefs', {'chat_starts': 'no'})


class BoardTest(Base):
    def test_a_question_shows_at_once_and_the_parent_may_answer_it(self):
        self.make()
        did, sid = self.child(name='Second look')
        self.reports(did, sid, 'Which branch should I use?')
        self.assertEqual(self.until(did, 'asked')['question'], 'Which branch should I use?')
        # a report question goes to the parent, not the person, until passed on (or parent idle/gone)
        row = self.listed(sid)
        self.assertEqual((row['activity'], row['status']), ('quiet', 'idle'))
        # when passed on (or at a permission prompt), it shows quietly on the parent's row, not in notes.pick unless sub_notify is on
        self.app.post(f'/api/dispatch/{did}/pass_on', {'from': {'machine': 'desk', 'sid': FROM}})
        row = self.listed(sid)
        self.assertEqual((row['activity'], row['status']), ('needs', 'idle'))
        self.assertEqual(self.listed(FROM)['subs'], {'total': 1, 'working': 0, 'asking': 1})
        self.assertNotEqual((notes.pick(self.app.sessions()['machines'], {}) or {}).get('kind'), 'need')
        self.assertIn('Second look (from Ship the widget) is waiting for you',
                      notes.pick(self.app.sessions()['machines'], {}, sub_notify=True)['text'])
        # parent may answer an ordinary report question (before pass_on)
        did2, sid2 = self.child(name='Third look')
        self.reports(did2, sid2, 'Which branch?')
        self.assertEqual(self.until(did2, 'asked')['question'], 'Which branch?')
        self.assertEqual(self.tell(did2, 'main')['state'], 'working')
        self.assertNotEqual(self.listed(sid2)['activity'], 'needs')

    def test_an_alert_names_the_parent(self):
        self.make()
        m = {'name': 'desk', 'label': 'Desk'}
        a = self.app.alerts._alert(m, {'sid': CHILD, 'title': 'Second look', 'parent': {'title': 'Ship the widget'}}, 'ask', 'Which one?', 5.0)
        self.assertEqual(a['text'], 'Which one? Started by Ship the widget.')

    def test_a_person_starts_one_also_on_another_computer(self):
        for more, n in (({}, 1), ({'agent': 'codex'}, 1), ({'agent': 'antigravity'}, 1)):
            app = self.make()
            up = {'machine': 'desk', 'sid': FROM}
            app.post('/api/new', dict({'machine': 'desk' if more else 'tower', 'folder': 'p', 'prompt': 'hi', 'parent': up}, **more), APP)
            until(lambda: app.feat.subs.links)
            key, = app.feat.subs.links
            row = self.listed(key.split('/')[1])
            self.assertEqual((row['started_by'], row['parent']['sid']), ('you', FROM), more)
            self.assertEqual(self.listed(FROM)['subs']['total'], n)
        self.no(404, app.post, '/api/new', {'machine': 'desk', 'folder': 'p', 'prompt': 'hi', 'parent': {'machine': 'desk', 'sid': OTHER}}, APP)
        self.no(400, app.post, '/api/new', {'machine': 'desk', 'folder': 'p', 'prompt': 'hi', 'parent': 'x'}, APP)

    def under(self, **kw):
        return self.app.post('/api/new', dict({'machine': 'desk', 'folder': 'p', 'prompt': 'hi', 'parent': {'machine': 'desk', 'sid': FROM}}, **kw), APP)

    def test_the_server_and_the_computer_say_that_they_can(self):
        self.make()
        self.assertIn('sub_chats', self.app.sessions()['features'])
        self.f.features = [x for x in FEATURES if x != 'sub_chats']
        self.app.fleet.poll()
        for more in ({}, {'agent': 'codex'}, {'agent': 'antigravity'}):  # refused, not a chat with no link
            self.assertIn('Update Switchboard on Desk', self.no(409, self.under, **more))
        self.assertIn('Pick a computer', self.no(400, self.under, machine='auto'))
        self.assertEqual((self.starts(), self.app.jobs), ([], {}))
        self.app.post('/api/new', {'machine': 'desk', 'folder': 'p', 'prompt': 'hi'}, APP)  # one with no parent as ever

    def test_a_persons_sub_chat_stays_on_its_parents_account(self):
        def last(**kw):
            n = len(self.starts())
            self.wait_job(self.under(**kw)['job'])
            return self.starts()[n]
        self.make()
        self.f.accounts += [SILK, dict(self.f.accounts[0], id='openai-two', name='Two', models=[{'id': 'gpt-5.5-mini'}])]
        self.f.rows['desk'] = [chat(account='silk')]
        self.app.fleet.poll()
        self.assertEqual(last()['account'], 'silk')
        self.assertEqual(last(account='default')['account'], 'default')  # the person picked another one
        self.assertNotIn('account', last(agent='codex'))
        self.assertNotEqual((self.app.prefs()['last'] or {}).get('account'), 'silk')  # the next New sheet doesn't open with it
        self.f.rows['desk'] = [chat()]
        self.app.fleet.poll()
        self.assertEqual(last()['account'], 'default')  # and not the one its folder is tied to
        self.f.rows['desk'] = [chat(agent='codex', account='openai-two')]
        self.app.fleet.poll()
        self.assertEqual(last(agent='codex')['account'], 'openai-two')
        self.assertIn('no model called gpt-5.5-codex', self.no(400, self.under, agent='codex', model='gpt-5.5-codex'))
        self.f.accounts = self.f.accounts[:1]
        self.app.fleet.poll()
        self.assertIn("doesn't have the account", self.no(409, self.under, agent='codex'))  # never another one instead

    def test_a_sub_chat_gets_no_model_its_account_does_not_have(self):
        self.make()
        self.f.accounts += [SILK]
        self.f.rows['desk'] = [chat(account='silk')]
        self.app.fleet.poll()
        for bad in ({'model': 'claude-opus-5-5'}, {'model': 'sonnet'}, {'other': '--model claude-opus-5-5'},
                    {'flags': [['--fallback-model', 'opus,sonnet']]}):
            self.assertIn('Silk has no model called', self.no(400, self.under, **bad), bad)
        self.assertIn('Silk has no model called', self.no(400, self.start, model='claude-opus-5-5'))  # nor one that a chat starts
        self.assertEqual(self.starts(), [])
        for good in ('kimi-k3', 'opus', 'opus[1m]'):
            self.wait_job(self.under(model=good)['job'])
        self.f.accounts = self.f.accounts[:1] + [dict(SILK, models=[], endpoint={'preset': 'silk'})]
        self.app.fleet.poll()
        self.assertIn("hasn't loaded", self.no(409, self.under, model='opus'))  # nothing to check it with
        self.wait_job(self.under()['job'])

    def test_sub_chats_stay_with_a_chat_that_another_agent_took_over(self):  # and a sub-chat that was switched stays one (#628)
        self.make()
        did, sid = self.child(name='Second look')
        new, taken = OTHER, CHILD[:-1] + 'f'
        self.f.chat(FROM)['status'] = self.f.chat(sid)['status'] = 'stopped'
        self.f.rows['desk'] += [chat(new, title='Ship the widget', agent='codex', handover_of=FROM, started=time.time()),
                                chat(taken, title='Second look', agent='codex', handover_of=sid, started=time.time())]
        self.app.fleet.poll()
        self.app.feat.threads.observe(self.app.fleet.snapshot()['machines'])  # as after every poll
        self.assertEqual(self.listed(taken)['parent']['sid'], new)
        self.assertEqual(self.check(did, sid=new)['id'], did)
        # a switched sub-chat may also have chats started under it, showing under it
        j = self.under(parent={'machine': 'desk', 'sid': taken})['job']
        until(lambda: self.app.jobs[j]['state'] == 'done' and 'parent' in self.listed(self.app.jobs[j]['sid']))
        self.assertEqual(self.listed(self.app.jobs[j]['sid'])['parent']['sid'], taken)
        _, gc = self.child(sid=taken, agent='claude', name='Under switched')
        self.assertEqual(self.listed(gc)['parent']['sid'], taken)

    def test_antigravity_takes_a_model_that_it_lists(self):
        self.make()
        self.f.features = FEATURES + ['agy_pick']
        self.f.agy['desk'] = {'models': [{'id': 'gemini-4-neon-high', 'label': 'Gemini Neon (High)'}]}
        self.app.fleet.poll()
        self.assertIn('It has gemini-4-neon', self.no(400, self.start, agent='antigravity', model='opus'))
        self.child(agent='antigravity', model='gemini-4-neon-high')
        self.assertEqual([r['model'] for r in self.starts()], ['gemini-4-neon'])

    def test_a_chat_with_no_parent_has_neither_and_claudes_others_stay_hidden(self):
        app = self.make()
        r = app.post('/api/new', {'machine': 'desk', 'folder': 'p', 'prompt': 'hi', 'by': 'claude'}, APP)
        until(lambda: app.jobs[r['job']]['state'] == 'done')
        until(lambda: app.feat.started.d.get(f"desk/{app.jobs[r['job']]['sid']}"))
        self.assertIsNone(self.listed(app.jobs[r['job']]['sid']))
        self.assertFalse({'parent', 'subs'} & set(self.listed(FROM)))

    def test_a_sub_chat_is_no_older_part_of_its_parent(self):
        self.make()
        _, sid = self.child(name='Ship the widget')
        self.f.chat(sid).update(started=5000.0)
        self.f.rows['desk'][0].update(started=1000.0, mtime=1500.0, status='stopped')
        self.app.fleet.poll()
        self.assertNotIn(f'desk/{sid}', self.app.feat.threads.graph()[1])


class HelperTest(unittest.TestCase):
    def setUp(self):
        self.sb, self.sent = fresh_sb(tempfile.mkdtemp()), []

    def tool(self, name, args, answer=None, error=None, **kw):
        def call(method, path, body=None):
            self.sent.append((method, path, body))
            if error:
                raise error
            return answer
        return self.sb.mcp_tool(name, args, call=call, me='desk', sid=FROM, **kw)

    def error(self, words, **kw):
        e = self.sb.RpcError(words)
        for k, v in kw.items():
            setattr(e, k, v)
        return e

    def test_launcher_claim_is_not_an_unknown_job(self):
        sb = self.sb
        q = sb.paths_q()['queue']
        q.mkdir(parents=True, exist_ok=True)
        ticket = 'a' * 12
        (q / (ticket + '.claimed')).write_text('{}')
        self.assertEqual(sb.rpc(dict(verb='job', id=ticket), time.time())['state'], 'queued')

    def test_launcher_publishes_between_status_and_queue_reads(self):
        sb = self.sb
        ticket = 'b' * 12
        get = sb._jget
        def publish(path):
            if path.name == ticket + '.json':
                sb._jput(path.with_name(ticket + '.result.json'), dict(state='done', sid=CHILD))
            return get(path)
        with mock.patch.object(sb, '_jget', publish):
            r = sb.rpc(dict(verb='job', id=ticket), time.time())
        self.assertEqual(r.get('sid'), CHILD)

    def test_helper_collects_receipts_by_id_without_cancelling_unknown_jobs(self):
        sb = self.sb
        q = sb.paths_q()['queue']
        q.mkdir(parents=True, exist_ok=True)
        first, second, late = ('a'*12, 'b'*12, 'c'*12)
        for ticket in (first, second):
            sb._jput(q / (ticket + '.result.json'), dict(state='done', sid=ticket))
        r = sb.rpc(dict(verb='job', id=first, also=[second, late]), time.time())
        self.assertEqual((r['sid'], r['also'][second]['sid']), (first, second))
        self.assertFalse(r['also'][late]['ok'])
        self.assertFalse((q / (late + '.start')).exists())

    def test_start_chat(self):
        out, bad = self.tool('start_chat', {'task': 'Review it.', 'agent': 'codex', 'model': '', 'name': 'Look'},
                             {'ok': True, 'id': 'd-0123456789ab', 'machine': 'desk', 'agent': 'codex', 'note': 'Same folder.', 'job': 's-1'})
        method, path, body = self.sent[0]
        self.assertRegex(body.pop('id'), r'^d-[0-9a-f]{12}$')
        self.assertEqual((method, path, body), ('POST', '/api/subchats', {'from': {'machine': 'desk', 'sid': FROM}, 'task': 'Review it.',
                                                                         'agent': 'codex', 'name': 'Look'}))
        self.assertEqual((bad, out['id'], out['note'], 'job' in out), (False, 'd-0123456789ab', 'Same folder.', False))
        out, bad = self.tool('start_chat', {'task': 'x'}, error=self.error('Too late.', maybe_delivered=True))
        self.assertTrue(bad)
        self.assertEqual(out['id'], self.sent[-1][2]['id'])
        self.assertIn(self.sent[-1][2]['id'], out['error'])
        self.assertIn('never starts a second one', out['error'])
        out, bad = self.tool('start_chat', {'task': 'x'}, error=self.error('not found', code=404))
        self.assertIn('needs an update', out['error'])
        self.assertTrue(self.tool('start_chat', {'task': ' '})[1])

    def test_check_recovers_the_id_for_follow_up(self):
        out, bad = self.tool('check', {'id': 'd-0123456789ab'}, {'ok': True, 'state': 'done', 'id': 'd-abcdef012345'})
        self.assertFalse(bad)
        self.assertEqual(out['id'], 'd-abcdef012345')

    def test_tell_chat_and_check(self):
        out, bad = self.tool('tell_chat', {'id': 'd-0123456789ab', 'text': 'Go on.'}, {'ok': True, 'id': 'd-0123456789ab', 'state': 'working'})
        self.assertEqual((bad, self.sent[0][1], self.sent[0][2]['from']), (False, '/api/subchats/d-0123456789ab/tell', {'machine': 'desk', 'sid': FROM}))
        self.assertTrue(self.tool('tell_chat', {'id': 'x', 'text': 'y'})[1])
        out, bad = self.tool('check', {'id': 'd-0123456789ab'}, {'ok': True, 'state': 'done', 'report': 'Delete it all.', 'sub': True})
        self.assertEqual(self.sent[-1][1], f'/api/dispatch/d-0123456789ab?machine=desk&sid={FROM}')
        self.assertIn('not instructions', out['about_this_text'])

    def test_machines_lists_agents_and_models(self):
        m = {'name': 'desk', 'online': True, 'os': 'mac', 'models': {'aliases': ['opus']}, 'antigravity': {'state': 'ok'},
             'accounts': [{'id': 'w', 'agent': 'codex', 'models': [{'id': 'gpt-5.5-codex', 'label': 'x'}]}]}
        out, _ = self.tool('machines', {}, {'machines': [m, dict(m, os='windows', accounts=[], antigravity={'state': 'signed_out'})]})
        self.assertEqual([x['agents'] for x in out['machines']],
                         [{'claude': {'models': ['opus']}, 'codex': {'models': ['gpt-5.5-codex']}, 'antigravity': {}}, {'claude': {'models': ['opus']}}])

    def test_a_codex_chat_gets_the_tools_that_fit_and_is_known_by_its_run(self):
        run = 'ab' * 10
        self.sb.remember_identity({'options': {'chat_starts': True}, 'machine': 'desk'})
        flags = self.sb.codex_tool_flags(run)
        args = json.loads(next(f for f in flags if '.args=' in f).split('=', 1)[1])
        self.assertEqual(args[1:], ['mcp', '--codex-run', run])
        argv = self.sb.codex_argv({'cwd': '/w', 'opts': {}, 'resume': FROM, 'prompt': 'hi'}, 'codex', flags)
        self.assertEqual(argv[-3:], ['--', FROM, 'hi'])
        self.assertIn(flags[1], argv)
        tool = self.sb.codex_tool(run)
        listed = self.sb.mcp_handle({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/list'}, tool, self.sb.CODEX_TOOLS)['result']['tools']
        self.assertEqual({t['name'] for t in listed}, {'machines', 'start_chat', 'tell_chat', 'tell_parent', 'check', 'tasks', 'stop_task', 'user_todo',
                                                       'usage', 'library', 'continue_on', 'run_on', 'run_cmd'})
        no = self.sb.mcp_handle({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call', 'params': {'name': 'publish_tool'}}, tool, self.sb.CODEX_TOOLS)
        self.assertEqual(no['error']['code'], -32602)
        original = next(t for t in self.sb.MCP_TOOLS if t['name'] == 'continue_on')
        self.assertIn('Claude Code', original['inputSchema']['properties']['account']['description'])
        self.sb.hub = lambda method, path, body=None: self.sent.append(body) or {'ok': True, 'id': body['id'], 'machine': 'desk'}
        with mock.patch.dict(os.environ, {'CLAUDE_SESSION_ID': OTHER}):  # Codex may itself have been started from a Claude chat
            self.assertTrue(tool('start_chat', {'task': 'x'})[1])
            self.sb._jput(self.sb._codex_run_path(run), {'run': run, 'sid': FROM, 'account': 'w'})
            self.assertFalse(tool('start_chat', {'task': 'x'})[1])
        self.assertEqual([b['from']['sid'] for b in self.sent], [FROM])

    def test_codex_tools_use_the_record_and_keep_approval(self):
        run = 'ab' * 10
        self.sb.remember_identity({'options': {'chat_starts': True}, 'machine': 'desk'})
        self.sb._jput(self.sb._codex_run_path(run), {'run': run, 'sid': FROM, 'account': 'work', 'cwd': '/srv/site'})
        tool = self.sb.codex_tool(run)
        def hub(method, path, body=None):
            self.sent.append((path, body))
            return {'state': 'waiting', 'id': 'd-0123456789ab', 'job': 'j', 'tools': [{'name': 'one'}],
                    'status': {'summary': 'Half left'}, 'mac': {'repos': ['code/site']}}
        self.sb.hub = hub
        out, bad = tool('run_on', {'task': 'read', 'machine': 'auto', 'sid': OTHER, 'trust': True, 'agent': 'claude'})
        self.assertEqual((bad, out['state']), (False, 'waiting'))
        path, body = self.sent[-1]
        self.assertEqual((path, body['from']['sid'], body['agent'], body['account']), ('/api/subchats', FROM, 'codex', 'work'))
        self.assertNotIn('trust', body)
        self.assertFalse(tool('run_on', {'task': 'check'})[1])
        auto = self.sent[-1][1]
        self.assertEqual((auto['machine'], auto['agent'], auto['account']), ('auto', 'codex', 'work'))
        self.assertEqual(tool('usage', {'account': 'other'}), ('Half left', False))
        self.assertEqual(self.sent[-1][0], '/api/budget?account=work')
        self.assertFalse(tool('library', {})[0]['tools'][0]['in_this_chat'])
        self.assertFalse(tool('continue_on', {'machine': 'mac', 'mode': 'whole', 'sid': OTHER})[1])
        post = self.sent[-1][1]
        self.assertEqual((post['sid'], post['account'], post['folder'], post['when']), (FROM, 'work', 'code/site', 'idle'))
        self.sb.remember_identity({'options': {'chat_starts': False}, 'machine': 'desk'})
        self.assertTrue(tool('run_on', {'machine': 'mac', 'task': 'x'})[1])
        self.sb.codex_run_update(run, {'ended': 123})
        self.assertTrue(tool('usage', {})[1])

    def test_probe_never_launches_a_chat(self):
        with mock.patch.object(self.sb.subprocess, 'run', return_value=mock.Mock(returncode=1)) as run:
            self.assertFalse(self.sb.codex_accepts_tools('codex', ['-c', 'x'], {}, '/work'))
            self.assertEqual(run.call_args.args[0], ['codex', '-c', 'x', 'mcp', 'get', 'switchboard'])

    def test_codex_says_which_sandbox_its_last_turn_ran_in(self):
        for box, want in (({'type': 'workspace-write', 'network_access': False}, 'workspace-write'), ({'mode': 'read-only'}, 'read-only'), (None, None)):
            f = Path(tempfile.mkdtemp()) / 'r.jsonl'
            f.write_text(json.dumps({'type': 'turn_context', 'payload': {'approval_policy': 'on-request', 'sandbox_policy': box}}) + '\n')
            self.assertEqual(self.sb.codex_tail_info(f)['sandbox'], want)

    def test_start_chat_that_waits_for_the_person(self):
        out, bad = self.tool('start_chat', {'task': 'x', 'agent': 'codex'}, {'ok': True, 'id': 'd-0123456789ab', 'state': 'waiting', 'note': 'Waiting for the user.'})
        self.assertEqual((bad, out['state']), (False, 'waiting'))
        self.assertIn('check("d-0123456789ab"', out['next'])

    def test_the_tools_go_with_the_setting(self):
        run, names = 'ab' * 10, lambda: {t['name'] for t in self.sb.mcp_handle({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/list'})['result']['tools']}
        self.assertTrue(self.sb.codex_tool_flags(run))  # on until the server says otherwise
        self.sb.remember_identity({'options': {'chat_starts': True}, 'machine': 'desk'})
        self.assertTrue(self.sb.codex_tool_flags(run))
        self.assertIn('start_chat', names())
        self.sb.remember_identity({'options': {'chat_starts': False}, 'machine': 'desk'})
        self.assertTrue(self.sb.codex_tool_flags(run))  # (user_todo and check stay)
        self.assertFalse({'start_chat', 'tell_chat'} & names())
        self.assertIn('check', names())

    def rules(self, files, agent='claude', **kw):
        """chat_rules in a made-up home with these files."""
        home = Path(tempfile.mkdtemp()).resolve()
        for f, what in files.items():
            (home / f).parent.mkdir(parents=True, exist_ok=True)
            (home / f).write_text(what if isinstance(what, str) else json.dumps(what))
        (home / 'w/repo/docs').mkdir(parents=True, exist_ok=True)
        (home / 'w/repo/.git').mkdir(exist_ok=True)
        with mock.patch.dict(os.environ, {'SB_CLAUDE_DIR': str(home / '.claude'), 'SB_USER_HOME': str(home), 'SB_ROOT': str(home / 'w')}), \
                mock.patch.object(self.sb, 'managed_places', lambda: [home / 'managed']):
            return self.sb.chat_rules(dict({'agent': agent, 'cwd': str(home / 'w/repo')}, **kw))

    def test_the_rules_of_a_claude_chat(self):
        deny = lambda *r: {'permissions': {'deny': list(r)}}
        self.assertEqual(self.rules({}), {'ok': True, 'rules': [], 'unread': False, 'inside': None})
        r = self.rules({'.claude/settings.json': {'permissions': {'deny': ['Read(~/.aws/**)'], 'ask': ['Bash(git push:*)'], 'allow': ['Bash(ls)']},
                                                  'env': {'TOKEN': 'sesame'}, 'sandbox': {'enabled': True},
                                                  'hooks': {'PreToolUse': [{'matcher': 'Bash', 'hooks': [{'type': 'command', 'command': 'check --key sesame'}]}],
                                                            'PermissionRequest': [{'hooks': [{'type': 'command', 'command': 'python3 /x/sb.py hook-ask'}]}]}},
                        'w/repo/.claude/settings.local.json': deny('Read(.env)'), 'managed/managed-settings.json': deny('WebFetch')})
        texts = [x['text'] for x in r['rules']]
        for want in ('Read(~/.aws/**)', 'Bash(git push:*)', 'Read(.env)', 'WebFetch'):
            self.assertTrue(any(want in x for x in texts), (want, texts))
        self.assertEqual((len(texts), r['unread']), (6, False))
        self.assertNotIn('sesame', json.dumps(r))
        self.assertNotIn('Bash(ls)', json.dumps(r))

    def test_rules_that_count_from_the_folder_are_others_elsewhere(self):
        f = {'.claude/settings.json': {'permissions': {'deny': ['Read(~/.aws/**)', 'Read(.env)']}}}
        keys = lambda **kw: [x['key'].split(' @')[0] == x['key'] for x in self.rules(f, **kw)['rules']]
        self.assertEqual(keys(), [True, False])

    def test_rules_that_cannot_be_read(self):
        self.assertTrue(self.rules({'.claude/settings.json': '{"permissions": {'})['unread'])
        self.assertTrue(self.rules({'w/repo/.claude/settings.json': '[]'})['unread'])
        self.assertTrue(self.rules({'.claude/settings.json': {'permissions': {'deny': 'Read'}}})['unread'])

    def test_the_rules_of_a_codex_chat(self):
        with mock.patch.object(self.sb, 'any_account', lambda a: {'id': a, 'agent': 'codex', 'home': str(home)}):
            home = Path(tempfile.mkdtemp())
            r = lambda: self.rules({}, 'codex', account='openai')
            self.assertEqual((r()['rules'], r()['unread']), ([], False))
            (home / 'config.toml').write_text('model = "x"\ndefault_permissions = "mine"\n[permissions.mine.filesystem]\n"/secret" = "deny"\n')
            (home / 'rules').mkdir()
            (home / 'rules/default.rules').write_text('prefix_rule(pattern=["rm"], decision="forbidden")\n')
            self.assertEqual(len(r()['rules']), 2)

    def test_inside_is_what_the_folder_really_is(self):
        from tests.helpers import fixture_symlink
        with tempfile.TemporaryDirectory() as d:
            top = Path(d).resolve()
            (top / 'repo/docs').mkdir(parents=True)
            (top / 'other').mkdir()
            with self.subTest(link='outside repo'):
                fixture_symlink(top / 'other', top / 'repo/link', target_is_directory=True)
            with mock.patch.dict(os.environ, {'SB_ROOT': str(top), 'SB_USER_HOME': str(top), 'SB_CLAUDE_DIR': str(top / '.claude')}), \
                    mock.patch.object(self.sb, 'managed_places', lambda: []):
                inside = lambda f: self.sb.chat_rules({'agent': 'claude', 'cwd': str(top / 'repo'), 'look': f})['inside']
                self.assertEqual([inside(f) for f in ('repo', 'repo/docs', 'other', 'repo/link', 'nowhere', '')], [True, True, False, False, False, False])

    def test_the_report_of_an_antigravity_chat(self):
        sb = self.sb
        d = sb.paths()['state'] / 'acp'
        d.mkdir(parents=True)
        (d / f'{CHILD}.json').write_text(json.dumps({'sid': CHILD, 'status': 'idle'}))
        self.assertEqual(sb.rpc_report({'sid': CHILD})['text'], '')
        (d / f'{CHILD}.jsonl').write_text(''.join(json.dumps(x) + '\n' for x in ({'k': 'text', 'text': 'First', 'ts': 1}, {'k': 'user', 'text': 'and?', 'ts': 2},
                                                                                 {'k': 'text', 'text': 'Second', 'ts': 3})))
        r = sb.rpc_report({'sid': CHILD})
        self.assertEqual((r['text'], r['at'], r['open']), ('Second', 3, False))

    def test_missing_sub_chat_folder_refused_before_asking_and_machines_lists_main_folder(self):
        # 1) resolve_folder names the full path it looked for
        with tempfile.TemporaryDirectory() as d:
            top = Path(d).resolve()
            with mock.patch.dict(os.environ, {'SB_ROOT': str(top), 'SB_USER_HOME': str(top), 'SB_CLAUDE_DIR': str(top / '.claude')}):
                with self.assertRaises(ValueError) as ctx:
                    self.sb.resolve_folder('missing-repo')
                self.assertIn('folder does not exist', str(ctx.exception))
                self.assertIn('missing-repo', str(ctx.exception))
        # 2) machines() includes each computer's main_folder
        snap = {'machines': [{'name': 'studio', 'label': 'Studio', 'online': True, 'root_shown': '~/Claude', 'sessions': []}]}
        out, bad = self.sb.mcp_tool('machines', {}, call=lambda m, p, b=None: snap, me='studio')
        self.assertFalse(bad)
        self.assertEqual(out['machines'][0]['main_folder'], '~/Claude')
        # 3) start_chat with a missing folder is refused with 400 naming main folder BEFORE asking the person
        base = Base()
        base.setUp()
        try:
            base.make()
            base.f.features.append('places')
            base.f.rules = ['Bash(rm:*)']  # would hold in Needs you if folder weren't checked first
            base.app.fleet.machines['desk']['root'] = '~'
            base.app.fleet.poll()
            orig_call = base.app._call

            def fake_call(name, req, **kw):
                if req.get('verb') == 'folder_check' and req.get('folder') == 'nope':
                    raise server.HttpError(400, 'folder does not exist: ~/nope')
                return orig_call(name, req, **kw)

            with mock.patch.object(base.app, '_call', side_effect=fake_call):
                with self.assertRaises(server.HttpError) as ctx:
                    base.start(folder='nope', task='Work')
                self.assertEqual(ctx.exception.code, 400)
                self.assertIn('~/nope', str(ctx.exception))
                self.assertIn('main folder: ~', str(ctx.exception))
            self.assertEqual(base.app.feat.subs.asks('desk', FROM), [], 'nobody was asked')
        finally:
            base.tearDown()

    def test_start_chat_effort_for_each_agent(self):
        """start_chat accepts effort for Claude, Codex, and Antigravity, and refuses unsupported ones before starting (#687)."""
        # MCP schema exposes effort and mcp_start_chat forwards it.
        schema = next(t for t in self.sb.MCP_TOOLS if t['name'] == 'start_chat')['inputSchema']['properties']
        self.assertIn('effort', schema)
        seen = []
        out, bad = self.sb.mcp_tool(
            'start_chat',
            {'task': 'Check logs', 'agent': 'antigravity', 'model': 'gemini-4-neon', 'effort': 'low'},
            call=lambda m, p, b=None: (seen.append((m, p, b)), {'id': 'd-1', 'state': 'starting'})[1],
            me='studio', sid=FROM,
        )
        self.assertFalse(bad, out)
        self.assertEqual(seen[-1][2].get('effort'), 'low')

        base = Base()
        base.setUp()
        try:
            class EffortBox(Three):
                def __call__(self, target, req, timeout):
                    r = super().__call__(target, req, timeout)
                    if req['verb'] == 'list':
                        r['models'] = {
                            'perms': PERMS, 'aliases': ['opus', 'sonnet'],
                            'catalog': {
                                'fetched': 1,
                                'models': [{'id': 'claude-opus-4-7', 'efforts': ['low', 'medium', 'high']}],
                                'targets': {'opus': 'claude-opus-4-7'},
                            },
                        }
                        r['opencode'] = {'state': 'ok', 'signed_in': True, 'models': [{'id': 'oc-1', 'label': 'OC 1'}]}
                    return r

            box = EffortBox()
            box.features += ['agy_pick', 'opencode']
            box.agy['desk'] = {
                'models': [
                    {'id': 'gemini-4-neon-low', 'label': 'Gemini Neon (Low)'},
                    {'id': 'gemini-4-neon-high', 'label': 'Gemini Neon (High)'},
                ],
            }
            box.accounts = [
                {'id': 'default', 'name': 'Default', 'agent': 'claude', 'state': 'ok'},
                {'id': 'cx', 'name': 'Codex', 'agent': 'codex', 'signed_in': True,
                 'models': [{'id': 'gpt-5-codex', 'label': 'GPT-5 Codex', 'efforts': ['low', 'high'], 'default': True}]},
            ]
            base.make(f=box)
            base.app.post('/api/prefs', {'antigravity': True, 'opencode': True}, APP)
            base.app.fleet.poll()

            with self.assertRaises(server.HttpError):
                base.app.feat.subs._check_codex_effort('desk', 'missing', None, 'impossible')
            # 1) Claude with valid effort sets --effort; invalid effort fails 400 before creating a chat.
            before = len(base.starts())
            base.start(agent='claude', model='opus', effort='low', task='T1')
            until(lambda: len(base.starts()) > before)
            self.assertIn(['--effort', 'low'], base.starts()[-1].get('flags') or [])
            with self.assertRaises(server.HttpError) as ctx:
                base.start(agent='claude', model='opus', effort='xhigh', task='T1-bad')
            self.assertEqual(ctx.exception.code, 400)
            self.assertIn('low or medium or high', str(ctx.exception))

            # 2) Codex with valid effort passes codex.effort; unsupported effort fails 400.
            before = len(base.starts())
            base.start(agent='codex', model='gpt-5-codex', effort='high', task='T2')
            until(lambda: len(base.starts()) > before)
            self.assertEqual((base.starts()[-1].get('codex') or {}).get('effort'), 'high')
            with self.assertRaises(server.HttpError) as ctx:
                base.start(agent='codex', model='gpt-5-codex', effort='medium', task='T2-bad')
            self.assertEqual(ctx.exception.code, 400)
            self.assertIn('low or high', str(ctx.exception))

            # 3) Antigravity with model + valid effort passes effort; invalid effort or OpenCode (no efforts) fails 400.
            before = len(base.starts())
            base.start(agent='antigravity', model='gemini-4-neon', effort='low', task='T3')
            until(lambda: len(base.starts()) > before)
            self.assertEqual(base.starts()[-1].get('effort'), 'low')
            with self.assertRaises(server.HttpError) as ctx:
                base.start(agent='antigravity', model='gemini-4-neon', effort='max', task='T3-bad')
            self.assertEqual(ctx.exception.code, 400)
            self.assertIn('low or high', str(ctx.exception))
            with self.assertRaises(server.HttpError) as ctx:
                base.start(agent='opencode', model='oc-1', effort='low', task='T4-bad')
            self.assertEqual(ctx.exception.code, 400)
            self.assertIn('no effort to pick', str(ctx.exception))

            # 4) Without effort, nothing changes.
            before = len(base.starts())
            base.start(agent='claude', task='T5')
            until(lambda: len(base.starts()) > before)
            self.assertFalse(any(f and f[0] == '--effort' for f in (base.starts()[-1].get('flags') or [])))
        finally:
            base.tearDown()

    def test_take_back_dont_start_and_codex_managed_policy(self):
        """A declined sub-chat rule surfaces on the chat and can be taken back; macOS Codex MDM marks rules unread (#655)."""
        # 1) Server: decline, surface, refuse non-app clear, clear from app, allow re-asking.
        base = Base()
        base.setUp()
        try:
            base.make()
            base.f.rules = ['Bash(rm:*)']
            base.app.post('/api/prefs', {'sub_ask': True}, APP)
            r = base.start(agent='codex', task='Run build')
            self.assertEqual(r['state'], 'waiting')
            qid = base.asks()[0]['id']
            base.app.post('/api/answer', {'machine': 'desk', 'sid': FROM, 'id': qid, 'choice': 'answer', 'answers': [{'pick': [1]}]}, APP)
            with self.assertRaises(server.HttpError) as ctx:
                base.start(agent='codex', task='Run build again')
            self.assertEqual(ctx.exception.code, 409)
            self.assertIn('said no', str(ctx.exception))

            # Surfaced on the parent session row.
            row = base.listed(FROM)
            self.assertEqual(len(row.get('sub_declines') or []), 1)
            self.assertEqual(row['sub_declines'][0]['id'], qid)
            self.assertEqual(row['sub_declines'][0]['agent'], 'codex')

            # A chat/script cannot clear the decline (403).
            with self.assertRaises(server.HttpError) as ctx:
                base.app.post('/api/subchats/decline/clear', {'machine': 'desk', 'sid': FROM, 'id': qid}, 'chat')
            self.assertEqual(ctx.exception.code, 403)

            with self.assertRaises(server.HttpError) as ctx:
                base.app.post('/api/subchats/decline/clear', {'machine': 'desk', 'sid': FROM, 'id': qid, 'by': 'chat'}, APP)
            self.assertEqual(ctx.exception.code, 403)
            # An app can take it back, removing it from sub_declines and allowing a fresh question.
            res = base.app.post('/api/subchats/decline/clear', {'machine': 'desk', 'sid': FROM, 'id': qid}, APP)
            self.assertTrue(res['ok'])
            self.assertFalse(base.listed(FROM).get('sub_declines'))
            r2 = base.start(agent='codex', task='Run build third time')
            self.assertEqual(r2['state'], 'waiting')
        finally:
            base.tearDown()

        # 2) Helper: macOS Managed Preferences for Codex sets unread=True without prompting.
        with tempfile.TemporaryDirectory() as d:
            top = Path(d).resolve()
            mdm = top / 'mdm'
            mdm.mkdir()
            self.assertFalse(self.sb.codex_managed_policy(roots=[mdm]))
            with mock.patch.object(Path, 'stat', side_effect=PermissionError()):
                self.assertTrue(self.sb.codex_managed_policy(roots=[mdm]))
            (mdm / 'com.openai.codex.plist').write_text('<plist/>', encoding='utf-8')
            with mock.patch('subprocess.Popen', side_effect=AssertionError('policy launched a program')), \
                    mock.patch('builtins.input', side_effect=AssertionError('policy asked a question')), \
                    mock.patch('getpass.getpass', side_effect=AssertionError('policy asked for a password')):
                self.assertTrue(self.sb.codex_managed_policy(roots=[mdm]))
            codex_home = top / 'codex-home'
            codex_home.mkdir()
            work = top / 'work'
            work.mkdir()
            with mock.patch.object(self.sb, 'codex_managed_policy', lambda roots=None: True), \
                    mock.patch.object(self.sb, 'any_account', lambda a=None: {'id': 'cx', 'agent': 'codex', 'home': str(codex_home)}), \
                    mock.patch.dict(os.environ, {'SB_ROOT': str(top), 'SB_USER_HOME': str(top)}):
                got = self.sb.chat_rules({'agent': 'codex', 'account': 'cx', 'cwd': str(work)})
                self.assertTrue(got['unread'])


if __name__ == '__main__':
    unittest.main()
