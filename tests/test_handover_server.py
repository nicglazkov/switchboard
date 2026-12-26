"""POST /api/handover (server/server.py handover, #628): a chat goes on with another model, or another agent takes over.
The computer is a scripted stand-in."""
import subprocess, time, unittest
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

    def test_a_preview_starts_nothing(self):
        app = self.app()
        r = self.ask(app, preview=True)
        self.assertEqual(r, {'ok': True, 'note': 'N', 'messages': 3, 'tokens_guess': 9, 'carries': ['a'], 'lost': ['b']})
        self.assertEqual((self.m.got('start'), self.m.got('stop'), dict(app.jobs)), ([], [], {}))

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
        self.assertIn('asking something', r['error'])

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
        self.m.job = {'ok': True, 'state': 'error', 'stopped': True, 'error': 'No. The old chat was stopped and nothing is lost. Resume it to go on.'}
        j = self.wait(app, self.ask(app, when='now')['job'])
        self.assertEqual((j['state'], j['stopped']), ('error', {'machine': 'desk', 'sid': SID}), j)
        self.assertIn('nothing is lost', j['error'])
        self.assertEqual(self.m.got('resume'), [], 'it never starts again by itself')

    def test_the_person_is_told_when_the_old_chat_stays_open(self):
        app = self.app()
        self.m.now = {'live': True, 'status': 'idle', 'commands': ['npm run dev'], 'lasting': ['npm run dev']}
        app._stays_up = lambda b: True
        j = self.wait(app, self.ask(app)['job'])
        self.assertEqual((j['state'], self.m.got('stop')), ('done', []), j)
        self.assertIn('still open', j['note'])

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


if __name__ == '__main__':
    unittest.main()
