"""A chat as its messages (agent: rpc_transcript): what the phones' chat page draws, a slice of the transcript at a
time, read by position."""
import json, os, time, unittest
from pathlib import Path
from unittest import mock
from tests.helpers import entry, user, assistant
from tests.test_rpc import RpcBase, NOW

SID = '0a0a0a0a-1111-2222-3333-444444444444'


def tool(ts, name, inp, tid, **kw):
    return entry('assistant', ts, uuid='a-' + tid, message={'role': 'assistant', 'content': [{'type': 'tool_use', 'id': tid, 'name': name, 'input': inp}]}, **kw)


def result(ts, tid, content, extra=None, error=False):
    b = {'type': 'tool_result', 'tool_use_id': tid, 'content': content}
    if error:
        b['is_error'] = True
    d = entry('user', ts, uuid='r-' + tid, message={'role': 'user', 'content': [b]})
    if extra is not None:
        d['toolUseResult'] = extra
    return d


class TranscriptTest(RpcBase):
    def test_api_error_ends_turn_without_stop_reason(self):
        prompt = user('2026-10-01T00:00:00Z', 'hello')
        for error in ('api_error', 'rate_limit'):
            terminal = entry('assistant', '2026-10-01T00:00:02Z', isApiErrorMessage=True, error=error,
                             message={'role': 'assistant', 'model': '<synthetic>',
                                      'content': [{'type': 'text', 'text': 'API Error'}]})
            lines = [json.dumps(prompt), json.dumps(terminal)]
            self.assertFalse(self.sb._turn_open(lines))
            self.assertFalse(self.sb._turn_open(lines, None, board=True))
            self.assertTrue(self.sb._turn_open(lines + [json.dumps(prompt)]))
            self.assertTrue(self.sb._turn_open([json.dumps(dict(terminal, isApiErrorMessage=False))]))
            goes_on = dict(terminal, message=dict(terminal['message'], stop_reason='tool_use'))
            self.assertTrue(self.sb._turn_open([json.dumps(prompt), json.dumps(goes_on)]))

    def write(self, rows, sid=SID):
        p = self.cdir / 'projects' / 'p1' / f'{sid}.jsonl'
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(b''.join(json.dumps(r).encode() + b'\n' for r in rows))
        return p

    def read(self, **kw):
        r = self.sb.rpc(dict({'verb': 'transcript', 'sid': SID}, **kw), NOW, agents=[])
        self.assertTrue(r['ok'], r)
        return r

    def kinds(self, r):
        return [i['k'] for i in r['items']]

    def test_a_message_that_waits_its_turn_is_said_apart(self):
        first = [user('2026-10-01T00:00:01Z', 'Look', uuid='u1')]
        end = self.write(first).stat().st_size
        waits = lambda text: {'type': 'queue-operation', 'operation': 'enqueue', 'timestamp': '2026-10-01T00:00:02Z', 'sessionId': SID, 'content': text}
        rows = first + [waits('go on'), waits('<pasted_content id="1a2b">\none\ntwo\n</pasted_content id="1a2b">'),
                        waits('<task-notification>done</task-notification>'), {'type': 'queue-operation', 'operation': 'dequeue', 'sessionId': SID}]
        self.write(rows)
        for kw in ({}, {'follow': True}):
            r = self.read(after=end, **kw)
            self.assertEqual(r['items'], [])
            self.assertEqual([(i['text'], i.get('paste')) for i in r['queued']], [('go on', None), ('', 'one\ntwo')])
            self.assertEqual(r['queued'][0]['o'], end)
        self.assertNotIn('queued', self.read())
        self.write(rows + [user('2026-10-01T00:00:03Z', 'go on', uuid='u2')])
        self.assertEqual([i['text'] for i in self.read(after=r['end'])['items']], ['go on'])

    def test_messages_tools_and_results_come_out_as_items(self):
        patch = [{'oldStart': 10, 'oldLines': 2, 'newStart': 10, 'newLines': 3, 'lines': [' keep', '-old', '+new', '+more']}]
        self.write([
            user('2026-10-01T00:00:01Z', 'Move the promo field', uuid='u1'),
            entry('assistant', '2026-10-01T00:00:02Z', uuid='t1', thinkingDurationMs=8100,
                  message={'content': [{'type': 'thinking', 'thinking': 'Find it first.'}, {'type': 'text', 'text': 'I will look.'}]}),
            tool('2026-10-01T00:00:03Z', 'Read', {'file_path': '/w/src/a.tsx'}, 'tu1'),
            result('2026-10-01T00:00:04Z', 'tu1', 'line\n' * 40, {'type': 'text', 'file': {'filePath': '/w/src/a.tsx', 'numLines': 212}}),
            tool('2026-10-01T00:00:05Z', 'Edit', {'file_path': '/w/src/a.tsx', 'old_string': 'old', 'new_string': 'new'}, 'tu2'),
            result('2026-10-01T00:00:06Z', 'tu2', 'The file was updated', {'filePath': '/w/src/a.tsx', 'structuredPatch': patch}),
            tool('2026-10-01T00:00:07Z', 'Bash', {'command': 'npm   test\n--run', 'description': 'Run the tests'}, 'tu3'),
            result('2026-10-01T00:00:08Z', 'tu3', 'Exit code 1', {'stdout': '2 failed', 'stderr': 'relation missing', 'interrupted': False}, error=True),
            entry('assistant', '2026-10-01T00:00:09Z', uuid='end', message={'stop_reason': 'end_turn', 'content': [{'type': 'text', 'text': 'Done in `a.tsx`.'}]}),
        ])
        r = self.read()
        self.assertEqual(self.kinds(r), ['user', 'think', 'text', 'tool', 'result', 'tool', 'result', 'tool', 'result', 'text'])
        it = r['items']
        self.assertEqual(it[0]['text'], 'Move the promo field')
        self.assertEqual((it[1]['ms'], it[1]['text']), (8100, 'Find it first.'))
        self.assertEqual((it[3]['verb'], it[3]['path'], it[3]['id']), ('Read', '/w/src/a.tsx', 'tu1'))
        self.assertEqual((it[4]['id'], it[4]['lines']), ('tu1', 212))
        self.assertNotIn('out', it[4])  # a read file is opened from its path, not sent again
        self.assertEqual(it[5]['verb'], 'Edited')
        self.assertEqual(it[6]['patch'], [['c', 10, 10, 'keep'], ['d', 11, 0, 'old'], ['a', 0, 11, 'new'], ['a', 0, 12, 'more']])
        self.assertEqual((it[6]['add'], it[6]['cut']), (2, 1))
        self.assertEqual((it[7]['verb'], it[7]['arg'], it[7]['note']), ('Ran', 'npm test --run', 'Run the tests'))
        self.assertEqual(it[7]['cmd'], 'npm   test\n--run')
        self.assertTrue(it[8]['err'])
        self.assertEqual(it[8]['out'], '2 failed\nrelation missing')
        self.assertEqual(len({i['id'] for i in it if i['k'] != 'result'}), 7)  # every item can be told apart
        self.assertFalse(r['working'])
        self.assertFalse(r['more'])
        self.assertEqual((r['start'], r['end']), (0, r['size']))

    def test_what_claude_code_writes_under_the_users_name_is_not_a_message(self):
        self.write([
            user('2026-10-01T00:00:01Z', '<task-notification>done</task-notification>'),
            user('2026-10-01T00:00:02Z', '<command-name>/model</command-name><command-args>opus</command-args>'),
            user('2026-10-01T00:00:03Z', '[Request interrupted by user]'),
            user('2026-10-01T00:00:04Z', 'hidden', isMeta=True),
            user('2026-10-01T00:00:05Z', 'Here it is.\n<pasted_content id="1a">\none\ntwo\nthree\n</pasted_content id="1a">'),
            user('2026-10-01T00:00:06Z', 'typed<system-reminder>not for people</system-reminder>'),
            entry('user', '2026-10-01T00:00:07Z', isCompactSummary=True, message={'content': 'This session is being continued from...'}),
            entry('system', '2026-10-01T00:00:08Z', subtype='compact_boundary', content='Conversation compacted'),
            assistant('2026-10-01T00:00:09Z', 'from a helper', side=True),
            entry('assistant', '2026-10-01T00:00:10Z', isApiErrorMessage=True, message={'content': [{'type': 'text', 'text': 'API Error: overloaded'}]}),
        ])
        it = self.read()['items']
        self.assertEqual([(i['k'], i.get('what')) for i in it],
                         [('note', 'command'), ('note', 'stopped'), ('user', None), ('user', None), ('note', 'compacted'), ('note', 'compacted'), ('note', 'error')])
        self.assertEqual(it[0]['text'], '/model opus')
        self.assertEqual((it[2]['text'], it[2]['pasted'], it[2]['paste']), ('Here it is.', 3, 'one\ntwo\nthree'))
        self.assertEqual(it[3]['text'], 'typed')
        self.assertEqual(it[6]['text'], 'API Error: overloaded')

    def test_a_message_taken_into_the_turn_that_was_going_is_one(self):
        def queued(uid, **a):
            return entry('attachment', '2026-10-01T00:00:03Z', uuid=uid, attachment=dict({'type': 'queued_command', 'commandMode': 'prompt', 'origin': {'kind': 'human'}}, **a))
        self.write([
            user('2026-10-01T00:00:01Z', 'Start', uuid='u1'),
            queued('q1', prompt='And the footer too'),
            queued('q2', prompt=[{'type': 'text', 'text': 'Like this'}, {'type': 'image', 'source': {}}]),
            queued('q3', prompt='from another chat', origin={'kind': 'peer', 'from': 'x'}),
            queued('q4', prompt='<task-notification>done</task-notification>', commandMode='task-notification'),
            queued('q5', prompt='a reminder', isMeta=True),
            entry('attachment', '2026-10-01T00:00:03Z', uuid='q6', attachment={'type': 'file', 'prompt': 'no'}),
            entry('attachment', '2026-10-01T00:00:03Z', uuid='q7', attachment='odd'),
        ])
        it = self.read()['items']
        self.assertEqual([(i['k'], i['text'], i.get('images'), i.get('mid')) for i in it],
                         [('user', 'Start', None, None), ('user', 'And the footer too', None, True), ('user', 'Like this', 1, True)])

    def test_to_dos_questions_plans_agents_and_other_tools(self):
        self.write([
            tool('2026-10-01T00:00:01Z', 'TodoWrite', {'todos': [{'content': 'Find it', 'status': 'completed'}, {'content': 'Move it', 'status': 'in_progress'}, {'content': 'x', 'status': 'odd'}]}, 'a'),
            tool('2026-10-01T00:00:02Z', 'TaskCreate', {'subject': 'Run the tests'}, 'b'),
            result('2026-10-01T00:00:02Z', 'b', 'Task #4 created', {'task': {'id': '4', 'subject': 'Run the tests'}}),
            tool('2026-10-01T00:00:03Z', 'TaskUpdate', {'taskId': '4', 'status': 'completed'}, 'c'),
            tool('2026-10-01T00:00:04Z', 'AskUserQuestion', {'questions': [{'question': 'Which one?', 'options': [{'label': 'A'}, {'label': 'B'}]}]}, 'd'),
            tool('2026-10-01T00:00:05Z', 'ExitPlanMode', {'plan': '1. Do it'}, 'e'),
            tool('2026-10-01T00:00:06Z', 'Agent', {'description': 'Look for coupon code', 'subagent_type': 'Explore', 'prompt': 'Find every place'}, 'f'),
            result('2026-10-01T00:00:07Z', 'f', [{'type': 'text', 'text': 'Found 3'}], {'totalDurationMs': 38000, 'totalTokens': 21000, 'totalToolUseCount': 14}),
            tool('2026-10-01T00:00:08Z', 'mcp__claude-in-chrome__read_page', {'tabId': 1}, 'g'),
            tool('2026-10-01T00:00:09Z', 'SomethingNew', {'query': 'what is this'}, 'h'),
            tool('2026-10-01T00:00:10Z', 'Grep', {'pattern': 'applyCoupon', 'path': 'src'}, 'i'),
        ])
        it = {i['id']: i for i in self.read()['items'] if i['k'] == 'tool'}
        res = {i['id']: i for i in self.read()['items'] if i['k'] == 'result'}
        self.assertEqual(it['a']['todos'], [{'t': 'Find it', 's': 'completed'}, {'t': 'Move it', 's': 'in_progress'}, {'t': 'x', 's': 'pending'}])
        self.assertEqual(it['b']['todo'], {'t': 'Run the tests'})
        self.assertEqual(res['b']['todo_n'], '4')
        self.assertEqual(it['c']['todo'], {'n': '4', 's': 'completed', 't': None})
        self.assertEqual(it['d']['questions'], [{'q': 'Which one?', 'options': ['A', 'B']}])
        self.assertEqual(it['e']['plan'], '1. Do it')
        self.assertEqual((it['f']['verb'], it['f']['arg']), ('Explore agent', 'Look for coupon code'))
        self.assertEqual((res['f']['ms'], res['f']['tokens'], res['f']['steps'], res['f']['out']), (38000, 21000, 14, 'Found 3'))
        self.assertEqual((it['g']['verb'], it['g']['arg']), ('Used', 'claude-in-chrome: read page'))
        self.assertEqual((it['h']['verb'], it['h']['arg']), ('Used', 'what is this'))
        self.assertEqual((it['i']['verb'], it['i']['arg'], it['i']['path']), ('Searched for', 'applyCoupon', 'src'))

    def test_long_things_are_cut_and_say_so(self):
        sb = self.sb
        big = [{'oldStart': 1, 'newStart': 1, 'lines': ['+' + 'x' * 900] * (sb.CHAT_PATCH_LINES + 25)}]
        self.write([
            assistant('2026-10-01T00:00:01Z', 'w' * (sb.CHAT_TEXT * 2)),
            tool('2026-10-01T00:00:02Z', 'Bash', {'command': 'cat big'}, 'a'),
            result('2026-10-01T00:00:03Z', 'a', '', {'stdout': 'A' + 'o' * (sb.CHAT_OUT * 3) + 'Z', 'stderr': ''}),
            tool('2026-10-01T00:00:04Z', 'Write', {'file_path': '/w/n.txt', 'content': 'x'}, 'b'),
            result('2026-10-01T00:00:05Z', 'b', 'ok', {'type': 'update', 'structuredPatch': big}),
        ])
        it = self.read()['items']
        self.assertLessEqual(len(it[0]['text']), sb.CHAT_TEXT + 8)
        self.assertIn('[...]', it[0]['text'])
        out = it[2]['out']
        self.assertTrue(it[2]['clipped'])
        self.assertTrue(out.startswith('A') and out.endswith('Z') and len(out) <= sb.CHAT_OUT + 8)
        self.assertEqual((len(it[4]['patch']), it[4]['patch_left'], it[4]['add']), (sb.CHAT_PATCH_LINES, 25, sb.CHAT_PATCH_LINES + 25))
        self.assertEqual(len(it[4]['patch'][0][3]), sb.CHAT_LINE)

    def test_paging_back_and_asking_for_what_is_new(self):
        sb = self.sb
        pad = 'p' * 3000
        rows = [assistant(f'2026-10-01T00:{i // 60:02d}:{i % 60:02d}Z', f'message {i} {pad}') for i in range(400)]
        p = self.write(rows)
        self.assertGreater(p.stat().st_size, sb.CHAT_WINDOW * 2)
        r = self.read()
        seen, pages = [i['text'].split()[1] for i in r['items']], 1
        self.assertTrue(r['more'])
        self.assertEqual(seen[-1], '399')
        end = r['end']
        self.assertEqual(end, p.stat().st_size)
        while r['more']:
            before = r['start']
            r = self.read(before=r['start'])
            self.assertTrue(0 <= r['start'] < before)
            seen = [i['text'].split()[1] for i in r['items']] + seen
            pages += 1
            self.assertLess(pages, 50)
        self.assertEqual(seen, [str(i) for i in range(400)])  # every message once, in order
        self.assertGreater(pages, 2)
        # nothing new, then two more lines, the second still being written
        self.assertEqual(self.read(after=end)['items'], [])
        with open(p, 'ab') as fh:
            fh.write(json.dumps(assistant('2026-10-01T01:00:00Z', 'newest')).encode() + b'\n' + b'{"type": "assistant", "mess')
        r = self.read(after=end)
        self.assertEqual([i['text'] for i in r['items']], ['newest'])
        self.assertEqual(r['start'], end)
        with open(p, 'ab') as fh:
            fh.write(b'age": {"content": [{"type": "text", "text": "the rest"}]}}\n')
        self.assertEqual([i['text'] for i in self.read(after=r['end'])['items']], ['the rest'])
        # a transcript that is no longer the one the position came from: start over from its end
        r = self.read(after=p.stat().st_size + 10)
        self.assertTrue(r['reset'])
        self.assertEqual(r['items'][-1]['text'], 'the rest')
        self.assertTrue(self.read(after=0)['reset'])  # too far behind to send in one answer

    def test_around_end_without_room_for_the_previous_record(self):
        path = self.write([assistant('2026-10-01T00:00:01Z', 'last message')])
        end = path.stat().st_size
        with mock.patch.object(self.sb, 'CHAT_BUDGET', 12):
            page = self.read(at=end)
        self.assertEqual((page['items'], page['start'], page['end']), ([], end, end))
        self.assertTrue(page['more'])
        self.assertEqual(self.read(before=end)['items'][0]['text'], 'last message')

    def test_follow_replays_lost_page_and_drains_backlog_in_order(self):
        rows = [assistant('2026-10-01T00:00:01Z', f'{i} ' + 'x' * 3000) for i in range(400)]
        p = self.write(rows)
        with open(p, 'ab') as out:
            out.write(b'{"type":"assistant","message":')
        cursor, seen = 0, []
        while True:
            page = self.read(after=cursor, follow=True)
            self.assertEqual(page['items'], self.read(after=cursor, follow=True)['items'])
            self.assertTrue(page['follow'])
            self.assertNotIn('reset', page)
            self.assertEqual(page['start'], cursor)
            self.assertGreater(page['end'], cursor)
            cursor = page['end']
            self.assertLessEqual(cursor, p.stat().st_size)
            seen.extend(int(i['text'].split()[0]) for i in page['items'])
            if not page.get('newer'):
                break
        self.assertEqual(seen, list(range(400)))
        with open(p, 'ab') as out:
            out.write(b'{"content":[{"type":"text","text":"last"}]}}\n')
        self.assertEqual([i['text'] for i in self.read(after=cursor, follow=True)['items']], ['last'])
        self.assertTrue(self.read(after=cursor - 1, follow=True)['reset'])

    def test_an_answer_stays_small_and_never_holds_half_a_record(self):
        sb = self.sb
        blocks = [{'type': 'text', 'text': f'part {n} ' + 'z' * 20_000} for n in range(4)]
        rows = [entry('assistant', '2026-10-01T00:00:01Z', uuid=f'm{i}', message={'content': blocks}) for i in range(6)]
        self.write(rows)
        r = self.read()
        self.assertLess(len(json.dumps(r)), sb.CHAT_BUDGET + 90_000)
        self.assertTrue(r['more'])
        self.assertEqual(len(r['items']) % 4, 0)
        self.assertEqual(r['items'][0]['text'].split()[1], '0')
        got = len(r['items'])
        while r['more']:
            before = r['start']
            r = self.read(before=r['start'])
            self.assertTrue(0 <= r['start'] < before)
            got += len(r['items'])
        self.assertEqual(got, 24)
        # one record bigger than a whole answer still comes, alone
        self.write([entry('assistant', '2026-10-01T00:00:01Z', uuid='huge', message={'content': [{'type': 'text', 'text': 'q' * 23_000}] * 20})])
        r = self.read()
        self.assertEqual((len(r['items']), r['start'], r['more']), (20, 0, False))

    def test_a_line_longer_than_a_window_is_stepped_over(self):
        sb = self.sb
        p = self.write([assistant('2026-10-01T00:00:01Z', 'first')])
        with open(p, 'ab') as fh:
            fh.write(b'{"type": "api-request-blob", "data": "' + b'd' * (sb.CHAT_WINDOW * 2 + 500) + b'"}\n')
            fh.write(json.dumps(assistant('2026-10-01T00:00:03Z', 'last')).encode() + b'\n')
        r = self.read()
        texts, turns = [i['text'] for i in r['items']], 0
        while r['more']:
            before = r['start']
            r = self.read(before=r['start'])
            self.assertTrue(0 <= r['start'] < before)
            texts = [i['text'] for i in r['items']] + texts
            turns += 1
            self.assertLess(turns, 10)
        self.assertEqual(texts, ['first', 'last'])

    def picture(self, tid, size=None, text='Took a picture'):
        return result('2026-10-01T00:00:05Z', tid, [
            {'type': 'text', 'text': text},
            {'type': 'image', 'source': {'type': 'base64', 'media_type': 'image/png', 'data': 'iVBOR' * ((size or self.sb.CHAT_WINDOW * 3) // 5)}}])

    def add(self, p, *rows):
        with open(p, 'ab') as fh:
            for r in rows:
                fh.write(r if isinstance(r, bytes) else json.dumps(r).encode() + b'\n')

    def test_a_picture_never_empties_the_chat(self):
        p = self.write([assistant(f'2026-10-01T00:00:{i:02d}Z', f'message {i}') for i in range(50)]
                       + [tool('2026-10-01T00:01:00Z', 'Read', {'file_path': '/w/a.png'}, 'a')])
        end = self.read()['end']
        self.add(p, self.picture('a'))
        r = self.read(after=end)
        self.assertNotIn('reset', r)
        self.assertEqual([(i['k'], i['id'], i.get('image'), i.get('out')) for i in r['items']], [('result', 'a', True, 'Took a picture')])
        self.assertIs(r['working'], True)
        self.assertEqual(r['end'], p.stat().st_size)
        self.assertLess(len(json.dumps(r)), 2000, 'the picture itself is not sent')
        r = self.read()  # the page opened now has the picture's line and what came before it
        self.assertEqual((len(r['items']), r['items'][0]['text'], r['more'], r['working']), (52, 'message 0', False, True))

    def test_long_lines_in_the_middle(self):
        p = self.write([assistant('2026-10-01T00:00:01Z', 'first')])
        end = p.stat().st_size
        self.add(p, self.picture('a'), assistant('2026-10-01T00:00:06Z', 'between'), self.picture('b'), assistant('2026-10-01T00:00:07Z', 'last'))
        r = self.read(after=end)
        self.assertNotIn('reset', r)
        self.assertEqual([i.get('text') or i['id'] for i in r['items']], ['a', 'between', 'b', 'last'])
        self.assertEqual(sorted({i['o'] for i in r['items']}), [i['o'] for i in r['items']])
        r, seen = self.read(), []
        while True:
            self.assertTrue(r['items'], 'every page brings something')
            seen = [i.get('text') or i['id'] for i in r['items']] + seen
            if not r['more']:
                break
            before = r['start']
            r = self.read(before=before)
            self.assertTrue(0 <= r['start'] < before)
        self.assertEqual(seen, ['first', 'a', 'between', 'b', 'last'])

    def test_a_long_line_still_being_written_waits(self):
        p = self.write([user('2026-10-01T00:00:01Z', 'go'), tool('2026-10-01T00:00:02Z', 'Read', {'file_path': '/w/a.png'}, 'a')])
        whole, line = p.stat().st_size, json.dumps(self.picture('a')).encode() + b'\n'
        half = len(line) * 2 // 3
        self.add(p, line[:half])
        r = self.read()
        self.assertEqual((r['end'], self.kinds(r), r['working']), (whole, ['user', 'tool'], True))
        r = self.read(after=whole)
        self.assertEqual((r['end'], r['items'], r.get('reset')), (whole, [], None))
        self.assertIsNot(r.get('working'), False)  # nothing new says nothing about the turn: the app keeps what it had
        self.add(p, line[half:])
        r = self.read(after=whole)
        self.assertEqual((self.kinds(r), r['items'][0]['image'], r['end']), (['result'], True, p.stat().st_size))
        # an app that was given the middle of a line by an older helper starts over
        self.assertTrue(self.read(after=whole + 100)['reset'])

    def test_older_messages_come_past_a_stretch_with_none(self):
        noise = [{'type': 'file-history-snapshot', 'data': 'n' * 5000}] * (self.sb.CHAT_WINDOW * 3 // 5000)
        self.write([assistant('2026-10-01T00:00:01Z', 'first')] + noise + [user('2026-10-01T00:00:02Z', 'last')])
        r = self.read()
        self.assertEqual([i['text'] for i in r['items']], ['last'])
        self.assertEqual([i['text'] for i in self.read(before=r['start'])['items']], ['first'])

    def test_older_crosses_multiple_empty_scan_windows(self):
        from unittest.mock import patch
        with patch.object(self.sb, 'CHAT_SCAN', self.sb.CHAT_WINDOW):
            noise = [{'type': 'file-history-snapshot', 'data': 'n' * 5000}] * (self.sb.CHAT_WINDOW * 8 // 5000)
            self.write([assistant('2026-10-01T00:00:01Z', 'first')] + noise + [user('2026-10-01T00:00:02Z', 'last')])
            r = self.read()
            empty = 0
            while r['more']:
                before = r['start']
                r = self.read(before=before)
                self.assertLess(r['start'], before)
                if r['items']:
                    break
                empty += 1
            self.assertGreater(empty, 0)
            self.assertEqual(r['items'][0]['text'], 'first')

    def test_a_first_look_has_what_the_person_asked(self):
        # one long file read after the only message: what Claude Code writes down with it fills a window by itself
        say = lambda n: entry('assistant', f'2026-10-01T00:00:0{n}Z', uuid=f't{n}', message={'content': [{'type': 'text', 'text': f'Step {n}'}]})  # noqa: E731
        fill = lambda size: [{'type': 'attachment', 'data': 'n' * 5000}] * (size // 5000)  # noqa: E731
        ask = user('2026-10-01T00:00:01Z', 'Which day is it?', uuid='u1')
        self.write([ask, say(2), *fill(self.sb.CHAT_WINDOW), say(3)])
        r = self.read()
        self.assertEqual([i['text'] for i in r['items']], ['Which day is it?', 'Step 2', 'Step 3'])
        self.assertFalse(r['more'])
        # not without end: past CHAT_ASKED it comes with the older messages, as before
        self.write([ask, say(2), *fill(self.sb.CHAT_ASKED + self.sb.CHAT_WINDOW * 2), say(3)])
        r = self.read()
        self.assertEqual(([i['text'] for i in r['items']], r['more']), (['Step 3'], True))
        self.assertGreater(r['start'], 0)
        seen = []
        while r['more']:
            before = r['start']
            r = self.read(before=r['start'])
            self.assertTrue(0 <= r['start'] < before)
            seen = [i['text'] for i in r['items']] + seen
        self.assertEqual(seen, ['Which day is it?', 'Step 2'])

    def test_long_text_keeps_its_start_and_end(self):
        for ch in ('x', '\\', '"', '\n', '\u00e9', '\U0001f600', 'a\\"\U0001f600'):
            for ascii_only in (True, False):
                with self.subTest(ch=ch, ascii_only=ascii_only):
                    for shift in range(3):  # wherever the cut falls: never half an escape or half a character
                        d = result('2026-10-01T00:00:05Z', 'a', 'S' * (shift + 1) + ch * self.sb.CHAT_WINDOW + 'END')
                        p = self.write([assistant('2026-10-01T00:00:01Z', 'first')])
                        self.add(p, json.dumps(d, ensure_ascii=ascii_only).encode() + b'\n')
                        r = self.read()
                        it = r['items'][-1]
                        self.assertEqual((it['k'], it['clipped']), ('result', True))
                        self.assertTrue(it['out'].startswith('S' * (shift + 1) + ch))
                        self.assertTrue(it['out'].endswith('END') or ch == '\\')  # nothing but backslashes: only the start
                        it['out'].encode()  # no half of a pair

    def test_memory_stays_bounded(self):
        import tracemalloc
        p = self.write([assistant('2026-10-01T00:00:01Z', 'first')])
        end = p.stat().st_size
        self.add(p, self.picture('a', size=40 << 20))
        tracemalloc.start()
        try:
            r = self.read(after=end)
            peak = tracemalloc.get_traced_memory()[1]
        finally:
            tracemalloc.stop()
        self.assertEqual(self.kinds(r), ['result'])
        self.assertLess(peak, 8 << 20)

    def test_working_is_said_while_a_turn_is_open(self):
        self.write([user('2026-10-01T00:00:01Z', 'go'), tool('2026-10-01T00:00:02Z', 'Bash', {'command': 'sleep 9'}, 'a')])
        self.assertTrue(self.read()['working'])

    def look(self, at, *on, known=True):
        """The session list is read: these chats have a process. known: every account answered."""
        rows = [{'sessionId': s, 'kind': 'background', 'status': 'busy', 'pid': 5} for s in on]
        self.sb._running_sids(rows if known else self.sb._NoAgents(rows), self.sb.paths()['state'], at)

    def test_a_chat_stopped_before_its_answer_is_not_working(self):
        """Only when one look had it running, and a later one, that began after its last line, did not."""
        p, now = self.write([user('2026-10-01T00:00:01Z', 'go')]), time.time()
        for name, looks, wrote, want in (
                ('stopped', [(900, [SID]), (60, [])], 300, False), ('stopped a while ago', [(900, [SID]), (600, []), (60, [])], 700, False),
                ('nothing changed since but the time', [(900, [SID]), (600, []), (60, [])], 300, False),
                ('it runs, and is quiet', [(900, [SID]), (60, [SID])], 800, True), ('it was started again', [(900, [SID]), (600, []), (60, [SID])], 800, True),
                ('written to after the last look', [(900, [SID]), (400, [])], 300, True), ('written to just now', [(900, [SID]), (0, [])], 5, True),
                ('nobody has looked yet', [], 800, True), ('no look ever had it', [(900, ['x']), (60, [])], 300, True),
                ('no look since worked', [(900, [SID]), (60, None)], 300, True), ('it began after the last look that worked', [(900, []), (60, None)], 300, True),
                ('its account did not answer', [(900, [SID]), (60, None, 'x')], 300, True)):
            with self.subTest(name=name):
                (self.sb.paths()['state'] / 'running.json').unlink(missing_ok=True)
                for ago, on, *others in looks:
                    self.look(now - ago, *(on or others), known=on is not None)
                os.utime(p, (now - wrote,) * 2)
                r = self.read()
                self.assertIs(r['working'], want)
                r = self.read(after=r['end'])  # a page that is open already, with nothing new
                self.assertIs(r.get('working'), None if want else False)
                self.assertNotIn('working', self.read(before=1))

    def test_terminal_continuation_after_confirmed_stop_is_working(self):
        p = self.write([user('2026-10-01T00:00:01Z', 'Begin')])
        now = time.time()
        os.utime(p, (now - 300,) * 2)
        self.look(now - 400, SID)
        self.look(now - 100)
        self.assertFalse(self.read()['working'])
        self.write([user('2026-10-01T00:00:01Z', 'Begin'), user('2026-10-01T00:05:00Z', 'Continue')])
        self.assertTrue(self.read()['working'])

    def test_what_runs_is_not_written_down_at_every_look(self):
        p, now, wrote = self.sb.paths()['state'] / 'running.json', time.time(), []
        put = self.sb._jput
        with mock.patch.object(self.sb, '_jput', lambda f, d: (wrote.append(d['at'] - now), put(f, d))):
            for at, on in ((0, [SID]), (20, [SID]), (40, [SID]), (60, [SID]), (80, []), (100, []), (140, []), (160, []), (900, []), (90000, []), (90020, [SID])):
                self.look(now + at, *on)
        self.assertEqual([round(x) for x in wrote], [0, 60, 80, 140, 90020])
        self.assertEqual(self.sb._jget(p)['sids'], [SID])

    def find(self, q, **kw):
        """All of it, step by step: [(kind, text)], how many answers it took, the last one."""
        got, n, r = [], 0, None
        while r is None or r['more']:
            r = self.read(find=q, **(kw if r is None else dict(kw, before=r['start'])))
            got, n = [(i['k'], i.get('text') or i.get('out') or i.get('cmd')) for i in r['items']] + got, n + 1
            self.assertLess(n, 500)
        return got, n, r

    def test_find_reaches_the_first_message_and_what_an_answer_shortens(self):
        rows = [user('2026-10-01T00:00:01Z', 'The Walrus came first', uuid='u0')]
        rows += [entry('assistant', '2026-10-01T00:00:02Z', uuid=f't{n}', message={'content': [{'type': 'text', 'text': f'{n} ' + 'x' * 4000}]})
                 for n in range(600)]
        rows += [tool('2026-10-01T00:00:03Z', 'Bash', {'command': 'cat log'}, 'tu1'),
                 result('2026-10-01T00:00:04Z', 'tu1', 'a\n' * 20_000 + 'one walrus\n' + 'b\n' * 20_000)]
        self.write(rows)
        with mock.patch.object(self.sb, 'CHAT_FIND_S', -1):  # a window an answer (with 0, Windows' clock lets it read more)
            got, n, _ = self.find('waLRus')
        self.assertEqual([k for k, _ in got], ['user', 'result'])
        self.assertEqual(got[0][1], 'The Walrus came first')
        self.assertIn('\none walrus\n', got[1][1])
        self.assertLess(len(got[1][1]), 1000)
        self.assertGreater(n, 3)
        self.assertNotIn('walrus', self.read()['items'][-1]['out'])
        self.assertIn('[...]', self.read()['items'][-1]['out'], 'only looking reads texts whole')

    def test_find_sees_text_as_the_app_does(self):
        self.write([user('2026-10-01T00:00:01Z', 'ÄPFEL and two\nlines, 你好 world', uuid='u1'),
                    entry('assistant', '2026-10-01T00:00:02Z', uuid='t1', message={'content': [{'type': 'text', 'text': 'Run **car**go `te`st, 2 ** 3, ΟΔΟΣ'}]}),
                    tool('2026-10-01T00:00:03Z', 'Bash', {'command': 'cargo test'}, 'tu1')])
        for q, kinds in (('äpfel', ['user']), ('two lines', ['user']), ('你好', ['user']), ('cargo test', ['text', 'tool']), ('2 ** 3', ['text']),
                         ('οδοσ', ['text']), ('nothing like it', []), ('timestamp', [])):
            self.assertEqual([k for k, _ in self.find(q)[0]], kinds, q)
        self.assertEqual(self.find('cargo test')[0][1][1], 'cargo test')
        said = ['take the red\nbox away', '- take the red\n  box away', 'take the red \nbox away', 'a red [...] box (red.box)']
        self.write([user('2026-10-01T00:00:01Z', t, uuid=f'u{n}') for n, t in enumerate(said)])
        for q, want in (('red box', said[:3]), ('red box away', said[:3]), ('RED.box', said[3:]), ('red [...]', said[3:])):
            got, _, r = self.find(q)
            self.assertEqual([t for _, t in got], want, q)
            self.assertNotIn('left_out', r, q)

    def test_find_says_when_a_text_was_too_long_to_read_whole(self):
        for name, end in (('the last', []), ('not the last', [user('2026-10-01T00:00:05Z', 'more', uuid='u5')])):
            self.write([user('2026-10-01T00:00:01Z', 'hi', uuid='u1'), tool('2026-10-01T00:00:03Z', 'Bash', {'command': 'cat log'}, 'tu1'),
                        result('2026-10-01T00:00:04Z', 'tu1', 'a b\n' * 350_000 + 'walrus\n' + 'a b\n' * 350_000)] + end)
            r = self.read(find='walrus')
            self.assertEqual((r['items'], r.get('left_out')), ([], True), name)
        # a picture has no text to miss
        pic = {'type': 'image', 'source': {'type': 'base64', 'media_type': 'image/png', 'data': 'iVBORw0K' * 300_000}}
        self.write([user('2026-10-01T00:00:01Z', 'hi', uuid='u1'), result('2026-10-01T00:00:04Z', 'tu1', [pic])])
        self.assertNotIn('left_out', self.read(find='walrus'))

    def test_find_reads_on_from_what_it_has_seen(self):
        rows = [user('2026-10-01T00:00:01Z', 'one walrus', uuid='u1')]
        self.write(rows)
        end = self.read(find='walrus')['end']
        self.assertEqual(self.read(find='walrus', after=end)['items'], [])
        p = self.write(rows + [user('2026-10-01T00:00:02Z', 'two walrus', uuid='u2')])
        r = self.read(find='walrus', after=end)
        self.assertEqual(([i['text'] for i in r['items']], r['end']), (['two walrus'], p.stat().st_size))
        self.assertTrue(self.read(find='walrus', after=end + 1).get('reset'))

    def test_find_keeps_an_answer_small_and_says_what_it_left_out(self):
        self.write([user('2026-10-01T00:00:01Z', 'e' * 100_000, uuid='u1')])
        r = self.read(find='e')
        self.assertTrue(r['left_out'])
        self.assertLess(len(r['items'][0]['text']), 30_000)
        for bad in ('', '  ', 'x' * 401, 5):
            r = self.sb.rpc({'verb': 'transcript', 'sid': SID, 'find': bad}, NOW, agents=[])
            self.assertFalse(r.get('ok'), bad)

    def test_bad_requests_are_refused(self):
        self.write([user('2026-10-01T00:00:01Z', 'hi')])
        for bad in ({'sid': 'nope'}, {'before': -1}, {'after': '5'}, {'before': True}, {'sid': '9' * 8 + '-1111-2222-3333-' + '4' * 12}):
            r = self.sb.rpc(dict({'verb': 'transcript', 'sid': SID}, **bad), NOW, agents=[])
            self.assertFalse(r['ok'], bad)
        self.assertIn('transcript', self.sb.AGENT_FEATURES)

    def test_an_empty_or_odd_transcript_reads_as_nothing(self):
        p = self.write([])
        r = self.read()
        self.assertEqual((r['items'], r['more'], r['end']), ([], False, 0))
        p.write_bytes(b'[1, 2]\n"words"\nnull\n{"type": "user", "message": "not an object"}\n{"type": "assistant", "message": {"content": [null, 3, {"type": "text", "text": 5}, {"type": "tool_use"}]}}\n')
        r = self.read()
        self.assertEqual(self.kinds(r), ['tool'])


if __name__ == '__main__':
    unittest.main()
