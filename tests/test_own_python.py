"""Switchboard's own Python: the pinned download (fetch-python.sh), the kit that carries it (pack-server-kit.sh),
and the installers that unpack it and name it in what they write (install-server.sh, install-agent.sh, the
`switchboard` command). Run for real in a throwaway home folder, like tests/test_install_server.py. The "Python" in
the archives is a short script that runs the Python these tests run with and leaves a line in a file, so a test
can tell which one ran; nothing is downloaded from the internet."""
import gzip, hashlib, io, os, shutil, subprocess, sys, tarfile, unittest
from pathlib import Path

from tests import test_install_server as scripts

INSTALL = scripts.INSTALL
KINDS = ('mac-arm64', 'mac-x86_64', 'linux-x86_64', 'linux-arm64')
OWN = '''#!/bin/bash
# %s
echo "$*" >> "$FAKE_LOG.own"
case " $* " in *" -m http.server "*|*"/server/downloads.py "*) while :; do sleep 1; done ;; esac
exec "%s" "$@"
'''
BROKEN = '#!/bin/sh\nexit 1\n'
# curl as install-agent.sh calls it (curl -fsSL URL -o FILE), where the server's downloads are a folder
CURL = '''#!/bin/sh
p=${2#http://*:8131/}
cp "$FAKE_DL/$p" "$4" 2>/dev/null
'''


def archive(text):
    """A Python archive as python-build-standalone lays one out (python/bin/python3), with `text` as the program."""
    buf = io.BytesIO()
    with gzip.GzipFile(fileobj=buf, mode='wb', mtime=0) as gz, tarfile.open(fileobj=gz, mode='w') as tar:  # the same bytes each time
        for name, data, mode in (('python/bin/python3', text.encode(), 0o755), ('python/lib/marker', b'lib\n', 0o644)):
            ti = tarfile.TarInfo(name)
            ti.size, ti.mode = len(data), mode
            tar.addfile(ti, io.BytesIO(data))
    return buf.getvalue()


def sha(data):
    return hashlib.sha256(data).hexdigest()


class OwnPython(scripts.Installs):
    def python_in(self, folder, text, sums=None):
        """The kit's python/ folder: the same archive for every kind of computer, and its SHA256SUMS."""
        data = archive(text)
        folder.mkdir(parents=True, exist_ok=True)
        for k in KINDS:
            (folder / f'python-{k}.tar.gz').write_bytes(data)
        (folder / 'SHA256SUMS').write_text(''.join(f'{sums or sha(data)}  python-{k}.tar.gz\n' for k in KINDS))
        return sha(data)

    def kit(self, version, server=scripts.GOOD_SERVER, python=None, sums=None):
        shutil.rmtree(self.tmp / f'kit-{version}', ignore_errors=True)
        script = super().kit(version, server)
        if python:
            self.pin = self.python_in(script.parents[2] / 'python', python, sums)
        return script

    def go(self, version, python=None, sums=None, server=scripts.GOOD_SERVER, wait=20):
        return self.run_script(self.kit(version, server, python, sums), '--yes', '--no-setup', '--plain', '--no-service',
                               '--no-link', SWITCHBOARD_INSTALL_WAIT=str(wait))

    def ran_with_own(self):
        f = Path(self.env['FAKE_LOG'] + '.own')
        return f.read_text().splitlines() if f.exists() else []

    def test_the_kits_python_runs_the_server_and_an_update_with_the_same_one_keeps_it(self):
        own = self.share / 'python'
        code, out = self.go('1.0.0', OWN % ('one', sys.executable))
        self.assertEqual(code, 0, out)
        self.assertIn("Switchboard's own", out)
        self.assertEqual(self.answer(), '1.0.0')
        self.assertEqual((own / '.pin').read_text().strip(), self.pin)
        self.assertTrue(any('server.py' in l for l in self.ran_with_own()), 'the server runs with it')
        self.assertTrue(any(f"server/downloads.py --port {self.env['SWITCHBOARD_DOWNLOADS_PORT']}" in l for l in self.ran_with_own()), 'and so do the downloads')
        # the computers added to this server download it from there, with a list to check it against
        dl = self.share / 'downloads' / 'python'
        self.assertEqual(sorted(p.name for p in dl.iterdir()), ['SHA256SUMS'] + sorted(f'python-{k}.tar.gz' for k in KINDS))
        self.assertIn(f'{self.pin}  python-linux-x86_64.tar.gz', (dl / 'SHA256SUMS').read_text())
        # the same build again: it is not unpacked a second time
        (own / 'mine').write_text('still here')
        code, out = self.go('1.0.1', OWN % ('one', sys.executable))
        self.assertEqual((code, self.answer()), (0, '1.0.1'), out)
        self.assertTrue((own / 'mine').exists())
        # another build: it takes the old one's place, and nothing is left beside it
        code, out = self.go('1.0.2', OWN % ('two', sys.executable))
        self.assertEqual((code, self.answer()), (0, '1.0.2'), out)
        self.assertFalse((own / 'mine').exists())
        self.assertIn('# two', (own / 'bin' / 'python3').read_text())
        self.assertEqual((own / '.pin').read_text().strip(), self.pin)
        self.assertEqual(self.leftovers(), [])
        # a kit with none (a copy of the repository): the one that is here goes on being used
        code, out = self.go('1.0.3')
        self.assertEqual((code, self.answer()), (0, '1.0.3'), out)
        self.assertIn("Switchboard's own", out)
        self.assertTrue((own / 'bin' / 'python3').exists())
        self.assertTrue((dl / 'python-linux-x86_64.tar.gz').exists(), 'and the other computers can still download it')
        # the switchboard command runs with it too, and uninstall takes it away
        code, out = self.run_script(self.bin / 'switchboard', 'uninstall', '--yes')
        self.assertEqual(code, 0, out)
        self.assertIn("Switchboard's own Python", out)
        self.assertFalse(own.exists())

    def test_a_python_that_does_not_match_its_checksum_stops_the_install(self):
        code, out = self.go('1.0.0', OWN % ('one', sys.executable), sums='0' * 64)
        self.assertEqual(code, 1, out)
        self.assertIn("the kit's Python", out)
        self.assertIn('does not match its SHA-256. Nothing was installed.', out)
        self.assertFalse((self.share / 'app').exists())
        self.assertFalse((self.share / 'python').exists())
        self.assertFalse((self.share / 'python.new').exists())

    def test_a_python_that_does_not_run_here_is_said_and_this_computers_own_is_used(self):
        code, out = self.go('1.0.0', BROKEN)
        self.assertEqual((code, self.answer()), (0, '1.0.0'), out)
        self.assertIn("(Switchboard's own Python does not run on this computer, so this computer's own is used.)", out)
        self.assertFalse((self.share / 'python').exists())
        self.assertEqual(self.leftovers(), [])

    def test_an_update_that_does_not_start_puts_the_old_python_back(self):
        code, out = self.go('1.0.0', OWN % ('one', sys.executable))
        self.assertEqual((code, self.answer()), (0, '1.0.0'), out)
        code, out = self.go('1.0.1', OWN % ('two', sys.executable), server=scripts.BAD_SERVER, wait=3)
        self.assertNotEqual(code, 0, out)
        self.assertEqual(self.answer(), '1.0.0', out)
        self.assertIn('# one', (self.share / 'python' / 'bin' / 'python3').read_text())
        self.assertEqual(self.leftovers(), [])

    def test_a_python_laid_out_as_a_folder_is_used_the_same_way(self):
        # what the Mac app's kit carries, so that each program in it can be signed
        script = self.kit('1.0.0')
        kind = subprocess.run(['bash', '-c', 'case "$(uname -s)" in Darwin) o=mac ;; *) o=linux ;; esac; '
                               'case "$(uname -m)" in arm64|aarch64) a=arm64 ;; *) a=x86_64 ;; esac; '
                               '[ $o = mac ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ] && a=arm64; echo $o-$a'],
                              capture_output=True, text=True).stdout.strip()
        tree = script.parents[2] / 'python' / kind
        (tree / 'bin').mkdir(parents=True)
        (tree / 'bin' / 'python3').write_text(OWN % ('tree', sys.executable))
        (tree / 'bin' / 'python3').chmod(0o755)
        (tree / '.pin').write_text('a' * 64 + '\n')
        code, out = self.run_script(script, '--yes', '--no-setup', '--plain', '--no-service', '--no-link')
        self.assertEqual((code, self.answer()), (0, '1.0.0'), out)
        self.assertIn('# tree', (self.share / 'python' / 'bin' / 'python3').read_text())
        self.assertEqual((self.share / 'python' / '.pin').read_text().strip(), 'a' * 64)
        # and the computers added to this server still get an archive of it
        dl = self.share / 'downloads' / 'python'
        with tarfile.open(dl / f'python-{kind}.tar.gz') as tar:
            self.assertIn('python/bin/python3', tar.getnames())
        got = sha((dl / f'python-{kind}.tar.gz').read_bytes())
        self.assertIn(f'{got}  python-{kind}.tar.gz', (dl / 'SHA256SUMS').read_text())


    def test_a_copy_of_python_that_finds_no_room_is_not_used(self):
        kit = self.kit('1.0.0')
        for k in KINDS:
            f = kit.parents[2] / 'python' / k / 'bin' / 'python3'
            f.parent.mkdir(parents=True)
            f.write_text(OWN % ('one', sys.executable))
            f.chmod(0o755)
        for where in ('/python.new/', '/python.tmp/python'):
            self.shim('cp', f'''#!/bin/bash
PATH=/usr/bin:/bin; cp "$@"
case "$*" in *{where}) echo "No space left on device" >&2; exit 1 ;; esac
''')
            code, out = self.run_script(kit, '--yes', '--no-setup', '--plain', '--no-service', '--no-link')
            with self.subTest(where):
                if where == '/python.new/':  # there is another one to run the server with
                    self.assertEqual(code, 0, out)
                    self.assertIn("the kit's Python could not be copied", out)
                    self.assertFalse((self.share / 'python').exists())
                else:
                    self.assertNotEqual(code, 0, out)


class AgentPython(scripts.Scripts):
    def agent(self, text=None, sums=None):
        dl = self.tmp / 'dl'
        shutil.rmtree(dl, ignore_errors=True)
        (dl / 'python').mkdir(parents=True)
        self.shim('curl', CURL)
        if text:
            data = archive(text)
            for k in KINDS:
                (dl / 'python' / f'python-{k}.tar.gz').write_bytes(data)
            (dl / 'python' / 'SHA256SUMS').write_text(''.join(f'{sums or sha(data)}  python-{k}.tar.gz\n' for k in KINDS))
        sb = self.tmp / 'sb.py'
        sb.write_text('import sys\nprint("agent set up with", sys.argv[0])\n')
        return self.run_script(INSTALL / 'install-agent.sh', '--server', '10.0.0.5', '--sb', str(sb), FAKE_DL=str(dl))

    def test_interrupted_agent_python_swap_restores_previous_directory(self):
        own = self.home / '.local' / 'share' / 'switchboard' / 'python'
        own.mkdir(parents=True)
        (own / 'marker').write_text('old')
        self.shim('mv', """#!/bin/sh
case "$2" in */python.stage.*/previous)
  /bin/mv "$@" || exit 1
  kill -TERM "$PPID"
  exit 0 ;;
esac
exec /bin/mv "$@"
""")
        code, out = self.agent(OWN % ('new', sys.executable))
        self.assertNotEqual(code, 0, out)
        self.assertEqual((own / 'marker').read_text(), 'old')
        self.assertFalse((own.parent / 'python.installing').exists())

    def test_agent_does_not_take_another_installs_lock(self):
        lock = self.home / '.local' / 'share' / 'switchboard' / 'python.installing'
        lock.mkdir(parents=True)
        code, out = self.agent(OWN % ('new', sys.executable))
        self.assertNotEqual(code, 0, out)
        self.assertTrue(lock.is_dir())
        self.assertFalse(list(lock.parent.glob('python.stage.*')))

    def test_failed_agent_python_swap_keeps_previous_directory(self):
        own = self.home / '.local' / 'share' / 'switchboard' / 'python'
        own.mkdir(parents=True)
        marker = own / 'mine'
        marker.write_text('old', encoding='utf-8')
        self.shim('mv', """#!/bin/sh
case "$1" in */python.new|*/python.stage.*/new) exit 1 ;; esac
exec /bin/mv "$@"
""")
        code, out = self.agent(OWN % ('new', sys.executable))
        self.assertNotEqual(code, 0, out)
        self.assertEqual(marker.read_text(encoding='utf-8'), 'old')
        self.assertFalse(list(own.parent.glob('python.stage.*')))

    def test_the_servers_python_is_downloaded_checked_and_used(self):
        own = self.home / '.local' / 'share' / 'switchboard' / 'python'
        code, out = self.agent(OWN % ('one', sys.executable))
        self.assertEqual(code, 0, out)
        self.assertIn(f"Python: Switchboard's own, in {own}", out)
        self.assertTrue(Path(self.env['FAKE_LOG'] + '.own').read_text().strip(), 'the agent was set up with it')
        self.assertTrue((own / '.pin').read_text().strip())
        # it is here now: nothing is downloaded the next time
        (own / 'mine').write_text('x')
        code, out = self.agent(OWN % ('two', sys.executable))
        self.assertEqual(code, 0, out)
        self.assertTrue((own / 'mine').exists())

    def test_a_wrong_checksum_stops_and_a_server_with_none_means_this_computers_own(self):
        own = self.home / '.local' / 'share' / 'switchboard' / 'python'
        code, out = self.agent(OWN % ('one', sys.executable), sums='0' * 64)
        self.assertEqual(code, 1, out)
        self.assertIn('did not match its checksum; nothing was changed.', out)
        self.assertFalse(own.exists())
        code, out = self.agent()
        self.assertEqual(code, 0, out)
        self.assertFalse(own.exists())
        code, out = self.agent(BROKEN)
        self.assertEqual(code, 0, out)
        self.assertIn("(Switchboard's own Python does not run on this computer, so this computer's own is used.)", out)
        self.assertFalse(own.exists())
        self.assertFalse(Path(str(own) + '.new').exists())


class Fetch(scripts.Scripts):
    def setUp(self):
        super().setUp()
        self.site = self.tmp / 'site'
        (self.site / '20990101').mkdir(parents=True)
        self.data = {k: archive(f'# {k}\n') for k in ('mac-arm64', 'linux-x86_64')}
        for k, d in self.data.items():
            (self.site / '20990101' / f'cpython-9.9.9+20990101-{k}.tar.gz').write_bytes(d)
        self.pins = self.tmp / 'pins.txt'
        self.write_pins()
        self.env.update(SWITCHBOARD_PYTHON_PINS=str(self.pins), SWITCHBOARD_PYTHON_CACHE=str(self.tmp / 'cache'),
                        PATH='/usr/bin:/bin:/usr/sbin:/sbin')

    def write_pins(self, **wrong):
        self.pins.write_text(f'# test pins\nrelease 20990101\nversion 9.9.9\nbase file://{self.site}\n' + ''.join(
            f'{k} {wrong.get(k.replace("-", "_"), sha(d))} cpython-9.9.9+20990101-{k}.tar.gz\n' for k, d in self.data.items()))

    def test_failed_fetch_leaves_previous_kit_and_other_downloads_alone(self):
        out_dir = self.tmp / 'out'
        out_dir.mkdir()
        archive_path = out_dir / 'python-mac-arm64.tar.gz'
        archive_path.write_bytes(b'previous')
        cache = self.tmp / 'cache'
        cache.mkdir(exist_ok=True)
        other = cache / 'cpython-9.9.9+20990101-mac-arm64.tar.gz.part'
        other.write_bytes(b'busy')
        self.write_pins(linux_x86_64='0' * 64)
        code, out = self.run_script(INSTALL / 'fetch-python.sh', str(out_dir))
        self.assertNotEqual(code, 0, out)
        self.assertEqual(archive_path.read_bytes(), b'previous')
        self.assertEqual(other.read_bytes(), b'busy')
        self.assertEqual(list(out_dir.iterdir()), [archive_path])

    def test_downloads_are_checked_and_kept_for_the_next_time(self):
        out_dir = self.tmp / 'out'
        code, out = self.run_script(INSTALL / 'fetch-python.sh', str(out_dir))
        self.assertEqual(code, 0, out)
        self.assertEqual(sorted(p.name for p in out_dir.iterdir()),
                         ['SHA256SUMS', 'VERSION', 'python-linux-x86_64.tar.gz', 'python-mac-arm64.tar.gz'])
        self.assertEqual((out_dir / 'python-mac-arm64.tar.gz').read_bytes(), self.data['mac-arm64'])
        self.assertEqual((out_dir / 'SHA256SUMS').read_text(), ''.join(
            f'{sha(self.data[k])}  python-{k}.tar.gz\n' for k in ('mac-arm64', 'linux-x86_64')))
        self.assertEqual((out_dir / 'VERSION').read_text(), '9.9.9 20990101\n')
        # the site is gone: what was kept is used, and only the kind asked for is written
        shutil.rmtree(self.site)
        code, out = self.run_script(INSTALL / 'fetch-python.sh', str(self.tmp / 'again'), 'linux-x86_64')
        self.assertEqual(code, 0, out)
        self.assertEqual(sorted(p.name for p in (self.tmp / 'again').iterdir()), ['SHA256SUMS', 'VERSION', 'python-linux-x86_64.tar.gz'])
        code, out = self.run_script(INSTALL / 'fetch-python.sh', str(self.tmp / 'more'), 'windows-x86_64')
        self.assertEqual(code, 1, out)
        self.assertIn('has no line for windows-x86_64', out)

    def test_a_download_that_does_not_match_its_pin_is_deleted_and_nothing_is_written_for_it(self):
        self.write_pins(mac_arm64='0' * 64)
        out_dir = self.tmp / 'out'
        code, out = self.run_script(INSTALL / 'fetch-python.sh', str(out_dir), 'mac-arm64')
        self.assertEqual(code, 1, out)
        self.assertIn('does not match its pinned SHA-256', out)
        self.assertIn('It was deleted.', out)
        self.assertEqual([p.name for p in (self.tmp / 'cache').iterdir()], [])
        self.assertFalse((out_dir / 'python-mac-arm64.tar.gz').exists())
        self.assertFalse((out_dir / 'SHA256SUMS').exists())
        # a kept file that was changed since is not trusted either: it is downloaded again
        self.write_pins()
        (self.tmp / 'cache' / 'cpython-9.9.9+20990101-mac-arm64.tar.gz').write_bytes(b'changed')
        code, out = self.run_script(INSTALL / 'fetch-python.sh', str(out_dir), 'mac-arm64')
        self.assertEqual(code, 0, out)
        self.assertEqual((out_dir / 'python-mac-arm64.tar.gz').read_bytes(), self.data['mac-arm64'])

    def test_the_pins_in_the_repository_are_whole(self):
        lines = [l.split() for l in (INSTALL / 'python-pins.txt').read_text().splitlines() if l.strip() and not l.startswith('#')]
        words = {l[0]: l[1:] for l in lines}
        self.assertEqual(sorted(k for k in words if k not in ('release', 'version', 'base')),
                         sorted(KINDS + ('windows-x86_64',)))
        for k in KINDS + ('windows-x86_64',):
            pin, asset = words[k]
            self.assertRegex(pin, r'^[0-9a-f]{64}$')
            self.assertIn(f'cpython-{words["version"][0]}+{words["release"][0]}-', asset)
            self.assertTrue(asset.endswith('-install_only_stripped.tar.gz'), asset)
        self.assertTrue(words['base'][0].startswith('https://'))


@unittest.skipIf(os.name == 'nt' or not shutil.which('bash') or not shutil.which('git'), 'needs bash and git')
class Pack(Fetch):
    def pack(self, *args, **env):
        kit = self.tmp / 'packed' / 'switchboard-server-kit.tar.gz'
        code, out = self.run_script(INSTALL / 'pack-server-kit.sh', '--out', str(kit.parent), '--no-binaries', '--no-sources', '--no-vendor', *args,
                                    PATH=f'{self.fake}:/usr/bin:/bin:/usr/sbin:/sbin', **env)
        return code, out, kit

    def test_the_kit_carries_python_with_its_checksums_or_is_not_made(self):
        code, out, kit = self.pack('--python', 'mac-arm64 linux-x86_64')
        self.assertEqual(code, 0, out)
        self.assertIn('Python: linux-x86_64, mac-arm64', out)
        with tarfile.open(kit) as tar:
            names, top = tar.getnames(), 'switchboard-server-kit'
            self.assertEqual(sorted(n[len(top) + 1:] for n in names if n.startswith(f'{top}/python/')),
                             ['python/SHA256SUMS', 'python/VERSION', 'python/python-linux-x86_64.tar.gz', 'python/python-mac-arm64.tar.gz'])
            self.assertEqual(tar.extractfile(f'{top}/python/python-mac-arm64.tar.gz').read(), self.data['mac-arm64'])
            self.assertIn(f'{top}/scripts/install/fetch-python.sh', names)
            # VERSION names the files it came with, so a server can tell when they are not all of one version
            for m in (m for m in tar.getmembers() if m.name.endswith(('.py', '/VERSION'))):
                (self.tmp / 'x' / m.name).parent.mkdir(parents=True, exist_ok=True)
                (self.tmp / 'x' / m.name).write_bytes(tar.extractfile(m).read())
            first, code_line = (self.tmp / 'x' / top / 'VERSION').read_text().splitlines()
            self.assertRegex(first, r'^\d+\.\d+\.\d+$')  # no commit id of the repository it was made in
            sys.path.insert(0, str(scripts.ROOT / 'server'))
            import serverctl
            self.assertEqual(code_line, 'code ' + serverctl.codeprint(self.tmp / 'x' / top))
            self.assertIn(f'{top}/scripts/install/python-pins.txt', names)
        # the kit inside the apps is laid out by another script, and says it too
        out_dir = self.tmp / 'appkit'
        code, out = self.run_script(scripts.ROOT / 'native' / 'scripts' / 'server-kit.sh', str(scripts.ROOT), str(out_dir), '', '', '', '--no-vendor')
        self.assertEqual(code, 0, out)
        self.assertEqual((out_dir / 'VERSION').read_text().splitlines()[1], code_line)
        code, out, kit = self.pack('--no-python')
        self.assertEqual(code, 0, out)
        self.assertIn('Python: none', out)
        self.assertIn("can't be updated from the app", out)
        with tarfile.open(kit) as tar:
            self.assertFalse([n for n in tar.getnames() if '/python/' in n])
            self.assertFalse([n for n in tar.getnames() if n.endswith('update.pub')])
        key = 'K' * 43 + '='
        code, out, kit = self.pack('--no-python', SB_UPDATE_PUBKEY=key)
        self.assertEqual(code, 0, out)
        with tarfile.open(kit) as tar:
            self.assertEqual(tar.extractfile('switchboard-server-kit/server/update.pub').read().decode(), key + '\n')
        self.assertNotEqual(self.pack('--no-python', SB_UPDATE_PUBKEY='nonsense')[0], 0)
        next_key = 'L' * 43 + '='
        code, out, kit = self.pack('--no-python', SB_UPDATE_PUBKEY=key, SB_UPDATE_PUBKEY_NEXT=next_key)
        self.assertEqual(code, 0, out)
        with tarfile.open(kit) as tar:
            self.assertEqual(tar.extractfile('switchboard-server-kit/server/update.pub').read().decode().splitlines(),
                             [key, next_key])
        self.assertNotEqual(self.pack('--no-python', SB_UPDATE_PUBKEY=key, SB_UPDATE_PUBKEY_NEXT='bad')[0], 0)
        kit.unlink()
        self.write_pins(mac_arm64='0' * 64)
        shutil.rmtree(self.tmp / 'cache')
        code, out, kit = self.pack('--python', 'mac-arm64')
        self.assertNotEqual(code, 0, out)
        self.assertIn('Python was not added, so no kit was made.', out)
        self.assertFalse(kit.exists())

    def test_bad_wheel_does_not_replace_the_last_complete_kit(self):
        self.shim('curl', '#!/bin/sh\necho broken\n')
        folder = self.tmp / 'packed'
        folder.mkdir()
        old = folder / 'switchboard-server-kit.tar.gz'
        old.write_bytes(b'previous')
        code, out = self.run_script(INSTALL / 'pack-server-kit.sh', '--out', str(folder), '--no-binaries',
                                    '--no-sources', '--no-python', PATH=f'{self.fake}:/usr/bin:/bin:/usr/sbin:/sbin')
        self.assertNotEqual(code, 0, out)
        self.assertIn('Wrong SHA-256', out)
        self.assertEqual(old.read_bytes(), b'previous')
        self.assertEqual(list(folder.iterdir()), [old])

    def test_failed_vendor_download_cleans_up_partial_wheels(self):
        self.shim('curl', '#!/bin/sh\nexit 1\n')
        before = set(self.tmp.iterdir())
        code, out = self.run_script(INSTALL / 'pack-server-kit.sh', '--out', str(self.tmp / 'packed'),
                                    '--no-binaries', '--no-sources', '--no-python', TMPDIR=str(self.tmp),
                                    PATH=f'{self.fake}:/usr/bin:/bin:/usr/sbin:/sbin')
        self.assertNotEqual(code, 0, out)
        self.assertFalse((self.tmp / 'packed/switchboard-server-kit.tar.gz').exists())
        self.assertFalse([p for p in set(self.tmp.iterdir()) - before if p.name.startswith('tmp.')])
        code, out = self.run_script(scripts.ROOT / 'native/scripts/server-kit.sh', scripts.ROOT, self.tmp / 'appkit',
                                    PATH=f'{self.fake}:/usr/bin:/bin:/usr/sbin:/sbin')
        self.assertNotEqual(code, 0, out)
        self.assertFalse((self.tmp / 'appkit').exists())

    def test_what_the_public_copy_leaves_out_is_in_no_kit(self):
        repo = self.tmp / 'repo'
        for d in ('server', 'agent', 'scripts/install'):
            shutil.copytree(scripts.ROOT / d, repo / d, ignore=shutil.ignore_patterns('__pycache__'))
        for f in ('LICENSE', 'branding.toml', 'native/Cargo.toml', 'native/scripts/artifact_paths.py', 'native/scripts/limits.json',
                  'native/crates/sb-core/src/term/schemes.json'):
            (repo / f).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(scripts.ROOT / f, repo / f)
        for folder in ('server/vendor', 'server/.venv', 'scripts/install/.ruff_cache'):
            (repo / folder).mkdir(exist_ok=True)
            (repo / folder / 'stale.txt').write_text('old')
        (repo / 'native/spikes').mkdir()
        (repo / 'native/spikes/try.rs').write_text('fn main() {}\n')
        (repo / 'scripts/public').mkdir()
        (repo / 'scripts/public/paths.txt').write_text('native/\n# a note\n!native/dist/\n!native/spikes/\n!*/__pycache__/*\n')
        git = ['git', '-c', 'user.name=n', '-c', 'user.email=e', '-c', 'commit.gpgsign=false', '-C', str(repo)]
        for args in (['init', '-q'], ['add', '-A'], ['commit', '-qm', 'x']):
            subprocess.run(git + args, check=True, capture_output=True)
        for rules, there in ((True, False), (False, True)):
            if not rules:
                (repo / 'scripts/public/paths.txt').unlink()
            code, out = self.run_script(repo / 'scripts/install/pack-server-kit.sh', '--out', str(self.tmp / 'p'), '--no-binaries',
                                        '--no-vendor', '--no-python', PATH=f'{self.fake}:/usr/bin:/bin:/usr/sbin:/sbin')
            self.assertEqual(code, 0, out)
            with tarfile.open(self.tmp / 'p' / 'switchboard-server-kit.tar.gz') as tar:
                names = tar.getnames()
            self.assertFalse(any(n.endswith('/stale.txt') for n in names))
            self.assertIn('switchboard-server-kit/native/Cargo.toml', names)
            self.assertIn('switchboard-server-kit/branding.toml', names)
            self.assertEqual('switchboard-server-kit/native/spikes/try.rs' in names, there)


if __name__ == '__main__':
    unittest.main()
