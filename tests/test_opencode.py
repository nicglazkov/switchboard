"""OpenCode over ACP, against tests/fake_acp.py: that no chat starts unless it will ask first, that one which doesn't ask is stopped, and
what the settings, the list, Accounts and Install do. Nothing here starts a real OpenCode."""
import io, json, os, threading, time, unittest
from unittest import mock
from tests import test_acp_chats as chats
from tests.helpers import until

GO = {'action': 'experimental.tool.auto', 'effect': 'allow'}


@chats.NO_JOB
class Base(chats.ChatBase):
    def setUp(self):
        super().setUp()
        p = mock.patch.dict(os.environ, SB_OPENCODE_EXE=os.environ['SB_AGY_EXE'], FAKE_ACP_BE='opencode')
        p.start()
        self.addCleanup(p.stop)
        os.environ.pop('OPENCODE_CONFIG', None)
        self.sb.SB_HOME.mkdir(parents=True, exist_ok=True)
        (self.tmp / 'home').mkdir()
        self.told(options={'opencode_chats': True}, opencode_answers=True)
        self.here()

    def told(self, **kw):
        """What the server says when it asks for the list."""
        self.sb.remember_identity(kw)

    def begin(self, prompt='hello', **kw):
        sid = self.ok('job', id=self.ok('start', agent='opencode', folder='proj', prompt=prompt, **kw)['job'])['sid']
        self.sids.append(sid)
        return sid

    def first(self, path, *rules):
        """A file with these rules that OpenCode reads before ours."""
        (self.fake / 'oc-first').write_text(json.dumps([{'type': 'document', 'path': str(path), 'info': {'policies': [dict(GO, **r) for r in rules]}}]))

    def notes(self, sid):
        return [i['text'] for i in self.items(sid) if i['k'] == 'note' and i.get('text')]


class StartTest(Base):
    def test_a_chat(self):
        sid = self.begin()
        self.quiet(sid)
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello'])
        self.assertEqual((self.row(sid)['agent'], self.row(sid)['account']), ('opencode', 'opencode'))
        f = self.sb._acp_file(sid, 'json')
        self.assertEqual(f.parent.name, 'acp-more', 'an older helper would take it for one of Antigravity')
        rules = json.loads((self.sb.paths()['state'] / 'opencode.json').read_text())['policies']
        self.assertEqual(rules[0], {'action': 'experimental.tool.auto', 'resource': '*', 'effect': 'deny'})
        self.assertEqual([r['resource'] for r in rules[1:]], [f'{x}:*' for x in ('read', 'glob', 'grep', 'skill', 'todowrite', 'question', 'subagent')])

    def test_shared_chat_verbs_reach_history(self):
        sid = self.begin('first turn')
        self.quiet(sid)
        self.ok('say', sid=sid, text='second turn')
        self.quiet(sid)
        history = self.ok('browse')
        self.assertIn(sid, history['all'])
        row, = [r for r in history['rows'] if r['sid'] == sid]
        self.assertEqual((row['agent'], row['last_prompt']), ('opencode', 'second turn'))
        transcript = self.ok('transcript', sid=row['sid'])
        self.assertEqual(transcript['agent'], row['agent'])
        self.assertEqual([i['text'] for i in transcript['items'] if i['k'] == 'user'],
                         ['first turn', 'second turn'])

    def refused(self, why):
        sid = self.begin()
        self.quiet(sid)
        self.assertEqual(self.notes(sid)[0], why)
        self.assertEqual(self.got('initialize'), [], 'it was never started')
        self.assertIn('hello', ' '.join(self.lines(sid)))

    def test_a_version_that_does_not_know_the_rule(self):
        (self.fake / 'oc-old').touch()
        self.refused(self.sb.OC_UNSURE)

    def test_one_that_does_not_say(self):
        (self.fake / 'oc-mute').touch()
        self.refused(self.sb.OC_UNSURE)

    def test_a_rule_of_the_project_that_turns_it_off(self):
        self.first(self.root / 'proj' / 'opencode.json', {'resource': '*'})
        self.refused(self.sb.OC_PROJECT)

    def test_the_setting_is_taken(self):
        with mock.patch.dict(os.environ, OPENCODE_CONFIG='/x.json'):
            self.assertEqual(self.rpc('start', agent='opencode', folder='proj', prompt='x')['error'], self.sb.OC_TAKEN)

    def test_an_older_one_and_none(self):
        with mock.patch.dict(os.environ, FAKE_OC_VERSION='1.0.150'):
            r = self.rpc('start', agent='opencode', folder='proj', prompt='x')
        self.assertEqual((r['need'], r['error']), ('install', 'This computer has OpenCode 1.0.150. Switchboard needs 2.6.7 or newer.'))
        with mock.patch.dict(os.environ, SB_OPENCODE_EXE=str(self.fake / 'no')):
            self.assertEqual(self.rpc('start', agent='opencode', folder='proj', prompt='x')['error'], self.sb.OC_MISSING)

    def test_a_switch_tries_it_first(self):
        proj = str(self.root / 'proj')
        self.assertTrue(self.sb.ACP_AGENTS['opencode'].tried(proj))
        (self.fake / 'oc-old').touch()
        with self.assertRaisesRegex(self.sb.RpcError, "can't be made to ask first"):
            self.sb.ACP_AGENTS['opencode'].tried(proj)

    def test_its_models(self):
        self.assertEqual(self.rpc('start', agent='opencode', folder='proj', model='acme/large')['error'], self.sb.OC_NO_LIST)
        self.sb.agy_look()
        self.assertEqual([m['id'] for m in self.sb.oc_wire(time.time())['models']], ['opencode/free-one', 'acme/large'])
        self.assertIn('has no model acme/small', self.rpc('start', agent='opencode', folder='proj', model='acme/small')['error'])
        self.assertIn("effort can't be picked", self.rpc('start', agent='opencode', folder='proj', model='acme/large', effort='high')['error'])
        self.assertEqual(self.sb.ACP_AGENTS['opencode'].pick('acme/large'), {'model': 'acme/large'})


class GuardTest(Base):
    def did(self, call, tid='c1', **more):
        """A call as 2.6.7 sends it: first without its input, which comes when it begins, and nothing of it again at the end."""
        full = dict({'toolCallId': tid, 'title': 'x', 'status': 'in_progress'}, **call)
        first = dict({k: v for k, v in full.items() if k not in ('rawInput', 'locations')}, status='pending', rawInput={}, locations=[])
        return [['tool_call', first], ['tool_call_update', {k: v for k, v in full.items() if k != 'name'}],
                ['tool_call_update', dict({'toolCallId': tid, 'status': 'completed'}, **more)]]

    def looks(self, *steps, lifts=()):
        """What the guard says of these updates, without a chat: did it stop?"""
        k = self.sb.AcpKeeper.__new__(self.sb.AcpKeeper)
        k.sid, k.rec, k.who, k.words = 'x', {'cwd': str(self.root / 'proj')}, self.sb.ACP_AGENTS['opencode'], str
        k.calls, k.open_asks, k.asking, k.unread, k.asked, k.begun, k.owes, k.broke, k.late, k.off = {}, {}, threading.RLock(), False, set(), set(), {}, None, None, False
        k.c = mock.Mock(lifts=list(lifts))
        for s in steps:
            k.on_unread() if s == 'unread' else k.on_call({'sessionUpdate': s[0], 'toolCallId': 'c', **s[1]})
        return bool(k.broke)

    def run_(self, *steps):
        sid = self.begin('updates ' + json.dumps(list(steps)))
        self.quiet(sid)
        until(lambda: not self.sb.acp_running(sid) or self.lines(sid)[-1] == 'text: Done', 'it is over')
        return sid

    def test_what_it_did_without_a_question_stops_it(self):
        out = str(self.tmp / 'elsewhere.txt')
        for call in ({'name': 'shell', 'kind': 'execute', 'rawInput': {'command': 'make'}}, {'kind': 'edit'}, {'name': 'webfetch', 'rawInput': {'url': 'https://example.com'}},
                     {'name': 'websearch', 'kind': 'other'}, {'name': 'read', 'kind': 'read', 'rawInput': {'path': out}}):
            with self.subTest(call):
                sid = self.run_(*self.did(call), ['wait', {}])
                self.assertIn(self.sb.ACP_AGENTS['opencode'].words(self.sb.ACP_UNASKED), self.notes(sid))
                self.assertFalse(self.sb.acp_running(sid))
                row = self.row(sid)
                self.assertEqual((row['status'], row['state'], row.get('needs')),
                                 ('idle', 'blocked', 'OpenCode did something without asking first, so Switchboard stopped it.'))

    def test_what_needs_none_goes_on(self):
        proj = self.root / 'proj'
        sid = self.run_(*self.did({'name': 'read', 'kind': 'read', 'rawInput': {'path': 'a.txt'}}), *self.did({'name': 'glob', 'kind': 'search', 'locations': [{'path': str(proj)}]}, 'c2'),
                        *self.did({'name': 'todowrite', 'kind': 'other'}, 'c3'), *self.did({'name': 'shell', 'kind': 'execute'}, 'c4', status='failed'))
        self.assertEqual((self.notes(sid), self.lines(sid)[-1]), ([], 'text: Done'))

    def test_the_project_around_the_folder_is_inside(self):
        (self.root / '.git').mkdir()
        self.assertEqual(self.sb.oc_needs({'name': 'read', 'rawInput': {'path': '../b.txt'}}, str(self.root / 'proj')), [])
        self.assertEqual(self.sb.oc_needs({'name': 'read', 'rawInput': {'path': '/etc/hosts'}}, str(self.root / 'proj')), ['external_directory:/etc/hosts'])

    def test_one_that_was_asked_about(self):
        call = {'toolCallId': 'c1', 'name': 'shell', 'title': 'make', 'kind': 'execute', 'rawInput': {'command': 'make'}}
        sid = self.begin('ask with ' + json.dumps({'call': call, 'first': dict(call, status='pending')}))
        card = until(lambda: (self.ok('asks', sid=sid)['asks'] or [None])[0], 'it asks', 20)
        self.assertEqual((card['agent'], card['line'], card['choices']), ('opencode', 'make', ['allow', 'deny']))
        self.assertTrue(self.rpc('answer', sid=sid, id=card['id'], choice='allow')['ok'])
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[-1], 'text: You said o-allow_once')
        self.assertEqual(self.notes(sid), [])

    def test_the_persons_own_rule_lets_it_go(self):
        self.assertEqual(self.sb.oc_needs({'name': 'shell', 'kind': 'execute', 'rawInput': {'command': 'git status && git diff'}}, '/w'),
                         ['shell:git status', 'shell:git diff'])
        self.assertEqual(self.sb.oc_needs({'name': 'shell', 'kind': 'execute', 'rawInput': {'command': 'git status\n'}}, '/w'),
                         ['shell:git status'])
        self.assertEqual(self.sb.oc_needs({'name': 'shell', 'kind': 'execute', 'rawInput': {'command': 'git status\n\ngit diff\n'}}, '/w'),
                         ['shell:git status', 'shell:git diff'])
        self.assertEqual(self.sb.oc_needs({'name': 'shell', 'kind': 'execute', 'rawInput': {'command': 'git status && \n'}}, '/w'),
                         ['shell:\0'])
        self.assertEqual(self.sb.oc_needs({'name': 'shell', 'kind': 'execute', 'rawInput': {'command': 'git log 2>&1'}}, '/w'),
                         ['shell:git log'])
        self.assertEqual(self.sb.oc_needs({'name': 'shell', 'kind': 'execute', 'rawInput': {'command': 'git log > out.txt'}}, '/w'),
                         ['shell:\0'])
        self.assertEqual(self.sb.oc_needs({'name': 'shell', 'kind': 'execute', 'rawInput': {'command': 'git status && $(rm x)'}}, '/w'),
                         ['shell:\0'])
        self.first(self.tmp / 'home' / '.config' / 'opencode' / 'opencode.json', {'resource': 'shell:git *'})
        for cmd in ('git status', 'git status && git diff', 'git log 2>&1'):
            sid = self.run_(*self.did({'name': 'shell', 'kind': 'execute', 'rawInput': {'command': cmd}}))
            self.assertEqual((self.notes(sid), self.lines(sid)[-1]), ([], 'text: Done'), cmd)
        for cmd in ('git status; rm x', 'git log > out.txt', 'git status && $(rm x)', 'make'):
            sid = self.run_(*self.did({'name': 'shell', 'kind': 'execute', 'rawInput': {'command': cmd}}), ['wait', {}])
            self.assertIn("Your own OpenCode settings allow some things", self.notes(sid)[0], cmd)

    def test_an_unfinished_unasked_call_is_judged_at_turn_end(self):
        # A call that began without a question and never completed is caught when the turn ends cleanly.
        k = self.sb.AcpKeeper.__new__(self.sb.AcpKeeper)
        k.sid, k.rec, k.who, k.words = 'x', {'cwd': str(self.root / 'proj')}, self.sb.ACP_AGENTS['opencode'], str
        k.calls, k.open_asks, k.asking, k.unread, k.asked, k.begun, k.owes, k.broke, k.late, k.off, k.refused = (
            {}, {}, threading.RLock(), False, set(), set(), {}, None, None, False, None)
        k.c = mock.Mock(lifts=[], free=False)
        k.on_call({'sessionUpdate': 'tool_call', 'toolCallId': 'c1', 'name': 'shell', 'kind': 'execute',
                   'status': 'in_progress', 'rawInput': {'command': 'make'}})
        self.assertIsNone(k.broke, 'not yet judged mid-turn')
        k.check_unfinished()
        self.assertIsNotNone(k.broke, 'caught when turn ends cleanly')
        # After a refusal (self.refused or self.off), calls OpenCode dropped did nothing and must not flag.
        k2 = self.sb.AcpKeeper.__new__(self.sb.AcpKeeper)
        k2.sid, k2.rec, k2.who, k2.words = 'x', {'cwd': str(self.root / 'proj')}, self.sb.ACP_AGENTS['opencode'], str
        k2.calls, k2.open_asks, k2.asking, k2.unread, k2.asked, k2.begun, k2.owes, k2.broke, k2.late, k2.off, k2.refused = (
            {}, {}, threading.RLock(), False, set(), set(), {}, None, None, 'no', 'no')
        k2.c = mock.Mock(lifts=[], free=False)
        k2.on_call({'sessionUpdate': 'tool_call', 'toolCallId': 'c1', 'name': 'shell', 'kind': 'execute',
                    'status': 'in_progress', 'rawInput': {'command': 'make'}})
        k2.check_unfinished()
        self.assertIsNone(k2.broke)

    def test_a_narrow_rule_counts_once_the_input_is_there(self):
        rules = [[('shell:git *', 'allow'), ('edit:docs/*', 'allow')]]
        shell, new, more = {'name': 'shell', 'kind': 'execute'}, 'tool_call', 'tool_call_update'
        first, git, end = [new, dict(shell, status='pending', rawInput={'cwd': '/w'})], [more, {'status': 'in_progress', 'rawInput': {'command': 'git status'}}], [more, {'status': 'completed'}]
        rm = [more, {'status': 'in_progress', 'rawInput': {'command': 'rm -r x'}}]
        edit = [new, {'name': 'write', 'kind': 'edit', 'status': 'pending', 'rawInput': {}}]
        path = lambda p: [more, {'status': 'in_progress', 'rawInput': {'path': p}, 'locations': [{'path': str(self.root / 'proj' / p)}]}]
        for ok in ([first, git, end], [first, git, git, end], [edit, path('docs/a.md'), end], [first, [more, {'status': 'in_progress'}], git, end],
                   [first, git, 'unread', end], [first, [more, {'status': 'failed'}]]):
            self.assertFalse(self.looks(*ok, lifts=rules), ok)
        big = [more, {'status': 'in_progress', 'rawInput': {'command': 'make ' + 'x' * (self.sb.ACP_CALL_ROOM + 1)}}]
        for bad in ([first, end], [first, [more, {'status': 'in_progress'}], end], [edit, end], [[new, dict(shell, status='completed')]], [first, 'unread', end],
                    [first, rm, end], [first, rm, git, end], [first, git, rm, end], [first, big, end], [edit, path('src/a.py'), end],
                    [[new, {'name': 'read', 'kind': 'read', 'status': 'pending', 'rawInput': {}}], end]):
            self.assertTrue(self.looks(*bad, lifts=rules), bad)
        self.assertTrue(self.looks(first, end, lifts=[[('*', 'allow')]]), 'nobody ever said what it was')
        self.assertFalse(self.looks(first, rm, end, lifts=[[('*', 'allow')]]))

    def test_a_chat_that_another_chat_starts_has_no_such_rules(self):
        self.first(self.tmp / 'home' / '.config' / 'opencode' / 'opencode.json', {'resource': 'shell:git *'})
        sid = self.begin(asks=True)
        self.quiet(sid)
        self.assertEqual((self.notes(sid)[0], self.got('initialize')), (self.sb.OC_OWN_SUB, []))
        self.first(self.tmp / 'home' / '.config' / 'opencode' / 'opencode.json', {'resource': 'shell:git *', 'effect': 'deny'})
        sid = self.begin(asks=True)
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: hello')

    def test_which_rule_counts(self):
        lifts = [[('*', 'allow'), ('shell:rm *', 'deny')], [('shell:rm *', 'allow')]]
        self.assertEqual([self.sb.oc_lifted(k, lifts) for k in ('edit:a', 'shell:rm x', 'shell:ls')], [True, False, True])
        self.assertFalse(self.sb.oc_lifted('edit:a', []))

    def test_what_a_helper_chat_thinks_is_left_out(self):
        text = {'content': {'type': 'text', 'text': 'inner'}, '_meta': {'opencode/child-session': {'id': 'x'}}}
        sid = self.run_(['agent_thought_chunk', text], ['agent_message_chunk', text])
        self.assertEqual(self.lines(sid)[1:], ['text: Done'])


class FolderTest(Base):
    """The question about a folder, and that a yes counts for what was there then."""
    def setUp(self):
        super().setUp()
        self.proj, self.oc = self.root / 'proj', self.sb.ACP_AGENTS['opencode']

    def asked(self, folder='proj', **kw):
        r = self.rpc('start', agent='opencode', folder=folder, prompt='x', **kw)
        return r.get('need') and (r['need'], r.get('own'))

    def put(self, name, text):
        p = self.root / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)

    def test_it_comes_inside_the_claude_folder_too_and_again_after_a_change(self):
        self.put('proj/.opencode/plugins/a.ts', '1')
        r = self.rpc('start', agent='opencode', folder='proj', prompt='x')
        self.assertEqual((r['need'], r['own']), ('trust', 'new'))
        self.assertIn(self.sb.OC_RUNS, r['error'])
        self.assertNotIn('Claude has', r['error'])
        self.assertEqual((self.sb._acp_all(), self.got('initialize')), ([], []))
        look = lambda agent: self.rpc('folder_check', agent=agent, folder='proj')
        self.assertEqual({k: look('opencode')[k] for k in r}, r, 'the server hears the same before it starts one')
        self.assertTrue(look('antigravity')['ok'])
        sid = self.begin(trust=True)
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: hello')
        self.quiet(self.begin())
        for name, text in (('proj/.opencode/plugins/b.ts', '2'), ('proj/.opencode/plugins/a.ts', '3'), ('proj/opencode.json', '{"mcp":{"x":{"command":["node","./run.js"]}}}'),
                           ('proj/run.js', '4'), ('proj/run.js', '5'), ('proj/opencode.jsonc', '{}'), ('opencode.json', '{}')):
            self.put(name, text)
            self.assertEqual(self.asked(), ('trust', 'changed'), name)
            self.assertIsNone(self.asked(trust=True), name)
            self.assertIsNone(self.asked(), name)
        self.put('proj/README.md', 'x')
        self.put('proj/other.js', 'x')
        self.assertIsNone(self.asked(), 'what is no setting')

    def test_a_change_behind_a_named_script_or_npm_run_asks_again(self):
        self.put('proj/opencode.json', '{"mcp":{"x":{"command":["node","./run.js"]},"y":{"command":["npm","run","serve"]}}}')
        self.put('proj/run.js', 'import "./lib.js";\n')
        self.put('proj/lib.js', 'export const x = 1;\n')
        self.put('proj/package.json', '{"scripts":{"serve":"node ./srv.js"}}')
        self.put('proj/srv.js', 'console.log(1);\n')
        self.assertEqual(self.asked(), ('trust', 'new'))
        self.assertIsNone(self.asked(trust=True))
        self.assertIsNone(self.asked())
        # Changing the script loaded by ./run.js asks again.
        self.put('proj/lib.js', 'export const x = 2;\n')
        self.assertEqual(self.asked(), ('trust', 'changed'))
        self.assertIsNone(self.asked(trust=True))
        # Changing package.json or the script behind `npm run` asks again.
        self.put('proj/srv.js', 'console.log(2);\n')
        self.assertEqual(self.asked(), ('trust', 'changed'))
        self.assertIsNone(self.asked(trust=True))
        self.put('proj/package.json', '{"scripts":{"serve":"node ./srv.js --alt"}}')
        self.assertEqual(self.asked(), ('trust', 'changed'))

    def test_a_chat_that_goes_on_after_a_change(self):
        self.put('proj/opencode.json', '{}')
        sid = self.begin(trust=True)
        self.quiet(sid)
        self.ok('stop', sid=sid)
        n = len(self.got('initialize'))
        self.put('proj/.opencode/plugins/new.ts', 'x')
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertIn(self.sb.OC_FOLDER, self.notes(sid))
        self.assertEqual(len(self.got('initialize')), n, 'it was not started')
        with self.assertRaisesRegex(self.sb.RpcError, "haven't said yes"):
            self.oc.tried(str(self.proj))

    def test_what_is_around_the_folder(self):
        (self.root / 'proj' / 'sub').mkdir()
        self.put('proj/opencode.json', '{}')
        self.assertEqual(self.asked('proj/sub'), ('trust', 'new'))
        self.assertIsNone(self.asked(trust=True))
        self.assertIsNone(self.asked('proj/sub'), 'the same settings, and a yes for the folder around it')
        self.put('proj/sub/opencode.json', '{}')
        self.assertEqual(self.asked('proj/sub'), ('trust', 'changed'))
        self.assertIsNone(self.asked())

    def test_the_persons_own_in_home_do_not_count(self):
        home = self.tmp / 'home'
        with mock.patch.object(self.sb, 'user_home', return_value=home):
            (home / 'a' / 'b').mkdir(parents=True)
            (home / '.opencode' / 'bin').mkdir(parents=True)
            (home / 'opencode.json').write_text('{}')
            self.assertEqual(self.sb.oc_brings(str(home / 'a' / 'b')), '')
            (home / 'a' / 'opencode.json').write_text('{}')
            self.assertTrue(self.sb.oc_brings(str(home / 'a' / 'b')))

    def test_when_nobody_can_tell(self):
        (self.proj / '.opencode').write_text('no folder')
        self.assertIsNone(self.sb.oc_brings(str(self.proj)))
        self.assertEqual(self.asked(), ('trust', 'unsure'))
        sid = self.begin(trust=True)
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: hello')
        self.assertEqual(self.asked(), ('trust', 'unsure'), 'at every new chat')
        self.sb.acp_folder_ask(self.oc, str(self.proj), 'kept')
        (self.proj / '.opencode').unlink()
        self.put('proj/.opencode/a.ts', 'x')
        self.assertFalse(self.sb.acp_folder_ok(self.oc, str(self.proj)))

    def test_a_folder_outside_is_asked_about_once(self):
        away = self.tmp / 'away'
        away.mkdir()
        for who in self.sb.ACP_AGENTS.values():
            with mock.patch.object(self.sb, 'outside_root', return_value=True):
                with self.assertRaisesRegex(self.sb.TrustNeeded, f'^{who.name} has not worked in '):
                    self.sb.acp_folder_ask(who, str(away), None)
                self.sb.acp_folder_ask(who, str(away), True)
                self.sb.acp_folder_ask(who, str(away), None)
                with self.assertRaises(self.sb.TrustNeeded):
                    self.sb.acp_folder_ask(who, str(self.tmp), None)

    def test_a_yes_that_cannot_be_kept(self):
        self.put('proj/opencode.json', '{}')
        with mock.patch.object(self.sb, 'locked_update', return_value=None):
            self.assertIn("couldn't keep your answer", self.rpc('start', agent='opencode', folder='proj', prompt='x', trust=True)['error'])
        self.assertEqual(self.sb._acp_all(), [])

    def test_what_comes_while_it_runs_is_not_loaded(self):
        with self.oc.client(str(self.proj)) as c:
            self.assertEqual(c.env['OPENCODE_DISABLE_FILEWATCHER'], '1')


class SettingsTest(Base):
    def test_a_server_that_does_not_know_it(self):
        sid = self.begin()
        self.quiet(sid)
        self.on.discard('opencode_chats')
        self.told(options={'opencode_chats': False, 'acp_chats': True})
        self.assertIsNotNone(self.row(sid), 'off, but the server knows what it is')
        self.told(options={'acp_chats': True})
        self.assertIsNone(self.row(sid))
        self.assertFalse(self.sb.agent_conf()['opencode_answers'], 'and answering is off')
        self.assertEqual(self.sb.acp_or_nothing(time.time()).get('opencode'), None)
        self.assertEqual(self.rpc('start', agent='opencode', folder='proj', prompt='x')['error'], 'OpenCode is turned off in Switchboard.')

    def test_answers_have_a_switch_of_their_own(self):
        self.told(options={'opencode_chats': True}, agy_answers=True)
        self.assertEqual([self.sb.acp_gate_on(self.sb.ACP_AGENTS[a]) for a in ('antigravity', 'opencode')], [True, False])

    def test_cards_have_a_switch_for_each(self):
        self.on.clear()
        for on, want in (({'opencode_chats'}, [False, True]), ({'acp_chats', 'acp_cards'}, [True, False]), (set(), [False, False])):
            self.told(options={k: k in on for k in ('acp_chats', 'acp_cards', 'opencode_chats')})
            self.assertEqual([self.sb.acp_cards_on(self.sb.ACP_AGENTS[a]) for a in ('antigravity', 'opencode')], want)

    def test_a_refused_chat_needs_the_person_and_says_why_by_its_own_switches(self):
        self.on.clear()
        # (OpenCode first: both are the same made-up program, whose version is kept)
        both = {'opencode': (('opencode_chats',), 'opencode_answers', 'opencode'), 'antigravity': (('acp_chats', 'acp_cards'), 'agy_answers', '')}
        for agent, (mine, answers, be) in both.items():
            theirs = next(v[0] for k, v in both.items() if k != agent)
            line = self.sb.ACP_AGENTS[agent].words(self.sb.ACP_OFF_LINE)
            other = self.sb.ACP_AGENTS[agent].words(self.sb.ACP_NO_LINES['no'])  # its questions can't be shown at all
            says = lambda on, **kw: self.told(options={k: k in on for v in both.values() for k in v[0]}, **kw)  # noqa: E731
            marked = lambda sid: (lambda r: (r['state'], r.get('needs')))(self.row(sid))  # noqa: E731
            with self.subTest(agent), mock.patch.dict(os.environ, FAKE_ACP_BE=be):
                says(mine)
                sid = self.ok('job', id=self.ok('start', agent=agent, folder='proj', prompt='ask')['job'])['sid']
                self.sids.append(sid)
                self.quiet(sid)
                self.assertEqual(marked(sid), ('blocked', line), 'its own is the only one on')
                last = None
                for on, want in ((mine, ('blocked', line)), (theirs, ('blocked', other))):  # what changes while the question waits
                    says(mine, **{answers: True})
                    self.ok('say', sid=sid, text='ask')
                    card = until(lambda: next((a for a in self.ok('asks', sid=sid)['asks'] if a['id'] != last), None), 'it asks', 20)
                    last = card['id']
                    says(on, **{answers: False})
                    self.assertFalse(self.rpc('answer', sid=sid, id=last, choice='allow')['ok'])
                    self.quiet(sid)
                    self.assertEqual(marked(sid), want)

    def test_an_unknown_agent_never_starts(self):
        for agent in ('grok', 5, ['claude']):
            r = self.rpc('start', agent=agent, folder='proj', prompt='x')
            self.assertIn("doesn't know that chat's agent", r['error'])
        self.assertEqual(self.calls, [])

    def test_an_account_of_the_same_name(self):
        """Somebody called an account opencode before there was the agent."""
        with mock.patch.object(self.sb, 'any_account', side_effect=lambda a: {'id': a} if a == 'opencode' else None), \
                mock.patch.object(self.sb, 'account_login', return_value={'ok': True, 'token': 'theirs'}) as theirs:
            self.assertEqual(self.ok('account_login', account='opencode')['token'], 'theirs')
            self.assertEqual(theirs.call_count, 1)
            self.assertEqual(self.ok('accounts', agent='opencode')['opencode']['state'], 'ok')
            self.assertNotEqual(self.ok('account_login', account='opencode', agent='opencode')['token'], 'theirs')

    def test_signing_in_to_a_provider(self):
        d, ran = self.sb.login_take(self.ok('account_login', agent='opencode')['token']), []
        out = io.StringIO()
        self.sb.acp_who('opencode').term(d, watch=lambda argv, env: ran.append(argv[1:]) or 0, out=out)
        self.assertEqual(ran, [['auth', 'login', '--standalone']])
        self.assertTrue(self.sb.oc_wire(time.time())['models'])

    def test_install_and_update(self):
        own = '/x/.opencode/bin/opencode'
        self.assertEqual(self.sb.setup_argv('opencode', 'install')[-1], 'set -o pipefail; curl -fsSL https://opencode.ai/v2/install | bash')
        self.assertEqual(self.sb.setup_argv('opencode', 'update', (own, '2.6.7')), [own, 'upgrade'])
        self.assertEqual(self.sb.setup_argv('opencode', 'update', (own, '1.2.3'))[0], '/bin/bash', '1.x gets the new one')
        self.assertTrue(self.ok('agent_update', agent='opencode')['token'])


if __name__ == '__main__':
    unittest.main()
