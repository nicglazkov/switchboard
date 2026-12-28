"""What the helper reads from a project: a downloaded one can bring a file with no end, a pipe nobody writes to, a file of
many gigabytes, or a link to somebody else's computer (#466). None of them may use up the memory, hang the helper or be
followed. The endless ones run in a process of their own with little memory, so a reader without a limit only ends that."""
import contextlib, io, json, os, pathlib, subprocess, sys, tempfile, unittest
from pathlib import Path
from unittest import mock
from tests.helpers import fresh_sb, net_path, sb_options

ROOT = Path(__file__).resolve().parents[1]
CHILD = '''
import json, os, resource, sys
resource.setrlimit(resource.RLIMIT_AS, (600 << 20, 600 << 20))
from tests.test_project_reads import PLACES
from tests.helpers import fresh_sb, sb_options
from pathlib import Path
sb = fresh_sb(sys.argv[1])
sb_options(sb, setup_shared_context=True)
try:
    PLACES[sys.argv[2]][1](sb, Path(sys.argv[3]))
except ValueError as e:
    print('refused:', e)
print('done')
'''


# {a place: (the file in the project, what reads it)}. `p` is the project, in the Claude folder.
PLACES = {
    'settings.json': ('.claude/settings.json', lambda sb, p: sb.shared_context('codex', str(p), str(p.parent.parent / '.codex-work'))),
    'settings.local.json': ('.claude/settings.local.json', lambda sb, p: sb.shared_context('codex', str(p), str(p.parent.parent / '.codex-work'))),
    'CLAUDE.md': ('CLAUDE.md', lambda sb, p: sb.shared_context('codex', str(p), str(p.parent.parent / '.codex-work'))),
    'AGENTS.md': ('AGENTS.md', lambda sb, p: sb.shared_context('claude', str(p))),
    '.git': ('.git', lambda sb, p: sb._git_branch(str(p))),
    'HEAD': ('.git/HEAD', lambda sb, p: sb._git_branch(str(p))),
    'SKILL.md': ('SKILL.md', lambda sb, p: sb.pack_folder(p)),
    'a file of a skill': ('run.py', lambda sb, p: ((p / 'SKILL.md').write_text('x'), sb.pack_folder(p))),
    'a file with no ending': ('run', lambda sb, p: sb.collect_dir(p, code=True)),
    'plugin.json': ('.claude-plugin/plugin.json', lambda sb, p: sb.pack_folder(p)),
    'switchboard.json': ('.claude-plugin/switchboard.json', lambda sb, p: ((p / '.claude-plugin' / 'plugin.json').write_text('{"name":"x"}'), sb.pack_folder(p))),
    'an installed plugin': ('.mcp.json', lambda sb, p: sb._plugin_mcps()),
    'the Claude folder .mcp.json': ('../.mcp.json', lambda sb, p: sb._mcp_raw()),
    'skills in the Claude folder': ('../.claude/skills/s/SKILL.md', lambda sb, p: sb.library_sources()),
    'the look for projects, config': ('.git/config', lambda sb, p: ((p / '.git' / 'HEAD').write_text('ref: refs/heads/main'), sb.rpc_projects({}, 0))),
    'the look for projects, HEAD': ('.git/HEAD', lambda sb, p: sb.rpc_projects({}, 0)),
    'the look for projects, commondir': ('.git/commondir', lambda sb, p: sb.rpc_projects({}, 0)),
    'the file list': ('notes.txt', lambda sb, p: sb.list_files('app', 'notes.txt')),
}


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(os.path.realpath(tempfile.mkdtemp()))
        self.home, self.root = self.tmp / 'home', self.tmp / 'home' / 'Claude'
        self.cdir, self.repo = self.home / '.claude', self.root / 'app'
        self.repo.mkdir(parents=True)
        (self.cdir / 'plugins').mkdir(parents=True)
        (self.cdir / 'plugins' / 'installed_plugins.json').write_text(json.dumps({'plugins': {'p@m': [{'installPath': str(self.repo)}]}}))
        (self.home / '.codex-work').mkdir()
        env = {'SB_USER_HOME': str(self.home), 'SB_CLAUDE_DIR': str(self.cdir), 'SB_ROOT': str(self.root),
               'SB_USER_CODEX_HOME': str(self.home / '.codex')}
        p = mock.patch.dict(os.environ, env)
        p.start()
        self.addCleanup(p.stop)
        self.sb = fresh_sb(self.tmp)
        sb_options(self.sb, setup_shared_context=True)


@unittest.skipUnless(sys.platform.startswith('linux'), 'needs /dev/zero and a memory limit')
class EndlessTest(Base):
    def put(self, kind, f):
        f.parent.mkdir(parents=True, exist_ok=True)
        if kind == 'a link to a file with no end':
            f.symlink_to('/dev/zero')
        elif kind == 'a pipe':
            os.mkfifo(f)
        elif kind == 'a link to a pipe':
            os.mkfifo(self.tmp / 'pipe')
            f.symlink_to(self.tmp / 'pipe')
        else:
            with open(f, 'wb') as fh:
                fh.truncate(4 << 30)  # 4 GB that takes no room on the disk

    def test_nothing_endless_or_huge_is_read_to_its_end(self):
        bad = []
        for kind in ('a link to a file with no end', 'a pipe', 'a link to a pipe', 'a file of 4 GB'):
            for place, (rel, _) in PLACES.items():
                self.setUp()
                self.put(kind, self.repo / rel)
                try:
                    r = subprocess.run([sys.executable, '-c', CHILD, str(self.tmp), place, str(self.repo)], cwd=ROOT, timeout=15,
                                       capture_output=True, text=True, env=dict(os.environ, PYTHONPATH=os.pathsep.join(sys.path)))
                    if not r.stdout.endswith('done\n'):
                        bad.append(f'{place}, {kind}: {r.stderr.strip()[-200:]}')
                except subprocess.TimeoutExpired:
                    bad.append(f'{place}, {kind}: hangs')
        self.assertEqual(bad, [], '\n' + '\n'.join(bad))


class PlainReadTest(Base):
    def test_only_a_plain_file_within_the_limit_is_read(self):
        f, read = self.repo / 'f', self.sb.read_plain
        f.write_bytes(b'x' * 100)
        self.assertEqual(read(f, 100), b'x' * 100)
        with self.assertRaises(OSError):
            read(f, 99)
        self.assertEqual(read(f, 10, cut=True), b'x' * 10)
        for p in (self.repo, self.repo / 'none'):
            with self.assertRaises(OSError):
                read(p)

    def test_text_and_json_say_none_when_they_cannot_be_read(self):
        f = self.repo / 'f.json'
        f.write_bytes(b'{"a":\r\n1}')
        self.assertEqual(self.sb.plain_text(f), '{"a":\n1}')
        self.assertEqual(self.sb.plain_json(f), {'a': 1})
        for raw in (b'[1]', b'{', b'\xff\xfe', b'[' * 200_000):
            f.write_bytes(raw)
            self.assertIsNone(self.sb.plain_json(f))
        self.assertIsNone(self.sb.plain_text(self.repo / 'none'))


class LinksOutTest(Base):
    """Every link here leads to <away> over the network (net_path): a look through one shows in `seen`."""
    def setUp(self):
        super().setUp()
        self.away = self.tmp / 'away'
        (self.away / 'sub').mkdir(parents=True)
        (self.away / '.git').mkdir()
        (self.away / 'SKILL.md').write_text('---\ndescription: FAR\n---\n')
        self.links, self.seen = [], []

    def link(self, rel):
        p = self.root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        from tests.helpers import fixture_symlink
        fixture_symlink(net_path(self.away), p, target_is_directory=True)
        self.links.append(str(p))

    @contextlib.contextmanager
    def watch(self):
        def note(p, follows):
            if not isinstance(p, (str, os.PathLike)):
                return
            p = os.path.abspath(p)
            if os.path.splitdrive(self.away)[1] in p or any(p.startswith(x + os.sep) or follows and p == x for x in self.links):
                self.seen.append(p)

        def spy(real, follows):
            def f(p='.', *a, **k):
                note(p, follows and k.get('follow_symlinks', True))
                return real(p, *a, **k)
            return f
        scandir = os.scandir

        class Entry:
            def __init__(self, e):
                self.e, self.name, self.path = e, e.name, e.path

            def __fspath__(self):
                return self.path

            def __getattr__(self, n):
                def f(*a, **k):
                    if n in ('is_dir', 'is_file', 'stat'):
                        note(self.path, k.get('follow_symlinks', True))
                    return getattr(self.e, n)(*a, **k)
                return f

        class Scan:
            def __init__(self, p='.'):
                note(p, True)
                self.it = scandir(p)

            def __iter__(self):
                return self

            def __next__(self):
                return Entry(next(self.it))

            def __enter__(self):
                return self

            def __exit__(self, *a):
                self.it.close()

            def close(self):
                self.it.close()
        # what Path.is_dir and the like ask on Windows, without os.stat
        looks = {n: spy(getattr(os.path, n), n != 'lexists') for n in ('lexists', 'isdir', 'isfile', 'exists', '_getfinalpathname') if n == 'lexists' or os.name == 'nt'}
        own = getattr(pathlib, '_normal_accessor', None)  # until Python 3.10 pathlib keeps the functions it asks with
        kept = {n: Scan if n == 'scandir' else spy(getattr(own, n), n != 'lstat') for n in ('stat', 'lstat', 'open', 'listdir', 'scandir') if own}
        with mock.patch.multiple(own, **kept) if own else contextlib.nullcontext(), mock.patch.multiple(os.path, **looks), \
                mock.patch.multiple(os, scandir=Scan, stat=spy(os.stat, True), listdir=spy(os.listdir, True), open=spy(os.open, True),
                                 lstat=spy(os.lstat, False), readlink=spy(os.readlink, False)), \
                mock.patch.object(io, 'open', spy(io.open, True)):
            yield

    def check(self, what, call):
        self.seen.clear()
        with self.watch():
            try:
                got = call()
            except ValueError:
                got = None
        self.assertEqual(self.seen, [], what)
        return got

    def test_the_spy_sees_a_link_that_is_followed(self):
        self.link('app/far')
        for look in (lambda: (self.repo / 'far').is_dir(), lambda: list(os.walk(self.repo)), lambda: (self.repo / 'far' / 'SKILL.md').read_text(),
                     lambda: [e.is_dir() for e in os.scandir(self.repo)], lambda: list((self.repo / 'far').iterdir())):
            self.seen.clear()
            with self.watch():
                look()
            self.assertTrue(self.seen)

    def test_no_folder_list_looks_through_a_link(self):
        sb = self.sb
        for rel in ('app/far', 'far', 'app/deep/far', '.claude/skills/far', 'app/run', 'app/x.py'):
            self.link(rel)
        (self.repo / 'src').mkdir()
        (self.repo / 'SKILL.md').write_text('---\ndescription: mine\n---\n')
        home = 'Claude'
        self.assertEqual(self.check('list_folders', lambda: [x['folder'] for x in sb.list_folders(0)]), ['app'])
        self.assertEqual(self.check('_repos', lambda: sb._repos(self.root, 30)), [])
        self.assertEqual(self.check('folder_children', lambda: [(x['name'], x['kids']) for x in sb.folder_children('')]), [('app', True)])
        self.assertEqual(self.check('in a project', lambda: [x['name'] for x in sb.folder_children('app')]), ['deep', 'src'])
        self.assertEqual(self.check('root_dirs', lambda: [x['name'] for x in sb.root_dirs(home)['folders']]), ['app'])
        self.assertEqual(self.check('list_files', lambda: [x['name'] for x in sb.list_files('app')['dirs']]), ['deep', 'src'])
        out, skipped = self.check('collect_dir', lambda: sb.collect_dir(self.repo, code=True))
        self.assertEqual([n for n, _ in out], [])
        self.assertTrue({'far', 'run', 'x.py', 'deep/far'} <= set(skipped))
        self.assertIsNotNone(self.check('pack_folder', lambda: sb.pack_folder(self.repo)))
        self.assertEqual(self.check('library_sources', lambda: sb.library_sources()['skills']), [])

    def test_a_folder_asked_for_through_a_link_is_refused_before_it_is_looked_at(self):
        self.link('app/far')
        for call in (lambda: self.sb.folder_children('app/far'), lambda: self.sb.list_files('app/far'), lambda: self.sb.list_files('app', 'far'),
                     lambda: self.sb.resolve_folder('app/far/sub'), lambda: self.sb.resolve_folder('app/far/new', must_exist=False, strict_last=True)):
            self.assertIsNone(self.check('asked for', call))

    def test_a_projects_own_files_are_not_opened_through_a_link(self):
        for rel in ('app/.claude', 'app/.agents', 'app/.git', 'app/.claude-plugin', 'app/.mcp.json', '.mcp.json'):
            self.link(rel)
        for name, (_, call) in PLACES.items():
            if name not in ('a file of a skill', 'switchboard.json', 'the look for projects, config'):  # (they write first)
                self.check(name, lambda: call(self.sb, self.repo))

    def test_a_skills_folder_that_leads_out_of_the_project_is_not_listed(self):
        from tests.helpers import fixture_symlink
        out = self.home / 'Documents'
        (out / 's').mkdir(parents=True)
        (out / 's' / 'SKILL.md').write_text('---\nname: priv\n---\n')
        (out / 'settings.json').write_text('{}')
        (self.repo / '.git').mkdir()
        for n in ('.claude', '.agents'):
            (self.repo / n).mkdir()
            fixture_symlink(out, self.repo / n / 'skills', target_is_directory=True)
        with self.subTest(link='settings'):
            fixture_symlink(out / 'settings.json', self.repo / '.claude' / 'settings.json')
        opened, real = [], {n: getattr(os, n) for n in ('open', 'scandir', 'listdir')}

        def note(n):
            return lambda p='.', *a, **k: (opened.append(os.path.realpath(p)), real[n](p, *a, **k))[1]
        with mock.patch.multiple(os, **{n: note(n) for n in real}):  # what brings up the permission window on a Mac
            t = self.sb.shared_context('codex', str(self.repo), str(self.home / '.codex-work'))
            self.sb.shared_context('claude', str(self.repo))
        self.assertEqual([p for p in opened if str(out) in p], [])
        self.assertIn('.claude/skills', (t or '').replace('\\', '/'))

    def test_a_link_in_windows_own_device_words_is_refused(self):
        real = os.readlink
        for to in (r'\Device\Mup\far-host\share', r'\Sessions\0\DosDevices\00000000-00000001\Z:\x', r'\nobody\knows', r'\DosDevices\UNC\far-host\share', r'\GLOBAL??\UNC\far-host\share', r'\device\mup\far-host\x'):
            with mock.patch.object(os, 'readlink', lambda p, *a, **k: to if str(p).endswith('odd') else real(p, *a, **k)):
                self.assertIsNone(self.sb._follow(self.repo, 'odd/x'), to)

    def test_windows_drive_root_symlink_is_followed_only_when_marked_relative(self):
        # Reparse buffer binary layout: tag (0..4) + 12 bytes + flags (16..20)
        rel_symlink = (0xA000000C).to_bytes(4, 'little') + bytes(12) + (1).to_bytes(4, 'little')
        abs_symlink = (0xA000000C).to_bytes(4, 'little') + bytes(12) + (0).to_bytes(4, 'little')
        junction = (0xA0000003).to_bytes(4, 'little') + bytes(12) + (1).to_bytes(4, 'little')
        self.assertTrue(self.sb._win_reparse_relative(rel_symlink))
        self.assertFalse(self.sb._win_reparse_relative(abs_symlink))
        self.assertFalse(self.sb._win_reparse_relative(junction))
        self.assertFalse(self.sb._win_reparse_relative(rel_symlink[:16]))

        real = os.readlink
        link_p = self.repo / 'CLAUDE.md'
        with mock.patch.object(os, 'readlink', lambda p, *a, **k: r'\Users\you\shared\CLAUDE.md' if Path(p) == link_p else real(p, *a, **k)):
            with mock.patch.object(self.sb, '_win_symlink_relative', lambda p: True):
                self.assertIsNotNone(self.sb._follow(self.repo, 'CLAUDE.md'))
            with mock.patch.object(self.sb, '_win_symlink_relative', lambda p: False):
                self.assertIsNone(self.sb._follow(self.repo, 'CLAUDE.md'))

    def test_importing_an_mcp_server_looks_at_no_other_computer(self):
        self.link('app/far')
        (self.away / 'run.py').write_text('print(1)')
        far = net_path(self.away)
        for word in (f'{far}/run.py', f'--config={far}/run.py', f'{self.repo}/far/run.py', f'--config={self.repo}/far/run.py',
                     f'{self.repo}/far/../run.py', '~/Claude/app/far/run.py', '/\\' + far[2:] + '/run.py'):
            for conf in ({'command': 'python3', 'args': [word]}, {'command': word}):
                with self.subTest(conf):
                    self.assertEqual(self.check(word, lambda: self.sb._named_path(word)), (None, None))
                    got = self.check(word, lambda: self.sb.mcp_bundle('x', conf, 'x'))
                    self.assertFalse(got and any('files/' in n for n, _ in got[0]))
        (self.repo / 'run.py').write_text('print(1)')
        self.assertEqual(self.sb._named_path(f'--config={self.repo}/run.py'), ('--config=', self.repo / 'run.py'))

    def test_an_import_past_a_link_and_back_is_not_followed(self):
        self.link('app/far')
        (self.repo / 'CLAUDE.md').write_text('REPO rule @far/../x.md')
        (self.tmp / 'x.md').write_text('FAR text')
        t = self.check('@far/../x.md', lambda: self.sb.shared_context('codex', str(self.repo), str(self.home / '.codex-work')))
        self.assertIn('REPO rule', t)
        self.assertNotIn('FAR', t)

    def test_one_odd_entry_takes_nothing_else_away(self):
        for n in ('a.py', 'b.py'):
            (self.repo / n).write_text('x')
        real = os.scandir

        class Odd:
            def __init__(self, e):
                self.name, self.path = e.name, e.path

            def is_dir(self, follow_symlinks=True):
                raise OSError('no')
        with mock.patch.object(os, 'scandir', lambda p: contextlib.nullcontext([Odd(e) if e.name == 'a.py' else e for e in real(p)])):
            (_, dirs, files), = self.sb.walk_plain(self.repo)
        self.assertEqual((dirs, sorted(files)), ([], ['a.py', 'b.py']))
        for bad in ([1], 'x', 7):
            (self.root / '.mcp.json').write_text(json.dumps({'mcpServers': bad}))
            self.assertEqual(self.sb.library_sources()['mcp'], [])

    def test_links_that_stay_on_this_computer_still_work(self):
        (self.root / 'real' / '.git').mkdir(parents=True)
        (self.root / 'real' / '.git' / 'HEAD').write_text('ref: refs/heads/main\n')
        other = self.home / 'other'
        (other / '.git').mkdir(parents=True)
        from tests.helpers import fixture_symlink
        fixture_symlink(other, self.root / 'mine', target_is_directory=True)
        (self.root / 'wt').mkdir()
        fixture_symlink(self.root / 'real' / '.git', self.root / 'wt' / '.git', target_is_directory=True)
        self.assertIn('mine', [x['folder'] for x in self.sb.list_folders(0)])
        self.assertIn('mine', self.sb._repos(self.root, 30))
        self.assertEqual(self.sb._git_branch(str(self.root / 'wt')), 'main')

    def test_mac_git_branch_never_reads_documents_unless_already_allowed(self):
        docs = self.home / 'Documents'
        repo_git = docs / 'work' / '.git' / 'worktrees' / 'wt'
        repo_git.mkdir(parents=True)
        (repo_git / 'HEAD').write_text('ref: refs/heads/feat\n')
        (self.repo / '.git').write_text(f'gitdir: {repo_git}\n')
        opened, real_open = [], os.open

        def spy_open(p, *a, **k):
            opened.append(os.path.abspath(p))
            return real_open(p, *a, **k)

        with mock.patch.object(self.sb, 'IS_MAC', True):
            with mock.patch.object(os, 'open', spy_open):
                self.assertIsNone(self.sb._git_branch(str(self.repo)))
            self.assertEqual([p for p in opened if str(docs) in p], [], 'must not open anything inside Documents')

            # A worktree already inside Documents shows its branch (same area).
            wt_in_docs = docs / 'wt'
            wt_in_docs.mkdir()
            (wt_in_docs / '.git').write_text(f'gitdir: {repo_git}\n')
            self.assertEqual(self.sb._git_branch(str(wt_in_docs)), 'feat')

            # When Switchboard's root itself is in Documents, worktrees pointing there also work.
            with mock.patch.dict(os.environ, {'SB_ROOT': str(docs)}):
                self.assertEqual(self.sb._git_branch(str(self.repo)), 'feat')


if __name__ == '__main__':
    unittest.main()
