"""A chat's subagents: the list the apps draw as a tree, and one subagent's own text (agent: rpc_subagents)."""
import json, os, unittest
import unittest.mock
from pathlib import PurePosixPath, PureWindowsPath
from tests.helpers import entry, user
from tests.test_rpc import RpcBase

SID = '0a0a0a0a-1111-2222-3333-444444444444'
NOW = 1_800_000_000


def say(ts, text=None, stop='end_turn', call=None, tokens=None, **kw):
    c = [{'type': 'text', 'text': text}] if text else []
    if call:
        c.append(dict({'type': 'tool_use'}, **call))
    m = {'role': 'assistant', 'model': 'claude-x', 'stop_reason': stop, 'content': c}
    if tokens:
        m['usage'] = {'input_tokens': 1, 'cache_read_input_tokens': tokens - 11, 'output_tokens': 10}
    return entry('assistant', ts, message=m, isSidechain=True, **kw)


def ask(ts, text, **kw):
    return dict(user(ts, text), isSidechain=True, **kw)


def got(ts, tid, text='ok'):
    return entry('user', ts, isSidechain=True, message={'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': tid, 'content': text}]})


BASH = {'id': 't1', 'name': 'Bash', 'input': {'command': 'make'}}


def handback(ts, text, **kw):
    return [say(ts, stop='tool_use', call={'id': 'hb', 'name': 'SubagentHandback', 'input': {'message': text}}, **kw), got(ts, 'hb', 'delivered')]


class SubagentsTest(RpcBase):
    def setUp(self):
        super().setUp()
        self.agents, self.procs = [], {}
        self.sb.claude_procs = lambda: self.procs
        self.chat([user('2026-10-01T00:00:00Z', 'Go')])

    def chat(self, rows):
        p = self.cdir / 'projects' / 'p1' / f'{SID}.jsonl'
        p.write_text(''.join(json.dumps(r) + '\n' for r in rows))
        return p

    def agent(self, ident, rows, age=3600, sub='', **meta):
        d = self.cdir / 'projects' / 'p1' / SID / 'subagents' / sub
        d.mkdir(parents=True, exist_ok=True)
        f = d / f'agent-{ident}.jsonl'
        f.write_text(''.join(json.dumps(r) + '\n' for r in rows))
        if meta:
            (d / f'agent-{ident}.meta.json').write_text(json.dumps(meta))
        os.utime(f, (NOW - age, NOW - age))
        return f

    def list(self):
        r = self.sb.rpc({'verb': 'subagents', 'sid': SID}, NOW, agents=self.agents)
        self.assertTrue(r['ok'], r)
        return r

    def rows(self):
        return {a['id']: a for a in self.list()['agents']}

    def test_a_chat_without_any(self):
        r = self.list()
        self.assertEqual((r['agents'], r['more']), ([], 0))
        self.assertEqual(r['counts'], {'running': 0, 'finished': 0, 'failed': 0, 'stopped': 0})
        self.assertIn('subagents', self.sb.AGENT_FEATURES)
        self.assertFalse(self.sb.rpc({'verb': 'subagents', 'sid': '9' * 8 + SID[8:]}, NOW, agents=[])['ok'])

    def test_a_finished_one_says_what_it_was_asked_and_what_it_found(self):
        self.agent('a1', [ask('2026-10-01T00:00:01Z', '<system-reminder>x</system-reminder>Read the logs'),
                          say('2026-10-01T00:00:05Z', stop='tool_use', call=BASH), got('2026-10-01T00:00:09Z', 't1')]
                   + handback('2026-10-01T00:01:01Z', 'Two errors.', tokens=5000),
                   description='Logs', agentType='Explore', toolUseId='toolu_1', finished=True)
        a = self.rows()['a1']
        self.assertEqual((a['name'], a['type'], a['asked'], a['tool'], a['parent'], a['group']),
                         ('Logs', 'Explore', 'Read the logs', 'toolu_1', None, None))
        self.assertEqual((a['state'], a['result'], a['tokens'], a['elapsed'], a['model']), ('finished', 'Two errors.', 5000, 60, 'claude-x'))
        self.assertNotIn('result_cut', a)

    def test_each_way_to_end_is_its_own_state(self):
        t = '2026-10-01T00:00:0%dZ'
        start = [ask(t % 1, 'Build it')]
        self.agent('done', start + [say(t % 2, 'Built.')])  # an older Claude Code: no meta file
        self.agent('fail', start + [say(t % 2, 'API Error: 529', stop='stop_sequence', isApiErrorMessage=True)], finished=True)
        self.agent('stop', start + [ask(t % 2, '[Request interrupted by user]')])
        self.agent('gone', start + [say(t % 2, stop='tool_use', call=BASH)])
        self.agent('run', start + [say(t % 2, stop='tool_use', call=BASH)], age=5)
        r = self.rows()
        self.assertEqual({k: v['state'] for k, v in r.items()},
                         {'done': 'finished', 'fail': 'failed', 'stop': 'stopped', 'gone': 'stopped', 'run': 'running'})
        self.assertEqual(r['done']['result'], 'Built.')
        self.assertEqual(r['fail']['error'], 'API Error: 529')
        self.assertNotIn('result', r['fail'])
        self.assertEqual(r['done']['name'], 'Build it')
        self.assertIsNone(r['run']['ended'])
        self.assertEqual(self.list()['counts'], {'running': 1, 'finished': 1, 'failed': 1, 'stopped': 2})

    def test_a_quiet_one_runs_as_long_as_its_chats_process(self):
        self.agent('q', [ask('2026-10-01T00:00:01Z', 'Build it'), say('2026-10-01T00:00:02Z', stop='tool_use', call=BASH)])
        self.agents = [{'sessionId': SID, 'kind': 'background', 'status': 'busy', 'pid': 500, 'id': 'aaaaaaaa'}]
        self.procs = {500: {'ppid': 1, 'name': 'claude', 'age': 7200}}
        self.assertEqual(self.rows()['q']['state'], 'running')
        note = '<task-notification>\n<task-id>q</task-id>\n<status>killed</status>\n</task-notification>'
        self.chat([user('2026-10-01T00:00:00Z', 'Go'), user('2026-10-01T00:00:09Z', note)])
        self.assertEqual(self.rows()['q']['state'], 'stopped')

    def test_agents_of_agents_and_workflows_make_a_tree(self):
        done = [ask('2026-10-01T00:00:01Z', 'x'), say('2026-10-01T00:00:02Z', 'y')]
        self.agent('a1', done, description='Lead')
        self.agent('a2', done, description='Helper', parentAgentId='a1')
        self.agent('a3', done, description='Orphan', parentAgentId='zz')
        self.agent('w1', done, sub='workflows/wf_9', description='Step')
        r = self.rows()
        self.assertEqual({k: (v['parent'], v['group']) for k, v in r.items()},
                         {'a1': (None, None), 'a2': ('a1', None), 'a3': (None, None), 'w1': (None, 'wf_9')})

    def test_the_workflow_is_read_from_the_folder_on_any_system(self):
        g = self.sb._agent_group
        self.assertEqual(g(PureWindowsPath(r'C:\w\.claude\projects\p\s\subagents\workflows\wf_1\agent-a.jsonl')), 'wf_1')
        self.assertEqual(g(PurePosixPath('/w/.claude/projects/p/s/subagents/workflows/wf_1/inner/agent-a.jsonl')), 'wf_1')
        self.assertEqual(g(PurePosixPath('/w/subagents/p/s/subagents/workflows/wf_1/agent-a.jsonl')), 'wf_1')
        self.assertIsNone(g(PureWindowsPath(r'C:\w\.claude\projects\p\s\subagents\agent-a.jsonl')))

    def test_a_long_result_is_cut_in_the_list_and_whole_in_its_text(self):
        long = 'word ' * 40_000  # longer than the first look at the end of the file
        self.agent('a1', [ask('2026-10-01T00:00:01Z', 'x')] + handback('2026-10-01T00:00:02Z', 'Short. ' + long[:5000]))
        self.agent('a2', [ask('2026-10-01T00:00:01Z', 'x')] + handback('2026-10-01T00:00:02Z', long))
        r = self.rows()
        self.assertEqual((len(r['a1']['result']), r['a1']['result_cut'], r['a2']['state']), (600, True, 'finished'))
        self.assertTrue(r['a2']['result'].startswith('word word'))
        t = self.sb.rpc({'verb': 'transcript', 'sid': SID, 'subagent': 'a1'}, NOW, agents=[])
        self.assertEqual(t['items'][-1]['text'], ('Short. ' + long[:5000]).strip())

    def test_one_can_be_opened_and_read(self):
        self.agent('a1', [ask('2026-10-01T00:00:01Z', 'Read the logs', origin={'kind': 'agent'}), say('2026-10-01T00:00:02Z', 'Looking.', stop='tool_use', call=BASH),
                          got('2026-10-01T00:00:03Z', 't1')] + handback('2026-10-01T00:00:04Z', 'Two errors.'), sub='workflows/wf_9')
        t = self.sb.rpc({'verb': 'transcript', 'sid': SID, 'subagent': 'a1'}, NOW, agents=[])
        self.assertEqual([i['k'] for i in t['items']], ['user', 'text', 'tool', 'result', 'text'])
        self.assertEqual((t['items'][0]['text'], t['items'][-1]['text'], t['subagent'], t['working']), ('Read the logs', 'Two errors.', 'a1', False))
        for bad in ('../../x', 'nope', 5, ''):
            self.assertFalse(self.sb.rpc({'verb': 'transcript', 'sid': SID, 'subagent': bad}, NOW, agents=[])['ok'], bad)

    def test_one_that_ends_in_a_very_long_line_does_not_open_empty(self):
        big, read = 'S' * (self.sb.CHAT_WINDOW * 3), lambda **kw: self.sb.rpc(dict({'verb': 'transcript', 'sid': SID, 'subagent': 'a1'}, **kw), NOW, agents=[])
        start = [ask('2026-10-01T00:00:01Z', 'Read the logs'), say('2026-10-01T00:00:02Z', stop='tool_use', call=BASH)]
        f = self.agent('a1', start + [got('2026-10-01T00:00:03Z', 't1', big)])
        t = read()
        self.assertEqual(([i['k'] for i in t['items']], t['working']), (['user', 'tool', 'result'], True))
        self.assertLess(len(json.dumps(t)), 100_000)
        f = self.agent('a1', start + [got('2026-10-01T00:00:03Z', 't1')] + handback('2026-10-01T00:00:04Z', 'Two errors.')[:1]
                       + [got('2026-10-01T00:00:05Z', 'hb', big)])  # the call and its answer are read in different windows
        t = read()
        self.assertEqual(([i['k'] for i in t['items']], t['items'][-1]['text'], t['working']), (['user', 'tool', 'result', 'text'], 'Two errors.', False))
        with open(f, 'a') as fh:
            fh.write(json.dumps(ask('2026-10-01T00:00:06Z', 'And the rest?')) + '\n')
        t = read(after=t['end'])
        self.assertEqual(([i['text'] for i in t['items']], t['working'], t['subagent']), (['And the rest?'], True, 'a1'))
        self.assertNotIn('working', read(after=t['end']), 'nothing new says nothing')

    def test_the_chat_itself_reads_as_before(self):
        self.chat([user('2026-10-01T00:00:00Z', 'Go'), ask('2026-10-01T00:00:01Z', 'inside')])
        t = self.sb.rpc({'verb': 'transcript', 'sid': SID}, NOW, agents=[])
        self.assertEqual([i['text'] for i in t['items']], ['Go'])

    def test_none_of_them_is_a_chat_on_the_board(self):
        self.transcript(SID, str(self.root / 'proj'), NOW - 60)
        self.agent('a1', [ask('2026-10-01T00:00:01Z', 'x'), say('2026-10-01T00:00:02Z', 'y')], age=30)
        self.agent('w1', [ask('2026-10-01T00:00:01Z', 'x'), say('2026-10-01T00:00:02Z', 'y')], age=30, sub='workflows/wf_9')
        self.assertEqual([s['sid'] for s in self.sb.list_sessions(NOW, [])], [SID])

    def test_a_hundred_of_them_are_read_from_their_ends_only(self):
        filler = [got('2026-10-01T00:00:02Z', 't0', 'x' * 1000) for _ in range(300)]
        rows = [ask('2026-10-01T00:00:01Z', 'x')] + filler + handback('2026-10-01T00:00:03Z', 'ok', tokens=99)
        for i in range(100):
            self.agent(f'a{i}', rows)
        real, sizes = self.sb._tail_lines, []
        with unittest.mock.patch.object(self.sb, '_tail_lines', lambda p, size=self.sb.TAIL_BYTES: sizes.append(size) or real(p, size)):
            r = self.list()
        self.assertEqual((len(r['agents']), r['counts']['finished']), (100, 100))
        self.assertEqual((sizes.count(self.sb.TAIL_READ), len(sizes)), (100, 101))  # and the chat's own end, once


if __name__ == '__main__':
    unittest.main()
