"""native/scripts/remote-dir.sh: the check before a build or deploy script empties a folder on another computer. The
"other computer" is a throwaway home folder: a stand-in `ssh` runs the commands there, and rsync goes through it."""
import os, shutil, subprocess, sys, unittest
from pathlib import Path
from tempfile import mkdtemp

ROOT = Path(__file__).resolve().parents[1]
MARK = '.switchboard-build'
BAD = ['', '.', '..', './', '/', '/tmp/x', '~', '~/x', '-x', 'src', 'src/', 'src/.', 'src/..', 'src/../..', 'src//x',
       'src/x/', 'src/x/../..', 'Documents', 'switchboard', 'switchboard-', 'a b', 'src/$(id)', "src/x'y", 'src/x;y', 'src/x\ny']
FAKE_SSH = '''#!/bin/sh
while [ $# -gt 0 ]; do case "$1" in -q) shift ;; -o|-l) shift 2 ;; *) break ;; esac; done
shift
echo "$*" >> "$FAKE_LOG"
cd "$FAKE_HOME" && HOME=$FAKE_HOME exec sh -c "$*"
'''


def tree(root):
    return {str(p.relative_to(root)): p.read_bytes() if p.is_file() else None for p in Path(root).rglob('*')}


@unittest.skipIf(os.name == 'nt', 'the scripts run on macOS and Linux')
class BuildFolderTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(mkdtemp()).resolve()
        self.addCleanup(shutil.rmtree, self.tmp)
        self.home = self.tmp / 'there'
        self.bin = self.tmp / 'bin'
        self.here = self.tmp / 'here'
        for d in (self.home / 'src' / 'other', self.home / 'Documents', self.bin, self.here):
            d.mkdir(parents=True)
        (self.home / 'Documents' / 'thesis.txt').write_text('mine')
        (self.home / 'src' / 'other' / 'main.c').write_text('mine')
        self.tool('ssh', FAKE_SSH)
        self.log = self.tmp / 'log'
        self.log.write_text('')
        self.env = {'PATH': f'{self.bin}:{os.environ["PATH"]}', 'HOME': str(self.here), 'FAKE_HOME': str(self.home),
                    'FAKE_LOG': str(self.log), 'SWITCHBOARD_BUILD_HOSTS': str(self.tmp / 'none')}
        for v in ('SB_MAC_BUILD_HOST', 'SB_LINUX_HOST', 'SB_WINDOWS_BUILD_HOST', 'SB_TEST_HOST', 'SB_SERVER_HOST',
                  'SB_IOS_HOST'):
            self.env[v] = 'you@192.0.2.10'
        self.env['SB_SERVER_URL'] = self.env['SWITCHBOARD_URL'] = 'http://192.0.2.10:8130'

    def tool(self, name, text):
        (self.bin / name).write_text(text)
        (self.bin / name).chmod(0o755)

    def run_it(self, *cmd, cwd=ROOT, **env):
        r = subprocess.run([str(c) for c in cmd], cwd=cwd, env=dict(self.env, **env), capture_output=True, text=True,
                           stdin=subprocess.DEVNULL, timeout=60)
        return r.returncode, r.stdout + r.stderr

    def take(self, folder):
        return self.run_it('sh', '-c', 'set -eu; . native/scripts/remote-dir.sh; sb_take_dir you@192.0.2.10 "$1" SB_REMOTE; echo taken',
                           'sh', folder)

    def test_a_bad_name_never_reaches_the_other_computer(self):
        before = tree(self.home)
        for name in BAD:
            with self.subTest(name=name):
                code, out = self.take(name)
                self.assertNotEqual(code, 0, out)
                self.assertNotIn('taken', out)
                self.assertIn('SB_REMOTE', out)
        self.assertEqual(self.log.read_text(), '')
        self.assertEqual(tree(self.home), before)

    def test_every_script_refuses_a_bad_folder(self):
        before = tree(self.home)
        for script, var in (('native/scripts/build-mac.sh', 'SB_REMOTE'), ('native/scripts/build-linux.sh', 'SB_REMOTE'),
                            ('native/scripts/build-dmg.sh', 'SB_REMOTE'), ('native/scripts/build-windows.sh', 'SB_REMOTE'),
                            ('native/scripts/mac-shots.sh', 'SB_REMOTE'), ('native/scripts/linux-shots.sh', 'SB_REMOTE'),
                            ('native/scripts/installer-shots.sh', 'SB_REMOTE'), ('scripts/deploy-hub.sh', 'SB_REMOTE'),
                            ('scripts/test.sh', 'SB_TEST_DIR'), ('ios/scripts/sync.sh', 'SB_IOS_DIR')):
            if not (ROOT / script).exists():
                continue  # (not in the public copy)
            shell = 'sh' if script.startswith('ios') else 'bash'
            for bad in ('.', 'src', '..', 'Documents'):
                with self.subTest(script=script, folder=bad):
                    code, out = self.run_it(shell, ROOT / script, self.tmp / 'out', **{var: bad})
                    self.assertNotEqual(code, 0, out)
                    self.assertIn(var, out)
        self.assertEqual(self.log.read_text(), '')
        self.assertEqual(tree(self.home), before)

    def test_new_empty_and_marked_folders_are_taken(self):
        (self.home / 'sb-empty').mkdir()
        for name in ('src/new', 'sb-empty', 'switchboard-x', 'src/deep/er', 'src/new'):
            code, out = self.take(name)
            self.assertEqual(code, 0, out)
            self.assertTrue((self.home / name / MARK).is_file(), name)

    def test_a_folder_with_someone_elses_files_is_refused_and_says_how_to_go_on(self):
        code, out = self.take('src/other')
        self.assertNotEqual(code, 0)
        self.assertIn(f'touch ~/src/other/{MARK}', out)
        self.assertEqual(tree(self.home / 'src/other'), {'main.c': b'mine'})
        (self.home / 'src/other' / MARK).touch()
        self.assertEqual(self.take('src/other')[0], 0)

    def test_links_files_and_the_home_folder_are_refused(self):
        (self.home / 'sb-link').symlink_to(self.home / 'Documents')
        (self.home / 'sb-file').write_text('x')
        (self.home / 'src' / 'up').symlink_to(self.home.parent)
        (self.home / MARK).touch()  # even with a marker in the wrong place
        for name in ('sb-link', 'sb-file', 'src/up', 'src/up/there'):
            code, out = self.take(name)
            self.assertNotEqual(code, 0, name)
            self.assertIn('Nothing was changed', out)

    @unittest.skipUnless(shutil.which('rsync'), 'needs rsync')
    def test_the_marker_stays_and_old_files_go(self):
        # scripts/test.sh for real, from a small stand-in repository.
        repo = self.tmp / 'repo'
        for f in ('scripts/test.sh', 'native/scripts/hosts.sh', 'native/scripts/remote-dir.sh'):
            (repo / f).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / f, repo / f)
        self.tool('python3', '#!/bin/sh\necho ran in "$PWD"\n')
        for _ in range(2):
            code, out = self.run_it('bash', repo / 'scripts/test.sh', SB_TEST_DIR='src/t')
            self.assertEqual(code, 0, out)
            self.assertTrue((self.home / 'src/t' / MARK).is_file())
            self.assertFalse((self.home / 'src/t/old.txt').exists())
            (self.home / 'src/t/old.txt').write_text('from the run before')
        self.assertEqual((self.home / 'Documents/thesis.txt').read_text(), 'mine')

    @unittest.skipUnless(shutil.which('rsync') and shutil.which('git'), 'needs rsync and git')
    def test_deploy_server_says_what_it_copies_and_refuses_unsaved_changes(self):
        repo = self.tmp / 'repo'
        for f in ('scripts/deploy-server.sh', 'native/scripts/hosts.sh', 'native/scripts/remote-dir.sh'):
            (repo / f).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / f, repo / f)
        for f in ('server/server.py', 'native/target/big', 'native/dist/app', '.claude/worktrees/w/x'):
            (repo / f).parent.mkdir(parents=True, exist_ok=True)
            (repo / f).write_text('x')
        for f in ('serverctl.py', 'durable.py', 'releases.py', 'logfile.py'):  # (serverctl.py works out the checksum in VERSION)
            shutil.copy(ROOT / 'server' / f, repo / 'server' / f)
        (repo / 'server/switchboard.service').write_text('[Unit]\n')
        (repo / 'agent').mkdir()
        (repo / 'agent/sb.py').write_text('x')
        (repo / 'native/Cargo.toml').write_text('[workspace.package]\nversion = "1.2.3"\n')
        (repo / '.gitignore').write_text('target/\ndist/\n.claude/\n__pycache__/\n')
        for name in ('systemctl', 'curl', 'sleep'):
            self.tool(name, '#!/bin/sh\nexit 0\n')
        git = ['git', '-c', 'user.name=T', '-c', 'user.email=t@example.com', '-C', repo]
        for args in (['init', '-q', '-b', 'main'], ['add', '-A'], ['commit', '-q', '-m', 'the first one']):
            self.assertEqual(self.run_it(*git, *args)[0], 0)
        live = self.home / 'switchboard'
        live.mkdir()
        (live / 'keep').write_text('?')
        code, out = self.run_it('bash', repo / 'scripts/deploy-server.sh')
        self.assertNotEqual(code, 0, 'a folder it cannot prove it made')
        self.assertEqual(tree(live), {'keep': b'?'})
        (live / MARK).touch()
        (repo / 'server/server.py').write_text('half done')
        code, out = self.run_it('bash', repo / 'scripts/deploy-server.sh')
        self.assertNotEqual(code, 0)
        self.assertIn('server/server.py', out)
        self.assertTrue((live / 'keep').exists())
        code, out = self.run_it('bash', repo / 'scripts/deploy-server.sh', SB_ALLOW_UNSAVED='1')
        self.assertEqual(code, 0, out)
        self.assertIn('the first one', out)
        self.assertEqual((live / 'server/server.py').read_text(), 'half done')
        for gone in ('keep', 'native/target', 'native/dist', '.claude'):
            self.assertFalse((live / gone).exists(), gone)
        codeprint = lambda d: self.run_it(sys.executable, '-B', ROOT / 'server/serverctl.py', 'codeprint', d)[1].strip()
        self.assertEqual((live / 'VERSION').read_text(), f'1.2.3\ncode {codeprint(live)}\n', 'no commit: these are not its files')
        # A server installed from a release is left alone, before anything is made or emptied there; --force replaces it.
        self.assertEqual(self.run_it(*git, 'commit', '-qam', 'the second one')[0], 0)
        shutil.rmtree(live)
        unit = self.home / '.config/systemd/user/switchboard.service'
        unit.write_text('ExecStart=python3 %h/.local/share/switchboard/app/server/server.py\n')
        before = tree(self.home)
        code, out = self.run_it('bash', repo / 'scripts/deploy-server.sh')
        self.assertNotEqual(code, 0)
        self.assertIn('installed from a release', out)
        self.assertEqual(tree(self.home), before)
        for _ in range(2):  # the second one empties the folder of the first, its VERSION too
            code, out = self.run_it('bash', repo / 'scripts/deploy-server.sh', '--force')
            self.assertEqual(code, 0, out)
            self.assertRegex((live / 'VERSION').read_text(), r'^1\.2\.3 \([0-9a-f]{4,}\)\ncode ' + codeprint(live) + '\n$')
            self.assertTrue((live / MARK).is_file())

    def test_the_signing_password_is_on_no_command_line(self):
        self.tool('scp', '#!/bin/sh\necho "scp $*" >> "$FAKE_LOG"\n')
        self.tool('ssh', '#!/bin/sh\necho "$*" >> "$FAKE_LOG"\ncase "$*" in *Write-Output*) echo "C:/Users/you" ;; '
                         '*-File*) cat > "$FAKE_LOG.stdin"; exit 1 ;; esac\n')
        self.tool('tar', '#!/bin/sh\nexit 0\n')
        self.run_it('bash', ROOT / 'native/scripts/build-windows.sh', SB_WIN_SIGN_PASSWORD="it's-a-secret",
                    SB_WIN_SIGN_CERT="C:/it's.pfx")
        import base64
        log = self.log.read_text()
        self.assertIn('-File', log)
        self.assertNotIn('a-secret', log)
        self.assertIn("'C:/it''s.pfx'", log)
        self.assertEqual(base64.b64decode(Path(f'{self.log}.stdin').read_text()).decode(), "it's-a-secret")
        self.assertNotIn(Path(f'{self.log}.stdin').read_text(), log)

    @unittest.skipUnless(shutil.which('pwsh'), 'needs PowerShell')
    def test_the_windows_check(self):
        text = (ROOT / 'native/scripts/remote/windows-build.ps1').read_text()
        part = text[text.index("$mark = '"):text.index('$wrong = ')]
        (self.home / 'src/marked').mkdir()
        (self.home / 'src/marked' / MARK).touch()
        (self.home / 'sb-link').symlink_to(self.home / 'Documents')
        names = {'src/new': True, 'src/marked': True, 'src/x': True, 'sb-y': True, 'src/other': False, 'src': False,
                 'src/': False, '.': False, 'src/../..': False, 'Documents': False, 'sb-link': False, 'switchboard': False}
        for name, fine in names.items():
            script = self.tmp / 'check.ps1'
            script.write_text(part + f"\n$r = Test-BuildFolder '{self.home}/{name}' '{self.home}'\nif ($r) {{ \"no: $r\" }} else {{ 'yes' }}\n")
            code, out = self.run_it('pwsh', '-NoProfile', '-File', script)
            self.assertEqual(out.strip() == 'yes', fine, f'{name}: {out}')

    def test_a_server_kit_never_replaces_another_folder(self):
        code, out = self.run_it('bash', ROOT / 'native/scripts/server-kit.sh', ROOT, self.home / 'Documents')
        self.assertNotEqual(code, 0, out)
        self.assertTrue((self.home / 'Documents/thesis.txt').exists())
        for _ in range(2):  # new, and then over the one it made
            code, out = self.run_it('bash', ROOT / 'native/scripts/server-kit.sh', ROOT, self.tmp / 'kit')
            self.assertEqual(code, 0, out)


if __name__ == '__main__':
    unittest.main()
