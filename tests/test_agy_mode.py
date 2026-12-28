"""An Antigravity chat only gets a message in agy's mode that asks (#797). Against tests/fake_acp.py, which starts in auto, as Google's
docs say of agy, and goes back to it with every change of model."""
import json, unittest
from unittest import mock
from tests.helpers import until
from tests.test_acp_chats import NO_JOB
from tests.test_agy_model import NO_WIN, ModelBase


class ModeTest(ModelBase):
    def setUp(self):
        super().setUp()
        # A checkout or temp folder below a real profile can inherit its .gemini rules.
        outside = set(self.tmp.parents)
        exists, listing = self.sb.os.path.lexists, self.sb._agy_dir

        self.inherited_rules = any(exists(d / name) for d in outside
                                   for name in ('.gemini', '.agents', '.agent', '_agents', '_agent'))

        def local(path):
            if getattr(path, 'name', '') == '.gemini' and path.parent in outside:
                return False
            return exists(path)

        def folders(path, *args):
            return [] if path.parent in outside else listing(path, *args)

        for patch in (mock.patch.object(self.sb.os.path, 'lexists', local),
                      mock.patch.object(self.sb, '_agy_dir', folders)):
            patch.start()
            self.addCleanup(patch.stop)

    def start(self, prompt='hello', **kw):
        if self.inherited_rules and kw.get('asks'):
            self.here()  # the keeper needs the same isolated view of parent folders
        return super().start(prompt, **kw)

    def order(self):
        """What agy was sent that matters here, in turn."""
        out = []
        for d in map(json.loads, (self.fake / 'got.txt').read_text().splitlines()):
            if d.get('method') == 'session/set_config_option':
                out.append('{configId}={value}'.format(**d['params']))
            elif d.get('method') in ('session/new', 'session/load', 'session/resume', 'session/prompt'):
                out.append(d['method'][8:])
        return out

    def mode(self):
        return [f.read_text() for f in self.fake.glob('*.mode')]

    def test_before_every_message(self):
        sid = self.start('hello')
        self.quiet(sid)
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertEqual(self.order(), ['new', 'mode=default', 'prompt', 'mode=default', 'prompt'])
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: more')

    @NO_WIN
    def test_after_a_change_of_model(self):
        sid = self.start('hello')
        self.quiet(sid)
        self.change(sid, model='gemini-helium', effort='low')
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertEqual(self.order()[-4:], ['model=gemini-helium', 'thought_level=low', 'mode=default', 'prompt'])
        self.assertEqual(self.mode(), ['default'])

    def test_after_a_restart(self):
        sid = self.start('hello')
        self.quiet(sid)
        self.ok('stop', sid=sid)
        until(lambda: not self.sb.acp_running(sid), 'it is over')
        for f in self.fake.glob('*.mode'):
            f.write_text('auto')
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertIn(self.order()[-3], ('load', 'resume'))
        self.assertEqual(self.order()[-2:], ['mode=default', 'prompt'])
        self.assertEqual(self.mode(), ['default'])

    def not_sent(self, sid):
        until(lambda: any(x == 'Not sent: hello' for x in self.notes(sid)), 'it says so')
        self.assertEqual(self.texts(), [])
        self.assertIn(self.sb.AGY_UNSURE, self.notes(sid))

    def notes(self, sid):
        return [x.partition(': ')[2] for x in self.lines(sid) if x.startswith('note: ')]

    def test_a_mode_that_does_not_change(self):
        (self.fake / 'mode-stuck').touch()
        self.not_sent(self.start('hello'))

    def test_no_mode_to_read(self):
        (self.fake / 'no-modes').touch()
        self.not_sent(self.start('hello'))

    @NO_JOB
    def test_turned_off_just_before_the_message(self):
        self.here()
        who = self.sb.ACP_AGENTS['antigravity']
        ready = type(who).ready

        def late(who, client, session):
            ready(who, client, session)
            client.set_option(session, 'mode', 'accept-edits')
        with mock.patch.object(type(who), 'ready', late):
            sid = self.start('hello')
            until(lambda: 'Not sent: hello' in self.notes(sid), 'it says so')
            self.quiet(sid)
        self.assertEqual(self.texts(), [])
        self.assertEqual((self.row(sid)['state'], self.row(sid)['needs']), ('blocked', self.sb.ACP_NO_LINES['free']))

    def test_one_that_leaves_the_mode_is_stopped(self):
        for how in ('mode auto', 'mode auto alone', 'mode accept-edits', 'mode something-new'):  # any name we don't know may not ask
            with self.subTest(how):
                sid = self.start(how)
                until(lambda: self.sb.ACP_FREE in self.notes(sid), 'it says so')
                until(lambda: not self.sb.acp_running(sid), 'it is over')
                r = self.row(sid)
                self.assertEqual((r['status'], r['state'], r['needs']), ('idle', 'blocked', self.sb.ACP_NO_LINES['free']))

    def test_plan_only_reads(self):
        for how in ('mode plan', 'mode plan alone'):
            sid = self.start(how)
            self.quiet(sid)
            self.assertNotIn(self.sb.ACP_FREE, self.notes(sid))
            self.ok('say', sid=sid, text='more')
            self.quiet(sid)
            self.assertEqual(self.order()[-2:], ['mode=default', 'prompt'])

    def mine(self, d, name='antigravity-cli/settings.json'):
        p = self.sb.user_home() / '.gemini' / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(d if isinstance(d, str) else json.dumps(d), encoding='utf-8')
        return p

    def key(self):
        return self.sb.agy_lifts(str(self.root / 'proj'))[1]

    def refused(self, sid, text):
        until(lambda: f'Not sent: {text}' in self.notes(sid), 'it says so')
        until(lambda: not self.sb.acp_running(sid), 'it is over')
        self.assertIn(self.sb.AGY_OWN_SUB, self.notes(sid))
        self.assertNotIn(text, self.texts())

    def test_a_chat_that_another_chat_starts_needs_a_yes_to_the_persons_rules(self):
        p = self.mine({'permissions': {'allow': ['command(git status)']}})
        was = p.read_bytes()
        self.refused(self.start('one', asks=True), 'one')
        self.refused(self.start('two', asks=True, lifts='of something else'), 'two')
        sid = self.start('three', asks=True, lifts=self.key())
        self.quiet(sid)
        self.assertEqual(self.texts(), ['three'])
        sid = self.start('four')
        self.quiet(sid)
        self.assertEqual(self.texts(), ['three', 'four'], 'one that the person starts keeps their rules')
        self.assertEqual(p.read_bytes(), was)

    def test_a_rule_that_comes_later_counts_before_the_next_message(self):
        sid = self.start('one', asks=True)
        self.quiet(sid)
        self.assertEqual(self.texts(), ['one'])
        self.assertTrue(self.sb.acp_running(sid), 'the chat is still open')
        self.mine({'toolPermission': 'always-proceed'})
        self.ok('say', sid=sid, text='two')
        self.refused(sid, 'two')
        self.ok('say', sid=sid, text='three')  # the person writes there: no yes for the chat
        self.refused(sid, 'three')
        self.ok('say', sid=sid, text='four', lifts=self.key())
        self.quiet(sid)
        self.ok('say', sid=sid, text='five')
        self.quiet(sid)
        self.assertEqual(self.texts(), ['one', 'four', 'five'])

    def test_what_may_let_it_act_without_a_question(self):
        self.assertEqual(self.sb.agy_lifts(str(self.root / 'proj')), ([], ''))
        for d in ({}, '', {'toolPermission': 'request-review'}, {'toolPermission': 'strict'}, {'permissions': {'ask': ['command(*)'], 'deny': ['mcp(*)'], 'allow': []}},
                  {'permissions': {'allow': ['mcp(switchboard/user_todo)']}}, {'trustedWorkspaces': ['/w'], 'allowNonWorkspaceAccess': False, 'agentMode': 'auto'}):
            self.mine(d)
            self.assertEqual(self.key(), '', d)
        seen = set()
        for d in ({'permissions': {'allow': ['command(ls)']}}, {'permissions': {'allow': ['command(ls)', 'odd']}}, {'toolPermission': 'always-proceed'},
                  {'toolPermission': 'proceed-in-sandbox'}, {'toolPermission': 'a newer one'}, {'toolPermission': ['x']}, {'allowNonWorkspaceAccess': True},
                  {'permissionGrants': {'allow': ['x']}}, {'permissions': ['x']}, {'permissions': {'allow': 'x'}}, {'permissions': {'allow': [1]}},
                  {'permissions': {'always': ['x']}}, '{broken', '[]'):
            p = self.mine(d)
            seen.add(self.key())
            self.assertNotIn('', seen, d)
        self.assertEqual(len(seen), 14, 'each is a question of its own')
        self.assertEqual(self.key(), self.key())
        p.unlink()
        for name in ('config/config.json', 'config/projects/p.json'):
            for d, free in ({'plugins': {'x': 1}}, True), ({'permissionGrants': {'allow': [], 'deny': ['command(ls)']}}, True), ({'permissionPreset': 'request-review'}, True), \
                    ({'permissionPreset': 'turbo'}, False), ({'a': [{'globalPermissionGrants': {'allow': ['command(ls)']}}]}, False), ('{broken', False):
                p = self.mine(d, name)
                self.assertEqual(not self.key(), free, (name, d))
            p.unlink()
        self.mine({'mcpServers': {'files': {'command': 'x'}}}, 'config/mcp_config.json')
        self.assertEqual(self.key(), '')
        self.mine({'mcpServers': {'files': {'command': 'x', 'autoApprove': ['*']}}}, 'config/mcp_config.json')
        self.assertTrue(self.key())

    def test_hooks_and_plugins_count_with_what_is_in_them(self):
        proj, home = self.root / 'proj', self.sb.user_home()
        proj.mkdir(parents=True, exist_ok=True)
        for p in (home / '.gemini/config/hooks.json', home / '.gemini/config/plugins/x/hooks.json', home / '.gemini/antigravity-cli/plugins/x/a/hooks.json',
                  home / '.gemini/antigravity-cli/hooks.json', home / '.gemini/config/new.json', proj / '.agents/hooks.json', proj / '.gemini/x'):
            made = [d for d in p.parents if not d.exists()]
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text('{}')
            one = self.key()
            self.assertTrue(one, p)
            self.assertEqual(self.key(), one)
            p.write_text('{"a": 1}')
            self.assertNotIn(self.key(), ('', one), p)
            p.unlink()
            for d in made:
                d.rmdir()
        (proj / '.agents' / 'skills').mkdir(parents=True)
        self.assertEqual(self.key(), '', 'text for the model')

    def test_a_large_plugin_folder_has_a_lasting_fingerprint(self):
        from tests.helpers import fixture_symlink
        d = self.sb.user_home() / '.gemini/config/plugins/x/node_modules'
        d.mkdir(parents=True)
        for i in range(2100):
            (d / f'{i}.js').write_text('1')
        with self.subTest(link='plugin loop'):
            fixture_symlink(d.parent, d / 'back', target_is_directory=True)
        one = self.key()
        self.assertTrue(one)
        self.assertEqual(self.key(), one)
        sid = self.start('hello', asks=True, lifts=one)
        self.quiet(sid)
        self.assertEqual(self.texts(), ['hello'], 'a yes to it starts the chat')
        (d / '7.js').write_text('22')
        self.assertNotIn(self.key(), ('', one, None))
        self.assertIsNone(self.sb._agy_print(d, most=2000))

    @NO_JOB
    def test_what_cannot_be_opened_is_named(self):
        self.here()
        self.mine('{}', 'config/plugins/x/hooks.json')
        with mock.patch.object(self.sb, '_agy_print', return_value=None):
            r = self.ok('chat_rules', agent='antigravity', folder='proj')
            self.assertEqual((r['lifts'], [x['text'] for x in r['rules']]), (None, ['~/.gemini/config/plugins']))
            sid = self.start('hello', asks=True)
            until(lambda: 'Not sent: hello' in self.notes(sid), 'it says so')
            self.quiet(sid)
        self.assertIn(self.sb.AGY_OWN_SHUT.format('~/.gemini/config/plugins'), self.notes(sid))
        self.assertEqual(self.texts(), [])

    def test_what_the_server_is_told(self):
        self.mine({'permissions': {'allow': ['command(git status)']}, 'toolPermission': 'proceed-in-sandbox'})
        r = self.ok('chat_rules', agent='antigravity', folder='proj')
        self.assertEqual([x['text'] for x in r['rules']], ['Tool Permission: proceed-in-sandbox', 'Allowed: command(git status)'])
        self.assertEqual(r['lifts'], self.key())

    STEP = {'command': ('execute', {'CommandLine': 'date'}), 'file': ('edit', {'Path': 'new.txt', 'Content': 'x'}),
            'tool': ('execute', {'ServerName': 'files', 'ToolName': 'write', 'Arguments': {}})}

    def did(self, kind, inp, end='completed', hold=False, **kw):
        """A chat in which this ran as agy 1.6.4 shows it when nothing asked: was it stopped?"""
        steps = [['tool_call', {'toolCallId': 'c', 'title': 'x', 'kind': kind, 'status': 'in_progress', 'rawInput': inp}],
                 ['tool_call_update', {'toolCallId': 'c', 'status': end}]]
        sid = self.start('updates ' + json.dumps(steps + [['wait', {}]] * hold), **kw)
        self.quiet(sid)
        until(lambda: not self.sb.acp_running(sid) or self.lines(sid)[-1] == 'text: Done', 'it is over')
        return self.sb.ACP_UNASKED in self.notes(sid)

    def test_what_ran_without_a_question_stops_a_chat_that_another_chat_started(self):
        for name, (kind, inp) in self.STEP.items():
            self.assertTrue(self.did(kind, inp, hold=True, asks=True), name)
            self.assertFalse(self.did(kind, inp), f'{name}: the person started it')
        self.assertFalse(self.did(*self.STEP['command'], end='failed', asks=True))
        self.assertFalse(self.did('read', {'Path': 'a.txt'}, asks=True))
        self.mine({'permissions': {'allow': ['command(date)']}})
        self.assertFalse(self.did(*self.STEP['command'], asks=True, lifts=self.key()), 'the person said yes to that')

    def test_what_agy_asks_about(self):
        cwd, own = str(self.root / 'proj'), self.sb.user_home() / '.gemini' / 'antigravity-cli'
        for kind, inp, want in (*((k, i, True) for k, i in self.STEP.values()), ('execute', {}, None), ('execute', {'CommandId': '1'}, False), ('edit', {}, None),
                                ('execute', {'ServerName': 'switchboard', 'ToolName': 'user_todo', 'Arguments': {}}, False), ('read', {'Path': '/x'}, False),
                                ('edit', {'Path': str(own / 'notes' / 'plan.md')}, False), ('edit', {'Path': str(own / 'settings.json')}, True),
                                ('edit', {'Path': str(own / 'plugins' / 'x')}, True), ('delete', {'Path': str(own / 'notes' / '..' / 'settings.json')}, True)):
            self.assertIs(self.sb.agy_needs({'name': 'call_mcp_tool', 'kind': kind, 'rawInput': inp}, cwd), want, (kind, inp))

    def test_the_app_can_tell(self):
        self.assertIn('agy_asks', self.sb.AGENT_FEATURES)


if __name__ == '__main__':
    unittest.main()
