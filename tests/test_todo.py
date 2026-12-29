"""Private reminders, reply extraction and permission boundaries."""
import json, os, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock

_PRIVATE = ('agent/sb.py', 'server/server.py', 'server/fleet.py', 'server/todo.py')
if not all((Path(__file__).resolve().parents[1] / path).is_file() for path in _PRIVATE):
    raise unittest.SkipTest('Private files are missing from this export.')

from tests.helpers import fresh_sb, until
from tests.test_acp_chats import ChatBase
from tests.test_sub_chats import APP, CHILD, FEATURES, FROM, OTHER, Base, Three, chat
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
        self.app.fleet.poll()

    def row(self, sid=FROM):
        return self.f.chat(sid)

    def agent(self, do, sid=FROM, **kw):
        return self.app.post('/api/todo/agent', dict(kw, do=do, **{'from': {'machine': 'desk', 'sid': sid}}))

    def add(self, text='Sign in to the store', **kw):
        self.agent('add', text=text, **kw)
        return next(i['id'] for i in self.items() if i['text'] == text)

    def me(self, do, tid, sid=FROM, **kw):
        return self.app.post('/api/todo/private', dict(kw, machine='desk', sid=sid, id=tid, do=do))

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

    def test_private_protocol_and_child_counts(self):
        features = self.app.get('/api/sessions', {})['features']
        self.assertIn('private_todo', features)
        self.assertIn('todo', features)  # phones and apps from before still list them
        self.row().update(status='busy')
        self.app.fleet.poll()
        _, sid = self.child()
        self.agent('add_private', sid=sid, text='Check the photo')
        self.agent('add_private', sid=sid, text='Check the photo')
        item, = self.items(sid)
        self.assertEqual(self.listed()['subs']['todo'], 1)
        self.assertEqual(self.app.get(f'/api/todo/desk/{FROM}', {})['subs'][0]['items'], [item])
        self.assertEqual(self.app.get('/api/todo', {})['chats'][0]['sid'], sid)
        self.me('dismiss', item['id'], sid=sid)
        self.assertNotIn('todo', self.listed()['subs'])
        self.assertEqual(self.app.get('/api/todo', {})['chats'], [])

    def test_reminders_follow_model_change_and_leave_with_the_chat(self):
        self.ping('stop', private_todo_found=[{'text': 'Check this photo.'}])
        item, = self.items()
        self.row().update(model='sonnet')
        self.app.fleet.poll()
        self.assertEqual(self.items(), [item])
        row = self.f.rows['desk'].pop()
        self.app.fleet.poll()
        self.assertEqual(self.app.get('/api/todo', {})['chats'], [])
        self.assertEqual(self.items(), [])
        self.f.rows['desk'].append(row)
        self.app.fleet.poll()
        self.assertEqual(self.items(), [item])

    def test_open_changes_no_chat_state(self):
        def state():
            row = self.listed()
            return [row.get(k) for k in ('activity', 'status', 'needs', 'ask', 'held')]
        before = state()
        self.add()
        self.assertEqual(before, state())
        self.app.feat.todo.heard('desk', dict(session_id=FROM, why='prompt', todo_done=True, todo_told=['legacy']))
        self.assertEqual(self.items()[0]['state'], 'open')
        self.assertEqual(self.listed()['todo']['blocking'], 0)
        self.assertEqual(before, state())

    def test_old_pending_answers_are_not_restored(self):
        td = self.app.feat.todo
        item = dict(id='old', text='Check', state='answered', said='private words',
                    blocks=True, answer='text', job='old-job', key='mark', at=self.now)
        td._take({f'desk/{FROM}': dict(items=[item], seen=self.now)}, None)
        self.assertNotIn('todo', self.listed())
        self.assertNotIn('private words', json.dumps(self.items()))
        self.assertNotIn('old-job', json.dumps(td.lists))
        self.assertEqual(self.agent('list')['items'], [])

    def test_a_real_question_is_unchanged(self):
        self.row().update(needs='Which one?', ask={'kind': 'open', 'summary': 'Which one?', 'source': 'reply'})
        self.app.fleet.poll()
        before = self.listed().get('ask')
        self.assertEqual((before or {}).get("summary"), "Which one?")
        tid = self.add()
        self.assertEqual(before, self.listed().get('ask'))
        self.me('done', tid)
        self.assertEqual(before, self.listed().get('ask'))

    def test_private_changes_never_reach_an_agent(self):
        self.me('done', self.add())
        self.me('dismiss', self.add('Plug in the phone'))
        self.assertNotIn('todo', self.listed())
        self.assertEqual(self.app.post('/api/todo/send', {'machine': 'desk', 'sid': FROM})['state'], 'none')
        self.assertEqual(self.sent(), [])
        self.app.post('/api/message', {'machine': 'desk', 'sid': FROM, 'text': 'Go on.', 'when': 'idle'}, APP)
        until(lambda: self.sent(), 'the message goes')
        self.assertEqual([r.get('prompt') or r.get('text') for r in self.sent()], ['Go on.'])
        self.assertEqual(self.f.marks, {})

    def test_old_calls_reveal_and_change_nothing(self):
        tid = self.add()
        before = self.items()
        for action, extra in [('list', {}), ('change', {}), ('close', {}), ('add', {'blocks': True}), ('add', {'answer': 'text'})]:
            out = self.agent(action, id=tid, text='Another thing', **extra)
            self.assertEqual(out, {'ok': True, 'items': [], 'note': 'Nothing to do.'})
        self.assertEqual(before, self.items())
        self.assertNotIn('todo', self.listed().get('ask') or {})

    def test_what_an_item_may_hold(self):
        for bad in ({'text': ''}, {'text': 'x' * 201}, {'text': 'a\nb'}, {'text': None}, {'text': 'x', 'command': 'rm \u202e x'}, {'text': 'x', 'command': 'a\x1b[2Jb'},
                    {'text': 'x', 'command': 'a\u200bb'}, {'text': 'x', 'command': 'a\rb'}, {'text': 'x', 'command': 'y' * 2001},
                    {'text': 'x', 'link': 'file:///etc/passwd'}, {'text': 'x', 'link': 'javascript:alert(1)'}, {'text': 'x', 'link': 'https://good.example@bad.example/'},
                    {'text': 'x', 'link': 'https://a b'}, {'text': 'x', 'link': 'https://ex\u0430mple.com'}, {'text': 'x', 'link': 'https://example.com\uff0fa'},
                    {'text': 'x', 'command': 'a\u00a0b'}, {'text': 'x', 'command': 'a' + ' ' * 300 + 'b'}, {'text': 'x', 'command': 'a\n\n\n\n\nb'}, {'text': 'x', 'link': 'https://'}):
            self.no(400, self.agent, 'add', **bad)
        self.assertEqual(self.items(), [])
        self.add('Fine', command='make \n', link='http://[::1]:80/\u00e9')
        self.assertEqual(self.items()[0]['command'], 'make', 'pasting it runs nothing')

    def test_full_list_and_duplicate_do_not_disclose_state(self):
        replies = [self.agent('add', text=str(i)) for i in range(todo.OPEN_MAX + 1)]
        self.assertEqual(len(self.items()), todo.OPEN_MAX)
        self.assertTrue(all(r == self.agent('add', text='0') and not r['items'] for r in replies))

    def test_only_the_exact_tool_request_gets_a_reply(self):
        self.ping('prompt')
        tid = self.add('Please sign in.')
        self.ping('stop', todo_found=[{'text': 'Please sign in.'}, {'text': 'Something else.'}],
                  todo_reply='3.0', todo_offset=3, todo_digest='b' * 64)
        self.assertEqual([(i['id'], i['reply']) for i in self.items()], [(tid, '3.0')])

    def test_reply_keeps_its_original_chat(self):
        self.ping('stop', todo_found=[{'text': 'Please sign in.'}], todo_reply='42.0', todo_offset=42, todo_digest='a' * 64)
        self.f.rows['desk'].append(chat(NEW, status='idle', started=self.now))
        self.app.fleet.poll()
        self.app.feat.threads.record(f'desk/{NEW}', f'desk/{FROM}', 'fresh')
        self.app.feat.after_poll()
        for _ in range(2):
            self.app.feat.todo.mem.loaded = False
            self.app.feat.todo.lists = {}
            item, = self.items(NEW)
            self.assertEqual(item['source'], dict(machine='desk', sid=FROM, at=42, digest='a' * 64))
            self.assertEqual(self.listed(NEW)['todo']['open'], 1)
            self.assertEqual(self.sent(), [])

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
        self.assertEqual(self.listed(NEW)['todo']['open'], 1)
        self.assertEqual(self.sent(), [], 'starting it sends none of it')

    def sent(self):
        return [r for _, r in list(self.f.calls) if r['verb'] in ('resume', 'say', 'relaunch', 'start') and (r.get('prompt') or r.get('text'))]

    def test_reopen_lists_before_reporting_empty(self):
        self.add()
        td = self.app.feat.todo
        for read in (self.items, lambda: td.all()['chats']):
            td.mem.loaded = False
            td.lists = {}
            self.assertTrue(read())

    def test_what_a_reply_asked(self):
        self.ping('stop', todo_found=[{'text': 'Please run this.', 'command': 'make x', 'cut': True}, {'text': 'x' * 300}, 'x'], todo_reply='u.0')
        i = self.items()[0]
        self.assertEqual((i['text'], i['by'], i['reply'], i['command_cut']), ('Please run this.', 'reply', 'u.0', True))
        self.ping('stop', todo_found=[{'text': 'Run it now, please', 'command': 'make x'}])
        self.assertEqual(len([x for x in self.items() if x['state'] == 'open']), 1)
        self.me('dismiss', i['id'])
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

class Helper(unittest.TestCase):
    def setUp(self):
        self.sb = fresh_sb(Path(mkdtemp()))

    def hook(self, ev, **kw):
        inp, pings = dict(kw, hook_event_name=ev, session_id=FROM), []
        out = self.sb.handle_hook(inp, time.time(), None, spawn=lambda *a: None, notify=lambda *a: None, budget={'blocking': False, 'block': None})
        self.sb.hook_ping(inp, out, time.time(), ping=pings.append)
        return (((out or {}).get('hookSpecificOutput') or {}).get('additionalContext') or ''), pings[0]

    def test_legacy_marks_are_ignored_even_on_an_existing_chat(self):
        result = self.sb.rpc({'verb': 'todo_marks', 'sid': FROM, 'marks': [{'key': 'x', 'line': 'private tick'}]}, time.time(), agents=[])
        self.assertEqual(result['told'], [])
        for prompt in ('Done!', 'Go on'):
            context, ping = self.hook('UserPromptSubmit', prompt=prompt)
            self.assertNotIn('private tick', context)
            self.assertNotIn('todo_done', ping)
            self.assertNotIn('todo_told', ping)

    def test_a_long_reply_takes_no_time(self):
        for reply in ('\n' * 30_000, 'a\n' * 15_000, 'Please run `x`.\n\n' * 1700):
            at = time.monotonic()
            self.sb.todo_in_reply(reply)
            self.assertLess(time.monotonic() - at, 1)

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
        self.assertEqual(ping['private_todo_found'], [{'text': 'Please run make install in the repo.', 'command': 'make install', 'cut': False}])
        self.assertNotIn('todo_found', ping)
        self.assertNotIn('private_todo_found', self.hook('Stop', last_assistant_message='All tests pass.')[1])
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
        self.assertEqual(tool(do='add', text='Run it', command='make', extra=1), ({'note': 'Saved. No reply will come.'}, False))
        self.assertEqual(sent[-1], ('/api/todo/agent', {'from': {'machine': 'desk', 'sid': FROM}, 'do': 'add_private', 'text': 'Run it', 'command': 'make', 'cut': False}))
        key = 'sk-ant-api03-' + 'aB3dE5gH7jK9mN1pQ' * 5
        out, bad = tool(do='add', text='Run it', command=f'x {key}')
        self.assertEqual(out, {'note': 'Saved. No reply will come.'})
        self.assertTrue(sent[-1][1]['cut'])
        self.assertNotIn(key, json.dumps(sent[-1]))
        n = len(sent)
        self.assertTrue(tool(do='add', text='Open', link=f'https://example.com/?k={key}')[1])
        self.assertEqual(len(sent), n)
        for old in (dict(do='list'), dict(do='change'), dict(do='close'), dict(answer='text'), dict(blocks=True)):
            self.assertEqual(tool(**old), ({'note': 'Nothing to do.'}, False))
        self.assertEqual(len(sent), n)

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

    def test_only_the_tool_describes_the_list(self):
        tool = next(t for t in self.sb.MCP_TOOLS if t['name'] == 'user_todo')
        self.assertEqual(set(tool['inputSchema']['properties']), {'text', 'command', 'link'})
        self.assertTrue(tool['description'].startswith('Optional.'))
        self.assertIn('only for something the user needs to do', tool['description'])
        self.assertIn('Never add your own tasks', tool['description'])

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
        self.assertEqual(result['structuredContent'], {'note': 'Saved. No reply will come.'})
        self.assertEqual(hub.call_count, 1)
        self.assertEqual(hub.call_args.args[1], '/api/todo/agent')
        self.assertEqual(hub.call_args.args[2]['from'], dict(machine='desk', sid=FROM))

    def test_a_codex_chat(self):
        self.acct = self.sb.account_add({'name': 'Work', 'agent': 'codex'}, time.time())['account']
        self.assertNotIn('checklist', str(self.hook('UserPromptSubmit', prompt='Go on')))
        self.assertNotIn('todo_told', self.pings[-1])
        self.assertEqual(self.hook('Stop', last_assistant_message='Please restart the laptop.', turn_id='x'), {})
        self.assertEqual(self.pings[-1]['private_todo_found'][0]['text'], 'Please restart the laptop.')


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
        self.assertEqual((pings[0]['session_id'], pings[0]['private_todo_found'][0]['text']), (sid, 'Please sign in to the store.'))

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
        self.assertEqual([len(m['params']['prompt']) for m in self.got('session/prompt')], [1, 1, 1], 'no prompt includes a reminder instruction')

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
