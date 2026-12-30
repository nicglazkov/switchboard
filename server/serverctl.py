"""The server looking after itself, for the app's Settings > Server: what runs and how well, its logs, a restart, and
an update to a newer release.

An update installs the newest release's server kit the way the install line does (get-server.sh): download it,
check it, unpack it, run its install-server.sh. The installer stops and starts this server, so the work runs in
selfupdate.py, outside it (a systemd transient unit on Linux, its own session elsewhere), and writes how far it got
to <state>/update/state.json, which this server reads back once it is running again.

The app names the version and the kit's SHA-256, which it read from the release's signed latest.json. selfupdate.py
does not take its word for it: it reads that list and its signature itself, checks them with the release key this
server was installed with (update.pub, which pack-server-kit.sh puts in the kit), and installs the kit only when its
SHA-256 is the one in the signed list.
"""
import hashlib, json, os, platform, re, shlex, shutil, socket, subprocess, sys, threading, time, urllib.request
from pathlib import Path

import winhome
import durable
import logfile
import ports
import releases as releases_mod

KIT = 'switchboard-server-kit.tar.gz'
VERSION_RE = re.compile(r'\d{1,4}\.\d{1,4}\.\d{1,4}')
SHA_RE = re.compile(r'[0-9a-f]{64}')
KEY_RE = re.compile(r'[A-Za-z0-9+/]{43}=')
PARTS = ('server', 'hub', 'downloads')
LOG_LINES = 400
STARTED = time.time()
# An update that has said nothing for this long has died (the machine slept or restarted mid-way).
STALE_AFTER = 15 * 60

HOME = Path.home()
SHARE = HOME / '.local' / 'share' / 'switchboard'
APP = SHARE / 'app'
BIN = HOME / '.local' / 'bin'
HERE = Path(__file__).resolve().parent
# This computer's own hub and downloads, for the two checks below. A run beside the installed one (a test, a second
# copy) names its own: SWITCHBOARD_HUB_URL, or a port as ports.py reads them.
HUB_URL = (os.environ.get('SWITCHBOARD_HUB_URL') or f'http://127.0.0.1:{ports.read()[2]}').rstrip('/')
DOWNLOADS_URL = f'http://127.0.0.1:{ports.read()[1]}'


def codeprint(root):
    """One SHA-256 over the server's Python files and sb.py under `root` (names and bytes). The kit and
    deploy-server.sh write it into VERSION, so a copy whose files come from two versions can be told from a whole one.
    Line ends are read as one kind, for a copy that git or an editor changed on Windows. '' when it can't be read."""
    root = Path(root)
    h = hashlib.sha256()
    try:
        for f in sorted((root / 'server').glob('*.py')) + [root / 'agent' / 'sb.py']:
            h.update(f'{f.parent.name}/{f.name}\n'.encode())
            h.update(hashlib.sha256(f.read_bytes().replace(b'\r\n', b'\n')).digest())
    except OSError:
        return ''
    return h.hexdigest()


def _read_version():
    """(version, commit, why not known) of the files next to this one, as they are now."""
    root = HERE.parent
    try:
        lines = (root / 'VERSION').read_text(encoding='utf-8').splitlines()
    except (OSError, UnicodeDecodeError):
        lines = []
    m = re.match(r'(\d+\.\d+\.\d+)(?:\s*\(([0-9a-f]{4,40})\))?', lines[0].strip()) if lines else None
    if m:
        code = next((x.split()[1] for x in lines[1:] if re.fullmatch(r'code [0-9a-f]{64}\s*', x)), None)
        if code and code != codeprint(root):  # (an older VERSION has no code line, and is believed)
            return '', '', f"Its files don't match version {m.group(1)}, which its VERSION file names."
        return m.group(1), m.group(2) or '', None
    # A git checkout has its files and native/Cargo.toml from one commit. A copy with no .git may have them from two:
    # its Cargo.toml says nothing about the Python files beside it.
    if (root / '.git').exists():
        try:
            m = re.search(r'^version = "(\d+\.\d+\.\d+)"', (root / 'native' / 'Cargo.toml').read_text(encoding='utf-8'), re.M)
        except (OSError, UnicodeDecodeError):
            m = None
        if m:
            return m.group(1), '', None
    return '', '', 'It has no VERSION file that says which version its files are.'


_running = {}  # what _read_version said when this server started, by folder


def _version():
    """Read once, when this module loads: files put in place later are not the code that is running."""
    if HERE not in _running:
        _running[HERE] = _read_version()
    return _running[HERE]


def version():
    """(version, commit) of the code that is running, or ('', '') when that can't be told (see version_note)."""
    return _version()[:2]


def version_note():
    """Why version() can't say, or None."""
    return _version()[2]


def vkey(v):
    return tuple(int(x) for x in v.split('.')) if v and VERSION_RE.fullmatch(v) else ()


def mode():
    """How the parts run: "systemd", "launchd", "plain", "windows", or "checkout" (python3 server/server.py by hand
    from a copy of the repository: nothing to restart or update from here)."""
    if sys.platform == 'win32':
        return 'windows'
    if HERE != (APP / 'server').resolve():
        return 'checkout'
    if sys.platform == 'darwin' and (HOME / 'Library' / 'LaunchAgents' / 'com.switchboard.server.plist').is_file():
        return 'launchd'
    if (HOME / '.config' / 'systemd' / 'user' / 'switchboard.service').is_file() and shutil.which('systemctl'):
        return 'systemd'
    return 'plain'


def in_systemd():
    """Whether this process is the systemd user service "switchboard". A checkout can run as one too, and its log is
    then in the journal, although mode() says "checkout" (there is still nothing to update or restart from here)."""
    if not (sys.platform.startswith('linux') and shutil.which('systemctl')):
        return False
    try:
        r = subprocess.run(['systemctl', '--user', 'show', 'switchboard', '-p', 'MainPID'], capture_output=True,
                           text=True, timeout=5)
    except (OSError, subprocess.SubprocessError):
        return False
    return r.stdout.strip() == f'MainPID={os.getpid()}'


def stuck(m=None):
    """What keeps this server from restarting itself, as one word: "windows", "checkout", or "command" (the
    switchboard command is not where the installer puts it). None when it can."""
    m = m or mode()
    if m == 'windows' and sys.platform == 'win32' and winhome.installed(HERE, os.environ):
        return None
    if m in ('windows', 'checkout'):
        return m
    return None if (BIN / 'switchboard').is_file() else 'command'


def why_not(m=None):
    """Why this server can't restart or update itself from the app, or None when it can. Said in Settings > Server,
    so the words are about updating; keys.by_hand has the ones for a change of mode."""
    return {'windows': 'On Windows, only the standard installation with sign-in tasks supports these controls.',
            'checkout': 'This server runs from a copy of the code, so update it there (git pull) and start it again.',
            'command': "The switchboard command isn't in ~/.local/bin, so run the install line on the server once.",
            }.get(stuck(m))


def _probe(url, timeout=1.5):
    try:
        # this computer's own hub and download page: never through a proxy (see nodes.direct_open)
        with urllib.request.build_opener(urllib.request.ProxyHandler({}),
                                               urllib.request.HTTPSHandler(context=releases_mod.context())).open(url, timeout=timeout) as r:
            return r.read(4000)
    except Exception:
        return None


def hub_installed():
    """Was a hub put on this computer (not with --no-hub)? When that cannot be told, yes. No request is made."""
    if os.environ.get('SWITCHBOARD_HUB_URL'):
        return True  # it is somewhere else
    if sys.platform == 'win32':
        base = HERE.parent.parent  # install-server.ps1: app, the command and the hub are all in one folder
        if HERE.parent.name != 'app' or not (base / 'switchboard.ps1').is_file():
            return True  # a copy of the repository
        exe = base / 'switchboard-hub.exe'
    elif mode() == 'checkout':
        return True
    else:
        exe = BIN / 'switchboard-hub'
    return exe.is_file() or exe.with_name(exe.name + '.old').is_file()  # .old: an update is swapping it right now


def hub():
    """{installed, running, version, open, linked} from the hub's /healthz on this machine."""
    installed = hub_installed()
    raw = _probe(HUB_URL + '/healthz')
    try:
        h = json.loads(raw) if raw else {}
    except (ValueError, RecursionError):
        h = {}
    if not isinstance(h, dict):
        h = {}
    return {'installed': installed, 'running': bool(h.get('ok')), 'version': h.get('version') or '',
            'open': h.get('open') or 0, 'linked': h.get('linked') or 0}


def downloads(keys=None):
    """{running, served}: whether the downloads answer on this computer. With keys only (`keys` is server.json's
    mode) they are not served on purpose (downloads.py), which is said instead of looking like a part that is down."""
    if keys == 'only':
        return {'running': False, 'served': False,
                'note': 'Not served with keys only. A new computer pairs with a code or a link.'}
    return {'running': _probe(DOWNLOADS_URL + '/node/SHA256SUMS') is not None, 'served': True}


def disk(path):
    try:
        u = shutil.disk_usage(path)
        return {'free': u.free, 'total': u.total}
    except OSError:
        return None


def update_dir(state):
    return Path(state) / 'update'


def update_state(state, now=None):
    """The last update's progress (selfupdate.py): {step, version, from, started, at, ok, error, ...}, or None."""
    try:
        s = json.loads((update_dir(state) / 'state.json').read_text(encoding='utf-8'))
    except (OSError, ValueError):
        return None
    if not isinstance(s, dict):
        return None
    now = now or time.time()
    if s.get('ok') is None and now - float(s.get('at') or 0) > STALE_AFTER:
        s = dict(s, ok=False, error="The update stopped part way (the server may have restarted). Try again.")
    return s


def info(state, latest=None, now=None, keys=None):
    """GET /api/server."""
    v, commit = version()
    m = mode()
    up = update_state(state, now)
    why, note = why_not(m), version_note()
    if why and note and not v:
        why += ' ' + "It can't tell which version it is. " + note
    out = {
        'ok': True, 'version': v, 'commit': commit, 'version_note': note, 'mode': m, 'started': STARTED,
        'host': socket.gethostname(), 'os': _os_name(), 'python': platform.python_version(),
        'hub': hub(), 'downloads': downloads(keys), 'disk': disk(state),
        'can_manage': why_not(m) is None, 'why_not': why, 'update': up,
        'install_line': f'curl -fsSL https://github.com/{releases_mod.repo() or releases_mod.REPO}'
                        f'/releases/latest/download/get-server.sh | bash',
    }
    if m == 'windows' and not why:
        out['start_at_login'], checking = winhome.login_status()
        if checking:
            out.update(can_manage=False, why_not='Checking the sign-in tasks...')
        elif out['start_at_login'] is None:
            out.update(can_manage=False, why_not='Could not verify the Windows sign-in tasks. Check Task Scheduler.')
    if latest:
        out['latest'] = latest
    return out


def _os_name():
    if sys.platform == 'darwin':
        return 'macOS ' + (platform.mac_ver()[0] or '')
    if sys.platform.startswith('linux'):
        try:
            for line in Path('/etc/os-release').read_text(encoding='utf-8').splitlines():
                if line.startswith('PRETTY_NAME='):
                    return line.split('=', 1)[1].strip().strip('"')
        except OSError:
            pass
        return 'Linux'
    return platform.system()


def log_folder(m=None):
    """Where the parts' logs are when they are plain files, or None (the journal has them, or nothing keeps them)."""
    m = m or mode()
    if m == 'launchd':
        return HOME / 'Library' / 'Logs' / 'Switchboard'
    if m == 'windows':  # install-server.ps1's $Base\logs
        base = os.environ.get('SWITCHBOARD_BASE') or Path(os.environ.get('LOCALAPPDATA') or HOME / 'AppData' / 'Local') / 'Switchboard'
        return Path(base) / 'logs'
    return SHARE / 'logs' if m == 'plain' else None


def logs(part, lines=200):
    """The newest `lines` lines of one part's log, as text."""
    if part not in PARTS:
        raise ValueError('no such part')
    lines = max(10, min(int(lines), LOG_LINES))
    m = mode()
    if m == 'systemd' or m == 'checkout' and in_systemd():
        unit = 'switchboard' if part == 'server' else f'switchboard-{part}'
        try:
            r = subprocess.run(['journalctl', '--user', '-u', unit, '-n', str(lines), '--no-pager', '-o', 'short-iso'],
                               capture_output=True, text=True, timeout=10)
            return r.stdout or r.stderr
        except (OSError, subprocess.SubprocessError) as e:
            return f"Couldn't read the log: {e}"
    f = (log_folder(m) or SHARE / 'logs') / f'{part}.log'
    try:
        return '\n'.join(logfile.tail(f, lines))
    except OSError:
        return f'There is no log at {f} yet.'


def detach(argv, name, log_to=None):
    """Runs argv apart from this server, so stopping the server's service does not stop it too."""
    if sys.platform == 'win32':
        # A sign-in job may deny CREATE_BREAKAWAY_FROM_JOB. A plain retry
        # would die with that job. Ask Task Scheduler to launch
        # under the caller's identity, outside the task, with no window.
        try:
            with open(log_to or os.devnull, 'ab') as out:
                subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT,
                                 cwd=str(HOME), close_fds=True, creationflags=0x01000208)
        except PermissionError as e:
            if e.winerror != 5:
                raise
            try:
                winhome.launch(argv, HOME, log_to)
            except subprocess.CalledProcessError as exc:
                raise OSError(exc.stderr) from exc
        return
    env = dict(os.environ, PATH=f"{BIN}:{os.environ.get('PATH') or '/usr/bin:/bin'}")
    if mode() == 'systemd' and shutil.which('systemd-run'):
        unit = f'{name}-{os.urandom(8).hex()}'
        r = subprocess.run(['systemd-run', '--user', '--collect', '--quiet', f'--unit={unit}',
                            f'--setenv=PATH={env["PATH"]}', '--', *argv], capture_output=True, text=True, timeout=20)
        if r.returncode == 0:
            return
    out = open(log_to, 'ab') if log_to else subprocess.DEVNULL
    try:
        subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT, env=env,
                         cwd=str(HOME), start_new_session=True, close_fds=True)
    finally:
        if log_to:
            out.close()


def restart(before=None):
    """POST /api/server/restart: every part stops and starts again a moment from now."""
    why = why_not()
    if why:
        raise PermissionError(why)
    # A beat first, so this answer reaches the app before the server goes.
    if sys.platform == 'win32':
        base = winhome.installed(HERE, os.environ)
        if not base or winhome.login() is None:
            raise PermissionError('Check the Windows sign-in tasks before restarting.')
        argv = winhome.shell() + ['-Command', r'Start-Sleep 1; & (Join-Path $env:LOCALAPPDATA "Switchboard\switchboard.ps1") restart']
    else:
        argv = ['/bin/sh', '-c', f'sleep 1; exec {shlex.quote(str(BIN / "switchboard"))} restart']
    # Only persist a change of connection mode after the restart checks pass.
    if before is not None:
        before()
    detach(argv, 'switchboard-restart')
    return {'ok': True}


def update_keys():
    """The release's public keys (base64, one to a line) in update.pub next to this file. More than one while the key
    is being changed. Empty for a server from a kit that was packed without one, or from a copy of the code."""
    try:
        lines = (HERE / 'update.pub').read_text(encoding='ascii').splitlines()
    except (OSError, UnicodeDecodeError):
        return []
    return [x.strip() for x in lines if KEY_RE.fullmatch(x.strip())]


def cannot_update():
    """Why this server would refuse any update from the app, or None. The list of waiting updates says the same."""
    if why_not():
        return why_not()
    if not releases_mod.repo():
        return 'Updates from GitHub are turned off on this server (SWITCHBOARD_RELEASES=off).'
    if not update_keys():
        return ("This server has no release key, so it can't check that an update is genuine. Run the install line once on "
                'the server.')
    return None


def start_update(state, want, sha, busy_ok=False, now=None):
    """POST /api/server/update {version, sha256}: installs that release's server kit if the release's
    signed list names it with that SHA-256."""
    why = cannot_update()
    if why:
        raise PermissionError(why)
    if not (isinstance(want, str) and VERSION_RE.fullmatch(want)):
        raise ValueError('That is not a version.')
    if not (isinstance(sha, str) and SHA_RE.fullmatch(sha)):
        raise ValueError("That is not the kit's SHA-256.")
    r, keys = releases_mod.repo(), update_keys()
    cur, _ = version()
    if not cur:
        # It used to take any version then, an old one too: the check below needs something to compare with. The
        # install line puts the VERSION file back.
        raise ValueError('This server does not know its own version (its VERSION file is missing or damaged), so it '
                         'cannot tell an update from a downgrade. Run the install line again on the server.')
    if vkey(want) < vkey(cur):
        raise ValueError(f'This server already has {cur}.')
    now = now or time.time()
    d = update_dir(state)
    # One updater at a time: two taps (the desktop and the phone) must not start two, each clearing the other's
    # download from the folder they share. The check and the start are one step here, and the lock file holds for
    # as long as the updater runs.
    with _starting:
        s = update_state(state, now)
        running = bool(s and s.get('ok') is None)
        if running and not busy_ok:
            raise RuntimeError('An update is already running.')
        d.mkdir(parents=True, exist_ok=True)
        _take_lock(d, now, running, busy_ok)
        first = {'step': 'starting', 'version': want, 'from': cur, 'started': now, 'at': now, 'ok': None, 'error': None}
        try:
            durable.put(d / 'state.json', json.dumps(first))
            # The updater runs from a copy: the installer replaces the folder this one is in.
            tool = d / 'selfupdate.py'
            for f in ('ed25519.py', 'selfupdate.py') + (('cacert.pem',) if sys.platform == 'win32' else ()):
                shutil.copyfile(HERE / f, d / f)
            argv = [sys.executable or 'python3', '-I', str(tool), '--version', want, '--sha256', sha, '--repo', r,
                    '--dir', str(d), '--url', releases_mod.asset(r, want, KIT), '--list', releases_mod.asset(r, want, 'latest.json')]
            for k in keys:
                argv += ['--key', k]
            if sys.platform == 'win32':
                login = winhome.login()
                if login is None:
                    raise RuntimeError('Could not verify the Windows sign-in tasks.')
                if not login:
                    argv.append('--no-logon')
                if not hub_installed():
                    argv.append('--no-hub')
            elif not any((BIN / n).is_file() for n in ('switchboard-hub', 'switchboard-hub.old')):
                argv.append('--no-hub')
            detach(argv, 'switchboard-update', log_to=d / 'update.log')
        except BaseException as e:  # it never started: nothing is left that says an update is running
            try:
                durable.put(d / 'state.json', json.dumps(dict(first, ok=False, error=f"The update couldn't start ({e}).")))
            except OSError:
                pass
            (d / LOCK).unlink(missing_ok=True)
            raise
    return {'ok': True, 'update': first}


LOCK = 'lock'    # <state>/update/lock: there while an updater runs (selfupdate.py takes it away when it ends)
LOCK_FRESH = 60  # a lock this new is never taken over, whatever state.json says
_starting = threading.Lock()


def _take_lock(d, now, running, force):
    """Makes the lock file, or RuntimeError when another start holds it. One left behind by an updater that died
    (nothing running by state.json, or the user said to go ahead anyway) is taken over."""
    lock = d / LOCK
    for _ in range(2):
        try:
            fd = os.open(lock, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        except FileExistsError:
            try:
                age = time.time() - lock.stat().st_mtime
            except OSError:
                continue  # gone this moment: try again
            if not force and (running or age < LOCK_FRESH):
                break
            lock.unlink(missing_ok=True)
            continue
        with os.fdopen(fd, 'w') as f:
            f.write(str(int(now)))
        return
    raise RuntimeError('An update is already running.')


version()  # now, while the files on disk are the ones being loaded


if __name__ == '__main__' and sys.argv[1:2] == ['codeprint'] and len(sys.argv) == 3:
    print(codeprint(sys.argv[2]))  # pack-server-kit.sh, install-server.sh and deploy-server.sh write it into VERSION
