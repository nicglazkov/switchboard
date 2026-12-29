"""Relaunch, stop, move and start fresh never cut off a chat's own work without asking: subagents, background
commands, a reply mid-way, results that have not reached the chat yet (2026-10-12)."""
import json, os, sys, tempfile, threading, time, unittest
import unittest.mock
from pathlib import Path
from tempfile import mkdtemp
from tests.helpers import fresh_sb, sb_options, until, user, assistant, entry, write_transcript

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, server  # noqa: E402

SID = 'aaaaaaaa-1111-2222-3333-444444444444'
NOW = 1_800_000_000


class BusyReportTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.sb = fresh_sb(self.tmp)
        self.claude = 'claude.exe' if self.sb.IS_WIN else 'claude'  # the name of its process
        os.environ['SB_CLAUDE_DIR'] = str(Path(self.tmp) / 'claude')
        self.now = time.time()
        self.t = self.chat([user('2026-10-10T01:00:00Z', 'Run the agents.'),
                            dict(assistant('2026-10-10T01:00:05Z', 'Done.'), message={'role': 'assistant', 'content': [], 'stop_reason': 'end_turn'})])
        self.age(self.t, 3600)

    def tearDown(self):
        os.environ.pop('SB_CLAUDE_DIR', None)

    def chat(self, rows):
        return write_transcript(self.tmp, rows)

    def age(self, f, s):
        os.utime(f, (self.now - s, self.now - s))

    def sub(self, ident, age, desc=None):
        d = Path(self.tmp) / 'claude' / 'projects' / '-w' / SID / 'subagents'
        d.mkdir(parents=True, exist_ok=True)
        f = d / f'agent-{ident}.jsonl'
        f.write_text(json.dumps(user('2026-10-10T01:00:01Z', 'Look through the logs for errors')) + '\n')
        if desc:
            (d / f'agent-{ident}.meta.json').write_text(json.dumps({'description': desc}))
        self.age(f, age)
        return f

    def task(self, ident, age):
        d = Path(tempfile.gettempdir()) / 'claude-test-busy' / '-w' / SID / 'tasks'
        d.mkdir(parents=True, exist_ok=True)
        self.addCleanup(lambda: [p.unlink() for p in d.iterdir()])
        f = d / f'{ident}.output'
        f.write_text('building\n')
        self.age(f, age)
        return f

    def report(self, agents=(), procs=None):
        return self.sb.busy_report(SID, self.now, list(agents), procs, transcript=self.t)

    def test_a_background_jobs_commands_count_as_its_work(self):
        # Claude Code keeps a background session's command output under its job id (<bg_id>-...), not the session id
        d = Path(tempfile.gettempdir()) / 'claude-test-busy' / '-w' / 'c0ffee00-1111-4111-8111-111111111111' / 'tasks'
        d.mkdir(parents=True, exist_ok=True)
        self.addCleanup(lambda: [p.unlink() for p in d.iterdir()])
        f = d / 'b1.output'
        f.write_text('serving\n')
        self.age(f, 30)
        self.assertEqual(self.sb.children_active_ts(SID), 0)
        self.assertAlmostEqual(self.sb.children_active_ts(SID, 'c0ffee00'), self.now - 30, delta=2)
        self.assertEqual(self.sb.children_active_ts(SID, '../x'), 0)

    def job_task(self, ident, age):
        d = Path(tempfile.gettempdir()) / 'claude-test-busy' / '-w' / 'c0ffee01-1111-4111-8111-111111111111' / 'tasks'
        d.mkdir(parents=True, exist_ok=True)
        self.addCleanup(lambda: [p.unlink() for p in d.iterdir()])
        (d / f'{ident}.output').write_text('building\n')
        self.age(d / f'{ident}.output', age)

    def test_the_report_counts_what_a_background_chat_has_under_its_job(self):
        job = [{'sessionId': SID, 'id': 'c0ffee01', 'kind': 'background', 'status': 'idle'}]
        self.job_task('b1', 5)
        self.assertEqual(self.report(job)['commands'], ['background command'])  # writing, and no process list
        self.job_task('b1', 1800)  # finished half an hour after the chat last wrote anything
        with open(self.t, 'a') as f:
            f.write(json.dumps(entry('system', '2026-10-10T01:00:06Z', content='Command running with ID: b1')) + '\n')
        self.age(self.t, 3600)
        self.assertEqual(self.report(job)['pending'], ['background command'])

    def test_same_output_id_in_two_job_folders_keeps_the_first_match(self):
        base = Path(self.tmp) / 'tasks-root'
        dirs = [base / 'c0ffee01-z', base / 'c0ffee01-a']
        for d, age in zip(dirs, (5, 7200)):
            path = d / 'tasks' / 'b1.output'
            path.parent.mkdir(parents=True)
            path.write_text('working')
            self.age(path, age)
        job = [dict(sessionId=SID, id='c0ffee01', kind='background', status='idle')]
        roots = ([], [(base, *self.sb._task_index(dirs))])
        with unittest.mock.patch.object(self.sb, '_task_roots', return_value=roots):
            self.assertEqual(self.report(job)['commands'], ['background command'])

    def test_the_folders_are_listed_once_for_many_chats(self):
        # 2026-11-25: a temp folder with 109,000 entries was read twice per chat, 11 to 15 s for a list of 16
        self.sub('a1', 30)
        self.task('b1', 20)
        self.sb._task_roots_at = None
        real, seen = os.scandir, []

        def counting(p='.'):
            seen.append(str(p))
            return real(p)
        with unittest.mock.patch.object(self.sb.os, 'scandir', counting):
            first = self.sb.children_active_ts(SID)
            for i in range(20):
                self.sb.children_active_ts(f'{i:08x}-1111-4111-8111-111111111111', f'{i:08x}')
        self.assertAlmostEqual(first, self.now - 20, delta=2)
        self.assertEqual(seen.count(tempfile.gettempdir()), 1)
        self.assertEqual(seen.count(str(Path(self.tmp) / 'claude' / 'projects')), 1)

    def test_a_folder_made_after_the_list_was_kept_is_found_once_it_is_listed_again(self):
        self.sb._task_roots_at = None
        self.assertEqual(self.sb.children_active_ts(SID), 0)
        self.sub('a1', 30)
        self.sb._task_roots_at = None  # as after TASK_ROOTS_KEEP seconds
        self.assertAlmostEqual(self.sb.children_active_ts(SID), self.now - 30, delta=2)

    def test_a_quiet_chat_is_not_busy(self):
        self.sub('old1', 7200)
        r = self.report()
        self.assertFalse(r['live'])
        self.assertEqual(r['summary'], '')

    def test_running_subagents_and_commands_are_counted_and_named(self):
        self.sub('a1', 10, desc='Research PPF shops')
        self.sub('a2', 30)
        self.task('b7', 5)
        r = self.report()
        self.assertTrue(r['live'])
        self.assertEqual(sorted(r['subagents']), ['Look through the logs for errors', 'Research PPF shops'])
        self.assertEqual(r['commands'], ['background command'])
        self.assertEqual(r['summary'], '2 subagents and 1 background command are still running.')

    def test_a_subagents_task_output_is_not_counted_twice(self):
        self.sub('a1', 10)
        self.task('a1', 10)
        r = self.report()
        self.assertEqual((len(r['subagents']), r['commands']), (1, []))
        self.assertEqual(r['summary'], '1 subagent is still running.')

    def nested(self, ident, age, rows=None, run='wf_1a2b', **meta):
        d = Path(self.tmp) / 'claude' / 'projects' / '-w' / SID / 'subagents'
        d = d / 'workflows' / run if run else d
        d.mkdir(parents=True, exist_ok=True)
        f = d / f'agent-{ident}.jsonl'
        f.write_text(''.join(json.dumps(r) + '\n' for r in rows or [user('2026-10-10T01:00:01Z', 'Check one file')]))
        m = d / f'agent-{ident}.meta.json'
        m.write_text(json.dumps(dict({'description': 'Check ' + ident}, **meta)))
        self.age(m, age)
        self.age(f, age)
        return f

    def test_a_workflows_agents_count_as_running(self):  # issue 162: only the first folder was read
        self.nested('b1', 20)
        self.nested('b2', 20, run='wf_1a2b/inner/deep')
        journal = Path(self.tmp) / 'claude' / 'projects' / '-w' / SID / 'subagents' / 'workflows' / 'wf_1a2b' / 'journal.jsonl'
        journal.write_text('{}\n')
        self.age(journal, 10)
        r = self.report()
        self.assertEqual(sorted(r['subagents']), ['Check b1', 'Check b2'], 'the journal is not an agent')
        self.assertEqual(r['summary'], '2 subagents are still running.')
        self.assertAlmostEqual(self.sb.children_active_ts(SID), self.now - 10, delta=2)

    def test_a_subagent_in_a_long_call_is_still_running(self):
        # nothing is written while a long command runs, and the chat looked idle after 90 seconds
        call = [user('2026-10-10T01:00:01Z', 'Build it'),
                dict(assistant('2026-10-10T01:00:02Z'), message={'role': 'assistant', 'stop_reason': 'tool_use', 'content': [
                    {'type': 'tool_use', 'id': 't1', 'name': 'Bash', 'input': {'command': 'make'}}]})]
        agents = [{'sessionId': SID, 'kind': 'background', 'status': 'idle', 'pid': 500}]
        up = lambda age: {500: {'ppid': 1, 'name': self.claude, 'age': age}}
        f = self.nested('c1', 3 * 3600, call, run=None)
        self.assertEqual(self.report(agents, up(9 * 3600))['subagents'], ['Check c1'])
        self.assertEqual(self.report(agents, up(3600))['subagents'], [], 'an earlier process wrote it')
        self.assertEqual(self.report()['subagents'], [], 'the chat has no process')
        self.nested('c1', 3 * 3600, call, run=None, finished=True)
        self.assertEqual(self.report(agents, up(9 * 3600))['subagents'], [])
        self.nested('c1', 3 * 3600, call + [user('2026-10-10T01:00:03Z', '[Request interrupted by user]')], run=None)
        self.assertEqual(self.report(agents, up(9 * 3600))['subagents'], [])
        self.nested('c1', 7 * 3600, call, run=None)
        self.assertEqual(self.report(agents, up(9 * 3600))['subagents'], [], 'nothing for hours: not waited for')
        self.assertTrue(f.exists())

    def test_the_result_of_an_agents_own_agent_is_not_waited_for(self):
        self.nested('d1', 600, run=None, parentAgentId='a0', finished=True)
        self.nested('d2', 600, finished=True)
        self.assertEqual(self.report()['pending'], [], 'it goes to the agent that asked, never to the chat')

    def test_shells_under_the_chats_process_are_background_commands(self):
        agents = [{'sessionId': SID, 'kind': 'background', 'status': 'idle', 'pid': 500}]
        procs = {501: {'ppid': 500, 'name': '/bin/zsh'}, 502: {'ppid': 500, 'name': 'node'},  # node: an MCP server
                 503: {'ppid': 1, 'name': 'bash'}}
        r = self.report(agents, procs)
        self.assertEqual(r['commands'], ['background command'])

    def test_a_dev_server_left_running_is_not_a_reply_and_is_called_lasting(self):
        # 2026-12-01: Claude Code says busy for as long as a chat's background shells run, though its turn is over.
        # That read as "Claude is still replying", so a Start fresh that waited for the reply never went.
        agents = [{'sessionId': SID, 'kind': 'background', 'status': 'busy', 'pid': 500}]
        procs = {501: {'ppid': 500, 'name': '/bin/zsh', 'age': 3 * 3600}, 502: {'ppid': 500, 'name': 'node', 'age': 9 * 3600}}
        r = self.report(agents, procs)
        self.assertFalse(r['replying'])
        self.assertTrue(r['live'], 'a stop or a relaunch would still end it, so they still ask')
        self.assertEqual((r['commands'], r['lasting']), (['background command'], ['background command']))
        self.assertEqual(r['summary'], '1 background command has been running for 3 hours.')

    def test_a_command_started_a_moment_ago_is_not_one_that_stays_up(self):
        agents = [{'sessionId': SID, 'kind': 'background', 'status': 'busy', 'pid': 500}]
        r = self.report(agents, {501: {'ppid': 500, 'name': 'bash', 'age': 120}})
        self.assertEqual((r['replying'], r['commands'], r['lasting']), (False, ['background command'], []))
        self.assertEqual(r['summary'], '1 background command is still running.')
        both = {501: {'ppid': 500, 'name': 'bash', 'age': 120}, 502: {'ppid': 500, 'name': 'zsh', 'age': 7200}}
        r = self.report(agents, both)
        self.assertEqual((len(r['commands']), len(r['lasting'])), (2, 1))
        self.assertEqual(r['summary'], '2 background commands are still running.')
        r = self.report(agents, {501: {'ppid': 500, 'name': 'cmd.exe', 'age': 0}})  # Windows does not say how long
        self.assertEqual(r['lasting'], [])

    def test_a_long_command_is_waited_for_when_the_turn_only_just_ended(self):
        # a 40 minute build Claude said it will report on a minute ago is not a dev server: its result is still wanted
        agents = [{'sessionId': SID, 'kind': 'background', 'status': 'busy', 'pid': 500}]
        os.utime(self.t, (self.now - 60,) * 2)
        r = self.report(agents, {501: {'ppid': 500, 'name': 'zsh', 'age': 40 * 60}})
        self.assertEqual((r['commands'], r['lasting']), (['background command'], []))

    def test_no_command_is_lasting_while_claude_is_still_at_work(self):
        self.t = self.chat([user('2026-10-10T01:00:00Z', 'Fix it'),
                            dict(assistant('2026-10-10T01:00:05Z'), message={'role': 'assistant', 'content': [], 'stop_reason': 'tool_use'})])
        agents = [{'sessionId': SID, 'kind': 'background', 'status': 'busy', 'pid': 500}]
        r = self.report(agents, {501: {'ppid': 500, 'name': 'zsh', 'age': 7200}})
        self.assertEqual((r['replying'], r['lasting']), (True, []))
        self.assertEqual(r['summary'], '1 background command is still running, and Claude is still replying.')

    def test_busy_with_nothing_else_running_is_still_a_reply(self):
        agents = [{'sessionId': SID, 'kind': 'background', 'status': 'busy', 'pid': 500}]
        self.assertTrue(self.report(agents, {502: {'ppid': 500, 'name': 'node', 'age': 9}})['replying'])
        self.assertTrue(self.report(agents)['replying'])

    def test_a_reply_in_progress(self):
        self.t = self.chat([user('2026-10-10T01:00:00Z', 'Fix it'),
                            dict(assistant('2026-10-10T01:00:05Z'), message={'role': 'assistant', 'content': [], 'stop_reason': 'tool_use'})])
        self.assertTrue(self.report()['replying'])
        self.assertEqual(self.report()['summary'], 'Claude is still replying.')
        self.age(self.t, 3600)  # an unfinished turn nobody has touched for an hour is a dead one
        self.assertFalse(self.report()['live'])
        busy = [{'sessionId': SID, 'kind': 'background', 'status': 'busy'}]
        self.assertTrue(self.report(busy)['replying'])

    def test_an_interrupted_turn_or_slash_command_is_not_a_reply(self):
        for text in ('[Request interrupted by user]', '<command-name>/model</command-name>'):
            self.t = self.chat([user('2026-10-10T01:00:00Z', text)])
            self.assertFalse(self.report()['replying'], text)
        self.t = self.chat([user('2026-10-10T01:00:00Z', 'Fix it')])
        self.assertTrue(self.report()['replying'])

    def test_a_finished_result_that_never_reached_the_chat_is_pending(self):
        f = self.sub('a9', 600, desc='Audit the hub')  # finished 10 min ago; the chat last wrote an hour ago
        r = self.report()
        self.assertEqual(r['pending'], ['Audit the hub'])
        self.assertEqual(r['summary'], '1 finished result has not reached the chat yet.')
        rows = [user('2026-10-10T01:00:00Z', 'go'),
                entry('user', '2026-10-10T02:00:00Z', message={'role': 'user', 'content': '<task-notification>\n<task-id>a9</task-id>\n<status>completed</status>'}),
                dict(assistant('2026-10-10T02:00:05Z', 'Read it.'), message={'role': 'assistant', 'content': [], 'stop_reason': 'end_turn'})]
        self.t = self.chat(rows)
        self.age(self.t, 3600)
        self.assertEqual(self.report()['pending'], [])  # delivered
        self.age(f, 7200)
        self.assertEqual(self.report()['pending'], [])  # finished before the chat's last write: it got the result

    def test_output_of_a_command_that_was_never_in_the_background_is_not_pending(self):
        # 2026-11-09, on a Windows PC: a foreground PowerShell call opened Chrome, Chrome kept writing USB errors to the call's
        # output file, and a relaunch waited on a "finished result" that no notification would ever bring
        self.task('b9cvebiye', 600)
        self.assertEqual(self.report()['pending'], [])
        self.t = self.chat([user('2026-10-10T01:00:00Z', 'go'),
                            entry('user', '2026-10-10T01:00:02Z', message={'role': 'user', 'content': [
                                {'type': 'tool_result', 'tool_use_id': 't1', 'content': 'Command running in background with ID: b9cvebiye.'}]}),
                            dict(assistant('2026-10-10T01:00:05Z', 'Started.'), message={'role': 'assistant', 'content': [], 'stop_reason': 'end_turn'})])
        self.age(self.t, 3600)
        self.assertEqual(self.report()['pending'], ['background command'], 'a real background command still counts')

    def test_summary_wording(self):
        s = self.sb.busy_summary
        self.assertEqual(s(['x'], [], True, []), '1 subagent is still running, and Claude is still replying.')
        self.assertEqual(s([], ['c', 'c'], False, ['p', 'q']),
                         '2 background commands are still running, and 2 finished results have not reached the chat yet.')
        self.assertEqual(s(['x'], ['c'], True, ['p']), '1 subagent and 1 background command are still running, Claude is '
                         'still replying, and 1 finished result has not reached the chat yet.')
        for t in (s(['x'], ['c'], True, ['p']),):
            self.assertNotIn('\u2014', t)

    def test_a_hook_or_the_status_line_is_no_command(self):  # (#732)
        chat = {'ppid': 1, 'name': self.claude, 'age': 600}
        shell = lambda age: {'ppid': 50, 'name': 'sh', 'age': age}
        looks = []
        self.sb.claude_procs = lambda: looks.pop(0)
        self.sb.time = unittest.mock.Mock(wraps=time, sleep=lambda s: None)
        self.sb.find_session = lambda sid: (self.t, {})
        ask = lambda *procs: (looks.extend({**p, 50: chat} for p in procs),
                              self.sb.rpc({'verb': 'busy', 'sid': SID}, self.now, agents=[{'sessionId': SID, 'pid': 50, 'status': 'idle'}]))[1]
        self.assertFalse(ask({61: shell(0)}, {62: shell(0)})['live'], 'one ended, the next only began')
        self.assertFalse(ask({61: shell(0)}, {61: shell(0)}, {61: shell(1)}, {})['live'], 'a slow one')
        r = ask({61: shell(0)}, *[{61: shell(1)}] * 4)
        self.assertEqual(r['summary'], '1 background command is still running.')
        self.assertTrue(ask({61: shell(60)})['live'], 'an older one needs no second look')
        self.assertEqual(looks, [])

    def test_a_second_look_that_fails_changes_nothing(self):  # (#732)
        chat = {'ppid': 1, 'name': self.claude, 'age': 7200}
        first = {50: chat, 60: {'ppid': 50, 'name': 'sh', 'age': 3600}, 61: {'ppid': 50, 'name': 'sh', 'age': 0}}
        good = {50: chat, 60: first[60]}
        row = {'sessionId': SID, 'pid': 50, 'status': 'idle'}
        self.sb.time = unittest.mock.Mock(wraps=time, sleep=lambda s: None)
        self.sb.find_session = lambda sid: (self.t, {})
        for procs, agents, n in ((good, [row], 1), (good, self.sb._NoAgents(), 2), ({}, [row], 2), (good, [], 2),
                                 (good, [dict(row, pid=51)], 2), ({60: first[60]}, [row], 2)):
            looks, lists = [first, procs], [[row], agents]
            self.sb.claude_procs = lambda: looks.pop(0)
            self.sb.claude_agents = lambda: lists.pop(0)
            r = self.sb.rpc({'verb': 'busy', 'sid': SID}, self.now)
            self.assertEqual((r['live'], len(r['commands'])), (True, n), (procs, agents))
            self.assertEqual((looks, lists), ([], []))

    def test_the_busy_verb(self):
        self.sub('a1', 10)
        r = self.sb.rpc({'verb': 'busy', 'sid': SID}, self.now, agents=[])
        self.assertTrue(r['ok'])
        self.assertEqual(r['subagents'], ['Look through the logs for errors'])

    def test_it_says_the_chats_own_status(self):
        # a chat stopped at a prompt has nothing live in it, and is not finished either
        ask = lambda agents: self.sb.rpc({'verb': 'busy', 'sid': SID}, self.now, agents=agents)
        r = ask([{'sessionId': SID, 'kind': 'background', 'pid': 7, 'status': 'waiting', 'state': 'blocked'}])
        self.assertEqual((r['live'], r['status'], r['state']), (False, 'waiting', 'blocked'))
        self.assertEqual(ask([])['status'], 'stopped')
        self.assertNotIn('status', ask(self.sb._NoAgents()), 'Claude Code did not answer: nobody knows')


class StopIfIdleTest(unittest.TestCase):
    """The stop nobody asked for ("Stop idle chats"): the chat's own machine goes through with it only when nothing
    at all would be cut off at that moment."""

    chat, age, sub, tearDown = BusyReportTest.chat, BusyReportTest.age, BusyReportTest.sub, BusyReportTest.tearDown

    def setUp(self):
        BusyReportTest.setUp(self)
        d = Path(self.tmp) / 'claude' / 'projects' / '-w'
        d.mkdir(parents=True, exist_ok=True)
        self.t = str(d / f'{SID}.jsonl')
        self.rows = [user('2026-10-10T01:00:00Z', 'Run the agents.'),
                     dict(assistant('2026-10-10T01:00:05Z', 'Done.'), message={'role': 'assistant', 'content': [], 'stop_reason': 'end_turn'})]
        self.write(self.rows)
        self.stopped, self.procs = [], {500: {'ppid': 1, 'name': self.claude, 'age': 9 * 3600}}
        self.args = {500: ['claude', '--bg-worker']}  # what each process was started as
        self.sb.stop_bg = lambda bg: self.stopped.append(bg)
        self.sb.claude_procs = lambda: self.procs
        self.sb._cmdlines = lambda pids, loose=None: {p: a for p, a in self.args.items() if p in set(pids)}

    def write(self, rows):
        with open(self.t, 'w') as f:
            for r in rows:
                f.write(json.dumps(r, separators=(',', ':')) + '\n')
        self.age(self.t, 3600)

    def stop(self, status='idle', idle_s=1800, **kw):
        agents = [dict({'sessionId': SID, 'kind': 'background', 'status': status, 'pid': 500, 'id': 'aaaaaaaa'}, **kw)]
        req = {'verb': 'stop', 'sid': SID, 'if_idle': True}
        return self.sb.rpc(dict(req, idle_s=idle_s) if idle_s is not None else req, self.now, agents=agents)

    def tool(self, name, ts='2026-10-10T01:00:03Z'):
        return dict(assistant(ts), message={'role': 'assistant', 'stop_reason': 'tool_use',
                                            'content': [{'type': 'tool_use', 'id': 'tu1', 'name': name, 'input': {'cron': '0 9 * * *'}}]})

    def test_a_quiet_chat_stops(self):
        self.assertEqual(self.stop(), {'ok': True})
        self.assertEqual(self.stopped, ['aaaaaaaa'])
        self.assertIn('stop_if_idle', self.sb.AGENT_FEATURES)

    def test_anything_running_keeps_it(self):
        cases = [('busy', lambda: None, 'not idle'), ('waiting', lambda: None, 'not idle'),
                 ('idle', lambda: self.sub('a1', 10), 'subagent'),
                 ('idle', lambda: self.procs.update({501: {'ppid': 500, 'name': '/bin/zsh'}}), 'background command')]
        self.assertTrue(self.stop()['ok'])
        self.stopped.clear()
        for status, setup, word in cases:
            setup()
            r = self.stop(status)
            self.assertFalse(r['ok'], word)
            self.assertIn(word, r['error'])
        self.assertEqual(self.stopped, [])

    def test_a_workflow_keeps_it(self):
        d = Path(self.tmp) / 'claude' / 'projects' / '-w' / SID / 'subagents' / 'workflows' / 'wf_1'
        d.mkdir(parents=True)
        f = d / 'agent-w1.jsonl'
        f.write_text(json.dumps(user('2026-10-10T01:00:01Z', 'Check one file')) + '\n')
        for age in (10, 3 * 3600):  # writing, and three hours into one long call
            self.age(f, age)
            r = self.stop()
            self.assertEqual((r['ok'], r['error']), (False, '1 subagent is still running.'), age)
        self.assertEqual(self.stopped, [])

    def test_cleanup_keeps_a_schedule_without_its_final_newline(self):
        self.write(self.rows)
        with open(self.t, 'a') as f:
            f.write(json.dumps(self.tool('CronCreate')))
        self.age(self.t, 3600)
        self.assertTrue(self.sb.has_schedule(self.t))
        self.assertFalse(self.stop()['ok'])
        self.assertEqual(self.stopped, [])

    def test_a_scheduled_task_keeps_it_until_it_is_taken_back(self):
        self.write([self.rows[0], self.tool('CronCreate'), self.rows[1]])
        r = self.stop()
        self.assertEqual((r['ok'], r['error']), (False, 'It has a scheduled task.'))
        self.write([self.rows[0], self.tool('CronCreate'), self.tool('CronDelete'), self.rows[1]])
        self.assertTrue(self.stop()['ok'])
        # the words in a message are not a call
        self.write([user('2026-10-10T01:00:00Z', 'What does {"name":"CronCreate"} do?'), self.rows[1]])
        self.assertTrue(self.stop()['ok'])
        self.assertTrue(self.sb.has_schedule(self.t + '.gone'), 'a transcript that cannot be read is no proof')

    def test_what_it_cannot_see_keeps_it(self):
        def boom():
            raise OSError('ps failed')
        self.sb.claude_procs = boom
        self.assertFalse(self.stop()['ok'])
        self.sb.claude_procs = lambda: {}
        r = self.sb.rpc({'verb': 'stop', 'sid': SID, 'if_idle': True}, self.now, agents=[])
        self.assertEqual((r['ok'], r['error']), (False, 'It is not a running background chat.'))
        r = self.stop(kind='interactive')
        self.assertFalse(r['ok'])
        self.assertEqual(self.stopped, [])

    def test_a_chat_just_brought_up_is_left(self):
        # resuming a chat writes nothing to its transcript: only its process says it was just used
        self.procs[500]['age'] = 120
        r = self.stop()
        self.assertEqual((r['ok'], r['error']), (False, 'It was started or resumed a short while ago.'))
        self.procs[500]['age'] = 1801
        self.assertTrue(self.stop()['ok'])
        self.stopped.clear()
        for odd in (None, 'x', True):  # an age nobody could read is no proof
            self.procs[500]['age'] = odd
            self.assertFalse(self.stop()['ok'], odd)
        self.assertEqual(self.stopped, [])

    def test_the_wait_is_checked_on_this_machines_own_clock(self):
        # the server's clock (or this one) may be off: what counts is how long ago the transcript was written here
        self.write([user(self.said(3605), 'Run the agents.'), dict(self.rows[1], timestamp=self.said(3600))])  # an hour ago
        self.assertTrue(self.stop(idle_s=3500)['ok'])
        self.stopped.clear()
        r = self.stop(idle_s=3700)
        self.assertEqual((r['ok'], r['error']), (False, 'It was used a short while ago.'))
        for odd in (None, 'soon', True, 0, -5):  # a wait that was not sent, or is no wait: two hours, the shortest there is
            self.assertFalse(self.stop(idle_s=odd)['ok'], odd)
        self.assertEqual(self.stopped, [])
        self.age(self.t, 3 * 3600)
        self.assertTrue(self.stop(idle_s=None)['ok'])

    def test_a_chat_about_to_wake_itself_is_left_until_the_wake_up_is_past(self):
        # a five minute cache is cold long before an hour's sleep is over: the timer lives only in the running chat
        def wake(ago, **arg):
            row = self.tool('ScheduleWakeup', self.said(ago))
            row['message']['content'][0]['input'] = arg
            return [user(self.said(ago + 5), 'Keep an eye on it.'), row, dict(self.rows[1], timestamp=self.said(ago))]
        self.write(wake(40 * 60, delaySeconds=3600, reason='the build', prompt='Check the build.'))
        r = self.stop()
        self.assertEqual((r['ok'], r['error']), (False, 'It is about to wake up on its own.'))
        self.write(wake(40 * 60, delaySeconds=900, prompt='Check the build.'))  # due 25 minutes ago and never came
        self.assertTrue(self.stop()['ok'])
        self.stopped.clear()
        self.write(wake(40 * 60, delaySeconds=86400, prompt='x'))  # Claude Code never sleeps longer than an hour
        self.assertFalse(self.stop()['ok'])
        self.write(wake(80 * 60, delaySeconds=86400, prompt='x'))
        self.assertTrue(self.stop()['ok'])
        self.write(wake(10 * 60 + 1800, stop=True))  # it ended its own loop
        self.assertTrue(self.stop()['ok'])
        self.write(wake(40 * 60, prompt='x'))  # no time given: no proof
        self.assertFalse(self.stop()['ok'])
        self.assertTrue(self.sb.wake_due(self.t + '.gone', self.now), 'a transcript that cannot be read is no proof')

    def said(self, ago):
        return time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(self.now - ago))

    def test_bookkeeping_lines_are_not_use(self):
        # 2026-12-01: Claude Code appends lines with no message in them to a chat nobody uses (its watch on a page's
        # comments wrote one every few minutes), so going by the write time alone no such chat ever stopped: four
        # idle chats on one computer were turned down every 30 minutes for days, holding 2 GB.
        ledger = {'type': 'artifact-autoreact-ledger', 'sessionId': SID}

        def stop_after(ago):
            self.write([user(self.said(ago + 5), 'Run the agents.'), dict(self.rows[1], timestamp=self.said(ago)), ledger, ledger])
            self.age(self.t, 120)  # the last bookkeeping line, two minutes ago
            return self.stop(idle_s=6 * 3600)
        self.assertTrue(stop_after(80 * 3600)['ok'], 'nothing said for more than three days')
        self.stopped.clear()
        r = stop_after(20 * 3600)  # past the wait, but a stop would end its watch: that gets three days
        self.assertEqual((r['ok'], r['error']), (False, 'It is watching a page for comments.'))
        # other things Claude Code writes to an idle chat (Remote Control reconnecting) are no watch and no use
        note = {'type': 'system', 'subtype': 'bridge_status', 'timestamp': self.said(120), 'content': 'Remote Control reconnected'}
        self.write([user(self.said(20 * 3600 + 5), 'Run the agents.'), dict(self.rows[1], timestamp=self.said(20 * 3600)), note])
        self.age(self.t, 120)
        self.assertTrue(self.stop(idle_s=6 * 3600)['ok'])
        self.stopped.clear()
        self.procs[500]['age'] = 30 * 3600
        r = self.stop(idle_s=21 * 3600)  # and the wait still holds, by the last message
        self.assertEqual((r['ok'], r['error']), (False, 'It was used a short while ago.'))
        self.write([ledger, ledger])  # no message to go by: no proof
        self.age(self.t, 120)
        self.assertFalse(self.stop(idle_s=6 * 3600)['ok'])
        self.assertEqual(self.stopped, [])

    def test_a_message_held_for_it_keeps_it(self):
        # the guard blocked the prompt, so the transcript says nothing of it: only the held file does
        self.sb.held_set(SID, 'fix the lights', self.now - 600)
        r = self.stop()
        self.assertEqual((r['ok'], r['error']), (False, 'A message is held for it.'))
        self.sb.held_set(SID, 'fix the lights', self.now - self.sb.HELD_FOR + 60)  # as long as the apps show it held
        self.assertFalse(self.stop()['ok'], 'a short wait does not shorten it')
        (self.sb.paths()['state'] / f'{SID}.held.json').write_text('{"prompt": "fix the lights"}')
        self.assertFalse(self.stop()['ok'], 'held since nobody knows when')
        self.assertEqual(self.stopped, [])
        self.sb.held_set(SID, 'fix the lights', self.now - self.sb.HELD_FOR - 60)  # nobody answered: it lapsed
        self.assertTrue(self.stop()['ok'])
        self.stopped.clear()
        self.sb.held_set(SID, 'fix the lights', self.now - self.sb.HELD_FOR - 60)
        self.assertFalse(self.stop(idle_s=7 * 3600)['ok'], 'inside a longer wait, holding it was use')
        self.sb.held_clear(SID)
        self.age(self.t, 8 * 3600)
        self.assertTrue(self.stop(idle_s=7 * 3600)['ok'])

    def test_a_process_it_cannot_find_keeps_it(self):
        for procs in ({}, {7: {'ppid': 1, 'name': 'launchd', 'age': 99999}}):
            self.procs = procs
            r = self.stop()
            self.assertEqual((r['ok'], r['error']), (False, 'This computer could not tell what is running in it.'), procs)
        self.procs = {500: {'ppid': 1, 'name': self.claude, 'age': 9 * 3600}}
        self.assertFalse(self.stop(pid=None)['ok'])
        self.assertEqual(self.stopped, [])

    def test_a_windows_shell_under_it_is_a_background_command(self):
        for name in ('bash.exe', 'C:\\Windows\\System32\\cmd.exe', 'PowerShell.exe', 'pwsh.exe', 'pwsh', '-zsh'):
            self.procs[501] = {'ppid': 500, 'name': name}
            r = self.stop()
            self.assertFalse(r['ok'], name)
            self.assertIn('background command', r['error'], name)
        self.procs[501] = {'ppid': 500, 'name': 'conhost.exe'}
        self.assertTrue(self.stop()['ok'])

    def test_someone_attached_to_it_keeps_it(self):
        self.procs[600] = {'ppid': 1, 'name': self.claude, 'age': 60}
        for args in (['/usr/local/bin/claude', 'attach', 'aaaaaaaa'], ['claude.exe', 'attach', 'aaaaaaaa'],
                     ['node', '/opt/claude-code/cli.js', 'attach', 'aaaaaaaa'], ['claude', 'attach', SID],
                     ['claude', '--debug', 'attach', 'aaaaaaaa']):
            self.args[600] = args
            r = self.stop()
            self.assertEqual((r['ok'], r['error']), (False, 'It is open in a terminal.'), args)
        r = self.stop(id='aaaaaaaabbbbcccc')  # a longer id, attached to by its short form
        self.assertEqual((r['ok'], r.get('error')), (False, 'It is open in a terminal.'))
        self.assertEqual(self.stopped, [])
        for args in (['claude', 'attach', 'bbbbbbbb'], ['claude', 'attach'], ['claude', 'logs', 'aaaaaaaa'],
                     ['claude', '-p', 'attach aaaaaaaa'], ['vim', 'attach', 'aaaaaaaa'], ['claude', 'attach', 'aaaaaaa']):
            self.args[600] = args
            self.assertTrue(self.stop()['ok'], args)

    def test_command_lines_it_cannot_read_keep_it(self):
        def boom(pids, loose=None):
            raise OSError('ps failed')
        for how in (boom, lambda pids, loose=None: {}):
            self.sb._cmdlines = how
            r = self.stop()
            self.assertEqual((r['ok'], r['error']), (False, 'This computer could not tell what is running in it.'))
        self.procs[600] = {'ppid': 1, 'name': self.claude, 'age': 60}  # a claude process that will not say what it is
        self.sb._cmdlines = lambda pids, loose=None: {500: ['claude', '--bg-worker']}
        self.assertFalse(self.stop()['ok'])
        self.assertEqual(self.stopped, [])

    def test_a_chat_that_started_working_during_the_checks_is_left(self):
        asked = []

        def agents(raw):  # the list is read again just before the stop, and by then the chat has a message
            asked.append(1)
            return [dict(a, status='idle' if len(asked) == 1 else 'busy') for a in raw]
        self.sb.norm_agents = agents
        r = self.stop()
        self.assertEqual((r['ok'], r['error'], self.stopped), (False, 'It is not idle.', []))
        self.assertEqual(len(asked), 2)
        asked.clear()
        self.sb.norm_agents = lambda raw: (asked.append(1), [] if len(asked) > 1 else raw)[1]
        self.assertFalse(self.stop()['ok'], 'gone from the list')
        self.assertEqual(self.stopped, [])

    def test_what_happens_during_the_checks_is_seen_right_before_the_stop(self):
        def opened():
            self.sb.attached = lambda *a: True

        def unknown():
            self.sb.attached = lambda *a: None

        def held():
            self.sb.held_get = lambda sid: {'ts': self.now}

        def written():
            os.utime(self.t, (self.now - 1, self.now - 1))

        def asked():
            self.state = 'blocked'
        was = self.sb.attached, self.sb.held_get, self.sb.idle_stop_refusal
        for name, change, ok in (('nothing', lambda: None, True), ('opened', opened, False), ('nobody can tell', unknown, False), ('held', held, False),
                                 ('asked', asked, False), ('written', written, False)):
            with self.subTest(name):
                self.stopped.clear()
                self.state = None
                self.sb.norm_agents = lambda raw: [dict(a, state=self.state) for a in raw]

                def checks(*a, **kw):
                    r = was[2](*a, **kw)
                    change()
                    return r
                self.sb.idle_stop_refusal = checks
                try:
                    self.assertEqual((self.stop()['ok'], bool(self.stopped)), (ok, ok))
                finally:
                    self.sb.attached, self.sb.held_get, self.sb.idle_stop_refusal = was

    def test_one_that_asked_is_left_unless_the_server_says_otherwise(self):
        self.assertFalse(self.stop(state='blocked')['ok'])
        self.assertEqual(self.stopped, [])

    def test_a_plain_stop_is_as_before(self):
        self.sub('a1', 10)
        agents = [{'sessionId': SID, 'kind': 'background', 'status': 'busy', 'pid': 500, 'id': 'aaaaaaaa'}]
        self.assertEqual(self.sb.rpc({'verb': 'stop', 'sid': SID}, self.now, agents=agents), {'ok': True})
        self.assertEqual(self.stopped, ['aaaaaaaa'])


class StopRulesTest(unittest.TestCase):
    """0.9.6: what a newer server may also stop, each with a note of what the chat was at saved first. A chat that
    asked something, one that says it is working with nothing happening, one held only by a leftover command that a
    small model finds not in use. And the day's look at a chat with a scheduled task."""

    chat, age, sub, tearDown = BusyReportTest.chat, BusyReportTest.age, BusyReportTest.sub, BusyReportTest.tearDown
    write, tool = StopIfIdleTest.write, StopIfIdleTest.tool

    def setUp(self):
        StopIfIdleTest.setUp(self)
        sb_options(self.sb, ai_stop_check=True)
        self.asked = []
        self.answer = '{"in_use": true, "why": "It serves a page."}'

        def ask(prompt, system, now):
            self.asked.append(prompt)
            if isinstance(self.answer, Exception):
                raise self.answer
            return self.answer
        self.sb.ask_small = ask
        self.sb.cmd_evidence = lambda *a, **k: ('what runs under it', ['npm run dev'])
        self.sb.cpu_burning = lambda pids: False

    def stop(self, status='idle', more=None, **kw):
        self.agent = dict({'sessionId': SID, 'kind': 'background', 'status': status, 'pid': 500, 'id': 'aaaaaaaa'}, **kw)
        return self.sb.rpc(dict({'verb': 'stop', 'sid': SID, 'if_idle': True, 'idle_s': 1800}, **(more or {})), self.now, agents=[self.agent])

    def needs(self, text):
        d = Path(self.tmp) / 'claude' / 'jobs' / 'aaaaaaaa'
        d.mkdir(parents=True, exist_ok=True)
        (d / 'state.json').write_text(json.dumps({'needs': text}))

    def hook(self, event, **kw):
        inp = dict({'hook_event_name': event, 'session_id': SID, 'transcript_path': self.t}, **kw)
        return json.dumps(self.sb.stop_note_hook(None, inp, self.now + 600, 500, procs={500: {'age': 0}}) or {})

    def test_the_helper_says_what_it_can_do(self):
        for f in ('stop_notes', 'proc_by', 'sched_check'):
            self.assertIn(f, self.sb.AGENT_FEATURES)
        self.assertIn('ai_stop_check', self.sb.OPTION_KEYS)

    def test_a_chat_that_asked_stops_only_when_the_server_says_it_may_and_keeps_its_question(self):
        self.needs('Which of the two databases should I migrate?')
        r = self.stop(state='blocked')
        self.assertEqual((r['ok'], r['error'], self.stopped), (False, 'It asked something.', []))
        r = self.stop('idle', {'asked_ok': True}, state='blocked')
        self.assertTrue(r['ok'])
        self.assertEqual(self.stopped, ['aaaaaaaa'])
        n = r['note']
        self.assertEqual((n['kind'], n['text'], n['needs'], n['at']), ('asked', 'Which of the two databases should I migrate?',
                                                                      'Which of the two databases should I migrate?', self.now))
        self.assertIsInstance(n['ask'], dict)
        self.assertEqual(self.sb.stop_note_get(SID)['kind'], 'asked', 'kept on this machine too')
        # a resume is told the question once, before the user wrote anything; their message then drops the note
        self.assertEqual(self.hook('SessionStart', source='startup'), '{}')
        said = self.hook('SessionStart', source='resume')
        self.assertIn('Which of the two databases should I migrate?', said)
        self.assertIn('SessionStart', said)
        self.assertEqual(self.hook('SessionStart', source='resume'), '{}', 'once')
        self.assertEqual(self.hook('UserPromptSubmit', prompt='the first one'), '{}', 'it was told at the resume')
        self.assertIsNone(self.sb.stop_note_get(SID))

    def test_an_open_call_is_never_cut_off(self):
        ts, asks = '2026-10-10T01:00:05Z', {'questions': [{'question': 'Red or blue?', 'options': [{'label': 'Red'}, {'label': 'Blue'}]}]}
        call = lambda name, inp: dict(assistant(ts), message={'role': 'assistant', 'stop_reason': 'tool_use',
                                                              'content': [{'type': 'tool_use', 'id': 'tu1', 'name': name, 'input': inp}]})
        for name, status, last in (('it stands at a prompt', 'waiting', self.rows[1]), ('a permission', 'idle', call('Bash', {'command': 'rm x'})),
                                   ('a question asked with a tool', 'idle', call('AskUserQuestion', asks)),
                                   ('nobody can tell', 'idle', {'type': 'system', 'timestamp': ts})):
            with self.subTest(name):
                self.write([self.rows[0], last] if last['type'] != 'system' else [last])
                self.assertFalse(self.stop(status, {'asked_ok': True}, state='blocked')['ok'])
                self.assertEqual(self.stopped, [])

    def test_the_note_takes_a_saved_card_only_for_the_last_message(self):
        """An older question's card has other buttons: a resume would show them under this one."""
        self.needs('Red or blue?')
        key = self.sb._ask_key(self.sb._tail_lines(self.t, self.sb.TAIL_READ)[1])
        self.assertTrue(key)
        card = {'kind': 'options', 'summary': 'Pick a card', 'source': 'haiku', 'for': 1, 'options': [{'label': 'One', 'reply': '1'}]}
        for made_for, want in (('an-older-message', ('claude_code', 'Red or blue?')), (key, ('haiku', 'Pick a card'))):
            with self.subTest(made_for=made_for):
                self.sb._jput(self.sb._ask_cache(SID), {'for': made_for, 'ask': card})
                a = self.stop('idle', {'asked_ok': True}, state='blocked')['note']['ask']
                self.assertEqual((a['source'], a['summary']), want)

    def test_a_chat_blocked_on_a_question_keeps_it_too(self):
        self.needs('Shall I push it?')
        r = self.stop('idle', {'asked_ok': True}, state='blocked')
        self.assertEqual((r['ok'], r['note']['kind'], r['note']['text']), (True, 'asked', 'Shall I push it?'))
        # its resume never fired the hook: the question rides with the first message instead
        said = self.hook('UserPromptSubmit', prompt='yes')
        self.assertIn('Shall I push it?', said)
        self.assertIsNone(self.sb.stop_note_get(SID))

    def test_a_note_is_never_told_to_a_chat_that_did_not_stop_or_went_on(self):
        self.needs('Shall I push it?')
        self.stop('idle', {'asked_ok': True}, state='blocked')
        inp = {'hook_event_name': 'UserPromptSubmit', 'session_id': SID, 'transcript_path': self.t, 'prompt': 'hello'}
        self.assertIsNone(self.sb.stop_note_hook(None, inp, self.now + 600, 500, procs={500: {'age': 9 * 3600}}),
                          'the same process as before the stop')
        self.assertIsNone(self.sb.stop_note_get(SID))
        self.stop('idle', {'asked_ok': True}, state='blocked')
        later = time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(self.now + 300))
        self.write(self.rows + [user(later, 'the first one'), assistant(later, 'Migrating it now.')])
        self.assertEqual(self.hook('SessionStart', source='resume'), '{}', 'a newer message: the note is behind it')
        self.assertIsNone(self.sb.stop_note_get(SID))

    def test_a_plain_idle_stop_carries_no_note(self):
        self.assertEqual(self.stop('idle', {'asked_ok': True, 'cmd_s': 86400, 'stalled_s': 86400}), {'ok': True})
        self.assertIsNone(self.sb.stop_note_get(SID))

    def shell(self, age_h=30):
        self.procs[501] = {'ppid': 500, 'name': '/bin/zsh', 'age': age_h * 3600}

    def test_a_leftover_command_in_use_is_left_and_not_looked_at_again_for_a_day(self):
        self.shell()
        r = self.stop()
        self.assertFalse(r['ok'])
        self.assertNotIn('retry_s', r)
        self.assertEqual(self.asked, [], 'an older server: nothing is asked of any model')
        r = self.stop(more={'cmd_s': 86400})
        self.assertFalse(r['ok'])
        self.assertIn('It serves a page.', r['error'])
        self.assertEqual((r['retry_s'], self.asked), (86400, ['what runs under it']))
        self.now += 3600
        self.answer = '{"in_use": false, "why": "idle"}'
        r = self.stop(more={'cmd_s': 86400})
        self.assertEqual((r['ok'], r['retry_s'], len(self.asked)), (False, 86400 - 3600, 1), 'the first answer stands for the day')
        self.assertEqual(self.stopped, [])

    def busy_shape(self):
        """As the owner's machine reports a chat a leftover command holds: Claude Code calls it busy for as long as
        the shell runs, and blocked, though its turn ended long ago."""
        self.shell()
        self.procs[500]['age'] = 40 * 3600
        self.age(self.t, 30 * 3600)
        self.answer = '{"in_use": false, "why": "Nothing was written for two days."}'

    def test_a_chat_claude_code_calls_busy_only_for_its_leftover_command_goes_the_same_way(self):
        self.busy_shape()
        for more in ({}, {'stalled_s': 86400}, {'asked_ok': True}):
            r = self.stop('busy', more, state='blocked')
            self.assertFalse(r['ok'], more)
            self.assertEqual((self.asked, self.stopped), ([], []), more)
        r = self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400}, state='blocked')
        self.assertEqual((r['ok'], r['note']['kind'], r['note']['text'], self.stopped), (True, 'command', 'npm run dev', ['aaaaaaaa']))

    def test_with_a_real_question_open_the_question_is_what_the_note_keeps(self):
        self.busy_shape()
        self.needs('Shall I restart the server?')
        r = self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400, 'asked_ok': True}, state='blocked')
        self.assertEqual((r['ok'], r['note']['kind'], r['note']['text']), (True, 'asked', 'Shall I restart the server?'))

    def test_a_busy_chat_whose_turn_is_not_over_is_not_a_leftover_command(self):
        self.busy_shape()
        self.write([self.rows[0], self.tool('Bash')])  # mid-turn: a tool call with no answer yet
        self.age(self.t, 30 * 3600)
        r = self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400})
        self.assertEqual((r['ok'], self.asked, self.stopped), (False, [], []))
        self.setUp()
        self.age(self.t, 30 * 3600)
        r = self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400})  # busy with no command under it: a reply
        self.assertEqual((r['ok'], self.asked, self.stopped), (False, [], []))

    def test_output_written_inside_the_wait_is_use_and_no_model_is_asked(self):
        self.busy_shape()
        d = Path(self.tmp) / 'claude' / 'projects' / '-w' / SID / 'subagents'
        d.mkdir(parents=True, exist_ok=True)
        f = d / 'agent-old.jsonl'
        f.write_text('{}\n')
        self.age(f, 8 * 3600)
        r = self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400})
        self.assertFalse(r['ok'])
        self.assertIn('wrote output a short while ago', r['error'])
        self.assertEqual((self.asked, self.stopped), ([], []))
        self.age(f, 30 * 3600)
        self.assertTrue(self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400})['ok'])

    def test_what_is_cheap_to_see_is_looked_at_before_the_model_is_asked(self):
        cases = [('a terminal attached', lambda: (self.procs.update({600: {'ppid': 1, 'name': self.claude, 'age': 60}}),
                                                  self.args.update({600: ['claude', 'attach', 'aaaaaaaa']})), 'open in a terminal'),
                 ('a scheduled task', lambda: (self.write([self.rows[0], self.tool('CronCreate'), self.rows[1]]), self.age(self.t, 30 * 3600)),
                  'scheduled task'),
                 ('a held message', lambda: setattr(self.sb, 'held_get', lambda sid: {'ts': self.now - 60}), 'held')]
        for why, setup, word in cases:
            self.setUp()
            self.busy_shape()
            setup()
            r = self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400})
            self.assertFalse(r['ok'], why)
            self.assertIn(word, r['error'], why)
            self.assertEqual((self.asked, self.stopped), ([], []), why)

    def test_a_verdict_is_about_the_commands_it_looked_at(self):
        self.busy_shape()
        self.sb.stop_bg = lambda bg: (_ for _ in ()).throw(RuntimeError('claude stop failed'))
        r = self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400})
        self.assertEqual((r['ok'], len(self.asked)), (False, 1), 'found not in use, but the stop itself failed')
        self.sb.stop_bg = lambda bg: self.stopped.append(bg)
        # another command under it inside the day: nothing is known of it, and the model is not asked twice a day
        self.procs[502] = {'ppid': 500, 'name': '/bin/zsh', 'age': 29 * 3600}
        r = self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400})
        self.assertFalse(r['ok'])
        self.assertIn('different commands', r['error'])
        self.assertEqual((len(self.asked), self.stopped), (1, []))
        self.assertGreater(r['retry_s'], 80000)
        del self.procs[502]
        self.procs[501] = {'ppid': 500, 'name': '/bin/zsh', 'age': 28 * 3600}  # the same pid, another start
        self.assertIn('different commands', self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400})['error'])
        self.shell()
        # the same set, minutes later: the answer stands and is acted on
        seen = []
        self.sb.cpu_burning = lambda pids: seen.append(list(pids)) or False
        self.now += 600
        r = self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400})
        self.assertEqual((r['ok'], r['note']['kind'], len(self.asked), seen), (True, 'command', 1, []))

    def test_an_old_not_in_use_is_acted_on_only_if_nothing_is_at_work_now(self):
        self.busy_shape()
        self.sb.stop_bg = lambda bg: (_ for _ in ()).throw(RuntimeError('claude stop failed'))
        self.assertFalse(self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400})['ok'])
        self.sb.stop_bg = lambda bg: self.stopped.append(bg)
        self.now += 2 * 3600
        for burn in (True, None):
            self.sb.cpu_burning = lambda pids, burn=burn: burn
            r = self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400})
            self.assertFalse(r['ok'], burn)
            self.assertIn('using the processor', r['error'])
        seen = []
        self.sb.cpu_burning = lambda pids: seen.append(list(pids)) or False
        r = self.stop('busy', {'cmd_s': 86400, 'idle_s': 86400})
        self.assertEqual((r['ok'], len(self.asked), seen, self.stopped), (True, 1, [[500, 501]], ['aaaaaaaa']))

    def test_the_evidence_says_when_processes_were_left_out(self):
        sb = self.sb = fresh_sb(self.tmp)
        procs = {500: {'ppid': 1, 'name': self.claude, 'age': 9 * 3600}, 501: {'ppid': 500, 'name': '/bin/zsh', 'age': 30 * 3600}}
        procs.update({600 + n: {'ppid': 501, 'name': 'node', 'age': 30 * 3600} for n in range(30)})
        sb._cmdlines = lambda pids, loose=None: {p: ['zsh', '-c', 'npm run dev'] if p == 501 else ['node', f'w{p}.js'] for p in pids}
        sb.cpu_sample = lambda pids: {p: 0.0 for p in pids}
        sb._listening = lambda pids: {600: ['*:3000']}
        text, cmds = sb.cmd_evidence(SID, {'pid': 500, 'id': 'aaaaaaaa'}, procs, self.now, 86400, self.now - 90000)
        self.assertEqual(cmds, ['zsh -c npm run dev'])
        self.assertIn('and 7 more processes under it that are not listed here', text)
        self.assertIn('listening on *:3000', text)
        del procs[629], procs[628], procs[627], procs[626], procs[625], procs[624], procs[623]
        self.assertNotIn('not listed', sb.cmd_evidence(SID, {'pid': 500, 'id': 'aaaaaaaa'}, procs, self.now, 86400, None)[0])

    def test_a_leftover_command_not_in_use_goes_with_the_chat_and_is_named(self):
        self.shell()
        self.answer = 'Here you go:\n{"in_use": false, "why": "Nothing was written for two days."}'
        r = self.stop(more={'cmd_s': 86400})
        self.assertEqual((r['ok'], r['note']['kind'], r['note']['text'], self.stopped), (True, 'command', 'npm run dev', ['aaaaaaaa']))
        self.assertIn('npm run dev', self.sb.stop_note_context(self.sb.stop_note_get(SID)))

    def test_any_doubt_about_a_leftover_command_leaves_it(self):
        cases = [('no answer', lambda: setattr(self, 'answer', OSError('claude did not answer'))),
                 ('not an answer', lambda: setattr(self, 'answer', 'It looks idle to me.')),
                 ('nothing to show', lambda: setattr(self.sb, 'cmd_evidence', lambda *a, **k: None)),
                 ('a command started today', lambda: self.shell(3)),
                 ('a subagent too', lambda: self.sub('a1', 10)),
                 ('the check is off', lambda: sb_options(self.sb, ai_stop_check=False))]
        for why, setup in cases:
            self.setUp()
            self.shell()
            self.answer = '{"in_use": false, "why": "idle"}'
            setup()
            r = self.stop(more={'cmd_s': 86400})
            self.assertFalse(r['ok'], why)
            self.assertEqual(self.stopped, [], why)
        # said a short while ago: its last message is younger than the wait
        self.setUp()
        self.shell()
        self.answer = '{"in_use": false, "why": "idle"}'
        t = time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(self.now - 7200))
        self.write([user(t, 'Start the server.'), dict(assistant(t, 'Done.'), message={'role': 'assistant', 'content': [], 'stop_reason': 'end_turn'})])
        self.age(self.t, 7200)
        self.assertFalse(self.stop(more={'cmd_s': 86400})['ok'])
        self.assertEqual(self.asked, [])

    def stalled(self):
        self.procs[500]['age'] = 30 * 3600
        self.age(self.t, 30 * 3600)

    def test_a_chat_that_says_it_is_working_with_nothing_happening_for_a_day_stops(self):
        self.stalled()
        r = self.stop('busy')
        self.assertEqual((r['ok'], r['error']), (False, 'It is not idle.'), 'an older server: as before')
        r = self.stop('busy', {'stalled_s': 86400})
        self.assertEqual((r['ok'], r['note']['kind'], self.stopped), (True, 'working', ['aaaaaaaa']))
        self.assertIn('cut off', self.sb.stop_note_context(self.sb.stop_note_get(SID)))

    def test_a_stalled_chat_with_anything_going_on_under_it_is_left(self):
        cases = [('a child using the processor', lambda: setattr(self.sb, 'cpu_burning', lambda pids: True), 'using the processor'),
                 ('processor use not known', lambda: setattr(self.sb, 'cpu_burning', lambda pids: None), 'could not tell'),
                 ('a subagent', lambda: self.sub('a1', 10), 'subagent'),
                 ('written to an hour ago', lambda: self.age(self.t, 3600), 'written'),
                 ('resumed today', lambda: self.procs[500].update(age=3 * 3600), 'resumed')]
        for why, setup, word in cases:
            self.setUp()
            self.stalled()
            setup()
            r = self.stop('busy', {'stalled_s': 86400})
            self.assertFalse(r['ok'], why)
            self.assertIn(word, r['error'], why)
            self.assertEqual(self.stopped, [], why)
        self.setUp()
        self.stalled()
        seen = []
        self.procs[501] = {'ppid': 500, 'name': 'node', 'age': 9 * 3600}
        self.procs[502] = {'ppid': 501, 'name': 'node', 'age': 9 * 3600}
        self.sb.cpu_burning = lambda pids: seen.append(list(pids)) or True
        self.assertFalse(self.stop('busy', {'stalled_s': 3600})['ok'])
        self.assertEqual(seen, [[500, 501, 502]], 'the chat and everything under it')
        self.age(self.t, 20 * 3600)
        self.sb.cpu_burning = lambda pids: False
        self.assertIn('written', self.stop('busy', {'stalled_s': 3600})['error'], 'never under a day, whatever is sent')

    def test_a_stalled_chat_with_a_shell_anywhere_under_it_is_left(self):
        for procs in ({501: {'ppid': 500, 'name': '/bin/zsh', 'age': 40 * 3600}},
                      {501: {'ppid': 500, 'name': 'node', 'age': 40 * 3600}, 502: {'ppid': 501, 'name': 'bash', 'age': 40 * 3600}}):
            self.setUp()
            self.stalled()
            self.procs.update(procs)
            self.sb.cpu_burning = lambda pids: self.fail('not a case for this rule: nothing is sampled')
            r = self.stop('busy', {'stalled_s': 86400})
            self.assertFalse(r['ok'], procs)
            self.assertIn('command', r['error'])
            self.assertEqual((self.stopped, self.asked), ([], []))

    def test_processor_use_is_two_readings(self):
        sb = self.sb = fresh_sb(self.tmp)
        times = iter([{500: 10.0, 501: 3.0}, {500: 10.1, 501: 5.0}])
        sb._cpu_times = lambda pids: next(times)
        got = sb.cpu_sample([500, 501], wait=2.0, sleep=lambda s: None)
        self.assertEqual((round(got[500], 3), got[501]), (0.05, 1.0))
        sb._cpu_times = lambda pids: {}
        self.assertIsNone(sb.cpu_burning([500]))

    def test_at_work_means_one_of_them_or_all_together_and_a_missing_reading_is_not_known(self):
        b = self.sb._burning
        self.assertIs(b({500: 0.0, 501: 0.02}, [500, 501]), False)
        self.assertIs(b({500: 0.0, 501: 0.2}, [500, 501]), True)
        self.assertIs(b({500: 0.04, 501: 0.04, 502: 0.04}, [500, 501, 502]), True, 'together they are at work')
        self.assertIsNone(b({500: 0.0}, [500, 501]), 'one of them ended, or would not say')
        self.assertIsNone(b({501: 0.9}, [500, 501]))
        self.assertIsNone(b(None, [500]))
        self.assertIsNone(b({}, []))
        sb = self.sb = fresh_sb(self.tmp)
        sb.cpu_sample = lambda pids: {500: 0.0}
        self.assertIsNone(sb.cpu_burning([500, 501]))
        self.assertIs(sb.cpu_burning([500, 500]), False)

    def test_reading_processor_time(self):
        sb = self.sb
        ps = '  500   0:00.19\n  501  12:34.50\n 502 01:02:03\n  503 2-03:04:05\n  504 1:02,5\n junk\n 505 x:y\n'
        self.assertEqual(sb._cpu_ps(ps), {500: 0.19, 501: 754.5, 502: 3723.0, 503: 2 * 86400 + 11045.0, 504: 62.5})
        stat = '4242 (node (dev) server) S 1 4242 4242 0 -1 4194560 1520 0 0 0 250 50 0 0 20 0 11 0 100 1000 200'
        self.assertEqual(sb._cpu_stat(stat, 100), 3.0)
        self.assertIsNone(sb._cpu_stat('4242 (x) S 1', 100))
        self.assertIsNone(sb._cpu_stat('', 100))
        self.assertEqual(sb._cpu_win('500 1250\r\n501 \r\n502 abc\r\n503 0\r\n'), {500: 1.25, 503: 0.0},
                         'a time Windows would not give is not a zero')
        import unittest.mock as mock
        with mock.patch.object(sb.sys, 'platform', 'darwin'), mock.patch.object(sb, 'IS_WIN', False), \
                mock.patch.object(sb.subprocess, 'run', lambda *a, **k: mock.Mock(stdout=ps)):
            self.assertEqual(sb._cpu_times([500, 501, 999])[501], 754.5)
            self.assertNotIn(999, sb._cpu_times([500, 999]))

    def sched_check(self):
        return self.sb.rpc({'verb': 'sched_check', 'sid': SID}, self.now, agents=[dict(sessionId=SID, kind='background', status='idle', pid=500, id='aaaaaaaa')])

    def test_a_chat_with_a_scheduled_task_is_looked_at_once_a_day(self):
        self.write([self.rows[0], self.tool('CronCreate'), self.rows[1]])
        self.assertEqual(self.stop()['error'], 'It has a scheduled task.')
        self.answer = '{"action": "tell_user", "text": "The nightly check has failed three times: the token expired."}'
        r = self.sched_check()
        self.assertEqual((r['ok'], r['action'], r['text']), (True, 'tell_user', 'The nightly check has failed three times: the token expired.'))
        self.assertIn('0 9 * * *', self.asked[0])
        self.now += 3600
        self.answer = '{"action": "none", "text": ""}'
        self.assertEqual((self.sched_check()['action'], len(self.asked)), ('tell_user', 1), 'one look a day')
        self.assertEqual(self.stop()['error'], 'It has a scheduled task.', 'it is never stopped for it')

    def test_a_task_the_model_calls_finished_still_holds_the_chat_and_the_user_decides(self):
        self.write([self.rows[0], self.tool('CronCreate'), self.rows[1]])
        self.answer = '{"action": "done", "text": ""}'
        r = self.sched_check()
        self.assertEqual((r['action'], r['text']), ('tell_user', 'Its scheduled tasks look finished. Stop it if you no longer need it.'))
        self.assertTrue(self.sb.has_schedule(self.t), 'nothing is let go of on a model\'s word')
        self.assertEqual(self.stop()['error'], 'It has a scheduled task.')
        self.now += 25 * 3600
        self.assertEqual(self.sched_check()['action'], 'tell_user')
        self.assertEqual(self.stop()['error'], 'It has a scheduled task.')
        # only the chat taking its task back lets go
        self.write([self.rows[0], self.tool('CronCreate'), self.tool('CronDelete'), self.rows[1]])
        self.assertEqual(self.stop(), {'ok': True})

    def test_the_evidence_states_no_guess_as_a_fact(self):
        made = self.now - 40 * 86400
        ts = lambda t: time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(t))
        call = lambda i, inp: dict(assistant(ts(made)), message={'role': 'assistant', 'stop_reason': 'tool_use', 'content': [
            {'type': 'tool_use', 'id': i, 'name': 'CronCreate', 'input': inp}]})
        result = lambda i, job, **res: dict(user(ts(made), ''), toolUseResult=dict({'id': job}, **res), message={'role': 'user', 'content': [
            {'type': 'tool_result', 'tool_use_id': i, 'content': f'Scheduled recurring job {job}'}]})
        self.write([self.rows[0],
                    call('t1', {'cron': '0 9 * * *', 'prompt': 'check the build'}), result('t1', 'aaaa1111', maxAgeMs=30 * 86400 * 1000),
                    call('t2', {'cron': '0 8 * * 1', 'prompt': 'weekly report'}), result('t2', 'bbbb2222'),
                    call('t3', {'cron': '0 7 1 1 *', 'prompt': 'once', 'recurring': False}), result('t3', 'cccc3333'),
                    self.rows[1]])
        text = self.sb.sched_evidence(self.t, self.now, born=self.now - 3600)
        self.assertIn('said it keeps it for 30 days, and that time has passed, so it may have expired', text)
        self.assertIn('may no longer be in force', text)
        self.assertIn(time.strftime('%Y-%m-%d %H:%M UTC', time.gmtime(made)), text, 'the raw times')
        weekly = next(x for x in text.split('- schedule') if '0 8 * * 1' in x)
        self.assertNotIn('expire', weekly, 'no age is claimed where the transcript gives none')
        self.assertIn('the transcript shows no run of it', text)
        for word in ('was lost', 'has expired', 'drops a'):
            self.assertNotIn(word, text)
        self.assertNotIn('may no longer', self.sb.sched_evidence(self.t, self.now, born=made - 3600))

    def test_a_look_that_gets_no_clear_answer_changes_nothing(self):
        for answer in (OSError('no answer'), 'done, I think', '{"action": "stop it"}', '{"action": "tell_user", "text": ""}'):
            self.setUp()
            self.write([self.rows[0], self.tool('CronCreate'), self.rows[1]])
            self.answer = answer
            self.assertEqual(self.sched_check()['action'], 'none', answer)
            self.assertTrue(self.sb.has_schedule(self.t))
        self.setUp()
        self.write([self.rows[0], self.tool('CronCreate'), self.rows[1]])
        sb_options(self.sb, ai_stop_check=False)
        self.assertEqual((self.sched_check()['action'], self.asked), ('none', []), 'the check is off: nothing is sent to Claude')

    def test_the_tasks_are_counted_from_where_the_last_look_ended(self):
        self.write([self.rows[0], self.tool('CronCreate'), self.rows[1]])
        cache = {}
        self.assertTrue(self.sb.has_schedule(self.t, cache))
        at = cache[self.t]['at']
        with open(self.t, 'a') as f:
            f.write(json.dumps(self.tool('CronDelete')) + '\n')
        self.assertFalse(self.sb.has_schedule(self.t, cache))
        self.assertGreater(cache[self.t]['at'], at)
        self.write([self.rows[0], self.rows[1]])  # another file under the same name: read from the top
        self.assertFalse(self.sb.has_schedule(self.t, cache))
        self.assertEqual((cache[self.t]['made'], cache[self.t]['gone']), (0, 0))


class BusyServerTest(unittest.TestCase):
    """The server asks before it cuts anything off, queues "when they finish", and goes at once on "now"."""

    def setUp(self):
        self.calls, self.busy = [], {'live': False}
        self.lock = threading.Lock()
        app = self

        def transport(target, req, timeout):
            with app.lock:
                app.calls.append(req)
            v = req['verb']
            if v == 'list':
                return {'ok': True, 'replaced': [], 'sessions': [{'sid': SID, 'title': 'Chat', 'mtime': NOW, 'active': NOW,
                                                                  'kind': 'background', 'status': 'idle', 'bg_id': 'aaaaaaaa'}], 'features': ['relaunch']}
            if v == 'busy':
                return dict(app.busy, ok=True)
            if v in ('resume', 'fresh', 'handoff', 'start'):
                return {'ok': True, 'job': '0123456789ab'}
            if v == 'handoff_text':
                return {'ok': True, 'text': 'NOTES'}
            if v == 'job':
                return {'ok': True, 'state': 'done', 'sid': 'bbbbbbbb-1111-2222-3333-444444444444', 'bg_id': 'bbbbbbbb'}
            return {'ok': True}
        machines = [{'name': 'studio', 'label': 'Studio', 'target': 'me@x', 'os': 'mac'},
                    {'name': 'desk', 'label': 'Desk', 'target': 'me@y', 'os': 'mac'}]
        self.fleet = fleet.Fleet(machines, transport, clock=lambda: NOW)
        self.app = server.App(self.fleet, state_dir=Path(mkdtemp()), web_dir=Path(mkdtemp()), cfg_dir=Path(mkdtemp()),
                              clock=lambda: NOW, sleep=lambda s: time.sleep(0.005), poll_every=0)
        self.app._refresh_soon = lambda *a, **k: None
        self.fleet.poll()

    def another_busy_check(self):
        # A second poll means the worker processed the first one after the clock change.
        before = len(self.verbs('busy'))
        until(lambda: len(self.verbs('busy')) >= before + 2, 'two more busy checks')

    def working(self):
        self.busy = {'live': True, 'subagents': ['Audit', 'Logs'], 'commands': ['background command'], 'replying': False,
                     'pending': [], 'summary': '2 subagents and 1 background command are still running.'}

    def verbs(self, v):
        with self.lock:
            return [c for c in self.calls if c['verb'] == v]

    def wait(self, jid, states=('done', 'error')):
        return until(lambda: next((j for j in [self.app.job('server', jid)] if j['state'] in states), None), 'the job ends')

    def relaunch(self, **kw):
        return self.app.post('/api/relaunch', dict({'machine': 'studio', 'sid': SID, 'model': 'sonnet', 'effort': 'high',
                                                    'flags': [['--chrome']]}, **kw))

    def test_relaunch_asks_and_says_what_is_running(self):
        self.working()
        r = self.relaunch()
        self.assertEqual((r['ok'], r['need']), (False, 'busy'))
        self.assertEqual(r['busy']['subagents'], ['Audit', 'Logs'])
        self.assertTrue(r['error'].startswith('2 subagents and 1 background command are still running.'))
        self.assertEqual(self.verbs('resume'), [], 'nothing is stopped without the second step')

    def test_relaunch_when_they_finish_waits_then_goes(self):
        self.working()
        r = self.relaunch(when='idle')
        j = self.wait(r['job'], ('queued',))
        j = self.waiting(r['job'])
        self.assertEqual((j['step'], j['note']), ('waiting', '2 subagents and 1 background command are still running. It waits up to 4 hours.'))
        self.assertEqual(self.verbs('resume'), [])
        self.busy = {'live': False}
        self.assertEqual(self.wait(r['job'])['state'], 'done')
        self.assertEqual(len(self.verbs('resume')), 1)

    def test_a_question_that_arrives_while_waiting_blocks_the_switch(self):
        from unittest.mock import Mock
        app = self.app
        app._row_status = lambda *a: 'waiting'
        app._go = Mock()
        app._set = Mock()
        app._wait_on = Mock(side_effect=StopIteration)
        for kind in ('relaunch', 'handover', 'message'):
            app.jobs['queued'] = {'kind': kind, 'plan': {'req': {'relaunch': True}}}
            app._waiting_busy = lambda *a: {'live': True, 'commands': ['watch'], 'lasting': ['watch']}
            with self.subTest(kind=kind), self.assertRaises(StopIteration):
                app._wait_idle('queued', 'studio', SID, lasting_ok=True)
            app._go.assert_not_called()
            self.assertIn('Answer it first', app._set.call_args.kwargs['note'])

    def test_a_queued_relaunch_can_be_cancelled(self):
        self.working()
        r = self.relaunch(when='idle')
        self.waiting(r['job'])
        self.assertTrue(self.app.post('/api/job/cancel', {'job': r['job']})['ok'])
        j = self.wait(r['job'])
        self.assertEqual(j['state'], 'error')
        self.assertIn('Cancelled', j['error'])
        self.assertEqual(self.verbs('resume'), [])

    def test_a_cancel_after_the_wait_ended_is_too_late(self):
        # The chat went quiet and the job went ahead, but its step still says "waiting": the cancel is refused,
        # so the app is never told "cancelled" for a relaunch that then runs.
        self.working()
        gate, reached = threading.Event(), threading.Event()
        go = self.fleet.transport

        def held(target, req, timeout):
            if req['verb'] == 'resume':
                reached.set()
                gate.wait(5)
            return go(target, req, timeout)
        self.fleet.transport = held
        r = self.relaunch(when='idle')
        self.waiting(r['job'])
        self.busy = {'live': False}
        self.assertTrue(reached.wait(5))
        self.assertEqual(self.app.job('server', r['job']).get('step'), 'waiting')
        with self.assertRaises(server.HttpError) as e:
            self.app.post('/api/job/cancel', {'job': r['job']})
        self.assertEqual(e.exception.code, 409)
        gate.set()
        self.assertEqual(self.wait(r['job'])['state'], 'done')
        self.assertEqual(len(self.verbs('resume')), 1)

    def test_relaunch_now_goes_at_once(self):
        self.working()
        r = self.relaunch(when='now')
        self.assertEqual(self.wait(r['job'])['state'], 'done')
        self.assertEqual(self.verbs('busy'), [], 'the user already chose')

    def test_stop_fresh_and_close_ask_first(self):
        self.working()
        for body in ({'verb': 'stop'}, {'verb': 'fresh'}, {'verb': 'handoff', 'close': True}):
            r = self.app.post('/api/action', dict(body, machine='studio', sid=SID))
            self.assertEqual(r.get('need'), 'busy', body)
        self.assertEqual(self.verbs('stop') + self.verbs('fresh') + self.verbs('handoff'), [])
        r = self.app.post('/api/action', {'machine': 'studio', 'sid': SID, 'verb': 'handoff'})  # no close: harmless
        self.assertTrue(r['ok'])

    def lasting(self, **kw):
        self.busy = dict({'live': True, 'subagents': [], 'commands': ['background command'], 'replying': False, 'pending': [],
                          'lasting': ['background command'], 'summary': '1 background command has been running for 3 hours.'}, **kw)

    def waiting(self, jid):
        return until(lambda: next((j for j in [self.app.job('server', jid)]
                                   if j.get('step') == 'waiting' or j['state'] in ('done', 'error')), None), 'it waits')

    def fresh(self, **kw):
        return self.app.post('/api/action', dict({'machine': 'studio', 'sid': SID, 'verb': 'fresh'}, **kw))

    def test_start_fresh_does_not_ask_about_a_command_that_stays_up(self):
        # 2026-12-01: a chat that had left a dev server running. Start fresh asked, "when it finishes" waited 4 hours
        # for a command that never ends, and the phone showed "Writing the handoff" all that time.
        self.lasting()
        r = self.fresh()
        self.assertTrue(r.get('ok'), r)
        self.assertEqual(self.wait(r['job'])['state'], 'done')
        self.assertEqual(len(self.verbs('fresh')), 1)

    def test_start_fresh_that_already_waits_goes_once_the_command_is_seen_to_stay_up(self):
        self.lasting(lasting=[], summary='1 background command is still running.')
        self.assertEqual(self.fresh().get('need'), 'busy', 'a command started a moment ago may be work: it asks')
        r = self.fresh(when='idle')
        j = self.waiting(r['job'])
        self.assertEqual(j['note'], '1 background command is still running. If that never ends (a dev server, a watcher), '
                                    'it starts anyway after 30 minutes.')
        self.assertEqual(self.verbs('fresh'), [])
        self.lasting()
        self.assertEqual(self.wait(r['job'])['state'], 'done')

    def test_start_fresh_stops_waiting_for_commands_alone_after_half_an_hour(self):
        # a machine that cannot say how long a command has run (Windows, an older Switchboard there)
        t = [NOW]
        self.app.clock = lambda: t[0]
        self.lasting(lasting=[], summary='1 background command is still running.')
        r = self.fresh(when='idle')
        self.waiting(r['job'])
        t[0] += 29 * 60
        self.another_busy_check()
        self.assertEqual((self.app.job('server', r['job'])['step'], self.verbs('fresh')), ('waiting', []))
        t[0] += 2 * 60
        self.assertEqual(self.wait(r['job'])['state'], 'done')
        self.assertEqual(len(self.verbs('fresh')), 1)

    def test_start_fresh_still_waits_for_subagents_and_says_what_it_waited_on_when_it_gives_up(self):
        t = [NOW]
        self.app.clock = lambda: t[0]
        self.lasting(subagents=['Audit'])
        self.assertEqual(self.fresh().get('need'), 'busy')
        r = self.fresh(when='idle')
        self.assertEqual(self.waiting(r['job'])['note'], '1 background command has been running for 3 hours. It waits up to 4 hours.')
        t[0] += 3600
        self.another_busy_check()
        self.assertEqual(self.verbs('fresh'), [])
        t[0] += 3 * 3600 + 60
        j = self.wait(r['job'])
        self.assertEqual(j['state'], 'error')
        self.assertIn('still true after 4 hours, so nothing changed', j['error'])
        self.assertIn('1 background command has been running for 3 hours.', j['error'], 'it names what it waited on')
        self.assertEqual(self.verbs('fresh'), [])

    def test_a_stop_still_asks_about_a_command_that_stays_up(self):
        # a stop ends the command, so it is never taken as read
        self.lasting()
        r = self.app.post('/api/action', {'machine': 'studio', 'sid': SID, 'verb': 'stop'})
        self.assertEqual(r.get('need'), 'busy')
        r = self.app.post('/api/action', {'machine': 'studio', 'sid': SID, 'verb': 'stop', 'when': 'idle'})
        self.assertEqual(self.waiting(r['job'])['step'], 'waiting')
        self.another_busy_check()
        self.assertEqual(self.verbs('stop'), [])
        self.app.post('/api/job/cancel', {'job': r['job']})
        self.wait(r['job'])

    def test_now_for_a_fresh_start_that_is_waiting_ends_the_wait(self):
        # Before: the second request was handed the waiting job, and "now" went on waiting with it.
        self.working()
        r = self.fresh(when='idle')
        self.waiting(r['job'])
        again = self.fresh(when='now')
        self.assertEqual(again['job'], r['job'], 'still one job, never two new chats')
        self.assertEqual(self.wait(r['job'])['state'], 'done')
        self.assertEqual(len(self.verbs('fresh')), 1)

    def test_a_reply_alone_says_how_long_it_waits(self):
        self.busy = {'live': True, 'subagents': [], 'commands': [], 'replying': True, 'pending': [], 'summary': 'Claude is still replying.'}
        r = self.fresh(when='idle')
        self.assertEqual(self.waiting(r['job'])['note'], 'Claude is still replying. It waits up to 15 minutes.')
        self.app.post('/api/job/cancel', {'job': r['job']})
        self.wait(r['job'])

    def test_stop_when_they_finish_is_queued(self):
        self.working()
        r = self.app.post('/api/action', {'machine': 'studio', 'sid': SID, 'verb': 'stop', 'when': 'idle'})
        self.assertTrue(r['job'].startswith('s-'))
        self.another_busy_check()
        self.assertEqual(self.verbs('stop'), [])
        self.busy = {'live': False}
        self.assertEqual(self.wait(r['job'])['state'], 'done')
        self.assertEqual(len(self.verbs('stop')), 1)

    def test_a_quiet_chat_stops_without_asking(self):
        r = self.app.post('/api/action', {'machine': 'studio', 'sid': SID, 'verb': 'stop'})
        self.assertTrue(r['ok'])
        self.assertEqual(len(self.verbs('stop')), 1)

    def test_moving_a_busy_chat_asks(self):
        self.working()
        r = self.app.post('/api/continue', {'machine': 'studio', 'sid': SID, 'to': 'desk'})
        self.assertEqual(r['need'], 'busy')
        self.assertIn('Move it when they finish', r['error'])

    def test_cleanup_stop_asks_for_busy_chats_and_queues_them(self):
        self.working()
        r = self.app.post('/api/cleanup', {'action': 'stop', 'items': [{'machine': 'studio', 'sid': SID}]})
        self.assertEqual(r['need'], 'busy')
        self.assertEqual(r['busy'][0]['sid'], SID)
        self.assertEqual(self.verbs('stop'), [])
        r = self.app.post('/api/cleanup', {'action': 'stop', 'when': 'idle', 'items': [{'machine': 'studio', 'sid': SID}]})
        self.assertEqual(len(r['queued']), 1)
        self.busy = {'live': False}
        self.assertEqual(self.wait(r['queued'][0]['job'])['state'], 'done')
        self.assertEqual(len(self.verbs('stop')), 1)

    def test_an_older_machine_without_the_busy_verb_falls_back_to_the_list(self):
        self.busy = {}  # answers {'ok': True} with no report
        r = self.relaunch()
        self.assertTrue(r['ok'])


if __name__ == '__main__':
    unittest.main()
