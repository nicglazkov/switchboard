"""Switchboard: every Claude session on every machine, in one page. LAN + Tailscale only, no login."""
import base64, ipaddress, json, os, re, socket, subprocess, sys, threading, time, traceback, uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit
import urllib.error
from urllib.request import urlopen

sys.path.insert(0, str(Path(__file__).resolve().parent))
import durable  # noqa: E402
import fleet as fleet_mod  # noqa: E402
import term as term_mod  # noqa: E402
import nodes as nodes_mod  # noqa: E402
import features as features_mod  # noqa: E402
import flags as flags_mod  # noqa: E402
import models as models_mod  # noqa: E402
import notes as notes_mod  # noqa: E402
import options as options_mod  # noqa: E402
import addresses as addresses_mod  # noqa: E402
import keys as keys_mod  # noqa: E402
import homestate  # noqa: E402
import releases as releases_mod  # noqa: E402
import serverctl  # noqa: E402
from guard import GuardTimer  # noqa: E402

# 8130, unless a run beside the installed one (a test, a second copy) names its own. The same run names its folders
# with SWITCHBOARD_CONFIG_DIR and SWITCHBOARD_STATE_DIR (folders, below).
PORT = int(os.environ.get('SWITCHBOARD_PORT') or 8130)
LOCAL_HOSTS = ('localhost', '127.0.0.1')
ACTION_VERBS = {'resume', 'fresh', 'handoff', 'stop', 'dismiss', 'pass'}
MODES = {'normal', 'max', 'ultracode'}
EFFORTS = {'low', 'medium', 'high', 'xhigh', 'max', None}  # a stand-in: the machines' model catalogs add theirs (effort_ok)
PING_WHY = {'prompt', 'stop', 'wait', 'start', 'end', 'status'}
OVERLAY_FOR = 45      # a ping's guess at a session (busy, idle, its context) holds until the machine's next answer
STREAM_FOR, STREAM_MAX, STREAM_BEAT = 600, 64, 15  # live pages: reconnect every 10 min, at most 64, a beat every 15 s
STREAM_IDLE = 30  # with nothing changed for this long, a live page is told to load again anyway
DRAIN_MAX, DRAIN_S = 48 * 1024 * 1024, 5  # how much of an unread request is read off after an early answer, and for how long
WIDGET_EVERY = 60     # iPhone widget pushes: at most one a minute (Apple budgets them), the last change always goes out
PRESETS_MAX = 12
DEVICES_MAX = 16    # push tokens kept (each phone or iPad, and its reinstalls); the oldest go first
FRESH_BAK = ('devices.json', 'widget_tokens.json')  # their .bak never holds a token that was taken out (durable.put fresh)
NAME_RE = re.compile(r"[A-Za-z0-9 ._,:'+#()-]{1,64}")
JOB_KEEP, WATCH_FOR, WATCH_GRACE = 3600, 1800, 6
LIVE_END_RETRY = (3, 15)  # seconds before a Live Activity's last push is tried again, when Apple could not be reached
COMPACT_MAX = 40  # the newest chats of a thread that compacting reads
DONE_TITLES = {'fresh': 'Fresh chat ready', 'start': 'New chat ready', 'resume': 'Chat resumed',
               'continue': 'Continued on {where}', 'handoff': 'Handoff saved', 'relaunch': 'Relaunched with new flags',
               'stop': 'Stopped once its work finished', 'compact': 'Thread compacted into a fresh chat'}
FAIL_TITLES = {'fresh': "Start fresh didn't finish", 'start': "New chat didn't start", 'resume': "Resume didn't finish",
               'continue': "Continue didn't finish", 'handoff': "Handoff didn't finish", 'relaunch': "Relaunch didn't finish",
               'stop': "Stop didn't finish", 'compact': "Compacting the thread didn't finish"}
AGAIN_OK = {'mkdir', 'handoff_text', 'thread_pieces'}  # job steps that only read, or make what may already be there
QUICK_FOR, QUICK_POLL = 20, 1  # a job's machine is asked every second for its first 20 s: most resumes end by then
RELAUNCH_WAIT = 15 * 60  # a relaunch that waits for Claude to finish its reply gives up after this
CHILD_WAIT = 4 * 3600  # ... and one that waits for subagents or background commands, after this
# A background command that is all a chat still runs, with Claude's turn over, for this long is one that stays up (a
# dev server, a watcher). A Start fresh does not wait for it: the new chat starts, and the command is left alone.
LASTING_WAIT = 30 * 60
BUSY_THEN = {'fresh': 'Start fresh when they finish, or now, which stops them.',
             'stop': 'Stop it when they finish, or now, which cuts them off.',
             'handoff': 'Close it when they finish, or now, which stops them.',
             'continue': 'Move it when they finish, or now, which leaves their results behind.'}
BUSY_REPLY = {BUSY_THEN['fresh']: 'Start fresh when Claude finishes, or now, which stops the reply.',  # only the reply is live
              BUSY_THEN['stop']: 'Stop it when Claude finishes, or now, which cuts the reply off.',
              BUSY_THEN['handoff']: 'Close it when Claude finishes, or now, which stops the reply.',
              BUSY_THEN['continue']: 'Move it when Claude finishes, or now, which stops the reply.',
              'Relaunch when they finish, or now, which stops them.': 'Relaunch when Claude finishes, or now, which stops the reply.'}
SID_RE = re.compile(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|[A-Za-z0-9_-]{1,64}')
JOB_RE = re.compile(r'[0-9a-f]{12}|[a-z]-[0-9a-f]{12}')
TOKEN_RE = re.compile(r'[0-9a-f]{64,200}')
CTYPES = {'.html': 'text/html; charset=utf-8', '.css': 'text/css; charset=utf-8', '.js': 'text/javascript; charset=utf-8',
          '.svg': 'image/svg+xml', '.png': 'image/png', '.json': 'application/json', '.webmanifest': 'application/manifest+json',
          '.woff2': 'font/woff2', '.ico': 'image/x-icon'}
# connect-src: terminals are WebSockets to the hub (term.py), on the host the page came from
HOME_PAGE = """<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark"><title>Switchboard</title><link rel="icon" href="/icon.svg">
<style>
:root { --bg: #F4F5F5; --ink: #15191C; --dim: #6A7078; --acc: #0C7480; --on: #fff; }
@media (prefers-color-scheme: dark) { :root { --bg: #121416; --ink: #EDEFF1; --dim: #9AA0A7; --acc: #3CC7C2; --on: #072624; } }
body { margin: 0; min-height: 100vh; display: grid; place-items: center; background: var(--bg); color: var(--ink);
  font: 16px/1.5 system-ui, -apple-system, 'Segoe UI', sans-serif; }
main { max-width: 440px; padding: 32px 20px; text-align: center; }
img { width: 56px; height: 56px; }
h1 { font-size: 24px; margin: 16px 0 8px; }
p { margin: 0 0 20px; color: var(--dim); }
.b { display: inline-block; padding: 10px 18px; border-radius: 9px; background: var(--acc); color: var(--on); font-weight: 600; text-decoration: none; }
.s { font-size: 14px; }
</style></head>
<body><main><img src="/icon.svg" alt=""><h1>This is a Switchboard server</h1>
<p>Use the Switchboard app on your Mac, Windows or Linux computer, or on your iPhone. The apps connect to this server.</p>
{{LINK}}</main></body></html>
"""

CSP = ("default-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; "
       f"img-src 'self' data:; connect-src 'self' ws://*:{term_mod.HUB_PORT}; frame-ancestors 'none'")


# ---- appearance, kept on the server so every device agrees: the app's light or dark, and how terminals look
SUMMARY_MODELS = ('opus', 'sonnet')
UPLOAD_MAX = 20 * 1024 * 1024  # the agent's cap too (sb.py UPLOAD_MAX)
UPLOAD_CHUNK_NODE = 1024 * 1024  # a hub link takes 2 MB a request, and base64 adds a third
UPLOAD_CHUNK_SSH = 6 * 1024 * 1024


def _mb(n):
    return f'{n / (1024 * 1024):.1f} MB'.replace('.0 MB', ' MB')


THEMES = ('system', 'light', 'dark')
TERM_CURSORS = ('block', 'bar', 'underline')
TERM_SIZES = range(9, 25)
WEB_DIR = Path(__file__).resolve().parent / 'web'
# The terminal schemes every app offers: one file, the one sb-core embeds (the iPhone's copy is generated from it).
SCHEMES_JSON = Path(__file__).resolve().parents[1] / 'native' / 'crates' / 'sb-core' / 'src' / 'term' / 'schemes.json'


def _scheme_ids():
    try:
        return {s['id'] for s in json.loads(SCHEMES_JSON.read_text(encoding='utf-8'))['schemes']}
    except (OSError, ValueError, KeyError, TypeError):
        return set()


SCHEME_IDS = _scheme_ids()


def appearance(d, base=None):
    """{"theme": system|light|dark, "term": {"scheme": "match"|<id> (default converge-dark), "size": 9-24|None, "size_phone": ..., "cursor":
    block|bar|underline, "blink": bool}}. `d` may set only some of it; the rest comes from `base` (or the defaults)."""
    d = d if isinstance(d, dict) else {}
    base = base if isinstance(base, dict) else {}
    bt = base.get('term') if isinstance(base.get('term'), dict) else {}
    t = d.get('term') if isinstance(d.get('term'), dict) else {}
    pick = lambda k, ok, dflt: t[k] if k in t and ok(t[k]) else bt[k] if k in bt and ok(bt[k]) else dflt
    size_ok = lambda v: v is None or (isinstance(v, int) and not isinstance(v, bool) and v in TERM_SIZES)
    theme = d.get('theme') if d.get('theme') in THEMES else base.get('theme') if base.get('theme') in THEMES else 'system'
    return {'theme': theme, 'term': {
        # Claude Code paints for a dark terminal, so the default is a dark scheme, not "match the app"
        'scheme': pick('scheme', lambda v: v == 'match' or v in SCHEME_IDS, 'converge-dark'),
        'size': pick('size', size_ok, None), 'size_phone': pick('size_phone', size_ok, None),
        'cursor': pick('cursor', lambda v: v in TERM_CURSORS, 'block'), 'blink': pick('blink', lambda v: isinstance(v, bool), True)}}


def _is_ip(h):
    try:
        ipaddress.ip_address(h)
        return True
    except ValueError:
        return False


CGNAT = ipaddress.ip_network('100.64.0.0/10')  # Tailscale's addresses
ALLOW_DEFAULT = ('private', 'local', 'tailscale')
ALLOW_KINDS = {'private', 'local', 'tailscale'}
LOCAL_NAME_RE = re.compile(r'[a-z0-9]([a-z0-9-]{0,62})(\.[a-z0-9-]{1,63})*\.local')
TS_NAME_RE = re.compile(r'([a-z0-9]([a-z0-9-]{0,62})\.)+ts\.net')


def _private_ip(h):
    try:
        ip = ipaddress.ip_address(h)
    except ValueError:
        return False
    return ip.is_private or ip.is_link_local or (ip.version == 4 and ip in CGNAT)


# Where a request may come from when server.json says nothing more: this computer, a home or office network, a
# link-local address, Tailscale. The Host a client sends is its own claim; the address it connects from is not.
PEER_NETS = tuple(ipaddress.ip_network(n) for n in (
    '127.0.0.0/8', '10.0.0.0/8', '172.16.0.0/12', '192.168.0.0/16',  # leakscan: allow
    '169.254.0.0/16', '100.64.0.0/10', '::1/128', 'fc00::/7', 'fe80::/10'))
PEER_ANY = 'any'
PEER_LOG_EVERY = 60  # refused addresses are logged at most this often, with a count


def peer_nets(extra):
    """server.json's "peers" as networks: each an address or a CIDR. Anything else is left out."""
    out = []
    for x in extra or []:
        try:
            out.append(ipaddress.ip_network(x.strip(), strict=False))
        except (ValueError, AttributeError):
            pass
    return tuple(out)


def peer_ok(addr, extra=(), nets=PEER_NETS):
    """Whether a request from this address is answered. An IPv4 address written the IPv6 way (::ffff:10.0.0.7)
    counts as the IPv4 one."""
    try:
        ip = ipaddress.ip_address(str(addr).split('%')[0])  # fe80::1%en0
    except ValueError:
        return False
    ip = getattr(ip, 'ipv4_mapped', None) or ip
    return any(ip.version == n.version and ip in n for n in tuple(nets) + tuple(extra))


# Headers a proxy on this computer adds to say who it is passing a request on for. Behind one (cloudflared, nginx,
# Tailscale Serve or Funnel) every request reaches the server from 127.0.0.1, so the address check alone would let
# in whoever reaches the proxy. Nothing of Switchboard's own sends these: the node's tunnel forwards bare requests.
FORWARD_HEADERS = ('X-Forwarded-For', 'X-Real-IP', 'CF-Connecting-IP', 'True-Client-IP')
FUNNEL_HEADER = 'Tailscale-Funnel-Request'  # Tailscale Funnel: the request came from the open internet


def forwarded_for(headers):
    """The addresses a proxy says a request came from, or None when no proxy header is there. An address that does
    not parse is kept as given, so the check refuses it. Forwarded: for=... is read too."""
    out, seen = [], False
    for name in FORWARD_HEADERS:
        for v in headers.get_all(name) or []:
            seen = True
            out += [x.strip() for x in v.split(',') if x.strip()]
    for v in headers.get_all('Forwarded') or []:
        seen = True
        for part in re.split(r'[;,]', v):
            k, _, val = part.strip().partition('=')
            if k.strip().lower() == 'for':
                val = val.strip().strip('"')
                if val.startswith('['):  # for="[2001:db8::1]:4711"
                    val = val[1:].split(']')[0]
                elif val.count(':') == 1:  # for=192.0.2.7:4711
                    val = val.split(':')[0]
                out.append(val)
    if not seen:
        return None
    return out or ['']  # a header with nothing in it names no address the server answers


def _local_addresses():
    """This machine's names and addresses, best effort, for a first start with nothing to go on."""
    names = {socket.gethostname().split('.')[0].lower()}
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as u:  # no packet is sent: it only picks a route
            u.connect(('10.255.255.255', 1))  # leakscan: allow
            names.add(u.getsockname()[0])
    except OSError:
        pass
    try:
        out = subprocess.run(['tailscale', 'ip', '-4'], capture_output=True, text=True, timeout=3).stdout.split()
        names.update(x for x in out if _is_ip(x))
    except (OSError, subprocess.SubprocessError):
        pass
    return sorted(n for n in names if n and not n.startswith('127.'))


class ServerConfig:
    """Where the server listens and which addresses are its own, in ~/.config/switchboard/server.json:
    {"bind": ["10.0.0.5", ...], "hosts": ["10.0.0.5", "studio", ...], "origins": ["http://10.0.0.5:8130", ...],
     "allow": ["private", "local", "tailscale"], "peers": ["203.0.113.0/24"]}.
    Nothing is built in. The first start seeds it from the origins an earlier server listed for the hub (so a
    server that was already set up keeps its addresses), else from this machine's own names and addresses, on all
    interfaces. Requests whose Host is not one of these are refused (DNS rebinding).

    "allow" also takes, by kind, addresses a phone may have been given: "private" any LAN, link-local or Tailscale IP
    typed as a number, "local" any Bonjour name (studio.local), "tailscale" any MagicDNS name (*.ts.net). A rebinding
    page cannot send any of those as its Host (it needs a public name of its own), so they stay closed to the world.
    Left out, all three are on; [] turns them off.

    "peers" is about where a request really comes from (peer_ok). This computer, home and office networks and
    Tailscale are always let in. "peers" names more, each an address or a CIDR; ["any"] lets every address in.

    "keys" is how the other computers reach this one (keys.py): "off", "both" or "only". Left out, it is "off" and
    nothing here changes. In "only" the server listens on 127.0.0.1 alone and answers this computer only, whatever
    "bind" and "peers" say: paired computers come in through the node's tunnel, which arrives from 127.0.0.1. It
    is then not announced on the network (`announce`), lists no addresses for the apps, and its downloads on 8131
    are not served (downloads.py). A value this server does not know counts as "only"."""

    def __init__(self, cfg_dir, state_dir, port=PORT, local=_local_addresses):
        self.path = Path(cfg_dir) / 'server.json'
        # keep: this file is written once and read at every start, so a good start is when its copy is made
        d, self.status = durable.load(self.path, None, dict, keep=True)
        # Settings that came from another computer (homestate.py: a moved or restored home) name no addresses at
        # all. This computer's own are worked out as at a first start, and the settings that came are kept.
        arrived = d is not None and self.status != durable.BROKEN and not any(k in d for k in ('bind', 'hosts', 'origins'))
        raw, d = d, self._clean(d) if d is not None else None
        if arrived:
            seeded = self._seed(Path(state_dir) / 'machines.json', port, local)
            d.update({k: seeded[k] for k in ('bind', 'hosts', 'origins')})
            try:
                # The file as it came, with the addresses added. It used to be written from the settings this class
                # reads, so anything else in it ("keys_ready_days") was gone after the first start on the new home.
                durable.put(self.path, json.dumps(dict(raw, **{k: seeded[k] for k in ('bind', 'hosts', 'origins')}), indent=1))
            except OSError:
                pass
        if self.status == durable.BROKEN:
            # Not the defaults: they listen on every address and take every home name, and this server may have
            # been told to do neither. Nothing is written, so it stays this way until the file is put right.
            log('server.json could not be read and has no good copy, so the server answers this computer only. '
                'Put a good server.json back, or delete it and its .bad copies to start from the defaults, then restart.')
            d = {'bind': ['127.0.0.1'], 'hosts': [], 'origins': [], 'allow': [], 'peers': []}
        elif d is None:
            d = self._seed(Path(state_dir) / 'machines.json', port, local)
            try:
                self.path.parent.mkdir(parents=True, exist_ok=True)
                durable.put(self.path, json.dumps(d, indent=1))  # never written in place: a cut would leave half of it
            except OSError:
                pass
        elif self.status == durable.RECOVERED and durable.unopened(self.path):
            log('server.json could not be opened: its last good copy is in use, and the file is left as it is')
        elif self.status == durable.RECOVERED:
            log('server.json could not be read: its last good copy is in use, and the damaged file is kept beside it')
        self.keys, known = keys_mod.mode_of(d)
        if not known:
            log('server.json has a "keys" setting this server does not know, so it answers this computer only. '
                'Use "off", "both" or "only", then restart.')
        # Whether another computer can reach this server by address at all. Not in "only", and not when server.json
        # was lost (bind is 127.0.0.1 then, see above).
        self.local_only = self.keys == keys_mod.ONLY or self.status == durable.BROKEN
        self.announce = not self.local_only  # Bonjour (main): nothing to find when nothing answers by address
        self.bind = ['127.0.0.1'] if self.keys == keys_mod.ONLY else d['bind'] or ['0.0.0.0']
        self.origins = d['origins']
        self.hosts = set(h.lower() for h in d['hosts']) | set(LOCAL_HOSTS)
        self.allow = set(ALLOW_DEFAULT if d.get('allow') is None else d['allow']) & ALLOW_KINDS
        self.any_peer = PEER_ANY in [p.strip().lower() for p in d['peers']]
        self.peers = peer_nets(d['peers'])
        # a tailnet name of any of its hosts (studio.tail1234.ts.net) is its own too
        self.ts_names = [h for h in self.hosts if not _is_ip(h) and '.' not in h and h not in LOCAL_HOSTS]

    @staticmethod
    def _clean(d):
        lst = lambda k: [x for x in d.get(k) or [] if isinstance(x, str) and x.strip()]
        out = {'bind': lst('bind'), 'hosts': lst('hosts'), 'origins': lst('origins'),
               'allow': lst('allow') if isinstance(d.get('allow'), list) else None,
               'peers': lst('peers') if isinstance(d.get('peers'), list) else []}
        if 'keys' in d:  # as written, for keys.mode_of: an entry that is there and unknown is not "off"
            out['keys'] = d['keys']
        return out

    @staticmethod
    def _seed(old_file, port, local):
        try:
            origins = [o for o in json.loads(old_file.read_text(encoding='utf-8')).get('origins') or [] if isinstance(o, str)]
        except (OSError, ValueError, AttributeError):
            origins = []
        hosts = [urlsplit(o).hostname for o in origins if urlsplit(o).hostname]
        if hosts:  # and this machine's own name, which its tailnet name starts with
            own = socket.gethostname().split('.')[0].lower()
            return {'bind': [h for h in dict.fromkeys(hosts) if _is_ip(h)] or ['0.0.0.0'],
                    'hosts': list(dict.fromkeys(hosts + ([own] if own else []))), 'origins': origins, 'peers': []}
        hosts = local()
        return {'bind': ['0.0.0.0'], 'hosts': hosts, 'origins': [f'http://{h}:{port}' for h in hosts], 'peers': []}

    def peer_ok(self, addr):
        if self.local_only:  # keys only, or server.json was lost: this computer only, whatever "peers" lets in
            return peer_ok(addr, nets=[n for n in PEER_NETS if n.is_loopback])
        return self.any_peer or peer_ok(addr, self.peers)

    def host_ok(self, host):
        host = (host or '').lower()
        if host in self.hosts or any(re.fullmatch(re.escape(n) + r'(\.[a-z0-9-]+)*\.ts\.net', host) for n in self.ts_names):
            return True
        if _private_ip(host):
            ip = ipaddress.ip_address(host)
            return 'private' in self.allow or ('tailscale' in self.allow and ip.version == 4 and ip in CGNAT)
        return ('local' in self.allow and bool(LOCAL_NAME_RE.fullmatch(host))) or \
            ('tailscale' in self.allow and bool(TS_NAME_RE.fullmatch(host)))


class HttpError(Exception):
    def __init__(self, code, msg, extra=None):
        super().__init__(msg)
        self.maybe_delivered = False
        self.code = code
        self.extra = extra or {}  # more for the app to act on, e.g. {'need': 'trust'} (a folder to say yes to)


def log(msg):
    print(time.strftime('%Y-%m-%d %H:%M:%S'), msg, flush=True)


def fmt_idle(sec):
    sec = int(sec or 0)
    if sec >= 86400:
        return f'{sec // 86400}d'
    if sec >= 3600:
        return f'{sec // 3600}h'
    return f'{max(1, sec // 60)}m'


class App:
    def __init__(self, fleet, state_dir, web_dir, pusher=None, guard_delay=20, clock=time.time, sleep=time.sleep,
                 poll_every=3, retry_waits=(5, 15, 30), cfg_dir=None, server_cfg=None):
        self.fleet, self.state_dir, self.web_dir = fleet, Path(state_dir), Path(web_dir)
        self.cfg_dir = Path(cfg_dir) if cfg_dir else self.state_dir / 'config'
        # the key the hub shares (term.py): in the config folder this server was given, as the hub is told with
        # SWITCHBOARD_TERM_KEY; where none was given, where it always was
        self.term_key = self.cfg_dir / 'term.key' if cfg_dir else None
        had_state = self._had_state()  # before anything below writes a file
        self.state_dir.mkdir(parents=True, exist_ok=True)
        for d in (self.state_dir, self.cfg_dir):  # temp files of a run that died before its rename
            durable.sweep(d)
        self.server_cfg = server_cfg  # None in tests: only localhost is its own
        self._peer_lock, self._peer_said, self._peer_more = threading.Lock(), float('-inf'), 0  # refused addresses, for the log
        # the addresses the apps are told to remember (only for a real server: tests have no network of their own)
        self.addresses = addresses_mod.Addresses(PORT, allowed=server_cfg.host_ok, bind=server_cfg.bind) if server_cfg else None
        if server_cfg and server_cfg.keys == keys_mod.ONLY:
            self.addresses = None  # keys only: no address reaches this server, so the summary lists none
        # when each kind of client last asked by address, for the readiness report (keys.py)
        self.direct = keys_mod.Direct(self.state_dir / 'direct_seen.json', clock=clock)
        self.live_pusher = None  # Live Activity pushes (main wires it to APNs)
        self.push_ready = False  # main sets it when <config>/apns.json and its key load
        self.push_state = lambda: None  # Pushers.state, once attached: what the apps show about notifications
        self.push_test = None  # Pushers.test
        self.fleet_cfg = fleet_mod.FleetConfig(self.cfg_dir / 'fleet.json')
        self.prefs_lock = threading.RLock()  # prefs.json: read, change and save as one step
        if hasattr(fleet, 'on_save'):
            fleet.on_save = self._fleet_saved
            fleet.servers = list(server_cfg.origins) if server_cfg else []
            fleet.keys, fleet.port = (server_cfg.keys if server_cfg else keys_mod.OFF), PORT
            fleet.closed = durable.broken(self.fleet_cfg.path)  # fleet.json was lost: see FleetConfig.load
        self._migrate_options(had_state)
        fleet.summary_model = self.prefs()['summary_model']  # the agents hear it on every poll
        fleet.options = self.options()  # ... and the opt-in settings (options.py)
        fleet.compact_at = self.prefs()['compact_at']  # ... and where long chats compact, beside its switch
        if getattr(fleet, 'history', False) is None:  # every poll writes down the weekly percent for the widgets
            fleet.history = fleet_mod.WeekHistory(self.state_dir / 'week_history.json')
        if hasattr(fleet, 'keep_spend'):  # what each machine's chats used this week outlives a restart
            fleet.keep_spend(self.state_dir / 'spend.json')
        self.pusher = pusher or (lambda *a: None)
        self.guard = GuardTimer(guard_delay, self._push_guard, clock=clock)
        self.clock, self.sleep, self.poll_every, self.retry_waits = clock, sleep, poll_every, retry_waits
        self.jobs, self.jobs_lock = {}, threading.Lock()
        self._refresh_cv, self._refresh_on, self._refresh_n, self._refresh_done = threading.Condition(), False, 0, 0
        self.chrome_lock = threading.Lock()
        self.devices_lock = threading.Lock()  # devices.json and widget_tokens.json: read, change and save as one step
        self._names_lock, self._name_tries = threading.Lock(), {}  # names given in Switchboard (set_name)
        # live updates: every change bumps the version; open pages hear it over /api/stream and load again
        self.version, self.changed, self.streams = 0, threading.Condition(), 0
        self.overlay, self.overlay_lock, self._polls = {}, threading.Lock(), set()
        self.widget_pusher, self.widget_lock = None, threading.Lock()
        self._widget, self._answered = {'key': None, 'sent': None, 'last': 0, 'timer': None}, set()
        if hasattr(fleet, 'on_change'):
            fleet.on_change = self._machine_changed
        self.feat = features_mod.Features(self, self.cfg_dir, HttpError)  # v2: reaper, threads, auto, dispatch
        self._recover_jobs()
        try:
            self.feat.started.backfill()  # start jobs still on record say who started their chats
        except Exception:
            log('started: ' + traceback.format_exc(limit=2))
        self._terms_setup(clock)

    # ---- helpers
    def _load_json(self, name):
        """One of the server's own {...} files, read safely (durable.load): {} when it is not there or was lost."""
        return durable.load(self.state_dir / name, {}, dict)[0]

    def devices(self):
        return self._load_json('devices.json')

    def push_key(self, tok):
        """The key a phone gave for sealing its notifications (base64url X25519 public key), or None. Only a
        gateway sender uses it: what goes straight to Apple is not sealed."""
        d = self.devices().get(tok)
        return d.get('seal') if isinstance(d, dict) and isinstance(d.get('seal'), str) else None

    def _token_add(self, file, tok, name, keep, seal=None):
        """A phone's push token joins devices.json or widget_tokens.json; the oldest beyond `keep` go."""
        with self.devices_lock:
            d = self.devices() if file == 'devices.json' else self.widget_tokens()
            d = {k: v for k, v in d.items() if isinstance(v, dict)}
            d[tok] = {'name': str(name or 'iPhone')[:40], 'added': time.time()}
            if seal:
                d[tok]['seal'] = seal
            added = lambda k: d[k].get('added') if isinstance(d[k].get('added'), (int, float)) else 0
            for old in sorted(d, key=added)[:-keep]:  # a reinstall makes a new token: never grows without limit
                d.pop(old, None)
            self._save_json(file, d, force=True)  # a phone asking is the list starting again

    def token_gone(self, file, tok):
        """Apple says this token is no longer in use. Taken out of the file as it is now, not as it was when the
        push went out: a phone that registered in the meantime stays."""
        with self.devices_lock:
            d = self.devices() if file == 'devices.json' else self.widget_tokens()
            if tok in d:
                d.pop(tok)
                self._save_json(file, d)

    def _push(self, title, body, url, kind='jobs', group=None):
        """One notification to every iPhone, unless its kind is turned off in Settings. `group`: pushes with the same
        one replace each other on the phone instead of piling up."""
        if not options_mod.notify_clean(self._prefs_raw().get('notify')).get(kind, True):
            log(f'push {title!r} {url} not sent: {kind} notifications are off')
            return
        log(f'push {title!r} {url}')
        try:
            self.pusher(title, body, url, kind, group)
        except Exception:
            log('push failed: ' + traceback.format_exc())

    def _push_guard(self, evt):
        num = lambda v: int(v) if isinstance(v, (int, float)) and not isinstance(v, bool) and 0 <= v < 1e12 else 0  # a hook's own words
        title = (str(evt.get('title') or '').strip() or 'A chat')[:80]
        body = f'{title} has {num(evt.get("ctx")) // 1000}k of context and has been idle {fmt_idle(num(evt.get("idle")))}. Tap to start it fresh.'
        self._push('Message held', body, f'/s/{evt.get("machine")}/{evt.get("session_id")}', 'held',
                   f'held-{evt.get("session_id")}')

    def _machine(self, body_or_name):
        name = body_or_name.get('machine') if isinstance(body_or_name, dict) else body_or_name
        if not isinstance(name, str) or name not in self.fleet.machines:
            raise HttpError(400, 'unknown machine')
        return name

    def _label(self, name):
        return self.fleet.machines.get(name, {}).get('label') or name

    def _title(self, name, sid):
        given = self.names().get(f'{name}/{sid}')
        if given:
            return given
        for m in self.fleet.snapshot()['machines']:
            if m['name'] == name:
                for s in m['sessions'] + (m.get('replaced') or []):
                    if s.get('sid') == sid:
                        return s.get('title')
        return None

    ACCOUNT_OPS = {'status': 'accounts', 'add': 'account_add', 'set': 'account_set', 'remove': 'account_remove',
                   'key': 'account_key', 'login': 'account_login', 'logout': 'account_logout'}
    ACCOUNT_FIELDS = ('account', 'name', 'color', 'auth', 'home', 'folders', 'endpoint', 'id', 'delete', 'key', 'method',
                      'refresh', 'agent', 'preset')

    def accounts_view(self):
        """GET /api/accounts: each machine's Claude Code accounts as its last poll said (signed in or not as last
        asked, limits, usage), and every account once, with the machines that have it."""
        snap = self.fleet.snapshot()['machines']
        machines, merged, made_up = [], {}, set()
        keys = ('id', 'name', 'color', 'agent', 'default')
        for m in snap:
            rows = m.get('accounts') or []
            machines.append({'machine': m['name'], 'label': m.get('label') or m['name'], 'online': bool(m.get('online')),
                             'can': fleet_mod.ACCOUNTS_FEATURE in (m.get('features') or []), 'accounts': rows})
            for a in rows or [{'id': fleet_mod.ACCOUNT_DEFAULT, 'name': 'Default', 'default': True}]:
                e = merged.get(a['id'])
                if e is None:
                    e = merged[a['id']] = {k: a.get(k) for k in keys}
                    if not rows:  # a machine with only the default account says nothing of its name or color
                        made_up.add(a['id'])
                elif rows and a['id'] in made_up:  # what a machine reported wins over the stand-in
                    e.update({k: a.get(k) for k in keys})
                    made_up.discard(a['id'])
                e.setdefault('machines', []).append(m['name'])
        return {'ok': True, 'machines': machines, 'accounts': list(merged.values())}

    def accounts_op(self, body, host):
        """POST /api/accounts {op, machine, ...}: passed to that machine's helper. An API key goes through in memory
        only (never logged here); a sign-in comes back as a terminal to open."""
        op = body.get('op')
        if op not in self.ACCOUNT_OPS:
            raise HttpError(400, 'op is one of ' + ', '.join(self.ACCOUNT_OPS))
        name = self._machine(body)
        if fleet_mod.ACCOUNTS_FEATURE not in (self.fleet.state.get(name, {}).get('features') or []):
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to use accounts there.')
        if body.get('preset') and fleet_mod.ENDPOINTS_FEATURE not in (self.fleet.state.get(name, {}).get('features') or []):
            # An older helper would drop the preset and make a plain Claude Code account that sends this key to Anthropic.
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to add this kind of account there.')
        req = {'verb': self.ACCOUNT_OPS[op]}
        req.update({k: body[k] for k in self.ACCOUNT_FIELDS if k in body})
        r = self._call(name, req, timeout=60)
        if op in ('add', 'set', 'remove', 'key'):
            self._refresh_soon(name, 0.5)
        if op in ('login', 'logout'):
            try:
                return dict(self.terms.login_ticket(name, r.get('token'), host), account=r.get('account'), action=r.get('action'),
                            label=self._label(name))
            except term_mod.BadRequest as e:
                raise HttpError(502, str(e))
            except OSError as e:
                log(f'terminal key: {e}')
                raise HttpError(500, "Switchboard couldn't read its terminal key.")
        return r

    def _has_accounts(self, name):
        """Does the machine's helper know accounts (and so take account "default" in a start)?"""
        return fleet_mod.ACCOUNTS_FEATURE in ((self.fleet.state.get(name) or {}).get('features') or [])

    def _account_agent(self, name, aid):
        """The agent (claude, codex) of an account a machine reported; None when it did not report that one."""
        if not isinstance(aid, str) or not aid:
            return None
        with self.fleet.lock:
            rows = list((self.fleet.state.get(name) or {}).get('accounts') or [])
        return next((a.get('agent') or 'claude' for a in rows if a.get('id') == aid), None)

    def _new_codex(self, name, body, origin):
        """POST /api/new for a Codex chat (agent: codex, or a Codex account): its own options (flags.parse_codex),
        no Claude flags, modes or tools. The machine picks the account the same way (asked, else the folder's, else its
        only Codex account) and never by usage."""
        if name == 'auto':
            raise HttpError(400, 'Pick a computer for a Codex chat.')
        if 'codex' not in (self.fleet.state.get(name, {}).get('features') or []):
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to start Codex chats there.')
        folder = body.get('folder') or ''
        for k in ('folder', 'model', 'prompt', 'name'):
            if not isinstance(body.get(k), (str, type(None))):
                raise HttpError(400, f'{k} must be text')
        try:
            snap = self.fleet.snapshot()['machines']
            acct = body.get('account') if isinstance(body.get('account'), str) else None
            # a model or effort the machine's Codex listed is taken as it is (model/list), whatever it is called
            opts = flags_mod.parse_codex(body.get('codex'), body.get('model') or None,
                                         models_mod.account_ids(snap, acct) if acct else models_mod.codex_ids(snap),
                                         models_mod.account_efforts(snap, acct) if acct
                                         else models_mod.account_efforts(snap, agent='codex'))
        except flags_mod.FlagError as e:
            raise HttpError(400, str(e))
        if body.get('chrome') is True:  # the New sheet's Claude in Chrome switch, the same one a Claude chat uses
            opts['chrome'] = True
        req = {'verb': 'start', 'agent': 'codex', 'folder': folder, 'prompt': body.get('prompt') or '', 'origin': origin}
        if opts:
            req['codex'] = opts
        if body.get('account'):
            acct = self.feat.account_arg(body.get('account'))
            if acct not in self.fleet.accounts_of(name):
                raise HttpError(400, f'{self._label(name)} does not have that account.')
            if self._account_agent(name, acct) != 'codex':
                raise HttpError(400, 'That account is not a Codex account.')
            req['account'] = acct
        if body.get('trust') is True:  # the user said yes to working in this folder (the machine asks otherwise)
            req['trust'] = True
        if body.get('name'):
            req['name'] = body['name']
        by = body.get('by', 'you' if origin in features_mod.APP_ORIGINS else 'claude')
        if by not in features_mod.STARTED_BY:
            raise HttpError(400, 'by is "you" or "claude"')
        r = self._submit('start', name, {'req': req, 'mkdir': folder if body.get('create') else None, 'chrome_machine': None,
                                         'tools': None, 'by': by}, 'New session')
        return r

    def _chat_account(self, name, sid):
        """The Claude Code account a chat runs on, as its machine last listed it (the default one when unknown)."""
        with self.fleet.lock:
            rows = list((self.fleet.state.get(name) or {}).get('sessions') or [])
        for s in rows:
            if s.get('sid') == sid and isinstance(s.get('account'), str) and fleet_mod.ACCOUNT_ID_RE.fullmatch(s['account']):
                return s['account']
        return fleet_mod.ACCOUNT_DEFAULT

    def _call(self, name, req, timeout=40):
        try:
            r = self.fleet.call(name, req, timeout)
        except fleet_mod.FleetError as e:
            err = HttpError(502, str(e))
            err.maybe_delivered = e.maybe_delivered  # no answer, but the machine may have acted on it (_reach)
            raise err
        if not isinstance(r, dict):
            err = HttpError(502, f"{self._label(name)}'s answer could not be read.")
            err.maybe_delivered = True
            raise err
        if not r.get('ok'):
            extra = {'need': 'trust', **{k: r[k] for k in ('folder_shown', 'declined') if k in r}} if r.get('need') == 'trust' else None
            err = HttpError(409 if extra else 400, r.get('error') or 'request failed', extra)
            err.retry_s = r.get('retry_s')  # "do not ask again before": a check the machine makes once a day
            raise err
        return r

    def check_folder(self, name, folder, trust):
        """Before New or Continue starts a chat outside the Claude folder: may Claude work there? A 409 with
        need: trust asks the app to show the folder and send trust: true once the user says yes."""
        if not folder or trust or not str(folder).startswith(('~', '@')):
            return
        if 'places' not in (self.fleet.state.get(name, {}).get('features') or []):
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to start chats outside its Claude folder.')
        r = self._call(name, {'verb': 'folder_check', 'folder': folder}, timeout=20)
        if r.get('trust') != 'yes':
            shown = r.get('shown') or folder
            raise HttpError(409, f'You said no to Claude working in {shown} before. Allow it to start a chat there.'
                            if r.get('trust') == 'no' else f"Claude hasn't worked in {shown} yet. Allow it to start a chat there.",
                            {'need': 'trust', 'folder_shown': shown, 'declined': r.get('trust') == 'no'})

    # ---- files dropped or pasted into a terminal: to the session's machine, in chunks small enough for a hub link
    def upload(self, query, data):
        """POST /api/upload?machine=&name= with the file as the body. The agent writes it under its uploads folder
        and answers with the full path, which the terminal types into the chat."""
        q = lambda k: ((query or {}).get(k) or [''])[0]
        name = self._machine(q('machine'))
        label, st = self._label(name), self.fleet.state.get(name) or {}
        if not data:
            raise HttpError(400, 'That file is empty.')
        if len(data) > UPLOAD_MAX:
            raise HttpError(413, f'That file is {_mb(len(data))}. Files up to {_mb(UPLOAD_MAX)} can be attached.')
        if not st.get('online'):
            raise HttpError(409, f"{label} is offline, so the file can't go there. Try again once {label} is back.")
        if 'upload' not in (st.get('features') or []):
            raise HttpError(409, f'Update Switchboard on {label} to attach files to its chats.')
        node = (self.fleet.machines.get(name) or {}).get('target', '').startswith('node:')
        step, uid, r = UPLOAD_CHUNK_NODE if node else UPLOAD_CHUNK_SSH, uuid.uuid4().hex, {}
        for off in range(0, len(data), step):
            part = data[off:off + step]
            r = self._call(name, {'verb': 'upload', 'id': uid, 'name': q('name') or 'file', 'offset': off, 'size': len(data),
                                  'last': off + step >= len(data), 'data': base64.b64encode(part).decode()}, timeout=90)
        if not isinstance(r.get('path'), str):
            raise HttpError(502, f'{label} did not say where it put the file.')
        return {'ok': True, 'machine': name, 'path': r['path'], 'name': r.get('name') or '', 'size': len(data)}

    def _refresh_soon(self, name, delay=1.5):
        def run():
            try:
                self.fleet.poll_one(name)
            except Exception:
                log('poll failed: ' + traceback.format_exc(limit=1))
        t = threading.Timer(delay, run)
        t.daemon = True  # never what keeps a stopping server alive
        t.start()

    def usage(self, account=None):
        """GET /api/usage: the fleet's plan numbers and, under `top`, the chats that used the most this week, of one
        Claude Code account (the default one unless asked: ?account=<id>)."""
        acct = self.feat.account_arg(account)
        u = self.fleet.usage(account=acct) if acct != fleet_mod.ACCOUNT_DEFAULT else self.fleet.usage()
        if not hasattr(self.fleet, 'spend_view'):
            return u
        try:
            u['top'] = self.top_chats(acct if len(self.fleet.account_ids()) > 1 else None)
        except Exception:
            log('top chats failed: ' + traceback.format_exc())
        return u

    def top_chats(self, account=None):
        """The week's biggest chats as the apps can show them (fleet.top_chats): by thread, with the name and the
        machine of the chat the apps list for it. account: that account's chats only."""
        view = self.fleet.spend_view(account) if account else self.fleet.spend_view()
        if not view['reports']:
            return fleet_mod.top_chats(view)
        hide = self.feat.started.hider()  # a chat the lists leave out is not named here; the week's total still has it
        reports = {}
        for name, r in view['reports'].items():
            chats = [c for c in r['chats'] if not hide(f'{name}/{c["sid"]}')]
            reports[name] = dict(r, chats=chats, n=r['n'] - (len(r['chats']) - len(chats)))
        view = dict(view, reports=reports)
        snap = self.sessions()
        listed = {f'{m["name"]}/{s.get("sid")}': s for m in snap['machines'] for s in m['sessions']}
        chats, _, roots, _ = self.feat.threads.graph()
        return fleet_mod.top_chats(view, listed, chats, roots, {m['name']: m.get('label') for m in snap['machines']},
                                   sent=lambda k: bool(self.feat.dispatch.origin(k)))

    def sessions(self, all=False):
        """GET /api/sessions: every computer and its chats. Each chat says who started it (started_by: "you" or
        "claude"). Chats Claude started are left out, with everything counted from them, unless the setting "Show
        all chats" is on (prefs show_all_chats) or the caller asks for all (?all=1, for a chat opened by its link).
        One that waits at a prompt only the person can answer stays in either way."""
        snap = self.fleet.snapshot()
        names, chrome = self.names(), self.chrome_machines()
        known = set()
        for m in snap['machines']:
            for s in m['sessions']:
                s['held'] = self.guard.held(m['name'], s['sid'])
            for s in m['sessions'] + (m.get('replaced') or []):
                k = f'{m["name"]}/{s.get("sid")}'
                n = names.get(k)
                if n and s.get('title') == n:
                    known.add(k)  # the machine has it: from here its own list says the name
                elif n:
                    s['title'] = n
                    self._deliver_name(m, k, n)
                s['chrome_machine'] = chrome.get(k)
        if known:
            self.forget_names(known)
        self._apply_overlay(snap)
        prefs = self.prefs()
        try:  # first: what is hidden is in nothing that follows (the counts, the top line, the cleanup card)
            self.feat.started.apply(snap, show=all or prefs['show_all_chats'])
        except Exception:
            log('started failed: ' + traceback.format_exc())
        snap['summary'] = self.fleet.summary()
        snap['summary']['note'] = self.note(snap['machines'], snap['summary'])
        if self.addresses:
            snap['summary']['addresses'] = self.addresses.get()
        snap['v'] = self.version
        snap['prefs'] = dict({'chrome_machine': prefs.get('chrome_machine'), 'appearance': prefs['appearance'],
                              'summary_model': prefs['summary_model'], 'auto_stop_h': prefs['auto_stop_h'],
                              'cmd_stop_h': prefs['cmd_stop_h'], 'show_claude_procs': prefs['show_claude_procs'],
                              'show_all_chats': prefs['show_all_chats'], 'compact_at': prefs['compact_at']},
                             **options_mod.clean(prefs))
        return self.feat.decorate(snap)

    def note(self, machines, summary):
        """The status line under the plan gauges (notes.py)."""
        try:
            self.feat.dispatch.mark(machines)  # a task a chat sent waits for the person only at a prompt
            return notes_mod.pick(machines, summary, self.clock(), self.guard.held)
        except Exception:
            log('note failed: ' + traceback.format_exc(limit=2))
            return None

    def summary(self):
        snap = self.fleet.snapshot()
        self._apply_overlay(snap)
        try:
            self.feat.started.apply(snap)  # the top line never names a chat the lists leave out
        except Exception:
            log('started failed: ' + traceback.format_exc())
        sm = self.fleet.summary()
        sm['note'] = self.note(snap['machines'], sm)
        if self.addresses:
            sm['addresses'] = self.addresses.get()
        return sm

    # ---- flags of a running session, and relaunching it with others
    def _session(self, name, sid):
        m = next((m for m in self.fleet.snapshot()['machines'] if m['name'] == name), None)
        s = next((s for s in (m or {}).get('sessions') or [] if s.get('sid') == sid), None)
        if s is None:
            raise HttpError(404, "That chat isn't on the list anymore.")
        return m, s

    # ---- the desktop app's "Restart to update": the newest build on the download page
    LATEST_FOR = 300  # seconds a look at the download page is kept

    def app_latest(self, host=''):
        """GET /api/app: {latest, base, feed: {manifest, sig}, page, source}. The builds come from the newest GitHub
        release (releases.py), or from the download page that <config>/downloads.json names ({"url":
        "http://host:port/app"}, which publish.sh writes for a private page). `feed` is latest.json as text, byte
        for byte, with latest.json.sig: the app checks that signature itself, so this server is only a messenger
        and can't change what is offered. `base` is where the app downloads from: the page itself, or this server
        (GET /api/app/files/<file>) for GitHub, since the app has no TLS. `latest` is the parsed copy older apps
        read. When the look fails, `error` says why and nothing is offered. The app never installs on its own."""
        now = time.time()
        c = getattr(self, '_latest', None)
        if not (c and now - c[0] < self.LATEST_FOR):
            c = (now, self._look_for_builds())
            self._latest = c
        out = dict(c[1])
        if out.pop('via_server', False):
            out['base'] = releases_mod.base_for(host)
        return out

    def _look_for_builds(self):
        try:
            url = json.loads((self.cfg_dir / 'downloads.json').read_text(encoding='utf-8')).get('url')
        except (OSError, ValueError, AttributeError):
            url = None
        if isinstance(url, str) and re.fullmatch(r'https?://[A-Za-z0-9.:\-]+(?:/[A-Za-z0-9._\-/]*)?', url):
            base = url.rstrip('/')
            try:
                with urlopen(base + '/latest.json', timeout=5) as r:
                    text = r.read(200_000).decode('utf-8')
                d = json.loads(text)
                try:
                    with urlopen(base + '/latest.json.sig', timeout=5) as r:
                        sig = r.read(1000).decode('ascii').strip() or None
                except Exception:  # an unsigned page: the app shows nothing
                    sig = None
                return {'ok': True, 'latest': d if isinstance(d, dict) else None, 'base': base, 'set_up': True,
                        'feed': {'manifest': text, 'sig': sig}, 'page': base + '/', 'source': 'page'}
            except Exception as e:  # the page being down never breaks anything else
                return {'ok': True, 'latest': None, 'base': base, 'set_up': True, 'source': 'page',
                        'error': f"The download page didn't answer ({str(e)[:160]})."}
        repo = releases_mod.repo()
        if not repo:
            return {'ok': True, 'latest': None, 'set_up': False}
        try:
            rel = releases_mod.latest(repo)
        except Exception as e:
            return {'ok': True, 'latest': None, 'set_up': True, 'source': 'github', 'page': releases_mod.page(repo),
                    'error': f"GitHub didn't answer ({str(e)[:160]})."}
        self._release = (repo, rel['version'], set(rel['files']))
        return {'ok': True, 'latest': json.loads(rel['manifest']), 'set_up': True, 'source': 'github', 'via_server': True,
                'feed': {'manifest': rel['manifest'], 'sig': rel['sig']}, 'page': releases_mod.page(repo, rel['version'])}

    def app_file(self, name):
        """The GitHub release and version a download comes from, for a file the newest list names; else None."""
        rel = getattr(self, '_release', None)
        if rel is None:
            self.app_latest()
            rel = getattr(self, '_release', None)
        if rel and name in rel[2]:
            return rel[0], rel[1]
        return None

    def flags_view(self, name, sid):
        """GET /api/flags?machine=&sid=: the flags drawer's "Active now" and the header's summary."""
        name = self._machine(name)
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise HttpError(400, 'bad session id')
        m, s = self._session(name, sid)
        return dict(flags_mod.view(s), ok=True, machine=name, sid=sid, label=m.get('label') or name, title=s.get('title'),
                    kind=s.get('kind'), status=s.get('status'),
                    running=s.get('kind') == 'background' and s.get('status') in ('idle', 'busy', 'waiting'))

    def flags_plan(self, body):
        """POST /api/flags {machine, sid, want}: each change, and whether it applies live or needs a relaunch."""
        name, sid = self._machine(body), body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise HttpError(400, 'bad session id')
        _, s = self._session(name, sid)
        try:
            return dict(flags_mod.plan(s, body.get('want'), (self.fleet.state.get(name) or {}).get('root'),
                                       self.ask_mode(name), *self.reported()), ok=True)
        except flags_mod.FlagError as e:
            raise HttpError(400, str(e))

    def ask_mode(self, name):
        """What that machine's Claude Code calls the permission mode that asks every time ("manual", or "default" on
        an older one), from what its agent read in `claude --help`. None when the agent does not say: an older
        Switchboard there, which is never sent the mode by name (it would pass it on unchecked)."""
        st = self.fleet.state.get(name) or {}
        return flags_mod.ask_mode((st.get('models') or {}).get('perms'))

    def asks_note(self, name, flags):
        """What to tell someone who picked "Asks first" for a machine that cannot be told so by name (its Switchboard
        is from before it said which name its Claude Code takes, and it refuses the other one). None otherwise."""
        if not flags_mod.asks_dropped(flags, self.ask_mode(name)):
            return None
        label = self._label(name)
        return (f"{label} can't be told to ask first until Switchboard is updated there, so the chat starts in "
                f"{label}'s own default mode.")

    def settings_ok(self, name, flags):
        """Fast mode and an output style go to the machine as Switchboard's own names (flags.SETTINGS), which only an
        agent with the feature "settings_flags" turns into Claude Code's --settings."""
        if flags_mod.settings_in(flags) and 'settings_flags' not in ((self.fleet.state.get(name) or {}).get('features') or []):
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to set fast mode or an output style from here.')

    def relaunch(self, body):
        """POST /api/relaunch {machine, sid, flags, other, model, effort, when: "idle"|"now"}: the chat restarts with
        exactly these flags and carries on where it left off (claude --bg --resume <sid> <flags>, in the chat's own
        folder; Claude Code gives it a new id). Mid-reply, it waits for Claude to finish ("idle") or goes now ("now",
        only when the user said so); with neither it answers need "busy" so the client can ask."""
        name, sid = self._machine(body), body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise HttpError(400, 'bad session id')
        try:
            f = flags_mod.parse(body.get('flags') or [], body.get('other') or '', *self.reported())
        except flags_mod.FlagError as e:
            raise HttpError(400, str(e))
        model = body.get('model') or f.get('model')
        effort = body.get('effort') or f.get('effort')
        if not isinstance(effort, (str, type(None))) or not self.model_ok(model, self._chat_account(name, sid)) or \
                (not self.effort_ok(effort) and effort != 'ultracode'):
            raise HttpError(400, 'unknown model or effort')
        m, s = self._session(name, sid)
        label = m.get('label') or name
        if 'relaunch' not in ((self.fleet.state.get(name) or {}).get('features') or []):  # an older agent would just resume
            raise HttpError(409, f'Update Switchboard on {label} to relaunch with new flags.')
        self.settings_ok(name, f['flags'])
        # "Asks first" under the name that machine's Claude Code takes; a worktree is made once, at the start, and
        # the relaunch already runs inside it (an older app sends the flag back with the rest)
        note = self.asks_note(name, f['flags'])
        f['flags'] = [x for x in flags_mod.fit_perm(f['flags'], self.ask_mode(name)) if x[0] not in flags_mod.START_ONLY]
        computer = body.get('computer') if isinstance(body.get('computer'), bool) else None
        if computer is not None:  # computer use for its folder, on or off, set before it starts
            if 'computer_use' not in ((self.fleet.state.get(name) or {}).get('features') or []):
                raise HttpError(409, f'Update Switchboard on {label} to turn computer use on or off from here.')
            cu = (self.feat.auto.detected(name) or {}).get('computer_use') or {}
            if computer and cu.get('supported') is False:
                raise HttpError(400, cu.get('why') or f'Computer use is not available on {label}.')
        if s.get('kind') == 'interactive' and s.get('status') not in (None, 'stopped'):
            if computer is not None:  # the folder changes now; the command below starts the chat again with it
                self._call(name, {'verb': 'computer_use', 'sid': sid, 'on': computer}, timeout=20)
            # Switchboard does not own that terminal: it says what to run there instead
            # run in the chat's own folder, so an extra folder goes in as its full path, quoted for that machine's shell
            win = (self.fleet.machines.get(name) or {}).get('os') == 'windows'
            words = ['claude', '--resume', sid] + (['--model', flags_mod.quote(model, win)] if model else []) \
                + (['--effort', effort] if effort else [])
            extra = flags_mod.command_line(f['flags'] + ([['--chrome']] if f['chrome'] else []),
                                           (self.fleet.state.get(name) or {}).get('root'), win)
            cmd = ' '.join(words + ([extra] if extra else []))
            return {'ok': False, 'need': 'terminal', 'command': cmd,
                    'error': f'This chat is open in a terminal on {label}. Exit Claude there (type /exit), then run this in the same folder.'}
        when = body.get('when')
        need = self.busy_need(name, sid, when, 'Relaunch when they finish, or now, which stops them.')
        if need:
            return need
        req = {'verb': 'resume', 'sid': sid, 'relaunch': True, 'flags': f['flags'] + ([['--chrome']] if f['chrome'] else []),
               'model': model, 'effort': effort}
        if computer is not None:
            req['computer'] = computer
        r = self._submit('relaunch', name, {'req': req, 'wait_idle': when == 'idle'}, self._title(name, sid))
        return dict(r, note=note) if note else r

    EDIT_FLAGS = {'perm': '--permission-mode', 'agent': '--agent', 'dirs': '--add-dir', 'chrome': '--chrome',
                  'fast': '--fast-mode', 'style': '--output-style'}

    def relaunch_edit(self, body):
        """POST /api/action {verb: "relaunch", machine, sid, flags: {perm|agent|model|effort|chrome|dirs: [values],
        remove: [keys]}, when?}: the iPhone app sends what changes, not the whole set. The change is applied to what
        the chat was launched with, then it goes through relaunch like everyone else's. Without "when" it waits for the
        chat's own work to end (subagents, commands, a reply), so an older app never cuts anything off."""
        name, sid = self._machine(body), body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise HttpError(400, 'bad session id')
        edit = body.get('flags')
        if not isinstance(edit, dict):
            raise HttpError(400, 'flags must say what changes')
        remove = edit.get('remove') or []
        if not isinstance(remove, list) or not all(isinstance(k, str) for k in remove):
            raise HttpError(400, 'remove must be a list of names')
        keys = set(remove) | {k for k in edit if k != 'remove'}
        known = set(self.EDIT_FLAGS) | {'model', 'effort', 'computer'}
        if keys - known:
            raise HttpError(400, f'{sorted(keys - known)[0][:40]!r} is not a flag the app can change')
        vals = {}
        for k in edit:
            if k == 'remove':
                continue
            v = edit[k]
            if not isinstance(v, list) or not all(isinstance(x, str) for x in v) or (k != 'dirs' and len(v) != 1):
                raise HttpError(400, f'{k}: give one value' if k != 'dirs' else 'dirs: give a list of folders')
            vals[k] = v
        _, s = self._session(name, sid)
        launch = [list(f) for f in ((s.get('launch') or {}).get('flags') or []) if isinstance(f, list) and f]
        now = s.get('now') or {}
        # The phone sends the folders it adds, not the ones the chat already has (it was never told those), so
        # "dirs" adds to the launch's own; only remove: ["dirs"] takes them away.
        touched = {self.EDIT_FLAGS[k] for k in keys if k in self.EDIT_FLAGS and (k != 'dirs' or k in remove)}
        # Switchboard's own (--remote-control), model and effort (sent on their own) and a worktree (made once, at
        # the start) are not carried as flags
        flags = []
        for f in launch:
            n = flags_mod.ALIASES.get(f[0], f[0])
            if n not in flags_mod.START_FLAGS or n in flags_mod.START_ONLY or n in touched:
                continue
            if n == '--permission-mode' and now.get('perm') in flags_mod.PERM_WORD:
                f = [n, now['perm']]  # the mode it runs in now (a Shift+Tab since) wins over the one it started in
            flags.append([n] + f[1:])
        started = [f[0] if len(f) == 1 else f[1] for f in launch
                   if f[0] in ('--permission-mode', '--dangerously-skip-permissions', '--allow-dangerously-skip-permissions')]
        # Skipping every permission check comes along only when the chat was launched so: never from the mode its
        # transcript last had alone.
        bypass_ok = bool({'bypassPermissions', '--dangerously-skip-permissions', '--allow-dangerously-skip-permissions'} & set(started))
        flags = [f for f in flags if f != ['--permission-mode', 'bypassPermissions'] or bypass_ok]
        if 'perm' not in keys and not any(f[0] == '--permission-mode' for f in flags) and now.get('perm') in flags_mod.PERM_WORD \
                and now['perm'] not in flags_mod.ASK_MODES and (now['perm'] != 'bypassPermissions' or bypass_ok):
            # what it runs with now, when the launch did not say. "Asks first" is not said for it: with nothing in
            # its launch, that is the machine's own default (the agent fills the default in for `now`), and the
            # chat goes on in it without a flag.
            flags.append(['--permission-mode', now['perm']])
        if 'chrome' not in keys and now.get('chrome') and not any(f[0] == '--chrome' for f in flags):
            flags.append(['--chrome'])
        for k, flag in self.EDIT_FLAGS.items():
            if k not in vals or k in remove:
                continue
            if k in ('chrome', 'fast'):  # on or off: the flag alone
                if vals[k][0].lower() not in ('', 'off', 'false', '0'):
                    flags.append([flag])
            elif k == 'dirs':
                have = [f[1] for f in flags if f[0] == '--add-dir' and len(f) > 1]
                for d in vals[k]:
                    if d.strip() and d not in have:
                        flags.append(['--add-dir', d])
                        have.append(d)
            elif vals[k][0]:  # "default" (asks first) goes by name too: relaunch writes it the way the machine takes it
                flags.append([flag, vals[k][0]])
        if 'perm' in remove:  # the phone's way back to "Asks first": said by name where the machine can be told
            flags.append(['--permission-mode', 'default'])
        if any(f[0] == '--chrome' for f in flags):  # Chrome on: the flag that kept it off goes
            flags = [f for f in flags if f[0] != '--no-chrome']
        current = {'model': flags_mod.launch_model(s), 'effort': now.get('effort')}  # a pinned model stays pinned
        pick = lambda k: None if k in remove else (vals[k][0] or None) if k in vals else current.get(k)
        out = {'machine': name, 'sid': sid, 'flags': flags, 'model': pick('model'), 'effort': pick('effort'),
               'when': body.get('when') or 'idle'}
        if 'computer' in keys:  # on or off for its folder; untouched, the folder keeps what it has
            out['computer'] = 'computer' not in remove and vals.get('computer', [''])[0].lower() not in ('', 'off', 'false', '0')
        return self.relaunch(out)

    # ---- what a relaunch, stop, move or fresh start would cut off (the agent's busy verb)
    def busy(self, name, sid):
        """{live, subagents, commands, replying, pending, summary} for one chat. A machine without the busy verb
        answers from the list: live means Claude is replying.

        When the machine could not be asked (it did not answer, or its answer made no sense), nobody knows what is
        running there: the answer is live with unknown: True, so whoever asked waits or asks the user, and nothing
        is ever cut off because of a hiccup. A machine that was reached and refused the question is not that: its
        list answers, as it does for one without the verb."""
        asked = 'busy' in ((self.fleet.state.get(name) or {}).get('features') or [])
        try:
            r = self._call(name, {'verb': 'busy', 'sid': sid}, timeout=30)
        except HttpError as e:
            r = None
            # not reached: its last list is no proof either. A machine that answered "no" (it does not know the chat,
            # or the verb) did answer: its list says what there is to say, and nobody waits on it blind.
            asked = e.code == 502
        if isinstance(r, dict) and isinstance(r.get('live'), bool):
            out = {k: [str(x) for x in r.get(k) or []][:20] if isinstance(r.get(k), list) else []
                   for k in ('subagents', 'commands', 'pending', 'lasting')}
            return dict(out, live=r['live'], replying=bool(r.get('replying')), summary=str(r.get('summary') or ''))
        if asked or (self.fleet.state.get(name) or {}).get('agents_ok') is False:  # or its list says nothing of what runs
            return {'live': True, 'unknown': True, 'subagents': [], 'commands': [], 'replying': False, 'pending': [],
                    'summary': f"{self._label(name)} didn't answer, so its subagents or commands may still be running."}
        try:
            _, s = self._session(name, sid)
        except HttpError:
            s = {}
        replying = s.get('status') == 'busy'
        return {'live': replying, 'subagents': [], 'commands': [], 'replying': replying, 'pending': [],
                'summary': 'Claude is still replying.' if replying else ''}

    @staticmethod
    def _only_commands(b):
        """All that runs in the chat is background commands: Claude's turn is over, no subagent, no result on its way."""
        return bool(b.get('commands')) and not (b.get('subagents') or b.get('pending') or b.get('replying') or b.get('unknown'))

    @classmethod
    def _stays_up(cls, b):
        """All that runs in the chat is commands its machine calls long-lived (a dev server, a watcher: running for
        half an hour or more with Claude's turn over). Waiting for those to finish is waiting for ever."""
        return cls._only_commands(b) and len(b.get('lasting') or []) >= len(b['commands'])

    def busy_need(self, name, sid, when, then, lasting_ok=False):
        """None when it can go ahead (nothing running, or the user already picked "when they finish" or "now");
        else the answer that asks: {ok: False, need: 'busy', busy, error}. lasting_ok (Start fresh): commands that
        stay up are not asked about either, since a fresh start waits for nothing of theirs."""
        if when in ('idle', 'now'):
            return None
        b = self.busy(name, sid)
        if not b['live'] or (lasting_ok and self._stays_up(b)):
            return None
        if not (b['subagents'] or b['commands'] or b['pending'] or b.get('unknown')):
            then = BUSY_REPLY.get(then, then)
            if b['summary'].startswith('Codex'):  # a Codex chat's reply (agent/sb.py rpc_codex busy)
                then = then.replace('Claude', 'Codex')
        return {'ok': False, 'need': 'busy', 'busy': b, 'error': f"{b['summary']} {then}".strip()}

    def _wait_idle(self, jid, name, sid, lasting_ok=False):
        """Waits until nothing in the chat would be cut off: no reply, subagent, background command or undelivered
        result. A reply alone is waited on for 15 minutes; subagents and commands for 4 hours. While the machine
        cannot be asked, it keeps waiting (a failed check is never "nothing is running"), for 15 minutes at most.

        lasting_ok (Start fresh, which stops nothing that is still working): a background command that stays up is
        not waited for. It goes ahead when the machine says that is all there is (busy's `lasting`), or when
        commands alone have been all there is for LASTING_WAIT. Before, a chat that had left a dev server running
        waited the whole 4 hours and then failed, while the app showed a step that had not begun.

        Every wait ends, and the job's note says what it waits on and when it stops waiting. A second request for
        the same thing that says "now" ends the wait at once (_submit sets `go`)."""
        start = self.clock()
        only_reply, blind = True, None  # blind: since when the machine has not said what is running
        cmds = None  # since when commands have been all that runs
        while True:
            if self.jobs.get(jid, {}).get('cancel'):  # first: a called-off job never goes ahead
                raise HttpError(409, 'Cancelled. Nothing was changed.')
            if self.jobs.get(jid, {}).get('go'):  # asked for again, this time "now"
                return self._go(jid)
            try:
                self._session(name, sid)
            except HttpError:
                return self._go(jid)
            b = self.busy(name, sid)
            if not b['live'] or (lasting_ok and self._stays_up(b)):
                return self._go(jid)
            if b.get('unknown'):
                blind = self.clock() if blind is None else blind
                if self.clock() - blind > RELAUNCH_WAIT:
                    raise HttpError(409, f"{self._label(name)} hasn't answered for 15 minutes, so nothing changed. "
                                         "Try again when it's back.")
            else:
                only_reply, blind = not (b['subagents'] or b['commands'] or b['pending']), None
                cmds = (self.clock() if cmds is None else cmds) if self._only_commands(b) else None
            if lasting_ok and blind is None and cmds is not None and self.clock() - cmds > LASTING_WAIT:
                return self._go(jid)  # it never ended: a command that stays up
            if self.clock() - start > (RELAUNCH_WAIT if only_reply and blind is None else CHILD_WAIT):
                raise HttpError(409, ('Claude was still replying after 15 minutes' if only_reply else
                                      f"{b['summary'] or 'Its work was still running.'} That was still true after 4 hours")
                                + ", so nothing changed. Try again when it's done, or pick Now.")
            if blind is not None:
                ends = 'It waits up to 15 minutes for an answer.'
            elif only_reply:
                ends = 'It waits up to 15 minutes.'
            elif lasting_ok and cmds is not None:
                ends = 'If that never ends (a dev server, a watcher), it starts anyway after 30 minutes.'
            else:
                ends = 'It waits up to 4 hours.'
            self._set(jid, state='queued', step='waiting', note=f"{b['summary']} {ends}".strip())
            self.sleep(self.poll_every)
            self.fleet.poll_one(name)

    def _go(self, jid):
        """The job stops waiting and goes ahead. Under jobs_lock, so a cancel lands either before this (and the job
        never runs) or after it (and is told it is too late)."""
        with self.jobs_lock:
            j = self.jobs.get(jid, {})
            if j.get('cancel'):
                raise HttpError(409, 'Cancelled. Nothing was changed.')
            j['started'] = True

    # ---- live updates
    def bump(self):
        with self.changed:
            self.version += 1
            self.changed.notify_all()

    def wait_change(self, v, timeout):
        with self.changed:
            self.changed.wait_for(lambda: self.version != v, timeout)
            return self.version

    def _machine_changed(self, name):
        self.bump()
        first = name not in self._answered  # a machine's first answer since the start is not news
        self._answered.add(name)
        self._widget_check(quiet=first)

    def stream_slot(self, on):
        with self.changed:
            if on and self.streams >= STREAM_MAX:
                return False
            self.streams += 1 if on else -1
            return True

    def ping(self, body):
        """A machine's hook or status line: a prompt went in, Claude finished, it asks for permission, the context
        grew. Shown at once (an overlay on the last poll), then the machine is asked to confirm."""
        name, sid, why = body['machine'], body['session_id'], body.get('why')
        if not isinstance(why, str) or why not in PING_WHY or not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise HttpError(400, 'bad ping')
        o = {}
        if why in ('prompt', 'stop'):
            self.guard.moved({'machine': name, 'session_id': sid})  # it went on: nothing is held there any more
        if why == 'prompt':
            o['status'] = 'busy'
        elif why == 'stop':
            o['status'] = 'idle'
        elif why == 'wait' and body.get('kind') == 'permission_prompt':
            o['status'] = 'waiting'
        if why in ('prompt', 'stop') or o.get('status') == 'waiting':
            o['why'] = why  # derive() decides from the ping itself, not only the status it stands for
        ctx = body.get('ctx')
        if why == 'status' and isinstance(ctx, int) and not isinstance(ctx, bool) and 0 < ctx < 10_000_000:
            o['ctx'] = ctx
        exp, ts = body.get('cache_expires_at'), body.get('ts')
        if why == 'status' and all(isinstance(x, (int, float)) and not isinstance(x, bool) and x > 0 for x in (exp, ts)) \
                and 0 < exp - ts < 2 * 3600:
            o['cold_at'] = round(exp + (self.clock() - ts), 3)  # its machine's clock, as of the ping, on ours
        acct = body.get('account')
        if o and isinstance(acct, str) and fleet_mod.ACCOUNT_ID_RE.fullmatch(acct) and acct != fleet_mod.ACCOUNT_DEFAULT:
            o['account'] = acct  # the chat's Claude Code account, before the next poll lists it
        if o:
            with self.overlay_lock:
                if len(self.overlay) > 500:  # nobody is looking (a look clears the old ones): keep it small anyway
                    now = self.clock()
                    for k in [k for k, v in self.overlay.items() if now - v['at'] > OVERLAY_FOR]:
                        del self.overlay[k]
                self.overlay[(name, sid)] = dict(self.overlay.get((name, sid)) or {}, **o, at=self.clock())
            self.bump()
        if why != 'status':  # the status line changes all the time; its numbers need no confirming
            self._poll_soon(name, 0.3)
        return {'ok': True}

    def _apply_overlay(self, snap):
        """Hook pings newer than a machine's last answer, and messages the guard holds, go into each session, and
        derive() (fleet.py) decides its live state again: a ping and a poll never disagree."""
        now = self.clock()
        with self.overlay_lock:
            for k in [k for k, o in self.overlay.items() if now - o['at'] > OVERLAY_FOR]:
                del self.overlay[k]
            ov = dict(self.overlay)
        for m in snap['machines']:
            asked = m.get('asked') or 0
            for s in m['sessions']:
                o = ov.get((m['name'], s.get('sid')))
                if o and o['at'] < asked:  # the machine has answered since: it knows best
                    o = None
                if o and 'ctx' in o:
                    s['ctx'] = o['ctx']
                if o and 'account' in o and not s.get('account'):
                    s['account'] = o['account']
                if o and 'status' in o and s.get('status') in ('idle', 'busy', 'waiting'):
                    s['status'] = o['status']
                s['held'] = self.guard.held(m['name'], s.get('sid'))
                hook = {'why': o.get('why'), 'at': o['at'], 'cold_at': o.get('cold_at')} if o else None
                if hook and s.get('status') not in ('idle', 'busy', 'waiting') and m.get('agents_ok') is not False:
                    hook['why'] = None  # stopped, or closed: a late ping does not bring it back (not one whose
                    # machine could not say what runs: there the ping is all anyone knows)
                s.update(fleet_mod.derive(s, now, m.get('skew') or 0.0, s['held'], hook, m.get('updated')))
                s['stalled'] = s['activity'] == 'stalled'

    def _poll_soon(self, name, delay):
        """Ask a machine for its list once, soon; pings that come together share one ask."""
        with self.overlay_lock:
            if name in self._polls:
                return
            self._polls.add(name)

        def run():
            with self.overlay_lock:
                self._polls.discard(name)
            try:
                self.fleet.poll_one(name)
            except Exception:
                log('poll failed: ' + traceback.format_exc(limit=1))
        t = threading.Timer(delay, run)
        t.daemon = True
        t.start()

    # ---- iPhone widgets: a WidgetKit push when what they show changed
    def widget_tokens(self):
        return self._load_json('widget_tokens.json')

    def _save_json(self, name, d, force=False):
        """force: the user's own save, which may start a file that was lost over again. What the server writes by
        itself never does (durable.Broken, an OSError). The lists of push tokens keep a copy of what was just
        written, not of the file before: a phone that was taken off is in neither."""
        durable.put(self.state_dir / name, json.dumps(d, indent=1), keep_bak=True, force=force, fresh=name in FRESH_BAK,
                    tmp=self.state_dir / f'{name}.{os.getpid()}.{threading.get_ident()}.tmp')

    def _widget_check(self, quiet=False):
        if not self.widget_pusher:
            return
        s = self.fleet.summary()
        pct = lambda v: round(v) if isinstance(v, (int, float)) else None
        key = json.dumps([pct(s.get('five_hour')), pct(s.get('seven_day')), s.get('running'), s.get('cold'), s.get('online'),
                          s.get('sessions'), [(m['name'], m['online'], m['running'], m['cold']) for m in s.get('machine_list') or []]])
        w = self._widget
        with self.widget_lock:
            if w['key'] is None or quiet:  # the first round after a start: the widgets already show this
                w['key'] = w['sent'] = key
                return
            w['key'] = key
            if w['timer'] or w['sent'] == key:  # one on its way sends the newest; or nothing new to send
                return
            wait = max(0.0, w['last'] + WIDGET_EVERY - self.clock())
            w['timer'] = t = threading.Timer(wait, self._widget_send)
        t.daemon = True
        t.start()

    def _widget_send(self):
        w = self._widget
        with self.widget_lock:
            w['timer'] = None
            if w['sent'] == w['key']:  # it changed back while waiting
                return
            w['last'], w['sent'] = self.clock(), w['key']
        try:
            self.widget_pusher()
        except Exception:
            log('widget push failed: ' + traceback.format_exc(limit=1))

    # ---- keys (keys.py): who still connects by address, and whether keys only is safe yet
    def seen_from(self, addr, ua):
        """Called for every request that is answered: remembers the ones that came by address."""
        try:
            self.direct.note(addr, ua)
        except Exception:
            pass  # never in the way of the request itself

    def ready_days(self):
        """The days of quiet "only" waits for: server.json's "keys_ready_days" as it is now (no restart), else 7."""
        cfg = self.server_cfg
        try:
            return keys_mod.read_days(cfg.path) if cfg else keys_mod.READY_DAYS
        except Exception:
            return keys_mod.READY_DAYS

    def asked_here(self, peer):
        """Whether a request's source address is this computer itself: 127.0.0.1, or one of the server's own
        addresses (the app on the home computer may have been given its network address). With keys on this is
        also true of everything through the tunnel, so it says something only while keys are off."""
        a = str(peer or '').split('%')[0].lower()
        a = a[7:] if a.startswith('::ffff:') else a
        cfg = self.server_cfg
        return keys_mod.is_loopback(a) or bool(cfg and _is_ip(a) and a in cfg.hosts)

    def keys_readiness(self, days='', peer=None):
        """GET /api/keys/readiness[?days=N]: keys.readiness, from the machine list, the paired devices the node on
        this computer lists, and the requests seen by address. Two more entries are for the apps: "switch" (this
        server takes POST /api/keys/mode) and "here" (the question came from this computer itself, see asked_here)."""
        days = min(keys_mod.DAYS_MAX, max(keys_mod.DAYS_MIN, int(days))) if str(days).isdigit() else self.ready_days()
        cfg = self.server_cfg
        devices, home, err = None, None, None
        try:
            devices = nodes_mod.devices()['devices']
            home = nodes_mod.node_status().get('machine')
        except OSError as e:
            err = str(e) if devices is None else None  # the list is enough; which computer is home is a refinement
        gone = set(self.fleet.unlinked)  # linked computers the hub no longer lists (nodes.sync): removed, or forgotten
        machines = [{'name': n, 'label': m.get('label') or n,
                     'gone': n in gone and str(m.get('target') or '').startswith(nodes_mod.PREFIX)}
                    for n in list(self.fleet.order) for m in [self.fleet.machines.get(n) or {}]]
        r = keys_mod.readiness(cfg.keys if cfg else keys_mod.OFF, machines, devices, self.direct.view(), self.clock(),
                               days=days, home=home, node_error=err,
                               settings_lost=bool(cfg and cfg.status == durable.BROKEN))
        return dict(r, switch=cfg is not None, here=self.asked_here(peer))

    def keys_device_remove(self, dev):
        """POST /api/keys/devices {"remove": id}: that device's key stops working. When the device is a computer,
        that computer leaves the list as well, the way Settings removes one: the person removed the computer, and
        a row left behind would say "not paired" for good and keep keys only from ever being ready. A computer
        reached over ssh keeps its row (its key was one more way in, and ssh still reaches it), and so does this
        home computer."""
        machine = None
        try:
            row = next((d for d in nodes_mod.devices()['devices'] if d.get('id') == dev), None)
            if row and row.get('kind') == 'computer' and isinstance(row.get('machine'), str):
                machine = row['machine']
            home = nodes_mod.node_status().get('machine') if machine else None
        except OSError:
            home = machine  # which computer is home is not known: nothing is dropped
        r = nodes_mod.device_remove(dev)
        m = self.fleet.machines.get(machine) if machine and machine != home else None
        if m and str(m.get('target') or '').startswith(nodes_mod.PREFIX):
            try:  # the node unlinks it from the hub itself; again here in case that did not go through
                nodes_mod.hub_call('POST', f'/internal/unpair/{machine}', {})
            except OSError:
                pass
            self.fleet.drop_machine(machine)
        return r

    def keys_mode(self, body):
        """POST /api/keys/mode {"keys": "off"|"both"|"only", "force": false}: writes the mode into server.json and
        restarts every part, the way Settings > Server restarts (serverctl.restart). The node on this computer sees
        the change by itself within seconds. "only" is refused until the readiness report says ready, unless
        "force" is true. Nothing is written when this server cannot restart itself: the answer then names the
        command to run on the home computer."""
        want, cfg = body.get('keys'), self.server_cfg
        if not isinstance(want, str) or want not in keys_mod.MODES or cfg is None:
            raise HttpError(400, 'Say how computers connect: "off", "both" or "only".')
        if want == cfg.keys and keys_mod.read_mode(cfg.path) == want:
            return {'ok': True, 'keys': want, 'restarting': False}
        stuck = serverctl.stuck()
        if stuck:  # one message: nothing changed, why, and what to run instead (serverctl.why_not is about updating)
            said, command = keys_mod.by_hand(stuck, want, cfg.path, Path(__file__).resolve().parent)
            raise HttpError(409, said, {'command': command} if command else None)
        if want == keys_mod.ONLY and body.get('force') is not True:
            r = self.keys_readiness()
            if not r['ready']:
                raise HttpError(409, 'Not yet: switching to keys only now would cut something off. '
                                + r['blockers'][0]['text'], {'blockers': r['blockers']})
        if want != keys_mod.OFF and cfg.keys == keys_mod.OFF:
            try:  # with keys off the node says so (that is an answer); nothing listening is no node at all
                nodes_mod.node_status()
            except OSError as e:
                if 'not reachable' in str(e):
                    raise HttpError(409, 'Keys need switchboard-node on this home computer, and it is not running here. '
                                         'Link this computer to its own server first: switchboard link',
                                    {'command': 'switchboard link'})
        try:
            keys_mod.set_mode(cfg.path, want)
            log(f'keys: set to "{want}" (it was "{cfg.keys}"); restarting')
            if want == keys_mod.ONLY:
                unannounce()  # nothing on the network should still say this server is here while it restarts
            serverctl.restart()
        except (RuntimeError, PermissionError) as e:
            raise HttpError(409, str(e))
        except OSError as e:
            raise HttpError(500, f"The server couldn't change that ({e}).")
        return {'ok': True, 'keys': want, 'restarting': True}

    def shutdown(self):
        """The server is stopping (main): what is only in memory is written. Today that is when each kind of client
        last asked by address, which is otherwise written every ten minutes at most."""
        try:
            self.direct.flush()
        except Exception:
            pass
        unannounce()

    # ---- machines (Settings): one list in fleet.json, the same one Add a machine writes to
    def host_ok(self, host):
        h = (host or '').strip().lower()
        if h.startswith('['):
            h = h[1:h.index(']')] if ']' in h else h[1:]
        elif h.count(':') == 1:
            h = h.split(':')[0]
        return self.server_cfg.host_ok(h) if self.server_cfg else h in LOCAL_HOSTS

    def peer_ok(self, addr):
        """Whether a request from this address is answered at all (peer_ok, and server.json's "peers")."""
        if self.server_cfg.peer_ok(addr) if self.server_cfg else peer_ok(addr):
            return True
        with self._peer_lock:
            now, self._peer_more = self.clock(), self._peer_more + 1
            if now - self._peer_said >= PEER_LOG_EVERY:
                more = f' ({self._peer_more - 1} more since the last line)' if self._peer_more > 1 else ''
                log(f'refused a request from {addr}: not an address on your own network{more}. '
                    'To let it in, add it to "peers" in server.json and restart.')
                self._peer_said, self._peer_more = now, 0
        return False

    def stores(self):
        """The server's own files that could not be read since it started (durable.status), and the library's list
        when that was lost: what GET /api/server tells the apps."""
        out = durable.status()
        lib = getattr(getattr(self, 'feat', None), 'library', None)
        if getattr(lib, 'broken', False) and not any(r['file'] == 'library.json' for r in out):
            # put aside by an earlier start of the server, so this start found no file to mark
            out.append({'file': 'library.json', 'status': durable.BROKEN, 'at': None, 'kept': 'library.json.bad', 'replaced': False})
        return out

    def _fleet_saved(self, machines):
        try:  # by_user: a change made in Settings, not something a machine reported
            self.fleet_cfg.save(machines, force=getattr(self.fleet, 'by_user', True))
            self.fleet.closed = False
        except OSError as e:
            log(f'could not save the machine list: {e}')
        try:
            self.terms.write_machines()
        except (OSError, AttributeError) as e:
            log(f'could not write machines.json for the hub: {e}')
        self.bump()

    def machines_view(self):
        snap = {m['name']: m for m in self.fleet.snapshot()['machines']}
        out = []
        for m in self.fleet.config():
            s = snap.get(m['name']) or {}
            linked = m['target'].startswith(nodes_mod.PREFIX)
            out.append({'name': m['name'], 'label': m['label'], 'os': m.get('os') or '', 'form': m.get('form'),
                        'icon': fleet_mod.icon_of(m), 'via': 'link' if linked else 'ssh', 'target': None if linked else m['target'],
                        'root': m.get('root'), 'online': s.get('online'), 'root_shown': self._root_shown(m, s),
                        'roam': m.get('roam') is not False,
                        'needs_root': not m.get('root') and s.get('root_set') is False, 'root_suggest': s.get('root_suggest'),
                        'versions': s.get('versions'), 'features': s.get('features') or [], 'updated': s.get('updated'),
                        'compact': s.get('compact'),  # its own compact window, as its Claude Code settings hold it
                        'auto': self.feat.auto.settings().get(m['name'], {}).get('on', False), 'can': self.feat.auto.view(m['name'])['can']})
        return {'ok': True, 'machines': out, 'max': fleet_mod.MACHINES_MAX}

    @staticmethod
    def _root_shown(m, s):
        """The Claude folder as Settings shows it: the one picked, else the one the machine uses."""
        r = m.get('root') or s.get('root')
        return r if r else None

    def machine_extra(self, name, what, query):
        """GET /api/machines/<name>/<what>: Settings' live views of one machine. folders: the folders under its home
        folder, to pick the Claude folder from (?path=). mcp: its MCP servers, nothing secret. caps: what it can do."""
        name = self._machine(name)
        feats = self.fleet.state.get(name, {}).get('features') or []
        if what == 'caps':
            return self.feat.auto.view(name, fetch=self.fleet.state.get(name, {}).get('online') is True)
        verb = {'folders': 'root_dirs', 'mcp': 'mcp'}[what]
        if verb not in feats:
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to see this here.')
        req = {'verb': verb}
        if what == 'folders':
            req['path'] = ((query or {}).get('path') or [''])[0]
        return self._call(name, req, timeout=20)

    def machines_post(self, body):
        """Settings: rename, reorder, remove, set a machine's folder, or add one reached over ssh."""
        op = body.get('op')
        try:
            if op == 'rename':
                self.fleet.rename(self._machine(body), body.get('label'))
            elif op == 'root':
                self.fleet.set_root(self._machine(body), body.get('root'))
            elif op == 'roam':  # chats may start anywhere in the machine's home folder, or only in its Claude folder
                self.fleet.set_roam(self._machine(body), body.get('roam'))
            elif op == 'caps':  # Auto: on or off, tools to leave out, the user's own lines
                name = self._machine(body)
                self.feat.auto.set_setting(name, body)
                self.bump()
            elif op == 'order':
                self.fleet.reorder(body.get('names'))
            elif op == 'remove':
                name = self._machine(body)
                if self.fleet.machines[name]['target'].startswith(nodes_mod.PREFIX):
                    try:  # a linked machine is unpaired too, or the hub would bring it back
                        nodes_mod.hub_call('POST', f'/internal/unpair/{name}', {})
                    except OSError as e:
                        if 'No linked machine' not in str(e):  # the hub has forgotten it already: nothing to unlink
                            raise HttpError(502, f"The hub couldn't unlink it ({e}).")
                self.fleet.drop_machine(name)
            elif op == 'add':
                name, target = body.get('name'), body.get('target')
                if not isinstance(name, str) or not fleet_mod.NAME_RE.fullmatch(name or ''):
                    raise HttpError(400, 'An id has to be 1 to 32 lowercase letters or digits.')
                if name in self.fleet.machines:
                    raise HttpError(409, "There's already a computer with that id.")
                if not fleet_mod.valid_target(target) or target.startswith(nodes_mod.PREFIX):
                    raise HttpError(400, "The address is user@host, like you'd type after ssh.")
                self.fleet.add_machine({'name': name, 'label': body.get('label') or name, 'target': target, 'os': body.get('os') or ''})
                self._poll_soon(name, 0.2)
            else:
                raise HttpError(400, 'unknown change')
        except fleet_mod.FleetError as e:
            raise HttpError(400, str(e))
        return self.machines_view()

    # ---- names given in Switchboard, and the New sheet's settings
    def names(self):
        return self._load_json('names.json')

    def set_name(self, key, name):
        """A name given in Switchboard, or '' to clear it. Kept here until the machine's own list says it, so every
        app shows it at once even while the machine is slow or offline."""
        with self._names_lock:
            d = self.names()
            if name:
                d[key] = name
            else:
                d.pop(key, None)
            self._save_json('names.json', d, force=True)
            now = time.time()
            if len(self._name_tries) > 500:  # tries for names long since delivered
                self._name_tries = {k: t for k, t in self._name_tries.items() if now - t < 3600}
            self._name_tries[key] = now
        self.bump()

    def forget_names(self, keys):
        with self._names_lock:
            d = self.names()
            if any(k in d for k in keys):
                self._save_json('names.json', {k: v for k, v in d.items() if k not in keys})

    def _deliver_name(self, m, key, name):
        """The machine was offline when the chat was renamed: tell it again, at most once a minute."""
        if not m.get('online') or time.time() - self._name_tries.get(key, 0) < 60:
            return
        self._name_tries[key] = time.time()
        sid = key.split('/', 1)[1]

        def go():
            try:
                self._call(m['name'], {'verb': 'rename', 'sid': sid, 'name': name}, timeout=20)
                self._refresh_soon(m['name'], 0.5)
            except Exception as e:
                log(f'rename on {m["name"]}: {e}')
        threading.Thread(target=go, daemon=True).start()

    # ---- each chat's own Chrome machine: where its Chrome work goes (Auto, Start fresh, Continue), never one for all
    def chrome_machines(self):
        """{"<machine>/<sid>": "<chrome machine>"} for the chats that picked one."""
        return self._load_json('chrome.json')

    def chrome_for(self, name, sid):
        return self.chrome_machines().get(f'{name}/{sid}') if name and sid else None

    def set_chrome_for(self, name, sid, chrome):
        """A chat's Chrome machine, or None to clear it. Only known machines; the newest 2000 chats are kept."""
        if chrome not in (None, '') and (not isinstance(chrome, str) or chrome not in self.fleet.machines):
            raise HttpError(400, 'unknown machine')
        with self.chrome_lock:
            d = self.chrome_machines()
            d.pop(f'{name}/{sid}', None)
            if chrome:
                d[f'{name}/{sid}'] = chrome
            self._save_json('chrome.json', dict(list(d.items())[-2000:]), force=True)
        self.bump()

    def _prefs_raw(self):
        return self._load_json('prefs.json')

    def prefs(self):
        d = self._prefs_raw()
        return dict({'chrome_machine': d.get('chrome_machine'), 'last': d.get('last'), 'presets': d.get('presets') or [],
                     'appearance': appearance(d.get('appearance')),
                     'summary_model': d.get('summary_model') if d.get('summary_model') in SUMMARY_MODELS else 'opus',
                     'migrations': [m for m in d.get('migrations') or [] if isinstance(m, str)],
                     'auto_stop_h': features_mod.auto_hours(d.get('auto_stop_h')),
                     'cmd_stop_h': features_mod.cmd_hours(d.get('cmd_stop_h')),
                     'show_claude_procs': d.get('show_claude_procs') is True,
                     'show_all_chats': d.get('show_all_chats') is True,  # also the chats Claude started (features.Started)
                     'notify': options_mod.notify_clean(d.get('notify')),
                     'compact_at': options_mod.compact_at(d.get('compact_at'))}, **options_mod.clean(d))

    def options(self):
        """The opt-in settings (options.py): {key: bool}."""
        return options_mod.clean(self._prefs_raw())

    def _had_state(self):
        """Whether this server ran before: a machine list, or anything in its state folder."""
        try:
            if (self.cfg_dir / 'fleet.json').exists():
                return True
            return any(not p.is_dir() or any(p.iterdir()) for p in self.state_dir.iterdir())
        except OSError:
            return False

    def _migrate_options(self, had_state):
        """Once: the opt-in settings start off on a new server, and on for one that was already running, so an
        existing install keeps working as before. Recorded in prefs.json so it never runs again."""
        path = self.state_dir / 'prefs.json'
        raw, status = durable.load(path, {}, dict, keep=True)
        if status in (durable.BROKEN, durable.RECOVERED):
            log('prefs.json could not be read: ' + ('its last good copy is in use' if status == durable.RECOVERED else
                'it has no good copy, so every setting is at its default and the opt-in settings are off until you save Settings again'))
        if status == durable.BROKEN:
            return  # a file that was lost says nothing about what was on: nothing is turned on, nothing written
        d = self.prefs()
        opts, done, ran = options_mod.migrate(d, had_state)
        if not ran:
            return
        d.update(opts, migrations=done)
        self._save_json('prefs.json', dict(raw, **d))
        log('options: ' + ('this server ran before this change, so every opt-in setting stays on' if had_state
                           else 'a new server: every opt-in setting starts off'))

    def model_ok(self, m, account=None):
        """No model (the machine's default), an alias or a full model id, or any model a machine's Claude Code
        reports (its help, its model catalog, availableModels: flags.model_ok, models.py), so a model or family that
        ships later is taken with no change here. On an endpoint account (Silk Compute), also a model its API lists."""
        snap = self.fleet.snapshot()['machines']
        more = models_mod.reported_names(snap) + (models_mod.account_ids(snap, account) if account else [])
        return m is None or flags_mod.model_ok(m, more)

    def effort_ok(self, e):
        """No effort, a known level, or a level a machine's Claude Code catalog names for a model."""
        return e in EFFORTS or (isinstance(e, str) and e in models_mod.reported_efforts(self.fleet.snapshot()['machines']))

    def reported(self):
        """(model names, effort levels) the machines' Claude Code reports, for flags.parse and flags.plan."""
        snap = self.fleet.snapshot()['machines']
        return models_mod.reported_names(snap), models_mod.reported_efforts(snap)

    def flag_set(self, d):
        """A New sheet setup (the last one used, or a preset), checked: model, effort, mode, flags, Other flags."""
        if not isinstance(d, dict):
            raise HttpError(400, 'a setup is an object')
        out = {'model': d.get('model') or None, 'effort': d.get('effort') or None, 'mode': d.get('mode') or 'normal',
               'flags': d.get('flags') or [], 'other': d.get('other') or ''}
        if not all(isinstance(out[k], (str, type(None))) for k in ('model', 'effort', 'mode')):
            raise HttpError(400, 'unknown model, effort or mode')
        acct = d.get('account')  # a setup on an endpoint account (Silk Compute) may name one of its models
        if isinstance(acct, str) and fleet_mod.ACCOUNT_ID_RE.fullmatch(acct) and acct != fleet_mod.ACCOUNT_DEFAULT:
            out['account'] = acct
        if not self.model_ok(out['model'], out.get('account')) or not self.effort_ok(out['effort']) or out['mode'] not in MODES:
            raise HttpError(400, 'unknown model, effort or mode')
        try:
            flags_mod.parse(out['flags'], out['other'], *self.reported())
        except flags_mod.FlagError as e:
            raise HttpError(400, str(e))
        return out

    def set_prefs(self, body):
        with self.prefs_lock:  # two devices saving at once: each change lands on top of the other, none is lost
            return self._set_prefs(body)

    def _set_prefs(self, body):
        raw, lost = self._prefs_raw(), durable.broken(self.state_dir / 'prefs.json')
        d = self.prefs()
        if lost:  # saved by hand now: never "an older install"
            d['migrations'] = d['migrations'] + [m for m in options_mod.MIGRATIONS if m not in d['migrations']]
        if 'chrome_machine' in body:
            v = body['chrome_machine']
            if v not in (None, '') and (not isinstance(v, str) or v not in self.fleet.machines):
                raise HttpError(400, 'unknown machine')
            d['chrome_machine'] = v or None
        if 'presets' in body:
            ps = body['presets']
            if not isinstance(ps, list) or len(ps) > PRESETS_MAX:
                raise HttpError(400, f'at most {PRESETS_MAX} presets')
            out = []
            for p in ps:
                if not isinstance(p, dict) or not isinstance(p.get('name'), str) or not NAME_RE.fullmatch(p['name'].strip() or '-'):
                    raise HttpError(400, 'a preset needs a short name')
                out.append(dict(self.flag_set(p), name=p['name'].strip()))
            d['presets'] = out
        if 'last' in body:
            d['last'] = self.flag_set(body['last']) if body['last'] else None
        if 'appearance' in body:  # Light, Dark or System, and the terminal's look: one setting for every device
            if not isinstance(body['appearance'], dict):
                raise HttpError(400, 'appearance is an object')
            d['appearance'] = appearance(body['appearance'], d.get('appearance'))
        if 'summary_model' in body:  # who writes Start fresh summaries: Opus (the default) or Sonnet
            if body['summary_model'] not in SUMMARY_MODELS:
                raise HttpError(400, 'the summary model is opus or sonnet')
            d['summary_model'] = body['summary_model']
        if 'auto_stop_h' in body:  # Stop idle chats: after this many hours left alone, or 0 for never
            v = body['auto_stop_h']
            if isinstance(v, bool) or not isinstance(v, (int, float)) or not (v == 0 or features_mod.AUTO_MIN_H <= v <= features_mod.AUTO_MAX_H):
                raise HttpError(400, f'auto_stop_h is 0 (never) or {features_mod.AUTO_MIN_H} to {features_mod.AUTO_MAX_H} hours')
            d['auto_stop_h'] = v
        if 'cmd_stop_h' in body:  # a chat held only by a leftover command: stopped after this many hours, or 0 for never
            v = body['cmd_stop_h']
            if isinstance(v, bool) or not isinstance(v, (int, float)) or not (v == 0 or features_mod.CMD_MIN_H <= v <= features_mod.CMD_MAX_H):
                raise HttpError(400, f'cmd_stop_h is 0 (never) or {features_mod.CMD_MIN_H} to {features_mod.CMD_MAX_H} hours')
            d['cmd_stop_h'] = v
        if 'show_claude_procs' in body:  # Show sessions started by Claude: leftover helpers are listed in the card too
            if not isinstance(body['show_claude_procs'], bool):
                raise HttpError(400, 'show_claude_procs is true or false')
            d['show_claude_procs'] = body['show_claude_procs']
        if 'show_all_chats' in body:  # Show all chats: the lists include the chats Claude started
            if not isinstance(body['show_all_chats'], bool):
                raise HttpError(400, 'show_all_chats is true or false')
            d['show_all_chats'] = body['show_all_chats']
        if 'notify' in body:  # {kind: bool} for the kinds given; the others stay as they were
            n = body['notify']
            if not isinstance(n, dict) or any(k not in options_mod.NOTIFY_KEYS or not isinstance(v, bool) for k, v in n.items()):
                raise HttpError(400, 'notify is {kind: true or false} for ' + ', '.join(options_mod.NOTIFY_KEYS))
            d['notify'] = dict(d['notify'], **n)
        if 'compact_at' in body:  # Compact long chats at: tokens, in the range Claude Code takes
            try:
                d['compact_at'] = options_mod.compact_check(body['compact_at'])
            except ValueError as e:
                raise HttpError(400, str(e))
        for k in options_mod.KEYS:  # the opt-in settings: each one true or false
            if k in body:
                if not isinstance(body[k], bool):
                    raise HttpError(400, f'{k} is true or false')
                d[k] = body[k]
        self._save_json('prefs.json', dict(raw, **d), force=True)  # keys this server does not know stay in the file
        self.fleet.summary_model = d['summary_model']
        self.fleet.options = options_mod.clean(d)
        self.fleet.compact_at = d['compact_at']
        self.bump()
        return dict(d, ok=True)

    def _remember(self, body):
        """The New sheet opens with the setup used last."""
        try:
            last = self.flag_set({k: body.get(k) for k in ('model', 'effort', 'mode', 'flags', 'other', 'account')})
            with self.prefs_lock:
                d = self.prefs()
                d['last'] = last
                self._save_json('prefs.json', dict(self._prefs_raw(), **d))
        except durable.Broken:
            pass  # prefs.json was lost: only a save in Settings starts it again
        except Exception:
            log('could not remember the setup: ' + traceback.format_exc(limit=1))

    # ---- server-side jobs: the request is taken at once and finished here, so the app can be closed right away.
    # The machine is reached with retries, the launch is watched to the end, and a push says how it went.
    def _jobs_save(self):  # caller holds jobs_lock
        now = self.clock()
        for jid in [k for k, j in self.jobs.items() if j.get('finished') and now - j['finished'] > JOB_KEEP]:
            del self.jobs[jid]
        try:
            # force: the list is the server's own record, and one that was lost starts over (_recover_jobs). No
            # copy is kept beside it: a copy is a step behind, and a launch that has since reached its machine
            # would be reported as one that never did.
            durable.put(self.state_dir / 'jobs.json', json.dumps(self.jobs, indent=1),
                        tmp=self.state_dir / f'jobs.{os.getpid()}.tmp', force=True)
        except OSError:
            log('could not save jobs: ' + traceback.format_exc())

    def _set(self, jid, **kw):
        with self.jobs_lock:
            j = self.jobs[jid]
            moved = j.get('live') and any(j.get(k) != kw[k] for k in ('step', 'note', 'state') if k in kw)
            j.update(kw)
            self._jobs_save()
        if moved:
            threading.Thread(target=self._live, args=(jid,), daemon=True).start()

    LIVE_STEPS = {'sent': (0.1, 'Sending'), 'retrying': (0.1, 'Trying to reach the computer'), 'waiting': (0.15, None),
                  'choosing': (0.15, 'Picking a computer'), 'queued': (0.3, 'Queued on the computer'),
                  'handoff': (0.4, 'Writing the handoff'), 'gather': (0.2, "Gathering the thread's chats"),
                  'summary': (0.4, 'Writing the summary, about a minute'), 'starting': (0.65, 'Starting the new chat'),
                  'running': (0.7, 'Starting Claude')}

    def live_state(self, j):
        """A job as the iPhone app's Live Activity draws it (JobActivityAttributes.ContentState)."""
        if j.get('state') == 'done':
            sid = j.get('sid')
            link = f'switchboard://session/{j["machine"]}/{sid}' if sid and SID_RE.fullmatch(sid) else None
            return {'step': j.get('name') or DONE_TITLES[j['kind']].format(where=self._label(j['machine'])), 'progress': 1.0,
                    'done': True, 'failed': False, 'link': link}
        if j.get('state') == 'error':
            return {'step': (j.get('error') or 'Something went wrong.')[:120], 'progress': 1.0, 'done': False, 'failed': True, 'link': None}
        frac, word = self.LIVE_STEPS.get(j.get('step'), (0.2, None))
        return {'step': (word or j.get('note') or 'Waiting for its work to finish')[:120], 'progress': frac, 'done': False,
                'failed': False, 'link': None}

    def _live(self, jid):
        if not self.live_pusher:
            return
        with self.jobs_lock:
            j = dict(self.jobs.get(jid) or {})
        tok = j.get('live')
        if not tok:
            return
        end = j.get('state') in ('done', 'error')
        # The push that ends the activity matters most: missed, the Lock Screen shows "Starting..." for hours. It
        # is tried a few times before the token is let go. live_pusher answers True (the token is gone), 'retry'
        # (Apple was not reached, or said to come back), or anything else (sent).
        for wait in (*LIVE_END_RETRY, None) if end else (None,):
            try:
                got = self.live_pusher(tok, self.live_state(j), end, 4 * 60 if j.get('state') == 'done' else 60)
            except Exception:
                log('live activity push failed: ' + traceback.format_exc(limit=1))
                got = 'retry'
            if got != 'retry' or wait is None:
                break
            self.sleep(wait)
        if (got and got != 'retry') or end:
            with self.jobs_lock:
                if jid in self.jobs and self.jobs[jid].get('live') == tok:
                    self.jobs[jid].pop('live', None)
                    self._jobs_save()

    def refresh(self):
        """Ask every machine now, for Refresh. Each request used to run a whole poll of its own, so eight taps (or
        eight apps) were eight rounds of ssh at once. Now a request waits for a poll that began after it asked:
        the one in flight began before, so those who came during it share one more, and that is all."""
        with self._refresh_cv:
            need = self._refresh_n + 1
            while self._refresh_done < need:
                if not self._refresh_on:
                    break
                self._refresh_cv.wait()
            else:
                return
            self._refresh_on, self._refresh_n = True, self._refresh_n + 1
            mine = self._refresh_n
        try:
            self.fleet.poll()
        finally:
            with self._refresh_cv:
                self._refresh_on, self._refresh_done = False, mine  # also when it failed: nobody waits for ever
                self._refresh_cv.notify_all()

    def _recover_jobs(self):
        """After a restart: keep watching launches already handed to a machine; anything earlier cannot be known."""
        path = self.state_dir / 'jobs.json'
        # A file that is empty or cut short is put aside and the list starts over (durable.load; _jobs_save keeps no
        # copy to go back to). One that is there and will not open is left as it is.
        jobs, status = durable.load(path, {}, dict)
        if status in (durable.RECOVERED, durable.BROKEN):
            log('jobs.json could not be read: the file is kept beside it, and the list of jobs starts over'
                if status == durable.BROKEN else 'jobs.json could not be read: a copy beside it is in use')
        ok = lambda j: (isinstance(j, dict) and j.get('kind') in DONE_TITLES and isinstance(j.get('machine'), str)
                        and isinstance(j.get('plan') or {}, dict))
        if not all(isinstance(k, str) and ok(j) for k, j in jobs.items()):
            # A file edited by hand never stops the server from starting: what can be read is kept, and the file as
            # it was is put aside.
            log(f'jobs.json could not be read in full: kept as {durable.aside(path) or "it was"}')
            jobs = {k: j for k, j in jobs.items() if isinstance(k, str) and ok(j)}
        now, watch = self.clock(), []
        with self.jobs_lock:  # the watchers change these jobs too: they start once all of it is put right and saved
            self.jobs = jobs
            for jid, j in self.jobs.items():
                if j.get('state') in ('done', 'error'):
                    continue
                created = j.get('created') if isinstance(j.get('created'), (int, float)) else 0
                if isinstance(j.get('inner'), str) and now - created < WATCH_FOR:
                    watch.append(jid)
                else:
                    j.update(state='error', finished=now,
                             error='Switchboard restarted before this reached the computer. Check the list, then try again.')
            self._jobs_save()
        for jid in watch:
            threading.Thread(target=self._rewatch, args=(jid,), daemon=True).start()

    def _submit(self, kind, machine, plan, title):
        jid = 's-' + uuid.uuid4().hex[:12]
        now = self.clock()
        req = (plan or {}).get('req') or {}
        with self.jobs_lock:
            if kind in ('resume', 'fresh') and req.get('sid') and not req.get('relaunch'):
                # A second click (or a second device) while the first is still on its way gets the same job, not a copy
                for other, j in self.jobs.items():
                    r = (j.get('plan') or {}).get('req') or {}
                    if (j.get('kind') == kind and j.get('machine') == machine and r.get('sid') == req['sid']
                            and not r.get('relaunch') and bool(r.get('fork')) == bool(req.get('fork'))
                            and j.get('state') not in ('done', 'error') and not j.get('cancel')):
                        if (j.get('plan') or {}).get('wait_idle') and not (plan or {}).get('wait_idle') and not j.get('started'):
                            # The first one waits for the chat's work to end, and this one said "now" (or was not
                            # asked, the work being over): the wait ends here. Before, "now" was handed the waiting
                            # job and went on waiting with it.
                            j['go'] = True
                        return {'ok': True, 'job': other, 'machine': 'server'}
            self.feat.library.plan_tools(kind, machine, plan)  # the tools the chat starts with
            self.jobs[jid] = {'kind': kind, 'machine': machine, 'plan': plan, 'title': title, 'state': 'queued',
                              'step': 'sent', 'created': now, 'watched': now}
            self._jobs_save()
        threading.Thread(target=self._drive, args=(jid,), daemon=True).start()
        return {'ok': True, 'job': jid, 'machine': 'server'}

    def _reach(self, jid, name, req):
        """One machine call; an unreachable machine gets a few more tries before the job gives up. A call that went
        out and got no answer (a timeout, a hub link that dropped mid-call) is never sent again: the machine may have
        queued the launch already, and a second copy is a second chat."""
        for wait in (*self.retry_waits, None):
            try:
                return self._call(name, req)
            except HttpError as e:
                again = req.get('verb') in AGAIN_OK  # asking twice changes nothing there
                if e.code == 502 and (e.maybe_delivered or '(timed out)' in str(e)) and not again:
                    err = HttpError(502, f'{e} It may have gone through anyway: check the list before trying again.')
                    err.maybe_delivered = True
                    raise err
                if e.code != 502 or wait is None:
                    raise
                self._set(jid, step='retrying', note=str(e))
                self.sleep(wait)

    def _watch(self, jid, name, inner, step=None):
        began = self.clock()
        deadline = began + WATCH_FOR
        while True:
            try:
                r = self._call(name, {'verb': 'job', 'id': inner}, timeout=30)
                if r.get('state') in ('done', 'error'):
                    return r
                self._set(jid, state='running' if r.get('state') == 'running' else 'queued',
                          step=step or r.get('step') or r.get('state') or 'queued',
                          **({'note': r['note']} if isinstance(r.get('note'), str) else {}))
            except HttpError as e:
                if e.code != 502:
                    return {'state': 'error', 'error': str(e)}
                # the machine dropped off for a moment; the launch carries on there, so keep watching
            if self.clock() > deadline:
                return {'state': 'error', 'error': f'This is taking too long. Check {self._label(name)} in the list in a minute.'}
            self.sleep(min(self.poll_every, QUICK_POLL) if self.clock() - began < QUICK_FOR else self.poll_every)

    def _drive(self, jid):
        with self.jobs_lock:
            j = json.loads(json.dumps(self.jobs[jid]))
        try:
            if j['machine'] == 'auto':
                j = self.feat.resolve_auto(jid, j)
            plan, name = j['plan'], j['machine']
            if j['kind'] == 'continue':
                name, inner = self._continue_steps(jid, plan)
            elif j['kind'] == 'compact':
                name, inner = self._compact_steps(jid, plan)
            else:
                req = dict(plan['req'])
                if plan.get('wait_idle'):
                    self._wait_idle(jid, name, req['sid'], lasting_ok=j['kind'] == 'fresh')
                if plan.get('mkdir') is not None:
                    req['folder'] = self._reach(jid, name, {'verb': 'mkdir', 'folder': plan['mkdir']}).get('folder') or plan['mkdir']
                req = self.feat.library.ready(name, plan, req)  # tools the machine lacks go there first
                inner = self._reach(jid, name, req).get('job')
            if inner is None:  # a verb that is done when it answers (stop)
                res = {'state': 'done'}
            else:
                self._set(jid, inner=inner, machine=name, state='queued', step='queued')
                res = self._watch(jid, name, inner)
            if j['kind'] == 'continue' and res.get('state') == 'done':
                self._superseded(plan, name, res)
        except HttpError as e:
            res = {'state': 'error', 'error': str(e)}
        except Exception as e:
            log('job failed: ' + traceback.format_exc())
            res = {'state': 'error', 'error': f'Switchboard hit an error: {e}'}
        self._finish(jid, res)

    def _rewatch(self, jid):
        with self.jobs_lock:
            j = dict(self.jobs[jid])
        try:
            res = self._watch(jid, j['machine'], j['inner'])
            if j['kind'] == 'continue' and res.get('state') == 'done' and (j.get('plan') or {}).get('src'):
                self._superseded(j['plan'], j['machine'], res)  # as _drive does: the old chat steps aside
        except Exception as e:
            log('job failed: ' + traceback.format_exc())
            res = {'state': 'error', 'error': f'Switchboard hit an error: {e}'}
        self._finish(jid, res)

    def _continue_steps(self, jid, p):
        src, dst = p['src'], p['dst']
        if p.get('wait_idle'):
            self._wait_idle(jid, src, p['sid'])
        self._set(jid, state='running', step='handoff')
        hj = self._reach(jid, src, {'verb': 'handoff', 'sid': p['sid']})['job']
        r = self._watch(jid, src, hj, step='handoff')
        if r.get('state') == 'error':
            raise HttpError(400, r.get('error') or 'the handoff did not finish')
        ht = self._reach(jid, src, {'verb': 'handoff_text', 'sid': p['sid']})
        text, carry = ht['text'], ht.get('carry') or {}
        self._set(jid, step='starting')
        folder = p['folder']
        if p.get('create'):
            folder = self._reach(jid, dst, {'verb': 'mkdir', 'folder': folder}).get('folder') or folder
        req = {'verb': 'start', 'folder': folder, 'handoff_text': text, 'from': self._label(src)}
        if p.get('account') and (p['account'] != fleet_mod.ACCOUNT_DEFAULT or self._has_accounts(dst)):
            req['account'] = p['account']  # the default one too: a folder there tied to another account must not win
        if p.get('trust'):
            req['trust'] = True
        if p.get('topic'):
            req['topic'] = p['topic']
        if carry.get('chrome') is True:  # what the old chat could do comes along: Claude in Chrome, its effort, its model
            req['chrome'] = True
        if isinstance(carry.get('effort'), str):
            req['effort'] = carry['effort']
        if p.get('model') or isinstance(carry.get('model'), str):
            req['model'] = p.get('model') or carry['model']
        flags = self._carried_flags(dst, carry.get('flags'))  # and how it ran: permissions, folders, agent, instructions
        if flags:
            req['flags'] = flags
        req = self.feat.library.ready(dst, p, req)  # the chat's tools come along
        return dst, self._reach(jid, dst, req)['job']

    def _carried_flags(self, dst, flags):
        """The flags a chat ran with, for the machine it continues on: each checked like a new chat's, and left out
        when that machine cannot take it (a folder it does not have, a flag its Claude Code lacks, a Switchboard
        there from before flags). Leaving one out never stops the move."""
        st = self.fleet.state.get(dst) or {}
        feats = st.get('features') or []
        if not isinstance(flags, list) or 'flags' not in feats:
            return []
        old = self.ask_mode(dst) is None and not ((st.get('models') or {}).get('perms'))  # a Switchboard from before 0.8.20
        has = (self.feat.auto.detected(dst) or {}).get('flags')  # what its `claude --help` lists, when it has said
        out, seen = [], {}
        for f in flags[:flags_mod.FLAGS_MAX]:
            try:
                got = flags_mod.fit_perm(flags_mod.parse([f], None, *self.reported())['flags'], self.ask_mode(dst))
            except flags_mod.FlagError:
                continue
            for name, *val in got:
                if name in flags_mod.START_ONLY or (isinstance(has, list) and name not in has) \
                        or seen.get(name, 0) >= flags_mod.FLAG_REPEAT.get(name, 1):
                    continue
                if old and not flags_mod.old_takes([name] + val):
                    continue  # a value its older Switchboard would refuse (a full model id for the fallback)
                if name == '--add-dir':  # only a folder that is there too
                    try:
                        if 'places' not in feats or not self._call(dst, {'verb': 'folder_check', 'folder': val[0]}, timeout=20).get('ok'):
                            continue
                    except HttpError:
                        continue
                seen[name] = seen.get(name, 0) + 1
                out.append([name] + val)
        return out

    # ---- Compact a History thread into one fresh chat
    def _thread_chats(self, name, sid):
        """The thread around a chat, oldest first, or an HttpError when there is nothing to compact."""
        t = self.feat.threads.thread(name, sid)
        chats = [c for c in (t or {}).get('chats') or [] if c.get('machine') in self.fleet.machines]
        if len(chats) < 2:
            raise HttpError(400, 'This chat has no earlier chats to compact with.')
        return chats[-COMPACT_MAX:]

    def _pieces(self, chats, measure, jid=None):
        """Each chat's piece from the machine it lives on, oldest first. A machine too old to know the verb is
        named in the error."""
        by = {}
        for c in chats:
            by.setdefault(c['machine'], []).append(c['sid'])
        got = {}
        for m, sids in by.items():
            if 'compact' not in (self.fleet.state.get(m, {}).get('features') or []):
                raise HttpError(400, f'{self._label(m)} needs the Switchboard update before it can compact a thread.')
            req = {'verb': 'thread_pieces', 'sids': sids, 'measure': measure}
            r = self._reach(jid, m, req) if jid else self._call(m, req, timeout=60)
            for p in r.get('pieces') or []:
                got[(m, p['sid'])] = p
        return [got[(c['machine'], c['sid'])] for c in chats if (c['machine'], c['sid']) in got]

    def compact(self, body):
        """POST /api/compact {machine, sid}: what compacting this chat's thread costs (nothing is written), or with
        confirm: true, the job that writes one summary of the whole thread and opens a new chat from it."""
        name, sid = self._machine(body), body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise HttpError(400, 'bad session id')
        chats = self._thread_chats(name, sid)
        newest = chats[-1]
        if body.get('confirm') is not True:
            pieces = self._pieces(chats, True)
            tokens = sum(p.get('tokens') or 0 for p in pieces) + 60 * len(pieces)  # headings and the rules list
            cost = self._call(newest['machine'], {'verb': 'thread_cost', 'sids': [newest['sid']], 'tokens': tokens})
            return {'ok': True, 'chats': len(chats), 'found': len(pieces), 'notes': sum(1 for p in pieces if p.get('kind') == 'handoff'),
                    'machine': newest['machine'], 'label': self._label(newest['machine']), 'sid': newest['sid'],
                    'cost': {k: cost.get(k) for k in ('tokens', 'summary', 'first', 'total', 'each', 'text')}}
        title = self._title(newest['machine'], newest['sid'])
        return self._submit('compact', newest['machine'], {'chats': [{'machine': c['machine'], 'sid': c['sid']} for c in chats],
                                                           'req': {'sid': newest['sid']}}, title)

    def _compact_steps(self, jid, p):
        self._set(jid, state='running', step='gather')
        chats = p['chats']
        pieces = self._pieces(chats, False, jid)
        if len(pieces) < 2:
            raise HttpError(400, "Fewer than two of the thread's chats could be read. Check that their computers are online.")
        newest = chats[-1]
        self._set(jid, step='summary')
        req = self.feat.library.ready(newest['machine'], p, {'verb': 'compact', 'sid': newest['sid'], 'pieces': pieces})
        return newest['machine'], self._reach(jid, newest['machine'], req)['job']

    def handoff_text(self, name, sid):
        """GET /api/handoff/<machine>/<sid>: a chat's written summary, for History's Additional history."""
        try:
            r = self._call(name, {'verb': 'handoff_text', 'sid': sid})
        except HttpError:
            r = {}
        if not r.get('ok'):
            raise HttpError(404, 'That chat has no summary yet.')
        return {'ok': True, 'text': r.get('text') or ''}

    def _superseded(self, plan, dst, res):
        """The session now lives on dst: the source leaves its machine's list (under Replaced)."""
        try:
            self._call(plan['src'], {'verb': 'supersede', 'sid': plan['sid'], 'by': {'machine': dst, 'sid': res.get('sid') or ''}}, timeout=20)
            self._refresh_soon(plan['src'], 0.5)
        except Exception as e:
            log(f'could not mark {plan["sid"]} as continued: {e}')

    def _finish(self, jid, res):
        now = self.clock()
        keep = {k: res.get(k) for k in ('url', 'name', 'sid', 'bg_id', 'error', 'missing_tools', 'skipped_tools') if res.get(k)}
        if isinstance(res.get('tools'), list):  # what the chat was started with (an auto chat: only tools with their keys)
            keep['tools'] = res['tools']
        if isinstance(res.get('dropped_flags'), list) and res['dropped_flags']:
            # flags the old chat ran with that its machine would not start it with again: the chat came back without
            keep['dropped_flags'] = [str(x)[:60] for x in res['dropped_flags']][:24]
            if isinstance(res.get('note'), str):
                keep['note'] = res['note'][:300]
        state = 'done' if res.get('state') == 'done' else 'error'
        if state == 'error' and not keep.get('error'):
            keep['error'] = 'Something went wrong.'
        with self.jobs_lock:
            j = self.jobs[jid]
            j.update(keep, state=state, step=state, finished=now)  # not the last watch's "queued"
            watched = now - j.get('watched', 0) <= WATCH_GRACE
            j = dict(j)
            self._jobs_save()
        if j.get('live'):
            threading.Thread(target=self._live, args=(jid,), daemon=True).start()
        self._chrome_carry(j)
        self.feat.job_done(j, jid)
        stopped = ((j.get('plan') or {}).get('req') or {}).get('sid')
        if j.get('kind') == 'stop' and state == 'done' and isinstance(stopped, str):
            self.fleet.mark_stopped(j['machine'], stopped)  # a queued stop: off the board as soon as it runs
            self.bump()
        elif isinstance(stopped, str):  # resumed or relaunched since: running again
            self.fleet.mark_stopped(j['machine'], stopped, on=False)
        self._refresh_soon(j['machine'], 0.5)
        if watched or j.get('cancel'):  # the app is showing this job and says so itself, or the user called it off
            return
        if (j.get('plan') or {}).get('sent'):  # a task a chat sent (run_on): the chat hears how it went, not the phone
            return
        try:  # nor a chat Claude started some other way, or anything done to one, while such chats are hidden
            hide, about = self.feat.started.hider(), ((j.get('plan') or {}).get('req') or {}).get('sid') or j.get('sid')
            if (self.feat.started.job_by(j) == 'claude' and not self.feat.started.show_all()) or \
                    (isinstance(about, str) and hide(f'{j["machine"]}/{about}')):
                return
        except Exception:
            log('started failed: ' + traceback.format_exc(limit=2))
        where, what = self._label(j['machine']), j.get('name') or j.get('title') or 'The chat'
        if state == 'done':
            title = DONE_TITLES[j['kind']].format(where=where)
            body = f'{what} on {where}.' + ('' if j['kind'] in ('handoff', 'stop') else ' Tap to open it.')
        else:
            title, body = FAIL_TITLES[j['kind']], f'{j.get("title") or where}: {j["error"]}'
        url = f'/s/{j["machine"]}/{j["sid"]}' if state == 'done' and j.get('sid') and SID_RE.fullmatch(j['sid']) else '/'
        if state == 'error' and j['plan'].get('req', {}).get('sid'):
            url = f'/s/{j["machine"]}/{j["plan"]["req"]["sid"]}'
        self._push(title, body[:220], url, 'jobs')

    def _chrome_carry(self, j):
        """A finished job's new chat gets the Chrome machine picked for it, or the one the chat it came from had."""
        plan, new = j.get('plan') or {}, j.get('sid')
        if j.get('state') != 'done' or not isinstance(new, str) or not SID_RE.fullmatch(new) or j.get('machine') not in self.fleet.machines:
            return
        pick = plan.get('chrome_machine')
        if not pick:
            old = plan.get('sid') or (plan.get('req') or {}).get('sid')
            pick = self.chrome_for(plan.get('src') or j['machine'], old) if old else None
        if pick and pick in self.fleet.machines and pick != self.chrome_for(j['machine'], new):
            try:
                self.set_chrome_for(j['machine'], new, pick)
            except HttpError:
                pass

    def job(self, name, jid):
        if not JOB_RE.fullmatch(jid or ''):
            raise HttpError(400, 'bad job id')
        if name == 'server':
            with self.jobs_lock:
                j = self.jobs.get(jid)
                if j:
                    j['watched'] = self.clock()
                    j = dict(j)
            if not j:
                raise HttpError(404, 'unknown job')
            return {'ok': True, **{k: j.get(k) for k in ('state', 'step', 'note', 'error', 'url', 'name', 'sid', 'bg_id', 'kind', 'picked', 'by',
                                                          'missing_tools', 'dropped_flags')},
                    'machine': j['machine'], 'label': self._label(j['machine'])}
        r = self._call(self._machine(name), {'verb': 'job', 'id': jid})
        if r['state'] != 'queued':
            self._refresh_soon(name)
        return r

    # ---- terminals (term.py): tickets for the hub, and the machine list it reads
    def _terms_setup(self, clock):
        self.terms = term_mod.Terms(self.fleet, self.state_dir, key_path=self.term_key, clock=clock,
                                    origins=self.server_cfg.origins if self.server_cfg else ())
        try:
            self.terms.write_machines()
        except OSError as e:
            log(f'could not write machines.json for the hub: {e}')

    def term_ticket(self, body, host):
        try:
            return self.terms.ticket(body, host, SID_RE)
        except term_mod.NotFound as e:
            raise HttpError(404, str(e))
        except term_mod.BadRequest as e:
            raise HttpError(400, str(e))
        except OSError as e:
            log(f'terminal key: {e}')
            raise HttpError(500, "Switchboard couldn't read its terminal key.")

    # ---- routes
    def get(self, path, query=None, host='', peer=None):
        r = self.feat.get(path, query)
        if r is not None:
            return r
        if path == '/api/sessions':
            return self.sessions(all=(query or {}).get('all', [''])[0] == '1')
        if path == '/api/machines':
            return self.machines_view()
        if path == '/api/prefs':
            push = self.push_state()  # first: it may find that a broken setup was fixed, which sets push_ready
            return dict(self.prefs(), ok=True, flags=sorted(flags_mod.START_FLAGS), chips=flags_mod.CHIP_FLAGS,
                        takes={k: v is not None for k, v in flags_mod.START_FLAGS.items()}, aliases=flags_mod.ALIASES,
                        live=flags_mod.LIVE, labels=flags_mod.LABELS,
                        **options_mod.view(self.options(), self.push_ready, self._prefs_raw().get('notify'), self.prefs()['compact_at'], push))
        if path == '/api/summary':
            return self.summary()
        if path == '/api/usage':
            return self.usage((query or {}).get('account', [None])[0])
        if path == '/api/accounts':
            return self.accounts_view()
        if path == '/api/app':
            return self.app_latest(host)
        if path == '/api/models':  # the New sheet's and flags drawer's model picker (models.py)
            acct = (query or {}).get('account', [None])[0]
            if (query or {}).get('agent', [None])[0] == 'codex' and not acct:  # every machine's Codex models
                return models_mod.codex_view(self.fleet.snapshot()['machines'])
            if acct and acct != fleet_mod.ACCOUNT_DEFAULT:  # an endpoint account's own models (Silk Compute)
                v = models_mod.account_view(self.fleet.snapshot()['machines'], self.feat.account_arg(acct))
                if v:
                    return v
            return models_mod.view(self.fleet.snapshot()['machines'])
        if path == '/api/server':  # Settings > Server (serverctl.py)
            return dict(serverctl.info(self.state_dir, keys=self.server_cfg.keys if self.server_cfg else None), stores=self.stores())
        if path == '/api/keys/readiness':  # would switching to keys only cut anything off (keys.py)
            return self.keys_readiness((query or {}).get('days', [''])[0], peer)
        if path == '/api/keys/devices':  # the paired devices, from the node on this computer (nodes.py)
            try:
                return nodes_mod.devices()
            except OSError as e:
                raise HttpError(502, f'The node on this computer did not answer ({e}).')
        if path == '/api/server/logs':
            q = query or {}
            try:
                return {'ok': True, 'text': serverctl.logs((q.get('part') or ['server'])[0], (q.get('lines') or ['200'])[0])}
            except ValueError:
                raise HttpError(400, 'Ask for the server, hub or downloads log.')
        if path == '/api/flags':
            q = query or {}
            return self.flags_view((q.get('machine') or [''])[0], (q.get('sid') or [''])[0])
        m = re.fullmatch(r'/api/machines/([a-z0-9]+)/(folders|mcp|caps)', path)
        if m:
            return self.machine_extra(m.group(1), m.group(2), query)
        m = re.fullmatch(r'/api/handoff/([a-z0-9]+)/([0-9a-f-]{36})', path)
        if m:
            return self.handoff_text(self._machine(m.group(1)), m.group(2))
        m = re.fullmatch(r'/api/job/([a-z0-9]+)/([a-z0-9-]+)', path)
        if m:
            return self.job(m.group(1), m.group(2))
        m = re.fullmatch(r'/api/folders/([a-z0-9]+)', path)
        if m:
            req = {'verb': 'folders'}
            if query and 'parent' in query:  # ?parent=<folder> lists one level of the tree ('' = the root)
                req['parent'] = query['parent'][0]
            return self._call(self._machine(m.group(1)), req)
        m = re.fullmatch(r'/api/places/([a-z0-9]+)', path)
        if m:  # where the file browser and New can go on a machine (agent: list_places)
            name = self._machine(m.group(1))
            if 'places' not in (self.fleet.state.get(name, {}).get('features') or []):
                return {'ok': True, 'roam': False, 'old': True, 'places': [{'kind': 'claude', 'name': 'Claude folder', 'folder': '',
                                                                            'shown': self._root_shown(self.fleet.machines[name], self.fleet.state.get(name) or {}), 'state': 'ok'}]}
            return self._call(name, {'verb': 'places'}, timeout=20)
        m = re.fullmatch(r'/api/folder_check/([a-z0-9]+)', path)
        if m:  # ?folder=: may Claude work there yet ('yes', 'ask' or 'no'), before New offers to start a chat in it
            return self._call(self._machine(m.group(1)), {'verb': 'folder_check', 'folder': (query or {}).get('folder', [''])[0]}, timeout=20)
        m = re.fullmatch(r'/api/files/([a-z0-9]+)', path)
        if m:  # the file browser: ?folder=<folder under the Claude folder>[&name=<file>] (agent: list_files)
            name = self._machine(m.group(1))
            if 'files' not in (self.fleet.state.get(name, {}).get('features') or []):
                raise HttpError(409, 'Update Switchboard on this computer to browse its files.')
            req = {'verb': 'files', 'folder': (query or {}).get('folder', [''])[0]}
            if query and 'name' in query:
                req['name'] = query['name'][0]
            return self._call(name, req)
        m = re.fullmatch(r'/api/transcript/([a-z0-9]+)/([0-9a-f-]{36})', path)
        if m:  # a chat as its messages, a slice at a time: ?before=<start> pages back, ?after=<end> asks for what is new
            name = self._machine(m.group(1))
            if 'transcript' not in (self.fleet.state.get(name, {}).get('features') or []):
                raise HttpError(409, f'Update Switchboard on {self._label(name)} to read its chats here.')
            req = {'verb': 'transcript', 'sid': m.group(2)}
            for k in ('before', 'after'):
                v = (query or {}).get(k, [''])[0]
                if v:
                    if not v.isdigit() or len(v) > 15:
                        raise HttpError(400, 'bad position')
                    req[k] = int(v)
            return self._call(name, req, timeout=20)
        raise HttpError(404, 'not found')

    def post(self, path, body, ua='', host=''):
        ua = ua or ''
        origin = ('iPhone' if 'SwitchboardApp' in ua else 'Android' if 'SwitchboardAndroid' in ua
                  else 'desktop' if 'SwitchboardDesktop' in ua else 'web')
        if path == '/api/term':
            return self.term_ticket(body, host)
        if path == '/api/accounts':  # the Accounts window: add, change, remove, sign in or out, an API key
            return self.accounts_op(body, host)
        if path == '/api/pair':  # Add a machine: a code for switchboard-node (nodes.py)
            try:
                return nodes_mod.pair(host, cfg_dir=self.cfg_dir, origins=self.server_cfg.origins if self.server_cfg else ())
            except OSError as e:
                raise HttpError(502, f"The hub couldn't make a code ({e}).")
        if path == '/api/pair_device':  # a code and a link that pair one more device with this home computer
            try:
                return nodes_mod.pair_device()
            except OSError as e:
                raise HttpError(502, f'The node on this computer could not make a code ({e}).')
        if path == '/api/keys/mode':  # keys off, on beside the addresses, or only
            return self.keys_mode(body)
        # {"remove": "<device id>"}: that device's key stops working. Not /api/devices, which is where a phone
        # registers for notifications.
        if path == '/api/keys/devices':
            dev = body.get('remove')
            if not isinstance(dev, str) or not nodes_mod.DEVICE_ID_RE.fullmatch(dev):
                raise HttpError(400, 'Say which device to remove.')
            try:
                return self.keys_device_remove(dev)
            except OSError as e:
                raise HttpError(502, f'The node on this computer could not remove it ({e}).')
        if path == '/api/machines':
            return self.machines_post(body)
        if path == '/api/relaunch':
            return self.relaunch(body)
        if path == '/api/compact':
            return self.compact(body)
        if path == '/api/setup_fix':  # a setup problem the machine's agent can repair (sb.py setup_fix)
            name, fix = body.get('machine'), body.get('fix')
            if not isinstance(name, str) or not isinstance(fix, str):
                return {'ok': False, 'error': 'Say which computer and what to fix.'}
            name = self._machine(name)
            r = self._call(name, {'verb': 'setup_fix', 'fix': fix}, timeout=60)
            if r.get('ok'):
                threading.Thread(target=self.fleet.poll_one, args=(name,), daemon=True).start()
            return r
        if path == '/api/live':  # a Live Activity for a server job: its updates come by push while the app sleeps
            jid, tok = body.get('job'), body.get('token')
            if not isinstance(tok, str) or not TOKEN_RE.fullmatch(tok):
                raise HttpError(400, 'bad activity push token')
            with self.jobs_lock:
                j = self.jobs.get(jid) if isinstance(jid, str) else None
                if not j:
                    raise HttpError(404, 'unknown job')
                j['live'] = tok
                done = j.get('state') in ('done', 'error')
            threading.Thread(target=self._live, args=(jid,), daemon=True).start()  # catch it up now
            return {'ok': True, 'done': done}
        if path == '/api/job/cancel':  # a relaunch, stop, move or fresh start still waiting for the chat's work to end
            jid = body.get('job')
            with self.jobs_lock:
                j = self.jobs.get(jid) if isinstance(jid, str) else None
                if not j or j.get('step') != 'waiting' or j.get('state') != 'queued' or j.get('started'):
                    raise HttpError(409, "That's not waiting anymore.")
                j['cancel'] = True
            return {'ok': True}
        if path in ('/api/server/restart', '/api/server/update'):
            try:
                if path.endswith('restart'):
                    return serverctl.restart()
                return serverctl.start_update(self.state_dir, body.get('version'), body.get('sha256'))
            except PermissionError as e:
                raise HttpError(409, str(e))
            except (ValueError, RuntimeError) as e:
                raise HttpError(400, str(e))
            except OSError as e:
                raise HttpError(500, f"The server couldn't start that ({e}).")
        if path == '/api/flags':
            return self.flags_plan(body)
        if path == '/api/refresh':
            self.refresh()
            return self.sessions()
        if path == '/api/usage/refresh':  # Refresh on the usage page: Claude Code's own report, asked for now
            acct = self.feat.account_arg(body.get('account'))
            asked = self.fleet.refresh_account() if acct == fleet_mod.ACCOUNT_DEFAULT else self.fleet.refresh_account(account=acct)
            return dict(self.usage(acct), asked=asked)
        if path == '/api/action':
            name, verb = self._machine(body), body.get('verb')
            if isinstance(verb, str) and verb in self.feat.ACTIONS:
                return self.feat.action(name, verb, body)
            if verb == 'relaunch':  # the iPhone app's form of POST /api/relaunch
                return self.relaunch_edit(body)
            if not isinstance(verb, str) or verb not in ACTION_VERBS:
                raise HttpError(400, 'unknown action')
            sid = body.get('sid')
            if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
                raise HttpError(400, 'bad session id')
            req = {'verb': verb, 'sid': sid}
            if verb == 'handoff':
                req['close'] = bool(body.get('close'))
            if verb == 'resume' and body.get('fork') is True:  # a copy of the chat under a new id; the original stays
                if 'fork' not in ((self.fleet.state.get(name) or {}).get('features') or []):
                    raise HttpError(409, f'Update Switchboard on {self._label(name)} to fork its chats.')
                if 'codex_fork' not in ((self.fleet.state.get(name) or {}).get('features') or []):
                    m = next((m for m in self.fleet.snapshot()['machines'] if m['name'] == name), None)
                    s = next((s for s in (m or {}).get('sessions') or [] if s.get('sid') == sid), None)
                    if (s or {}).get('agent') == 'codex':
                        raise HttpError(409, f'Update Switchboard on {self._label(name)} to fork its Codex chats.')
                req['fork'] = True
            ends = verb in ('fresh', 'stop') or (verb == 'handoff' and req['close'])  # the chat stops or moves on
            when = body.get('when')
            if ends:
                need = self.busy_need(name, sid, when, BUSY_THEN[verb], lasting_ok=verb == 'fresh')
                if need:
                    return need
            if verb in ('pass', 'fresh', 'stop', 'dismiss'):
                self.guard.answer({'machine': name, 'session_id': sid})
            if ends and when == 'idle':  # queued: it goes once nothing is running there any more
                return self._submit(verb, name, {'req': req, 'wait_idle': True}, self._title(name, sid))
            if verb in ('resume', 'fresh', 'handoff'):
                return self._submit(verb, name, {'req': req}, self._title(name, sid))
            r = self._call(name, req)
            if verb == 'stop' and isinstance(r, dict) and r.get('ok'):
                self.fleet.mark_stopped(name, sid)  # off the board now, not at the next poll
                self.bump()
            self._refresh_soon(name)
            return r
        if path == '/api/new':
            auto = body.get('machine') == 'auto'  # v2: Claude picks the machine when the job runs (features.Auto)
            name = 'auto' if auto else self._machine(body)
            if body.get('agent') == 'codex' or (not auto and self._account_agent(name, body.get('account')) == 'codex'):
                return self._new_codex(name, body, origin)
            if body.get('agent') not in (None, 'claude'):
                raise HttpError(400, 'agent is claude or codex')
            folder, model, mode = body.get('folder') or '', body.get('model') or None, body.get('mode') or 'normal'
            effort = body.get('effort') or None
            for k, v in (('folder', folder), ('model', model), ('mode', mode), ('effort', effort), ('prompt', body.get('prompt')),
                         ('name', body.get('name')), ('chrome_machine', body.get('chrome_machine'))):
                if not isinstance(v, (str, type(None))):  # a client's slip is a 400 that says so, not a server error
                    raise HttpError(400, f'{k} must be text')
            if not self.model_ok(model, body.get('account') if isinstance(body.get('account'), str) else None):
                raise HttpError(400, 'unknown model')
            if mode not in MODES:
                raise HttpError(400, 'unknown mode')
            if not self.effort_ok(effort):
                raise HttpError(400, 'unknown effort')
            try:  # the chips and Other flags (flags.py); the machine checks them again against its own Claude Code
                fl = flags_mod.parse(body.get('flags'), body.get('other'), *self.reported())
            except flags_mod.FlagError as e:
                raise HttpError(400, str(e))
            for k, v in (('model', model), ('effort', effort)):
                if fl[k] and v and fl[k] != v:
                    raise HttpError(400, f'The {k} is set twice ({v} and {fl[k]} in Other flags).')
            model, effort = fl['model'] or model, fl['effort'] or effort
            req = {'verb': 'start', 'folder': folder, 'prompt': body.get('prompt') or '', 'mode': mode, 'origin': origin}
            acct = self.feat.account_arg(body.get('account'))  # the account asked for; none: the folder's, else the default
            if acct != fleet_mod.ACCOUNT_DEFAULT:
                if not auto and acct not in self.fleet.accounts_of(name):
                    raise HttpError(400, f'{self._label(name)} does not have that account.')
                req['account'] = acct
            elif body.get('account') == fleet_mod.ACCOUNT_DEFAULT:  # asked for by name: it wins over a tied folder there
                req['account'] = acct
            # Who started it: the apps name themselves (User-Agent), so a call that names no app is a script or an
            # assistant. `by` says it outright, for a tool that starts a chat on a person's own word.
            by = body.get('by', 'you' if origin in features_mod.APP_ORIGINS else 'claude')
            if by not in features_mod.STARTED_BY:
                raise HttpError(400, 'by is "you" or "claude"')
            if body.get('trust') is True:  # the user said yes to Claude working in this folder (check_folder)
                req['trust'] = True
            elif not auto and not body.get('create'):
                self.check_folder(name, folder, False)
            if model:
                req['model'] = model
            if effort:
                req['effort'] = effort
            if fl['chrome'] or body.get('chrome') is True:
                req['chrome'] = True
            if body.get('computer') is True:  # computer use for the chat's folder (Macs; the agent turns it on)
                req['computer'] = True
            cm = body.get('chrome_machine') or None  # this chat's own Chrome machine (Auto sends it there)
            if cm is not None and cm not in self.fleet.machines:
                raise HttpError(400, 'unknown machine')
            note = None
            if not auto:  # "Asks first" by the name that machine's Claude Code takes (Auto: once the machine is picked)
                note = self.asks_note(name, fl['flags'])
                fl['flags'] = flags_mod.fit_perm(fl['flags'], self.ask_mode(name))
            if fl['flags']:
                req['flags'] = fl['flags']
            if body.get('name'):
                req['name'] = body['name']
            if not auto and fl['flags'] and 'flags' not in (self.fleet.state.get(name, {}).get('features') or []):
                raise HttpError(400, f'{self._label(name)} needs the Switchboard update before it can take these flags.')
            if not auto:
                self.settings_ok(name, fl['flags'])
            tools = self.feat.library.check_tools(body.get('tools'))  # the defaults join them when the job is submitted
            if tools and tools != 'auto' and not auto and not self.feat.library.has_feature(name):
                raise HttpError(409, f'Update Switchboard on {self._label(name)} to use tools from the library.')
            if auto:
                if not self.feat.auto.candidates()[0] and not (req.get('chrome') and self.feat.auto.chrome_pick(want=cm)):
                    raise HttpError(400, self.feat.auto.none_reason())
                r = self._submit('start', 'auto', {'req': req, 'auto': {'folder': folder}, 'chrome_machine': cm, 'tools': tools,
                                                   'by': by}, 'New session')
            else:
                r = self._submit('start', name, {'req': req, 'mkdir': folder if body.get('create') else None, 'chrome_machine': cm,
                                                 'tools': tools, 'by': by}, 'New session')
            self._remember(body)
            return dict(r, note=note) if note else r
        if path == '/api/continue':
            src, dst = self._machine(body.get('machine')), self._machine(body.get('to'))
            sid = body.get('sid')
            if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
                raise HttpError(400, 'bad session id')
            model = body.get('model') or None
            if not self.model_ok(model, body.get('account') if isinstance(body.get('account'), str) else self._chat_account(src, sid)):
                raise HttpError(400, 'unknown model')
            title = self._title(src, sid)
            need = self.busy_need(src, sid, body.get('when'), BUSY_THEN['continue'])
            if need:
                return need
            if not body.get('create'):
                self.check_folder(dst, body.get('folder') or '', body.get('trust') is True)
            # the chat keeps its account where it goes: the one asked for, else its own. Never another by itself.
            acct = self.feat.account_arg(body.get('account')) if body.get('account') else self._chat_account(src, sid)
            if acct != fleet_mod.ACCOUNT_DEFAULT and acct not in self.fleet.accounts_of(dst):
                raise HttpError(400, f'{self._label(dst)} does not have this chat\'s account. Add it there first.')
            return self._submit('continue', dst, {'src': src, 'sid': sid, 'dst': dst, 'folder': body.get('folder') or '',
                                                  'account': acct,
                                                  'create': bool(body.get('create')), 'model': model, 'topic': title,
                                                  'trust': body.get('trust') is True,
                                                  'wait_idle': body.get('when') == 'idle'}, title)
        if path == '/api/event':
            ev = body.get('event')
            if not isinstance(body.get('machine'), str) or body['machine'] not in self.fleet.machines \
                    or not isinstance(body.get('session_id'), str):
                raise HttpError(400, 'bad event')
            if ev == 'ping':
                return self.ping(body)
            if ev in ('guard', 'guard_answer') and not SID_RE.fullmatch(body['session_id']):
                # as a ping's is checked: it goes into a link, a header to Apple and what the guard remembers
                raise HttpError(400, 'bad event')
            if ev == 'guard':
                self.guard.block(body)
            elif ev == 'guard_answer':
                self.guard.answer(body)
            self._poll_soon(body['machine'], 0.3)
            return {'ok': True}
        if path == '/api/prefs':
            return self.set_prefs(body)
        if path == '/api/privacy_settings':  # {"machine"}: a folder macOS keeps closed; show the switch on its screen
            name = self._machine(body.get('machine'))
            if 'places' not in (self.fleet.state.get(name, {}).get('features') or []):
                raise HttpError(409, 'Update Switchboard on this computer first.')
            return self._call(name, {'verb': 'privacy_settings'}, timeout=20)
        if path == '/api/chrome':  # {"machine", "sid", "chrome_machine": name|null}: one chat's Chrome machine
            name, sid = self._machine(body.get('machine')), body.get('sid')
            if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
                raise HttpError(400, 'bad session id')
            self.set_chrome_for(name, sid, body.get('chrome_machine'))
            return {'ok': True}
        if path == '/api/widget-token':  # iOS 26 WidgetKit push: the widgets reload when the server says so
            tok = body.get('token')
            if not isinstance(tok, str) or not TOKEN_RE.fullmatch(tok):
                raise HttpError(400, 'bad widget push token')
            self._token_add('widget_tokens.json', tok, body.get('name'), 8)
            return {'ok': True}
        if path == '/api/devices':
            tok = body.get('token')
            if not isinstance(tok, str) or not TOKEN_RE.fullmatch(tok):
                raise HttpError(400, 'bad device token')
            seal = body.get('seal')  # optional: the phone's key for sealed notifications (32 bytes, base64url)
            seal = seal if isinstance(seal, str) and re.fullmatch(r'[A-Za-z0-9_-]{43}', seal) else None
            self._token_add('devices.json', tok, body.get('name'), DEVICES_MAX, seal)
            if not self.push_ready:  # the phone is kept, so pushes start once the server is set up
                return {'ok': True, 'push': False, 'note': options_mod.push_view(False, self.push_state())['explain']}
            return {'ok': True, 'push': True}
        if path == '/api/push/test':  # "Send a test" in an app's settings: one notification to every registered phone
            if not self.push_test:
                return {'ok': False, 'why': options_mod.push_view(False, self.push_state())['explain'], 'devices': []}
            return self.push_test()
        r = self.feat.post(path, body, origin)
        if r is not None:
            return r
        raise HttpError(404, 'not found')

    # ---- the web: Switchboard runs in the native apps. What is left is a page that says so, and the icons.
    def static(self, path):
        if path.startswith('/static/'):
            rel = path[len('/static/'):]
            if rel not in ('icon.svg', 'favicon-16.png', 'favicon-32.png'):
                return None
        elif path in ('/icon.svg', '/favicon.ico'):
            rel = path[1:]
        else:
            return None
        if '..' in rel.split('/') or rel.startswith('/'):
            return None
        p = (self.web_dir / rel).resolve()
        if not str(p).startswith(str(self.web_dir.resolve()) + os.sep) or not p.is_file():
            return None
        return p

    def home_page(self):
        """The page at /: Switchboard is the native apps now, with the downloads (when publish.sh said where they are)."""
        try:
            url = json.loads((self.cfg_dir / 'downloads.json').read_text(encoding='utf-8')).get('url')
        except (OSError, ValueError, AttributeError):
            url = None
        ok = isinstance(url, str) and re.fullmatch(r'https?://[A-Za-z0-9.:\-]+(?:/[A-Za-z0-9._\-/]*)?', url)
        link = (f'<a class="b" href="{url.rstrip("/")}/">Download Switchboard</a>' if ok
                else '<p class="s">Ask whoever runs this server for the download link.</p>')
        return (HOME_PAGE.replace('{{LINK}}', link)).encode()


def make_handler(app):
    class H(BaseHTTPRequestHandler):
        server_version = 'Switchboard'
        protocol_version = 'HTTP/1.1'
        timeout = 60  # a client that sends nothing for this long is dropped (slow or idle sockets never hold a thread)

        def log_message(self, fmt, *args):
            pass

        def _send(self, code, data, ctype='application/json', cache='no-store'):
            if not isinstance(data, bytes):
                data = json.dumps(data).encode()
            self.send_response(code)
            self.send_header('Content-Type', ctype)
            self.send_header('Content-Length', str(len(data)))
            self.send_header('Cache-Control', cache)
            self.send_header('X-Content-Type-Options', 'nosniff')
            self.send_header('Referrer-Policy', 'no-referrer')
            if ctype.startswith('text/html'):
                self.send_header('Content-Security-Policy', CSP)
            left, self._left = getattr(self, '_left', 0), 0
            if left != 0:
                # Answered without reading what the client sent (too large, the wrong header). Left in the socket,
                # those bytes would be read as the next request, so this connection ends here.
                self.send_header('Connection', 'close')
                self.close_connection = True
            self.end_headers()
            self.wfile.write(data)
            if left:
                self.wfile.flush()
                self._drain(left)

        def _drain(self, n):
            """Reads on for a moment after an early answer: a client still sending its file gets the answer, not a
            connection reset. Bounded in size and in time."""
            end, n = time.time() + DRAIN_S, min(n, DRAIN_MAX)
            try:
                self.connection.settimeout(1)
                while n > 0 and time.time() < end:
                    got = self.rfile.read1(min(n, 65536))
                    if not got:
                        break
                    n -= len(got)
            except (OSError, ValueError):
                pass

        def _body(self, n):
            self._left = 0
            return self.rfile.read(n) if n else b''

        def _refused(self):
            """Answers 403 and says True when this request is not for us: it comes from an address outside the
            user's own networks (whatever Host it sends), or it asks for a Host that is not this server's."""
            peer = self.client_address[0] if self.client_address else ''
            fwd = forwarded_for(self.headers) if keys_mod.is_loopback(peer) else None
            if not app.peer_ok(peer):
                self._send(403, {'ok': False, 'error': 'forbidden address'})
            elif keys_mod.is_loopback(peer) and self.headers.get(FUNNEL_HEADER) and \
                    not (app.server_cfg and app.server_cfg.any_peer):
                # through Tailscale Funnel: from the open internet, whatever address the proxy puts on it
                self._send(403, {'ok': False, 'error': 'forbidden address'})
            elif fwd is not None and not all(app.peer_ok(a) for a in fwd):
                # a proxy on this computer passed on a request from an address the server does not answer
                self._send(403, {'ok': False, 'error': 'forbidden address'})
            elif not app.host_ok(self.headers.get('Host')):
                self._send(403, {'ok': False, 'error': 'forbidden host'})
            else:
                app.seen_from(self.client_address[0] if self.client_address else '', self.headers.get('User-Agent'))
                return False
            return True

        def _length(self):
            """Content-Length, never negative: read(-1) would read until the client stops sending."""
            v = (self.headers.get('Content-Length') or '0').strip()
            if self.headers.get('Transfer-Encoding'):
                # A body sent in chunks was taken for no body at all, and its bytes stayed in the socket to be read
                # as the next request. This server reads a length only (_left is None here, so _send ends the
                # connection).
                raise HttpError(411, 'Send a Content-Length: this server does not read a body sent in chunks.')
            if not v.isdigit():
                raise HttpError(400, 'bad Content-Length')
            return int(v)

        def _guarded(self, fn):
            if self._refused():
                return
            try:
                self._send(200, fn())
            except HttpError as e:
                self._send(e.code, {'ok': False, 'error': str(e), **e.extra})
            except Exception:
                log('error: ' + traceback.format_exc())
                self._send(500, {'ok': False, 'error': 'server error'})

        def _app_file(self, name):
            """GET /api/app/files/<file>: a build from the newest GitHub release, passed on as it comes (the app checks
            its size and SHA-256 against the signed list). Range requests too, so a stopped download resumes."""
            if self._refused():
                return
            src = app.app_file(name) if releases_mod.FILE_RE.fullmatch(name) else None
            if not src:
                return self._send(404, {'ok': False, 'error': 'not a file of the newest release'})
            try:
                status, headers, resp = releases_mod.open_file(src[0], src[1], name, self.headers.get('Range'))
            except urllib.error.HTTPError as e:
                return self._send(416 if e.code == 416 else 502, {'ok': False, 'error': f'GitHub answered {e.code}'})
            except OSError as e:
                return self._send(502, {'ok': False, 'error': f"GitHub didn't answer ({e})"})
            with resp:
                self.send_response(status)
                for k, v in headers.items():
                    self.send_header(k, v)
                self.send_header('Cache-Control', 'no-store')
                if 'Content-Length' not in headers:
                    self.send_header('Connection', 'close')
                    self.close_connection = True
                self.end_headers()
                try:
                    while chunk := resp.read(releases_mod.CHUNK):
                        self.wfile.write(chunk)
                except OSError:  # the app went away; it resumes from where it stopped
                    self.close_connection = True

        def _stream(self):
            """Server-sent events: 'change' whenever a session or a machine changed, so pages load again at once."""
            if self._refused():
                return
            if not app.stream_slot(True):
                return self._send(503, {'ok': False, 'error': 'too many live pages'})
            try:
                self.send_response(200)
                self.send_header('Content-Type', 'text/event-stream')
                self.send_header('Cache-Control', 'no-store')
                self.send_header('X-Accel-Buffering', 'no')
                self.send_header('Connection', 'close')
                self.end_headers()
                self.close_connection = True
                v = app.version
                self.wfile.write(f'retry: 2000\nevent: hello\ndata: {json.dumps({"v": v})}\n\n'.encode())
                self.wfile.flush()
                end = time.time() + STREAM_FOR
                told = time.time()
                while time.time() < end:
                    nv = app.wait_change(v, STREAM_BEAT)
                    if nv == v and time.time() - told < STREAM_IDLE:
                        self.wfile.write(b': beat\n\n')
                    else:
                        # Also when nothing changed for a while: the phone loads the list only on a change, and
                        # on a quiet fleet its copy grew old enough to grey every chat as "as of 2m ago".
                        if nv != v:
                            time.sleep(0.12)  # a burst of changes goes out as one
                        v, told = app.version, time.time()
                        self.wfile.write(f'event: change\ndata: {{"v": {v}}}\n\n'.encode())
                    self.wfile.flush()
            except OSError:
                pass
            finally:
                app.stream_slot(False)

        def do_GET(self):
            u = urlsplit(self.path)
            path = u.path
            if path == '/api/stream':
                return self._stream()
            if path.startswith('/api/app/files/'):
                return self._app_file(path[len('/api/app/files/'):])
            if path.startswith('/api/'):
                return self._guarded(lambda: app.get(path, parse_qs(u.query, keep_blank_values=True),
                                                     self.headers.get('Host') or '',
                                                     self.client_address[0] if self.client_address else ''))
            if self._refused():
                return
            if path == '/':
                return self._send(200, app.home_page(), 'text/html; charset=utf-8', 'no-cache')
            p = app.static(path)
            if not p:
                return self._send(404, b'not found', 'text/plain')
            self._send(200, p.read_bytes(), CTYPES.get(p.suffix, 'application/octet-stream'),
                       'no-cache')

        def do_POST(self):
            u = urlsplit(self.path)
            path = u.path
            # How much of this request is still in the socket (None: it does not say in a way this server reads).
            v = (self.headers.get('Content-Length') or '0').strip()
            self._left = int(v) if v.isdigit() and not self.headers.get('Transfer-Encoding') else None

            def upload():
                ctype = self.headers.get('Content-Type') or ''
                if self.headers.get('X-Switchboard') == '1' and 'application/json' in ctype:
                    # the iPhone app: {machine, sid, name, data: base64}, inside the usual 1 MB body
                    n = self._length()
                    if n > 1_000_000:
                        raise HttpError(413, 'That file is too big to send from the phone.')
                    try:
                        b = json.loads(self._body(n) or b'{}')
                        raw = base64.b64decode(b.get('data') or '', validate=True)
                    except (ValueError, AttributeError, TypeError, RecursionError):
                        raise HttpError(400, 'bad file')
                    if not isinstance(b, dict) or not isinstance(b.get('machine'), str):
                        raise HttpError(400, 'bad file')
                    return app.upload({'machine': [b['machine']], 'name': [str(b.get('name') or 'file')[:120]]}, raw)
                if self.headers.get('X-Switchboard') != '1' or 'application/octet-stream' not in ctype:
                    raise HttpError(403, 'missing X-Switchboard header')
                n = self._length()
                if n > UPLOAD_MAX:
                    raise HttpError(413, f'That file is {_mb(n)}. Files up to {_mb(UPLOAD_MAX)} can be attached.')
                return app.upload(parse_qs(u.query, keep_blank_values=True), self._body(n))
            if path == '/api/upload':
                return self._guarded(upload)

            def run():
                if self.headers.get('X-Switchboard') != '1' or 'application/json' not in (self.headers.get('Content-Type') or ''):
                    raise HttpError(403, 'missing X-Switchboard header')
                n = self._length()
                if n > 1_000_000:
                    raise HttpError(413, 'too large')
                try:
                    body = json.loads(self._body(n) or b'{}')
                except (ValueError, RecursionError):  # RecursionError: brackets nested thousands deep; it was a 500
                    raise HttpError(400, 'bad json')
                if not isinstance(body, dict):
                    raise HttpError(400, 'bad json')
                return app.post(path, body, self.headers.get('User-Agent') or '', self.headers.get('Host') or '')
            self._guarded(run)
    return H


GONE = (ConnectionResetError, BrokenPipeError, ConnectionAbortedError, TimeoutError)


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def handle_error(self, request, client_address):
        """A client that went away mid-request (a phone leaving wifi, an app quitting, a power cut) is not an error
        of ours: no traceback for it. Anything else is still printed in full."""
        if isinstance(sys.exc_info()[1], GONE):
            return
        super().handle_error(request, client_address)


def make_server(host, port, app):
    return Server((host, port), make_handler(app))


def apns_key_path(cfg, conf):
    """apns.json's "key" (a file name under <config>/apns), else the name Apple gives it: AuthKey_<key_id>.p8."""
    name = conf.get('key') or f'AuthKey_{conf["key_id"]}.p8'
    return Path(cfg) / 'apns' / Path(str(name)).name


class Pushers:
    """What the app sends to phones through Apple: alerts, widget reloads, Live Activity updates. A token is dropped
    only when Apple says it is gone (apns.Router), and from the file as it is at that moment (App.token_gone).

    It also knows how notifications are doing, for the apps to show (state): whether this computer can send at all
    and why not, how many phones are registered, and what became of the last alert. `load()` -> (sender, why) reads
    apns.json again; while sending is not possible it is tried at most once a minute, so a fixed file is picked up
    without a restart."""
    RETRY_LOAD = 60

    def __init__(self, apns, app=None, sleep=time.sleep, why=None, load=None, clock=time.time):
        import apns as apns_mod
        self.app, self.m, self.sleep, self.clock = app, apns_mod, sleep, clock
        self.why, self.load, self.tried = why, load, clock()
        self.last, self.lock = None, threading.Lock()  # the newest alert's outcome
        self._use(apns)

    def _use(self, apns):
        self.apns = apns
        self.router = self.m.Router(apns, self.sleep) if apns else None

    def attach(self, app):
        self.app = app
        app.push_state, app.push_test = self.state, self.test
        self._wire()

    def _wire(self):
        self.app.push_ready = bool(self.apns)
        if self.apns:
            self.app.widget_pusher, self.app.live_pusher = self.widgets, self.live

    def _reload(self):
        """While this computer cannot send: read apns.json again, at most once a minute."""
        if self.apns or not self.load or self.clock() - self.tried < self.RETRY_LOAD:
            return
        self.tried = self.clock()
        try:
            apns, why = self.load()
        except Exception as e:
            apns, why = None, str(e)
        if apns:
            log('push enabled: apns.json and its key load now')
            self._use(apns)
            self.why = None
            if self.app:
                self._wire()
        elif why != self.why:
            log(f'push disabled: {why}' if why else 'push disabled: no apns.json')
            self.why = why

    def state(self):
        self._reload()
        with self.lock:
            last = dict(self.last) if self.last else None
        return {'state': 'ready' if self.apns else 'broken' if self.why else 'unset', 'why': None if self.apns else self.why,
                'devices': len(self.app.devices()) if self.app else 0, 'last': last}

    def _alert_one(self, tok, title, body, url, kind, group):
        """One alert to one phone: (outcome, why not). The token is forgotten when Apple says it is gone."""
        seen = []

        def call(sb):
            seen.append(self.apns.push(tok, title, body, url, thread=kind, collapse=group, sandbox=sb))
            return seen[-1]
        try:
            got = self.router.send(tok, call, lambda line: log('apns ' + line))
            status, resp = seen[-1] if seen else (0, '')
            why = None if got == self.m.SENT else self.m.why(status, resp or '')
            if got == self.m.GONE:
                self.app.token_gone('devices.json', tok)
        except Exception as e:
            log(f'apns {str(tok)[:8]} failed: {e}')
            got, why = self.m.FAILED, f'The home computer could not send it: {e}'
        return got, why

    def alert(self, title, body, url, kind='jobs', group=None):
        """Every registered phone gets it. [{name, ok, why}] per phone, for a caller that wants to say how it went."""
        self._reload()
        if not self.apns:
            return []
        out = []
        for tok, d in list(self.app.devices().items()):  # one phone's trouble never keeps the push from the others
            got, why = self._alert_one(tok, title, body, url, kind, group)
            out.append({'name': (d or {}).get('name') if isinstance(d, dict) else None, 'ok': got == self.m.SENT, 'why': why})
        if out:
            bad = next((o for o in out if not o['ok']), None)
            with self.lock:
                self.last = {'at': self.clock(), 'ok': bad is None, 'why': bad['why'] if bad else None, 'title': title,
                             'sent': sum(o['ok'] for o in out), 'of': len(out)}
        return out

    def test(self):
        """POST /api/push/test: one notification to every registered phone, and how each went."""
        st = self.state()
        if not self.apns:
            return {'ok': False, 'why': options_mod.push_view(False, st)['explain'], 'devices': []}
        if not st['devices']:
            return {'ok': False, 'why': options_mod.PUSH_NO_PHONE, 'devices': []}
        log('push test')
        out = self.alert('Switchboard', 'Notifications work on this phone.', '/', kind='test', group='push-test')
        bad = next((o for o in out if not o['ok']), None)
        return {'ok': bool(out) and bad is None, 'why': bad['why'] if bad else None, 'devices': out}

    def widgets(self):
        for tok in list(self.app.widget_tokens()):
            try:
                got = self.router.send(tok, lambda sb: self.apns.push_widgets(tok, sandbox=sb), lambda line: log('widget push ' + line))
                if got == self.m.GONE:
                    self.app.token_gone('widget_tokens.json', tok)
            except Exception as e:
                log(f'widget push {str(tok)[:8]} failed: {e}')

    def live(self, tok, state, end, dismiss_after):
        """True: the token is gone. 'retry': Apple was not reached, worth another try (App._live). Else False."""
        got = self.router.send(tok, lambda sb: self.apns.push_activity(tok, state, end=end, dismiss_after=dismiss_after, sandbox=sb),
                               lambda line: log('live activity push ' + line))
        return True if got == self.m.GONE else 'retry' if got == self.m.RETRY else False


def load_push(cfg, recipient=None):
    """(sender, why): the push sender apns.json asks for, or None with one sentence saying what is wrong with the
    setup. (None, None): there is no apns.json, so notifications were never set up here."""
    import apns as apns_mod
    try:
        text = (cfg / 'apns.json').read_text(encoding='utf-8')
    except FileNotFoundError:
        return None, None
    except OSError as e:
        return None, f'apns.json cannot be read: {e.strerror or e}.'
    except ValueError:  # not UTF-8 (saved as UTF-16 by an editor): it used to stop the server from starting at all
        return None, 'apns.json is not UTF-8 text. Save it again as UTF-8.'
    try:
        conf = json.loads(text)
        if not isinstance(conf, dict):
            return None, 'apns.json has to be one JSON object: {"key_id": ..., "team": ..., "topic": ...}.'
        return push_sender(cfg, conf, recipient), None
    except Exception as e:
        return None, apns_mod.setup_problem(e)


def announce(server_cfg, how=None):
    """Announces the server on the local network (bonjour.py), unless nothing there could reach it: keys only, or
    a server.json that was lost. How it was announced, or None."""
    if not server_cfg.announce:
        log('bonjour: not announced, because this server answers this computer only'
            + (' (keys only)' if server_cfg.keys == keys_mod.ONLY else ''))
        return None
    if how is None:
        import bonjour  # noqa: E402  the iPhone app finds the server on the network
        how = bonjour.announce
    return how(PORT, server_cfg, log)


def unannounce(stop=None):
    """Stops announcing (bonjour.stop): the program that announces is a child of this one and would otherwise go
    on saying the server is here after it stopped, or after it went to keys only. Never raises."""
    try:
        if stop is None:
            bonjour = sys.modules.get('bonjour')  # never loaded: nothing was announced
            stop = bonjour.stop if bonjour else None
        if stop:
            stop(log)
    except Exception:
        pass


def push_sender(cfg, conf, recipient=None):
    """What apns.json asks for: pushes straight to Apple with the key in <config>/apns (the default, "mode":
    "direct"), or through a push gateway that holds the key ("mode": "gateway", "gateway": "https://...").
    `recipient(token)` gives the gateway sender a phone's sealing key."""
    import apns as apns_mod
    mode = conf.get('mode', 'direct')
    if mode == 'gateway':
        return apns_mod.Gateway.from_config(conf, cfg, recipient)
    if mode != 'direct':
        raise ValueError(f'apns.json: mode is "direct" or "gateway", not {mode!r}')
    return apns_mod.Apns(apns_key_path(cfg, conf), conf['key_id'], conf['team'], conf['topic'], sandbox=conf.get('sandbox', True))


def folders(env=None):
    """(config, state): ~/.config/switchboard and ~/.local/share/switchboard, unless SWITCHBOARD_CONFIG_DIR and
    SWITCHBOARD_STATE_DIR name others (a run beside the installed one, with SWITCHBOARD_PORT)."""
    env, home = os.environ if env is None else env, Path.home()
    return (Path(env.get('SWITCHBOARD_CONFIG_DIR') or home / '.config' / 'switchboard'),
            Path(env.get('SWITCHBOARD_STATE_DIR') or home / '.local' / 'share' / 'switchboard'))


def main():
    cfg, state = folders()
    # A computer that was the home computer and is not any more keeps a note (switchboard-node writes it before the
    # new home computer takes over). Two servers answering as the same home would each keep their own chats, so
    # this one stays down, whatever starts it, until the note is gone.
    if homestate.stepped_down(cfg) is not None:
        log(homestate.STEPPED_DOWN)
        while homestate.stepped_down(cfg) is not None:
            time.sleep(5)
        log('this computer is the home computer again')
    # Held for as long as this server runs: nothing unpacks another home's state over a folder a server is using.
    held = homestate.hold(state)
    if held is None:
        log('another Switchboard server is running on this state folder, so this one stops')
        raise SystemExit(1)
    holder = []  # the Pushers, once made: a gateway sender asks its app for a phone's sealing key
    load = lambda: load_push(cfg, lambda tok: holder[0].app.push_key(tok) if holder and holder[0].app else None)  # noqa: E731
    apns, why = load()
    if not apns:
        log(f'push disabled: {why}' if why else 'push disabled: no apns.json')
    push = Pushers(apns, why=why, load=load)
    holder.append(push)

    server_cfg = ServerConfig(cfg, state)
    fleet_cfg = fleet_mod.FleetConfig(cfg / 'fleet.json', seed=state / 'machines.json')
    app = App(fleet_mod.Fleet(fleet_cfg.load(), transport=nodes_mod.transport), state, Path(__file__).resolve().parent / 'web',
              pusher=push.alert, cfg_dir=cfg, server_cfg=server_cfg)
    push.attach(app)
    announce(server_cfg)
    if app.addresses:
        app.addresses.get()  # start working out the addresses, so the first app to connect gets them

    def poller():
        while True:
            try:
                nodes_mod.sync(app.fleet)  # machines linked through the hub (switchboard-node)
                app.fleet.poll()
                threading.Thread(target=app.feat.after_poll, daemon=True).start()  # stops and probes never hold up a poll
            except Exception:
                log('poll failed: ' + traceback.format_exc())
            time.sleep(20)
    threading.Thread(target=poller, daemon=True).start()

    def linker():  # a machine that links through the hub shows within 2 s, not at the next poll
        while True:
            time.sleep(2)
            try:
                nodes_mod.sync(app.fleet)
            except Exception:
                log('hub sync failed: ' + traceback.format_exc())
    threading.Thread(target=linker, daemon=True).start()
    def bind(host):  # Tailscale can come up after us: keep trying
        while True:
            try:
                srv = make_server(host, PORT, app)
                log(f'switchboard on {host}:{PORT}')
                srv.serve_forever()
            except OSError as e:
                log(f'cannot bind {host} yet: {e}')
                time.sleep(15)
    for host in server_cfg.bind[1:]:
        threading.Thread(target=bind, args=(host,), daemon=True).start()

    def stopping(*_):  # a service manager's stop, or `switchboard stop`: out through the finally below
        raise SystemExit(0)
    import signal
    try:
        signal.signal(signal.SIGTERM, stopping)
    except (ValueError, OSError, AttributeError):
        pass  # not the main thread, or a system with no such signal
    try:
        bind(server_cfg.bind[0])
    except KeyboardInterrupt:
        pass
    finally:
        app.shutdown()


if __name__ == '__main__':
    main()
