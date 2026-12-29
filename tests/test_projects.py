"""Projects (#220): one identity for a folder on every computer. The helper's side against real git folders, the
server's side against made-up answers from two computers."""
import itertools, json, os, random, shutil, subprocess, sys, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock
from tests.helpers import fresh_sb
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, projects, server  # noqa: E402
from tests.test_server import MACH  # noqa: E402

SECRET = 'ghp_FAKEtoken0123456789'
SAME = ['git@github.com:Studio/App.git', 'https://github.com/studio/app', 'https://github.com/studio/app.git/',
        f'https://user:{SECRET}@github.com/studio/app.git', f'https://{SECRET}@github.com/studio/app.git?token={SECRET}',
        'ssh://git@github.com:22/studio/app.git', 'ssh://git@ssh.github.com:443/studio/app.git', 'git://github.com/studio/app.git',
        'git+ssh://git@github.com/studio/app', 'HTTPS://GitHub.com/studio/app', 'git@github-work:studio/app.git']


class Remotes(unittest.TestCase):
    def setUp(self):
        self.sb = fresh_sb(mkdtemp())
        self.name = lambda u: self.sb.remote_name(u, ssh_host=lambda h: {'github-work': 'github.com'}.get(h, h))

    def test_every_way_to_write_one_remote(self):
        for u in SAME:
            self.assertEqual(self.name(u), 'github.com/studio/app', u)

    def test_other_repos_stay_apart(self):
        names = [self.name(u) for u in ('git@github.com:studio/app', 'git@github.com:laptop/app', 'git@gitlab.com:studio/app',
                                        'git@github.com:studio/app2', 'http://192.0.2.7:3000/studio/app', 'http://192.0.2.7:4000/studio/app')]
        self.assertEqual(len(set(names)), 6)

    def test_other_servers(self):
        self.assertEqual(self.name('git@git.example.com:Team/App.git'), 'git.example.com/Team/App')  # case may matter there
        self.assertEqual(self.name('ssh://git@git.example.com:2222/Team/App.git'), self.name('https://git.example.com/Team/App'))
        for u in ('git@ssh.dev.azure.com:v3/org/proj/repo', 'https://org' '@dev.azure.com/org/proj/_git/repo', 'https://org.visualstudio.com/proj/_git/repo'):
            self.assertEqual(self.name(u), 'dev.azure.com/org/proj/repo')
        self.assertEqual(self.name('ssh://git@[2001:db8::1]:22/a/b.git'), '[2001:db8::1]/a/b')
        self.assertEqual(self.name('[2001:db8::1]:a/b.git'), '[2001:db8::1]/a/b')

    def test_a_home_folder_on_a_server_is_that_users(self):
        n = [self.name(u) for u in ('alice@box:app.git', 'bob@box:app.git', 'alice@box:/srv/app.git', 'bob@box:/srv/app.git', 'alice@box:~/app', 'ssh://alice@box/~/app')]
        self.assertEqual((n[0] == n[1], n[2] == n[3], n[0] == n[4] == n[5]), (False, True, True), n)
        self.assertEqual(self.sb._remote_id(n[0])[1], 'box/app')
        self.assertEqual(self.name('alice' '@github.com:studio/app'), 'github.com/studio/app')

    def test_a_folder_is_not_a_remote(self):
        for u in ('/srv/git/app.git', '../app', './a:b', '~/app', 'C:\\work\\app', 'C:/work/app', 'D:app', '\\\\nas\\git\\app', 'file:///srv/app', '',
                  None, 'http://localhost:3000/a/b', 'ext::sh -c x', 'https://', 'https://github.com/', '/work/a@b:c/x'):
            self.assertIsNone(self.name(u), u)

    def test_a_password_never_gets_through(self):
        for u in (f'https://u:{SECRET}@git.example.com/a/b', f'https://u:x/{SECRET}@git.example.com/a/b', f'https://u:1/{SECRET}@git.example.com/a/b',
                  f'u:{SECRET}@git.example.com:a/b', f'u:x/{SECRET}@git.example.com:a/b', f'https://u:p@{SECRET}@git.example.com/a/b',
                  f'https://me@mail.example:1234/{SECRET}@git.example.com/a/b', 
                  f'https://me@mail.example:12/{SECRET}?5@git.example.com/a/b', f'https://me@mail.example:12/{SECRET}#5@git.example.com/a/b',
                  f'https://git.example.com/a/b#{SECRET}', f'https://git.example.com/a/b?private_token={SECRET}'):
            n = self.name(u)
            self.assertNotIn(SECRET, n or '', u)
            self.assertIn(n, (None, 'git.example.com/a/b'), u)

    def test_the_label_hides_a_private_servers_path(self):
        self.assertEqual(self.sb._remote_id('git.example.com/team/secret/app')[1], 'git.example.com/app')
        self.assertEqual(self.sb._remote_id('github.com/studio/app')[1], 'github.com/studio/app')

    def test_a_short_name_from_ssh_config(self):
        home = Path(mkdtemp())
        (home / '.ssh').mkdir()
        (home / '.ssh' / 'config').write_text('Host other\n  HostName 192.0.2.9\nHost github-work gw\n  User git\n  HostName github.com\n')
        old = os.environ.get('SB_USER_HOME')
        os.environ['SB_USER_HOME'] = str(home)
        try:
            self.assertEqual(self.sb.remote_name('git@github-work:Studio/App.git'), 'github.com/studio/app')
            self.assertEqual(self.sb.remote_name('git@nas:app.git'), 'nas/app')
        finally:
            os.environ.pop('SB_USER_HOME') if old is None else os.environ.update(SB_USER_HOME=old)


@unittest.skipUnless(shutil.which('git'), 'git is not installed')
class Helper(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(mkdtemp()).resolve()
        self.root = self.tmp / 'home' / 'Claude'
        self.root.mkdir(parents=True)
        self.env = {k: os.environ.get(k) for k in ('SB_USER_HOME', 'SB_ROOT')}
        os.environ.update(SB_USER_HOME=str(self.tmp / 'home'), SB_ROOT=str(self.root))
        self.sb = fresh_sb(self.tmp)

    def tearDown(self):
        for k, v in self.env.items():
            os.environ.pop(k, None) if v is None else os.environ.update({k: v})

    def git(self, d, *a, at=1_700_000_000):
        env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1', GIT_AUTHOR_DATE=f'{at} +0000', GIT_COMMITTER_DATE=f'{at} +0000')
        return subprocess.run(['git', '-c', 'user.name=Test', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', '-C', str(d), *a],
                              check=True, capture_output=True, text=True, env=env).stdout.strip()

    def repo(self, rel, remote=None, text='hello', commit=True):
        d = self.root / rel
        d.mkdir(parents=True)
        self.git(d, 'init')
        if commit:
            (d / 'a.txt').write_text(text)
            self.git(d, 'add', '.')
            self.git(d, 'commit', '-m', text)
        if remote:
            self.git(d, 'remote', 'add', 'origin', remote)
        return d

    def ask(self, *folders):
        r = self.sb.rpc({'verb': 'projects', 'folders': list(folders)}, now=0)
        self.assertTrue(r['ok'], r)
        self.last = r
        return {x['folder']: x for x in r['folders']}

    def test_ssh_and_https_clones_are_one_project_and_nothing_secret_leaves(self):
        self.repo('one', f'https://me:{SECRET}@github.com/studio/app.git')
        self.repo('deep/two', 'git@github.com:studio/app.git', text='other')
        self.repo('fork', 'git@github.com:laptop/app.git')
        got = self.ask()
        self.assertEqual(got['one']['key'], got['deep/two']['key'])
        self.assertNotEqual(got['one']['key'], got['fork']['key'])
        self.assertEqual(got['one']['label'], 'github.com/studio/app')
        self.assertFalse(self.last['partial'])
        self.assertNotIn(SECRET, json.dumps(self.last))
        for p in Path(os.environ['SB_HOME']).rglob('*'):
            if p.is_file():
                self.assertNotIn(SECRET.encode(), p.read_bytes(), p)
                self.assertNotIn(b'studio/app', p.read_bytes(), p)

    def test_the_branch_of_a_copy(self):
        d = self.repo('app')
        self.assertEqual(self.ask()['app'], {'folder': 'app', 'git': True, 'branch': 'main', 'key': None, 'label': None})
        self.git(d, 'checkout', '-b', 'feat/x')
        self.assertEqual(self.ask()['app']['branch'], 'feat/x')
        self.git(d, 'checkout', '--detach')
        self.assertIsNone(self.ask()['app']['branch'])

    def test_when_a_chat_last_worked_there(self):
        d = self.repo('app')
        (self.sb.paths()['state'] / 'index.json').write_text(json.dumps({
            'a': {'cwd': str(d), 'mtime': 5}, 'b': {'cwd': str(d / 'src'), 'mtime': 9}, 'c': {'cwd': str(self.root / 'gone'), 'mtime': 99}, 'd': {'cwd': 'a\0b', 'mtime': 7}}))
        self.assertEqual(self.ask()['app']['chat_at'], 9)

    def test_nothing_is_started_and_only_a_few_files_are_opened(self):
        """A project's own settings can name programs that git runs, and nobody has opened these folders."""
        d = self.repo('app', 'git@github.com:studio/app.git')
        self.git(d, 'worktree', 'add', '-b', 'side', str(self.root / 'side'))
        self.git(d, 'config', 'core.fsmonitor', 'false')
        opened, listed, real, scan = set(), [], os.open, os.scandir

        def note(p, *a, **k):
            if '.git' in Path(str(p)).parts:
                opened.add(Path(str(p)).name)
            return real(p, *a, **k)

        def lists(p='.'):
            listed.append(str(p))
            return scan(p)
        with mock.patch.object(os, 'open', note), mock.patch.object(os, 'scandir', lists), \
                mock.patch.object(self.sb.subprocess, 'Popen', side_effect=AssertionError('started a program')):
            got = self.ask()
        self.assertEqual(got['side']['key'], got['app']['key'])
        self.assertEqual(opened, {'.git', 'HEAD', 'config', 'gitdir', 'commondir'})
        self.assertEqual([p for p in listed if '.git' in Path(p).parts], [])

    def test_one_bad_project_takes_nothing_from_the_others(self):
        from tests.helpers import fixture_symlink
        self.repo('good', 'git@github.com:studio/app.git')
        bad = ['odd']
        for i, (f, make) in enumerate((('config', lambda p: fixture_symlink(p, p)), ('HEAD', lambda p: p.mkdir()), ('config', lambda p: (p.touch(), os.truncate(p, 3 << 30))),
                                       ('HEAD', lambda p: p.write_bytes(b'\xff\xfe')), ('config', lambda p: fixture_symlink('//far-host/s/config', p)))):
            p = self.repo(f'bad{i}') / '.git' / f
            p.unlink()
            with self.subTest(project=i):
                make(p)
                bad.append(f'bad{i}')
            if f'bad{i}' not in bad:
                p.parent.parent.rename(self.tmp / f'unused-{i}')
        self.repo('odd')
        real = self.sb.git_project

        def fails(p, *a):
            if p.name == 'odd':
                raise RuntimeError('something new')
            return real(p, *a)
        with mock.patch.object(self.sb, 'git_project', fails):
            got = self.ask()
        self.assertEqual(got.pop('good')['label'], 'github.com/studio/app')
        self.assertEqual(got, {f: {'folder': f, 'git': False, 'unread': True} for f in bad})

    def test_a_git_config_reads_as_git_reads_it(self):
        text = ('# note\n[core]\n\tbare = false\n\tlong = one \\\n two\n[Remote "Origin"] url = "a b;c" ; note\n\tURL = second # note\n'
                '[remote "or\\"igin"]\nurl=x\\\\y\n[flag]\n\ton\n[old.Name]\nk = "a  "  \n[a "b]c"]\nk = v\nnot a line = [\n')
        f = self.tmp / 'conf'
        f.write_text(text.replace('not a line = [\n', ''))
        said = {}
        for e in self.git(self.tmp, 'config', '--file', str(f), '--list', '-z').split('\0'):
            if e:
                k, _, v = e.partition('\n')
                said.setdefault(k, []).append(v or 'true')
        self.assertEqual(self.sb.git_config(f.read_text()), said)
        self.assertEqual(self.sb.git_config(text.replace('\n', '\r\n').replace('\r\n', '\n')), said)
        for junk in ('', '\x00', '[', '[remote "x', 'url = x', '[a]\n= x', '"' * 1000):
            self.assertEqual(self.sb.git_config(junk), {}, junk)

    def test_a_folder_cannot_say_it_is_another_project(self):
        victim = self.repo('victim', 'git@github.com:studio/app.git')
        self.git(victim, 'worktree', 'add', '-b', 'side', str(self.root / 'side'))
        for i, say in enumerate((victim / '.git', victim / '.git' / 'worktrees' / 'side', '//far-host/s/.git', r'\\far-host\s\.git')):
            d = self.root / f'got{i}'
            d.mkdir()
            (d / '.git').write_text(f'gitdir: {say}\n')
            self.assertEqual(self.ask()[f'got{i}'], {'folder': f'got{i}', 'git': False, 'unread': True}, say)
        lies = self.repo('lies', 'git@github.com:laptop/own.git')
        self.git(lies, 'config', 'core.worktree', str(victim))
        got = self.ask()
        self.assertEqual((got['lies']['label'], got['victim']['label']), ('github.com/laptop/own', 'github.com/studio/app'))

    def test_submodules_and_folders_kept_elsewhere(self):
        a, d = self.repo('lib', 'git@github.com:studio/lib.git'), self.repo('app')
        try:
            self.git(d, '-c', 'protocol.file.allow=always', 'submodule', 'add', str(a), 'lib')
        except subprocess.CalledProcessError as failure:
            from tests.helpers import check_shell_denial
            check_shell_denial(failure, 'the Git shell')
            raise
        self.git(d / 'lib', 'remote', 'set-url', 'origin', 'git@github.com:studio/lib.git')
        try:
            self.git(self.root, 'clone', '--separate-git-dir', str(self.tmp / 'home' / 'kept'), str(a), 'apart')
        except subprocess.CalledProcessError as failure:
            from tests.helpers import check_shell_denial
            check_shell_denial(failure, 'the Git shell')
            raise
        got = self.ask('app/lib')
        self.assertEqual([got[f]['git'] for f in ('app', 'app/lib', 'apart')], [True] * 3)
        self.assertEqual(got['app/lib']['key'], got['lib']['key'])
        self.assertNotIn('worktree_of', got['app/lib'])

    def test_the_persons_short_form_of_a_remote(self):
        self.repo('app', 'gh:studio/app')
        (self.tmp / 'home' / '.gitconfig').write_text('[url "git@github.com:"]\n\tinsteadOf = gh:\n')
        with mock.patch.dict(os.environ, HOME=str(self.tmp / 'home')):
            self.assertEqual(self.ask()['app']['label'], 'github.com/studio/app')

    def test_folders_macos_asks_about_are_left_alone(self):
        from tests.helpers import fixture_symlink
        home, sb = self.tmp / 'home', self.sb
        os.environ['SB_ROOT'] = str(home)
        places = [home / d / 'app' for d in ('Desktop', 'Documents', 'Downloads', 'Library/Mobile Documents/x', 'code')]
        for p in places:
            p.mkdir(parents=True)
            self.git(p, 'init')
        extra, asked = [], []
        with self.subTest(link='folder'):
            fixture_symlink(home / 'Documents' / 'app', home / 'code' / 'link', target_is_directory=True)
            asked.append('code/link')
        kept = home / 'Documents' / 'kept'
        self.git(home, 'init', '--bare', str(kept))
        (home / 'code/leads').mkdir()
        (home / 'code/leads/.git').write_text('gitdir: ../../Documents/kept\n')
        with self.subTest(link='git folder'):
            (home / 'code/linked').mkdir()
            fixture_symlink(kept, home / 'code/linked/.git', target_is_directory=True)
            extra.append('code/linked')
        for f in ('config', 'HEAD'):
            d = home / 'code' / f'its-{f}'
            self.git(home, 'init', str(d))
            (d / '.git' / f).unlink()
            with self.subTest(link=f):
                fixture_symlink(kept / f, d / '.git' / f)
                extra.append('code/' + d.name)
            if 'code/' + d.name not in extra:
                d.rename(self.tmp / d.name)
        (self.sb.paths()['state'] / 'index.json').write_text(json.dumps({str(i): {'cwd': str(p), 'mtime': i} for i, p in enumerate(places)}))
        seen, scan, listdir, opens = [], os.scandir, os.listdir, os.open

        def spy(real):
            def f(p='.', *a, **k):
                seen.append(os.path.realpath(p) if not isinstance(p, int) else '')
                return real(p, *a, **k)
            return f
        with mock.patch.object(sb, 'IS_MAC', True), mock.patch.object(os, 'scandir', spy(scan)), mock.patch.object(os, 'listdir', spy(listdir)), \
                mock.patch.object(os, 'open', spy(opens)):
            got = self.ask('Documents/app', '~/Desktop/app', *asked)
            sb._repos(home)
            self.assertEqual(sorted(got), sorted(['code/app', 'code/leads'] + extra))
            self.assertEqual([f for f, x in got.items() if not x.get('unread')], ['code/app'])
            self.assertEqual([p for p in seen if any(p.startswith(str(home / d)) for d in ('Desktop', 'Documents', 'Downloads', 'Library'))], [])
            os.environ['SB_ROOT'] = str(home / 'Desktop')  # the Claude folder the person picked is open already
            self.assertEqual(sorted(self.ask('~/Documents/app')), ['app', '~/code/app'])

    def test_worktrees_are_copies_of_their_repo(self):
        for name, remote in (('app', 'git@github.com:studio/app.git'), ('own', None)):
            d = self.repo(name, remote)
            self.git(d, 'worktree', 'add', '-b', 'side', str(self.root / f'{name}-side'))
            got = self.ask()
            w = got[f'{name}-side']
            self.assertEqual((w['key'], w['branch'], w['worktree_of']), (got[name]['key'], 'side', name))
            self.assertNotIn('worktree_of', got[name])

    def test_only_origin_says_what_a_copy_is_of(self):
        a = self.repo('a')
        shutil.copytree(a, self.root / 'b')
        self.git(self.root / 'b', 'remote', 'add', 'origin', str(a))  # a folder is no origin
        self.git(a, 'remote', 'add', 'upstream', 'git@github.com:studio/app.git')
        got = self.ask()
        self.assertEqual((got['a']['key'], got['b']['key']), (None, None))

    def test_plain_folders_and_subfolders(self):
        d = self.repo('app')
        (d / 'src').mkdir()
        (self.root / 'notes').mkdir()
        got = self.ask('notes', 'app/src', 'gone', '../x')
        self.assertEqual(got['notes'], {'folder': 'notes', 'git': False})
        self.assertEqual(sorted(got), ['app', 'notes'])

    def test_a_home_folder_in_git_is_not_every_folders_project(self):
        self.git(self.tmp / 'home', 'init')
        (self.root / 'notes').mkdir()
        self.assertEqual(self.ask('notes')['notes']['git'], False)

    def test_an_empty_repo(self):
        self.repo('app', commit=False)
        a = self.ask()['app']
        self.assertEqual((a['key'], a['branch'], a['git']), (None, 'main', True))

    def test_a_list_that_was_cut_says_so(self):
        for n in range(4):
            self.repo(f'more{n}', commit=False)
        self.assertFalse(self.sb.rpc({'verb': 'projects'}, now=0)['cut'])
        self.sb.PROJECT_FOLDERS = 3
        r = self.sb.rpc({'verb': 'projects'}, now=0)
        self.assertEqual((len(r['folders']), r['cut'], r['partial']), (3, True, False))

    def test_bad_requests(self):
        self.assertFalse(self.sb.rpc({'verb': 'projects', 'folders': 'x'}, now=0)['ok'])


def row(folder, key=None, label=None, git=True, **kw):
    return dict({'folder': folder, 'key': key, 'label': label, 'git': git, 'branch': 'main', 'chat_at': 100}, **kw)


APP, FORK = dict(key='r:app', label='github.com/studio/app'), dict(key='r:fork', label='github.com/laptop/app')


class Server(unittest.TestCase):
    def setUp(self):
        self.rows = {'desk': [row('Code/app', **APP)], 'tower': [row('work/App', **APP, chat_at=200)]}
        self.chats, self.partial, self.asked, self.now, self.down = {'desk': [], 'tower': []}, False, [], 1000.0, set()
        self.cut = False

        def call(target, req, timeout):
            n = 'desk' if target == 'me@x' else 'tower'
            if n in self.down:
                raise OSError('no route')
            if req['verb'] == 'list':
                return {'ok': True, 'sessions': self.chats[n], 'limits': None, 'features': ['projects'], 'os': 'mac' if n == 'desk' else 'windows'}
            if req['verb'] == 'projects':
                self.asked.append((n, req['folders']))
                return {'ok': True, 'folders': self.rows[n], 'partial': self.partial, 'cut': self.cut}
            return {'ok': True}
        self.state, self.cfg = Path(mkdtemp()), Path(mkdtemp())
        self.app = server.App(fleet.Fleet(MACH, call), state_dir=self.state, web_dir=self.state, sleep=lambda s: None, poll_every=0,
                              retry_waits=(0, 0), cfg_dir=self.cfg, pusher=lambda *a: None)
        self.app.clock = lambda: self.now
        self.p = self.app.feat.projects
        self.look()

    def look(self, force=True):
        self.app.fleet.poll()
        self.p.refresh(self.app.fleet.snapshot()['machines'], force=force, wait=5)

    def start(self, desk, tower):
        """Other folders, and nothing the user changed."""
        self.rows = {'desk': desk, 'tower': tower}
        self.look()
        if self.p.cfg_file.exists():
            self.p.cfg_file.unlink()
        self.p._map = None

    def view(self):
        return self.app.get('/api/projects')['projects']

    def post(self, **b):
        return self.app.post('/api/projects', b)

    def test_poll_inventory_shares_raw_folders_without_deriving_chat_state(self):
        self.chats['desk'] = [dict(sid='abc', folder='work', title='Test')]
        self.app.fleet.poll()
        with mock.patch.object(self.app.fleet, '_live', side_effect=AssertionError('derived a chat')), \
                mock.patch.object(self.app.feat.auto, 'refresh', side_effect=OSError()) as caps, \
                mock.patch.object(self.p, 'refresh') as projects_refresh:
            self.app.feat._refresh_inventory()
        machines, = caps.call_args.args
        self.assertIs(projects_refresh.call_args.args[0], machines)
        self.assertEqual(projects._chat_folders(next(m for m in machines if m['name'] == 'desk')), {'work'})

    def test_poll_skips_recent_and_already_tried_folders(self):
        machines = [dict(name='desk', sessions=[dict(folder='new')])]
        self.asked.clear()
        with mock.patch.object(projects, '_chat_folders', side_effect=AssertionError('too soon')):
            self.p.refresh(machines)
        self.now += projects.SOON
        self.p.refresh(machines, wait=5)
        self.assertEqual(len(self.asked), 1)
        self.now += projects.SOON
        with mock.patch.object(self.p, 'project_of', side_effect=AssertionError('already tried')):
            self.p.refresh(machines, wait=5)
        self.assertEqual(len(self.asked), 1)
        self.now += projects.EVERY
        self.p.refresh(machines, wait=5)
        self.assertEqual(len(self.asked), 2)

    def test_two_copies_on_two_computers_are_one_project(self):
        q, = self.view()
        self.assertEqual((q['name'], q['where'], q['maybe_same']), ('app', 'github.com/studio/app', []))
        self.assertEqual([(c['machine'], c['folder']) for c in q['copies']], [('tower', 'work/App'), ('desk', 'Code/app')])
        for c in q['copies']:  # nobody looked, so nothing here may read as saved or the same
            self.assertEqual(set(c), {'folder', 'git', 'branch', 'chat_at', 'worktree_of', 'unread', 'machine', 'label', 'seen', 'online'})
        self.assertEqual(self.p.project_of('tower', 'Work\\app\\src'), q['id'])
        self.assertIsNone(self.p.project_of('tower', 'work'))

    def test_chats_say_their_project(self):
        self.chats['tower'] = [{'sid': 'x', 'folder': 'work/App/src', 'status': 'idle'}]
        self.look()
        snap = self.app.fleet.snapshot()
        self.p.decorate(snap)
        s = [s for m in snap['machines'] for s in m['sessions']]
        self.assertEqual([x['project'] for x in s], [self.view()[0]['id']])

    def test_a_fork_is_apart_and_a_folder_with_the_name_is_suggested(self):
        self.rows['tower'] = [row('x/app', **FORK), row('app')]
        self.look()
        by = {q['where']: q for q in self.view()}
        self.assertEqual(len(by), 3)
        a, f, n = by['github.com/studio/app'], by['github.com/laptop/app'], by['app on Tower']
        self.assertEqual((a['maybe_same'], f['maybe_same'], n['maybe_same']), ([n['id']], [], [a['id']]))
        self.post(op='apart', projects=[a['id'], n['id']])
        self.assertFalse(any(q['maybe_same'] for q in self.view()))

    def test_a_join_can_be_undone(self):
        self.rows['desk'].append(row('notes'))
        self.rows['tower'] = [row('app', **FORK), row('notes')]
        self.look()
        ids = lambda: {q['where']: q['id'] for q in self.view()}
        was, by = self.p.cfg(), ids()
        a, f, n, m = (by[w] for w in ('github.com/studio/app', 'github.com/laptop/app', 'notes on Desk', 'notes on Tower'))
        self.assertFalse(any(q['can_undo'] for q in self.view()))
        self.post(op='join', projects=[n, m])
        self.post(op='join', projects=[a, f, n])
        self.assertEqual([(q['id'], q['can_undo']) for q in self.view()], [(a, True)])
        self.look()
        self.assertEqual(self.post(op='undo', project=a)['project'], a)
        self.assertEqual(set(ids().values()), {a, f, n})  # the join before it still stands
        self.post(op='undo', project=n)
        self.assertEqual((ids(), dict(self.p.cfg(), apart=[])), (by, was))
        self.assertFalse(any(q['maybe_same'] for q in self.view()))  # an undo says they are not the same
        with self.assertRaises(server.HttpError):
            self.post(op='undo', project=a)

    def test_undoing_a_join_leaves_later_changes_and_takes_a_new_origin_along(self):
        self.rows = {'desk': [row('Code/app'), row('one'), row('two')], 'tower': []}
        self.look()
        by = {q['where']: q['id'] for q in self.view()}
        a, one, two = by['Code/app on Desk'], by['one on Desk'], by['two on Desk']
        self.post(op='join', projects=[a, one, two])
        new = self.post(op='split', project=a, copies=[{'machine': 'desk', 'folder': 'two'}])['project']
        self.rows['desk'][1] = row('one', key='r:one', label='github.com/studio/one')
        self.look()
        self.assertEqual(len(self.view()), 2)
        self.post(op='undo', project=a)
        self.assertEqual({q['id'] for q in self.view()}, {a, one, new})

    def test_a_chat_that_moves_joins_two_folders_nothing_else_could(self):
        self.rows = {'desk': [row('Code/app', **APP), row('Notes'), row('misc')], 'tower': [row('x/app', **FORK)]}
        self.look()
        n = len(self.view())
        self.rows['tower'] += [row('stuff/notes'), row('app'), row('other')]  # made for the chat: not seen yet
        for a, b in (('Code/app', 'x/app'), ('misc', 'other'), (None, 'app'), ('', '')):  # two origins, another name, nowhere
            self.p.moved('desk', a, 'tower', b)
        self.look()
        self.assertEqual(len(self.view()), n + 3)
        self.p.moved('desk', 'Notes', 'tower', 'stuff/notes')
        self.p.moved('tower', 'app', 'desk', 'Code/app')
        self.assertEqual(len(self.view()), n + 1)
        self.assertEqual(self.p.project_of('tower', 'app'), projects.natural('r:app'))
        both = self.p.project_of('desk', 'Notes')
        self.post(op='undo', project=both)
        self.assertEqual(len(self.view()), n + 2)
        self.p.moved('desk', 'Notes', 'tower', 'stuff/notes')
        self.p.moved('tower', 'stuff/notes', 'desk', 'Notes')
        self.assertEqual(len(self.view()), n + 2)

    def test_a_move_joins_the_same_two_folders_once(self):
        """However they were taken apart, and whatever project one of them is in by now."""
        for apart in ('undo', 'split'):
            self.rows = {'desk': [row('Notes')], 'tower': [row('notes'), row('else/notes', key='r:notes', label='github.com/studio/notes')]}
            self.look()
            self.p.moved('desk', 'Notes', 'tower', 'notes')
            both = self.p.project_of('desk', 'Notes')
            self.assertEqual(self.p.project_of('tower', 'notes'), both)
            self.post(op=apart, project=both, copies=[{'machine': 'tower', 'folder': 'notes'}])
            self.rows['tower'][0] = row('notes', key='r:notes', label='github.com/studio/notes')
            self.look()
            self.p.moved('tower', 'notes', 'desk', 'Notes')
            self.assertNotEqual(self.p.project_of('tower', 'notes'), self.p.project_of('desk', 'Notes'), apart)
            self.p.cfg_file.unlink()
            self.p._map = None

    def test_a_move_never_joins_two_projects_with_an_origin(self):
        self.rows = {'desk': [row('Code/app', **APP), row('old/app')], 'tower': [row('x/app', **FORK), row('y/app', git=False, unread=True)]}
        self.look()
        ids = lambda: {self.p.project_of(m, f) for m, f in (('desk', 'old/app'), ('tower', 'x/app'))}
        self.post(op='join', projects=[self.p.project_of('desk', f) for f in ('Code/app', 'old/app')])
        for a, b in ((('desk', 'old/app'), ('tower', 'x/app')), (('tower', 'x/app'), ('desk', 'old/app'))):
            self.p.moved(*a, *b)
            self.assertEqual(len(ids()), 2)
        self.p.moved('desk', 'old/app', 'tower', 'y/app')  # nobody could read what that one is
        self.assertNotEqual(self.p.project_of('tower', 'y/app'), self.p.project_of('desk', 'old/app'))
        self.rows['desk'] = [row('old/app')]  # the copy that had the origin is gone, the project is still that one
        self.look()
        self.p.moved('desk', 'old/app', 'tower', 'x/app')
        self.assertEqual(len(ids()), 2)

    def test_a_first_origin_never_goes_into_a_project_that_has_one(self):
        for gone in (False, True):
            self.rows = {'desk': [row('Code/app', **APP)], 'tower': [row('app')]}
            self.look()
            a = self.p.project_of('desk', 'Code/app')
            self.post(op='join', projects=[a, self.p.project_of('tower', 'app')])
            if gone:
                self.rows['desk'] = []
                self.look()
            self.rows['tower'] = [row('app', **FORK), row('clone', **FORK)]
            self.look()
            self.assertEqual({self.p.project_of('tower', f) for f in ('app', 'clone')}, {projects.natural('r:fork')}, gone)
            self.assertNotIn('r:fork', self.p.cfg()['alias'])
            self.p.cfg_file.unlink()
            self.p._map = None

    def test_what_was_taken_apart_stays_apart_when_the_folder_gets_the_same_origin(self):
        for how in ('undo a move', 'undo', 'split', 'unread', 'only told apart'):
            self.start([row('Code/app', **APP)], [])
            self.start([row('Code/app', **APP)], [row('app', unread=how == 'unread')])
            a, b = self.p.project_of('desk', 'Code/app'), self.p.project_of('tower', 'app')
            if how == 'undo a move':
                self.p.moved('desk', 'Code/app', 'tower', 'app')
            elif how != 'only told apart':
                self.post(op='join', projects=[a, b])
            if how == 'split':
                b = self.post(op='split', project=a, copies=[{'machine': 'tower', 'folder': 'app'}])['project']
            else:
                self.post(op='apart', projects=[a, b]) if how == 'only told apart' else self.post(op='undo', project=a)
            for rows in ([row('app', **APP), row('app/w', **APP, worktree_of='app')], [row('app')], [row('app', **APP)]):  # also when it's taken off and put back
                self.rows['tower'] = rows
                self.look()
                self.assertEqual((self.p.project_of('desk', 'Code/app'), self.p.project_of('tower', 'app')), (a, b), how)
            self.assertFalse(any(q['maybe_same'] or q['left'] for q in self.view()), how)
            self.post(op='join', projects=[a, b])  # only the user does
            self.look()
            self.assertEqual(self.p.project_of('tower', 'app'), a, how)

    def test_missing_folder_and_lost_seen_stay_apart_and_gone_rows_are_bounded(self):
        # 1. Missing for multiple looks, then comes back with another project's origin: stays apart (#517)
        self.start([row('Code/app', **APP)], [row('notes')])
        a, b = self.p.project_of('desk', 'Code/app'), self.p.project_of('tower', 'notes')
        self.post(op='apart', projects=[a, b])
        self.rows['tower'] = []
        self.look()
        self.look()
        self.assertIsNone(self.p.project_of('tower', 'notes'))
        self.rows['tower'] = [row('notes', **APP)]
        self.look()
        self.assertEqual((self.p.project_of('desk', 'Code/app'), self.p.project_of('tower', 'notes')), (a, b))

        # 2. projects_seen.json is lost completely (even if tower fetches before desk): stays apart (#517)
        self.p.cfg_file.unlink()
        self.start([row('Code/app', **APP)], [row('notes')])
        a2, b2 = self.p.project_of('desk', 'Code/app'), self.p.project_of('tower', 'notes')
        self.post(op='apart', projects=[a2, b2])
        self.p.file.unlink(missing_ok=True)
        self.p.seen = {}
        self.p._map = None
        self.rows['tower'] = [row('notes', **APP)]
        self.p.fetch('tower')
        self.p.fetch('desk')
        self.assertEqual((self.p.project_of('desk', 'Code/app'), self.p.project_of('tower', 'notes')), (a2, b2))

        # 3. Rows kept for missing folders don't pile up forever (capped by GONE_MAX and expired by GONE_DAYS)
        self.rows['tower'] = [row(f'tmp-{i}') for i in range(projects.GONE_MAX + 30)]
        self.p.fetch('tower')
        self.rows['tower'] = []
        self.p.fetch('tower')
        self.assertLessEqual(len(self.p.seen['tower'].get('gone') or []), projects.GONE_MAX)
        self.now += projects.GONE_DAYS + 10
        self.p.fetch('tower')
        self.assertEqual(self.p.seen['tower'].get('gone') or [], [])

    def test_a_folder_that_changes_to_an_origin_it_was_taken_apart_from_is_on_its_own(self):
        self.rows = {'desk': [row('Code/app', **APP), row('other/app', **APP)], 'tower': [row('x/app', **FORK)]}
        self.look()
        a, f = self.p.project_of('desk', 'Code/app'), self.p.project_of('tower', 'x/app')
        self.post(op='join', projects=[a, f])
        self.post(op='undo', project=a)
        self.rows['desk'][1] = row('other/app', **FORK)
        for _ in range(2):
            self.look()
            self.assertEqual(len({self.p.project_of(m, d) for m, d in (('desk', 'Code/app'), ('desk', 'other/app'), ('tower', 'x/app'))}), 3)

    def test_a_split_off_copy_leaves_when_its_origin_changes(self):
        for gap in (False, True):  # changed at once, or taken off first
            self.start([row('one', **APP), row('two', **APP)], [row('three', **APP), row('four', **APP)])
            a = self.p.project_of('desk', 'one')
            new = self.post(op='split', project=a, copies=[{'machine': 'tower', 'folder': f} for f in ('three', 'four')])['project']
            if gap:
                self.rows['tower'][1] = row('four')
                self.look()
                self.assertEqual(self.p.project_of('tower', 'four'), new)
            self.rows['tower'][1] = row('four', **FORK)
            self.look()
            self.assertEqual([self.p.project_of(m, f) for m, f in (('desk', 'one'), ('desk', 'two'), ('tower', 'three'), ('tower', 'four'))],
                             [a, a, new, projects.natural('r:fork')], gap)

    def test_a_project_says_which_folder_left_and_why(self):
        self.rows = {'desk': [row('Code/app', **APP)], 'tower': [row('app')]}
        self.look()
        a = self.p.project_of('desk', 'Code/app')
        left = lambda: {q['id']: (q['left'], q['can_undo']) for q in self.view()}
        self.post(op='join', projects=[a, self.p.project_of('tower', 'app')])
        self.assertEqual(left(), {a: ([], True)})
        self.rows['tower'], self.now = [row('app', **FORK)], 2000.0
        self.look()
        f = projects.natural('r:fork')
        gone = {'machine': 'tower', 'label': 'Tower', 'folder': 'app', 'origin': 'github.com/laptop/app', 'at': 2000.0, 'project': f}
        self.assertEqual(left(), {a: ([gone], False), f: ([], False)})
        with self.assertRaises(server.HttpError):  # it would change nothing
            self.post(op='undo', project=a)
        self.now = 3000.0
        self.look()
        self.assertEqual(left()[a][0], [gone])  # and it stays until somebody does something about it
        self.post(op='join', projects=[a, f])
        self.assertEqual(left(), {a: ([], True)})
        self.post(op='undo', project=a)
        self.assertEqual(left(), {a: ([], False), f: ([], False)})
        # Left again, and this time the user says that's right.
        self.post(op='join', projects=[a, f])
        self.rows['tower'] = [row('app', key='r:third', label='github.com/tower/app')]
        self.look()
        g = projects.natural('r:third')
        self.assertEqual([(x['origin'], x['project']) for x in left()[a][0]], [('github.com/tower/app', g)])
        self.post(op='apart', projects=[a, g])
        self.assertEqual(left(), {a: ([], False), g: ([], False)})

    def test_a_folder_that_came_back_is_not_said_to_have_left(self):
        self.rows['desk'].append(row('old/app', **APP))
        self.look()
        a = self.view()[0]['id']
        for r, n, origin in ((row('old/app', **FORK), 1, FORK['label']), (row('old/app'), 1, None), (row('old/app', **APP), 0, None)):
            self.rows['desk'][1] = r
            self.look()
            q = next(q for q in self.view() if q['id'] == a)
            self.assertEqual([x['origin'] for x in q['left']], [origin] * n)
        self.post(op='split', project=a, copies=[{'machine': 'desk', 'folder': 'old/app'}])
        self.assertEqual([q['left'] for q in self.view()], [[], []])

    def test_an_undo_that_changes_something_is_offered_past_one_that_does_not(self):
        self.rows = {'desk': [row('Code/app', **APP), row('notes')], 'tower': [row('app')]}
        self.look()
        a, n, t = (self.p.project_of(*x) for x in (('desk', 'Code/app'), ('desk', 'notes'), ('tower', 'app')))
        self.post(op='join', projects=[a, n])
        self.post(op='join', projects=[a, t])
        self.rows['tower'] = [row('app', **FORK)]
        self.look()
        self.assertTrue(next(q for q in self.view() if q['id'] == a)['can_undo'])
        self.post(op='undo', project=a)
        self.assertEqual(self.p.project_of('desk', 'notes'), n)
        self.assertFalse(any(q['can_undo'] for q in self.view()))

    def test_a_folder_that_keeps_changing_its_origin_leaves_nothing_behind(self):
        self.rows = {'desk': [row('Code/app', **APP), row('other/app', **APP)], 'tower': [row('x/app', **FORK)]}
        self.look()
        a, f = self.p.project_of('desk', 'Code/app'), self.p.project_of('tower', 'x/app')
        self.post(op='apart', projects=[a, f])
        sizes = []
        for n in range(20):
            self.rows['desk'][1] = row('other/app', **(APP if n % 2 else FORK))
            self.look()
            sizes.append(self.p.cfg_file.stat().st_size)
        self.assertEqual(len(set(sizes[2::2])), 1, sizes)
        self.assertLessEqual(len(self.p.cfg()['apart']), 3)

    def test_a_copy_that_is_split_off_or_undone_keeps_what_its_project_was_taken_apart_from(self):
        for how in ('split', 'undo'):
            self.start([row('Code/app', **APP)], [row('x/app', **FORK), row('notes')])
            a, f, n = (self.p.project_of(*x) for x in (('desk', 'Code/app'), ('tower', 'x/app'), ('tower', 'notes')))
            self.post(op='join', projects=[f, n])
            self.post(op='apart', projects=[f, a])
            self.post(**{'op': how, 'project': f}, **({'copies': [{'machine': 'tower', 'folder': 'notes'}]} if how == 'split' else {}))
            n = self.p.project_of('tower', 'notes')
            self.rows['tower'][1] = row('notes', **APP)
            self.look()
            self.assertEqual([self.p.project_of('tower', 'notes'), self.p.project_of('desk', 'Code/app')], [n, a], how)

    def test_undoing_a_join_of_three_takes_every_two_of_them_apart(self):
        self.rows = {'desk': [row('Code/app', **APP), row('one')], 'tower': [row('two')]}
        self.look()
        a, one, two = (self.p.project_of(*x) for x in (('desk', 'Code/app'), ('desk', 'one'), ('tower', 'two')))
        self.post(op='join', projects=[a, one, two])
        self.post(op='undo', project=a)
        self.rows = {'desk': [row('Code/app', **APP), row('one', **FORK)], 'tower': [row('two', **FORK)]}
        self.look()
        self.assertEqual(len({a, self.p.project_of('desk', 'one'), self.p.project_of('tower', 'two')}), 3)

    def test_a_look_never_joins_what_was_apart_or_two_origins(self):
        """Whatever the user did before, and whatever origins come and go."""
        rnd, keys = random.Random(220), [None, 'r:a', 'r:b', 'r:c']
        where = [(m, f'{d}/app') for m in ('desk', 'tower') for d in ('one', 'two', 'three')]
        for run in range(40):
            now = {k: rnd.choice(keys) for k in where}

            show = lambda: [[row(f, key=k, label=k) for (x, f), k in now.items() if x == m] for m in ('desk', 'tower')]
            self.start(*show())
            for step in range(12):
                self.nothing_dead()
                at = {k: self.p.project_of(*k) for k in where}
                was, c = dict(now), self.p.cfg()
                apart, known = {frozenset(x) for x in c['apart']}, lambda k: c['alias'].get(k) or projects.natural(k)
                do, ids = rnd.choice(('look', 'look', 'move', 'join', 'undo', 'split', 'apart')), sorted(set(at.values()))
                if do in ('look', 'move'):
                    for k in rnd.sample(where, rnd.choice((1, 1, 2))):
                        now[k] = rnd.choice(keys)
                    self.rows['desk'], self.rows['tower'] = show()
                    self.look()
                    if do == 'move':
                        x, y = rnd.sample(where, 2)
                        self.p.moved(*x, *y)
                    to = {k: self.p.project_of(*k) for k in where}
                    for x, y in itertools.combinations(where, 2):
                        if to[x] == to[y]:
                            self.assertNotIn(frozenset((at[x], at[y])), apart, (run, step, x, y, was, now))
                            if now[x] and now[y] and now[x] != now[y] and known(now[x]) != known(now[y]):  # the user didn't join these
                                here = [k for k in (x, y) if (at[k], was[k]) == (to[k], now[k])]  # one that was there, in the other's own project
                                self.assertTrue(len(here) == 2 or here and to[x] in (known(now[x]), known(now[y])), (run, step, x, y, was, now))
                    continue
                q = rnd.choice(ids)
                mine = [k for k in where if at[k] == q]
                try:
                    if do in ('join', 'apart') and len(ids) > 1:
                        self.post(op=do, projects=rnd.sample(ids, min(len(ids), rnd.choice((2, 2, 3)))))
                    elif do == 'undo':
                        self.post(op='undo', project=q)
                    elif do == 'split' and len(mine) > 1:
                        self.post(op='split', project=q, copies=[{'machine': m, 'folder': f} for m, f in rnd.sample(mine, 1)])
                except server.HttpError as e:
                    self.assertEqual((do, e.code), ('undo', 404))
                if do in ('undo', 'split'):  # what comes out is apart from all its old project was
                    told = {frozenset(x) for x in self.p.cfg()['apart']}
                    out = {self.p.project_of(*k) for k in mine}
                    self.assertEqual([x for x in itertools.combinations(out, 2) if frozenset(x) not in told], [], (run, step, do))
                    for new in out - {q}:
                        for z in {z for x in apart if q in x for z in x} - {q, new}:
                            self.assertTrue(frozenset((new, z)) in told or z not in self.ids(), (run, step, do, new, z))
            self.nothing_dead()

    def ids(self):
        """The projects something still points to, or that any folder with an origin or without one could be in again."""
        c = self.p.cfg()
        used = {*c['alias'].values(), *(x[2] for x in c['pins'])}
        for j in c['joins']:
            used |= {j['to'], *j['of'], *j['alias'].values(), *(x[2] for x in j['pins'])}
        keys = {'r:a', 'r:b', 'r:c', *(f'f:{m}:{d}/app' for m in ('desk', 'tower') for d in ('one', 'two', 'three'))}
        return used | {projects.natural(k) for k in keys}

    def nothing_dead(self):
        """projects.json doesn't grow with projects nobody can be in anymore, or the same thing said twice."""
        c, ids = self.p.cfg(), self.ids()
        self.assertEqual([x for x in [*c['apart'], *(y for j in c['joins'] for y in j['apart'])] if set(x) - ids], [])
        self.assertEqual(len({frozenset(x) for x in c['apart']}), len(c['apart']))

    def test_nothing_is_written_over_changes_that_could_not_be_read(self):
        self.rows = {'desk': [row('Notes'), row('a')], 'tower': [row('notes'), row('b')]}
        self.look()
        f, two = self.p.cfg_file, [self.p.project_of('desk', 'a'), self.p.project_of('tower', 'b')]
        f.write_text('{"alias": {"r:mine": ')  # damaged, with no good copy
        self.p._map = None
        self.p.moved('desk', 'Notes', 'tower', 'notes')
        self.assertFalse(f.exists())
        self.assertEqual([x.read_text() for x in f.parent.glob('projects.json.bad-*')], ['{"alias": {"r:mine": '])
        self.post(op='join', projects=two)  # the user's own change starts a new file, beside the one put aside
        self.assertEqual(len(self.view()), 3)
        f.write_text('{"alias": {}, "pins": {"not": "a list"}}')
        self.assertEqual((self.p.cfg()['pins'], f.exists()), ([], False))  # not what it holds: put aside too

    def test_a_file_that_will_not_open_is_left_as_it_is(self):
        self.rows = {'desk': [row('Notes'), row('a')], 'tower': [row('notes'), row('b')]}
        self.look()
        f, two = self.p.cfg_file, [self.p.project_of('desk', 'a'), self.p.project_of('tower', 'b')]
        for copy in (False, True):
            text = json.dumps({'alias': {'r:mine': 'p-1'}})
            f.write_text(text)
            if copy:
                f.with_name(f.name + '.bak').write_text('{}')
            with mock.patch.object(projects.durable, '_read', lambda path, waits, real=projects.durable._read: False if path == f else real(path, waits)):
                self.p._map = None
                self.p.moved('desk', 'Notes', 'tower', 'notes')
                for b in ({'op': 'join', 'projects': two}, {'op': 'apart', 'projects': two}, {'op': 'add', 'machine': 'desk', 'folder': 'a'}):
                    with self.assertRaises(server.HttpError) as e:
                        self.app.post('/api/projects', b)
                    self.assertEqual(e.exception.code, 503)
            self.assertEqual(f.read_text(), text, copy)
            self.p._map = None
            self.assertEqual(self.p.cfg()['alias'], {'r:mine': 'p-1'})  # and it is used again when it opens

    def test_join_then_split_and_both_last(self):
        self.rows['tower'] = [row('app', **FORK)]
        self.look()
        a, f = [next(q['id'] for q in self.view() if q['where'].endswith(w)) for w in ('studio/app', 'laptop/app')]
        self.assertEqual(self.post(op='join', projects=[a, f])['project'], a)
        self.assertEqual([(q['id'], len(q['copies'])) for q in self.view()], [(a, 2)])
        self.rows['desk'].append(row('again', **FORK))  # a copy made later is in it too
        self.look()
        self.assertEqual(len(self.view()[0]['copies']), 3)
        new = self.post(op='split', project=a, copies=[{'machine': 'tower', 'folder': 'APP'}, {'machine': 'desk', 'folder': 'again'}])['project']
        self.assertEqual({q['id']: len(q['copies']) for q in self.view()}, {a: 1, new: 2})
        fresh = projects.Projects(self.app, self.cfg, server.HttpError)
        self.assertEqual({q['id']: len(q['copies']) for q in fresh.view()['projects']}, {a: 1, new: 2})
        self.post(op='join', projects=[a, new])
        self.assertEqual(len(self.view()), 1)

    def test_split_one_of_two_copies_of_the_same_remote(self):
        self.rows['tower'].append(row('work/App/.claude/worktrees/w', **APP, worktree_of='work/App'))
        self.look()
        a = self.view()[0]['id']
        new = self.post(op='split', project=a, copies=[{'machine': 'tower', 'folder': 'work/App'}])['project']
        self.assertEqual({q['id']: len(q['copies']) for q in self.view()}, {a: 1, new: 2})  # its worktree went along
        self.assertEqual(self.p.project_of('tower', 'work/app/.claude/worktrees/w/src'), new)
        self.look()
        self.assertEqual(len(self.view()), 2)
        self.post(op='join', projects=[new, a])
        self.assertEqual([(q['id'], len(q['copies'])) for q in self.view()], [(new, 3)])

    def test_bad_changes_say_why(self):
        a = self.view()[0]['id']
        for b in ({'op': 'x'}, {'op': 'join', 'projects': [a]}, {'op': 'join', 'projects': [a, 'p-gone']}, {'op': 'join', 'projects': [a, a]},
                  {'op': 'split', 'project': a, 'copies': []}, {'op': 'split', 'project': a, 'copies': [{'machine': 'desk', 'folder': 'nope'}]},
                  {'op': 'split', 'project': a, 'copies': [{'machine': 'desk', 'folder': 'Code/app'}, {'machine': 'tower', 'folder': 'work/App'}]},
                  {'op': 'add', 'machine': 'desk', 'folder': 'C:\\x'}, {'op': 'add', 'machine': 'desk', 'folder': '../x'},
                  {'op': 'add', 'machine': 'nope', 'folder': 'x'}, {'op': 'add', 'machine': 'desk', 'folder': 'not/there'}):
            with self.assertRaises(server.HttpError, msg=b):
                self.app.post('/api/projects', b)
        self.assertEqual(len(self.view()), 1)

    def test_a_plain_folder_is_a_project_and_can_be_joined(self):
        self.rows['desk'].append(row('notes', git=False))
        self.rows['desk'].append(row('notes/july', git=False))
        self.rows['tower'].append(row('stuff/Notes', git=False))
        self.post(op='add', machine='desk', folder='notes')
        self.assertIn('notes', self.asked[-1][1])
        self.look()
        by = {q['where']: q for q in self.view()}
        self.assertEqual(sorted(by), ['github.com/studio/app', 'notes on Desk', 'stuff/Notes on Tower'])
        a, b = by['notes on Desk'], by['stuff/Notes on Tower']
        self.assertEqual((a['git'], a['maybe_same']), (False, [b['id']]))
        self.assertEqual(self.p.project_of('desk', 'notes/july'), a['id'])
        self.post(op='join', projects=[a['id'], b['id']])
        self.assertEqual(len(self.view()), 2)
        self.post(op='remove', machine='desk', folder='notes')
        self.assertEqual(self.p.cfg()['added'], [])
        # Even with an open chat in notes, polling does not rediscover the removed plain folder
        self.chats['desk'] = [{'sid': '11111111-1111-1111-1111-111111111111', 'folder': 'notes', 'status': 'idle'}]
        self.look()
        self.assertIsNone(self.p.project_of('desk', 'notes'))
        self.assertNotIn('notes', self.asked[-1][1])
        # Explicitly adding it back restores it
        self.post(op='add', machine='desk', folder='notes')
        self.assertIsNotNone(self.p.project_of('desk', 'notes'))

    def test_a_project_keeps_its_id_when_it_gets_git_then_an_origin(self):
        self.rows = {'desk': [row('new', git=False)], 'tower': []}
        self.look()
        was = self.view()[0]['id']
        for r in (row('new'), row('new', key='r:new', label='github.com/studio/new')):
            self.rows['desk'] = [r]
            self.look()
            self.assertEqual([q['id'] for q in self.view()], [was])
        self.rows['tower'] = [row('elsewhere', key='r:new', label='github.com/studio/new')]
        self.look()
        self.assertEqual([(q['id'], len(q['copies'])) for q in self.view()], [(was, 2)])
        self.rows['desk'] = [row('new', **FORK)]  # another remote now: that may be a fork
        self.look()
        self.assertEqual(len(self.view()), 2)

    def test_a_split_off_folder_with_a_worktree_keeps_its_id_too(self):
        two = [row('new'), row('new-wt', worktree_of='new')]
        self.rows = {'desk': two, 'tower': []}
        self.look()
        c = self.p.cfg()
        self.p._save(self.p.cfg_file, dict(c, pins=[['desk', 'new', 'p-mine']]))
        self.rows['desk'] = [dict(r, key='r:new', label='github.com/studio/new') for r in two]
        self.look()
        self.rows['tower'] = [row('new', key='r:new', label='github.com/studio/new')]
        self.look()
        self.assertEqual([(q['id'], len(q['copies'])) for q in self.view()], [('p-mine', 3)])

    def test_a_first_origin_that_is_known_joins_that_project(self):
        known = self.view()[0]['id']
        self.rows['desk'] = [row('Code/app')]
        self.look()
        self.rows['desk'] = [row('Code/app', **APP)]
        self.look()
        self.assertEqual([q['id'] for q in self.view()], [known])

    def test_no_answer_and_half_an_answer_keep_what_was_known(self):
        self.down = {'tower'}
        self.look()
        q, = self.view()
        self.assertEqual([(c['machine'], c['online']) for c in q['copies']], [('tower', False), ('desk', True)])
        self.down, self.partial, self.rows['tower'] = set(), True, []
        self.look()
        self.assertEqual(len(self.view()[0]['copies']), 2)
        self.partial, self.rows['tower'] = False, [{'folder': 'work/App', 'git': False, 'unread': True}]
        self.look()
        self.assertEqual(len(self.view()[0]['copies']), 2)
        self.assertTrue(next(c for c in self.view()[0]['copies'] if c['machine'] == 'tower')['unread'])
        self.rows['tower'] = [row('work/App', **APP, chat_at=200)]
        self.look()
        self.assertFalse(next(c for c in self.view()[0]['copies'] if c['machine'] == 'tower')['unread'])
        self.rows['tower'] = []
        self.look()
        self.assertEqual(len(self.view()[0]['copies']), 1)

    def test_incomplete_project_lists_keep_copies(self):
        for self.cut, self.rows['tower'] in ((True, []), (False, None), (False, [None])):
            self.look()
            self.assertEqual(len(self.view()[0]['copies']), 2)

    def test_unsent_project_folder_is_not_gone(self):
        self.rows['tower'] = []
        first = [f'a{i}' for i in range(200)]
        self.p.fetch('tower', also=first + ['work/App'])
        self.assertEqual(self.asked[-1], ('tower', sorted(first)))
        self.assertTrue(self.p.seen['tower']['cut'])
        self.assertEqual(self.p.seen['tower']['folders'], [row('work/App', **APP, chat_at=200)])
        self.p.fetch('tower', also=['work/App'])
        self.assertFalse(self.p.seen['tower']['cut'])
        self.assertEqual(self.p.seen['tower']['folders'], [])

    def test_project_view_uses_one_table(self):
        from unittest.mock import patch
        self.rows['desk'] = [row(f'item{i}') for i in range(100)]
        self.look()
        with patch.object(self.p, 'table', wraps=self.p.table) as table:
            self.assertEqual(len(self.p.view()['projects']), 101)
            table.assert_called_once()

    def test_a_cut_list_is_passed_on(self):
        at = lambda: self.app.get('/api/projects')['computers']['desk']['cut']
        self.assertFalse(at())
        self.cut = True
        self.look()
        self.assertTrue(at())

    def test_computers_are_asked_now_and_then_and_soon_for_a_new_folder(self):
        n = len(self.asked)
        self.look(force=False)
        self.assertEqual(len(self.asked), n)
        self.chats['desk'] = [{'sid': 'x', 'folder': 'fresh', 'status': 'idle'}]
        self.now += projects.SOON
        self.look(force=False)
        self.assertEqual(self.asked[n:], [('desk', ['fresh'])])
        self.now += projects.SOON  # nothing is there: it is not asked for every minute
        self.look(force=False)
        self.assertEqual(len(self.asked), n + 1)
        self.now += projects.EVERY
        self.look(force=False)
        self.assertEqual(len(self.asked), n + 3)


@unittest.skipUnless(shutil.which('git'), 'git is not installed')
class ProjectStatusTests(unittest.TestCase):
    """On-demand branch, commit and uncommitted state per project copy (#220)."""

    def setUp(self):
        self.tmp = Path(mkdtemp()).resolve()
        self.root = self.tmp / 'home' / 'Claude'
        self.root.mkdir(parents=True)
        self.env = {k: os.environ.get(k) for k in ('SB_USER_HOME', 'SB_ROOT', 'SWITCHBOARD_HUB_URL', 'SWITCHBOARD_NODE_CONTROL')}
        os.environ.update(
            SB_USER_HOME=str(self.tmp / 'home'),
            SB_ROOT=str(self.root),
            SWITCHBOARD_HUB_URL='http://127.0.0.1:1',
            SWITCHBOARD_NODE_CONTROL='127.0.0.1:1',
        )
        self.sb = fresh_sb(self.tmp)

    def tearDown(self):
        for k, v in self.env.items():
            os.environ.pop(k, None) if v is None else os.environ.update({k: v})
        shutil.rmtree(self.tmp, ignore_errors=True)

    def git(self, d, *a):
        env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1',
                   GIT_AUTHOR_DATE='1700000000 +0000', GIT_COMMITTER_DATE='1700000000 +0000')
        return subprocess.run(
            ['git', '-c', 'user.name=Test', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', '-C', str(d), *a],
            check=True, capture_output=True, text=True, env=env,
        ).stdout.strip()

    def test_helper_project_status_reports_branch_commit_dirty_and_non_git(self):
        repo = self.root / 'demo'
        repo.mkdir()
        self.git(repo, 'init')
        (repo / 'a.txt').write_text('hello\n', encoding='utf-8')
        self.git(repo, 'add', '.')
        self.git(repo, 'commit', '-m', 'init')
        head = self.git(repo, 'rev-parse', 'HEAD')

        clean = self.sb.rpc({'verb': 'project_status', 'folder': 'demo'}, now=0)
        self.assertTrue(clean['ok'] and clean['known'] and clean['git'], clean)
        self.assertEqual(clean['branch'], 'main')
        self.assertEqual(clean['commit'], head)
        self.assertEqual(clean['short_commit'], head[:7])
        self.assertFalse(clean['dirty'])

        # Make staged, unstaged and untracked edits
        (repo / 'a.txt').write_text('staged\n', encoding='utf-8')
        self.git(repo, 'add', 'a.txt')
        (repo / 'a.txt').write_text('unstaged\n', encoding='utf-8')
        (repo / 'new.txt').write_text('untracked\n', encoding='utf-8')
        dirty = self.sb.rpc({'verb': 'project_status', 'folder': 'demo'}, now=0)
        self.assertTrue(dirty['ok'] and dirty['dirty'], dirty)
        self.assertEqual((dirty['staged'], dirty['unstaged'], dirty['untracked']), (1, 1, 1))

        # Plain non-git folder
        plain = self.root / 'notes'
        plain.mkdir()
        non_git = self.sb.rpc({'verb': 'project_status', 'folder': 'notes'}, now=0)
        self.assertTrue(non_git['ok'] and non_git['known'], non_git)
        self.assertFalse(non_git['git'])

    def test_status_checks_overlap_and_share_one_deadline(self):
        import threading
        app = mock.Mock()
        pair = threading.Barrier(2, timeout=5)
        def answer(m, req, timeout):
            pair.wait()
            return dict(ok=True, known=True, git=False)
        app._call.side_effect = answer
        keys = [('a', 'app'), ('b', 'app')]
        with mock.patch.object(projects, 'wait', wraps=projects.wait) as waited:
            rows = projects.inspect_copies(app, keys, 25)
        self.assertTrue(all(rows[k]['known'] for k in keys))
        waited.assert_called_once()
        self.assertLessEqual(waited.call_args.kwargs['timeout'], 25)
        # Even a fast response after the deadline must not replace an incomplete result.
        with mock.patch.object(projects, 'wait', return_value=(set(), set())):
            app._call.side_effect = None
            app._call.return_value = dict(ok=True, known=True, git=False)
            rows = projects.inspect_copies(app, keys, 3)
        self.assertTrue(all(not rows[k]['known'] for k in keys))

    def test_server_on_demand_status_never_marks_offline_as_matching(self):
        cfg_dir = self.tmp / 'srv'
        cfg_dir.mkdir()
        states = {
            'studio': {'online': True, 'features': ['projects', 'workspace_snap']},
            'laptop': {'online': True, 'features': ['projects', 'workspace_snap']},
        }
        status_replies = {
            'studio': {'ok': True, 'folder': 'app', 'git': True, 'known': True, 'branch': 'main',
                       'commit': 'a' * 40, 'short_commit': 'aaaaaaa', 'dirty': False, 'staged': 0, 'unstaged': 0, 'untracked': 0},
            'laptop': {'ok': True, 'folder': 'app', 'git': True, 'known': True, 'branch': 'main',
                       'commit': 'a' * 40, 'short_commit': 'aaaaaaa', 'dirty': False, 'staged': 0, 'unstaged': 0, 'untracked': 0},
        }
        app = mock.MagicMock()
        app.state_dir = cfg_dir
        app.fleet.machines = {'studio': {'label': 'Studio'}, 'laptop': {'label': 'Laptop'}}
        app.fleet.state = states
        app.fleet.snapshot.return_value = {
            'machines': [{'name': 'studio', 'ok': True, 'features': ['projects', 'workspace_snap']},
                         {'name': 'laptop', 'ok': True, 'features': ['projects', 'workspace_snap']}],
        }
        app._label.side_effect = lambda m: app.fleet.machines[m]['label']
        app.clock.return_value = 1000.0
        app._call.side_effect = lambda m, req, timeout=25: (
            status_replies[m] if req.get('verb') == 'project_status'
            else {'ok': True, 'folders': [{'folder': 'app', 'git': True, 'key': 'r:111111111111', 'label': 'github.com/studio/app'}]}
        )

        p = projects.Projects(app, cfg_dir, server.HttpError)
        p.refresh([{'name': 'studio', 'ok': True, 'features': ['projects']},
                   {'name': 'laptop', 'ok': True, 'features': ['projects']}], force=True, wait=5)
        pid = p.view()['projects'][0]['id']

        # Both copies clean at same commit -> same_commit is True
        same = p.post('/api/projects', {'op': 'status', 'project': pid})
        self.assertTrue(same['ok'] and same['same_commit'] is True, same)
        self.assertEqual(len(same['copies']), 2)

        # GET /api/projects/status works too
        via_get = p.get('/api/projects/status', {'project': [pid]})
        self.assertTrue(via_get['ok'] and via_get['same_commit'] is True)

        # A successful reply without the dirty check cannot establish matching copies.
        del status_replies['laptop']['dirty']
        partial = p.status(pid)
        self.assertIsNone(partial['same_commit'])
        self.assertFalse(next(c for c in partial['copies'] if c['machine'] == 'laptop')['known'])

        # Laptop has uncommitted work -> same_commit is False
        status_replies['laptop'] = dict(status_replies['laptop'], dirty=True, unstaged=2)
        diff = p.post('/api/projects', {'op': 'status', 'project': pid})
        self.assertIs(diff['same_commit'], False)

        # Laptop goes offline -> known=False and same_commit is None (never guessed as clean/matching)
        states['laptop'] = {'online': False, 'features': ['projects', 'workspace_snap']}
        off = p.post('/api/projects', {'op': 'status', 'project': pid})
        self.assertIsNone(off['same_commit'])
        lap = next(c for c in off['copies'] if c['machine'] == 'laptop')
        self.assertFalse(lap['known'])
        self.assertIn('offline', lap['reason'].lower())

    def test_decorate_uses_canonical_name_over_worktree_folder(self):
        cfg_dir = self.tmp / 'srv-canon'
        cfg_dir.mkdir()
        app = mock.MagicMock()
        app.state_dir = cfg_dir
        app.fleet.machines = {'studio': {'label': 'Studio'}, 'laptop': {'label': 'Laptop'}}
        app.fleet.state = {
            'studio': {'online': True, 'features': ['projects'], 'sessions': []},
            'laptop': {'online': True, 'features': ['projects'], 'sessions': []},
        }
        app._label.side_effect = lambda m: app.fleet.machines[m]['label']
        app.clock.return_value = 1000.0
        app._call.side_effect = lambda m, req, timeout=25: {
            'ok': True,
            'folders': (
                [{'folder': 'aaa-wt', 'git': True, 'worktree_of': 'real-app', 'key': 'r:222222222222', 'label': 'github.com/org/real-app'},
                 {'folder': 'real-app', 'git': True, 'key': 'r:222222222222', 'label': 'github.com/org/real-app'}]
                if m == 'studio' else []
            ),
        }
        p = projects.Projects(app, cfg_dir, server.HttpError)
        p.refresh([{'name': 'studio', 'ok': True, 'features': ['projects']}], force=True, wait=5)
        snap = {'machines': [{'name': 'studio', 'sessions': [{'folder': 'aaa-wt'}]}]}
        p.decorate(snap)
        self.assertEqual(snap['projects'][0]['name'], 'real-app')

    def test_removing_non_git_folder_also_suppresses_its_subfolders(self):
        cfg_dir = self.tmp / 'srv-sub'
        cfg_dir.mkdir()
        app = mock.MagicMock()
        app.state_dir = cfg_dir
        app.fleet.machines = {'studio': {'label': 'Studio'}}
        app.fleet.state = {
            'studio': {'online': True, 'features': ['projects'], 'sessions': [{'folder': 'notes/sub'}]},
        }
        app._machine.side_effect = lambda m: m
        app._label.side_effect = lambda m: 'Studio'
        app.clock.return_value = 1000.0
        app._call.side_effect = lambda m, req, timeout=25: {
            'ok': True,
            'folders': [{'folder': f, 'git': False} for f in (req.get('folders') or [])],
        }
        p = projects.Projects(app, cfg_dir, server.HttpError)
        p.post('/api/projects', {'op': 'add', 'machine': 'studio', 'folder': 'notes'})
        p.post('/api/projects', {'op': 'remove', 'machine': 'studio', 'folder': 'notes'})
        # Even if a chat lives in notes/sub, removing notes suppresses rediscovery of its non-git subfolder.
        p.fetch('studio')
        self.assertIsNone(p.project_of('studio', 'notes/sub'))
        app.fleet.state['studio']['sessions'].append({'folder': 'notes/repo'})
        app._call.side_effect = lambda m, req, timeout=25: {
            'ok': True, 'folders': [{'folder': f, 'git': f == 'notes/repo'} for f in req['folders']],
        }
        p.fetch('studio')
        self.assertIsNotNone(p.project_of('studio', 'notes/repo'))
        self.assertIsNone(p.project_of('studio', 'notes/sub'))
        # Explicitly adding notes/sub still overrides the parent removal.
        p.post('/api/projects', {'op': 'add', 'machine': 'studio', 'folder': 'notes/sub'})
        self.assertIsNotNone(p.project_of('studio', 'notes/sub'))


if __name__ == '__main__':
    unittest.main()
