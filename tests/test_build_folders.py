"""native/scripts/remote-dir.sh: the check before a build or deploy script empties a folder on another computer. The
"other computer" is a throwaway home folder: a stand-in `ssh` runs the commands there, and rsync goes through it."""
import hashlib, os, shutil, signal, subprocess, sys, unittest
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
[ ! -e "$FAKE_LOG.off" ] || exit 255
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

    def test_linux_packaging_keeps_other_builds(self):
        script = (ROOT / 'native/scripts/remote/linux-build.sh').read_text()
        self.assertNotIn('rm -rf dist/symbols', script)
        self.assertIn('mktemp -d dist/pkg.', script)
        self.assertIn('linux-deb.sh "$arch" "$VER" "$SB_BUILD" "$pkg"', script)
        self.assertIn('dist/symbols/$version-$build"', (ROOT / 'native/scripts/build-linux.sh').read_text())

    def test_links_files_and_the_home_folder_are_refused(self):
        (self.home / 'sb-link').symlink_to(self.home / 'Documents')
        (self.home / 'sb-file').write_text('x')
        (self.home / 'src' / 'up').symlink_to(self.home.parent)
        (self.home / 'src/other' / MARK).symlink_to(self.home / MARK)
        (self.home / MARK).touch()  # even with a marker in the wrong place
        for name in ('sb-link', 'sb-file', 'src/up', 'src/up/there', 'src/other'):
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

    @unittest.skipUnless((ROOT / 'ios/scripts/build-device.sh').exists(), 'the iPhone app is not in the public copy')
    def test_what_the_iphone_script_installs_and_opens(self):
        repo = self.tmp / 'repo'
        for f in ('ios/scripts/build-device.sh', 'ios/scripts/env.sh', 'native/scripts/artifact_paths.py'):
            (repo / f).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / f, repo / f)
        for f, text in (('sync.sh', 'mkdir -p "$FAKE_HOME/$SB_IOS_DIR"'), ('launch-on-phone.sh', 'echo opened')):
            (repo / 'ios/scripts' / f).write_text(f'#!/bin/sh\n{text}\n')
            (repo / 'ios/scripts' / f).chmod(0o755)
        self.tool('xcodebuild', '''#!/bin/sh
printf '%s\\n' "$@" > "$FAKE_LOG.build"
while [ "$1" != -configuration ]; do shift; done
mkdir -p "build/ddev/Build/Products/$2-iphoneos/Switchboard.app"
printf "$FAKE_APP" > "build/ddev/Build/Products/$2-iphoneos/Switchboard.app/Switchboard"
''')
        self.tool('codesign', '#!/bin/sh\n')
        self.tool('xcrun', '#!/bin/sh\neval "$FAKE_INSTALL"\n')
        dirty, clean = r'x\0/Users/somebody/src/a.swift\0', r'x\0SwiftTerm/a.swift\0'  # leakscan: allow

        def build(**env):
            return self.run_it('sh', repo / 'ios/scripts/build-device.sh', **{
                'SB_IOS_DIR': 'src/sb-ios', 'SB_PHONE': 'phone', 'SB_SIGN_IDENTITY': 'Apple Development: you', 'FAKE_APP': clean,
                'FAKE_INSTALL': 'echo "App installed: $*"', **env})
        for release, app, installs in (('1', dirty, False), ('1', clean, True), ('', dirty, True)):
            with self.subTest(release=release, app=app):
                code, out = build(SB_RELEASE=release, FAKE_APP=app)
                self.assertEqual(code == 0, installs, out)
                self.assertEqual('App installed' in out, installs, out)
                self.assertNotIn('somebody', out)
                args = Path(f'{self.log}.build').read_text().splitlines()
                self.assertEqual(args[args.index('-configuration') + 1], 'Release' if release else 'Debug')
                self.assertEqual('OTHER_SWIFT_FLAGS=$(inherited) -enable-upcoming-feature ConciseMagicFile' in args, bool(release))
        # The app is opened only when that is asked for, and never after an install that failed.
        for install in ('echo "ERROR: The device is locked."; exit 1', 'echo "ERROR: The device was not found."', 'exit 1', ''):
            with self.subTest(install=install):
                code, out = build(FAKE_INSTALL=install, SB_LAUNCH='1')
                self.assertNotEqual(code, 0, out)
                self.assertIn('The install did not finish.', out)
                self.assertEqual('ERROR: The device' in out, 'ERROR' in install, out)  # it says why
                self.assertNotIn('opened', out)
        self.assertNotIn('opened', build()[1])
        code, out = build(SB_LAUNCH='1')
        self.assertEqual(code, 0, out)
        self.assertIn('opened', out)

    @unittest.skipUnless(shutil.which('rsync') and shutil.which('git'), 'needs rsync and git')
    def test_deploy_server_says_what_it_copies_and_refuses_unsaved_changes(self):
        repo = self.tmp / 'repo'
        for f in ('scripts/deploy-server.sh', 'native/scripts/hosts.sh', 'native/scripts/remote-dir.sh'):
            (repo / f).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / f, repo / f)
        for f in ('server/server.py', 'native/target/big', 'native/dist/app', '.claude/worktrees/w/x'):
            (repo / f).parent.mkdir(parents=True, exist_ok=True)
            (repo / f).write_text('x')
        for f in ('serverctl.py', 'durable.py', 'releases.py', 'logfile.py', 'ports.py', 'winhome.py'):  # (serverctl.py works out the checksum in VERSION)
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
        # The build downloads Python first: a small file under pins of its own, so this needs no internet.
        self.tool('curl', '#!/bin/sh\nwhile [ $# -gt 0 ] && [ "$1" != -o ]; do shift; done\n[ $# -gt 0 ] || exit 1\necho python > "$2"\n')
        self.tool('python3', f'#!/bin/sh\ncase "$1" in *kit_vendor.py) exit 0 ;; esac\nexec "{sys.executable}" "$@"\n')
        pins = self.tmp / 'pins.txt'
        pins.write_text(f"release 1\nversion 3\nbase http://192.0.2.10\nwindows-x86_64 {hashlib.sha256(b'python' + bytes([10])).hexdigest()} a.tar.gz\n")
        self.run_it('bash', ROOT / 'native/scripts/build-windows.sh', SWITCHBOARD_PYTHON_PINS=pins, SB_WIN_SIGN_PASSWORD="it's-a-secret",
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
        (self.home / 'src/other' / MARK).symlink_to(self.home / 'src/marked' / MARK)
        names = {'sb-link/new': False, 'src/new': True, 'src/marked': True, 'src/x': True, 'sb-y': True, 'src/other': False, 'src': False,
                 'src/': False, '.': False, 'src/../..': False, 'Documents': False, 'sb-link': False, 'switchboard': False}
        for name, fine in names.items():
            script = self.tmp / 'check.ps1'
            script.write_text(part + f"\n$r = Test-BuildFolder '{self.home}/{name}' '{self.home}'\nif ($r) {{ \"no: $r\" }} else {{ 'yes' }}\n")
            code, out = self.run_it('pwsh', '-NoProfile', '-File', script)
            self.assertEqual(out.strip() == 'yes', fine, f'{name}: {out}')

    def test_failed_kit_keeps_last_build_and_removes_staging(self):
        folder = self.tmp / 'artifacts'
        kit = folder / 'kit'
        (kit / 'scripts/install').mkdir(parents=True)
        old = kit / 'scripts/install/install-server.sh'
        old.write_text('previous')
        code, out = self.run_it('bash', ROOT / 'native/scripts/server-kit.sh', ROOT, kit, '', '', '', '--no-vendor',
                                SB_UPDATE_PUBKEY='invalid')
        self.assertNotEqual(code, 0, out)
        self.assertIn('Invalid update public key', out)
        self.assertEqual(old.read_text(), 'previous')
        self.assertEqual(list(folder.iterdir()), [kit])

    @unittest.skipUnless((ROOT / 'scripts/agents/release/release.sh').is_file(), 'private release tooling')
    def test_failed_release_backup_removes_only_its_partial_file(self):
        text = (ROOT / 'scripts/agents/release/release.sh').read_text()
        function = text.split('server_backup_step() {', 1)[1].split('\n}', 1)[0]
        script = """V=1.2.3; SB_SERVER_HOST=standin; SSH=(ssh)
need() { :; }
say() { :; }
run() { bash -c "$3"; }
server_backup_step() {""" + function + "\n}\nserver_backup_step"
        other = self.home / 'sb-before-1.2.3.tgz.part'
        other.write_text('other')
        self.tool('tar', '#!/bin/sh\necho partial > "$2"\nexit 2\n')
        code, out = self.run_it('bash', '-c', script, HOME=str(self.home))
        self.assertEqual(code, 2, out)
        self.assertEqual(list(self.home.glob('sb-before-*')), [other])
        self.assertEqual(other.read_text(), 'other')

    def test_a_server_kit_never_replaces_another_folder(self):
        code, out = self.run_it('bash', ROOT / 'native/scripts/server-kit.sh', ROOT, self.home / 'Documents')
        self.assertNotEqual(code, 0, out)
        self.assertTrue((self.home / 'Documents/thesis.txt').exists())
        for _ in range(2):  # new, and then over the one it made
            code, out = self.run_it('bash', ROOT / 'native/scripts/server-kit.sh', ROOT, self.tmp / 'kit', '', '', '', '--no-vendor')
            self.assertEqual(code, 0, out)

    def sign(self, exit_code=0, start=0):
        """build-dmg.sh's signing, with launchd and mac-dmg.sh stood in for. What it prints, and what launchctl was asked."""
        there = self.home / 'src' / 'sbt-dmg'
        scripts = there / 'native' / 'scripts' / 'remote'
        (there / 'native' / 'dist').mkdir(parents=True, exist_ok=True)
        scripts.mkdir(parents=True, exist_ok=True)
        (there / MARK).write_text('')
        version = next(x.split('"')[1] for x in (ROOT / 'native' / 'Cargo.toml').read_text().splitlines() if x.startswith('version = '))
        (scripts / 'mac-dmg.sh').write_text(
            'cd "$(dirname "$0")/../.."; echo "signing as $SB_SIGN_IDENTITY, step $SB_SIGN_STEP"; ls ../sign* | tr "\\n" " "\n'
            f'for f in Switchboard-{version}.dmg switchboard-node-mac switchboard-hub-mac; do echo signed > dist/$f; done; exit {exit_code}\n')
        self.tool('launchctl', f"""#!{sys.executable}
import os, plistlib, signal, subprocess, sys
have = os.environ['FAKE_LOG'] + '.job'  # as the real one, it keeps a job whose process has ended, until bootout
open(os.environ['FAKE_LOG'] + '.launchd', 'a').write(' '.join(sys.argv[1:]) + '\\n')
label, pid = open(have).read().split() if os.path.exists(have) else ('', 0)
def runs():
    r = subprocess.run(['ps', '-o', 'stat=', '-p', str(pid)], capture_output=True, text=True).stdout.strip()
    return r and r[0] != 'Z'
if sys.argv[1] in ('print', 'bootout') and sys.argv[2].split('/')[-1] != label: sys.exit(113)
if sys.argv[1] == 'print': print('state =', f'running\\n\\tpid = {{pid}}' if runs() else 'not running')
if sys.argv[1] == 'bootout':
    os.remove(have)
    if runs(): os.killpg(int(pid), signal.SIGKILL)
if sys.argv[1] == 'bootstrap':
    if {start}: sys.exit({start})
    job = plistlib.load(open(sys.argv[3], 'rb'))
    assert job['RunAtLoad'] and 'KeepAlive' not in job
    assert oct(os.stat(sys.argv[3]).st_mode & 0o777) == '0o600'
    p = subprocess.Popen(job['ProgramArguments'], cwd='/', start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env={{'HOME': os.environ['HOME'], 'PATH': os.environ['PATH'], 'FAKE_LOG': os.environ['FAKE_LOG']}})
    open(have, 'w').write(job['Label'] + ' ' + str(p.pid))
""")
        self.tool('sleep', '#!/bin/sh\nexec /bin/sleep 0.2\n')
        self.tool('open', '#!/bin/sh\necho "open $*" >> "$FAKE_LOG.launchd"\n')
        self.tool('codesign', '#!/bin/sh\necho "TeamIdentifier=EXAMPLE" >&2\n')
        self.tool('scp', """#!/bin/sh
shift; for last; do :; done
case "$last" in *:*) last="$FAKE_HOME/${last#*:}" ;; esac
while [ $# -gt 1 ]; do case "$1" in *:*) cp "$FAKE_HOME/${1#*:}" "$last" ;; *) cp "$1" "$last" ;; esac; shift; done
""")
        copy = self.here / 'repo'  # (it writes into native/dist/)
        for f in ('scripts/build-dmg.sh', 'scripts/hosts.sh', 'scripts/remote-dir.sh', 'Cargo.toml'):
            (copy / 'native' / f).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / 'native' / f, copy / 'native' / f)
        (copy / 'native' / 'dist').mkdir(exist_ok=True)
        (copy / 'native' / 'dist' / 'unsigned-mac.sha256').write_text('aa  app\n')
        code, out = self.run_it('bash', copy / 'native' / 'scripts' / 'build-dmg.sh', SB_REMOTE='src/sbt-dmg', SB_SIGN_STEP='sign',
                                SB_SIGN_IDENTITY="Example's (KEY)")
        asked = Path(f'{self.log}.launchd')
        said = [x for x in asked.read_text().splitlines() if not x.startswith('print ')]
        asked.unlink()
        self.assertFalse(Path(f'{self.log}.job').exists() and not Path(f'{self.log}.off').exists(), 'the job is still in launchd')
        return code, out, said, [p.name for p in there.glob('sign*')], copy / 'native' / 'dist' / 'switchboard-node-mac'

    def test_the_mac_signs_without_a_window_and_nothing_stays_there(self):
        code, out, asked, left, node = self.sign()
        self.assertEqual(code, 0, out)
        self.assertIn("signing as Example's (KEY), step sign", out)
        self.assertIn('../sign.log', out)
        self.assertNotIn('../sign.sh', out, 'the script with the settings is gone before the signing starts')
        self.assertEqual(node.read_text(), 'signed\n')
        label = asked[1].split('/')[-1]
        self.assertRegex(label, r'^com\.switchboard\.build-sign\.\d+$')
        # (the job takes itself out, and build-dmg.sh does it again however it ends)
        self.assertEqual(asked, [f'bootstrap gui/{os.getuid()} src/sbt-dmg/sign.plist'] + 2 * [f'bootout gui/{os.getuid()}/{label}'])
        self.assertEqual(left, ['sign.log'])

    def test_a_signing_that_fails_or_cannot_start_stops_the_build(self):
        code, out, asked, left, _ = self.sign(exit_code=3)
        self.assertNotEqual(code, 0, out)
        self.assertIn('the signed build failed', out)
        self.assertIn(len(asked), (2, 3))  # the job may be gone before it is asked once more
        self.assertEqual(left, ['sign.log'])
        code, out, asked, left, _ = self.sign(exit_code='$(kill -9 $PPID)')  # it is killed, and never says how it ended
        self.assertNotEqual(code, 0, out)
        self.assertIn('the signed build failed', out)
        self.assertEqual((len(asked), left), (2, ['sign.log']))  # taken out by build-dmg.sh alone
        # build-dmg.sh is stopped while it waits (its process id is the end of the job's name)
        code, out, asked, left, _ = self.sign(exit_code='$(kill -TERM $(sed "s/ .*//; s/.*[.]//" "$FAKE_LOG.job"); /bin/sleep 30)')
        self.assertEqual(code, 130, out)
        self.assertEqual((len(asked), left), (2, ['sign.log']))
        code, out, asked, left, _ = self.sign(start=5)
        self.assertNotEqual(code, 0, out)
        self.assertIn('Is somebody logged in there?', out)
        self.assertEqual((len(asked), left), (2, []))

    def test_a_build_mac_that_goes_away_does_not_keep_the_release_waiting(self):
        code, out, _, _, _ = self.sign(exit_code='$(touch "$FAKE_LOG.off"; /bin/sleep 25)')
        self.assertNotEqual(code, 0, out)
        self.assertIn('the build Mac stopped answering', out)
        self.assertIn('launchctl bootout', out)
        try:  # its job must not outlive the stand-in for launchctl
            os.killpg(int(Path(f'{self.log}.job').read_text().split()[1]), signal.SIGKILL)
        except (OSError, IndexError):
            pass


if __name__ == '__main__':
    unittest.main()
