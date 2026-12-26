"""Programs macOS may still ask about (#658): made-up files with a made-up mark, and stand-ins that write down each time they run."""
import io, json, os, time, unittest
from unittest import mock
from tests.test_codex import CodexBase, NOW
from tests.test_rpc import fresh_sb

WIN = os.name == 'nt'

DOWNLOADED, OPENED = '0381;6b2ec774;;', '03c1;6b2ec774;;'  # the mark before and after somebody chose Open
SID = '11111111-2222-4333-8444-555555555555'
CLAUDE_FIRST, CODEX_FIRST = (f'macOS may ask before it opens {name}: open Terminal on that Mac, run {cmd} once and choose Open, then try again.'
                             for name, cmd in (('Claude Code', 'claude'), ('Codex', 'codex')))


@unittest.skipIf(WIN, 'only macOS marks downloads, and the stand-ins are shell scripts')
class HeldTest(CodexBase):
    def setUp(self):
        super().setUp()
        self.sb = fresh_sb(self.tmp)  # with the real run_claude_cmd
        self.sb.trigger_launcher = lambda: None
        self.sb.signed_in_now = lambda *a: True
        self.marks, self.log = {}, self.tmp / 'ran'
        os.environ.pop('SB_CODEX_EXE')  # (CodexBase puts it back)
        self.patches = (mock.patch.object(self.sb, 'ON_MAC', True), mock.patch.object(self.sb, '_mac_mark', lambda p: self.marks.get(p)),
                        mock.patch.object(self.sb, '_codex_candidates', lambda: [p for p in (str(self.home / 'a' / 'codex'),) if os.path.isfile(p)]),
                        mock.patch.dict(os.environ, HOME=str(self.home), PATH=f'{self.home}/a:/usr/bin:/bin'))
        for p in self.patches:
            p.start()

    def tearDown(self):
        for p in reversed(self.patches):  # before CodexBase puts its own variables back
            p.stop()
        super().tearDown()

    def put(self, rel, says, mark=DOWNLOADED):
        p = self.home / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(f'#!/bin/sh\necho "$0 $*" >> {self.log}\ncase "$1" in agents) echo "[]";; *) echo "{says}";; esac\n')
        p.chmod(0o755)
        self.marks[str(p)] = mark
        return str(p)

    def ran(self):
        return self.log.read_text().splitlines() if self.log.exists() else []

    def ask(self, verb, **kw):
        return self.sb.rpc(dict(kw, verb=verb), time.time(), agents=[])

    def queue(self):
        return sorted(p.name for p in self.sb.paths_q()['queue'].glob('*.json'))

    def test_a_claude_chat_says_what_to_do_before_it_starts(self):
        exe = self.put('a/claude', '2.1.300')
        p = self.cdir / 'projects' / 'p1' / f'{SID}.jsonl'
        p.parent.mkdir(parents=True)
        p.write_text(json.dumps({'type': 'user', 'timestamp': '2026-12-01T00:00:01Z', 'cwd': str(self.root / 'proj'), 'sessionId': SID,
                                 'message': {'role': 'user', 'content': 'Fix it'}}) + '\n')
        for verb, more in (('start', {'folder': 'proj'}), ('start', {'folder': 'proj', 'flags': [['--worktree']]}), ('resume', {'sid': SID}), ('fresh', {'sid': SID}),
                           ('compact', {'sid': SID, 'pieces': [{'text': 'a'}, {'text': 'b'}]})):
            self.assertEqual(self.ask(verb, **more), {'ok': False, 'error': CLAUDE_FIRST}, verb)
        with self.assertRaises(self.sb.RpcError) as e:  # a switch asks before it stops the old chat
            self.sb._handover_can('claude', None, str(self.root / 'proj'), True, time.time())
        self.assertEqual(str(e.exception), CLAUDE_FIRST)
        self.assertEqual((self.ran(), self.queue()), ([], []))
        self.marks[exe] = OPENED
        self.assertTrue(self.ask('start', folder='proj', job='0123456789ab')['ok'])
        self.assertEqual(self.queue(), ['0123456789ab.json'])
        self.marks[exe] = DOWNLOADED
        self.assertTrue(self.ask('start', folder='proj', job='0123456789ab')['ok'], 'the same start once more')

        def nothing(*a, **k):
            self.fail('started, or summed up')
        self.sb.launch_queue(runner=nothing, find_url=nothing, make_handoff=nothing, live=nothing)
        r = self.ask('job', id='0123456789ab')
        self.assertEqual((r['state'], r['error'], r['unstarted']), ('error', CLAUDE_FIRST, True), 'the launcher looks for itself')

    def test_a_claude_sign_in_says_what_to_do_and_opens_nothing(self):
        exe, began = self.put('a/claude', '2.1.300', OPENED), []
        go = lambda verb: self.ask(verb, account='default')
        term = lambda token: self.sb.run_term(f'term {token}', isatty=lambda: True, watch=lambda argv, env: began.append(argv) or 0)
        token = go('account_login')['token']
        self.marks[exe] = DOWNLOADED
        for verb in ('account_login', 'account_logout'):
            self.assertEqual(go(verb), {'ok': False, 'error': CLAUDE_FIRST}, verb)
        with mock.patch('sys.stderr', io.StringIO()) as said:
            self.assertEqual(term(token), 2, 'the terminal looks for itself')
        self.assertEqual((said.getvalue(), began), (CLAUDE_FIRST + '\r\n', []))
        self.marks[exe] = OPENED
        self.assertEqual(term(go('account_login')['token']), 0)
        self.assertEqual([a[:3] for a in began], [[exe, 'auth', 'login']])
        self.assertEqual(self.ran(), [])

    def test_a_codex_chat_with_chrome_leaves_it_out(self):
        exe = self.put('a/claude', '2.1.300')
        self.assertEqual(self.sb.codex_flags({'chrome': True}), self.sb.codex_flags({}))
        self.marks[exe] = OPENED
        self.assertIn(f'mcp_servers.claude_in_chrome.command={json.dumps(exe)}', self.sb.codex_flags({'chrome': True}))
        self.assertEqual(self.ran(), [])

    def test_codex_waits_for_macos_and_is_not_called_missing(self):
        a = self.sb.account_add({'name': 'Work', 'agent': 'codex'}, NOW)['account']
        a = self.sb.any_account(a['id'])
        start = lambda: self.ask('start', agent='codex', folder='proj', prompt='x', account=a['id'])
        login = lambda: self.ask('account_login', account=a['id'])

        def switch():
            try:
                self.sb._handover_can('codex', a['id'], str(self.root / 'proj'), True, time.time())
            except ValueError as e:
                return {'error': str(e), 'need': getattr(e, 'need', None)}

        def usage():
            with self.assertRaises(RuntimeError) as e:
                with self.sb.CodexAppServer(a['home']):
                    pass
            return str(e.exception)
        for go in (start, login):
            self.assertEqual(go()['error'], self.sb.CODEX_MISSING)
        self.assertEqual((switch(), usage()), ({'error': self.sb.CODEX_MISSING, 'need': 'install'}, self.sb.CODEX_MISSING))
        def asker():
            raise RuntimeError(usage())
        self.sb.refresh_account(time.time(), asker=asker, account=a['id'])
        self.assertEqual(self.sb.account_view(a['id'])['error'], self.sb.CODEX_MISSING)
        self.assertIs(self.sb.account_wire(a, time.time())['installed'], False)
        exe = self.put('a/codex', 'codex-cli 0.180.0')
        for go in (start, login):
            self.assertEqual(go()['error'], CODEX_FIRST)
        self.assertEqual((switch(), usage()), ({'error': CODEX_FIRST, 'need': None}, CODEX_FIRST), 'installing it again is no help')
        w = self.sb.account_wire(a, time.time())
        self.assertNotIn('installed', w, 'nobody can tell')
        self.assertIsNone((w.get('usage') or {}).get('error'), 'an older "not installed" goes')
        self.assertEqual(self.ran(), [])
        self.marks[exe] = OPENED
        token, began = login()['token'], []
        self.marks[exe] = DOWNLOADED
        with mock.patch('sys.stderr', io.StringIO()) as said:
            self.assertEqual(self.sb.run_term(f'term {token}', isatty=lambda: True, watch=lambda argv, env: began.append(argv) or 0), 2)
        self.assertEqual((said.getvalue(), began), (CODEX_FIRST + '\r\n', []), 'the terminal looks for itself')
        self.marks[exe] = OPENED
        self.assertTrue(login()['ok'])
        self.assertIs(self.sb.account_wire(a, time.time())['installed'], True)

    def test_a_second_claude_code_never_empties_the_chat_list(self):
        one, two = self.put('a/claude', '2.1.300', OPENED), self.put('b/claude', '2.1.301')
        path = lambda *dirs: mock.patch.dict(os.environ, PATH=':'.join([*(f'{self.home}/{d}' for d in dirs), '/usr/bin', '/bin']))
        known = lambda: self.sb.agents_known(self.sb.claude_agents())
        self.assertEqual(self.sb.claude_version(), '2.1.300')
        with path('b'):  # another PATH finds the one that nobody opened yet
            self.assertTrue(known())
            self.assertEqual(self.sb.claude_version(), '2.1.300')
            self.assertFalse([x for x in self.ran() if x.startswith(two)])
            self.marks[two] = OPENED
            self.assertEqual(self.sb.claude_version(), '2.1.301')
        for exe in (one, two):  # both ran here, and an update took the yes away
            self.marks[exe] = DOWNLOADED
        for d, exe in (('a', one), ('b', two), ('a', one)):
            with path(d):
                self.assertTrue(known())
                self.assertTrue(self.ran()[-1].startswith(exe + ' agents'))
        n = len(self.ran())
        for d, v in (('a', '2.1.300'), ('b', '2.1.301')):
            with path(d):
                self.assertEqual(self.sb.claude_version(), v)
        self.assertEqual(len(self.ran()), n, 'each is asked for its version once')

    def test_what_an_older_helper_wrote_down_still_counts(self):
        exe = self.put('a/claude', '2.1.300')
        p = self.sb.paths()['state'] / 'claude_version.json'
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps({'exe': exe, 'mtime': 5, 'version': '2.1.299'}))
        self.assertTrue(self.sb.agents_known(self.sb.claude_agents()))
        self.assertEqual(self.sb.claude_version(), '2.1.300')
        d = json.loads(p.read_text())
        self.assertEqual((d['exe'], d['version'], list(d['exes'])), (exe, '2.1.300', [exe]), 'an older helper can read it too')


if __name__ == '__main__':
    unittest.main()
