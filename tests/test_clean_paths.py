"""The build scripts keep local folders out of the programs (native/scripts/clean-paths.sh and
remote/clean-paths.ps1). Made-up folders and a stand-in rustc; the Windows half runs where PowerShell 7 is."""
import os, re, shutil, subprocess, unittest
from pathlib import Path
from tempfile import mkdtemp

SCRIPTS = Path(__file__).resolve().parents[1] / 'native' / 'scripts'
PWSH = os.environ.get('SB_PWSH') or shutil.which('pwsh')


@unittest.skipIf(os.name == 'nt', 'the Mac and Linux half')
class CleanPathsTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(os.path.realpath(mkdtemp()))
        self.addCleanup(shutil.rmtree, self.tmp)
        self.home = self.tmp / 'casey'
        self.work = self.home / 'src' / 'native'
        self.work.mkdir(parents=True)
        (self.home / '.cargo').mkdir()
        bin_ = self.tmp / 'bin'
        bin_.mkdir()
        (bin_ / 'rustc').write_text(f'#!/bin/sh\necho {self.home}/.rustup/toolchains/stable\n')
        (bin_ / 'rustc').chmod(0o755)
        self.env = {'PATH': f'{bin_}:{os.environ["PATH"]}', 'HOME': str(self.home), 'RUSTFLAGS': '-Cdebuginfo=0',
                    'SB_NEUTRAL_ROOT': str(self.tmp / 'neutral')}

    def run_in_work(self, script, cwd=None):
        return subprocess.run(['bash', '-c', f'set -euo pipefail; . "{SCRIPTS}/clean-paths.sh"; {script}'],
                              cwd=cwd or self.work, env=self.env, capture_output=True, text=True)

    def flags(self):
        return re.findall(r"'--remap-path-prefix=(.*)=(.*)',", (self.work / 'target/clean-paths.toml').read_text())

    def test_the_home_folder_comes_first_and_what_is_in_it_after(self):
        r = self.run_in_work('clean_paths; echo "rustflags: ${RUSTFLAGS:-none}"')
        self.assertEqual((r.returncode, r.stdout), (0, 'rustflags: none\n'), r.stderr)
        self.assertEqual(self.flags(), [
            (str(self.home), '/build'), (f'{self.home}/.rustup/toolchains/stable', '/rust'),
            (f'{self.home}/.cargo', '/cargo'), (str(self.work), '/switchboard'),
            (f'{self.work}/target', '/switchboard/target')])

    def test_a_linked_folder_is_mapped_under_both_names(self):
        link = self.tmp / 'link'
        link.symlink_to(self.work)
        r = self.run_in_work(f'cd "{link}"; clean_paths')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual({p for p, name in self.flags() if name == '/switchboard'}, {str(link), str(self.work)})

    def test_the_neutral_target_is_the_same_folder_without_the_name(self):
        r = self.run_in_work('neutral_target; clean_paths; echo "$CARGO_TARGET_DIR"')
        self.assertEqual(r.returncode, 0, r.stderr)
        target = r.stdout.strip()
        self.assertRegex(target, rf'^{self.tmp}/neutral/\d+$')
        self.assertEqual(os.path.realpath(target), str(self.work / 'target'))
        self.assertIn((target, '/switchboard/target'), self.flags())
        self.assertEqual(oct((self.tmp / 'neutral').stat().st_mode & 0o777), '0o700')

    def test_the_c_compiler_gets_the_names_only_where_asked(self):
        r = self.run_in_work('clean_paths; env | grep ^CFLAGS || echo none')
        self.assertEqual(r.stdout, 'none\n', r.stderr)
        r = self.run_in_work('export CFLAGS_aarch64_apple_ios=-O2; clean_c_paths aarch64-apple-ios aarch64-apple-ios-sim; '
                             'echo "$CFLAGS_aarch64_apple_ios"; echo "$CFLAGS_aarch64_apple_ios_sim"')
        names = [f'-ffile-prefix-map={p}={n}' for p, n in
                 ((self.home, '/build'), (f'{self.home}/.cargo', '/cargo'), (self.work, '/switchboard'))]
        self.assertEqual([x.split() for x in r.stdout.splitlines()], [['-O2', *names], names], r.stderr)
        self.assertIn('\nclean_c_paths "${TARGETS[@]}"\n', (SCRIPTS / 'build-mobile-ios.sh').read_text())

    def test_the_c_compiler_cannot_take_a_folder_with_a_space(self):
        odd = self.home / 'two words'
        odd.mkdir()
        self.assertNotEqual(self.run_in_work('clean_c_paths aarch64-apple-ios; echo built', cwd=odd).stdout, 'built\n')

    def test_a_folder_it_cannot_write_down_stops_the_build(self):
        odd = self.home / "casey's"
        odd.mkdir()
        self.assertNotEqual(self.run_in_work('clean_paths; echo built', cwd=odd).stdout, 'built\n')

    def test_android_cxx_paths_are_mapped(self):
        result = self.run_in_work('clean_c_paths x86_64-linux-android; echo "$CXXFLAGS_x86_64_linux_android"')
        self.assertIn('-ffile-prefix-map=', result.stdout)


class EveryReleaseBuildTest(unittest.TestCase):
    def test_builds_reuse_target_and_keep_installer_separate(self):
        windows = (SCRIPTS / 'remote/windows-build.ps1').read_text()
        self.assertIn("CARGO_TARGET_DIR = Join-Path $root 'target'", windows)
        self.assertIn("CARGO_PROFILE_RELEASE_LTO = 'thin'", windows)
        self.assertIn("CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '8'", windows)
        builds = re.findall(r'^\s*cargo build --config \$cleanPaths --release --locked -q (.+)$', windows, re.M)
        self.assertEqual(builds, ['-p sb-node -p sb-hub', '-p sb-desktop', '-p sb-install'])
        self.assertIn('CARGO_TARGET_DIR="$PWD/target"', (SCRIPTS / 'remote/linux-build.sh').read_text())
        dmg = (SCRIPTS / 'build-dmg.sh').read_text()
        self.assertIn('Switchboard-mac.zip.build', dmg)
        self.assertIn('native/dist/symbols/', dmg)

    def test_native_dependencies_remap_release_folders(self):
        for file in ('remote/linux-build.sh', 'remote/mac-build.sh', 'remote/mac-dmg.sh',
                     'build-mobile-ios.sh', 'build-mobile-android.sh'):
            script = (SCRIPTS / file).read_text()
            build = re.search(r'^\s*cargo (?:build|ndk) ', script, re.M)
            self.assertIsNotNone(build, file)
            self.assertLess(script.index('clean_c_paths '), build.start())

    def test_every_build_people_download_uses_it(self):
        seen = 0
        for p in sorted([*SCRIPTS.glob('build-*.sh'), *(SCRIPTS / 'remote').glob('*-build.*'), SCRIPTS / 'remote/mac-dmg.sh']):
            for line in p.read_text().splitlines():
                # (the bindings are made from a debug build that stays on the build computer)
                if re.search(r'^\s*(cargo build|cargo ndk)\b', line) and 'bindgen' not in line:
                    seen += 1
                    self.assertRegex(line, r'--config (target/clean-paths\.toml|\$cleanPaths) ', p.name)
        self.assertGreaterEqual(seen, 8)


@unittest.skipUnless(PWSH, 'needs PowerShell (set SB_PWSH)')
class WindowsHalfTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)

    def ps(self, script):
        r = subprocess.run([PWSH, '-NoProfile', '-Command', f". '{SCRIPTS}/remote/clean-paths.ps1'; {script}"],
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout.strip()

    def test_the_config(self):
        out = self.tmp / 'c.toml'
        home = r'C:\Users\Casey Doe'  # leakscan: allow
        self.ps(rf"Write-CleanPaths '{home}\src\sb' '{home}' '{home}\.cargo' '{home}\.rustup\t' '{out}'")
        text = out.read_bytes().decode('utf-8')
        self.assertTrue(text.startswith("[target.'cfg(all())']\nrustflags = [\n"), text)
        self.assertEqual(re.findall(r"^  '--remap-path-prefix=(.*)=(.*)',$", text, re.M), [
            (home, '/build'), (home + r'\.rustup\t', '/rust'), (home + r'\.cargo', '/cargo'), (home + r'\src\sb', '/switchboard')])

    def count(self, data):
        (self.tmp / 'a.exe').write_bytes(data)
        return int(self.ps(rf"Measure-HomePaths '{self.tmp}/a.exe' 'C:\Users\casey'"))  # leakscan: allow

    def test_it_finds_paths_in_both_text_forms(self):
        p = 'C:\\Users\\robin\\.cargo\\x.rs'  # leakscan: allow
        self.assertEqual(self.count(b'MZ\0' + p.encode() + b'\0'), 1)
        self.assertEqual(self.count(b'MZ' + p.encode('utf-16le') + b'\0\0'), 1)
        self.assertEqual(self.count(b'MZ\0' + p.encode('utf-16le') + b'\0\0'), 1)
        self.assertGreaterEqual(self.count(b'MZ\0C:\\Users\\Casey and more'), 1)  # leakscan: allow

    def test_names_that_are_nobodys_pass(self):
        for ok in (b'C:\\Users\\you\\Claude', b'C:\\Users\\Public\\x', b'/home/linuxbrew/.linuxbrew/bin', b'/home/statusThis\0', b'/home/stay\0',  # leakscan: allow
                   b'/home/backup--undo/home/x\0', b'/home/$USER/x', b'/cargo/registry/src/x.rs'):  # leakscan: allow
            want = 1 if ok.endswith(b'/home/x\0') else 0  # leakscan: allow
            self.assertEqual(self.count(b'MZ\0' + ok + b'\0'), want, ok)


if __name__ == '__main__':
    unittest.main()
