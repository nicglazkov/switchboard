"""Linked machines (spec section 6): machines whose switchboard-node keeps a link open to the hub, so the server
reaches them through the hub instead of ssh.

The hub owns pairing and the links (native/crates/sb-hub/src/nodeapi.rs). The server:
- adds paired machines to the fleet before each poll (sync), with the target "node:<name>"; one the hub stops
  listing stays, offline, until it is removed in Settings;
- sends their RPCs through the hub (transport: POST http://127.0.0.1:8132/internal/rpc/<name>), ssh for the rest;
- answers POST /api/pair (Add a machine) with a code from the hub and the command to run on the new machine.
"""
import http.client, ipaddress, json, os, re, shlex, socket, sys, threading, time, urllib.error, urllib.request
from itertools import count
from pathlib import Path
from urllib.parse import urlsplit

import fleet as fleet_mod
import ports as ports_mod
import releases as releases_mod
from term import HUB_PORT, ws_host

HUB = (os.environ.get('SWITCHBOARD_HUB_URL') or f'http://127.0.0.1:{HUB_PORT}').rstrip('/')
PREFIX = 'node:'


_direct = None


def direct_open(req, timeout=None):
    """urlopen for the hub on this computer: straight there, never through a proxy. urllib takes http_proxy from
    the environment, and with no no_proxy beside it a call to 127.0.0.1 went to the proxy, which cannot reach it."""
    global _direct
    if _direct is None:
        _direct = urllib.request.build_opener(urllib.request.ProxyHandler({}),
                                               urllib.request.HTTPSHandler(context=releases_mod.context()))
    return _direct.open(req, timeout=timeout)


def hub_call(method, path, body=None, timeout=10, hub=None):
    """JSON from the hub's /internal routes; OSError with the hub's own words when it says no.

    fleet.MaybeDelivered (an OSError) when the request went out and no answer came back: the hub's 504 (the machine
    did not answer in time), its 503 for a link that dropped mid-call, any other 5xx, or the hub itself going quiet. The machine may
    have acted on those. A machine that is simply not linked (the other 503) never got anything."""
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request((hub or HUB) + path, data=data, method=method, headers={'Content-Type': 'application/json'})
    try:
        with direct_open(req, timeout=timeout) as r:
            return json.loads(r.read() or b'{}')
    except urllib.error.HTTPError as e:
        try:
            v = json.loads(e.read() or b'{}')
        except (ValueError, OSError, http.client.HTTPException, RecursionError):
            v = {}
        e.close()
        msg = (v.get('error') if isinstance(v, dict) else None) or f'the hub answered {e.code}'
        refused = e.code == 503 and isinstance(msg, str) and (
            msg.endswith(" isn't linked to the hub right now.")
            or msg == "Can't tell which computers are linked to the hub right now. Nothing was sent."
            or msg == "Your home computer can't read its list of linked computers right now.")
        if refused and msg.endswith(" isn't linked to the hub right now."):
            raise fleet_mod.LinkDown(msg)
        midway = e.code >= 500 and not refused
        raise (fleet_mod.MaybeDelivered if midway else OSError)(msg)
    except urllib.error.URLError as e:  # the request never left: nothing listens there
        if isinstance(e.reason, (TimeoutError, socket.timeout, BrokenPipeError, ConnectionResetError, ConnectionAbortedError)):
            raise fleet_mod.MaybeDelivered(f'the hub did not answer ({e.reason})')  # it broke off while it was sent
        raise OSError(f'the hub is not reachable ({getattr(e, "reason", e)})')
    except (TimeoutError, socket.timeout, ConnectionError, http.client.HTTPException) as e:
        # Sent, and then the hub went quiet or away. socket.timeout: Python 3.9, where it is not a TimeoutError yet.
        # HTTPException: an answer cut off part way (IncompleteRead, BadStatusLine) is no OSError, so it used to get
        # past every caller that expects one, and a poll or a request ended in a traceback.
        raise fleet_mod.MaybeDelivered(f'the hub did not answer ({e or type(e).__name__})')
    except (ValueError, RecursionError):
        raise fleet_mod.MaybeDelivered("the hub's answer could not be read")


BUSY_WAITS = (0.5, 1, 2, 4)  # between two tries of a request a busy machine turned away, then the last one again
LINE_WAIT = 5  # the longest a request waits its turn there (sb-node lanes.rs PATIENCE)


def transport(target, req, timeout, hub=None, sleep=time.sleep, clock=time.monotonic):
    """fleet.ssh_transport, except "node:<name>" targets, which go over that machine's link through the hub. A
    machine with too many requests answers node_busy and has not started this one (sb-node lanes.rs), so it is sent
    again, but only while at least half its time would be left to do the work, however long it waits its turn there:
    one that starts late is stopped halfway. fleet.Busy after that: nothing was started."""
    if target.startswith(PREFIX):
        end, n = clock() + timeout, 0
        while True:
            left = max(1, end - clock())
            r = hub_call('POST', f'/internal/rpc/{target[len(PREFIX):]}?timeout={round(left)}', req, timeout=left + 5, hub=hub)
            if not isinstance(r, dict) or not r:
                raise fleet_mod.MaybeDelivered("The computer's answer could not be read.")
            # The node answered, but its child did not. A start may already be on disk.
            if r.get('ok') is False and re.fullmatch(
                    r"sb[.]py (?:didn't answer in [0-9]+ s|exited -?[0-9]+ with no answer)|sb[.]py's answer couldn't be read [(].*[)]",
                    str(r.get('error')), re.S):
                raise fleet_mod.MaybeDelivered(r['error'])
            if r.get('node_busy') is not True or r.get('ok') is not False:
                return r
            wait = BUSY_WAITS[min(n, len(BUSY_WAITS) - 1)]
            if end - clock() - wait - LINE_WAIT < timeout / 2:
                raise fleet_mod.Busy('it has too many requests to answer')
            sleep(wait)
            n += 1
    return fleet_mod.ssh_transport(target, req, timeout)


NOT_LINKED = 'not linked to the hub any more. Link it again from Add a computer, or remove it in Settings.'


_sync_lock = threading.Lock()
_sync_serial = count(1)


def sync(fleet, hub=None, *, poll_new=True):
    """Bring the fleet in line with the hub's paired machines: add new ones and mark the ones the hub no longer
    lists as not linked. An ssh machine always keeps its name (the hub refuses to pair it). True when something
    changed; None when the hub could not be asked, and then nothing changes.

    A linked machine the hub does not list is never dropped here: the hub answers with an empty list when it lost
    its own file, and dropping would throw away the machine's name, folder and place in the list. It stays, offline,
    and picks up where it was when it is linked again. Only Settings removes a machine (server.machines_post)."""
    serial = next(_sync_serial)
    started = time.monotonic()
    try:
        r = hub_call('GET', '/internal/nodes', timeout=3, hub=hub)
    except OSError:
        r = None
    nodes = r.get('nodes') if isinstance(r, dict) and r.get('ok', True) is True else None
    with _sync_lock:
        # The linker and poller ask in parallel. An older answer must not undo a new pairing.
        if serial < fleet.last_sync:
            return False if isinstance(nodes, list) else None
        fleet.last_sync = serial
        if not isinstance(nodes, list):
            fleet.node_offline = {}
            return None
        pending = []
        changed = _sync_locked(fleet, nodes, pending if poll_new else None, started)
    # A busy helper must not hold up newer hub observations.
    for name, row in pending:
        try:
            fleet.poll_one(name, expected=row)
        except Exception:
            continue
    return changed


def _sync_locked(fleet, nodes, pending, started):
    want = {n['name']: n for n in nodes if isinstance(n, dict) and isinstance(n.get('name'), str)
            and fleet_mod.NAME_RE.fullmatch(n['name'])}
    changed = False
    seen = fleet.node_links
    # A partial answer cannot renew the last sighting of a link it omitted.
    if len(want) == len(nodes) and all(isinstance(n.get('online'), bool) for n in want.values()):
        fleet.links_at = started
    if len(want) == len(nodes):
        fleet.node_offline = {name: started + fleet_mod.LINK_FRESH for name, n in want.items()
                              if n.get('online') is False}
    else:
        fleet.node_offline = {}
    # Machines the hub does not list are not asked (fleet._poll_one): the hub would only say "No linked machine is
    # named X.", which would replace the line below that says what to do about it.
    gone = fleet.unlinked
    returned = gone & set(want)
    gone.difference_update(want)
    for name, n in want.items():
        try:  # one machine that cannot be taken (an odd name, a full list) never stops the others
            text = lambda k: n[k] if isinstance(n.get(k), str) else ''
            m = {'name': name, 'label': text('label') or name, 'target': PREFIX + name, 'os': text('os')}
            if n.get('paired') is not None:
                m['paired'] = n['paired']
            added = fleet.add_machine(m, by_user=False)
            changed |= added
            if not added:
                changed |= fleet.note_paired(name, n.get('paired'), reset=name in returned)
            if text('version'):  # what its switchboard-node said when it linked, kept while it is away (updates.py)
                fleet.__dict__.setdefault('node_versions', {})[name] = text('version')
            if (fleet.machines.get(name) or {}).get('target') != m['target']:
                continue
            if n.get('online') is True and (name not in seen or seen[name] != n.get('since')):
                with fleet.lock:
                    if not added and name in fleet.state:
                        fleet.state[name] = dict(fleet.state[name])  # retire reads from the previous connection
                    seen[name] = n.get('since')
                    if pending is not None and n.get('since') is not None:
                        pending.append((name, fleet.state[name]))
            elif n.get('online') is False and (name in seen or (fleet.state.get(name) or {}).get('online') is not False
                                                or (fleet.state.get(name) or {}).get('slow')):
                seen.pop(name, None)
                fleet.store(name, {'online': False, 'slow': False, 'error': 'its link to the hub dropped'}, link_down=True)  # offline now, not at the next poll
        except Exception:
            continue
    if len(want) != len(nodes):
        return changed
    for name in list(fleet.order):
        m = fleet.machines.get(name) or {}  # the poller and the linker both sync: it may be gone already
        if str(m.get('target') or '').startswith(PREFIX) and name not in want:
            seen.pop(name, None)  # so it is asked at once when the hub lists it again
            st = fleet.state.get(name) or {}
            if m.get('roam') is True:
                fleet.set_roam(name, False, by_user=False)
            for k in fleet_mod.GRANTS:  # what is linked under this name next may be another computer
                if fleet.set_answers(name, k, False, by_user=False) and k == fleet_mod.AGY_FREE:
                    fleet_mod.log(f'{name}: Antigravity sub-chats ask first again, because it is no longer linked')
            if name not in gone or st.get('online') is not False or st.get('error') != NOT_LINKED:
                gone.add(name)
                fleet.store(name, {'online': False, 'slow': False, 'error': NOT_LINKED}, link_down=True)
    return changed


# The installers put the server in <base>/app/server and what other machines download in <base>/downloads/node, served
# on DOWNLOADS_PORT (install-server.sh). That folder always holds this server's own version of the node and agent.
DOWNLOADS_PORT = ports_mod.read()[1]
KIT_NODE = Path(__file__).resolve().parents[2] / 'downloads' / 'node'


def downloads_base(cfg_dir, host=None, kit_node=KIT_NODE):
    """Where the node and the agent download from, first that says: SWITCHBOARD_DOWNLOADS; <config>/downloads.json's
    "node"; this server's own downloads on `host`, when the installer set them up; the "node" folder next to
    downloads.json's "url" (publish.sh writes the app page there, publish-node.sh the node beside it); the newest
    GitHub release (releases.py). None when nothing does."""
    if os.environ.get('SWITCHBOARD_DOWNLOADS'):
        return os.environ['SWITCHBOARD_DOWNLOADS'].rstrip('/')
    try:
        d = json.loads((Path(cfg_dir) / 'downloads.json').read_text(encoding='utf-8')) if cfg_dir else {}
    except (OSError, ValueError):
        d = {}
    d = d if isinstance(d, dict) else {}
    node, url = d.get('node'), d.get('url')
    if not isinstance(node, str) and host and all((Path(kit_node) / f).is_file() for f in KIT_FILES):
        node = f'http://{host}:{DOWNLOADS_PORT}/node'
    if not isinstance(node, str) and isinstance(url, str) and url.rstrip('/').endswith('/app'):
        node = url.rstrip('/')[:-len('/app')] + '/node'
    if not isinstance(node, str) and releases_mod.repo():
        node = f'https://github.com/{releases_mod.repo()}/releases/latest/download'
    return node.rstrip('/') if isinstance(node, str) and re.fullmatch(r'https?://[A-Za-z0-9.:\[\]-]+(?:/[A-Za-z0-9._/-]*)?', node) else None


KIT_FILES = ('sb.py', 'switchboard-node-mac', 'switchboard-node-linux', 'switchboard-node.exe')


def install_lines(addr, code, base):
    """One line per OS, pasted on the new machine: download the node, pair it, run it at login, and put the agent in
    place only when the machine has none (an agent already there is never replaced)."""
    # a fresh mktemp file, never a fixed /tmp name another local user could have put there first
    unix = lambda os_: (f'n=$(mktemp) && curl -fsSL {base}/switchboard-node-{os_} -o "$n" && chmod +x "$n"'
                        f' && "$n" pair {addr} {code} && "$n" install'
                        f' && (test -f ~/.claude/switchboard/sb.py || (mkdir -p ~/.claude/switchboard'
                        f' && curl -fsSL {base}/sb.py -o ~/.claude/switchboard/sb.py && python3 ~/.claude/switchboard/sb.py install))')
    win = (f'$n="$env:TEMP\\switchboard-node.exe"; iwr -UseBasicParsing {base}/switchboard-node.exe -OutFile $n; & $n pair {addr} {code};'
           f' if ($?) {{ & $n install; $s="$HOME\\.claude\\switchboard\\sb.py"; if (-not (Test-Path $s)) {{'
           f' New-Item -ItemType Directory -Force (Split-Path $s) | Out-Null; iwr -UseBasicParsing {base}/sb.py -OutFile $s; python $s install }} }}')
    return {'mac': unix('mac'), 'linux': unix('linux'), 'windows': win}


def agent_lines(host, code):
    """The same link through this server's own install script (install-agent.sh and .ps1 in its downloads): it also
    brings Switchboard's own Python when the new computer has none, and checks each download against SHA256SUMS."""
    dl = f'http://{host}:{DOWNLOADS_PORT}'
    ports = (0, DOWNLOADS_PORT, HUB_PORT)
    unix = f'curl -fsSL {dl}/install-agent.sh | bash -s -- --server {host} --code {code}' + ports_mod.unix_args(ports)
    win = (f'& ([scriptblock]::Create((iwr -UseBasicParsing {dl}/install-agent.ps1).Content)) -Server {host} -Code {code}'
           + ports_mod.windows_args(ports))
    return {'mac': unix, 'linux': unix, 'windows': win}


def _loopback(h):
    """Does this host mean the computer that uses it? 0.0.0.0 and :: do too, and IPv4 written as IPv6."""
    h = h.strip('[]').lower().rstrip('.')
    try:
        ip = ipaddress.ip_address(h)
    except ValueError:
        return h == 'localhost'
    ip = getattr(ip, 'ipv4_mapped', None) or ip
    return ip.is_loopback or ip.is_unspecified


def reach(host, origins=()):
    """The address another computer can use for this server, for a line to run there: the request's own host or, asked on
    the server's own machine, an address of ours, because that computer must not dial itself."""
    h = ws_host(host)
    if _loopback(h):
        own = [urlsplit(o).hostname for o in origins if urlsplit(o).hostname and not _loopback(urlsplit(o).hostname)]
        h = (f'[{own[0]}]' if ':' in own[0] else own[0]) if own else h
    return h


def pair(host, hub=None, cfg_dir=None, origins=(), kit_node=KIT_NODE):
    """POST /api/pair (Add a machine): a code good for 10 minutes and one machine, and the line that links it."""
    r = hub_call('POST', '/internal/pair', {}, hub=hub)
    h = reach(host, origins)
    addr = f'{h}:{HUB_PORT}'
    base, line = downloads_base(cfg_dir, h, kit_node), f'switchboard-node pair {addr} {r["code"]}'
    out = {'ok': True, 'code': r['code'], 'expires': r['expires'], 'hub': addr, 'pair': line}
    scripts = Path(kit_node).parent
    if base == f'http://{h}:{DOWNLOADS_PORT}/node' and all((scripts / f).is_file() for f in ('install-agent.sh', 'install-agent.ps1')):
        return dict(out, install=agent_lines(h, r['code']))  # this server's own downloads, with its install script
    if base:
        return dict(out, install=install_lines(addr, r['code'], base))
    return dict(out, install={'mac': line, 'linux': line, 'windows': line},  # nowhere to download from: the pair line alone
                note='Install switchboard-node on the new computer first, then run this line there.')


# ---------------------------------------------------------------- the node's control API (keys)
#
# The node on this computer answers on 127.0.0.1:8137 once keys are on (the control API, section 3.5 of
# docs/plans/2026-11-22-keys-phase-1-2.md; native/crates/sb-node/src/control.rs). What is here is the server's side, a
# thin proxy to it. With keys off, or no node, every call below raises OSError and the routes that use them say the
# node did not answer.
#
# The routes it uses:
#   GET  /status          -> {"ok": true, "machine": "<this computer's name in the list, when it has one>", ...}
#   GET  /devices         -> {"ok": true, "devices": [{"id", "name", "kind": "computer"|"phone", "machine"?,
#                             "paired": <time>, "via": "code"|"link"|"upgrade",
#                             "last_seen": <time or null>, "path": "direct"|"relay"|null,
#                             "ver"?: "<the version its helper runs>", "answers_away"?: <whether it took the
#                             home computer's list of devices, so it can answer while home is away>}],
#                             "roster"?: {"epoch", "seq", "at", "expires"} (the list of devices as last signed)}
#   POST /pair/new    {}  -> {"ok": true, "code": "ABCD-EFGH", "link": "switchboard://pair/1?...", "expires": <time>}
#                            ("code" is null when the home has no relay: the link alone pairs the device)
#   POST /devices/remove {"id": "<device id>"} -> {"ok": true}
# The server's routes for these are GET and POST /api/keys/devices and POST /api/pair_device (the plan says
# /api/devices, but POST /api/devices is already where a phone registers for notifications).
# The control API refuses a request with an Origin, a Host that is not this computer, or a POST that is not JSON
# (as the hub's internal routes do), so nothing is sent on from the client's own headers.

CONTROL_PORT = 8137
CONTROL = (os.environ.get('SWITCHBOARD_NODE_CONTROL') or f'http://127.0.0.1:{CONTROL_PORT}').rstrip('/')
DEVICE_ID_RE = re.compile(r'[A-Za-z0-9_-]{8,128}')
DEVICE_KEYS = ('id', 'name', 'kind', 'machine', 'paired', 'via', 'last_seen', 'path')
ROSTER_KEYS = ('epoch', 'seq', 'at', 'expires')
PAIR_KEYS = ('code', 'link', 'expires')


def control_call(method, path, body=None, timeout=10, control=None):
    """JSON from the node's control API on this computer; OSError with the node's own words when it says no, or
    when nothing answers there."""
    base = (control or CONTROL).rstrip('/')
    u = urlsplit(base)
    try:
        local = u.scheme == 'http' and ipaddress.ip_address(u.hostname or '').is_loopback
    except ValueError:
        local = False
    if not local:  # the control API is this computer's own: a setting that points elsewhere is not followed
        raise OSError('the node address is not on this computer')
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(base + path, data=data, method=method, headers={'Content-Type': 'application/json'})
    try:
        with direct_open(req, timeout=timeout) as r:
            v = json.loads(r.read(1_000_000) or b'{}')
    except urllib.error.HTTPError as e:
        try:
            v = json.loads(e.read(100_000) or b'{}')
        except (ValueError, OSError, http.client.HTTPException, RecursionError):
            v = {}
        e.close()
        msg = str((v.get('error') if isinstance(v, dict) else None) or f'the node answered {e.code}')[:200]
        if e.code == 409:
            raise Refused(msg)
        raise OSError(msg)
    except urllib.error.URLError as e:
        raise OSError(f'the node is not reachable ({getattr(e, "reason", e)})')
    except (TimeoutError, socket.timeout, ConnectionError, http.client.HTTPException) as e:  # as in hub_call
        raise OSError(f'the node did not answer ({e or type(e).__name__})')
    except (ValueError, RecursionError):
        raise OSError("the node's answer could not be read")
    if not isinstance(v, dict):
        raise OSError("the node's answer could not be read")
    return v


# Decimal bytes per home per UTC month. relay_files applies this only to shared file traffic.
RELAY_SLOW_BYTES = 250_000_000
RELAY_STOP_BYTES = 1_000_000_000


def relay_file(method, used, size, *, available=False):
    """Check whether the file fits and whether any of it crosses the slowdown threshold."""
    if not available or method != 'switchboard':
        return {'fits': True, 'slow': False}
    if any(type(n) is not int or n < 0 for n in (used, size)):
        raise ValueError('File size and monthly usage must be known in bytes.')
    return {'fits': used + size <= RELAY_STOP_BYTES, 'slow': used + size > RELAY_SLOW_BYTES}


def connection(control=None):
    """Report the home helper's setting. Never forward unrelated helper data."""
    v = control_call('GET', '/connection', timeout=5, control=control)
    if v.get('method') not in ('tailscale', 'same_network', 'custom', 'switchboard'):
        raise OSError('Update the helper on the home computer to check its connection.')
    return dict(ok=True, method=v['method'], url=v.get('url'), source=v.get('source'),
                active=v.get('active') is True, available=v.get('available') is True)


def set_connection(method, url=None, control=None):
    """Local setup only. Never let an API request change another device's relay."""
    if method == 'custom':
        if not isinstance(url, str) or not re.fullmatch(r'https://[a-zA-Z0-9.:\[\]-]+(?:/[a-zA-Z0-9._~%/-]*)?', url):
            raise ValueError('Enter the HTTPS address of a relay you trust.')
    elif method in ('tailscale', 'same_network', 'switchboard'):
        url = method
    else:
        raise ValueError('Choose a connection method.')
    return control_call('POST', '/relay', {'url': url}, control=control)


def node_status(control=None):
    """The control API's GET /status, as it is."""
    return control_call('GET', '/status', timeout=5, control=control)


def devices(control=None):
    """GET /api/keys/devices: {"ok": true, "devices": [...], "roster": {...} or null}, the devices paired with this
    home computer, and when it last signed its list of them. Only the fields named above are passed on, so nothing
    else the node keeps beside a device can reach an app. "ver" and "answers_away" are there only when the node
    knows them (keys phase 4a): a text and a true or false."""
    v = control_call('GET', '/devices', timeout=5, control=control)
    rows = v.get('devices')
    if not isinstance(rows, list):
        raise OSError("the node's answer could not be read")
    out = []
    for d in rows:
        if not (isinstance(d, dict) and isinstance(d.get('id'), str)):
            continue
        row = {k: d[k] for k in DEVICE_KEYS if k in d}
        if isinstance(d.get('ver'), str) and d['ver']:
            row['ver'] = d['ver'][:40]
        if isinstance(d.get('answers_away'), bool):
            row['answers_away'] = d['answers_away']
        out.append(row)
    number = lambda x: isinstance(x, (int, float)) and not isinstance(x, bool)
    r = v.get('roster')
    roster = {k: r[k] for k in ROSTER_KEYS} if isinstance(r, dict) and all(number(r.get(k)) for k in ROSTER_KEYS) else None
    answer = {'ok': True, 'devices': out, 'roster': roster}
    # computers that were removed and that the hub has not forgotten yet, by name: there only while there are any
    removing = [n[:64] for n in v.get('removing') or [] if isinstance(n, str) and n]
    if removing:
        answer['removing'] = removing
    # nobody has looked at the list since this home computer was brought back from a backup
    if v.get('check') is True:
        answer['check'] = True
    # another computer (e.g. a trial restore) claims to be home and can't be reached (#572)
    cl = v.get('claimed')
    if isinstance(cl, dict) and isinstance(cl.get('line'), str) and cl['line'].strip():
        answer['claimed'] = {'line': cl['line'].strip()[:400],
                             **({'pair': cl['pair']} if isinstance(cl.get('pair'), str) and 0 < len(cl['pair']) <= 512 else {}),
                             **({'restored': cl['restored']} if number(cl.get('restored')) else {})}
    return answer


def own_machine(cfg_dir):
    """The name the hub has for this computer, from switchboard-node's file (node.json), or None when it isn't linked."""
    try:
        d = json.loads(Path(os.environ.get('SWITCHBOARD_NODE_CONFIG') or Path(cfg_dir) / 'node.json').read_text(encoding='utf-8'))
    except (OSError, ValueError, TypeError):
        return None
    return d.get('machine') if isinstance(d, dict) else None


class TooOld(OSError):
    """The node here is there and can't do what was asked before it is updated."""


class Refused(OSError):
    """The node here answered 409 with a refusal."""


def _moved():
    """The server's and the hub's port when ports.json gives them others than the usual ones, else None. Ports from the
    environment don't count: a home that sets those tells its node the same way (SWITCHBOARD_NODE_API_TARGET)."""
    at = ports_mod.kept(ports_mod.folder())
    return at[::2] if at and at == ports_mod.read() and at[::2] != ports_mod.USUAL[::2] else None


def newer_line(kit_node=None, system=None):
    """The line that puts the switchboard-node this server hands out in place of the one that runs here, or None when it
    has none. An update of the home computer leaves its node as it is."""
    system = system or sys.platform
    name = {'win32': 'switchboard-node.exe', 'darwin': 'switchboard-node-mac'}.get(system, 'switchboard-node-linux')
    f = Path(kit_node or KIT_NODE) / name
    if not f.is_file():
        return None
    return f'& "{f}" install' if system == 'win32' else f'chmod +x {shlex.quote(str(f))} && {shlex.quote(str(f))} install'


def too_old(status):
    """What to say when the node here can't lead devices to this server, else None. One from before ports.json only knows
    the usual ports, and doesn't name the server it leads to ("server" in its status)."""
    now, usual = _moved(), ports_mod.USUAL[::2]
    if not now or status.get('role') != 'home' or status.get('server'):
        return None
    line = newer_line()
    # (it leads them to the server; the hub's port it needs to add or remove one)
    cant = "devices can't connect" if now[0] != usual[0] else "no device can be added or removed"
    return ('switchboard-node on this home computer is an older version. It looks for the server and the hub on ports %d and '
            '%d, but they are on %d and %d, so %s with a key. '
            % (usual + now + (cant,)) + (f'To replace it, run this on the home computer: {line}' if line else 'Install the new one on the home computer.'))


def pair_device(control=None):
    """POST /api/pair_device: {"ok": true, "code", "link", "expires"}, a code and a link that pair one device.
    "code" is null when this home computer has no relay: the link still pairs it."""
    if _moved():
        why = too_old(node_status(control))
        if why:  # a device that pairs now would only say that this home computer is away
            raise TooOld(why)
    v = control_call('POST', '/pair/new', {}, control=control)
    if not isinstance(v.get('link'), str) or not (v.get('code') is None or isinstance(v.get('code'), str)):
        raise OSError("the node's answer could not be read")
    v.setdefault('code', None)
    return dict({'ok': True}, **{k: v[k] for k in PAIR_KEYS if k in v})


def device_remove(dev, control=None):
    """POST /api/keys/devices {"remove": id}: that device's key stops working. "waiting" is true when the hub still
    has to forget the computer: the node keeps asking it."""
    v = control_call('POST', '/devices/remove', {'id': dev}, control=control)
    return {'ok': True, 'waiting': True} if v.get('waiting') is True else {'ok': True}


def device_rename(dev, name, control=None):
    """POST /devices/rename {"id", "name"}: update the device's name in paired.json and re-sign the offline roster."""
    control_call('POST', '/devices/rename', {'id': dev, 'name': name}, control=control)
    return {'ok': True}


def home_stay(control=None, pair=None):
    """POST /api/keys/devices {"stay": true}: this home computer stays home and settles an unreachable rival restore (#572)."""
    if pair is not None:
        v = control_call('POST', '/home/stay-checked', {'pair': pair}, timeout=30, control=control)
    else:  # earlier desktop versions
        v = control_call('POST', '/home/stay', {}, timeout=30, control=control)
    if v.get('ok') is not True:
        raise Refused('Check which computer is home before trying again.')
    return {'ok': True, **({'epoch': v['epoch']} if isinstance(v.get('epoch'), int) else {})}
