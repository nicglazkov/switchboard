"""POST /api/handover (server/server.py handover, #628): a chat goes on with another model, or another agent takes over.
The computer is a scripted stand-in."""
import json, subprocess, time, unittest
from tests import test_server_jobs as jobs
from tests.test_server import sess
from tests.test_server_jobs import Machine, SID, server

ME = 'antigravity'
NEW = 'cc' * 4 + '-1111-2222-3333-444444444444'


class Desk(Machine):
    def __init__(self):
        super().__init__()
        self.features = ['handover', 'start_id', 'accounts', 'relaunch', 'busy', 'codex', ME, 'answer']
        self.row, self.more, self.now = {'kind': 'background', 'status': 'idle', 'mtime': time.time() - 60}, [], {'live': False, 'status': 'idle'}
        self.lost, self.no, self.job = 0, None, None

    def __call__(self, target, req, timeout):
        v = req['verb']
        r = super().__call__(target, req, timeout)
        if v == 'list':
            return dict(r, features=self.features, antigravity={'installed': True, 'signed_in': True},
                        accounts=[{'id': 'default', 'agent': 'claude'}, {'id': 'work', 'agent': 'claude'}, {'id': 'cx', 'agent': 'codex'}],
                        sessions=[sess(SID, title='Lights', **self.row)] + self.more)
        if v == 'handover':
            return self.no or {'ok': True, 'note': 'N', 'messages': 3, 'tokens_guess': 9, 'carries': ['a'], 'lost': ['b'], 'agent': 'claude'}
        if v == 'job' and self.job:
            return self.job
        if v == 'busy':
            return dict({'ok': True, 'subagents': [], 'commands': [], 'pending': [], 'replying': self.now['live'],
                         'summary': 'Claude is still replying.' if self.now['live'] else ''}, **self.now)
        if v == 'start':
            if self.lost > 0:
                self.lost -= 1
                raise subprocess.TimeoutExpired('ssh', 40)
            return {'ok': True, 'job': req['job']}
        return r

    def got(self, verb):
        return [c for c in self.calls if c['verb'] == verb]


class HandoverServerTest(unittest.TestCase):
    make, wait = jobs.ServerJobTest.make, jobs.ServerJobTest.wait

    def app(self, **row):
        m = Desk()
        m.row.update(row)
        app = self.make(m)
        app._poll_soon = lambda *a, **k: None
        app.fleet.poll()
        return app

    def ask(self, app, **kw):
        return app.post('/api/handover', dict({'machine': 'desk', 'sid': SID, 'agent': 'codex'}, **kw), 'SwitchboardDesktop/1')

    def fails(self, app, code, **kw):
        with self.assertRaises(server.HttpError) as e:
            self.ask(app, **kw)
        self.assertEqual(e.exception.code, code, str(e.exception))
        return e.exception

    def test_switch_checks_new_agent_and_same_chat_controls_before_any_work(self):
        app = self.app()
        app.fleet.state['desk']['agent_features'] = {'claude': ['start'], 'codex': []}
        self.fails(app, 409, preview=True)
        self.fails(app, 409, agent='claude', model='opus')
        for verb in ('handover', 'resume', 'start', 'stop'):
            self.assertFalse(self.m.got(verb))

    def test_a_preview_starts_nothing(self):
        app = self.app()
        r = self.ask(app, preview=True)
        for k, v in (('ok', True), ('note', 'N'), ('messages', 3), ('tokens_guess', 9), ('carries', ['a']), ('lost', ['b'])):
            self.assertEqual(r[k], v)
        self.assertEqual([c['mode'] for c in r['choices']], ['summary', 'whole'])
        # Desk doesn't advertise move_whole yet, so whole is visible with an update reason and summary is recommended
        self.assertFalse(r['choices'][1]['available'])
        self.assertIn('Update Switchboard', r['choices'][1]['reason'])
        self.assertEqual(r['recommended'], 'summary')
        self.assertEqual((self.m.got('start'), self.m.got('stop'), dict(app.jobs)), ([], [], {}))

    def test_phone_limit_preview_to_codex_starts_nothing(self):
        app = self.app()
        response = app.post('/api/limit-switch', dict(op='preview', machine='desk', sid=SID,
                            agent='codex', account='cx', mode='summary'), 'SwitchboardApp/2')
        self.assertTrue(response['ok'])
        self.assertEqual(response['note'], 'N')
        self.assertEqual((self.m.got('start'), self.m.got('stop')), ([], []))

    def test_another_agent_takes_over(self):
        app = self.app()
        r = self.ask(app, account='cx', model='gpt-6-codex', effort='high', say='Go on', note='Mine')
        j = self.wait(app, r['job'])
        self.assertEqual((j['state'], j['sid']), ('done', NEW), j)
        q = self.m.got('start')[0]
        self.assertEqual((q['agent'], q['account'], q['codex'], q['prompt'], q['topic']),
                         ('codex', 'cx', {'model': 'gpt-6-codex', 'effort': 'high'}, 'Go on', 'Lights'))
        self.assertEqual(q['handover'], {'sid': SID, 'note': 'Mine'})
        self.assertEqual([c['sid'] for c in self.m.got('stop')], [SID], 'the old one is stopped once the new one is there')
        verbs = [c['verb'] for c in self.m.calls]
        self.assertLess(verbs.index('handover'), verbs.index('start'))
        self.assertLess(verbs.index('start'), verbs.index('stop'))

    def test_the_two_rows_name_each_other(self):
        app = self.app()
        self.wait(app, self.ask(app)['job'])
        self.m.more = [sess(NEW, title='Lights', agent='codex', kind='background', status='idle', mtime=time.time())]
        app.fleet.poll()

        def rows():
            m = next(m for m in app.sessions()['machines'] if m['name'] == 'desk')
            return {s['sid']: s.get('link') for s in m['sessions'] + (m.get('replaced') or [])}
        self.assertEqual(rows(), {SID: {'kind': 'handover', 'to': {'machine': 'desk', 'sid': NEW}},
                                  NEW: {'kind': 'handover', 'from': {'machine': 'desk', 'sid': SID}}})

    def test_the_row_alone_is_enough_for_the_link(self):
        app = self.app()
        self.m.more = [sess(NEW, title='Other words', kind='background', status='idle', mtime=time.time(), handover_of=SID)]
        app.fleet.poll()
        m = next(m for m in app.sessions()['machines'] if m['name'] == 'desk')
        links = {s['sid']: s.get('link') for s in m['sessions'] + (m.get('replaced') or [])}
        self.assertEqual(links[NEW]['from']['sid'], SID)
        self.assertEqual(links[SID]['to']['sid'], NEW)

    def test_the_link_follows_a_chat_that_was_relaunched(self):
        chats = {f'd/{x}': {'machine': 'd', 'sid': x, 'started': i} for i, x in enumerate('abc')}
        got = server.features_mod.Threads.handovers(chats, {'d/b': ('d/a', 'handover'), 'd/c': ('d/b', 'resumed')})
        self.assertEqual(got['d/a'], {'to': {'machine': 'd', 'sid': 'c'}})
        self.assertEqual(got['d/b'], got['d/c'])
        self.assertEqual(got['d/c'], {'from': {'machine': 'd', 'sid': 'a'}})

    def test_the_same_agent_is_a_relaunch_and_nothing_is_handed_over(self):
        app = self.app()
        j = self.wait(app, self.ask(app, agent='claude', model='opus', say='Go on')['job'])
        self.assertEqual(j['state'], 'done', j)
        q = self.m.got('resume')[0]
        self.assertEqual((q['relaunch'], q['model'], q['prompt']), (True, 'opus', 'Go on'))
        self.assertEqual((self.m.got('start'), self.m.got('handover')), ([], []))
        self.fails(app, 400, agent='claude')

    def test_server_can_restore_a_native_model_with_a_relaunch_only_helper(self):
        app = self.app(agent='codex', account='cx')
        app.fleet.state['desk']['agent_features'] = {'codex': ['relaunch']}
        job = self.ask(app, model='gpt-6-codex', when='once')['job']
        self.assertEqual(self.wait(app, job)['state'], 'done')
        switch, = app.feat.switches.items.values()
        self.assertTrue(switch['once'])

    def test_once_is_never_silently_permanent(self):
        app = self.app(agent='codex', account='cx')
        self.fails(app, 400, agent='claude', model='opus', when='once')  # another agent: a new chat
        self.assertEqual((self.m.got('resume'), self.m.got('start')), ([], []))
        self.wait(app, self.ask(app, model='gpt-6-codex', when='once')['job'])  # the same chat: it goes back after one reply
        sw, = app.feat.switches.items.values()
        self.assertEqual((sw['once'], sw['state'], sw['to_model']), (True, 'waiting_reply', 'gpt-6-codex'))

    def test_codex_approval_edit_needs_both_ends_and_keeps_the_chat(self):
        app = self.app(agent='codex', account='cx')
        body = dict(machine='desk', sid=SID, verb='relaunch', flags={'perm': ['dontAsk']}, when='idle')
        with self.assertRaises(server.HttpError):
            app.post('/api/action', body, 'SwitchboardDesktop/1')
        self.m.features.extend(['codex_restart_approval', 'wait_awake'])
        app.fleet.poll()
        self.assertIn('codex_approval', app._features('desk', self.m.features))
        for flags in ({'perm': ['plan']}, {'perm': ['auto'], 'model': ['gpt-6']}):
            with self.assertRaises(server.HttpError):
                app.post('/api/action', dict(body, flags=flags), 'SwitchboardApp/1')
        for sender, agent in [(body, ''), (body, 'Python-urllib'), (dict(body, by='chat'), 'SwitchboardApp/1'),
                              (dict(body, **{'from': {}}), 'SwitchboardDesktop/1')]:
            with self.assertRaises(server.HttpError) as denied:
                app.post('/api/action', sender, agent)
            self.assertEqual(denied.exception.code, 403)
        self.wait(app, app.post('/api/action', body, 'SwitchboardDesktop/1')['job'])
        req, = self.m.got('resume')
        self.assertEqual((req['sid'], req['codex']), (SID, {'approval': 'never'}))
        self.assertTrue(req['wait_awake'])
        self.assertNotIn('prompt', req)

    def test_message_keeps_its_receipt_and_wake_rule_behind_approval(self):
        app = self.app(agent='codex', account='cx')
        req = dict(verb='resume', sid=SID, relaunch=True)
        approval = dict(req=dict(req, codex={'approval': 'never'}), wait_idle=True)
        app.jobs['prior'] = dict(kind='relaunch', machine='desk', plan=approval, state='queued')
        plan = dict(req=dict(req, prompt='hello'), wait_idle=True, wait_awake=True, said=[dict(id='one', text='hello')])
        self.assertIsNone(app._one_job('message', 'desk', plan, 'chat'))
        self.assertEqual(plan['after_approval'], 'prior')
        self.assertTrue(plan['wait_awake'])
        self.assertNotIn('codex', plan['req'])
        self.assertNotIn('prompt', approval['req'])

    def test_approval_waits_resume_only_on_a_home_that_knows_the_order(self):
        app = self.app(agent='codex', account='cx')
        now = app.clock()
        req = dict(verb='resume', sid=SID, relaunch=True)
        for jid, plan in [('prior', dict(req=dict(req, codex={'approval': 'never'}))),
                          ('next', dict(req=req, after_approval='prior')),
                          ('phone', dict(req=req, after_approval='prior', said=[dict(personal=True, text='Hello', id='phone-01')]))]:
            app.jobs[jid] = dict(kind='message' if jid != 'prior' else 'relaunch', machine='desk',
                                 plan=dict(plan, wait_idle=True), state='queued', wait_from=now,
                                 created=now, out=None, title='chat')
        with app.jobs_lock:
            self.assertTrue(app._jobs_save())
            saved = json.loads((app.state_dir / 'jobs.json').read_text())
            for jid in ('prior', 'next', 'phone'):
                self.assertNotIsInstance(saved[jid]['wait_from'], (float, int))
            app._take_jobs(saved, None)
            for jid in ('prior', 'next', 'phone'):
                self.assertIn((app._drive, jid), app._resume)
                self.assertEqual(app.jobs[jid]['wait_from'], now)

    def test_immediate_message_checks_the_approval_result_before_delivery(self):
        app = self.app(agent='codex', account='cx')
        app.jobs['prior'] = dict(state='error', maybe_sent=True)
        plan = dict(req=dict(verb='resume', sid=SID, prompt='hello', message=True),
                    wait_idle=False, after_approval='prior', said=[dict(id='one', text='hello')])
        app.jobs['next'] = dict(kind='message', machine='desk', plan=plan, state='queued',
                                created=app.clock(), watched=app.clock(), out=None, title='chat')
        app._drive('next')
        self.assertIn('Check Codex approvals', app.jobs['next']['error'])
        self.assertFalse(self.m.got('resume'))

    def test_a_codex_chat_changes_its_model_the_same_way(self):
        app = self.app(agent='codex', account='cx')
        self.wait(app, self.ask(app, model='gpt-6-codex', effort='low')['job'])
        q = self.m.got('resume')[0]
        self.assertEqual((q['relaunch'], q['model'], q['effort']), (True, 'gpt-6-codex', 'low'))

    def test_another_account_of_the_same_agent_is_a_handover(self):
        app = self.app()
        self.wait(app, self.ask(app, agent='claude', account='work', model='opus')['job'])
        self.assertEqual((self.m.got('start')[0]['account'], self.m.got('resume')), ('work', []))

    def test_a_reply_is_waited_for_or_stopped_only_when_asked(self):
        app = self.app()
        self.m.now = {'live': True, 'status': 'busy'}
        r = self.ask(app)
        self.assertEqual((r['ok'], r['need']), (False, 'busy'))
        self.assertEqual(r['error'], 'Claude is still replying. Switch when Claude finishes, or now, which stops the reply.')
        self.assertEqual(self.m.got('start'), [])
        j = self.wait(app, self.ask(app, when='now')['job'])
        self.assertTrue(self.m.got('start')[0]['handover']['cut'])
        self.assertEqual(j['state'], 'done')
        self.assertEqual(self.m.got('stop'), [], 'the computer stops it itself, right before the start')

    def test_a_chat_that_asks_something_is_not_waited_for(self):
        app = self.app(status='waiting')
        r = self.ask(app, when='idle')
        self.assertEqual(r['need'], 'busy')
        self.assertIn('waiting for an answer', r['error'])

    def test_pressing_twice_is_one_switch(self):
        app = self.app()
        app.post('/api/prefs', {ME: True})
        app._drive = lambda jid: None
        a, b = self.ask(app, say='x'), self.ask(app, say='x')
        self.assertEqual(a['job'], b['job'])
        self.assertIn('already being switched', str(self.fails(app, 409, agent=ME)))
        with self.assertRaises(server.HttpError):
            app.post('/api/relaunch', {'machine': 'desk', 'sid': SID, 'flags': [], 'model': 'opus', 'when': 'idle'})
        app.jobs[a['job']].update(state='done', finished=time.time())
        self.assertEqual(self.ask(app, say='x')['job'], a['job'], 'nor right after it was made')

    def test_now_ends_the_wait_of_the_one_that_waits(self):
        app = self.app()
        app._drive = lambda jid: None
        a = self.ask(app, when='idle')
        b = self.ask(app, when='now')
        self.assertEqual(a['job'], b['job'])
        self.assertTrue(app.jobs[a['job']]['go'] and app.jobs[a['job']]['plan']['req']['handover']['cut'])

    def test_a_lost_answer_is_looked_up_and_never_sent_twice(self):
        app = self.app()
        self.m.lost = 1
        j = self.wait(app, self.ask(app)['job'])
        self.assertEqual((j['state'], len(self.m.got('start'))), ('done', 1), j)

    def test_one_nobody_knows_about_is_asked_for_under_the_same_id(self):
        app = self.app()
        app._drive = lambda jid: None
        a = self.ask(app, say='x')['job']
        app.jobs[a].update(state='error', unclear=True, want='ab' * 6, finished=1)
        b = self.ask(app, say='x')['job']
        self.assertNotEqual(a, b)
        self.assertEqual(app.jobs[b]['plan']['want'], 'ab' * 6)

    def test_a_failed_one_leaves_the_old_chat_alone(self):
        app = self.app()
        self.m.progress = ['error']
        j = self.wait(app, self.ask(app)['job'])
        self.assertEqual((j['state'], self.m.got('stop')), ('error', []))

    def test_what_cannot_start_is_refused_before_anything_happens(self):
        app = self.app()
        self.m.no = {'ok': False, 'need': 'sign_in', 'error': 'Codex is signed out'}
        self.assertEqual(self.fails(app, 409).extra['need'], 'sign_in')
        self.assertEqual((self.m.got('start'), self.m.got('stop')), ([], []))
        self.m.no = None
        self.assertIn('turned off', str(self.fails(app, 409, agent=ME)))
        app.post('/api/prefs', {ME: True})
        self.assertIn('Update Switchboard', str(self.fails(app, 409, agent=ME, model='gemini-pro')))
        self.assertEqual(self.ask(app, agent=ME, preview=True)['note'], 'N')
        for bad in ({'agent': 'x'}, {'when': 'soon'}, {'note': 5}, {'say': 'x' * 18_001}, {'account': 'work'}, {'sid': '../x'}, {'model': 'bad model'}):
            self.fails(app, 400, **bad)

    def test_another_chat_of_the_line_at_work_is_named(self):
        app = self.app()
        self.m.no = {'ok': False, 'need': 'other_chat', 'other': NEW, 'error': '"Lights" (Codex) is still working in this folder.'}
        e = self.fails(app, 409, when='now')
        self.assertEqual((e.extra['need'], e.extra['other']), ('other_chat', {'machine': 'desk', 'sid': NEW}))
        self.assertEqual((self.m.got('start'), self.m.got('stop')), ([], []))

    def test_a_failure_after_the_stop_offers_to_carry_on_there(self):
        app = self.app()
        self.m.now = {'live': True, 'status': 'busy'}
        self.m.job = {'ok': True, 'state': 'error', 'stopped': True, 'error': 'No. The original chat stopped. Its history is available. Choose Resume to continue there.'}
        j = self.wait(app, self.ask(app, when='now')['job'])
        self.assertEqual((j['state'], j['stopped']), ('error', {'machine': 'desk', 'sid': SID}), j)
        self.assertIn('history is available', j['error'])
        self.assertEqual(self.m.got('resume'), [], 'it never starts again by itself')

    def test_the_person_is_told_when_the_old_chat_stays_open(self):
        app = self.app()
        self.m.now = {'live': True, 'status': 'idle', 'commands': ['npm run dev'], 'lasting': ['npm run dev']}
        app._stays_up = lambda b: True
        j = self.wait(app, self.ask(app)['job'])
        self.assertEqual((j['state'], self.m.got('stop')), ('done', []), j)
        self.assertIn('still has work running', j['note'])

    def test_one_that_is_stopped_is_not_called_open(self):
        app = self.app()
        self.m.now = {'live': True, 'status': 'stopped'}  # its files were written a moment ago
        j = self.wait(app, self.ask(app, when='now')['job'])
        self.assertEqual((j['state'], j.get('note'), self.m.got('stop')), ('done', None, []), j)

    def test_a_windows_computer_over_ssh_is_refused_for_antigravity(self):
        app = self.app()
        app.post('/api/prefs', {ME: True})
        app._os = lambda name: 'windows'
        self.assertEqual(self.ask(app, agent=ME, preview=True)['note'], 'N', 'one with the node is offered')
        app.fleet.state['desk']['antigravity'] = {'state': 'signed_out', 'can_sign_in': False}
        self.assertIn('Link that computer with the Switchboard node', str(self.fails(app, 409, agent=ME)))
        self.assertEqual((self.m.got('start'), self.m.got('stop')), ([], []))

    def agy(self, **row):
        app = self.app(**row)
        app.post('/api/prefs', {ME: True})
        self.m.features.append('agy_pick')
        app.fleet.poll()
        app.fleet.state['desk']['antigravity'] = {'state': 'ok', 'signed_in': True, 'models': [{'id': i, 'label': i} for i in ('gemini-4-neon-high', 'gemini-4-neon-low')]}
        return app

    def test_antigravity_takes_over_with_a_model(self):
        app = self.agy()
        for bad in ({'model': 'gemini-9'}, {'model': 'gemini-4-neon', 'effort': 'max'}, {'effort': 'low'}, {'model': 'opus'}):
            for more in ({'preview': True}, {'when': 'now'}):
                self.fails(app, 400, agent=ME, **bad, **more)
        self.assertEqual([self.m.got(v) for v in ('handover', 'start', 'stop')], [[], [], []])
        self.ask(app, agent=ME, model='gemini-4-neon', effort='low', preview=True)
        self.wait(app, self.ask(app, agent=ME, model='gemini-4-neon-low', say='Go on')['job'])
        self.assertEqual([(r['model'], r['effort']) for r in self.m.got('handover') + self.m.got('start')], [('gemini-4-neon', 'low')] * 3, 'the first check has them too')
        self.wait(app, self.ask(app, agent=ME, say='Go on, as you like')['job'])
        self.assertNotIn('model', self.m.got('start')[-1])

    def test_an_antigravity_chat_changes_its_model_the_same_way(self):
        app = self.agy(agent=ME, account=ME, status='busy', flags={'model': 'gemini-4-neon', 'effort': 'high'})
        self.m.now = {'live': True, 'status': 'busy'}
        self.assertTrue(self.ask(app, agent=ME, effort='low', preview=True)['ok'])
        self.wait(app, self.ask(app, agent=ME, effort='low', say='Go on')['job'])
        r = self.m.got('resume')[0]
        self.assertEqual((r['sid'], r['model'], r['effort'], r['prompt'], r.get('cut')), (SID, 'gemini-4-neon', 'low', 'Go on', None))
        self.fails(app, 400, agent=ME, model='gemini-9')
        self.fails(app, 400, agent=ME)
        self.assertEqual((len(self.m.got('resume')), self.m.got('start')), (1, []))

    def test_an_older_helper_says_so(self):
        app = self.app()
        self.m.features = ['start_id']
        app.fleet.poll()
        self.assertIn('Update Switchboard', str(self.fails(app, 409)))

    def test_handover_preview_choices_recommend_by_size_and_block_over_context(self):
        app = self.app()
        self.m.features.append('move_whole')
        app.fleet.poll()
        # Small chat: recommends whole
        self.m.no = {'ok': True, 'note': 'Short', 'messages': 6, 'tokens_guess': 12_000, 'summary_tokens': 500,
                     'whole_tokens': 12_000, 'carries': ['a'], 'lost': ['b'], 'agent': 'claude', 'uncommitted': 2}
        r = self.ask(app, preview=True)
        self.assertEqual(r['recommended'], 'whole')
        self.assertTrue(all(c['available'] for c in r['choices']))
        self.assertEqual(r['uncommitted'], 2)
        # Medium-large chat (>40% of 200k context, <=85%): both available, summary recommended
        self.m.no = {'ok': True, 'note': 'Short', 'messages': 80, 'tokens_guess': 110_000, 'summary_tokens': 1200,
                     'whole_tokens': 110_000, 'carries': ['a'], 'lost': ['b'], 'agent': 'claude', 'uncommitted': 0}
        r = self.ask(app, preview=True)
        self.assertEqual(r['recommended'], 'summary')
        self.assertTrue(r['choices'][1]['available'])
        # Too long (>85% of 200k context): whole stays visible with plain reason, summary recommended
        self.m.no = {'ok': True, 'note': 'Short', 'messages': 250, 'tokens_guess': 190_000, 'summary_tokens': 1500,
                     'whole_tokens': 190_000, 'carries': ['a'], 'lost': ['b'], 'agent': 'claude', 'uncommitted': 0}
        r = self.ask(app, preview=True)
        self.assertEqual(r['recommended'], 'summary')
        self.assertFalse(r['choices'][1]['available'])
        self.assertIn('too long', r['choices'][1]['reason'])
        self.assertIn('room for replies', r['choices'][1]['reason'])
        self.assertNotIn('over its', r['choices'][1]['reason'])

    def test_handover_mode_whole_rejected_on_older_helper(self):
        app = self.app()
        # Desk lacks move_whole
        self.assertIn('Update Switchboard', str(self.fails(app, 409, mode='whole')))
        self.m.features.append('move_whole')
        app.fleet.poll()
        j = self.wait(app, self.ask(app, mode='whole')['job'])
        self.assertEqual(j['state'], 'done')
        self.assertEqual(self.m.got('start')[0]['handover']['mode'], 'whole')


class ContinueMoveServerTest(unittest.TestCase):
    """Issue #966: POST /api/continue preview, summary vs whole (native file & full text), steps, idempotency, failure safety."""
    make, wait = jobs.ServerJobTest.make, jobs.ServerJobTest.wait

    def setup_pair(self, src_feats=None, dst_feats=None, preview=None, export_res=None, fail_import=False, lost_import=0):
        import base64, gzip, hashlib
        raw = b'{"sessionId":"' + SID.encode() + b'","cwd":"/tmp/a"}\n'
        gz = gzip.compress(raw)
        sha = hashlib.sha256(raw).hexdigest()

        class Pair(Machine):
            def __init__(self):
                super().__init__()
                self.sf = list(src_feats if src_feats is not None else ['handover', 'start_id', 'move_whole', 'accounts', 'busy', 'codex'])
                self.df = list(dst_feats if dst_feats is not None else ['handover', 'start_id', 'move_whole', 'accounts', 'busy', 'codex'])
                self.preview = preview or {'ok': True, 'agent': 'claude', 'messages': 10, 'whole_tokens': 15_000,
                                           'summary_tokens': 800, 'native_ok': True, 'native_bytes': 4096, 'uncommitted': 3}
                self.export_res = export_res
                self.fail_import = fail_import
                self.lost_import = lost_import
                self.steps_seen = []
                self.hook = None

            def __call__(self, target, req, timeout):
                v = req['verb']
                r = super().__call__(target, req, timeout)
                if self.hook is not None:
                    res = self.hook(target, req, timeout, r)
                    if res is not None:
                        return res
                if v == 'list':
                    feats = self.sf if target == jobs.MACH[0]['target'] else self.df
                    return dict(r, features=feats, sessions=[sess(SID, title='Lights', kind='background', status='idle', mtime=time.time() - 60)])
                if v == 'busy':
                    return {'ok': True, 'live': False, 'status': 'idle', 'subagents': [], 'commands': [], 'pending': [], 'replying': False, 'summary': ''}
                if v == 'move_preview':
                    return self.preview
                if v == 'export_chat':
                    if self.export_res is not None:
                        return self.export_res
                    if req.get('kind') == 'summary':
                        return {'ok': True, 'agent': 'claude', 'kind': 'summary', 'text': 'Summary of Lights',
                                'word': 'Claude Code', 'title': 'Lights', 'carry': {'model': 'sonnet'}, 'uncommitted': 3}
                    return {'ok': True, 'agent': 'claude', 'kind': req.get('kind', 'native'), 'src_sid': SID,
                            'src_cwd': '/tmp/a', 'data': base64.b64encode(gz).decode('ascii'), 'offset': 0,
                            'next_offset': len(gz), 'total_bytes': len(gz), 'raw_bytes': len(raw), 'done': True,
                            'sha256': sha, 'title': 'Lights', 'carry': {'model': 'sonnet'}, 'uncommitted': 3}
                if v == 'import_chat':
                    if self.lost_import > 0:
                        self.lost_import -= 1
                        raise subprocess.TimeoutExpired('ssh', 40)
                    if self.fail_import:
                        return {'ok': False, 'error': 'Disk full on destination.'}
                    return {'ok': True, 'job': req.get('job') or '0123456789ab'}
                return r

            def got(self, verb):
                return [c for c in self.calls if c['verb'] == verb]

        m = Pair()
        app = self.make(m)
        app._poll_soon = lambda *a, **k: None
        app.fleet.poll()
        return app, m

    def test_model_only_edit_keeps_only_supported_effort(self):
        from unittest import mock
        app, _ = self.setup_pair()
        p = dict(src_agent='codex', changes=[{'model': 'chosen'}])
        with mock.patch.object(server.models_mod, 'codex_view', return_value={'models': [{'id': 'chosen', 'efforts': ['low']}]}):
            for level in ('low', 'high'):
                req = {}
                app._attach_move_opts('tower', 'codex', 'codex', p, req, {'model': 'old', 'effort': level}, 'test')
                self.assertEqual(req, dict(model='chosen', **({'effort': level} if level == 'low' else {})))

    def test_codex_move_uses_edits_that_joined_while_waiting(self):
        app, _ = self.setup_pair()
        move = dict(src='desk', sid=SID, dst='tower', src_agent='codex', dst_agent='codex',
                    wait_idle=True, model='initial')
        job = dict(kind='continue', machine='tower', plan=move)
        for edit in ({'model': 'chosen', 'effort': 'medium'}, {'effort': 'high'}):
            _, _, job['plan'], _ = app._add_up(job, 'relaunch', 'desk', {'changes': [edit]})
        req = {}
        app._attach_move_opts('tower', 'codex', 'codex', job['plan'], req, {'model': 'old', 'effort': 'low'}, 'test')
        self.assertEqual(req, {'model': 'chosen', 'effort': 'high'})
        other = {}
        app._attach_move_opts('tower', 'codex', 'claude', job['plan'], other, {}, 'test')
        self.assertEqual(other, {'model': 'initial'})
        acp = {}
        plan = dict(move, src_agent=ME, dst_agent=ME, changes=[{'model': 'selected', 'effort': None}])
        app._attach_move_opts('tower', ME, ME, plan, acp, {'effort': 'high'}, 'test')
        self.assertEqual(acp, {'model': 'selected'})

    def test_continue_preview_returns_both_choices_and_uncommitted_warning(self):
        app, m = self.setup_pair()
        r = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'preview': True})
        self.assertTrue(r['ok'])
        self.assertTrue(r['native_file'])
        self.assertEqual(r['recommended'], 'whole')
        self.assertEqual([c['mode'] for c in r['choices']], ['summary', 'whole'])
        self.assertEqual(r['choices'][1]['delivery'], 'native_file')
        self.assertTrue(any('3 uncommitted files' in x for x in r['lost']))
        self.assertEqual(m.got('import_chat'), [])

    def test_continue_preview_offline_and_older_helper_keep_choices_visible(self):
        app, _ = self.setup_pair(dst_feats=['handover', 'start_id'])
        r = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'preview': True})
        self.assertTrue(r['choices'][0]['available'])
        self.assertFalse(r['choices'][1]['available'])
        self.assertIn('Update Switchboard', r['choices'][1]['reason'])
        # Offline destination
        app.fleet.state['tower']['online'] = False
        r2 = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'preview': True})
        self.assertFalse(r2['choices'][0]['available'])
        self.assertFalse(r2['choices'][1]['available'])
        self.assertIn('offline', r2['choices'][1]['reason'].lower())

    def test_continue_whole_native_move_reports_carried_and_uncommitted(self):
        app, m = self.setup_pair()
        r = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved', 'mode': 'whole', 'request_id': 'repeat-1234'})
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'done', j)
        self.assertIn("chat's own file", j['note'])
        self.assertIn('3 uncommitted files', j['note'])
        self.assertTrue(j.get('carried') and j.get('not_carried'))
        self.assertEqual(len(m.got('supersede')), 1)
        # Repeating the same request returns the same job and never starts a second one
        r2 = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved', 'mode': 'whole', 'request_id': 'repeat-1234'})
        self.assertEqual(r2['job'], r['job'])
        self.assertEqual(len(m.got('import_chat')), 1)

    def test_continue_halfway_failure_keeps_old_chat_unchanged_and_says_so(self):
        app, m = self.setup_pair(fail_import=True)
        r = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved', 'mode': 'whole'})
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'error')
        self.assertIn('unchanged and usable', j['error'])
        self.assertEqual(m.got('supersede'), [], 'old chat is never superseded on failure')
        self.assertFalse(m.got('stop'))
        app.fleet.poll()
        source = next(row for row in app.sessions()['machines'] if row['name'] == 'desk')
        self.assertEqual([row['sid'] for row in source['sessions'] if row['sid'] == SID], [SID])
        self.assertTrue(app.post('/api/continue', dict(machine='desk', sid=SID, to='tower',
                                                       folder='moved', preview=True))['choices'])
        self.assertEqual(len(m.got('import_chat')), 1)

    def test_continue_lost_answer_never_starts_twice(self):
        app, m = self.setup_pair(lost_import=1)
        r = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved', 'mode': 'whole'})
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'done', j)
        self.assertEqual(len(m.got('import_chat')), 1)

    def test_continue_whole_on_older_helper_returns_clear_409(self):
        app, _ = self.setup_pair(dst_feats=['handover', 'start_id'])
        with self.assertRaises(server.HttpError) as e:
            app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved', 'mode': 'whole'})
        self.assertEqual(e.exception.code, 409)
        self.assertIn('Update Switchboard', str(e.exception))

    def test_queued_move_mode_and_agent_changes_are_respected(self):
        app, m = self.setup_pair()
        app._drive = lambda jid: None
        # Queue a whole-chat move while busy
        a = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved',
                                       'mode': 'whole', 'when': 'idle', 'model': 'opus'})
        self.assertEqual(app.jobs[a['job']]['plan']['mode'], 'whole')
        # Now choose summary to the same destination: must replace mode, not keep whole
        b = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved',
                                       'mode': 'summary', 'when': 'idle'})
        self.assertEqual(b['job'], a['job'])
        self.assertEqual(app.jobs[a['job']]['plan']['mode'], 'summary')
        self.assertEqual(app.jobs[a['job']]['plan']['model'], 'opus', 'same agent+account inherits model')
        # Changing destination agent must NOT inherit Claude's model
        c = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved',
                                       'agent': 'codex', 'mode': 'summary', 'when': 'idle'})
        self.assertEqual(c['job'], a['job'])
        self.assertEqual(app.jobs[a['job']]['plan']['dst_agent'], 'codex')
        self.assertIsNone(app.jobs[a['job']]['plan']['model'])

    def test_missing_snapshot_session_never_forwards_wrong_agent_native_file(self):
        import base64, gzip, hashlib
        app, m = self.setup_pair()
        # Source session missing from fleet snapshot: server guesses claude
        app.fleet.state['desk']['sessions'] = []
        raw_text = b'# Lights\n\n    Fix it\n'
        gz_text = gzip.compress(raw_text)
        sha_text = hashlib.sha256(raw_text).hexdigest()

        def custom_call(target, req, timeout, base_r):
            if req['verb'] == 'export_chat':
                if req.get('kind') == 'native':
                    # Older helper ignores expect_agent and reports actual agent is codex
                    return {'ok': True, 'agent': 'codex', 'kind': 'native', 'src_sid': SID, 'src_cwd': '/tmp/a',
                            'data': base64.b64encode(gzip.compress(b'codex-raw')).decode('ascii'), 'offset': 0,
                            'next_offset': 10, 'total_bytes': 10, 'raw_bytes': 9, 'done': True, 'sha256': 'x',
                            'carry': {'model': 'gpt-6-codex', 'effort': 'high'}}
                return {'ok': True, 'agent': 'codex', 'kind': 'whole_text', 'data': base64.b64encode(gz_text).decode('ascii'),
                        'offset': 0, 'next_offset': len(gz_text), 'total_bytes': len(gz_text), 'raw_bytes': len(raw_text),
                        'done': True, 'sha256': sha_text, 'word': 'Codex',
                        'carry': {'model': 'gpt-6-codex', 'effort': 'high'}}
            return None

        m.hook = custom_call
        r = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved', 'mode': 'whole'})
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'done', j)
        imports = m.got('import_chat')
        self.assertEqual(len(imports), 1)
        self.assertEqual(imports[0]['kind'], 'whole_text', 'native codex bytes must never be sent to claude importer')
        self.assertNotIn('model', imports[0], 'cross-agent carry model must not be forwarded')
        self.assertNotIn('effort', imports[0], 'cross-agent carry effort must not be forwarded')

    def test_folder_approval_checks_selected_agent_and_binds_choice(self):
        app, m = self.setup_pair(dst_feats=['handover', 'start_id', 'move_whole', 'accounts', 'busy', 'codex', 'places'])
        seen_checks = []

        def custom_call(target, req, timeout, base_r):
            if req['verb'] == 'folder_check':
                seen_checks.append(dict(req))
                return {'ok': True, 'folder': req.get('folder'), 'shown': '~/outside', 'trust': 'ask', 'agent': req.get('agent', 'claude')}
            return None

        m.hook = custom_call
        # Asking to move to codex in ~/outside checks codex trust and asks about Codex, not Claude
        with self.assertRaises(server.HttpError) as e:
            app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': '~/outside', 'agent': 'codex'})
        self.assertEqual(e.exception.code, 409)
        self.assertEqual(e.exception.extra['need'], 'trust')
        self.assertEqual(e.exception.extra['agent'], 'codex')
        self.assertIn('Codex', str(e.exception))
        self.assertEqual(seen_checks[-1]['agent'], 'codex')
        # Approval bound to claude must NOT authorize codex
        with self.assertRaises(server.HttpError) as e2:
            app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': '~/outside', 'agent': 'codex',
                                       'trust': True, 'trust_for': {'agent': 'claude', 'folder': '~/outside'}})
        self.assertEqual(e2.exception.extra['need'], 'trust')
        self.assertEqual(e2.exception.extra['agent'], 'codex')
        with self.assertRaises(server.HttpError):
            app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': '~/outside',
                                       'agent': 'codex', 'trust': True, 'request_id': 'trust-1234'})
        # A repeat of the exact question with the same request id can approve it.
        r = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': '~/outside', 'agent': 'codex',
                                       'trust': True, 'request_id': 'trust-1234'})
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'done', j)

    def test_stable_request_id_prevents_duplicate_after_60s_and_unclear_retry(self):
        app, m = self.setup_pair()
        now = [1_700_000_000.0]
        app.clock = lambda: now[0]
        r1 = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved',
                                        'mode': 'whole', 'request_id': 'req-stable-0001'})
        j1 = self.wait(app, r1['job'])
        self.assertEqual(j1['state'], 'done', j1)
        # Advance clock past 60s (old HANDOVER_AGAIN window) and retry with same request_id
        now[0] += 180.0
        r2 = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved',
                                        'mode': 'whole', 'request_id': 'req-stable-0001'})
        self.assertEqual(r2['job'], r1['job'])
        self.assertEqual(len(m.got('import_chat')), 1)
        # Unclear error preserves want id across retries with the same request_id
        app._drive = lambda jid: None
        r3 = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved2',
                                        'mode': 'whole', 'request_id': 'req-unclear-0002'})
        app.jobs[r3['job']].update(state='error', unclear=True, want='ab12cd34ef56', finished=now[0],
                                    inner='ab12cd34ef56', out=now[0])
        now[0] += server.JOB_KEEP + 1
        app.feat.told_since = lambda: 0
        with app.jobs_lock:
            app._jobs_save()
        self.assertIn(r3['job'], app.jobs)
        r4 = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved2',
                                        'mode': 'whole', 'request_id': 'req-unclear-0002'})
        self.assertEqual(r4['job'], r3['job'])
        self.assertEqual(app.jobs[r4['job']]['want'], 'ab12cd34ef56')
        self.wait(app, r4['job'])
        self.assertEqual(len(m.got('import_chat')), 1)

    def test_multi_chunk_transfer_passes_export_id_and_cleans_up(self):
        import base64, gzip, hashlib
        app, m = self.setup_pair()
        raw = b'{"sessionId":"' + SID.encode() + b'","cwd":"/tmp/a"}\n'
        gz = gzip.compress(raw)
        mid = len(gz) // 2
        sha = hashlib.sha256(raw).hexdigest()

        def custom_call(target, req, timeout, base_r):
            if req['verb'] == 'export_chat':
                if req.get('cleanup'):
                    return {'ok': True}
                if int(req.get('offset') or 0) == 0:
                    return {'ok': True, 'agent': 'claude', 'kind': 'native', 'export_id': 'ee1122334455',
                            'src_sid': SID, 'src_cwd': '/tmp/a', 'data': base64.b64encode(gz[:mid]).decode('ascii'),
                            'offset': 0, 'next_offset': mid, 'total_bytes': len(gz), 'raw_bytes': len(raw),
                            'done': False, 'sha256': sha, 'carry': {}}
                return {'ok': True, 'agent': 'claude', 'kind': 'native', 'export_id': req.get('export_id'),
                        'src_sid': SID, 'src_cwd': '/tmp/a', 'data': base64.b64encode(gz[mid:]).decode('ascii'),
                        'offset': mid, 'next_offset': len(gz), 'total_bytes': len(gz), 'raw_bytes': len(raw),
                        'done': True, 'sha256': sha, 'carry': {}}
            return None

        m.hook = custom_call
        r = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved', 'mode': 'whole'})
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'done', j)
        exports = m.got('export_chat')
        self.assertEqual(exports[1].get('export_id'), 'ee1122334455')
        self.assertTrue(any(c.get('cleanup') is True and c.get('export_id') == 'ee1122334455' for c in exports))

    def test_cross_agent_move_does_not_forward_source_model_or_effort(self):
        import base64, gzip, hashlib
        app, m = self.setup_pair()
        raw_t = b'# Lights\n\n    hi\n'
        gz_t = gzip.compress(raw_t)
        sha_t = hashlib.sha256(raw_t).hexdigest()

        def custom_call(target, req, timeout, base_r):
            if req['verb'] == 'export_chat':
                return {'ok': True, 'agent': 'claude', 'kind': req.get('kind', 'whole_text'), 'src_sid': SID,
                        'src_cwd': '/tmp/a', 'data': base64.b64encode(gz_t).decode('ascii'), 'offset': 0,
                        'next_offset': len(gz_t), 'total_bytes': len(gz_t), 'raw_bytes': len(raw_t), 'done': True,
                        'sha256': sha_t, 'title': 'Lights',
                        'carry': {'model': 'claude-opus-4-6', 'effort': 'max', 'chrome': True, 'flags': [['--fast']]}}
            return None

        m.hook = custom_call
        # Claude -> Codex without explicit model: source model/effort/chrome/flags must NOT be forwarded
        r = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved',
                                       'agent': 'codex', 'mode': 'whole'})
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'done', j)
        imp = m.got('import_chat')[-1]
        self.assertNotIn('model', imp)
        self.assertNotIn('effort', imp)
        self.assertNotIn('account', imp)
        self.assertNotIn('chrome', imp)
        self.assertNotIn('flags', imp)
        # Explicit destination model IS forwarded, while source effort is still not
        r2 = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved2',
                                        'agent': 'codex', 'model': 'gpt-6-codex', 'mode': 'whole'})
        j2 = self.wait(app, r2['job'])
        self.assertEqual(j2['state'], 'done', j2)
        imp2 = m.got('import_chat')[-1]
        self.assertEqual(imp2.get('model'), 'gpt-6-codex')
        self.assertNotIn('effort', imp2)

    def test_completed_summary_cannot_swallow_replacement(self):
        app, _ = self.setup_pair()
        app._drive = lambda jid: None
        body = dict(machine='desk', sid=SID, to='tower', when='idle')
        old = app.continue_chat(dict(body, mode='summary', request_id='previous-1'))['job']
        app.jobs[old].update(state='done', finished=app.clock())
        queued = app.continue_chat(dict(body, mode='whole', request_id='previous-2'))['job']
        result = app.continue_chat(dict(body, mode='summary', request_id='previous-3'))
        self.assertEqual(result['job'], queued)
        self.assertEqual(app.jobs[queued]['plan']['mode'], 'summary')

    def test_endpoint_only_gets_masked_text(self):
        app, m = self.setup_pair()
        app.feat.account_arg = lambda a: a
        app.fleet.accounts_of = lambda name: ['default', 'custom']
        result = app.continue_chat(dict(machine='desk', sid=SID, to='tower', mode='whole', account='custom'))
        self.assertEqual(self.wait(app, result['job'])['state'], 'done')
        self.assertEqual(m.got('export_chat')[0]['kind'], 'whole_text')
        self.assertNotIn('model', m.got('import_chat')[0])

    def test_busy_move_now_never_exports_live_reply(self):
        app, m = self.setup_pair()
        app.busy = lambda *a: {'live': True}
        result = app.continue_chat(dict(machine='desk', sid=SID, to='tower', mode='whole', when='now'))
        self.assertEqual(self.wait(app, result['job'])['state'], 'error')
        self.assertFalse(m.got('export_chat') or m.got('supersede'))

    def test_cross_agent_preview_uses_codex_default(self):
        app, _ = self.setup_pair()
        app.fleet.state['desk']['sessions'][0]['model'] = 'gemini'
        p = app.continue_chat(dict(machine='desk', sid=SID, to='tower', agent='codex', preview=True))
        self.assertNotIn('gemini', p['choices'][1]['line'])
        self.assertIn('Codex', p['choices'][1]['line'])

    def test_import_resolves_library_tools(self):
        app, m = self.setup_pair()
        app.feat.library.ready = lambda dst, plan, req, jid: dict(req, tools=['one']) if req['verb'] == 'resume' else req
        result = app.continue_chat(dict(machine='desk', sid=SID, to='tower', mode='whole'))
        self.assertEqual(self.wait(app, result['job'])['state'], 'done')
        self.assertEqual(m.got('import_chat')[0]['tools'], ['one'])

    def test_long_claude_path_falls_back_to_whole_text(self):
        app, m = self.setup_pair()

        def custom_call(target, req, timeout, base_r):
            if req['verb'] == 'import_chat' and req.get('kind') == 'native':
                return {'ok': False, 'need': 'native_unsupported', 'error': 'Destination path is too long.'}
            return None

        m.hook = custom_call
        r = app.post('/api/continue', {'machine': 'desk', 'sid': SID, 'to': 'tower', 'folder': 'moved', 'mode': 'whole'})
        j = self.wait(app, r['job'])
        self.assertEqual(j['state'], 'done', j)
        imports = [c for c in m.got('import_chat') if c.get('stage') == 'finish']
        self.assertEqual([c['kind'] for c in imports], ['native', 'whole_text'])
        self.assertIn('full conversation text', j['note'])

    def test_a_same_chat_choice_never_becomes_a_handover(self):
        app, _ = self.setup_pair()
        with self.assertRaises(server.HttpError) as cm:
            app.post('/api/handover', {'machine': 'desk', 'sid': SID, 'agent': 'codex',
                                       'model': 'gpt-6-codex', 'when': 'now', 'same_only': True})
        self.assertEqual(cm.exception.code, 409)
        self.assertIn('chat changed', str(cm.exception))

    def test_same_provider_restart_warning_matches_across_clients(self):
        from pathlib import Path
        root = Path(__file__).resolve().parents[1]
        warning = '"Switching now restarts the chat and drops the open question."'
        action = '"Drop question and switch now"'
        desktop = root / 'native/crates/sb-desktop/src/modelswitch.rs'
        android = root / 'android-native/app/src/main/kotlin/dev/switchboard/android/chat/PromptModel.kt'
        phone = root / 'ios/App/V4/V4ModelSwitch.swift'
        shared = root / 'ios/Shared/Core/ModelSwitch.swift'
        if not all(path.is_file() for path in (desktop, android, phone, shared)):
            self.skipTest('needs the three client sources')
        for path in (desktop, android):
            text = path.read_text(encoding='utf-8')
            self.assertIn(warning, text)
            self.assertIn(action, text)
        self.assertIn('questionLoss = ' + warning, shared.read_text(encoding='utf-8'))
        panel = phone.read_text(encoding='utf-8').split('case .ask(.answerFirst, let same):', 1)[1].split('case .ask(.replying', 1)[0]
        self.assertIn('words(Handover.questionLoss)', panel)
        self.assertIn(action, panel)

    def test_same_provider_switch_refuses_while_asking_for_claude_and_codex_unless_now(self):
        # Claude chat stopped at a question
        app, _ = self.setup_pair()
        app.fleet.state['desk']['features'] = list(app.fleet.state['desk']['features']) + ['relaunch']
        app.fleet.state['desk']['sessions'][0]['status'] = 'waiting'
        for when in (None, 'idle'):
            body = {'machine': 'desk', 'sid': SID, 'agent': 'claude', 'model': 'opus'}
            if when:
                body['when'] = when
            with self.assertRaises(server.HttpError) as cm:
                app.post('/api/handover', body)
            self.assertEqual(cm.exception.code, 409)
            self.assertEqual(str(cm.exception), 'This chat is asking something. Answer it first.')
        with self.assertRaises(server.HttpError) as cm:
            app.post('/api/handover', dict(body, when='now', by='chat'), 'SwitchboardDesktop/1')
        self.assertEqual(cm.exception.code, 409)
        self.assertIn('Answer it first', str(cm.exception))
        # Explicit when='now' still works
        ok = app.post('/api/handover', {'machine': 'desk', 'sid': SID, 'agent': 'claude', 'model': 'opus', 'when': 'now'})
        self.assertTrue(ok.get('ok') or ok.get('job'))

        # Codex chat stopped at a question
        app2, _ = self.setup_pair()
        app2.fleet.state['desk']['sessions'][0].update(agent='codex', status='waiting', model='gpt-5.4')
        for when in (None, 'idle'):
            body = {'machine': 'desk', 'sid': SID, 'agent': 'codex', 'model': 'gpt-6-codex'}
            if when:
                body['when'] = when
            with self.assertRaises(server.HttpError) as cm:
                app2.post('/api/handover', body)
            self.assertEqual(cm.exception.code, 409)
            self.assertEqual(str(cm.exception), 'This chat is asking something. Answer it first.')
        ok2 = app2.post('/api/handover', {'machine': 'desk', 'sid': SID, 'agent': 'codex', 'model': 'gpt-6-codex', 'when': 'now'})
        self.assertTrue(ok2.get('ok') or ok2.get('job'))


if __name__ == '__main__':
    unittest.main()
