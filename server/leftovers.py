"""What Switchboard keeps on a computer outside its programs, in one list, for everything that uninstalls it.

`switchboard uninstall`, `switchboard.ps1 uninstall` and both installers' own uninstall run this file, so they give
the same list. They remove the programs themselves (the server, the hub, the node, the services); this has the rest:
settings, history, logs, copies of Claude Code's files, keys, and what is never removed but should be named.

  leftovers.py keys   [--os mac|linux|windows]                      the keys that are here, one line each
  leftovers.py chats  [--os ...]                                   the Codex chats still running: a number, or "?"
  leftovers.py sweep  [--os ...] [--purge] [--keys] [--node] [--helper-stays] [--server-only]

sweep prints one line for each thing, "removed<TAB>..." or "left<TAB>...", and "ok" last. No "ok" means it did not
get to the end, and then nobody may say that nothing is left. Without --purge it only looks. --keys: the person
agreed to remove saved keys. --node: switchboard-node is still installed and removes its own files after this.

It never opens a key, and it never removes a file it cannot tell is Switchboard's: that one is named instead. A check
that could not be made (no permission, a program that is missing or does not answer) is never read as "nothing there":
what it was about is kept and named, with why."""
import argparse, json, os, re, shutil, stat, subprocess, sys, threading
from pathlib import Path

SERVICE = 'switchboard-library'  # sb.py's KEY_SERVICE
APP_ID = 'com.glazkov.switchboard.desktop'  # leakscan: allow (keep equal to desktop_id in branding.toml)
MAC, LINUX, WINDOWS = 'mac', 'linux', 'windows'

# In ~/.local/share/switchboard: what the callers remove themselves.
PROGRAMS = {'app', 'app.old', 'app.new', 'downloads', 'downloads.new', 'downloads.old', 'run', 'update', 'env', 'env.new', 'no-service', 'install.lock', 'python',
            'python.old', 'python.new', 'uninstall', 'app.gone'}
SET_ASIDE = re.compile(r'(app|python)\.bad(-\d+)?')  # the new version, by an update that failed and was then killed
# What the node removes itself: its link, and with --purge this computer's key and its lists of devices.
_COPY = r'(\.bak|\.bad-[\d-]+)?'
NODE_LINK = re.compile(r'node\.json' + _COPY + r'|node\.lock')
NODE_KEYS = re.compile(r'(device\.key|node-port\.json|roster\.json|blocked\.json|paired\.json|roster-state\.json)' + _COPY + r'|keys\.lock')
# In ~/.config/switchboard people keep files of their own, so only these names are Switchboard's.
SETTINGS = re.compile(r'\.?((server|setup|fleet|apns|downloads|reaper|caps|stars|groups|projects|chat-icons|chat-icons_art|failover|model_switches|prep_ready|pull_requests|pr_watches|budget(?:\.[a-z0-9][a-z0-9-]{0,31})?|ports|node|node-port|nodes|roster|blocked|paired|roster-state|remote_runs|'
                      r'home-(?:move|arrive|taking|witness|stopping|other|owed|stepdown))\.json|(term|device|backup)\.key(\.next|\.home|\.kept)?|(node|keys|keys-next|home-change|home-files)\.lock|home-step\.\d+)'
                      r'(\.bak|\.bad|\.lock|\.tmp|\.bad-[\d-]+|(\.\d+)+\.tmp)?')
# The app's, in ~/.config/Switchboard on Linux. On a disk where that is the same folder, they are among the ones above.
APP_SETTINGS = re.compile(r'\.?(settings|update)\.json(\.bak|\.tmp|\.bad-[\d-]+|(\.\d+)+\.tmp)?')
# Dated copies made before Switchboard changes one of Claude Code's files (sb.py's _backup), and computer use's one.
COPY_OF = re.compile(r'(settings\.json|CLAUDE\.md|\.claude\.json)\.bak-sb-(\d{8}-\d{6}|computer-use)')


def budget_settings(path, info):
    """budget.<account>.json can also be a personal filename. Check the format Budget._save writes."""
    if info.st_size > 16384:
        return False
    try:
        with path.open('rb') as src:
            if not os.path.samestat(info, os.fstat(src.fileno())):
                return False
            data = json.loads(src.read(info.st_size + 1))
        after = path.lstat()
        if not os.path.samestat(info, after) or (info.st_mtime_ns, info.st_size) != (after.st_mtime_ns, after.st_size):
            return False
    except (OSError, ValueError, RecursionError):
        return False
    if not isinstance(data, dict) or set(data) != {'daily', 'five_hour', 'hard', 'lifted_until'}:
        return False
    hard = data['hard']
    return (isinstance(hard, dict) and set(hard) == {'on', 'daily', 'five_hour'}
            and type(hard['on']) is bool
            and all(v is None or type(v) in (int, float) for v in
                    (data['daily'], data['five_hour'], data['lifted_until'], hard['daily'], hard['five_hour'])))


class Places:
    """Where things are for one person on one kind of computer."""

    def __init__(self, system, home, env):
        self.os, self.home, self.env = system, home, env
        self.cfg = home / '.config' / 'switchboard'
        self.share = home / '.local' / 'share' / 'switchboard'
        self.helper = home / '.claude' / 'switchboard'
        self.ssh_key = home / '.ssh' / 'switchboard_ed25519'

    def whole(self):
        """(folder or file, what it is): Switchboard's alone, so --purge removes each one whole."""
        h, lib = self.home, self.home / 'Library'
        rows = []
        if self.os == MAC:
            rows += [(lib / 'Logs' / 'Switchboard', 'logs'), (lib / 'Logs' / 'switchboard-node.log', "switchboard-node's log"),
                     (lib / 'Logs' / 'switchboard-node.log.1', "switchboard-node's log"),
                     (lib / 'Application Support' / APP_ID, "the app's settings"), (lib / 'Preferences' / f'{APP_ID}.plist', "the app's settings"),
                     (lib / 'Caches' / APP_ID, "the app's cache"), (lib / 'HTTPStorages' / APP_ID, "the app's cache"),
                     (lib / 'Saved Application State' / f'{APP_ID}.savedState', "the app's cache")]
        if self.os == LINUX:
            # On a disk that takes capitals and small letters for the same, these are the server's own folders. Those have
            # files that stay, so they are left to part().
            rows += [(d, what) for d, server, what in ((h / '.config' / 'Switchboard', self.cfg, "the app's settings"),
                                                       (h / '.local' / 'share' / 'Switchboard', self.share, "the app's logs"))
                     if not same(d, server)]
            rows.append((h / '.local' / 'state' / 'switchboard', "the app's logs"))
        if self.os == WINDOWS and self.env.get('APPDATA'):
            rows.append((Path(self.env['APPDATA']) / 'Switchboard', "the app's settings"))
        return rows + [(h / '.cache' / 'switchboard', 'downloaded files and caches')]

    def apps(self):
        """(path, how to remove it): the app, which has no uninstaller on a Mac or on Linux, and a program moved aside for the server's."""
        if self.os == MAC:
            top = Path(self.env.get('SWITCHBOARD_APPLICATIONS') or '/Applications')
            return [(d / 'Switchboard.app', 'the app. Quit it and move it to the Trash.') for d in (top, self.home / 'Applications')]
        if self.os == LINUX:
            data = self.home / '.local' / 'share'
            bin = self.home / '.local' / 'bin'
            rows = [(bin / n, 'the app. Quit it and delete this file.') for n in ('switchboard-app', 'Switchboard')
                    if not one_name(bin / n, bin / 'switchboard')]  # (the command itself, on a disk where they are the same)
            if compiled(bin / 'switchboard'):  # the app's old name, or its link; the server's command is a script
                rows.append((bin / 'switchboard', "the app's old name. Quit it and delete this file."))
            rows.append((bin / 'switchboard-before', 'a program that was called switchboard before the server came. It was moved aside, '
                         "and Switchboard's server didn't make it. Delete it if you don't want it."))  # (install-server.sh app_aside)
            rows.append((data / 'applications' / 'switchboard.desktop', "the app's menu entry. Delete it with the app."))
            icons, bad = [], []
            for d, _, names in os.walk(data / 'icons', onerror=lambda e: None if isinstance(e, FileNotFoundError) else bad.append(Path(e.filename))):
                icons += [Path(d) / 'switchboard.png'] if 'switchboard.png' in names else []
            return (rows + [(p, "the app's icon. Delete it with the app.") for p in sorted(icons)] +
                    [(p, "may have the app's icon. This folder could not be read.") for p in bad])
        return []


def compiled(p):
    try:
        with open(p, 'rb') as f:
            return f.read(4) == b'\x7fELF'
    except (FileNotFoundError, NotADirectoryError):
        return there(p)  # (a link to an app that is gone)
    except OSError:
        return True


def there(p):
    """False only when it is certainly not there."""
    try:
        os.lstat(p)
    except (FileNotFoundError, NotADirectoryError):
        return False
    except OSError:
        pass
    return True


def one_name(a, b):
    """Whether two names are the same file, folder or link."""
    try:
        return os.path.samestat(os.lstat(a), os.lstat(b))
    except OSError:
        return False


def same(a, b):
    """Whether two paths lead to one folder, None when that can't be told. A link of its own to b is not b."""
    if one_name(a, b):
        return True
    try:
        return not stat.S_ISLNK(os.lstat(a).st_mode) and os.path.samefile(a, b)
    except (FileNotFoundError, NotADirectoryError):
        return False
    except OSError:
        return None


def is_dir(p):
    """True as well for one that is there and could not be looked at."""
    try:
        return stat.S_ISDIR(os.stat(p).st_mode)
    except (FileNotFoundError, NotADirectoryError):
        return False
    except OSError:
        return True


def redirected(info):
    return bool(getattr(info, 'st_file_attributes', 0) & getattr(stat, 'FILE_ATTRIBUTE_REPARSE_POINT', 0x400))


def look(p, through=False):
    """(the names in a folder, why it could not be read or ''). A link to somewhere else is not gone into, unless through."""
    try:
        if not through:
            info = os.lstat(p)
            if stat.S_ISLNK(info.st_mode) or redirected(info):
                return [], 'it is a link to somewhere else'
        return sorted(os.listdir(p)), ''
    except FileNotFoundError:
        return [], ''
    except OSError as e:
        return [], (e.strerror or type(e).__name__) if there(p) else ''


def ask(*argv):
    """(how it ended, what it printed, its errors), or None when it could not run or did not answer."""
    try:
        r = subprocess.run(argv, stdin=subprocess.DEVNULL, capture_output=True, text=True, errors='replace', timeout=30)
        return r.returncode, r.stdout, r.stderr
    except (OSError, subprocess.SubprocessError):
        return None


def run(*argv):
    """How a program ended, or None when it could not run. What it prints is dropped unread."""
    try:
        return subprocess.run(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                              timeout=30).returncode
    except (OSError, subprocess.SubprocessError):
        return None


def program(name, places):
    """Where a program is: on PATH, or in the places the helper looks too (a service's PATH is short)."""
    return shutil.which(name) or next((f for f in (f'{d}/{name}' for d in places) if os.path.isfile(f)), None)


# ---------------------------------------------------------------- saved keys (never their values)
class Store:
    """The computer's own key store: is there anything of Switchboard's in it, and take that out."""

    def __init__(self, system):
        self.os = system
        self.name = {MAC: 'the Mac keychain', LINUX: 'the Secret Service (your keyring)', WINDOWS: 'Windows Credential Manager'}[system]

    def _targets(self):
        r = ask('cmdkey', '/list')
        return sorted(set(re.findall(re.escape(SERVICE) + r':[^\s"]+', r[1]))) if r and r[0] == 0 else None

    def any(self):
        """True, False, or None when it could not be asked."""
        if self.os == WINDOWS:
            found = self._targets()
            return None if found is None else bool(found)
        if self.os == MAC:
            rc = run('security', 'find-generic-password', '-s', SERVICE)
            return {0: True, 44: False}.get(rc)  # 44: no such item
        tool = program('secret-tool', ('/usr/bin', '/usr/local/bin'))
        if not tool:
            # sb.py keeps keys in a file in its own folder then. A keyring here may have some from before it was removed.
            data = Path.home() / '.local' / 'share'
            return None if any(there(data / d) for d in ('keyrings', 'kwalletd')) else False
        return self._found(tool)

    def _found(self, tool):
        """`secret-tool search` prints what it finds with its value, so only the first byte is taken: something, or not."""
        if not os.environ.get('DBUS_SESSION_BUS_ADDRESS'):
            return None
        try:
            with subprocess.Popen([tool, 'search', 'service', SERVICE], stdin=subprocess.DEVNULL, bufsize=0,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE) as p:
                timer = threading.Timer(30, p.kill)
                timer.start()
                try:
                    if p.stdout.read(1):
                        p.kill()
                        return True
                    failed = bool(p.stderr.read(1))  # (it ends with 1 for nothing found too, but says nothing then)
                    rc = p.wait()
                    return False if rc == 0 or (rc == 1 and not failed) else None
                finally:
                    timer.cancel()
        except OSError:
            return None

    def clear(self):
        if self.os == WINDOWS:
            for t in self._targets() or []:
                run('cmdkey', f'/delete:{t}')
        elif self.os == MAC:
            for _ in range(1000):  # one item goes at a time
                if run('security', 'delete-generic-password', '-s', SERVICE) != 0:
                    break
        else:
            run(program('secret-tool', ('/usr/bin', '/usr/local/bin')) or 'secret-tool', 'clear', 'service', SERVICE)
        return self.any() is False


def ours(ssh_key):
    """An ssh key is Switchboard's when its public half says so: setup.py makes it with the comment switchboard@<computer>.
    None when there is a key and its public half does not say whose it is."""
    try:
        w = ssh_key.with_name(ssh_key.name + '.pub').read_text(encoding='utf-8', errors='replace').split()
    except OSError:
        w = []
    if len(w) < 3:
        return None if there(ssh_key) else False
    return w[2].startswith('switchboard@')


# The line install-agent.sh and install-agent.ps1 add for a server's key: it can run the helper and nothing else.
# (\" is a quote inside the command: a path with a space in it has quotes)
AUTHORIZED = re.compile(r'''command="(?:[^"]|(?<=\\)")*[/\\]sb\.py(?:\\"|')? rpc"[^"]* switchboard@\S+\s*''')


def authorized(p):
    """(every line, Switchboard's lines, why not to change it or '') of ~/.ssh/authorized_keys. None when it has no
    line of Switchboard's. One that cannot be read has no lines and a why."""
    f = p.home / '.ssh' / 'authorized_keys'
    try:
        lines = f.read_bytes().decode('utf-8', 'surrogateescape').splitlines(keepends=True)
        linked = f.is_symlink()
    except FileNotFoundError:
        return None
    except OSError as e:
        return ([], [], e.strerror or type(e).__name__) if there(f) else None
    mine = [ln for ln in lines if AUTHORIZED.fullmatch(ln)]
    return (lines, mine, 'this file is a link to somewhere else' if linked else '') if mine else None


def drop_authorized(p, found):
    """The file without Switchboard's lines, every other byte as it was."""
    f = p.home / '.ssh' / 'authorized_keys'
    tmp = f.with_name(f'authorized_keys.{os.getpid()}.tmp')
    try:
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    except OSError:
        return False
    try:
        with os.fdopen(fd, 'wb') as o:
            o.write(''.join(ln for ln in found[0] if ln not in found[1]).encode('utf-8', 'surrogateescape'))
        if authorized(p) != found or found[2]:
            tmp.unlink()
            return False
        shutil.copymode(f, tmp)
        os.replace(tmp, f)
        return True
    except OSError:
        try:
            tmp.unlink()
        except OSError:
            pass
        return False


UNSURE_KEY = 'may be the ssh key this home computer reaches other computers with. Its .pub file does not say'
UNREAD_LINE = 'may have the line that lets a Switchboard server in over ssh'


def saved_keys(p, store):
    """[(path or None, words)] for every kind of saved key that is here."""
    rows = []
    if store.any():
        rows.append((None, f'account and tool keys in {store.name}, saved under "{SERVICE}"'))
    if there(p.helper / 'secrets.json'):
        rows.append((p.helper / 'secrets.json', 'account and tool keys'))
    whose = ours(p.ssh_key)
    if whose:
        rows.append((p.ssh_key, 'the ssh key this home computer reaches other computers with'))
    elif whose is None:
        rows.append((p.ssh_key, UNSURE_KEY))
    found = authorized(p)
    if found:
        rows.append((p.home / '.ssh' / 'authorized_keys', 'the line that lets a Switchboard server in over ssh' if found[1] else UNREAD_LINE))
    return rows


# ---------------------------------------------------------------- accounts and the copies of Claude Code's files
def accounts(p):
    """([(folder, sure)], why the list could not be read or '') of the extra accounts: the ones accounts.json lists, and
    folders named like one (that list is gone after a purge, and the folders are not)."""
    rows, seen, listed, why = [], set(), [], ''
    try:
        listed = json.loads((p.helper / 'accounts.json').read_text(encoding='utf-8')).get('accounts', [])
        if not isinstance(listed, list):
            listed, why = [], 'it is damaged'
    except (ValueError, AttributeError):
        why = 'it is damaged'
    except OSError as e:
        why = (e.strerror or type(e).__name__) if there(p.helper / 'accounts.json') else ''
    for a in listed:
        h = a.get('home') if isinstance(a, dict) and a.get('id') != 'default' else None
        if isinstance(h, str) and os.path.isabs(h) and is_dir(h) and h not in seen:
            seen.add(h)
            rows.append((Path(h), True))
    for n in look(p.home, through=True)[0]:
        d = p.home / n
        if re.fullmatch(r'\.(claude|codex)-[a-z0-9][a-z0-9-]*', n) and str(d) not in seen and is_dir(d):
            rows.append((d, False))
    return rows, why


def regular(f):
    try:
        return stat.S_ISREG(os.lstat(f).st_mode)
    except FileNotFoundError:
        return False
    except OSError:
        return True


def copies(p, folders):
    """[(folder, copies, why it could not be read or '')] of Claude Code's own files that Switchboard made before
    changing them."""
    out = []
    for d in [p.home, p.home / '.claude'] + folders:
        names, why = look(d, through=True)
        found = [d / n for n in names if COPY_OF.fullmatch(n) and (d != p.home or n.startswith('.claude.json.')) and regular(d / n)]
        if found or why:
            out.append((d, found, why))
    return out


def only_copy(f):
    """Why a copy is worth keeping: it may be the only place something the person wrote still is. '' when it is not."""
    name = COPY_OF.fullmatch(f.name).group(1)
    try:
        now = f.with_name(name).read_text(encoding='utf-8')
        if name != 'CLAUDE.md':
            json.loads(now)
            return ''
        # Switchboard's own block is between its two comments
        old = re.sub(r'<!-- switchboard: .*?<!-- /switchboard -->', '', f.read_text(encoding='utf-8'), flags=re.S)
    except (OSError, ValueError):
        return f'{name} itself is gone or cannot be read, so this copy is kept'
    have = {ln.strip() for ln in now.splitlines()}
    if any(ln.strip() and ln.strip() not in have for ln in old.splitlines()):
        return 'it has lines that are not in your CLAUDE.md now, so it is kept'
    return ''


TMUX_PLACES = ('/opt/homebrew/bin', '/usr/local/bin', '/usr/bin')  # sb.py's tmux_exe


def codex_chats(p):
    """(how many Codex chats still run in Switchboard's own tmux, ''), or (None, why that could not be told). Only
    tmux saying that it has no server there means none."""
    sock = p.helper / 'codex' / 'tmux.sock'
    if not there(sock):
        return 0, ''
    exe = p.env.get('SB_TMUX_EXE') or program('tmux', TMUX_PLACES)
    if not exe or not os.path.isfile(exe):
        return None, 'tmux was not found'
    r = ask(exe, '-S', str(sock), 'list-sessions', '-F', '#{session_name}')
    if r is None:
        return None, 'tmux did not answer'
    if r[0] == 0:
        return len(r[1].split()), ''
    return (0, '') if 'no server running' in r[2] else (None, 'tmux could not connect to them')


# ---------------------------------------------------------------- the sweep
class Sweep:
    def __init__(self, p, a, store, out=None):
        self.p, self.a, self.store, self.out = p, a, store, out or sys.stdout

    def show(self, path):
        s = str(path)
        h = str(self.p.home)
        return '~' + s[len(h):] if self.p.os != WINDOWS and s.startswith(h + os.sep) else s

    def say(self, how, path, what):
        text = f'{self.show(path)}  {what}' if path else what
        self.out.write(f'{how}\t{" ".join(text.split(chr(10)))}\n')

    def rm(self, path):
        """Removes one file or folder. '' or why it is still there. A link goes, never what it points to."""
        try:
            if path.parent != self.p.cfg and path.is_dir() and not path.is_symlink():
                shutil.rmtree(path)
            else:
                path.unlink()
        except FileNotFoundError:
            pass
        except OSError as e:
            return e.strerror or type(e).__name__
        return 'something is writing to it again' if there(path) else ''

    def holds(self, d):
        """Why folder d is never removed whole, whoever asks for it, or ''. A link is only a link."""
        try:
            if not stat.S_ISDIR(os.lstat(d).st_mode):
                return ''
        except OSError:  # (then it can't be removed either, and rm() says why)
            return ''
        if there(d / 'home-backup'):
            return 'it has backups of the home computer in it' if os.access(d, os.X_OK) else 'it could not be looked into'
        for own in (self.p.share, self.p.cfg):
            real = Path(os.path.realpath(own))
            for up in (own, *own.parents, real, *real.parents):
                it = same(d, up)
                if it or it is None and there(own):
                    return f'{self.show(own)} {"is" if it else "may be"} in it'
        return ''

    def drop(self, path, what):
        why = self.holds(path)
        if why:
            self.say('left', path, f'{what}, which was not removed: {why}')
            return
        why = self.rm(path)
        self.say('left' if why else 'removed', path, f'{what}, which could not be removed: {why}' if why else what)

    def part(self, d, what, mine):
        """A folder where only some names are ours to remove (mine). The rest is named."""
        names, unread = look(d)
        if unread:
            self.say('left', d, f'{what}, which could not be checked: {unread}')
            return
        if not self.a.purge:
            if [n for n in names if mine(n) is not None]:
                self.say('left', d, what)
            return
        owned = [n for n in names if mine(n)]
        bad = {n: why for n in owned for why in [self.rm(d / n)] if why}
        others = [n for n in look(d)[0] if mine(n) is False]
        if bad:
            self.say('left', d, f'{what}, some of which could not be removed: {", ".join(sorted(bad))}')
        elif owned:
            self.say('removed', d, what)
        if others:
            self.say('left', d, f'files Switchboard did not make: {", ".join(others[:20])}{" and more" if len(others) > 20 else ""}')
        try:
            d.rmdir()  # (only an empty one goes)
        except OSError:
            pass

    def windows_cache(self):
        # The local cache is separate from roaming settings. Never sweep its parent.
        local = self.p.env.get('LOCALAPPDATA')
        if not local or not Path(local).is_absolute():
            return
        cache = Path(local) / 'Switchboard' / 'cache'
        try:
            for folder in (Path(local), cache.parent, cache):
                info = folder.lstat()
                if not stat.S_ISDIR(info.st_mode) or redirected(info):
                    self.say('left', cache, 'the app cache path is redirected')
                    return
        except FileNotFoundError:
            return
        except OSError:
            self.say('left', cache, 'the app cache path could not be checked')
            return
        # Only the two formats written by sb-core/cache.rs. Keep older, damaged or unknown files.
        for name in ('sessions.json', 'folders.json'):
            path = cache / name
            if not there(path):
                continue
            try:
                info = path.lstat()
                if not stat.S_ISREG(info.st_mode) or redirected(info):
                    raise ValueError
                if info.st_size > 64 * 1024 * 1024:
                    raise ValueError
                with path.open('rb') as src:
                    if not os.path.samestat(info, os.fstat(src.fileno())):
                        raise ValueError
                    data = json.loads(src.read(info.st_size + 1))
                if name == 'sessions.json':
                    known = (isinstance(data, dict) and set(data) == {'v', 'fetched_at', 'base', 'data'}
                             and type(data['v']) is int and data['v'] == 1
                             and type(data['fetched_at']) in (int, float) and isinstance(data['base'], str)
                             and isinstance(data['data'], dict)
                             and isinstance(data['data'].get('machines'), list))
                else:
                    known = (isinstance(data, dict) and set(data) == {'machines'}
                             and isinstance(data['machines'], dict) and data['machines']
                             and all(isinstance(row, dict) and set(row) == {'root', 'recent', 'tree', 'fetched_at'}
                                     and (row['root'] is None or isinstance(row['root'], str))
                                     and isinstance(row['tree'], dict) and isinstance(row['recent'], list)
                                     and type(row['fetched_at']) in (int, float)
                                     for row in data['machines'].values()))
                after = path.lstat()
                if not known or not os.path.samestat(info, after) or (info.st_mtime_ns, info.st_size) != (after.st_mtime_ns, after.st_size):
                    raise ValueError
            except (OSError, ValueError, RecursionError):
                self.say('left', path, 'could not confirm an app snapshot')
                continue
            if self.a.purge:
                try:
                    path.unlink()
                except OSError:
                    self.say('left', path, 'the app snapshot could not be removed')
                else:
                    self.say('removed', path, 'app snapshot')
            else:
                self.say('left', path, 'app snapshot')

    def run(self):
        p, a = self.p, self.a
        if p.os == WINDOWS:
            self.windows_cache()
        rows, unlisted = accounts(p)  # (read before the list of them goes)
        chats, self.untold = codex_chats(p)
        whole = p.whole()  # (before anything goes: it compares folders)
        shared = p.os == LINUX and same(p.home / '.config' / 'Switchboard', p.cfg)
        def settings(n):
            if not (SETTINGS.fullmatch(n) or shared and APP_SETTINGS.fullmatch(n)):
                return False
            try:
                info = (p.cfg / n).lstat()
                if not stat.S_ISREG(info.st_mode) or redirected(info):
                    return False
                return not n.lstrip('.').startswith('budget.') or budget_settings(p.cfg / n, info)
            except OSError:
                return False
        by_node = lambda n: a.node and bool(NODE_LINK.fullmatch(n) or NODE_KEYS.fullmatch(n))
        # None: somebody else's job (a program, or the node's own file). True: ours. False: not ours.
        self.part(p.cfg, 'settings and keys', lambda n: None if by_node(n) and (a.purge or NODE_LINK.fullmatch(n)) else settings(n))
        backups = p.share / 'home-backup'
        kept = a.purge and (is_dir(backups) or backups.is_symlink()) and look(backups) != ([], '')
        self.part(p.share, 'history and logs', lambda n: None if n in PROGRAMS or SET_ASIDE.fullmatch(n) or (a.purge and by_node(n)) or (kept and n == backups.name) else True)
        if kept:
            self.say('left', backups, "backups of the home computer. They are what brings it back, so they are never removed. Delete the folder yourself if you don't want them.")
        for path, what in whole:
            if there(path):
                self.drop(path, what) if a.purge else self.say('left', path, what)
        self.keys(chats)
        self.copies([d for d, _ in rows])
        self.helper(chats, bool(unlisted))
        if unlisted:
            self.say('left', p.helper / 'accounts.json', f'the list of accounts you added, which could not be read: {unlisted}. '
                     'Accounts you put in other folders are not named here.')
        for d, sure in rows:
            chat = 'Codex' if d.name.startswith('.codex') else 'Claude'
            self.say('left', d, f"an account you added: its {chat} chats and its sign-in. Delete it if you don't want them." if sure else
                     f"looks like an account's folder, with {chat} chats and a sign-in. Delete it if you don't want them.")
        for path, what in p.apps():
            if there(path):
                self.say('left', path, what)
        self.system()
        self.out.write('ok\n')

    def keys(self, chats):
        a, p = self.a, self.p
        may = a.purge and a.keys and not a.helper_stays
        why = ('.' if not a.purge else '. The helper still uses them.' if a.helper_stays else
               '. You were not asked about them, or said no.' if not a.keys else '')
        for path, what in saved_keys(p, self.store):
            auth = authorized(p) if path and path.name == 'authorized_keys' else None
            if what == UNSURE_KEY:
                self.say('left', path, f'{what}, so it is kept.')
            elif auth and auth[2]:
                self.say('left', path, f'{what}. It was not changed: {auth[2]}. The line ends in switchboard@ and a name.')
            elif not may:
                self.say('left', path, what + why)
            elif path is None:
                ok = self.store.clear()
                self.say('removed' if ok else 'left', None, what + ('' if ok else ', which could not be removed'))
            elif path == p.ssh_key:
                self.drop(path, what)
                self.rm(path.with_name(path.name + '.pub'))
                if there(p.home / '.ssh' / 'known_hosts'):
                    self.say('left', p.home / '.ssh' / 'known_hosts', 'the host keys of computers you added over ssh. Nothing marks which ones those are.')
            elif path.name == 'authorized_keys':
                ok = drop_authorized(p, auth) if auth is not None else False
                self.say('removed' if ok else 'left', path, what + ('' if ok else ', which could not be removed'))
            elif chats == 0:  # secrets.json goes with the helper's folder, but it is named by itself
                self.drop(path, what)
            else:
                self.say('left', path, f'{what}. Codex chats {"still" if chats else "may still"} use them.')
        if self.store.any() is None:
            self.say('left', None, f'{self.store.name} could not be asked for keys saved under "{SERVICE}". Look there yourself.')
        if p.os == WINDOWS:
            f = Path(p.env.get('ProgramData') or 'C:/ProgramData') / 'ssh' / 'administrators_authorized_keys'
            if there(f):
                self.say('left', f, 'may have the line that lets a Switchboard server in over ssh. It ends in switchboard@ and a name.')

    def copies(self, folders):
        what = "copies of Claude Code's own files, made before Switchboard changed them"
        for d, files, unread in copies(self.p, folders):
            if unread:
                self.say('left', d, f'may have {what}. This folder could not be read: {unread}')
                continue
            linked = d != self.p.home and d.is_symlink()
            if linked or not self.a.purge or self.a.helper_stays:
                self.say('left', d, f'{what}: {", ".join(f.name for f in files)}' + ('. This folder is a link to somewhere else.' if linked else ''))
                continue
            gone, bad = 0, []
            for f in files:
                why = only_copy(f)
                if why:
                    self.say('left', f, f'a copy from before Switchboard changed that file: {why}')
                elif self.rm(f):
                    bad.append(f.name)
                else:
                    gone += 1
            if gone:
                self.say('removed', d, what)
            if bad:
                self.say('left', d, f'{what}, which could not be removed: {", ".join(bad)}')

    def helper(self, chats, unlisted):
        a, d = self.a, self.p.helper
        what = "the helper's own files"
        if a.server_only and there(d / 'sb.py'):
            self.say('left', d, "the helper, which is still in Claude Code. To take it out, run its uninstall: sb.py uninstall")
        elif chats and a.purge and not a.helper_stays:
            n = f'{chats} Codex chat{"s" if chats != 1 else ""}'
            self.say('left', d, f'{what}, which {n} still running here use{"s" if chats == 1 else ""}. When they have ended, delete this folder.')
        elif chats is None and a.purge and not a.helper_stays:
            self.say('left', d, f'{what}. Codex chats may still be running here and use them: {self.untold}. When none are, delete this folder.')
        elif not a.purge or a.helper_stays:
            names, unread = look(d)
            if names or unread:
                self.say('left', d, what)
        else:
            # (None: named by itself)
            self.part(d, what, lambda n: None if n == 'secrets.json' or (unlisted and n == 'accounts.json') else True)
        if chats is None and (a.helper_stays or not a.purge):
            self.say('left', None, f'Codex chats may still be running in Switchboard\'s own tmux: {self.untold}')
        if chats and (a.helper_stays or not a.purge):
            self.say('left', None, f'Codex chats still running in Switchboard\'s own tmux: {chats}')

    def system(self):
        """Settings of the computer that someone may have turned on for Switchboard. Never changed, only named."""
        if self.p.os == LINUX and lingers():
            self.say('left', None, 'Your services keep running after you log out (linger is on). If that was only for Switchboard: loginctl disable-linger')
        if self.p.os == WINDOWS:
            rc = run('netsh', 'advfirewall', 'firewall', 'show', 'rule', 'name=Switchboard')
            if rc == 0:
                self.say('left', None, 'the firewall rule named Switchboard. As an administrator: Remove-NetFirewallRule -DisplayName Switchboard')
            elif rc is None:
                self.say('left', None, 'Windows Firewall could not be asked for a rule named Switchboard. Look there yourself.')


def lingers():
    """loginctl's answer, else whether systemd has its file for this person."""
    r = ask('loginctl', 'show-user', str(os.getuid()), '-p', 'Linger', '--value')
    if r and r[0] == 0:
        return r[1].strip() == 'yes'
    import pwd
    try:
        return there(Path('/var/lib/systemd/linger') / pwd.getpwuid(os.getuid()).pw_name)
    except KeyError:  # an id with no account
        return False


def main(argv=None):
    here = WINDOWS if os.name == 'nt' else MAC if sys.platform == 'darwin' else LINUX
    ap = argparse.ArgumentParser(prog='leftovers.py')
    ap.add_argument('what', choices=('keys', 'chats', 'sweep'))
    ap.add_argument('--os', choices=(MAC, LINUX, WINDOWS), default=here)
    for f in ('--purge', '--keys', '--node', '--helper-stays', '--server-only'):
        ap.add_argument(f, action='store_true')
    a = ap.parse_args(argv)
    if hasattr(sys.stdout, 'reconfigure'):
        sys.stdout.reconfigure(encoding='utf-8', errors='replace')
    # (as the server and the node find it: a HOME that an ssh session or Git Bash sets moves nothing on Windows)
    home = Path((os.environ.get('USERPROFILE') if a.os == WINDOWS else os.environ.get('HOME')) or Path.home())
    if not home.is_absolute() or home == Path(home.anchor):
        sys.exit('leftovers.py: no home folder')
    p, store = Places(a.os, home, os.environ), Store(a.os)
    s = Sweep(p, a, store)
    if a.what == 'keys':
        for path, what in saved_keys(p, store):
            if what in (UNSURE_KEY, UNREAD_LINE):  # never removed, so never asked about: sweep names them
                continue
            print(f'{s.show(path)}  {what}' if path else what)
        return 0
    if a.what == 'chats':
        n = codex_chats(p)[0]
        print('?' if n is None else n)
        return 0
    s.run()
    return 0


if __name__ == '__main__':
    sys.exit(main())
