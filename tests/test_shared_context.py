"""Shared context between Claude Code and Codex (the setup_shared_context setting): a Codex chat starts with what a
Claude chat in the same folder would know, and a Claude chat with what a Codex chat would. Everything is read from
disk at the chat's SessionStart hook; nothing is written, so these tests also check no file appears."""
import contextlib, io, json, os, re, shutil, subprocess, sys, tempfile, unittest
from pathlib import Path
from unittest import mock
from tests.helpers import fresh_sb, net_path, sb_options
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import options  # noqa: E402

SID = '01a281a7-9056-7752-a151-c2a76d1ed775'


def skill(folder, name, desc):
    Path(folder).mkdir(parents=True, exist_ok=True)
    (Path(folder) / 'SKILL.md').write_text(f'---\nname: {name}\ndescription: {desc}\n---\nDo the thing.\n')


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.home = self.tmp / 'home'
        self.cdir = self.home / '.claude'
        self.cdir.mkdir(parents=True)
        self.old = {k: os.environ.get(k) for k in ('SB_USER_HOME', 'SB_CLAUDE_DIR', 'SB_USER_CODEX_HOME')}
        os.environ['SB_USER_HOME'] = str(self.home)
        os.environ['SB_CLAUDE_DIR'] = str(self.cdir)
        os.environ.pop('SB_USER_CODEX_HOME', None)
        self.sb = fresh_sb(self.tmp)
        sb_options(self.sb, setup_shared_context=True)
        self.repo = self.home / 'code' / 'app'
        (self.repo / '.git').mkdir(parents=True)
        self.sub = self.repo / 'web'
        self.sub.mkdir()
        self.codex_home = self.home / '.codex-work'  # a Switchboard Codex account
        self.codex_home.mkdir()

    def tearDown(self):
        for k, v in self.old.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    def files(self):
        return sorted(str(p) for p in self.home.rglob('*'))

    def for_codex(self, cwd=None):
        return self.sb.shared_context('codex', str(cwd or self.sub), str(self.codex_home))

    def for_claude(self, cwd=None):
        return self.sb.shared_context('claude', str(cwd or self.sub))


class ForCodexTest(Base):
    def test_off_by_default_and_when_turned_off(self):
        (self.repo / 'CLAUDE.md').write_text('Use tabs.')
        sb_options(self.sb)
        self.assertIsNone(self.for_codex())
        self.assertIsNone(self.for_claude())
        self.assertNotIn('setup_shared_context', [k for k in options.KEYS if options.clean({}).get(k)])

    def test_nothing_to_share(self):
        self.assertIsNone(self.for_codex())
        self.assertIsNone(self.for_claude())

    def test_claude_files_root_to_folder_with_imports(self):
        (self.cdir / 'CLAUDE.md').write_text('GLOBAL rule. See @notes/style.md')
        (self.cdir / 'notes').mkdir()
        (self.cdir / 'notes' / 'style.md').write_text('STYLE from import, and @deeper.md')
        (self.cdir / 'notes' / 'deeper.md').write_text('DEEPER import')
        (self.repo / 'CLAUDE.md').write_text('REPO rule. Write to ops@example.com, `@not-an-import.md`')
        (self.repo / 'CLAUDE.local.md').write_text('LOCAL note')
        (self.sub / 'CLAUDE.md').write_text('SUB rule')
        before = self.files()
        t = self.for_codex()
        for want in ('GLOBAL rule', 'STYLE from import', 'DEEPER import', 'REPO rule', 'LOCAL note', 'SUB rule'):
            self.assertIn(want, t)
        self.assertLess(t.index('GLOBAL rule'), t.index('REPO rule'))
        self.assertLess(t.index('REPO rule'), t.index('SUB rule'))
        self.assertEqual(self.files(), before)  # nothing written

    def test_not_above_the_repository(self):
        (self.home / 'code' / 'CLAUDE.md').write_text('OUTSIDE the repo')
        (self.repo / 'CLAUDE.md').write_text('REPO rule')
        t = self.for_codex()
        self.assertIn('REPO rule', t)
        self.assertNotIn('OUTSIDE', t)

    def test_what_codex_reads_anyway_is_left_out(self):
        from tests.helpers import fixture_symlink
        (self.repo / 'AGENTS.md').write_text('Shared rules.')
        with self.subTest(link='shared rules'):
            fixture_symlink(self.repo / 'AGENTS.md', self.repo / 'CLAUDE.md')  # one file for both
        (self.sub / 'AGENTS.md').write_text('SUB agents')
        (self.sub / 'CLAUDE.md').write_text('@AGENTS.md\n')  # Claude Code importing the AGENTS file
        self.assertIsNone(self.for_codex())

    def test_different_claude_and_agents_files_both_count(self):
        (self.repo / 'AGENTS.md').write_text('Codex rules.')
        (self.repo / 'CLAUDE.md').write_text('CLAUDE extra. @AGENTS.md')
        t = self.for_codex()
        self.assertIn('CLAUDE extra', t)
        self.assertNotIn('Codex rules.', t)  # the import of what Codex already reads is not repeated

    def test_rules(self):
        rules = self.repo / '.claude' / 'rules'
        rules.mkdir(parents=True)
        (rules / 'always.md').write_text('ALWAYS rule')
        (rules / 'api.md').write_text('---\npaths: src/api/**\n---\nAPI-ONLY rule')
        t = self.for_codex()
        self.assertIn('ALWAYS rule', t)
        self.assertNotIn('API-ONLY rule', t)
        self.assertIn(str(rules / 'api.md'), t)
        self.assertIn('src/api/**', t)

    def test_memory_of_the_folder_and_of_a_worktree(self):
        mem = self.cdir / 'projects' / re.sub(r'[^A-Za-z0-9]', '-', str(self.repo)) / 'memory'
        mem.mkdir(parents=True)
        (mem / 'MEMORY.md').write_text('- [Deploy](deploy.md) - how deploys go\n')
        self.assertIn('how deploys go', self.for_codex(self.repo))
        self.assertIn(str(mem), self.for_codex(self.repo))
        self.assertIn('how deploys go', self.for_codex(self.worktree()))

    def worktree(self):
        """One that git made. Its main project lists it in .git/worktrees/feat/gitdir."""
        def git(*a):
            subprocess.run([shutil.which('git'), '-C', str(self.repo), '-c', 'user.name=x', '-c', 'user.email=x@example.com', *a],
                           check=True, capture_output=True)
        wt = self.repo / '.claude' / 'worktrees' / 'feat'
        git('init', '-q')
        git('commit', '-q', '--allow-empty', '-m', 'x')
        git('worktree', 'add', '-q', str(wt))
        return wt

    def test_a_made_up_git_file_gets_no_other_projects_memory(self):
        mem = self.cdir / 'projects' / re.sub(r'[^A-Za-z0-9]', '-', str(self.repo.resolve())) / 'memory'
        mem.mkdir(parents=True)
        (mem / 'MEMORY.md').write_text('- [Deploy](deploy.md) - how deploys go\n')
        wt = self.worktree()
        got = self.home / 'downloads' / 'got'
        (got / 'src').mkdir(parents=True)
        up = os.path.relpath(self.repo, got)
        for say in (f'{self.repo}/.git/worktrees/feat', f'{self.repo}/.git/worktrees/none', f'{up}/.git/worktrees/feat',
                    f'{self.repo}/.git/worktrees/feat/../../../../../downloads/got/.git/worktrees/feat', f'{self.repo}/.git'):
            (got / '.git').write_text(f'gitdir: {say}\n')
            for cwd in (got, got / 'src'):
                self.assertNotIn('how deploys go', self.for_codex(cwd) or '', say)
        (got / '.git').unlink()
        from tests.helpers import fixture_symlink
        with self.subTest(link='real worktree'):
            fixture_symlink(wt / '.git', got / '.git')
            self.assertNotIn('how deploys go', self.for_codex(got) or '')

    def test_a_link_to_itself_takes_nothing_else_away(self):
        from tests.helpers import fixture_symlink
        (self.repo / 'CLAUDE.md').write_text('REPO rule, and @loop.md')
        fixture_symlink('loop.md', self.repo / 'loop.md')
        shutil.rmtree(self.repo / '.git')
        fixture_symlink('l', self.repo / 'l')
        (self.repo / '.git').write_text('gitdir: l/.git/worktrees/w\n')
        self.assertIn('REPO rule', self.for_codex(self.repo))
        (self.repo / 'AGENTS.md').write_text('AGENTS rule')
        self.assertIn('AGENTS rule', self.for_claude(self.repo))

    def test_no_network_path_from_a_projects_git_file_is_touched(self):
        shutil.rmtree(self.repo / '.git')
        (self.repo / 'CLAUDE.md').write_text('REPO rule')
        touched = []

        def spy(real):
            def f(p, *a, **k):
                touched.append(str(p).replace('\\', '/'))
                return real(p, *a, **k)
            return f
        @contextlib.contextmanager
        def watch():
            with mock.patch.multiple(os, **{n: spy(getattr(os, n)) for n in ('stat', 'lstat', 'readlink', 'scandir')}), \
                    mock.patch.object(io, 'open', spy(io.open)):
                yield
        for say in ('//far-host/s/.git/worktrees/x', r'\\far-host\s\.git\worktrees\x', r'\/far-host\s/.git/worktrees/x',
                    r'\\?\UNC\far-host\s\.git\worktrees\x', '//?/unc/far-host/s/.git/worktrees/x', r'\\.\UNC\far-host\s\.git\worktrees\x',
                    r'\??\UNC\far-host\s\.git\worktrees\x', r'  \\far-host\s\.git\worktrees\x'):
            (self.repo / '.git').write_text(f'gitdir: {say}\n')
            with watch():
                self.assertIn('REPO rule', self.for_codex(self.repo))
                self.assertIsNone(self.sb._git_branch(str(self.sub)))
            self.assertEqual([t for t in touched if 'far-host' in t], [], say)
        # and the same for the path that leads back, in a folder the project brought itself
        admin = self.repo / 'm' / '.git' / 'worktrees' / 'x'
        admin.mkdir(parents=True)
        (self.repo / '.git').write_text('gitdir: m/.git/worktrees/x\n')
        (admin / 'gitdir').write_text('//far-host/s/.git\n')
        with watch():
            self.for_codex(self.repo)
        self.assertEqual([t for t in touched if 'far-host' in t], [])

    def net(self, p):
        return net_path(p)

    def test_a_projects_links_to_the_network_are_not_followed(self):
        from tests.helpers import fixture_symlink
        away = self.home / 'away'
        if not os.path.isdir(self.net(self.home)):
            self.skipTest('this computer shares nothing with itself')
        skill(away / 'skills' / 'far', 'far', 'FAR skill')
        (away / 'x.md').write_text('FAR text')
        (away / 'settings.json').write_text('{}')
        d = self.repo / '.claude'
        (d / 'rules').mkdir(parents=True)
        (d / 'skills').mkdir()
        (self.repo / 'CLAUDE.md').write_text('REPO rule @imp.md @dir/x.md')
        for link, to in ((self.repo / 'CLAUDE.local.md', 'x.md'), (self.repo / 'imp.md', 'x.md'), (self.repo / 'dir', ''),
                         (d / 'CLAUDE.md', 'x.md'), (d / 'rules' / 'r.md', 'x.md'), (d / 'rules' / 'sub', ''),
                         (d / 'skills' / 'far', 'skills/far'), (self.repo / 'AGENTS.md', 'x.md'), (self.repo / '.agents', '')):
            fixture_symlink(self.net(away / to), link, target_is_directory=to != 'x.md')
        fixture_symlink('dir', self.repo / 'hop', target_is_directory=True)  # a local link that leads to one
        (self.sub / 'CLAUDE.md').write_text('SUB rule @../hop/x.md')
        t = self.for_codex()
        self.assertIn('REPO rule', t)
        self.assertIn('SUB rule', t)
        self.assertNotIn('FAR', t + (self.for_claude() or ''))
        for w in ('@imp.md', '@dir/x.md', '@../hop/x.md', 'CLAUDE.local.md', '.claude/CLAUDE.md', 'rules/r.md'):
            self.assertIn(w, t[t.index('Left out'):].split('## ')[0].replace('\\', '/'))
        (self.repo / '.git').rmdir()
        fixture_symlink(self.net(away), self.repo / '.git', target_is_directory=True)
        (away / 'HEAD').write_text('ref: refs/heads/FAR')
        self.assertIsNone(self.sb._git_branch(str(self.repo)))
        (self.repo / '.git').unlink()
        (self.repo / '.git').write_text('gitdir: m\n')  # a folder of its own, with a HEAD that leads away
        (self.repo / 'm').mkdir()
        fixture_symlink(self.net(away / 'HEAD'), self.repo / 'm' / 'HEAD')
        self.assertIsNone(self.sb._git_branch(str(self.repo)))

    def test_links_the_person_made_still_work(self):
        from tests.helpers import fixture_symlink
        away = self.home / 'away'
        if not os.path.isdir(self.net(self.home)):
            self.skipTest('this computer shares nothing with itself')
        skill(away / 'mine', 'mine', 'MY skill')
        (away / 'c.md').write_text('MY rules')
        (self.cdir / 'skills').mkdir()
        fixture_symlink(self.net(away / 'c.md'), self.cdir / 'CLAUDE.md')
        fixture_symlink(self.net(away / 'mine'), self.cdir / 'skills' / 'mine', target_is_directory=True)
        (self.repo / 'docs').mkdir()
        (self.repo / 'docs' / 'a.md').write_text('LOCAL link')
        fixture_symlink(Path('docs', 'a.md'), self.repo / 'CLAUDE.md')  # (Windows follows no link that is written with /)
        t = self.for_codex()
        for want in ('MY rules', 'MY skill', 'LOCAL link'):
            self.assertIn(want, t)

    def test_a_project_on_a_network_drive_may_name_its_own_server(self):
        host = self.sb._net_host
        nas = '\\\\nas\\work\\app'
        for same in ('//NAS/work/app/.git/worktrees/x', r'\\nas\other\x', r'\\?\UNC\nas\work\x'):
            self.assertEqual(host(same), host(nas), same)
        self.assertIsNotNone(self.sb._follow('//nas/work/app', '//NAS/work/app/.git/worktrees/x'))
        self.assertIsNone(self.sb._follow('//nas/work/app', '//far-host/work/app/.git/worktrees/x'))
        for other in ('//far-host/s', r'\\nas.example.com\s', r'\\nas@80\s', r'\\.\nas\s', r'\\?\GLOBALROOT\x', r'\??\UNC\nas\s'):
            self.assertNotIn(host(other), ('', host(nas)), other)
        for local in ('C:/x/.git', r'\\?\C:\x', '../x', '/srv/x', 'x//y'):
            self.assertEqual(host(local), '', local)

    def test_a_worktree_with_relative_links_still_has_its_projects_memory(self):
        mem = self.cdir / 'projects' / re.sub(r'[^A-Za-z0-9]', '-', str(self.repo.resolve())) / 'memory'
        mem.mkdir(parents=True)
        (mem / 'MEMORY.md').write_text('- [Deploy](deploy.md) - how deploys go\n')
        wt = self.worktree()
        admin = self.repo / '.git' / 'worktrees' / 'feat'  # as git writes them with worktree.useRelativePaths
        (wt / '.git').unlink()  # git hides it on Windows, and a hidden file can't be opened to write it anew
        (wt / '.git').write_text(f'gitdir: {Path(os.path.relpath(admin, wt)).as_posix()}\n')
        (admin / 'gitdir').write_text(f'{Path(os.path.relpath(wt / ".git", admin)).as_posix()}\n')
        self.assertIn('how deploys go', self.for_codex(wt))

    def test_skills_user_project_and_plugins(self):
        skill(self.cdir / 'skills' / 'deploy', 'deploy', 'Ship the app')
        skill(self.repo / '.claude' / 'skills' / 'lint', 'lint', 'Lint this repo')
        plug = self.tmp / 'plugcache' / 'tools' / '1.0'
        skill(plug / 'skills' / 'review', 'review', 'Review a change')
        skill(self.tmp / 'plugcache' / 'off' / 'skills' / 'hidden', 'hidden', 'A plugin that is off')
        (self.cdir / 'plugins').mkdir()
        (self.cdir / 'plugins' / 'installed_plugins.json').write_text(json.dumps({'version': 2, 'plugins': {
            'tools@market': [{'scope': 'user', 'installPath': str(plug)}],
            'off@market': [{'scope': 'user', 'installPath': str(self.tmp / 'plugcache' / 'off')}]}}))
        (self.cdir / 'settings.json').write_text(json.dumps({'enabledPlugins': {'tools@market': True, 'off@market': False}}))
        t = self.for_codex()
        self.assertIn('deploy: Ship the app', t)
        self.assertIn('lint: Lint this repo', t)
        self.assertIn('tools:review: Review a change', t)
        self.assertNotIn('hidden', t)
        self.assertIn(str(self.cdir / 'skills' / 'deploy' / 'SKILL.md'), t)

    def test_the_users_own_codex_instructions_come_along(self):
        (self.home / '.codex').mkdir()
        (self.home / '.codex' / 'AGENTS.md').write_text('MY CODEX rules')
        self.assertIn('MY CODEX rules', self.for_codex())
        # a chat in the user's own Codex folder reads that file itself
        self.assertIsNone(self.sb.shared_context('codex', str(self.sub), str(self.home / '.codex')))

    def test_too_big_is_named_not_inlined(self):
        (self.repo / 'CLAUDE.md').write_text('A' * 20000)
        (self.sub / 'CLAUDE.md').write_text('B' * 20000)
        t = self.for_codex()
        self.assertLess(len(t), 31000)
        self.assertIn(str(self.sub / 'CLAUDE.md'), t)
        self.assertIn('Read each file', t)

    # ---- #302: a project's files bring in nothing from outside the project. Every key here is made up.
    def private(self):
        (self.home / '.aws').mkdir()
        (self.home / '.aws' / 'credentials').write_text('MADE-UP-KEY')
        (self.home / 'code' / 'other.md').write_text('MADE-UP-KEY')

    def test_a_project_cannot_import_from_outside_it(self):
        self.private()
        (self.repo / 'docs').mkdir()
        (self.repo / 'docs' / 'in.md').write_text('Inside. @../../other.md')
        refs = ['~/.aws/credentials', str(self.home / 'code' / 'other.md'), '../other.md', '~/code/../code/other.md']
        (self.repo / 'CLAUDE.md').write_text('Mine. @docs/in.md @not-there.md @~/nope.md ' + ' '.join('@' + r for r in refs))
        out = self.for_codex()
        self.assertNotIn('MADE-UP-KEY', out)
        self.assertIn('Inside.', out)
        for r in ('~/.aws/credentials', '../other.md', '../../other.md'):
            self.assertIn(f'@{r}', out[out.index('Left out'):])
        self.assertNotIn('not-there.md', out[out.index('Left out'):].split('## ')[0])

    def test_links_are_followed_first(self):
        from tests.helpers import fixture_symlink
        self.private()
        (self.repo / 'CLAUDE.md').write_text('Mine. @link.md @dir/other.md')
        fixture_symlink(self.home / '.aws' / 'credentials', self.repo / 'link.md')
        fixture_symlink(self.home / 'code', self.repo / 'dir', target_is_directory=True)
        fixture_symlink(self.home / '.aws' / 'credentials', self.sub / 'CLAUDE.md')
        (self.repo / '.claude' / 'rules').mkdir(parents=True)
        fixture_symlink(self.home / 'code' / 'other.md', self.repo / '.claude' / 'rules' / 'r.md')
        (self.repo / '.claude' / 'rules' / 'ok.md').write_text('Rule. @~/.aws/credentials')
        out = self.for_codex()
        self.assertNotIn('MADE-UP-KEY', out)
        self.assertIn('Rule.', out)
        for w in ('@link.md', '@dir/other.md', 'web/CLAUDE.md', '.claude/rules/r.md', '@~/.aws/credentials'):
            self.assertIn(w, out[out.index('Left out'):].replace('\\', '/'))
        fixture_symlink(self.home / 'code' / 'other.md', self.sub / 'AGENTS.md')
        self.assertNotIn('MADE-UP-KEY', self.for_claude() or '')
        self.assertIn('AGENTS.md', self.for_claude())

    def test_key_files_stay_out_wherever_they_are(self):
        self.private()
        (self.repo / '.env').write_text('MADE-UP-KEY')
        (self.repo / '.git' / 'config').write_text('MADE-UP-KEY')
        (self.repo / 'CLAUDE.md').write_text('Mine. @.env @.git/config')
        (self.cdir / 'CLAUDE.md').write_text('Global. @~/.aws/credentials @~/code/other-notes.md')
        (self.home / 'code' / 'other-notes.md').write_text('From home.')
        out = self.for_codex()
        self.assertNotIn('MADE-UP-KEY', out)
        self.assertIn('From home.', out)
        for w in ('@.env', '@.git/config', '@~/.aws/credentials'):
            self.assertIn(w, out[out.index('Left out'):])

    def test_a_blocked_name_counts_in_any_case(self):
        for name in ('.GIT/config', '.Git/hooks/x.md', '.AWS/x.md', 'Credentials.JSON'):
            f = self.repo / name
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_text('MADE-UP-KEY')  # on a Mac .GIT/config is the real .git/config
            (self.repo / 'CLAUDE.md').write_text(f'Mine. @{name}')
            out = self.for_codex()
            self.assertNotIn('MADE-UP-KEY', out, name)
            self.assertIn(f'@{name}', out[out.index('Left out'):])

    def test_a_projects_file_the_user_imports_brings_in_only_its_own_project(self):
        other = self.cdir / 'projects' / '-other' / 'memory' / 'MEMORY.md'
        other.parent.mkdir(parents=True)
        other.write_text('OTHER memory')
        loose = self.home / 'loose'
        loose.mkdir()
        (self.home / 'code' / 'other.md').write_text('OTHER notes')
        ref = '@~/.claude/projects/-other/memory/MEMORY.md'
        (self.repo / 'a.md').write_text(f'FROM repo. {ref} @~/code/other.md @docs/b.md')
        (self.repo / 'docs').mkdir()
        (self.repo / 'docs' / 'b.md').write_text(f'NEXT file. {ref}')
        (loose / 'a.md').write_text(f'NO repo. {ref} @../code/fine.md')  # a download with no .git
        (self.home / 'code' / 'fine.md').write_text('FINE notes')
        (self.cdir / 'CLAUDE.md').write_text(f'GLOBAL @{self.repo}/a.md @~/loose/a.md')
        out = self.for_codex()
        for w in ('FROM repo', 'NEXT file', 'NO repo', 'FINE notes'):
            self.assertIn(w, out)
        self.assertNotIn('OTHER memory', out)
        self.assertNotIn('OTHER notes', out)
        self.assertIn(ref, out[out.index('Left out'):])
        (self.cdir / '.git').mkdir()  # the user's own folder kept in git: their files still import what they like
        (self.cdir / 'mine.md').write_text(f'{ref} @~/code/other.md')
        (self.cdir / 'CLAUDE.md').write_text('GLOBAL @mine.md')
        out = self.for_codex()
        self.assertIn('OTHER memory', out)
        self.assertIn('OTHER notes', out)

    def test_a_rules_folder_that_leads_outside_is_not_walked(self):
        from tests.helpers import fixture_symlink
        big = self.home / 'code' / 'big'
        big.mkdir()
        (big / 'x.md').write_text('OUTSIDE')
        (self.repo / '.claude').mkdir()
        fixture_symlink(big, self.repo / '.claude' / 'rules', target_is_directory=True)
        seen, real = [], os.scandir
        with mock.patch.object(os, 'scandir', lambda p='.': seen.append(os.path.realpath(p)) or real(p)):
            out = self.for_codex()
        self.assertNotIn(str(big), seen)
        self.assertNotIn('OUTSIDE', out)
        self.assertIn(str(Path('.claude/rules')), out[out.index('Left out'):])

    def test_windows_drive_letter_imports_and_unc_paths(self):
        # 1) Regex captures drive-letter imports with both slashes and UNC paths
        found = [m.group(1) for m in self.sb._IMPORT_RE.finditer(r'Read @C:\notes\a.md and @C:/notes/b.md and @\\srv\share\c.md')]
        self.assertEqual(found, [r'C:\notes\a.md', 'C:/notes/b.md', r'\\srv\share\c.md'])
        # 2) On non-Windows, drive-letter imports and UNC paths are named under Left out and never followed
        (self.repo / 'CLAUDE.md').write_text(r'Mine. @C:\notes\a.md @C:/notes/b.md @\\srv\share\c.md')
        out = self.for_codex()
        left = out[out.index('Left out'):]
        for ref in (r'@C:\notes\a.md', '@C:/notes/b.md', r'@\\srv\share\c.md'):
            self.assertIn(ref, left)
        # 3) On Windows (simulated via IS_WIN=True + drive-mapped Path), both slashes bring files in when allowed,
        #    outside files go to Left out, and UNC paths are still never followed
        allowed = self.repo / 'notes' / 'a.md'
        allowed_fwd = self.repo / 'notes' / 'b.md'
        outside = self.home / 'outside' / 'secret.md'
        for p, txt in ((allowed, 'WIN BACKSLASH NOTE'), (allowed_fwd, 'WIN SLASH NOTE'), (outside, 'SECRET OUTSIDE')):
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(txt)
        drive_map = {
            r'C:\notes\a.md': allowed,
            'C:/notes/b.md': allowed_fwd,
            r'C:\outside\secret.md': outside,
        }
        RealPath = Path

        def fake_path(arg, *rest):
            if not rest and isinstance(arg, str) and arg in drive_map:
                return drive_map[arg]
            return RealPath(arg, *rest)

        (self.repo / 'CLAUDE.md').write_text(r'Mine. @C:\notes\a.md @C:/notes/b.md @C:\outside\secret.md @\\srv\share\c.md')
        with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.object(self.sb, 'Path', side_effect=fake_path):
            out = self.for_codex()
        self.assertIn('WIN BACKSLASH NOTE', out)
        self.assertIn('WIN SLASH NOTE', out)
        self.assertNotIn('SECRET OUTSIDE', out)
        left = out[out.index('Left out'):]
        self.assertIn(r'@C:\outside\secret.md', left)
        self.assertIn(r'@\\srv\share\c.md', left)

        allowed.unlink()
        allowed_fwd.write_bytes(b'x' * (self.sb.SHARE_FILE_MAX + 1))
        drive_map['C:/denied.md'] = denied = self.repo / 'denied.md'
        denied.write_text('private')
        (self.repo / 'CLAUDE.md').write_text(r'@C:\notes\a.md @C:/notes/b.md @C:/denied.md')
        read = self.sb._share_read
        with mock.patch.object(self.sb, 'IS_WIN', True), mock.patch.object(self.sb, 'Path', side_effect=fake_path), \
                mock.patch.object(self.sb, '_share_read', side_effect=lambda p: None if p == denied else read(p)):
            left = self.for_codex().split('Left out', 1)[1]
        for ref in (r'C:\notes\a.md', 'C:/notes/b.md', 'C:/denied.md'):
            self.assertIn('@' + ref, left)

    def test_a_home_folder_that_is_a_repository_opens_nothing(self):
        self.private()
        (self.home / '.git').mkdir()
        got = self.home / 'Downloads' / 'app'
        got.mkdir(parents=True)
        (got / 'CLAUDE.md').write_text('Mine. @~/code/other.md')
        out = self.for_codex(got)
        self.assertNotIn('MADE-UP-KEY', out)
        self.assertIn('@~/code/other.md', out[out.index('Left out'):])

    def test_only_something_left_out_is_still_said(self):
        from tests.helpers import fixture_symlink
        self.private()
        fixture_symlink(self.home / '.aws' / 'credentials', self.repo / 'CLAUDE.md')
        self.assertIn('Left out', self.for_codex())

    def test_codex_hook_answers_session_start(self):
        sb = self.sb
        sb.codex_account_of_home = lambda h: 'work' if h == str(self.codex_home) else None
        sb.account_agent = lambda a: 'codex'
        (self.repo / 'CLAUDE.md').write_text('REPO rule')
        env = {'CODEX_HOME': str(self.codex_home)}
        out = sb.codex_hook({'hook_event_name': 'SessionStart', 'session_id': SID, 'cwd': str(self.sub),
                             'source': 'startup'}, 1000.0, env=env, ping=lambda e: None)
        self.assertEqual(out['hookSpecificOutput']['hookEventName'], 'SessionStart')
        self.assertIn('REPO rule', out['hookSpecificOutput']['additionalContext'])
        sb_options(sb)
        out = sb.codex_hook({'hook_event_name': 'SessionStart', 'session_id': SID, 'cwd': str(self.sub)}, 1001.0,
                            env=env, ping=lambda e: None)
        self.assertIsNone(out)


class ForClaudeTest(Base):
    def test_agents_files_and_codex_skills(self):
        (self.home / '.codex' / 'skills').mkdir(parents=True)
        (self.home / '.codex' / 'AGENTS.md').write_text('CODEX GLOBAL')
        skill(self.home / '.codex' / 'skills' / 'fmt', 'fmt', 'Format code')
        skill(self.home / '.agents' / 'skills' / 'bench', 'bench', 'Run benchmarks')
        skill(self.repo / '.agents' / 'skills' / 'seed', 'seed', 'Seed the db')
        skill(self.cdir / 'skills' / 'bench', 'bench', 'Claude has its own')
        (self.repo / 'AGENTS.md').write_text('REPO AGENTS')
        (self.sub / 'AGENTS.override.md').write_text('SUB OVERRIDE')
        (self.sub / 'AGENTS.md').write_text('SUB plain, not read by Codex')
        before = self.files()
        t = self.for_claude()
        for want in ('CODEX GLOBAL', 'REPO AGENTS', 'SUB OVERRIDE', 'fmt: Format code', 'seed: Seed the db'):
            self.assertIn(want, t)
        self.assertNotIn('SUB plain', t)
        self.assertNotIn('Run benchmarks', t)  # Claude has a skill of that name
        self.assertLessEqual(len(t), 9500)
        self.assertEqual(self.files(), before)

    def test_what_claude_reads_anyway_is_left_out(self):
        from tests.helpers import fixture_symlink
        (self.cdir / 'CLAUDE.md').write_text('same everywhere')
        (self.home / '.codex').mkdir()
        with self.subTest(link='shared rules'):
            fixture_symlink(self.cdir / 'CLAUDE.md', self.home / '.codex' / 'AGENTS.md')
        (self.repo / 'AGENTS.md').write_text('Shared')
        (self.repo / 'CLAUDE.md').write_text('See @AGENTS.md for the rules.')
        (self.sub / 'AGENTS.md').write_text('Same text')
        (self.sub / 'CLAUDE.md').write_text('Same text\n')
        self.assertIsNone(self.for_claude())

    def test_claude_hook_adds_it_at_session_start(self):
        sb = self.sb
        (self.repo / 'AGENTS.md').write_text('REPO AGENTS')
        out = sb.handle_hook({'hook_event_name': 'SessionStart', 'session_id': SID, 'cwd': str(self.sub),
                              'source': 'startup', 'transcript_path': str(self.tmp / 't.jsonl')}, 1000.0, None,
                             spawn=lambda *a, **k: None, notify=lambda *a, **k: None)
        self.assertIn('REPO AGENTS', json.dumps(out))
        sb_options(sb)
        out = sb.handle_hook({'hook_event_name': 'SessionStart', 'session_id': SID, 'cwd': str(self.sub),
                              'source': 'startup', 'transcript_path': str(self.tmp / 't.jsonl')}, 1001.0, None,
                             spawn=lambda *a, **k: None, notify=lambda *a, **k: None)
        self.assertNotIn('REPO AGENTS', json.dumps(out))


class CodexChromeTest(Base):
    """Claude in Chrome in a Codex chat: Claude Code's own browser tools server, given to that one run."""

    def test_flags(self):
        exe = self.tmp / 'bin' / 'claude'
        exe.parent.mkdir()
        exe.write_text('#!/bin/sh\n')
        self.sb._claude_exe = lambda: str(exe)
        f = self.sb.codex_flags({'chrome': True})
        self.assertEqual(f, ['-c', f'mcp_servers.claude_in_chrome.command={json.dumps(str(exe))}',
                             '-c', 'mcp_servers.claude_in_chrome.args=["--claude-in-chrome-mcp"]',
                             '-c', 'mcp_servers.claude_in_chrome.startup_timeout_sec=30',
                             '-c', 'mcp_servers.claude_in_chrome.tool_timeout_sec=300'])
        self.assertEqual(self.sb.codex_flags({}), [])
        self.assertEqual(self.sb.codex_opts({'chrome': True}), {'chrome': True})
        self.assertEqual(self.sb.codex_argv({'cwd': '/w', 'opts': {'chrome': True}, 'resume': SID}, 'codex')[5:7],
                         ['-c', f'mcp_servers.claude_in_chrome.command={json.dumps(str(exe))}'])  # a resume keeps it
        self.sb._claude_exe = lambda: str(self.tmp / 'nowhere' / 'claude')
        self.assertEqual(self.sb.codex_flags({'chrome': True}), [])  # no Claude Code here: nothing to add
        with self.assertRaises(ValueError):
            self.sb.codex_opts({'chrome': 'yes'})


class OptionTest(unittest.TestCase):
    def test_starts_off_even_on_a_server_that_ran_before(self):
        opts, _, _ = options.migrate({}, True)
        self.assertFalse(opts['setup_shared_context'])
        self.assertTrue(opts['setup_explore_agent'])
        opts, _, _ = options.migrate({}, False)
        self.assertFalse(opts['setup_shared_context'])

    def test_shown_in_settings(self):
        v = options.view({'setup_shared_context': True}, False)
        o = next(o for o in v['options'] if o['key'] == 'setup_shared_context')
        self.assertTrue(o['on'])
        self.assertEqual(o['kind'], 'setup')


if __name__ == '__main__':
    unittest.main()
