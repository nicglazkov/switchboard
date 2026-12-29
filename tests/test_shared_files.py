"""Tests for #222: Instructions and settings shared across computers (helper + server)."""
import json, os, sys, tempfile, unittest
from pathlib import Path
from tempfile import mkdtemp

from tests.helpers import fresh_sb

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, server, syncfiles  # noqa: E402


MACH = [
    {'name': 'studio', 'label': 'Studio', 'target': 'me@studio'},
    {'name': 'laptop', 'label': 'Laptop', 'target': 'me@laptop'},
]


class SecretScannerTest(unittest.TestCase):
    def test_detects_real_looking_keys_and_allows_placeholders(self):
        # Build synthetic test tokens dynamically so leak scanners don't mistake test fixtures for real secrets.
        samples = [
            ('sk-' + 'ant-' + 'api03-ABCDEFGH1234567890abcdef', 'Anthropic'),
            ('sk-' + 'proj-ABCDEFGH1234567890abcdefghij', 'API key'),
            ('gh' + 'p_' + 'A1b2C3d4E5f6G7h8I9j0K1l2', 'GitHub'),
            ('AK' + 'IA' + 'IOSFODNN7EXAMPLE', 'AWS'),
            ('-----BEGIN ' + 'OPENSSH PRIVATE KEY-----\nabc', 'private key'),
            ('Authorization: Bearer ' + 'eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.abc', 'Bearer'),
            ('api_key = "AbCdEfGh1234567890XyZ"', 'hardcoded'),
        ]
        for text, word in samples:
            why = syncfiles.scan_secret(text)
            self.assertIsNotNone(why, f'expected refusal for {word}')
            self.assertIn(word.lower(), why.lower())

        benign = [
            '# My instructions\nAlways run tests before committing.\n',
            'Set API_KEY=YOUR_API_KEY_HERE in your local shell.\n',
            'Never commit secret_key = example_value_1234567890 to git.\n',
            'Use token = xxxxxxxxxxxxxxxxxxxx as a placeholder.\n',
        ]
        for text in benign:
            self.assertIsNone(syncfiles.scan_secret(text), f'unexpected refusal for {text!r}')


class HelperSyncFilesTest(unittest.TestCase):
    def setUp(self):
        self.home = Path(mkdtemp())
        self.state = self.home / '.switchboard'
        self.sb = fresh_sb(self.home)
        self.sb.user_home = lambda: self.home
        self.sb.claude_dir = lambda account='default': self.home / '.claude'
        self.sb._codex_user_home = lambda: self.home / '.codex'
        self.sb.paths = lambda: {'state': self.state}

    def test_directory_at_instruction_path_is_not_a_missing_file(self):
        (self.home / '.claude' / 'CLAUDE.md').mkdir(parents=True)
        reply = self.sb.rpc_sync_files_list({'id': 'claude:CLAUDE.md'}, 1)
        row = reply['files'][0]
        self.assertTrue(row['refused'])
        self.assertTrue(row['exists'])

    def test_preferences_are_projected_and_undo_restores_exact_local_bytes(self):
        for agent, filename, original, incoming in (
            ('claude', 'settings.json', '{"permissions":{"deny":["Read"]},"hooks":{}}', {'effortLevel': 'high'}),
            ('codex', 'config.toml', 'approval_policy = "never"\r\n[tools]\r\nfoo = true', {'model_verbosity': 'low'}),
        ):
            path = self.home / ('.' + agent) / filename
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(original.encode())
            fid = agent + ':preferences'
            text = json.dumps(incoming, indent=2) + '\n'
            req = dict(id=fid, text=text, expected_sha256='')
            self.assertFalse(self.sb._sync_read_entry(fid)['exists'])
            write = self.sb.rpc_sync_file_write(req, 1000)
            self.assertEqual(self.sb._sync_read_entry(fid)['text'], text)
            self.assertIn('deny' if agent == 'claude' else 'approval_policy', path.read_text())
            self.sb.rpc_sync_file_undo(dict(id=fid, backup_id=write['backup_id']), 1001)
            self.assertEqual(path.read_bytes(), original.encode())
            for field in ('hooks', 'command', 'permissions', 'approval_policy'):
                with self.assertRaises(self.sb.RpcError):
                    self.sb.rpc_sync_file_write(dict(req, text=json.dumps({field: 'high'}, indent=2) + '\n'), 1002)
            self.assertEqual(path.read_bytes(), original.encode())

    def test_settings_keep_local_values_and_undo_leaves_later_edits(self):
        for agent, filename, original, kept, key in (
            ('claude', 'settings.json', '{"local": [0.123456789123456789], "effortLevel":"low"}',
             '"local": [0.123456789123456789]', 'effortLevel'),
            ('codex', 'config.toml', "\ufeffmodel_verbosity = 'low' # keep\r\n# first\n[tools]\rname = 'local'",
             "# keep\r\n# first\n[tools]\rname = 'local'", 'model_verbosity'),
        ):
            path = self.home / ('.' + agent) / filename
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(original.encode())
            fid = agent + ':preferences'
            req = dict(id=fid, text=json.dumps({key: 'high'}, indent=2) + '\n',
                       expected_sha256=self.sb._sync_read_entry(fid)['sha256'])
            write = self.sb.rpc_sync_file_write(req, 1000)
            self.assertIn(kept.encode(), path.read_bytes())
            self.assertEqual(write['sha256'], self.sb._sync_read_entry(fid)['sha256'])
            self.assertEqual(write['size'], len(req['text']))
            edited = path.read_bytes().replace(b'local', b'changed')
            path.write_bytes(edited)
            with self.assertRaises(self.sb.RpcError):
                self.sb.rpc_sync_file_undo(dict(id=fid, backup_id=write['backup_id']), 1001)
            self.assertEqual(path.read_bytes(), edited)

    def test_private_or_ambiguous_preferences_never_leave_the_helper(self):
        path = self.home / '.claude' / 'settings.json'
        path.parent.mkdir(exist_ok=True)
        for raw in ('{"effortLevel":"high","env":{"WORK_TOKEN":"short"}}',
                    '{"effortLevel":"low","effortLevel":"high"}', '{"effortLevel":"arbitrary"}'):
            path.write_text(raw)
            row = self.sb._sync_read_entry('claude:preferences')
            self.assertTrue(row['refused'])
            self.assertIsNone(row['text'])

    def test_instruction_and_skill_round_trip_exact_bytes(self):
        header = '---\nname: review\ndescription: Check the result\n---\n'
        for relative, prefix in [('CLAUDE.md', ''), ('skills/review/SKILL.md', header)]:
            with self.subTest(relative=relative):
                path = self.home / '.claude' / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                fid = 'claude:' + relative
                text = prefix + 'Before\n'
                original = text.replace('\n', '\r\n').encode()
                path.write_bytes(original)
                new = prefix + 'After\n'
                saved = self.sb.rpc_sync_file_write({
                    'id': fid, 'text': new,
                    'expected_sha256': self.sb.hashlib.sha256(text.encode()).hexdigest(),
                }, 1000)
                self.assertTrue(saved['ok'])
                self.assertEqual(path.read_text(encoding='utf-8'), new)
                self.sb.rpc_sync_file_undo({'id': fid, 'backup_id': saved['backup_id']}, 1001)
                self.assertEqual(path.read_bytes(), original)

    def test_only_reviewed_skill_markdown_can_travel(self):
        for agent in ('claude', 'codex'):
            folder = self.home / ('.' + agent) / 'skills' / 'review'
            folder.mkdir(parents=True)
            (folder / 'run.sh').write_text('exit 0')
            skill = folder / 'SKILL.md'
            skill.write_text('---\nname: review\ndescription: Check the result\n---\nRead it.')
            fid = agent + ':skills/review/SKILL.md'
            self.assertEqual(syncfiles.check_file_id(fid)[2], 'Skills')
            listed = {r['id']: r for r in self.sb.rpc_sync_files_list({}, 10)['files']}
            self.assertEqual(listed[fid]['text'], skill.read_text())
            with self.assertRaises(ValueError):
                syncfiles.check_file_id(agent + ':skills/review/run.sh')
            skill.write_text('---\nhooks: {}\n---\nRead it.')
            self.assertIsNone(self.sb.rpc_sync_files_list({'id': fid}, 10)['files'][0]['text'])
            with self.assertRaises(self.sb.RpcError):
                self.sb.rpc_sync_file_write({'id': fid, 'text': skill.read_text()}, 11)

    def test_lists_only_allowlisted_files_and_refuses_secrets(self):
        (self.home / '.claude' / 'rules' / 'sub').mkdir(parents=True)
        (self.home / '.claude' / 'agents').mkdir(parents=True)
        (self.home / '.claude' / 'hooks').mkdir(parents=True)
        (self.home / '.codex').mkdir(parents=True)
        (self.home / '.gemini').mkdir(parents=True)

        (self.home / '.claude' / 'CLAUDE.md').write_text('# Global\nBe concise.\n', encoding='utf-8')
        (self.home / '.claude' / 'rules' / 'style.md').write_text('Use plain words.\n', encoding='utf-8')
        (self.home / '.claude' / 'rules' / 'sub' / 'git.md').write_text('No force push.\n', encoding='utf-8')
        (self.home / '.claude' / 'agents' / 'Reviewer.md').write_text('Review carefully.\n', encoding='utf-8')
        (self.home / '.codex' / 'AGENTS.md').write_text('# Codex rules\n', encoding='utf-8')
        (self.home / '.gemini' / 'GEMINI.md').write_text('# Gemini rules\n', encoding='utf-8')
        # Forbidden files that must NEVER appear in the listing
        (self.home / '.claude' / 'settings.json').write_text('{"permissions": {}}', encoding='utf-8')
        (self.home / '.claude' / '.credentials.json').write_text('{"token": "abc"}', encoding='utf-8')
        (self.home / '.claude' / 'hooks' / 'pre.sh').write_text('#!/bin/sh\necho hi\n', encoding='utf-8')
        (self.home / '.claude' / 'rules' / 'hooks-note.md').write_text('hook note\n', encoding='utf-8')
        # Secret-bearing rule file: listed as refused, secret text never sent over wire
        (self.home / '.claude' / 'rules' / 'bad.md').write_text('key: sk-' + 'ant-SecretValue1234567890\n', encoding='utf-8')

        r = self.sb.rpc_sync_files_list({}, 1000.0)
        self.assertTrue(r['ok'])
        by_id = {f['id']: f for f in r['files']}
        for want in ('claude:CLAUDE.md', 'claude:rules/style.md', 'claude:rules/sub/git.md',
                     'claude:agents/Reviewer.md', 'codex:AGENTS.md', 'gemini:GEMINI.md'):
            self.assertIn(want, by_id)
            self.assertTrue(by_id[want]['exists'])
            self.assertIsNone(by_id[want]['refused'])
        # Forbidden paths are absent
        self.assertNotIn('claude:settings.json', by_id)
        self.assertNotIn('claude:rules/hooks-note.md', by_id)
        # Secret file is flagged as refused and its text is omitted
        self.assertIn('claude:rules/bad.md', by_id)
        self.assertIsNotNone(by_id['claude:rules/bad.md']['refused'])
        self.assertIsNone(by_id['claude:rules/bad.md']['text'])

    def test_refuses_forbidden_paths_and_escaping_symlinks(self):
        (self.home / '.claude').mkdir(parents=True)
        for bad_id in (
            'claude:settings.json',
            'claude:hooks/pre.sh',
            'claude:rules/../settings.json',
            'claude:rules/my-token.md',
            'claude:agents/auth.md',
            'claude:rules/script.sh',
            'other:file.md',
        ):
            with self.assertRaises(self.sb.RpcError):
                self.sb.rpc_sync_file_write({'id': bad_id, 'text': 'hi'}, 1000.0)

    def test_escaping_file_link_is_refused(self):
        from tests.helpers import fixture_symlink
        (self.home / '.claude').mkdir(parents=True)
        outside = self.home / 'outside.md'
        outside.write_text('secret outside\n', encoding='utf-8')
        fixture_symlink(outside, self.home / '.claude' / 'CLAUDE.md')
        with self.assertRaises(self.sb.RpcError) as ctx:
            self.sb.rpc_sync_file_write({'id': 'claude:CLAUDE.md', 'text': 'overwrite'}, 1000.0)
        self.assertIn('symbolic link', str(ctx.exception))

    def test_escaping_parent_link_is_refused(self):
        from tests.helpers import fixture_symlink
        outside_dir = Path(mkdtemp())
        (self.home / '.claude' / 'rules').mkdir(parents=True)
        fixture_symlink(outside_dir, self.home / '.claude' / 'rules' / 'sub', target_is_directory=True)
        with self.assertRaises(self.sb.RpcError) as ctx2:
            self.sb.rpc_sync_file_write({'id': 'claude:rules/sub/note.md', 'text': 'hi'}, 1000.0)
        self.assertIn('symbolic link', str(ctx2.exception))
        self.assertFalse((outside_dir / 'note.md').exists())

    def test_changed_backup_never_replaces_current_instructions(self):
        p = self.home / '.claude/CLAUDE.md'
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(b'before')
        fid = 'claude:CLAUDE.md'
        w = self.sb.rpc_sync_file_write(dict(id=fid, text='after',
            expected_sha256=self.sb.hashlib.sha256(b'before').hexdigest()), 1000)
        backup = self.sb._sync_backup_dir() / (w['backup_id'] + '.bak')
        backup.write_bytes(b'replaced')
        with self.assertRaises(self.sb.RpcError):
            self.sb.rpc_sync_file_undo(dict(id=fid, backup_id=w['backup_id']), 1001)
        self.assertEqual(p.read_bytes(), b'after')
        self.assertTrue(backup.exists())

    def test_undo_restores_crlf_original_over_max_and_rejects_corrupt_meta(self):
        p = self.home / '.claude/CLAUDE.md'
        p.parent.mkdir(parents=True, exist_ok=True)
        # Original file with CRLF lines slightly larger than SYNC_FILE_MAX when raw bytes are counted
        original = (b'a\r\n' * (self.sb.SYNC_FILE_MAX // 3 + 100))
        self.assertGreater(len(original), self.sb.SYNC_FILE_MAX)
        p.write_bytes(original)
        fid = 'claude:CLAUDE.md'
        norm_sha = self.sb.hashlib.sha256(original.decode('utf-8').replace('\r\n', '\n').encode('utf-8')).hexdigest()
        w = self.sb.rpc_sync_file_write({'id': fid, 'text': 'short', 'expected_sha256': norm_sha}, 1000)
        self.assertEqual(p.read_bytes(), b'short')
        self.sb.rpc_sync_file_undo({'id': fid, 'backup_id': w['backup_id']}, 1001)
        self.assertEqual(p.read_bytes(), original)

        # Corrupt JSON backup metadata raises RpcError instead of raw ValueError
        bad_id = 'bk-1000-0123456789'
        (self.sb._sync_backup_dir() / f'{bad_id}.json').write_text('{not-json', encoding='utf-8')
        with self.assertRaises(self.sb.RpcError):
            self.sb.rpc_sync_file_undo({'id': fid, 'backup_id': bad_id}, 1002)

    def test_write_saves_backup_and_undo_restores_exact_bytes(self):
        (self.home / '.claude').mkdir(parents=True)
        p = self.home / '.claude' / 'CLAUDE.md'
        p.write_bytes(b'Original line\n')  # (bytes: Windows would write \r\n)

        # Secret content is refused before touching disk
        with self.assertRaises(self.sb.RpcError):
            self.sb.rpc_sync_file_write({'id': 'claude:CLAUDE.md', 'text': 'gh' + 'p_A1b2C3d4E5f6G7h8I9j0K1l2'}, 1000.0)
        self.assertEqual(p.read_text(encoding='utf-8'), 'Original line\n')

        # Stale expected_sha256 is refused
        with self.assertRaises(self.sb.RpcError):
            self.sb.rpc_sync_file_write({'id': 'claude:CLAUDE.md', 'text': 'New\n', 'expected_sha256': 'wrong'}, 1000.0)
        self.assertEqual(p.read_text(encoding='utf-8'), 'Original line\n')

        # Valid write saves backup beside state folder
        w = self.sb.rpc_sync_file_write({'id': 'claude:CLAUDE.md', 'text': 'Updated line\n',
                                        'expected_sha256': self.sb.hashlib.sha256(p.read_bytes()).hexdigest()}, 1000.0)
        self.assertTrue(w['ok'])
        self.assertEqual(p.read_text(encoding='utf-8'), 'Updated line\n')
        bdir = self.state / 'shared-backups'
        self.assertTrue((bdir / f"{w['backup_id']}.json").is_file())
        self.assertTrue((bdir / f"{w['backup_id']}.bak").is_file())

        # Undo restores exact original bytes
        u = self.sb.rpc_sync_file_undo({'id': 'claude:CLAUDE.md', 'backup_id': w['backup_id']}, 1001.0)
        self.assertTrue(u['ok'])
        self.assertEqual(p.read_text(encoding='utf-8'), 'Original line\n')

    def test_create_and_undo_preserve_intervening_edits(self):
        req = {'id': 'gemini:GEMINI.md', 'text': 'Shared', 'expected_sha256': ''}
        w = self.sb.rpc_sync_file_write(req, 1000.0)
        p = self.home / '.gemini' / 'GEMINI.md'
        p.write_text('Edited', encoding='utf-8')
        with self.assertRaises(self.sb.RpcError):
            self.sb.rpc_sync_file_write(req, 1001.0)
        with self.assertRaises(self.sb.RpcError):
            self.sb.rpc_sync_file_undo({'id': req['id'], 'backup_id': w['backup_id']}, 1002.0)
        self.assertEqual(p.read_text(encoding='utf-8'), 'Edited')

    def test_undo_removes_newly_created_file(self):
        w = self.sb.rpc_sync_file_write({'id': 'gemini:GEMINI.md', 'text': '# Gemini\n', 'expected_sha256': ''}, 1000.0)
        p = self.home / '.gemini' / 'GEMINI.md'
        self.assertTrue(p.is_file())
        self.sb.rpc_sync_file_undo({'id': 'gemini:GEMINI.md', 'backup_id': w['backup_id']}, 1001.0)
        self.assertFalse(p.exists())


class ServerSharedFilesTest(unittest.TestCase):
    def setUp(self):
        import threading
        self.homes = {'studio': Path(mkdtemp()), 'laptop': Path(mkdtemp())}
        self.sb = fresh_sb(self.homes['studio'])
        self.rpc_lock = threading.Lock()
        self.down = set()

        def rpc(target, req, timeout):
            name = 'studio' if 'studio' in target else 'laptop'
            if name in self.down:
                raise OSError('offline')
            v = req['verb']
            if v == 'list':
                return {'ok': True, 'sessions': [], 'features': ['shared_files']}
            home = self.homes[name]
            with self.rpc_lock:
                self.sb.user_home = lambda h=home: h
                self.sb.claude_dir = lambda account='default', h=home: h / '.claude'
                self.sb._codex_user_home = lambda h=home: h / '.codex'
                self.sb.paths = lambda h=home: {'state': h / '.switchboard'}
                if v == 'sync_files_list':
                    return self.sb.rpc_sync_files_list(req, 1000.0)
                if v == 'sync_file_write':
                    return self.sb.rpc_sync_file_write(req, 1000.0)
                if v == 'sync_file_undo':
                    return self.sb.rpc_sync_file_undo(req, 1000.0)
            return {'ok': True}

        self.state = Path(mkdtemp())
        self.app = server.App(fleet.Fleet(MACH, rpc), state_dir=self.state, web_dir=self.state,
                              sleep=lambda s: None, poll_every=0, retry_waits=(0, 0), cfg_dir=self.state)
        self.app.fleet.poll()

    def _apply_preview(self, diff=None):
        body = {'id': 'claude:CLAUDE.md', 'source': 'studio'}
        if diff is None:
            diff = self.app.post('/api/shared_files/diff', body, ua='SwitchboardDesktop/1.0')
        body.update(source_sha256=diff['source_sha256'],
                    expected={r['machine']: r['target_sha256'] for r in diff['diffs']})
        return self.app.post('/api/shared_files/apply', body, ua='SwitchboardDesktop/1.0')

    def test_uncertain_file_reply_is_not_a_missing_copy(self):
        from unittest.mock import patch
        files = syncfiles.SharedFiles(self.app, server.HttpError)
        fid = 'claude:CLAUDE.md'
        present = {'id': fid, 'exists': True, 'text': 'local changes'}
        absent = {'id': fid, 'exists': False}
        for response in ({}, {'files': []}, {'files': [{'id': fid, 'exists': True, 'sha256': 'unknown'}]},
                         {'files': [present, absent]}, {'files': [dict(absent, text='local changes')]},
                         {'files': [dict(present, sha256='wrong')]}):
            with patch.object(self.app, '_call', return_value=response):
                info, _ = files._fetch_all(['studio'], file_id=fid)
                self.assertTrue(info[0]['error'])

    def test_incomplete_file_list_is_not_a_missing_or_matching_copy(self):
        from unittest.mock import patch
        fid = 'claude:rules/last.md'
        present = {'id': fid, 'exists': True, 'sha256': 'a' * 64}
        fixed = [{'id': name, 'exists': False} for name in syncfiles.FIXED_IDS]
        full = fixed + [dict(present, id=f'claude:rules/a{i}.md') for i in range(197)]
        for rows in (full, fixed + [dict(present, sha256=None)], fixed + [dict(present, sha256=[])]):
            def reply(name, req, timeout):
                return {'files': rows if name == 'laptop' else fixed + [present]}

            with patch.object(self.app, '_call', side_effect=reply):
                files = self.app.get('/api/shared_files')['files']
            entry = next(f for f in files if f['id'] == fid)
            self.assertEqual(entry['status'], 'unknown')
            copy = next(c for c in entry['copies'] if c['machine'] == 'laptop')
            self.assertIsNone(copy['exists'])
            self.assertTrue(copy['error'])

    def test_failed_backup_flush_blocks_write(self):
        from unittest.mock import patch
        files = syncfiles.SharedFiles(self.app, server.HttpError)
        with patch.object(os, 'fsync', side_effect=OSError):
            self.assertFalse(files._save_server_backup('sb-123456789abc', 'studio', 'claude:CLAUDE.md', True, 'old'))
        self.assertFalse(list(files.backup_dir.iterdir()))

    def test_setup_keeps_chosen_original_and_lists_only_known_needs(self):
        for home in self.homes.values():
            (home / '.claude').mkdir(exist_ok=True)
            (home / '.claude/CLAUDE.md').write_text('Rules')
        self.app.post('/api/shared_files/mode', dict(id='claude:CLAUDE.md', mode='shared', source='studio'),
                      ua='SwitchboardDesktop/1.0')
        (self.homes['studio'] / '.claude/CLAUDE.md').unlink()
        self.app.fleet.state['laptop'].update(agents_ok=True, accounts=[
            dict(id='work', agent='codex', signed_in=False, name='private label'),
            dict(id='unknown', signed_in=None), dict(id='personal', auth='api_key', has_key=False)])
        result = self.app.get('/api/shared_files')
        self.assertEqual(next(f['source'] for f in result['files'] if f['id'] == 'claude:CLAUDE.md'), 'studio')
        self.assertEqual(result['attention']['laptop'], ['Laptop, codex, work: Sign in', 'Laptop, claude, personal: Add a key'])

    def test_setup_previews_only_safe_settings_and_lists_library_needs(self):
        from unittest.mock import patch
        for machine in self.homes:
            self.app.fleet.state[machine].update(features=['shared_files', 'share_prefs'], agents_ok=True)
            (self.homes[machine] / '.claude').mkdir(exist_ok=True)
        original = self.homes['studio'] / '.claude/settings.json'
        target = self.homes['laptop'] / '.claude/settings.json'
        original.write_text('{"effortLevel":"high","hooks":{"local":[]}}')
        target.write_text('{"permissions":{"deny":["Read"]}}')
        before = target.read_bytes()
        ua = 'SwitchboardDesktop/1.0'
        body = dict(id='claude:preferences', source='studio', targets=['laptop'])
        diff = self.app.post('/api/shared_files/diff', body, ua=ua)
        self.assertNotIn('hooks', str(diff))
        self.assertNotIn('permissions', str(diff))
        self.assertIn('effortLevel', diff['diffs'][0]['diff'])
        self.assertEqual(target.read_bytes(), before)
        body.update(source_sha256=diff['source_sha256'], expected={'laptop': None})
        self.assertEqual(self.app.post('/api/shared_files/apply', body, ua=ua)['written'], ['laptop'])
        self.assertEqual(json.loads(target.read_text()), {'permissions': {'deny': ['Read']}, 'effortLevel': 'high'})
        self.app.post('/api/shared_files/undo', dict(id=body['id']), ua=ua)
        self.assertEqual(target.read_bytes(), before)
        tools = {'review': dict(connected=False), 'build': dict(connected=True, missing_secrets=['BUILD_KEY'])}
        with patch.object(self.app.feat.library, 'view', return_value=dict(defaults=['review'], machines={'laptop': tools})):
            lines = self.app.get('/api/shared_files')['attention']['laptop']
            self.assertIn('BUILD_KEY', str(lines))
            self.assertIn('review', str(lines))

        with patch.object(self.app.feat.library, 'view', side_effect=ValueError):
            catalog = self.app.get('/api/shared_files')
            self.assertTrue(catalog['files'])
            self.assertIn('Could not check Library tools.', catalog['attention']['laptop'])

    def test_incomplete_helper_replies_never_confirm_changes_or_discard_undo(self):
        from unittest.mock import patch
        (self.homes['studio'] / '.claude').mkdir(exist_ok=True)
        (self.homes['studio'] / '.claude/CLAUDE.md').write_text('Rules')
        original = self.app._call

        def partial(machine, req, timeout):
            if req['verb'] in ('sync_file_write', 'sync_file_undo'):
                return {'ok': True, 'id': req['id']}
            return original(machine, req, timeout)

        with patch.object(self.app, '_call', side_effect=partial):
            result = self._apply_preview()
            self.assertEqual(result['written'], [])
            self.assertTrue(result['refused'])
        self.assertEqual(self._apply_preview()['written'], ['laptop'])
        def undo():
            return self.app.post('/api/shared_files/undo', {'id': 'claude:CLAUDE.md'}, ua='SwitchboardDesktop/1.0')
        with patch.object(self.app, '_call', side_effect=partial):
            self.assertTrue(undo()['errors'])
        self.assertEqual(undo()['restored'], ['laptop'])

    def test_missing_keys_in_preview_are_only_account_ids(self):
        (self.homes['studio'] / '.claude').mkdir(parents=True, exist_ok=True)
        (self.homes['studio'] / '.claude/CLAUDE.md').write_text('Rules')
        machine = self.app.fleet.state['laptop']
        machine['accounts'] = [dict(id='work', auth='api_key', has_key=False, name='Private label'),
                               dict(id='unknown', auth='api_key', has_key=None)]
        diff = self.app.post('/api/shared_files/diff', {'id': 'claude:CLAUDE.md', 'source': 'studio'},
                             ua='SwitchboardDesktop/1.0')['diffs'][0]['diff']
        self.assertIn('work', diff)
        self.assertNotIn('Private label', diff)
        self.assertNotIn('unknown', diff)
        target = self.homes['laptop'] / '.claude' / 'CLAUDE.md'
        self.assertFalse(target.exists())
        self.assertEqual(self._apply_preview()['written'], ['laptop'])
        self.assertEqual(target.read_text().strip(), 'Rules')
        self.assertIs(machine['accounts'][0]['has_key'], False)
        self.app.post('/api/shared_files/undo', {'id': 'claude:CLAUDE.md'}, ua='SwitchboardDesktop/1.0')
        self.assertFalse(target.exists())

    def test_end_to_end_diff_apply_and_undo_and_person_only_guard(self):
        (self.homes['studio'] / '.claude').mkdir(parents=True)
        (self.homes['laptop'] / '.claude').mkdir(parents=True)
        studio_f = self.homes['studio'] / '.claude' / 'CLAUDE.md'
        laptop_f = self.homes['laptop'] / '.claude' / 'CLAUDE.md'
        studio_f.write_text('# Studio instructions\nLine A\nLine B\n', encoding='utf-8')
        laptop_f.write_text('# Laptop instructions\nLine A\nOld line\n', encoding='utf-8')

        # 1. GET /api/shared_files reports different status and default only_here mode
        res = self.app.get('/api/shared_files')
        self.assertTrue(res['ok'])
        row = next(f for f in res['files'] if f['id'] == 'claude:CLAUDE.md')
        self.assertEqual(row['mode'], 'only_here')
        self.assertEqual(row['status'], 'different')
        self.assertFalse(row['can_undo'])

        # 2. Non-app callers (tool / chat / script) cannot change mode, apply, or undo!
        for path, body in (
            ('/api/shared_files/mode', {'id': 'claude:CLAUDE.md', 'mode': 'shared'}),
            ('/api/shared_files/apply', {'id': 'claude:CLAUDE.md', 'source': 'studio'}),
            ('/api/shared_files/undo', {'id': 'claude:CLAUDE.md'}),
        ):
            with self.assertRaises(server.HttpError) as ctx:
                self.app.post(path, body, ua='curl/8.0')
            self.assertEqual(ctx.exception.code, 403)
        # Laptop file is completely untouched
        self.assertEqual(laptop_f.read_text(encoding='utf-8'), '# Laptop instructions\nLine A\nOld line\n')

        # 3. Preview diff before writing: shows unified diff and touches nothing on disk
        diff = self.app.post('/api/shared_files/diff', {'id': 'claude:CLAUDE.md', 'source': 'studio'}, ua='SwitchboardDesktop/1.0')
        self.assertTrue(diff['ok'])
        self.assertEqual(len(diff['diffs']), 1)
        self.assertTrue(diff['diffs'][0]['changed'])
        self.assertTrue(diff['diffs'][0]['changed_since_share'])
        self.assertIn(laptop_f.read_text(), diff['diffs'][0]['diff'])
        self.assertIn(studio_f.read_text(), diff['diffs'][0]['diff'])
        self.assertFalse(self._apply_preview(diff)['written'])
        self.assertEqual(laptop_f.read_text(encoding='utf-8'), '# Laptop instructions\nLine A\nOld line\n')

        # 4. Person clicks Apply in desktop app -> writes Laptop and saves server + helper backups
        before = studio_f.read_bytes()
        studio_f.write_text('Changed', encoding='utf-8')
        with self.assertRaises(server.HttpError) as ctx:
            self._apply_preview(diff)
        self.assertEqual(ctx.exception.code, 409)
        self.assertIn('Old line', laptop_f.read_text(encoding='utf-8'))
        # Establish an agreed baseline, then update a shared item and undo it.
        studio_f.write_bytes(laptop_f.read_bytes())
        self.assertEqual(self._apply_preview()['unchanged'], ['laptop'])
        studio_f.write_bytes(before)
        applied = self._apply_preview()
        self.assertEqual(applied['written'], ['laptop'])
        self.assertEqual(laptop_f.read_text(encoding='utf-8'), '# Studio instructions\nLine A\nLine B\n')
        self.assertTrue(any((self.state / 'shared-backups').iterdir()))

        # Now status is 'same', mode is 'shared', and can_undo is True
        res2 = self.app.get('/api/shared_files')
        row2 = next(f for f in res2['files'] if f['id'] == 'claude:CLAUDE.md')
        self.assertEqual((row2['mode'], row2['status'], row2['can_undo']), ('shared', 'same', True))

        # 5. Person clicks Undo -> restores Laptop's exact previous file
        undone = self.app.post('/api/shared_files/undo', {'id': 'claude:CLAUDE.md'}, ua='SwitchboardDesktop/1.0')
        self.assertEqual(undone['restored'], ['laptop'])
        self.assertEqual(laptop_f.read_text(encoding='utf-8'), '# Laptop instructions\nLine A\nOld line\n')

        # Undo restores the agreement as well as the file.
        self.assertEqual(self._apply_preview()['written'], ['laptop'])

    def test_refuses_file_with_key_on_diff_and_apply(self):
        (self.homes['studio'] / '.codex').mkdir(parents=True)
        (self.homes['studio'] / '.codex' / 'AGENTS.md').write_text('Use token sk-' + 'ant-RealLookingSecret999999\n', encoding='utf-8')
        for path in ('/api/shared_files/diff', '/api/shared_files/apply'):
            with self.assertRaises(server.HttpError) as ctx:
                self.app.post(path, {'id': 'codex:AGENTS.md', 'source': 'studio'}, ua='SwitchboardDesktop/1.0')
            self.assertEqual(ctx.exception.code, 400)
            self.assertIn('Anthropic API key', str(ctx.exception))
        self.assertFalse((self.homes['laptop'] / '.codex' / 'AGENTS.md').exists())

    def test_offline_computer_is_not_treated_as_missing(self):
        (self.homes['studio'] / '.claude').mkdir(parents=True)
        (self.homes['studio'] / '.claude' / 'CLAUDE.md').write_text('Hello\n', encoding='utf-8')
        self.down.add('laptop')
        self.app.fleet.poll()
        res = self.app.get('/api/shared_files')
        row = next(f for f in res['files'] if f['id'] == 'claude:CLAUDE.md')
        lap = next(c for c in row['copies'] if c['machine'] == 'laptop')
        self.assertFalse(lap['online'])
        self.assertIsNone(lap['exists'])
        self.assertEqual(lap['error'], 'Offline')
        self.assertEqual(row['status'], 'unknown')

    def test_unlinked_computer_leaves_comparison_until_it_returns(self):
        fleet = self.app.fleet
        self.down.add('laptop')
        fleet.poll()
        fleet.machines['laptop']['target'] = 'node:laptop'
        fleet.unlinked.add('laptop')

        def row():
            return next(f for f in self.app.get('/api/shared_files')['files'] if f['id'] == 'claude:CLAUDE.md')

        self.assertEqual([copy['machine'] for copy in row()['copies']], ['studio'])
        self.assertEqual(row()['status'], 'empty')
        fleet.unlinked.clear()
        self.assertEqual(row()['status'], 'unknown')

    def test_ninety_days_of_shared_instruction_backups(self):
        files = self.app.feat.syncfiles
        path = self.homes['studio'] / '.claude/CLAUDE.md'
        path.parent.mkdir(parents=True, exist_ok=True)
        start = self.app.clock()
        for day in range(90):
            self.app.clock = lambda day=day: start + day * 86400
            path.write_text(f'Day {day}')
            self.assertEqual(self._apply_preview()['written'], ['laptop'])
            self.assertLessEqual(len(list(files.backup_dir.glob('*.json'))), syncfiles.BACKUP_KEEP)
        self.assertEqual(len(list(files.backup_dir.glob('*.bak'))), syncfiles.BACKUP_KEEP)

    def test_only_retired_unchanged_backup_pairs_are_removed(self):
        files = self.app.feat.syncfiles
        for n in (1, 2):
            batch = f'sb-{n:012x}'
            files._save_server_backup(batch, 'work', 'file', True, 'Original')
            path = files.backup_dir / f'{batch}_work_file.bak'
            if n == 2:
                path.write_text('Edited')
            files._retire_backup(batch, 'work', 'file')
            self.assertEqual(path.exists(), n == 2)
            self.assertEqual(path.with_suffix('.json').exists(), n == 2)

    def test_local_section_stays_on_one_computer_and_undo_preserves_it(self):
        source, target = [self.homes[n] / '.claude' / 'CLAUDE.md' for n in ('studio', 'laptop')]
        for path in (source, target):
            path.parent.mkdir(parents=True, exist_ok=True)
        source.write_text('First\n')
        self._apply_preview()
        extra = '<!-- switchboard:local -->\nLocal instructions\n'
        target.write_text('First\n' + extra)
        source.write_text('Second\n')
        self.assertEqual(self._apply_preview()['written'], ['laptop'])
        self.assertEqual(target.read_text(), 'Second\n' + extra)
        with self.assertRaises(server.HttpError):
            self.app.post('/api/shared_files/diff', {'source': 'laptop', 'id': 'claude:CLAUDE.md'}, ua='SwitchboardDesktop/1.0')
        self.app.post('/api/shared_files/undo', {'id': 'claude:CLAUDE.md'}, ua='SwitchboardDesktop/1.0')
        self.assertEqual(target.read_text(), 'First\n' + extra)

    def test_many_blank_lines_preserve_exact_shared_boundary(self):
        shared = 'shared café\r\n'
        extra = '\r\n' * 4096 + syncfiles.LOCAL_MARK + 'local'
        previous = syncfiles._sha256(shared)
        self.assertEqual(syncfiles._local_tail(shared + extra, previous), extra)
        self.assertEqual(syncfiles._local_tail('edited' + extra, previous), '')

    def test_local_section_after_blank_line_is_preserved(self):
        source, target = [self.homes[n] / '.claude' / 'CLAUDE.md' for n in ('studio', 'laptop')]
        for path in (source, target):
            path.parent.mkdir(parents=True, exist_ok=True)
        source.write_text('First\n')
        self._apply_preview()
        extra = '\n<!-- switchboard:local -->\nLocal instructions\n'
        target.write_text('First\n' + extra)
        source.write_text('Second\n')
        diff = self.app.post('/api/shared_files/diff', {'id': 'claude:CLAUDE.md', 'source': 'studio'}, ua='SwitchboardDesktop/1.0')
        self.assertFalse(diff['diffs'][0]['changed_since_share'])
        self.assertEqual(self._apply_preview(diff)['written'], ['laptop'])
        self.assertEqual(target.read_text(), 'Second\n' + extra)
        self.app.post('/api/shared_files/undo', {'id': 'claude:CLAUDE.md'}, ua='SwitchboardDesktop/1.0')
        self.assertEqual(target.read_text(), 'First\n' + extra)

    def test_never_overwrites_file_changed_on_target_since_last_share(self):
        (self.homes['studio'] / '.claude').mkdir(parents=True)
        (self.homes['laptop'] / '.claude').mkdir(parents=True)
        studio_f = self.homes['studio'] / '.claude' / 'CLAUDE.md'
        laptop_f = self.homes['laptop'] / '.claude' / 'CLAUDE.md'
        studio_f.write_text('Version 1\n', encoding='utf-8')


        # First share succeeds and records synced sha for both computers
        r1 = self._apply_preview()
        self.assertEqual(r1['written'], ['laptop'])
        self.assertEqual(laptop_f.read_text(encoding='utf-8'), 'Version 1\n')

        # Both computers diverge: Studio gets Version 2, Laptop gets a local edit
        studio_f.write_text('Version 2 from Studio\n', encoding='utf-8')
        laptop_f.write_text('Local edit on Laptop\n', encoding='utf-8')

        # Diff flags changed_since_share=True
        d = self.app.post('/api/shared_files/diff', {'id': 'claude:CLAUDE.md', 'source': 'studio'}, ua='SwitchboardDesktop/1.0')
        self.assertTrue(d['diffs'][0]['changed_since_share'])
        for text in (studio_f.read_text(), laptop_f.read_text()):
            self.assertIn(text, d['diffs'][0]['diff'])

        # Apply REFUSES to overwrite Laptop because it changed there since the last share
        r2 = self._apply_preview(d)
        self.assertEqual(r2['written'], [])
        self.assertEqual(len(r2['refused']), 1)
        self.assertIn('changed on Laptop since the last share', r2['refused'][0]['reason'])
        self.assertEqual(laptop_f.read_text(encoding='utf-8'), 'Local edit on Laptop\n')

    def test_every_write_uses_temp_file_and_replace(self):
        from unittest import mock
        (self.homes['studio'] / '.claude').mkdir(parents=True)
        (self.homes['studio'] / '.claude' / 'CLAUDE.md').write_text('Atomic check\n', encoding='utf-8')
        (self.homes['laptop'] / '.claude').mkdir(parents=True)

        (self.homes['laptop'] / '.claude' / 'CLAUDE.md').write_text('Atomic check\n', encoding='utf-8')
        self._apply_preview()
        (self.homes['studio'] / '.claude' / 'CLAUDE.md').write_text('Updated\n', encoding='utf-8')
        replaces = []
        real_replace = os.replace

        def spy_replace(src, dst):
            replaces.append((str(src), str(dst)))
            return real_replace(src, dst)

        with mock.patch('os.replace', side_effect=spy_replace):
            r = self._apply_preview()
            self.assertEqual(r['written'], ['laptop'])
        # Both server backup (.json) and helper write (CLAUDE.md + backup) went through os.replace from temp files
        dsts = [dst for _, dst in replaces]
        self.assertTrue(any(dst.endswith('CLAUDE.md') for dst in dsts), f'expected CLAUDE.md via os.replace, got {dsts}')
        self.assertTrue(any('shared-backups' in dst for dst in dsts), f'expected backup via os.replace, got {dsts}')

    def test_list_all_uses_meta_only_so_only_here_text_never_leaves_computer(self):
        (self.homes['studio'] / '.claude').mkdir(parents=True)
        (self.homes['studio'] / '.claude' / 'CLAUDE.md').write_text('Private local notes\n', encoding='utf-8')
        seen_reqs = []
        seen_replies = []
        orig_call = self.app._call

        def spy_call(name, req, timeout=15):
            seen_reqs.append((name, dict(req)))
            r = orig_call(name, req, timeout=timeout)
            seen_replies.append(r)
            return r

        self.app._call = spy_call
        try:
            res = self.app.get('/api/shared_files')
        finally:
            self.app._call = orig_call
        self.assertTrue(res['ok'])
        self.assertTrue(all(req.get('meta_only') is True for _, req in seen_reqs))
        for reply in seen_replies:
            for row in reply.get('files') or []:
                self.assertIsNone(row.get('text'))


if __name__ == '__main__':
    unittest.main()
