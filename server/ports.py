"""The three ports a home computer listens on: the server (8130), the downloads for Add a computer (8131) and the
hub (8132). When another program already has one, the installers pick another (--other-ports), and which ones they are
is kept in ~/.config/switchboard/ports.json:

    {"server": 8140, "downloads": 8131, "hub": 8132}

The server, the downloads, the `switchboard` command and every later install or update read it from there. A
SWITCHBOARD_PORT, SWITCHBOARD_DOWNLOADS_PORT or SWITCHBOARD_HUB_PORT in the environment comes first. The file is this
computer's own: it doesn't travel with a moved or restored home (homestate.py).

It also says who has a port that is taken. The other program is only looked at, never stopped, and when its name
can't be found the answer says so.

    python3 ports.py get                    the three ports, as "8130 8131 8132"
    python3 ports.py taken 8130,8131,8132   one line for each that is in use: the port, a tab, a sentence
    python3 ports.py pick 8130,8131,8132    the same three, with a free one for each that is in use
    python3 ports.py check 8140,8131,8132   whether they can be used
    python3 ports.py save 8140,8131,8132    keeps them

Standard library only. install-server.sh and install-server.ps1 run this from the copy they install."""
import json, os, re, socket, subprocess, sys, urllib.error, urllib.request
from pathlib import Path
from urllib.parse import urlsplit

NAMES = ('server', 'downloads', 'hub')
USUAL = (8130, 8131, 8132)
ENV = ('SWITCHBOARD_PORT', 'SWITCHBOARD_DOWNLOADS_PORT', 'SWITCHBOARD_HUB_PORT')
FILE = 'ports.json'
TUNNEL_PORT = 8136
OWN = {TUNNEL_PORT, 8137}  # the hub's listener for paired computers and switchboard-node's own: never picked
TOP = 32768         # from here up a system hands ports out by itself (Linux), so one picked there may be taken later
WAIT = 1.5          # seconds a program on a port gets to say what it is


def folder(env=None):
    env = os.environ if env is None else env
    return Path(env.get('SWITCHBOARD_CONFIG_DIR') or Path.home() / '.config' / 'switchboard')


def good(ports):
    """Three different ports a program may open without being an administrator, and none that Switchboard has for
    something else."""
    return (len(ports) == 3
            and all(isinstance(p, int) and not isinstance(p, bool) and 1024 <= p <= 65535 for p in ports)
            and len(set(ports)) == 3 and not OWN & set(ports))


def kept(cfg):
    """What ports.json says, or None: no file, or one that can't be used as a whole."""
    try:
        d = json.loads((Path(cfg) / FILE).read_text(encoding='utf-8'))
        ports = tuple(d.get(n) for n in NAMES)
    except (OSError, ValueError, AttributeError, RecursionError):
        return None
    return ports if good(ports) else None


def read(env=None):
    """(server, downloads, hub), each from the environment, else from ports.json, else the usual one."""
    env = os.environ if env is None else env
    at = kept(folder(env)) or USUAL
    return tuple(int(env.get(e) or p) for e, p in zip(ENV, at))


def save(cfg, ports):
    """Keeps `ports` in ports.json. A server.json that is here lists this computer's addresses with the server's port in
    them, which other computers and apps are told: those move to the new one. So does the address of the hub in
    node.json, when this computer is linked to its own hub. True when anything changed."""
    import durable
    ports = tuple(ports)
    if not good(ports):
        raise ValueError('three different ports from 1024 to 65535')
    cfg = Path(cfg)
    recovered = recover(cfg, rollback=ports)
    was, _ = _current(cfg / FILE)
    if ports == was:
        return recovered
    cfg.mkdir(parents=True, exist_ok=True)
    data = dict(zip(NAMES, ports))
    # Keep both sets in one atomic replacement until the addresses agree.
    durable.put(cfg / FILE, json.dumps(dict(data, moving_from=was)) + '\n')
    _addresses(cfg, was, ports)
    durable.put(cfg / FILE, json.dumps(data) + '\n')
    return True


def _current(path):
    try:
        data = json.loads(path.read_text(encoding='utf-8'))
    except FileNotFoundError:
        return USUAL, {}
    except (ValueError, RecursionError) as e:
        raise OSError('Could not read ports.json. Check the file before changing ports.') from e
    ports = tuple(data.get(n) for n in NAMES) if isinstance(data, dict) else ()
    if not good(ports):
        raise OSError('Check the ports in ports.json.')
    return ports, data


def recover(cfg, rollback=None):
    """Finish an interrupted port change at startup or before another save."""
    import durable
    path = Path(cfg) / FILE
    ports, data = _current(path)
    if 'moving_from' not in data:
        return False
    was = data.pop('moving_from')
    if not isinstance(was, list) or not good(was):
        raise OSError('Check the pending port change in ports.json.')
    if tuple(was) == rollback:
        return False
    _addresses(Path(cfg), was, ports)
    durable.put(path, json.dumps(data) + '\n')
    return True


def _addresses(cfg, was, ports):
    import durable

    def settings(path):
        d, status = durable.load(path, None, dict)
        if status == durable.BROKEN or durable.shut(path):
            raise OSError(f'Could not read {path.name}. Check the file and try again.')
        return d

    server = cfg / 'server.json'
    d = settings(server)
    raw = d.get('origins') if d is not None else None
    origins = [raw] if isinstance(raw, str) else raw if isinstance(raw, list) else []
    if was[0] != ports[0] and origins:
        moved = [_moved(o, was[0], ports[0]) for o in origins]
        if moved != origins:
            if all(isinstance(o, str) for o in moved):
                moved = list(dict.fromkeys(moved))
            durable.put(server, json.dumps(dict(d, origins=moved[0] if isinstance(raw, str) else moved), indent=1), fresh=True)
    if was[1] != ports[1]:
        downloads = cfg / 'downloads.json'
        links = settings(downloads)
        changed = {}
        for key in ('url', 'node'):
            url = links.get(key) if links is not None else None
            if isinstance(url, str) and url.startswith('http://'):
                host, sep, rest = url[7:].partition('/')
                if _own_hub(host, was[1], [o for o in origins if isinstance(o, str) and o.lower().startswith('http://')]):
                    changed[key] = _moved('http://' + host, was[1], ports[1]) + sep + rest
        if changed:
            durable.put(downloads, json.dumps(dict(links, **changed), indent=1), fresh=True)
    # (switchboard-node reads its file again by itself, also one from before ports.json)
    if was[2] != ports[2]:
        node = Path(os.environ.get('SWITCHBOARD_NODE_CONFIG') or cfg / 'node.json')
        d = settings(node)
        if d is not None and _own_hub(d.get('hub'), was[2], origins):
            d['hub'] = d['hub'][:-len(str(was[2]))] + str(ports[2])
            durable.put(node, json.dumps(d, indent=1), mode=0o600, fresh=True)


def _own_hub(hub, port, origins):
    """Whether `hub` ("127.0.0.1:8132") is the one on this computer: here, or at an address the server has."""
    if not isinstance(hub, str) or not hub.endswith(f':{port}'):
        return False
    try:
        host = urlsplit('//' + hub).hostname
    except ValueError:
        return False
    if not host:
        return False
    if host in ('127.0.0.1', '::1', 'localhost'):
        return True
    for o in origins:
        try:
            if isinstance(o, str) and urlsplit(o).hostname == host:
                return True
        except ValueError:
            continue
    return False


def _moved(origin, was, now):
    """http://studio.local:8130 with the new port. An address behind something else (https, another port) stays."""
    end = f':{was}'
    if not isinstance(origin, str) or not origin.lower().startswith('http://'):
        return origin
    base = origin.rstrip('/')
    if base.endswith(end) and not any(c in base[7:] for c in '/?#@'):
        return base[:-len(end)] + f':{now}' + origin[len(base):]
    return origin


def unix_args(ports):
    """What a line that runs install-agent.sh has to add when the downloads or the hub aren't on their usual ports."""
    _, downloads, hub = ports
    return (f' --downloads-port {downloads}' if downloads != USUAL[1] else '') + (f' --hub-port {hub}' if hub != USUAL[2] else '')


def windows_args(ports):
    """The same for install-agent.ps1."""
    return unix_args(ports).replace('--downloads-port', '-DownloadsPort').replace('--hub-port', '-HubPort')


# ---------------------------------------------------------------- is a port free
def busy(port):
    """Whether something listens on it. A port counts as taken when it can't be opened, or when something answers on
    it: a program that keeps to 127.0.0.1 doesn't stop another from opening the port on every address everywhere."""
    s = socket.socket()
    try:
        if os.name == 'nt':  # (SO_REUSEADDR would open a port there that another program has)
            s.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        else:  # a server stopped a moment ago leaves connections waiting to close, and only a listener counts
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        s.bind(('0.0.0.0', port))
    except OSError:
        return True
    finally:
        s.close()
    try:
        socket.create_connection(('127.0.0.1', port), timeout=0.3).close()
        return True
    except OSError:
        return False


def pick(ports, taken=busy):
    """Prefer steps of ten, then fall back to the usual range for a port near the upper limit."""
    out = list(ports)
    for i, p in enumerate(ports):
        if not taken(p):
            continue
        others = (set(ports) | set(out) | set(USUAL) | OWN)
        out[i] = next((n for n in range(p + 10, TOP if p < TOP else 65536, 10) if n not in others and not taken(n)), None)
        if out[i] is None:
            # A valid custom port can be as high as 65535. Try the normal
            # non-ephemeral range before giving up, without probing twice.
            out[i] = next((n for n in range(8140, TOP) if n not in others
                           and not (n > p and (n - p) % 10 == 0) and not taken(n)), None)
        if out[i] is None:
            raise OSError('no free port')
    return tuple(out)


# ---------------------------------------------------------------- who has it
def _run(argv, timeout=6):
    try:
        return subprocess.run(argv, stdin=subprocess.DEVNULL, capture_output=True, text=True, errors='replace', timeout=timeout,
                              creationflags=0x08000000 if os.name == 'nt' else 0).stdout  # (no window)
    except (OSError, subprocess.SubprocessError):
        return ''


def _tool(name):
    """Where a Mac or Linux has it: the path an app gives this may be short."""
    return next((p for p in (f'/usr/sbin/{name}', f'/usr/bin/{name}', f'/sbin/{name}', f'/bin/{name}') if os.path.exists(p)), name)


def _windows_pids(text, port):
    """Who listens, from `netstat -ano -p TCP`. The word for the state is in the PC's own language, so a listener is
    known by the other end it doesn't have (0.0.0.0:0 or [::]:0)."""
    out = []
    for line in text.splitlines():
        p = line.split()
        if len(p) >= 4 and p[0].upper().startswith('TCP') and p[1].endswith(f':{port}') and p[2].endswith(':0') and p[-1].isdigit():
            out.append(int(p[-1]))
    return out


def _linux_inodes(text, port):
    """The sockets that listen on `port`, from /proc/net/tcp or tcp6 (state 0A)."""
    out = set()
    for line in text.splitlines()[1:]:
        p = line.split()
        if len(p) > 9 and p[3] == '0A' and p[1].rsplit(':', 1)[-1] == f'{port:04X}':
            out.add(p[9])
    return out


def _linux_pids(port, proc='/proc'):
    want = set()
    for f in ('tcp', 'tcp6'):
        try:
            want |= _linux_inodes(Path(proc, 'net', f).read_text(encoding='utf-8', errors='replace'), port)
        except OSError:
            pass
    want = {f'socket:[{i}]' for i in want}
    if not want:
        return []

    def matches(fd):
        try:
            return os.readlink(fd) in want
        except OSError:
            return False  # A different connection closed during the scan.

    try:
        processes = os.listdir(proc)
    except OSError:
        return []  # Restricted /proc still allows setup to offer another port.
    out = []
    for pid in processes:
        if pid.isdigit():
            try:  # Another user's programs may not list open files.
                if any(matches(fd) for fd in Path(proc, pid, 'fd').iterdir()):
                    out.append(int(pid))
            except OSError:
                pass
    return out


def pids(port):
    if sys.platform == 'win32':
        return _windows_pids(_run(['netstat', '-ano', '-p', 'TCP']) + _run(['netstat', '-ano', '-p', 'TCPv6']), port)
    if sys.platform == 'darwin':
        return [int(x) for x in _run([_tool('lsof'), '-nP', '-t', f'-iTCP:{port}', '-sTCP:LISTEN']).split() if x.isdigit()]
    return _linux_pids(port)


RUNS_OTHERS = re.compile(r'(python|pythonw|node|ruby|perl|php|java|deno|bun)[\d.]*$', re.I)


def called(path, args):
    """What a person calls a program: the app's name on a Mac (Docker, from /Applications/Docker.app/...), else the
    file's. For one that runs other programs, also which: "python3 (app.py)". Nothing else of the command line, because
    there may be a password in it. None when there is no name."""
    apps = re.findall(r'([^/]+)\.app/', path)
    name = re.split(r'[/\\]', path.strip())[-1]
    if name.lower().endswith('.exe'):
        name = name[:-4]
    if not RUNS_OTHERS.fullmatch(name):
        return (apps[0] if apps else name) or None
    if '-c' in args or '-e' in args:  # what follows is a program's text
        return name
    what = args[1] if args[:1] == ['-m'] and len(args) > 1 else next((a for a in args if not a.startswith('-')), '')
    what = re.split(r'[/\\]', what)[-1]
    return f'{name} ({what})' if re.fullmatch(r'[\w.-]{1,60}', what) else name


def name_of(pid):
    """The name of the program with this number, or None."""
    if sys.platform == 'win32':
        m = re.match(r'"([^"]+)"', _run(['tasklist', '/FI', f'PID eq {pid}', '/FO', 'CSV', '/NH']).strip())
        # (4 is Windows itself, which answers for IIS and others)
        return 'Windows itself' if pid == 4 else called(m.group(1), []) if m else None
    if sys.platform == 'darwin':
        path = _run([_tool('ps'), '-p', str(pid), '-o', 'comm=']).strip()
        line = _run([_tool('ps'), '-p', str(pid), '-o', 'args=']).strip()
        return called(path, line[len(path):].split() if line.startswith(path) else line.split()[1:]) if path else None
    try:
        args = Path('/proc', str(pid), 'cmdline').read_bytes().decode(errors='replace').split('\0')
        comm = Path('/proc', str(pid), 'comm').read_text(encoding='utf-8', errors='replace').strip()
    except OSError:
        return None
    # (comm stops after 15 letters; the program's own file has the whole name)
    try:
        full = os.path.basename(os.readlink(f'/proc/{pid}/exe')).replace(' (deleted)', '')
    except OSError:
        full = ''
    return called(full if full.startswith(comm) or RUNS_OTHERS.fullmatch(full) else comm, args[1:]) if comm or full else None


class _Stay(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):  # another program's answer sends this nowhere else
        return None


def _ask(port, path):
    """(headers, the first of the body) of what answers on this computer, or None."""
    try:
        with urllib.request.build_opener(urllib.request.ProxyHandler({}), _Stay).open(f'http://127.0.0.1:{port}{path}', timeout=WAIT) as r:
            return r.headers, r.read(4000)
    except urllib.error.HTTPError as e:
        e.close()
        return e.headers, b''
    except Exception:  # it speaks something else than HTTP
        return None


def switchboard(port):
    """Whether a Switchboard's server, hub or downloads answer on this port."""
    got = _ask(port, '/healthz')
    if got is None:
        return False
    if (got[0].get('Server') or '').startswith('Switchboard') or b'"switchboard-hub"' in got[1]:
        return True
    got = _ask(port, '/node/SHA256SUMS')
    return got is not None and re.search(rb'^[0-9a-f]{64}  sb\.py$', got[1], re.M) is not None


def who(port):
    """(the program's name or None, whether it is a Switchboard)."""
    names = [n for n in (name_of(p) for p in pids(port)) if n]
    return (names[0] if names else None), switchboard(port)


def sentence(port, name, ours):
    if name == 'switchboard-node':  # (a computer that joined a home with a key reaches it through ports of its own)
        return f'This computer is linked to another home computer, and uses port {port} for that.'
    if ours:
        return f'Another Switchboard on this computer already uses port {port}.'
    if name:
        return f'{name} already uses port {port}.'
    return f"Another program already uses port {port}. Its name couldn't be found."


def tunnel_port(env=None):
    """Port of the hub's tunnel listener for paired computers (8136, unless SWITCHBOARD_HUB_TUNNEL_LISTEN sets another)."""
    raw = (os.environ if env is None else env).get('SWITCHBOARD_HUB_TUNNEL_LISTEN') or ''
    m = re.search(r':(\d+)$', raw.strip())
    return int(m.group(1)) if m else TUNNEL_PORT


def tunnel_taken(port=None):
    """Sentence naming what holds the hub's tunnel port (8136) when another program has it, else None."""
    p = tunnel_port() if port is None else port
    if not busy(p):
        return None
    name, ours = who(p)
    if name and name.lower() in ('switchboard-hub', 'switchboard-hub.exe'):
        return None
    return sentence(p, name, ours)


def main(argv):
    sys.stdout.reconfigure(errors='replace')  # (a name in letters the console doesn't have)
    try:
        what = argv[0]
        if what == 'get':
            print(*read())
            return 0
        if what == 'tunnel':
            why = tunnel_taken()
            if why:
                print(why)
            return 0
        ports = tuple(int(x) for x in argv[1].split(','))
        # (a home whose environment names other kinds of ports, like 443, goes on as it was: only what is asked for with
        # --ports, or kept, has to be right)
        if what not in ('taken', 'pick', 'save', 'check') or len(ports) != 3 or (what != 'taken' and not good(ports)):
            raise ValueError
    except (IndexError, ValueError):
        print('ports: three different ports from 1024 to 65535 (not 8136 or 8137), like 8140,8141,8142', file=sys.stderr)
        return 2
    skip = {int(a[len('--skip='):]) for a in argv[2:] if a.startswith('--skip=')}  # ports that nothing here will open
    if what == 'taken':
        for p in ports:
            if p not in skip and busy(p):
                print(p, sentence(p, *who(p)), sep='\t')
    elif what == 'pick':
        # --ours: a Switchboard is installed here, and the ports it answers on are its own
        ours = '--ours' in argv
        print(*pick(ports, lambda p: p not in skip and busy(p) and not (ours and p in ports and switchboard(p))))
    elif what == 'save':
        save(folder(), ports)
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
