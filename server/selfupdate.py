"""Installs a release's server kit over this server (serverctl.start_update runs it, apart from the server).

  python3 -I selfupdate.py --version 0.8.11 --sha256 <hex> --repo owner/name --dir <state>/update --url <kit url>
                           --list <latest.json url> --key <base64 public key> [--key ...]

First it reads the release's list (latest.json) and its signature (latest.json.sig). A list that none of the keys
signed, or that is not for this version, or that names another kit than --sha256, ends it before the kit is downloaded.

Each step is written to <dir>/state.json ({step, version, from, started, at, ok, error, got, total}); the installer's
own output goes to <dir>/update.log. It only uses the standard library, and runs from a copy in <dir>, since the
installer replaces the server's folder. ed25519.py is copied beside it.
"""
import argparse, hashlib, importlib.util, json, os, re, shlex, shutil, signal, ssl, subprocess, sys, tarfile, time
import urllib.error, urllib.request
from pathlib import Path

HOME = Path.home()
SHARE = HOME / '.local' / 'share' / 'switchboard'
BIN = HOME / '.local' / 'bin'


def tls():
    c = ssl.create_default_context()
    if sys.platform == 'win32':
        c.load_verify_locations(str(Path(__file__).with_name('cacert.pem')))
    p = ssl.get_default_verify_paths()
    if sys.platform == 'darwin' and not p.cafile and not p.capath:
        try:
            pem = subprocess.run(['/usr/bin/security', 'find-certificate', '-a', '-p',
                                  '/System/Library/Keychains/SystemRootCertificates.keychain'],
                                 capture_output=True, text=True, timeout=10).stdout
            if pem.strip():
                c.load_verify_locations(cadata=pem)
        except (OSError, ssl.SSLError, subprocess.SubprocessError):
            pass
    return c


class State:
    def __init__(self, d):
        self.f, self.d, self.lock = d / 'state.json', d, lock_id(d)
        s = self._look()
        self.unread, self.s = s is None, s or {}

    def _look(self):
        """What the file holds; None when it is there and won't open."""
        try:
            s = json.loads(self.f.read_text(encoding='utf-8'))
        except (FileNotFoundError, ValueError):
            return {}
        except OSError:
            return None
        return s if isinstance(s, dict) else {}

    def ours(self):
        """Whether the lock is still this update's: when it isn't, another one took over, and the state is about that."""
        return lock_id(self.d) == self.lock

    def put(self, **kw):
        """Forced to disk before the rename, like every other state file (durable.py; this file runs alone, from a
        copy, so it cannot import it): a power cut mid-update must not leave zeros where the progress was."""
        if not self.ours():
            return
        self.s.update(kw, at=time.time())
        if self.unread:
            was = self._look()
            if was is None:
                return  # not written over: the next step tries again
            self.unread, self.s = False, dict(was, **self.s)
        tmp = self.f.with_suffix(f'.{os.getpid()}.tmp')
        try:
            self._write(tmp)
        finally:
            tmp.unlink(missing_ok=True)

    def _write(self, tmp):
        with open(tmp, 'w', encoding='utf-8') as f:
            f.write(json.dumps(self.s))
            f.flush()
            os.fsync(f.fileno())
        end = time.monotonic() + 2
        while self.ours():
            try:
                os.replace(tmp, self.f)
                return
            except OSError as exc:
                if getattr(exc, 'winerror', None) not in (5, 32) or time.monotonic() >= end:
                    raise
                time.sleep(0.01)


def ed25519():
    """The module beside this file, by its path: -I leaves this folder out of where imports are looked for."""
    spec = importlib.util.spec_from_file_location('ed25519', Path(__file__).resolve().with_name('ed25519.py'))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def fetch(url, limit=200_000):
    req = urllib.request.Request(url, headers={'User-Agent': 'Switchboard-server'})
    with urllib.request.urlopen(req, timeout=30, context=tls()) as r:
        return r.read(limit)


def signed_sha(url, keys, version):
    """The SHA-256 of the server kit in the release's list at `url`, once one of `keys` has signed that list."""
    manifest = fetch(url)
    try:
        sig = fetch(url + '.sig', 1000).decode('ascii', 'replace').strip()
    except urllib.error.HTTPError as e:
        if e.code != 404:
            raise
        sig = ''
    if not sig:
        raise ValueError("the release isn't signed, so it was not installed")
    check = ed25519().verify_b64
    if not any(check(k, manifest, sig) for k in keys):
        raise ValueError("the release's signature doesn't match this server's release key, so it was not installed")
    d = json.loads(manifest)
    if d.get('version') != version:
        raise ValueError(f"the release's signed list is for {d.get('version')}, not {version}, so it was not installed")
    sha = ((d.get('files') or {}).get('server') or {}).get('sha256')
    if not (isinstance(sha, str) and re.fullmatch(r'[0-9a-f]{64}', sha)):
        raise ValueError("the release's signed list has no server in it, so it was not installed")
    return sha


MAX_KIT = 1024 ** 3


def download(url, to, st):
    req = urllib.request.Request(url, headers={'User-Agent': 'Switchboard-server'})
    h = hashlib.sha256()
    with urllib.request.urlopen(req, timeout=30, context=tls()) as r, open(to, 'wb') as out:
        total = int(r.headers.get('Content-Length') or 0)
        got, last = 0, 0.0
        while True:
            b = r.read(256 * 1024)
            if not b:
                break
            if got + len(b) > MAX_KIT:
                raise ValueError('Server kit exceeds 1 GiB.')
            out.write(b)
            h.update(b)
            got += len(b)
            if time.time() - last > 0.5:
                st.put(got=got, total=total)
                last = time.time()
        st.put(got=got, total=total or got)
    return h.hexdigest()


def unpack(kit, into):
    """The kit's one top folder, unpacked; nothing may land outside `into`."""
    with tarfile.open(kit, 'r:gz') as t:
        root = into.resolve()
        for m in t.getmembers():
            p = (into / m.name).resolve()
            if not (p == root or root in p.parents) or m.issym() or m.islnk() or m.isdev():
                raise ValueError(f'the kit holds an unsafe entry: {m.name}')
        try:
            t.extractall(into, filter='data')
        except TypeError:  # Python before 3.12
            t.extractall(into)
    tops = [p for p in into.iterdir() if p.is_dir()]
    if len(tops) != 1:
        raise ValueError('the kit is not one folder')
    return tops[0]


STEPS = {  # the installer's "== <step>" lines, as this shows them
    'Checking this machine': 'checking',
    'Putting the server in place': 'server',
    'The hub': 'hub',
    'Downloads for Add a machine': 'downloads',
    'Starting': 'starting_up',
}


def unit_files():
    """[(the file the system's service manager runs a part from, the file it is in this home folder)], for the parts
    the manager knows. systemd and launchd go by the user, not by HOME."""
    out = []
    for part in ('server', 'hub', 'downloads'):
        if sys.platform == 'darwin':
            name = f'com.switchboard.{part}'
            ours = HOME / 'Library' / 'LaunchAgents' / f'{name}.plist'
            argv, line = ['launchctl', 'print', f'gui/{os.getuid()}/{name}'], r'^\s*path = (.+)$'
        else:
            name = 'switchboard' if part == 'server' else f'switchboard-{part}'
            ours = HOME / '.config' / 'systemd' / 'user' / f'{name}.service'
            argv, line = ['systemctl', '--user', 'show', name, '-p', 'FragmentPath'], r'^FragmentPath=(.+)$'
        if shutil.which(argv[0]):
            r = subprocess.run(argv, capture_output=True, text=True, errors='replace', timeout=20)
            m = re.search(line, r.stdout, re.M)
            if m:
                out.append((Path(m[1].strip()), ours))
    return out


def state_folders():
    """The state folders the server installed here may use: the default one, and any set in server.env, in env or in a
    systemd drop-in for the server."""
    out = [SHARE]
    drops = HOME / '.config' / 'systemd' / 'user' / 'switchboard.service.d'
    for f in (HOME / '.config' / 'switchboard' / 'server.env', SHARE / 'env', *sorted(drops.glob('*.conf'))):
        try:
            lines = f.read_text(encoding='utf-8').splitlines()
        except (OSError, UnicodeDecodeError):
            continue
        for line in lines:
            said = re.sub(r'^\s*(export\s+|Environment=)?', '', line).strip()
            try:
                words = [said, *shlex.split(said)]  # (server.env may have a folder with a space and no quotes)
            except ValueError:
                words = [said]
            for w in words:
                key, _, v = w.partition('=')
                if key == 'SWITCHBOARD_STATE_DIR' and v:
                    out.append(Path(re.sub(r'^(~(?=/)|%h|\$HOME\b|\$\{HOME\})', lambda m: str(HOME), v)))
    return out


def not_ours(d):
    """Why the updater in folder `d` may not touch the server installed here, or None. A second server run beside the
    installed one, or a test, has a state folder or a home folder of its own, and the services are not its."""
    if sys.platform == 'win32':
        if (d.resolve() != (SHARE / 'update').resolve() or os.environ.get('SWITCHBOARD_BASE')
                or not os.environ.get('LOCALAPPDATA') or not os.environ.get('SystemRoot')):
            return 'On Windows, only the standard server installation can update itself.'
        base = Path(os.environ['LOCALAPPDATA']) / 'Switchboard'
        if not (base / 'switchboard.ps1').is_file() or not (base / 'app/server/server.py').is_file() or (base / 'by-hand.txt').exists():
            return 'On Windows, check the server installation and its sign-in tasks.'
        return None
    if d.resolve() not in [(s / 'update').resolve() for s in state_folders()]:
        return ("This update's state folder isn't the one of the server installed here, so nothing was changed. If it "
                'is the right folder, set SWITCHBOARD_STATE_DIR in ~/.config/switchboard/server.env to it, then update again.')
    if any(runs.resolve() != ours.resolve() for runs, ours in unit_files()):
        return "The Switchboard services on this computer belong to another home folder, so nothing was changed."
    return None


class Log:
    """update.log. A line that can't be written, on a full disk, is lost and stops nothing."""
    def __init__(self, path):
        self.f = open(path, 'ab', buffering=0)

    def write(self, text):
        try:
            self.f.write(text.encode('utf-8', 'replace'))
        except OSError:
            pass

    def fileno(self):
        return self.f.fileno()

    def close(self):
        self.f.close()


def end_group(pid):
    """Ends what the installer `pid` started and left running, such as a `switchboard stop` that would still take parts
    down. install() gives the installer a process group of its own, so this reaches nothing else."""
    for sig in (signal.SIGTERM, signal.SIGKILL):
        try:
            os.killpg(pid, sig)
            for _ in range(50):
                time.sleep(0.1)
                os.killpg(pid, 0)
        except OSError:  # none left (macOS says "not permitted" when only ended ones are)
            return


def take_lock():
    """The lock of one install at a time, as an open file, or RuntimeError. install() hands it to install-server.sh, so
    it's held for as long as either of them runs, and the system frees it when both are gone. The file stays."""
    if sys.platform == 'win32':
        import msvcrt
        fd = os.open(SHARE / 'update' / 'install.lock', os.O_RDWR | os.O_CREAT, 0o600)
        try:
            msvcrt.locking(fd, msvcrt.LK_NBLCK, 1)
        except OSError:
            os.close(fd)
            raise RuntimeError('Another server update is running.') from None
        return fd
    import fcntl
    lock_path = SHARE / 'install.lock'
    for _ in range(5):
        try:
            fd = os.open(lock_path, os.O_RDWR | os.O_CREAT, 0o600)
        except OSError as e:
            raise RuntimeError(f'could not write in ~/.local/share/switchboard ({e.strerror}), so nothing was changed') from None
        locked = True
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            os.close(fd)
            raise RuntimeError('An update is already running on this computer. If it never ends, restart the home computer.') from None
        except OSError:  # a disk that can't lock files: the installer says so and goes on, and so does this
            locked = False
        if not locked:
            return fd
        try:
            a, b = os.fstat(fd), os.stat(lock_path)
            if (a.st_dev, a.st_ino) == (b.st_dev, b.st_ino):
                return fd
        except OSError:
            pass
        os.close(fd)
    raise RuntimeError('An update is already running on this computer. If it never ends, restart the home computer.')


def windows_reason(line):
    # Only fixed messages reach the status file. Paths and command output stay in the log.
    if not line.startswith('install-server: '):
        return None
    for marker, words in (
        ('could not be put back', 'Restart this PC and run the installer again to restore the previous server.'),
        ('put back, but it does not answer', 'The previous server was restored but is not answering. Check the server log.'),
        ('ports.json', 'Check ports.json and run the installer again with the previous ports.'),
        ('Another install is running', 'Another install is running. Try again when it finishes.'),
        ('OpenSSH client is missing', 'Turn on OpenSSH Client in Windows Optional features and try again.'),
        ('did not match its checksum', 'The Python download did not match its checksum. Download it again.'),
        ('no free port', 'No free port was found. Free a port and try again.'),
        ('-OtherPorts', 'A port is in use. Run the installer with -OtherPorts.'),
        ('ports could not be checked', 'Check the server ports and try again.'),
        ('logon task', 'Check the Switchboard sign-in tasks in Task Scheduler and try again.'),
        ('server did not start', 'The server did not start. Check the server log.'),
        ('could not get the new server ready', 'Setup could not prepare the update. Check the installer log.'),
        ('there is no hub', 'The hub is missing. Download the complete Windows kit.'),
    ):
        if marker in line:
            return words
    return None


def windows_install(top, no_hub, no_logon, st, log):
    exe = Path(os.environ['SystemRoot']) / 'System32/WindowsPowerShell/v1.0/powershell.exe'
    script = top / 'scripts/install/install-server.ps1'
    if not no_hub and not (top / 'native/dist/switchboard-hub.exe').is_file():
        raise RuntimeError('This kit has no Windows hub. The installed hub was left alone.')
    argv = [str(exe), '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', str(script),
            '-NoSetup', '-NoLink', '-KeepPython']
    if no_hub:
        argv.append('-NoHub')
    argv.append('-NoLogon' if no_logon else '-Logon')
    st.put(step='server')
    p = subprocess.Popen(argv, cwd=str(top), stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                         stderr=subprocess.STDOUT, text=True, errors='replace', creationflags=0x08000000)
    reason = None
    for line in p.stdout:
        log.write(line)
        if line.startswith('install-server: '):
            reason = windows_reason(line)
        if line.startswith('== Running it'):
            try:
                st.put(step='restarting')
            except OSError:
                pass  # keep draining and wait for the installer
    return p.wait(), [reason] if reason else []


def installer_error(text):
    # Put the recovery instructions first, even after a very long path or log prefix.
    marker = 'put back, but did not start: '
    command = 'Run: switchboard start --missing'
    if marker in text and command in text.split(marker, 1)[1]:
        parts = text.split(marker, 1)[1].split(command, 1)[0].strip()
        return f'The previous server was {marker}{parts} {command}'
    return text[:400]


def install(top, no_hub, st, log, lock):
    argv = ['bash', str(top / 'scripts' / 'install' / 'install-server.sh'), '--yes', '--no-setup', '--plain']
    if no_hub:
        argv.append('--no-hub')
    env = dict(os.environ, PATH=f"{BIN}:{os.environ.get('PATH') or '/usr/bin:/bin'}", NO_COLOR='1', SWITCHBOARD_LOCK_FD=str(lock))
    p = subprocess.Popen(argv, cwd=str(top), stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                         stderr=subprocess.STDOUT, env=env, text=True, errors='replace', start_new_session=True,
                         pass_fds=(lock,))
    tail, rollback = [], None
    for line in p.stdout:
        log.write(line)
        if 'put back, but did not start: ' in line and 'switchboard start --missing' in line:
            rollback = line.rstrip()
        tail = (tail + [line.rstrip()])[-12:]
        if line.startswith('== '):
            name = line[3:].strip()
            step = next((v for k, v in STEPS.items() if name.startswith(k)), None)
            if name.startswith('Running it'):
                step = 'restarting'
            if step:
                try:
                    st.put(step=step)
                except OSError:  # a full disk: how far it is isn't worth stopping for
                    pass
    code = p.wait()
    if code < 0:  # killed: what it was running goes on without it
        end_group(p.pid)
    return code, [rollback] if rollback else tail


def replaced():
    """[(what an update replaces, where the installer keeps the one from before)]. The server's folder is last: its
    app.old is there from the first change until the new server has answered, so it says that an update isn't finished."""
    return [(p, p.with_name(p.name + '.old')) for p in (SHARE / 'python', BIN / 'switchboard-hub', SHARE / 'app')]


def installer_recovery():
    """Only the installer restores saved service definitions and their matching ports."""
    unit = ('Library/LaunchAgents/com.switchboard.hub.plist.old' if sys.platform == 'darwin'
            else '.config/systemd/user/switchboard-hub.service.old')
    return (SHARE / 'run' / 'ports-was').is_dir() or (
        (SHARE / 'app.old').is_dir() and (HOME / unit).is_file())


def clear_old(running):
    """Before the installer runs: what an earlier update left behind goes, so that an app.old there afterwards is this
    update's. Unless the server that runs (version `running`) isn't the one in the folder: then app.old may be the only
    one that works, and the installer puts it back first."""
    if installer_recovery():
        return
    here = app_version()
    if (SHARE / 'app.old').is_dir() and (
            (SHARE / 'python.old').exists() or (BIN / 'switchboard-hub.old').exists()
            or (running and here and here != running)
            or (not here and (SHARE / 'app.old' / 'VERSION').is_file())):
        return
    for new, old in replaced():
        if old.exists() and not new.exists():
            old.rename(new)
        elif old.is_symlink():
            old.unlink()
        elif old.is_dir():
            shutil.rmtree(old)
        elif old.exists():
            old.unlink()


def repair(log):
    """After an installer that failed or was killed: the version from before is back as a whole, and every part runs. It
    has to work on a full disk, so nothing here depends on a write."""
    if installer_recovery():
        log.write('Run the installer again to restore the previous services and ports.\n')
        return False
    unfinished = (SHARE / 'app.old').is_dir()
    downloads = [SHARE / 'downloads' / name for name in ('node', 'python')]
    for new, old in (replaced() if unfinished else []) + [(d, d.with_name(d.name + '.old')) for d in downloads]:
        if not old.exists() or new in downloads and new.exists():
            continue
        try:
            if new.is_dir():
                bad = new.with_name(f'{new.name}.bad-{os.getpid()}')
                new.rename(bad)
                try:
                    old.rename(new)
                except OSError:
                    bad.rename(new)
                    raise
                shutil.rmtree(bad, ignore_errors=True)
            else:
                old.replace(new)
        except OSError as e:
            log.write(f'{old} could not be put back: {e}\n')
            if new not in downloads:
                # Leave app.old for the installer's recovery pass. Do not restart a mixed installation.
                return False
    # Some parts may run on the new files. Then all are restarted, and after that, or when the installer put the old
    # version back itself, the ones that are down are started.
    for args in [['restart']] * unfinished + [['start', '--missing']]:
        try:
            subprocess.run([str(BIN / 'switchboard'), *args], stdout=log, stderr=log, timeout=300, check=False)
        except (OSError, subprocess.SubprocessError) as e:
            log.write(f'switchboard {" ".join(args)}: {e}\n')


def app_version():
    """The version in the server's folder, or None."""
    try:
        return next(iter((SHARE / 'app' / 'VERSION').read_text(encoding='utf-8').split()), None)
    except (OSError, UnicodeDecodeError):
        return None


def went_in(want, was):
    """After an installer that failed or was killed, and the repair: whether version `want` is in for good. app.old goes
    away once the new server has answered, or when the old one is put back, and then the version is `was`. With both
    the same it can't be told."""
    return bool(was) and was != want and app_version() == want and not (SHARE / 'app.old').exists()


def own_folder(d):
    """A folder in `d` for this update's kit. The ones of updaters that are gone are removed."""
    if sys.platform == 'win32':
        # os.kill(pid, 0) on Windows can end a process. Never probe other workers here.
        import tempfile
        # Under the install lock. A PowerShell child can outlive its parent,
        # so reclaim only a staging directory that never reached installer launch.
        for old in d.glob('work-*'):
            try:
                if (not old.is_symlink() and not getattr(old.lstat(), 'st_file_attributes', 0) & 1024
                        and (old / '.sb-staging').is_file()):
                    shutil.rmtree(old, ignore_errors=True)
            except OSError:
                pass
        work = Path(tempfile.mkdtemp(prefix='work-', dir=d))
        (work / '.sb-staging').touch()
        return work
    for p in [d / 'work', *d.glob('work-*')]:
        pid = p.name.partition('-')[2]
        if p.name != 'work' and (not pid.isascii() or not pid.isdigit() or len(pid) > 10 or not 0 < int(pid) < 2**31):
            continue
        try:
            if pid.isdigit() and int(pid) != os.getpid():
                os.kill(int(pid), 0)
                continue
        except ProcessLookupError:
            pass
        except OSError:
            continue
        shutil.rmtree(p, ignore_errors=True)
    work = d / f'work-{os.getpid()}'
    work.mkdir(parents=True)
    return work


def lock_id(d):
    """Which lock file is there: one that another update made since is not this one's to remove."""
    try:
        s = (d / 'lock').stat()
    except OSError:
        return None
    return s.st_ino, s.st_mtime_ns


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--version', required=True)
    ap.add_argument('--sha256', required=True)
    ap.add_argument('--repo', required=True)
    ap.add_argument('--dir', required=True)
    ap.add_argument('--url', required=True)
    ap.add_argument('--list', required=True)
    ap.add_argument('--key', action='append', required=True)
    ap.add_argument('--no-hub', action='store_true')
    ap.add_argument('--no-logon', action='store_true')
    a = ap.parse_args()
    d = Path(a.dir)
    st = State(d)
    work, lock, installing = None, None, False
    log = Log(d / 'update.log')
    log.write(f'\n== Updating to {a.version} at {time.ctime()}\n')
    try:
        why = not_ours(d)
        if why:
            raise RuntimeError(why)
        lock = take_lock()
        work = own_folder(d)  # (after the lock: a running installer may still use the kit of an updater that is gone)
        st.put(step='downloading', got=0, total=0)
        if signed_sha(a.list, a.key, a.version) != a.sha256:
            raise ValueError("the app asked for another file than the release's signed list has, so it was not installed")
        kit = work / 'kit.tar.gz'
        got = download(a.url, kit, st)
        if got != a.sha256:
            raise ValueError("the download doesn't match the release's signed list, so it was not installed")
        st.put(step='unpacking')
        top = unpack(kit, work / 'kit')
        v = (top / 'VERSION').read_text(encoding='utf-8').split()[0] if (top / 'VERSION').is_file() else ''
        if v != a.version:
            raise ValueError(f'the kit says {v or "no version"}, not {a.version}')
        st.put(step='checking')
        if not st.ours():
            raise RuntimeError('another update took over')
        if sys.platform == 'win32':
            (work / '.sb-staging').unlink()
            code, tail = windows_install(top, a.no_hub, a.no_logon, st, log)
        else:
            clear_old(st.s.get('from'))
            installing = True
            code, tail = install(top, a.no_hub, st, log, lock)
        if code != 0:
            last = next((t for t in reversed(tail) if t.strip()), '')
            raise RuntimeError(f'the installer stopped ({last or f"exit {code}"})')
        result = {'step': 'done', 'ok': True, 'error': None}
    except Exception as e:
        log.write(f'failed: {e}\n')
        result = {'ok': False, 'error': installer_error(str(e))}
        if installing:  # before the installer ran, nothing was touched
            if repair(log) is False:
                result['error'] = ('The previous installation could not be put back. Check storage and run the server '
                                   'installer again on the home computer.')
            elif went_in(a.version, st.s.get('from')):
                log.write('the new version had answered, so the update is done\n')
                result = {'step': 'done', 'ok': True, 'error': None}
    # The result comes last: once it's there, or the lock is gone, the next update may start. The kit goes first, which
    # also makes room for the result on a full disk.
    if work:
        shutil.rmtree(work, ignore_errors=True)
    if lock is not None:
        os.close(lock)
    if st.ours():
        try:
            st.put(**result, finished=time.time())
        except OSError as e:
            log.write(f'the result could not be saved: {e}\n')
        (d / 'lock').unlink(missing_ok=True)  # serverctl.start_update made it
    log.close()


if __name__ == '__main__':
    main()
