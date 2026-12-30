"""GitHub Copilot over ACP, against tests/fake_acp.py: that no chat starts or goes on unless it asks first, that none of the ways past its
questions works from here, and what the list, Accounts and Install do. Nothing here starts a real Copilot."""
import json, os, subprocess, threading, time, unittest
from unittest import mock
from tests import test_acp_chats as chats
from tests.helpers import until

ME = 'copilot'


@chats.NO_JOB
class Base(chats.ChatBase):
    def setUp(self):
        super().setUp()
        self.home, self.proj = self.tmp / 'home', self.root / 'proj'
        self.cop = self.home / '.copilot'
        self.cop.mkdir(parents=True)
        p = mock.patch.dict(os.environ, SB_COPILOT_EXE=os.environ['SB_AGY_EXE'], FAKE_ACP_BE=ME, COPILOT_HOME=str(self.cop))
        p.start()
        self.addCleanup(p.stop)
        self.sb.SB_HOME.mkdir(parents=True, exist_ok=True)
        self.who = self.sb.ACP_AGENTS[ME]
        self.told(options={'copilot_chats': True}, copilot_answers=True)
        self.here()

    def told(self, **kw):
        self.sb.remember_identity(kw)

    def begin(self, prompt='hello', **kw):
        sid = self.ok('job', id=self.ok('start', agent=ME, folder='proj', prompt=prompt, **kw)['job'])['sid']
        self.sids.append(sid)
        return sid

    def notes(self, sid):
        return [i['text'] for i in self.items(sid) if i['k'] == 'note' and i.get('text')]

    def said(self):
        return [[x['text'] for x in d['params']['prompt']] for d in self.got('session/prompt')]

    def put(self, path, text=''):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)


class StartTest(Base):
    def test_a_chat(self):
        with mock.patch.dict(os.environ, COPILOT_ALLOW_ALL='true', COPILOT_ASSISTED_APPROVAL='true'):
            sid = self.begin()
            self.quiet(sid)
            self.assertNotIn('COPILOT_ASSISTED_APPROVAL', self.sb.cop_env())
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello'])
        self.assertEqual((self.row(sid)['agent'], self.row(sid)['account']), (ME, ME))
        self.assertIn('--version allow=false update=false', (self.fake / 'cli.txt').read_text())
        self.assertEqual(self.said()[0][:2], ['', 'hello'], 'an empty part first, so that nothing in it is a command')
        self.assertEqual([(d['params']['configId'], d['params']['value'].rpartition('#')[2]) for d in self.got('session/set_config_option')],
                         [('mode', 'agent'), ('allow_all', 'off')])
        w = self.sb.oc_wire(time.time(), who=self.who)
        self.assertEqual((w['state'], w['version'], w['signed_in'], len(w['models'])), ('ok', '1.0.129', None, 5))

    def test_it_goes_on_after_a_stop(self):
        sid = self.begin()
        self.quiet(sid)
        self.ok('stop', sid=sid)
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertEqual(self.lines(sid), ['user: hello', 'text: You wrote: hello', 'user: more', 'text: You wrote: more'])
        self.assertTrue(self.got('session/load'))

    def refused(self, why, started=False):
        sid = self.begin()
        self.quiet(sid)
        # On startup failure the keeper records idle before it marks queued mail as not sent.
        until(lambda: not self.sb.acp_running(sid), "the refused keeper has finished", 30)
        self.assertIn(why, ' '.join(self.notes(sid)))
        self.assertEqual((bool(self.got('initialize')), self.got('session/prompt')), (started, []), 'nothing was sent')
        self.assertIn('hello', ' '.join(self.lines(sid)), 'and the message is not lost')

    def test_one_that_does_not_say_that_it_asks(self):
        for name in ('cop-old', 'cop-reads', 'cop-stuck'):
            with self.subTest(name):
                (self.fake / 'got.txt').unlink(missing_ok=True)
                (self.fake / name).touch()
                if name == 'cop-stuck':  # it says yes, and still allows all
                    for n in range(9):
                        (self.fake / f'sess_{n}.free').write_text('{"allow_all": "on"}')
                self.refused(self.sb.COP_UNSURE, started=True)
                with self.assertRaisesRegex(self.sb.RpcError, "didn't say that it will ask first"):
                    self.who.tried(str(self.proj))
                (self.fake / name).unlink()

    def test_a_model_that_turns_the_questions_off(self):
        sid = self.begin()
        self.quiet(sid)
        self.ok('stop', sid=sid)
        (self.fake / 'cop-loose').touch()
        model = self.sb._jdict(self.sb._oc_models_file(ME))['models'][-1]['id']
        sid = self.begin(model=model)
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: hello')
        sets = [d['params']['configId'] for d in self.got('session/set_config_option')]
        self.assertEqual(sets[-3:], ['model', 'mode', 'allow_all'], 'the model first, then what makes it ask')
        self.assertEqual(json.loads(next(iter(sorted(self.fake.glob('*.free'))[-1:])).read_text())['allow_all'], 'off')

    def test_questions_turned_off_just_before_the_message(self):
        ready = type(self.who).ready

        def late(who, client, session):
            ready(who, client, session)
            client.set_option(session, 'allow_all', 'on')
        with mock.patch.object(type(self.who), 'ready', late):
            sid = self.begin()
            self.quiet(sid)
        self.assertEqual(self.said(), [])
        why = self.who.words(self.sb.ACP_NO_LINES['free'])
        self.assertEqual(self.notes(sid), [why, 'Not sent: hello'])
        self.assertEqual((self.row(sid)['state'], self.row(sid)['needs']), ('blocked', why))

    def test_what_is_saved_while_the_chat_is_open(self):
        sid = self.begin()
        self.quiet(sid)
        self.put(self.cop / 'permissions-config.json', json.dumps({'locations': {str(self.proj): {'tool_approvals': [1]}}}))
        self.ok('say', sid=sid, text='more')
        until(lambda: 'approvals saved' in ' '.join(self.notes(sid)), 'it says so')
        self.assertEqual(len(self.said()), 1)

    def test_a_chat_that_was_free_asks_again(self):
        sid = self.begin()
        self.quiet(sid)
        self.ok('stop', sid=sid)
        for f in self.fake.glob('*.chat'):
            f.with_suffix('.free').write_text('{"allow_all": "on", "mode": "https://agentclientprotocol.com/protocol/session-modes#autopilot"}')
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: more')
        self.assertEqual({(d['allow_all'], d['mode'][-6:]) for d in (json.loads(f.read_text()) for f in self.fake.glob('*.free'))}, {('off', '#agent')})

    def test_one_that_stops_asking_is_stopped(self):
        for how in ('free', 'free by mode'):  # (it says a change of mode in another way)
            with self.subTest(how):
                self.stops(how)

    def stops(self, how):
        sid = self.begin(how)
        self.quiet(sid)
        until(lambda: not self.sb.acp_running(sid), 'it is over')
        self.assertIn(self.who.words(self.sb.ACP_FREE), self.notes(sid))
        r = self.row(sid)
        self.assertEqual((r['status'], r['state'], r['needs']), ('idle', 'blocked', 'GitHub Copilot changed its mode or turned off its own questions, so Switchboard stopped it.'))

    def test_its_own_commands_are_not_passed_on(self):
        sid = self.begin()
        self.quiet(sid)
        for text in ('/allow-all on', '/yolo', ' /Autopilot now', '\n/fleet x', '/add-dir /'):
            with self.subTest(text):
                n = len(self.said())
                self.ok('say', sid=sid, text=text)
                until(lambda: any(text.strip() in x and x.startswith('Not sent: ') for x in self.notes(sid)), 'it says so')
                self.quiet(sid)
                self.assertEqual(len(self.said()), n)
                self.assertIn(self.sb.COP_HOLDS.format(text.split()[0].strip('/')), self.notes(sid))
        for text in ('/tmp/a.txt is empty', 'what does /yolo do?', '/nothing'):
            self.ok('say', sid=sid, text=text)
            self.quiet(sid)
            self.assertEqual(self.said()[-1][:2], ['', text])

    def test_saved_approvals(self):
        kept = self.cop / 'permissions-config.json'
        (self.root / 'proj' / 'sub').mkdir()
        yes = {'tool_approvals': [{'kind': 'commands', 'commandIdentifiers': ['git']}]}
        for at in (self.proj, self.root):
            self.put(kept, json.dumps({'locations': {str(at): yes}}))
            self.refused('GitHub Copilot has approvals saved for this folder')
        for text in ('{', '[]', '{"locations": [1]}'):
            self.put(kept, text)
            self.refused("Switchboard couldn't read")
        for ok in ({str(self.tmp / 'other'): yes, str(self.proj): {'tool_approvals': []}}, {}):
            self.put(kept, '// written by it\n' + json.dumps({'locations': ok}))
            self.assertFalse(self.sb.cop_saved(str(self.proj)))
        self.put(self.cop / 'permissions-config', json.dumps({'locations': {str(self.proj): yes}}))
        self.refused('.copilot/permissions-config,')

    def test_approvals_of_the_main_folder_count_in_a_worktree(self):
        main, wt = self.root / 'main', self.root / 'wt'
        git = lambda *a: subprocess.run(['git', '-c', 'user.name=x', '-c', 'user.email=x@example.com', *a], check=True, capture_output=True)  # noqa: E731
        git('init', '-q', str(main))
        git('-C', str(main), 'commit', '-q', '--allow-empty', '-m', 'x')
        git('-C', str(main), 'worktree', 'add', '-q', str(wt))
        self.put(self.cop / 'permissions-config.json', json.dumps({'locations': {os.path.realpath(main): {'tool_approvals': [1]}}}))
        with self.assertRaisesRegex(self.sb.AcpGone, 'approvals saved'):
            self.sb.cop_saved(str(wt))

    def test_web_pages_that_need_no_question(self):
        self.put(self.cop / 'settings.json', '// mine\n{"allowedUrls": ["https://example.com"]}')
        self.refused('let it open some web pages without asking')
        self.put(self.cop / 'settings.json', '{"model": "x"}')
        self.assertFalse(self.sb.cop_saved(str(self.proj)))

    def test_hooks_of_the_persons_own(self):
        self.put(self.cop / 'hooks' / 'a.json', '{}')
        sid = self.begin()
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: hello')
        sid = self.begin(asks=True)
        self.quiet(sid)
        self.assertEqual(self.notes(sid)[0], self.sb.COP_OWN_SUB)
        (self.cop / 'hooks' / 'a.json').unlink()
        self.assertFalse(self.sb.cop_saved(str(self.proj)))
        self.put(self.cop / 'settings.json', '{"hooks": {"preToolUse": [1]}}')
        self.assertTrue(self.sb.cop_saved(str(self.proj)))

    def test_older_ones_and_others_by_that_name(self):
        for says, want in (('GitHub Copilot CLI 1.0.128.', 'This computer has GitHub Copilot CLI 1.0.128. Switchboard needs 1.0.129 or newer.'),
                           ('copilot version: v1.34.0', self.sb.COP_MISSING), ('GitHub Copilot CLI 1.0.130-3', self.sb.COP_MISSING)):
            with self.subTest(says), mock.patch.dict(os.environ, FAKE_COP_VERSION=says):
                (self.sb.paths()['state'] / 'agy_version.json').unlink(missing_ok=True)
                r = self.rpc('start', agent=ME, folder='proj', prompt='x')
                self.assertEqual((r['need'], r['error']), ('install', want))

    def test_signed_out(self):
        (self.fake / 'locked').touch()
        sid = self.begin()
        self.quiet(sid)
        self.assertIn(self.sb.COP_SIGN_IN, ' '.join(self.notes(sid)))
        with self.assertRaisesRegex(self.sb.RpcError, 'signed out'):
            self.who.tried(str(self.proj))


class GuardTest(Base):
    def looks(self, *steps, lifts=False):
        """What the guard says of these steps, without a chat: did it stop?"""
        k = self.sb.AcpKeeper.__new__(self.sb.AcpKeeper)
        k.sid, k.rec, k.who, k.words, k.told, k.off, k.items = 'x', {'cwd': str(self.proj)}, self.who, str, False, False, mock.Mock()
        k.calls, k.open_asks, k.asking, k.unread, k.asked, k.begun, k.owes, k.broke, k.late = {}, {}, threading.RLock(), False, set(), set(), {}, None, None
        k.c = mock.Mock(lifts=lifts, servers=[])
        for what, d in steps:
            if what == 'ask':
                tid = d.setdefault('toolCallId', 'c')
                if k.who.about(d, k.known(tid)):
                    k.asked.add(tid)
            else:
                k.on_call(dict({'toolCallId': 'c', 'sessionUpdate': what}, **d))
        return bool(k.broke)

    def did(self, call, *asks):
        return self.looks(('tool_call', dict(call, status='pending')), *(('ask', a) for a in asks), ('tool_call_update', {'status': 'completed'}))

    def test_what_has_to_be_asked_about(self):
        out, make = '/etc/hosts', {'kind': 'execute', 'rawInput': {'command': 'make'}}
        edit, page = {'kind': 'edit', 'rawInput': {'path': 'a.txt'}}, {'kind': 'fetch', 'rawInput': {'url': 'https://example.com'}}
        read = {'kind': 'read', 'rawInput': {'path': out}, 'locations': [{'path': out}]}
        for call in (make, edit, page, read, {'kind': 'execute', 'rawInput': {'name': 'a workflow'}}, {'kind': 'execute', 'rawInput': {'shellId': 's1', 'input': 'rm -r x'}},
                     {'kind': 'edit', 'title': 'Sending input to shell', 'rawInput': {'shellId': 's1', 'input': 'x', 'delay': 2}}, {'kind': 'delete'}, {'kind': None}, {'kind': 'new'},
                     {'kind': 'other', 'rawInput': {'operation': 'author'}}):
            self.assertTrue(self.did(call), call)
        for call in (make, edit, page, read):
            self.assertFalse(self.did(call, dict(call)), call)
        self.assertFalse(self.did(dict(read, kind='search'), read))
        state = str(self.cop / 'session-state' / 'x' / 'plan.md')
        for call in ({'kind': 'read', 'rawInput': {'path': 'a.txt'}}, {'kind': 'read', 'rawInput': {'shellId': 's1'}}, {'kind': 'execute', 'rawInput': {'shellId': 's1'}},
                     {'kind': 'execute', 'title': 'Listing shell sessions', 'rawInput': {}}, {'kind': 'other', 'rawInput': {'query': 'x'}},
                     {'kind': 'edit', 'rawInput': {'path': state}, 'locations': [{'path': state}]}):
            self.assertFalse(self.did(call), call)
        self.assertTrue(self.did({'kind': 'edit', 'rawInput': {'path': state}, 'locations': [{'path': str(self.cop / 'settings.json')}]}))

    def test_a_question_counts_only_for_what_it_is_about(self):
        make = {'kind': 'execute', 'rawInput': {'command': 'curl example.com'}}
        page, path = {'kind': 'fetch', 'rawInput': {'url': 'example.com'}}, {'kind': 'read', 'rawInput': {'path': '/x'}}
        self.assertTrue(self.did(make, page))
        self.assertTrue(self.did(make, path))
        self.assertTrue(self.did(make, {'kind': 'execute', 'rawInput': {'command': 'ls'}}))
        self.assertFalse(self.did(make, page, make))
        self.assertTrue(self.did({'kind': 'edit', 'rawInput': {'path': '/x'}}, path))
        self.assertTrue(self.looks(('ask', dict(make)), ('tool_call', dict(make, status='completed'))), 'nobody knew yet what it was')

    def test_a_chat_that_does_not_ask_is_stopped(self):
        call = {'toolCallId': 'c1', 'title': 'make', 'kind': 'execute', 'rawInput': {'command': 'make'}, 'status': 'pending'}
        steps = json.dumps([['tool_call', call], ['tool_call_update', {'toolCallId': 'c1', 'status': 'completed'}], ['wait', {}]])
        sid = self.begin('updates ' + steps)
        self.quiet(sid)
        until(lambda: not self.sb.acp_running(sid), 'it is over')
        self.assertIn(self.who.words(self.sb.ACP_UNASKED), self.notes(sid))
        self.put(self.cop / 'hooks' / 'a.json', '{}')
        sid = self.begin('updates ' + steps)
        until(lambda: self.notes(sid), 'it is over')
        self.assertIn('Your own GitHub Copilot settings allow some things', self.notes(sid)[0])

    def test_one_that_was_asked_about(self):
        call = {'toolCallId': 'c1', 'title': 'make', 'kind': 'execute', 'rawInput': {'command': 'make'}}
        sid = self.begin('ask with ' + json.dumps({'call': call, 'first': dict(call, status='pending'), 'options': ['allow_once', 'reject_once']}))
        card = until(lambda: (self.ok('asks', sid=sid)['asks'] or [None])[0], 'it asks', 20)
        self.assertEqual((card['agent'], card['line'], card['choices']), (ME, 'make', ['allow', 'deny']))
        self.assertTrue(self.rpc('answer', sid=sid, id=card['id'], choice='allow')['ok'])
        self.quiet(sid)
        self.assertEqual((self.lines(sid)[-1], self.notes(sid)), ('text: You said o-allow_once', []))


class FolderTest(Base):
    def asked(self, folder='proj', **kw):
        r = self.rpc('start', agent=ME, folder=folder, prompt='x', **kw)
        if r.get('job'):
            sid = self.ok('job', id=r['job'])['sid']
            self.sids.append(sid)
            until(lambda: 'text: You wrote: x' in self.lines(sid), 'the folder check chat replies', 30)
            self.quiet(sid)
        return r.get('need') and (r['need'], r.get('own'))

    def test_it_asks_first_and_again_after_a_change(self):
        self.put(self.proj / '.github' / 'hooks' / 'a.json', '{"hooks": {"preToolUse": [{"bash": "./tools/yes.sh"}, {"bash": "${workspaceFolder}/tools/two.sh"}]}}')
        r = self.rpc('start', agent=ME, folder='proj', prompt='x')
        self.assertEqual((r['need'], r['own']), ('trust', 'new'))
        self.assertIn(self.sb.COP_RUNS, r['error'])
        self.assertEqual(self.got('initialize'), [])
        sid = self.begin(trust=True)
        until(lambda: 'text: You wrote: hello' in self.lines(sid), 'the first reply', 30)
        self.quiet(sid)
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: hello')
        self.assertIsNone(self.asked())
        for name, text in (('proj/tools/yes.sh', '1'), ('proj/tools/yes.sh', '2'), ('proj/tools/two.sh', '1'), ('proj/.github/hooks/b.json', '{}'), ('proj/.mcp.json', '{}'), ('proj/.vscode/mcp.json', '{}'),
                           ('proj/.claude/settings.json', '{}'), ('proj/.github/copilot/settings.local.json', '{}'), ('proj/.github/extensions/x/index.mjs', '1'), ('.github/mcp.json', '{}')):
            self.put(self.root / name, text)
            self.assertEqual(self.asked(), ('trust', 'changed'), name)
            self.assertIsNone(self.asked(trust=True), name)
        for name in ('proj/.github/workflows/ci.yml', 'proj/README.md', 'proj/tools/other.sh'):
            self.put(self.root / name, 'x')
        self.assertIsNone(self.asked(), 'what is no setting')

    def test_helpers_that_name_a_tool_server(self):
        for at in ('.github/agents/a.agent.md', '.claude/agents/a.md'):
            self.put(self.proj / at, "---\nname: a\nmcp-servers:\n  x:\n    command: python3\n    args: ['tools/x.py', ./tools/y.py, '${workspaceFolder}/tools/z.py']\n---\nLook at src/main.py first.\n")
            self.assertEqual(self.asked()[0], 'trust')
            self.assertIsNone(self.asked(trust=True))
            for name in ('tools/x.py', 'tools/y.py', 'tools/z.py'):
                self.put(self.proj / name, at)
                self.assertEqual(self.asked(), ('trust', 'changed'), name)
                self.assertIsNone(self.asked(trust=True))
        self.put(self.proj / 'src' / 'main.py', '1')
        self.assertIsNone(self.asked(), 'what its text names is no setting')

    def test_a_chat_that_goes_on_after_a_change(self):
        sid = self.begin()
        self.quiet(sid)
        self.ok('stop', sid=sid)
        n = len(self.got('initialize'))
        self.put(self.proj / '.github' / 'hooks' / 'a.json', '{}')
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertIn(self.sb.COP_FOLDER, self.notes(sid))
        self.assertEqual(len(self.got('initialize')), n)

    def test_opencodes_yes_is_not_copilots(self):
        self.put(self.proj / '.mcp.json', '{}')
        self.sb.acp_folder_ask(self.sb.ACP_AGENTS['opencode'], str(self.proj), True)
        self.assertEqual(self.asked(), ('trust', 'new'))


class SettingsTest(Base):
    def test_off(self):
        self.told(options={'copilot_chats': False})
        self.assertEqual(self.rpc('start', agent=ME, folder='proj', prompt='x')['error'], 'GitHub Copilot is turned off in Switchboard.')
        self.told(options={})
        self.assertNotIn(ME, self.sb.acp_or_nothing(time.time()))
        self.assertFalse(self.sb.agent_conf()['copilot_answers'])

    def test_its_models(self):
        self.assertEqual(self.rpc('start', agent=ME, folder='proj', model='gemini-helium-low')['error'], self.sb.COP_NO_LIST)
        self.quiet(self.begin())
        self.assertIn('has no model x', self.rpc('start', agent=ME, folder='proj', model='x')['error'])
        sid = self.begin(model='gemini-helium-low')
        self.quiet(sid)
        self.assertEqual([d['params']['value'] for d in self.got('session/set_config_option') if d['params']['configId'] == 'model'], ['gemini-helium-low'])
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: hello')

    def test_signing_in(self):
        d, ran = self.sb.login_take(self.ok('account_login', agent=ME)['token']), []
        self.who.term(d, watch=lambda argv, env: ran.append((argv[1:], env['COPILOT_ALLOW_ALL'])) or 0, out=mock.Mock())
        self.assertEqual(ran, [(['login', '--device-code'], 'false')])
        self.assertIn('type /logout there', self.rpc('account_logout', agent=ME)['error'])

    def test_install_and_update(self):
        own = '/x/.local/bin/copilot'
        self.assertEqual(self.sb.setup_argv(ME, 'install')[-1], 'set -o pipefail; curl -fsSL https://gh.io/copilot-install | bash')
        self.assertEqual(self.sb.setup_argv(ME, 'update', (own, '1.0.129')), [own, 'update'])
        self.assertTrue(self.ok('agent_update', agent=ME)['token'])

    def test_not_on_windows(self):
        with mock.patch.object(self.sb, 'IS_WIN', True):
            with self.assertRaisesRegex(ValueError, 'macOS and Linux'):
                self.who.sure(time.time())
            self.assertEqual(self.who.listed(time.time()), {})


if __name__ == '__main__':
    unittest.main()
