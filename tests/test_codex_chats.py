"""Codex's own chat files (agent/sb.py codex_items and around it): the chat view, History, summaries and reports, for
each way Codex has written them. Every chat here is made up. The shapes come from Codex's public source."""
import json, os, sys, unittest
from pathlib import Path
from tests.helpers import sb_options
from tests.test_codex import CodexBase, SID_X, SID_Y, _opened
from tests.test_rpc import NOW, _iso
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))

SID_OLD = '5b5b5b5b-1111-4222-8333-444444444444'
PATCH = '*** Begin Patch\n*** Update File: src/a.py\n@@ def total():\n keep\n-old\n+new\n*** Add File: b.txt\n+one\n+two\n*** End Patch'
DIFF = '@@ -10,2 +10,2 @@\n keep\n-old\n+new\n'


def line(kind, at=0, **p):
    return {'timestamp': _iso(NOW - 600 + at), 'type': kind, 'payload': p}


def ev(t, at=0, **p):
    return line('event_msg', at, type=t, **p)


def ri(t, at=0, **p):
    return line('response_item', at, type=t, **p)


def step(t, at=0, **item):
    return ev('item_completed', at, item=dict({'type': t}, **item), turn_id='t1')


def msg(role, text, at=0):
    return ri('message', at, role=role, content=[{'type': 'input_text' if role != 'assistant' else 'output_text', 'text': text}])


def meta(sid, cwd, **kw):
    return line('session_meta', **dict({'id': sid, 'timestamp': _iso(NOW - 700), 'cwd': cwd, 'source': 'cli', 'cli_version': '0.1.0'}, **kw))


class Chats(CodexBase):
    def setUp(self):
        super().setUp()
        self.add()
        self.cwd = str(self.root / 'proj')

    def write(self, rows, sid=SID_X, home=None, sub='sessions/2026/12/01', name=None, at=NOW - 60):
        p = (home or self.chome('personal')) / sub / (name or f'rollout-2026-12-01T10-00-00-{sid}.jsonl')
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(b''.join(json.dumps(r).encode() + b'\n' for r in rows) if isinstance(rows, list) else json.dumps(rows).encode())
        os.utime(p, (at, at))
        return p

    def test_completed_messages_clear_failure_but_tools_do_not(self):
        rows = [ev('turn_failed', codex_error_info='unauthorized')]
        for kind in ('CommandExecution', 'UserMessage', 'AgentMessage'):
            path = self.write(rows + [ev('item_completed', 1, item={'type': kind})])
            self.assertEqual('turn_error' in self.sb.codex_tail_info(path), kind == 'CommandExecution')

    def test_retry_is_still_working_and_only_the_final_failure_is_shown(self):
        lines = [ev('task_started'), ev('error', 1, message='Reconnecting', will_retry=True),
                 ev('turn_failed', 2, codex_error_info='unauthorized')]
        raw = [json.dumps(row).encode() for row in lines]
        for style in ('items', 'events'):
            self.assertTrue(self.sb.codex_working(raw[:2], style))
            self.assertEqual(self.sb.codex_items(enumerate(raw[:2]), style), [])
            self.assertFalse(self.sb.codex_working(raw, style))
            items = self.sb.codex_items(enumerate(raw), style)
            self.assertEqual([(i['what'], i['text']) for i in items], [('error', 'Sign in again.')])

    def rpc(self, verb, sid=SID_X, ok=True, **kw):
        r = self.sb.rpc(dict({'verb': verb, 'sid': sid}, **kw), NOW, agents=[])
        self.assertEqual(r['ok'], ok, r)
        return r

    def items_chat(self):  # as Codex writes one now: what the model saw, then each finished step
        return [meta(SID_X, self.cwd, history_mode='paginated', base_instructions={'text': 'x' * 90_000}),
                ev('task_started', 0, started_at=int(NOW - 600)),
                msg('user', '<environment_context>\n<cwd>/w</cwd>\n</environment_context>'),
                msg('user', 'Fix the total'),
                step('UserMessage', 1, id='u1', content=[{'type': 'text', 'text': 'Fix the total'}, {'type': 'local_image', 'path': '/w/p.png'}]),
                step('Reasoning', 2, id='r0', summary_text=[], raw_content=[]),
                step('Reasoning', 2, id='r1', summary_text=['Look first.'], raw_content=[]),
                ri('custom_tool_call', 3, call_id='c1', name='exec', input='run()'),
                step('CommandExecution', 3, id='x1', command=['/bin/zsh', '-lc', 'npm test'], status='failed', exit_code=1,
                     aggregated_output='1 failed\n', duration={'secs': 2, 'nanos': 500_000_000}),
                step('FileChange', 4, id='f1', status='completed', stdout='', stderr='', changes={
                    '/w/src/a.py': {'type': 'update', 'unified_diff': DIFF, 'move_path': None}, '/w/b.txt': {'type': 'add', 'content': 'one\ntwo\n'}}),
                step('McpToolCall', 5, id='m1', server='docs', tool='find_page', status='completed', arguments={'q': 'x'},
                     result={'content': [{'type': 'text', 'text': 'a page'}], 'isError': False}),
                step('Extension', 6, id='w1', kind='web.search', query='sum in python', action={'type': 'search', 'query': 'sum in python'}),
                step('Extension', 6, id='z1', kind='clock.sleep', durationMs=5),
                step('ContextCompaction', 7, id='k1'),
                line('turn_context', 7, model='gpt-6-codex', effort='high', cwd=self.cwd),
                ev('token_count', 8, info={'last_token_usage': {'total_tokens': 900, 'input_tokens': 800},
                                           'total_token_usage': {'total_tokens': 12345}, 'model_context_window': 200000}),
                msg('assistant', 'Done.', 9),
                step('AgentMessage', 9, id='a1', phase='final_answer', content=[{'type': 'Text', 'text': 'Done.'}]),
                ev('task_complete', 10, duration_ms=10_000, last_agent_message='Done.')]


class ChatView(Chats):
    def test_a_chat_as_codex_writes_it_now(self):
        self.write(self.items_chat())
        found = lambda q: [i['k'] for i in self.rpc('transcript', find=q)['items']]  # noqa: E731
        self.assertEqual((found('FIX the total'), found('npm test'), found('1 failed'), found('no such words')), (['user'], ['tool'], ['result'], []))
        r = self.rpc('transcript')
        it = r['items']
        self.assertEqual([i['k'] for i in it], ['user', 'think', 'tool', 'result', 'tool', 'tool', 'result', 'result', 'tool', 'result', 'tool', 'note', 'text', 'note'])
        self.assertEqual((it[0]['text'], it[0]['images']), ('Fix the total', 1))
        self.assertEqual((it[2]['name'], it[2]['cmd'], it[2]['id']), ('Bash', 'npm test', 'x1'))
        self.assertEqual((it[3]['id'], it[3]['err'], it[3]['out'], it[3]['ms']), ('x1', True, '1 failed', 2500))
        edits = {i['path']: i for i in it[4:6]}
        self.assertEqual((edits['/w/src/a.py']['verb'], edits['/w/b.txt']['verb']), ('Edited', 'Wrote'))
        res = {i['id']: i for i in it[6:8]}
        self.assertEqual(res[edits['/w/src/a.py']['id']]['patch'], [['c', 10, 10, 'keep'], ['d', 11, 0, 'old'], ['a', 0, 11, 'new']])
        self.assertEqual((res[edits['/w/b.txt']['id']]['add'], res[edits['/w/b.txt']['id']]['cut']), (2, 0))
        self.assertEqual((it[8]['arg'], it[9]['out']), ('docs: find page', 'a page'))
        self.assertEqual((it[10]['name'], it[10]['arg']), ('WebSearch', 'sum in python'))
        self.assertEqual((it[11]['what'], it[13]['what'], it[13]['ms']), ('compacted', 'turn', 10_000))
        self.assertEqual((r['agent'], r['working'], r['more'], r['start'], r['end']), ('codex', False, False, 0, r['size']))
        self.assertFalse(any('cost' in i for i in it))

    def test_a_chat_written_as_events(self):
        rows = [meta(SID_X, self.cwd), msg('user', '# AGENTS.md instructions for /w'), msg('user', 'Fix it'), ev('user_message', message='Fix it', images=[]),
                ev('task_started'), ev('agent_reasoning', text='Look first.'), ri('reasoning', summary=[{'type': 'summary_text', 'text': 'Look first.'}]),
                ri('function_call', name='exec_command', arguments=json.dumps({'cmd': 'ls -la'}), call_id='c1'),
                ri('function_call_output', call_id='c1', output='Chunk ID: ab\nWall time: 1.5 seconds\nProcess exited with code 2\nOutput:\nno such file\n'),
                ri('function_call', name='update_plan', arguments=json.dumps({'plan': [{'step': 'Look', 'status': 'completed'}]}), call_id='c2'),
                ri('custom_tool_call', name='apply_patch', input=PATCH, call_id='c3'),
                ev('patch_apply_end', call_id='c3', success=True, stdout='', stderr='', changes={
                    '/w/b.txt': {'type': 'add', 'content': 'one\ntwo\n'}, '/w/src/a.py': {'type': 'update', 'unified_diff': DIFF, 'move_path': None}}),
                ri('custom_tool_call_output', call_id='c3', output='Exit code: 0\nWall time: 0 seconds\nOutput:\nSuccess. Updated the following files:\nM src/a.py\n'),
                ev('agent_message', message='Done.'), msg('assistant', 'Done.')]
        self.write(rows)
        r = self.rpc('transcript')
        it = r['items']
        self.assertEqual([i['k'] for i in it], ['user', 'think', 'tool', 'result', 'tool', 'tool', 'tool', 'result', 'result', 'text'])  # nothing twice
        self.assertEqual((it[3]['err'], it[3]['out'], it[3]['ms']), (True, 'no such file', 1500))
        self.assertEqual(it[4]['todos'], [{'t': 'Look', 's': 'completed'}])
        paths = {i['id']: i['path'] for i in it[5:7]}
        got = {paths[i['id']]: i for i in it[7:9]}  # the call has short paths, the changes full ones: still paired
        self.assertEqual(got['src/a.py']['patch'][1], ['d', 11, 0, 'old'])
        self.assertEqual(got['b.txt']['add'], 2)
        self.assertTrue(r['working'])  # started and not finished

    def test_an_old_chat_with_only_the_models_messages(self):
        """2025: no envelope, no events. The folder is in the text Codex added, the changes in the patch itself."""
        rows = [{'id': SID_OLD, 'timestamp': _iso(NOW - 700), 'instructions': None},
                {'record_type': 'state'},
                {'type': 'message', 'role': 'user', 'content': [{'type': 'input_text', 'text': f'<environment_context>\n<cwd>{self.cwd}</cwd>\n</environment_context>'}]},
                {'type': 'message', 'role': 'user', 'content': [{'type': 'input_text', 'text': 'Fix it'}]},
                {'type': 'function_call', 'name': 'shell', 'arguments': json.dumps({'command': ['bash', '-lc', 'ls']}), 'call_id': 'c1'},
                {'type': 'function_call_output', 'call_id': 'c1', 'output': json.dumps({'output': 'a.py\n', 'metadata': {'exit_code': 0, 'duration_seconds': 0.2}})},
                {'type': 'function_call', 'name': 'shell', 'arguments': json.dumps({'command': ['apply_patch', PATCH]}), 'call_id': 'c2'},
                {'type': 'function_call_output', 'call_id': 'c2', 'output': json.dumps({'output': 'Success. Updated the following files:\nM src/a.py\n', 'metadata': {'exit_code': 0}})},
                {'type': 'function_call', 'name': 'shell', 'arguments': json.dumps({'command': ['apply_patch', PATCH]}), 'call_id': 'c3'},
                {'type': 'function_call_output', 'call_id': 'c3', 'output': 'patch rejected by user'},
                {'type': 'message', 'role': 'assistant', 'content': [{'type': 'output_text', 'text': 'Done.'}]}]
        for name in (f'rollout-2025-06-01T10-00-00-{SID_OLD}.jsonl', f'rollout-2025-04-20-{SID_OLD}.json'):
            with self.subTest(name):
                js = name.endswith('.json')
                p = self.write({'session': rows[0], 'items': rows[2:]} if js else rows, sub='sessions' if js else 'sessions/2025/06/01', name=name)
                r = self.rpc('transcript', SID_OLD)
                it = r['items']
                self.assertEqual([i['k'] for i in it], ['user', 'tool', 'result', 'tool', 'tool', 'result', 'result', 'tool', 'tool', 'result', 'result', 'text'])
                self.assertEqual((it[1]['cmd'], it[2]['out'], it[2]['ms']), ('ls', 'a.py', 200))
                a = next(i for i in it[3:5] if i['path'] == 'src/a.py')
                self.assertEqual(next(i for i in it[5:7] if i['id'] == a['id'])['patch'], [['c', 0, 0, 'keep'], ['d', 0, 0, 'old'], ['a', 0, 0, 'new']])
                self.assertTrue(it[9]['err'])
                self.assertFalse(r['working'])
                row = {x['sid']: x for x in self.sb.rpc({'verb': 'browse'}, NOW, agents=[])['rows']}[SID_OLD]
                self.assertEqual((row['title'], row['cwd'], row['folder']), ('Fix it', self.cwd, 'proj'))
                p.unlink()

    def test_pages_and_what_is_new(self):
        rows = [meta(SID_X, self.cwd, history_mode='paginated')]
        for i in range(120):
            rows += [step('UserMessage', i, id=f'u{i}', content=[{'type': 'text', 'text': f'ask {i}'}]),
                     line('world_state', i, state='y' * 30_000), step('AgentMessage', i, id=f'a{i}', content=[{'type': 'Text', 'text': 'z' * 9000}])]
        p = self.write(rows)
        r = self.rpc('transcript')
        name = lambda r: [i['text'][:7].strip('z') or 'said' for i in r['items']]
        seen, end = name(r), r['end']
        while r['more']:
            before = r['start']
            r = self.rpc('transcript', before=r['start'])
            self.assertTrue(0 <= r['start'] < before)
            seen = name(r) + seen
        self.assertEqual(seen, [k for i in range(120) for k in (f'ask {i}', 'said')])
        cursor, replay = 0, []
        while cursor < end:
            page = self.rpc('transcript', after=cursor, follow=True)
            self.assertEqual(page['items'], self.rpc('transcript', after=cursor, follow=True)['items'])
            self.assertEqual(page['start'], cursor)
            self.assertGreater(page['end'], cursor)
            self.assertFalse(page.get('reset'))
            replay.extend(name(page))
            cursor = page['end']
        self.assertEqual(replay, seen)
        with open(p, 'ab') as f:
            f.write(json.dumps(step('AgentMessage', 200, id='new', content=[{'type': 'Text', 'text': 'more'}])).encode() + b'\n{"half')
        self.assertEqual([i['text'] for i in self.rpc('transcript', after=end)['items']], ['more'])

    def test_a_very_long_line_at_the_end_hides_nothing(self):
        """Codex writes all it kept as one `compacted` line, which can be megabytes and shows next to nothing."""
        for style, said in (('paginated', [step('UserMessage', 1, id='u1', content=[{'type': 'text', 'text': 'ask'}]),
                                           step('AgentMessage', 2, id='a1', content=[{'type': 'Text', 'text': 'answer'}])]),
                            (None, [ev('user_message', 1, message='ask'), ev('agent_message', 2, message='answer')])):
            with self.subTest(style):
                self.write([meta(SID_X, self.cwd, history_mode=style), ev('task_started')] + said + [ev('task_complete', 3, duration_ms=5),
                           line('compacted', 4, message='', replacement_history=[{'type': 'message', 'text': 'x' * 3_000_000}])])
                r = self.rpc('transcript')
                texts = [i['text'] for i in r['items'] if i['k'] in ('user', 'text')]
                self.assertEqual((texts, r['more'], r['working'], r['end']), (['ask', 'answer'], False, False, r['size']))
                s = self.rpc('summary')
                self.assertEqual((s['answer'], [u['text'] for u in s['recent']]), ('answer', ['ask']))
                self.assertEqual((self.rpc('report')['text'], self.rpc('report')['open']), ('answer', False))
                row = next(x for x in self.sb.rpc({'verb': 'browse'}, NOW, agents=[])['rows'] if x['sid'] == SID_X)
                self.assertEqual(row['last_prompt'], 'ask')

    def test_broken_lines_break_nothing(self):
        for bad in ([], [1, None, 'x', {}], {'type': 'event_msg', 'payload': 3}, None):
            rows = [meta(SID_X, self.cwd, history_mode='paginated'), bad, step('UserMessage', content='hi'), step('CommandExecution', command=7, duration=3),
                    step('FileChange', changes={'a': 1}), step('McpToolCall', result=[1], error=5), ev('item_completed', item=4), step('Reasoning', summary_text=3)]
            self.write(rows)
            self.assertEqual([i['k'] for i in self.rpc('transcript')['items']][:2], ['user', 'tool'])
        rows = [meta(SID_X, None), ev('user_message', message='hi'), ri('function_call', name=3, arguments='{'), ri('function_call_output', output=3),
                ri('function_call', name='update_plan', arguments='{"plan": 3}'), ri('web_search_call', action=2), ev('patch_apply_end', changes=[1])]
        self.write(rows)
        self.assertEqual(self.rpc('transcript')['items'][0]['text'], 'hi')

    def test_the_newest_file_of_a_chat_is_the_chat(self):
        self.write([meta(SID_X, self.cwd), ev('user_message', message='before')], at=NOW - 900)
        self.write([meta(SID_X, self.cwd), ev('user_message', message='after')], sub='sessions/2026/12/02', name=f'rollout-2026-12-02T10-00-00-{SID_X}_{SID_Y}.jsonl')
        self.assertEqual(self.rpc('transcript')['items'][0]['text'], 'after')
        self.rpc('transcript', SID_Y, ok=False)


class HistoryTest(Chats):
    def browse(self, **kw):
        return {r['sid']: r for r in self.sb.rpc(dict({'verb': 'browse'}, **kw), NOW, agents=[])['rows']}

    def test_codex_chats_are_in_history(self):
        before = len(_opened)  # what other tests in this process opened
        p = self.write(self.items_chat())
        (self.chome('personal') / 'session_index.jsonl').write_text(json.dumps({'id': SID_X, 'thread_name': 'Totals'}) + '\n')
        sb_options(self.sb, setup_own_codex=True)
        own = self.home / '.codex'
        self.write([meta(SID_Y, self.cwd), ev('user_message', message='Mine')], SID_Y, own, 'archived_sessions')
        self.write([meta(SID_OLD, self.cwd, source='exec'), ev('user_message', message='A script')], SID_OLD)
        sub = SID_OLD.replace('5b', '6b')
        self.write([meta(sub, self.cwd, source={'subagent': 'review'}), ev('user_message', message='A helper')], sub)
        rows = self.browse()
        self.assertEqual(set(rows), {SID_X, SID_Y})
        x, y = rows[SID_X], rows[SID_Y]
        self.assertEqual((x['agent'], x['account'], x['title'], x['first_prompt'], x['model'], x['ctx'], x['folder'], x['archived']),
                         ('codex', 'personal', 'Totals', 'Fix the total', 'gpt-6-codex', 900, 'proj', None))
        self.assertEqual((y['account'], y['title'], y['archived']), (None, 'Mine', NOW - 60))
        self.assertEqual(self.browse(since=NOW), {})
        now = _opened[before:]
        self.assertTrue(now)
        self.assertFalse([f for f in now if f.endswith('auth.json')])  # in any folder, also the person's real one
        self.assertTrue(p.exists())

    def test_the_users_own_codex_is_left_out_unless_the_setting_is_on(self):
        from tests.helpers import fixture_symlink
        own, linked = self.home / '.codex', self.chome('personal') / 'archived_sessions'
        self.write(self.items_chat())
        self.write([meta(SID_Y, self.cwd), ev('user_message', message='Mine')], SID_Y, own, 'archived_sessions')
        with self.subTest(link='archived sessions'):
            fixture_symlink(own / 'archived_sessions', linked, target_is_directory=True)  # an account's folder can lead there too
        for on in (False, True, False):
            sb_options(self.sb, setup_own_codex=on)
            with self.subTest(on=on):
                self.assertEqual(set(self.browse()), {SID_X, SID_Y} if on else {SID_X})
                for verb in ('transcript', 'summary', 'report'):
                    r = self.rpc(verb, SID_Y, ok=on)
                    self.assertEqual('not found' in (r.get('error') or ''), not on)
        import options
        self.assertFalse(options.migrate({}, True)[0]['setup_own_codex'])  # an update never turns it on

    def test_of_the_own_codex_only_what_switchboard_ran_is_the_accounts(self):
        own = self.home / '.codex'
        own.mkdir()
        (own / 'signed-in-marker').write_text('')
        self.sb.codex_default_look(NOW)
        self.write([meta(SID_X, self.cwd), ev('user_message', message='Ours')], SID_X, own)
        self.write([meta(SID_Y, self.cwd), ev('user_message', message='Mine')], SID_Y, own)
        run = self.sb.codex_state() / 'runs' / f'{1:020x}.json'
        run.write_text(json.dumps({'run': f'{1:020x}', 'sid': SID_X, 'account': 'codex-default', 'cwd': self.cwd, 'created': NOW - 99, 'ended': NOW - 60, 'status': 'stopped'}))
        for gone in (False, True):
            if gone:  # its record goes after a month, and it is still known
                self.sb.codex_prune(NOW + self.sb.CODEX_KEEP_S + 1)
                self.assertFalse(run.exists())
            for on in (False, True):
                sb_options(self.sb, setup_own_codex=on)
                with self.subTest(gone=gone, on=on):
                    self.assertEqual({k: r['account'] for k, r in self.browse().items()},
                                     {SID_X: 'codex-default', **({SID_Y: None} if on else {})})
                    self.rpc('transcript', SID_X)
                    self.rpc('transcript', SID_Y, ok=on)
                    if on:
                        self.assertIn('codex resume', self.rpc('resume', SID_Y, ok=False)['error'])

    def test_two_folders_linked_to_one_place_stay_out_too(self):
        """~/.codex/sessions and an account's sessions can both be links to one synced folder."""
        from tests.helpers import fixture_symlink
        synced, own, acct = self.root / 'synced', self.home / '.codex', self.chome('personal')
        self.write([meta(SID_Y, self.cwd), ev('user_message', message='Mine')], SID_Y, synced, '2026/12/01')
        own.mkdir(exist_ok=True)
        fixture_symlink(synced, own / 'sessions', target_is_directory=True)
        fixture_symlink(synced, acct / 'sessions', target_is_directory=True)
        for on in (False, True, False):
            sb_options(self.sb, setup_own_codex=on)
            with self.subTest(on=on):
                self.assertEqual(set(self.browse()), {SID_Y} if on else set())
                for verb in ('transcript', 'summary', 'report'):
                    self.rpc(verb, SID_Y, ok=on)

    def test_an_account_whose_whole_folder_is_the_users_codex(self):
        """The account's folder is a link to ~/.codex or into it, or both are links to one other place."""
        from tests.helpers import fixture_symlink
        own, acct, third = self.home / '.codex', self.chome('personal'), self.root / 'third'
        acct.rename(third)  # with what makes it an account's folder
        for how in ('a link', 'both links', 'inside'):
            for p in (own, acct):
                if p.is_symlink():
                    p.unlink()
                elif p.exists():
                    p.rename(third)
            if how == 'both links':
                fixture_symlink(third, own, target_is_directory=True)
                fixture_symlink(third, acct, target_is_directory=True)
            elif how == 'a link':
                third.rename(own)
                fixture_symlink(own, acct, target_is_directory=True)
            else:
                (third / 'sessions').rename(self.root / 'kept')
                own.mkdir()
                third.rename(own / 'archived_sessions')
                (self.root / 'kept').rename(own / 'archived_sessions' / 'sessions')
                fixture_symlink(own / 'archived_sessions', acct, target_is_directory=True)
            self.write([meta(SID_Y, self.cwd), ev('user_message', message='Mine')], SID_Y, acct)
            for on in (False, True, False):
                sb_options(self.sb, setup_own_codex=on)
                with self.subTest(how=how, on=on):
                    self.assertEqual(set(self.browse()), {SID_Y} if on else set())
                    for verb in ('transcript', 'summary', 'report'):
                        self.rpc(verb, SID_Y, ok=on)

    def test_an_accounts_own_folder_is_read_when_the_users_codex_links_to_it(self):
        from tests.helpers import fixture_symlink
        self.write(self.items_chat())
        (self.home / '.codex').mkdir(exist_ok=True)
        fixture_symlink(self.chome('personal') / 'sessions', self.home / '.codex' / 'sessions', target_is_directory=True)
        self.assertEqual(set(self.browse()), {SID_X})

    def test_turned_off_nothing_about_them_is_kept_here(self):
        own = self.home / '.codex'
        self.write(self.items_chat())
        self.write([meta(SID_Y, self.cwd), ev('user_message', message='Marigold plans')], SID_Y, own)
        (own / 'session_index.jsonl').write_text(json.dumps({'id': SID_Y, 'thread_name': 'Marigold'}) + '\n')
        sb_options(self.sb, setup_own_codex=True)
        self.assertEqual(self.browse()[SID_Y]['title'], 'Marigold')
        sb_options(self.sb)
        state = self.sb.paths()['state']
        self.assertEqual([f.name for f in state.rglob('*') if f.is_file() and b'Marigold' in f.read_bytes()], [])
        self.assertIn(b'Fix the total', (state / 'browse.json').read_bytes(), 'the others are not read again')

    def test_a_cleared_name_stays_cleared(self):
        """Named with no run left, then resumed (the run takes the name along), then cleared."""
        self.write(self.items_chat())
        self.rpc('rename', name='Old name')
        runs = self.sb.codex_state() / 'runs'
        runs.mkdir(parents=True, exist_ok=True)
        for i in (1, 2):  # resumed twice
            (runs / f'{i:020x}.json').write_text(json.dumps(
                {'run': f'{i:020x}', 'sid': SID_X, 'name': 'Old name', 'account': 'personal', 'cwd': self.cwd, 'created': NOW + i, 'status': 'stopped'}))
        self.assertEqual(len(self.sb.codex_runs()), 2)
        self.rpc('rename', name='')
        self.assertEqual(self.browse()[SID_X]['title'], 'Fix the total')
        self.assertEqual(self.rpc('summary')['title'], 'Fix the total')

    def test_summary_and_report(self):
        self.write(self.items_chat())
        r = self.rpc('summary')
        self.assertEqual((r['title'], r['answer'], r['tokens'], r['model'], r['first']['text']), ('Fix the total', 'Done.', 12345, 'gpt-6-codex', 'Fix the total'))
        self.assertNotIn('cost', r)
        self.assertEqual(self.rpc('report')['text'], 'Done.')
        self.write([meta(SID_X, self.cwd), ev('user_message', message='hi')])
        self.assertNotIn('tokens', self.rpc('summary'))  # not counted: not said

    def test_a_chat_with_no_record_left_can_be_renamed_and_resumed(self):
        self.write(self.items_chat())
        self.rpc('rename', name='New name')
        self.assertEqual(self.browse()[SID_X]['title'], 'New name')
        got = []
        self.sb.codex_launch = lambda rec, *a, **k: got.append(rec) or {'ok': True}
        self.rpc('resume')
        self.assertEqual((got[0]['resume'], got[0]['account'], got[0]['cwd'], got[0]['name']), (SID_X, 'personal', self.cwd, 'New name'))
        self.write([meta(SID_Y, self.cwd), ev('user_message', message='Mine')], SID_Y, self.home / '.codex')
        sb_options(self.sb, setup_own_codex=True)
        for kw in ({}, {'fork': True}):  # never started on another account, or on Claude's
            self.assertIn('codex resume', self.rpc('resume', SID_Y, ok=False, **kw)['error'])
        self.assertEqual(len(got), 1)


class ServerSide(unittest.TestCase):
    def test_chats_a_computer_starts_to_list_are_asked_for_again(self):
        """The helper learns to read Codex's chats: older than the last ask, they came over only as ids."""
        from tests import test_v2_live as v
        t = v.BrowseServerTest('test_index_search_page_and_rename')
        t.setUp()
        try:
            row = lambda n, age, **kw: dict({'sid': v.sid(n), 'title': f'c{n}', 'mtime': NOW - age, 'last': NOW - age}, **kw)
            t.f.rows['desk'] = [row(1, 60)]
            t.app.fleet.poll()
            t.app.feat.browse.refresh('desk', force=True)
            t.f.rows['desk'].append(row(2, 9000, agent='codex', account='personal'))
            t.app.feat.browse.refresh('desk', force=True)
            t.app.feat.browse.refresh('desk', force=True)
            rows = {r['sid']: r for r in t.app.get('/api/browse', {})['rows']}
            self.assertEqual((rows[v.sid(2)]['agent'], rows[v.sid(2)]['account']), ('codex', 'personal'))
            self.assertEqual(t.app.feat.browse.idx['desk']['since'], NOW - 60)
        finally:
            t.tearDown()

    def test_turned_off_the_server_forgets_the_users_own_codex_chats(self):
        """Title, folder and first message go at once, also those of a computer that is away, and an answer that was
        on its way does not bring them back."""
        from tests import test_v2_live as v
        t = v.BrowseServerTest('test_index_search_page_and_rename')
        t.setUp()
        try:
            row = lambda n, title, **kw: dict({'sid': v.sid(n), 'title': title, 'cwd': '/w/garden', 'folder': 'garden', 'first_prompt': title,
                                               'mtime': NOW - 60 * n, 'last': NOW - 60 * n, 'started': NOW - 60 * n - 30}, **kw)
            t.app.post('/api/prefs', {'setup_own_codex': True})
            t.f.rows['desk'] = [row(1, 'Marigold plans', agent='codex', account=None), row(2, 'Fern plans', agent='codex', account='personal'), row(3, 'Marigold plans')]
            t.app.fleet.poll()
            browse = t.app.feat.browse
            for _ in range(2):  # twice: there is a .bak with them too
                browse.refresh('desk', force=True)
                t.f.rows['desk'].append(row(4 + _, 'More'))
            titles = lambda: {r['sid'] for r in t.app.get('/api/browse', {})['rows']}
            self.assertIn(v.sid(1), titles())
            self.assertIn(f'desk/{v.sid(1)}', t.app.feat.threads.chats)
            t.app.fleet.state['desk']['online'] = False
            t.app.post('/api/prefs', {'setup_own_codex': False})
            for late in (False, True):
                with self.subTest(late=late):
                    if late:  # a computer that has not heard of it yet
                        browse.refresh('desk', force=True)
                    self.assertEqual({v.sid(1), v.sid(2)} & titles(), {v.sid(2)})
                    self.assertNotIn(f'desk/{v.sid(1)}', t.app.feat.threads.chats)
                    self.assertIn(f'desk/{v.sid(3)}', t.app.feat.threads.chats)
                    for name in ('chats.json', 'chats.json.bak', 'browse_index.json', 'browse_index.json.bak'):
                        f = t.app.state_dir / name
                        self.assertNotIn(v.sid(1), json.dumps(json.loads(f.read_text())) if f.exists() else '', name)
            t.app.post('/api/prefs', {'setup_own_codex': True})
            browse.refresh('desk', force=True)
            browse.refresh('desk', force=True)
            self.assertIn(v.sid(1), titles(), 'on again: listed again')
        finally:
            t.tearDown()


if __name__ == '__main__':
    unittest.main()
