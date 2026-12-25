import json, os, stat, tempfile, time, unittest
from pathlib import Path
from unittest import mock
from tests.helpers import fresh_sb


class SetupCheckTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.sb = fresh_sb(self.tmp)
        self.cj = Path(self.tmp) / 'claude.json'
        os.environ['SB_CLAUDE_JSON'] = str(self.cj)
        self.bin = Path(self.tmp) / 'nvm' / 'bin'
        self.bin.mkdir(parents=True)
        for name in ('npx', 'node'):
            f = self.bin / name
            f.write_text('#!/bin/sh\n')
            f.chmod(f.stat().st_mode | stat.S_IEXEC)
        self.cj.write_text(json.dumps({'mcpServers': {
            'seq': {'type': 'stdio', 'command': 'npx', 'args': ['x']},
            'py': {'type': 'stdio', 'command': 'sh'},
            'web': {'type': 'http', 'url': 'https://example.com'},
            'gone': {'type': 'stdio', 'command': str(Path(self.tmp) / 'old' / 'npx')},
        }}))
        # The service's path is a folder of this test's own, holding only `sh`: the real /usr/bin has npx on some hosts.
        self.svc = Path(self.tmp) / 'svc'
        self.svc.mkdir()
        f = self.svc / 'sh'
        f.write_text('#!/bin/sh\n')
        f.chmod(f.stat().st_mode | stat.S_IEXEC)
        self.sb._service_path = lambda roster=None: str(self.svc)
        self.sb._login_path = lambda now: f'{self.bin}:{self.svc}'
        self.signed = {'signed_in': True, 'method': 'claude.ai'}
        self.sb.account_status_ask = lambda aid: self.signed  # never the real `claude auth status`

    def tearDown(self):
        os.environ.pop('SB_CLAUDE_JSON', None)

    @unittest.skipIf(os.name == 'nt', "not looked at on Windows: what background chats run with isn't known there")
    def test_names_off_the_service_path_and_missing_full_paths(self):
        self.assertEqual(sorted(self.sb._mcp_unreachable(str(self.svc))), ['gone', 'seq'])

    def test_windows_has_no_such_fix(self):
        was = self.cj.read_bytes()
        with mock.patch.object(self.sb, 'IS_WIN', True):
            self.assertEqual(self.sb.setup_fix('mcp-path', time.time())['error'], 'Nothing to fix for that here.')
        self.assertEqual(self.cj.read_bytes(), was)

    @unittest.skipIf(os.name == 'nt', "not looked at on Windows: what background chats run with isn't known there")
    def test_issue_offers_the_fix_and_fix_points_at_full_paths(self):
        issues = self.sb.setup_issues([], time.time(), force=True)
        self.assertEqual([i['fix'] for i in issues], ['mcp-path'])
        r = self.sb.setup_fix('mcp-path', time.time())
        self.assertTrue(r['ok'])
        self.assertEqual(sorted(r['fixed']), ['gone', 'seq'])
        servers = json.loads(self.cj.read_text())['mcpServers']
        self.assertEqual(servers['seq']['command'], str(self.bin / 'npx'))
        self.assertTrue(servers['seq']['env']['PATH'].startswith(str(self.bin) + ':'))
        self.assertEqual(servers['py']['command'], 'sh')
        self.assertEqual(self.sb._mcp_unreachable(str(self.svc)), {})

    def test_chrome_issue_follows_the_newest_chrome_chat(self):
        old = {'kind': 'background', 'chrome_ok': True, 'started': 1, 'title': 'a'}
        new = {'kind': 'background', 'chrome_missing': True, 'started': 2, 'title': 'b'}
        self.assertIsNotNone(self.sb._chrome_bg_issue([old, new]))
        self.assertIsNone(self.sb._chrome_bg_issue([dict(old, started=3), new]))
        self.assertIsNone(self.sb._chrome_bg_issue([]))

    def test_chrome_issue_counts_only_plan_chats_this_claude_code_ran(self):
        miss = {'kind': 'background', 'chrome_missing': True, 'started': 2, 'title': 'b', 'chrome_ver': '2.1.351',
                'signin': 'login'}
        i = self.sb._chrome_bg_issue([miss], current='2.1.351')
        self.assertEqual(i['id'], 'chrome-bg-2.1.351')
        self.assertIn('2.1.351', i['text'])
        # an older Claude Code's miss says nothing about the newer one installed since
        self.assertIsNone(self.sb._chrome_bg_issue([miss], current='2.1.352'))
        # Silk or an API key: Claude Code offers Chrome only to a plan sign-in, so no miss to report
        self.assertIsNone(self.sb._chrome_bg_issue([dict(miss, signin='token')], current='2.1.351'))
        self.assertIsNone(self.sb._chrome_bg_issue([dict(miss, signin='api_key')], current='2.1.351'))
        # an older plan miss under a key-signed newer chat still counts
        key = dict(miss, started=3, signin='api_key')
        self.assertIsNotNone(self.sb._chrome_bg_issue([miss, key], current='2.1.351'))
        # a record without a version (older helpers) falls back to the installed one
        self.assertIsNotNone(self.sb._chrome_bg_issue([dict(miss, chrome_ver=None)], current='2.1.352'))

    def test_transcript_names_the_version_and_sign_in_behind_chrome(self):
        f = Path(self.tmp) / 't.jsonl'
        f.write_text('\n'.join(json.dumps(d) for d in [
            {'type': 'api-request-route', 'provider': 'anthropic', 'credential': 'login'},
            {'type': 'attachment', 'version': '2.1.352', 'timestamp': '2026-12-17T10:00:00Z',
             'attachment': {'type': 'mcp_instructions_delta', 'addedNames': ['switchboard'], 'removedNames': []}},
        ]) + '\n')
        c = self.sb.transcript_stats(f)
        self.assertEqual((c['chrome_loaded'], c['chrome_ver'], c['signin']), (False, '2.1.352', 'login'))

    def test_cached_index_entries_are_read_again_for_the_chrome_fields(self):
        # chrome_ver and signin came with index version 8: entries kept by an older helper lack them
        self.assertGreaterEqual(self.sb.META_V, 8)

    def test_signed_out_default_is_a_setup_issue(self):
        self.cj.write_text('{}')
        self.assertEqual(self.sb.setup_issues([], time.time(), force=True), [])
        self.signed = {'signed_in': False, 'method': 'none'}
        issues = self.sb.setup_issues([], time.time() + 10_000, force=True)
        self.assertEqual([i['id'] for i in issues], ['signed-out'])
        self.assertIn('/login', issues[0]['text'])
        self.signed = None  # unknown (no Claude Code here): no claim either way
        self.sb.account_status_ask = lambda aid: None
        (self.sb.paths()['state'] / 'auth_status.json').unlink(missing_ok=True)
        self.assertEqual(self.sb.setup_issues([], time.time() + 20_000, force=True), [])


if __name__ == '__main__':
    unittest.main()
