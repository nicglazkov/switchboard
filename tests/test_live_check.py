"""The in-memory server has an unrelated chat even before the first request."""
import contextlib
import io
import json
import unittest
from unittest.mock import patch

try:
    from scripts.checks import live
except ImportError:
    raise unittest.SkipTest('The live check is not included in this export')

OLD = '11111111-1111-4111-8111-111111111111'
NEW = '22222222-2222-4222-8222-222222222222'


class Home:
    def __init__(self):
        self.rows = [dict(sid=OLD, status='idle', agent='claude', folder='existing', started_by='claude')]
        self.posts = []
        self.job = dict(kind='start', machine='box', state='done', sid=NEW)
        self.items = []
        self.queued = {}
        self.interrupt = False

    def call(self, path, data=None, **q):
        if data is not None:
            self.posts.append((path, data))
            if data.get('sid') == OLD:
                raise AssertionError('unrelated chat')
        if path == 'sessions':
            return dict(machines=[dict(name='box', online=True, sessions=self.rows)], later=list(self.queued.values()))
        if path == 'models':
            return dict(models=[dict(id='large'), dict(id='haiku')])
        if path == 'new':
            if 'when' in data:
                key = 'q-%012d' % len(self.queued)
                self.queued[key] = dict(data, id=key, state='waiting')
                return dict(later=key)
            self.rows.append(dict(sid=NEW, agent=data['agent'], folder=data['folder'], started_by=data['by'],
                                  status='idle', title='private', flags=dict(model=data['model'])))
            self.items.extend([dict(k='user', text=data['prompt']), dict(k='text', text=data['prompt'])])
            return dict(job='123', machine='server')
        if path == 'job/server/123':
            if self.interrupt:
                self.interrupt = False
                raise KeyboardInterrupt
            return self.job
        if path == 'action':
            if data['verb'] == 'stop':
                self.rows[-1]['status'] = 'stopped'
            elif data['verb'] == 'rename':
                self.rows[-1]['title'] = data['name']
            return dict(ok=True)
        if path == 'message':
            self.items.extend([dict(k='user', text=data['text']), dict(k='text', text=data['text'])])
            return dict(ok=True)
        if path == 'transcript/box/' + NEW:
            start = q.get('after', 0)
            return dict(start=start, end=len(self.items), follow=bool(q.get("follow")),
                        items=[dict(row, o=i, id=str(i)) for i, row in enumerate(self.items) if i >= start])
        if path == 'activity':
            return dict(items=[dict(machine='box', sid=NEW, kind='done', at=100)])
        if path == 'limit-switch':
            return dict(machine='box', sid=NEW, candidates=[], at_limit=False)
        if path == 'later':
            if data:
                key = data['id']
                if data['op'] == 'cancel':
                    self.queued[key]['state'] = 'cancelled'
                if data['op'] == 'change':
                    self.queued[key]['name'] = data['name']
                if data['op'] == 'move':
                    self.queued[data['before']] = self.queued.pop(data['before'])
            return dict(items=list(self.queued.values()))
        if path.startswith('later/'):
            return dict(item=self.queued[path.split('/')[1]])
        raise AssertionError(path)


def setup():
    return live.Run(Home(), 'box', 'claude', live.Budget(5, 10), 'scratch')


class Proof(unittest.TestCase):
    def test_success_and_cleanup(self):
        for issue in (167, 171, 248, 779, 180, 232):
            with self.subTest(issue=issue):
                run = setup()
                run.check(issue)
                self.assertEqual(run.cleanup(), 0)
                self.assertEqual(run.api.rows[0]['status'], 'idle')
                self.assertEqual(run.api.rows[1]['status'], 'stopped')
                body = run.api.posts[0][1]
                self.assertTrue(body['create'])
                self.assertEqual((body['by'], body['model']), ('claude', 'haiku'))
                self.assertTrue(body['folder'].startswith('scratch/'))

    def test_timing_never_accepts_a_lost_page_as_a_good_sample(self):
        run = setup()
        call = run.api.call
        def gap(path, data=None, **query):
            result = call(path, data, **query)
            if query.get('follow'):
                result['start'] += 1
            return result
        run.api.call = gap
        with self.assertRaisesRegex(live.Failure, 'transcript gap'):
            run.check(232, samples=1)
        self.assertEqual(len([p for p, _ in run.api.posts if p == 'message']), 1)
        self.assertEqual(run.cleanup(), 0)

    def test_foreign_job_or_old_sid_is_never_used_even_on_cleanup(self):
        for bad in [dict(machine='other'), dict(sid=OLD), dict(sid='../unexpected'), dict(kind='resume')]:
            run = setup()
            run.api.job.update(bad)
            with self.assertRaises(live.Failure):
                run.start()
            self.assertTrue(run.cleanup())
            self.assertEqual([k for k, _ in run.api.posts], ['new'])

    def test_changed_owner_folder_agent_or_duplicate_id_blocks_every_write(self):
        for bad in [dict(started_by='you'), dict(folder='elsewhere'), dict(agent='codex'), None]:
            run = setup()
            c = run.start()
            if bad:
                run.api.rows[1].update(bad)
            else:
                run.api.rows.append(dict(run.api.rows[1]))
            for route in ('message', 'interrupt', 'answer', 'action', 'handover'):
                with self.assertRaises(live.Failure):
                    run.post(c, route)
            self.assertEqual(run.cleanup(), 1)
            self.assertEqual([k for k, _ in run.api.posts], ['new'])

    def test_even_an_identical_object_is_not_a_receipt(self):
        run = setup()
        c = run.start()
        with self.assertRaises(live.Failure):
            run.stop(live.Chat(**vars(c)))
        with self.assertRaises(live.Failure):
            run.post(c, 'answer', choice='allow')
        self.assertEqual(len(run.api.posts), 1)

    def test_interrupt_recovers_job_without_another_start(self):
        run = setup()
        run.api.interrupt = True
        with self.assertRaises(KeyboardInterrupt):
            run.start()
        self.assertEqual(run.cleanup(), 0)
        self.assertEqual([k for k, _ in run.api.posts], ['new', 'action'])

    def test_caps_reserved_before_post(self):
        for chats, messages in [(0, 1), (1, 0)]:
            run = setup()
            run.budget = live.Budget(chats, messages)
            with self.assertRaises(live.Skip):
                run.start()
            self.assertFalse(run.api.posts)
        run = setup()
        run.budget = live.Budget(1, 1)
        c = run.start()
        with self.assertRaises(live.Skip):
            run.send(c, 'later')
        self.assertEqual(run.cleanup(), 0)

    def test_future_work_is_cancelled_and_changes_are_scoped(self):
        for issue in (164, 491):
            run = setup()
            run.check(issue)
            self.assertTrue(run.api.queued)
            self.assertTrue(all(x['state'] == 'cancelled' for x in run.api.queued.values()))
            with self.assertRaises(live.Failure):
                run.cancel('q-aaaaaaaaaaaa')

    def test_dry_and_real_output(self):
        args = ['--machine', 'box', '--issue', '248', '--agent', 'claude']
        output = io.StringIO()
        with patch.object(live, 'API') as api, contextlib.redirect_stdout(output):
            self.assertEqual(live.main(args), 0)
            api.assert_not_called()
            api.return_value = Home()
            self.assertEqual(live.main(args + ['--run', '--server', 'http://example.invalid']), 0)
        for secret in ('box', 'example.invalid', 'private', NEW, 'Reply with'):
            self.assertNotIn(secret, output.getvalue())
        self.assertIn('needs a person', output.getvalue())
        self.assertIn('pass', output.getvalue())

    def test_wire_identifies_a_tool_and_never_follows_a_redirect(self):
        with patch.object(live.http.client, 'HTTPConnection') as conn:
            response = conn.return_value.getresponse.return_value
            response.status = 302
            with self.assertRaises(live.HTTP):
                live.API('http://example.invalid').call('new', dict(by='claude'))
            conn.return_value.request.assert_called_once()
            method, path, data, headers = conn.return_value.request.call_args.args
            self.assertEqual((method, path, json.loads(data)['by']), ('POST', '/api/new', 'claude'))
            self.assertIn('Python-urllib', headers['User-Agent'])
            self.assertEqual(headers['X-Switchboard'], '1')
            self.assertRegex(headers['X-Request-Id'], '^[0-9a-f]{32}$')

    def test_lost_queue_response_cancels_the_exact_new_task_only(self):
        run = setup()
        call = run.api.call

        def lose(path, data=None, **q):
            value = call(path, data, **q)
            if path == 'new':
                raise live.Skip('response lost')
            return value

        run.api.call = lose
        with self.assertRaises(live.Skip):
            run.check(491)
        self.assertEqual(run.cleanup(), 0)
        self.assertEqual([x['state'] for x in run.api.queued.values()], ['cancelled'])
        self.assertEqual([k for k, _ in run.api.posts], ['new', 'later'])

    def test_wrong_child_source_never_launches(self):
        run = setup()
        c = run.start()
        body = {'from': dict(machine=c.machine, sid=OLD)}
        with self.assertRaises(live.Failure):
            run.launch('subchats', body, c.agent, c.folder, c)
        self.assertEqual([k for k, _ in run.api.posts], ['new'])

    def test_only_exact_negative_answers(self):
        run = setup()
        c = run.start()
        call = run.api.call
        answers = []

        def question(path, data=None, **q):
            if path == 'answer':
                answers.append(data)
                return dict(ok=True)
            if path.startswith('asks/'):
                return dict(asks=[])
            return call(path, data, **q)

        run.api.call = question
        run.answer(c, dict(kind='permission', id='one', choices=['allow', 'deny']), True)
        run.answer(c, dict(kind='question', id='two', questions=[dict(options=[dict(label='Yes'), dict(label='No')])]))
        with self.assertRaises(live.Skip):
            run.answer(c, dict(kind='question', id='three', questions=[dict(options=[dict(label='No problem')])]))
        self.assertEqual([a['choice'] for a in answers], ['deny', 'answer'])
        self.assertEqual(answers[1]['answers'], [dict(pick=[1])])

    def test_signal_during_check_runs_cleanup(self):
        home = Home()
        home.interrupt = True
        with patch.object(live, 'API', return_value=home), contextlib.redirect_stdout(io.StringIO()):
            code = live.main(['--machine', 'box', '--agent', 'claude', '--issue', '171',
                              '--run', '--server', 'http://example.invalid'])
        self.assertEqual(code, 130)
        self.assertEqual(home.rows[1]['status'], 'stopped')
        self.assertEqual(home.rows[0]['status'], 'idle')
