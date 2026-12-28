"""Tests for #223: Read-only project notes from other computers (helper + server)."""
import sys, threading, unittest
from pathlib import Path
from tempfile import mkdtemp

from tests.helpers import fresh_sb

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, server  # noqa: E402


MACH = [
    {'name': 'studio', 'label': 'Studio', 'target': 'me@studio'},
    {'name': 'laptop', 'label': 'Laptop', 'target': 'me@laptop'},
    {'name': 'tower', 'label': 'Tower', 'target': 'me@tower'},
]


class ProjectNotesTest(unittest.TestCase):
    def setUp(self):
        self.homes = {m['name']: Path(mkdtemp()) for m in MACH}
        self.sb = fresh_sb(self.homes['studio'])
        self.rpc_lock = threading.Lock()
        self.down = set()
        self.studio_sid = 'aa' * 4 + '-1111-2222-3333-444444444444'

        def rpc(target, req, timeout):
            name = next(m['name'] for m in MACH if m['target'] == target)
            if name in self.down:
                raise OSError('offline')
            v = req['verb']
            if v == 'list':
                sessions = [{
                    'sid': self.studio_sid, 'agent': 'claude', 'status': 'idle', 'alive': True,
                    'folder': 'switchboard', 'project': 'switchboard', 'name': 'Main',
                }] if name == 'studio' else []
                return {'ok': True, 'sessions': sessions, 'features': ['project_notes']}
            home = self.homes[name]
            with self.rpc_lock:
                self.sb.user_home = lambda h=home: h
                self.sb.claude_dir = lambda account='default', h=home: h / '.claude'
                self.sb._codex_user_home = lambda h=home: h / '.codex'
                self.sb.paths = lambda h=home: {'state': h / '.switchboard'}
                if v == 'project_notes':
                    return self.sb.rpc_project_notes(req, 1000.0)
            return {'ok': True}

        self.state = Path(mkdtemp())
        self.app = server.App(fleet.Fleet(MACH, rpc), state_dir=self.state, web_dir=self.state,
                              sleep=lambda s: None, poll_every=0, retry_waits=(0, 0), cfg_dir=self.state)
        self.app.fleet.poll()

    def test_reads_notes_from_other_computers_per_agent_read_only(self):
        # Studio has its own note (should NOT be returned when querying for Studio's chat!)
        s_mem = self.homes['studio'] / '.claude' / 'projects' / '-Users-you-Claude-switchboard' / 'memory'
        s_mem.mkdir(parents=True)
        (s_mem / 'MEMORY.md').write_text('# Studio local note\nDo not return for studio itself.\n', encoding='utf-8')

        # Laptop has Claude Code memory + Codex memory for switchboard, and another unrelated project
        l_mem = self.homes['laptop'] / '.claude' / 'projects' / '-Users-you-Code-switchboard' / 'memory'
        l_mem.mkdir(parents=True)
        (l_mem / 'MEMORY.md').write_text('# Build rules\nAlways use --locked.\n', encoding='utf-8')
        (l_mem / 'tests.md').write_text('# Test tips\nUse temp HOME.\n', encoding='utf-8')
        l_other = self.homes['laptop'] / '.claude' / 'projects' / '-Users-you-Code-otherapp' / 'memory'
        l_other.mkdir(parents=True)
        (l_other / 'MEMORY.md').write_text('# Other project\nShould not match.\n', encoding='utf-8')

        l_codex = self.homes['laptop'] / '.codex' / 'memories' / 'switchboard'
        l_codex.mkdir(parents=True)
        (l_codex / 'notes.md').write_text('# Codex notes\nPrefer rg over grep.\n', encoding='utf-8')

        # Tower has Antigravity note for switchboard + a secret-bearing note that must be redacted/refused
        t_gem = self.homes['tower'] / '.gemini' / 'projects' / 'switchboard' / 'memory'
        t_gem.mkdir(parents=True)
        (t_gem / 'plan.md').write_text('# Antigravity notes\nCheck clippy.\n', encoding='utf-8')
        (t_gem / 'creds.md').write_text('token = sk-' + 'ant-SuperSecretValue1234567890\n', encoding='utf-8')

        res = self.app.get('/api/project_notes', {'machine': ['studio'], 'sid': [self.studio_sid]})
        self.assertTrue(res['ok'])
        self.assertEqual(res['project'], 'switchboard')
        self.assertEqual(res['offline'], [])
        self.assertEqual(res['unsupported'], [])

        comparison = self.app.get('/api/project_notes', {'machine': ['studio'], 'sid': [self.studio_sid], 'compare': ['1']})
        pair = next(n for n in comparison['notes'] if n.get('local_text'))
        self.assertEqual(pair['local_text'], (s_mem / 'MEMORY.md').read_text())
        self.assertEqual(pair['text'], (l_mem / 'MEMORY.md').read_text())
        self.assertFalse(any('local_text' in n for n in res['notes']))

        # Never includes Studio's own note or unrelated project notes
        machines = {n['machine'] for n in res['notes']}
        self.assertEqual(machines, {'laptop', 'tower'})
        names = {(n['machine'], n['agent'], n['name']) for n in res['notes']}
        self.assertEqual(names, {
            ('laptop', 'claude', 'MEMORY.md'),
            ('laptop', 'claude', 'tests.md'),
            ('laptop', 'codex', 'notes.md'),
            ('tower', 'antigravity', 'plan.md'),
            ('tower', 'antigravity', 'creds.md'),
        })
        # Computer label and agent label are attached to every note
        claude_mem = next(n for n in res['notes'] if n['machine'] == 'laptop' and n['name'] == 'MEMORY.md')
        self.assertEqual((claude_mem['label'], claude_mem['agent_label']), ('Laptop', 'Claude Code'))
        self.assertIn('Always use --locked.', claude_mem['text'])
        codex_note = next(n for n in res['notes'] if n['agent'] == 'codex')
        self.assertEqual((codex_note['label'], codex_note['agent_label']), ('Laptop', 'Codex'))
        # Secret-bearing note never leaks its text
        creds = next(n for n in res['notes'] if n['name'] == 'creds.md')
        self.assertIsNone(creds['text'])
        self.assertIsNotNone(creds['refused'])

    def test_only_reviewed_versions_are_saved_and_forgotten(self):
        folder = self.homes['laptop'] / '.codex/memories/switchboard'
        folder.mkdir(parents=True)
        path = folder / 'note.md'
        path.write_text('Original')
        query = dict(machine=['studio'], sid=[self.studio_sid])
        read = lambda: self.app.get('/api/project_notes', query)
        initial = read()
        body = dict(machine='studio', sid=self.studio_sid, revision=initial['revision'],
                    action='project', note_id=initial['notes'][0]['note_id'])
        route = '/api/shared_files/note'
        with self.assertRaises(server.HttpError):
            self.app.post(route, body)
        path.write_text('Changed')
        with self.assertRaises(server.HttpError):
            self.app.post(route, body, ua='SwitchboardApp/2')
        path.write_text('Original')
        self.app.post(route, body, ua='SwitchboardDesktop/1')
        path.write_text('Changed')
        self.assertEqual({n['text'] for n in read()['notes']}, {'Original', 'Changed'})
        self.down.add('laptop')
        self.app.fleet.poll()
        saved = read()
        self.assertEqual(saved['notes'][0]['scope'], 'project')
        self.app.post(route, dict(body, action='remove_source', revision=saved['revision']), ua='SwitchboardApp/2')
        self.down.clear()
        self.app.fleet.poll()
        path.write_text('Original')
        self.assertFalse(read()['notes'])
        with self.assertRaises(server.HttpError):
            self.app.post(route, body, ua='SwitchboardDesktop/1')
        self.assertEqual(path.read_text(), 'Original')

    def test_memory_directory_link_cannot_export_unrelated_files(self):
        home = self.homes['laptop']
        folder = home / '.claude/projects/example-switchboard'
        folder.mkdir(parents=True)
        (home / 'unrelated.md').write_text('Unrelated')
        try:
            (folder / 'memory').symlink_to(home, target_is_directory=True)
        except OSError:
            self.skipTest('Directory symlinks unavailable')
        result = self.app.get('/api/project_notes', {'project': ['switchboard']})
        self.assertEqual(result['notes'], [])

    def test_refused_note_does_not_leak_title_or_text(self):
        from unittest.mock import patch
        data = {'notes': [{'name': 'note.md', 'title': 'private heading', 'text': 'private body', 'refused': 'Skipped'}]}
        with patch.object(self.app, '_call', return_value=data):
            res = self.app.get('/api/project_notes', {'machine': ['studio'], 'sid': [self.studio_sid]})
        self.assertTrue(res['notes'])
        self.assertNotIn('private', str(res))

    def test_offline_computer_is_reported_not_treated_as_empty(self):
        self.down.add('tower')
        self.app.fleet.poll()
        res = self.app.get('/api/project_notes', {'machine': ['studio'], 'sid': [self.studio_sid]})
        self.assertTrue(res['ok'])
        self.assertEqual(res['notes'], [])
        self.assertEqual(len(res['offline']), 1)
        self.assertEqual(res['offline'][0]['machine'], 'tower')
        self.assertEqual(res['offline'][0]['label'], 'Tower')

    def test_corrupt_saved_note_entry_is_ignored_on_reload(self):
        path = Path(self.app.state_dir) / 'shared_files.json'
        path.write_text('{"notes": {"bad": {"scope": "project"}, "notdict": 5}, "revision": "r1", "removed": [123, "ok"]}')
        self.app.feat.syncfiles.mem.open()
        res = self.app.get('/api/project_notes', {'machine': ['studio'], 'sid': [self.studio_sid]})
        self.assertTrue(res['ok'])
        self.assertEqual(res['notes'], [])


if __name__ == '__main__':
    unittest.main()
