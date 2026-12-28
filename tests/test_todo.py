"""What a chat still needs from its user (#652): the lists on the server, the agent's tool, the hooks and the check of a reply."""
import json, os, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock

_PRIVATE = ('agent/sb.py', 'server/server.py', 'server/fleet.py', 'server/todo.py')
if not all((Path(__file__).resolve().parents[1] / path).is_file() for path in _PRIVATE):
    raise unittest.SkipTest('Private files are missing from this export.')

from tests.helpers import fresh_sb, until
from tests.test_acp_chats import ChatBase
from tests.test_sub_chats import CHILD, FEATURES, FROM, OTHER, Base, Three, chat
from tests.test_codex import CodexBase
import server, todo  # noqa: E402  (test_sub_chats puts server/ on the path)

NEW = 'cc' * 4 + '-1111-2222-3333-444444444444'


class Desk(Three):
    def __init__(self):
        super().__init__()
        self.features, self.marks, self.told = [*FEATURES, 'user_todo'], {}, []
        self.old, self.fresh = [], {}

    def __call__(self, target, req, timeout):
        r = super().__call__(target, req, timeout)
        if req['verb'] == 'list' and target == 'me@x':
            r['replaced'] = [dict(x) for x in self.old]
        if req['verb'] == 'fresh':
            self.fresh['f1'] = req['sid']
            return {'ok': True, 'job': 'f1'}
        if req['verb'] == 'job' and req['id'] in self.fresh:  # as the helper: the old chat goes behind the new one
            old = next((x for x in self.rows['desk'] if x['sid'] == self.fresh[req['id']]), None)
            if old:
                self.rows['desk'].remove(old)
                self.old.append(old)
                self.rows['desk'].append(chat(NEW, status='idle', started=time.time()))
            return {'ok': True, 'state': 'done', 'sid': NEW, 'name': 'x'}
        if req['verb'] == 'todo_marks':
            self.marks[req['sid']] = req['marks']
            return {'ok': True, 'told': list(self.told)}
        return r


class Lists(Base):
    def setUp(self):
        self.now = time.time()
        self.make(Desk(), clock=lambda: self.now)
        self.row().update(status='idle')
        self.app.feat.todo.spawn = lambda fn: fn()
        self.app.fleet.poll()

    def row(self, sid=FROM):
        return self.f.chat(sid)

    def agent(self, do, sid=FROM, **kw):
        return self.app.post('/api/todo/agent', dict(kw, do=do, **{'from': {'machine': 'desk', 'sid': sid}}))

    def add(self, text='Sign in to the store', **kw):
        return self.agent('add', text=text, **kw)['items'][0]['id']

    def me(self, do, tid, sid=FROM, **kw):
        return self.app.post('/api/todo', dict(kw, machine='desk', sid=sid, id=tid, do=do))

    def items(self, sid=FROM):
        return self.app.get(f'/api/todo/desk/{sid}', {})['items']

    def listed(self, sid=FROM):
        snap = self.app.get('/api/sessions', {})
        return next(s for m in snap['machines'] for s in m['sessions'] if s['sid'] == sid)

    def no(self, code, fn, *a, **kw):
        with self.assertRaises(server.HttpError) as e:
            fn(*a, **kw)
        self.assertEqual(e.exception.code, code, str(e.exception))
        return str(e.exception)

    def ping(self, why, sid=FROM, **kw):
        self.app.ping(dict(kw, machine='desk', session_id=sid, why=why))

    def test_the_agent_adds_changes_and_closes(self):
        a = self.add('Run this', command='make\nmake check', link='https://example.com/a?b=1')
        i = self.items()[0]
        self.assertEqual((i['text'], i['command'], i['link'], i['by'], i['state'], i['blocks'], i['sent']),
                         ('Run this', 'make\nmake check', 'https://example.com/a?b=1', 'agent', 'open', False, False))
        self.assertEqual({k: self.listed()['todo'][k] for k in ('open', 'blocking', 'unsent')}, {'open': 1, 'blocking': 0, 'unsent': 0})
        self.assertIn('todo', self.app.get('/api/sessions', {})['features'])
        self.agent('change', id=a, text='Run both')
        self.assertEqual((self.items()[0]['text'], self.items()[0]['command']), ('Run both', 'make\nmake check'))
        self.assertEqual(self.add('run BOTH.'), a, 'the same request twice is one item')
        self.agent('close', id=a)
        self.agent('close', id=a)
        self.assertEqual(self.items()[0]['state'], 'closed')
        self.assertNotIn('todo', self.listed())

    def test_what_an_item_may_hold(self):
        for bad in ({'text': ''}, {'text': 'x' * 201}, {'text': 'a\nb'}, {'text': None}, {'text': 'x', 'command': 'rm \u202e x'}, {'text': 'x', 'command': 'a\x1b[2Jb'},
                    {'text': 'x', 'command': 'a\u200bb'}, {'text': 'x', 'command': 'a\rb'}, {'text': 'x', 'command': 'y' * 2001},
                    {'text': 'x', 'link': 'file:///etc/passwd'}, {'text': 'x', 'link': 'javascript:alert(1)'}, {'text': 'x', 'link': 'https://good.example@bad.example/'},
                    {'text': 'x', 'link': 'https://a b'}, {'text': 'x', 'link': 'https://ex\u0430mple.com'}, {'text': 'x', 'link': 'https://example.com\uff0fa'},
                    {'text': 'x', 'command': 'a\u00a0b'}, {'text': 'x', 'command': 'a' + ' ' * 300 + 'b'}, {'text': 'x', 'command': 'a\n\n\n\n\nb'}, {'text': 'x', 'link': 'https://'}, {'text': 'x', 'answer': 'maybe'}, {'text': 'x', 'blocks': 'yes'}):
            self.no(400, self.agent, 'add', **bad)
        self.no(400, self.agent, 'tick', id='t-00000000')
        self.assertEqual(self.items(), [])
        self.add('Fine', command='make \n', link='http://[::1]:80/\u00e9')
        self.assertEqual(self.items()[0]['command'], 'make', 'pasting it runs nothing')

    def test_an_eleventh_is_refused(self):
        for n in range(10):
            self.add(f'Number {n}')
        self.assertIn('Close', self.no(409, self.add, 'One more'))
        self.assertEqual(len(self.items()), 10)

    def test_only_the_person_ticks(self):
        a, b, c = self.add('Sign in'), self.add('Delete the old one?', answer='yesno'), self.add('Which name?', answer='text')
        for do in ('done', 'answer', 'dismiss', 'reopen'):
            self.no(400, self.agent, do, id=a)
        self.no(400, self.me, 'answer', a, answer='yes')
        self.no(400, self.me, 'answer', b, answer='sure')
        self.no(404, self.me, 'done', 't-00000000')
        self.no(404, self.agent, 'close', sid=OTHER, id=a)
        self.assertEqual(self.me('done', a)['item']['state'], 'done')
        self.assertTrue(self.me('done', a)['ok'], 'the same tap twice')
        self.no(409, self.me, 'dismiss', a)
        self.me('answer', b, answer='no')
        self.me('answer', c, answer='Blue')
        self.assertEqual(self.listed()['todo']['unsent'], 3)
        self.assertEqual([m['line'] for m in self.f.marks[FROM]],
                         ['- "Sign in": the user did it', '- "Delete the old one?": the user answered "no"', '- "Which name?": the user answered "Blue"'])
        self.assertIn('finished', self.agent('close', id=b)['note'])
        got = {i['text']: i for i in self.agent('list')['items']}
        self.assertEqual((got['Sign in']['state'], got['Which name?']['user_said']), ('done', 'Blue'))
        self.assertTrue(all(i['sent'] for i in self.items()))
        self.assertNotIn('todo', self.listed())
        self.no(409, self.me, 'reopen', a)

    def test_an_answer_in_the_persons_own_words(self):
        for said in ('Yes \u2764\ufe0f', '\U0001f469\u200d\U0001f4bb', '\u0645\u06cc\u200c\u062e\u0648\u0627\u0647\u0645', 'one\r\ntwo'):
            a = self.add('Which?', answer='text')
            self.assertEqual(self.me('answer', a, answer=said)['item']['said'], said.replace('\r\n', '\n'))
        a = self.add('Which?', answer='text')
        self.no(400, self.me, 'answer', a, answer='a\x1b[2J')

    def test_a_yes_to_what_it_said_before(self):
        a = self.add('Delete the old copy?', answer='yesno', command='rm old')
        rev = self.items()[0]['rev']
        self.agent('change', id=a, text='Delete the old copy?', blocks=True)
        self.assertEqual(self.items()[0]['rev'], rev, 'nothing the yes is about')
        self.agent('change', id=a, text='Delete everything?', command='rm *')
        with self.assertRaises(server.HttpError) as e:
            self.me('answer', a, answer='yes', rev=rev)
        self.assertEqual((e.exception.code, e.exception.extra['item']['text']), (409, 'Delete everything?'))
        self.assertEqual(self.me('answer', a, answer='yes', rev=e.exception.extra['item']['rev'])['item']['state'], 'answered')

    def test_the_same_words_about_another_command(self):
        a = self.add('Run this', command='one')
        self.assertNotEqual(self.add('Run this', command='two'), a)
        self.assertEqual(self.add('Run this', command='one'), a)
        self.assertEqual(sorted(i['command'] for i in self.items()), ['one', 'two'])

    def test_a_loop_does_not_fill_the_disk(self):
        self.me('done', self.add('Keep'))
        for n in range(70):
            self.now += 1
            self.agent('close', id=self.add(f'Number {n}'))
        got = self.items()
        self.assertEqual(len(got), todo.ENDED_MAX + 1)
        self.assertIn('Keep', [i['text'] for i in got], 'the chat has not been told of it')

    def test_pushed_and_turns_stay_bounded(self):
        td = self.app.feat.todo
        for i in range(todo.CHATS_KEEP + 50):
            td.pushed[f'desk/old-{i}'] = ([], self.now - todo.SEEN_KEEP - 10)
        with td.lock:
            td._held()
        self.assertLessEqual(len(td.pushed), todo.CHATS_KEEP)
        for i in range(2005):
            td.turns[f'desk/t-{i}'] = self.now
        td.attach('j1', 'desk', {'said': [{'text': 'hi'}]}, {'verb': 'say', 'sid': FROM, 'text': 'hi'})
        self.assertEqual(len(td.turns), 2000)
        self.assertIn('desk/t-2004', td.turns)
        self.assertNotIn('desk/t-0', td.turns)
        self.assertIn('desk/' + FROM, td.turns)

    def test_an_answer_that_got_lost_can_be_asked_for_again(self):
        self.me('answer', self.add('Which?', answer='text'), answer='Blue')
        for _ in range(2):
            self.assertEqual([i.get('user_said') for i in self.agent('list')['items']], ['Blue'])

    def test_only_the_exact_tool_request_gets_a_reply(self):
        self.ping('prompt')
        tid = self.add('Please sign in.')
        self.ping('stop', todo_found=[{'text': 'Please sign in.'}, {'text': 'Something else.'}],
                  todo_reply='3.0', todo_offset=3, todo_digest='b' * 64)
        self.assertEqual([(i['id'], i['reply']) for i in self.items()], [(tid, '3.0')])
        self.agent('change', id=tid, text='Please sign out.')
        self.assertIsNone(self.items()[0]['source'])

    def test_reply_keeps_its_original_chat(self):
        self.ping('stop', todo_found=[{'text': 'Please sign in.'}], todo_reply='42.0', todo_offset=42, todo_digest='a' * 64)
        self.f.rows['desk'].append(chat(NEW, status='idle', started=self.now))
        self.app.fleet.poll()
        self.app.feat.threads.record(f'desk/{NEW}', f'desk/{FROM}', 'fresh')
        self.app.feat.after_poll()
        self.assertEqual(self.items(NEW)[0]['source'], dict(machine='desk', sid=FROM, at=42, digest='a' * 64))

    def test_a_replaced_chat_uses_nothing_up(self):
        a = self.add()
        self.f.rows['desk'].append(chat(NEW, status='idle', started=self.now))
        self.app.fleet.poll()
        self.app.feat.threads.record(f'desk/{NEW}', f'desk/{FROM}', 'fresh')
        self.app.feat.after_poll()
        self.me('done', a, sid=NEW)
        self.assertEqual(self.agent('list')['items'][0]['state'], 'done')
        self.assertFalse(self.items(NEW)[0]['sent'])
        self.agent('list', sid=NEW)
        self.assertTrue(self.items(NEW)[0]['sent'])

    def test_it_moves_when_a_sleeping_chat_starts_from_a_summary(self):
        opened, done = self.add(), self.add('Plug in the phone')
        self.row().update(status='stopped', ctx=165_000, limit=1_000_000)
        self.app.fleet.poll()
        self.me('done', done)
        job = self.app.post('/api/wake', {'machine': 'desk', 'sid': FROM, 'how': 'summary'})['job']
        until(lambda: self.app.jobs[job]['state'] in ('done', 'error'), 'the new chat starts')
        self.assertEqual(self.app.jobs[job]['state'], 'done', self.app.jobs[job])
        self.app.fleet.poll()
        self.assertEqual((self.app.jobs[job]['kind'], self.app.jobs[job]['sid']), ('fresh', NEW))
        until(lambda: f'desk/{NEW}' in self.app.feat.threads.store()['auto'], 'the server links the two')
        self.app.feat.after_poll()
        self.assertEqual([(i['id'], i['state'], i['sent']) for i in self.items(NEW)], [(opened, 'open', False), (done, 'done', False)])
        self.assertEqual({k: self.listed(NEW)['todo'][k] for k in ('open', 'unsent')}, {'open': 1, 'unsent': 1})
        self.assertEqual(self.sent(), [], 'starting it sends none of it')
        send = lambda: self.app.post('/api/todo/send', {'machine': 'desk', 'sid': NEW})
        self.assertEqual(send()['state'], 'sent')
        until(lambda: self.items(NEW)[1]['sent'], 'the answer goes')
        self.assertEqual(send()['state'], 'none')
        self.assertEqual([(r['sid'], r['prompt'].count('Plug in the phone'), 'Sign in' in r['prompt']) for r in self.sent()], [(NEW, 1, False)])
        self.assertEqual(self.f.marks.get(NEW) or [], [], 'and its helper has nothing left to add')
        self.assertEqual([(i['id'], i['state']) for i in self.items(NEW)], [(opened, 'open'), (done, 'done')])

    def test_taken_back_before_it_was_sent(self):
        a = self.add()
        self.me('done', a)
        key = self.f.marks[FROM][0]['key']
        self.me('reopen', a)
        self.assertEqual((self.items()[0]['state'], self.f.marks[FROM]), ('open', []))
        self.ping('prompt', todo_told=[key])  # its helper had told it a moment before
        self.app.feat.todo.tick()
        self.assertIn('took back', self.f.marks[FROM][0]['line'])

    def test_a_typed_message_takes_it_along(self):
        self.me('done', self.add())
        self.ping('prompt', todo_told=[self.f.marks[FROM][0]['key']])
        self.assertTrue(self.items()[0]['sent'])

    def test_a_computer_that_is_asked_again(self):
        self.f.down.add('desk')
        self.me('done', self.add())
        self.assertNotIn(FROM, self.f.marks)
        self.f.down.clear()
        self.now += 61
        self.app.fleet.poll()
        self.app.feat.todo.tick()
        self.f.told = [self.f.marks[FROM][0]['key']]  # told, and the ping that says so was lost
        self.now += 61
        self.app.feat.todo.tick()
        self.assertTrue(self.items()[0]['sent'])

    def sent(self):
        return [r for _, r in list(self.f.calls) if r['verb'] in ('resume', 'say', 'relaunch', 'start') and r.get('prompt')]

    def test_send_now_and_a_message(self):
        send = lambda: self.app.post('/api/todo/send', {'machine': 'desk', 'sid': FROM})
        self.assertEqual(send()['state'], 'none')
        self.me('done', self.add())
        self.assertEqual(send()['state'], 'sent')
        until(lambda: self.sent(), 'the message goes')
        self.assertTrue(self.sent()[0]['prompt'].endswith('checklist in Switchboard (the list is up to date, nothing to tick or close for these):\n- "Sign in to the store": the user did it'), self.sent())
        self.assertEqual(self.f.marks[FROM], [], 'its helper has nothing left to add')
        until(lambda: self.items()[0]['sent'], 'and is over')
        self.assertEqual(send()['state'], 'none')

    def attached(self, text):
        return self.app.feat.todo.attach('j1', 'desk', {'said': [1]}, {'verb': 'resume', 'sid': FROM, 'prompt': text})['prompt']

    def test_a_command_gets_no_note(self):
        self.me('done', self.add())
        self.assertEqual(self.attached('/compact'), '/compact')
        self.assertEqual(self.listed()['todo']['unsent'], 1)
        self.assertIn('checklist', self.attached('Go on'))

    def test_as_many_long_answers_as_fit(self):
        for n in range(10):
            self.me('answer', self.add(f'Number {n}', answer='text'), answer=str(n) * 1999)
        first = self.attached('Go on')
        self.assertLessEqual(len(first), todo.SAY_MAX)
        self.assertEqual((first.count('the user answered'), self.listed()['todo']['unsent']), (9, 1))
        self.app.feat.todo.job_done('j1', {'state': 'done'})
        self.assertIn('Number 9', self.attached('And'))

    def test_reopen_lists_before_reporting_empty(self):
        self.add()
        td = self.app.feat.todo
        for read in (self.items, lambda: td.all()['chats']):
            td.mem.loaded = False
            td.lists = {}
            self.assertTrue(read())

    def test_board_and_message_recover_without_opening_checklist(self):
        item = self.add(blocks=True)
        td = self.app.feat.todo
        td.mem.loaded = False
        td.lists = {}
        self.assertEqual(self.listed()['todo']['blocking'], 1)
        self.me('done', item)
        td.mem.loaded = False
        td.lists = {}
        self.assertIn('checklist', self.attached('Next'))

    def test_send_reopens_before_claiming_nothing_waits(self):
        self.me('done', self.add())
        td = self.app.feat.todo
        td.mem.loaded = False
        td.lists = {}
        with mock.patch.object(self.app, 'message', return_value={'job': 'j1'}) as send:
            self.assertEqual(td.send({'machine': 'desk', 'sid': FROM}, 'desktop', None)['job'], 'j1')
            send.assert_called_once()

    def test_checklist_delivery_after_restart(self):
        self.me('done', self.add())
        self.assertIn('checklist', self.attached('First'))
        self.now += todo.PUSH_AGAIN + 1
        td = self.app.feat.todo
        td.tick()
        self.assertEqual('Next', self.attached('Next'))
        td.job_done('j1', {'state': 'error', 'maybe_sent': True})
        self.assertEqual('Next', self.attached('Next'))
        self.assertFalse(self.items()[0]['sent'])
        self.app.jobs['j1'] = {'state': 'done'}
        td.tick()
        self.assertTrue(self.items()[0]['sent'])
        self.assertEqual('Next', self.attached('Next'))

    def test_failed_checklist_reservation_keeps_answer(self):
        self.me('done', self.add())
        with mock.patch.object(self.app.feat.todo.mem, 'save', side_effect=OSError()):
            self.no(503, self.attached, 'First')
        self.assertIn('checklist', self.attached('Next'))

    def test_a_message_that_failed_leaves_it_for_the_next(self):
        self.me('done', self.add())
        self.f.fate['job'] = {'state': 'error', 'error': 'No.', 'unstarted': True}
        self.app.post('/api/todo/send', {'machine': 'desk', 'sid': FROM})
        until(lambda: any(j.get('state') == 'error' for j in self.app.jobs.values()), 'it failed')
        until(lambda: self.listed().get('todo', {}).get('unsent') == 1, 'still to be told')
        self.assertFalse(self.items()[0]['sent'])

    def test_a_running_codex_chat_hears_with_the_next(self):
        self.row().update(agent='codex', status='idle', account='openai')
        self.app.fleet.poll()
        self.me('done', self.add())
        self.assertEqual(self.app.post('/api/todo/send', {'machine': 'desk', 'sid': FROM})['state'], 'next')

    def test_it_survives_a_restart_and_a_new_id(self):
        a = self.add()
        self.app.feat.threads.record(f'desk/{NEW}', f'desk/{FROM}', 'resumed')
        self.app.feat.after_poll()
        self.f.rows['desk'] = [chat(NEW, status='idle', started=self.now)]
        self.make(self.f, self.state, clock=lambda: self.now)
        self.app.feat.todo.spawn = lambda fn: fn()
        self.listed(NEW)
        self.assertEqual([i['id'] for i in self.items(NEW)], [a])
        self.assertEqual(self.listed(NEW)['todo']['open'], 1)
        self.agent('change', NEW, id=a, text='Still')
        self.me('done', a, sid=FROM)  # an app that still holds the old id
        self.assertEqual(self.items(NEW)[0]['state'], 'done')
        self.assertIn(NEW, self.f.marks)

    def test_what_is_kept(self):
        a, b = self.add('Old'), self.add('No')
        self.agent('close', id=a)
        self.me('dismiss', b)
        self.agent('list')
        self.now += 2 * 86400
        self.assertEqual(self.items(), [])
        self.ping('stop', todo_found=[{'text': 'No!'}, {'text': 'Old'}])
        self.assertEqual([i['text'] for i in self.items()], ['Old'], 'what was dismissed does not come back')

    def test_blocking_is_the_needs_you_card(self):
        a = self.add('Which key?', blocks=True)
        row = self.listed()
        self.assertEqual((row['activity'], row['needs'], row['ask']['todo'], row['todo']['blocking']), ('needs', 'Which key?', a, 1))
        self.row().update(needs='Which one?', ask={'kind': 'open', 'summary': 'Which one?', 'source': 'reply'})
        self.app.fleet.poll()
        row = self.listed()
        if row['activity'] == 'needs':
            self.assertEqual((row['ask']['summary'], row['ask']['todo']), ('Which one?', a), 'one card')
        self.row().update(status='waiting', ask=None, needs=None)
        self.app.fleet.poll()
        self.assertNotIn('todo', self.listed().get('ask') or {}, 'never a permission')
        self.row().update(status='busy')
        self.app.fleet.poll()
        self.assertNotEqual(self.listed()['activity'], 'needs')

    def test_a_sub_chat_counts_on_its_parent(self):
        self.row().update(status='busy')
        self.app.fleet.poll()
        self.start()
        sid = until(lambda: next((r['sid'] for r in self.f.rows['desk'] if r['sid'] != FROM), None), 'it started')
        self.app.fleet.poll()
        until(lambda: self.app.fleet.poll() or (self.listed().get('subs') or {}), 'it is under its parent')
        self.add('Look at it', sid=sid)
        self.assertEqual(self.listed()['subs']['todo'], 1)
        r = self.app.get(f'/api/todo/desk/{FROM}', {})
        self.assertEqual(([s['sid'] for s in r['subs']], r['items']), ([sid], []))
        self.add('Mine', blocks=True)
        self.assertEqual([(c['sid'], len(c['items'])) for c in self.app.get('/api/todo', {})['chats']], [(FROM, 1), (sid, 1)])

    def test_what_a_reply_asked(self):
        self.ping('stop', todo_found=[{'text': 'Please run this.', 'command': 'make x', 'cut': True}, {'text': 'x' * 300}, 'x'], todo_reply='u.0')
        i = self.items()[0]
        self.assertEqual((i['text'], i['by'], i['reply'], i['command_cut']), ('Please run this.', 'reply', 'u.0', True))
        self.ping('stop', todo_found=[{'text': 'Run it now, please', 'command': 'make x'}])
        self.assertEqual(len([x for x in self.items() if x['state'] == 'open']), 1)
        self.agent('close', id=i['id'])
        self.now += 5
        self.ping('prompt')
        self.add('Mine')
        self.ping('stop', todo_found=[{'text': 'Something else entirely'}])
        self.assertEqual([x['text'] for x in self.items() if x['state'] == 'open'], ['Mine'], 'the agent used its tool in this turn')

    def test_found_ones_leave_room(self):
        words = ('Alpha', 'Bravo', 'Charlie', 'Delta', 'Echo', 'Foxtrot', 'Golf')
        for w in words:
            self.ping('stop', todo_found=[{'text': w}])
        self.assertEqual(len(self.items()), todo.FOUND_MAX)
        self.ping('stop', sid=OTHER, todo_found=[{'text': 'Hotel'}])
        self.assertNotIn(f'desk/{OTHER}', self.app.feat.todo.lists, 'a chat nobody lists')
        self.no(404, self.agent, 'add', sid=OTHER, text='x')

    def test_a_message_that_only_says_done(self):
        a = self.add()
        self.ping('prompt', todo_done=True)
        self.assertEqual(self.items()[0]['state'], 'done')
        self.assertTrue(self.items()[0]['sent'])
        b, c = self.add('One'), self.add('Two')
        self.ping('prompt', todo_done=True)
        self.assertEqual({i['id']: i['state'] for i in self.items()}, {a: 'done', b: 'open', c: 'open'}, 'in doubt they stay')

    def test_a_chat_that_is_none(self):
        for m, s in (('nowhere', FROM), ('desk', '../x'), (None, None)):
            self.no(400, self.app.post, '/api/todo/agent', {'do': 'list', 'from': {'machine': m, 'sid': s}})


class Helper(unittest.TestCase):
    def setUp(self):
        self.sb = fresh_sb(Path(mkdtemp()))

    def hook(self, ev, **kw):
        inp, pings = dict(kw, hook_event_name=ev, session_id=FROM), []
        out = self.sb.handle_hook(inp, time.time(), None, spawn=lambda *a: None, notify=lambda *a: None, budget={'blocking': False, 'block': None})
        self.sb.hook_ping(inp, out, time.time(), ping=pings.append)
        return (((out or {}).get('hookSpecificOutput') or {}).get('additionalContext') or ''), pings[0]

    def test_told_once_with_the_next_prompt(self):
        marks = lambda *m: self.sb.rpc({'verb': 'todo_marks', 'sid': FROM, 'marks': [{'key': k, 'line': f'- {k}'} for k in m]}, time.time(), agents=[])
        self.assertEqual(marks()['told'], [])
        self.assertFalse(self.sb._todo_file(FROM).exists())
        marks('a', 'b')
        note = '<task-notification>\n<task-id>x</task-id>\n</task-notification>'
        self.assertNotIn('checklist', self.hook('UserPromptSubmit', prompt=note)[0], 'only with what a person typed')
        text, ping = self.hook('UserPromptSubmit', prompt='Go on')
        self.assertIn("From the user, on this chat's checklist in Switchboard (the list is up to date, nothing to tick or close for these):\n- a\n- b", text)
        self.assertEqual(ping['todo_told'], ['a', 'b'])
        self.assertEqual(self.hook('UserPromptSubmit', prompt='And')[0], '')
        self.assertEqual(marks('b', 'c')['told'], ['a', 'b'])
        self.assertIn('\n- c', self.hook('UserPromptSubmit', prompt='x')[0])
        self.assertIn('user_todo', self.sb.AGENT_FEATURES)
        for bad in ({'sid': '../x', 'marks': []}, {'sid': FROM, 'marks': 'x'}, {'sid': FROM, 'marks': [{'key': 1}]}):
            with self.assertRaises(ValueError):
                self.sb.rpc_todo_marks(bad, 1)

    def test_long_ones_go_one_after_the_other(self):
        self.sb.rpc_todo_marks({'sid': FROM, 'marks': [{'key': str(n), 'line': f'- {n} ' + 'x' * 5000} for n in range(3)]}, time.time())
        for n in '012':
            text, ping = self.hook('UserPromptSubmit', prompt='Go on')
            self.assertIn(f'- {n} x', text)
            self.assertLess(len(text), self.sb.INJECT_MAX)
            self.assertEqual(ping['todo_told'][-1], n)

    def test_a_long_reply_takes_no_time(self):
        for reply in ('\n' * 30_000, 'a\n' * 15_000, 'Please run `x`.\n\n' * 1700):
            at = time.monotonic()
            self.sb.todo_in_reply(reply)
            self.assertLess(time.monotonic() - at, 1)

    def test_a_message_that_is_only_done(self):
        for p, want in (("Done!", True), ("it's done", True), ('I did it.', True), ('done with that, now the other one', None), ('yes', None)):
            self.assertEqual(self.hook('UserPromptSubmit', prompt=p)[1].get('todo_done'), want, p)

    def test_reply_locations_use_real_line_offsets(self):
        tp = self.sb.paths()['state'].parent / 'reply.jsonl'
        tp.parent.mkdir(parents=True, exist_ok=True)
        said = 'Please restart the printer.'
        for codex, row in [
            (False, dict(type='assistant', message=dict(role='assistant', content=[dict(type='text', text=said)]))),
            (True, dict(type='event_msg', payload=dict(type='agent_message', message=said))),
        ]:
            tp.write_bytes(b'{}\n' + json.dumps(row).encode() + b'\n')
            inp = dict(transcript_path=str(tp), last_assistant_message=said)
            ping = self.sb.todo_ping('stop', FROM, inp, codex=codex)
            self.assertEqual((ping['todo_reply'], ping['todo_offset']), ('3.0', 3))
            self.assertIsNone(self.sb._todo_reply(str(tp), said + ' Later.', codex)['todo_reply'])
        tp.write_bytes(b'{}\n' + json.dumps(dict(k='text', text=said)).encode() + b'\n')
        it = self.sb.AcpItems(tp).last()
        with mock.patch.object(self.sb, 'mask_keys', return_value=('hidden', 1)):
            self.assertIsNone(self.sb._todo_source(it)['todo_reply'])
        self.assertEqual((it['id'], it['o']), ('3.0', 3))

    def test_a_finished_reply(self):
        _, ping = self.hook('Stop', last_assistant_message='Built.\n\nPlease run `make install` in the repo.')
        self.assertEqual(ping['todo_found'], [{'text': 'Please run make install in the repo.', 'command': 'make install', 'cut': False}])
        self.assertNotIn('todo_found', self.hook('Stop', last_assistant_message='All tests pass.')[1])
        tp = self.sb.paths()['state'].parent / 't.jsonl'
        tp.parent.mkdir(parents=True, exist_ok=True)
        tp.write_text(json.dumps({'type': 'assistant', 'uuid': 'u1', 'message': {'role': 'assistant', 'content': [{'type': 'text', 'text': 'Please restart the printer.'}]}}) + '\n')
        self.assertEqual(self.hook('Stop', transcript_path=str(tp))[1]['todo_reply'], 'u1.0')

    def found(self, reply):
        return [(i['text'], i.get('command'), i.get('link')) for i in self.sb.todo_in_reply(reply)]

    def test_requests_in_a_reply(self):
        self.assertEqual(self.found('It builds.\n\n## What I need from you\n\n1. **Sign in** to [the store](https://store.example.com/login).\n'
                                    '2. Run `npm publish`\n   - it takes a minute\n3. Which name do you want?\n\n## Next\n- I test it'),
                         [('Sign in to the store.', None, 'https://store.example.com/login'), ('Run npm publish', 'npm publish', None)])
        self.assertEqual(self.found('Ready.\n\nPlease run this in your terminal:\n\n```bash\ncd app\nmake install\n```\n\nThen I go on.'),
                         [('Please run this in your terminal.', 'cd app\nmake install', None)])
        self.assertEqual(self.found("You'll need to approve the request on your phone. I'll wait."), [("You'll need to approve the request on your phone.", None, None)])
        self.assertEqual(self.found('**Your turn:**\n- Plug in the phone\n- [ ] Unlock it'), [('Plug in the phone', None, None), ('Unlock it', None, None)])

    def test_a_reply_that_waits_for_the_user(self):
        """What Claude Code and Antigravity really wrote: no "please", but they can't go on."""
        page = 'https://example.com/login'
        self.assertEqual(self.found(f'1. Sign in at {page} with your hosting account.\n2. Upload the bakery logo there yourself, since I can\u2019t sign in or upload for you.\n'
                                    "3. Tell me when the logo is up, and I'll finish the small green page."),
                         [(f'Sign in at {page} with your hosting account.', None, page), ('Upload the bakery logo there yourself.', None, None)])
        self.assertEqual(self.found(f"1. Sign in to your hosting account at {page}.\n2. Upload your bakery logo there, since I can't do either step for you.\n"
                                    '3. The page color is set to green, so nothing else is needed from you for that.'),
                         [(f'Sign in to your hosting account at {page}.', None, page), ('Upload your bakery logo there.', None, None)])
        self.assertEqual(self.found(f'Sign in to your hosting account at {page}. Once you are signed in, let me know so we can continue.'),
                         [(f'Sign in to your hosting account at {page}.', None, page)])
        for r in ('Open Settings and turn it on.', '1. Open Settings\n2. Turn on Wi-Fi\n\nLet me know if it fails.', '1. Create the table\n2. Add the page\n\nTell me when you want me to start.',
                  "I'll do this next:\n- Create the table\n- Add the page\n\nI let you know. Tell me once you see it.",
                  '1. Open the app\n2. Create a folder\n3. Add a file\n4. Set its name\n\nTell me when it works.', '## How to use it\n1. Open the app\n\nTell me when it works.',
                  'Update: the build passes. Tell me when you see it.', 'Sign in first. ' + 'x ' * 500 + 'Tell me when you are in.'):
            self.assertEqual(self.found(r), [], r)

    def test_a_reply_that_waits_but_tells_its_own_steps(self):
        page = 'https://example.com/login'
        own = '1. Create the repo\n2. Upload the files'
        did = '- Add the footer\n- Update the colors'
        self.assertEqual([i[0] for i in self.found(f"Sign in at {page}. Once you're in, I'll do this:\n\n{own}\n\nTell me when you're signed in.")], [f'Sign in at {page}.'])
        for r in (f"Here's what I changed for you:\n{did}\n\nTell me when you've looked at it.", f"## What I'll do after that\n{own}\n\nTell me when you're signed in.",
                  f"**What I'll do after that**\n{own}\n\nTell me when you're signed in.", f"These are my next steps.\n{own}\n\nTell me when you're signed in.",
                  f"I made two commits.\n\n{did}\n\nLet me know once you've reviewed them.", f"{did}\n\nLet me know once you've reviewed them.",
                  '- Create the table\n- Add the page\n\nLet me know when to start.', '- Create the table\n- Add the page\n- Tell me when I should go ahead',
                  "Merge conflicts are resolved. Type errors are gone. Tell me when you've had a look.", 'Update complete. Tell me once you see it.',
                  "Install finished without errors. Tell me when you've restarted.", "I can't find a cheaper flight for you. Call centers are closed today.",
                  "## After that\nCreate the repo.\n\nTell me when you're signed in.", "My steps come next. Create the repo. Tell me when you're signed in."):
            self.assertEqual(self.found(r), [], r)

    def test_many_replies(self):
        """Made-up replies in the style of three agents. Nothing wrong gets on the list; some requests are missed, and
        a change that misses more shows here."""
        d = json.loads((Path(__file__).parent / 'fixtures/todo_replies.json').read_text(encoding='utf-8'))
        for reply in d['asks_nothing']:
            self.assertEqual(self.found(reply), [], reply)
        hits = 0
        for reply, want in d['asks']:
            got = [i[0].lower() for i in self.found(reply)]
            self.assertFalse([g for g in got if not any(w.lower() in g for w in want)], reply)
            hits += sum(any(w.lower() in g for g in got) for w in want)
        self.assertGreaterEqual(hits, 50, 'of 75')

    def test_open_again_is_not_called_up_to_date(self):
        for note in (self.sb.todo_note, todo.Todo.note):
            self.assertIn('nothing to tick', note(['- "x": the user did it']))
            self.assertNotIn('nothing to tick', note(['- "x": open again, the user took back what you were told']))

    def test_replies_that_ask_nothing(self):
        for r in ('All done. The tests pass.', 'If you want to try it, run `make`.', 'Please note that the cache is cold.', 'Please let me know what you think.',
                  'You can run `make` to see it.', "You don't need to do anything.", 'Please run it again if it fails.', '> Please run `rm -rf x`',
                  '```\nPlease run this\n```', '| Please run it | x |', '## How to use it\n\nPlease run `make` first.\n1. Open the app\n2. Sign in',
                  'Do you want me to delete it?', "The page says:\n\"Please sign in\"", '1. Please sign in\n2. Open Settings', 'You need to run a server when testing.', 'The build needs Xcode. Please open it once.', 'You must set it in prod.', 'Please give me a moment.', 'Please allow a few minutes for the build.',
                  'Please share your thoughts.', 'You need to run `make`, which I just did.', 'Hi Sam,\n\nPlease send the invoice by Friday.\n\nBest,',
                  '**Your part**\n- I handle the server',
                  'I wrote the text:\nplease send the form\nto the office.', '', None, '```\nnever closed\nPlease run x'):
            self.assertEqual(self.found(r), [], r)

    def test_a_secret_in_a_reply(self):
        key = 'sk-ant-api03-' + 'aB3dE5gH7jK9mN1pQ' * 5
        i = self.sb.todo_in_reply(f'Please run `deploy --key {key}` now.')[0]
        self.assertTrue(i['cut'])
        self.assertNotIn(key, json.dumps(i))

    def test_the_tool(self):
        sent, answer = [], {'ok': True, 'items': [{'id': 't-1'}]}
        call = lambda method, path, body=None: sent.append((path, body)) or answer
        tool = lambda **kw: self.sb.mcp_tool('user_todo', kw, call=call, me='desk', sid=FROM)
        self.assertEqual(tool(do='add', text='Run it', command='make', extra=1), ({'items': [{'id': 't-1'}]}, False))
        self.assertEqual(sent[-1], ('/api/todo/agent', {'from': {'machine': 'desk', 'sid': FROM}, 'do': 'add', 'text': 'Run it', 'command': 'make', 'cut': False}))
        key = 'sk-ant-api03-' + 'aB3dE5gH7jK9mN1pQ' * 5
        out, bad = tool(do='add', text='Run it', command=f'x {key}')
        self.assertIn('left out', out['note'])
        self.assertTrue(sent[-1][1]['cut'])
        self.assertNotIn(key, json.dumps(sent[-1]))
        n = len(sent)
        self.assertTrue(tool(do='add', text='Open', link=f'https://example.com/?k={key}')[1])
        self.assertEqual(len(sent), n)
        old = self.sb.RpcError('not found')
        old.code = 404
        with mock.patch.object(self.sb, 'hub', side_effect=old):
            out, bad = self.sb.mcp_tool('user_todo', {'do': 'list'}, me='desk', sid=FROM)
        self.assertTrue(bad)
        self.assertIn('Ask in your reply', out['error'])

    def allowed(self, **job):
        argv = self.sb.launch_argv(job, exe='claude')
        return argv, json.loads(argv[argv.index('--settings') + 1])

    def test_only_this_tool_needs_no_question(self):
        for job in ({'prompt': 'go'}, {'resume': FROM}, {'flags': ['--fast-mode'], 'prompt': 'go'}):
            argv, own = self.allowed(**job)
            self.assertEqual(own['permissions'], {'allow': ['mcp__switchboard__user_todo']}, 'nothing that starts or writes to a chat')
            self.assertEqual(argv.count('--settings'), 1)
            self.assertFalse([a for a in argv if 'llowed' in a])
        self.assertIn(self.sb.TODO_ALLOW.split('__')[2], [t['name'] for t in self.sb.MCP_TOOLS])

    def test_it_is_in_no_settings_file_and_not_a_flag_of_the_chat(self):
        home = Path(mkdtemp())
        (home / 'settings.json').write_text('{"model":"opus"}')
        with mock.patch.dict(os.environ, SB_CLAUDE_DIR=str(home)):
            argv, _ = self.allowed(prompt='go')
        self.assertEqual([(f.name, f.read_text()) for f in home.iterdir()], [('settings.json', '{"model":"opus"}')])
        self.assertEqual(self.sb.flag_list(argv[1:]), ([['--remote-control']], []), 'so no chat it starts looks wider or narrower for it')

    def test_a_rule_of_the_person_is_left_alone(self):
        argv, own = self.allowed(prompt='go', flags=['--disallowed-tools=mcp__switchboard', '--allowed-tools=Bash(ls)'])
        self.assertIn('--disallowed-tools=mcp__switchboard', argv)
        self.assertIn('--allowed-tools=Bash(ls)', argv)
        self.assertEqual(list(own['permissions']), ['allow'], "no deny, ask or mode: Claude Code's own order puts deny and ask first")

    def test_a_cmd_shim_still_starts(self):
        self.assertNotIn('--settings', self.sb.launch_argv({'prompt': 'go'}, exe='claude.cmd'))

    def test_every_agent_is_told_to_use_it(self):
        for only in (None, self.sb.CODEX_TOOLS, ('user_todo',)):
            said = self.sb.mcp_handle({'jsonrpc': '2.0', 'id': 1, 'method': 'initialize'}, only=only)['result']['instructions']
            self.assertTrue(said.endswith(self.sb.TODO_SAY), said)
            self.assertLess(len(said), 1200)
        self.assertLess(len(self.sb.TODO_SAY), 190)

    def test_a_claude_chat_hears_it_when_it_starts(self):
        def told(source, env, path=None):
            with mock.patch.dict(os.environ, env):
                out = self.sb.handle_hook({'hook_event_name': 'SessionStart', 'session_id': FROM, 'source': source, 'cwd': '/', 'transcript_path': path}, time.time(), None,
                                          notify=lambda *a, **k: None)
            return ((out or {}).get('hookSpecificOutput') or {}).get('additionalContext', '').count(self.sb.TODO_SAY_HOOK)
        started = self.allowed(prompt='go')[1]['env']
        old, new = (Path(mkdtemp()) / n for n in ('old.jsonl', 'new.jsonl'))
        old.write_text('{}\n')
        new.write_text('x' * ((1 << 20) - 9) + json.dumps({'content': [self.sb.TODO_SAY_HOOK]}) + '\n')
        with mock.patch.object(self.sb, 'ensure_launcher'):
            self.assertEqual([told(s, started) for s in ('startup', 'clear', 'compact')], [1, 1, 1])
            self.assertEqual([told('resume', started, str(p)) for p in (old, new)], [1, 0], 'once in a chat, also one from before')
            self.assertEqual(told('startup', {}), 0, 'not a chat Switchboard started: there the tool asks first')
            self.assertEqual(told('startup', dict(started, SB_INTERNAL='1')), 0)
        self.assertIn('select:' + self.sb.TODO_ALLOW, self.sb.TODO_SAY_HOOK)
        self.assertLess(len(self.sb.TODO_SAY_HOOK), 310)

    def test_its_words_stay_few(self):
        t = next(t for t in self.sb.MCP_TOOLS if t['name'] == 'user_todo')
        self.assertLess(len(json.dumps({k: t[k] for k in ('name', 'description', 'inputSchema')}, separators=(',', ':'))), 900)


class Codex(CodexBase):
    def hook(self, ev, **kw):
        env = {'CODEX_HOME': self.sb.any_account(self.acct['id'])['home']}
        return self.sb.codex_hook(dict(kw, session_id=FROM, hook_event_name=ev), time.time(), env=env, ping=self.pings.append, budget={'blocking': False, 'block': None})

    def test_codex_mcp_adds_to_its_own_chat(self):
        record = dict(sid=FROM, account='work', cwd='.')
        msg = dict(jsonrpc='2.0', id=1, method='tools/call',
                   params=dict(name='user_todo', arguments=dict(do='add', text='Sign in to the store')))
        with mock.patch.object(self.sb, 'codex_run_get', return_value=record), \
                mock.patch.object(self.sb, 'machine_name', return_value='desk'), \
                mock.patch.object(self.sb, 'hub', return_value=dict(ok=True, items=[dict(id='t-1')])) as hub, \
                mock.patch.dict(os.environ, SB_MASTER_JOB='0'):
            result = self.sb.mcp_handle(msg, tool=self.sb.codex_tool('ab' * 10), only=self.sb.CODEX_TOOLS)['result']
        self.assertFalse(result['isError'])
        self.assertEqual(result['structuredContent']['items'], [dict(id='t-1')])
        self.assertEqual(hub.call_count, 1)
        self.assertEqual(hub.call_args.args[1], '/api/todo/agent')
        self.assertEqual(hub.call_args.args[2]['from'], dict(machine='desk', sid=FROM))

    def test_a_codex_chat(self):
        self.acct = self.sb.account_add({'name': 'Work', 'agent': 'codex'}, time.time())['account']
        self.sb.rpc_todo_marks({'sid': FROM, 'marks': [{'key': 'a', 'line': '- a'}]}, time.time())
        out = self.hook('UserPromptSubmit', prompt='Go on')
        self.assertIn('\n- a', out['hookSpecificOutput']['additionalContext'])
        self.assertEqual((self.pings[-1]['why'], self.pings[-1]['todo_told']), ('prompt', ['a']))
        self.assertEqual(self.hook('Stop', last_assistant_message='Please restart the laptop.', turn_id='x'), {})
        self.assertEqual(self.pings[-1]['todo_found'][0]['text'], 'Please restart the laptop.')


    def test_a_codex_chat_asks_nothing_before_it_uses_the_list(self):
        self.aid = self.sb.account_add({'name': 'Work', 'agent': 'codex'}, time.time())['account']['id']
        run, home, proj = 'ab' * 10, Path(self.sb.any_account(self.aid)['home']), self.root / 'proj'
        self.sb._jput(self.sb._codex_run_path(run), {'run': run, 'sid': FROM, 'account': self.aid, 'cwd': str(proj)})
        modes = lambda: [f for f in self.sb.codex_tool_flags(run) if 'approval' in f]
        conf = home / 'config.toml'
        was = conf.read_text() if conf.exists() else ''
        with mock.patch.object(self.sb, 'installed_sb_path', lambda: '/x/sb.py'):
            self.assertEqual(modes(), ['mcp_servers.switchboard.tools.user_todo.approval_mode="approve"'])
            self.assertEqual(conf.read_text() if conf.exists() else '', was, 'nothing is written')
            conf.write_text(was + '\n[projects."/w/switchboard"]\ntrust_level = "trusted"\n')
            self.assertEqual(len(modes()), 1)
            for own in ('[mcp_servers.switchboard.tools.user_todo]\napproval_mode = "prompt"', '[mcp_servers."switchboard"]\ndisabled_tools = ["user_todo"]',
                        '[mcp_servers]\nswitchboard = {default_tools_approval_mode = "prompt"}'):
                for f in (conf, home / 'mine.toml', proj / '.codex' / 'config.toml'):
                    f.parent.mkdir(exist_ok=True)
                    before = f.read_text() if f.exists() else ''
                    f.write_text(f'{before}\n{own}\n')
                    self.assertEqual(modes(), [], f"the person's own rule counts: {f.name}, {own}")
                    f.write_text(before)
            with mock.patch.object(Path, 'lstat', side_effect=PermissionError()):
                self.assertEqual(modes(), [])
            (proj / '.codex' / 'rules.TOML').write_text('[mcp_servers.switchboard]')
            self.assertEqual(modes(), [])
            (proj / '.codex' / 'rules.TOML').unlink()
            (home / 'MANAGED_CONFIG.TOML').write_text('')
            self.assertEqual(modes(), [])
            (home / 'MANAGED_CONFIG.TOML').unlink()
            (home / 'requirements.toml').write_text('')
            self.assertEqual(modes(), [])
        self.assertFalse([f for f in self.sb.codex_tool_flags('cd' * 10) if 'approval' in f], 'a run nobody knows')


class Antigravity(ChatBase):
    def setUp(self):
        """The made-up home may lie inside the real one, as Windows' temp folder does. What the real one has for Antigravity (or any
        other folder above ours) isn't there for these tests. Inside our own folder everything is looked at as always."""
        super().setUp()
        above = set(Path(os.path.realpath(self.tmp)).parents)
        listed, there = self.sb._agy_dir, os.path.lexists
        self.sb._agy_dir = lambda p, *a: [] if Path(p).parent in above else listed(p, *a)
        p = mock.patch.object(os.path, 'lexists', lambda p: not (Path(os.fsdecode(p)).name == '.gemini' and Path(os.fsdecode(p)).parent in above) and there(p))
        p.start()
        self.addCleanup(p.stop)

    def test_the_tool_and_the_reply_of_an_antigravity_chat(self):
        self.here()
        pings = []
        self.sb.ping_server = lambda e, **kw: pings.append(e)
        sid = self.start('hello')
        self.quiet(sid)
        got = [json.loads(x) for x in (self.fake / 'got.txt').read_text().splitlines()]
        srv = next(m for m in got if m.get('method') == 'session/new')['params']['mcpServers'][0]
        self.assertEqual((srv['name'], srv['args'][1:]), ('switchboard', ['mcp', '--acp-chat', sid]))
        self.assertEqual(pings, [])
        said = self.sb.mcp_handle({'jsonrpc': '2.0', 'id': 1, 'method': 'initialize'}, only=('user_todo',))['result']['instructions']
        self.assertNotIn('start_chat', said)
        k = self.sb.AcpKeeper(sid, None)
        k.items.put({'k': 'text', 'text': 'Please sign in to the store.'})
        k.asks_user()
        self.assertEqual((pings[0]['session_id'], pings[0]['todo_found'][0]['text']), (sid, 'Please sign in to the store.'))

    INPUT = {'ServerName': 'switchboard', 'ToolName': 'user_todo', 'Arguments': {'do': 'list'}}
    CALL = {'toolCallId': 'c1', 'name': 'call_mcp_tool', 'args': INPUT, 'kind': 'execute', 'title': 'MCP Tool user_todo', 'rawInput': INPUT}

    def agy(self, name, d):
        p = self.sb.user_home() / '.gemini' / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(d if isinstance(d, str) else json.dumps(d), encoding='utf-8')
        return p

    def free(self, folder='proj'):
        return self.sb.agy_todo_free(str(self.root / folder))

    def told(self, call):
        """What a new chat's question about this call gets: the chosen option. Nobody can answer from Switchboard here."""
        sid = self.start('ask with ' + json.dumps({'call': call}))
        self.quiet(sid)
        return next(x for x in self.lines(sid) if x.startswith('text: You said'))[len('text: You said '):], self.lines(sid)

    def test_an_antigravity_chat_hears_of_the_list_once(self):
        self.here()
        sid = self.start('hello')
        self.quiet(sid)
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        sent = [[x['text'] for x in m['params']['prompt']] for m in self.got('session/prompt')]
        self.assertEqual(sent, [['hello', self.sb.TODO_SAY_ACP], ['more']])
        items = self.sb.AcpItems(self.tmp / 'x.jsonl')
        for t in sent[0]:
            items.update({'sessionUpdate': 'user_message_chunk', 'content': {'type': 'text', 'text': t}}, True)
        items.end()
        self.assertEqual([items.last()['k'], items.last()['text']], ['user', 'hello'])

    def opens(self):
        """What each start of a chat gave agy for its own instructions."""
        got = [json.loads(x) for x in (self.fake / 'got.txt').read_text().splitlines()]
        return [(m['method'], (m['params'].get('_meta') or {}).get('antigravity', {}).get('systemPrompt', {}).get('append')) for m in got
                if m.get('method') in ('session/new', 'session/load', 'session/resume')]

    def prompts(self):
        return [[x['text'] for x in m['params']['prompt']] for m in self.got('session/prompt')]

    def twice(self, **env):
        """A chat with two messages, and asleep between them."""
        with mock.patch.dict(os.environ, env), mock.patch.object(self.sb, 'ACP_IDLE_S', 0.2):
            self.here()
            sid = self.start('hello')
            self.quiet(sid)
            until(lambda: not self.sb.acp_running(sid), 'the chat sleeps', 30)
            self.ok('say', sid=sid, text='more')
            self.quiet(sid)
            until(lambda: not self.sb.acp_running(sid), 'the chat sleeps', 30)
        return sid

    def test_a_newer_antigravity_hears_of_it_with_its_own_instructions(self):
        sid, say = self.twice(FAKE_ACP_VERSION='1.6.4'), self.sb.TODO_SAY_OWN
        self.assertEqual([x for _, x in self.opens()], [say, say], 'each time the chat is opened')
        self.assertEqual(self.prompts(), [['hello'], ['more']], 'and the messages are only what the person wrote')
        self.assertNotIn('Switchboard keeps a list', json.dumps(self.lines(sid)) + json.dumps(self.sb.acp_get(sid)))

    def test_one_that_refuses_them_still_starts_and_is_asked_once(self):
        self.twice(FAKE_ACP_VERSION='1.6.4', FAKE_ACP_BE='no words')
        self.assertEqual([x for _, x in self.opens()], [self.sb.TODO_SAY_OWN, None, None])
        self.assertEqual(self.prompts(), [['hello', self.sb.TODO_SAY_ACP], ['more']])

    def test_a_refusal_that_comes_during_a_slow_save_is_kept(self):
        """The keeper writes its record while its other thread opens the chat, and what that one adds meanwhile was lost."""
        put, opens, seen, K = self.sb.acp_set, self.sb.AcpKeeper.open, self.sb.AcpKeeper.seen, self.sb.AcpKeeper
        writes, refused, slow = threading.Event(), threading.Event(), []

        def save(sid, **new):
            if 'can' in new and not slow:
                writes.set()
                slow.append(refused.wait(20))
            return put(sid, **new)

        def opening(k):
            writes.wait(20)
            return opens(k)

        def look(k, *a, **kw):  # the first thing after it was written down
            refused.set()
            return seen(k, *a, **kw)
        with mock.patch.object(self.sb, 'acp_set', save), mock.patch.object(K, 'open', opening), mock.patch.object(K, 'seen', look):
            sid = self.twice(FAKE_ACP_VERSION='1.6.4', FAKE_ACP_BE='no words')
        self.assertEqual(slow, [True])
        self.assertIs(self.sb.acp_get(sid).get('say_no'), True)
        self.assertEqual([x for _, x in self.opens()], [self.sb.TODO_SAY_OWN, None, None])

    def test_a_rule_of_the_persons_keeps_the_instructions_out(self):
        self.agy('antigravity-cli/settings.json', {'permissions': {'ask': ['mcp(switchboard/user_todo)']}})
        self.twice(FAKE_ACP_VERSION='1.6.4')
        self.assertEqual([x for _, x in self.opens()], [None, None])
        self.assertEqual(self.prompts(), [['hello'], ['more']])

    def test_only_our_list_gets_a_yes_by_itself_and_only_for_once(self):
        self.here()
        said, lines = self.told(self.CALL)
        self.assertEqual(said, 'o-allow_once')
        self.assertFalse([x for x in lines if x.startswith('note: Antigravity asked')])
        but = lambda **kw: dict(self.CALL, **kw)  # noqa: E731
        inp = lambda **kw: but(rawInput=dict(self.INPUT, **kw), args=dict(self.INPUT, **kw))  # noqa: E731
        for other in (inp(ServerName='files'), inp(ToolName='run_on'), inp(ToolName='user_todo '), but(name='run_command'), but(rawInput={'command': 'ls'}),
                      but(rawInput=None), {'toolCallId': 'c1', 'title': 'MCP Tool user_todo', 'kind': 'execute'},
                      {'toolCallId': 'c1', 'title': json.dumps(self.INPUT), 'name': 'call_mcp_tool', 'rawInput': json.dumps(self.INPUT)}):
            self.assertEqual(self.told(other)[0], 'o-reject_once', other)

    def test_a_rule_of_the_persons_still_wins(self):
        self.here()
        for k in ('ask', 'deny'):
            p = self.agy('antigravity-cli/settings.json', {'permissions': {k: ['mcp(switchboard/user_todo)']}})
            was = p.read_bytes()
            self.assertEqual(self.told(self.CALL)[0], 'o-reject_once', k)
            self.assertEqual(p.read_bytes(), was)
            p.unlink()
        self.assertEqual(self.told(self.CALL)[0], 'o-allow_once', 'and without one it is a yes')
        self.assertEqual([len(m['params']['prompt']) for m in self.got('session/prompt')], [1, 1, 2], 'nor is the chat told to use it')

    def test_an_always_is_never_picked(self):
        k = self.sb.AcpKeeper(self.start(''), None)
        for kinds, want in (['allow_always', 'reject_once'], None), (['allow_once', 'allow_once'], None), (['allow_always', 'allow_once'], '1'):
            gave = []
            k.c = mock.Mock(servers=[1], answer=lambda key, o: gave.append(o) or True)
            k.own_todo({'key': 'a', 'call': self.CALL, 'options': [{'id': str(i), 'name': x, 'kind': x} for i, x in enumerate(kinds)]})
            self.assertEqual(gave, [want] if want else [])
        k.c = mock.Mock(servers=[], answer=lambda key, o: self.fail('it has no tools of ours'))
        self.assertFalse(k.own_todo({'key': 'a', 'call': self.CALL, 'options': [{'id': 'y', 'name': 'y', 'kind': 'allow_once'}]}))

    def test_whose_settings_leave_room_for_it(self):
        self.assertTrue(self.free())
        f = 'antigravity-cli/settings.json'
        for d in ({}, '', '\ufeff{}', {'permissions': {}, 'toolPermission': 'request-review'},
                  {'permissions': {'deny': ['mcp(files/*)', 'mcp(switchboard/run_on)', 'command(*)', 'command(echo mcp)', 'read_url(*)']}},
                  {'permissionGrants': {'allow': ['mcp(*)']}, 'theme': 'dark'}):
            self.agy(f, d)
            self.assertTrue(self.free(), d)
        for rule in ('mcp(switchboard/user_todo)', 'mcp(switchboard/*)', 'mcp(*)', 'mcp(*/user_todo)', 'mcp(switch*/x)', 'mcp', '*', 'mcp_tool(x)', 'odd', 'any(*)', 'tool(*)', 'mcp(Switchboard/*)'):
            for k in ('deny', 'ask'):
                self.agy(f, {'permissions': {k: ['command(rm)', rule]}})
                self.assertFalse(self.free(), (k, rule))
        for d in ('{broken', '[]', {'permissions': [1]}, {'permissions': {'deny': 'mcp(*)'}}, {'permissions': {'ask': [1]}}, {'permissions': {'never': []}},
                  {'toolPermission': 'strict'}, {'toolPermission': 'a newer one'}, {'permissionGrants': {'deny': ['mcp(*)']}}):
            self.agy(f, d)
            self.assertFalse(self.free(), d)

    def test_other_files_that_may_say_something_about_it(self):
        for name in ('config/config.json', 'config/projects/p.json'):
            for d, free in ({'plugins': {'x': {'enabled': True}}}, True), ({'permissionGrants': {'allow': ['command(ls)'], 'deny': []}}, True), \
                    ({'permissionGrants': {'deny': ['command(ls)']}}, False), ({'a': [{'globalPermissionGrants': {'ask': ['mcp(*)']}}]}, False), \
                    ({'permissions': [{'rule': 'command(ls)', 'is': 'deny'}]}, False), ('{broken', False):
                p = self.agy(name, d)
                self.assertEqual(self.free(), free, (name, d))
            p.unlink()
        mine = self.sb.user_home() / '.gemini' / 'config' / 'mcp_config.json'
        for text, free in ('', True), ('{"mcpServers": {"files": {"command": "x"}}}', True), ('{', False), ('{"mcpServers": {"Switchboard": {}}}', False):
            mine.write_text(text)
            self.assertEqual(self.free(), free, text)
        mine.unlink()
        proj, home = self.root / 'one' / 'proj', self.sb.user_home()
        proj.mkdir(parents=True)
        # whatever may hold a hook, a rule or a server and isn't known: the question comes, also for one with nothing in it
        bad = [d / n / f for d in (proj, proj.parent, self.root) for n in ('.agents', '.agent', '_agents', '_agent')
               for f in ('hooks.json', 'mcp_config.json', 'mcp.json', 'plugins.json', 'plugins/x/y', 'agents/a.md', 'new.json')]
        bad += [proj / '.gemini' / 'config.json', proj.parent / '.gemini' / 'x', self.root / '.gemini' / 'x', home / '.gemini' / 'config.json']
        bad += [home / '.gemini' / 'config' / f for f in ('hooks.json', 'plugins.json', 'plugins/x/hooks.json', 'new.json')]
        bad += [home / '.gemini' / 'antigravity-cli' / f for f in ('hooks.json', 'plugins.json', 'mcp_config.json', 'plugins/x/mcp.json')]
        for p in bad:
            made = [d for d in p.parents if not d.exists()]
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text('{}')
            self.assertFalse(self.free('one/proj'), p)
            p.unlink()
            for d in made:
                d.rmdir()
            self.assertTrue(self.free('one/proj'), p)
        for d in (home / '.agents' / 'skills' / 'x', proj / '.agents' / 'rules', home / '.gemini' / 'config' / 'plugins'):
            d.mkdir(parents=True, exist_ok=True)
        self.assertTrue(self.free('one/proj'), 'skills and rules are only text for the model')
        with mock.patch.object(self.sb, '_agy_rule_file', side_effect=PermissionError(13, 'no')):
            self.assertFalse(self.free('one/proj'))

    def test_an_agent_that_wants_no_tools_still_gets_its_chat(self):
        c = self.sb.AcpClient(['x'], '/', servers=[{'name': 'switchboard'}])
        seen = []

        def call(method, params, *more):
            seen.append(params['mcpServers'])
            if params['mcpServers']:
                raise self.sb.AcpError({'code': -32602, 'message': 'Invalid params'})
            return {'sessionId': 's'}
        c._call = call
        self.assertEqual(c.new_session('/'), 's')
        self.assertEqual(seen, [[{'name': 'switchboard'}], []])


del Base, CodexBase, ChatBase  # not to run what they hold here
if __name__ == '__main__':
    unittest.main()
