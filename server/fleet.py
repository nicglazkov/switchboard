"""Talks to the machines: one forced-command SSH call per request, JSON in and out."""
import hashlib, json, os, re, subprocess, sys, threading, time, traceback, weakref
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, time as dtime, timedelta, timezone
from pathlib import Path, PurePosixPath, PureWindowsPath

import durable
import options as options_mod  # what a machine says about its compact window, checked

GUARD_CTX = 150_000
STALE_CLOSED = 2 * 86400  # a chat nothing has open, untouched for 2 days, moves to Older
STALE_OPEN = 7 * 86400    # one still open in a terminal or the background, after a week
STALLED = 6 * 3600        # "busy" with no transcript writes for 6 hours is a stuck status, not work
KEY = '~/.ssh/switchboard_ed25519'
WEEK = 7 * 86400
SAMPLE_EVERY = 15 * 60    # the weekly percent is written down at most this often
RESET_SLACK = 3600        # a weekly reset that moves more than this is a new week
FIVE_HOURS = 5 * 3600
LIMITS_STEP = 300         # how far an old agent's "numbers seen at" moves before the apps are told again
SAID_ROUND = 1            # the account's report and a status line may round the same use a point apart,
SAID_NEAR = 2 * 3600      # when they are this close in time
LIMITS_FRESH = 600        # plan numbers up to this old count as now (the apps' LIMITS_FRESH)
PACE_OLD = 2 * 3600       # plan numbers older than this say nothing of a pace: a computer online brings a report within the hour
SAID_WRONG = 2 * 3600     # a drop this soon after the climb (or undone this soon) was one wrong reading, not a reset
PCT_MOST = 200            # a percent past this is not a reading at all; one a little over 100 reads as 100
ACCOUNT_EVERY = 15 * 60   # Claude Code's own usage report is asked for this often while chats reply,
REPLY_SLACK = 30          # (clocks are only known to about a second, so a reply counts once it is this much later)
ACCOUNT_IDLE = 3600       # this often while nothing here moves,
ACCOUNT_FRESH = 60        # and Refresh takes one no older than this
ACCOUNT_FEATURE = 'account_usage'
ENDPOINTS_FEATURE = 'endpoints'  # an agent that makes preset accounts such as Silk Compute (agent/sb.py endpoint_settings)
ACCOUNTS_FEATURE = 'accounts'  # an agent that knows more than one Claude Code account (agent/sb.py Accounts)
SETUP_FEATURE = 'agent_setup'  # Install and Update of an agent
ACCOUNT_DEFAULT = 'default'   # the account Claude Code uses with nothing set: every machine has it
ACCOUNT_ID_RE = re.compile(r'[a-z0-9][a-z0-9-]{0,31}')
GAP = 3 * 3600            # samples further apart than this, with usage growing between them, leave a day unknown
SPEND_FEATURE = 'spend'   # an agent that can say what each chat used since the week began (agent/sb.py spend_report)
SPEND_EVERY = 120         # each machine is asked this often; every poll while it is still reading its transcripts
SPEND_TOP = 10            # chats GET /api/usage lists under `top`
SPEND_CHATS = 60          # chats kept of one machine's answer (the agent sends 40)
def server_tz():
    """The time zone the week's days are counted in: SWITCHBOARD_TZ (set it when the server runs in UTC but you do
    not), else the server's own zone (/etc/localtime, or TZ), else UTC."""
    if os.environ.get('SWITCHBOARD_TZ'):
        return os.environ['SWITCHBOARD_TZ']
    try:
        real = os.path.realpath('/etc/localtime')
        if 'zoneinfo/' in real:
            return real.split('zoneinfo/', 1)[1]
    except OSError:
        pass
    tz = os.environ.get('TZ', '').lstrip(':')
    return tz if re.fullmatch(r'[A-Za-z_]+(?:/[A-Za-z0-9_+-]+)*', tz or '') else 'UTC'


DAY_TZ = server_tz()

# The machines come from one config file (FleetConfig): no machine is built in. A machine is {name, label, target,
# os, form, root}: name is its fixed id, label the user's own name for it, target "user@host" (ssh) or "node:<name>"
# (linked through the hub), os and form what the machine itself reports (they pick its icon), root the folder new
# sessions start in.
NAME_RE = re.compile(r'[a-z0-9]{1,32}')
LABEL_RE = re.compile(r"[^\x00-\x1f<>]{1,40}")
OSES = ('mac', 'windows', 'linux')
FORMS = ('laptop', 'desktop', 'mini', 'server')
MACHINES_MAX = 32


class FleetError(Exception):
    maybe_delivered = False  # True when the machine may have got the request although no answer came back


SLOW_POLLS = 3  # polls in a row that reach a machine and get no answer before it is called offline, or slow while its link is up
ODD_LISTS = 3   # polls in a row with an unreadable row in the list before that row is just left out
LINK_FRESH = 60  # how long the hub's word on who is linked counts (nodes.sync asks every 2 s)


class MaybeDelivered(OSError):
    """A call that left this server but got no answer: the machine may have acted on it (a hub link that timed out
    or dropped mid-call, an ssh session that hung). Never sent again by itself: a second copy of a launch is a
    second chat."""


class LinkDown(OSError):
    """The hub explicitly reported this computer disconnected."""


class Busy(OSError):
    """The machine is there and has too much to do: it did not start the request, so asking again is safe."""


# The last words of an ssh that never got to run anything there, so trying again is safe. All others may come after the
# request went out: it is never sent again on words nobody knows.
SSH_BEFORE = ('connect to host', 'Could not resolve hostname', 'kex_exchange_identification', 'ssh_exchange_identification',
              'banner exchange', 'Host key verification failed', 'Permission denied (', 'Too many authentication failures',
              'Unable to negotiate', 'Bad configuration option', 'Bad owner or permissions')
# Lines ssh writes with LogLevel=VERBOSE once auth, a session or a shared connection is underway: anything after one of
# these may have sent the request, even if another line looks like a refusal.
SSH_PAST = ('Authentication succeeded', 'Entering interactive session', 'Sending command:', 'Sending subsystem:',
            'Exit status ', 'Transferred:', 'auto-mux:', 'Control socket', 'mux_client')


def ssh_midway(msg):
    """May the request have been delivered before ssh ended with these words?"""
    return not any(w in msg for w in SSH_BEFORE)


def ssh_log_midway(log_text):
    """Decide from ssh's own -E LogLevel=VERBOSE log (never remote stderr) whether the request may have arrived."""
    lines = [l.strip() for l in (log_text or '').splitlines() if l.strip()]
    if not lines:
        return True
    if any(w in l for l in lines for w in SSH_PAST):
        return True
    return not any(w in l for l in lines for w in SSH_BEFORE)


def valid_target(t):
    """An ssh destination (user@host or host) that ssh cannot read as an option, or a linked machine's node:<name>.
    The same rule as the hub's (native/crates/sb-hub/src/machines.rs)."""
    if not isinstance(t, str) or not t or len(t) > 255 or t.startswith('-'):
        return False
    if t.startswith('node:'):
        return bool(NAME_RE.fullmatch(t[5:]))
    ok = lambda s: bool(s) and not s.startswith('-') and all(c.isascii() and (c.isalnum() or c in '._-:[]%') for c in s)
    u, at, h = t.partition('@')
    return ok(u) and ok(h) if at else ok(t)


def clean_machine(m):
    """One machine from a file or a request, checked; None when it cannot be used."""
    if not isinstance(m, dict) or not isinstance(m.get('name'), str) or not NAME_RE.fullmatch(m['name']):
        return None
    if not valid_target(m.get('target')):
        return None
    label = m.get('label') if isinstance(m.get('label'), str) and LABEL_RE.fullmatch(m['label'].strip() or '\x00') else None
    out = {'name': m['name'], 'label': (label or m['name']).strip(), 'target': m['target'],
           'os': m.get('os') if m.get('os') in OSES else ''}
    if m.get('keep_awake') is True:
        out['keep_awake'] = True
    if m.get('form') in FORMS:
        out['form'] = m['form']
        if m.get('manual_form') is True:
            out['manual_form'] = True
    if isinstance(m.get('root'), str) and 0 < len(m['root']) <= 400 and '\x00' not in m['root']:
        out['root'] = m['root']
    if isinstance(m.get('roam'), bool):  # may chats start anywhere in home, or only in the Claude folder. Missing: nobody chose it on this server
        out['roam'] = m['roam']
    for k in GRANTS:  # what the person allowed for this one computer. Missing: off
        if m.get(k) is True:
            out[k] = True
    if type(m.get('sub_max')) is int and 0 <= m['sub_max'] <= 1000:  # its own limit for chats that chats start (subchats.py). Missing: the one for all
        out['sub_max'] = m['sub_max']
    paired = m.get('paired')
    if (isinstance(paired, (int, float)) and not isinstance(paired, bool)) or (
        isinstance(paired, str) and 0 < len(paired) <= 64 and '\x00' not in paired
    ):
        out['paired'] = paired
    return out


def limited(m):
    """A machine from a copy that may be old: what someone may have turned off since then is off."""
    m = {k: v for k, v in m.items() if k not in GRANTS}
    return dict(m, roam=False) if 'roam' in m else m


def check_root(text, windows=False):
    """A Claude folder as Settings sends it: absolute or home-relative ('~', '~/Claude'), with no '..' and no NUL.
    Returns it tidied, or raises FleetError. The agent checks it again the same way (agent/sb.py check_root)."""
    if not isinstance(text, str) or not 0 < len(text.strip()) <= 400 or '\x00' in text:
        raise FleetError('Pick a Claude folder, like ~/Claude.')
    t = text.strip()
    parts = re.split(r'[\\/]+', t)
    if '..' in parts:
        raise FleetError('The Claude folder can\'t use "..".')
    if t == '~' or t.startswith(('~/', '~\\')):
        rest = [p for p in parts[1:] if p not in ('', '.')]
        return '~' + ('/' + '/'.join(rest) if rest else '')
    if windows:
        if not re.match(r'^[A-Za-z]:[\\/]', t) and not t.startswith('\\\\'):
            raise FleetError('The Claude folder has to be a full path, like C:\\Users\\you\\Claude or ~/Claude.')
        return str(PureWindowsPath(t))
    if not t.startswith('/'):
        raise FleetError('The Claude folder has to be a full path, like ~/Claude or /Users/you/Claude.')
    return str(PurePosixPath(t))


def log(msg):
    print(time.strftime('%Y-%m-%d %H:%M:%S'), msg, flush=True)


def helper_servers(origins, keys='off', port=8130):
    """Where each computer's helper reports: the poll's "servers" (docs/plans/2026-11-22-keys-phase-1-2.md, 3.8).

    With keys off this is the server's own addresses, as it always was. With keys on ("both" or "only"), this
    computer's own address comes first: on the home computer that is the server itself, at its `port`, and on a paired
    computer it is the node's forwarder into the tunnel, always at 8130 (_list_req picks which). A computer with neither is refused there at once, and its helper goes
    on to the next address. In "only" the addresses on the network are left out: nothing listens on them."""
    origins = [o for o in origins or [] if isinstance(o, str)]
    if keys not in ('both', 'only'):
        return origins
    own = f'http://127.0.0.1:{port}'
    return [own] + ([] if keys == 'only' else [o for o in origins if o.rstrip('/') != own])


def icon_of(m):
    """The machine's icon, from what it is (never from its name): a laptop, a desktop Mac, or a PC tower."""
    if m.get('form') == 'laptop':
        return 'laptop'
    if m.get('os') in ('windows', 'linux'):
        return 'tower'
    return 'desktop'


class FleetConfig:
    """The machine list, in the user's order, kept in ~/.config/switchboard/fleet.json. Settings and Add a machine
    both write here. On the first start it is seeded from the machines.json an earlier server wrote for the hub, so
    machines that were already set up keep working; with neither file, the list starts empty (Add a machine)."""

    def __init__(self, path, seed=None):
        self.path, self.seed = Path(path), Path(seed) if seed else None
        self.lock = threading.Lock()

    @staticmethod
    def _read(path):
        try:
            d = json.loads(Path(path).read_text(encoding='utf-8'))
        except (OSError, ValueError):
            return None
        rows = FleetConfig._rows(d)
        return None if rows is None else FleetConfig._clean(rows)

    @staticmethod
    def _clean(rows):
        out, seen = [], set()
        for r in rows:
            m = clean_machine(r)
            if m and m['name'] not in seen:
                seen.add(m['name'])
                out.append(m)
        return out

    @staticmethod
    def _rows(d):
        rows = d if isinstance(d, list) else d.get('machines') if isinstance(d, dict) else None
        return rows if isinstance(rows, list) else None

    def load(self):
        """The machines. Seeds the file the first time (ssh machines only: linked ones come back from the hub).

        A file that is there and cannot be read is not a first time (durable.load). Its last good copy is used, with
        every machine kept to its Claude folder that has a choice in it: the copy may be from before "Anywhere in home" was
        turned off. One without is told nothing, and keeps the limit it has. So does every one while there is no copy
        and the file only won't open: what was chosen is still in it.
        With no copy, the machines still come from the hub's file so they keep working, but that file knows nothing
        of folders or of "Anywhere in home", so they are kept to their Claude folders too, and the list is not
        written down until someone changes it in Settings."""
        # keep: Settings may never be saved again, so a good start is when the copy is made
        d, status = durable.load(self.path, None, (dict, list), check=lambda d: self._rows(d) is not None, keep=True)
        if status == durable.OK:
            return self._clean(self._rows(d))
        if status == durable.RECOVERED:
            rows = [limited(m) for m in self._clean(self._rows(d))]
            if durable.unopened(self.path):
                log('fleet.json could not be opened: its last good copy is in use, and the file is left as it is. '
                    'Computers with "Anywhere in home" set here are kept to their Claude folder until the file opens again.')
                return rows
            log('fleet.json could not be read: its last good copy is in use, and the damaged file is kept beside it. '
                'Computers with "Anywhere in home" set here are kept to their Claude folder until you turn it on again in Settings. '
                'Answering the questions of Claude, Antigravity and OpenCode chats is off on every computer until you turn it on again there. '
                'Antigravity sub-chats ask first again on every computer. '
                'Changes made to the file by hand since that copy are not in use: set them again in Settings.')
            try:
                self.save(rows)  # written down, so a restart does not turn it back on
            except OSError:
                pass
            return rows
        seeded = [m for m in (self._read(self.seed) or []) if not m['target'].startswith('node:')] if self.seed else []
        if status == durable.BROKEN and durable.shut(self.path):
            return seeded
        if status == durable.BROKEN:
            log('fleet.json could not be read and has no good copy. The computers the hub knows are kept, each in its own '
                'Claude folder ("Anywhere in home" off) until you set them again in Settings.')
            return [dict(m, roam=False) for m in seeded]
        try:
            self.save(seeded)
        except OSError:
            pass
        return seeded

    def save(self, machines, force=False):
        """force: a change the user made, which may start a list that was lost over again (durable.put).
        The copy beside it is of this list, not the one before: a removed machine is in neither."""
        with self.lock:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            durable.put(self.path, json.dumps({'machines': [clean_machine(m) for m in machines if clean_machine(m)]}, indent=1),
                        tmp=self.path.with_name(f'.{self.path.name}.{os.getpid()}.tmp'), fresh=True, force=force)


CHILD_WORK = 15 * 60      # a background chat whose turn is over still works while its subagents or commands wrote this recently
PARKED = 24 * 3600        # waiting on you longer than this, a chat is parked: muted, out of the badges
ACTIVITIES = ('held', 'needs', 'parked', 'working', 'stalled', 'quiet')
CACHES = ('warm', 'cold', 'unknown')


def _num(x):
    return float(x) if _isnum(x) and x > 0 else None


ROW_TIMES = ('mtime', 'active', 'last', 'last_ts', 'child_ts', 'started', 'archived', 'turn_started')


def clean_times(s):
    """A chat's row with every time in it a number (or None). The server compares and sorts chats by these, so one
    row with text in one of them (helpers up to 0.9.22 sent a Codex chat's last_ts as ISO 8601) failed History, the
    cleanup card and "Stop idle chats" for every chat on every computer."""
    bad = {k: s[k] for k in ROW_TIMES if s.get(k) is not None and not isinstance(s[k], (int, float))}
    if not bad:
        return s
    for k, v in bad.items():
        try:
            t = datetime.fromisoformat(v.strip().replace('Z', '+00:00'))
            bad[k] = (t if t.tzinfo else t.replace(tzinfo=timezone.utc)).timestamp()
        except (AttributeError, ValueError, OverflowError):
            bad[k] = None
    return dict(s, **bad)


# What agent/sb.py takes out of a question's card (ASK_HIDDEN_RE there), done here too for a computer whose helper is older.
ASK_BREAK_RE = re.compile('\r\n?|[\x0b\x0c\x1c-\x1f\x85\u2028\u2029]')
ASK_HIDDEN_RE = re.compile('[\x00-\x08\x0e-\x1b\x7f-\x84\x86-\x9f\u00ad\u061c\u180e\u200b\u200e\u200f\u202a-\u202e\u2060-\u206f'
                           '\ufeff\ufff9-\ufffb\U000e0000-\U000e007f]')
ASK_COMMAND_RE = re.compile(r'[\s\u200c\u200d\ufe00-\ufe0f]*!')


def _ask_clean(v):
    if isinstance(v, str):
        return ASK_HIDDEN_RE.sub('', ASK_BREAK_RE.sub('\n', v))
    return [_ask_clean(x) for x in v] if isinstance(v, list) else {k: _ask_clean(x) for k, x in v.items()} if isinstance(v, dict) else v


def clean_ask(ask):
    """A question's card as the apps may have it. They paste a ready-made answer into the chat and press Enter: so there are no
    keys in it, and none starts with '!', which Claude Code and Codex would run as a command. The card says when one is
    missing (#728). None for what is no card."""
    try:
        ask, out = _ask_clean(ask), []
    except RecursionError:
        return None
    if not isinstance(ask, dict):
        return None

    def bad(text):
        if isinstance(text, str) and ASK_COMMAND_RE.match(text):
            out.append(' '.join(text.split())[:60])
            return True
        return False
    if isinstance(ask.get('options'), list):
        ask['options'] = [o for o in ask['options'] if not (isinstance(o, dict) and bad(o.get('reply') or o.get('label')))]
        if ask.get('kind') == 'choose' and not ask['options']:
            ask['kind'] = 'open'
    if bad(ask.get('done_reply')):
        ask['done_reply'] = 'Done.'
    if isinstance(ask.get('fix'), dict) and bad(ask['fix'].get('alt_reply')):
        del ask['fix']['alt_reply']
    if out:
        ask['summary'] = f"{ask.get('summary') or 'A question is waiting.'} (One answer is left out, because the chat would run it as a command: {out[0]})"
    return ask


def _session_base(state, now):
    # Full list every five minutes, on reconnect and after any invalid reply.
    if (not state.get('online') or 'list_changes' not in (state.get('features') or [])
            or now >= state.get('_full_list_due', 0)):
        return {}
    base = {}
    for row in (state.get('sessions') or [])[:512]:
        encoded = json.dumps(row, sort_keys=True, separators=(',', ':')).encode()
        base[hashlib.sha256(encoded).hexdigest()[:32]] = encoded
    return base


def _expand_sessions(reply, base):
    if 'session_changes' not in reply:
        return reply
    changes = reply['session_changes']
    if not base or not isinstance(changes, list):
        raise ValueError('Expected a full chat list.')
    old = list(base.values())
    rows = []
    used = set()
    for item in changes:
        if isinstance(item, dict):
            rows.append(item)
        elif type(item) is int and 0 <= item < len(old) and item not in used:
            used.add(item)
            rows.append(json.loads(old[item]))
        else:
            raise ValueError('Invalid chat list reference.')
    return dict(reply, sessions=rows)


def clean_row(s):
    s = clean_times(s)
    return dict(s, ask=clean_ask(s['ask'])) if s.get('ask') is not None else s


def plain_count(v):
    """A count Codex writes as text ("2500.0000000000") without the zeros that say nothing: "2500", "12.5"."""
    return re.sub(r'\.?0+$', '', v) if isinstance(v, str) and re.fullmatch(r'-?\d+\.\d+', v) else v


def derive(s, now, skew=0.0, held=False, hook=None, updated=None):
    """The one answer every app shows for a chat (docs/specs/2026-10-14-live-state.md): `activity`, `cache`,
    `cold_at`, `heavy` and `working_since` (when its turn began, while it works and that is known), from the agent's raw
    signals, the guard's held messages and the latest hook ping.

    s: the session as its machine reported it. skew: seconds to add to the machine's timestamps to get the server's
    clock. hook: a ping newer than the machine's last answer ({'why': 'prompt'|'stop'|'wait', 'at', 'cold_at'}).
    updated: when the machine answered (server clock), for an older agent's cache_left. Returns the five fields."""
    t = lambda x: (_num(x) + skew) if _num(x) else None
    status, state, kind, turn = s.get('status'), s.get('state'), s.get('kind'), s.get('turn_open')
    active = t(s.get('active')) or t(s.get('mtime')) or now
    # Not the transcript's mtime when there is better: an idle Claude Code touches its transcript about hourly with
    # nothing new in it, which kept a chat that did nothing for a day from ever looking stalled.
    said = max(t(s.get('active')) or 0, t(s.get('last_ts')) or 0) or t(s.get('mtime')) or 0
    progress = max(said, t(s.get('child_ts')) or 0)
    gone = status in ('stopped', 'done')
    waiting = not gone and (status == 'waiting' or (state == 'blocked' and status not in (None, 'busy')))
    working = not gone and (status == 'busy' or state == 'running' or turn is True)
    if turn is False and kind == 'interactive':
        working = False  # Claude Code says busy while a terminal chat's background shells run, though its turn is over
    elif turn is False and kind == 'background' and not (t(s.get('child_ts')) and now - t(s.get('child_ts')) < CHILD_WORK):
        # the same for a background chat: a server it started and left running keeps it "busy" for days. Its
        # subagents or commands still writing keep it working.
        working = False
    why = (hook or {}).get('why')
    if why == 'prompt' and not gone:
        waiting, working = False, True
        progress = max(progress, hook.get('at') or 0)
    elif why == 'stop':
        waiting, working = False, False
    elif why == 'wait' and not gone:
        waiting = True
    if held:
        activity = 'held'
    elif waiting:
        activity = 'parked' if now - active > PARKED else 'needs'
    elif working:
        activity = 'stalled' if progress and now - progress > STALLED else 'working'
    else:
        activity = 'quiet'
    if hook and _num(hook.get('cold_at')) and not (_num(hook.get('at')) and hook['cold_at'] - hook['at'] > 3720):
        cold_at = hook['cold_at']  # never more than an hour (and a reply's length) past the ping itself
    elif 'cache_expires_at' in s:
        cold_at = t(s.get('cache_expires_at'))
    elif _num(s.get('cache_left')) and _num(updated):  # an older agent: its seconds left when it answered
        cold_at = updated + s['cache_left']
    else:
        cold_at = None
    if cold_at:
        cache = 'warm' if cold_at > now else 'cold'
    elif 'cache_expires_at' not in s and s.get('cold'):
        cache = 'cold'  # an older agent knew it was cold, but not since when
    else:
        cache = 'unknown'
    since = t(s.get('turn_started')) or (_num(hook.get('at')) if why == 'prompt' else None)
    return {'activity': activity, 'cache': cache, 'cold_at': round(cold_at, 3) if cold_at else None,
            'heavy': (s.get('ctx') or 0) >= GUARD_CTX,
            'working_since': round(since, 3) if since and activity == 'working' else None}


def mark_age(s, now, *, owned=False):
    """Older (stale) sessions stay out of the way by default; stalled ones say busy, but nothing has happened for hours."""
    quiet = now - max(s.get('mtime') or 0, s.get('active') or 0)
    stalled = s['activity'] == 'stalled' if 'activity' in s else s.get('status') == 'busy' and quiet > STALLED
    is_open = bool(s.get('kind')) and s.get('status') not in (None, 'stopped') and not stalled
    idle = now - (s.get('active') or s.get('mtime') or now)
    if not owned:
        s = dict(s)
    s.update(stale=idle > (STALE_OPEN if is_open else STALE_CLOSED), stalled=stalled)
    return s


def ssh_transport(target, req, timeout):
    import os
    import tempfile
    fd, log_path = tempfile.mkstemp(prefix='sb-ssh-', suffix='.log')
    os.close(fd)
    try:
        try:
            r = subprocess.run(['ssh', '-T', '-E', log_path, '-o', 'LogLevel=VERBOSE', '-i', os.path.expanduser(KEY),
                                '-o', 'BatchMode=yes', '-o', 'IdentitiesOnly=yes', '-o', 'ConnectTimeout=5',
                                '-o', 'ServerAliveInterval=5', target],
                               input=json.dumps(req), capture_output=True, timeout=timeout,
                               # not the server's own encoding: under LANG=C one accent in a chat title failed the machine
                               encoding='utf-8', errors='replace')
        except subprocess.TimeoutExpired:
            raise MaybeDelivered('timed out')
        out = r.stdout.strip()
        if not out:
            try:
                log_text = Path(log_path).read_text(encoding='utf-8', errors='replace')
            except OSError:
                log_text = ''
            ssh_lines = [l.strip() for l in log_text.splitlines() if l.strip() and not l.startswith(('debug1:', 'debug2:', 'debug3:', 'OpenSSH_'))]
            err = (r.stderr or '').strip().splitlines()
            msg = next((l for l in ssh_lines if any(w in l for w in SSH_BEFORE)),
                       ssh_lines[-1] if ssh_lines else (err[-1] if err else f'ssh exited {r.returncode}'))
            # Only ssh's own -E log with exit 255 can prove nothing ran there; remote 127/255 or a shared mux may have arrived.
            never = r.returncode == 255 and not ssh_log_midway(log_text)
            raise (OSError if never else MaybeDelivered)(msg)
        try:
            return json.loads(out.splitlines()[-1])
        except ValueError:  # it ran, and said something that is not an answer
            raise MaybeDelivered('its answer could not be read')
    finally:
        try:
            os.unlink(log_path)
        except OSError:
            pass


def reviewable(session):
    asks = session.get('asks')
    if session.get('kind') != 'background' or not isinstance(asks, list) or len(asks) != 1:
        return None
    a = asks[0]
    if (not isinstance(a, dict) or a.get('tool') != 'Bash' or a.get('kind') != 'permission'
            or a.get('choices') != ['allow', 'deny'] or any(a.get(k) for k in ('more', 'cut', 'hidden'))
            or not all(isinstance(a.get(k), str) and a[k].strip() and a[k].isprintable()
                       for k in ('review', 'id', 'line', 'folder'))):
        return None
    return a


def matching_permissions(machines):
    groups, seen, ambiguous = {}, set(), set()
    for m in machines:
        if not m.get('online') or m.get('agents_ok') is False or 'answer' not in (m.get('features') or []):
            continue
        for s in m.get('sessions') or []:
            identity = (m['name'], s.get('sid'))
            if not isinstance(identity[1], str) or not identity[1]:
                continue
            if identity in seen:
                ambiguous.add(identity)
                continue
            seen.add(identity)
            a = reviewable(s)
            if not a:
                continue
            key = a['review'], a['line'], a['folder']
            groups.setdefault(key, []).append(dict(machine=m['name'], sid=s['sid'], id=a['id'],
                review=a['review'], command=a['line'], folder=a['folder'], title=s.get('title') or s['sid']))
    clean = ([r for r in rows if (r['machine'], r['sid']) not in ambiguous] for rows in groups.values())
    return [rows for rows in clean if len(rows) > 1]


class Forecast:
    """Keep one baseline and latest point per account and plan window."""
    def __init__(self):
        self.rows = {}
        self.lock = threading.Lock()

    def read(self, account, limits, now, provider="claude", group=""):
        estimates = []
        with self.lock:
            for window, key, duration in [('five', 'five_hour', FIVE_HOURS), ('week', 'seven_day', WEEK)]:
                pct, end, at = limits.get(key), limits.get(key + '_reset'), limits.get(key + '_seen', limits.get('updated'))
                if not (_num(end) and _num(at) and end - duration <= at <= now < end
                        and now - at <= LIMITS_FRESH and _isnum(pct) and 0 <= pct <= 100):
                    continue
                slot = (provider, account, group, window)
                reset, start, base, last, prev, changed = self.rows.get(slot, (end, at, pct, at, pct, at))
                if at < last:
                    continue
                # Frequent polls must not keep an old pace alive while usage stays flat.
                if end != reset or pct < prev or (last == at and prev != pct) or (pct == prev and at - changed >= 900):
                    start, base = at, pct
                if end != reset or pct != prev or start == at:
                    changed = at
                self.rows[slot] = end, start, base, at, pct, changed
                if pct == 100:
                    eta = at
                elif at - start >= 900 and pct > base:
                    eta = at + (100 - pct) * (at - start) / (pct - base)
                else:
                    continue
                if eta < end and (eta > now or pct == 100):
                    estimates.append(dict(account=account, provider=provider, group=group, window=window, reset=end, at=eta,
                                          first=start, last=at, reached=pct == 100))
        return min(estimates, key=lambda x: x['at'], default=None)


class Fleet:
    def __init__(self, machines=(), transport=ssh_transport, clock=time.time):
        self.clock = clock
        machines = [m for m in (clean_machine(x) or (x if isinstance(x, dict) and x.get('name') else None) for x in machines) if m]
        self.machines = {m['name']: dict(m) for m in machines}
        self.order = [m['name'] for m in machines]
        self.transport = transport
        self.forecast = Forecast()
        self._poll_serial = 0
        self._published = {}
        self._publish_locks = weakref.WeakValueDictionary()
        self.account_epochs = {}
        self.selection_epochs = {}
        self.selection_serial = 0
        self.state = {n: self._blank() for n in self.order}
        self.lock = threading.Lock()
        self.history = None  # a WeekHistory, attached by the server: the week's samples for the iPhone widgets
        self._histories = {}  # another Claude Code account's WeekHistory, made beside the default one (history_for)
        self.node_links = {}  # linked machine -> when the hub says its current link came up (nodes.sync)
        self.last_sync = 0  # serial of the latest processed hub request, including failures
        self.node_offline = {}  # machine -> expiry of the hub's explicit offline report
        self.links_at = float('-inf')  # when the hub last said who is linked
        self.unlinked = set()  # linked machines the hub no longer lists (nodes.sync): not asked until it does again
        self.usage_open_until = 0
        self._account_busy = threading.Lock()  # one Refresh of the account's usage report at a time
        self._held = {}  # machine: the highest weekly number an agent from before merged limits has shown (limits)
        self.on_change = None  # called with a machine's name when what it reports changed (the server's live updates)
        self.on_save = None  # called with the machine list after it changed (the server writes fleet.json and the hub's file)
        self.by_user = True  # whether the change being saved is one the user made (False: a machine reported it)
        self.closed = False  # fleet.json was lost: machines that link from now on are kept to their Claude folders
        self.servers = []  # the server's own addresses, told to each machine's agent (where its hooks report)
        self.own_machine = lambda: None  # the name the hub has for this home computer (nodes.own_machine)
        self.keys = 'off'  # server.json's "keys" (keys.py): with keys on, helpers report to 127.0.0.1 first
        self.port = 8130   # the server's own port, for that address
        self.budget_view = None  # set by the server: the usage budget's status, sent with every poll (budget.py)
        self.options = None  # set by the server: the opt-in settings, sent with every poll (options.py)
        self.options_wait = ()  # ... and the ones nobody chose there yet, which aren't in it
        self.asked = None  # set by the server: marks the chats that stopped with a question still open (features.Reaper)
        self.hider = None  # set by the server: makes hide(key, row), true for a chat the lists leave out (features.Started)
        self.compact_at = None  # ... and the compact window that goes with setup_compact_window
        self._digest = {}
        self._full_list_due = {}
        self._odd_lists = {}  # machine -> consecutive partial polls missing each chat
        self._late = {}  # machine: polls in a row that reached it and got no answer in time (_slow)
        self._looks, self._looked = weakref.WeakValueDictionary(), {}  # look: a lock for each machine, and when its last one began
        # What each chat used this week ("Most used this week"): the week's start as the last poll knew it, each
        # machine's last answer (kept for the week, so a machine that is offline still counts), and what was asked.
        self._since, self.spend, self._spend_asked, self.spend_mem = None, {}, {}, None
        self.known, self.known_mem, self._known_saving = {}, None, threading.Lock()  # keep_known
        self._spend_saving = threading.Lock()  # one writer of the file at a time, each writing what is true then
        self._save_lock = threading.Lock()  # saves go out one at a time, each with the list as it is then
        self._stopped = {}  # (machine, sid): when Stop succeeded; shown stopped at once, not at the next poll
        self._slept = {}  # the same, kept for STOP_KEEP seconds whatever the lists say (stopped_at)

    STOP_KEEP = 120  # seconds the time of a stop is known (sleep.py JUST looks back 60)
    STOP_HOLD = 20  # seconds a stop shows before the machine's own list agrees (claude stop can lag a poll)

    def mark_stopped(self, name, sid, on=True):
        """A chat was just stopped (or, on=False, started again): the board shows it at once."""
        with self.lock:
            now = self.clock()
            for k in [k for k, t in self._stopped.items() if now - t > self.STOP_HOLD]:  # chats that never came back
                del self._stopped[k]
            if on:
                self._stopped[(name, sid)] = now
                self._slept = {k: t for k, t in self._slept.items() if now - t <= self.STOP_KEEP}
                self._slept[(name, sid)] = now
            else:
                self._stopped.pop((name, sid), None)
                self._slept.pop((name, sid), None)

    def stopped_at(self, name, sid):
        """When a stop of this chat went through here, while that is still remembered: also after its computer's own list
        says so too (_overlay forgets it then)."""
        with self.lock:
            return self._slept.get((name, sid))

    def _overlay(self, n, s, now):
        t = self._stopped.get((n, s.get('sid')))
        if t is None:
            return s
        if now - t > self.STOP_HOLD or s.get('status') in ('stopped', 'done') or \
                (not s.get('kind') and self.state[n].get('agents_ok') is not False):
            self._stopped.pop((n, s.get('sid')), None)
            return s
        return dict(s, status='stopped')

    @staticmethod
    def _clean_agent_features(raw):
        if not isinstance(raw, dict):
            return {}
        out = {}
        for ag, feats in raw.items():
            if isinstance(ag, str) and ag and isinstance(feats, list):
                out[ag] = [f for f in feats if isinstance(f, str)]
        return out

    @staticmethod
    def _blank():
        return {'online': None, 'error': None, 'sessions': [], 'replaced': [], 'limits': None, 'account': None, 'updated': None, 'as_of': None, 'skew': 0.0, 'root': None, 'home_work': None,
                'launcher': None, 'mem': None, 'disk': None, 'features': [], 'agent_features': {}, 'versions': None, 'models': None, 'setup': [], 'root_set': None, 'root_suggest': None, 'agents_ok': True, 'boot': None, 'accounts': []}

    def config(self):
        """The machine list as saved: in order, without what the machines report."""
        with self.lock:
            return [dict(self.machines[n]) for n in self.order]

    def replace(self, rows):
        """The list as its file holds it, in place of the one in use. What is known of a computer on both stays."""
        with self.lock:
            self.machines = {m['name']: dict(m) for m in rows}
            self.order = [m['name'] for m in rows]
            self.state = {n: self.state.get(n) or self._blank() for n in self.order}
            self._digest = {n: d for n, d in self._digest.items() if n in self.machines}
            for cache in (self._full_list_due, self._odd_lists, self._held, self._published, self._late, self._looked):
                for name in cache.copy().keys() - self.machines.keys():
                    cache.pop(name, None)

    def _saved(self, by_user=True):
        if self.on_save:
            with self._save_lock:  # two quick edits: the later save always carries both
                self.by_user = by_user
                try:
                    self.on_save(self.config())
                except Exception:
                    pass
                finally:
                    self.by_user = True

    def add_machine(self, m, save=True, by_user=True):
        """A machine added in Settings, or linked through the hub (nodes.py): polled from the next round on. One that is
        already on the list keeps its name for it (the user may have renamed it). True when something changed."""
        m = clean_machine(dict(m, roam=False) if self.closed and not by_user and isinstance(m, dict) else m)
        if m is None:
            raise FleetError('That computer needs a short id (a-z, 0-9) and an address.')
        with self.lock:
            if m['name'] in self.machines:
                return False
            if len(self.order) >= MACHINES_MAX:
                raise FleetError(f'Switchboard can keep up to {MACHINES_MAX} computers.')
            self.state[m['name']] = self._blank()
            self.machines = dict(self.machines, **{m['name']: m})
            self.order = self.order + [m['name']]
        if save:
            self._saved(by_user)
        return True

    def drop_machine(self, name, save=True):
        """A machine removed in Settings, or unpaired from the hub, leaves the list."""
        with self.lock:
            if name not in self.machines:
                return False
            self.order = [n for n in self.order if n != name]
            self.machines = {k: v for k, v in self.machines.items() if k != name}
            self.state.pop(name, None)
            self.account_epochs[name] = self.account_epochs.get(name, 0) + 1
            self.selection_epochs.pop(name, None)
            for cache in (self._full_list_due, self._odd_lists, self._held, self._published, self._late, self._looked, self._digest):
                cache.pop(name, None)
            self.unlinked.discard(name)
        if save:
            self._saved()
        return True

    def restore_label(self, name, current, previous):
        if not isinstance(previous, str) or not LABEL_RE.fullmatch(previous):
            raise FleetError('The previous name is unavailable.')
        with self.lock:
            row = self.machines.get(name)
            if not row or row.get('label') not in (current, previous):
                raise FleetError('This computer was renamed elsewhere.')
            self.machines = dict(self.machines, **{name: dict(row, label=previous)})
        self._saved()

    def set_awake(self, name, on):
        if type(on) is not bool:
            raise FleetError('Choose on or off.')
        return self._edit(name, keep_awake=on)

    def set_form(self, name, form):
        if form not in (*FORMS, 'auto'):
            raise FleetError('Choose a kind of computer.')
        return self._edit(name, form=None if form == 'auto' else form, manual_form=form != 'auto')

    def rename(self, name, label):
        label = label.strip() if isinstance(label, str) else ''
        if not LABEL_RE.fullmatch(label or '\x00'):
            raise FleetError('A name has to be 1 to 40 characters.')
        return self._edit(name, label=label)

    def set_root(self, name, root):
        """The machine's Claude folder, checked for its own system: Windows takes C:\\... and \\\\server\\share,
        the others take /..., and every system takes ~ and ~/...."""
        with self.lock:
            os_ = (self.machines.get(name) or {}).get('os')
        return self._edit(name, root=check_root(root, windows=os_ == 'windows'))

    def set_roam(self, name, on, by_user=True):
        """Whether chats on the machine may start anywhere in its home folder, or only in its Claude folder."""
        if not isinstance(on, bool):
            raise FleetError('roam is true or false')
        with self.lock:
            old = self.machines.get(name)
            if old is None:
                return False
            new = dict(old, roam=on)
            if new == old:
                return False
            self.machines = dict(self.machines, **{name: new})
        self._saved(by_user)
        return True

    def note_paired(self, name, paired, reset=False):
        """Record the hub's `paired` marker for a linked computer. When another pairing took over the same name
        (a different `paired` value, or returning after being unlinked), reset `roam` and per-computer `GRANTS`
        back to their safe off values (#706). Same pairing keeps its choices across restarts."""
        if paired is not None and not ((isinstance(paired, (int, float)) and not isinstance(paired, bool)) or (
            isinstance(paired, str) and 0 < len(paired) <= 64 and '\x00' not in paired
        )):
            paired = None
        with self.lock:
            old = self.machines.get(name)
            if old is None or not str(old.get('target') or '').startswith('node:'):
                return False
            different = (paired is not None and old.get('paired') is not None and old.get('paired') != paired) or reset
            new = dict(old)
            if different:
                for k in GRANTS:
                    new.pop(k, None)
                if new.get('roam') is not False:
                    new['roam'] = False
            if paired is not None:
                new['paired'] = paired
            if new == old:
                return False
            self.machines = dict(self.machines, **{name: new})
        if different:
            log(f'{name}: new pairing detected; reset roam and per-computer answer grants to off')
        self._saved(by_user=False)
        return True

    def set_answers(self, name, key, on, by_user=True):
        """One of GRANTS: whether the questions of the machine's chats of one agent may be answered from Switchboard, or Antigravity
        sub-chats start there without asking. Off until a person turns it on for that one machine. True when it changed."""
        if not isinstance(on, bool):
            raise FleetError(f'{key} is true or false')
        with self.lock:
            old = self.machines.get(name)
            if old is None or bool(old.get(key)) is on:
                return False
            new = {k: v for k, v in old.items() if k != key}
            self.machines = dict(self.machines, **{name: dict(new, **{key: True}) if on else new})
        self._saved(by_user)
        return True

    def set_sub_max(self, name, n):
        """How many chats that other chats started may work on this machine: 0 for no limit, None for the same as everywhere."""
        if n is not None and not (type(n) is int and 0 <= n <= 1000):
            raise FleetError('sub_max is 1 to 1000, 0 for no limit, or null for the same as on the others.')
        with self.lock:
            old = self.machines.get(name) or {}
            if not old or old.get('sub_max') == n:
                return False
            self.machines = dict(self.machines, **{name: dict({k: v for k, v in old.items() if k != 'sub_max'}, **({} if n is None else {'sub_max': n}))})
        self._saved()
        return True

    def _edit(self, name, **kw):
        with self.lock:
            old = self.machines.get(name)
            if old is None:
                raise FleetError('unknown computer')
            if all(old.get(k) == v for k, v in kw.items()):
                return False
            self.machines = dict(self.machines, **{name: dict(old, **kw)})
        self._saved()
        return True

    def reorder(self, names):
        with self.lock:
            if not isinstance(names, list) or not all(isinstance(n, str) for n in names) or sorted(names) != sorted(self.order):
                raise FleetError('The new order has to name every computer once.')
            if names == self.order:
                return False
            self.order = list(names)
        self._saved()
        return True

    def learn(self, name, r):
        """What a machine says about itself (its OS, laptop or desktop, the folder its sessions start in) is kept with
        it, so its icon and folder are right even while it is offline. A folder set in Settings is never replaced."""
        info = {}
        if r.get('os') in OSES:
            info['os'] = r['os']
        dev = r.get('device') if isinstance(r.get('device'), dict) else {}
        if dev.get('os') in OSES:
            info['os'] = dev['os']
        if dev.get('form') in FORMS:
            info['form'] = dev['form']
        with self.lock:
            old = self.machines.get(name)
            if old is None:
                return False
            if old.get('manual_form'):
                info.pop('form', None)
            elif 'device' in r and 'form' not in info and old.get('form'):
                info['form'] = None
            # an agent from before fleet.json says nothing of where its folder came from: the folder it uses is it
            if not old.get('root') and isinstance(r.get('root'), str) and r['root'] and r.get('root_set') is not False:
                info['root'] = r['root']
            new = dict(old, **info)
            if new == old:
                return False
            self.machines = dict(self.machines, **{name: new})
        self._saved(by_user=False)
        return True

    def _list_req(self, m):
        """The poll. It tells the agent the name the server knows it by, its folder and where to report, so nothing
        about a machine has to be set up on the machine itself."""
        req = {'verb': 'list', 'as': m['name']}
        if 'keep_awake' in m:
            req['keep_awake'] = False
            if m.get('keep_awake') is True:
                with self.lock:
                    sessions = self.state.get(m['name'], {}).get('sessions') or []
                    working = any(self._live(m['name'], s, self.clock()).get('activity') == 'working' for s in sessions)
                req['keep_awake'] = working or m['target'] == 'node:' + str(self.own_machine() or '')
        if getattr(self, 'master_disk', False) or self.clock() < getattr(self, 'master_disk_until', 0):
            req['master_disk'] = True
        counters = getattr(self, 'master_counters', {}).get(m['name'])
        if counters:
            req['master_counters'] = counters
        if m.get('root'):
            req['root'] = m['root']
        if isinstance(m.get('roam'), bool):  # nobody chose it here: the computer keeps the limit it has (#597)
            req['roam'] = m['roam']
        req.update({k: True for k in (*ANSWERS, REMOTE_RUN) if m.get(k) is True})  # a helper that isn't told so has it off
        never_ask = getattr(self, 'never_ask', None)
        sub_ask = getattr(self, 'sub_ask', None)
        if isinstance(never_ask, dict):
            req['never_ask'] = dict(never_ask)
            req['sub_ask'] = not all(never_ask.values())
            if never_ask.get('antigravity', True) and AGY_FREE in ((self.state.get(m['name']) or {}).get('features') or []):
                req[AGY_FREE] = True  # an older helper knows only agy_free: let Antigravity sub-chats run without asking
        elif isinstance(sub_ask, bool):
            req['sub_ask'] = sub_ask
            if not sub_ask and AGY_FREE in ((self.state.get(m['name']) or {}).get('features') or []):
                req[AGY_FREE] = True
        elif m.get(AGY_FREE) is True:
            req[AGY_FREE] = True
        most = getattr(self, 'sub_limits', None)
        if most:  # the numbers its tools name to a chat (agent/sb.py limits_say). The server is what holds chats to them
            req['sub_limits'] = {'chat': most['chat'], 'computer': m.get('sub_max', most['computer']), 'all': most['all']}
        port = getattr(self, 'port', 8130)
        if port != 8130 and m.get('target') != f'node:{self.own_machine()}':
            port = 8130  # not this home computer: 8130 is what its node listens on, whatever port the server has here
        servers = helper_servers(self.servers, getattr(self, 'keys', 'off'), port)
        if servers:
            req['servers'] = servers
            # When keys are off and this server started with no prefs.json (new or lost data folder, #598), tell the
            # helper not to overwrite addresses it already saved from an established server until setup finishes here.
            if getattr(self, 'servers_unset', False) and getattr(self, 'keys', 'off') == 'off':
                req['servers_unset'] = True
        if getattr(self, 'summary_model', None):
            req['summary_model'] = self.summary_model
        wait = getattr(self, 'options_wait', ())
        part = bool(wait) and OPTIONS_PART in ((self.state.get(m['name']) or {}).get('features') or [])
        # The opt-in settings (options.py), each true or false. A helper that knows `options_part` leaves what isn't named as
        # it is. An older one turns that off, so it hears nothing until all of them are chosen.
        if isinstance(getattr(self, 'options', None), dict) and (part or not any(k in wait for k in options_mod.KEYS)):
            req['options'] = dict(self.options)
            if part:
                req['options_part'] = True
            if getattr(self, 'compact_at', None):  # where long chats compact; an older helper knows only 300k
                req['compact_at'] = self.compact_at
        view = getattr(self, 'budget_view', None)  # the usage budget's status, cached by the agent for its hooks
        if view:
            try:
                b = view()
            except Exception:
                b = None
            if b:
                req['budget'] = b
        age = self._account_ask(m['name'])
        if age:
            req['usage'] = {'max_age': age}  # this machine's turn to ask Claude Code for the account's usage report
        by = self._account_ask_others(m['name'])
        if by:
            req['usage_by'] = by  # ... and for each other account it is this machine's turn for
        views = getattr(self, 'budget_views', None)  # each other account's own budget, for that account's hooks
        if views:
            mine = [a for a in self.accounts_of(m['name']) if a != ACCOUNT_DEFAULT]
            try:
                b = views(mine) if mine else None
            except Exception:
                b = None
            if b:
                req['budgets'] = b
        said = self._said_req(m['name'])
        if said:
            req['said'] = said  # each account's own usage report, for the machines that did not ask for it themselves
        since = self._spend_ask(m['name'])
        if since:
            req['spend'] = {'since': since}  # what each chat used since the week began, on the machine's own clock
        return req

    def keep_spend(self, path):
        """Keep the machines' answers in this file, so a restart does not forget a machine that is offline."""
        with self.lock:
            self.spend_mem = durable.Memory(path, self._take_spend, keep=True, indent=None)
            self.spend_mem.open()

    def _take_spend(self, d, status):  # under the lock
        if status in (durable.RECOVERED, durable.BROKEN) and not self.spend:
            log('spend.json could not be read: ' + ('its last good copy is in use' if d is not None else 'the computers are asked again'))
        got = {n: clean_spend(r) for n, r in (d or {}).items() if n in self.machines}
        self.spend = {n: r for n, r in got.items() if r and 'total' in r and 'since' in r}

    def _spend_ask(self, name):
        """The week's start on this machine's clock when it is its turn to say what its chats used, else None: every
        SPEND_EVERY, at once when the week changed, and at every poll while it is still reading its transcripts."""
        now = self.clock()
        with self.lock:
            st = self.state.get(name) or {}
            week = self._since
            if not week or SPEND_FEATURE not in (st.get('features') or []):
                return None
            last = self._spend_asked.get(name)
            if last and last['week'] == week and not last.get('more') and 0 <= now - last['at'] < SPEND_EVERY:
                return None
            self._spend_asked[name] = {'week': week, 'at': now}
            return round(week - (st.get('skew') or 0.0), 1)

    def _spend_got(self, name, said, now):
        """A machine's answer to the ask above. One that is still reading says only `more`: what it said before stands."""
        r = clean_spend(said)
        with self.lock:
            asked = self._spend_asked.get(name)
            if r is None or not asked or name not in self.machines:
                return
            if self.spend_mem and not self.spend_mem.open():
                self._spend_asked.pop(name, None)
                return  # dropped: it is asked again at the next poll
            if 'total' not in r:
                asked['more'] = bool(r.get('more'))
                return
            new = dict(r, since=asked['week'], at=now)  # the week as the server counts it, not the machine's clock
            old = self.spend.get(name)
            self.spend[name] = new
            same = old and {k: v for k, v in old.items() if k != 'at'} == {k: v for k, v in new.items() if k != 'at'}
            keep = self.spend_mem is not None and (not same or self.spend_mem.dirty)
        if keep:
            # Machines answer side by side. Each writer takes its copy only once it is its turn, or an older copy
            # written last would drop the machine that answered in between.
            with self._spend_saving:
                with self.lock:
                    now = dict(self.spend)
                try:
                    self.spend_mem.save(now)
                except OSError:
                    pass

    def spend_view(self, account=None):
        """What the machines said their chats used this week: {since, reports: {machine: answer}, able, machines,
        pending}. An answer for another week (the reset moved on while its machine was away) is left out. `able`
        counts machines whose agent can answer, `pending` those online that have not finished their first count."""
        with self.lock:
            week = self._since
            if self.spend_mem is None or self.spend_mem.open():
                for n in [n for n in self.spend if n not in self.machines]:
                    del self.spend[n]  # unpaired
            reports = {n: r for n, r in self.spend.items() if week and abs(r['since'] - week) <= RESET_SLACK}
            if account is not None:  # one account's chats and total only (a report from before accounts: all default)
                reports = {n: spend_of(r, account) for n, r in reports.items()}
            can = [n for n in self.order if SPEND_FEATURE in (self.state[n].get('features') or [])]
            pending = [n for n in can if n not in reports and self.state[n].get('online')]
            return {'since': week, 'reports': reports, 'able': len(set(can) | set(reports)), 'machines': len(self.order),
                    'pending': len(pending)}

    def _poll_one(self, name, timeout, count=True, expected=None):
        with self.lock:
            m = self.machines.get(name)
            row = self.state.get(name)
            if expected is not None and row is not expected:
                return
            self._poll_serial += 1
            serial = self._poll_serial
            gate = self._publish_locks.setdefault(name, threading.Lock())
        if m is None or row is None:  # unpaired while the round ran
            return
        if name in self.unlinked and m['target'].startswith('node:'):  # the hub does not list it: there is nobody to ask (nodes.sync says so, and why)
            return
        asked = self.clock()  # live guesses older than this are settled by the answer (server.App overlay)
        r, invalid_delta = None, False
        try:
            req = self._list_req(m)
            with self.lock:
                prior = dict(self.state.get(name) or {}, _full_list_due=self._full_list_due.get(name, 0))
            base = _session_base(prior, asked)
            if base:
                req['known_sessions'] = list(base)
            r = self.transport(m['target'], req, timeout)
            if not isinstance(r, dict):
                raise OSError('its answer could not be read')
            if not r.get('ok'):
                raise OSError(r.get('error') or 'list failed')
            try:
                r = _expand_sessions(r, base)
                got_rows = r.get('sessions')
                if not isinstance(got_rows, list):
                    if prior.get('sessions'):
                        raise ValueError('Incomplete chat list.')
                    got_rows = []
                valid = [x for x in got_rows if isinstance(x, dict)
                         and isinstance(x.get('sid'), str) and x['sid']]
                partial = len(valid) != len(got_rows)
                if partial:
                    if not valid:
                        raise ValueError('The computer sent an unreadable chat list.')
                    invalid_delta = True
                    r = dict(r, sessions=valid)
            except ValueError:
                invalid_delta = True
                raise
            got = self.clock()
            sent = _num(r.get('clock')) or _num(r.get('now'))  # the machine's own clock as it answered
            # only rows and limits of the right shape: one machine's odd answer never breaks the list for the others
            rows = lambda k: [clean_row(s) for s in r[k] if isinstance(s, dict)] if isinstance(r.get(k), list) else []
            upd = {'online': True, 'slow': partial, 'error': None, 'sessions': rows('sessions'), 'replaced': rows('replaced'),
                   'limits': r.get('limits') if isinstance(r.get('limits'), dict) else None,
                   'account': clean_account(r.get('account')),
                   'updated': time.time(), 'as_of': got, 'skew': round(got - sent, 3) if sent else 0.0, 'root': r.get('root'), 'home_work': r.get('home_work'), 'launcher': r.get('launcher'), 'mem': r.get('mem'),
                   'disk': r.get('disk') if isinstance(r.get('disk'), dict) else None,
                   'features': r.get('features') if isinstance(r.get('features'), list) else [],
                   'agent_features': self._clean_agent_features(r.get('agent_features')), 'asked': asked,
                   'versions': r.get('versions') if isinstance(r.get('versions'), dict) else None,
                   'models': r.get('models') if isinstance(r.get('models'), dict) else None,
                   'setup': [i for i in r.get('setup') or [] if isinstance(i, dict) and i.get('id')][:12],
                   'compact': options_mod.compact_seen(r.get('compact')),
                   'root_set': r.get('root_set') if isinstance(r.get('root_set'), bool) else None,
                   'roam': r.get('roam') if isinstance(r.get('roam'), bool) else None,
                   'answer_file': r.get('answer_file') is True,
                   'awake_state': r.get('awake_state') if isinstance(r.get('awake_state'), dict) and r['awake_state'].get('state') in ('held', 'battery', 'unavailable', 'off') else None,
                   'root_suggest': r.get('root_suggest') if isinstance(r.get('root_suggest'), str) else None,
                   # False: Claude Code there could not be asked what runs, so no row's kind or status says
                   # anything (a chat with neither is not a stopped one). An agent that never says is believed.
                   'agents_ok': r.get('agents_ok') is not False,
                   'accounts': clean_accounts(r.get('accounts')),
                   **{a: clean_acp(r.get(a), a) for a in ACP}, 'agent_setup': clean_setup(r.get('agent_setup')),
                   'boot': self._boot(name, got, r.get('up'))}
        except Exception as exc:
            r, failure = None, exc
        # Apply one computer's answer as a unit, after all remote work. Wall
        # time may repeat or move backwards, and the name can be paired again.
        with gate:
            with self.lock:
                if (self.state.get(name) is not row or serial <= self._published.get(name, 0)
                        or (self.machines.get(name) or {}).get('target') != m['target']):
                    return
                self._published[name] = serial
                if r is not None:
                    misses = {}
                    if partial:
                        ids = {x['sid'] for x in valid}
                        previous = self._odd_lists.get(name, {})
                        for item in row.get('sessions') or []:
                            sid = item.get('sid') if isinstance(item, dict) else None
                            if not isinstance(sid, str) or not sid or sid in ids:
                                continue
                            n = previous.get(sid, 0) + int(count)
                            if n <= ODD_LISTS:
                                misses[sid] = n
                                upd['sessions'].append(item)
                        partial = upd['slow'] = bool(misses)
                    self._odd_lists[name] = misses
                if invalid_delta:
                    self._full_list_due.pop(name, None)
            if r is None:
                linked = m['target'].startswith('node:') and self._linked(name)
                late = isinstance(failure, (MaybeDelivered, Busy, subprocess.TimeoutExpired))
                if invalid_delta or (linked and not isinstance(failure, LinkDown) and (not late or not row.get('online'))):
                    # A bad list or a missed read through a live link is not an empty or offline computer.
                    uncertain = {'online': None, 'error': None} if linked and not row.get('online') else {}
                    self.store(name, dict(uncertain, slow=True), poll_row=row)
                    return
                if self._slow(name, failure, count):
                    if self._late.get(name, 0) >= SLOW_POLLS:
                        self.store(name, {'slow': True}, poll_row=row)
                    elif isinstance(failure, Busy) and row.get('slow'):
                        self.store(name, {'slow': False}, poll_row=row)
                    return
                upd = {'online': False, 'slow': False, 'error': _short(failure), 'asked': asked}
            else:
                self._late.pop(name, None)
                self.learn(name, r)
                if 'spend' in req:
                    self._spend_got(name, r.get('spend'), upd['as_of'])
            self.store(name, upd, poll_row=row)
            if r is not None:
                if not invalid_delta and 'session_changes' not in r:
                    with self.lock:
                        if self.state.get(name) is row:
                            self._full_list_due[name] = asked + 300
                if not partial:
                    self._keep_known(name, upd)

    def _slow(self, name, e, count=True):
        """True when a failed poll says the machine is slow, not gone: the request reached it and no answer came
        back in time (MaybeDelivered), it was online at its last answer, and this has not happened SLOW_POLLS times
        in a row. While the hub holds a live link to it (nodes.sync, which marks it offline the moment that link drops) it
        is never called offline for being late: it is `slow` from then on. A busy machine can take longer than the wait to list its chats; calling it offline for that
        closed its chats in the apps and opened them again a few seconds later. A machine that is not linked, or
        cannot be reached at all, is offline at once as before. One that says it is busy has answered, so it is
        never called offline for that and the count starts over. count=False is a look (Fleet.look): its wait is
        shorter, so one that is late says nothing about the machine."""
        if not isinstance(e, (MaybeDelivered, subprocess.TimeoutExpired)):
            self._late.pop(name, None)
            if not isinstance(e, Busy):
                return False
        with self.lock:
            if not (self.state.get(name) or {}).get('online'):
                return False
            if isinstance(e, Busy) or not count:
                return True
            n = self._late[name] = self._late.get(name, 0) + 1
        return n < SLOW_POLLS or self._linked(name)

    def _linked(self, name):
        """The hub said within the last LINK_FRESH seconds that this machine's link is up."""
        return name in self.node_links and time.monotonic() - self.links_at < LINK_FRESH

    def _boot(self, name, got, up):
        """When the machine last started, by this server's clock, from the uptime it reports (None from an agent
        that does not say). Worked out afresh at every answer it would wander by the answer's travel time, and
        every wander would count as news for the apps: the time already held stands while the new one is within
        two minutes of it."""
        up = _num(up)
        if up is None or up > 20 * 365 * 86400:
            return None
        boot = round(got - up)
        with self.lock:
            had = (self.state.get(name) or {}).get('boot')
        return had if isinstance(had, (int, float)) and abs(had - boot) < 120 else boot

    def store(self, name, upd, poll_row=None, *, link_down=False):
        """Keep what a machine said; tell the server when it differs from last time (not just its timestamps)."""
        said = {k: v for k, v in upd.items() if k not in ('updated', 'asked', 'as_of', 'skew')}
        # Heartbeats and ticking seconds are still stored. The apps already count from the expiry.
        if isinstance(said.get('launcher'), dict) and 'beat' in said['launcher']:
            said['launcher'] = {k: v for k, v in said['launcher'].items() if k != 'beat'}
        for group in ('sessions', 'replaced'):
            if isinstance(said.get(group), list):
                said[group] = [dict(row, cache_left=0) if 'cache_left' in row and _num(row.get('cache_expires_at'))
                               else row for row in said[group]]
        with self.lock:
            if name not in self.state:
                return
            if poll_row is not None and self.state[name] is not poll_row:
                return
            if poll_row is None and 'asked' in upd and (upd['asked'] or 0) < (self.state[name].get('asked') or 0):
                return
            lim = said.get('limits')
            if isinstance(lim, dict) and not lim.get('merged'):
                # An agent from before merged limits says whichever chat drew its status line last, with the time of
                # the drawing: different at every poll. What counts as a change is the number that stands for it
                # (_hold), and its age only in steps, so the apps' "as of" keeps up without a nudge every poll.
                shown = self._hold(name, lim, self.clock())
                said['limits'] = [shown.get(k) for k in ('seven_day', 'seven_day_reset', 'five_hour', 'five_hour_reset')] \
                    + [(_num(shown.get('updated')) or 0) // LIMITS_STEP]
            digest = hashlib.sha256(json.dumps(said, sort_keys=True, default=str,
                                               separators=(',', ':')).encode()).digest()
            old = self.state[name]
            upd = dict(upd)
            if upd.get('account') and old.get('account') and same_usage(upd['account'], old['account']):
                if (upd['account'].get('at') or 0) < (old['account'].get('at') or 0):
                    upd['account'] = old['account']
                else:
                    upd['account'] = usage_history(upd['account'], old['account'])
            if upd.get(AGY):
                upd[AGY] = dict(upd[AGY])
            if upd.get('accounts'):
                upd['accounts'] = [dict(a) for a in upd['accounts']]
            for row in [upd.get(AGY)] + list(upd.get('accounts') or []):
                if not row or not row.get('usage'):
                    continue
                prev = old.get(AGY) if row is upd.get(AGY) else next(
                    (x for x in old.get('accounts') or [] if x['id'] == row['id']), None)
                prior = (prev or {}).get('usage') or {}
                current = row['usage']
                if same_usage(current, prior):
                    if (current.get('at') or 0) < (prior.get('at') or 0):
                        row['usage'] = prior
                    elif (current.get('tried') or 0) < (prior.get('tried') or 0) and current.get('at') == prior.get('at'):
                        row['usage'] = prior
                    else:
                        row['usage'] = usage_history(current, prior)
            if 'accounts' in upd:
                def identities(rows):
                    keys = ('agent', 'auth', 'signed_in', 'has_key', 'method', 'installed', 'endpoint', 'home')
                    return {a['id']: tuple(a.get(k) for k in keys)
                            for a in rows or [{'id': ACCOUNT_DEFAULT}]}
                before, after = identities(old.get('accounts')), identities(upd['accounts'])
                if before != after:
                    self.selection_serial += 1
                    prior = self.selection_epochs.get(name, {})
                    self.selection_epochs[name] = {
                        aid: prior.get(aid) if before.get(aid) == value else self.selection_serial
                        for aid, value in after.items()}
            if 'online' in upd and upd['online'] != old.get('online'):
                self.account_epochs[name] = self.account_epochs.get(name, 0) + 1
            if link_down:  # retire polls started on the previous link, even before its first reply
                self.state[name] = dict(old)
            self.state[name].update(upd)
            if self._stopped:
                now = self.clock()
                # A stopped chat may disappear entirely, leaving no row to retire its hold.
                for key, at in list(self._stopped.items()):
                    if now - at > self.STOP_HOLD:
                        del self._stopped[key]
                if any(machine == name for machine, _ in self._stopped):
                    for group in ('sessions', 'replaced'):
                        for row in self.state[name].get(group) or ():
                            self._overlay(name, row, now)  # retire confirmed stops even when nobody looks
            changed = self._digest.get(name) != digest
            self._digest[name] = digest
        if changed and self.on_change:
            try:
                self.on_change(name)
            except Exception:
                pass

    KNOWN = ('features', 'agent_features', 'versions', 'models', 'accounts')

    def keep_known(self, path):
        """What each computer said it can do, and its accounts, outlive a restart of the server: work can be queued for one
        that is off (later.py), and is checked by the same facts as before the restart. Never its limits or use."""
        with self._known_saving:
            self.known_mem = durable.Memory(path, self._take_known, indent=None)
            self.known_mem.open()

    def _take_known(self, d, status):  # under _known_saving
        with self.lock:
            self.known = {}
            for n, st in self.state.items():
                r = (d or {}).get(n)
                if not isinstance(r, dict):
                    continue
                r = {'features': [f for f in r.get('features') or [] if isinstance(f, str)] if isinstance(r.get('features'), list) else [],
                     'agent_features': self._clean_agent_features(r.get('agent_features')),
                     'versions': r.get('versions') if isinstance(r.get('versions'), dict) else None,
                     'models': r.get('models') if isinstance(r.get('models'), dict) else None,
                     'accounts': clean_accounts(r.get('accounts'))}
                self.known[n] = r
                if not st.get('updated'):  # (else it has said it since, and that is newer)
                    st.update(json.loads(json.dumps(r)))

    def _keep_known(self, name, upd):
        if self.known_mem is None:
            return
        r = {k: upd[k] for k in self.KNOWN}
        r['accounts'] = [{k: v for k, v in a.items() if k not in ('limits', 'usage')} for a in r['accounts']]
        with self._known_saving:
            if not self.known_mem.open() or self.known.get(name) == r:  # (not open: dropped, it is said again at the next poll)
                return
            known = {n: x for n, x in dict(self.known, **{name: r}).items() if n in self.state}
            try:
                self.known_mem.save(known)
                self.known = known  # only what is on disk, so a write that failed is tried again
            except (OSError, ValueError, TypeError):
                log('could not save known.json: ' + traceback.format_exc(limit=1))

    def poll(self, timeout=15):
        with self._known_saving:
            if self.known_mem:
                self.known_mem.open()  # what a computer that is off can do, also when nothing else asks
        order = self.order
        if len(order) == 1:
            self._poll_one(order[0], timeout)
        elif order:
            with ThreadPoolExecutor(len(order)) as ex:
                list(ex.map(lambda n: self._poll_one(n, timeout), order))
        self.record_week()

    def record_week(self):
        """Write down the weekly percent (at most every 15 minutes) for the widgets' week strip and trace. Whatever
        goes wrong in it is logged and ends here: the poll goes on to the limits and the sent tasks (after_poll)."""
        try:
            self._record_week()
        except Exception:
            log('usage history failed: ' + traceback.format_exc())

    def _forecasts(self, snap, now, newest):
        # Keep each provider's account-wide windows apart from named pools.
        accounts = {('claude', ACCOUNT_DEFAULT): []}
        pools = {}
        for machine in snap:
            rows = self._usage_rows(machine)
            agy = machine.get(AGY) or {}
            if agy.get('signed_in') is True and agy.get('state') == 'ok':
                rows.append(dict(id=f"acp:{AGY}:{machine['name']}", agent=AGY, usage=agy.get('usage')))
            for row in rows:
                provider, aid = row.get('agent') or 'claude', row.get('id')
                if not aid or row.get('metered') or row.get('signed_in') is False or row.get('auth') == 'api_key':
                    continue
                if provider != AGY:
                    accounts.setdefault((provider, aid), []).append(dict(machine, accounts=[row]))
                report = row.get('usage') or {}
                if not _num(report.get('at')) or report.get('error'):
                    continue
                at = report['at'] + (machine.get('skew') or 0)
                for limit in report.get('limits') or []:
                    if limit.get('previous_at'):
                        continue
                    group = limit.get('label')
                    key = {'session_scoped': 'five_hour', 'weekly_scoped': 'seven_day'}.get(limit.get('kind'))
                    if not key or not group:
                        continue
                    pool = pools.setdefault((provider, aid, group), {})
                    if at > pool.get(key + '_seen', 0):
                        pool[key] = limit.get('pct')
                        pool[key + '_reset'] = limit.get('reset')
                        pool[key + '_seen'] = at
        for (provider, aid), machines in accounts.items():
            if aid == ACCOUNT_DEFAULT and provider != 'claude':
                continue
            pools[provider, aid, ''] = newest if aid == ACCOUNT_DEFAULT else self.limits(now, machines, account=aid)
        estimates = [self.forecast.read(aid, data or {}, now, provider, group)
                     for (provider, aid, group), data in sorted(pools.items())]
        return sorted((e for e in estimates if e), key=lambda e: e['at'])

    def _record_week(self):
        if self.history is None and not any(SPEND_FEATURE in (st.get('features') or []) for st in self.state.values()):
            return
        now = self.clock()
        snap = self._machine_snap()
        lim = self.limits(now, snap)
        self._since = week_start(lim.get('seven_day_reset'), now)  # the next poll asks the machines from here
        self._forecasts(snap, now, lim)
        if self.history is not None:
            groups = {ACCOUNT_DEFAULT: snap}
            for machine in snap:
                for row in machine.get('accounts') or []:
                    if row['id'] != ACCOUNT_DEFAULT:
                        groups.setdefault(row['id'], []).append(dict(machine, accounts=[row]))
            for aid, machines in groups.items():
                try:
                    if aid != ACCOUNT_DEFAULT:
                        lim = self.limits(now, machines, account=aid)
                    h = self.history_for(aid)
                    if h is not None and (lim or aid == ACCOUNT_DEFAULT):
                        h.record(lim.get('seven_day'), lim.get('seven_day_reset'), now, self.said(machines, aid))
                except Exception:
                    log(f'usage history failed ({aid}): ' + traceback.format_exc())

    def poll_one(self, name, timeout=15, *, expected=None):
        if name in self.machines:
            self._poll_one(name, timeout, expected=expected)

    def look(self, name, timeout=8):
        """One more list from a machine, for a chat somebody asked for that isn't on the last one. Those who ask while
        one is on its way share the next: that one may have been made before their chat started."""
        came = time.perf_counter()
        with self.lock:
            gate = self._looks.setdefault(name, threading.Lock())
        with gate:
            if self._looked.get(name, 0) < came and name in self.machines:
                self._looked[name] = time.perf_counter()
                self._poll_one(name, timeout, count=False)

    def _live(self, n, s, now):
        """A session as the apps get it: a stop just sent, its live state (derive) and its age."""
        st = self.state[n]
        s = self._overlay(n, s, now)
        s = dict(s, **derive(s, now, st.get('skew') or 0.0, updated=st.get('updated')))
        return mark_age(s, now, owned=True)

    def snapshot(self):
        """Every machine and its sessions, each with its live state (derive; the server adds held chats and hook
        pings, server.App._apply_overlay). `now` is the server's clock, the one `as_of` and `cold_at` are on."""
        now = self.clock()
        with self.lock:
            return {'machines': [dict(self.machines[n], **dict(self.state[n], sessions=[self._live(n, s, now) for s in self.state[n]['sessions']],
                                                                 replaced=[dict(self._overlay(n, r, now)) for r in self.state[n].get('replaced') or []]),
                                      target=None, icon=icon_of(self.machines[n]))
                                 for n in self.order], 'now': now}

    @staticmethod
    def _newest_limits(snap, now=None):
        """The plan numbers from what every machine last reported, merged (merge_limits). `updated` comes out on the
        server's clock: each machine's own time plus how far its clock is off. The account's newest report,
        whichever machine has it, settles the others (settle_limits), so a machine that still says a number from
        before an early reset (it was off, or its helper is an old one) does not bring it back."""
        rows = []
        for m in snap:
            skew = m.get('skew')
            for lim in (m.get('limits'), said_row(m.get('account'))):
                if isinstance(lim, dict):
                    if isinstance(skew, (int, float)):
                        lim = dict(lim, **{k: float(round(lim[k] + skew)) for k in ('updated', 'five_hour_at') if _num(lim.get(k))})
                    rows.append(lim)
        now = time.time() if now is None else now
        # The report only settles the machines' numbers: the machine that got it already counts it in its own.
        return merge_limits([r for r in settle_limits([sane_limits(r, now) for r in rows]) if not r.get('said')], now) or {}

    def said(self, snap=None, account=ACCOUNT_DEFAULT):
        """The account's newest report as a row of plan numbers on the server's clock (said_row), or None."""
        rep, _ = self.account(snap, account=account)
        return said_row(rep)

    def _said_req(self, name):
        """{account: its newest report's numbers, `updated` on this machine's clock} for one machine's poll. One
        machine asks for the report; the others' chats need it to know that the plan was reset early."""
        try:
            with self.lock:
                snap = [dict(self.machines[n], **self.state[n]) for n in self.order]
                skew = self.state[name].get('skew') or 0.0
            rows = {aid: self.said(snap, aid) for aid in self.accounts_of(name)}
        except Exception:
            return None
        return {aid: dict({k: v for k, v in r.items() if k != 'said'}, updated=round(r['updated'] - skew, 1))
                for aid, r in rows.items() if r} or None

    @staticmethod
    def _usage_rows(machine):
        rows = list(machine.get('accounts') or [])
        report = machine.get('account')
        if not isinstance(report, dict):
            return rows
        for i, row in enumerate(rows):
            if row.get('id') == ACCOUNT_DEFAULT:
                current = row.get('usage')
                if not current or (same_usage(report, current) and (report.get('at') or 0) > (current.get('at') or 0)):
                    rows[i] = dict(row, usage=report)
                return rows
        if report.get('usage_id') or usage_pair(report):
            rows.append(dict(id=ACCOUNT_DEFAULT, agent='claude', name='Default', default=True, usage=report))
        return rows

    def account_snapshot(self):
        """Only the fields /api/accounts consumes. Never retain session arrays for this request."""
        with self.lock:
            return [dict(name=n, label=self.state[n].get('label') or self.machines[n].get('label'),
                         online=self.state[n].get('online'), features=self.state[n].get('features'),
                         accounts=self._usage_rows(self.state[n])) for n in self.order]

    def _machine_snap(self):
        """Lightweight per-machine metadata snapshot without deriving every session (#212)."""
        with self.lock:
            return [dict(self.machines[n], **self.state[n], target=None) for n in self.order]

    def limits(self, now=None, snap=None, account=ACCOUNT_DEFAULT):
        """The plan numbers every part of the server shows and budgets by. An agent from before merged limits reports
        whichever chat redrew its status line last, so its numbers jump around under the true ones; inside one window
        a number only grows, so for such a machine the highest it has shown in each window stands (the week, and
        the 5 hours by their own reset times), as of the last time the machine showed any number. After a restart
        the week starts from the last sample written down (WeekHistory), so it cannot dip then either."""
        now = self.clock() if now is None else now
        snap = [dict(m) for m in (self._machine_snap() if snap is None else snap)]
        if account not in (None, ACCOUNT_DEFAULT):  # another account: only its own numbers, from the machines that have it
            rows = self.account_rows(snap, account)
            if any(a.get('metered') for _, a in rows):  # an API account (Silk Compute) has no plan windows at all
                return {}
            return self._newest_limits([dict(m, limits=a.get('limits'), account=a.get('usage')) for m, a in rows], now)
        with self.lock:
            for m in snap:
                m['limits'] = self._hold(m['name'], m.get('limits'), now)
        return self._newest_limits(snap, now)

    def _hold(self, name, lim, now):
        """One machine's plan numbers as limits() counts them: its own when its agent merges them, else the highest
        it has shown in each window, with when it first showed it (`seven_day_at`, `five_hour_at`): `updated` is only
        when a chat last drew it, so a report newer than that first time settles it. Called with the lock held."""
        if not isinstance(lim, dict) or lim.get('merged'):
            self._held.pop(name, None)
            return lim
        last = self.history.last() if self.history is not None and hasattr(self.history, 'last') else None
        lim = sane_limits(lim, now)
        held = self._held.setdefault(name, {})
        at = max(_num(lim.get('updated')) or 0, held.get('updated') or 0)
        for pct_k, reset_k, keep in (('seven_day', 'seven_day_reset', 0), ('five_hour', 'five_hour_reset', WEEK)):
            pct, reset = lim.get(pct_k), _num(lim.get(reset_k))
            seen = _isnum(pct) and bool(reset) and reset > now
            h = held.get(pct_k)
            if h and h[1] + keep <= now:  # its window is over (the 5 hours stay a week, to say "has reset")
                h = None
            if h is None and seen and keep == 0 and last and abs(last[0] - reset) <= RESET_SLACK:
                h = (last[1], last[0], self.history.last_at())  # a server that just started: where the week stood when it stopped
            if seen and (h is None or reset - h[1] > RESET_SLACK or (abs(reset - h[1]) <= RESET_SLACK and pct > h[0])):
                h = (pct, reset, now)  # a new window, or more of this one used
            if h is None:
                held.pop(pct_k, None)
                continue
            held[pct_k] = h
            if h[1] > now or not seen:
                lim[pct_k], lim[reset_k], lim[pct_k + '_at'] = h
        if at:
            held['updated'] = lim['updated'] = at
        return lim

    def _account_asker(self):
        """The one machine that asks Claude Code for the account's usage report: the first online one whose agent can
        (and whose last try worked, when any did), so the fleet makes one small call, not one per machine. Called
        with the lock held. None when no machine can."""
        able = [n for n in self.order if self.state[n].get('online') and ACCOUNT_FEATURE in (self.state[n].get('features') or [])]
        good = [n for n in able if not (self.state[n].get('account') or {}).get('error')]
        return (good or able or [None])[0]

    def _replied(self, name, lim, account=ACCOUNT_DEFAULT, replies=None):
        """The newest sign that one of a machine's chats used the account, on the server's clock: when its plan numbers
        were seen, or when a chat last wrote something. The numbers alone miss replies: a chat with no status line
        (in the background, or in print mode) brings none, and one that says a lower number than the last report doesn't
        move the merged one (#847). Called with the lock held. 0 when there is none."""
        out = _num((lim or {}).get('updated')) or 0
        if lim and replies is None:
            # A single lookup never reuses an index.
            for s in self.state[name].get('sessions') or []:
                if (s.get('account') or ACCOUNT_DEFAULT) == account and (account != ACCOUNT_DEFAULT or s.get('agent') in (None, 'claude')):
                    out = max(out, _num(s.get('last_ts')) or 0)
        elif lim:
            if name not in replies:
                latest = replies[name] = {}
                for s in self.state[name].get('sessions') or []:
                    aid = s.get('account') or ACCOUNT_DEFAULT
                    if not isinstance(aid, str) or (aid == ACCOUNT_DEFAULT and s.get('agent') not in (None, 'claude')):
                        continue
                    latest[aid] = max(latest.get(aid, 0), _num(s.get('last_ts')) or 0)
            out = max(out, replies[name].get(account, 0))
        return out and out + (self.state[name].get('skew') or 0)

    def _asked_at(self, name, rep):
        """When a machine's usage report was made, on the server's clock. 0 when there is none."""
        at = _num((rep or {}).get('at')) or 0
        return at and at + (self.state[name].get('skew') or 0)

    def _account_ask(self, name):
        """How old a report this machine's next poll may answer with (seconds), or None when it is not the asker:
        a quarter of an hour while chats reply (_replied, after the last report), an hour otherwise."""
        with self.lock:
            if name != self._account_asker():
                return None
            at = max((self._asked_at(n, self.state[n].get('account')) for n in self.order), default=0)
            seen = max((self._replied(n, self.state[n].get('limits')) for n in self.order), default=0)
        return ACCOUNT_EVERY if seen > at + REPLY_SLACK else ACCOUNT_IDLE

    def account(self, snap=None, account=ACCOUNT_DEFAULT):
        """The account's usage report for the apps: the newest any machine has, with the machine it came from, its
        times on the server's clock, and `support` (how many machines could report one, and how many are online)
        so the apps can say why there is none. One account is assumed, as for the limits."""
        snap = self._machine_snap() if snap is None else snap
        best, failed = None, None
        other = account not in (None, ACCOUNT_DEFAULT)
        if other:  # another account: the report of the machines that have it
            snap = [dict(m, account=a.get('usage')) for m, a in self.account_rows(snap, account)]
        for m in snap:
            a = m.get('account')
            if not isinstance(a, dict):
                continue
            skew = m.get('skew') if isinstance(m.get('skew'), (int, float)) else 0.0
            a = dict(a, machine=m.get('label') or m.get('name'),
                     at=round(a['at'] + skew, 1) if _isnum(a.get('at')) else None,
                     tried=round(a['tried'] + skew, 1) if _isnum(a.get('tried')) else None)
            if a['at'] and (best is None or a['at'] > best['at']):
                best = a
            elif not a['at'] and a.get('error') and failed is None:
                failed = a
        feat = ACCOUNTS_FEATURE if other else ACCOUNT_FEATURE
        able = [m for m in snap if feat in (m.get('features') or [])]
        support = {'able': len(able), 'online': sum(1 for m in able if m.get('online')), 'machines': len(snap)}
        return best or failed, support

    def refresh_usage(self, include_google=True):
        """Read each online sign-in concurrently. Keep the last reading through a failed check."""
        from concurrent.futures import wait
        self.usage_open_until = self.clock() + 660
        if not self._account_busy.acquire(False):
            return False
        try:
            jobs = []
            def epoch(n, aid):
                return (self.account_epochs.get(n), self.selection_epochs.get(n, {}).get(aid))
            with self.lock:
                for n in self.order:
                    st = self.state[n]
                    if not st.get('online'):
                        continue
                    features = st.get('features') or []
                    rows = {a['id']: a for a in st.get('accounts') or []}
                    if ACCOUNT_FEATURE in features:
                        rows.setdefault(ACCOUNT_DEFAULT, {})
                    for aid, row in rows.items():
                        if (row.get('signed_in') is False or row.get('installed') is False or row.get('method') == 'none'
                                or (aid == ACCOUNT_DEFAULT and ACCOUNT_FEATURE not in features)
                                or (aid != ACCOUNT_DEFAULT and ACCOUNTS_FEATURE not in features)):
                            continue
                        jobs.append((n, aid, row, self.machines[n]['target'], epoch(n, aid)))
                    g = st.get(AGY) or {}
                    if include_google and g.get('signed_in') and 'agy_refresh' in features:
                        jobs.append((n, None, g, self.machines[n]['target'], epoch(n, None)))

            def read(n, aid, row, target, started):
                req = dict(verb='account_usage', max_age=0, **{'as': n})
                if aid is None:
                    req['provider'] = AGY
                elif aid != ACCOUNT_DEFAULT:
                    req['account'] = aid
                try:
                    r = self.transport(target, req, 20)
                    report = clean_account(r.get('account'), agent=AGY if aid is None else None) if r.get('ok') else None
                except Exception:
                    report = None
                if aid not in (None, ACCOUNT_DEFAULT) and report and r.get('account_id', aid) != aid:
                    return False
                with self.lock:
                    st = self.state.get(n)
                    if not st or not st.get('online') or self.machines[n]['target'] != target or started != epoch(n, aid):
                        return False
                    current = st.get(AGY) if aid is None else next((a for a in st.get('accounts') or [] if a['id'] == aid), {})
                    if not isinstance(current, dict) or any(current.get(k) != row.get(k) for k in ('signed_in', 'home', 'agent', 'auth')):
                        return False
                    old = (st.get('account') if aid == ACCOUNT_DEFAULT else current.get('usage')) or {}
                    if old.get('usage_id') != (row.get('usage') or {}).get('usage_id') and old.get('usage_id') and old.get('usage_id') != (report or {}).get('usage_id'):
                        return False
                    if report and report.get('at') and report['at'] < (old.get('at') or 0):
                        return False
                    if report is None and (old.get('at') or 0) > ((row.get('usage') or {}).get('at') or 0) and aid != ACCOUNT_DEFAULT:
                        return False
                    ok = bool(report)
                    if not report or (report.get('error') and not report.get('at')):
                        report = dict(old, error="Couldn't check.", tried=self.clock() - (st.get('skew') or 0))
                    if same_usage(report, old):
                        report = usage_history(report, old)
                    if aid is None:
                        st[AGY] = dict(current, usage=report)
                    else:
                        if aid == ACCOUNT_DEFAULT:
                            st['account'] = report
                        update = dict(usage=report)
                        if ok and isinstance(r.get('limits'), dict):
                            update['limits'] = settle_row(r['limits'], report)
                            if aid == ACCOUNT_DEFAULT:
                                st['limits'] = update['limits']
                        st['accounts'] = [dict(a, **update) if a['id'] == aid else a for a in st.get('accounts') or []]
                if self.on_change:
                    self.on_change(n)
                return ok

            if not jobs:
                return False
            pool = ThreadPoolExecutor(min(16, len(jobs)))
            try:
                done, _ = wait([pool.submit(read, *job) for job in jobs], timeout=23)
                asked = any(f.result() for f in done if not f.exception())
                if asked:
                    self.record_week()
                return asked
            finally:
                pool.shutdown(wait=False)
        finally:
            self._account_busy.release()

    def refresh_account(self, max_age=ACCOUNT_FRESH, timeout=30, account=ACCOUNT_DEFAULT):
        """Refresh in the apps: ask the asker machine for a report now and keep what it says. One at a time; a
        second Refresh while one runs waits for it and takes its answer. False when nobody could be asked."""
        other = account not in (None, ACCOUNT_DEFAULT)
        with self._account_busy:
            with self.lock:
                if other:
                    name = next((n for n in self.order if self.state[n].get('online')
                                 and any(x['id'] == account for x in self.state[n].get('accounts') or [])), None)
                else:
                    name = self._account_asker()
                m = self.machines.get(name) if name else None
            if not m:
                return False
            req = {'verb': 'account_usage', 'max_age': max_age, 'as': name}
            if other:
                req['account'] = account
            try:
                r = self.transport(m['target'], req, timeout)
            except Exception:
                return False
            if not isinstance(r, dict) or not r.get('ok'):
                return False
            if other:  # kept in that machine's row for the account
                with self.lock:
                    st = self.state.get(name)
                    if st is None:
                        return False
                    rows = [dict(a) for a in st.get('accounts') or []]
                for a in rows:
                    if a['id'] == account:
                        a['usage'] = clean_account(r.get('account'))
                        if isinstance(r.get('limits'), dict):
                            a['limits'] = settle_row(r['limits'], a['usage'])
                self.store(name, {'accounts': rows})
                self.record_week()
                return True
            upd = {'account': clean_account(r.get('account'))}
            if isinstance(r.get('limits'), dict):
                upd['limits'] = r['limits']
            self.store(name, upd)
            self.record_week()
            return True

    # ---- Claude Code accounts. Each account has its own limits, week, usage report and budget; one with the same
    # id on several machines is one account (as the default one always was). Nothing here ever moves a chat from one
    # account to another.
    def accounts_of(self, name):
        """The account ids a machine reported, the default one first (every machine has it)."""
        with self.lock:
            rows = (self.state.get(name) or {}).get('accounts') or []
        return [ACCOUNT_DEFAULT] + [a['id'] for a in rows if a['id'] != ACCOUNT_DEFAULT]

    def account_ids(self):
        """Every account any machine reported, the default one first."""
        with self.lock:
            ids = (a['id'] for n in self.order for a in self.state[n].get('accounts') or [])
            return list(dict.fromkeys([ACCOUNT_DEFAULT, *ids]))

    def metered(self, aid, snap=None):
        """True for an account on an API endpoint (Silk Compute): it pays by credit and has no Claude plan limits, so
        nothing that reads the 5 hours or the week may count it as a plan account."""
        if aid in (None, ACCOUNT_DEFAULT):
            return False
        snap = self._machine_snap() if snap is None else snap
        return any(a.get('metered') for _, a in self.account_rows(snap, aid))

    def account_rows(self, snap, aid):
        """(machine, that machine's row for the account) for each machine that has it."""
        out = []
        for m in snap:
            for a in m.get('accounts') or []:
                if a.get('id') == aid:
                    out.append((m, a))
        return out

    def history_for(self, aid=ACCOUNT_DEFAULT):
        """The account's WeekHistory: the server's own for the default account, one beside it for each other one."""
        if aid in (None, ACCOUNT_DEFAULT) or self.history is None or not hasattr(self.history, 'path'):
            return self.history
        with self.lock:
            h = self._histories.get(aid)
            if h is None:
                base = self.history.path
                h = self._histories[aid] = WeekHistory(base.with_name(f'week_history.{aid}.json'), self.history.every,
                                                       self.history.tz, base.with_name(f'week_archive.{aid}.json'), account=aid)
            return h

    def _account_ask_others(self, name):
        """{account: max_age} for each other account this machine is the asker for (the first online machine that
        has it), or None."""
        with self.lock:
            st = self.state.get(name) or {}
            if ACCOUNTS_FEATURE not in (st.get('features') or []):
                return None
            out, replies = {}, {}
            by_id = {a['id']: [] for a in st.get('accounts') or [] if a['id'] != ACCOUNT_DEFAULT}
            if by_id:
                for n in self.order:
                    for row in self.state[n].get('accounts') or []:
                        if row['id'] in by_id:
                            by_id[row['id']].append((n, row))
            for aid, rows in by_id.items():
                if next((n for n, _ in rows if self.state[n].get('online')), None) != name:
                    continue
                at = max(self._asked_at(n, x.get('usage')) for n, x in rows)
                seen = max(self._replied(n, x.get('limits'), aid, replies) for n, x in rows)
                out[aid] = ACCOUNT_EVERY if seen > at + REPLY_SLACK else ACCOUNT_IDLE
            agy = st.get(AGY)
            if isinstance(agy, dict) and agy.get('state') == 'ok' and agy.get('signed_in') is True:
                views = {n: {AGY: self.state[n].get(AGY)} for n in self.order}
                key = (views[name][AGY].get('usage') or {}).get('usage_id')
                choices = []
                active = self.clock() < self.usage_open_until
                for n in self.order if key else [name]:
                    other = self.state[n]
                    google = views[n].get(AGY) or {}
                    rep = google.get('usage') or {}
                    if (not other.get('online') or not google.get('signed_in') or rep.get('usage_id') != key
                            or ACCOUNTS_FEATURE not in (other.get('features') or [])):
                        continue
                    chats = [s for s in other.get('sessions') or [] if s.get('agent') == AGY]
                    working = any(s.get('status') == 'busy' or s.get('state') == 'running' or s.get('turn') is True for s in chats)
                    active |= working
                    recent = max((_num(s.get('last_ts')) or 0 for s in chats), default=0)
                    failed = bool(rep.get('error'))
                    retry = -(rep.get('tried') or 0) if failed else 0
                    choices.append(((not failed, retry, working, recent + (other.get('skew') or 0)), n))
                if choices and max(choices, key=lambda x: x[0])[1] == name:
                    out[AGY] = 600 if active else 1800
            return out or None

    def summary(self, snap=None):
        snap = self.snapshot()['machines'] if snap is None else snap
        if self.asked:
            self.asked(snap)
        now = self.clock()
        newest = self.limits(now, snap)
        try:  # chats Claude started count nowhere unless "Show all chats" is on
            hide = self.hider() if self.hider else None
        except Exception:
            hide = None
        live = {m['name']: [s for s in m['sessions'] if not s['stale'] and not (hide and hide(f'{m["name"]}/{s.get("sid")}', s))]
                for m in snap}
        sessions = [s for m in snap for s in live[m['name']]]
        week, reset = newest.get('seven_day'), newest.get('seven_day_reset')
        daily, trace = self.history.view(week, reset, now) if self.history is not None else ([], [])
        since = self.history.since(reset) if hasattr(self.history, 'since') else None
        forecasts = self._forecasts(snap, now, newest)
        return {**({'forecasts': forecasts} if forecasts else {}),
                'five_hour': newest.get('five_hour'), 'seven_day': week,
                'five_hour_reset': newest.get('five_hour_reset'), 'seven_day_reset': reset,
                'limits_updated': newest.get('updated'),  # when a session last saw these numbers (unix seconds)
                'limits_why': why_old(*self.account(snap)),  # what keeps new ones away, when that is known
                'sessions': len(sessions), 'running': _running(sessions), 'cold': _cold(sessions),
                'week_projected': _projected(week, reset, now, since=since, seen=newest.get('updated')),
                'week_since': since,  # when the plan was reset inside this week, if it was
                'online': sum(1 for m in snap if m['online']), 'machines': len(snap),
                'week_daily': daily, 'week_trace': trace, 'tz': DAY_TZ,
                'machine_list': [{'name': m['name'], 'label': m['label'], 'online': bool(m['online']), 'os': m.get('os') or '',
                                  'icon': m['icon'], **({'form': m['form']} if m.get('form') else {}),
                                  'running': _running(live[m['name']]), 'cold': _cold(live[m['name']])} for m in snap]}

    def usage(self, account=ACCOUNT_DEFAULT):
        """GET /api/usage: the plan limits the Week chip shows, this week by day, and past weeks' final percents, of
        one account (the default one unless asked)."""
        now = self.clock()
        snap = self._machine_snap()
        newest = self.limits(now, snap, account=account)
        week, reset = newest.get('seven_day'), newest.get('seven_day_reset')
        h = self.history_for(account)
        days, weeks = h.usage(week, reset, now) if h is not None else ([], [])
        if days and before_today(newest.get('updated'), now, h.tz):
            days[-1]['used'] = None  # the number is from before today
        since = h.since(reset) if hasattr(h, 'since') else None
        report, support = self.account(snap, account=account)
        out = {'ok': True, 'now': now, 'tz': DAY_TZ,
                'five': {'pct': newest.get('five_hour'), 'reset': newest.get('five_hour_reset'),
                         **({'seen': newest['five_hour_seen']} if 'five_hour_seen' in newest else {})},
                'week': {'pct': week, 'reset': reset, 'pace': _projected(week, reset, now, since=since, seen=newest.get('updated'))},
                'updated': newest.get('updated'),  # when these two numbers were last seen (server clock)
                'account': report, 'account_support': support,
                'days': days, 'weeks': weeks}
        if account not in (None, ACCOUNT_DEFAULT):
            out['account_id'] = account  # another account's page; the default one's keeps its old shape
            if any(a.get('metered') for _, a in self.account_rows(snap, account)):
                out['metered'] = True  # Silk Compute: the page shows the balance in `account`, not the two rings
        return out

    def call(self, name, req, timeout=40):
        with self.lock:
            m, row = self.machines.get(name), self.state.get(name)
        if not m:
            raise FleetError('unknown computer')
        try:
            return self.transport(m['target'], req, timeout)
        except Exception as e:
            busy = isinstance(e, Busy)
            err = FleetError(f'{m["label"]} is {"busy" if busy else "not reachable"} right now ({_short(e)})')
            # an OSError says that it never left; anything a transport didn't expect may have come after it did
            err.maybe_delivered = isinstance(e, MaybeDelivered) or not isinstance(e, OSError)
            if not err.maybe_delivered and not busy:  # it could not be reached at all: announced now, not at the next poll
                if isinstance(e, LinkDown) or not (m['target'].startswith('node:') and self._linked(name)):
                    self.store(name, {'online': False, 'slow': False, 'error': _short(e)}, poll_row=row)
            # A call that went out and got no answer says nothing of the machine: one slow verb is not offline.
            raise err


def week_start(reset, now):
    """When the week the plan is counting began: seven days before its reset; or, when that reset has passed and no
    chat has seen the next one yet, the passed reset itself (the new week began there). None when no reset is known."""
    if not _isnum(reset) or reset <= 0 or not _isnum(now):
        return None
    if reset > now:
        return reset - WEEK if reset - WEEK <= now else None
    return reset + WEEK * int((now - reset) // WEEK)


def spend_of(r, account):
    """One machine's spend answer cut to one account: its chats and its total."""
    chats = [c for c in r['chats'] if (c.get('account') or ACCOUNT_DEFAULT) == account]
    by = r.get('by_account')
    total = by.get(account, 0) if isinstance(by, dict) else (r['total'] if account == ACCOUNT_DEFAULT else 0)
    n = r['n'] if not isinstance(by, dict) and account == ACCOUNT_DEFAULT else len(chats)  # per account: the named ones
    return dict(r, chats=chats, total=max(total, sum(c['w'] for c in chats)), n=max(n, len(chats)))


def clean_spend(r):
    """A machine's answer about what its chats used (agent/sb.py spend_report) with only what has the right shape:
    {total, n, chats: [{sid, w, title?}]}, or {more: True} while it is still reading. None when it is neither."""
    if not isinstance(r, dict):
        return None
    if r.get('more') is True and 'total' not in r:
        return {'more': True}
    if not _isnum(r.get('total')) or not isinstance(r.get('chats'), list):
        return None
    chats, seen = [], set()
    for c in r['chats'][:SPEND_CHATS]:
        if not isinstance(c, dict) or not isinstance(c.get('sid'), str) or not 0 < len(c['sid']) <= 64 or c['sid'] in seen:
            continue
        if not _isnum(c.get('w')) or c['w'] <= 0:
            continue
        seen.add(c['sid'])
        row = {'sid': c['sid'], 'w': int(c['w'])}
        if isinstance(c.get('title'), str) and c['title'].strip():
            row['title'] = ' '.join(c['title'].split())[:120]
        if isinstance(c.get('account'), str) and ACCOUNT_ID_RE.fullmatch(c['account']):
            row['account'] = c['account']
        chats.append(row)
    named = sum(c['w'] for c in chats)
    out = {'total': max(int(r['total']), named), 'n': max(int(r['n']) if _isnum(r.get('n')) else 0, len(chats)), 'chats': chats}
    by = r.get('by_account')
    if isinstance(by, dict):  # with more than one account there: each one's own total
        by = {k: int(v) for k, v in list(by.items())[:17] if isinstance(k, str) and ACCOUNT_ID_RE.fullmatch(k) and _isnum(v) and v >= 0}
        if by:
            out['by_account'] = by
    if _isnum(r.get('since')) and _isnum(r.get('at')):  # as kept in the server's own file
        out.update(since=r['since'], at=r['at'])
    return out


def top_chats(view, listed=None, chats=None, roots=None, labels=None, sent=None, limit=SPEND_TOP):
    """GET /api/usage `top`: the chats that used the most since the week began, largest first.

    view: Fleet.spend_view(). listed: {"machine/sid": row} for the chats the apps list now. chats and roots: every
    chat the server remembers and each one's thread ({key: root key}, features.Threads.graph), so a chat that was
    resumed, started fresh or compacted is one row with what came before it. labels: {machine: its name for people}.
    sent(key): was this chat sent by a chat (run_on)?

    Each row: machine and sid of the chat to open (the thread's chat the apps list now, else its newest), name,
    label, weighted (tokens times the cost weights: an estimate, never the plan's own number), share (percent of
    everything Switchboard saw this week, on every machine), alive (the apps list it now), sent, parts (how many
    chats the row adds up)."""
    listed, chats, roots, labels = listed or {}, chats or {}, roots or {}, labels or {}
    out = {'since': view.get('since'), 'total': 0, 'chats': 0, 'rows': [],
           'able': view.get('able') or 0, 'machines': view.get('machines') or 0, 'pending': view.get('pending') or 0}
    groups, total, unnamed = {}, 0, 0
    for name, r in sorted((view.get('reports') or {}).items()):
        total += r['total']
        unnamed += max(0, r['n'] - len(r['chats']))
        for c in r['chats']:
            k = f'{name}/{c["sid"]}'
            g = groups.setdefault(roots.get(k, k), {'w': 0, 'parts': []})
            g['w'] += c['w']
            g['parts'].append((k, name, c))
    if total <= 0:
        return out
    ended = lambda k: (chats.get(k) or {}).get('ended') or 0
    rows = []
    for g in groups.values():
        keys = [p[0] for p in g['parts']]
        # the chat to show for the thread: the one the apps list now (the newest of them), else the newest used
        shown = [k for k in keys if k in listed]
        k = max(shown or keys, key=lambda k: ((listed.get(k) or {}).get('active') or ended(k), k))
        _, name, c = next(p for p in g['parts'] if p[0] == k)
        row = listed.get(k) or {}
        title = row.get('title') or (chats.get(k) or {}).get('title') or c.get('title') or ''
        rows.append({'machine': name, 'sid': c['sid'], 'name': ' '.join(str(title).split())[:120],
                     'label': labels.get(name) or name, 'weighted': g['w'], 'share': round(100.0 * g['w'] / total, 1),
                     'alive': k in listed, 'sent': bool(row.get('sent') or (sent(k) if sent else False)),
                     'parts': len(keys)})
    rows.sort(key=lambda r: (-r['weighted'], r['machine'], r['sid']))
    out.update(total=total, chats=len(rows) + unnamed, rows=rows[:limit])
    return out


def _running(sessions):
    return sum(1 for s in sessions if s.get('activity') == 'working')


def _cold(sessions):
    """Big chats that have gone cold with nothing running in them. One that waits on the person needs them, cold or
    not, so it is not counted here; after a day of waiting (parked) it is a cold chat like any other."""
    return sum(1 for s in sessions if s.get('cache') == 'cold' and s.get('heavy') and s.get('activity') in ('quiet', 'parked'))


def _isnum(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool) and abs(v) <= sys.float_info.max


def clean_accounts(rows):
    """The accounts a machine reported (agent/sb.py accounts_wire), Claude Code's and Codex's, with only what has the
    right shape: id, name, color, agent, auth, default, signed_in, method, has_key, installed (Codex: whether it is on
    that machine), no_five_hour (Codex: the plan has no 5-hour window), folders, limits, usage. Never a secret: the
    agent sends none. [] from an agent with one account, or from before accounts."""
    out, seen = [], set()
    for a in rows[:17] if isinstance(rows, list) else []:
        if not isinstance(a, dict) or not isinstance(a.get('id'), str) or not ACCOUNT_ID_RE.fullmatch(a['id']) or a['id'] in seen:
            continue
        seen.add(a['id'])
        text = lambda v, most=40: v.strip()[:most] if isinstance(v, str) and v.strip() else None
        row = {'id': a['id'], 'name': text(a.get('name')) or a['id'], 'agent': text(a.get('agent'), 16) or 'claude',
               'auth': a.get('auth') if a.get('auth') in ('plan', 'api_key') else 'plan', 'default': a['id'] == ACCOUNT_DEFAULT}
        if isinstance(a.get('color'), str) and re.fullmatch(r'#[0-9a-fA-F]{6}', a['color']):
            row['color'] = a['color']
        for k in ('signed_in', 'has_key', 'installed', 'no_five_hour', 'metered'):
            if isinstance(a.get(k), bool):
                row[k] = a[k]
        ep = clean_endpoint(a.get('endpoint'))
        if ep:
            row['endpoint'] = ep
        if isinstance(a.get('models'), list):  # the models its agent or API lists, for its picker (Codex, Silk Compute)
            ms = []
            for m in a['models'][:64]:
                mid = m.get('id') if isinstance(m, dict) else None
                if isinstance(mid, str) and ENDPOINT_MODEL_RE.fullmatch(mid) and mid not in [x['id'] for x in ms]:
                    x = {'id': mid, 'label': text(m.get('label')) or mid}
                    efforts = [e for e in m.get('efforts') or [] if isinstance(e, str) and EFFORT_WORD_RE.fullmatch(e)][:12] \
                        if isinstance(m.get('efforts'), list) else []
                    if efforts:  # the effort levels this model takes, as its agent listed them (Codex)
                        x['efforts'] = efforts
                    if isinstance(m.get('default_effort'), str) and EFFORT_WORD_RE.fullmatch(m['default_effort']):
                        x['default_effort'] = m['default_effort']
                    if text(m.get('description'), 200):
                        x['description'] = text(m['description'], 200)
                    if m.get('default') is True:
                        x['default'] = True
                    ms.append(x)
            row['models'] = ms
        if text(a.get('models_note'), 400):  # a model of its API went away or moved up, and what replaced it
            row['models_note'] = text(a['models_note'], 400)
        if text(a.get('method'), 32):
            row['method'] = text(a['method'], 32)
        if isinstance(a.get('folders'), list):
            row['folders'] = [f for f in a['folders'][:64] if isinstance(f, str) and 0 < len(f) <= 400 and '\x00' not in f]
        if isinstance(a.get('home'), str) and 0 < len(a['home']) <= 400:
            row['home'] = a['home']
        if isinstance(a.get('limits'), dict):
            row['limits'] = {k: a['limits'][k] for k in ('five_hour', 'seven_day', 'five_hour_reset', 'seven_day_reset', 'updated', 'merged',
                                                         'no_five_hour', 'five_hour_at')
                             if k in a['limits']}
        u = clean_account(a.get('usage'))
        if u:
            row['usage'] = u
            if 'limits' in row:  # the apps read this row themselves, and an old helper's may be from before a reset
                row['limits'] = settle_row(row['limits'], u)
        out.append(row)
    return out


AGY, OPENCODE, COPILOT = 'antigravity', 'opencode', 'copilot'
# The agents reached over ACP (agent/sb.py ACP_AGENTS). An id is also the name of the setting that turns the agent on, of the feature a
# helper that can run it says, and of what a poll says about it. feature: what the apps get where its model can be picked. need: the
# helper's own word for that. answers: the setting that lets its questions be answered, and the feature that needs.
ACP = {AGY: {'name': 'Antigravity', 'cmd': 'agy', 'page': 'https://antigravity.google/docs/getting-started?tab=cli', 'update': 'agy update',
             'feature': 'agy_model', 'need': 'agy_pick', 'answers': 'agy_answers', 'can_answer': 'agy_answers'},
       OPENCODE: {'name': 'OpenCode', 'cmd': 'opencode', 'page': 'https://opencode.ai/v2/docs', 'update': 'opencode upgrade',
                  'feature': 'opencode_model', 'need': OPENCODE, 'answers': 'opencode_answers', 'can_answer': OPENCODE},
       COPILOT: {'name': 'GitHub Copilot', 'cmd': 'copilot', 'page': 'https://docs.github.com/copilot/how-tos/copilot-cli', 'update': 'copilot update',
                 'feature': 'copilot_model', 'need': COPILOT, 'answers': 'copilot_answers', 'can_answer': COPILOT}}
NOT_WINDOWS = (OPENCODE, COPILOT)  # their chats run on macOS and Linux for now


# Compatibility with helpers that predate per-agent rows or overreported
# controls. Apply the same exclusions to the board and direct requests.
def excluded_controls(agent, features):
    excluded = set()
    if 'model_once' not in features:
        excluded.add('model_once')
    if 'fork' not in features:
        excluded.add('fork')
    if agent in ACP:
        excluded.update(('terminal', 'summary', 'compact', 'fresh', 'handoff', 'fork'))
    elif agent == 'codex':
        excluded.update(('answer', 'interrupt'))
        if 'codex_fresh' not in features:
            excluded.update(('fresh', 'compact', 'handoff'))
        if 'codex_fork' not in features:
            excluded.add('fork')
    return excluded


def allows_control(machine, agent, action):
    """An absent row needs the old protocol. An empty row grants nothing."""
    actions = (machine.get('agent_features') or {}).get(agent)
    if actions is not None and action not in actions:
        return False
    if actions is None and action == 'model_once':
        return True  # older servers restore native models themselves, ACP has its own protocol check
    return action not in excluded_controls(agent, machine.get('features') or ())


def allows_start(machine, agent):
    return allows_control(machine, agent, 'start')


def agent_controls(raw, features, prefs, os_name):
    """Narrow older helpers' claims. Never turn an absent action on."""
    out = {}
    for agent, actions in Fleet._clean_agent_features(raw).items():
        exclude = excluded_controls(agent, features)
        if agent in ACP:
            # Keep an explicit empty row so clients do not fall back to machine flags.
            if not prefs.get(agent) or agent not in features or (os_name == 'windows' and agent in NOT_WINDOWS):
                out[agent] = []
                continue
            if ACP[agent]['feature'] not in features or os_name == 'windows':
                exclude.update(('model_once', 'relaunch'))
        out[agent] = [f for f in actions if f not in exclude]
    return out


# The switch for answering each agent's questions from Switchboard, and what the computer's helper has to know for it
CAN_ANSWER = {'claude_answers': 'claude_answers', **{a['answers']: a['can_answer'] for a in ACP.values()}}
ANSWERS = tuple(CAN_ANSWER)
AGY_FREE = 'agy_free'  # Antigravity sub-chats start and get messages there without a question to the person. Also the helper's feature for it
REMOTE_RUN = 'remote_run'  # Other computers' chats may run one command on a snapshot copy here. Off until turned on in Settings.
SUB_FREE = 'sub_free'  # a helper that runs sub-chats without extra permission questions unless sub_ask is on
GRANTS = ANSWERS + (AGY_FREE, REMOTE_RUN)
AGENTS_ARE = 'agent is claude, codex, antigravity, opencode or copilot'
OPTIONS_PART = 'options_part'  # a helper that leaves the opt-in settings a poll doesn't name as they are
AGY_FAR = "Windows doesn't let Antigravity use a sign-in over SSH. Link that computer with the Switchboard node first."  # = talk.rs NO_SIGN_IN
# The makers' own commands, to show before Install or Update is pressed. The helper has its own copy of what it runs (agent/sb.py
# setup_argv), so nothing sent to it is ever run.
ACP_INSTALL_PS = {AGY: 'irm https://antigravity.google/cli/install.ps1 | iex'}
ACP_INSTALL_SH = {AGY: 'curl -fsSL https://antigravity.google/cli/install.sh | bash', OPENCODE: 'curl -fsSL https://opencode.ai/v2/install | bash',
                  COPILOT: 'curl -fsSL https://gh.io/copilot-install | bash'}


AGY_NO_ASK = ("Asking for Antigravity's models could bring up a password prompt on that computer, so Switchboard didn't. "
              "Press Check again beside Antigravity in Accounts while you're at that computer.")
ACP_MODEL_RE = {AGY: re.compile(r'[a-z0-9][a-z0-9._-]{1,63}'),  # = agent/sb.py AGY_MODEL_LINE's id
                **dict.fromkeys(NOT_WINDOWS, re.compile(r'[A-Za-z0-9][A-Za-z0-9_./:@+-]{0,199}'))}  # = AcpAgent.model_id
ACP_MODELS_MAX = {AGY: 100, OPENCODE: 1000, COPILOT: 1000}


def clean_acp(d, agent):
    """What a computer said of an agent of ACP on it (agent/sb.py agy_wire, oc_wire), checked. None: nothing, or nothing usable."""
    if not isinstance(d, dict) or d.get('state') not in ('ok', 'signed_out', 'missing', 'old', 'unknown'):
        return None
    ver = lambda v: v if isinstance(v, str) and re.fullmatch(r'\d{1,6}(\.\d{1,6}){1,3}', v) else None
    models = [{'id': m['id'], 'label': m['label'][:60]} for m in d.get('models') if isinstance(m, dict)
              and isinstance(m.get('id'), str) and ACP_MODEL_RE[agent].fullmatch(m['id']) and isinstance(m.get('label'), str)][:ACP_MODELS_MAX[agent]] \
        if isinstance(d.get('models'), list) else []
    far = d['state'] == 'ok' and d.get('can_sign_in') is False and d.get('signed_in') is not True  # (an older helper calls that ok)
    state = 'signed_out' if far else d['state']
    usage = clean_account(d.get('usage'), agent=agent) if state == 'ok' and d.get('signed_in') is True else None
    return {**({'models': models} if models else {'models_why': 'prompt'} if d.get('models_why') == 'prompt' else {}), **({'held': True} if d['state'] == 'unknown' and d.get('held') is True else {}), **({'usage': usage} if usage else {}), 'state': state, 'signed_in': d['signed_in'] if isinstance(d.get('signed_in'), bool) else None, 'checked': _num(d.get('checked')),
            'version': ver(d.get('version')), 'need': ver(d.get('need')),
            'brew': d['brew'] if isinstance(d.get('brew'), str) and re.fullmatch(r'brew upgrade --(cask|formula) [a-z0-9][a-z0-9@._+-]{0,80}', d['brew']) else None,
            'can_sign_in': d.get('can_sign_in') is not False}


SETUP_PAGES = {'claude': 'https://code.claude.com/docs/en/setup', 'codex': 'https://learn.chatgpt.com/docs/codex/cli'}
SETUP_SH = {'claude': 'curl -fsSL https://claude.ai/install.sh | bash', 'codex': 'curl -fsSL https://chatgpt.com/codex/install.sh | sh'}
SETUP_PS = {'claude': 'irm https://claude.ai/install.ps1 | iex', 'codex': 'irm https://chatgpt.com/codex/install.ps1 | iex'}
SETUP_UPDATE_RE = re.compile(r'(claude|codex) update|brew upgrade --(cask|formula) [a-z0-9][a-z0-9@._+-]{0,80}|winget upgrade --exact --id Anthropic\.ClaudeCode')


CODEX_OLD_COPY = 'An older copy of Codex is there, and its installer replaces that only after a yes. Open PowerShell there, run {cmd} and answer y.'  # = agent/sb.py
OPEN_ONCE = 'macOS may ask before it opens {name}: open Terminal on that Mac, run {cmd} once and choose Open, then press Check again.'  # agent/sb.py's ends in "then try again"


def clean_setup(d):
    """What a computer said of Claude Code and Codex on it (agent/sb.py setup_or_nothing), checked."""
    out = {}
    for agent in SETUP_PAGES:
        x = d.get(agent) if isinstance(d, dict) else None
        if isinstance(x, dict) and isinstance(x.get('here'), bool):
            out[agent] = {'here': x['here'], 'slow': x.get('slow') is True, 'held': x.get('held') is True, 'old_copy': x.get('old_copy') is True, 'version': x['version'] if isinstance(x.get('version'), str) and re.fullmatch(r'[0-9][0-9A-Za-z.+-]{0,31}', x['version']) else None,
                          'update': x['update'] if isinstance(x.get('update'), str) and SETUP_UPDATE_RE.fullmatch(x['update']) else None, 'key_set': x.get('key_set') is True,
                          **({'signed_in': x['signed_in']} if agent == 'codex' and isinstance(x.get('signed_in'), bool) else {})}
    return out


def setup_view(d, os):
    """clean_setup's answer for the apps. action: what can be done there, with the command it runs. None: only what `page` says.
    state 'unknown': it may be there (too slow to say its version, held by macOS, or in a folder that couldn't be read). 'unsupported': the helper there is from
    before Switchboard installed Codex on Windows (#613) and doesn't look for it.
    signed_in (Codex): what it last said of its normal folder there, ~/.codex. Left out when nobody can say (#915)."""
    out = {'codex': {'version': None, 'action': None, 'command': None, 'page': SETUP_PAGES['codex'], 'state': 'unsupported',
                      'why': 'Update Switchboard there first. Then Codex can be installed from here.'}} if d and os == 'windows' else {}
    for agent, x in (d or {}).items():
        if x['here'] and not x['version'] and x.get('held'):  # nothing there starts it by itself, and installing it again is no help
            out[agent] = {'version': None, 'action': None, 'command': None, 'page': SETUP_PAGES[agent], 'state': 'unknown',
                          'why': OPEN_ONCE.format(name={'claude': 'Claude Code', 'codex': 'Codex'}[agent], cmd=agent),
                          **({'key_set': True} if x.get('key_set') else {})}
            continue
        if x.get('old_copy'):  # neither Install nor Update can do anything with it
            out[agent] = {'version': x['version'], 'action': None, 'command': None, 'page': SETUP_PAGES[agent], 'why': CODEX_OLD_COPY.format(cmd=SETUP_PS['codex'])}
            continue
        there = x['here'] and x['version']  # (one that doesn't run can be installed again)
        command = x['update'] if there else (SETUP_PS if os == 'windows' else SETUP_SH).get(agent)
        unsure = x['here'] and not x['version']
        label = {'claude': 'Claude Code', 'codex': 'Codex'}[agent]
        out[agent] = {'version': x['version'], 'action': ('update' if there else 'install') if command else None, 'command': command, 'page': SETUP_PAGES[agent],
                      **({'state': 'unknown'} if unsure else {}),
                      **({'why': f"Can't tell whether {label} is on this computer. Check again."} if unsure and not x.get('slow') else {}),
                      **({'signed_in': x['signed_in']} if there and 'signed_in' in x else {}),
                      **({'key_set': True} if x.get('key_set') else {})}
    return out


def acp_view(d, os, agent, skew=0.0):
    """clean_acp's answer for the apps, with the command that Install or Update would run there."""
    out = {k: v for k, v in (d or {}).items() if k not in ('brew', 'models', 'models_why', 'held')}  # (models: GET /api/models has them)
    if isinstance(out.get('usage'), dict) and skew:
        u = dict(out['usage'])
        for k in ('at', 'tried'):
            if _num(u.get(k)):
                u[k] = round(u[k] + skew, 1)
        out['usage'] = u
    if (d or {}).get('models_why'):
        out['models_note'] = AGY_NO_ASK
    if (d or {}).get('held'):
        out['why'] = OPEN_ONCE.format(name=ACP[agent]['name'], cmd=ACP[agent]['cmd'])
    elif out.get('state') in ('missing', 'old', 'unknown'):
        install = (ACP_INSTALL_PS if os == 'windows' else ACP_INSTALL_SH).get(agent)
        new = out['state'] != 'old' or agent == OPENCODE and str(d['version']).startswith('1.')  # (1.x doesn't update to what is needed)
        out['install'] = {'page': ACP[agent]['page'], 'command': install if new else d['brew'] or ACP[agent]['update']}
    return out


ENDPOINT_MODEL_RE = re.compile(r'[A-Za-z0-9._:/@\[\]-]{1,120}')  # = agent/sb.py ACCOUNT_MODEL_RE
EFFORT_WORD_RE = re.compile(r'[a-z][a-z0-9_-]{1,23}')  # an effort level an agent listed (= flags.CODEX_EFFORT_RE)
ENDPOINT_SLOTS = ('default', 'fable', 'opus', 'sonnet', 'haiku', 'small_fast')
ENDPOINT_PRESETS = ('silk', 'custom')


def clean_endpoint(ep):
    """An account's API endpoint as a machine reported it: the preset, base URL and model slots. Never a key: the
    agent sends none. None when it is not one."""
    if not isinstance(ep, dict):
        return None
    out = {}
    if ep.get('preset') in ENDPOINT_PRESETS:
        out['preset'] = ep['preset']
    if isinstance(ep.get('base_url'), str) and re.fullmatch(r'https?://[A-Za-z0-9.:/_~-]{1,250}', ep['base_url']):
        out['base_url'] = ep['base_url']
    models = ep.get('models') if isinstance(ep.get('models'), dict) else {}
    models = {k: v for k, v in models.items() if k in ENDPOINT_SLOTS and isinstance(v, str) and ENDPOINT_MODEL_RE.fullmatch(v)}
    if models:
        out['models'] = models
    return out or None


def usage_pair(report):
    windows = {}
    for r in report.get('limits') or []:
        kind = {'session_scoped': 'session', 'weekly_scoped': 'weekly_all'}.get(r['kind'], r['kind'])
        if kind in ('session', 'weekly_all') and _num(r.get('reset')):
            windows.setdefault(kind, set()).add(int(r['reset']))
    if len(windows) == 2 and all(len(x) == 1 for x in windows.values()):
        return (report.get('plan'), next(iter(windows['session'])), next(iter(windows['weekly_all'])))


def same_usage(a, b):
    key = a.get('usage_id')
    return isinstance(key, str) and bool(re.fullmatch('[0-9a-f]{32}', key)) and key == b.get('usage_id')


def usage_history(new, old):
    """Keep an older number only for the very same limit and reset."""
    if not old or not new or not old.get('at') or not new.get('at') or new['at'] < old['at']:
        return new
    before = {(r['kind'], r.get('label')): r for r in old.get('limits') or []}
    rows = []
    for row in new.get('limits') or []:
        r = dict(row)
        prior = before.pop((r['kind'], r.get('label')), {})
        if r.get('reset') is None and r.get('pct') is None and (prior.get('reset') or 0) > new['at']:
            r['reset'] = prior['reset']
        if r.get('reset') and prior.get('reset') == r['reset'] and r['reset'] > new['at']:
            at = prior.get('previous_at', old['at'])
            if prior.get('pct') is not None and r.get('previous_at') and r['previous_at'] < at:
                r.update(pct=None)
            if prior.get('pct') is not None and at < new['at']:
                if r.get('pct') is None:
                    r.update(pct=prior['pct'], previous_at=at)
                elif prior['pct'] - r['pct'] >= 1:
                    r['added_at'] = new['at']
            if prior.get('added_at'):
                r.setdefault('added_at', prior['added_at'])
        rows.append(r)
    for r in before.values():
        if r.get('kind') not in ('session', 'weekly_all', 'session_scoped', 'weekly_scoped'):
            continue
        if new.get('no_session') and r['kind'] == 'session':
            continue
        if (r.get('reset') or 0) > new['at'] and r.get('pct') is not None:
            rows.append(dict(r, previous_at=r.get('previous_at', old['at'])))
        else:
            rows.append(dict(kind=r['kind'], label=r.get('label'), pct=None, reset=None))
    return dict(new, limits=rows[:16])


def usage_cards(machines, now=0):
    """Share history only among verified sign-ins to one provider."""
    groups = {}
    for m in machines:
        if m.get('accounts'):
            m['accounts'] = [dict(a) for a in m['accounts']]
        providers = list(m.get('accounts') or [])
        if m.get(AGY):
            m[AGY] = dict(m[AGY])
            providers.append(m[AGY])
        for row in providers:
            report = row.get('usage')
            if not report or row.get('signed_in') is False or row.get('auth') == 'api_key':
                continue
            agent = AGY if row is m.get(AGY) else row.get('agent') or 'claude'
            key = report.get('usage_id')
            if isinstance(key, str) and re.fullmatch('[0-9a-f]{32}', key):
                groups.setdefault((agent, key), []).append(row)
    for rows in groups.values():
        last = None
        for row in sorted(rows, key=lambda a: a['usage'].get('at') or 0):
            if row['usage'].get('at'):
                last = row['usage'] = usage_history(row['usage'], last)


def clean_account(a, *, agent=None):
    """A machine's account usage report (agent/sb.py account_report) with only what has the right shape, so one
    machine's odd answer never reaches the apps: percents 0 to 100, short strings, money as {minor, currency, exp}.
    None when it is not a report."""
    if not isinstance(a, dict):
        return None
    text = lambda v, most=64: v.strip()[:most] if isinstance(v, str) and v.strip() else None
    num = lambda v: v if _isnum(v) else None
    pct = lambda v: max(0, min(100, v)) if _isnum(v) else None

    def money(m):
        if not isinstance(m, dict) or not _isnum(m.get('minor')):
            return None
        exp = m.get('exp')
        return {'minor': m['minor'], 'currency': text(m.get('currency'), 8),
                'exp': exp if isinstance(exp, int) and not isinstance(exp, bool) and 0 <= exp <= 4 else 2}
    out = {'at': num(a.get('at')), 'tried': num(a.get('tried')), 'error': text(a.get('error'), 160),
           'plan': text(a.get('plan'), 32), 'available': a.get('available') is not False, 'limits': [], 'extra': None, 'products': None}
    if (agent == AGY or a.get('agent') == AGY) and out['error'] and out['error'] != 'Antigravity took too long to answer':
        out['error'] = 'Antigravity usage could not be read'
    for r in a.get('limits') if isinstance(a.get('limits'), list) else []:
        if isinstance(r, dict) and text(r.get('kind')) and (pct(r.get('pct')) is not None or agent == AGY):
            out['limits'].append({'kind': text(r['kind']), 'pct': pct(r['pct']), 'reset': num(r.get('reset')), 'label': text(r.get('label')),
                                  'severity': text(r.get('severity'), 16), 'active': r.get('active') is True})
    out['limits'] = out['limits'][:16]
    e = a.get('extra')
    if isinstance(e, dict):
        flag = lambda k: e[k] if isinstance(e.get(k), bool) else None
        out['extra'] = {'enabled': flag('enabled'), 'used': money(e.get('used')), 'limit': money(e.get('limit')),
                        'balance': money(e.get('balance')), 'pct': pct(e.get('pct')), 'reason': text(e.get('reason')),
                        'limit_reached': e.get('limit_reached') is True, 'auto_reload': flag('auto_reload')}
    p = a.get('products')
    if isinstance(p, dict) and isinstance(p.get('rows'), list):
        rows = [{'key': text(r.get('key')) or '', 'name': text(r.get('name')), 'pct': pct(r.get('pct')), 'of_limit': pct(r.get('of_limit'))}
                for r in p['rows'] if isinstance(r, dict)]
        rows = [r for r in rows if r['name'] and r['pct'] is not None][:16]
        if rows:
            out['products'] = {'as_of': num(p.get('as_of')), 'start': num(p.get('start')), 'rows': rows}
    if isinstance(a.get('usage_id'), str) and re.fullmatch(r'[0-9a-f]{32}', a['usage_id']):
        out['usage_id'] = a['usage_id']
    if a.get('no_session') is True:  # Codex: the plan has a week and no 5-hour window
        out['no_session'] = True
    if a.get('no_balance') is True:  # a custom API account: its API has no balance to read (not an error)
        out['no_balance'] = True
    if a.get('metered') is True:  # an API account (Silk Compute): a balance in money, no plan windows
        out['metered'] = True
        out['balance'] = num(a.get('balance'))
        out['currency'] = text(a.get('currency'), 8)
        out['plan_active'] = a.get('plan_active') is True
        for k in ('plan_remaining', 'plan_allowance', 'resets_at'):
            out[k] = num(a.get(k))
        out['plan_used_pct'] = pct(a.get('plan_used_pct'))
    cr = a.get('credits')
    if isinstance(cr, dict):  # Codex: the account's credits, as Codex says them (a balance is text)
        out['credits'] = {'has': cr.get('has') is True, 'unlimited': cr.get('unlimited') is True, 'balance': plain_count(text(cr.get('balance'), 32))}
    if out['at'] is None and not out['error']:
        return None
    return out


def sane_limits(lim, now):
    """One sighting of the plan numbers with what cannot be true taken out, so that a single garbled reading never
    stands as "the highest this week": a percent that is not 0 to 100 (a little over reads as 100), or a window
    that would end later than one starting now could (5 hours, 7 days)."""
    out = dict(lim)
    for pct, reset, span in (('five_hour', 'five_hour_reset', FIVE_HOURS), ('seven_day', 'seven_day_reset', WEEK)):
        v, r = lim.get(pct), lim.get(reset)
        if r is not None and not _isnum(r):
            out[reset] = None
        if v is None:
            continue
        if not _isnum(v) or not 0 <= v <= PCT_MOST or (_isnum(r) and r > now + span + RESET_SLACK):
            out[pct] = out[reset] = None
        elif v > 100:
            out[pct] = 100
    return out


def said_row(rep):
    """An account usage report's 5 hours and week as a row of plan numbers marked `said` (settle_limits), or None
    when it has neither. One at 0% may have no reset time: no window is open."""
    if not isinstance(rep, dict) or not _num(rep.get('at')) or not isinstance(rep.get('limits'), list):
        return None
    out = {'five_hour': None, 'seven_day': None, 'five_hour_reset': None, 'seven_day_reset': None}
    for r in rep['limits']:
        pct, reset = {'session': ('five_hour', 'five_hour_reset'), 'weekly_all': ('seven_day', 'seven_day_reset')}.get(r.get('kind'), (None, None))
        if pct and not r.get('previous_at') and out[pct] is None and _isnum(r.get('pct')) and (_num(r.get('reset')) or r['pct'] == 0):
            out[pct], out[reset] = r['pct'], r.get('reset')
    if out['five_hour'] is None and out['seven_day'] is None:
        return None
    return dict(out, updated=rep['at'], said=True)


def settle_row(lim, rep):
    """One machine's numbers for an account, settled by that machine's own report (both on its clock)."""
    said = said_row(rep)
    if not said:
        return lim
    row = settle_limits([dict(lim), said])[0]
    row.pop('seven_day_at', None)  # `updated` says the same, and is what _newest_limits moves to the server's clock
    return row


def settle_limits(rows):
    """The account's own report (a row marked `said`) is a direct answer at a known time, so what was seen before it
    can no longer be higher: the plan was reset inside the window, or that reading was wrong. Each window of an older
    row that is as high or higher, or ends later than the report says, becomes what the report said. A report of 0%
    with no reset time says no window is open: an older one is over. Only the newest report counts. Changes the rows.
    The agent's rule (agent/sb.py settle_limits).
    A higher number within SAID_ROUND, seen up to SAID_NEAR before the report, is the same use rounded up: it stands,
    and the report confirms it at its own time. An older one is not rounding. It is from before a reset that the plan
    has since used its way back up to, and it used to stand with its old time (#847)."""
    num = _isnum
    for pct, reset in (('five_hour', 'five_hour_reset'), ('seven_day', 'seven_day_reset')):
        said = max((r for r in rows if r.get('said') and num(r.get('updated')) and num(r.get(pct)) and (num(r.get(reset)) or r[pct] == 0)),
                   key=lambda r: r['updated'], default=None)
        if said is None:
            continue
        t, p, end = said['updated'], said[pct], said.get(reset)
        for r in rows:
            seen = r.get(pct + '_at') if num(r.get(pct + '_at')) else r.get('updated') if num(r.get('updated')) else 0
            if r is said or not num(r.get(pct)) or not num(r.get(reset)) or seen >= t:
                continue
            if not num(end):
                r[reset] = min(r[reset], t)
            elif r[reset] - end > RESET_SLACK or (end - r[reset] <= RESET_SLACK and r[pct] >= p):
                if r[reset] - end > RESET_SLACK or r[pct] > p + SAID_ROUND or seen < t - SAID_NEAR:
                    r[pct], r[reset] = p, end
                r[pct + '_at'] = t
                if pct == 'seven_day':
                    r['updated'] = t
        if not num(end):
            said[pct] = None  # it says nothing is open, and is no sighting of a window itself
    return rows


def merge_limits(rows, now):
    """One answer from many sightings of the plan numbers (dicts with five_hour, seven_day, their reset times and
    `updated`, when a reply saw them). Each window is read by itself: of the sightings whose window is still open,
    the one that resets last is the current window, and the highest percent in it is the truth, because use only
    grows inside a window and a chat that has not replied for a while still shows an older, lower number. A plan
    that was reset early is settled before this (settle_limits, Fleet._newest_limits). `updated` is when that highest
    number was last seen. With no open window, the newest sighting stands (its reset time says it is over). Readings that cannot be true are left out first (sane_limits). None when nobody saw a number. The
    agent merges its chats the same way (agent/sb.py merge_limits); one account is assumed."""
    num = _isnum  # a percent may be 0
    at = lambda r: r.get('updated') if num(r.get('updated')) else 0
    rows = [sane_limits(r, now) for r in rows if isinstance(r, dict)]
    rows = [r for r in rows if num(r.get('five_hour')) or num(r.get('seven_day'))]
    if not rows:
        return None

    def window(pct, reset):
        live = [r for r in rows if num(r.get(pct)) and num(r.get(reset)) and r[reset] > now]
        if not live:
            return None
        end = max(r[reset] for r in live)
        live = [r for r in live if end - r[reset] <= RESET_SLACK]
        top = max(r[pct] for r in live)
        return max((r for r in live if r[pct] == top), key=at)
    newest = max(rows, key=at)
    week = window('seven_day', 'seven_day_reset') or max((r for r in rows if num(r.get('seven_day'))), key=at, default=None)
    # No open 5-hour window: the last one anybody saw within the week (its reset time says it is over), else what
    # the newest reply saw. Nothing there means the plan does not report one.
    past = [r for r in rows if num(r.get('five_hour')) and num(r.get('five_hour_reset')) and r['five_hour_reset'] > now - WEEK]
    five = window('five_hour', 'five_hour_reset') or max(past, key=lambda r: r['five_hour_reset'], default=None) or newest
    week = week or {}
    return {'five_hour': five.get('five_hour'), 'seven_day': week.get('seven_day'),
            'five_hour_reset': five.get('five_hour_reset') if five.get('five_hour') is not None else None,
            'seven_day_reset': week.get('seven_day_reset'), 'updated': (week or five).get('updated'),
            **({'five_hour_seen': five.get('updated')} if week and five.get('updated') != week.get('updated') else {})}


def _projected(used, reset, now, week=WEEK, since=None, seen=None):
    """Weekly use at reset if the rest of the week goes like the part so far, which began at `since` when the plan
    was reset inside the week. None once the reset has passed: the number is last week's. seen: when the number was
    last seen. One older than PACE_OLD gives no pace."""
    if used is None or not reset or reset <= now or (_isnum(seen) and now - seen > PACE_OLD):
        return None
    start = max(reset - week, since or 0)
    if now - start < 0.05 * week:  # too early in the week to say
        return None
    return round(used * (reset - start) / (now - start))


def why_old(rep, support):
    """Why there are no newer plan numbers, from the account's usage report and who could get one (Fleet.account). None
    when nothing is known to be wrong."""
    if not support.get('able'):
        return 'New ones come only with a reply, because no computer here can ask for a usage report.'
    if not support.get('online'):
        return 'New ones cannot come now, because no computer that can ask for them is online.'
    err = (rep or {}).get('error')
    return f'The last try to get new ones failed: {err.rstrip(".")}.' if isinstance(err, str) and err.strip() else None


def _short(e):
    s = str(e) or type(e).__name__
    if isinstance(e, subprocess.TimeoutExpired):
        s = 'timed out'
    return s.strip()[:160]


# ---- the week so far, for the iPhone widgets (week strip and trace)

def _zone(tz):
    if not isinstance(tz, str):
        return tz
    try:
        from zoneinfo import ZoneInfo
        return ZoneInfo(tz)
    except Exception:  # no tz database: the server's own time
        return None


def _midnight_after(ts, tz):
    day = datetime.fromtimestamp(ts, tz).date() + timedelta(days=1)
    return datetime.combine(day, dtime(0), tzinfo=tz).timestamp()


def week_days(reset, tz=DAY_TZ):
    """The week that ends at `reset` as seven (start, end) spans on calendar days in `tz`.

    A week that does not start at midnight touches eight calendar days; the shorter end piece joins its neighbour,
    so a Thursday 9 AM reset gives Thu (from 9 AM) through Wed (to Thursday 9 AM). The iPhone draws the same columns.
    """
    tz = _zone(tz)
    start = reset - WEEK
    edges, t = [start], start
    while True:
        t = _midnight_after(t, tz)
        if t >= reset:
            break
        edges.append(t)
    edges.append(reset)
    while len(edges) > 8:
        if edges[1] - edges[0] < edges[-1] - edges[-2]:
            del edges[1]
        else:
            del edges[-2]
    return list(zip(edges, edges[1:]))


def _pct_at(points, t):
    """The weekly percent at `t` from known (ts, pct) points in time order; None when it cannot be told.
    Between two points it is a straight line, unless they are far apart and usage grew in between."""
    before = after = None
    for p in points:
        if p[0] <= t:
            before = p
        if p[0] >= t:
            after = p
            break
    if before is None or after is None:
        return None
    if after[0] == before[0]:
        return after[1]
    if after[1] - before[1] > 1 and after[0] - before[0] > GAP:
        return None
    return before[1] + (after[1] - before[1]) * (t - before[0]) / (after[0] - before[0])


def _used(points, a, b, cut=None):
    """Percent used from `a` to `b`, off known (ts, pct) points, or None when they cannot tell. cut: the plan was
    reset then, back to 0. A span that holds the reset counts from it, as the budget does; one before it reads the
    points from before."""
    if cut is not None and b > cut:
        points = [(cut, 0.0)] + [p for p in points if p[0] >= cut]
        lo = 0.0 if a <= cut else _pct_at(points, a)
    else:
        if cut is not None:
            points = [p for p in points if p[0] < cut]
            points = points + [(cut, points[-1][1])] if points else []
        lo = _pct_at(points, a)
    hi = _pct_at(points, b)
    return None if lo is None or hi is None else round(max(0.0, hi - lo), 1)


def week_daily(samples, pct, reset, now, tz=DAY_TZ, cut=None):
    """Percent of the weekly limit used on each day of the week so far, ending with today. None for a day the
    samples cannot account for: the server was not keeping them yet, or was down while usage grew. cut: see _used."""
    start = reset - WEEK
    points = [(start, 0.0)] + [(t, p) for t, p in samples if start < t < now] + [(now, float(pct))]
    out = []
    for a, b in week_days(reset, tz):
        if a >= now:
            break
        out.append(_used(points, a, min(b, now), cut))
    return out


def week_trace(samples, reset):
    """The samples thinned to about one an hour (the last one in each hour since the reset), as [ts, pct]."""
    start, hours = reset - WEEK, {}
    for t, p in samples:
        hours[int((t - start) // 3600)] = [int(t), round(p, 1)]
    return [hours[h] for h in sorted(hours)]


def local_midnight(ts, tz=DAY_TZ):
    """The start of the local calendar day `ts` falls on, in `tz`."""
    tz = _zone(tz)
    return datetime.combine(datetime.fromtimestamp(ts, tz).date(), dtime(0), tzinfo=tz).timestamp()


def end_of_day(ts, tz=DAY_TZ):
    """The midnight that ends the local calendar day `ts` falls on, in `tz`."""
    return _midnight_after(ts, _zone(tz))


def before_today(seen, now, tz=DAY_TZ):
    """True when plan numbers last seen at `seen` are from before today: they say nothing of today's use. Ones a few
    minutes old still count right after midnight."""
    return _isnum(seen) and seen < local_midnight(now, tz) and now - seen > LIMITS_FRESH


def today_used(samples, pct, reset, now, tz=DAY_TZ, cut=None):
    """Percent of the weekly limit used today (local midnight in `tz`, or the weekly reset if that came later, up to
    now): the weekly percent now minus the weekly percent at the day's start, never negative. The start is read off
    the samples like week_daily does; when they cannot tell it (the server was down across midnight while usage grew),
    the day's first sample stands in. cut: the plan was reset inside the week then, so the day counts from there.
    None when nothing can be said."""
    if pct is None or not reset or reset <= now:
        return None
    start = max(reset - WEEK, cut or 0)
    lo = max(local_midnight(now, tz), start)
    points = [(start, 0.0)] + sorted((t, p) for t, p in samples if start < t < now and p is not None) + [(now, float(pct))]
    base = _pct_at(points, lo)
    if base is None:
        later = [p for t, p in points if lo <= t < now]
        if not later:
            return None
        base = later[0]
    return round(max(0.0, float(pct) - base), 1)


def days_used(samples, pct, reset, now, tz=DAY_TZ, cut=None):
    """[{day, used}] for each local calendar day in `tz` of the week that ends at `reset`, from its first day to the
    day `now` falls on: the weekly percent at the day's end (or now) minus the percent at its start, never negative.
    The percent at each midnight is read off the samples like week_daily does, so the days add up to the week so
    far; a day the samples cannot account for (the server was not keeping them yet, or was down while usage grew) is
    None. The last day is today_used, the number the budget counts. cut: the plan was reset inside the week then;
    that day counts from the reset, and the days before it keep what they used."""
    if pct is None or not reset:
        return []
    tz = _zone(tz)
    start, end = reset - WEEK, min(now, reset)
    points = [(start, 0.0)] + sorted((t, float(p)) for t, p in samples if start < t < end and p is not None) + [(end, float(pct))]
    out, d, last = [], datetime.fromtimestamp(start, tz).date(), datetime.fromtimestamp(end, tz).date()
    while d <= last:
        a = max(start, datetime.combine(d, dtime(0), tzinfo=tz).timestamp())
        b = min(end, datetime.combine(d + timedelta(days=1), dtime(0), tzinfo=tz).timestamp())
        used = _used(points, a, b, cut)
        if d == last and now < reset:
            used = today_used(samples, pct, reset, now, tz, cut)
        out.append({'day': d.isoformat(), 'used': used})
        d += timedelta(days=1)
    return out


class WeekHistory:
    """The weekly percent, written down at most every 15 minutes, for the current week only.

    Kept in a small JSON file in the server's state dir, so a restart keeps the week. Samples from before the
    current weekly reset are dropped, so the file never holds more than a week (under 700 samples).
    """
    KEEP = 800
    WEEKS = 8  # past weeks kept in week_archive.json, newest first

    def __init__(self, path, every=SAMPLE_EVERY, tz=DAY_TZ, archive=None, account=ACCOUNT_DEFAULT):
        self.path, self.every, self.tz, self.account = Path(path), every, tz, account
        self.archive = Path(archive) if archive else self.path.with_name('week_archive.json')
        self.lock = threading.Lock()
        self.reset, self.samples, self.weeks = None, [], []
        self.cut = None  # [when, percent before it]: the plan was reset inside this week (None before it: the week moved)
        self._load()

    def _load(self):
        # A file that cannot be read goes back to its last good copy (durable.load); with none, the history starts
        # over and the damaged file is kept beside it. keep: the archive is written once a week.
        # each file says whose it is; one from before accounts says nothing and is the default account's
        mine = lambda d: (d.get('account') or ACCOUNT_DEFAULT) == self.account
        self.old = durable.Memory(self.archive, self._take_weeks, lambda d: isinstance(d.get('weeks'), list) and mine(d), keep=True, indent=None)
        self.mem = durable.Memory(self.path, self._take, lambda d: mine(d) and self._week(d), keep=True, indent=None)
        self.old.said = self.mem.said = False
        self._open()

    def _open(self):  # caller holds lock
        """Whether both files are what the memory holds (durable.Memory)."""
        return all([self.old.open(), self.mem.open()])

    def _said(self, mem, status):
        if status in (durable.RECOVERED, durable.BROKEN) and not mem.said:
            mem.said = True
            what = 'its last good copy is in use' if status == durable.RECOVERED else 'it starts over' if mem.loaded else 'it is read again at the next poll'
            log(f'{mem.path.name} could not be read: {what}')

    def _take_weeks(self, d, status):
        self._said(self.old, status)
        weeks = [w for w in (d or {}).get('weeks') or [] if isinstance(w, dict) and isinstance(w.get('reset'), (int, float))]
        self.weeks = sorted(weeks, key=lambda w: -w['reset'])[:self.WEEKS]

    def _take(self, d, status):
        self._said(self.mem, status)
        self.reset, self.samples, self.cut = None, [], None
        if d is None:
            return
        self.reset, self.samples = self._week(d)
        self.samples = self.samples[-self.KEEP:]
        cut = d.get('cut')
        if isinstance(cut, list) and len(cut) == 2 and _isnum(cut[0]) and (cut[1] is None or _isnum(cut[1])):
            self.cut = cut

    @staticmethod
    def _week(d):
        """(reset, samples) from the file's JSON, or None when it holds something else."""
        try:
            reset = float(d['reset'])
            samples = sorted([float(t), float(p)] for t, p in d['samples'])
            if _isnum(reset) and all(_isnum(t) and _isnum(p) for t, p in samples):
                return reset, samples
            return None
        except (ValueError, TypeError, KeyError, OverflowError):
            return None

    def record(self, pct, reset, now, said=None):
        """Keeps the weekly percent now if the last sample is 15 minutes old. True when it was written down. said: the
        account's own report (Fleet.said). Only it can say the plan was reset inside the week: a lower number, or
        an earlier end, without it is a machine that is gone or another account's."""
        if pct is None or not reset or reset <= now:  # unknown, or numbers from a week that is over
            return False
        if not _isnum(pct) or not 0 <= pct <= PCT_MOST or reset > now + WEEK + RESET_SLACK:
            return False  # not a reading: no week ends more than seven days from now
        pct = min(pct, 100)
        with self.lock:
            if not self._open():
                return False  # dropped: the next poll brings it again
            if self.reset is not None and self.reset > now + WEEK + RESET_SLACK:
                self.reset, self.samples, self.cut = None, [], None  # one such reading was kept by an older server: it goes
            told = said['updated'] if said and _isnum(said.get('seven_day')) and _num(said.get('seven_day_reset')) \
                and abs(said['seven_day_reset'] - reset) <= RESET_SLACK and (not self.samples or self.samples[-1][0] <= said['updated']) else None
            cut = False
            if self.reset is not None and told and self.reset - reset > RESET_SLACK:
                self.cut, cut = [float(now), None], True  # the reset moved the week's end earlier
            elif self.reset is not None and self.reset - reset > RESET_SLACK:
                # A week that ends before the one being kept, which is still running: numbers from somewhere else
                # (a second account). One week is kept; this one is not written into it.
                return False
            if self.reset is None or reset - self.reset > RESET_SLACK:
                if self.reset is not None and self.reset <= now:
                    self._archive()  # only a week that ran to its end is a past week; one cut short is not
                # a new week (or an early reset): what was kept belongs to the last one
                self.cut = [float(now), None] if self.reset is not None and self.reset > now else None
                self.samples = []
            elif not cut:
                cut = self._dropped(pct, now, told)
            self.reset = reset
            self.samples = [s for s in self.samples if reset - WEEK <= s[0] <= now]
            if self.samples and not cut and now - self.samples[-1][0] < self.every:
                return False
            self.samples = (self.samples + [[float(now), float(pct)]])[-self.KEEP:]
            try:
                self.mem.save({'account': self.account, 'reset': self.reset, 'samples': self.samples, 'cut': self.cut})
            except OSError:
                pass  # kept in memory; the next sample writes the file again
            return True

    def _dropped(self, pct, now, told):
        """The same week, and the percent may have dropped. True when the kept week changed for it. Under the lock."""
        if self.cut and self.cut[1] is not None and now - self.cut[0] <= SAID_WRONG and pct >= self.cut[1] - SAID_ROUND:
            # Back where it was: that report was the wrong reading, and the week goes on as if it never came.
            self.samples, self.cut = [s for s in self.samples if s[0] < self.cut[0]], None
            return True
        changed = False
        while told is not None:
            live = [s for s in self.samples if not self.cut or s[0] >= self.cut[0]]
            high = [i for i, s in enumerate(live) if s[1] > pct + SAID_ROUND]
            if not high:
                break
            # The last stretch of higher samples, and the first low one after it. There may be one already: an older
            # server wrote the drop down, or the last high sample is a little newer than the report that came with it.
            last = first = high[-1]
            while first and live[first - 1][1] > pct + SAID_ROUND:
                first -= 1
            end = live[last + 1][0] if last + 1 < len(live) else float(now)
            changed = True
            if first and end - live[first][0] <= SAID_WRONG:
                # It was this low until a moment before: the high number was the wrong reading, not use that a reset
                # took. Without it, look again.
                self.samples = [s for s in self.samples if not live[first][0] <= s[0] <= live[last][0]]
                continue
            self.cut = [end, float(max(p for _, p in live[first:last + 1]))]
            break
        return changed

    def since(self, reset):
        """When the plan was reset inside the week that ends at `reset`, or None."""
        with self.lock:
            return self._cut(reset)

    def _cut(self, reset):
        same = self.cut and self.reset is not None and reset and abs(reset - self.reset) <= RESET_SLACK
        return self.cut[0] if same and self.cut[0] > reset - WEEK else None

    def last_at(self):
        """When last()'s sample was written down, or 0."""
        with self.lock:
            return self.samples[-1][0] if self.samples else 0

    def last(self):
        """(reset, percent) of the newest sample, or None: where the week stood when it was last written down."""
        with self.lock:
            self._open()
            return (self.reset, self.samples[-1][1]) if self.reset is not None and self.samples else None

    def _archive(self):
        """Keep the week that just ended (its last percent and its days) in week_archive.json. Called under the lock."""
        if self.reset is None or not self.samples:
            return
        old = self.reset
        pct = self.samples[-1][1]  # where the week ended, as far as anyone saw
        week = {'reset': old, 'pct': round(pct, 1), 'days': days_used(self.samples, pct, old, old, self.tz, self._cut(old))}
        self.weeks = ([week] + [w for w in self.weeks if abs(w['reset'] - old) > RESET_SLACK])[:self.WEEKS]
        self.weeks.sort(key=lambda w: -w['reset'])
        try:
            self.old.save({'account': self.account, 'weeks': self.weeks})
        except OSError:
            pass  # kept in memory until the next archive

    def usage(self, pct, reset, now):
        """(days of this week so far, past weeks newest first) for GET /api/usage."""
        with self.lock:
            self._open()
            weeks = [dict(w) for w in self.weeks]
            same = self.reset is not None and reset and abs(reset - self.reset) <= RESET_SLACK
            samples = [tuple(s) for s in self.samples if reset - WEEK <= s[0] <= now] if same else []
            cut = self._cut(reset)
        if not reset or reset <= now:
            return [], weeks
        return days_used(samples, pct, reset, now, self.tz, cut), weeks

    def today(self, pct, reset, now):
        """Percent of the week used today so far (today_used), for the usage budget."""
        if pct is None or not reset or reset <= now:
            return None
        with self.lock:
            same = self.reset is not None and abs(reset - self.reset) <= RESET_SLACK
            samples = [tuple(s) for s in self.samples if reset - WEEK <= s[0] <= now] if same else []
            cut = self._cut(reset)
        return today_used(samples, pct, reset, now, self.tz, cut)

    def view(self, pct, reset, now):
        """(week_daily, week_trace) for the week ending at `reset`; empty lists when there is nothing to say yet."""
        if pct is None or not reset or reset <= now:
            return [], []
        with self.lock:
            same = self.reset is not None and abs(reset - self.reset) <= RESET_SLACK
            samples = [tuple(s) for s in self.samples if reset - WEEK <= s[0] <= now] if same else []
            cut = self._cut(reset)
        return week_daily(samples, pct, reset, now, self.tz, cut), week_trace(samples, reset)
