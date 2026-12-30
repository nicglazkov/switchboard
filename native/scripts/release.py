#!/usr/bin/env python3
"""Make a release of Switchboard with one command: build, check, sign and publish every part of one version, and stop
at the first problem.

    release.py                     a practice release: builds and checks everything, signs and publishes nothing
    release.py --only linux        practice with some of the computers (linux, mac, windows; separated by commas)
    release.py --real              the release. It stops and waits for a person before anything is signed
    release.py approve             the owner's part: look at what was built, then type the version (needs a terminal)
    release.py approve --versions 1.2.3,1.2.4      the same for a batch, before anything is built
    release.py approve --until 2027-01-31          every version up to and including that day
    release.py status              what is done and what is left
    release.py clean               delete completed practice releases, and what a finished release no longer needs

After a problem, fix it and run the same command again: it carries on, and only repeats what the problem touched.
Everything is built from a clean copy of one commit, never from the working folder, in ~/.cache/switchboard/releases.
Settings come from build-hosts.env (build-hosts.example.env names them all). docs/rebuild.md has the whole story.

Exit status: 0 done, 1 a step failed, 2 something to fix before it can start, 3 waiting for approval.
"""
import argparse
import base64
import datetime
import fcntl
import glob
import hashlib
import importlib.util
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import zipfile

sys.dont_write_bytecode = True  # nothing of ours is left in the clean copy
REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(REPO, 'native', 'scripts'))
import kit_vendor

WORK = os.environ.get('SB_RELEASE_DIR') or os.path.expanduser('~/.cache/switchboard/releases')
SYSTEMS = ('linux', 'mac', 'windows')
HOSTS = {'linux': 'SB_LINUX_HOST', 'mac': 'SB_MAC_BUILD_HOST', 'windows': 'SB_WINDOWS_BUILD_HOST'}
# What build-hosts.env may hold. The first group is all a practice release gets to see, so it can't sign or publish.
BUILD_SETTINGS = [*HOSTS.values(), 'SB_UPDATE_PUBKEY', 'SB_UPDATE_FEED', 'SB_RELAY_DEFAULT', 'SB_MAC_EASY']
SIGN_SETTINGS = ['SB_SIGN_IDENTITY', 'SB_NOTARY_PROFILE', 'SB_NOTARY_KEYCHAIN', 'SB_NOTARY_KEY_ID', 'SB_NOTARY_ISSUER',
                 'SB_NOTARY_KEY_PATH', 'SB_WIN_SIGN_CERT', 'SB_WIN_SIGN_PASSWORD', 'SB_WIN_SIGN_TIMESTAMP', 'SB_WIN_SIGNTOOL',
                 'SB_UPDATE_KEY_FILE']
# What the owner approved. It is outside the run's folder, so nothing a release writes there can count as approval.
APPROVALS = os.path.expanduser('~/.config/switchboard/release-approvals.json')
PUBLISH_SETTINGS = ['SB_PUBLISH_HOST', 'SB_PUBLISH_BASE', 'SB_NODE_BASE']
# And which of the last two groups a step's script gets. No other step gets any.
STEP_SETTINGS = {
    'sign_mac': [v for v in SIGN_SETTINGS if v.startswith(('SB_SIGN_', 'SB_NOTARY_'))],
    'sign_windows': [v for v in SIGN_SETTINGS if v.startswith('SB_WIN_')],
    'kit': ['SB_SIGN_IDENTITY'],
    'page': ['SB_UPDATE_KEY_FILE', *PUBLISH_SETTINGS],
}
# One run at a time on this computer, whatever it is for: they share the folders on the build computers.
LOCK = os.path.expanduser('~/.cache/switchboard/release.lock')
# And one at a time on each build computer, for runs that were started elsewhere. In the home folder there.
THERE_LOCK = 'src/switchboard-release.lock'
RUN_FOLDER = re.compile(r'\d+\.\d+\.\d+-[0-9a-f]{10}-(release|practice(-[a-z-]+)?)')
CRATES = ('sb-core', 'sb-desktop', 'sb-hub', 'sb-install', 'sb-link', 'sb-mobile', 'sb-node', 'sb-scene')
ROOM_GB = 30
MAC_WAIT_HOURS = 4  # how long the builds on the build Mac may wait for it to be free, all of them together (remote/easy.sh)
GITHUB_LIMIT = float(os.environ.get('SB_GITHUB_LIMIT') or 60)  # seconds for one answer (the setting is for its own tests)


KIT_PYTHONS = ('mac-arm64', 'mac-x86_64', 'linux-x86_64', 'linux-arm64', 'windows-x86_64')  # as in python-pins.txt


class Stop(Exception):
    """A problem to show in plain words. code is the exit status."""

    def __init__(self, text, code=1):
        super().__init__(text)
        self.code = code


def say(text=''):
    print(text, flush=True)



def stop_cleanly():
    """A closed terminal and a plain kill end a run the way Ctrl+C does: what it started ends too, and the locks go."""
    signals = [s for s in (signal.SIGHUP, signal.SIGINT, signal.SIGTERM) if signal.getsignal(s) != signal.SIG_IGN]

    def stop(*_):
        for s in signals:
            signal.signal(s, signal.SIG_IGN)
        raise KeyboardInterrupt
    for s in signals:  # (one that is ignored stays so: that is nohup)
        signal.signal(s, stop)


def end_all(p):
    """Ends a program and everything it started."""
    def family():
        rows = [line.split() for line in subprocess.run(['ps', '-Ao', 'pid=,ppid=,stat='], capture_output=True, text=True).stdout.splitlines()]
        rows = [(int(r[0]), int(r[1])) for r in rows if len(r) == 3 and r[2][0] != 'Z']
        while True:
            more = {pid for pid, parent in rows if parent in seen} - seen
            if not more:
                return seen & {pid for pid, _ in rows}
            seen.update(more)
    seen, sig = {p.pid}, signal.SIGTERM
    for i in range(60):
        left = family()
        if not left:
            break
        for pid in left if i in (0, 50) else ():
            try:
                os.kill(pid, sig if i == 0 else signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
        p.poll()
        time.sleep(0.1)
    p.wait()


def one_at_a_time():
    """The lock, held until this program and every script it started have ended."""
    os.makedirs(os.path.dirname(LOCK), exist_ok=True)
    held = open(LOCK, 'a+', encoding='utf-8')  # noqa: SIM115
    try:
        fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        held.seek(0)
        raise Stop(f'another release.py is running on this computer: {held.read().strip() or "it just started"}\n'
                   'Wait until it has finished, or stop it. Nothing was changed.', 2) from None
    held.truncate(0)
    return held


def owner():
    """This computer's name in the lock on a build computer, so a run that was killed doesn't keep the next one out."""
    path = os.path.join(os.path.dirname(LOCK), 'release-id')
    if not os.path.isfile(path):
        with open(path, 'w', encoding='utf-8') as f:
            f.write(os.urandom(16).hex())
    with open(path, encoding='utf-8') as f:
        return re.sub('[^0-9a-f]', '', f.read())


def sha256(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for chunk in iter(lambda: f.read(1 << 20), b''):
            h.update(chunk)
    return h.hexdigest()


def load(path, name):
    """A module from a file. The release uses the scripts of the commit it releases."""
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def git(*args, cwd=REPO):
    r = subprocess.run(['git', *args], cwd=cwd, capture_output=True, text=True)
    if r.returncode:
        raise Stop(f'git {args[0]} failed: {r.stderr.strip()}')
    return r.stdout.strip()


def settings():
    """{name: value} of every setting that is set, from the environment or build-hosts.env (hosts.sh reads both)."""
    names = BUILD_SETTINGS + SIGN_SETTINGS + PUBLISH_SETTINGS
    script = '. "$0"; for v in "$@"; do sb_host_opt "$v" && printf "%s\\0%s\\0" "$v" "${!v}"; done; true'
    out = subprocess.run(['bash', '-c', script, os.path.join(REPO, 'native/scripts/hosts.sh'), *names],
                         capture_output=True, text=True, check=True).stdout.split('\0')
    return dict(zip(out[::2], out[1::2]))


def verify_mac_zip_signature(zip_path):
    """Checks that Switchboard.app inside Switchboard-mac.zip has a valid Developer ID signature (not ad hoc)."""
    if sys.platform != 'darwin' or not shutil.which('codesign') or not shutil.which('ditto'):
        return
    with zipfile.ZipFile(zip_path) as z:
        names = z.namelist()
    if 'Switchboard.app/Contents/MacOS/Switchboard' not in names:
        return  # test fixture without a real Mach-O app bundle
    with tempfile.TemporaryDirectory(prefix='sb-mac-sig-') as tmp:
        r = subprocess.run(['ditto', '-x', '-k', zip_path, tmp], capture_output=True, text=True)
        if r.returncode != 0:
            raise Stop(f'Switchboard-mac.zip could not be unpacked for signature check: {r.stderr.strip()}')
        app = os.path.join(tmp, 'Switchboard.app')
        v = subprocess.run(['codesign', '--verify', '--deep', '--strict', app], capture_output=True, text=True)
        if v.returncode != 0:
            raise Stop(f'Switchboard.app inside Switchboard-mac.zip failed codesign verify: {v.stderr.strip()}')
        d = subprocess.run(['codesign', '-dv', app], capture_output=True, text=True)
        info = d.stdout + '\n' + d.stderr
        if d.returncode != 0 or 'Signature=adhoc' in info or 'TeamIdentifier=not set' in info:
            raise Stop('Switchboard.app inside Switchboard-mac.zip is ad hoc signed, not Developer ID signed')


def approvals():
    """Every approval the owner has made, or []. Each has an id, when it was made, and either versions and until (a
    batch) or version and built (one release, exactly as it was built)."""
    try:
        with open(APPROVALS, encoding='utf-8') as f:
            rows = json.load(f)
        return [r for r in rows if isinstance(r, dict) and r.get('id')]
    except FileNotFoundError:
        return []
    except (OSError, ValueError, TypeError):
        raise Stop(f'{APPROVALS} could not be read, so nothing counts as approved') from None


def covers(row, version, built, day=None):
    """Whether an approval is for this version and these files, on this day (YYYY-MM-DD, today when left out)."""
    if row.get('built'):
        return row['built'] == built and row.get('version') == version
    versions, until = row.get('versions'), row.get('until')
    if not versions and not until:
        return False
    return (not versions or version in versions) and (not until or (day or datetime.date.today().isoformat()) <= until)


def approval_text(row):
    if row.get('built'):
        return f'{row.get("version")}, exactly as it was built, approved {row.get("made")}'
    what = ', '.join(row['versions']) if row.get('versions') else 'every version'
    return f'{what}{" until " + row["until"] if row.get("until") else ""}, approved {row.get("made")}'


# ---- What has to be right before it starts --------------------------------------------------------------------------

def version_problems(src, want=None):
    """(version, problems): Cargo.toml, Cargo.lock, the release notes and CHANGELOG.md have to agree."""
    def read(p):
        with open(os.path.join(src, p), encoding='utf-8') as f:
            return f.read()
    m = re.search(r'^version = "([^"]+)"', read('native/Cargo.toml'), re.M)
    if not m:
        return '', ['native/Cargo.toml has no version']
    ver, bad = m[1], []
    if not re.fullmatch(r'\d+\.\d+\.\d+', ver):
        bad.append(f'the version in native/Cargo.toml is {ver}, not three numbers')
    if want and want != ver:
        bad.append(f'you asked for {want}, and native/Cargo.toml says {ver}')
    lock = dict(re.findall(r'\[\[package\]\]\nname = "([^"]+)"\nversion = "([^"]+)"', read('native/Cargo.lock')))
    off = [c for c in CRATES if lock.get(c) != ver]
    if off:
        bad.append(f'native/Cargo.lock has another version for {", ".join(off)}')
    notes = load(os.path.join(src, 'scripts/changelog.py'), 'release_changelog').releases()
    if not notes or notes[0][0] != ver:
        bad.append(f'the newest release notes (RELEASES in about.rs) are for {notes[0][0] if notes else "nothing"}, not {ver}')
    r = subprocess.run([sys.executable, os.path.join(src, 'scripts/changelog.py'), '--check'], capture_output=True, text=True)
    if r.returncode:
        bad.append('the release notes: ' + (r.stderr.strip().splitlines() or ['scripts/changelog.py --check failed'])[0])
    return ver, bad


def setting_problems(have, only):
    """(problems, what a real release needs too)."""
    bad = [f'{HOSTS[s]} is not set (the computer that builds for {s})' for s in only if not have.get(HOSTS[s])]
    real = [f'{v} is not set' for v in ('SB_UPDATE_PUBKEY', 'SB_UPDATE_KEY_FILE', 'SB_SIGN_IDENTITY', 'SB_PUBLISH_HOST',
                                        'SB_PUBLISH_BASE') if not have.get(v)]
    if not have.get('SB_NOTARY_PROFILE') and not all(have.get(v) for v in ('SB_NOTARY_KEY_ID', 'SB_NOTARY_ISSUER',
                                                                         'SB_NOTARY_KEY_PATH')):
        real.append('SB_NOTARY_PROFILE is not set (or SB_NOTARY_KEY_ID, SB_NOTARY_ISSUER and SB_NOTARY_KEY_PATH)')
    key = have.get('SB_UPDATE_KEY_FILE')
    if key:
        if not os.path.isfile(key):
            real.append('SB_UPDATE_KEY_FILE names a file that is not there')
        elif os.stat(key).st_mode & 0o077:
            real.append('the file in SB_UPDATE_KEY_FILE can be read by other accounts (chmod 600 it)')
    return bad, real


# ---- The run --------------------------------------------------------------------------------------------------------

def practice_files(folder):
    """Remember the finished practice so clean leaves later additions and edits alone."""
    files = {}
    def failed(error):
        raise error
    for root, dirs, names in os.walk(folder, onerror=failed):
        for name in dirs + names:
            path = os.path.join(root, name)
            rel = os.path.relpath(path, folder)
            if rel == 'state.json':
                continue
            st = os.lstat(path)
            files[rel] = [st.st_ino, st.st_size, st.st_mtime_ns]
    return files


def install_checkout(checkout, dest):
    # A retry can find a previous checkout or an unrelated folder at the destination.
    if os.path.lexists(dest):
        saved = tempfile.mkdtemp(dir=os.path.dirname(dest), prefix='previous-')
        os.rename(dest, os.path.join(saved, os.path.basename(dest)))
    os.rename(checkout, dest)
    st = os.lstat(dest)
    return [st.st_dev, st.st_ino]


class Release:
    # name, what it says, what has to be done again when something before it changes, and whether only --real has it
    STEPS = [
        ('source', 'a clean copy of the commit', (), False),
        ('leaks', 'no private details in the source', ('source',), False),
        ('format', 'the Rust code is formatted', ('source',), False),
        ('linux', 'build for Linux', ('format', 'leaks'), False),
        ('mac', 'build for Mac', ('format', 'leaks'), False),
        ('windows', 'build for Windows', ('format', 'leaks'), False),
        ('check', 'every part is there, with the right version and no folder paths', ('linux', 'mac', 'windows'), False),
        ('public', 'the public copy of the source, checked with its history', ('leaks',), False),
        ('approve', "the owner's approval", ('check',), True),
        ('sign_mac', 'sign for Mac, and have Apple check it', ('approve',), True),
        ('sign_windows', 'sign for Windows', ('approve',), True),
        ('kit', 'the server kit', ('check', 'sign_mac', 'sign_windows'), False),
        ('parts', 'checksums and the parts list', ('kit',), False),
        ('list', 'the signed update list', ('parts',), False),
        # The page is last: from then on the apps offer the update, and by then all of the rest is there.
        ('push', 'push the public source', ('list', 'public'), True),
        ('github', 'the GitHub release', ('push',), True),
        ('page', 'the download page', ('github',), True),
    ]

    def __init__(self, commit, real, only, version, have):
        self.commit, self.real, self.only, self.version, self.have = commit, real, only, version, have
        kind = 'release' if real else 'practice' + ('' if tuple(only) == SYSTEMS else '-' + '-'.join(only))
        self.dir = os.path.join(WORK, f'{version}-{commit[:10]}-{kind}')
        self.src = os.path.join(self.dir, 'source')
        self.dist = os.path.join(self.src, 'native', 'dist')
        self.kit_dir = os.path.join(self.src, 'dist', 'server-kit')
        self.out = os.path.join(self.dir, 'out')
        self.logs = os.path.join(self.dir, 'logs')
        self.state_file = os.path.join(self.dir, 'state.json')
        self.state = self.new_state()
        if os.path.isfile(self.state_file):
            with open(self.state_file, encoding='utf-8') as f:
                self.state = json.load(f)
        self.held, self.held_there = None, []
        # Longest first, so a value inside another one doesn't leave half of it.
        self.hide = sorted(((v, k) for k, v in have.items() if len(v) > 3 and k != 'SB_UPDATE_PUBKEY'),
                           key=lambda x: -len(x[0]))

    def new_state(self):
        return {'run': os.path.basename(self.dir), 'done': {}, 'files': {}, 'build': datetime.datetime.now(datetime.timezone.utc).strftime('%Y%m%d%H%M%S'),
                'commit': self.commit}  # (only here: nothing that goes out has it)

    def steps(self):
        for name, title, needs, real_only in self.STEPS:
            if (name in SYSTEMS and name not in self.only) or (real_only and not self.real):
                continue
            yield name, title, needs

    def save(self):
        with open(self.state_file + '.new', 'w', encoding='utf-8') as f:
            json.dump(self.state, f, indent=1)
        os.replace(self.state_file + '.new', self.state_file)

    # -- one release at a time on a build computer --

    def there(self, system, command):
        r = subprocess.run(['ssh', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10', self.have[HOSTS[system]], command],
                           capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=60)
        return r.stdout.strip()

    def take(self, system):
        """The folders there are always the same ones, so two runs would build in each other's files. A build that goes on
        there after its run was stopped counts too."""
        if system in self.held_there:
            return
        me = owner()
        if system == 'windows':  # (no double quotes: they don't survive the way there)
            command = (f"$f = Join-Path $env:USERPROFILE '{THERE_LOCK}'; New-Item -ItemType Directory -Force (Split-Path $f) | Out-Null; "
                       "if (Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -like ('*switchboard-release' + '-build.ps1*') }) { 'running' } "
                       f"elseif ((Get-Content -LiteralPath $f -ErrorAction SilentlyContinue) -eq '{me}') {{ 'free' }} "
                       f"else {{ try {{ $b = [Text.Encoding]::ASCII.GetBytes('{me}'); $s = [IO.File]::Open($f, 'CreateNew'); "
                       "$s.Write($b, 0, $b.Length); $s.Close(); 'free' } catch { 'busy' } }")
        else:
            command = ("if pgrep -f '[s]rc/switchboard-release.*/scripts/remote/' >/dev/null; then echo running; else mkdir -p src; "
                       f"if [ \"$(cat {THERE_LOCK} 2>/dev/null)\" = {me} ] || (set -C; echo {me} > {THERE_LOCK}) 2>/dev/null; "
                       "then echo free; else echo busy; fi; fi")
        try:
            said = self.there(system, command)
        except subprocess.TimeoutExpired:
            said = ''
        if said == 'running':
            raise Stop(f'a run that was stopped is still building there, on the build computer for {system}. Wait until it has finished')
        if said == 'busy':
            raise Stop(f'another release is using the build computer for {system}. If you know that none is, delete ~/{THERE_LOCK} there')
        if said != 'free':
            raise Stop(f'the build computer for {system} did not say whether it is free')
        self.held_there.append(system)

    def give_back(self):
        for system in self.held_there:
            command = f'[ "$(cat {THERE_LOCK})" = {owner()} ] && rm -f {THERE_LOCK}'
            if system == 'windows':
                command = (f"$f = Join-Path $env:USERPROFILE '{THERE_LOCK}'; "
                           f"if ((Get-Content -LiteralPath $f) -eq '{owner()}') {{ Remove-Item -LiteralPath $f }}")
            try:
                self.there(system, command)
            except (OSError, subprocess.TimeoutExpired):
                pass  # (the next run from here takes it over)
        self.held_there = []

    # -- running things --

    def private(self, text):
        for value, name in self.hide:
            text = text.replace(value, f'<{name}>')
        home = os.path.expanduser('~')
        return text.replace(home, '~') if len(home) > 1 else text

    def env(self, keys_of=None, **more):
        """The environment for a script. Only the settings its step needs are in it (keys_of names a step that signs or
        publishes), and the hosts file it would read the others from is an empty one. So a build can't sign, and a
        practice release can't sign or publish. Nothing is written to a file: the password for signing would be in it."""
        if keys_of and not self.real:
            raise Stop('a practice release never signs or publishes')
        allowed = BUILD_SETTINGS + (STEP_SETTINGS[keys_of] if keys_of else [])
        env = {k: v for k, v in os.environ.items() if k not in BUILD_SETTINGS + SIGN_SETTINGS + PUBLISH_SETTINGS
               and k not in ('SB_REMOTE', 'SB_BUILD', 'SB_KIT_PYTHON', 'SHADERS', 'SB_SIGN_STEP')}
        env.update({k: self.have[k] for k in allowed if self.have.get(k)})
        env.update(SWITCHBOARD_BUILD_HOSTS=os.devnull, PYTHONDONTWRITEBYTECODE='1', SB_BUILD=self.state['build'], SB_KIT_PYTHON='1', **more)
        return env

    def run(self, step, args, env=None, cwd=None, stdin=None, keep=(), limit=None):
        """Runs a script with its output in logs/<step>.log. No setting's value gets into the log: each is written as
        its name."""
        log = os.path.join(self.logs, step + '.log')
        with open(log, 'a', encoding='utf-8') as f:
            f.write(self.private(f'$ {" ".join(map(str, args))}\n'))
            p = subprocess.Popen(args, cwd=cwd or self.src, env=env or self.env(), stdin=stdin or subprocess.DEVNULL,
                                 stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors='replace', pass_fds=keep)
            tail = []
            late = threading.Timer(limit or 0, p.kill)
            if limit:
                late.start()
            try:
                for line in p.stdout:
                    line = self.private(line)
                    f.write(line)
                    f.flush()
                    if line.startswith(('easy: waiting', 'easy: the build Mac is free')):  # (or it looks stuck)
                        say(f'         {datetime.datetime.now():%H:%M} {line[6:].rstrip()}')
                    tail = (tail + [line.rstrip()])[-25:]
                p.wait()
            except BaseException:
                end_all(p)
                raise
            finally:
                late.cancel()
            if limit and p.returncode == -signal.SIGKILL:
                tail.append(f'no answer within {limit:.0f} seconds')
            if p.returncode:
                raise Stop('\n'.join(['  | ' + x for x in tail] + [f'  the whole log: {self.private(log)}']))
        return tail

    def bash(self, step, script, *args, **kw):
        # (it keeps the lock too: if this program is killed, the next one waits for the script to end)
        return self.run(step, ['bash', os.path.join(self.src, script), *args], keep=[self.held.fileno()] if self.held else [], **kw)

    # -- what is done, and what has to be done again --

    def forget(self, step):
        """A step has to run again, and so does everything after it that was made from it."""
        again, before = {step}, None
        while again != before:
            before = set(again)
            for name, _, needs, _ in self.STEPS:
                if again & set(needs):
                    again.add(name)
            # (signing writes over what a build made, so to sign again it has to be built again)
            again |= {s for f in self.state['files'].values() if again & set(f['by']) for s in f['by']}
        for name in again:
            self.state['done'].pop(name, None)
        self.state['files'] = {p: f for p, f in self.state['files'].items() if not again & set(f['by'])}

    def check_files(self):
        """A file that was changed or deleted since its step made it means that step runs again."""
        for path, f in sorted(self.state['files'].items()):
            full = os.path.join(self.dir, path)
            if path in self.state['files'] and not (os.path.isfile(full) and sha256(full) == f['sha256']):
                say(f'  {path} changed or is gone, so it is made again')
                self.forget(f['by'][0])

    def keep(self, step, paths):
        for p in paths:
            rel = os.path.relpath(p, self.dir)
            by = [s for s in self.state['files'].get(rel, {}).get('by', []) if s != step] + [step]
            self.state['files'][rel] = {'sha256': sha256(p), 'by': by}

    def go(self):
        os.makedirs(self.logs, exist_ok=True)
        if self.state.get('finished') and not self.real:
            same = all(os.path.isfile(os.path.join(self.dir, p)) and sha256(os.path.join(self.dir, p)) == f['sha256']
                       for p, f in self.state['files'].items())
            if not same:
                say('  the files of this practice changed or are gone, so it starts again')
                self.state = self.new_state()
        if not self.state.get('finished'):
            self.save()
            self.check_files()
            try:
                self.go_on()
            finally:
                self.give_back()
            candidate = os.path.join(self.dir, 'candidate-budget.json')
            if self.real and os.path.isfile(candidate):
                try:
                    os.replace(candidate, os.path.join(WORK, 'published-budget.json'))
                except OSError:
                    say('Could not save resource measurements for next time')
            self.state['finished'] = datetime.datetime.now().isoformat(timespec='seconds')
        self.trim()

    def trim(self):
        """A finished run keeps what it made, its logs, and from a real one the symbols: only those can read its crash
        reports. A real one is never made again, whatever happens to its files."""
        if self.state.get('trimmed'):
            return
        self.state['files'] = {p: f for p, f in self.state['files'].items() if p.startswith('out' + os.sep)}
        self.save()
        owned = []
        for name in ('source', 'public'):
            folder = os.path.join(self.dir, name)
            if os.path.lexists(folder):
                info = os.lstat(folder)
                if os.path.islink(folder) or self.state.get(name + '_dir') != [info.st_dev, info.st_ino]:
                    say(f'kept     {name}: could not verify the checkout')
                    return
                owned.append(folder)
        made = os.path.join(self.dist, 'symbols')
        if self.real and os.path.isdir(made):
            if any(os.path.islink(path) for path in (os.path.dirname(self.dist), self.dist, made,
                                                      os.path.join(self.dir, 'symbols'))):
                say('kept     source: check the linked symbols folder')
                return
            keep = os.path.join(self.dir, 'symbols')
            os.makedirs(keep, exist_ok=True)
            for name in os.listdir(made):
                dest = os.path.join(keep, name)
                if os.path.lexists(dest):
                    dest = os.path.join(tempfile.mkdtemp(dir=keep, prefix='additional-'), name)
                shutil.move(os.path.join(made, name), dest)
        for folder in owned:
            shutil.rmtree(folder)
        if not self.real and 'inventory' not in self.state and not glob.glob(os.path.join(self.dir, 'previous-*')):
            self.state['inventory'] = practice_files(self.dir)
        self.state['trimmed'] = True
        self.save()

    def go_on(self):
        for name, title, _ in self.steps():
            if name in self.state['done']:
                say(f'done     {title}')
                continue
            say(f'working  {title}')
            log = os.path.join(self.logs, name + '.log')
            if os.path.exists(log):
                os.replace(log, log + '.before')
            try:
                made = getattr(self, 'do_' + name)() or []
                for p in made:
                    if not os.path.isfile(p) or not os.path.getsize(p):
                        raise Stop(f'{os.path.basename(p)} was not made')
            except Stop as e:
                self.save()
                if e.code == 3:
                    raise
                raise Stop(f'stopped at: {title}\n{e}\nFix it and run the same command again to carry on from here.') from None
            self.keep(name, made)
            self.state['done'][name] = datetime.datetime.now().isoformat(timespec='seconds')
            self.save()

    # -- the steps --

    def do_source(self):
        with tempfile.TemporaryDirectory(dir=self.dir, prefix='checkout-') as scratch:
            checkout = os.path.join(scratch, 'source')
            git('clone', '-q', '--no-checkout', REPO, checkout)
            git('checkout', '-q', '--detach', self.commit, cwd=checkout)
            self.state['source_dir'] = install_checkout(checkout, self.src)

    def do_leaks(self):
        deny = os.path.expanduser('~/.config/switchboard/public-denylist.txt')
        self.run('leaks', [sys.executable, 'scripts/public/leakscan.py', *(['--deny', deny] if os.path.isfile(deny) else []), '.'])

    def do_format(self):
        """rustfmt runs on the first build computer that is not Windows, on a copy that is deleted again."""
        host = next((self.have[HOSTS[s]] for s in ('linux', 'mac') if s in self.only), None)
        if not host:
            say('         skipped: only Windows was asked for')
            return
        tar = subprocess.Popen(['git', 'archive', 'HEAD:native'], cwd=self.src, stdout=subprocess.PIPE)
        self.run('format', ['ssh', '-o', 'BatchMode=yes', host,
                            'd=$(mktemp -d) && trap \'rm -rf "$d"\' EXIT && cd "$d" && tar -xf - && '
                            'PATH="$HOME/.cargo/bin:$PATH" cargo fmt --all -- --check'], stdin=tar.stdout)
        if tar.wait():
            raise Stop('git archive failed')

    def dist_files(self, *names):
        return [os.path.join(self.dist, n) for n in names]

    def do_linux(self):
        self.take('linux')
        self.bash('linux', 'native/scripts/build-linux.sh', env=self.env(SB_REMOTE='src/switchboard-release'))
        return self.dist_files('Switchboard-linux-x86_64', 'Switchboard-linux-x86_64.build', 'Switchboard-linux-x86_64.tar.gz',
                               'Switchboard-linux-x86_64.deb', 'switchboard-node-linux', 'switchboard-hub-linux')

    def do_mac(self):
        self.take('mac')
        until = {'SB_MAC_EASY_UNTIL': str(int(time.time()) + MAC_WAIT_HOURS * 3600)}
        self.bash('mac', 'native/scripts/build-dmg.sh', env=self.env(SB_REMOTE='src/switchboard-release-dmg', SB_SIGN_STEP='build', **until))
        return self.dist_files('unsigned-mac.sha256', 'Switchboard-mac.zip', 'Switchboard-mac.zip.build', f'Switchboard-{self.version}.dmg',
                               'switchboard-node-mac', 'switchboard-hub-mac')

    def do_windows(self):
        self.take('windows')
        self.bash('windows', 'native/scripts/build-windows.sh', env=self.env(SB_REMOTE='src/switchboard-release', SB_SIGN_STEP='build'))
        return [*self.dist_files('unsigned-windows.sha256'), *self.windows_files()]

    def windows_files(self):
        return self.dist_files('Switchboard-windows.zip', 'Switchboard-windows.zip.build',
                               f'Switchboard-Setup-{self.version}.exe', 'switchboard-node.exe', 'switchboard-hub.exe')

    def built(self):
        """What the build steps made, without the small files that are only for this command."""
        return [os.path.join(self.dir, p) for p, f in sorted(self.state['files'].items())
                if set(f['by']) & set(SYSTEMS) and not p.endswith(('.build', '.sha256'))]

    def do_check(self):
        for s, name in (('linux', 'Switchboard-linux-x86_64'), ('mac', 'Switchboard-mac.zip'), ('windows', 'Switchboard-windows.zip')):
            if s in self.only:
                with open(os.path.join(self.dist, name + '.build'), encoding='utf-8') as f:
                    if f.read().strip() != self.state['build']:
                        raise Stop(f'{name} is from another build. Run this again to build it: release.py status shows the steps')
        # Without its own Python the server can't be set up on a computer that has none.
        if 'mac' in self.only:
            with zipfile.ZipFile(os.path.join(self.dist, 'Switchboard-mac.zip')) as z:
                kit_vendor.check(z.namelist())
                if not any('/server-kit/python/' in n for n in z.namelist()):
                    raise Stop('Switchboard-mac.zip has no Python in its server kit')
        if 'linux' in self.only:
            with tarfile.open(os.path.join(self.dist, 'Switchboard-linux-x86_64.tar.gz')) as t:
                kit_vendor.check(t.getnames())
                if not any('server-kit/python/' in n for n in t.getnames()):
                    raise Stop('Switchboard-linux-x86_64.tar.gz has no Python in its server kit')
        if 'windows' in self.only:
            with zipfile.ZipFile(os.path.join(self.dist, 'Switchboard-windows.zip')) as z:
                kit_vendor.windows(z.read('Switchboard.exe'))
        self.no_paths('check', self.built())

    def no_paths(self, step, files):
        self.run(step, [sys.executable, 'native/scripts/artifact_paths.py', *files])

    def do_public(self):
        """What export.py would commit to the public repository, in a fresh clone of it. Nothing is pushed here."""
        deny = os.path.expanduser('~/.config/switchboard/public-denylist.txt')
        if not self.real and not os.path.isfile(deny):
            say('         skipped: there is no ~/.config/switchboard/public-denylist.txt to check it with')
            return
        dest = os.path.join(self.dir, 'public')
        with tempfile.TemporaryDirectory(dir=self.dir, prefix='export-') as scratch:
            checkout = os.path.join(scratch, 'public')
            self.run('public', ['git', 'clone', '-q', self.public_repo() + '.git', checkout], cwd=self.dir)
            self.run('public', [sys.executable, 'scripts/public/export.py', '--to', checkout, '-m', f'Switchboard {self.version}'])
            self.state['public_dir'] = install_checkout(checkout, dest)
        return [os.path.join(dest, 'CHANGELOG.md')]

    def public_repo(self):
        return load(os.path.join(self.src, 'scripts/changelog.py'), 'release_changelog').REPO

    def github_repo(self):
        return self.public_repo().split('github.com/')[1]

    def unsigned(self):
        """One number for exactly what was built: the commit and every file, with the lists of the programs that are
        signed after the approval."""
        text = self.commit + ''.join(f'{p}:{f["sha256"]}' for p, f in sorted(self.state['files'].items())
                                     if set(f['by']) & set(SYSTEMS))
        return hashlib.sha256(text.encode()).hexdigest()

    def approval(self):
        """The approval that covers this release now, or None. state.json only says which one it was: it has to be in
        the owner's own file. Once something is out, a batch that has ended since still counts, so that a release
        never stays half published."""
        built = self.state.get('built')
        going = self.state.get('approval') or {}
        for row in approvals():
            day = going.get('day') if 'push' in self.state['done'] and row['id'] == going.get('id') else None
            if covers(row, self.version, built, day):
                return row
        return None

    def do_approve(self):
        self.state['built'] = self.unsigned()
        self.need_approval()

    def need_approval(self):
        row = self.approval()
        if not row:
            self.save()
            raise Stop(f'\nSwitchboard {self.version} is built and checked, and there is no approval for it. Nothing more is '
                       'signed or published.\nThe owner has to approve it in a terminal:\n\n  native/scripts/release.py approve\n\n'
                       'Then run release.py --real again.', 3)
        if row['id'] != (self.state.get('approval') or {}).get('id'):
            self.state['approval'] = {**row, 'day': datetime.date.today().isoformat()}
            self.save()
            say(f'         {approval_text(row)}')

    def sign(self, step, system, script, remote):
        """Signs exactly the programs that were built and approved: the build computer kept them, and checks them against
        the list that came back with the build. Only what goes around them is made again, the disk image and Setup."""
        self.need_approval()
        self.take(system)
        try:
            self.bash(step, script, env=self.env(step, SB_REMOTE=remote, SB_SIGN_STEP='sign'))
        except Stop as e:
            if 'SB_BUILT_GONE' not in str(e):
                raise
            self.forget(system)
            raise Stop(f'{e}\nThe next run builds them again. An approval for exactly what was built has to be given again then.') from None

    def do_sign_mac(self):
        self.sign('sign_mac', 'mac', 'native/scripts/build-dmg.sh', 'src/switchboard-release-dmg')
        verify_mac_zip_signature(os.path.join(self.dist, 'Switchboard-mac.zip'))
        return self.dist_files(f'Switchboard-{self.version}.dmg', 'Switchboard-mac.zip', 'switchboard-node-mac', 'switchboard-hub-mac')

    def do_sign_windows(self):
        if not self.have.get('SB_WIN_SIGN_CERT'):
            say('         skipped: SB_WIN_SIGN_CERT is not set, so the Windows files stay unsigned')
            return []
        self.sign('sign_windows', 'windows', 'native/scripts/build-windows.sh', 'src/switchboard-release')
        return self.windows_files()

    def no_commit(self, step):
        """Nothing in out/ says which commit of the private repository this is."""
        self.run(step, [sys.executable, 'native/scripts/artifact_paths.py', '--commit', self.commit,
                        *(os.path.join(self.out, n) for n in sorted(os.listdir(self.out)))])

    def may_publish(self, step):
        """Asked again before each step that people can see."""
        if not self.real:
            raise Stop('a practice release never signs or publishes')
        self.need_approval()
        for system in SYSTEMS:  # (a run whose builds were done before has none yet, and another computer may be publishing)
            self.take(system)
        self.whole()
        budget = [sys.executable, 'scripts/check-budgets.py', '--release', self.state['build'],
                  '--packages', self.out, '--last', os.path.join(WORK, 'published-budget.json')]
        if step == 'page':
            budget.extend(['--snapshot', os.path.join(self.dir, 'candidate-budget.json')])
        self.run(step, budget)
        newer = newer_release(github_releases(self.github_repo()), self.version)
        if newer:
            raise Stop(newer)
        self.no_commit(step)
        self.no_paths(step, [os.path.join(self.out, n) for n in sorted(os.listdir(self.out))])
        self.run(step, [sys.executable, 'native/scripts/public_review.py', self.out,
                        os.path.join(self.dir, 'review'), self.commit])

    def whole(self):
        """out/ has every file of a release and no other, each as its step made it."""
        want = {'Switchboard-linux-x86_64.deb', 'Switchboard-linux-x86_64', 'Switchboard-linux-x86_64.tar.gz', 'Switchboard-mac.zip', f'Switchboard-{self.version}.dmg',
                'Switchboard-windows.zip', f'Switchboard-Setup-{self.version}.exe', 'switchboard-node-linux', 'switchboard-node-mac',
                'switchboard-node.exe', 'switchboard-server-kit.tar.gz', 'switchboard-server-kit.tar.gz.sha256', 'get-server.sh',
                'sb.py', 'parts.json', 'SHA256SUMS', 'latest.json', 'latest.json.sig'}
        have = set(os.listdir(self.out)) if os.path.isdir(self.out) else set()
        off = want ^ have | {n for n in want & have if sha256(os.path.join(self.out, n))
                             != self.state['files'].get(os.path.join('out', n), {}).get('sha256')}
        if off:
            raise Stop(f'these files are missing, changed or not part of a release: {", ".join(sorted(off))}')

    def do_kit(self):
        # (with the signing identity it refuses a Mac node or hub that is not signed)
        self.bash('kit', 'scripts/install/pack-server-kit.sh', env=self.env('kit' if self.real else None))
        kit = os.path.join(self.kit_dir, 'switchboard-server-kit.tar.gz')
        render = load(os.path.join(self.src, 'native/scripts/publish_render.py'), 'release_render')
        if render.kit_version(kit) != self.version:
            raise Stop('the server kit has another version')
        image = os.environ.get('SB_REHEARSAL_IMAGE')
        if image:
            older = rehearsal_kits(WORK, self.version)
            self.run('rehearsal', [sys.executable, 'scripts/lab/rehearse.py', image, *older, kit])
        else:
            say('Upgrade, rollback and uninstall not checked. Set SB_REHEARSAL_IMAGE to a local Linux image.')
        with tarfile.open(kit) as t:
            names = t.getnames()
            for group, size in kit_sizes(t.getmembers()).items():
                say(f'Server kit {group} before compression: {size} bytes')
            for group, size in compressed_groups(t).items():
                say(f'Server kit {group} estimated compressed payload {size} bytes')
        say(f'Server kit actual download {os.path.getsize(kit)} bytes')
        # (a practice of one system too: without them a server only installs where Python already is)
        lack = [k for k in KIT_PYTHONS if not any(n.endswith(f'/python/python-{k}.tar.gz') for n in names)]
        if lack:
            raise Stop(f'the server kit has no Python for {", ".join(lack)}')
        kit_vendor.check(names, 'switchboard-server-kit/')
        return [kit, kit + '.sha256', os.path.join(self.kit_dir, 'get-server.sh')]

    def do_parts(self):
        """out/ gets every file of the release, SHA256SUMS and parts.json."""
        shutil.rmtree(self.out, ignore_errors=True)
        os.makedirs(self.out)
        kit = [os.path.join(self.kit_dir, n) for n in ('switchboard-server-kit.tar.gz', 'switchboard-server-kit.tar.gz.sha256',
                                                       'get-server.sh')]
        for p in [*(p for p in self.built() if 'switchboard-hub' not in p), *kit, os.path.join(self.src, 'agent/sb.py')]:
            shutil.copy2(p, self.out)
        names = sorted(os.listdir(self.out))
        self.no_paths('parts', [os.path.join(self.out, n) for n in names])
        with open(os.path.join(self.src, 'native/Cargo.lock'), encoding='utf-8') as f:
            crates = re.findall(r'\[\[package\]\]\nname = "([^"]+)"\nversion = "([^"]+)"\n(?:source = "[^"]*"\n)?'
                                r'(?:checksum = "([0-9a-f]+)")?', f.read())
        with open(os.path.join(self.src, 'scripts/install/python-pins.txt'), encoding='utf-8') as f:
            pins = [line.split() for line in f if len(line.split()) == 3 and line[0] != '#']
        parts = {
            'version': self.version, 'build': self.state['build'], 'practice': not self.real,
            'files': [{'file': n, 'size': os.path.getsize(os.path.join(self.out, n)),
                       'sha256': sha256(os.path.join(self.out, n))} for n in names],
            'made_from': {'rust_crates': [{'name': n, 'version': v, **({'sha256': c} if c else {})} for n, v, c in crates],
                          'python': [{'file': a, 'sha256': s} for _, s, a in pins]},
        }
        for line in package_growth(parts, WORK):
            say(line)
        with open(os.path.join(self.out, 'parts.json'), 'w', encoding='utf-8') as f:
            json.dump(parts, f, indent=1)
            f.write('\n')
        with open(os.path.join(self.out, 'SHA256SUMS'), 'w', encoding='utf-8') as f:
            f.writelines(f'{sha256(os.path.join(self.out, n))}  {n}\n' for n in [*names, 'parts.json'])
        self.no_commit('parts')
        return [os.path.join(self.out, n) for n in [*names, 'parts.json', 'SHA256SUMS']]

    def do_list(self):
        """latest.json, which the apps read, signed with the update key. A practice release signs it with a key made
        for this moment and thrown away, and the list isn't kept."""
        render = os.path.join(self.src, 'native/scripts/publish_render.py')
        made = [os.path.join(self.out, n) for n in ('latest.json', 'latest.json.sig')]
        kit = os.path.join(self.kit_dir, 'switchboard-server-kit.tar.gz')
        with tempfile.TemporaryDirectory() as tmp:
            if self.real:
                key, pub = self.have['SB_UPDATE_KEY_FILE'], self.have['SB_UPDATE_PUBKEY']
            else:
                key = os.path.join(tmp, 'practice.pem')
                made = [os.path.join(tmp, os.path.basename(p)) for p in made]
                pub = self.bash('list', 'native/scripts/update-key.sh', key)[-1].split('=', 1)[1]
            self.run('list', [sys.executable, render, 'manifest', '--dist', self.dist, '--version', self.version,
                              '--kit', kit, '--out', made[0]])
            self.run('list', [sys.executable, render, 'sign', '--key', key, '--in', made[0], '--out', made[1],
                              '--expect', pub])
            with open(made[1], encoding='utf-8') as f:
                if len(base64.b64decode(f.read())) != 64:
                    raise Stop('the update list was not signed')
        return made if self.real else []

    def do_push(self):
        self.may_publish('push')
        public = os.path.join(self.dir, 'public')
        short = f'(^|[^0-9a-f]){self.commit[:7]}'
        if (re.search(short, git('log', '-1', '--format=%B', cwd=public))
                or subprocess.run(['git', 'grep', '-qE', short, 'HEAD'], cwd=public).returncode != 1):
            raise Stop("the public copy has the private repository's commit id in it")
        self.no_other_tag()
        git('fetch', '-q', 'origin', 'main', cwd=public)
        if not subprocess.run(['git', 'merge-base', '--is-ancestor', 'HEAD', 'FETCH_HEAD'], cwd=public).returncode:
            return  # an earlier run pushed it and was stopped before it could write that down
        try:
            self.run('push', ['git', 'push', '-q', 'origin', 'HEAD:main'], cwd=public)
        except Stop:
            self.forget('public')  # main may have moved on there, so the next run starts from it as it is then
            raise

    def no_other_tag(self):
        """GitHub keeps a tag that is there, whatever commit a release names, so the tag has to be on this one."""
        tag, want = 'v' + self.version, git('rev-parse', 'HEAD', cwd=os.path.join(self.dir, 'public'))
        rows = [line.split() for line in git('ls-remote', self.public_repo() + '.git', f'refs/tags/{tag}', f'refs/tags/{tag}^{{}}').splitlines()]
        if rows and rows[-1][0] != want:  # (the last line is the commit, also for a tag that has a message)
            raise Stop(f'the tag {tag} is there already, on another commit of the public source. Delete it on GitHub, or make a new version')

    def do_github(self):
        """Everything goes into a draft first. It is shown to people once it has this commit, these notes and every file.
        The draft is always this run's own and is used by its number, so what another run made is never published."""
        self.may_publish('github')
        self.no_other_tag()
        commit = git('rev-parse', 'HEAD', cwd=os.path.join(self.dir, 'public'))
        repo, tag = self.github_repo(), 'v' + self.version
        with open(os.path.join(self.src, 'CHANGELOG.md'), encoding='utf-8') as f:
            body = re.search(rf'^## {re.escape(self.version)} .*?\n(.*?)(?=^## |\Z)', f.read(), re.M | re.S)
        notes = os.path.join(self.dir, 'notes.md')
        text = f'## {self.version}\n\n{body[1].strip() if body else ""}\n'
        with open(notes, 'w', encoding='utf-8') as f:
            f.write(text)
        names = sorted(os.listdir(self.out))
        sums = {n: 'sha256:' + sha256(os.path.join(self.out, n)) for n in names}

        def same(rel):
            """Whether GitHub has exactly the files in out/ (it has no SHA-256 for a file from before it kept them)."""
            have = {f['name']: f for f in rel['assets']}
            return set(have) == set(names) and all(
                have[n]['state'] == 'uploaded' and have[n]['size'] == os.path.getsize(os.path.join(self.out, n))
                and have[n].get('digest') in (None, '', sums[n]) for n in names)

        def ask(*args, limit=GITHUB_LIMIT):
            return self.run('github', ['gh', 'api', *args], limit=limit) or ['']

        def is_out(rel):
            """What to say about a release that people can see and that is not whole."""
            return (f'{tag} is public on GitHub without all its files as they are here, and new servers may install from it. Hide it now:\n\n'
                    f'  gh api --method PATCH repos/{repo}/releases/{rel["id"]} -F draft=true\n\nThe next run then makes it again')
        for old in github_releases(repo):
            if old['tag_name'] != tag:
                continue
            old = github_release(repo, old['id'])  # (the list can be older than what is there)
            if not old['draft']:
                if same(old):
                    return  # an earlier run published it and was stopped before it could write that down
                if {f['name'] for f in old['assets'] if f['state'] == 'uploaded'} < set(names):
                    raise Stop(is_out(old))
                raise Stop(f'{tag} is already published, and its files are not the ones here. Make a new version instead')
            say(f'         GitHub has a draft for {tag} from a run that stopped, so it is made again')
            ask('--method', 'DELETE', f'repos/{repo}/releases/{old["id"]}')
        number = ask('--method', 'POST', f'repos/{repo}/releases', '-F', 'draft=true', '-f', f'tag_name={tag}', '-f', f'name={tag}',
                     '-f', f'target_commitish={commit}', '-F', f'body=@{notes}', '--jq', '.id')[-1]
        if not number.isdigit():
            raise Stop('GitHub did not say which draft it made')
        ours = f'repos/{repo}/releases/{number}'
        for n in names:
            ask('--method', 'POST', f'https://uploads.github.com/{ours}/assets?name={n}', '-H', 'Content-Type: application/octet-stream',
                '--input', os.path.join(self.out, n), '--jq', '.state', limit=30 * GITHUB_LIMIT)
        now = github_release(repo, number)
        if not (now['draft'] and same(now) and now['target_commitish'] == commit and (now['body'] or '').split() == text.split()):
            raise Stop('the draft on GitHub does not have the commit, the notes and the files that are here')
        ask('--method', 'PATCH', ours, '-F', 'draft=false', '-f', 'make_latest=true', '--jq', '.html_url')
        for wait in (0, 1/12, 1/4, 1/2):  # (right after, GitHub can still answer with less than it has)
            time.sleep(wait * GITHUB_LIMIT)
            try:
                now, unknown = github_release(repo, number), None
            except Stop as e:
                unknown = e
            if not unknown and same(now):
                return
        if unknown:  # it was whole before, so it stays
            raise Stop(f'{unknown}\n{tag} is public, and GitHub did not say whether all its files are there. The next run looks again')
        for wait in (0, 1/12, 1/4):
            time.sleep(wait * GITHUB_LIMIT)
            try:
                ask('--method', 'PATCH', ours, '-F', 'draft=true', '--jq', '.draft')
                break
            except Stop:
                pass
        else:
            raise Stop(is_out(now))
        raise Stop(f'the files of {tag} on GitHub changed while it went out, so it is hidden again')

    def do_page(self):
        self.may_publish('page')
        # publish.sh rechecks each build. Give it the same comparison as may_publish.
        env = self.env('page', SB_BUDGET_PACKAGES=self.out, SB_BUDGET_LAST=os.path.join(WORK, 'published-budget.json'))
        self.bash('page', 'native/scripts/publish.sh', env=env)


def github(path, *args):
    """What GitHub answers, as a list (gh writes one line for each row --jq picks)."""
    try:
        r = subprocess.run(['gh', 'api', path, *args], capture_output=True, text=True, timeout=GITHUB_LIMIT)
    except subprocess.TimeoutExpired:
        raise Stop('GitHub did not answer when it was asked about the releases') from None
    if r.returncode:
        raise Stop('GitHub could not be asked about the releases: ' + r.stderr.strip())
    try:
        rows = [json.loads(line) for line in r.stdout.splitlines() if line.strip()]
        [(r['id'], r['tag_name'], r['draft'], r['assets']) for r in rows]
        return rows
    except (ValueError, KeyError, TypeError):
        raise Stop("GitHub's answer about the releases could not be read") from None


def github_releases(repo):
    """Every release there, drafts too."""
    return github(f'repos/{repo}/releases?per_page=100', '--paginate', '--jq', '.[]')


def github_release(repo, number):
    rows = github(f'repos/{repo}/releases/{number}', '--jq', '.')
    if len(rows) != 1:
        raise Stop("GitHub's answer about the release could not be read")
    return rows[0]


def compressed_groups(archive):
    # A single gzip stream shares its dictionary. Compress each group independently for an estimate.
    import zlib
    streams, sizes = {}, {}
    for member in archive:
        if not member.isfile():
            continue
        group = next(iter(kit_sizes([member])))
        if group not in streams:
            streams[group] = zlib.compressobj(6, wbits=31)
            sizes[group] = 0
        with archive.extractfile(member) as source:
            for block in iter(lambda: source.read(256 * 1024), b''):
                sizes[group] += len(streams[group].compress(block))
    return {g: sizes[g] + len(stream.flush()) for g, stream in streams.items()}


def kit_sizes(members):
    sizes = {}
    for member in members:
        if not member.isfile():
            continue
        path = member.name.split('/', 1)[-1]
        group = next((prefix for prefix in ('native/dist', 'server/vendor', 'python', 'native', 'server', 'agent')
                      if path.startswith(prefix + '/')), 'other')
        sizes[group] = sizes.get(group, 0) + member.size
    return dict(sorted(sizes.items()))


def rehearsal_kits(work, version):
    versions = {}
    for path in glob.glob(os.path.join(work, '*-release', 'out', 'parts.json')):
        with open(path, encoding='utf-8') as f:
            row = json.load(f)
        key = tuple(map(int, row['version'].split('.')))
        if row['practice'] or key >= tuple(map(int, version.split('.'))):
            continue
        versions[key] = max(versions.get(key, ('', '')), (str(row['build']), path))
    if len(versions) < 2:
        raise Stop('Keep the last two server kits and their inventories for rehearsal.')
    kits = []
    for key in sorted(versions)[-2:]:
        path = versions[key][1]
        kit = os.path.join(os.path.dirname(path), 'switchboard-server-kit.tar.gz')
        with open(path, encoding='utf-8') as f:
            files = json.load(f)['files']
        if not os.path.isfile(kit) or not any(
                item['file'] == os.path.basename(kit) and item['sha256'] == sha256(kit) for item in files):
            raise Stop('Missing or changed rehearsal kit for ' + '.'.join(map(str, key)))
        kits.append(kit)
    return kits


def package_growth(parts, work):
    """Compare like-named downloads with the newest older real build kept here."""
    version = tuple(map(int, parts['version'].split('.')))
    candidates = []
    for path in glob.glob(os.path.join(work, '*-release', 'out', 'parts.json')):
        try:
            with open(path, encoding='utf-8') as f:
                old = json.load(f)
            key = tuple(map(int, old['version'].split('.')))
            sizes = {a['file']: int(a['size']) for a in old['files']}
            if not old['practice'] and key < version:
                candidates.append((key, str(old['build']), sizes))
        except (OSError, KeyError, TypeError, ValueError, AttributeError):
            continue
    if not candidates:
        return ['No previous release inventory available for size comparison.']
    key, _, sizes = max(candidates, key=lambda item: item[:2])
    lines = ['Package sizes compared with ' + '.'.join(map(str, key))]
    for item in parts['files']:
        name, size = item['file'], item['size']
        change = f'{size - sizes[name]:+d}' if name in sizes else 'new'
        lines.append(f'{name}: {size} bytes ({change})')
    return lines


def newer_release(rows, version):
    """Why this version can't go out any more, or ''. An older one would put the page and the updates back."""
    def number(v):
        return tuple(map(int, v.split('.')))
    out = [r['tag_name'][1:] for r in rows if not r['draft'] and re.fullmatch(r'v\d+\.\d+\.\d+', r['tag_name'])]
    newest = max(out, key=number, default=version)
    if number(newest) <= number(version):
        return ''
    return (f'{newest} is out already, so {version} is not published any more. To go back from {newest}, take it back: '
            'docs/rebuild.md, "If it stops while publishing"')


def reach_problems(have, only):
    """The build computers answer, and the Linux one has room (a build that fills its disk stops everything on it)."""
    bad = []
    for s in only:
        cmd = 'df -Pk . | tail -1' if s == 'linux' else 'exit 0'
        r = subprocess.run(['ssh', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10', have[HOSTS[s]], cmd],
                           capture_output=True, text=True, stdin=subprocess.DEVNULL)
        if r.returncode:
            bad.append(f'the computer in {HOSTS[s]} does not answer')
        elif s == 'linux':
            free = int(r.stdout.split()[3]) // (1 << 20)
            if free < ROOM_GB:
                bad.append(f'the computer in {HOSTS[s]} has {free} GB free, and a release needs {ROOM_GB}')
    return bad


def prepare(a, ask=True):
    """Checks everything that can be known before the first step, and returns the Release."""
    only = SYSTEMS if not a.only else tuple(s for s in SYSTEMS if s in a.only.split(','))
    if a.only and set(a.only.split(',')) - set(SYSTEMS):
        raise Stop(f'--only takes {", ".join(SYSTEMS)}', 2)
    if a.real and only != SYSTEMS:
        raise Stop('a real release has every part, so --only is for practice', 2)
    commit = git('rev-parse', '--verify', a.commit + '^{commit}')
    have = settings()
    with tempfile.TemporaryDirectory() as tmp:
        # (the version files of the commit, not of the working folder; changelog.py reads its dates from git)
        git('clone', '-q', '--no-checkout', '--shared', REPO, tmp + '/s')
        git('checkout', '-q', '--detach', commit, cwd=tmp + '/s')
        if not os.path.isfile(tmp + '/s/native/scripts/release.py'):
            raise Stop('not started: the commit is older than this command, so it cannot be released with it', 2)
        version, bad = version_problems(tmp + '/s', a.version)
    rel = Release(commit, a.real, only, version, have)
    if not ask:
        return rel
    broken, real = setting_problems(have, only)
    bad += broken
    if git('status', '--porcelain') and (a.real or a.commit == 'HEAD'):
        note = 'there are changes here that are not committed, and a release only has what is committed'
        bad.append(note) if a.real else say(f'note: {note}')
    if a.real:
        bad += real
        if commit != git('rev-parse', 'HEAD'):
            bad.append(f'a release is made by the release.py of its own commit, so check out {commit[:10]} first')
        if not os.path.isfile(os.path.expanduser('~/.config/switchboard/public-denylist.txt')):
            bad.append('~/.config/switchboard/public-denylist.txt is missing, so the public copy cannot be checked')
        git('fetch', '-q', 'origin', 'main')
        if subprocess.run(['git', 'merge-base', '--is-ancestor', commit, 'origin/main'], cwd=REPO).returncode:
            bad.append('the commit is not on main')
        if not rel.state.get('finished') and not bad:
            rows = github_releases(load(os.path.join(REPO, 'scripts/changelog.py'), 'release_changelog').REPO.split('github.com/')[1])
            # (once this run has pushed, a release that is out can be its own: do_github compares the files)
            if 'push' not in rel.state['done'] and any(r['tag_name'] == 'v' + version and not r['draft'] for r in rows):
                bad.append(f'{version} is already published')
            newer = newer_release(rows, version)
            if newer:
                bad.append(newer)
    else:
        for line in real:
            say(f'note: a real release would stop here: {line}')
    openssl = os.environ.get('SB_OPENSSL') or 'openssl'
    if not shutil.which(openssl) or subprocess.run([openssl, 'genpkey', '-algorithm', 'ed25519'], capture_output=True).returncode:
        bad.append('the openssl here cannot make the kind of signature the update list has (install OpenSSL 3, or name one in SB_OPENSSL)')
    if not broken:
        bad += reach_problems(have, only)
    if bad:
        raise Stop('\n'.join(['not started:', *('  ' + b for b in bad)]), 2)
    return rel


def person():
    """Approving is the owner's, in a terminal. This stops a mistake and not somebody who wants around it."""
    if os.environ.get('CLAUDECODE') or os.environ.get('CODEX_THREAD_ID'):
        raise Stop('an agent never approves a release. The owner does this in a terminal', 2)
    if not (sys.stdin.isatty() and sys.stdout.isatty()):
        raise Stop('a person has to do this in a terminal', 2)


def add_approval(row):
    row = {'id': os.urandom(8).hex(), 'made': datetime.datetime.now().isoformat(timespec='seconds'), **row}
    rows = [*approvals(), row]
    os.makedirs(os.path.dirname(APPROVALS), exist_ok=True)
    with open(os.open(APPROVALS + '.new', os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), 'w', encoding='utf-8') as f:
        json.dump(rows, f, indent=1)
        f.write('\n')
    os.replace(APPROVALS + '.new', APPROVALS)


def approve_batch(versions, until):
    """Before anything is built: these versions, or every version until a day."""
    versions = [v.strip() for v in (versions or '').split(',') if v.strip()]
    bad = [v for v in versions if not re.fullmatch(r'\d+\.\d+\.\d+', v)]
    if bad:
        raise Stop(f'{bad[0]} is not a version like 1.2.3', 2)
    if until:
        try:
            until = datetime.datetime.strptime(until, '%Y-%m-%d').date().isoformat()
        except ValueError:
            raise Stop('--until takes a day like 2027-01-31', 2) from None
        if until < datetime.date.today().isoformat():
            raise Stop(f'{until} is over', 2)
    if not versions and not until:
        raise Stop('name the versions, or a day', 2)
    person()
    say(f'Releases may be signed and published for everyone without asking again:\n\n  {", ".join(versions) or "every version"}'
        + (f', until the end of {until}' if until else '') + '\n')
    typed = ' '.join([*versions, *([until] if until else [])])
    if input(f'Type {typed} to approve: ').strip() != typed:
        raise Stop('not approved')
    add_approval({**({'versions': versions} if versions else {}), **({'until': until} if until else {})})
    say(f'approved. To take it back, delete {APPROVALS}')


def approve(rel):
    built = rel.state.get('built')
    if not built:
        raise Stop('nothing is waiting for approval', 2)
    if 'approve' not in rel.state['done'] and built != rel.unsigned():
        raise Stop('something changed since it was built. Run release.py --real again first', 2)
    if rel.approval():
        raise Stop('this release is approved already', 2)
    person()
    say(f'Switchboard {rel.version}, commit {rel.commit}\n')
    for p in rel.built():
        say(f'  {rel.state["files"][os.path.relpath(p, rel.dir)]["sha256"][:16]}  {os.path.basename(p)}')
    say(f'\nThe files are in {rel.dist}\nApproving lets release.py --real sign these programs and publish them for everyone.\n'
        'The Mac disk image and the Windows Setup are packed again around the signed ones.')
    if input(f'Type {rel.version} to approve: ').strip() != rel.version:
        raise Stop('not approved')
    add_approval({'version': rel.version, 'built': built})
    say('approved. Now run native/scripts/release.py --real')


def clean():
    """Practice releases go. A real one that isn't finished stays as it is."""
    for name in sorted(os.listdir(WORK)) if os.path.isdir(WORK) else []:
        folder, m = os.path.join(WORK, name), RUN_FOLDER.fullmatch(name)
        if not m or os.path.islink(folder) or not os.path.isdir(folder):
            continue
        version, short, _ = name.split('-', 2)
        record = os.path.join(folder, 'state.json')
        try:
            if os.path.islink(record) or not os.path.isfile(record):
                raise ValueError
            with open(record, encoding='utf-8') as f:
                state = json.load(f)
            if (not isinstance(state, dict) or not isinstance(state.get('done'), dict)
                    or not isinstance(state.get('files'), dict) or not isinstance(state.get('commit'), str)
                    or not state['commit'].startswith(short) or state.get('run') != name):
                raise ValueError
        except (OSError, ValueError):
            say(f'kept     {name}: could not verify the release record')
            continue
        if m[1] != 'release':
            try:
                if not state.get('finished') or state.get('inventory') != practice_files(folder):
                    say(f'kept     {name}: unfinished or changed')
                    continue
            except OSError:
                say(f'kept     {name}: could not verify the files')
                continue
            shutil.rmtree(folder)
            say(f'deleted  {name}')
            continue
        rel = Release(short, True, SYSTEMS, version, {})
        if rel.state.get('finished'):
            rel.trim()
            say(f'kept     {name}: its files, logs and symbols')
        else:
            say(f'kept     {name}: it is not finished. If you gave up on it, delete the folder yourself')


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('what', nargs='?', choices=('run', 'approve', 'status', 'clean'), default='run', help=argparse.SUPPRESS)
    ap.add_argument('--real', action='store_true', help='sign and publish (without it, nothing is)')
    ap.add_argument('--only', metavar='SYSTEMS', help='practice with some of linux,mac,windows')
    ap.add_argument('--commit', default='HEAD', help='the commit to release (default: the one checked out)')
    ap.add_argument('--version', help='stop unless the commit is this version')
    ap.add_argument('--versions', metavar='LIST', help='with approve: these versions, separated by commas')
    ap.add_argument('--until', metavar='DAY', help='with approve: every version up to and including this day')
    a = ap.parse_args(argv)
    stop_cleanly()
    try:
        for left in glob.glob(os.path.join(WORK, '*', 'hosts.env')):
            os.remove(left)  # (an earlier version of this command wrote settings there, and a killed run left them)
        if a.versions is not None or a.until is not None:
            if a.what != 'approve':
                raise Stop('--versions and --until go with approve', 2)
            approve_batch(a.versions, a.until)
            return 0
        held = None if a.what == 'status' else one_at_a_time()
        if a.what == 'clean':
            clean()
            return 0
        if a.what == 'approve':
            a.real = True
            approve(prepare(a, ask=False))
            return 0
        rel = prepare(a, ask=a.what == 'run')
        if a.what == 'status':
            for name, title, _ in rel.steps():
                say(f'{"done" if name in rel.state["done"] else "to do":8} {title}')
            if rel.real:
                row = rel.approval()
                say(f'\napproval: {approval_text(row) if row else "none for this release"}')
            return 0
        say(f'Switchboard {rel.version}, commit {rel.commit[:10]}: {"RELEASE" if rel.real else "practice, nothing is signed or published"}')
        held.write(f'{"real release" if rel.real else "practice"} of {rel.version}, process {os.getpid()}, since '
                   f'{datetime.datetime.now():%H:%M}')
        held.flush()
        rel.held = held
        rel.go()
        say(f'\nfinished. The files, SHA256SUMS and parts.json are in {rel.out}')
        if rel.real:
            where = load(os.path.join(REPO, 'scripts/changelog.py'), 'release_changelog').REPO.split('github.com/')[1]
            say('A push to the public main starts no workflow (docs/model-notes.md, What publishes). Start CI and the site by hand:\n' + '\n'.join(
                f'  gh workflow run {f} --ref main -R {where}' for f in ('ci.yml', 'docs.yml')))
            say("Next: update your own computers (docs/rebuild.md, After a release).")
        return 0
    except Stop as e:
        print(e, file=sys.stderr)
        return e.code
    except KeyboardInterrupt:
        print('\nstopped. Run the same command again to carry on.', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main())
