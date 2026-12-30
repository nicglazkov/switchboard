"""native/scripts/release.py, the one release command, against a small repository whose build, sign and publish scripts
are stand-ins that write down what they were given. ssh and gh are stand-ins too, so nothing leaves this computer."""
import importlib.util
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = ROOT / 'native' / 'scripts'
CRATES = ('sb-core', 'sb-desktop', 'sb-hub', 'sb-install', 'sb-link', 'sb-mobile', 'sb-node', 'sb-scene')
SECRET = 'hunter2-the-password'

# Every stand-in writes its name and the settings it could see to calls.log. FAIL names the one that has to fail.
NOTE = r'''
. "$(git rev-parse --show-toplevel)/native/scripts/hosts.sh"
for v in SB_SIGN_IDENTITY SB_WIN_SIGN_PASSWORD SB_UPDATE_KEY_FILE SB_PUBLISH_HOST; do sb_host_opt $v || true; done
echo "$(basename "$0") build=${SB_BUILD:-} sign=${SB_SIGN_IDENTITY:+yes} key=${SB_UPDATE_KEY_FILE:+yes} publish=${SB_PUBLISH_HOST:+yes} python=${SB_KIT_PYTHON:-} win=${SB_WIN_SIGN_PASSWORD:+yes} step=${SB_SIGN_STEP:-}" >> "$CALLS"
echo "password ${SB_WIN_SIGN_PASSWORD:-none}"
if [ -f "$FAIL" ] && [ "$(cat "$FAIL")" = "$(basename "$0")" ]; then echo "it broke"; exit 1; fi
if [ -f "$FAIL" ] && [ "$(cat "$FAIL")" = gone ] && [ "${SB_SIGN_STEP:-}" = sign ]; then echo "SB_BUILT_GONE: gone"; exit 1; fi
if [ -f "$FAIL" ] && [ "$(cat "$FAIL")" = "wait $(basename "$0") ${SB_SIGN_STEP:-}" ]; then sleep 300 & echo "$$ $!" > "$WAITS"; wait; fi
export PYTHONPATH="$(git rev-parse --show-toplevel)/native/scripts"
cd "$(git rev-parse --show-toplevel)/native"; mkdir -p dist; S=${SB_SIGN_IDENTITY:+ signed}
'''
KIT_TAR = r'''
python3 - "$1" "$2" "$(cat "$FAIL" 2>/dev/null || true)" <<'PY'
import io, sys, tarfile
from mock_vendor import paths
with tarfile.open(sys.argv[1], 'w:gz') as t:
    for name, text in (('switchboard-server-kit/VERSION', '1.2.3\n'), ('app/server-kit/python/python-x.tar.gz', sys.argv[2]),
                       *((f'switchboard-server-kit/python/python-{k}.tar.gz', 'x') for k in ('mac-arm64', 'mac-x86_64', 'linux-x86_64',
                         'linux-arm64', 'windows-x86_64') if (sys.argv[3], k) != ('python', 'linux-arm64')),
                       *(('app/server-kit/' + p, 'x') for p in paths),
                       *(('switchboard-server-kit/' + p, 'x') for p in paths if sys.argv[3] != 'vendor')):
        i = tarfile.TarInfo(name); i.size = len(text); t.addfile(i, io.BytesIO(text.encode()))
PY
'''
STUBS = {
    'native/scripts/build-linux.sh': NOTE + r'''
for f in Switchboard-linux-x86_64 Switchboard-linux-x86_64.deb switchboard-node-linux switchboard-hub-linux; do echo "$f ${LEAK:-}" > dist/$f; done
printf %s "$SB_BUILD" > dist/Switchboard-linux-x86_64.build
set -- dist/Switchboard-linux-x86_64.tar.gz x''' + KIT_TAR,
    'native/scripts/build-dmg.sh': NOTE + r'''
echo "easy: lowest priority, 5 cores"; echo "easy: waiting for the build Mac, its load is 31.20, over 15"
echo "easy: the build Mac is free, going on"; echo "until ${SB_MAC_EASY_UNTIL:-none}."
python3 -c "
import zipfile, mock_vendor
with zipfile.ZipFile('dist/Switchboard-mac.zip', 'w') as z:
    for p in mock_vendor.paths: z.writestr('S.app/server-kit/' + p, 'x')
    z.writestr('S.app/server-kit/python/p', 'x')"
printf %s "$SB_BUILD" > dist/Switchboard-mac.zip.build; echo node > dist/switchboard-node-mac; echo hub > dist/switchboard-hub-mac
[ "${SB_SIGN_STEP:-}" = sign ] || echo "aa  app ${LEAK:-}" > dist/unsigned-mac.sha256
for f in Switchboard-1.2.3.dmg switchboard-node-mac switchboard-hub-mac; do echo "$f$S" > dist/$f; done
if [ -n "${SB_SIGN_IDENTITY:-}" ]; then
python3 -c "
import zipfile, mock_vendor
with zipfile.ZipFile('dist/Switchboard-mac.zip', 'w') as z:
    for p in mock_vendor.paths: z.writestr('S.app/server-kit/' + p, 'x')
    z.writestr('S.app/server-kit/python/p', 'signed')"
fi''',
    'native/scripts/build-windows.sh': NOTE + r'''
[ "${SB_SIGN_STEP:-}" = sign ] || echo "aa  app ${LEAK:-}" > dist/unsigned-windows.sha256
S=${SB_WIN_SIGN_CERT:+ signed}
for f in Switchboard-Setup-1.2.3.exe switchboard-node.exe switchboard-hub.exe; do echo "$f$S" > dist/$f; done
python3 -c "
import zipfile, mock_vendor
with zipfile.ZipFile('dist/Switchboard-windows.zip', 'w') as z: z.writestr('Switchboard.exe', mock_vendor.embedded())"
printf %s "$SB_BUILD" > dist/Switchboard-windows.zip.build''',
    'scripts/install/pack-server-kit.sh': NOTE + r'''
mkdir -p ../dist/server-kit; cd ../dist/server-kit; echo get > get-server.sh; echo sum > switchboard-server-kit.tar.gz.sha256
set -- switchboard-server-kit.tar.gz "$(cat ../../native/dist/switchboard-node-* | tr '\n' ' ')"''' + KIT_TAR,
    'native/scripts/publish.sh': NOTE + r'''
test -f "$SB_BUDGET_PACKAGES/Switchboard-mac.zip" || exit 1
test "$SB_BUDGET_LAST" = "$SB_RELEASE_DIR/published-budget.json"
''',
}
CHANGELOG_PY = '''import sys
REPO = 'https://github.com/example/public'
def releases(): return [(open(__file__.replace('scripts/changelog.py', 'notes')).read().strip(), [])]
if __name__ == '__main__': sys.exit(0)
'''
EXPORT_PY = '''import subprocess, sys
to = sys.argv[sys.argv.index('--to') + 1]
open(to + '/CHANGELOG.md', 'a').write('x')
subprocess.run(['git', '-c', 'user.name=n', '-c', 'user.email=e', 'commit', '-qam', 'release'], cwd=to, check=True)
'''
# The other computers. The lock is really taken, in a folder that stands in for their home.
SSH = r'''#!/bin/bash
case "$*" in
  *USERPROFILE*switchboard-release.lock*) if [ -f "$THERE/windows" ]; then cat "$THERE/windows"; else echo free; fi ;;
  *switchboard-release.lock*) cd "$THERE" && exec bash -c "${!#}" ;;
  *"df -Pk"*) [ -f "$FULL" ] && echo "d 1 1 1048576 1% /" || echo "d 1 1 99999999999 1% /" ;;
  *"cargo fmt"*) tar -tf - >/dev/null; echo fmt >> "$CALLS"; [ ! -f "$UNFORMATTED" ] || { echo "Diff in lib.rs"; exit 1; } ;;
esac'''
# GitHub's list of releases, each with its own number. What FAIL can name: after the last look at the draft and before it goes
# out, 'replaced' (another run put its own draft there), 'emptied' (somebody deleted the files) and 'stuck' (that, and it can't
# be hidden). Once it is out, 'late' (the first answers lack a file) and 'silent' (no answer). And 'page' (no JSON), 'old
# list' (the list still calls a release that is out a draft).
GH = r'''#!/usr/bin/env python3
import hashlib, json, os, re, sys, urllib.parse
f = os.environ['GH_STATE']; a = sys.argv[1:]
rows = json.load(open(f)) if os.path.exists(f) else []
fail = open(os.environ['FAIL']).read() if os.path.exists(os.environ['FAIL']) else ''
assert a[0] == 'api', a
url = next(x for x in a if '/releases' in x)
method = a[a.index('--method') + 1] if '--method' in a else 'GET'
given = dict(x.split('=', 1) for i, x in enumerate(a) if i and a[i - 1] in ('-f', '-F'))
number = re.search(r'/releases/(\d+)', url)
row = next((r for r in rows if number and r['id'] == int(number[1])), None)
said = None
if method == 'GET': what = 'view' if number else 'list'
elif method == 'DELETE': what = 'delete'
elif '/assets' in url: what = 'upload'
elif method == 'PATCH': what = 'publish' if given['draft'] == 'false' else 'hide'
else: what = 'create'
open(os.environ['CALLS'], 'a').write(f'gh {what}\n')
if number and row is None: sys.exit('gh: Not Found (HTTP 404)')
if fail == 'page' and method == 'GET': print('<html>'); sys.exit()
def new(**more): return {'id': max([r['id'] for r in rows] + [100]) + 1, 'draft': True, 'body': '', 'assets': [], **more}
if what == 'list': said = '\n'.join(json.dumps({**r, 'draft': r['draft'] or fail == 'old list'}) for r in rows)
elif what == 'view':
    seen = f + '.seen'
    if not row['draft'] and fail == 'silent': import time; time.sleep(60)
    late = not row['draft'] and fail == 'late' and (not os.path.exists(seen) or len(open(seen).read()) < 2)
    if late: open(seen, 'a').write('x')
    said = json.dumps({**row, 'assets': row['assets'][1:]} if late else row)
    if row['draft'] and row['assets'] and fail == 'replaced':
        rows = [r for r in rows if r is not row]
        rows.append(new(id=row['id'] + 1, tag_name=row['tag_name'], target_commitish='other'))
    if row['draft'] and row['assets'] and fail in ('emptied', 'stuck'): row['assets'] = row['assets'][:3]
elif what == 'delete': rows.remove(row)
elif what == 'create':
    rows.append(new(tag_name=given['tag_name'], target_commitish=given['target_commitish'], body=open(given['body'][1:]).read()))
    said = str(rows[-1]['id'])
elif what == 'upload':
    if fail == 'upload': sys.exit('no connection')
    data = open(a[a.index('--input') + 1], 'rb').read()
    row['assets'].append({'name': urllib.parse.unquote(url.split('name=')[1]), 'size': len(data), 'state': 'uploaded',
                          'digest': 'sha256:' + hashlib.sha256(data).hexdigest()})
else:
    if what == 'hide' and fail == 'stuck': sys.exit('gh: Bad Gateway (HTTP 502)')
    row['draft'] = given['draft'] == 'true'
json.dump(rows, open(f, 'w'))
if said is not None: print(said)
'''


def openssl3():
    return subprocess.run([os.environ.get('SB_OPENSSL') or 'openssl', 'genpkey', '-algorithm', 'ed25519'],
                          capture_output=True).returncode == 0


@unittest.skipUnless(os.name != 'nt' and shutil.which('git') and shutil.which('bash') and openssl3(), 'needs macOS or Linux, git, bash and OpenSSL 3')
class ReleaseTest(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.tmp = Path(d.name)
        self.repo, self.home = self.tmp / 'repo', self.tmp / 'home'
        self.calls = self.tmp / 'calls.log'
        self.fail, self.full, self.unformatted = self.tmp / 'fail', self.tmp / 'full', self.tmp / 'unformatted'
        (self.home / '.config/switchboard').mkdir(parents=True)
        (self.home / '.config/switchboard/public-denylist.txt').write_text('')
        self.approvals = self.home / '.config/switchboard/release-approvals.json'  # made up, as the whole home is
        bin = self.tmp / 'bin'
        bin.mkdir()
        self.there = self.tmp / 'there'  # the home folder on the build computers
        self.there.mkdir()
        for name, text in (('ssh', SSH), ('gh', GH), ('pgrep', '#!/bin/sh\n[ -f "$THERE/building" ]\n')):
            (bin / name).write_text(text)
            (bin / name).chmod(0o755)
        # The public repository, and the private one with its own origin.
        self.public = self.tmp / 'public.git'
        self.git('init', '-q', '--bare', '-b', 'main', self.public, cwd=self.tmp)
        self.git('clone', '-q', self.public, self.tmp / 'seed', cwd=self.tmp)
        (self.tmp / 'seed/CHANGELOG.md').write_text('old\n')
        self.commit(self.tmp / 'seed')
        self.git('push', '-q', 'origin', 'HEAD:main', cwd=self.tmp / 'seed')
        for name in ('release.py', 'kit_vendor.py', 'artifact_paths.py', 'publish_render.py', 'update-key.sh', 'hosts.sh'):
            self.put('native/scripts/' + name, (SCRIPTS / name).read_text())
        self.put('native/scripts/mock_vendor.py', """
import io, tarfile
from kit_vendor import WHEELS
paths = []
for url, (_, license_name) in WHEELS.items():
    package, version = url.split('/')[-1].split('-')[:2]
    paths.extend(['server/vendor/' + package + '/__init__.py',
                  f'server/vendor/{package}-{version}.dist-info/{license_name}'])
def embedded():
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode='w:gz') as archive:
        for name in paths + ['server/server.py']:
            archive.addfile(tarfile.TarInfo(name))
    return data.getvalue()
""")
        # The release harness simulates a human review. The receipt itself has separate tests.
        self.put('native/scripts/public_review.py', "import sys\nassert len(sys.argv) == 4\n")
        for name, text in STUBS.items():
            self.put(name, 'set -eu\n' + text + '\n')
        self.put('native/scripts/limits.json', (ROOT / 'native/scripts/limits.json').read_text(encoding='utf-8'))
        self.put('scripts/check-budgets.py', """import sys
from pathlib import Path
assert sys.argv[1] == '--release' and sys.argv[2].isdigit()
if '--snapshot' in sys.argv:
    assert Path(sys.argv[sys.argv.index('--packages') + 1]).name == 'out'
    Path(sys.argv[sys.argv.index('--snapshot') + 1]).write_text('candidate measurements')
""")
        self.put('scripts/changelog.py', CHANGELOG_PY)
        self.put('scripts/public/leakscan.py', '')
        self.put('scripts/public/export.py', EXPORT_PY)
        self.put('scripts/install/python-pins.txt', '# kind sha asset\nmac-arm64 aa cpython.tar.gz\nversion 3.13\n')
        self.put('agent/sb.py', 'agent')
        self.put('CHANGELOG.md', '# Changelog\n\n## 1.2.3 (2026-01-02)\n\n### Added\n\n- A thing.\n\n## 1.2.2 (2026-01-01)\n')
        self.version('1.2.3')
        self.git('init', '-q', '-b', 'main', cwd=self.repo)
        self.commit(self.repo)
        self.git('init', '-q', '--bare', '-b', 'main', self.tmp / 'origin.git', cwd=self.tmp)
        self.git('remote', 'add', 'origin', self.tmp / 'origin.git', cwd=self.repo)
        self.git('push', '-q', 'origin', 'main', cwd=self.repo)
        self.hosts = {'SB_LINUX_HOST': 'you@192.0.2.10', 'SB_MAC_BUILD_HOST': 'you@192.0.2.11',
                      'SB_WINDOWS_BUILD_HOST': 'you@192.0.2.12'}
        self.env = {'PATH': f'{bin}:{os.environ["PATH"]}', 'HOME': str(self.home), 'SB_RELEASE_DIR': str(self.tmp / 'work'),
                    'CALLS': str(self.calls), 'FAIL': str(self.fail), 'FULL': str(self.full),
                    'UNFORMATTED': str(self.unformatted), 'THERE': str(self.there), 'WAITS': str(self.tmp / 'waits'), 'GH_STATE': str(self.tmp / 'gh.json'), 'SB_GITHUB_LIMIT': '5',
                    'GIT_CONFIG_COUNT': '1', 'GIT_CONFIG_KEY_0': f'url.{self.public}.insteadOf',
                    'GIT_CONFIG_VALUE_0': 'https://github.com/example/public.git',
                    **({'SB_OPENSSL': os.environ['SB_OPENSSL']} if os.environ.get('SB_OPENSSL') else {})}

    def git(self, *args, cwd):
        subprocess.run(['git', *map(str, args)], cwd=cwd, check=True, capture_output=True)

    def commit(self, repo):
        self.git('add', '-A', cwd=repo)
        self.git('-c', 'user.name=n', '-c', 'user.email=e', 'commit', '-qm', 'x', cwd=repo)

    def put(self, name, text):
        p = self.repo / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)

    def version(self, cargo, lock=None, notes=None):
        self.put('native/Cargo.toml', f'[workspace.package]\nversion = "{cargo}"\n')
        self.put('native/Cargo.lock', '\n'.join(f'[[package]]\nname = "{c}"\nversion = "{lock or cargo}"\n' for c in CRATES)
                 + '\n[[package]]\nname = "serde"\nversion = "1.0.0"\nsource = "registry"\nchecksum = "ab12"\n')
        self.put('notes', notes or cargo)

    def real_settings(self):
        key = self.home / 'update.pem'
        out = subprocess.run(['bash', SCRIPTS / 'update-key.sh', key], capture_output=True, text=True, check=True,
                             env={**os.environ, **self.env}).stdout
        self.hosts.update(SB_UPDATE_KEY_FILE=str(key), SB_UPDATE_PUBKEY=out.strip().split('SB_UPDATE_PUBKEY=')[1],
                          SB_SIGN_IDENTITY='Developer ID Application: Example', SB_NOTARY_PROFILE='notary-example',
                          SB_WIN_SIGN_CERT='C:/cert.pfx', SB_WIN_SIGN_PASSWORD=SECRET, SB_PUBLISH_HOST='you@192.0.2.13',
                          SB_PUBLISH_BASE='http://192.0.2.13/app')

    def cmd(self, *args):
        (self.home / '.config/switchboard/build-hosts.env').write_text(''.join(f"{k}='{v}'\n" for k, v in self.hosts.items()))
        return [sys.executable, str(self.repo / 'native/scripts/release.py'), *args]

    def release(self, *args, code=0, **env):
        r = subprocess.run(self.cmd(*args), env={**self.env, **env}, capture_output=True, text=True, cwd=self.tmp)
        self.assertEqual(r.returncode, code, r.stdout + r.stderr)
        return r.stdout + r.stderr

    def head(self):
        return subprocess.run(['git', 'rev-parse', 'HEAD'], cwd=self.repo, capture_output=True, text=True).stdout.strip()

    def pushed(self):
        return int(subprocess.run(['git', 'rev-list', '--count', 'main'], cwd=self.public, capture_output=True, text=True).stdout)

    def on_github(self):
        return json.loads((self.tmp / 'gh.json').read_text())

    def approve(self, typed, *args, **env):
        """In a terminal, the way a person does it."""
        import pty  # (Windows has none)
        master, slave = pty.openpty()
        p = subprocess.Popen(self.cmd('approve', *args), env={**self.env, **env}, stdin=slave, stdout=slave, stderr=subprocess.PIPE, cwd=self.tmp)
        os.close(slave)
        os.write(master, (typed + '\n').encode())
        said = b''
        try:
            while got := os.read(master, 4096):  # (nothing on a Mac: the other end closed)
                said += got
        except OSError:
            pass  # the other end closed
        p.wait()
        p.stderr.close()
        os.close(master)
        return p.returncode, said.decode()

    def called(self):
        lines = self.calls.read_text().splitlines() if self.calls.exists() else []
        self.calls.write_text('')
        return lines

    def names(self):
        return [line.split()[0] for line in self.called()]

    def folder(self, kind='practice'):
        return next((self.tmp / 'work').glob(f'1.2.3-*-{kind}'))

    # -- practice --

    def test_practice_builds_everything_and_signs_and_publishes_nothing(self):
        self.real_settings()  # even with every key there
        said = self.release()
        calls = self.called()
        self.assertEqual([c.split()[0] for c in calls], ['fmt', 'build-linux.sh', 'build-dmg.sh',
                                                         'build-windows.sh', 'pack-server-kit.sh'])
        for c in calls[1:]:
            self.assertIn('sign= key= publish= python=1', c)
        self.assertEqual(len({c.split()[1] for c in calls[1:]}), 1)  # one build id for all of it
        out = self.folder() / 'out'
        parts = json.loads((out / 'parts.json').read_text())
        self.assertEqual((parts['version'], parts['practice']), ('1.2.3', True))
        for p in out.iterdir():
            self.assertNotIn(self.head()[:7].encode(), p.read_bytes(), p.name)
        self.assertEqual(json.loads((self.folder() / 'state.json').read_text())['commit'], self.head())
        self.assertIn({'name': 'serde', 'version': '1.0.0', 'sha256': 'ab12'}, parts['made_from']['rust_crates'])
        self.assertEqual(parts['made_from']['python'], [{'file': 'cpython.tar.gz', 'sha256': 'aa'}])
        listed = [f['file'] for f in parts['files']]
        self.assertEqual(sorted([*listed, 'parts.json', 'SHA256SUMS']), sorted(os.listdir(out)))
        for need in ('Switchboard-1.2.3.dmg', 'Switchboard-Setup-1.2.3.exe', 'switchboard-server-kit.tar.gz', 'sb.py'):
            self.assertIn(need, listed)
        self.assertEqual((out / 'SHA256SUMS').read_text().count('\n'), len(listed) + 1)
        self.assertEqual(self.pushed(), 1)
        self.assertIn('nothing is signed or published', said)

    def test_waiting_for_the_build_mac_is_said_and_has_one_limit(self):
        before = int(time.time())
        said = self.release('--only', 'mac')
        self.assertRegex(said, r"(?m)^ {9}\d\d:\d\d waiting for the build Mac, its load is 31\.20, over 15$")
        self.assertRegex(said, r"(?m)^ {9}\d\d:\d\d the build Mac is free, going on$")
        self.assertNotIn('priority', said)
        until = re.findall(r'(?m)^until (\d+)\.$', (self.folder('practice-mac') / 'logs/mac.log').read_text())
        self.assertEqual((len(until), len(set(until))), (1, 1))
        self.assertAlmostEqual(int(until[0]) - before, 4 * 3600, delta=60)

    def test_only_linux(self):
        del self.hosts['SB_MAC_BUILD_HOST'], self.hosts['SB_WINDOWS_BUILD_HOST']
        self.release('--only', 'linux')
        self.assertEqual(self.names(), ['fmt', 'build-linux.sh', 'pack-server-kit.sh'])
        self.release('--real', '--only', 'linux', code=2)

    def test_it_carries_on_after_a_failure_without_repeating(self):
        self.fail.write_text('build-windows.sh')
        said = self.release(code=1)
        self.assertIn('stopped at: build for Windows', said)
        self.assertIn('it broke', said)
        first = self.called()
        self.fail.unlink()
        self.release()
        second = self.called()
        self.assertEqual([c.split()[0] for c in second], ['build-windows.sh', 'pack-server-kit.sh'])
        self.assertEqual(second[0].split()[1], first[1].split()[1])  # still the same build id
        self.release()
        self.assertEqual(self.names(), [])

    def test_a_file_that_changed_is_made_again_with_what_was_made_from_it(self):
        self.fail.write_text('pack-server-kit.sh')
        self.release(code=1)
        self.fail.unlink()
        self.called()
        (self.folder() / 'source/native/dist/switchboard-node.exe').write_text('something else')
        self.assertIn('switchboard-node.exe changed or is gone', self.release())
        self.assertEqual(self.names(), ['build-windows.sh', 'pack-server-kit.sh'])

    def test_it_uses_the_commit_and_not_the_working_folder(self):
        self.put('native/scripts/build-linux.sh', 'exit 1')
        self.assertIn('not committed', self.release('--only', 'linux'))

    # -- what stops it --

    def test_missing_settings_and_wrong_versions_stop_it_before_the_first_step(self):
        self.version('1.2.3', lock='1.2.2', notes='1.2.1')
        self.commit(self.repo)
        del self.hosts['SB_LINUX_HOST']
        said = self.release(code=2)
        for need in ('SB_LINUX_HOST is not set', 'Cargo.lock has another version', 'newest release notes', 'for 1.2.1, not 1.2.3'):
            self.assertIn(need, said)
        self.assertEqual(self.names(), [])
        self.assertIn('you asked for 1.2.4', self.release('--version', '1.2.4', code=2))

    def test_a_full_build_computer_stops_it(self):
        self.full.write_text('')
        self.assertIn('has 1 GB free', self.release(code=2))

    def test_unformatted_code_stops_it_before_a_build(self):
        self.unformatted.write_text('')
        self.assertIn('Diff in lib.rs', self.release(code=1))
        self.assertEqual(self.names(), ['fmt'])

    def test_a_home_folder_path_stops_it_before_anything_is_signed(self):
        self.real_settings()
        said = self.release('--real', code=1, LEAK='/home/' + 'somebody/src/x.rs')
        self.assertIn('stopped at: every part is there', said)
        self.assertNotIn('somebody', said)
        self.assertFalse([c for c in self.called() if 'sign=yes' in c or 'key=yes' in c])

    def test_a_real_release_needs_the_signing_settings_and_a_commit_on_main(self):
        self.put('new', 'x')
        self.commit(self.repo)
        said = self.release('--real', code=2)
        for need in ('SB_UPDATE_KEY_FILE is not set', 'SB_SIGN_IDENTITY is not set', 'SB_PUBLISH_HOST is not set',
                     'the commit is not on main'):
            self.assertIn(need, said)
        self.assertEqual(self.names(), [])

    # -- the real thing, with stand-ins --

    def test_a_real_release_waits_for_a_person_then_signs_and_publishes(self):
        self.real_settings()
        self.assertIn('The owner has to approve it', self.release('--real', code=3))
        self.assertFalse([c for c in self.called() if 'sign=yes' in c or 'key=yes' in c or 'gh create' in c])
        self.release('--real', code=3)  # asking again changes nothing
        self.assertIn('a person has to do this in a terminal', self.release('approve', code=2))
        for agent in ('CLAUDECODE', 'CODEX_THREAD_ID'):
            code, said = self.approve('1.2.3', **{agent: '1'})
            self.assertEqual(code, 2, said)
        self.assertEqual(self.approve('yes')[0], 1)
        self.release('--real', code=3)
        self.called()
        self.assertEqual(self.approve('1.2.3')[0], 0)
        self.assertIn('exactly as it was built', self.release('status', '--real'))

        self.fail.write_text('vendor')
        self.assertIn('Missing kit file', self.release('--real', code=1))
        signed = [c for c in self.called() if not c.startswith('gh')]
        self.assertEqual([c.split()[0] for c in signed], ['build-dmg.sh', 'build-windows.sh', 'pack-server-kit.sh'])
        # Each script gets the keys it needs and no others.
        self.assertEqual([[w for w in c.split() if w.endswith('=yes')] for c in signed], [['sign=yes'], ['win=yes'], ['sign=yes']])
        for c in signed[:2]:  # what was built is signed, and nothing is built again
            self.assertIn('step=sign', c)
        self.fail.write_text('python')  # a kit with one of its five Pythons missing
        self.assertIn('the server kit has no Python for linux-arm64', self.release('--real', code=1))
        self.assertEqual([c.split()[0] for c in self.called() if not c.startswith('gh')], ['pack-server-kit.sh'])
        self.fail.write_text('publish.sh')
        self.assertIn('stopped at: the download page', self.release('--real', code=1))
        calls = [c for c in self.called() if not c.startswith(('gh list', 'gh view'))]
        # The page is last, when everything it names is out.
        self.assertEqual([c.split(' build=')[0] for c in calls],
                         ['pack-server-kit.sh', 'gh create', *['gh upload'] * 18, 'gh publish', 'publish.sh'])
        self.assertEqual(self.pushed(), 2)
        self.assertIn('publish=yes', calls[-1])
        self.assertIn(' win= ', calls[-1])
        self.assertFalse([c for c in calls[:-1] if 'publish=yes' in c])
        baseline = self.tmp / 'work' / 'published-budget.json'
        self.assertFalse(baseline.exists())
        self.fail.unlink()
        said = self.release('--real')
        self.assertEqual(baseline.read_text(), 'candidate measurements')
        for f in ('ci.yml', 'docs.yml'):
            self.assertIn(f'gh workflow run {f} --ref main', said)
        self.assertEqual([c for c in self.called() if c != 'gh list'], [calls[-1]])

        out = self.folder('release') / 'out'
        self.assertIn('signed', (out / 'switchboard-node-mac').read_text())
        self.assertTrue((out / 'latest.json.sig').is_file())
        [gh] = self.on_github()
        self.assertFalse(gh['draft'])
        self.assertEqual(sorted(a['name'] for a in gh['assets']), sorted(os.listdir(out)))
        self.assertIn('- A thing.', (self.folder('release') / 'notes.md').read_text())
        # No key, password or address stays behind in the logs or the folder's settings.
        logs = ''.join(p.read_text() for p in (self.folder('release') / 'logs').iterdir())
        self.assertIn('password <SB_WIN_SIGN_PASSWORD>', logs)
        for hidden in (SECRET, '192.0.2.', 'PRIVATE KEY'):
            self.assertNotIn(hidden, logs)
        self.assertFalse((self.folder('release') / 'hosts.env').exists())
        self.release('--real')
        self.assertEqual([c for c in self.called() if not c.startswith(('gh list', 'gh view'))], [])

    def test_an_approval_is_for_exactly_what_was_built(self):
        self.real_settings()
        self.release('--real', code=3)
        self.assertEqual(self.approve('1.2.3')[0], 0)
        (self.folder('release') / 'source/native/dist/switchboard-node-linux').write_text('another one')
        self.fail.write_text('build-linux.sh')
        self.release('--real', code=1)
        self.fail.unlink()
        said = self.release('--real', code=3, LEAK='different')
        self.assertIn('has to approve', said)
        self.assertFalse([c for c in self.called() if 'sign=yes' in c])

    def test_the_owner_approves_a_batch_before_it_is_built(self):
        self.real_settings()
        for args, need in ((('--versions', '1.2'), 'not a version'), (('--until', 'soon'), 'takes a day'),
                           (('--until', '2020-01-01'), 'is over'), (('--versions', '1.2.3'), 'in a terminal')):
            self.assertIn(need, self.release('approve', *args, code=2))
        self.assertEqual(self.approve('1.2.3', '--versions', '1.2.3,1.2.4')[0], 1)
        self.assertFalse(self.approvals.exists())
        self.assertEqual(self.approve('1.2.3 1.2.4', '--versions', '1.2.3,1.2.4')[0], 0)
        self.assertEqual(self.approvals.stat().st_mode & 0o777, 0o600)
        self.release('--real')
        kept = json.loads((self.folder('release') / 'state.json').read_text())['approval']
        self.assertEqual(kept['id'], json.loads(self.approvals.read_text())[0]['id'])  # it says which one it used

    def test_what_an_approval_covers(self):
        spec = importlib.util.spec_from_file_location('release_cmd', SCRIPTS / 'release.py')
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        for row, want in (({'versions': ['1.2.3']}, True), ({'versions': ['1.2.4']}, False),
                          ({'until': '2027-01-31'}, True), ({'until': '2027-01-30'}, False),
                          ({'versions': ['1.2.3'], 'until': '2027-01-30'}, False),
                          ({'version': '1.2.3', 'built': 'aa'}, True), ({'version': '1.2.3', 'built': 'bb'}, False),
                          ({}, False)):
            self.assertEqual(mod.covers(row, '1.2.3', 'aa', '2027-01-31'), want, row)

    def test_the_runs_own_notes_are_no_approval(self):
        self.real_settings()
        self.release('--real', code=3)
        f = self.folder('release') / 'state.json'
        state = json.loads(f.read_text())
        state['done']['approve'] = 'now'
        state['approval'] = state['approved'] = {'id': 'x', 'versions': ['1.2.3'], 'day': '2026-01-01'}
        f.write_text(json.dumps(state))
        self.called()
        self.assertIn('no approval', self.release('--real', code=3))
        self.assertFalse([c for c in self.called() if 'sign=yes' in c])
        self.approvals.write_text('{broken')
        self.assertIn('nothing counts as approved', self.release('--real', code=1))

    def test_it_asks_again_before_anything_goes_out(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        self.fail.write_text('vendor')
        self.release('--real', code=1)
        self.fail.unlink()
        self.called()
        self.approvals.unlink()  # taken back
        self.release('--real', code=3)
        self.assertFalse([c for c in self.called() if c.startswith(('gh create', 'publish.sh'))])
        self.assertEqual(self.pushed(), 1)

    def test_a_batch_that_ends_halfway_does_not_leave_half_a_release(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        self.fail.write_text('publish.sh')
        self.release('--real', code=1)
        self.fail.unlink()
        rows = json.loads(self.approvals.read_text())
        f = self.folder('release') / 'state.json'
        state = json.loads(f.read_text())
        rows[0]['until'] = state['approval']['day'] = '2026-01-01'
        self.approvals.write_text(json.dumps(rows))
        f.write_text(json.dumps(state))
        self.release('--real')

    def test_stopped_right_after_the_github_release_it_still_finishes(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        self.fail.write_text('publish.sh')
        self.release('--real', code=1)
        self.fail.unlink()
        f = self.folder('release') / 'state.json'
        state = json.loads(f.read_text())
        state['done'].pop('github', None)  # it was out, and that could not be written down any more
        f.write_text(json.dumps(state))
        gh = self.tmp / 'gh.json'
        was = gh.read_text()
        other = json.loads(was)
        other[0]['assets'][0]['size'] += 1
        gh.write_text(json.dumps(other))
        self.assertIn('its files are not the ones here', self.release('--real', code=1))
        gh.write_text(was)
        self.called()
        self.release('--real')
        self.assertEqual([c.split(' build=')[0] for c in self.called() if not c.startswith(('gh list', 'gh view'))], ['publish.sh'])

    def test_when_the_built_files_are_gone_they_are_built_again(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        self.fail.write_text('gone')
        self.assertIn('The next run builds them again', self.release('--real', code=1))
        self.fail.unlink()
        self.called()
        self.release('--real')
        self.assertEqual([c.split()[-1] for c in self.called() if c.startswith('build-dmg.sh')], ['step=build', 'step=sign'])

    def test_a_draft_from_an_earlier_commit_is_not_reused(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        self.fail.write_text('upload')
        self.assertIn('no connection', self.release('--real', code=1))
        self.fail.unlink()
        [old] = self.on_github()
        old['assets'] = [{'name': 'left-over.txt', 'size': 1}]
        (self.tmp / 'gh.json').write_text(json.dumps([old]))
        shutil.move(self.folder('release'), self.tmp / 'first')
        self.put('agent/sb.py', 'the fix')
        self.put('CHANGELOG.md', (self.repo / 'CHANGELOG.md').read_text().replace('A thing.', 'A fixed thing.'))
        self.commit(self.repo)
        self.git('push', '-q', 'origin', 'main', cwd=self.repo)
        self.assertIn('is made again', self.release('--real'))
        [out] = self.on_github()
        main = subprocess.run(['git', 'rev-parse', 'main'], cwd=self.public, capture_output=True, text=True).stdout.strip()
        self.assertNotEqual(old['target_commitish'], main)
        self.assertEqual((out['target_commitish'], out['draft']), (main, False))
        self.assertIn('A fixed thing.', out['body'])
        self.assertNotIn('left-over.txt', [a['name'] for a in out['assets']])

    def test_a_tag_that_is_there_already_on_another_commit_stops_it(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        self.git('-c', 'tag.gpgsign=false', 'tag', 'v1.2.3', 'main', cwd=self.public)
        self.assertIn('the tag v1.2.3 is there already', self.release('--real', code=1))
        self.assertFalse([c for c in self.called() if c.startswith('gh create')])

    def test_a_run_that_only_has_to_publish_needs_the_build_computers_too(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        for stops_at in ('upload', 'publish.sh'):
            with self.subTest(stops_at):
                self.fail.write_text(stops_at)
                self.release('--real', code=1)
                self.fail.unlink()
                was = self.on_github()
                for name in ('src/switchboard-release.lock', 'windows'):  # a release from another computer
                    (self.there / name).write_text('busy')
                    self.called()
                    self.assertIn('another release is using the build computer', self.release('--real', code=1))
                    self.assertEqual([c for c in self.called() if not c.startswith(('gh list', 'gh view'))], [])
                    self.assertEqual(self.on_github(), was)
                    (self.there / name).unlink()
        self.release('--real')
        self.assertFalse((self.there / 'src/switchboard-release.lock').exists())

    def test_a_release_without_all_its_files_never_stays_out(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        for what, need in (('replaced', 'HTTP 404'), ('emptied', 'hidden again')):  # whatever the lock did not stop
            with self.subTest(what):
                self.fail.write_text(what)
                self.assertIn(need, self.release('--real', code=1))
                self.assertEqual([r for r in self.on_github() if not r['draft']], [])
                self.assertNotIn('publish.sh', self.names())
        self.fail.unlink()
        self.release('--real')
        [out] = self.on_github()
        self.assertEqual((out['draft'], len(out['assets'])), (False, 18))

    def test_a_late_answer_does_not_hide_a_whole_release(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        self.fail.write_text('late')
        self.release('--real')
        self.assertNotIn('gh hide', self.called())
        self.assertFalse(self.on_github()[0]['draft'])

    def test_a_release_that_can_not_be_hidden_is_said_to_be_out_by_every_run(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        for _ in range(2):
            self.fail.write_text('stuck')
            said = self.release('--real', code=1)
            self.assertRegex(said, r'v1\.2\.3 is public .*without all its files')
            self.assertIn('gh api --method PATCH repos/example/public/releases/101 -F draft=true', said)
            self.assertNotIn('publish.sh', self.names())
        self.fail.unlink()
        rows = self.on_github()
        rows[0]['draft'] = True  # what that command does
        (self.tmp / 'gh.json').write_text(json.dumps(rows))
        self.release('--real')
        self.assertEqual([(r['draft'], len(r['assets'])) for r in self.on_github()], [(False, 18)])

    def test_no_answer_and_an_odd_one_from_github_are_said_in_words(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        for what, words in (('page', 'could not be read'), ('silent', 'did not answer')):
            self.fail.write_text(what)
            said = self.release('--real', code=1)
            self.assertIn(words, said)
            self.assertNotIn('Traceback', said)
        self.assertIn('v1.2.3 is public', said)
        self.assertFalse(self.on_github()[0]['draft'], 'not known to be wrong, so it stays')
        self.fail.unlink()
        self.release('--real')

    def test_a_release_that_is_out_is_never_deleted(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        self.fail.write_text('publish.sh')
        self.release('--real', code=1)
        state = self.folder('release') / 'state.json'
        was = json.loads(state.read_text())
        was['done'].pop('github')  # (killed right after it went out)
        state.write_text(json.dumps(was))
        self.fail.write_text('old list')
        self.called()
        self.release('--real')
        self.assertNotIn('gh delete', self.called())
        self.assertEqual([r['id'] for r in self.on_github()], [101])

    def test_a_file_that_is_missing_here_stops_it_before_anything_goes_out(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        self.fail.write_text('upload')
        self.release('--real', code=1)
        self.fail.unlink()
        f = self.folder('release') / 'state.json'
        state = json.loads(f.read_text())
        del state['files']['out/switchboard-node.exe']  # (as if no step had ever made it)
        f.write_text(json.dumps(state))
        (self.folder('release') / 'out/switchboard-node.exe').unlink()
        self.called()
        self.assertIn('switchboard-node.exe', self.release('--real', code=1))
        self.assertEqual([c for c in self.called() if not c.startswith(('gh list', 'gh view'))], [])

    def test_an_older_version_is_not_published_over_a_newer_one(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        self.fail.write_text('publish.sh')
        self.release('--real', code=1)
        self.fail.unlink()
        gh = self.tmp / 'gh.json'
        ours = self.on_github()
        newer = {'id': 500, 'tag_name': 'v1.2.10', 'draft': True, 'target_commitish': 'x', 'body': '', 'assets': []}
        gh.write_text(json.dumps([{**newer, 'draft': False}, *ours]))
        self.called()
        self.assertIn('1.2.10 is out already', self.release('--real', code=2))
        self.assertNotIn('publish.sh', self.names())
        gh.write_text(json.dumps([newer, *ours]))  # one that is not out does not count
        self.release('--real')
        self.assertIn('publish.sh', self.names())
        gh.write_text(json.dumps([{**newer, 'draft': False}, *ours]))
        self.assertIn('finished', self.release('--real'))

    # -- stopped from outside --

    def start(self, waits_at, *args):
        """A release that is in the middle of the named script."""
        self.fail.write_text('wait ' + waits_at)
        waits = self.tmp / 'waits'
        waits.unlink(missing_ok=True)
        was_hup = signal.signal(signal.SIGHUP, signal.SIG_DFL)
        try:
            p = subprocess.Popen(self.cmd(*args), env=self.env, cwd=self.tmp, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                                 text=True, start_new_session=True)
        finally:
            signal.signal(signal.SIGHUP, was_hup)
        self.addCleanup(lambda: (self.end(p), p.wait(), p.stderr.close()))
        until = time.monotonic() + 90
        while True:
            try:
                record = waits.read_text()
            except FileNotFoundError:
                record = ''
            if record.endswith('\n'):
                break
            self.assertTrue(p.poll() is None and time.monotonic() < until, 'it never got there')
            time.sleep(0.05)
        self.fail.unlink()
        return p, [int(x) for x in record.split()]

    def end(self, p):
        try:
            os.killpg(p.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass

    def with_password(self):
        """Every file that has the signing password in it, but the owner's own hosts file."""
        own = self.home / '.config/switchboard/build-hosts.env'
        return [str(p) for p in self.tmp.rglob('*') if p != own and p.is_file() and SECRET.encode() in p.read_bytes()]

    def test_the_signing_password_is_never_in_a_file(self):
        self.real_settings()
        self.approve('1.2.3', '--versions', '1.2.3')
        for sig in (signal.SIGHUP, signal.SIGTERM, signal.SIGINT, signal.SIGKILL):
            with self.subTest(sig.name):
                p, programs = self.start('build-windows.sh sign', '--real')
                self.assertEqual(self.with_password(), [])  # not even while it signs
                os.kill(p.pid, sig)
                p.wait(30)
                self.assertEqual(self.with_password(), [])
                if sig == signal.SIGKILL:
                    self.end(p)  # (nothing can tidy up after that one)
                    continue
                self.assertEqual(p.returncode, 1)
                self.assertIn('Run the same command again', p.stderr.read())
                until = time.monotonic() + 10
                while any(self.runs(x) for x in programs) and time.monotonic() < until:
                    time.sleep(0.05)
                self.assertEqual([x for x in programs if self.runs(x)], [])  # what it started has ended too
                self.assertFalse((self.there / 'src/switchboard-release.lock').exists())
        self.release('--real')  # and it carries on, also after the hard kill
        self.assertFalse((self.there / 'src/switchboard-release.lock').exists())

    def runs(self, pid):
        r = subprocess.run(['ps', '-o', 'stat=', '-p', str(pid)], capture_output=True, text=True)
        return bool(r.stdout.strip()) and not r.stdout.strip().startswith('Z')

    def test_a_password_an_earlier_version_left_is_deleted(self):
        left = self.tmp / 'work/1.0.0-0123456789-release/hosts.env'
        left.parent.mkdir(parents=True)
        left.write_text(SECRET)
        self.release('status')
        self.assertFalse(left.exists())

    # -- one at a time --

    def test_a_second_run_of_any_kind_is_refused_while_one_is_going(self):
        self.start('build-linux.sh ')
        self.called()
        for args in ((), ('--only', 'linux'), ('clean',)):
            said = self.release(*args, code=2)
            self.assertIn('another release.py is running', said)
            self.assertIn('practice of 1.2.3', said)
        self.assertEqual(self.names(), [])

    def test_a_run_from_another_computer_keeps_this_one_off_the_build_folders(self):
        lock = self.there / 'src/switchboard-release.lock'
        lock.parent.mkdir()
        lock.write_text('somebody else')
        said = self.release('--only', 'linux', code=1)
        self.assertIn('stopped at: build for Linux', said)
        self.assertIn('another release is using the build computer for linux', said)
        self.assertEqual(self.names(), ['fmt'])
        self.assertEqual(lock.read_text(), 'somebody else')
        lock.unlink()
        (self.there / 'building').write_text('')
        self.assertIn('is still building there', self.release('--only', 'linux', code=1))
        (self.there / 'building').unlink()
        (self.there / 'windows').write_text('busy')
        self.assertIn('stopped at: build for Windows', self.release(code=1))
        self.assertFalse(lock.exists())
        self.assertNotIn('build-windows.sh', self.names())

    # -- what stays behind --

    def test_a_finished_practice_keeps_only_what_it_made(self):
        self.release()
        self.assertEqual(sorted(p.name for p in self.folder().iterdir()), ['logs', 'out', 'state.json'])
        self.called()
        self.assertIn('finished', self.release())
        self.assertEqual(self.names(), [])
        (self.folder() / 'out/sb.py').write_text('changed')
        self.release()
        self.assertIn('build-linux.sh', self.names())

    def test_clean_removes_practices_and_keeps_what_a_real_release_needs(self):
        self.release('--only', 'linux')
        self.real_settings()
        self.release('--real', code=3)
        rel = self.folder('release')
        said = self.release('clean')
        self.assertIn('not finished', said)
        self.assertEqual([p.name for p in (self.tmp / 'work').iterdir()], [rel.name])
        self.assertTrue((rel / 'source').is_dir())
        self.approve('1.2.3')
        (rel / 'source/native/dist/symbols/1.2.3-1').mkdir(parents=True)
        (rel / 'source/native/dist/symbols/1.2.3-1/a.debug').write_text('x')
        self.release('--real')
        (self.tmp / 'work/mine').mkdir()
        unowned = self.tmp / 'work/1.2.3-0123456789-practice'
        unowned.mkdir()
        (unowned / 'state.json').write_text('{}')
        self.release('clean')
        self.release('clean')
        self.assertTrue((rel / 'symbols/1.2.3-1/a.debug').is_file())
        self.assertTrue((rel / 'out/latest.json.sig').is_file())
        self.assertTrue((self.tmp / 'work/mine').is_dir())
        self.assertTrue(unowned.is_dir())
        self.assertFalse((rel / 'source').exists() or (rel / 'public').exists())
        self.called()
        self.release('--real')  # it is out: nothing is made again
        self.assertEqual([c for c in self.called() if not c.startswith(('gh list', 'gh view'))], [])

    def test_clean_keeps_changed_practice_and_copied_release_record(self):
        self.release()
        practice = self.folder()
        mine = practice / 'later.txt'
        mine.write_text('keep')
        other = practice.with_name(practice.name + '-linux')
        other.mkdir()
        shutil.copyfile(practice / 'state.json', other / 'state.json')
        self.release('clean')
        self.assertTrue(other.exists())
        self.assertTrue(mine.exists())

    def test_clean_keeps_both_symbol_sets(self):
        self.real_settings()
        self.release('--real', code=3)
        self.approve('1.2.3')
        rel = self.folder('release')
        for root, text in [(rel, 'first'), (rel / 'source/native/dist', 'second')]:
            path = root / 'symbols/same/a.debug'
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
        self.release('--real')
        (rel / 'source').mkdir()
        (rel / 'source/mine').write_text('keep')
        self.release('clean')
        self.assertTrue((rel / 'source/mine').exists())
        self.assertEqual({p.read_text() for p in (rel / 'symbols').rglob('a.debug')}, {'first', 'second'})

    def test_failed_checkout_only_removes_its_own_scratch(self):
        from unittest import mock
        spec = importlib.util.spec_from_file_location('release_scratch', SCRIPTS / 'release.py')
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        previous = self.tmp / 'source'
        previous.mkdir()
        run = mock.Mock(dir=str(self.tmp), src=str(previous), commit='example')

        def interrupted(*args):
            Path(args[-1]).mkdir()
            raise OSError('interrupted')

        with mock.patch.object(mod, 'git', interrupted), self.assertRaises(OSError):
            mod.Release.do_source(run)
        self.assertTrue(previous.is_dir())
        self.assertEqual(list(self.tmp.glob('checkout-*')), [])

    def test_a_real_release_runs_the_release_script_of_its_own_commit(self):
        self.real_settings()
        head = self.head()
        self.put('native/scripts/release.py', (SCRIPTS / 'release.py').read_text() + '\n# changed\n')
        self.assertIn('not committed', self.release('--real', '--commit', head, code=2))
        self.commit(self.repo)
        self.git('push', '-q', 'origin', 'main', cwd=self.repo)
        self.assertIn(f'check out {head[:10]} first', self.release('--real', '--commit', head, code=2))
        self.assertEqual(self.names(), [])

    def test_the_private_commit_id_stops_it(self):
        head = self.head()
        for shown in (head, head[:7], head[:10]):
            said = self.release('--only', 'linux', code=1, LEAK=f'({shown})')
            self.assertIn('stopped at: checksums and the parts list', said)
            self.assertIn('private commit id', said)
            shutil.rmtree(self.tmp / 'work')

    def test_mac_zip_signature_rejects_ad_hoc_and_accepts_developer_id(self):
        import zipfile
        from unittest import mock
        spec = importlib.util.spec_from_file_location('release_sig', SCRIPTS / 'release.py')
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        zp = self.tmp / 'Switchboard-mac.zip'
        with zipfile.ZipFile(zp, 'w') as z:
            z.writestr('Switchboard.app/Contents/MacOS/Switchboard', b'\xcf\xfa\xed\xfe')

        def fake_run(info):
            def run(cmd, **kw):
                if cmd[0] == 'ditto':
                    return mock.Mock(returncode=0, stdout='', stderr='')
                if cmd[:2] == ['codesign', '--verify']:
                    return mock.Mock(returncode=0, stdout='', stderr='')
                return mock.Mock(returncode=0, stdout='', stderr=info)
            return run

        with mock.patch.object(mod.sys, 'platform', 'darwin'), \
                mock.patch.object(mod.shutil, 'which', lambda x: f'/usr/bin/{x}'):
            with mock.patch.object(mod.subprocess, 'run', fake_run('Signature=adhoc\nTeamIdentifier=not set\n')):
                with self.assertRaisesRegex(mod.Stop, 'ad hoc signed'):
                    mod.verify_mac_zip_signature(str(zp))
            with mock.patch.object(mod.subprocess, 'run', fake_run('Authority=Developer ID Application: Example\nTeamIdentifier=ABCDE12345\n')):
                mod.verify_mac_zip_signature(str(zp))


@unittest.skipIf(os.name == 'nt', 'releases are made on a Mac (fcntl)')
class PackageGrowthTest(unittest.TestCase):
    def test_rehearsal_uses_two_distinct_real_versions_and_checks_hashes(self):
        spec = importlib.util.spec_from_file_location('release_kits', SCRIPTS / 'release.py')
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        import tarfile
        members = [tarfile.TarInfo('kit/' + name) for name in ('native/dist/node', 'native/src', 'python/a.tgz')]
        for member in members:
            member.size = 42
        import io
        data = io.BytesIO()
        with tarfile.open(fileobj=data, mode='w') as archive:
            for member in members:
                archive.addfile(member, io.BytesIO(b'a' * 42))
        data.seek(0)
        with tarfile.open(fileobj=data) as archive:
            compressed = mod.compressed_groups(archive)
        self.assertEqual(set(compressed), {'native/dist', 'native', 'python'})
        self.assertTrue(all(0 < size < 42 for size in compressed.values()))
        self.assertEqual(mod.kit_sizes(members), {'native/dist': 42, 'native': 42, 'python': 42})
        with tempfile.TemporaryDirectory() as work:
            expected = []
            for version in ('1.8', '1.9', '1.10', '1.11'):
                folder = Path(work) / (version + '-release') / 'out'
                folder.mkdir(parents=True)
                kit = folder / 'switchboard-server-kit.tar.gz'
                kit.write_text(version)
                info = dict(version=version, build='1', practice=version == '1.11',
                            files=[dict(file=kit.name, sha256=mod.sha256(kit))])
                (folder / 'parts.json').write_text(json.dumps(info))
                if version in ('1.9', '1.10'):
                    expected.append(str(kit))
            self.assertEqual(mod.rehearsal_kits(work, '1.12'), expected)
            Path(expected[0]).write_text('changed')
            with self.assertRaises(mod.Stop):
                mod.rehearsal_kits(work, '1.12')

    def test_compares_previous_release_and_marks_new_files(self):
        spec = importlib.util.spec_from_file_location('release_sizes', SCRIPTS / 'release.py')
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work) / 'old-release' / 'out'
            folder.mkdir(parents=True)
            (folder / 'parts.json').write_text(json.dumps(dict(version='1.9.0', build='1', practice=False,
                                                         files=[dict(file='app', size=20)])))
            rows = mod.package_growth(dict(version='1.10.0', files=[dict(file='app', size=22),
                                                                   dict(file='kit', size=15)]), work)
            self.assertEqual(rows[1:], ['app: 22 bytes (+2)', 'kit: 15 bytes (new)'])


class KnownLeaksTest(unittest.TestCase):
    """leakscan.py --known: what the history has already doesn't hide what is new."""

    @unittest.skipUnless((ROOT / 'scripts/public/leakscan.py').is_file() and shutil.which('git'), 'needs leakscan.py and git')
    def test_known_history_passes_and_a_new_one_stands_out(self):
        with tempfile.TemporaryDirectory() as d:
            repo, deny, known = Path(d, 'r'), Path(d, 'deny'), Path(d, 'known')
            repo.mkdir()
            deny.write_text('Zanzibarov\n')
            env = {**os.environ, 'GIT_AUTHOR_NAME': 'n', 'GIT_AUTHOR_EMAIL': 'n@example.com', 'GIT_COMMITTER_NAME': 'n',
                   'GIT_COMMITTER_EMAIL': 'n@example.com'}

            def commit(text):
                (repo / 'a.txt').write_text(text)
                subprocess.run('git add -A && git commit -qm x', shell=True, cwd=repo, check=True, env=env)

            def scan(*more):
                return subprocess.run([sys.executable, ROOT / 'scripts/public/leakscan.py', '--deny', deny, '--history', '--known',
                                       known, *more, repo], capture_output=True, text=True)
            subprocess.run(['git', 'init', '-q'], cwd=repo, check=True)
            commit('by Zanzibarov: hello\n')
            commit('clean\n')
            self.assertEqual(scan().returncode, 1)
            self.assertEqual(scan('--write-known', known).returncode, 0)
            self.assertNotIn('Zanzibarov', known.read_text())
            r = scan()
            self.assertEqual(r.returncode, 0, r.stdout)
            self.assertIn('listed as known', r.stderr)
            commit('clean\nZanzibarov again\n')  # now in the file as it is, and new in the history
            scan('--write-known', known)
            r = scan()
            self.assertEqual(r.returncode, 1)
            self.assertIn('a.txt:2', r.stdout)
            self.assertNotIn('history', r.stdout)


if __name__ == '__main__':
    unittest.main()
