"""Terminals (spec section 1): tickets for the hub (sb-hub, :8132), the machine list it reads, the origins it lets in.

A client asks POST /api/term for a chat; the answer is a WebSocket URL on the hub with a ticket in it. The ticket is
base64url(json {m, b, x, n}) + "." + base64url(HMAC-SHA256(key, first part)), good for 60 s and one connection.
The key is 32 random bytes in ~/.config/switchboard/term.key (mode 600), made by whichever of server or hub starts
first. The hub reads machines (name -> ssh target) and extra web origins from machines.json, written here at start.
"""
import base64, hashlib, hmac, json, os, re, secrets, threading, time
from pathlib import Path

import durable
import ports

HUB_PORT = ports.read()[2]
TTL = 60
KEY_LEN = 32
BG_RE = re.compile(r'[0-9a-f]{8,64}')
# The server's own pages come from its config (server.py ServerConfig); SWITCHBOARD_ORIGINS adds more.
GONE = ('stopped', 'done')


class BadRequest(ValueError):
    pass


class NotFound(ValueError):
    pass


def default_key_path():
    return Path.home() / '.config' / 'switchboard' / 'term.key'


def load_or_create_key(path):
    """The shared key. Made from a finished temp file with a hard link, so a hub starting at the same moment can never
    read half a key, and whichever starts second reads the first one's."""
    path = Path(path)
    try:
        k = path.read_bytes()
    except FileNotFoundError:
        k = None
    if k is not None and (len(k) != KEY_LEN or not any(k)):
        # Cut short or zeroed by a power cut. It used to raise, and every terminal answered 500 until the file was
        # deleted by hand. It is put aside and a new key made below; a hub that is already running reads its key
        # when it starts, so it has to be restarted to take the new one.
        kept = durable.aside(path)
        if kept:
            print(time.strftime('%Y-%m-%d %H:%M:%S'), f'term.key held {len(k)} bytes that are no key: kept as {kept}, and a new '
                  'key is made. Restart the hub (switchboard restart) if terminals do not open.', flush=True)
            k = None
        else:
            # The other starter may have already moved the bad file and published its replacement.
            try:
                k = path.read_bytes()
            except FileNotFoundError:
                k = None
            if k is not None and (len(k) != KEY_LEN or not any(k)):
                raise OSError("Could not set aside the damaged terminal key.")
    if k is not None:
        try:
            if os.name != 'nt' and path.stat().st_mode & 0o077:
                os.chmod(path, 0o600)  # someone loosened it: anyone who reads it can mint terminal tickets
        except OSError:
            pass
        return k
    path.parent.mkdir(parents=True, exist_ok=True)
    try:
        os.chmod(path.parent, 0o700)
    except OSError:
        pass
    key = secrets.token_bytes(KEY_LEN)
    tmp = path.with_name(f'.term.key.{os.getpid()}.{secrets.token_hex(6)}.tmp')
    # O_BINARY: without it Windows writes a key byte of 0x0A as two bytes, and the next start finds 33 bytes, calls
    # it no key and makes another, so every open terminal's ticket stops working.
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, 'O_BINARY', 0), 0o600)
    try:
        try:
            if os.write(fd, key) != len(key):
                raise OSError("Could not write the whole terminal key.")
            os.fsync(fd)
        finally:
            os.close(fd)
        try:
            os.link(tmp, path)
        except FileExistsError:
            other = path.read_bytes()
            if len(other) != KEY_LEN or not any(other):
                raise OSError("Could not read the new terminal key.")
            return other
    finally:
        tmp.unlink(missing_ok=True)
    return key


def _b64(b):
    return base64.urlsafe_b64encode(b).rstrip(b'=').decode()


def mint(key, machine, bg, now, ttl=TTL, nonce=None):
    claims = {'m': machine, 'b': bg, 'x': int(now) + ttl, 'n': nonce or secrets.token_hex(16)}
    body = _b64(json.dumps(claims).encode())
    return body + '.' + _b64(hmac.new(key, body.encode(), hashlib.sha256).digest())


def extra_origins(env=None):
    raw = (os.environ if env is None else env).get('SWITCHBOARD_ORIGINS') or ''
    return [o.strip().rstrip('/').lower() for o in re.split(r'[\s,]+', raw) if o.strip()]


def write_machines(path, machines, origins):
    """{"machines": [{name, label, target, os}], "origins": [...]}, replaced in one step."""
    path = Path(path)
    data = {'machines': [{k: m.get(k) for k in ('name', 'label', 'target', 'os')} for m in machines],
            'origins': list(dict.fromkeys(origins)), 'written': int(time.time())}
    path.parent.mkdir(parents=True, exist_ok=True)
    durable.put(path, json.dumps(data, indent=1), mode=0o600)  # the hub trusts its origins


def ws_host(host_header):
    """The host the client used to reach the server, without the port, ready for a URL."""
    h = (host_header or '').strip()
    if not re.fullmatch(r'[A-Za-z0-9.:\[\]-]{1,255}', h):
        h = ''  # it goes into URLs and pasted command lines: nothing but a host name, an address and a port
    if h.startswith('['):
        return h[:h.index(']') + 1] if ']' in h else h
    if h.count(':') == 1:
        h = h.rsplit(':', 1)[0]
    return h or '127.0.0.1'


def loopback_host(host_header):
    """Whether an HTTP Host header names this computer (127.0.0.1, localhost, [::1])."""
    h = ws_host(host_header).strip('[]').lower()
    return h in ('127.0.0.1', 'localhost', '::1')


def old_desktop_for_ports(ua):
    """Whether User-Agent is a Switchboard desktop app from before #878 (0.9.38), which does not ask
    switchboard-node for a paired computer's local hub port when the home hub is not on 8132."""
    m = re.search(r'SwitchboardDesktop/(\d+)\.(\d+)\.(\d+)', ua or '')
    return bool(m) and tuple(int(x) for x in m.groups()) < (0, 9, 38)


class Terms:
    def __init__(self, fleet, state_dir, key_path=None, clock=time.time, hub_port=None, env=None, origins=()):
        self.fleet, self.state_dir, self.clock = fleet, Path(state_dir), clock
        self.key_path = Path(key_path) if key_path else default_key_path()
        self.hub_port = hub_port or HUB_PORT
        self.origins = [o.rstrip('/').lower() for o in origins] + extra_origins(env)
        self._key = None
        self._key_lock = threading.Lock()

    def write_machines(self):
        """At start and after every change in Settings: the hub resolves machine names to ssh targets from this file."""
        machines = self.fleet.config()
        write_machines(self.state_dir / 'machines.json', machines, self.origins)

    def key(self):
        with self._key_lock:
            if self._key is None:
                self._key = load_or_create_key(self.key_path)
            return self._key

    def ticket(self, body, host, sid_re):
        """POST /api/term: {"machine", "sid"} or {"machine", "bg"} -> a WebSocket URL, or why it can't open."""
        name = body.get('machine')
        if not isinstance(name, str) or name not in self.fleet.machines:
            raise BadRequest('unknown computer')
        bg, sid = body.get('bg'), body.get('sid')

        def look():
            snap = next((m for m in self.fleet.snapshot()['machines'] if m['name'] == name), None)
            if snap is None:
                raise BadRequest('unknown computer')
            return snap, list(snap.get('sessions') or []) + list(snap.get('replaced') or [])
        snap, chats = look()
        label = snap.get('label') or name
        if bg is not None:
            if not isinstance(bg, str) or not BG_RE.fullmatch(bg):
                raise BadRequest('bad background id')
        elif not isinstance(sid, str) or not sid_re.fullmatch(sid):
            raise BadRequest('bad session id')
        elif snap.get('online') and not any(c.get('sid') == sid for c in chats):  # it may have started since the last list
            self.fleet.look(name)
            snap, chats = look()
        s = next((c for c in chats if (c.get('bg_id') == bg if bg is not None else c.get('sid') == sid)), None)
        # A need says which chat it is about too, so a page opened from a link can name it.
        about = {'machine': name, 'label': label, 'title': (s or {}).get('title'), 'sid': (s or {}).get('sid') or sid}
        if snap.get('online') is False:
            return self._need('offline', f"{label} is offline, so its terminal can't open. Try again once {label} is back.", about)
        if s is None and bg is None:
            raise NotFound("That chat isn't on the list anymore.")
        if bg is None and not self._open_somewhere(s):
            # A chat that was resumed or relaunched lives on under a new id: the same conversation. A tab still
            # holding the old id gets the new one's terminal; resuming the old copy would leave two of them running.
            # (Start fresh and Continue make a new conversation: there the old chat is still its own.)
            nxt = self._successor(name, s)
            if nxt:
                name, label, s = nxt
        if bg is None:
            kind, status = s.get('kind'), s.get('status')
            if kind == 'background' and s.get('bg_id') and status not in GONE:
                bg = s['bg_id']
            elif kind == 'interactive' and status not in GONE:
                return self._need('terminal', f"This chat is open in a terminal on {label}, so it can't be opened here.", about)
            else:
                return self._need('resume', "This chat is asleep. Open it to choose how to continue.", about)
        if not BG_RE.fullmatch(bg or ''):
            return self._need('resume', "This chat is asleep. Open it to choose how to continue.", about)
        t = mint(self.key(), name, bg, self.clock())
        out = {'ok': True, 'ws': f'ws://{ws_host(host)}:{self.hub_port}/term?t={t}', 'bg': bg,
               'title': (s or {}).get('title'), 'machine': name, 'label': label}
        if s is not None and isinstance(sid, str) and s.get('sid') != sid:
            out['sid'] = s.get('sid')  # not the chat that was asked for: the one that carries on from it
        return out

    def login_ticket(self, name, token, host):
        """A terminal for an account's Sign in or Sign out: the machine's one-use token (agent/sb.py account_login)
        goes where a chat's background id would; the machine runs Claude Code's own login there."""
        if name not in self.fleet.machines or not isinstance(token, str) or not re.fullmatch(r'[0-9a-f]{32}', token):
            raise BadRequest('bad sign-in token')
        t = mint(self.key(), name, token, self.clock())
        return {'ok': True, 'ws': f'ws://{ws_host(host)}:{self.hub_port}/term?t={t}', 'bg': token, 'machine': name}

    @staticmethod
    def _open_somewhere(s):
        return s.get('kind') in ('background', 'interactive') and s.get('status') not in GONE and \
            (s.get('kind') == 'interactive' or bool(s.get('bg_id')))

    def _successor(self, name, s):
        """(machine, label, row) of the running background chat `s` was resumed as, following its "replaced by" marks
        a few steps; None when there is none, or it is not running, or its machine is offline."""
        snaps = {m['name']: m for m in self.fleet.snapshot()['machines']}
        seen = {(name, s.get('sid'))}
        for _ in range(6):
            by = s.get('by') if isinstance(s.get('by'), dict) and s.get('how') == 'resumed' else {}
            nsid, nname = by.get('sid'), by.get('machine') or name
            if not isinstance(nsid, str) or not isinstance(nname, str) or nname not in snaps or (nname, nsid) in seen:
                return None
            seen.add((nname, nsid))
            m = snaps[nname]
            row = next((c for c in list(m.get('sessions') or []) + list(m.get('replaced') or []) if c.get('sid') == nsid), None)
            if row is None:
                return None
            name, s = nname, row
            if s.get('kind') == 'background' and s.get('bg_id') and s.get('status') not in GONE:
                return (name, m.get('label') or name, s) if m.get('online') is not False and BG_RE.fullmatch(str(s['bg_id'])) else None
        return None

    @staticmethod
    def _need(need, error, about):
        return {'ok': False, 'error': error, 'need': need, **about}
