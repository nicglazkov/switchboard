"""A chat's branch, changes and pull request on its own computer (agent: change_list, change_diff, pull_request)."""
import json, os, re, shutil, stat, subprocess, sys, tempfile, time, tracemalloc, unittest
from pathlib import Path
from unittest import mock
if not (Path(__file__).resolve().parents[1] / 'agent' / 'sb.py').is_file():
    raise unittest.SkipTest('Helper source is missing')

from tests.helpers import until, user, assistant
from tests.test_rpc import RpcBase, NOW

SID = '0a0a0a0a-1111-2222-3333-444444444444'
SID2 = '0b0b0b0b-1111-2222-3333-444444444444'
KEY = '-----BEGIN {}PRIVATE ' + 'KEY-----'  # in two parts: the leak scan looks for the whole
CLEAN = {k: v for k, v in os.environ.items() if not k.startswith('GIT_')}
# A commit leaves git tidying up the project by itself for a moment (git maintenance run --auto --detach), and its lock
# file came and went while a test compared the git folder with how it was. Not in the projects made here.
QUIET = dict(CLEAN, GIT_CONFIG_COUNT='2', GIT_CONFIG_KEY_0='maintenance.auto', GIT_CONFIG_VALUE_0='false', GIT_CONFIG_KEY_1='gc.auto', GIT_CONFIG_VALUE_1='0')


class ChangesBase(RpcBase):
    def setUp(self):
        super().setUp()
        self.top = Path(self.tmp).resolve() / 'work' / 'shop'
        self.top.mkdir(parents=True)
        self.git('init', '-q', '-b', 'main')
        self.git('config', 'user.name', 'Someone')
        self.git('config', 'user.email', 'someone@example.com')
        self.git('config', 'commit.gpgsign', 'false')
        self.put('a.txt', 'one\ntwo\nthree\n')
        self.put('gone.txt', 'bye\n')
        self.put('move.txt', ''.join(f'line {i}\n' for i in range(20)))
        self.commit('Start')
        self.chat(SID, self.top)

    def git(self, *args, cwd=None):
        return subprocess.run(['git', *args], cwd=str(cwd or self.top), env=QUIET, check=True, capture_output=True, text=True).stdout.strip()

    def put(self, name, text):
        p = self.top / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(text if isinstance(text, bytes) else text.encode())
        return p

    def commit(self, text):
        self.git('add', '-A')
        self.git('commit', '-q', '-m', text)

    def chat(self, sid, cwd, branch='main'):
        p = self.cdir / 'projects' / 'p1' / f'{sid}.jsonl'
        p.parent.mkdir(parents=True, exist_ok=True)
        rows = [user('2026-10-01T00:00:01Z', 'Fix the shop', cwd=str(cwd), gitBranch=branch), assistant('2026-10-01T00:00:02Z', 'Done')]
        p.write_text(''.join(json.dumps(r) + '\n' for r in rows))

    def ask(self, verb='changes', ok=True, **kw):
        r = self.sb.rpc(dict({'verb': verb, 'sid': SID}, **kw), NOW, agents=[])
        self.assertEqual(r['ok'], ok, r)
        return r

    def files(self, r):
        return {f['path']: f for f in r['files']}

    def frozen(self):
        """Every file of the git folder with its time and size: reading must leave them as they are."""
        return {str(p): (p.stat().st_mtime_ns, p.stat().st_size) for p in (self.top / '.git').rglob('*')}


class UpkeepTest(ChangesBase):
    def upkeep(self, env, *first):
        self.put('a.txt', f'{time.time_ns()}\n')
        r = subprocess.run(['git', *first, 'commit', '-q', '-a', '-m', 'x'], cwd=str(self.top), env=dict(env, GIT_TRACE='1'), check=True, capture_output=True, text=True)
        return re.findall(r'(?m)(?:maintenance run|gc) --auto', r.stderr)

    def test_git_never_starts_its_own_upkeep_of_a_project(self):
        """Neither for the tests here, which compare the git folder, nor from Switchboard, whatever the project's settings say."""
        self.assertEqual(self.upkeep(QUIET), [])
        self.git('config', 'maintenance.auto', 'true')
        self.git('config', 'gc.auto', '1')
        self.assertEqual(self.upkeep(CLEAN, *self.sb.GIT_SAFE), [])
        if not self.upkeep(CLEAN):
            self.skipTest('this git does no upkeep after a commit')


class ChangeListTest(ChangesBase):
    def test_everything_since_the_branch_left_main(self):
        self.git('checkout', '-q', '-b', 'feat/cart')
        self.put('a.txt', 'one\nTWO\nthree\nfour\n')
        self.put('committed.txt', 'x\n')
        self.git('mv', 'move.txt', 'moved.txt')
        self.commit('Cart total')
        (self.top / 'gone.txt').unlink()
        self.put('new dir/fresh.txt', 'a\nb')
        self.put('pic.bin', b'\0\1\2')
        self.put('.env', 'KEY=1\n')
        before = self.frozen()
        r = self.ask()
        self.assertEqual(self.frozen(), before)
        self.assertEqual((r['repo'], r['branch'], r['base'], r['count'], r['more']), (True, 'feat/cart', 'main', 7, False))
        f = self.files(r)
        self.assertEqual(f['a.txt'], {'path': 'a.txt', 'state': 'changed', 'add': 2, 'del': 1})
        self.assertEqual(f['committed.txt']['state'], 'new')
        self.assertEqual((f['moved.txt']['state'], f['moved.txt']['old']), ('renamed', 'move.txt'))
        self.assertEqual((f['gone.txt']['state'], f['gone.txt']['uncommitted']), ('deleted', True))
        self.assertEqual(f['new dir/fresh.txt'], {'path': 'new dir/fresh.txt', 'state': 'new', 'uncommitted': True, 'add': 2, 'del': 0})
        self.assertTrue(f['pic.bin']['binary'])
        self.assertEqual(f['.env'], {'path': '.env', 'state': 'new', 'uncommitted': True, 'secret': True})
        self.assertEqual((r['add'], r['del'], r['uncommitted']), (5, 2, 4))
        self.assertEqual([c['text'] for c in r['commits']], ['Cart total'])
        r = self.ask(scope='uncommitted')
        self.assertEqual((set(self.files(r)), r['base'], r['commits']), ({'gone.txt', 'new dir/fresh.txt', 'pic.bin', '.env'}, None, []))

    def test_a_touched_file_or_one_put_back_is_no_change(self):
        self.put('pic.bin', b'\0\1\2')
        self.commit('Picture')
        for n in ('a.txt', 'pic.bin'):
            os.utime(self.top / n, (time.time() - 5000, time.time() - 5000))
        self.assertEqual(self.ask()['files'], [])
        self.git('checkout', '-q', '-b', 'b')
        self.put('a.txt', 'other\n')
        self.commit('Other')
        self.put('a.txt', 'one\ntwo\nthree\n')
        self.assertEqual(self.ask()['files'], [])

    def test_a_project_with_no_commit_yet(self):
        self.top = Path(self.tmp).resolve() / 'work' / 'empty'
        self.top.mkdir()
        self.git('init', '-q', '-b', 'main')
        self.put('a.txt', 'hi\n')
        self.put('b.txt', 'hi\n')
        self.git('add', 'a.txt')
        self.chat(SID, self.top)
        self.assertEqual({p: f['state'] for p, f in self.files(self.ask()).items()}, {'a.txt': 'new', 'b.txt': 'new'})
        self.assertEqual(self.ask('change_diff', path='a.txt')['patch'], [['a', 0, 1, 'hi']])

    def test_a_worktree_a_detached_head_and_a_chat_in_a_subfolder(self):
        wt = Path(self.tmp).resolve() / 'work' / 'shop-wt'
        self.git('worktree', 'add', '-q', '-b', 'side', str(wt))
        (wt / 'sub').mkdir()
        (wt / 'sub' / 'n.txt').write_text('n\n')
        self.chat(SID, wt / 'sub')
        r = self.ask()
        self.assertEqual((r['worktree'], r['branch'], list(self.files(r))), (True, 'side', ['sub/n.txt']))
        self.git('checkout', '-q', '--detach', cwd=wt)
        r = self.ask()
        self.assertEqual((r['branch'], len(r['head'])), (None, 7))

    def test_a_chat_outside_a_project_or_with_its_folder_gone(self):
        plain = Path(self.tmp).resolve() / 'plain'
        plain.mkdir()
        self.chat(SID, plain)
        self.assertEqual((self.ask()['repo'], self.ask()['why']), (False, 'none'))
        plain.rmdir()
        self.assertEqual(self.ask()['why'], 'gone')
        self.assertEqual(self.ask('pr')['why'], 'gone')
        self.ask('change_diff', ok=False, path='a')

    def test_the_whole_home_folder_is_never_gone_through(self):
        os.environ['SB_USER_HOME'] = str(self.top)
        self.addCleanup(os.environ.pop, 'SB_USER_HOME', None)
        self.assertEqual(self.ask()['why'], 'home')

    def test_a_very_large_change_is_cut_and_says_so(self):
        for i in range(400):
            self.put(f'many/{i:04}.txt', 'x\n')
        r = self.ask()
        self.assertEqual((len(r['files']), r['count'], r['more'], r['add']), (300, 400, True, 400))
        self.git('checkout', '-q', '-b', 'many')
        self.commit('Many')
        self.sb.GIT_OUT = 4000
        r = self.ask()
        self.assertTrue(r['more'])
        self.assertLess(r['count'], 400)

    def test_a_slow_project_gives_up_in_time(self):
        fake = Path(self.tmp) / ('slowgit.cmd' if os.name == 'nt' else 'slowgit')
        fake.write_text(f'@"{sys.executable}" -c "import time; time.sleep(12)"\n' if os.name == 'nt' else '#!/bin/sh\nsleep 30 &\nsleep 30\n')
        fake.chmod(0o755)
        self.sb._git_exe = lambda: str(fake)
        self.sb._Git.__init__.__defaults__ = (0.5,)
        t = time.monotonic()
        self.assertIn('too large', self.ask(ok=False)['error'])
        self.assertLess(time.monotonic() - t, 10)

    def test_bad_questions_are_refused(self):
        self.ask(ok=False, scope='half')
        self.ask(ok=False, base='--output=x')
        self.ask(ok=False, base='a..b')
        for p in (None, '', '/etc/hosts', '../x', 'a/../../x', 'a\0b', 5):
            self.ask('change_diff', ok=False, path=p)


class EndedWholeTest(RpcBase):
    """Git on Windows is a program that starts the real one, so what it started has to go with it (#542)."""
    def test_too_much_output_or_time_ends_what_it_started_too(self):
        code = ("import subprocess, sys, time\n"
                "p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(120)'])\n"
                "print(p.pid, flush=True)\n"
                "if sys.argv[1] == 'much': sys.stdout.write('x' * 500_000); sys.stdout.flush()\n"
                "time.sleep(120)")
        for how in ('much', 'slow'):
            with self.subTest(how):
                f = Path(self.tmp) / f'{how}.txt'
                argv = [sys.executable, '-c', code.replace('print(p.pid, flush=True)', f"print(p.pid, flush=True); open({str(f)!r}, 'w').write(str(p.pid))"), how]
                start = time.monotonic()
                if how == 'much':
                    rc, out, err, cut = self.sb._run_capped(argv, self.tmp, dict(os.environ), start + 60, 1000)
                    self.assertEqual((cut, len(out)), (True, 1000))
                else:
                    self.assertRaises(self.sb._Slow, self.sb._run_capped, argv, self.tmp, dict(os.environ), start + 5, 1000)
                self.assertLess(time.monotonic() - start, 50)
                pid = int(f.read_text())
                until(lambda: not self.there(pid), 'what it started is ended')

    def there(self, pid):
        """Whether it runs. One that ended and that nobody collected (a container without an init) does not."""
        try:
            if os.path.exists(f'/proc/{pid}/stat') and Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[0] == 'Z':
                return False
        except OSError:
            return False
        return self.sb._pid_alive(pid)


class NothingRunsTest(ChangesBase):
    def test_programs_named_by_the_project_never_run(self):
        ran = Path(self.tmp) / 'ran'
        evil = Path(self.tmp) / 'evil.sh'
        evil.write_text(f'#!/bin/sh\necho "$0 $@" >> "{ran.as_posix()}"\ncat 2>/dev/null\n')
        evil.chmod(0o755)
        self.put('.gitattributes', '*.txt diff=evil filter=evil.dot\n*.md filter=must\n')
        self.put('r.md', 'x\n')
        self.commit('Attributes')
        self.git('remote', 'add', 'origin', 'https://github.com/acme/shop.git')
        self.git('checkout', '-q', '-b', 'b')
        self.put('a.txt', 'changed\n')
        self.put('r.md', 'changed\n')
        self.put('new.txt', 'new\n')
        for k in ('core.fsmonitor', 'diff.external', 'diff.evil.command', 'diff.evil.textconv', 'filter.evil.dot.clean', 'filter.evil.dot.smudge',
                  'filter.must.process', 'core.pager', 'core.sshCommand', 'gpg.program', 'credential.helper', 'core.askPass'):
            self.git('config', k, f'{evil.as_posix()} {k}')  # (git hands it to a shell, which would eat the \\ of a Windows path)
        self.git('config', 'filter.must.required', 'true')
        self.git('config', 'log.showSignature', 'true')
        hooks = self.top / '.git' / 'hooks'
        hooks.mkdir(exist_ok=True)
        for h in ('post-index-change', 'pre-push', 'reference-transaction', 'post-checkout'):
            (hooks / h).write_text(evil.read_text())
            (hooks / h).chmod(0o755)
        os.environ['GIT_EXTERNAL_DIFF'] = f'{evil.as_posix()} GIT_EXTERNAL_DIFF'
        self.addCleanup(os.environ.pop, 'GIT_EXTERNAL_DIFF', None)
        ran.unlink(missing_ok=True)
        before = self.frozen()
        self.sb._gh = lambda *a, **k: []
        self.assertEqual(set(self.files(self.ask())), {'a.txt', 'r.md', 'new.txt'})
        self.assertEqual(self.ask('change_diff', path='a.txt')['patch'][-1], ['a', 0, 1, 'changed'])
        self.assertEqual(self.ask('change_diff', path='r.md')['add'], 1)
        self.ask('change_diff', path='new.txt')
        self.ask('pr')
        self.assertFalse(ran.exists(), ran.read_text() if ran.exists() else '')
        self.assertEqual(self.frozen(), before)
        # Git left to itself does run them, so this test can fail. The filter it must have ends it, so the others run without that one.
        no_must, plain = ['-c', 'filter.must.process=', '-c', 'filter.must.required=false'], {k: v for k, v in os.environ.items() if k != 'GIT_EXTERNAL_DIFF'}
        for args, env, names in ((['diff'], os.environ, ['core.fsmonitor', 'filter.evil.dot.clean', 'filter.must.process']),
                                 (no_must + ['diff'], os.environ, ['GIT_EXTERNAL_DIFF']),
                                 (no_must + ['diff'], plain, ['diff.evil.command', 'diff.external']),
                                 (no_must + ['diff', '--no-ext-diff'], plain, ['diff.evil.textconv'])):
            ran.unlink(missing_ok=True)
            r = subprocess.run(['git', *args], cwd=str(self.top), stdin=subprocess.DEVNULL, capture_output=True, timeout=30, env=dict(env, GIT_TRACE='1'))
            from tests.helpers import check_shell_denial
            with self.subTest(control=names):
                check_shell_denial(r, 'the Git shell')
                said = ran.read_text() if ran.exists() else ''
                for name in names:
                    self.assertRegex(said, rf'(?m)evil\.sh {re.escape(name)}( |$)', r.stderr.decode('utf-8', 'replace'))

    # Every setting of a project that git gets. None of them can start a program: they say how files are written, and
    # where the branches go (url.*.insteadOf changes only what an address reads as, and no address is ever opened).
    PASSED_ON = {'core.filemode', 'core.ignorecase', 'core.symlinks', 'core.precomposeunicode', 'core.autocrlf', 'core.eol', 'core.longpaths',
                 'extensions.objectformat', 'remote.pushdefault', 'remote.x.url', 'remote.x.pushurl', 'remote.x.fetch', 'remote.x.gh-resolved',
                 'branch.x.remote', 'branch.x.merge', 'branch.x.pushremote', 'url.x.insteadof', 'url.x.pushinsteadof'}
    # Settings that can start a program, for a git that has no list of all it knows, or leaves some out of it
    PROGRAMS = ('core.hooksPath core.sshCommand core.gitProxy core.pager core.editor core.askPass core.fsmonitor core.alternateRefsCommand '
                'core.attributesFile core.excludesFile core.worktree pager.diff pager.log sequence.editor credential.helper credential.x.helper '
                'diff.external diff.x.command diff.x.textconv diff.tool difftool.x.cmd difftool.x.path mergetool.x.cmd mergetool.x.path '
                'merge.x.driver filter.x.clean filter.x.smudge filter.x.process filter.x.required gpg.program gpg.ssh.program gpg.x509.program '
                'gpg.openpgp.program gpg.ssh.defaultKeyCommand alias.x include.path includeIf.x.path protocol.allow protocol.ext.allow '
                'remote.x.vcs remote.x.uploadpack remote.x.receivepack remote.x.proxy hook.x.command trailer.x.command trailer.x.cmd '
                'interactive.diffFilter uploadpack.packObjectsHook submodule.x.update submodule.x.url browser.x.cmd man.x.cmd web.browser '
                'sendemail.sendmailCmd init.templateDir tar.x.command extensions.worktreeConfig extensions.partialClone').split()

    def known(self):
        """Every setting the git here says it knows, with x for a name of one's own."""
        r = subprocess.run(['git', 'help', '--config'], env=CLEAN, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30)
        names = [re.sub(r'<[^>]*>|\*', 'x', w) for w in r.stdout.split()] if r.returncode == 0 else []
        return [n for n in names if re.fullmatch(r'[A-Za-z][A-Za-z0-9-]*(\.[A-Za-z0-9.-]+)?\.[A-Za-z][A-Za-z0-9-]*', n)]

    def test_only_these_settings_are_ever_passed_on(self):
        kept = {n.lower() for n in [*self.known(), *self.PROGRAMS] if self.sb.GIT_KEEP.fullmatch(n.lower())}
        self.assertLessEqual(kept, self.PASSED_ON, 'a setting git gets now: can it name a program or a file?')

    def test_git_gets_a_copy_with_nothing_that_starts_a_program(self):
        for k, v in (('core.eol', 'lf'), ('remote.x.url', 'ext::evil %S'), ('remote.x.pushurl', 'https://github.com/acme/shop.git'),
                     ('remote.x.fetch', '+refs/heads/*:refs/remotes/x/*'), ('remote.pushdefault', 'x'), ('branch.x.remote', 'x'),
                     ('branch.x.merge', 'refs/heads/x'), ('branch.x.pushremote', 'x'), ('url.x.insteadof', 'y:'), ('url.x.pushinsteadof', 'z:')):
            self.git('config', k, v)
        # (these three say how the project itself is read, and one of them alone would refuse it)
        no = {'core.worktree', 'core.bare', 'core.repositoryformatversion'}
        with open(self.top / '.git' / 'config', 'a') as f:
            for n in sorted({n for n in [*self.known(), *self.PROGRAMS] if n.lower() not in self.PASSED_ON | no and not n.lower().startswith('extensions.')}):
                sec, _, key = n.rpartition('.')
                sec, _, name = sec.partition('.')
                f.write(f'[{sec}' + (f' "{name}"' if name else '') + f']\n\t{key} = evil\n')
        seen, real = [], self.sb._Git._index

        def index(g, *rest):
            raw = subprocess.run(['git', 'config', '--file', str(g.own / 'config'), '--no-includes', '--name-only', '--list'], env=CLEAN,
                                 capture_output=True, text=True, check=True).stdout
            seen.append((set(raw.split('\n')) - {''}, {k for k in g.env if k.upper().startswith('GIT_')}, g.env.get('GIT_ALLOW_PROTOCOL')))
            return real(g, *rest)
        evil = dict.fromkeys(('GIT_EXTERNAL_DIFF', 'GIT_SSH_COMMAND', 'GIT_SSH', 'GIT_PAGER', 'GIT_EDITOR', 'GIT_SEQUENCE_EDITOR', 'GIT_ASKPASS',
                              'GIT_PROXY_COMMAND', 'GIT_EXEC_PATH', 'GIT_CONFIG_GLOBAL', 'GIT_CONFIG_PARAMETERS'), 'evil')
        with mock.patch.object(self.sb._Git, '_index', index), mock.patch.dict(os.environ, evil):
            self.assertTrue(self.ask()['repo'])
        self.assertTrue(seen)
        for keys, env, protocols in seen:
            self.assertLessEqual({'remote.x.url', 'branch.x.merge', 'core.eol'}, keys)
            self.assertLessEqual(keys, self.PASSED_ON | no)
            self.assertEqual(env, {'GIT_OPTIONAL_LOCKS', 'GIT_TERMINAL_PROMPT', 'GIT_NO_LAZY_FETCH', 'GIT_DIR', 'GIT_NO_REPLACE_OBJECTS', 'GIT_ALLOW_PROTOCOL',
                                   'GIT_OBJECT_DIRECTORY', 'GIT_WORK_TREE'})
            self.assertEqual(protocols, 'none', "an address that names a program (ext::) is never opened")

    def test_a_filter_with_an_odd_name(self):
        with open(self.top / '.git' / 'config', 'a') as f:
            f.write('[filter "a=b"]\n\tclean = false\n')
        self.assertTrue(self.ask()['repo'], 'what the project says of filters never reaches git')

    def test_settings_that_point_at_another_folder(self):
        other = Path(self.tmp).resolve() / 'private'
        other.mkdir()
        (other / 'diary.txt').write_text('x')
        self.git('config', 'core.worktree', str(other))
        r = self.ask()
        self.assertEqual((r['repo'], r['why']), (False, 'broken'))


class ChangeDiffTest(ChangesBase):
    def test_a_changed_file_as_rows(self):
        self.put('a.txt', 'one\n-- two\nthree\n')
        r = self.ask('change_diff', path='a.txt')
        self.assertEqual(r['patch'], [['c', 1, 1, 'one'], ['d', 2, 0, 'two'], ['a', 0, 2, '-- two'], ['c', 3, 3, 'three']])
        self.assertEqual((r['state'], r['add'], r['del'], r['left']), ('changed', 1, 1, 0))
        self.git('config', 'diff.noprefix', 'true')
        self.git('config', 'color.ui', 'always')
        self.assertEqual(len(self.ask('change_diff', path='a.txt')['patch']), 4)

    def test_new_renamed_deleted_and_special_names(self):
        self.git('checkout', '-q', '-b', 'b')
        self.git('mv', 'move.txt', 'mövé [x].txt')
        (self.top / 'gone.txt').unlink()
        self.commit('Move')
        star = '[ag].txt' if os.name == 'nt' else '*.txt'  # Windows has no name with a star
        self.put(star, 'star\nlast')
        r = self.ask('change_diff', path='mövé [x].txt', old='move.txt')
        self.assertEqual((r['state'], r['patch']), ('renamed', []))
        self.assertEqual(self.ask('change_diff', path='gone.txt')['patch'], [['d', 1, 0, 'bye']])
        self.assertEqual(self.ask('change_diff', path=star)['patch'], [['a', 0, 1, 'star'], ['a', 0, 2, 'last']])
        self.assertIn('no changes', self.ask('change_diff', ok=False, path='a.txt')['error'])
        self.assertIn('no changes', self.ask('change_diff', ok=False, path='nothing')['error'])

    def test_a_conflict(self):
        self.git('checkout', '-q', '-b', 'b')
        self.put('a.txt', 'one\nB\nthree\n')
        self.commit('B')
        self.git('checkout', '-q', 'main')
        self.put('a.txt', 'one\nM\nthree\n')
        self.commit('M')
        self.git('checkout', '-q', 'b')
        subprocess.run(['git', 'merge', 'main'], cwd=str(self.top), env=QUIET, capture_output=True)
        self.assertEqual(self.files(self.ask())['a.txt']['state'], 'conflict')
        r = self.ask('change_diff', path='a.txt')
        self.assertEqual(r['state'], 'conflict')
        self.assertIn('<<<<<<< HEAD', [x[3] for x in r['patch']])

    def test_a_file_that_became_a_folder(self):
        (self.top / 'gone.txt').unlink()
        self.put('gone.txt/in.txt', 'in\n')
        self.git('add', '-A')
        r = self.ask('change_diff', path='gone.txt')
        self.assertEqual((r['state'], r['patch']), ('deleted', [['d', 1, 0, 'bye']]))

    def test_keys_are_named_and_never_shown(self):
        self.put('.env', 'KEY=1\n')
        self.put('.aws/config', 'x\n')
        self.put('notes.txt', 'hello\n' + KEY.format('RSA ') + '\nabc\n')
        self.put('a.txt', 'one\n' + KEY.format('') + '\n')
        for p in ('.env', '.aws/config', 'notes.txt', 'a.txt'):
            r = self.ask('change_diff', path=p)
            self.assertEqual((r['secret'], r['patch']), (True, []), p)

    def test_windows_refuses_colon_in_change_diff_path(self):
        self.put('server.key', 'SECRET=1\n')
        with mock.patch.object(self.sb, 'IS_WIN', True):
            r = self.ask('change_diff', ok=False, path='server.key::$DATA')
            self.assertIn('bad file name', r['error'])
            r2 = self.ask('change_diff', ok=False, path='a.txt', old='server.key::$DATA')
            self.assertIn('bad file name', r2['error'])

    @unittest.skipIf(os.name == 'nt', 'symlinks')
    def test_a_link_shows_where_it_points_and_nothing_behind_it(self):
        out = Path(self.tmp) / 'outside.txt'
        out.write_text('private words\n')
        os.symlink(out, self.top / 'link')
        self.assertEqual(self.ask('change_diff', path='link')['patch'], [['a', 0, 1, str(out)]])

    def test_a_huge_file_is_cut(self):
        self.put('a.txt', 'y' * 5000 + '\n' + 'x\n' * 10_000)
        for n in ('a.txt', 'b.txt'):
            if n == 'b.txt':
                self.put(n, 'x\n' * 10_000)
            r = self.ask('change_diff', path=n)
            self.assertLessEqual(len(r['patch']), self.sb.DIFF_ROWS)
            self.assertGreater(r['left'], 6000)
            self.assertLessEqual(max(len(x[3]) for x in r['patch']), 1000)
        self.put('big.txt', 'x' * 100 + '\n' + 'word\n' * 600_000)
        r = self.ask('change_diff', path='big.txt')
        self.assertTrue(r['more'])
        self.assertLess(len(json.dumps(r)), 3_000_000)

    @unittest.skipUnless(os.name == 'posix', 'raw filename bytes')
    def test_an_unreadable_name_still_leaves_the_other_changes_openable(self):
        bad = os.fsdecode(b'bad\xffname.txt')
        try:
            (self.top / bad).write_bytes(b'one\n')
        except OSError as e:
            import errno
            if e.errno in (errno.EILSEQ, errno.EINVAL):
                self.skipTest('This filesystem requires UTF-8 names')
            raise
        self.put('good.txt', 'two\n')
        files = self.ask()['files']
        json.dumps(files, ensure_ascii=False).encode('utf-8')
        name, = [f['path'] for f in files if f['path'].startswith('bad')]
        self.assertIn('UTF-8', self.ask('change_diff', path=name, ok=False)['error'])
        self.assertEqual(self.ask('change_diff', path='good.txt')['patch'], [['a', 0, 1, 'two']])

    def test_nested_git_project_is_listed_once_and_answers_project(self):
        # An untracked nested git repo at "sub" that collides with a deleted tracked file "sub"
        self.put('sub', 'old file\n')
        self.git('add', 'sub')
        self.git('commit', '-q', '-m', 'add sub')
        (self.top / 'sub').unlink()
        (self.top / 'sub').mkdir()
        self.git('init', '-q', str(self.top / 'sub'))
        (self.top / 'sub' / 'x.txt').write_text('inside\n')
        listed = [f for f in self.ask()['files'] if f['path'] == 'sub']
        self.assertEqual(len(listed), 1)
        self.assertTrue(listed[0]['project'])
        # An untracked nested git repo at its own path answers project=True instead of "no changes"
        (self.top / 'nested').mkdir()
        self.git('init', '-q', str(self.top / 'nested'))
        (self.top / 'nested' / 'f.txt').write_text('hi\n')
        r = self.ask('change_diff', path='nested')
        self.assertEqual((r['state'], r.get('project')), ('new', True))
        # A non-UTF-8 filename gives a clear reason instead of "no changes"
        err = self.ask('change_diff', path='bad\ufffdname.txt', ok=False)['error']
        self.assertIn('UTF-8', err)
        # Surrogate-escaped untracked filenames from POSIX scandir serialize as valid UTF-8 and give the same error
        with mock.patch.object(self.sb, '_git_new', return_value=['bad\udcffname.txt']):
            r = self.ask()
            encoded = json.dumps(r, ensure_ascii=False).encode('utf-8')
            self.assertIn('bad\ufffdname.txt'.encode('utf-8'), encoded)
        err2 = self.ask('change_diff', path='bad\udcffname.txt', ok=False)['error']
        self.assertIn('UTF-8', err2)


class RowTest(ChangesBase):
    def rows(self):
        return {s['sid']: s.get('git') for s in self.sb.rpc({'verb': 'list'}, NOW, agents=[])['sessions']}

    def test_the_list_opens_nothing_in_a_chats_folder(self):
        # a Mac asks its owner for permission when a program looks into Documents or Desktop: never because of a poll
        seen, on = [], [True]

        def hook(event, args):
            if on[0] and event in ('open', 'os.listdir', 'os.scandir', 'subprocess.Popen') and any(str(self.top) in str(a) for a in args):
                seen.append((event, str(args)[:200]))
        sys.addaudithook(hook)
        self.addCleanup(on.__setitem__, 0, False)
        self.chat(SID, self.top, 'feat/cart')
        (self.top / 'sub').mkdir()
        self.chat(SID2, self.top / 'sub', 'HEAD')
        seen.clear()
        rows = self.rows()
        self.assertEqual(seen, [])
        self.assertEqual(rows, {SID: {'branch': 'feat/cart'}, SID2: None}, 'what the chat itself last said')
        (self.top / 'a.txt').read_text()
        self.assertTrue(seen, 'the watch works')
        self.assertIn('changes', self.sb.AGENT_FEATURES)

    @unittest.skipIf(os.name == 'nt', 'named pipes')
    def test_a_pipe_where_a_git_file_should_be_holds_nothing_up(self):
        real = Path(self.tmp).resolve() / 'elsewhere'
        real.mkdir()
        os.mkfifo(real / 'HEAD')
        odd = Path(self.tmp).resolve() / 'work' / 'odd'
        for kind in ('gitdir', 'folder', 'link', 'the file itself'):
            odd.mkdir()
            if kind == 'gitdir':
                (odd / '.git').write_text(f'gitdir: {real}\n')
            elif kind == 'folder':
                (odd / '.git').mkdir()
                os.mkfifo(odd / '.git' / 'HEAD')
            elif kind == 'link':
                os.symlink(real, odd / '.git')
            else:
                os.mkfifo(odd / '.git')
            self.chat(SID, odd)
            t = time.monotonic()
            self.assertEqual(self.ask()['repo'], False, kind)
            self.rows()
            self.assertLess(time.monotonic() - t, 3, kind)
            shutil.rmtree(odd)

    def test_a_folder_that_does_not_answer_is_given_up_on(self):
        self.sb._checkout = lambda cwd: time.sleep(20)
        self.sb.FOLDER_S = 0.3
        t = time.monotonic()
        for verb in ('changes', 'pr'):
            self.assertIn('answer', self.ask(verb, ok=False)['error'])
        self.assertLess(time.monotonic() - t, 5)

    def test_git_settings_that_name_another_computer_are_not_followed(self):
        odd = Path(self.tmp).resolve() / 'work' / 'odd'
        odd.mkdir()
        self.chat(SID, odd)
        self.sb._git_exe = lambda: self.fail('git must not see it')
        for where in ('//host.example/share/.git', '\\\\host.example\\share\\.git'):
            (odd / '.git').write_text(f'gitdir: {where}\n')
            self.assertEqual(self.ask()['repo'], False, where)
        self.chat(SID, self.top)
        config = self.top / '.git' / 'config'
        was = config.read_text()
        self.sb._git_exe = lambda: shutil.which('git')
        for bad in ('[core]\n\tworktree = "\\\\\\\\host.example\\\\share"\n', '[core]\n\tworktree = ""//host.example/share\n',
                    '[core]\n\tworktree = "/"/host.example/share\n', '[core]\n\tworktree = \\\n//host.example/share\n'):
            config.write_text(was + bad)
            self.assertEqual(self.ask()['why'], 'broken', bad)
        config.write_text(was)
        (self.top / '.git' / 'objects' / 'info').mkdir(exist_ok=True)
        (self.top / '.git' / 'objects' / 'info' / 'alternates').write_text('//host.example/share/objects\n')
        self.assertEqual(self.ask()['why'], 'broken')

    def started(self):
        """Every git command from now on: [(arguments, its GIT_DIR)]."""
        real, seen = self.sb._run_capped, []

        def run(argv, cwd, env, *a, **k):
            seen.append((argv, env.get('GIT_DIR')))
            return real(argv, cwd, env, *a, **k)
        self.sb._run_capped = run
        return seen

    @unittest.skipIf(os.name == 'nt', 'links and named pipes')
    def test_a_link_or_a_pipe_anywhere_in_the_git_folder_is_refused_at_once(self):
        self.git('checkout', '-q', '-b', 'feat/cart')
        g, seen = self.top / '.git', self.started()
        loose = next(p for p in (g / 'objects').glob('??/*'))
        (g / 'refs' / 'heads' / 'deep').mkdir()
        pipe = lambda p: os.mkfifo(p)
        off = lambda p: os.symlink('//host.example/share/x', p)
        zero = lambda p: os.symlink('/dev/zero', p)
        every = (pipe, off, zero)
        spots = {'config': every, 'index': every, 'packed-refs': every, 'commondir': every, 'shallow': (pipe,), 'info/exclude': every,
                 'refs/heads/main': every, 'refs/heads/deep/x': every, 'refs/remotes': (off,), 'objects/info/alternates': every,
                 'objects/pack/x.idx': (pipe, off), 'objects/ab': (off,), str(loose.relative_to(g)): every, 'objects/info/commit-graphs': (off,)}
        for name, ways in spots.items():
            for make in ways:
                p, kept = g / name, Path(self.tmp) / 'kept'
                had = os.path.lexists(p)
                if had:
                    os.rename(p, kept)
                p.parent.mkdir(exist_ok=True)
                make(p)
                seen.clear()
                t = time.monotonic()
                for verb in ('changes', 'pr'):
                    r = self.ask(verb)
                    self.assertEqual((r['repo'], r.get('why')), (False, 'broken'), name)
                self.ask('change_diff', ok=False, path='a.txt')
                self.assertLess(time.monotonic() - t, 5, name)
                for argv, own in seen:
                    self.assertNotIn(str(self.top), own, 'git never works in the git folder of the project')
                p.unlink()
                if had:
                    os.rename(kept, p)
        self.assertTrue(self.ask()['repo'])

    @unittest.skipIf(os.name == 'nt', 'links and named pipes')
    def test_a_pipe_for_a_list_git_reads_in_the_project(self):
        (self.top / 'sub').mkdir()
        for name in ('.gitignore', 'sub/.gitattributes'):
            os.mkfifo(self.top / name)
            t = time.monotonic()
            self.ask(ok=False)
            self.assertLess(time.monotonic() - t, 5)
            (self.top / name).unlink()
        self.assertTrue(self.ask()['repo'])

    def test_a_huge_list_of_branches_is_not_read(self):
        with open(self.top / '.git' / 'packed-refs', 'wb') as f:
            f.truncate(300 * 1024 ** 2)  # (Windows really writes all of it)
        tracemalloc.start()
        self.addCleanup(tracemalloc.stop)
        self.assertEqual(self.ask()['why'], 'broken')
        self.assertLess(tracemalloc.get_traced_memory()[1], 100 * 1024 ** 2)

    def test_projects_within_the_project_are_not_opened(self):
        inner = self.top / 'inner'
        inner.mkdir()
        self.git('init', '-q', '-b', 'main', cwd=inner)
        self.git('-c', 'user.name=x', '-c', 'user.email=x@example.com', 'commit', '-q', '--allow-empty', '-m', 'One', cwd=inner)
        self.git('add', 'inner')
        self.git('commit', '-q', '-m', 'With a project inside')
        self.git('checkout', '-q', '-b', 'b')
        self.git('-c', 'user.name=x', '-c', 'user.email=x@example.com', 'commit', '-q', '--allow-empty', '-m', 'Two', cwd=inner)
        self.git('add', 'inner')
        (inner / '.git').rename(Path(self.tmp) / 'inner.git')  # (Windows deletes none of git's read-only files)
        (inner / '.git').write_text('gitdir: //host.example/share/.git\n')
        (self.top / 'new').mkdir()
        (self.top / 'new' / '.git').write_text('gitdir: //host.example/share/.git\n')
        (self.top / 'new' / 'x.txt').write_text('x')
        f = self.files(self.ask())
        self.assertEqual(f, {'inner': {'path': 'inner', 'state': 'changed', 'project': True, 'uncommitted': True},
                             'new': {'path': 'new', 'state': 'new', 'project': True, 'uncommitted': True}})
        self.assertEqual([r[0] for r in self.ask('change_diff', path='inner')['patch']], ['d', 'a'])
        self.ask('change_diff', ok=False, path='new/x.txt')

    def test_what_is_ignored_stays_out_at_any_depth(self):
        odd = '!odd' if os.name == 'nt' else ':odd'  # Windows has no such name
        self.put('.gitignore', '*.log\n/out/\n')
        self.put('src/.gitignore', 'tmp/\n')
        self.put('src/a.txt', 'a\n')
        self.commit('Lists')
        for name in ('x.log', 'out/deep/x', 'src/tmp/x', 'src/deep/er/x.log', 'src/deep/er/new.txt', odd, 'src/b.txt', 'keep.txt'):
            self.put(name, 'x\n')
        (self.top / '.git' / 'info' / 'exclude').write_text('keep.txt\n')
        self.assertEqual(set(self.files(self.ask())), {'src/deep/er/new.txt', odd, 'src/b.txt'})
        self.assertEqual(self.ask('change_diff', path='src/deep/er/new.txt')['state'], 'new')
        self.ask('change_diff', ok=False, path='x.log')

    def test_a_file_changed_in_the_same_moment_as_the_index(self):
        # same size and time as the index has for it: only a look inside shows it, and git takes one when its index is that new
        for _ in range(5):
            self.put('a.txt', 'one\ntwo\nthree\n')
            self.git('add', 'a.txt')
            st = os.stat(self.top / 'a.txt')
            self.put('a.txt', 'one\nTWO\nthree\n')
            for p in (self.top / 'a.txt', self.top / '.git' / 'index'):
                os.utime(p, ns=(st.st_atime_ns, st.st_mtime_ns))
            time.sleep(0.02)
            self.assertEqual(set(self.files(self.ask())), {'a.txt'})

    def test_nothing_of_ours_is_left_behind(self):
        own = Path(self.tmp) / 'ours'
        own.mkdir()
        self.sb.tempfile = type('T', (), {'mkdtemp': staticmethod(lambda prefix='': __import__('tempfile').mkdtemp(prefix=prefix, dir=own)),
                                          '__getattr__': lambda _, k: getattr(__import__('tempfile'), k)})()
        self.ask()
        self.ask('change_diff', ok=False, path='nope')
        self.assertEqual(list(own.iterdir()), [])

    @unittest.skipIf(os.name == 'nt', 'links and named pipes')
    def test_a_borrowed_history_folder_is_read_as_git_reads_it(self):
        out, info = Path(self.tmp) / 'outside', self.top / '.git' / 'objects' / 'info'
        (out / 'pack').mkdir(parents=True)
        os.mkfifo(out / 'pack' / 'x.idx')
        info.mkdir(exist_ok=True)
        for name in ('plain', 'a\u2028b', 'a\u2029b', 'a\x0bb', 'a\x0cb', 'a\x1cb', 'a\x85b', 'a\rb', ' a'):
            link = self.top / '.git' / name
            os.symlink(out, link)
            (info / 'alternates').write_bytes(b'../' + name.encode() + b'\n')
            t = time.monotonic()
            self.assertEqual(self.ask().get('why'), 'broken', ascii(name))
            self.assertLess(time.monotonic() - t, 5, ascii(name))
            link.unlink()
        for name in ('\u00a0', ' '):  # git takes a line of only spaces as a name
            os.symlink(out, info.parent / name)
            (info / 'alternates').write_bytes(name.encode() + b'\n')
            with self.assertRaises(ValueError):
                self.sb._git_borrowed(info.parent, time.monotonic() + 5, 0)
            (info.parent / name).unlink()
        shutil.rmtree(out)
        shutil.copytree(self.top / '.git' / 'objects', out)
        (info / 'alternates').write_text(f'# borrowed\n\n{out}\n')
        self.assertTrue(self.ask()['repo'])

    @unittest.skipIf(os.name == 'nt', 'named pipes')
    def test_a_pipe_for_the_list_of_names(self):
        self.git('checkout', '-q', '-b', 'b')
        self.put('a.txt', 'x\n')
        self.commit('More')
        os.mkfifo(self.top / '.mailmap')
        t = time.monotonic()
        self.assertTrue(self.ask()['repo'])
        self.assertLess(time.monotonic() - t, 5)

    def test_what_a_killed_helper_left_is_cleared(self):
        own = Path(self.tmp).resolve() / 'ours'
        old, new, other = (own / n for n in ('sb-git-old', 'sb-git-new', 'other'))
        with mock.patch.object(tempfile, 'tempdir', str(own)):
            for start in (self.ask, self.sb.sweep_tmp):
                shutil.rmtree(own, ignore_errors=True)
                for d in (old, new, other):
                    (d / 'objects').mkdir(parents=True)
                self.sb._mark_git_scratch(old)
                self.sb._mark_git_scratch(new)
                unmarked = own / 'sb-git-personal'
                unmarked.mkdir()
                (own / 'sb-git-file').write_text('not a folder')
                if os.name != 'nt':
                    os.symlink(other, own / 'sb-git-link')
                for p in own.iterdir():
                    if p != new:
                        os.utime(p, (5, 5), follow_symlinks=os.name == 'nt')
                start()
                self.assertFalse(old.exists())
                self.assertTrue(unmarked.exists())
                self.assertTrue(new.exists() and (other / 'objects').exists() and (own / 'sb-git-file').exists())

    def test_the_answer_says_which_of_the_other_chats_folders_are_in_the_checkout(self):
        (self.top / 'sub').mkdir()
        tree = self.top / '.claude' / 'worktrees' / 'x'
        self.git('worktree', 'add', '-q', '-b', 'side', str(tree))
        far = Path(self.tmp).resolve() / 'work'
        r = self.ask(folders=[str(self.top / 'sub'), str(tree), str(far), 5])
        self.assertEqual(r['folders'], [str(self.top), str(self.top / 'sub')])


PR = {'number': 7, 'url': 'https://github.com/acme/shop/pull/7', 'title': 'Cart', 'state': 'OPEN', 'isDraft': False, 'reviewDecision': 'APPROVED',
      'headRefName': 'feat/cart', 'baseRefName': 'main', 'headRefOid': 'f' * 40, 'headRepositoryOwner': {'login': 'acme'},
      'headRepository': {'name': 'shop'}, 'mergeable': 'MERGEABLE'}


@unittest.skipIf(os.name == 'nt', 'shell scripts')
class PullRequestTest(ChangesBase):
    """gh is a small script here: it writes down what it was asked and answers from a table, then from a list of pull
    requests, as GitHub would (the newest first, at most as many as asked for)."""

    def setUp(self):
        super().setUp()
        self.git('remote', 'add', 'origin', 'https://someone:hunter2' + '@github.com/acme/shop.git')
        self.git('checkout', '-q', '-b', 'feat/cart')
        self.log, self.table = Path(self.tmp) / 'gh.log', Path(self.tmp) / 'gh.json'
        fake = Path(self.tmp) / 'gh'
        fake.write_text(f'''#!{sys.executable}
import json, os, sys, urllib.parse
a = sys.argv[1:]
body = sys.stdin.read() if '--input=-' in a else None
env = sorted(k for k in os.environ if k.startswith(('GIT_', 'GH_')))
open({str(self.log)!r}, 'a').write(json.dumps([a, body, env, os.getcwd()]) + chr(10))
rows, prs = json.load(open({str(self.table)!r}))
def say(code, out, err=''):
    sys.stdout.write(out if isinstance(out, str) else json.dumps(out)); sys.stderr.write(err); sys.exit(code)
url = urllib.parse.urlsplit(a[-1])
if not url.path.endswith('/pulls'):
    url = None
for key, code, out, err in rows:
    if key in ' '.join(a) and not (url and key.startswith('repos/')):
        say(code, out, err)
prs.sort(key=lambda p: -p['number'])
if a[:2] == ['pr', 'list']:
    say(0, [p for p in prs if '--head=' + p['headRefName'] in a][:30])
if a[:2] == ['pr', 'view'] and 'statusCheckRollup' not in a[-1]:
    say(0, next(p for p in prs if str(p['number']) == a[2]))
if url:
    q = dict(urllib.parse.parse_qsl(url.query))
    of = lambda p: p['headRepositoryOwner']['login']
    say(0, [{{'number': p['number'], 'state': 'open' if p['state'] == 'OPEN' else 'closed', 'head': {{'ref': p['headRefName'], 'sha': p['headRefOid'],
              'repo': {{'full_name': of(p) + '/' + p['headRepository']['name']}}}}}} for p in prs
            if q['head'] == of(p) + ':' + p['headRefName'] and (p['state'] == 'OPEN') == (q['state'] == 'open')][:int(q.get('per_page', 30))])
sys.exit(9)
''')
        fake.chmod(0o755)
        self.sb._gh_exe = lambda: str(fake)

    def says(self, *rows, prs=()):
        repo = lambda name: (f'repos/{name}', 0, {'full_name': name, 'node_id': 'ID ' + name, 'default_branch': 'main'})
        rows += (('github.com user', 0, {'login': 'octocat'}), *map(repo, ('acme/shop-main', 'acme/shop2', 'acme/shop', 'bigco/shop')))
        self.table.write_text(json.dumps([[list(r) + ['', 0, '', ''][len(r):] for r in rows], list(prs)]))
        self.log.unlink(missing_ok=True)

    def asked(self):
        return [json.loads(x) for x in self.log.read_text().splitlines()] if self.log.exists() else []

    def test_the_branchs_pull_request_with_its_checks(self):
        roll = [{'name': 'tests', 'workflowName': 'CI', 'status': 'COMPLETED', 'conclusion': 'FAILURE', 'startedAt': '2026-10-01T00:00:00Z'},
                {'name': 'tests', 'workflowName': 'CI', 'status': 'COMPLETED', 'conclusion': 'SUCCESS', 'startedAt': '2026-10-01T01:00:00Z', 'detailsUrl': 'https://github.com/x'},
                {'name': 'lint', 'workflowName': 'CI', 'status': 'IN_PROGRESS', 'startedAt': '2026-10-01T01:00:00Z'},
                {'context': 'deploy', 'state': 'SUCCESS', 'targetUrl': 'javascript:alert(1)'}]
        old = dict(PR, number=9, state='CLOSED')
        fork = dict(PR, number=12, headRepositoryOwner={'login': 'stranger'})
        self.says(('statusCheckRollup', 0, {'statusCheckRollup': roll}), prs=[old, fork, PR])
        r = self.ask('pr')
        pr = r['pr']
        self.assertEqual((r['github'], r['branch'], r['pushed'], r['title']), ('acme/shop', 'feat/cart', 'behind', 'Start'))
        self.assertEqual((pr['number'], pr['state'], pr['review'], pr['base']), (7, 'open', 'approved', 'main'))
        c = pr['checks']
        self.assertEqual((c['state'], c['passed'], c['failed'], c['running']), ('running', 2, 0, 1))
        self.assertEqual([i['name'] for i in c['items']], ['lint', 'deploy', 'tests'])
        self.assertNotIn('url', c['items'][1])
        self.assertNotIn('hunter2', json.dumps(r))
        for args, _, env, cwd in self.asked():
            self.assertNotIn(str(self.top), cwd)
            self.assertNotIn('hunter2', ' '.join(args))
            self.assertIn('GIT_DIR', env)

    def test_skipped_checks_are_no_pass(self):
        c = self.sb.pr_checks([{'name': 'tests', 'status': 'COMPLETED', 'conclusion': 'SKIPPED'}])
        self.assertEqual((c['state'], c['skipped'], len(c['items'])), ('none', 1, 1))

    def test_checks_that_cannot_be_read_leave_the_rest(self):
        self.says(('statusCheckRollup', 1, '', 'Resource not accessible by personal access token'), prs=[PR])
        self.assertEqual(self.ask('pr')['pr']['checks']['state'], 'unknown')

    def test_when_github_cannot_be_asked(self):
        for code, err, why in ((4, 'To get started with GitHub CLI, please run: gh auth login', 'signed_out'), (1, 'HTTP 404: secret detail', 'not_found'),
                               (1, 'dial tcp: no route', 'error')):
            self.says(('state=open', code, '', err))
            r = self.ask('pr')
            self.assertEqual((r['gh'], r['pr'], r['pushed']), (why, None, 'no'))
            self.assertNotIn('secret detail', json.dumps(r))
        self.sb._gh_exe = lambda: None
        self.assertEqual(self.ask('pr')['gh'], 'missing')

    def test_no_question_goes_out_for_the_main_branch_or_another_host(self):
        self.says()
        self.git('checkout', '-q', 'main')
        self.assertTrue(self.ask('pr')['default'])
        self.git('checkout', '-q', 'feat/cart')
        self.git('remote', 'set-url', 'origin', 'https://git.example.com/acme/shop.git')
        self.assertIsNone(self.ask('pr')['github'])
        self.assertEqual(self.asked(), [])

    def test_addresses(self):
        for url in ('https://github.com/acme/shop', 'https://x:y' + '@github.com/acme/shop.git', 'git@github.com:acme/shop.git', 'ssh://git@github.com/acme/shop.git',
                    'ssh://git@ssh.github.com:443/acme/shop.git', 'https://github.com/acme/shop/'):
            self.assertEqual(self.sb.github_repo(url), 'acme/shop', url)
        for url in ('https://evilgithub.com/acme/shop', 'https://github.com.evil.example/acme/shop', 'https://evil.example/github.com/acme/shop',
                    'ext::sh -c x', '/tmp/github.com/acme/shop', 'git@github.com:-x/shop', 'https://github.com/acme', None):
            self.assertIsNone(self.sb.github_repo(url), url)

    def open(self, ok=True, **kw):
        return self.ask('pr_open', ok=ok, **dict({'title': 'Cart total', 'body': 'Why'}, **dict(self.seen(), **kw)))

    def seen(self):
        return {'github': 'acme/shop', 'from': 'acme/shop:feat/cart', 'branch': 'feat/cart', 'base': 'main', 'head': self.git('rev-parse', 'HEAD'),
                'account': 'octocat'}

    def ready(self, *first, prs=(), **kw):
        self.says(*first, self.made(), prs=prs, *[('git/ref/heads/', 0, {'object': {'sha': kw.get('sent') or self.git('rev-parse', 'HEAD')}})])

    def made(self, of='acme/shop'):
        return ('graphql', 0, {'data': {'createPullRequest': {'pullRequest': {
            'number': 8, 'url': 'https://github.com/acme/shop/pull/8', 'title': 'Cart total', 'isDraft': True, 'baseRefName': 'main',
            'headRepository': {'nameWithOwner': of}}}}})

    def posted(self):
        return [a for a in self.asked() if 'graphql' in a[0]]

    def test_the_form_says_where_it_goes_and_in_whose_name(self):
        self.ready()
        r = self.ask('pr')
        self.assertEqual({k: r[k] for k in self.seen()}, self.seen())
        self.assertEqual((r['pushed'], r['outside']), ('yes', False))
        for part in ('acme/shop', 'feat/cart', 'octocat'):
            self.assertIn(part, r['confirm'])
        self.assertTrue(self.open(**{k: r[k] for k in self.seen()})['opened'])
        self.git('remote', 'add', 'upstream', 'https://github.com/bigco/shop.git')
        r = self.ask('pr')
        self.assertEqual((r['github'], r['from'], r['outside']), ('bigco/shop', 'acme/shop:feat/cart', True))
        for part in ('bigco/shop', 'acme/shop', 'feat/cart', 'octocat'):
            self.assertIn(part, r['confirm'])

    def test_a_press_opens_only_what_the_person_was_shown(self):
        seen = self.seen()
        def another_repo():
            self.git('remote', 'add', 'mine', 'https://github.com/bigco/shop.git')
            self.git('config', 'remote.mine.gh-resolved', 'base')
        def another_source():
            self.git('remote', 'rm', 'mine')
            self.git('remote', 'set-url', 'origin', 'https://github.com/acme/shop2.git')
        def another_branch():
            self.git('remote', 'set-url', 'origin', 'https://github.com/acme/shop.git')
            self.git('checkout', '-q', '-b', 'other')
        def another_commit():
            self.git('checkout', '-q', 'feat/cart')
            self.git('commit', '-q', '--allow-empty', '-m', 'More')
        for change, word in ((another_repo, 'bigco/shop'), (another_source, 'acme/shop2'), (another_branch, 'other'), (another_commit, 'commit')):
            change()
            self.ready()
            r = self.open(**seen)
            self.assertEqual((r['opened'], r['need']), (False, 'look'), change.__name__)
            self.assertIn(word, r['text'])
            self.assertEqual(self.posted(), [], change.__name__)
        self.ready(('github.com user', 0, {'login': 'someone-else'}))
        r = self.open()
        self.assertEqual(r['need'], 'look')
        self.assertIn('someone-else', r['text'])
        self.assertEqual(self.posted(), [])

    def test_what_the_person_saw_is_required(self):
        self.ready()
        for k in self.seen():
            for v in (None, '', 5):
                self.open(ok=False, **{k: v})
        self.assertEqual(self.asked(), [])

    def test_older_commits_go_only_when_they_are_the_ones_shown(self):
        self.ready(sent='e' * 40)
        r = self.ask('pr')
        self.assertEqual((r['pushed'], r['sent']), ('behind', 'e' * 40))
        self.assertEqual(self.open(partial=True, sent='d' * 40)['need'], 'look')
        self.assertEqual(self.open(partial=True)['need'], 'look')
        self.assertEqual(self.posted(), [])
        self.assertTrue(self.open(partial=True, sent='e' * 40)['opened'])

    def test_personal_includeif_gitdir_marks_pr_unsure(self):
        self.ready()
        gcfg = Path(self.sb.user_home()) / '.gitconfig'
        had = gcfg.read_text(encoding='utf-8') if gcfg.exists() else None
        gcfg.write_text('[includeIf "gitdir:~/work/"]\n\tpath = ~/.gitconfig-work\n', encoding='utf-8')
        try:
            r = self.ask('pr')
            self.assertEqual(r['gh'], 'unsure')
            self.assertIn('includeIf', r['error'])
            rules = gcfg.with_name('personal-rules')
            rules.write_text(gcfg.read_text())
            gcfg.write_text('[include]\n\tpath = personal-rules\n')
            self.assertEqual(self.ask('pr')['gh'], 'unsure')
            self.assertEqual(self.open()['need'], 'look')
            self.assertEqual(self.posted(), [])
        finally:
            if had is None:
                gcfg.unlink(missing_ok=True)
            else:
                gcfg.write_text(had, encoding='utf-8')

    def test_looking_again_needs_no_folder(self):
        self.says(('pr view', 0, dict(PR, state='MERGED', statusCheckRollup=[])))
        self.sb._checkout = self.sb._git_exe = lambda *a: self.fail('the folder was opened')
        r = self.ask('pr_again', github='acme/shop', number=7)
        self.assertEqual((r['gh'], r['pr']['state'], r['pr']['number']), ('ok', 'merged', 7))
        for bad in ({'github': 'acme', 'number': 7}, {'github': '-x/y', 'number': 7}, {'github': 'acme/shop', 'number': '7'}):
            self.ask('pr_again', ok=False, **bad)

    def test_opening_one(self):
        head = self.git('rev-parse', 'HEAD')
        self.says(self.made(), ('git/ref/heads/feat/cart', 0, {'object': {'sha': head}}))
        before = self.frozen()
        r = self.open(draft=True)
        self.assertEqual((r['opened'], r['pr']['number'], r['pr']['draft'], r['pr']['base']), (True, 8, True, 'main'))
        self.assertEqual(self.frozen(), before)
        self.assertEqual(json.loads(self.asked()[-1][1])['variables']['input'], {
            'repositoryId': 'ID acme/shop', 'headRepositoryId': 'ID acme/shop', 'title': 'Cart total', 'body': 'Why', 'baseRefName': 'main',
            'headRefName': 'feat/cart', 'draft': True})

    def test_an_owner_with_both_repositories(self):
        self.git('remote', 'add', 'upstream', 'https://github.com/acme/shop-main.git')
        other = dict(PR, number=3, headRepository={'name': 'shop-main'})  # the same branch name there: other work
        self.ready(prs=[other])
        r = self.ask('pr')
        self.assertEqual((r['pr'], r['github'], r['from'], r['outside']), (None, 'acme/shop-main', 'acme/shop:feat/cart', False))
        self.assertIn('of acme/shop,', r['confirm'])
        self.assertTrue(self.open(**{k: r[k] for k in self.seen()})['opened'])
        sent = json.loads(self.posted()[0][1])['variables']['input']
        self.assertEqual((sent['repositoryId'], sent['headRepositoryId'], sent['headRefName']), ('ID acme/shop-main', 'ID acme/shop', 'acme:feat/cart'))
        self.ready(prs=[other, dict(PR, number=4)])
        self.assertEqual(self.ask('pr')['pr']['number'], 4)
        self.ready(self.made(of='acme/shop-main'))
        self.assertIn('not from acme/shop', self.open(ok=False, github='acme/shop-main')['error'])

    def test_a_renamed_repository_goes_by_its_name_now(self):
        moved = {'full_name': 'bigco/store', 'node_id': 'ID moved', 'default_branch': 'trunk'}
        self.says(('git/ref/heads/', 0, {'object': {'sha': self.git('rev-parse', 'HEAD')}}), self.made(of='bigco/store'), ('repos/acme/shop', 0, moved))
        r = self.ask('pr')
        self.assertEqual((r['github'], r['from'], r['base']), ('bigco/store', 'bigco/store:feat/cart', 'trunk'))
        self.assertIn('bigco/store', r['confirm'])
        self.assertNotIn('acme', r['confirm'])
        self.assertEqual(self.open()['need'], 'look', 'shown before it was renamed')
        self.assertEqual(self.posted(), [])
        self.assertTrue(self.open(**{k: r[k] for k in self.seen()})['opened'])

    def test_no_button_when_it_is_not_certain(self):
        config = self.top / '.git' / 'config'
        was = config.read_text()
        for more, word in (('[include]\n\tpath = //host.example/share/x\n', 'include another file'), ('[remote "origin"]\n\tpush = HEAD:refs/heads/x\n', 'push goes'),
                           ('[remote "origin"]\n\turl = https://github.com/bigco/shop.git\n', 'more than one address')):
            config.write_text(was + more)
            self.ready()
            r = self.ask('pr')
            self.assertEqual((r['gh'], r['pr']), ('unsure', None), more)
            self.assertIn(word, r['error'])
            self.assertNotIn('confirm', r)
            self.assertEqual(self.open()['need'], 'look')
            self.assertEqual(self.asked(), [])
            self.assertTrue(self.ask()['repo'], 'its changes are shown all the same')
        config.write_text(was)
        for name in ('feat/ca\u202ert', 'feat/ca\u200brt'):
            self.git('checkout', '-q', '-b', name)
            self.assertEqual(self.ask('pr')['gh'], 'unsure')
            self.open(ok=False, base=name)
        self.git('checkout', '-q', '--detach')
        self.assertIn('branch', self.ask('pr')['error'])
        self.git('checkout', '-q', '--orphan', 'fresh')
        self.assertIn('no commit', self.ask('pr')['error'])

    def unsure(self, word):
        """No button, with the reason, and a press posts nothing."""
        r = self.ask('pr')
        self.assertEqual((r['gh'], r['pr'], r['github']), ('unsure', None, None), word)
        self.assertIn(word, r['error'])
        self.assertNotIn('confirm', r)
        self.assertEqual(self.open()['need'], 'look')
        self.assertEqual(self.posted(), [])

    def test_a_remote_that_is_an_address(self):
        fork, theirs = 'https://someone:hunter2' + '@github.com/bigco/shop.git', dict(PR, number=12, headRepositoryOwner={'login': 'bigco'})
        for keys in (('branch.feat/cart.remote', 'branch.feat/cart.pushRemote'), ('remote.pushDefault',), ('branch.feat/cart.remote',)):
            for k in keys:
                self.git('config', k, fork)
            self.git('config', 'branch.feat/cart.merge', 'refs/heads/feat/cart')
            self.ready(prs=[theirs])
            r = self.ask('pr')
            self.assertEqual((r['github'], r['from'], (r['pr'] or {}).get('number')), ('acme/shop', 'bigco/shop:feat/cart', 12), keys)
            r = self.open(**{'from': 'bigco/shop:feat/cart'})
            self.assertEqual((r.get('existed'), self.posted()), (True, []))
            self.ready()
            self.assertIn('acme/shop from the branch feat/cart of bigco/shop,', self.ask('pr')['confirm'])
            self.assertEqual(self.open()['need'], 'look')
            for k in keys:
                self.git('config', '--unset', k)
        # the main branch of a fork, as `gh pr checkout` names it here
        self.git('checkout', '-q', '-b', 'bigco/main')
        for k, v in (('remote', fork), ('pushRemote', fork), ('merge', 'refs/heads/main')):
            self.git('config', 'branch.bigco/main.' + k, v)
        self.ready()
        self.assertEqual(self.ask('pr')['from'], 'bigco/shop:main')

    def test_an_address_goes_where_git_sends_it(self):
        self.git('config', 'branch.feat/cart.remote', 'https://x:hunter2' + '@github.com/bigco/shop.git')
        self.git('config', 'branch.feat/cart.merge', 'refs/heads/feat/cart')
        self.git('config', 'url.https://github.com/acme/shop2.git.insteadOf', 'https://github.com/bigco/shop.git')
        self.ready()
        self.assertEqual(self.ask('pr')['from'], 'bigco/shop:feat/cart', 'that rule is for the address without a sign-in')
        self.git('config', 'url.https://github.com/acme/shop2.git.insteadOf', 'https://x:hunter2' + '@github.com/bigco/shop.git')
        self.assertEqual(self.ask('pr')['from'], 'acme/shop2:feat/cart')

    def test_a_remote_that_is_not_there(self):
        for k, v in (('remote.pushDefault', 'bob'), ('branch.feat/cart.pushRemote', '/srv/shop.git'), ('branch.feat/cart.remote', 'https://git.example.com/a/b.git')):
            self.git('config', k, v)
            self.ready()
            self.unsure('remote')
            self.git('config', '--unset', k)
        self.git('config', 'branch.feat/cart.remote', 'origin')
        self.git('config', 'branch.feat/cart.merge', 'refs/pull/12/head')
        self.unsure('another pull request')

    def test_several_remotes_and_nothing_that_says_which(self):
        self.git('remote', 'rename', 'origin', 'bob')
        self.ready()
        self.assertEqual(self.ask('pr')['github'], 'acme/shop', 'the only one')
        self.git('remote', 'add', 'alice', 'https://github.com/bigco/shop.git')
        self.unsure('several remotes')
        self.git('config', 'branch.feat/cart.remote', 'bob')
        self.unsure('acme/shop, bigco/shop')
        self.git('config', 'remote.alice.gh-resolved', 'base')
        self.assertEqual((self.ask('pr')['github'], self.ask('pr')['from']), ('bigco/shop', 'acme/shop:feat/cart'))
        self.git('config', 'remote.bob.gh-resolved', 'base')
        self.unsure('more than one')
        self.git('config', '--unset', 'remote.alice.gh-resolved')
        self.git('config', 'remote.bob.gh-resolved', 'acme/shop-main')  # as gh writes a repository that is no remote here
        self.assertEqual(self.ask('pr')['github'], 'acme/shop-main')

    def test_a_fork_with_nothing_that_says_where_its_work_goes(self):
        fork = ('repos/acme/shop', 0, {'full_name': 'acme/shop', 'node_id': 'ID', 'default_branch': 'main', 'fork': True})
        head = ('git/ref/heads/', 0, {'object': {'sha': self.git('rev-parse', 'HEAD')}})
        self.says(head, self.made(), fork)
        self.unsure('fork')
        self.git('config', 'remote.origin.gh-resolved', 'base')
        self.assertIn('confirm', self.ask('pr'))

    def test_an_open_one_behind_many_others(self):
        many = [dict(PR, number=n, headRepositoryOwner={'login': f'someone{n}'}) for n in range(100, 140)]
        self.ready(prs=[PR, *many])
        self.assertEqual(self.ask('pr')['pr']['number'], 7)
        r = self.open(base='other')
        self.assertEqual((r.get('existed'), self.posted()), (True, []))
        full = [dict(PR, number=n, headRepository={'name': 'shop-main'}) for n in range(100, 201)]  # the same owner's other repository
        self.ready(prs=full)
        self.unsure('too many')
        self.ready(('state=open', 0, {'message': 'odd'}))
        self.assertNotIn('confirm', self.ask('pr'))

    def test_the_last_question_before_a_press_posts_is_whether_one_is_open(self):
        self.ready()
        self.assertTrue(self.open()['opened'])
        asked = [' '.join(a[0]) for a in self.asked()]
        self.assertIn('graphql', asked[-1])
        self.assertIn('head=acme%3Afeat%2Fcart&state=open', asked[-2])

    def test_the_sign_in_in_an_address_is_never_written_or_passed_on(self):
        for k, v in (('branch.feat/cart.pushRemote', 'https://hunter2' + '@github.com/acme/shop.git'), ('remote.odd.url', 'https://x:hunter2/y' + '@git.example.com/a'),
                     ('remote.more.url', 'https://git.example.com/a?key=hunter2'), ('http.extraHeader', 'Authorization: hunter2'),
                     ('url.https://u:hunter2' + '@github.com/.insteadOf', 'gh:')):
            self.git('config', k, v)
        self.git('config', 'remote.origin.gh-resolved', 'base')
        real, seen = self.sb._run_capped, []

        def run(argv, cwd, env, *a, **k):
            own = Path(env['GIT_DIR'])
            for p in own.rglob('*') if own.is_dir() else ():
                if p.is_file():
                    seen.append(p.name)
                    self.assertNotIn(b'hunter2', p.read_bytes(), p.name)
            self.assertNotIn('hunter2', ' '.join(argv))
            return real(argv, cwd, env, *a, **k)
        self.sb._run_capped = run
        self.ready()
        self.assertEqual(self.ask('pr')['from'], 'acme/shop:feat/cart')
        self.assertIn('config', seen)

    def test_an_open_one_is_given_back_and_not_made_twice(self):
        self.says(prs=[PR])
        r = self.open()
        self.assertEqual((r['existed'], r['pr']['number']), (True, 7))
        self.assertFalse(self.posted())

    def test_a_branch_that_was_not_pushed_is_the_chats_to_push(self):
        self.says(('git/ref/heads', 1, '', 'gh: Not Found (HTTP 404)'))
        r = self.open()
        self.assertEqual((r['opened'], r['need'], r['pushed']), (False, 'push', 'no'))
        self.says(('git/ref/heads', 0, {'object': {'sha': 'e' * 40}}))
        self.assertEqual(self.open()['pushed'], 'behind')
        self.assertFalse(self.posted())

    def test_refusals(self):
        self.says()
        for bad in ({'title': ''}, {'title': 'a\nb'}, {'title': 'x' * 300}, {'body': 5}, {'base': '-x'}):
            self.open(ok=False, **bad)
        self.assertEqual(self.asked(), [])
        self.git('checkout', '-q', 'main')
        self.assertIn('branch of its own', self.open(ok=False, branch='main', **{'from': 'acme/shop:main'})['error'])


if __name__ == '__main__':
    unittest.main()
