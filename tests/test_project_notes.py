"""Tests for #223: Read-only project notes from other computers (helper + server)."""
import sys, threading, unittest
from unittest import mock
from pathlib import Path
from tempfile import mkdtemp


_PRIVATE = ('agent/sb.py', 'server/server.py', 'server/fleet.py', 'server/syncfiles.py')
if not all((Path(__file__).resolve().parents[1] / path).is_file() for path in _PRIVATE):
    raise unittest.SkipTest('Private files are missing from this export.')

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

    def test_mapped_project_uses_its_remote_name_and_skips_unrelated_copies(self):
        for machine, name in [('laptop', 'renamed'), ('laptop', 'other-renamed'), ('tower', 'switchboard')]:
            folder = self.homes[machine] / '.codex/memories' / name
            folder.mkdir(parents=True)
            (folder / 'note.md').write_text(name)
        projects = self.app.feat.projects
        copies = [dict(machine='studio', folder='switchboard'), dict(machine='laptop', folder='work/renamed')]
        with mock.patch.object(projects, 'project_of', return_value='shared'), mock.patch.object(projects, 'copies', return_value=copies):
            out = self.app.get('/api/project_notes', dict(machine=['studio'], sid=[self.studio_sid]))
        self.assertEqual([n['text'] for n in out['notes']], ['renamed'])

    def test_mapped_names_are_literal_and_require_a_helper_that_understands_exact(self):
        base = self.homes['laptop'] / '.codex/memories'
        (base / 'a-b').mkdir(parents=True)
        (base / 'a-b' / 'note.md').write_text('other')
        (base / 'a-b.md').write_text('other')
        (base / 'a.b.md').write_text('right')
        projects = self.app.feat.projects
        copies = [dict(machine='laptop', folder='work/a.b')]
        query = dict(machine=['studio'], sid=[self.studio_sid], folder=['wrong'], project=['wrong'])
        with mock.patch.object(projects, 'project_of', return_value='shared') as group, \
                mock.patch.object(projects, 'copies', return_value=copies):
            out = self.app.get('/api/project_notes', query)
            group.assert_any_call('studio', 'switchboard')
            self.assertEqual([n['text'] for n in out['notes']], ['right'])
            with mock.patch.object(self.app, '_call', return_value={'notes': [{'text': 'other'}]}):
                out = self.app.get('/api/project_notes', query)
            self.assertFalse(out['notes'])
            self.assertEqual(out['unsupported'][0]['machine'], 'laptop')

    def test_saved_project_note_does_not_follow_a_basename(self):
        folder = self.homes['laptop'] / '.codex/memories/switchboard'
        folder.mkdir(parents=True)
        (folder / 'note.md').write_text('First only')
        query = dict(machine=['studio'], folder=['first/switchboard'])
        first = self.app.get('/api/project_notes', query)
        body = dict(machine='studio', folder='first/switchboard', revision=first['revision'],
                    action='project', note_id=first['notes'][0]['note_id'])
        with self.assertRaises(server.HttpError):
            self.app.post('/api/shared_files/note', dict(body, action='computer'), ua='SwitchboardDesktop/1')
        self.app.post('/api/shared_files/note', body, ua='SwitchboardDesktop/1')
        self.down.add('laptop')
        self.app.fleet.poll()
        self.assertEqual(self.app.get('/api/project_notes', query)['notes'][0]['text'], 'First only')
        query['folder'] = ['second/switchboard']
        self.assertFalse(self.app.get('/api/project_notes', query)['notes'])

    def test_unreadable_saved_notes_cannot_show_a_forgotten_copy(self):
        import durable
        with mock.patch.object(self.app.feat.syncfiles.mem, 'open', return_value=False), self.assertRaises(durable.Broken):
            self.app.feat.syncfiles.project_notes(dict(machine=['studio'], project=['switchboard']))

    def test_computer_note_belongs_to_one_project_on_that_computer(self):
        folder = self.homes['laptop'] / '.codex/memories/switchboard'
        folder.mkdir(parents=True)
        (folder / 'note.md').write_text('Local setup')
        read = lambda machine, project: self.app.get('/api/project_notes', dict(machine=[machine], project=[project]))
        first = read('studio', 'switchboard')
        body = dict(machine='studio', project='switchboard', revision=first['revision'],
                    action='computer', note_id=first['notes'][0]['note_id'])
        self.app.post('/api/shared_files/note', body, ua='SwitchboardDesktop/1')
        self.assertFalse(read('studio', 'switchboard')['notes'])
        self.assertFalse(read('laptop', 'other')['notes'])
        self.assertEqual(read('laptop', 'switchboard')['notes'][0]['text'], 'Local setup')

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
        with self.assertRaises(server.HttpError) as denied:
            self.app.post(route, dict(body, by='chat'), ua='SwitchboardDesktop/1')
        self.assertEqual(denied.exception.code, 403)
        path.write_text('Changed')
        with self.assertRaises(server.HttpError):
            self.app.post(route, body, ua='SwitchboardApp/2')
        path.write_text('Original')
        self.app.post(route, dict(body, by='you', **{'from': {'machine': 'studio'}}), ua='SwitchboardDesktop/1')
        path.write_text('Changed')
        versions = read()['notes']
        self.assertEqual({n['title'].split(':')[0] for n in versions},
                         {'Saved version', 'Different version on computer'})
        self.assertEqual({n['text'] for n in read()['notes']}, {'Original', 'Changed'})
        self.down.add('laptop')
        self.app.fleet.poll()
        saved = read()
        self.assertEqual(saved['notes'][0]['scope'], 'project')
        self.app.post(route, dict(body, action='remove_source', revision=saved['revision']), ua='SwitchboardApp/2')
        self.down.clear()
        self.app.fleet.poll()
        different = read()['notes']
        self.assertEqual([n['text'] for n in different], ['Changed'])
        self.assertFalse(different[0].get('scope'))
        path.write_text('Original')
        self.assertFalse(read()['notes'])
        with self.assertRaises(server.HttpError):
            self.app.post(route, body, ua='SwitchboardDesktop/1')
        self.assertEqual(path.read_text(), 'Original')

    def note_file(self, machine, text):
        folder = self.homes[machine] / '.codex/memories/switchboard'
        folder.mkdir(parents=True, exist_ok=True)
        path = folder / 'note.md'
        path.write_text(text)
        return path

    def test_choose_opposing_edits_only_after_reviewing_both(self):
        local = self.note_file('studio', 'Here')
        remote = self.note_file('laptop', 'There')
        query = dict(machine=['studio'], folder=['switchboard'], compare=['1'])
        read = lambda: self.app.get('/api/project_notes', query)
        post = lambda body: self.app.post('/api/shared_files/note', body, ua='SwitchboardDesktop/1')
        initial = read()
        row, = initial['notes']
        other, = row['conflicts']
        self.assertEqual((row['text'], other['text'], other['saved']), ('There', 'Here', False))
        choice = dict(machine='studio', folder='switchboard', revision=initial['revision'],
                      action='choose', note_id=other['note_id'], other_id=row['note_id'])
        local.write_text('Another edit')
        with self.assertRaises(server.HttpError) as err:
            post(choice)
        self.assertEqual(err.exception.code, 409)
        self.assertEqual(read()['revision'], initial['revision'])
        local.write_text('Here')
        with mock.patch.object(self.app.feat.syncfiles.mem, 'save', side_effect=OSError()):
            with self.assertRaises(OSError):
                self.app.feat.syncfiles.review_note(choice, 'desktop')
        self.assertEqual(read()['notes'][0]['conflicts'], [other])
        post(choice)
        winner, = read()['notes']
        self.assertEqual((winner['scope'], winner['text']), ('project', 'Here'))
        self.assertNotIn('conflicts', winner)
        self.assertNotIn('There', (self.state / 'shared_files.json').read_text())
        self.assertEqual(remote.read_text(), 'There')
        remote.write_text('New edit')
        changed = read()
        row, = [r for r in changed['notes'] if r.get('conflicts')]
        self.assertEqual((row['text'], row['conflicts'][0]['saved']), ('New edit', True))
        post(dict(choice, revision=changed['revision'], note_id=row['note_id'], other_id=winner['note_id']))
        self.assertEqual([(n['scope'], n['text']) for n in read()['notes']], [('project', 'New edit')])
        self.assertEqual(local.read_text(), 'Here')
        self.assertEqual(remote.read_text(), 'New edit')

    def test_local_only_note_can_be_reviewed_and_seen_on_a_linked_copy(self):
        path = self.note_file('studio', 'Use the test folder')
        query = dict(machine=['studio'], sid=[self.studio_sid], compare=['1'])
        projects = self.app.feat.projects
        copies = [dict(machine=m, folder='switchboard') for m in ('studio', 'laptop')]
        with mock.patch.object(projects, 'project_of', return_value='shared'), mock.patch.object(projects, 'copies', return_value=copies):
            self.assertEqual(self.app.get('/api/project_notes', query)['notes'], [])
            reply = self.app.get('/api/project_notes', dict(query, include_local=['1']))
            note, = reply['notes']
            self.assertEqual(note['machine'], 'studio')
            self.assertNotIn('scope', note)
            self.app.post('/api/shared_files/note', dict(machine='studio', sid=self.studio_sid, action='project',
                          revision=reply['revision'], note_id=note['note_id']), ua='SwitchboardApp/2')
            self.down.add('studio')
            self.app.fleet.poll()
            saved, = self.app.get('/api/project_notes', dict(machine=['laptop'], folder=['switchboard']))['notes']
            self.assertEqual((saved['scope'], saved['text'], saved['machine']), ('project', path.read_text(), 'studio'))
            self.assertFalse((self.homes['laptop'] / '.codex/memories/switchboard/note.md').exists())

    def test_same_filename_across_agents_keeps_both_origins(self):
        self.note_file('studio', 'Use blue')
        other = self.homes['laptop'] / '.claude/projects/example-switchboard/memory'
        other.mkdir(parents=True)
        (other / 'note.md').write_text('Use green')
        query = dict(machine=['studio'], sid=[self.studio_sid], compare=['1'], include_local=['1'])
        rows = self.app.get('/api/project_notes', query)['notes']
        self.assertEqual({r['agent'] for r in rows}, {'claude', 'codex'})
        first, = [n for n in rows if n.get('conflicts')]
        alternative, = first['conflicts']
        self.assertEqual((first['text'], alternative['text']), ('Use green', 'Use blue'))
        self.assertIn('Codex', alternative['label'])
        reply = self.app.get('/api/project_notes', query)
        self.app.post('/api/shared_files/note', dict(machine='studio', sid=self.studio_sid, action='choose',
                      revision=reply['revision'], note_id=alternative['note_id'], other_id=first['note_id']),
                      ua='SwitchboardApp/2')
        self.note_file('tower', 'Use green')
        kept, = self.app.get('/api/project_notes', query)['notes']
        self.assertEqual((kept['scope'], kept['text']), ('project', 'Use blue'))

    def test_bulk_removal_hides_offline_copies_but_allows_new_edits(self):
        self.note_file('laptop', 'First')
        duplicate = self.note_file('tower', 'First')
        self.down.add('tower')
        self.app.fleet.poll()
        read = lambda: self.app.get('/api/project_notes', dict(machine=['studio'], sid=[self.studio_sid]))
        first = read()
        body = dict(machine='studio', sid=self.studio_sid, note_id=first['notes'][0]['note_id'])
        for action in ('project', 'remove_source'):
            self.app.post('/api/shared_files/note', dict(body, revision=read()['revision'], action=action),
                          ua='SwitchboardDesktop/1')
        self.down.clear()
        self.app.fleet.poll()
        self.app.feat.syncfiles.mem.loaded = False
        self.assertEqual(read()['notes'], [])
        duplicate.write_text('Second')
        self.assertEqual([n['text'] for n in read()['notes']], ['Second'])

    def test_an_offline_computer_cannot_confirm_a_save(self):
        self.note_file('laptop', 'Reviewed text')
        query = dict(machine=['studio'], sid=[self.studio_sid])
        read = self.app.get('/api/project_notes', query)
        body = dict(machine='studio', sid=self.studio_sid, revision=read['revision'],
                    action='project', note_id=read['notes'][0]['note_id'])
        computer, chat = self.app._session('studio', self.studio_sid)
        with (mock.patch.object(self.app, '_session', return_value=(dict(computer, online=False), chat)),
              self.assertRaises(server.HttpError)):
            self.app.post('/api/shared_files/note', body, ua='SwitchboardDesktop/1')
        # A chat that was quiet for days still has its notes.
        with mock.patch.object(self.app, '_session', return_value=(computer, dict(chat, stale=True))):
            self.assertEqual(self.app.get('/api/project_notes', query)['revision'], read['revision'])
            self.app.post('/api/shared_files/note', body, ua='SwitchboardDesktop/1')
        self.assertEqual(self.app.get('/api/project_notes', query)['notes'][0]['scope'], 'project')

    def test_user_note_is_not_saved_twice_from_another_folder(self):
        self.note_file('laptop', 'Same source')
        query = dict(machine=['studio'], sid=[self.studio_sid])
        read = self.app.get('/api/project_notes', query)
        body = dict(machine='studio', sid=self.studio_sid, revision=read['revision'],
                    action='user', note_id=read['notes'][0]['note_id'])
        self.app.post('/api/shared_files/note', body, ua='SwitchboardDesktop/1')
        other = dict(machine=['studio'], folder=['other/switchboard'])
        only, = self.app.get('/api/project_notes', other)['notes']
        self.assertEqual(only['scope'], 'user')

    def test_unverified_chat_is_not_an_empty_project(self):
        with mock.patch.object(self.app, '_session', side_effect=OSError()), self.assertRaises(server.HttpError):
            self.app.get('/api/project_notes', dict(machine=['studio'], sid=[self.studio_sid]))

    def test_note_secret_in_metadata_is_hidden_and_cannot_be_saved(self):
        token = 'sk-ant-' + 'Abcdef0123456789xyz'
        row = dict(agent='codex', name=token + '.md', text='Ordinary')
        with mock.patch.object(self.app, '_call', return_value={'notes': [row]}):
            response = self.app.get('/api/project_notes', dict(machine=['studio'], sid=[self.studio_sid]))
        self.assertTrue(response['notes'])
        self.assertNotIn(token, str(response))
        self.assertTrue(all(n['refused'] and not n.get('note_id') for n in response['notes']))

    def test_offline_duplicate_cannot_revive_removed_project_note(self):
        self.note_file('laptop', 'Old')
        duplicate = self.note_file('tower', 'Old')
        self.down.add('tower')
        self.app.fleet.poll()
        query = dict(machine=['studio'], sid=[self.studio_sid], compare=['1'])
        read = lambda: self.app.get('/api/project_notes', query)
        first = read()
        body = dict(machine='studio', sid=self.studio_sid, action='project', revision=first['revision'],
                    note_id=first['notes'][0]['note_id'])
        post = lambda body: self.app.post('/api/shared_files/note', body, ua='SwitchboardDesktop/1')
        post(body)
        post(dict(body, action='remove', revision=read()['revision']))
        self.app.feat.syncfiles.mem.loaded = False
        self.down.clear()
        self.app.fleet.poll()
        self.assertFalse(read()['notes'])
        self.assertEqual(duplicate.read_text(), 'Old')
        duplicate.write_text('Edited offline')
        self.assertEqual([n['text'] for n in read()['notes']], ['Edited offline'])

    def test_peer_conflict_cannot_be_decided_by_a_stale_or_unrelated_choice(self):
        self.note_file('laptop', 'First')
        self.note_file('tower', 'Second')
        read = lambda: self.app.get('/api/project_notes', dict(machine=['studio'], sid=[self.studio_sid], compare=['1']))
        current = read()
        primary, = [n for n in current['notes'] if n.get('conflicts')]
        alternative, = primary['conflicts']
        body = dict(machine='studio', sid=self.studio_sid, action='choose', revision=current['revision'],
                    note_id=primary['note_id'], other_id=alternative['note_id'])
        post = lambda body: self.app.post('/api/shared_files/note', body, ua='SwitchboardDesktop/1')
        with self.assertRaises(server.HttpError):
            post(dict(body, other_id='0'*64))
        post(body)
        with self.assertRaises(server.HttpError):
            post(dict(body, note_id=body['other_id'], other_id=body['note_id']))
        self.assertEqual([n['text'] for n in read()['notes']], [primary['text']])

    def test_choice_forgets_identical_saved_project_versions(self):
        self.note_file('laptop', 'Old')
        self.note_file('tower', 'Old')
        self.note_file('studio', 'New')
        query = dict(machine=['studio'], sid=[self.studio_sid], compare=['1'])
        read = lambda: self.app.get('/api/project_notes', query)
        post = lambda **kw: self.app.post('/api/shared_files/note', dict(
            machine='studio', sid=self.studio_sid, **kw), ua='SwitchboardDesktop/1')
        for row in read()['notes']:
            post(action='project', revision=read()['revision'], note_id=row['note_id'])
        self.down.add('tower')
        self.app.fleet.poll()
        current = read()
        saved, = [n for n in current['notes'] if n.get('conflicts')]
        other, = saved['conflicts']
        self.assertEqual((saved['text'], other['text']), ('Old', 'New'))
        post(action='choose', revision=current['revision'], note_id=other['note_id'], other_id=saved['note_id'])
        self.app.feat.syncfiles.mem.loaded = False
        self.assertEqual([n['text'] for n in read()['notes']], ['New'])
        self.down.clear()
        self.app.fleet.poll()
        self.assertEqual([n['text'] for n in read()['notes']], ['New'])

    def test_bad_note_identity_cannot_create_a_choice(self):
        query = dict(machine=['studio'], sid=[self.studio_sid], compare=['1'])
        with mock.patch.object(self.app, '_call', return_value={'notes': [{'text': 'Unknown'}]}):
            reply = self.app.get('/api/project_notes', query)
            self.assertFalse(reply['notes'])
            self.assertTrue(reply['offline'])
        row = dict(name='note.md', agent='codex', text='Readable', mtime='unknown')
        with mock.patch.object(self.app, '_call', return_value={'notes': [row]}):
            reply = self.app.get('/api/project_notes', query)
            self.assertTrue(reply['notes'])
            self.assertIsNone(reply['notes'][0]['mtime'])

    def test_missing_notes_list_is_not_a_confirmed_empty_list(self):
        with mock.patch.object(self.app, '_call', return_value={'ok': True}):
            reply = self.app.get('/api/project_notes', dict(machine=['studio'], sid=[self.studio_sid]))
        self.assertEqual({x['machine'] for x in reply['offline']}, {'tower', 'laptop'})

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
        path.write_text('{"notes": {"bad": {"scope":"project","name":"x","machine":"tower","label":"T"},'
                        '"unknown":{"scope":"other","machine":"tower","label":"T","name":"x","group":"g"},'
                        '"notdict":5},"revision":"r1","removed":[123,"ok"]}')
        self.app.feat.syncfiles.mem.loaded = False
        self.app.feat.syncfiles.mem.open()
        self.assertEqual(self.app.feat.syncfiles.state['revision'], 'r1')
        res = self.app.get('/api/project_notes', {'machine': ['studio'], 'sid': [self.studio_sid]})
        self.assertTrue(res['ok'])
        self.assertEqual(res['notes'], [])


if __name__ == '__main__':
    unittest.main()
