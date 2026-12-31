"""Switchboard: every Claude session on every machine, in one page. LAN + Tailscale only, no login."""
import base64, errno, gzip, hashlib, ipaddress, json, os, re, socket, socketserver, subprocess, sys, threading, time, traceback, uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit
from concurrent.futures import Future
import urllib.error
from concurrent.futures import Future
from urllib.request import urlopen

sys.path.insert(0, str(Path(__file__).resolve().parent))
import board_stream  # noqa: E402
import carryon as carryon_mod  # noqa: E402
import chatnames  # noqa: E402
import durable  # noqa: E402
import fleet as fleet_mod  # noqa: E402
import taptrace  # noqa: E402
import term as term_mod  # noqa: E402
import relay_files  # noqa: E402
import nodes as nodes_mod  # noqa: E402
import alerts as alerts_mod  # noqa: E402
import phones as phones_mod  # noqa: E402
import voice as voice_mod  # noqa: E402
import features as features_mod  # noqa: E402
import workspace as workspace_mod  # noqa: E402
import flags as flags_mod  # noqa: E402
import subchats as subchats_mod  # noqa: E402
import models as models_mod  # noqa: E402
import notes as notes_mod  # noqa: E402
import notesfeed as notesfeed_mod  # noqa: E402
import options as options_mod  # noqa: E402
import addresses as addresses_mod  # noqa: E402
import bonjour as bonjour_mod  # noqa: E402
import keys as keys_mod  # noqa: E402
import ports as ports_mod  # noqa: E402
import homestate  # noqa: E402
import logfile  # noqa: E402
import provider_icons as provider_icons_mod  # noqa: E402
import releases as releases_mod  # noqa: E402
import serverctl  # noqa: E402
import updates as updates_mod  # noqa: E402
from guard import GuardTimer  # noqa: E402

# 8130, unless ports.json names another (ports.py), or a run beside the installed one (a test, a second copy) names its
# own. The same run names its folders with SWITCHBOARD_CONFIG_DIR and SWITCHBOARD_STATE_DIR (folders, below).
PORT = ports_mod.read()[0]
LOCAL_HOSTS = ('localhost', '127.0.0.1')
ACTION_VERBS = {'resume', 'fresh', 'handoff', 'stop', 'dismiss', 'pass'}
MODES = {'normal', 'max', 'ultracode'}
EFFORTS = {'low', 'medium', 'high', 'xhigh', 'max', None}  # a stand-in: the machines' model catalogs add theirs (effort_ok)
PING_WHY = {'prompt', 'stop', 'wait', 'start', 'end', 'status'}
STOP_HOLDS = 6        # Claude Code calls a chat busy until its own end-of-turn hooks are done: a finished turn stays finished
OVERLAY_FOR = 45      # a ping's guess at a session (busy, idle, its context) holds until the machine's next answer
STREAM_FOR, STREAM_MAX, STREAM_BEAT = 600, 64, 15  # live pages: reconnect every 10 min, at most 64, a beat every 15 s
STREAM_IDLE = 30  # with nothing changed for this long, a live page is told to load again anyway
DRAIN_MAX, DRAIN_S = 48 * 1024 * 1024, 5  # how much of an unread request is read off after an early answer, and for how long
WIDGET_EVERY = 60     # iPhone widget pushes: at most one a minute (Apple budgets them), the last change always goes out
PRESETS_MAX = 12
DEVICES_MAX = 16    # push tokens kept (each phone or iPad, and its reinstalls); the oldest go first
FRESH_BAK = ('devices.json', 'widget_tokens.json')  # their .bak never holds a token that was taken out (durable.put fresh)
JOB_KEEP, WATCH_FOR, WATCH_GRACE = 3600, 1800, 6
LAND_KEEP = 43200  # a computer has a start's job at least this long after it was sent
LIVE_END_RETRY = (3, 15)  # seconds before a Live Activity's last push is tried again, when Apple could not be reached
COMPACT_MAX = 40  # the newest chats of a thread that compacting reads
AGENT_LABELS = {'claude': 'Claude Code', 'codex': 'Codex', 'antigravity': 'Antigravity', 'opencode': 'OpenCode', 'copilot': 'GitHub Copilot'}
DONE_TITLES = {'fresh': 'Fresh chat ready', 'start': 'New chat ready', 'resume': 'Chat resumed',
               'continue': 'Continued on {where}', 'handoff': 'Handoff saved', 'relaunch': 'Relaunched with new flags',
               'stop': 'Stopped once its work finished', 'message': 'Message sent', 'compact': 'Thread compacted into a fresh chat',
               'handover': 'Switched to {target}'}
FAIL_TITLES = {'fresh': "Start fresh didn't finish", 'start': "New chat didn't start", 'resume': "Resume didn't finish",
               'continue': "Couldn't continue on the other computer", 'handoff': "Handoff didn't finish", 'relaunch': "Couldn't restart the chat",
               'stop': "Couldn't confirm the chat stopped", 'message': "Message wasn't sent", 'compact': "Compacting the thread didn't finish",
               'handover': "Couldn't complete the switch"}
ONE_JOB = {'relaunch': 'relaunched', 'message': 'sent a message', 'continue': 'moved', 'compact': 'compacted', 'handover': 'switched'}  # one of these per chat at a time (_submit)
HANDOVER_SAY, HANDOVER_NOTE = 18_000, 100_000  # = agent/sb.py
HANDOVER_AGAIN = 60  # seconds in which the same switch asked for once more is the one that was just made
SAY_MAX = 20_000  # characters in what one start of a chat can be told (agent/sb.py: "message too long")
AGAIN_OK = {'mkdir', 'handoff_text', 'thread_pieces', 'export_chat'}  # job steps that only read, or make what may already be there
MOVE_MODES = ('summary', 'whole')
WHOLE_FIT_MAX = 0.85        # leave at least 15% of the new model's context for replies
WHOLE_RECOMMEND_PCT = 40    # recommend "whole" when it fills <= 40% of target context, else "summary"
MOVE_AGENT_NAMES = {'claude': 'Claude Code', 'codex': 'Codex', 'antigravity': 'Antigravity', 'opencode': 'OpenCode', 'copilot': 'GitHub Copilot'}


def _pct_words(tokens, limit):
    """(rounded_pct, plain phrase like 'about 12%' or 'less than 1%')."""
    tokens = max(0, int(tokens or 0))
    limit = max(1, int(limit or 200_000))
    if tokens == 0:
        return 0, 'less than 1%'
    raw = tokens * 100.0 / limit
    if raw < 1.0:
        return 1, 'less than 1%'
    pct = int(round(raw))
    return pct, f'about {pct}%'


def _move_choices(summary_tokens, whole_tokens, ctx_limit, delivery='full_text', whole_reason=None, summary_reason=None,
                  model_label='the new model', native_note=''):
    """Builds the two choices ('summary' and 'whole') for moving or handing over a chat, with one plain line each
    (what comes along + context fill) and one marked recommended by chat size."""
    sum_pct, sum_words = _pct_words(summary_tokens, ctx_limit)
    whole_pct, whole_words = _pct_words(whole_tokens, ctx_limit)
    if whole_reason is None and whole_tokens > int(ctx_limit * WHOLE_FIT_MAX):
        wk = max(1, int(round(whole_tokens / 1000)))
        lk = max(1, int(round(ctx_limit / 1000)))
        whole_reason = f'This chat is too long for {model_label} (about {wk}k tokens, with {lk}k of context). Leave room for replies. Send a summary instead.'
    whole_ok = whole_reason is None
    summary_ok = summary_reason is None
    if whole_ok and whole_pct <= WHOLE_RECOMMEND_PCT:
        rec = 'whole'
    elif summary_ok:
        rec = 'summary'
    elif whole_ok:
        rec = 'whole'
    else:
        rec = None
    sum_line = f"Sends a short summary with the goal, decisions, and current state. Fills {sum_words} of {model_label}'s context."
    if delivery == 'native_file':
        whole_line = f"Moves the chat's own file so it goes on as the same conversation. Fills {whole_words} of {model_label}'s context."
    elif native_note:
        whole_line = f"Sends the full conversation text ({native_note}). Fills {whole_words} of {model_label}'s context."
    else:
        whole_line = f"Sends the full conversation text in the form it reads best. Fills {whole_words} of {model_label}'s context."
    choices = [
        {'mode': 'summary', 'label': 'Send a summary', 'line': sum_line, 'available': summary_ok,
         'recommended': rec == 'summary', 'tokens_guess': int(summary_tokens or 0), 'context_pct': sum_pct,
         'delivery': 'summary', **({'reason': summary_reason} if summary_reason else {})},
        {'mode': 'whole', 'label': 'Send the whole chat', 'line': whole_line, 'available': whole_ok,
         'recommended': rec == 'whole', 'tokens_guess': int(whole_tokens or 0), 'context_pct': whole_pct,
         'delivery': delivery, **({'reason': whole_reason} if whole_reason else {})},
    ]
    return choices, rec


def _move_done_summary(mode, delivery, src_label, dst_label, uncommitted=0, dropped_flags=(), left_out=None):
    """Builds (note, carried, not_carried) reported when a cross-computer move finishes."""
    carried, not_carried = [], []
    if mode == 'whole' and delivery == 'native_file':
        carried.append(f"The chat's own file moved to {dst_label}, so it goes on as the same conversation.")
    elif mode == 'whole':
        carried.append(f'The full conversation text moved to {dst_label}.')
    else:
        carried.append(f'A summary of the chat moved to {dst_label}.')
    if uncommitted > 0:
        not_carried.append(f"{uncommitted} uncommitted file{'s' if uncommitted != 1 else ''} stayed on {src_label}.")
    else:
        not_carried.append(f'Local files stayed on {src_label}.')
    if dropped_flags:
        not_carried.append(f"Some settings couldn't carry over: {', '.join(dropped_flags[:6])}.")
    if left_out:
        not_carried.append(left_out)
    note = ' '.join([carried[0], *not_carried])
    return note, carried, not_carried
QUICK_FOR, QUICK_POLL = 20, 1  # a job's machine is asked every second for its first 20 s: most resumes end by then
WAIT_CHECKS = 20  # an action that waits for a chat asks its computer every 20 polls of a job: once a minute (_wait_on)
ATTACH_AGAIN = (1, 2, 2, 5, 10, 15, 30)  # seconds until a message that couldn't go into the chat's box is tried again
ATTACH_WHY = {  # by the `why` of the helper's busy_send
    'draft': "Waiting for a draft in the chat's terminal to be sent or cleared.",
    'typing': "Waiting for someone to finish typing in the chat's terminal.",
    'question': 'Waiting for you to answer the question.',
    'menu': "Waiting for a menu or question in the chat's terminal to be closed.",
    'transcript': "Waiting for the transcript in the chat's terminal to be closed.",
    'shell': "Waiting for shell mode in the chat's terminal to be closed.",
    'agent': "Waiting for a subagent's page in the chat's terminal to be closed.",
    **dict.fromkeys(('echo', 'nobox', 'lock', 'start', 'slow'), "The chat's terminal wasn't ready. Trying again."),
    'list': 'Waiting for a complete chat list from this computer.',
}
BOX_PATIENCE = 60  # an idle chat whose box can't take a message is restarted with it only after this many seconds of tries
# ... and never while the box holds words of a person's, or a question: a restart would throw them away
BOX_KEEPS = ('draft', 'typing', 'question', 'shell', 'agent')
WAIT_SOON = 15  # and as often as a job is polled for this many seconds after the chat said something ended
# A menu in the chat's terminal closes without a word from Claude Code: only its list tells. While a message waits for one,
# the list is asked for this often, for the first ten minutes (an ask costs that computer a third of a second of work).
ASKING_POLL, ASKING_FOR = 2, 600
RELAUNCH_WAIT = 15 * 60  # a relaunch that waits for Claude to finish its reply gives up after this
CHILD_WAIT = 4 * 3600  # ... and one that waits for subagents or background commands, after this
# A background command that is all a chat still runs, with Claude's turn over, for this long is one that stays up (a
# dev server, a watcher). A Start fresh does not wait for it: the new chat starts, and the command is left alone.
LASTING_WAIT = 30 * 60
BUSY_THEN = {'fresh': 'Start fresh when they finish, or now, which stops them.',
             'stop': 'Stop it when they finish, or now, which cuts them off.',
             'handoff': 'Close it when they finish, or now, which stops them.',
             'continue': 'Move it when they finish, or now, which leaves their results behind.',
             'message': 'Send it when they finish, or now, which stops them.',
             'handover': 'Switch when they finish, or now, which stops them.'}
BUSY_REPLY = {BUSY_THEN['fresh']: 'Start fresh when Claude finishes, or now, which stops the reply.',  # only the reply is live
              BUSY_THEN['stop']: 'Stop it when Claude finishes, or now, which cuts the reply off.',
              BUSY_THEN['handoff']: 'Close it when Claude finishes, or now, which stops the reply.',
              BUSY_THEN['continue']: 'Move it when Claude finishes, or now, which stops the reply.',
              BUSY_THEN['message']: 'Send it when Claude finishes, or now, which stops the reply.',
              BUSY_THEN['handover']: 'Switch when Claude finishes, or now, which stops the reply.',
              'Relaunch when they finish, or now, which stops them.': 'Relaunch when Claude finishes, or now, which stops the reply.'}
SID_RE = re.compile(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|[A-Za-z0-9_-]{1,64}')
JOB_RE = re.compile(r'[0-9a-f]{12}|[a-z]-[0-9a-f]{12}')
REQUEST_RE = re.compile(r'[0-9a-f]{32}')  # X-Request-Id (App.once)
# What a repeat must not do twice, also after a restart. Only these answers are written down: others can hold a pairing code,
# a sign-in or a file's text.
ONCE_SAVED = {f'/api/{n}' for n in ('upload', 'new', 'message', 'action', 'relaunch', 'handover', 'compact', 'continue', 'model_switch', 'limit-switch',
                                    'remote_run', 'failover', 'schedules', 'move', 'wake', 'later', 'groups', 'projects', 'pr',
                                    'answer', 'shared_files/apply', 'shared_files/undo', 'subchats', 'master')}
ONCE_SIZE = 4096
ONCE_KEEP, ONCE_WAIT = 900, 60  # how long a request's answer is kept for a repeat, and how long the repeat waits for it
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
        'scheme': pick('scheme', lambda v: isinstance(v, str) and (v == 'match' or v in SCHEME_IDS), 'converge-dark'),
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


# Headers a proxy adds to say who it is passing a request on for. Behind one (cloudflared, nginx, Tailscale Serve or
# Funnel) every request reaches the server from the proxy's address, 127.0.0.1 or one at home, so the address check
# alone would let in whoever reaches the proxy. Nothing of Switchboard's own sends these: the node's tunnel forwards bare requests.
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
    here = addresses_mod.Addresses(PORT)
    names = {socket.gethostname().split('.')[0].lower(), here.home_ip()}
    names.update(here.tailscale()[0])
    return sorted(n for n in names if n and not n.startswith('127.'))


class BadConfig(ValueError):
    """server.json says something the server must not guess about, so it does not start."""


def bind_ip(x):
    """The address `x` names, as the server listens on it, or None. An address only: "0" and "10.1" also mean
    something to the system (0.0.0.0, 10.0.0.1), and a name can come to mean another address."""
    x = x.strip()
    if x.lower() == 'localhost':
        return '127.0.0.1'
    x = x[1:-1] if x.startswith('[') and x.endswith(']') else x
    try:
        ip = ipaddress.ip_address(x)
    except ValueError:
        return None
    return str(getattr(ip, 'ipv4_mapped', None) or x)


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
    are not served (downloads.py). A value this server does not know counts as "only".

    One entry may be written as text instead of a list. An entry that cannot be used is left out and logged. A
    "bind" with nothing usable in it raises BadConfig: every address is only ever the answer when none was named."""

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
        self.bind = ['127.0.0.1'] if self.keys == keys_mod.ONLY else self._bind(d['bind'], raw)
        self.origins = d['origins']
        self.announce = not self.local_only and bonjour_mod.reachable(self)  # Bonjour (main): nothing to find when nothing answers by address
        self.hosts = set(h.lower() for h in d['hosts']) | set(LOCAL_HOSTS)
        self.allow = set(ALLOW_DEFAULT if d.get('allow') is None else d['allow']) & ALLOW_KINDS
        self.any_peer = not self.local_only and PEER_ANY in [p.strip().lower() for p in d['peers']]
        self.peers = peer_nets(d['peers'])
        for what, bad in (('allow', set(d.get('allow') or []) - ALLOW_KINDS),
                          ('peers', [p for p in d['peers'] if p.strip().lower() != PEER_ANY and not peer_nets([p])])):
            if bad:
                log(f'server.json: "{what}" has {", ".join(json.dumps(x) for x in bad)}, which is left out: not something it takes')
        # a tailnet name of any of its hosts (studio.tail1234.ts.net) is its own too
        self.ts_names = [h for h in self.hosts if not _is_ip(h) and '.' not in h and h not in LOCAL_HOSTS]

    @staticmethod
    def _bind(named, raw):
        """The addresses to listen on. `raw` is server.json as read (None at a first start)."""
        was = (raw or {}).get('bind')
        good, bad = [], [x for x in was if not isinstance(x, str)] if isinstance(was, list) else []
        for x in named:
            ip = bind_ip(x)
            (good if ip else bad).append(ip or x)
        if good or was is None or was == []:
            if bad:
                log(f'server.json: "bind" has {", ".join(json.dumps(x) for x in bad)}, which is not an address, so the server '
                    'does not listen there')
            return list(dict.fromkeys(good)) or ['0.0.0.0']
        raise BadConfig(f'server.json: "bind" is {json.dumps(was)}, which names no address to listen on, so the server does '
                        'not start. Write addresses like ["192.0.2.10"], or ["0.0.0.0"] for every address of this computer, then restart.')

    @staticmethod
    def _clean(d):
        def lst(k):
            v = d.get(k)
            v = [v] if isinstance(v, str) else v if isinstance(v, list) else []  # one address as text is that address
            return [x for x in v if isinstance(x, str) and x.strip()]
        out = {'bind': lst('bind'), 'hosts': lst('hosts'), 'origins': lst('origins'),
               'allow': None if d.get('allow') is None else lst('allow'), 'peers': lst('peers')}
        if isinstance(d.get('peers'), str) and out['peers'] and out['peers'][0].strip().lower() == PEER_ANY:
            out['peers'] = []  # every address in the world: only when written as the docs say, ["any"]
            log('server.json: "peers" is "any" and not ["any"], so it is left out')
        for k in ('hosts', 'origins', 'allow', 'peers'):
            if d.get(k) is not None and not isinstance(d[k], (str, list)):
                log(f'server.json: "{k}" is {json.dumps(d[k])[:80]}, which is not a list, so it is taken as empty')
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


def _write_log(msg):
    print(time.strftime('%Y-%m-%d %H:%M:%S'), msg, flush=True)


REPEATS = None  # main() sets it: a message that comes again and again is written once, with a count


def log(msg):
    (REPEATS or _write_log)(msg)


def fmt_idle(sec):
    sec = int(sec or 0)
    if sec >= 86400:
        return f'{sec // 86400}d'
    if sec >= 3600:
        return f'{sec // 3600}h'
    return f'{max(1, sec // 60)}m'


def job_ok(j):
    """Whether a row of jobs.json is a job this server can carry."""
    return (isinstance(j, dict) and j.get('kind') in DONE_TITLES and isinstance(j.get('machine'), str)
            and isinstance(j.get('plan') or {}, dict))


class App:
    def __init__(self, fleet, state_dir, web_dir, pusher=None, guard_delay=20, clock=time.time, sleep=time.sleep,
                 poll_every=3, retry_waits=(5, 15, 30), cfg_dir=None, server_cfg=None):
        self.fleet, self.state_dir, self.web_dir = fleet, Path(state_dir), Path(web_dir)
        self.cfg_dir = Path(cfg_dir) if cfg_dir else self.state_dir / 'config'
        # the key the hub shares (term.py): in the config folder this server was given, as the hub is told with
        # SWITCHBOARD_TERM_KEY; where none was given, where it always was
        self.term_key = self.cfg_dir / 'term.key' if cfg_dir else None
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
        self.clear_pusher = None  # takes an alert off the phones' screens (Pushers.clear)
        self.live_pusher = None  # Live Activity pushes (main wires it to APNs)
        self.fcm_ready = False
        self.push_ready = False  # main sets it when <config>/apns.json and its key load
        self.push_state = lambda: None  # Pushers.state, once attached: what the apps show about notifications
        self.push_test = None  # Pushers.test
        self.fleet_cfg = fleet_mod.FleetConfig(self.cfg_dir / 'fleet.json', seed=self.state_dir / 'machines.json')
        # fleet.json would not open when the list was read: the one in use is an older copy, or the hub's (fleet_open)
        self._fleet_shut, self._fleet_lock, self._fleet_error = durable.shut(self.fleet_cfg.path), threading.Lock(), None
        self.prefs_lock = threading.RLock()  # prefs.json: read, change and save as one step
        if hasattr(fleet, 'on_save'):
            fleet.on_save = self._fleet_saved
            fleet.servers = list(server_cfg.origins) if server_cfg else []
            fleet.keys, fleet.port = (server_cfg.keys if server_cfg else keys_mod.OFF), PORT
            fleet.own_machine = lambda: nodes_mod.own_machine(self.cfg_dir)
            fleet.closed = durable.broken(self.fleet_cfg.path) and not self._fleet_shut  # fleet.json was lost: see FleetConfig.load
        self._migrate_options()
        self._tell_helpers(self._prefs_raw())
        if getattr(fleet, 'history', False) is None:  # every poll writes down the weekly percent for the widgets
            fleet.history = fleet_mod.WeekHistory(self.state_dir / 'week_history.json')
        if hasattr(fleet, 'keep_spend'):  # what each machine's chats used this week outlives a restart
            fleet.keep_spend(self.state_dir / 'spend.json')
        if hasattr(fleet, 'keep_known'):  # ... and so does what each computer can do, for work that waits for one that's off
            fleet.keep_known(self.state_dir / 'known.json')
        self.pusher = pusher or (lambda *a: None)
        self.guard = GuardTimer(guard_delay, self._push_guard, clock=clock)
        self.clock, self.sleep, self.poll_every, self.retry_waits = clock, sleep, poll_every, retry_waits
        self.page_rates = {}
        self.page_instance = uuid.uuid4().hex
        self.jobs, self.jobs_lock = {}, threading.Lock()
        self._single_reads = {}
        self._start_polls = {}  # (computer, helper ticket) -> next shared reading, or None
        self._move_asks = {}
        # no copy is kept beside it: a copy is a step behind, and a launch that has since reached its computer would be
        # reported as one that never did
        self.trace = taptrace.Trace(self.state_dir)  # off unless the owner turned it on
        self.jobs_mem = durable.Memory(self.state_dir / 'jobs.json', self._take_jobs, bak=False)
        self._jobs_new, self._carry = True, False  # what the jobs start is not started yet (jobs_open); main called carry_on
        self.start_receipt = threading.local()
        self.onces, self.once_lock = {}, threading.Lock()  # requests that carried an id, for a repeat of one (once)
        self.once_mem = durable.Memory(self.state_dir / 'onces.json', self._take_onces, bak=False)
        self.once_mem.open()
        self._jobs_unsaved = False  # the last save failed: the next look at any job tries again
        self._queue_worker = self._queue_again = False
        self._refresh_cv, self._refresh_on, self._refresh_n, self._refresh_done = threading.Condition(), False, 0, 0
        self.chrome_lock = threading.Lock()
        self._mode_lock = threading.Lock()
        self.devices_lock = threading.Lock()  # devices.json and widget_tokens.json: read, change and save as one step
        self.phones = phones_mod.Phones(self, HttpError)  # whose each push token is
        self.alerts = alerts_mod.Alerts(self, HttpError, log)  # a chat asks or finishes; main starts it
        self._machine_edits = threading.Lock()
        self._unlinking = set()
        self._names_lock, self._name_tries, self._name_refused = threading.Lock(), {}, {}  # names given in Switchboard (set_name)
        # live updates: every change bumps the version; open pages hear it over /api/stream and load again
        self.boards = board_stream.History()
        self.version, self.changed, self.streams = 0, threading.Condition(), 0
        self.overlay, self.overlay_lock, self._polls, self._stop_polls = {}, threading.Lock(), set(), set()
        self.widget_pusher, self.widget_lock = None, threading.Lock()
        self._widget, self._answered = {'key': None, 'sent': None, 'last': 0, 'timer': None}, set()
        if hasattr(fleet, 'on_change'):
            fleet.on_change = self._machine_changed
        self.voice = voice_mod.Voice(self)
        self.voice_plan = voice_mod.VoicePlan(self, HttpError)
        self.feat = features_mod.Features(self, self.cfg_dir, HttpError)  # v2: reaper, threads, auto, dispatch
        self._busy_checks = {}
        self._ended = {}  # (computer, chat) -> how often it said a reply ended: what waits for it checks then (_wait_on)
        self._list_asks = {}  # computer -> when something that waits last asked for its list (_wait_on)
        self._resume = []  # what a restart interrupted, until carry_on
        self.jobs_open()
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

    def _token_add(self, file, tok, name, keep, seal=None, owner=None, can=(), platform=None):
        """A phone's push token joins devices.json or widget_tokens.json; the oldest beyond `keep` go. owner: whose
        it is (phones.claim); a token that comes without one stays with the device it was given by before."""
        with self.devices_lock:
            d = self.devices() if file == 'devices.json' else self.widget_tokens()
            d = {k: v for k, v in d.items() if isinstance(v, dict)}
            was = {k: v for k, v in (d.get(tok) or {}).items() if k in ('device', 'paired')}
            d[tok] = dict({'name': str(name or 'iPhone')[:40], 'added': time.time()}, **(owner or was))
            if platform:
                d[tok]['platform'] = platform
            if seal:
                d[tok]['seal'] = seal
            if can:
                d[tok]['can'] = list(can)
            added = lambda k: d[k].get('added') if isinstance(d[k].get('added'), (int, float)) else 0
            for old in sorted(d, key=added)[:-keep]:  # a reinstall makes a new token: never grows without limit
                d.pop(old, None)
            self._save_json(file, d, force=True)  # a phone asking is the list starting again

    def token_gone(self, file, tok, expected=None):
        """Apple says this token is no longer in use. Taken out of the file as it is now, not as it was when the
        push went out: a phone that registered in the meantime stays."""
        with self.devices_lock:
            d = self.devices() if file == 'devices.json' else self.widget_tokens()
            if tok in d and (expected is None or d[tok] == expected):
                d.pop(tok)
                self._save_json(file, d)

    def _push(self, title, body, url, kind='jobs', group=None, force=False):
        """One notification to every iPhone, unless its kind is turned off in Settings. `group`: pushes with the same
        one replace each other on the phone instead of piling up. The log gets only the kind: a title can be a chat's name or a
        question, and the link names the chat."""
        if not force and not options_mod.notify_clean(self._prefs_raw().get('notify')).get(kind, True):
            log(f'push {kind} not sent: these notifications are off')
            return
        p = self.prefs()
        if options_mod.quiet_now(p['quiet_hours'], self.clock()):
            log(f'push {kind} not sent: quiet hours')
            return
        log(f'push {kind}')
        if p['hide_alert_text']:
            title, body = 'Switchboard', options_mod.HIDDEN.get(kind, 'A chat needs you.')
            url = re.sub(r'^/s/[^/]+/', '/s/-/', url)  # Apple can read it, and it names the computer
        try:
            self.pusher(title, body, url, kind, group)
        except Exception as e:
            log(f'push {kind} failed: {type(e).__name__}')

    @staticmethod
    def _is_chat_message(j):
        """Whether job `j` is a chat writing to another chat or a server-sent message
        (send/run_on, tell_chat, tell_parent, automatic upward reports, continue/handover messages
        sent by a chat or the server)."""
        plan = (j or {}).get('plan') or {}
        if plan.get('sent'):
            return True
        if plan.get('by') in ('chat', 'subchat', 'claude', 'server'):
            return True
        req = plan.get('req') or {}
        if req.get('origin') in ('chat', 'subchat', 'claude', 'server'):
            return True
        said = [x for x in (plan.get('said') or ()) if isinstance(x, dict)]
        if any((x.get('by') or {}).get('app') in ('chat', 'subchat', 'claude', 'server') for x in said):
            return True
        return False

    @staticmethod
    def _non_person_sender(body, origin, ua):
        """True when a request to message/continue/handover/answer/pr came from a chat, helper or script rather than a person in an app."""
        if isinstance(body, dict) and (body.get('by') in ('chat', 'subchat', 'claude', 'server', 'queue') or isinstance(body.get('from'), dict)):
            return True
        if any(tok in (ua or '') for tok in ('Python-urllib', 'curl/')):
            return True
        if origin not in features_mod.APP_ORIGINS and 'Switchboard' in (ua or ''):
            return True
        return False

    def _is_sub_chat(self, name, sid):
        """Whether this chat is an agent-started sub-chat (which reports to its parent rather than alerting the user).
        Manually nested chats started by the person ('by' == 'you') keep normal alerts."""
        if not (isinstance(name, str) and isinstance(sid, str) and getattr(self, 'feat', None)):
            return False
        link = self.feat.subs.of(f'{name}/{sid}')
        return bool(link and link.get('by') == 'chat')

    def _push_guard(self, evt):
        self.bump()  # the guard timer has just marked the chat held
        if self._is_sub_chat(evt.get('machine'), evt.get('session_id')) and not self.prefs()['sub_notify']:
            return
        num = lambda v: int(v) if isinstance(v, (int, float)) and not isinstance(v, bool) and 0 <= v < 1e12 else 0  # a hook's own words
        title = (str(evt.get('title') or '').strip() or 'A chat')[:80]
        body = f'{title} has {num(evt.get("ctx")) // 1000}k of context and has been idle {fmt_idle(num(evt.get("idle")))}. Tap to start it fresh.'
        self._push('Message held', body, f'/s/{evt.get("machine")}/{evt.get("session_id")}', 'held',
                   f'held-{evt.get("session_id")}')

    def _machine(self, body_or_name):
        name = body_or_name.get('machine') if isinstance(body_or_name, dict) else body_or_name
        if not isinstance(name, str) or name not in self.fleet.machines:
            raise HttpError(400, 'unknown computer')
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
                   'key': 'account_key', 'login': 'account_login', 'logout': 'account_logout',
                   'install': 'agent_install', 'update': 'agent_update'}  # these two: {agent} instead of an account
    ACCOUNT_FIELDS = ('account', 'name', 'color', 'auth', 'home', 'folders', 'endpoint', 'id', 'delete', 'key', 'method',
                      'refresh', 'agent', 'preset')

    def _destination(self, name, aid, a=None):
        # Caller holds fleet.lock. No chat data or credential material in the result.
        f = self.fleet
        if name not in f.machines or name in f.unlinked:
            return None
        m, state = f.machines[name], f.state[name]
        if a is None:
            accounts = state.get('accounts') or [{'id': fleet_mod.ACCOUNT_DEFAULT, 'name': 'Default'}]
            found = [item for item in accounts if item['id'] == aid]
            if len(found) != 1:
                return None
            a = found[0]
        row = dict(machine=name, label=m.get('label') or name, online=bool(state.get('online')),
                   account=aid, name=a.get('name') or aid, agent=a.get('agent') or 'claude',
                   need=self._account_need(a), signed_in=a.get('signed_in'))
        identity = [self.page_instance, f.account_epochs.get(name), f.selection_epochs.get(name, {}).get(aid),
                    m.get('target'), m.get('root'), row]
        row['destination_version'] = hashlib.sha256(json.dumps(identity, sort_keys=True).encode()).hexdigest()
        return row

    def _machine_version(self, name):
        f = self.fleet
        identity = [self.page_instance, f.account_epochs.get(name), f.machines[name], f.state[name].get('online')]
        return hashlib.sha256(json.dumps(identity, sort_keys=True).encode()).hexdigest()

    def destinations(self, query, peer, computers=False):
        """One page of account pairs or computers within the paired home."""
        if not self.fleet_open():
            raise HttpError(503, "Can't open the computer list. Try again in a moment.")
        def one(k):
            return (query.get(k) or [''])[0]
        size, account, machine = one('limit') or '50', one('account'), one('machine')
        if not re.fullmatch(r'[1-9][0-9]?', size) and size != '100':
            raise HttpError(400, 'Choose 1 to 100 destinations.')
        after, search = one('after'), one('q').strip().casefold()
        if len(search) > 120 or len(after) > 600:
            raise HttpError(400, 'Shorten the search or start again.')
        terms = search.split()
        rows, f = [], self.fleet
        with f.lock:
            window = int(self.clock() // 60)
            who = str(peer or '')
            stamp, count = self.page_rates.get(who, (window, 0))
            count = count if stamp == window else 0
            if count >= 120:
                raise HttpError(429, 'Wait a minute and try again.')
            if len(self.page_rates) > 1024:
                self.page_rates = {k: v for k, v in self.page_rates.items() if v[0] == window}
            self.page_rates[who] = window, count + 1
            if computers and account:
                raise HttpError(400, 'Choose an account on the destinations page.')
            for name in ([machine] if machine else sorted(f.machines)):
                if name not in f.machines or name in f.unlinked:
                    continue
                if computers:
                    label = f.machines[name].get('label') or name
                    target = (name + ' ' + label).casefold()
                    if name <= after or not all(term in target for term in terms):
                        continue
                    if len(rows) == int(size):
                        return dict(ok=True, machines=rows, after=rows[-1]['name'])
                    rows.append(dict(name=name, label=label, online=f.state[name].get('online'),
                                     machine_version=self._machine_version(name)))
                    continue
                if name < after.partition('/')[0]:
                    continue
                unique = {}
                for a in f.state[name].get('accounts') or [{'id': fleet_mod.ACCOUNT_DEFAULT, 'name': 'Default'}]:
                    aid = a['id']
                    if not account or aid == account:
                        unique[aid] = None if aid in unique else a
                m = f.machines[name]
                mlabel = m.get('label') or name
                for aid, item in sorted(unique.items()):
                    if not item or (name, aid) <= tuple(after.split('/', 1)):
                        continue
                    fields = (name, mlabel, aid, item.get('name') or aid, item.get('agent') or 'claude')
                    target = ' '.join(fields).casefold()
                    if not all(term in target for term in terms):
                        continue
                    row = self._destination(name, aid, item)
                    if row:
                        if len(rows) == int(size):
                            return dict(ok=True, rows=rows, after=rows[-1]['machine'] + '/' + rows[-1]['account'])
                        rows.append(row)
        if computers:
            return dict(ok=True, machines=rows, after=None)
        return dict(ok=True, rows=rows, after=None)

    def accounts_view(self):
        """GET /api/accounts: each machine's Claude Code accounts as its last poll said (signed in or not as last
        asked, limits, usage), and every account once, with the machines that have it and, in `attention`, each one
        where it needs something (_account_need): signed in on one computer says nothing of the others."""
        snap = self.fleet.account_snapshot()
        fleet_mod.usage_cards(snap, self.clock())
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
                need = self._account_need(a)
                if need:
                    e.setdefault('attention', []).append({'machine': m['name'], 'label': m.get('label') or m['name'],
                                                          'online': bool(m.get('online')), 'need': need})
        return {'ok': True, 'machines': machines, 'accounts': list(merged.values())}

    @staticmethod
    def _account_need(a):
        """What an account needs on the machine that reported this row, or None: 'install' (its agent is not there),
        'key' (none is kept), 'replace_key' (the one kept was refused) or 'sign_in'. The same order as sb-core's
        state_of."""
        if a.get('installed') is False:
            return 'install'
        bad = a.get('signed_in') is False or a.get('method') == 'none'
        if a.get('auth') == 'api_key':  # there is no sign-in for it, only a key
            return 'key' if a.get('has_key') is False or (bad and not a.get('has_key')) else 'replace_key' if bad else None
        return 'sign_in' if bad else None

    def accounts_op(self, body, host, ua=''):
        """POST /api/accounts {op, machine, ...}: passed to that machine's helper. An API key goes through in memory
        only (never logged here); a sign-in comes back as a terminal to open."""
        op = body.get('op')
        if not isinstance(op, str) or op not in self.ACCOUNT_OPS:
            raise HttpError(400, 'op is one of ' + ', '.join(self.ACCOUNT_OPS))
        name = self._machine(body)
        if fleet_mod.ACCOUNTS_FEATURE not in (self.fleet.state.get(name, {}).get('features') or []):
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to use accounts there.')
        if body.get('preset') and fleet_mod.ENDPOINTS_FEATURE not in (self.fleet.state.get(name, {}).get('features') or []):
            # An older helper would drop the preset and make a plain Claude Code account that sends this key to Anthropic.
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to add this kind of account there.')
        acp = next((a for a in fleet_mod.ACP if body.get('agent') == a or
                    body.get('account') == a and not self._account_agent(name, a)), None)  # (an account may have had that id before)
        if acp:
            self._sure_acp(name, acp)
        req = {'verb': self.ACCOUNT_OPS[op]}
        if op in ('install', 'update'):
            ask = self._setup_need(name, op, body)
            if ask.get('need'):
                return ask
            req.update(ask)
        else:
            req.update({k: body[k] for k in self.ACCOUNT_FIELDS if k in body})
        again = op == 'status' and body.get('refresh') is True and not body.get('account') and body.get('agent') in tuple(fleet_mod.SETUP_PAGES)
        if again and fleet_mod.SETUP_FEATURE not in (self.fleet.state.get(name, {}).get('features') or []):
            raise HttpError(409, f'Update Switchboard on {self._label(name)} first.')
        if op in ('login', 'logout', 'install', 'update'):
            self._check_term_client(host, ua)
        r = self._call(name, req, timeout=60)
        if again:  # Check again for Claude Code or Codex
            self._refresh_soon(name, 0.5)
            return {'ok': True, 'agent_setup': fleet_mod.setup_view(fleet_mod.clean_setup(r.get('agent_setup')), self._os(name))}
        if op in ('add', 'set', 'remove', 'key'):
            self._refresh_soon(name, 0.5)
        if op == 'status' and acp and acp in r:
            self._refresh_soon(name, 0.5)
            return {'ok': True, acp: fleet_mod.acp_view(fleet_mod.clean_acp(r[acp], acp), self._os(name), acp)}
        if op in ('login', 'logout', 'install', 'update'):
            try:
                return dict(self.terms.login_ticket(name, r.get('token'), host), account=r.get('account'), action=r.get('action'),
                            machine=name, label=self._label(name), **({'agent': r['agent']} if r.get('agent') else {}))
            except term_mod.BadRequest as e:
                raise HttpError(502, str(e))
            except OSError as e:
                log(f'terminal key: {e}')
                raise HttpError(500, "Switchboard couldn't read the terminal key. Check the terminal service on your home computer and try again.")
        return r

    def _setup_need(self, name, op, body):
        """What the helper gets for Install or Update of an agent. While its chats run there it asks first
        ({ok: False, need: 'running', running}), until the person says to go on (anyway: true). An install asks too: it's also
        offered for a program that gave no version."""
        agent = body.get('agent')
        label = {'claude': 'Claude Code', 'codex': 'Codex', **{k: a['name'] for k, a in fleet_mod.ACP.items()}}.get(agent) if isinstance(agent, str) else None
        if not label:
            raise HttpError(400, fleet_mod.AGENTS_ARE)
        if agent not in fleet_mod.ACP:
            self.sure_of(name, f'whether {label} can be installed there')
        st = self.fleet.state.get(name) or {}
        old = agent == 'codex' and self._os(name) == 'windows' and st.get('agent_setup') and 'codex' not in st['agent_setup']  # (#613)
        if fleet_mod.SETUP_FEATURE not in (st.get('features') or []) or old:
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to install or update {label} there.')
        with self.fleet.lock:
            st = dict(self.fleet.state.get(name) or {})
        still = (None, 'stopped', 'done') + (('idle',) if agent in fleet_mod.ACP else ())  # (its chats say idle whether or not it runs)
        n = sum((s.get('agent') or 'claude') == agent and s.get('status') not in still for s in st.get('sessions') or [])
        # `claude agents` can't answer where there's no Claude Code, and then nothing of it runs. Chats of it on the list say
        # that there is or was one, maybe where the helper doesn't look, so that asks.
        never = (st.get('agent_setup') or {}).get('claude', {}).get('here') is False and \
            not any((s.get('agent') or 'claude') == 'claude' for s in st.get('sessions') or [])
        known = agent != 'claude' or st.get('agents_ok') is not False or never
        if (n or not known) and body.get('anyway') is not True:
            say = f'{n} {label} chat{"s are" if n > 1 else " is"} running on {self._label(name)}.' if n else \
                f"Couldn't check for running {label} chats on {self._label(name)}. Check the connection and try again."
            return {'ok': False, 'need': 'running', 'running': n or None, 'error': f'{say} An {op} can disturb a chat while it runs.'}
        return {'agent': agent, 'running': n}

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

    def sure_of(self, name, what):
        """HttpError when nothing is known of a computer (off since the server's first start with it), so `what` can't be
        checked: not a guess, and not "it needs an update"."""
        st = self.fleet.state.get(name) or {}
        if not st.get('updated') and not st.get('features'):
            raise HttpError(409, f"{self._label(name)} hasn't responded yet. Switchboard can't check {what}. Check that the computer is online and try again.")

    def _check_chat_action(self, name, sid, action):
        machine = self.fleet.state.get(name) or {}
        chat = next((row for row in machine.get('sessions') or [] if row.get('sid') == sid), None)
        if not chat and action in ('fork', 'fresh', 'handoff', 'compact'):
            board = next((m for m in self.fleet.snapshot()['machines'] if m['name'] == name), {})
            chat = next((row for row in board.get('sessions') or [] if row.get('sid') == sid), None)
        # Native one-turn switches use the server's relaunch and restore pair.
        if (chat and action == 'model_once' and (chat.get('agent') or 'claude') in ('claude', 'codex')
                and 'model_once' not in (machine.get('features') or ())):
            action = 'relaunch'
        if chat and not fleet_mod.allows_control(machine, chat.get('agent') or 'claude', action):
            who = {'claude': 'Claude', 'codex': 'Codex'}.get(chat.get('agent') or 'claude') or fleet_mod.ACP.get(chat.get('agent'), {}).get('name') or 'This agent'
            raise HttpError(409, f"{who} can't do that on {self._label(name)} yet. Update Switchboard there and try again.")

    def _check_start_action(self, name, agent):
        if name != 'auto' and not fleet_mod.allows_start(self.fleet.state.get(name) or {}, agent):
            raise HttpError(409, f"That agent can't start chats on {self._label(name)}. Choose another computer.")

    def _new_codex(self, name, body, origin, go=None):
        """POST /api/new for a Codex chat (agent: codex, or a Codex account): its own options (flags.parse_codex),
        no Claude flags, modes or tools. The machine picks the account the same way (asked, else the folder's, else its
        only Codex account) and never by usage. go: what takes the finished plan instead of _start (subchats.py)."""
        auto = name == 'auto'
        if not auto:
            self._check_start_action(name, 'codex')
            self.sure_of(name, 'whether Codex can start there')
            features = self.fleet.state.get(name, {}).get('features') or []
            if 'codex' not in features or (self._os(name) == 'windows' and 'codex_windows' not in features):
                raise HttpError(409, f'Update Switchboard on {self._label(name)} to start Codex chats there.')
        folder = body.get('folder') or ''
        for k in ('folder', 'model', 'prompt', 'name'):
            if not isinstance(body.get(k), (str, type(None))):
                raise HttpError(400, f'{k} must be text')
        try:
            snap = [m for m in self.fleet._machine_snap() if auto or m['name'] == name]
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
            if auto:
                if not any(acct in self.fleet.accounts_of(m) and self._account_agent(m, acct) == 'codex' for m in self.fleet.machines):
                    raise HttpError(400, 'That account is not a Codex account.')
            else:
                if acct not in self.fleet.accounts_of(name):
                    raise HttpError(400, f'{self._label(name)} does not have that account.')
                if self._account_agent(name, acct) != 'codex':
                    raise HttpError(400, 'That account is not a Codex account.')
            req['account'] = acct
        if body.get('trust') is True:  # the user said yes to working in this folder (the machine asks otherwise)
            req['trust'] = True
        if body.get('name'):
            if not auto and (self.fleet.state.get(name) or {}).get('online') \
                    and 'any_name' not in (self.fleet.state.get(name, {}).get('features') or []) \
                    and not chatnames.old_name_ok(body['name']):
                raise HttpError(400, f'{self._label(name)} needs an update to use this chat name.')
            req['name'] = body['name']
        by = body.get('by', 'you' if origin in features_mod.APP_ORIGINS else 'claude')
        if by not in features_mod.STARTED_BY:
            raise HttpError(400, 'by is "you" or "claude"')
        when = self.feat.later.parse(body.get('when'), name, req.get('account') or 'codex-default')
        if auto:
            if not when and not self.feat.auto.candidates(account=req.get('account'), agent='codex')[0]:
                raise self.feat.auto.start_unavailable(body, 'codex')
            return (go or self._start)('auto', {'req': req, 'auto': {'folder': folder, 'agent': 'codex'}, 'chrome_machine': None,
                                                'tools': None, 'by': by, **self.feat.subs.person(body)}, when)
        return (go or self._start)(name, {'req': req, 'mkdir': folder if body.get('create') else None, 'chrome_machine': None,
                                          'tools': None, 'by': by, **self.feat.subs.person(body)}, when)

    def _os(self, name):
        return next((m.get('os') for m in self.fleet._machine_snap() if m['name'] == name), None)

    def _sure_acp(self, name, agent):
        """HttpError unless this computer's helper says it can run that agent. A helper from before it would start Claude Code instead."""
        word = fleet_mod.ACP[agent]['name']
        if not self.prefs()[agent]:
            raise HttpError(409, f'{word} is turned off in Switchboard.')
        self.sure_of(name, f'whether {word} can run there')
        if agent not in ((self.fleet.state.get(name) or {}).get('features') or []):
            raise HttpError(409, f'{word} chats run on macOS and Linux for now.' if agent in fleet_mod.NOT_WINDOWS and self._os(name) == 'windows' else
                            f'Update Switchboard on {self._label(name)} to use {word} there.')

    def _features(self, name, said, prefs=None, os_name=None):
        """What a computer's helper can do, as the apps get it."""
        own = [a['feature'] for a in fleet_mod.ACP.values()]
        base = [f for f in said or [] if f not in ('agy_pick', 'codex_approval', 'codex_restart_approval', *own)]
        if 'codex_restart_approval' in (said or ()) and 'relaunch' in base:
            base.append('codex_approval')
        if os_name == 'windows':
            base = [f for f in base if f not in fleet_mod.NOT_WINDOWS]
        return base + [a['feature'] for k, a in fleet_mod.ACP.items()
                       if k in base and a['need'] in (said or ()) and self._acp_model(name, k, prefs=prefs)]

    def _acp_model(self, name, agent, prefs=None):
        """The feature `agy_model`, `opencode_model` or `copilot_model`: this computer's helper takes a model for a chat of that agent (its own word for
        that is in fleet.ACP), and its list of them is known. Never passed on from the helper, so no app offers what can't be done."""
        st = self.fleet.state.get(name) or {}
        p = self.prefs() if prefs is None else prefs
        report = st.get(agent) or {}
        return (p[agent] and fleet_mod.ACP[agent]['need'] in (st.get('features') or [])
                and not report.get('models_why') and bool(report.get('models')))

    def _acp_pick(self, name, agent, model, effort):
        """{} or {'model', 'effort'?} for the helper, checked against that computer's own list. The one check for every request."""
        if not model and not effort:
            return {}
        self._sure_acp(name, agent)
        word = fleet_mod.ACP[agent]['name']
        if agent in fleet_mod.NOT_WINDOWS and self._os(name) == 'windows':
            raise HttpError(409, f'{word} chats run on macOS and Linux for now.')
        st = self.fleet.state.get(name) or {}
        if fleet_mod.ACP[agent]['need'] not in (st.get('features') or []):
            raise HttpError(409, f"Update Switchboard on {self._label(name)} to pick {word}'s model there.")
        if (st.get(agent) or {}).get('models_why'):
            raise HttpError(409, fleet_mod.AGY_NO_ASK)
        if not self._acp_model(name, agent):
            raise HttpError(409, f"{self._label(name)} hasn't listed {word}'s models yet. Press Check again beside {word} in Accounts.")
        try:
            return models_mod.acp_pick(st.get(agent), model, effort, agent, word)
        except ValueError as e:
            raise HttpError(400, str(e))

    def _acp_switch(self, name, sid, model, effort, say=None, when=None, by=None):
        """Another model for an Antigravity or OpenCode chat, which goes on. It counts from the next message, so a reply that is being written
        is not cut off and nothing has to be asked first. say: that message. when "now": stop the reply."""
        if when not in (None, 'idle', 'now', 'once'):
            raise HttpError(400, 'when is "idle", "now" or "once"')
        if not model and not effort:
            raise HttpError(400, 'Choose a different model or effort level before switching.')
        s = self._session(name, sid, look=True)[1]
        self._check_chat_action(name, sid, 'model_once' if when == 'once' else 'relaunch')
        if when == 'once' and 'model_once' not in (self.fleet.state.get(name) or {}).get('features', []):
            raise HttpError(409, 'Update the helper to switch for one message.')
        if say and say.strip() and s.get('status') == 'waiting' and when != 'now':  # as in message()
            raise HttpError(409, 'This chat is asking something. Answer that first, then send your message.')
        model = model or (s.get('flags') or {}).get('model')  # the effort alone: for the model it has
        pick = self._acp_pick(name, s['agent'], model, effort)
        c = {'model': pick['model'], 'effort': pick.get('effort')}
        plan = {'req': dict(c, verb='resume', sid=sid, relaunch=True, **({'cut': True} if when == 'now' else {})), 'changes': [c], 'in_turn': True}
        if when == 'once':
            plan['req']['model_once'] = True
        if say and say.strip():
            plan['req'].update(message=True, prompt=say)
            plan['said'] = [{'text': say, 'id': None, 'by': by}]
        return self._submit('message' if plan.get('said') else 'relaunch', name, plan, self._title(name, sid))

    def _acp_starts(self, name, agent):
        """Before a new Antigravity or OpenCode chat there, also one that takes over from another: a Windows computer that is only
        reached over SSH can't use Antigravity's sign-in."""
        self._check_start_action(name, agent)
        self._sure_acp(name, agent)
        there = (self.fleet.state.get(name) or {}).get(agent) or {}
        if there.get('state') == 'signed_out' and there.get('can_sign_in') is False:
            raise HttpError(409, f"Antigravity can't start on {self._label(name)} yet. {fleet_mod.AGY_FAR}")

    def _new_acp(self, name, body, origin, go=None, free=False, sub_update=False):
        """POST /api/new with agent: antigravity, opencode or copilot. A mode can't be picked yet, so asking for one is refused.
        go: as in _new_codex. free: no question about the folder (SubChats.free); the computer checks by itself that it may be so."""
        agent, word = body['agent'], fleet_mod.ACP[body['agent']]['name']
        auto = name == 'auto'
        for k in ('folder', 'prompt', 'name'):
            if not isinstance(body.get(k), (str, type(None))):
                raise HttpError(400, f'{k} must be text')
        extra = next((k for k in ('flags', 'other', 'chrome', 'chrome_machine', 'computer', 'codex', 'tools') if body.get(k)), None)
        if extra or body.get('mode') not in (None, '', 'normal'):
            raise HttpError(400, f'{extra or "mode"} is not for {word} chats.')
        if body.get('account') not in (None, '', agent):
            raise HttpError(400, 'That account is for another agent.')
        folder = body.get('folder') or ''
        by = body.get('by', 'you' if origin in features_mod.APP_ORIGINS else 'claude')
        if by not in features_mod.STARTED_BY:
            raise HttpError(400, 'by is "you" or "claude"')
        if not auto:
            self._acp_starts(name, agent)
        when = self.feat.later.parse(body.get('when'), name, None)
        if auto:
            if not self.prefs()[agent]:
                raise HttpError(409, f'{word} is turned off in Switchboard.')
            if not when and not self.feat.auto.candidates(agent=agent)[0]:
                raise self.feat.auto.start_unavailable(body, agent)
            req = {'verb': 'start', 'agent': agent, 'folder': folder, 'prompt': body.get('prompt') or '', 'origin': origin}
            if body.get('trust') is True:
                req['trust'] = True
            if body.get('name'):
                req['name'] = body['name']
            auto_meta = {'folder': folder, 'agent': agent}
            if body.get('model'):
                auto_meta['model'] = body['model']
            if body.get('effort'):
                auto_meta['effort'] = body['effort']
            return (go or self._start)('auto', {'req': req, 'auto': auto_meta, 'chrome_machine': None,
                                                'tools': None, 'by': by, **self.feat.subs.person(body)}, when)
        self._acp_starts(name, agent)
        req = {'verb': 'start', 'agent': agent, 'folder': folder, 'prompt': body.get('prompt') or '', 'origin': origin,
               **self._acp_pick(name, agent, body.get('model'), body.get('effort'))}
        if body.get('trust') is True:
            req['trust'] = True
        if body.get('name'):
            if not auto and (self.fleet.state.get(name) or {}).get('online') \
                    and 'any_name' not in (self.fleet.state.get(name, {}).get('features') or []) \
                    and not chatnames.old_name_ok(body['name']):
                raise HttpError(400, f'{self._label(name)} needs an update to use this chat name.')
            req['name'] = body['name']
        if not free and not req.get('trust') and not self._asks_later(name, when) and set(fleet_mod.NOT_WINDOWS) & set(self.fleet.state[name].get('features') or []):
            try:
                self._call(name, {'verb': 'folder_check', 'folder': folder, 'agent': agent}, timeout=20)  # a 409 while the app can still ask. The start checks it too
            except HttpError as e:
                if sub_update and e.code == 409 and (e.extra or {}).get('need') == 'trust':
                    shown = (e.extra or {}).get('folder_shown') or folder or 'that folder'
                    raise HttpError(409, f'Update Switchboard on {self._label(name)} so {word} sub-chats can start in {shown} without asking.')
                raise
        return (go or self._start)(name, {'req': req, 'mkdir': folder if body.get('create') else None, 'chrome_machine': None,
                                          'tools': None, 'by': by, **self.feat.subs.person(body)}, when)

    def _reported_start(self, name, body, origin, go):
        """Forward only the selected computer's own advertised options. Never
        infer Codex from a coincidentally matching account on a different agent."""
        agent = body['agent']
        row = ((self.fleet.state.get(name) or {}).get('agent_features') or {}).get(agent, [])
        if agent.lower() in ('copilot', 'opencode', 'cursor', 'grok', 'claude', 'codex', 'silk', 'antigravity') or 'start' not in row:
            raise HttpError(400, fleet_mod.AGENTS_ARE)
        if any(body.get(k) for k in ('other', 'chrome', 'chrome_machine', 'computer', 'codex', 'tools')):
            raise HttpError(400, 'Check the options for this agent.')
        req = dict(verb='start', agent=agent, origin=origin)
        for key in ('folder', 'prompt', 'name'):
            value = body.get(key)
            if value is not None and not isinstance(value, str):
                raise HttpError(400, f'{key} must be text')
            if value or key != 'name':
                req[key] = value or ''
        for key in ('model', 'effort', 'mode', 'account'):
            value = body.get(key)
            if value in (None, '') or (key == 'mode' and value == 'normal'):
                continue
            if not isinstance(value, str) or f'new_{key}={value}' not in row:
                raise HttpError(400, f'Choose a {key} available on this computer.')
            req[key] = value
        if body.get('flags'):
            if body['flags'] != [['--worktree']] or 'new_worktree' not in row:
                raise HttpError(400, 'Check the options for this agent.')
            req['flags'] = [['--worktree']]
        if body.get('trust') is True:
            req['trust'] = True
        by = body.get('by', 'you' if origin in features_mod.APP_ORIGINS else 'claude')
        if by not in features_mod.STARTED_BY:
            raise HttpError(400, 'by is "you" or "claude"')
        when = self.feat.later.parse(body.get('when'), name, req.get('account'))
        return (go or self._start)(name, dict(req=req, mkdir=req['folder'] if body.get('create') else None,
                                             chrome_machine=None, tools=None, by=by, **self.feat.subs.person(body)), when)

    def build_new_plan(self, body, origin='web'):
        """Validate a /api/new request and return (machine, plan) without starting a job."""
        got = []

        def capture(name, plan, when=None):
            got.append((name, plan))
            return {'ok': True}

        self._new_session(body, origin, go=capture)
        return got[0]

    def _new_session(self, body, origin, go=None):
        auto = body.get('machine') == 'auto'  # v2: Claude picks the machine when the job runs (features.Auto)
        name = 'auto' if auto else self._machine(body)
        if body.get('destination_version') is not None:
            with self.fleet.lock:
                row = self._destination(name, body.get('account'))
            need_online = not body.get('when')
            if (not row or (need_online and not row['online']) or row['destination_version'] != body['destination_version']
                    or body.get('agent') != row['agent']):
                raise HttpError(409, 'The computer or account changed. Choose it again.')
        asked, body = body, self.feat.subs.under(name, body)  # a chat under another one (#627)
        if body.get('agent') in tuple(fleet_mod.ACP):
            return self._new_acp(name, body, origin, go=go)
        if body.get('agent') not in (None, 'claude', 'codex'):
            if not isinstance(body['agent'], str) or auto:
                raise HttpError(400, fleet_mod.AGENTS_ARE)
            return self._reported_start(name, body, origin, go)
        # Both apps omit the agent for Claude. An account id is local to a
        # computer. Infer Codex for legacy account-only starts only when
        # there is no Claude account with that id among the destinations.
        owners = set()
        if body.get('account') and body.get('agent') != 'codex':
            owners = {self._account_agent(m, body['account']) for m in (self.fleet.machines if auto else [name])}
        codex_only = 'codex' in owners and 'claude' not in owners
        if body.get('agent') == 'claude' and codex_only and (not auto or None not in owners):
            raise HttpError(400, 'That account is a Codex account. Choose a Claude account.')
        if body.get('agent') == 'codex' or (body.get('agent') is None and codex_only):
            return self._new_codex(name, body, origin, go=go)
        self._check_start_action(name, 'claude')
        parent = self.feat.subs.person(body)
        folder, model, mode = body.get('folder') or '', body.get('model') or None, body.get('mode') or 'normal'
        effort = body.get('effort') or None
        for k, v in (('folder', folder), ('model', model), ('mode', mode), ('effort', effort), ('prompt', body.get('prompt')),
                     ('name', body.get('name')), ('chrome_machine', body.get('chrome_machine'))):
            if not isinstance(v, (str, type(None))):  # a client's slip is a 400 that says so, not a server error
                raise HttpError(400, f'{k} must be text')
        reports = self._model_reports()
        names, levels = models_mod.reported_names(reports), models_mod.reported_efforts(reports)
        account = body.get('account')
        extra = models_mod.account_ids(reports, account) if isinstance(account, str) and account else []
        if model is not None and not flags_mod.model_ok(model, names + extra):
            raise HttpError(400, 'This choice is unavailable. Choose another model.')
        if mode not in MODES:
            raise HttpError(400, 'unknown mode')
        if effort not in EFFORTS and effort not in levels:
            raise HttpError(400, 'This choice is unavailable. Choose another effort level.')
        try:  # the chips and Other flags (flags.py); the machine checks them again against its own Claude Code
            fl = flags_mod.parse(body.get('flags'), body.get('other'), names, levels)
        except flags_mod.FlagError as e:
            raise HttpError(400, str(e))
        for k, v in (('model', model), ('effort', effort)):
            if fl[k] and v and fl[k] != v:
                raise HttpError(400, f'The {k} is set twice ({v} and {fl[k]} in Other flags).')
        model, effort = fl['model'] or model, fl['effort'] or effort
        req = {'verb': 'start', 'folder': folder, 'prompt': body.get('prompt') or '', 'mode': mode, 'origin': origin}
        if not auto and body.get('account') not in (None, '', fleet_mod.ACCOUNT_DEFAULT):
            self.sure_of(name, 'that account')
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
        when = self.feat.later.parse(body.get('when'), name, body.get('account') and acct)
        if body.get('trust') is True:  # the user said yes to Claude working in this folder (check_folder)
            req['trust'] = True
        elif not auto and not body.get('create') and not self._asks_later(name, when):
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
            raise HttpError(400, 'unknown computer')
        note = None
        if not auto and fl['flags']:
            self.sure_of(name, 'these flags')
        if not auto:  # "Asks first" by the name that machine's Claude Code takes (Auto: once the machine is picked)
            note = self.asks_note(name, fl['flags'])
            fl['flags'] = flags_mod.fit_perm(fl['flags'], self.ask_mode(name))
        if fl['flags']:
            req['flags'] = fl['flags']
        if body.get('name'):
            if not auto and (self.fleet.state.get(name) or {}).get('online') \
                    and 'any_name' not in (self.fleet.state.get(name, {}).get('features') or []) \
                    and not chatnames.old_name_ok(body['name']):
                raise HttpError(400, f'{self._label(name)} needs an update to use this chat name.')
            req['name'] = body['name']
        if not auto and fl['flags'] and 'flags' not in (self.fleet.state.get(name, {}).get('features') or []):
            raise HttpError(400, f'{self._label(name)} needs the Switchboard update before it can take these flags.')
        if not auto:
            self.settings_ok(name, fl['flags'])
        tools = self.feat.library.check_tools(body.get('tools'))  # the defaults join them when the job is submitted
        if tools and tools != 'auto' and not auto:
            self.sure_of(name, 'these tools')
        if tools and tools != 'auto' and not auto and not self.feat.library.has_feature(name):
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to use tools from the library.')
        start = go or self._start
        if auto:
            if not when and not self.feat.auto.candidates()[0] and not (req.get('chrome') and self.feat.auto.chrome_pick(want=cm)):
                raise self.feat.auto.start_unavailable(body)
            r = start('auto', {'req': req, 'auto': {'folder': folder}, 'chrome_machine': cm, 'tools': tools, 'by': by, **parent}, when)
        else:
            r = start(name, {'req': req, 'mkdir': folder if body.get('create') else None, 'chrome_machine': cm,
                             'tools': tools, 'by': by, **parent}, when)
        if go is None:
            self._remember(asked)
        return dict(r, note=note) if note else r

    def _start(self, name, plan, when=None):
        """A new chat, now or (`when`, a rule from later.parse) from the queue."""
        if plan.get('parent'):
            self.feat.subs.fits(name, plan['req'])
        if when:
            return self.feat.later.add('start', name, plan, 'New session', when)
        return self._submit('start', name, plan, 'New session')

    def _asks_later(self, name, when):
        """A queued chat's computer is off, so it can't say whether Claude may work in the folder. It says so when the
        chat starts there, and the item then shows `need`: trust."""
        return bool(when) and not (self.fleet.state.get(name) or {}).get('online')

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
            r = self.trace.call(name, req, lambda q: self.fleet.call(name, q, timeout))
        except fleet_mod.FleetError as e:
            err = HttpError(502, str(e))
            err.maybe_delivered = e.maybe_delivered  # no answer, but the machine may have acted on it (_reach)
            raise err
        if not isinstance(r, dict) or not isinstance(r.get('ok'), bool):
            err = HttpError(502, f"{self._label(name)}'s answer could not be read.")
            err.maybe_delivered = True
            raise err
        if not r.get('ok'):
            extra = {'need': r['need'], **{k: r[k] for k in ('folder_shown', 'declined', 'own', 'agent', 'account') if k in r},
                     **({'other': {'machine': name, 'sid': r['other']}} if isinstance(r.get('other'), str) else {})} \
                if r.get('need') in ('trust', 'install', 'sign_in', 'other_chat', 'native_unsupported') else None
            err = HttpError(409 if extra else 400, r.get('error') or 'request failed', extra)
            if req.get('verb') == 'answer' and req.get('typed') and r.get('before_send') is True:
                err.extra['before_send'] = True
            err.retry_s = r.get('retry_s')  # "do not ask again before": a check the machine makes once a day
            raise err
        return r

    def check_folder(self, name, folder, trust, agent='claude', account=None, skip_trust=False, sub_update=False):
        """Before New or Continue starts a chat in a folder: may `agent` work there? A 409 with need: trust asks the
        app to show the folder (bound to agent, folder, and account) and send trust: true once the user says yes.
        skip_trust: folder membership is still checked by the helper, but the persistent trust question is skipped."""
        if agent in fleet_mod.ACP:
            if trust:
                return
            try:
                self._call(name, {'verb': 'folder_check', 'folder': folder or '', 'agent': agent}, timeout=20)
            except HttpError as e:
                if e.extra.get('need') == 'trust':
                    e.extra.setdefault('agent', agent)
                    e.extra.setdefault('folder', folder or '')
                    e.extra.setdefault('account', account)
                raise
            return
        if not folder or trust or not str(folder).startswith(('~', '@')):
            return
        if 'places' not in (self.fleet.state.get(name, {}).get('features') or []):
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to start chats outside its Claude folder.')
        ask = {'verb': 'folder_check', 'folder': folder}
        if agent != 'claude' or account and 'move_whole' in (self.fleet.state.get(name) or {}).get('features', []):
            ask['agent'] = agent
            if account:
                ask['account'] = account
        r = self._call(name, ask, timeout=20)
        account = r.get('account') or account
        if skip_trust:
            return account
        if r.get('trust') != 'yes':
            shown = r.get('shown') or folder
            if sub_update:
                raise HttpError(409, f'Update Switchboard on {self._label(name)} so sub-chats can start in {shown} without asking.')
            who = 'Codex' if agent == 'codex' else 'Claude'
            named = 'Codex' if agent == 'codex' else 'Claude Code'
            msg = (f'You said no to {who} working in {shown} before. Allow it to start a chat there.'
                   if r.get('trust') == 'no' else f'{named} needs permission to work in {shown}. Review the folder before allowing access.')
            extra = {'need': 'trust', 'folder_shown': shown, 'declined': r.get('trust') == 'no', 'agent': agent, 'folder': folder}
            if account:
                extra['account'] = account
            raise HttpError(409, msg, extra)
        return account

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
            self.forget_names(known, names)
        self._apply_overlay(snap)
        raw_prefs = self._prefs_raw()
        prefs = self.prefs(raw_prefs)
        for m in snap['machines']:  # with the setting off, or a helper that says nothing of it, there is no such field
            for a in fleet_mod.ACP:
                there = m.pop(a, None)
                if there and prefs[a]:
                    m[a] = fleet_mod.acp_view(there, m.get('os'), a, skew=m.get('skew') or 0.0)
            m['features'] = self._features(m['name'], m.get('features'), prefs=prefs, os_name=m.get('os'))
            if 'agent_features' in m:
                m['agent_features'] = fleet_mod.agent_controls(m['agent_features'], m['features'], prefs, m.get('os'))
            m['agent_setup'] = fleet_mod.setup_view(m.get('agent_setup'), m.get('os'))
            root_shown = self._root_shown(self.fleet.machines.get(m['name']) or {}, self.fleet.state.get(m['name']) or {})
            if root_shown:
                m['root_shown'] = root_shown
        try:  # first: what is hidden is in nothing that follows (the counts, the top line, the cleanup card)
            self.feat.started.apply(snap, show=all or prefs['show_all_chats'])
        except Exception:
            log('started failed: ' + traceback.format_exc())
        snap['summary'] = self.fleet.summary(snap['machines'])
        fleet_mod.usage_cards(snap['machines'], self.clock())
        matches = fleet_mod.matching_permissions(snap['machines'])
        if matches:
            snap['summary']['matching'] = matches
        snap['summary']['note'] = self.note(snap['machines'], snap['summary'], marked=True, sub_notify=prefs['sub_notify'])
        if self.addresses:
            snap['summary']['addresses'] = self.addresses.get()
        snap['v'] = self.version
        alerts = self.alerts.listed()
        if self.alerts.mem.loaded:
            snap['alerts'] = alerts
        snap['prefs'] = dict({'chrome_machine': prefs.get('chrome_machine'), 'appearance': prefs['appearance'],
                              'summary_model': prefs['summary_model'], 'auto_stop_h': prefs['auto_stop_h'],
                              'cmd_stop_h': prefs['cmd_stop_h'], 'show_claude_procs': prefs['show_claude_procs'],
                              'show_all_chats': prefs['show_all_chats'], 'antigravity': prefs['antigravity'], 'opencode': prefs['opencode'], 'copilot': prefs['copilot'], 'compact_at': prefs['compact_at'],
                              'chat_starts': prefs['chat_starts'], 'sub_ask': prefs['sub_ask'], 'never_ask': prefs['never_ask'], 'sub_notify': prefs['sub_notify'], 'chat_notify': prefs['chat_notify'], 'sub_limits': prefs['sub_limits'], 'continue_at_reset': prefs['continue_at_reset'],
                              'hide_alert_text': prefs['hide_alert_text']},
                             **options_mod.clean(prefs))
        optional = options_mod.pending(raw_prefs)
        if optional:  # a question about the optional settings, or a new one to mention: gone on every device once dealt with
            snap['optional'] = optional
        return self.feat.decorate(snap)

    def note(self, machines, summary, marked=False, sub_notify=None):
        """The status line under the plan gauges (notes.py)."""
        try:
            if not marked:
                self.feat.dispatch.mark(machines)  # a task a chat sent waits for the person only at a prompt
            sn = self.prefs()['sub_notify'] if sub_notify is None else sub_notify
            return notes_mod.pick(machines, summary, self.clock(), self.guard.held, sub_notify=sn, counts=summary)
        except Exception:
            log('note failed: ' + traceback.format_exc(limit=2))
            return None

    def summary(self, widget_check=False):
        snap = self.fleet.snapshot()
        self._apply_overlay(snap)
        try:
            self.feat.started.apply(snap)  # the top line never names a chat the lists leave out
        except Exception:
            log('started failed: ' + traceback.format_exc())
        sm = self.fleet.summary(snap['machines'])
        sm['note'] = self.note(snap['machines'], sm)
        if not widget_check and self.addresses:
            sm['addresses'] = self.addresses.get()
        return sm

    # ---- flags of a running session, and relaunching it with others
    def _session(self, name, sid, look=False):
        """(computer, chat). look, for what a person asked: a chat that isn't listed may have started since that computer was
        last asked, so it is asked once more first."""
        find = lambda: next(((m, s) for m in self.fleet.snapshot()['machines'] if m['name'] == name  # noqa: E731
                             for s in m.get('sessions') or [] if s.get('sid') == sid), (None, None))
        m, s = find()
        if s is None and look and (self.fleet.state.get(name) or {}).get('online'):
            self.fleet.look(name)
            m, s = find()
        if s is None:
            state = self.fleet.state.get(name) or {}
            if not state.get('online'):
                raise HttpError(409, "Couldn’t check this chat because its computer isn’t connected.")
            if state.get('agents_ok') is False:
                raise HttpError(409, "Couldn’t check this chat. Its computer couldn’t list every chat. Try again in a moment.")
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
                with urlopen(base + '/latest.json', timeout=5, context=releases_mod.context()) as r:
                    text = r.read(200_000).decode('utf-8')
                d = json.loads(text)
                try:
                    with urlopen(base + '/latest.json.sig', timeout=5, context=releases_mod.context()) as r:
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

    def models_view(self, query):
        """GET /api/models. An agent or account it doesn't know, and an account of another agent, is a 404: a list is
        never another agent's, so nobody starts a chat with a model it doesn't have."""
        agent, acct = query.get('agent', [None])[0], query.get('account', [None])[0]
        if agent not in (None, 'claude', 'codex', *fleet_mod.ACP):
            raise HttpError(404, 'No such agent.')
        on = query.get('machine', [None])[0]
        there = [m for m in self.fleet.snapshot()['machines'] if on is None or m['name'] == on]
        if on is not None and not there and agent not in fleet_mod.ACP:
            raise HttpError(404, 'No such computer.')
        if agent in fleet_mod.ACP:  # what its program listed; none while the switch is off
            if acct not in (None, agent):
                raise HttpError(404, f"That account is not for {fleet_mod.ACP[agent]['name']}.")
            return models_mod.acp_view(there if self.prefs()[agent] else [], agent)
        if agent == 'codex' and not acct:
            return models_mod.codex_view(there)
        if acct:
            aid, machines = self.feat.account_arg(acct), there
            if on and aid not in self.fleet.accounts_of(on):
                raise HttpError(404, 'That account is not on this computer.')
            v = models_mod.account_view(machines, aid) if aid != fleet_mod.ACCOUNT_DEFAULT else None
            codex = bool(v) and v.get('agent') == 'codex'
            if agent and codex != (agent == 'codex'):
                raise HttpError(404, f'That account is not a {agent.title()} account.')
            if v:  # a Codex account's or an endpoint account's own models (Silk Compute)
                return v
        result = models_mod.view(there)
        if on:
            # No guesses from other chats, or built-in levels, in a computer's own picker.
            info = there[0]['models'] if isinstance(there[0].get('models'), dict) else {}
            known = set(models_mod.reported_names(there))
            allowed = [a for a in info.get('allowed') or [] if isinstance(a, str)]
            for k in ('models', 'more'):
                result[k] = [r for r in result[k] if (r['id'] in known or r.get('version') in known)
                             and (not allowed or models_mod._allowed(r['id'], allowed))]
            result['efforts'] = models_mod.reported_efforts(there)
        return result

    def updates_view(self, query, host=''):
        """GET /api/updates?app=<version>&build=<id>&os=mac|windows|linux&device=<its own id>: every update that waits
        (updates.py). An app that leaves the query out hears about the server and the helpers only."""
        q = lambda k: str((query.get(k) or [''])[0])  # noqa: E731
        look = self.app_latest(host)
        latest = look.get('latest') if isinstance(look.get('latest'), dict) else {}
        notes, have = look.get('page'), serverctl.version()[0]
        device = q('device') if updates_mod.DEVICE_RE.fullmatch(q('device')) else ''
        h = nodes_mod.reach(host, self.server_cfg.origins if self.server_cfg else ())

        def command(os_):
            if nodes_mod._loopback(h):
                return None  # no address of ours is known, and this one is the other computer itself
            lines = nodes_mod.agent_lines(h, '')
            return lines['windows'].replace(' -Code ', ' -Update') if os_ == 'windows' else lines['mac'].replace(' --code ', ' --update')
        items = [updates_mod.app_item(latest, notes, q('app'), q('build'), q('os'), device),
                 updates_mod.server_item(latest, notes, have, serverctl.update_state(self.state_dir), serverctl.cannot_update(), socket.gethostname())]
        items = [i for i in items if i] + updates_mod.helper_items(
            self.fleet.snapshot()['machines'], getattr(self.fleet, 'node_versions', {}), have, updates_mod.agent_build(),
            releases_mod.page(releases_mod.repo(), have) if have and releases_mod.repo() else None,
            command if nodes_mod.KIT_NODE.is_dir() and not (self.server_cfg and self.server_cfg.local_only) else None)
        running = {m['name']: m['running'] for m in self.fleet.summary()['machine_list']}
        updates_mod.finish(items, self._load_json('updates.json'), running)
        return {'ok': True, 'updates': items, 'waiting': sum(1 for i in items if not i['later']), 'error': look.get('error')}

    def updates_later(self, body):
        with self.prefs_lock:
            try:
                d = updates_mod.put_off(self._load_json('updates.json'), body)
            except ValueError as e:
                raise HttpError(400, str(e))
            self._save_json('updates.json', d, force=True)
        self.bump()
        return {'ok': True}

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
        m, s = self._session(name, sid, look=True)
        return dict(flags_mod.view(s), ok=True, machine=name, sid=sid, label=m.get('label') or name, title=s.get('title'),
                    kind=s.get('kind'), status=s.get('status'),
                    running=s.get('kind') == 'background' and s.get('status') in ('idle', 'busy', 'waiting'))

    def flags_plan(self, body):
        """POST /api/flags {machine, sid, want}: each change, and whether it applies live or needs a relaunch."""
        name, sid = self._machine(body), body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise HttpError(400, 'bad session id')
        _, s = self._session(name, sid, look=True)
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

    def relaunch(self, body, message=None, keys=None, queue=None, track=True):
        """POST /api/relaunch {machine, sid, flags, other, model, effort, when: "idle"|"now"}: the chat restarts with
        exactly these flags and carries on where it left off (claude --bg --resume <sid> <flags>, in the chat's own
        folder; Claude Code gives it a new id). Mid-reply, it waits for Claude to finish ("idle") or goes now ("now",
        only when the user said so); with neither it answers need "busy" so the client can ask. `keys` are the settings
        that were asked for (relaunch_edit); without them, it is what differs from what the chat runs with."""
        name, sid = self._machine(body), body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise HttpError(400, 'bad session id')
        self._check_chat_action(name, sid, 'model_once' if body.get('when') == 'once' else 'relaunch')
        acp = (body.get('model') or body.get('effort')) and fleet_mod.ACP.get(self._session(name, sid, look=True)[1].get('agent'))
        if acp:
            if body.get('flags') or body.get('other') or body.get('computer') is not None:
                raise HttpError(400, f"Only the model and the effort of a chat with {acp['name']} can be changed.")
            return self._acp_switch(name, sid, body.get('model'), body.get('effort'), when=body.get('when'))
        try:
            f = flags_mod.parse(body.get('flags') or [], body.get('other') or '', *self.reported())
        except flags_mod.FlagError as e:
            raise HttpError(400, str(e))
        model = body.get('model') or f.get('model')
        effort = body.get('effort') or f.get('effort')
        if not isinstance(effort, (str, type(None))) or not self.model_ok(model, self._chat_account(name, sid)) or \
                (not self.effort_ok(effort) and effort != 'ultracode'):
            raise HttpError(400, 'This choice is unavailable. Check the model and effort level.')
        m, s = self._session(name, sid, look=True)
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
        if s.get('kind') == 'interactive' and s.get('status') not in (None, 'stopped') and not (message and message.get('owned_send')):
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
        if not message and when != 'now' and (s.get('status') == 'waiting' or self.busy(name, sid).get('status') == 'waiting'):
            raise HttpError(409, 'This chat is asking something. Answer it first.')
        once = when == 'once'
        eff_when = 'idle' if once else when
        need = self.busy_need(name, sid, eff_when, 'Relaunch when they finish, or now, which stops them.')
        if need:
            return need
        req = {'verb': 'resume', 'sid': sid, 'relaunch': True, 'flags': f['flags'] + ([['--chrome']] if f['chrome'] else []),
               'model': model, 'effort': effort}
        if computer is not None:
            req['computer'] = computer
        was, m0, e0 = self._runs_with(s)
        if keys is None:
            c = flags_mod.diff(flags_mod.fit_perm(was, self.ask_mode(name)), req['flags'])
            c.update({k: v for k, v, old in (('model', model, m0), ('effort', effort, e0)) if v != old and (v or k in body)})
        else:
            names = {self.EDIT_FLAGS[k] for k in keys if k in self.EDIT_FLAGS and k != 'dirs'}
            c = {'flags': {n: [x for x in req['flags'] if x[0] == n] for n in sorted(names)},
                 'dirs': body.get('dirs') or [], 'gone': 'no_dirs' in body, **{k: req[k] for k in ('model', 'effort') if k in keys}}
        if computer is not None:
            c['computer'] = computer
        plan = {'req': req, 'wait_idle': eff_when == 'idle', 'changes': [c] if any(v or k not in ('flags', 'dirs', 'gone') for k, v in c.items()) else []}
        if eff_when == 'now':
            plan['now'] = True
        if message:  # message() below: the same restart, with what the user said as its next prompt
            req.update(message=True, prompt=message['text'], cut=eff_when == 'now')
            plan['said'] = [message]
        if queue or (message and message.get('personal')):
            req['agreed'] = True  # the cold chat guard doesn't ask about it once more
        if queue and queue.get('still') is not None:
            req['still'] = queue['still']  # its computer sends nothing once the chat went on (still_at_limit)
        r = self._submit('message' if message else 'relaunch', name, plan, self._title(name, sid), **({k: queue[k] for k in ('jid', 'start_id')} if queue else {}))
        if track and ((model and model != m0) or (effort and effort != e0) or once):
            self.feat.switches.begin(name, sid, s.get('agent') or 'claude', m0 or s.get('model'), e0, model, effort, once=once, job=r.get('job'), had_message=bool(message))
        return dict(r, note=note) if note else r

    # ---- answering a chat without its terminal (docs/specs/2026-12-24-feature-push/answering.md)
    def _answerable(self, body, asleep_ok=False, control='answer'):
        """(computer, chat) of a request to answer, message or stop a Claude chat there. asleep_ok: a Codex chat too."""
        name, sid = self._machine(body), body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise HttpError(400, 'bad session id')
        if asleep_ok:
            if 'answer' not in ((self.fleet.state.get(name) or {}).get('features') or []):
                raise HttpError(409, f'Update Switchboard on {self._label(name)} to answer its chats from here.')
            return name, sid
        with self.fleet.lock:
            state = self.fleet.state.get(name) or {}
            if 'answer' not in (state.get('features') or []):
                raise HttpError(409, f'Update Switchboard on {self._label(name)} to answer its chats from here.')
            chat = next((s for s in state.get('sessions') or [] if s.get('sid') == sid), None)
            if chat:
                chat = self.fleet._live(name, chat, self.fleet.clock())
                agent = chat.get('agent') or 'claude'
                if fleet_mod.allows_control(state, agent, control):
                    return name, sid
                if agent == 'codex':
                    raise HttpError(409, "Open Terminal to answer or interrupt this Codex chat.")
                raise HttpError(409, "This agent can't do that here. Open the chat on its computer.")
        return name, sid

    @staticmethod
    def _who(body, origin, peer):
        """Who sent it, for the record: the app and the device are what the caller said, the address is what we saw."""
        dev = body.get('device')
        dev = ' '.join(''.join(c if c.isprintable() else ' ' for c in dev).split())[:60] if isinstance(dev, str) else ''
        return {k: v for k, v in (('app', origin), ('device', dev), ('from', peer)) if v}

    def answer(self, body, origin, peer, ua=''):
        """POST /api/answer {machine, sid, id, choice, answers?, message?, device?}. The computer checks the id and
        everything else itself, and its waiting process checks it again; nothing about the request is kept here. A question
        that the server asked for a chat (subchats.py) is answered here and never reaches the chat."""
        if self.feat.subs.asked(body.get('id')):
            if 'review' in body:
                raise HttpError(409, 'Review this question separately.')
            self._by_person('chat' if self._non_person_sender(body, origin, ua) else origin)
            return self.feat.subs.answer(body)
        name, sid = self._answerable(body)
        if not isinstance(body.get('id'), str) or not body['id'] or not isinstance(body.get('choice'), str):
            raise HttpError(400, 'Say which request this answers, and the answer.')
        req = {'verb': 'answer', 'sid': sid, 'by': self._who(body, origin, peer),
               **{k: body[k] for k in ('id', 'choice', 'answers', 'message') if body.get(k) is not None}}
        if 'review' in body:
            if (origin not in features_mod.APP_ORIGINS or App._non_person_sender(body, origin, ua)
                    or body.get('choice') not in ('allow', 'deny')
                    or not isinstance(body.get('review'), str) or not body['review']
                    or body.get('answers') is not None or body.get('message') is not None):
                raise HttpError(409, 'Review the question in the app.')
            with self.fleet.lock:
                machine = self.fleet.state.get(name) or {}
                sessions = [s for s in machine.get('sessions') or [] if s.get('sid') == sid]
                ask = fleet_mod.reviewable(sessions[0]) if len(sessions) == 1 else None
                # The helper compares the question again, so a slow computer or a partly read list never costs a person's answer.
                if not ask and (not machine.get('online') or machine.get('agents_ok') is False):
                    raise HttpError(503, 'Could not check this question. Refresh the chat before answering.')
                if not machine.get('online') or not ask or ask['id'] != body['id'] or ask['review'] != body['review']:
                    raise HttpError(409, 'The question changed. Review it again.')
            req['review'] = body['review']
        try:
            result = self._call(name, req)
            if 'review' in body and result.get('already'):
                raise HttpError(409, 'Another answer arrived first.')
            return result
        except HttpError as e:
            if 'review' in body:
                raise
            if 'already answered' in str(e).lower():
                # Never reinterpret text intended for an old prompt as a new answer.
                if body.get('message') or body.get('answers'):
                    raise HttpError(409, 'Already answered. Your text was not sent. Check the current question.') from e
                return {'ok': True, 'already': True, 'note': 'Already answered.'}
            raise
        finally:
            self._poll_soon(name, 0.3)
            self.alerts.soon(0)
            self.bump()

    def _answer_waiting(self, name, sid, s, text, by, as_parent=False):
        """When a chat waits at a prompt, answer it with `text`: as the answer to a question, or as
        'no, do this instead' (never yes) for a permission/plan prompt. Returns (result_or_None, extra_note_dict)."""
        try:
            r = self._call(name, {'verb': 'asks', 'sid': sid}, timeout=20)
            asks = r.get('asks')
        except HttpError as e:
            # Older helpers can send messages but do not know the lookup verb.
            if e.code == 400 and str(e).strip().lower().startswith('unknown verb'):
                return None, {}
            raise HttpError(502, 'Could not read the question. Nothing was sent. Try again when connected.',
                            {'before_send': True}) from e
        if asks == []:  # the computer answered: nothing is open any more, so what was typed is a message
            return None, {}
        if not isinstance(asks, list) or not isinstance(asks[0], dict) or not asks[0].get('id'):
            raise HttpError(409, 'The question changed. Nothing was sent. Check the chat.',
                            {'before_send': True})
        q = asks[0]
        shown = s.get('asks')
        if isinstance(shown, list) and shown and isinstance(shown[0], dict) and shown[0].get('id') not in (None, '', q['id']):
            raise HttpError(409, 'The question changed. Nothing was sent. Check the chat.',
                            {'before_send': True})
        qid, kind, acp = q['id'], q.get('kind'), s.get('agent') in fleet_mod.ACP
        send_after = False
        if kind == 'question' and isinstance(q.get('questions'), list) and q['questions']:
            req = {'verb': 'answer', 'sid': sid, 'id': qid, 'choice': 'answer',
                   'answers': [{'pick': [], 'text': text} for _ in q['questions']], 'by': by}
        elif acp:
            # ACP cannot carry a message with deny: deny closes the permission card, then text goes as a normal message
            req = {'verb': 'answer', 'sid': sid, 'id': qid, 'choice': 'deny', 'by': by}
            send_after = True
        else:
            choice = 'keep' if kind == 'plan' and 'keep' in (q.get('choices') or ()) else 'deny'
            msg = f'No, do this instead: {text}' if as_parent else text
            req = {'verb': 'answer', 'sid': sid, 'id': qid, 'choice': choice, 'message': msg, 'by': by}
        if s.get('durable'):
            # gate_choice limits a typed answer to 4,000 characters. Decline
            # without the text and send all of it as one ordinary message.
            choices = q.get('choices') or []
            if len(text) > 4000 or (choices and req['choice'] not in choices):
                decline = next((x for x in ('deny', 'keep') if x in choices), None)
                if not decline:
                    return None, {}
                req = {'verb': 'answer', 'sid': sid, 'id': qid, 'choice': decline, 'by': by}
                send_after = True
            req['typed'] = True
        try:
            ans = self._call(name, req, timeout=30)
        except HttpError as error:
            # A plain transport timeout can also follow an accepted answer.
            if error.code == 502 and '(timed out)' in str(error):
                error.maybe_delivered = True
            raise
        self._poll_soon(name, 0.3)
        self.alerts.soon(0)
        self.bump()
        if ans.get('already'):
            raise HttpError(409, 'Already answered. Check the chat before sending your message.', {'before_send': True})
        if send_after:
            return None, {'answered': True, 'answered_id': qid}
        return {'ok': True, 'answered': True, 'id': qid, 'choice': req['choice']}, {}

    def message(self, body, origin, peer, agreed=None, queue=None):
        """POST /api/message {machine, sid, text, when?, id?, device?}: the chat is resumed with the text as its next
        prompt. While a question or permission prompt is open, the text answers it (permission prompts get 'no, do this
        instead', never yes). The same id sent twice is one message."""
        ids = {k: queue[k] for k in ('jid', 'start_id')} if queue else {}
        personal = origin in features_mod.APP_ORIGINS and not (queue or body.get('voice') or body.get('watch_fix'))
        name, sid = self._machine(body), body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise HttpError(400, 'bad session id')
        text, mid, when = body.get('text'), body.get('id'), body.get('when')
        if isinstance(text, str):  # no control characters, which could work as keys: line breaks and tabs stay
            text = re.sub('[\x00-\x08\x0b-\x1f\x7f-\x9f]', '', text.replace('\r\n', '\n').replace('\r', '\n'))
        if not isinstance(text, str) or not text.strip() or len(text) > 20_000:
            raise HttpError(400, 'Write a message of up to 20,000 characters.')
        if mid is not None and not (isinstance(mid, str) and re.fullmatch(r'[A-Za-z0-9_-]{8,64}', mid)):
            raise HttpError(400, 'bad message id')
        if when not in (None, 'idle', 'now'):
            raise HttpError(400, 'when is "idle" or "now"')
        self.need_jobs()
        was, (name, sid) = (name, sid), self._goes_on(name, sid)
        if (name, sid) != was:
            body = dict(body, machine=name, sid=sid)
        with self.jobs_lock:  # before anything about the chat: once it was sent, the chat goes on under another id
            old = self._sent_before(name, sid, mid, text, was)
        if old:
            return old
        # During the first poll after a restart, missing capabilities don't mean an old helper.
        state = self.fleet.state.get(name) or {}
        if personal and body.get('wake') is not False and (state.get('online') is False or
                (state.get('online') is None and not state.get('features'))):
            raise HttpError(503, 'Computer offline.', {'before_send': True, 'kind': 'computer_offline'})
        features = state.get('features') or []
        legacy_send = personal and mid and body.get('wake') is True and 'relaunch' in features and 'busy' in features
        if not legacy_send:
            self._answerable(body, asleep_ok=True)
        if (personal or (body.get('voice') is True and origin in features_mod.APP_ORIGINS)) and when is None and body.get('wake') is not False:
            when = 'idle'
        m, s = self._session(name, sid, look=True)
        with self.overlay_lock:
            ov = dict(self.overlay.get((name, sid)) or {})
        ov_status = (ov.get('status') if bool(ov) and self.clock() - ov['at'] <= OVERLAY_FOR
                     and ov['at'] >= (m.get('asked') or 0) else None)
        waiting_ov = ov_status == 'waiting'
        if body.get('watch_fix') and (s.get('status') != 'idle' or ov_status not in (None, 'idle') or s.get('ask') or s.get('asks') or s.get('waiting')):
            raise HttpError(409, 'Wait for the chat to be idle before starting a fix.', {'before_send': True})
        # Codex reports a prompt but has no hook for answering its exact ID.
        # Never turn a stale reply into a resume job or a new prompt.
        wait_awake = when == 'idle' and body.get('wake') is False and not body.get('voice')
        if (personal and when == 'now' and (s.get('agent') or 'claude') == 'claude'
                and s.get('kind') == 'background' and s.get('status') == 'busy'):
            # An immediate app message must never mean stopping the active turn.
            when = 'idle'
        if wait_awake and 'wait_awake' not in (self.fleet.state.get(name, {}).get('features') or []):
            raise HttpError(409, 'Update this computer before queuing a message without waking the chat.')
        # A transcript card (ask) can outlive the prompt. Only live waiting signals
        # or the helper's open requests (asks) route a typed message to an answer.
        blocked = s.get('state') == 'blocked' and s.get('status') not in ('done', 'stopped')
        waiting = s.get('status') == 'waiting' or waiting_ov or s.get('asks') or s.get('waiting') or (blocked and s.get('ask'))
        durable = personal and mid and not wait_awake
        can_answer = 'answer' in features and fleet_mod.allows_control(self.fleet.state.get(name) or {}, s.get('agent') or 'claude', 'answer')
        if not wait_awake and waiting and not can_answer and not (durable and body.get('wake') is True):
            why = ('Open Terminal and answer the current Codex question there.' if s.get('agent') == 'codex'
                   else 'Answer the question on the chat computer first.')
            raise HttpError(409, f'{why} Nothing was sent.', {'before_send': True})
        # A chat can fall asleep between preparing a spoken message and sending it.
        # Older apps do not send this field and retain their existing confirmation flow.
        if body.get('voice') is True and (s.get('asks') or s.get('ask') or s.get('waiting')):
            raise HttpError(409, 'Answer the question in the chat first.')
        if body.get('voice') is True and body.get('wake') is False and s.get('status') not in ('idle', 'busy', 'waiting'):
            raise HttpError(409, 'This chat is asleep. Confirm before waking it.')
        if s.get('kind') == 'interactive' and s.get('status') not in (None, 'stopped') and not (durable and body.get('wake') is True and when == 'idle'):
            return {'ok': False, 'need': 'terminal', 'error': f'This chat is open in a terminal on {self._label(name)}. Type your message there.'}
        if origin in features_mod.APP_ORIGINS:
            self.feat.subs.wrote(name, sid)
        extra_out = {}
        if not wait_awake and waiting and not durable:
            if body.get('voice') or origin in ('master_event', 'subchat', 'queue'):
                raise HttpError(409, 'Answer the question in the chat first.')
            done_ans, extra_out = self._answer_waiting(name, sid, s, text.strip(), self._who(body, origin, peer), as_parent=(origin == 'chat'))
            if done_ans is not None:
                return done_ans
        said = {'text': text, 'id': mid, 'by': self._who(body, origin, peer)}
        if personal:
            said['personal'] = True
            if not wait_awake and ((s.get('agent') or 'claude') == 'claude' and when == 'idle' or s.get('agent') == 'codex'):
                said['busy_send'] = True
        elif origin in ('chat', 'subchat') and not wait_awake and when == 'idle' and (s.get('agent') or 'claude') == 'claude':
            # From another chat: into the running chat too, and it waits its turn like a person's (docs/features/chats-sent-by-claude.md).
            said.update(busy_send=True, owned_send=True)
        elif queue and (s.get('agent') or 'claude') == 'claude' and 'busy_still' in features:
            said['busy_send'] = True  # after its limit: a command left running there must not hold it back
        if durable and body.get('wake') is True and when == 'idle':
            said['owned_send'] = True
        if durable and waiting and can_answer:
            # Bind to the question shown at submission. Never apply delayed text to a replacement.
            shown = s.get('asks') or []
            qid = shown[0].get('id') if isinstance(shown, list) and shown and isinstance(shown[0], dict) else None
            said['answer_first'] = {'durable': True, 'agent': s.get('agent'), 'asks': [{'id': qid}]}
        if wait_awake:
            said['wait_awake'] = True
        if mid and body.get('voice') is True and origin in features_mod.APP_ORIGINS:
            said['voice'] = True
            if (s.get('agent') or 'claude') == 'claude' and when == 'idle':
                said['busy_send'] = True  # a talk stays in the same running chat
        if s.get('agent') in fleet_mod.ACP:  # nothing is resumed there: that computer takes it, and it waits its turn
            r = self._submit('message', name, {'req': {'verb': 'say', 'sid': sid, 'text': text, **({'cut': True} if when == 'now' else {}), **(agreed or {})},
                                               # the same message always goes under the same id there, and is taken once
                                               'in_turn': True, 'want': mid and hashlib.sha256(f'{sid}/{mid}'.encode()).hexdigest()[:12],
                                               'said': [said]}, self._title(name, sid), **ids)
            return dict(r, **extra_out) if extra_out else r
        if s.get('agent') == 'codex':  # asleep or idle: it starts with the message as its next prompt
            r = self._submit('message', name, {'req': {'verb': 'resume', 'sid': sid, 'relaunch': True, 'prompt': text}, 'wait_idle': True,
                                               'said': [said]}, self._title(name, sid), **ids)
            return dict(r, **extra_out) if extra_out else r
        need = self.busy_need(name, sid, when, BUSY_THEN['message'])
        if need:
            return need
        r = self.relaunch_edit({'machine': name, 'sid': sid, 'flags': {}, 'when': when or 'idle'},
                               said, queue)
        return dict(r, **extra_out) if extra_out else r

    def message_receipt(self, body):
        mid = body.get('id')
        if not isinstance(mid, str) or not re.fullmatch(r'[A-Za-z0-9_-]{8,64}', mid):
            raise HttpError(400, 'bad message id')
        self.need_jobs()
        chat = (body.get('machine'), body.get('sid'))
        ids = (chat, self._goes_on(*chat)) if all(isinstance(x, str) for x in chat) else (chat,)
        with self.jobs_lock:
            for jid, job in self.jobs.items():
                plan = job.get('plan') or {}
                if ((self._chat_of(job.get('kind'), job.get('machine'), plan) in ids or list(chat) in (plan.get('was') or []))
                        and any(isinstance(x, dict) and x.get('id') == mid and (x.get('personal') or x.get('voice'))
                                for x in plan.get('said') or [])):
                    return dict(ok=True, job=jid, machine='server')
        raise HttpError(404, 'Message receipt unavailable.')

    def _goes_on(self, name, sid):
        """(computer, id) under which this chat goes on: the same ones, or those of the copy that took its place. A phone can
        hold a message for the old id, written while it had no connection or before it heard of the new one."""
        with self.fleet.lock:
            for _ in range(8):
                st = self.fleet.state.get(name) or {}
                if any(s.get('sid') == sid for s in st.get('sessions') or []):
                    break
                by = next((s.get('by') for s in st.get('replaced') or [] if s.get('sid') == sid), None)
                if not (isinstance(by, dict) and by.get('machine') in self.fleet.state
                        and isinstance(by.get('sid'), str) and SID_RE.fullmatch(by['sid'])) or (by['machine'], by['sid']) == (name, sid):
                    break
                name, sid = by['machine'], by['sid']
        return name, sid

    def _sent_before(self, name, sid, mid, text, was=None):  # caller holds jobs_lock. was: the chat's earlier (computer, id)
        for jid, j in self.jobs.items() if mid else ():
            p = j.get('plan') or {}
            said = p.get('said') or ([{'id': p.get('mid'), 'text': (p.get('req') or {}).get('prompt')}] if j.get('kind') == 'message' else [])
            chat = self._chat_of(j.get('kind'), j.get('machine'), p)
            for x in said:
                if x.get('id') == mid:
                    if chat[0] != name and not x.get('personal'):
                        continue
                    if (chat[0] == name and chat[1] != sid and chat != was and [name, sid] not in (p.get('was') or [])) or x.get('text') != text:
                        raise HttpError(409, 'That message id was used for another message.')
                    if (j.get('state') == 'error' and (p.get('req') or {}).get('verb') == 'say'
                            and not (x.get('personal') or j.get('maybe_sent') or j.get('unclear'))):
                        continue  # asked again: its computer knows the id, and takes it only if it didn't then
                    return {'ok': True, 'job': jid, 'machine': 'server'}

    def interrupt(self, body, origin, peer, host=''):
        """POST /api/interrupt {machine, sid, when?, device?}: stops what Claude is doing now. An open prompt is
        answered with a no that ends the turn; otherwise the running copy is stopped, and a message resumes it."""
        name, sid = self._answerable(body, control='interrupt')
        when = body.get('when')
        req = {'verb': 'interrupt', 'sid': sid, 'by': self._who(body, origin, peer)}
        if when == 'voice':  # Older servers reject this value before calling an unguarded helper.
            if 'voice_interrupt' not in ((self.fleet.state.get(name) or {}).get('features') or []):
                raise HttpError(409, 'Use the chat to stop work on this computer.')
            _, chat = self._session(name, sid, look=True)
            if chat.get('status') != 'busy' or chat.get('ask') or chat.get('asks') or chat.get('waiting'):
                raise HttpError(409, 'Check the chat before stopping work.')
            req['voice'] = True
            when = None  # Keep the ordinary checks for commands and subagents.
        elif when not in (None, 'now'):
            raise HttpError(400, 'when is "now", "voice" or left out')
        r = self._call(name, req)
        if r.get('how') != 'stop':
            self._poll_soon(name, 0.3)
            return r
        if when is None:  # the reply is what the user wants ended; anything else it would cut off is asked about
            b = self.busy(name, sid)
            if b['subagents'] or b['commands'] or b['pending'] or b.get('unknown'):
                return {'ok': False, 'need': 'busy', 'busy': b, 'error': f"{b['summary']} Stopping the chat stops them too.".strip()}
        return dict(self.post('/api/action', {'machine': name, 'sid': sid, 'verb': 'stop', 'when': 'now'}, host=host), how='stop')

    EDIT_FLAGS = {'perm': '--permission-mode', 'agent': '--agent', 'dirs': '--add-dir', 'chrome': '--chrome',
                  'fast': '--fast-mode', 'style': '--output-style'}

    def _runs_with(self, s, keys=(), remove=()):
        """(flags, model, effort) a chat would be relaunched with if nothing but `keys` changed, and those left out."""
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
        # a pinned model stays pinned
        return flags, flags_mod.launch_model(s), now.get('effort')

    def relaunch_edit(self, body, message=None, queue=None, track=True, *, origin='web', ua=''):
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
        _, s = self._session(name, sid, look=True)
        if s.get('agent') in fleet_mod.ACP:
            if keys - {'model', 'effort'}:
                raise HttpError(400, f"Only the model and the effort of a chat with {fleet_mod.ACP[s['agent']]['name']} can be changed.")
            return self._acp_switch(name, sid, *((vals.get(k) or [None])[0] for k in ('model', 'effort')), when=body.get('when'))
        if s.get('agent') == 'codex' and keys - {'model', 'effort'}:
            self._by_person(origin)
            if self._non_person_sender(body, origin, ua):
                raise HttpError(403, 'Only a person can change approvals in the Switchboard app.')
            self._check_chat_action(name, sid, 'relaunch')
            features = self.fleet.state[name].get('features') or []
            if 'codex_restart_approval' not in features or 'relaunch' not in features:
                raise HttpError(409, 'Update Switchboard on the chat computer to change Codex approvals.')
            approval = {'default': 'on-request', 'dontAsk': 'never', 'auto': 'auto'}.get((vals.get('perm') or [''])[0])
            if keys != {'perm'} or remove or not approval or body.get('when') not in (None, 'idle', 'ask') or message or queue:
                raise HttpError(400, 'Change Codex approvals separately, after the current reply.')
            if s.get('kind') == 'interactive':
                raise HttpError(409, 'Use /permissions in the open Codex terminal.')
            if s.get('status') == 'waiting' or self.busy(name, sid).get('status') == 'waiting':
                raise HttpError(409, 'Answer the current question in the Codex terminal first.')
            req = {'verb': 'resume', 'sid': sid, 'relaunch': True, 'codex': {'approval': approval}}
            if s.get('status') in ('busy', 'idle') and 'wait_awake' in features:
                req['wait_awake'] = True
            return self._submit('relaunch', name, {'req': req, 'wait_idle': True}, self._title(name, sid))
        flags, *current = self._runs_with(s, keys, remove)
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
        current = dict(zip(('model', 'effort'), current))
        pick = lambda k: None if k in remove else (vals[k][0] or None) if k in vals else current.get(k)
        out = {'machine': name, 'sid': sid, 'flags': flags, 'model': pick('model'), 'effort': pick('effort'),
               'when': body.get('when') or 'idle', 'dirs': [d for d in vals.get('dirs') or [] if d.strip()]}
        if 'dirs' in remove:
            out['no_dirs'] = True
        if 'computer' in keys:  # on or off for its folder; untouched, the folder keeps what it has
            out['computer'] = 'computer' not in remove and vals.get('computer', [''])[0].lower() not in ('', 'off', 'false', '0')
        return self.relaunch(out, message, keys, queue, track=track)

    # ---- switching a chat to any model (#628)
    def handover(self, body, origin, peer):
        """POST /api/handover {machine, sid, agent, account?, model?, effort?, say?, note?, when?, trust?, preview?}.
        The same agent and account: a relaunch with the new model, and the chat keeps everything it knows. Any other:
        a new chat takes over in the same folder (agent/sb.py handover_start), with the old chat as a file it can
        read, a note, and what the person typed. preview answers what that would be, and starts nothing."""
        name, sid, when = self._machine(body), body.get('sid'), body.get('when')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise HttpError(400, 'bad session id')
        for k, most in (('agent', 20), ('account', 64), ('model', 200), ('effort', 40), ('say', HANDOVER_SAY), ('note', HANDOVER_NOTE)):
            if not isinstance(body.get(k), (str, type(None))):
                raise HttpError(400, f'{k} must be text')
            if len(body.get(k) or '') > most:
                raise HttpError(400, f'{k} can have up to {most:,} characters.')
        if when not in (None, 'idle', 'now', 'once'):
            raise HttpError(400, 'when is "idle", "now" or "once"')
        mode = body.get('mode')
        if mode is not None and mode not in MOVE_MODES:
            raise HttpError(400, 'mode is "summary" or "whole"')
        agent, model, effort, say = body.get('agent') or 'claude', body.get('model') or None, body.get('effort') or None, body.get('say') or ''
        if agent not in ('claude', 'codex', *fleet_mod.ACP):
            raise HttpError(400, fleet_mod.AGENTS_ARE)
        self.sure_of(name, 'whether a chat can be switched there')
        feats = (self.fleet.state.get(name) or {}).get('features') or []
        if 'handover' not in feats:
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to switch its chats to another model.')
        if mode == 'whole' and body.get('preview') is not True and 'move_whole' not in feats:
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to send the whole chat.')
        _, s = self._session(name, sid, look=True)
        was, mine = s.get('agent') or 'claude', s.get('account') or fleet_mod.ACCOUNT_DEFAULT
        acct = body.get('account') or None
        if agent in fleet_mod.ACP:
            self._acp_starts(name, agent)
            if acct not in (None, agent):
                raise HttpError(400, f'This account belongs to another agent. Choose an account for {AGENT_LABELS.get(agent, agent)}.')
            acct = None
        elif acct:
            acct = self.feat.account_arg(acct)
            if acct not in self.fleet.accounts_of(name):
                raise HttpError(400, f"This account isn't available on {self._label(name)}. Choose another account or add it there.")
            if (self._account_agent(name, acct) or 'claude') != agent:
                raise HttpError(400, f'This account belongs to another agent. Choose an account for {AGENT_LABELS.get(agent, agent)}.')
        same = agent == was and (acct is None or acct == mine)
        if not same:
            self._check_start_action(name, agent)
        if body.get('same_only') is True and not same:
            raise HttpError(409, 'The chat changed. Open it again before switching models.')
        if when == 'once' and not same:
            raise HttpError(400, 'Switching to another agent or account starts a new chat. Choose now or after the reply.')
        opts = {}
        if agent in fleet_mod.ACP:  # (the effort alone is for the model the chat has)
            opts = self._acp_pick(name, agent, model or (same and effort and (s.get('flags') or {}).get('model')) or None, effort)
        elif agent == 'codex':
            snap = [m for m in self.fleet.snapshot()['machines'] if m['name'] == name]
            a = acct or (mine if same else None)
            if a and model and effort:
                row = next((r for r in models_mod.codex_view(snap, a)['models'] if r['id'] == model), None)
                if row and row.get('efforts') and effort not in row['efforts']:
                    raise HttpError(400, 'That effort is not available for this Codex model.')
            try:
                opts = flags_mod.parse_codex({'effort': effort}, model, models_mod.account_ids(snap, a) if a else models_mod.codex_ids(snap),
                                             models_mod.account_efforts(snap, a) if a else models_mod.account_efforts(snap, agent='codex'))
            except flags_mod.FlagError as e:
                raise HttpError(400, str(e))
        elif not self.model_ok(model, acct or (mine if same else None)) or not self.effort_ok(effort):
            raise HttpError(400, "The selected model or effort isn't available. Reload the model list and choose again.")
        if model and agent not in fleet_mod.ACP:
            self.feat.subs.fits(name, {'account': acct or (mine if same else None), 'model': model})
        ask = {'verb': 'handover', 'sid': sid, 'agent': agent, **({'account': acct} if acct else {}), **({'same': True} if same else {}),
               **({'trust': True} if body.get('trust') is True else {}), **({'mode': mode} if mode else {}),
               **(opts if agent in fleet_mod.ACP else {})}
        if body.get('preview') is True:
            r = self._call(name, dict(ask, preview=True), timeout=90)
            out = {'ok': True, **{k: r.get(k) for k in ('note', 'messages', 'tokens_guess', 'carries', 'lost')}}
            if not same:
                snap = self.fleet.snapshot()['machines']
                ctx_limit = models_mod.context_limit(agent, model, acct or (mine if same else None), snap)
                note_text = r.get('note') or ''
                sum_tok = r.get('summary_tokens') if isinstance(r.get('summary_tokens'), (int, float)) else max(1, len(note_text) // 4)
                whole_tok = r.get('whole_tokens') if isinstance(r.get('whole_tokens'), (int, float)) else int(r.get('tokens_guess') or 0)
                whole_reason = None
                if 'move_whole' not in feats:
                    whole_reason = f'Update Switchboard on {self._label(name)} to send the whole chat.'
                elif (r.get('messages') or 0) <= 0:
                    whole_reason = 'This chat has no messages yet.'
                target_label = model or MOVE_AGENT_NAMES.get(agent, 'the new model')
                choices, rec = _move_choices(sum_tok, whole_tok, ctx_limit, delivery='full_text',
                                             whole_reason=whole_reason, model_label=target_label)
                out.update(context_limit=ctx_limit, recommended=rec, choices=choices, uncommitted=int(r.get('uncommitted') or 0))
            return out
        self.need_jobs()
        if when == 'now' and origin == 'chat' and s.get('status') == 'waiting':
            raise HttpError(409, 'This chat is asking something. Answer it first.')
        if same:
            return self._other_model(name, sid, was, model, effort, say, when, self._who(body, origin, peer))
        if s.get('status') == 'waiting' and when != 'now':
            err = 'The chat is waiting for an answer. Answer it before switching, or stop the current reply and switch now.'
            return {'ok': False, 'need': 'busy', 'busy': dict(self.busy(name, sid), live=True), 'error': err}
        req = {'verb': 'start', 'agent': agent, 'sid': sid, 'prompt': say, 'origin': origin,
               'handover': {'sid': sid, **({'note': body['note']} if body.get('note') is not None else {}),
                            **({'mode': mode} if mode else {}), **({'cut': True} if when == 'now' else {})},
               **{k: ask[k] for k in ('account', 'trust') if k in ask}}
        title = self._title(name, sid)
        if title:
            req['topic'] = title
        if agent == 'codex':
            req.update({'codex': opts} if opts else {})
        elif agent in fleet_mod.ACP:
            req.update(opts)
        else:
            req.update({k: v for k, v in (('model', model), ('effort', effort)) if v})
        plan = {'req': req, 'wait_idle': when == 'idle'}
        with self.jobs_lock:
            for jid, j in self.jobs.items():
                if j.get('kind') != 'handover' or j.get('machine') != name or self._handed(j['plan']) != self._handed(plan):
                    continue
                if j.get('state') == 'done' and self.clock() - (j.get('finished') or 0) < HANDOVER_AGAIN:
                    return {'ok': True, 'job': jid, 'machine': 'server'}
                if j.get('state') == 'error' and j.get('unclear') and j.get('want'):
                    plan['want'] = j['want']  # nobody knows if that one started: its computer does, by this id
        if not self._switching(name, sid):  # (asked again, it is the same job)
            self._call(name, ask, timeout=60)  # everything that can say no does so before the old chat is touched
            need = self.busy_need(name, sid, when, BUSY_THEN['handover'], lasting_ok=True)
            if need:
                return need
        return self._submit('handover', name, plan, title)

    def _switching(self, name, sid):
        with self.jobs_lock:
            return any(j.get('kind') == 'handover' and j.get('state') not in ('done', 'error') and not j.get('cancel')
                       and self._chat_of('handover', j.get('machine'), j.get('plan')) == (name, sid) for j in self.jobs.values())

    @staticmethod
    def _handed(plan):
        """What a switch was asked to do, to tell the same one asked twice from another one."""
        r = (plan or {}).get('req') or {}
        h = r.get('handover') or {}
        return [r.get(k) for k in ('sid', 'agent', 'account', 'model', 'effort', 'codex', 'prompt')] + [h.get('note'), h.get('mode')]

    @staticmethod
    def _continued(plan):
        """What a cross-computer move was asked to do, to tell the same one asked twice from another one."""
        p = plan or {}
        return ([p.get(k) for k in ('src', 'sid', 'dst', 'folder', 'account', 'src_agent', 'dst_agent', 'model', 'mode')]
                + [bool(p.get('carry_work')), p.get('allow_ignored') or []])

    def _chat_agent(self, machine, sid):
        s = next((x for x in (self.fleet.state.get(machine) or {}).get('sessions') or [] if x.get('sid') == sid), None)
        return (s or {}).get('agent') or 'claude'

    def continue_chat(self, body, by='you'):
        """POST /api/continue {machine, sid, to, folder?, create?, account?, model?, agent?, mode?, when?, trust?, preview?, request_id?}.
        Moves a chat to another computer as either a summary or the whole chat (native session file for the same agent
        when possible, else full conversation text). preview returns both choices with context estimates and starts nothing."""
        src, dst = self._machine(body.get('machine')), self._machine(body.get('to'))
        sid = body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise HttpError(400, 'bad session id')
        mode = body.get('mode')
        if mode is not None and mode not in MOVE_MODES:
            raise HttpError(400, 'mode is "summary" or "whole"')
        rid = body.get('request_id')
        if rid is not None and (not isinstance(rid, str) or not re.fullmatch(r'[A-Za-z0-9_-]{8,64}', rid)):
            raise HttpError(400, 'bad request_id')
        src_agent = self._chat_agent(src, sid)
        dst_agent = body.get('agent') or src_agent
        if dst_agent not in ('claude', 'codex', *fleet_mod.ACP):
            raise HttpError(400, fleet_mod.AGENTS_ARE)
        src_st, dst_st = self.fleet.state.get(src) or {}, self.fleet.state.get(dst) or {}
        src_feats, dst_feats = src_st.get('features') or [], dst_st.get('features') or []
        model = body.get('model') or None
        if model is not None and not isinstance(model, str):
            raise HttpError(400, 'model must be text')
        try:
            allow_ignored = workspace_mod._clean_allow_ignored(body.get('allow_ignored'))
        except ValueError as e:
            raise HttpError(400, str(e)) from e
        carry_work = body.get('carry_work') is True
        folder = body.get('folder') or ''
        if not isinstance(folder, str):
            raise HttpError(400, 'folder must be text')
        if body.get('preview') is True:
            return self._continue_preview(src, dst, sid, src_agent, dst_agent, model, body.get('account'),
                                          folder=folder, create=bool(body.get('create')), allow_ignored=allow_ignored or [])
        if mode == 'whole':
            if 'move_whole' not in src_feats:
                raise HttpError(409, f'Update Switchboard on {self._label(src)} to send the whole chat.')
            if 'move_whole' not in dst_feats:
                raise HttpError(409, f'Update Switchboard on {self._label(dst)} to send the whole chat.')
        if src_agent != 'claude' or dst_agent != 'claude':
            if 'move_whole' not in src_feats:
                raise HttpError(409, f'Update Switchboard on {self._label(src)} to move {MOVE_AGENT_NAMES.get(src_agent, src_agent)} chats.')
            if 'move_whole' not in dst_feats:
                raise HttpError(409, f'Update Switchboard on {self._label(dst)} to move {MOVE_AGENT_NAMES.get(dst_agent, dst_agent)} chats.')
        if dst_agent == 'claude':
            if not self.model_ok(model, body.get('account') if isinstance(body.get('account'), str) else self._chat_account(src, sid)):
                raise HttpError(400, 'This choice is unavailable. Choose another model.')
        # the chat keeps its account where it goes: the one asked for, else its own. Never another by itself.
        if body.get('account'):
            acct = self.feat.account_arg(body['account'])
        elif dst_agent == src_agent:
            acct = self._chat_account(src, sid)
        else:
            acct = None if dst_agent == 'codex' else fleet_mod.ACCOUNT_DEFAULT
        if dst_agent == 'codex' and acct == fleet_mod.ACCOUNT_DEFAULT and not body.get('account'):
            acct = None
        if acct and dst_agent not in fleet_mod.ACP and acct != fleet_mod.ACCOUNT_DEFAULT and acct not in self.fleet.accounts_of(dst):
            raise HttpError(400, f'{self._label(dst)} does not have this chat\'s account. Add it there first.')
        if carry_work and not folder and hasattr(self.feat, 'workspace'):
            folder = self.feat.workspace._resolve_dst_folder(src, dst, sid, folder)
        # Desktop retries carry the same dialog id. Bind that answer to the exact question.
        need = self.busy_need(src, sid, body.get('when'), BUSY_THEN['continue'])
        if need:
            return need
        choice = (src, sid, dst, dst_agent, folder, acct)
        with self.jobs_lock:
            asked = self._move_asks.pop(rid, None) if rid else None
        tf = body.get('trust_for')
        bound = isinstance(tf, dict) and (acct is not None or dst_agent == 'codex' and 'account' in tf) and all(tf.get(k) == v for k, v in (
            ('agent', dst_agent), ('folder', folder), ('account', acct), ('to', dst)))
        trust = body.get('trust') is True and (bound or bool(asked and asked[0] == choice))
        if trust and asked and asked[0] == choice:
            acct = asked[1]
        title = self._title(src, sid)
        if not body.get('create'):
            try:
                acct = self.check_folder(dst, folder, trust, agent=dst_agent, account=acct) or acct
            except HttpError as e:
                if e.extra.get('need') == 'trust':
                    e.extra['to'] = dst
                    e.extra.setdefault('account', acct)
                    if rid:
                        with self.jobs_lock:
                            if len(self._move_asks) >= 256:
                                self._move_asks.pop(next(iter(self._move_asks)))
                            self._move_asks[rid] = (choice, e.extra.get('account') or acct)
                raise
        was = next((s.get('folder') for s in (src_st.get('sessions') or []) if s.get('sid') == sid), None)
        plan = {'src': src, 'sid': sid, 'dst': dst, 'folder': folder, 'src_folder': was,
                'account': acct, 'create': bool(body.get('create')), 'model': model, 'topic': title,
                'trust': trust, 'wait_idle': body.get('when') == 'idle',
                'carry_work': carry_work, 'allow_ignored': allow_ignored,
                'mode': mode or 'summary', 'src_agent': src_agent, 'dst_agent': dst_agent, 'by': by,
                **({'request_id': rid} if rid else {})}
        plan['want'] = os.urandom(6).hex()
        return self._submit('continue', dst, plan, title)

    def _continue_preview(self, src, dst, sid, src_agent, dst_agent, model, account, folder='', create=False, allow_ignored=None):
        """What moving this chat to `dst` would send, with both choices ('summary' and 'whole'). Starts nothing."""
        src_st, dst_st = self.fleet.state.get(src) or {}, self.fleet.state.get(dst) or {}
        src_feats, dst_feats = src_st.get('features') or [], dst_st.get('features') or []
        src_label, dst_label = self._label(src), self._label(dst)
        snap = self.fleet.snapshot()['machines']
        sess_row = next((s for s in (src_st.get('sessions') or []) if s.get('sid') == sid), None) or {}
        eff_model = model or (sess_row.get('model') if dst_agent == src_agent else None)
        eff_acct = account or (sess_row.get('account') if dst_agent == src_agent else None)
        ctx_limit = models_mod.context_limit(dst_agent, eff_model, eff_acct, snap)
        model_label = eff_model or MOVE_AGENT_NAMES.get(dst_agent, 'the new model')
        src_off = src_st.get('online') is False
        dst_off = dst_st.get('online') is False
        summary_reason, whole_reason, native_ok, native_note = None, None, False, ''
        messages, sum_tok, whole_tok, uncommitted = 0, 800, 0, 0
        if src_off:
            msg = f'{src_label} is offline right now.'
            summary_reason = whole_reason = msg
        elif 'move_whole' in src_feats:
            try:
                r = self._call(src, {'verb': 'move_preview', 'sid': sid, 'to_agent': dst_agent}, timeout=60)
                messages = int(r.get('messages') or 0)
                sum_tok = int(r.get('summary_tokens') or 0)
                whole_tok = int(r.get('whole_tokens') or 0)
                uncommitted = int(r.get('uncommitted') or 0)
                native_ok = bool(r.get('native_ok')) and dst_agent == src_agent and (
                    dst_agent != 'claude' or (eff_acct in (None, 'default') and sess_row.get('account') in (None, 'default')))
                if r.get('unreadable'):
                    summary_reason = whole_reason = r['unreadable']
                elif messages <= 0:
                    whole_reason = 'This chat has no messages yet.'
                elif dst_agent == src_agent and not native_ok and r.get('native_reason'):
                    if dst_agent in fleet_mod.ACP:
                        native_note = f"{MOVE_AGENT_NAMES.get(dst_agent, dst_agent)} keeps its own session files locally"
                    else:
                        native_note = 'full conversation text'
            except HttpError as e:
                summary_reason = whole_reason = str(e)
        else:
            whole_reason = f'Update Switchboard on {src_label} to send the whole chat.'
            if src_agent != 'claude' or dst_agent != 'claude':
                summary_reason = f'Update Switchboard on {src_label} to move {MOVE_AGENT_NAMES.get(src_agent, src_agent)} chats.'
        if dst_off:
            msg = f'{dst_label} is offline right now.'
            summary_reason = msg if not src_off else summary_reason
            whole_reason = msg if not src_off else whole_reason
        elif 'move_whole' not in dst_feats:
            whole_reason = whole_reason or f'Update Switchboard on {dst_label} to send the whole chat.'
            if src_agent != 'claude' or dst_agent != 'claude':
                summary_reason = summary_reason or f'Update Switchboard on {dst_label} to move {MOVE_AGENT_NAMES.get(dst_agent, dst_agent)} chats.'
        elif dst_agent == 'codex' and self._os(dst) == 'windows' and 'codex_windows' not in dst_feats:
            msg = f'Update Switchboard on {dst_label} to run Codex chats there.'
            summary_reason = summary_reason or msg
            whole_reason = whole_reason or msg
        elif dst_agent in fleet_mod.ACP and not self.prefs().get(dst_agent):
            msg = f'{MOVE_AGENT_NAMES.get(dst_agent, dst_agent)} is turned off in Switchboard.'
            summary_reason = summary_reason or msg
            whole_reason = whole_reason or msg
        delivery = 'native_file' if native_ok else 'full_text'
        choices, rec = _move_choices(sum_tok, whole_tok, ctx_limit, delivery=delivery,
                                     whole_reason=whole_reason, summary_reason=summary_reason,
                                     model_label=model_label, native_note=native_note)
        carries = [f"The chat's own file (continues as the same conversation on {dst_label})" if native_ok else
                   f'The chat history or summary you pick, started on {dst_label}',
                   'Model, effort, and compatible settings']
        lost = [f"{uncommitted} uncommitted file{'s' if uncommitted != 1 else ''} on {src_label} (commit or copy them if {dst_label} needs them)"
                if uncommitted > 0 else f'Local files stay on {src_label}',
                'Any git worktree stays on the original computer']
        work = None
        if hasattr(self, 'feat') and hasattr(self.feat, 'workspace'):
            try:
                work = self.feat.workspace.preview_continue({
                    'machine': src, 'to': dst, 'sid': sid, 'folder': folder,
                    'create': create, 'allow_ignored': allow_ignored or [],
                })
            except Exception:
                work = None
        return {'ok': True, 'agent': src_agent, 'to_agent': dst_agent, 'messages': messages,
                'tokens_guess': whole_tok, 'context_limit': ctx_limit, 'recommended': rec,
                'choices': choices, 'carries': carries, 'lost': lost,
                'uncommitted': uncommitted, 'native_file': native_ok,
                **({'work': work} if work is not None else {})}

    def _other_model(self, name, sid, agent, model, effort, say, when, by, track=True):
        """The same chat goes on with another model: its real transcript stays, and nothing is summarized."""
        if agent in fleet_mod.ACP:
            return self._acp_switch(name, sid, model, effort, say, when, by)
        self._check_chat_action(name, sid, 'model_once' if when == 'once' else 'relaunch')
        if not model and not effort:
            raise HttpError(400, 'Choose a different model or effort level before switching.')
        if when != 'now':
            _, s = self._session(name, sid, look=True)
            if s.get('status') == 'waiting' or self.busy(name, sid).get('status') == 'waiting':
                raise HttpError(409, 'This chat is asking something. Answer it first.')
        once = when == 'once'
        eff_when = 'idle' if once else when
        need = self.busy_need(name, sid, eff_when, BUSY_THEN['handover'])
        if need:
            return need
        said = {'text': say, 'id': None, 'by': by} if say.strip() else None
        c = {k: v for k, v in (('model', model), ('effort', effort)) if v}
        if agent != 'codex':
            return self.relaunch_edit({'machine': name, 'sid': sid, 'flags': {k: [v] for k, v in c.items()}, 'when': when or 'idle'}, said, track=track)
        _, s = self._session(name, sid, look=True)
        from_model = s.get('model') or (s.get('flags') or {}).get('model')
        from_effort = (s.get('flags') or {}).get('effort')
        plan = {'req': dict(c, verb='resume', sid=sid, relaunch=True), 'wait_idle': eff_when != 'now', 'changes': [c]}
        if eff_when == 'now':
            plan['now'] = True
        if said:
            plan['req'].update(message=True, prompt=say, cut=eff_when == 'now')
            plan['said'] = [said]
        r = self._submit('message' if said else 'relaunch', name, plan, self._title(name, sid))
        if track:
            self.feat.switches.begin(name, sid, 'codex', from_model, from_effort, model, effort, once=once, job=r.get('job'), had_message=bool(said))
        return r

    def _handed_over(self, j, name, res):
        """The new chat is there. The old one is stopped if nothing runs in it, so it can't start work beside the new
        one by itself. It stays on the list and can be resumed. When it stays open, the job's note says so."""
        sid, say = j['plan']['req']['sid'], ''
        try:
            b = self.busy(name, sid)
            if b.get('status') == 'stopped':
                pass  # by the switch, or before it. Its files can look busy (live) for minutes after a reply was cut off
            elif b['live'] or b.get('status') == 'waiting':
                say = 'The original chat still has work running. It may continue when that work finishes. Stop it if you no longer need it.'
            else:
                self._call(name, {'verb': 'stop', 'sid': sid}, timeout=60)
        except Exception as e:
            log(f'the old chat of a switch was left open: {e}')
            say = "Switchboard couldn't stop the original chat. Check it before continuing in the new chat. Both may change the same files."
        had = res.get('note') if isinstance(res.get('note'), str) else ''
        return dict(res, note=had or say) if had or say else res  # (one from its computer says more: it is open in a terminal)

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
            # the chat's own status, when its machine says (idle, waiting, stopped): a chat stopped at a prompt isn't live
            out.update({k: r[k] for k in ('status', 'state') if isinstance(r.get(k), str)})
            return dict(out, live=r['live'], replying=bool(r.get('replying')), summary=str(r.get('summary') or ''))
        if asked or (self.fleet.state.get(name) or {}).get('agents_ok') is False:  # or its list says nothing of what runs
            return {'live': True, 'unknown': True, 'subagents': [], 'commands': [], 'replying': False, 'pending': [],
                    'summary': f"{self._label(name)} didn't answer, so its subagents or commands may still be running."}
        try:
            _, s = self._session(name, sid)
        except HttpError:
            s = {}  # its computer answered and has no such chat on its list: a closed one, nothing runs there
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
            for a in fleet_mod.ACP.values():
                if b['summary'].startswith(a['name']):
                    then = then.replace('Claude', a['name'])
        return {'ok': False, 'need': 'busy', 'busy': b, 'error': f"{b['summary']} {then}".strip()}

    def _waiting_busy(self, name, sid, jid, ended, was):
        # One question per chat per interval. A reply ending starts a fresh round.
        key = (name, sid, ended, was)
        with self.jobs_lock:
            now = self.clock()
            slow = WAIT_CHECKS * self.poll_every
            interval = self.poll_every if now < (self.jobs.get(jid, {}).get('check_soon') or 0) else slow
            for k, (at, future) in list(self._busy_checks.items()):
                if future.done() and not 0 <= now - at < slow:
                    del self._busy_checks[k]
            previous = self._busy_checks.get(key)
            if previous and (not previous[1].done() or 0 <= now - previous[0] < interval):
                pending = previous[1]
            else:
                pending = None
                check = Future()
                self._busy_checks[key] = (now, check)
        if pending is not None:
            result = pending.result()
            # Never let a follower proceed on a leader's all-clear or stale unknown answer.
            if not result['live'] or result.get('unknown') or self._only_commands(result):
                return self.busy(name, sid)
            return result
        try:
            result = self.busy(name, sid)
        except BaseException as exc:
            with self.jobs_lock:
                if self._busy_checks.get(key) == (now, check):
                    del self._busy_checks[key]
            check.set_exception(exc)
            raise
        # Never cache an all-clear or an unknown/unreachable answer for later checks.
        if not result['live'] or result.get('unknown') or self._only_commands(result):
            with self.jobs_lock:
                if self._busy_checks.get(key) == (now, check):
                    del self._busy_checks[key]
        check.set_result(result)
        return result

    def _message_hold(self, name, sid):
        machine = self.fleet.state.get(name) or {}
        if not machine.get('online'):
            return 'Waiting for the computer to come online.'
        row = next((s for s in machine.get('sessions') or [] if s.get('sid') == sid), {})
        with self.overlay_lock:
            overlay = self.overlay.get((name, sid)) or {}
            if (overlay.get('status') == 'waiting' and self.clock() - overlay['at'] <= OVERLAY_FOR
                    and overlay['at'] >= (machine.get('asked') or 0)):
                return 'Waiting for you to answer the question.'
        if row.get('status') == 'waiting' or any(row.get(k) for k in ('ask', 'asks', 'waiting')):
            return 'Waiting for you to answer the question.'
        features = machine.get('features') or []
        if 'wait_awake' not in features or (row.get('agent') in fleet_mod.ACP and 'acp_wait_awake' not in features):
            return 'Waiting for a helper update so the message cannot wake the chat.'
        if not row or machine.get('agents_ok') is False:
            return 'Waiting for a complete chat list from this computer.'
        if row.get('status') in (None, 'stopped'):
            return 'Waiting for you to start this chat. This message won’t wake it.'
        if row.get('kind') == 'interactive':
            return 'Waiting for you to close the chat in its terminal.'
        if row.get('status') != 'idle' or row.get('working') or row.get('unsent') or row.get('state') in ('blocked', 'running'):
            return 'Waiting for the chat to be awake and idle.'
        return None

    def _idle_send(self, name):
        return 'idle_send' in ((self.fleet.state.get(name) or {}).get('features') or [])

    def _menu_left(self, jid, name, sid, b):
        """Whether a list a person left open (/model, or the commands that still run) has been in the way for a minute, in a Claude chat
        that isn't replying and asks nothing we know of. The helper closes such a list, never a question. Not again for ten minutes."""
        row = next((r for r in (self.fleet.state.get(name) or {}).get('sessions') or [] if r.get('sid') == sid), {})
        with self.jobs_lock:
            job = self.jobs[jid]
            listed = b['live'] and not b.get('replying') and not b.get('subagents') and job.get('attach_why') == 'menu'
            if not ('waiting' in (b.get('status'), row.get('status')) or listed) or row.get('asks') or (row.get('agent') or 'claude') != 'claude':
                job.pop('menu_from', None)
                return False
            now = self.clock()
            if now - job.setdefault('menu_from', now) < BOX_PATIENCE:
                return False
            job.update(menu_from=now + 540, attach_at=now)
            return True

    def _send_during_turn(self, jid, name, sid, menu=False):
        machine = self.fleet.state.get(name) or {}
        row = next((r for r in machine.get('sessions') or [] if r.get('sid') == sid), {})
        need = {'claude': 'busy_send', 'codex': 'codex_send'}.get(row.get('agent') or 'claude')
        if (need not in (machine.get('features') or []) or not machine.get('online') or row.get('kind') != 'background'
                or row.get('asks') or not menu and (row.get('waiting') or row.get('status') == 'waiting')):
            return False
        with self.overlay_lock:
            latest = self.overlay.get((name, sid)) or {}
            if (not menu and latest.get('status') == 'waiting' and self.clock() - latest['at'] <= OVERLAY_FOR
                    and latest['at'] >= (machine.get('asked') or 0)):
                return False
        with self.jobs_lock:
            job = self.jobs[jid]
            plan = job['plan']
            turns = plan.get('said') or []
            if (job['kind'] != 'message' or job.get('cancel') or job.get('started') or job.get('go')
                    or plan.get('changes') or plan.get('tried_attach') or len(turns) != 1
                    or not turns[0].get('busy_send') or turns[0].get('answer_first')
                    or self.clock() < (job.get('attach_at') or 0)):
                return False
        self.feat.subs.still(name, plan)  # one from a chat: it may have waited since it was allowed
        with self.jobs_lock:
            if job.get('cancel') or job.get('go'):
                return False
            # Own the attempt before leaving the lock. Restart must not resume an uncertain paste.
            job.update(started=True, out=self.clock())
            plan['tried_attach'] = True
            if not self._jobs_save():
                job.update(started=False, out=None)
                plan.pop('tried_attach', None)
                return False
            req = dict(verb='busy_send', sid=sid, text=turns[0]['text'])
            if turns[0].get('voice'):
                req['voice_mid'] = turns[0]['id']
            if plan['req'].get('still') is not None:
                req['still'] = plan['req']['still']
            if menu or job.get('attach_close'):
                req['close_menu'] = True
        why = None
        try:
            result = self._call(name, req)
            outcome, why = result.get('delivery'), result.get('why')
        except HttpError as e:
            if carryon_mod.WENT_ON in str(e):
                raise
            outcome = 'unclear' if e.maybe_delivered or '(timed out)' in str(e) else 'later'
        if outcome == 'sent':
            return True
        if outcome not in ('queue', 'later'):
            error = HttpError(502, 'Delivery is unconfirmed. Check the chat before sending it again.')
            error.maybe_delivered = True
            raise error
        # The helper never pressed Enter. Keep the same job, position and message id.
        # Older helpers also said queue for a temporary refusal. A menu or shell
        # command, however, must never be submitted with the terminal's Enter key.
        first = re.match(r'[\s\u200b-\u200f\u2060\ufe00-\ufe0f\ufeff]*(\S*)', req['text'])[1]
        menu = first.startswith('!') or (first.startswith('/') and '/' not in first[1:])
        if outcome == 'later' or not menu:
            with self.jobs_lock:
                job['plan'].pop('tried_attach', None)
                job['attach_tries'] = tries = job.get('attach_tries', 0) + 1
                job['attach_at'] = self.clock() + ATTACH_AGAIN[min(tries, len(ATTACH_AGAIN)) - 1]
                job['attach_why'] = why = why if isinstance(why, str) else None
                over = why not in BOX_KEEPS and self.clock() - job.setdefault('attach_from', self.clock()) >= BOX_PATIENCE
                if over and why == 'menu' and not job.get('attach_close'):  # a menu left open: closing it is less than a restart
                    over, job['attach_close'], job['attach_at'] = False, True, self.clock() + 1
                job['attach_over'] = over or need == 'codex_send' and outcome == 'queue'  # it doesn't run there: it starts with the message
        self._set(jid, started=False, out=None)
        return False

    def _box_wait(self, jid, name, sid, b):
        """Whether an idle, running chat whose box refused a message is still to be waited for. A restart also delivers it, but
        throws away what a person typed there."""
        job, m = self.jobs.get(jid, {}), self.fleet.state.get(name) or {}
        plan = job.get('plan') or {}
        row = next((r for r in m.get('sessions') or [] if r.get('sid') == sid), {})
        resting = ('idle', 'starting') if row.get('agent') == 'codex' else ('idle',)
        return bool(b.get('status') in resting and job.get('kind') == 'message' and job.get('attach_at') and not job.get('attach_over')
                    and not plan.get('tried_attach') and not plan.get('changes') and len(plan.get('said') or ()) == 1
                    and row.get('kind') == 'background' and m.get('online') and self._idle_send(name))

    def _wait_idle(self, jid, name, sid, lasting_ok=False):
        """Waits until nothing in the chat would be cut off: no reply, subagent, background command or undelivered
        result. A reply alone is waited on for 15 minutes; subagents and commands for 4 hours. While the machine
        cannot be asked, it keeps waiting (a failed check is never "nothing is running"), for 15 minutes at most.

        lasting_ok (Start fresh, which stops nothing that is still working): a background command that stays up is
        not waited for. It goes ahead when the machine says that is all there is (busy's `lasting`), or when
        commands alone have been all there is for LASTING_WAIT. Before, a chat that had left a dev server running
        waited the whole 4 hours and then failed, while the app showed a step that had not begun.

        Ordinary personal sends also survive a long disconnection. The job's note says why it waits. A second request for
        the same thing that says "now" ends the wait at once (_submit sets `go`). How long it has waited is kept in
        the job (wait_from, wait_cmds), so a restart of the server does not start the wait over (_take_jobs)."""
        begun = self.clock()
        only_reply, blind = True, None  # blind: since when the machine has not said what is running
        cmds = self.jobs.get(jid, {}).get('wait_cmds')  # since when commands have been all that runs
        while True:
            asked, ended, was = self.clock(), self._ended.get((name, sid)), self._row_status(name, sid)
            start = self.jobs.get(jid, {}).get('wait_from')
            if start is None:
                start = begun
            if self.jobs.get(jid, {}).get('cancel'):  # first: a called-off job never goes ahead
                raise HttpError(409, 'Cancelled. Nothing was changed.')
            guarded = (self.jobs.get(jid, {}).get('plan') or {}).get('wait_awake')
            hold = self._message_hold(name, sid) if guarded else None
            prior = (self.jobs.get(jid, {}).get('plan') or {}).get('after_approval')
            waiting_approval = False
            # Never inject a return key into a terminal owned by another process.
            terminal_hold = False
            if any(x.get('owned_send') for x in (self.jobs.get(jid, {}).get('plan') or {}).get('said', [])):
                row = next((x for x in (self.fleet.state.get(name) or {}).get('sessions') or [] if x.get('sid') == sid), {})
                if row.get('kind') == 'interactive' and row.get('status') not in (None, 'stopped'):
                    terminal_hold = True
                    hold = 'The chat is open in another terminal.'
            predecessor = None
            order = tuple((self.jobs.get(jid, {}).get('plan') or {}).get('after_messages', []))
            for previous in order:
                if self.jobs.get(previous, {}).get('state', 'done') not in ('done', 'error'):
                    predecessor = previous
                    hold = {'compact': 'Waiting for the chat summary.', 'relaunch': 'Waiting for the chat to restart.'}.get(
                        self.jobs.get(previous, {}).get('kind'), 'Sending the previous message.')
                    break
            switch_id = (self.jobs.get(jid, {}).get('plan') or {}).get('after_switch')
            if switch_id and not predecessor:
                change = self.jobs.get(switch_id, {})
                if not change or change.get('unclear') or change.get('maybe_sent'):
                    raise HttpError(409, 'Check the model change. Your message was not sent.')
                if change.get('state') == 'done':
                    # A snapshot taken while the switch was running still has the old model.
                    with self.jobs_lock:
                        req = self.jobs[jid]['plan']['req']
                        self.jobs[jid]['plan'].pop('after_switch', None)
                        switched = change['plan']['req']
                        for key in ('flags', 'model', 'effort'):
                            if key in switched:
                                req[key] = switched[key]
            if prior:
                change = self.jobs.get(prior, {})
                if change and change.get('state') not in ('done', 'error'):
                    waiting_approval = True
                    hold = 'Waiting for the approval change.'
                elif not change or change.get('unclear') or change.get('maybe_sent'):
                    raise HttpError(409, 'Check Codex approvals before sending. Nothing was sent.')
            job = self.jobs.get(jid, {})
            if not hold and (job.get('go') or (prior and not job['plan'].get('wait_idle'))):
                if self._go(jid, order) is False:
                    continue
                return
            try_attach = (not hold and not guarded and not prior and job.get('kind') == 'message'
                          and not job['plan'].get('tried_attach')
                          and any(t.get('busy_send') for t in job['plan'].get('said') or []))
            if (try_attach and was == 'busy' and not self.feat.wakes.starting(name, sid, jid)
                    and self._send_during_turn(jid, name, sid)):
                return True
            if hold:
                b = dict(live=True, replying=True, summary=hold, subagents=[], commands=[], pending=[])
            else:
                try:
                    self._session(name, sid)
                except HttpError:
                    if not guarded and (self.fleet.state.get(name) or {}).get('updated'):
                        b = self.feat.wakes.starting(name, sid, jid) or self._waiting_busy(name, sid, jid, ended, was)
                    else:
                        b = {'live': True, 'unknown': True, 'summary': f"{self._label(name)} hasn't answered yet."}
                else:
                    b = self.feat.wakes.starting(name, sid, jid) or self._waiting_busy(name, sid, jid, ended, was)
                    if guarded and (b.get('status') == 'waiting' or b.get('status') == 'stopped'):
                        b = dict(live=True, replying=True, summary='Waiting for an idle chat.', subagents=[], commands=[], pending=[])
            job = self.jobs.get(jid, {})
            switch = job.get('kind') in ('relaunch', 'handover') or ((job.get('plan') or {}).get('req') or {}).get('relaunch')
            if switch and (
                    b.get('status') == 'waiting' or self._row_status(name, sid) == 'waiting'):
                b = dict({'subagents': [], 'commands': [], 'pending': []}, **b)
                cmds = None
                b = dict(b, live=True, lasting=[], replying=True, summary='This chat is asking something. Answer it first.')
            # A busy report can be newer than the board snapshot. An idle chat gets the message in its own text box too,
            # whether or not a command still runs in it: a restart gives it a new id, ends its commands and makes the
            # Claude app say a session started, for every message. Refused there for a minute, the restart below delivers it (_box_wait).
            if (try_attach and (was != 'busy' or not b['live']) and not b.get('unknown')
                    and (b['live'] and b.get('status') == 'busy' or b.get('status') == 'idle' and self._idle_send(name))
                    and self._send_during_turn(jid, name, sid)):
                return True
            if try_attach and not b.get('unknown') and self._menu_left(jid, name, sid, b) and self._send_during_turn(jid, name, sid, menu=True):
                return True
            if b['live'] and job.get('attach_from'):
                with self.jobs_lock:
                    job.pop('attach_from', None)  # the minute is for an idle chat
            elif not b['live'] and self._box_wait(jid, name, sid, b):
                b = dict(b, live=True, replying=True)
            if not b['live'] or (lasting_ok and self._stays_up(b)):
                if self._go(jid, order) is False:
                    continue
                return
            personal = any(map(self._patient, (job.get('plan') or {}).get('said', []))) and not guarded
            carried = not personal and any(x.get('busy_send') for x in (job.get('plan') or {}).get('said', []))
            if b.get('unknown'):
                blind = self.clock() if blind is None else blind
                if not personal and not carried and self.clock() - blind > RELAUNCH_WAIT:
                    raise HttpError(409, f"{self._label(name)} hasn't answered for 15 minutes, so nothing changed. "
                                         "Try again when it's back.")
            else:
                only_reply, blind = not (b['subagents'] or b['commands'] or b['pending']), None
                cmds = (self.clock() if cmds is None else cmds) if self._only_commands(b) else None
            if lasting_ok and blind is None and cmds is not None and self.clock() - cmds > LASTING_WAIT:
                return self._go(jid)  # it never ended: a command that stays up
            limit = RELAUNCH_WAIT if only_reply and blind is None and not carried else CHILD_WAIT
            # A long turn is not a failure to deliver a personal message.
            if personal and not waiting_approval:
                limit += max(0, self.clock() - start)
            reason = b.get('summary') or ''
            if personal or carried:
                if hold:
                    reason = hold
                elif blind is not None:
                    reason = 'Waiting for the computer to reconnect.'
                elif reason not in ('The chat is starting.', 'This chat is asking something. Answer it first.'):
                    if job.get('attach_at') and not job['plan'].get('tried_attach'):
                        # (a helper before 0.9.58 says no reason)
                        reason = ATTACH_WHY.get(job.get('attach_why'), 'Waiting for the terminal input to be clear.')
                    else:
                        reason = 'Waiting for the current reply.' if only_reply else 'Waiting for work in this chat to finish.'
            if self.clock() - start > limit:
                if carried:
                    raise HttpError(409, f'{reason} That was still true after 4 hours, so the message was not sent.')
                if hold:
                    raise HttpError(409, f'{hold} The wait ended after 15 minutes. Nothing was sent.')
                raise HttpError(409, ('Claude was still replying after 15 minutes' if only_reply else
                                      f"{b['summary'] or 'Its work was still running.'} That was still true after 4 hours")
                                + ", so nothing changed. Try again when it's done, or pick Now.")
            if personal and not waiting_approval:
                ends = ''
            elif blind is not None and not carried:
                ends = 'It waits up to 15 minutes for an answer.'
            elif only_reply and not carried:
                ends = 'It waits up to 15 minutes.'
            elif lasting_ok and cmds is not None:
                ends = 'If that never ends (a dev server, a watcher), it starts anyway after 30 minutes.'
            else:
                ends = 'It waits up to 4 hours.'
            note = f"{reason} {ends}".strip()
            self._set(jid, state='queued', step='waiting', note=note, wait_to=start + limit, wait_cmds=cmds, terminal_hold=terminal_hold,
                      reconnecting=(personal or carried) and blind is not None)
            self._wait_on(jid, name, sid, asked, ended, was,
                          prior if waiting_approval else predecessor or b.get('starting_job'),
                          job.get('kind') == 'message' and 'waiting' in (was, b.get('status')))

    @staticmethod
    def _patient(said):
        """The person's own words, typed, spoken or queued: they wait for as long as it takes."""
        return bool(said.get('personal') or said.get('voice') or (said.get('by') or {}).get('app') == 'queue')

    def _row_status(self, name, sid):
        rows = (self.fleet.state.get(name) or {}).get('sessions') or []
        return next((s.get('status') for s in rows if s.get('sid') == sid), None)

    def _wait_on(self, jid, name, sid, asked, ended, was, prior=None, asking=False):
        """Until the next check is worth making. Looking here every second costs its computer nothing: at a Cancel or
        a Now, at the chat's own word that a reply ended (ping), and at the list every action and the normal poll
        share. Then it asks a few times in a row, since the word can come a moment before Claude is done. Without
        any of that it asks once a minute. Before, every waiting action asked for everything every 3 seconds.
        asking: a message waits for a menu or a question in the chat's terminal to be closed. It goes on as soon as a
        list made since then says the chat isn't waiting any more."""
        begun = self.clock()
        slow = WAIT_CHECKS * self.poll_every
        could_attach = 'busy_send' in ((self.fleet.state.get(name) or {}).get('features') or [])
        could_idle = self._idle_send(name)
        while True:
            self.sleep(min(self.poll_every, QUICK_POLL))
            j, now, key = self.jobs.get(jid, {}), self.clock(), (name, sid)
            if prior and self.jobs.get(prior, {}).get('state') in (None, 'done', 'error'):
                return
            if j.get('cancel') or j.get('go'):
                return
            machine = self.fleet.state.get(name) or {}
            if (not prior and 'busy_send' in (machine.get('features') or [])
                    and (not could_attach or (was == 'idle' and not could_idle and self._idle_send(name)))):
                return
            if j.get('reconnecting') and machine.get('online') and (machine.get('asked') or 0) > asked:
                return
            if (j.get('attach_at') and now >= j['attach_at'] and not prior and not j.get('terminal_hold')
                    and not j['plan'].get('tried_attach') and (
                        self._row_status(name, sid) == 'busy' or self._row_status(name, sid) == 'idle' and self._idle_send(name))
                    and (self.fleet.state.get(name) or {}).get('online')):
                return
            owned = any(t.get('owned_send') for t in (j.get('plan') or {}).get('said', []))
            if asking and not prior:
                newest = max(machine.get('asked') or 0, self._list_asks.get(name) or 0)
                if now - (j.get('wait_from') or begun) < ASKING_FOR and not 0 <= now - newest < min(self.poll_every, ASKING_POLL):
                    with self.jobs_lock:
                        self._list_asks[name] = now
                    self.fleet.poll_one(name)
                    machine = self.fleet.state.get(name) or {}
                if (machine.get('asked') or 0) > asked and self._row_status(name, sid) not in ('waiting', None):
                    with self.jobs_lock:
                        j['check_soon'] = self.clock() + WAIT_SOON
                        if j.get('attach_at'):
                            j['attach_at'] = min(j['attach_at'], self.clock())
                    return
            track = was == 'busy' or owned or j.get('attach_at') or (j.get('plan') or {}).get('wait_awake')
            current = self._row_status(name, sid) if track else was
            released = (owned and j.get('terminal_hold') and
                        not any(r.get('sid') == sid and r.get('kind') == 'interactive'
                                for r in (self.fleet.state.get(name) or {}).get('sessions') or []))
            if released or self._ended.get(key) != ended or current != was:
                with self.jobs_lock:  # (a new key while the jobs are being saved would stop the save)
                    j['check_soon'] = now + WAIT_SOON
                    if j.get('attach_at'):  # what was in the way may be gone with it
                        j['attach_at'] = min(j['attach_at'], now)
                break
            if not 0 <= now - asked < (self.poll_every if now < (j.get('check_soon') or 0) else slow):
                break
        with self.jobs_lock:  # the first of those that wait takes the ask, before it goes out: the others go by its answer
            now, last = self.clock(), ((self.fleet.state.get(name) or {}).get('asked') or 0, self._list_asks.get(name) or 0)
            mine = not any(0 <= now - at < slow for at in last)
            if mine:
                self._list_asks = {n: t for n, t in self._list_asks.items() if 0 <= now - t < slow}
                self._list_asks[name] = now
        if mine:
            self.fleet.poll_one(name)  # nobody has asked for the list lately

    def _go(self, jid, order=None):
        """The job stops waiting and goes ahead. Under jobs_lock, so a cancel lands either before this (and the job
        never runs) or after it (and is told it is too late). On disk before anything is sent: a job that may have
        reached its computer is never taken up again after a restart."""
        with self.jobs_lock:
            j = self.jobs.get(jid, {})
            if j.get('cancel'):
                raise HttpError(409, 'Cancelled. Nothing was changed.')
            if order is not None and tuple(j['plan'].get('after_messages', [])) != order:
                return False  # a send passed us during the idle check. Check again after it.
            j['started'] = True
            if not self._jobs_save():
                raise HttpError(500, "Switchboard couldn't write to its disk, so nothing changed. Try again.")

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
        self.alerts.soon()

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
        self.trace.turn((name, sid), why)
        if why in ('prompt', 'stop'):
            self.guard.moved({'machine': name, 'session_id': sid})  # it went on: nothing is held there any more
        if why in ('stop', 'end'):
            if len(self._ended) > 500:  # a lost count only means one check more
                self._ended.clear()
            self._ended[(name, sid)] = self._ended.get((name, sid), 0) + 1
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
        if why == 'prompt':
            self.feat.subs.wrote(name, sid, typed=True)
        if why in ('prompt', 'stop'):
            self.feat.todo.heard(name, body)
            if why == 'stop' and getattr(self.feat, 'failover', None):
                self.feat.failover.replied(name, sid)
        if why == 'status' and body.get('model_changed') is True:
            self._poll_soon(name, 0.12)
        elif why != 'status':  # the status line changes all the time; its numbers need no confirming
            # (a permission question is written down before its hook says so, and its card waits for this list)
            self._poll_soon(name, 0.02 if o.get('status') == 'waiting' else 0.3)
        if why == 'stop':
            self._poll_soon(name, STOP_HOLDS, after=self._stop_polls)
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
            skew = m.get('skew') or 0.0
            updated = m.get('updated')
            mname = m['name']
            for s in m['sessions']:
                o = ov.get((mname, s.get('sid'))) if ov else None
                if o and o['at'] < asked and not (o.get('why') == 'stop' and s.get('status') == 'busy'
                                                  and now - o['at'] < STOP_HOLDS):
                    o = None  # the machine has answered since: it knows best
                held = self.guard.held(mname, s.get('sid'))
                s['held'] = held
                hook = None
                if o or held or 'activity' not in s:
                    if o and 'ctx' in o:
                        s['ctx'] = o['ctx']
                    if o and 'account' in o and not s.get('account'):
                        s['account'] = o['account']
                    if o and 'status' in o and s.get('status') in ('idle', 'busy', 'waiting'):
                        s['status'] = o['status']
                    hook = {'why': o.get('why'), 'at': o['at'], 'cold_at': o.get('cold_at')} if o else None
                    if hook and s.get('status') not in ('idle', 'busy', 'waiting') and m.get('agents_ok') is not False:
                        hook['why'] = None  # stopped, or closed: a late ping does not bring it back (not one whose
                        # machine could not say what runs: there the ping is all anyone knows)
                    s.update(fleet_mod.derive(s, now, skew, held, hook, updated))
                s['stalled'] = s['activity'] == 'stalled'
                # The next turn is on: the last one's error is over. A stop says nothing: a failed turn stops too.
                if s.get('turn_error') and ((hook or {}).get('why') in ('prompt', 'wait') or s['activity'] in ('working', 'needs')):
                    s.pop('turn_error')
                    if s.get('state') == 'failed':
                        s['state'] = None
        if getattr(self, 'feat', None):
            try:
                self.feat.dispatch.surface(snap['machines'])
            except Exception:
                log('sent questions failed: ' + traceback.format_exc(limit=2))
            try:
                self.feat.subs.surface(snap['machines'])
            except Exception:
                log('questions for a chat failed: ' + traceback.format_exc(limit=2))
            self.feat.reaper.asked(snap['machines'])

    def _poll_soon(self, name, delay, after=None):
        """Ask a machine for its list once, soon; pings that come together share one ask. after: the names already
        waiting for such an ask, when it isn't the usual quick one."""
        waiting = self._polls if after is None else after
        with self.overlay_lock:
            if name in waiting:
                return
            waiting.add(name)

        def run():
            with self.overlay_lock:
                waiting.discard(name)
            try:
                self.fleet.poll_one(name)
            except Exception:
                log('poll failed: ' + traceback.format_exc(limit=1))
        try:
            t = threading.Timer(delay, run)
            t.daemon = True
            t.start()
        except RuntimeError:
            with self.overlay_lock:
                waiting.discard(name)
            log('Could not start an early poll.')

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
        s = self.summary(widget_check=True)
        pct = lambda v: round(v) if isinstance(v, (int, float)) else None
        key = json.dumps([s.get('needs_you'), pct(s.get('five_hour')), pct(s.get('seven_day')), s.get('running'), s.get('cold'), s.get('online'),
                          s.get('sessions'), [(m['name'], m['online'], m['running'], m['cold']) for m in s.get('machine_list') or []]])
        w = self._widget
        with self.widget_lock:
            if w['key'] is None or (quiet and w['sent'] == w['key'] and not w['timer']):  # the first round after a start: the widgets already show this
                w['key'] = w['sent'] = key
                return
            w['key'] = key
            if w['timer'] or w['sent'] == key:  # one on its way sends the newest; or nothing new to send
                return
            wait = max(0.0, w['last'] + WIDGET_EVERY - self.clock())
            w['timer'] = t = threading.Timer(wait, self._widget_send)
        try:
            t.daemon = True
            t.start()
        except RuntimeError:
            with self.widget_lock:
                if w['timer'] is t:
                    w['timer'] = None
            log('Could not start a widget update.')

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
        ds = str(days)
        days = min(keys_mod.DAYS_MAX, max(keys_mod.DAYS_MIN, int(ds))) if ds.isascii() and ds.isdigit() else self.ready_days()
        cfg = self.server_cfg
        devices, home, err, old = None, None, None, None
        node = {}
        try:
            devices = self.phones.named(nodes_mod.devices())['devices']
            node = nodes_mod.node_status()
            home, old = node.get('machine'), nodes_mod.too_old(node)
        except OSError as e:
            err = str(e) if devices is None else None  # the list is enough; which computer is home is a refinement
        gone = set(self.fleet.unlinked)  # linked computers the hub no longer lists (nodes.sync): removed, or forgotten
        machines = [{'name': n, 'label': m.get('label') or n,
                     'gone': n in gone and str(m.get('target') or '').startswith(nodes_mod.PREFIX),
                     'ssh': bool(m.get('target')) and not str(m.get('target')).startswith(nodes_mod.PREFIX)}
                    for n in list(self.fleet.order) for m in [self.fleet.machines.get(n) or {}]]
        r = keys_mod.readiness(cfg.keys if cfg else keys_mod.OFF, machines, devices, self.direct.view(), self.clock(),
                               days=days, home=home, node_error=err, node_old=old,
                               settings_lost=bool(cfg and cfg.status == durable.BROKEN))
        if node.get('shared_relay') is True:
            try:
                r['relay_files'] = relay_files.Meter(self.state_dir).take()
            except relay_files.Refused:
                pass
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
        self.phones.forget([dev])  # a removed phone gets no more notifications
        m = self.fleet.machines.get(machine) if machine and machine != home else None
        if m and str(m.get('target') or '').startswith(nodes_mod.PREFIX):
            try:  # the node unlinks it from the hub itself; again here in case that did not go through
                nodes_mod.hub_call('POST', f'/internal/unpair/{machine}', {})
            except OSError:
                pass
            if self.fleet_open():  # (else it is still listed once fleet.json opens, as not linked, and goes in Settings)
                self.fleet.drop_machine(machine)
        return r

    def keys_mode(self, body):
        """POST /api/keys/mode {"keys": "off"|"both"|"only", "force": false}: writes the mode into server.json and
        restarts every part, the way Settings > Server restarts (serverctl.restart). The node on this computer sees
        the change by itself within seconds. "only" is refused until the readiness report says ready, unless
        "force" is true. Nothing is written when this server cannot restart itself: the answer then names the
        command to run on the home computer."""
        with self._mode_lock:
            return self._change_keys_mode(body)

    def _change_keys_mode(self, body):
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
                    command = (r'& "$env:LOCALAPPDATA\Switchboard\switchboard.ps1" link'
                               if serverctl.mode() == 'windows' else 'switchboard link')
                    raise HttpError(409, 'Keys need switchboard-node on this home computer, and it is not running here. '
                                         f'Link this computer to its own server first: {command}',
                                    {'command': command})

        previous = None

        def change_mode():
            nonlocal previous
            previous = keys_mod.set_mode(cfg.path, want)
            log(f'keys: set to "{want}" (it was "{cfg.keys}"); restarting')
            if want == keys_mod.ONLY:
                unannounce()  # nothing on the network should still say this server is here while it restarts

        try:
            serverctl.restart(before=change_mode)
        except subprocess.TimeoutExpired:
            # systemd may already have accepted the restart.
            raise HttpError(500, 'The setting was saved. Check whether the server restarted before trying again.')
        except (RuntimeError, OSError) as e:
            if previous is not None:
                # Nothing launched. Don't leave a surprise change for the next boot.
                try:
                    keys_mod.set_mode(cfg.path, previous)
                except (RuntimeError, OSError) as undo:
                    raise HttpError(500, f"Restart failed. Check the saved connection setting on the home computer ({undo}).")
                if want == keys_mod.ONLY and previous != keys_mod.ONLY:
                    announce(cfg)
                raise HttpError(500, 'The restart could not start. The previous connection setting was restored.')
            if isinstance(e, (RuntimeError, PermissionError)):
                raise HttpError(409, str(e))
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
            if not self._fleet_shut:  # (else what a computer says of itself, or the hub's new ones, come again)
                self.fleet_cfg.save(machines, force=getattr(self.fleet, 'by_user', True))
                self.fleet.closed = False
        except OSError as e:
            log(f'could not save the computer list: {e}')
            self._fleet_error = e if getattr(self.fleet, 'by_user', True) else self._fleet_error  # machines_post says so
        try:
            self.terms.write_machines()
        except (OSError, AttributeError) as e:
            log(f'could not write machines.json for the hub: {e}')
        self.bump()

    def fleet_open(self):
        """Whether the list of computers in use is the one in fleet.json. While that would not open it is read again here,
        and once it opens, its list is the one in use. Computers the hub linked meanwhile come back from the hub."""
        with self._fleet_lock:
            if self._fleet_shut:
                rows = self.fleet_cfg.load()
                if durable.shut(self.fleet_cfg.path):
                    return False
                self.fleet.closed = durable.broken(self.fleet_cfg.path)  # first: a computer the hub links from here on goes by it
                self.fleet.replace(rows)
                self._fleet_shut = False
            else:
                return True
        log('fleet.json opens again: its list of computers is in use')
        try:
            self.terms.write_machines()
        except (OSError, AttributeError) as e:
            log(f'could not write machines.json for the hub: {e}')
        self.bump()
        return True

    def machines_view(self):
        self.fleet_open()
        snap = {m['name']: m for m in self.fleet._machine_snap()}
        prefs = self.prefs()
        auto = self.feat.auto
        settings = auto.settings()
        out = []
        for m in self.fleet.config():
            s = snap.get(m['name']) or {}
            linked = m['target'].startswith(nodes_mod.PREFIX)
            out.append({'name': m['name'], 'label': m['label'], 'os': m.get('os') or '', 'form': m.get('form'),
                        'manual_form': m.get('manual_form') is True, 'keep_awake': m.get('keep_awake') is True,
                        'awake_state': s.get('awake_state'),
                        'icon': fleet_mod.icon_of(m), 'via': 'link' if linked else 'ssh', 'target': None if linked else m['target'],
                        'root': m.get('root'), 'online': s.get('online'), 'root_shown': self._root_shown(m, s),
                        'roam': m.get('roam', s.get('roam')),  # what was chosen here, else what the computer says. None: not known
                        # answer_file: the file answer.on is there, which allows answers whatever the setting says
                        **{k: m.get(k) is True for k in fleet_mod.GRANTS}, 'sub_max': m.get('sub_max'), 'answer_file': s.get('answer_file') is True,
                        'needs_root': not m.get('root') and s.get('root_set') is False, 'root_suggest': s.get('root_suggest'),
                        'versions': s.get('versions'), 'features': self._features(m['name'], s.get('features'), prefs=prefs, os_name=m.get('os')), 'updated': s.get('updated'),
                        'compact': s.get('compact'),  # its own compact window, as its Claude Code settings hold it
                        'auto': settings.get(m['name'], {}).get('on', False), 'can': auto.view(m['name'], settings=settings)['can']})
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

    def machines_post(self, body, origin='web'):
        unlink = None
        with self._machine_edits:
            if body.get('machine_version') is not None:
                if not self.fleet_open():
                    raise HttpError(503, "Can't open the computer list. Try again in a moment.")
                name = body.get('machine')
                with self.fleet.lock:
                    if (not isinstance(name, str) or name not in self.fleet.machines or name in self.fleet.unlinked
                            or self._machine_version(name) != body['machine_version']):
                        raise HttpError(409, 'The computer changed. Choose it again.')
            if body.get('op') == 'remove':
                if not self.fleet_open():
                    raise HttpError(503, "Can't open the computer list. Try again in a moment.")
                name = self._machine(body)
                target = self.fleet.machines[name]['target']
                if target.startswith(nodes_mod.PREFIX):
                    if name in self._unlinking:
                        raise HttpError(409, 'Already unlinking that computer.')
                    unlink = self.fleet.state[name]
                    self._unlinking.add(name)
            if unlink is None:
                self._machines_post(body, origin)
        if unlink is not None:
            try:
                try:
                    nodes_mod.hub_call('POST', f'/internal/unpair/{name}', {})
                except OSError as e:
                    if 'No linked machine' not in str(e) and 'No linked computer' not in str(e):
                        raise HttpError(502, f"Couldn't unlink the computer ({e}).")
                with self._machine_edits:
                    if self.fleet.state.get(name) is not unlink or self.fleet.machines[name]['target'] != target:
                        raise HttpError(409, 'The computer list changed. Check the list before removing it again.')
                    self._machines_post(body, origin)
            finally:
                with self._machine_edits:
                    self._unlinking.discard(name)
        if body.get('op') == 'sub_max':
            self.feat.later.tick()  # a higher limit counts at once for what waits in line
        return self.machines_view()

    def _machines_post(self, body, origin):
        """Settings: rename, reorder, remove, set a machine's folder, or add one reached over ssh."""
        if body.get('op') in ('sub_max', fleet_mod.REMOTE_RUN) or body.get('op') == fleet_mod.AGY_FREE and body.get(fleet_mod.AGY_FREE) is not False:
            self._by_person(origin)
        said = None
        if not self.fleet_open():
            raise HttpError(503, "The list of computers (fleet.json) can't be opened right now, so nothing was changed. Try again in a moment.")
        op, before, self._fleet_error = body.get('op'), self.fleet.config(), None
        try:
            if op == 'rename':
                self.fleet.rename(self._machine(body), body.get('label'))
            elif op == 'restore_label':
                self.fleet.restore_label(self._machine(body), body.get('expected'), body.get('label'))
            elif op == 'keep_awake':
                self._by_person(origin)
                self.fleet.set_awake(self._machine(body), body.get('keep_awake'))
                self._poll_soon(body['machine'], 0)
            elif op == 'form':
                self.fleet.set_form(self._machine(body), body.get('form'))
                self._poll_soon(body['machine'], 0)
            elif op == 'root':
                self.fleet.set_root(self._machine(body), body.get('root'))
            elif op == 'roam':  # chats may start anywhere in the machine's home folder, or only in its Claude folder
                self.fleet.set_roam(self._machine(body), body.get('roam'))
            elif op in fleet_mod.ANSWERS:  # the questions of its chats with one agent may be answered from Switchboard
                name, can = self._machine(body), fleet_mod.CAN_ANSWER[op]
                if body.get(op) is True and can not in (self.fleet.state[name].get('features') or []):
                    raise HttpError(409, f'Update Switchboard on {self._label(name)} to turn this on.')
                self.fleet.set_answers(name, op, body.get(op))
                self._poll_soon(name, 0)
            elif op == fleet_mod.AGY_FREE:  # Antigravity sub-chats start there without a question (subchats.py)
                name, on = self._machine(body), body.get(op)
                if on is True and op not in (self.fleet.state[name].get('features') or []):
                    raise HttpError(409, f'Update Switchboard on {self._label(name)} to turn this on.')
                if on is True and body.get('understood') is not True:  # an app says it once the person has read what it means
                    raise HttpError(400, f'Say first what this means: {subchats_mod.FREE_MEANS.format(on=self._label(name))}')
                if self.fleet.set_answers(name, op, on):
                    said = f"{name}: Antigravity sub-chats {'start without asking' if on else 'ask first again'}, changed in the app ({origin})"
                self._poll_soon(name, 0)
            elif op == fleet_mod.REMOTE_RUN:  # remote commands on a snapshot copy (#225); only a person in Settings can change it
                name, on = self._machine(body), body.get(op)
                if on is True and op not in (self.fleet.state[name].get('features') or []):
                    raise HttpError(409, f'Update Switchboard on {self._label(name)} to turn this on.')
                if self.fleet.set_answers(name, op, on):
                    said = f"{name}: remote commands {'turned on' if on else 'turned off'}, changed in the app ({origin})"
                self._poll_soon(name, 0)
            elif op == 'sub_max':  # how many chats that other chats started work on it at a time
                if 'sub_max' not in body:
                    raise HttpError(400, 'Say the number, 0 for no limit, or null for the same as on the others.')
                self.fleet.set_sub_max(self._machine(body), body['sub_max'])
            elif op == 'caps':  # Auto: on or off, tools to leave out, the user's own lines
                name = self._machine(body)
                self.feat.auto.set_setting(name, body)
                self.bump()
            elif op == 'order':
                self.fleet.reorder(body.get('names'))
            elif op == 'remove':
                name = self._machine(body)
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
        if self._fleet_error:  # a change that would be gone after a restart is not kept until then either
            failure, self._fleet_error = self._fleet_error, None
            self.fleet.replace(before)
            if isinstance(failure, durable.Unsure):
                # A second write could overwrite the only recoverable copy.
                raise HttpError(503, str(failure))
            self._fleet_saved(before)
            again, self._fleet_error = self._fleet_error, None
            if isinstance(again, durable.Unsure):
                raise HttpError(503, str(again))
            raise HttpError(503, "The list of computers (fleet.json) couldn't be saved, so nothing was changed. Try again in a moment.")
        if said:
            log(said)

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
            self._name_refused.pop(key, None)
        self.bump()

    def mark_name_refused(self, key, name):
        """Remember that an older helper refused this name, so _deliver_name stops retrying it every minute."""
        with self._names_lock:
            self._name_refused[key] = name

    def forget_names(self, keys, expected=None):
        with self._names_lock:
            d = self.names()
            if expected is not None:
                keys = {k for k in keys if d.get(k) == expected.get(k)}
            for k in keys:
                self._name_refused.pop(k, None)
            if any(k in d for k in keys):
                self._save_json('names.json', {k: v for k, v in d.items() if k not in keys})

    def _deliver_name(self, m, key, name):
        """The machine was offline when the chat was renamed: tell it again, at most once a minute."""
        if not m.get('online'):
            return
        has_any = 'any_name' in (m.get('features') or [])
        with self._names_lock:
            if has_any:
                self._name_refused.pop(key, None)
            if self._name_refused.get(key) == name or time.time() - self._name_tries.get(key, 0) < 60:
                return
            self._name_tries[key] = time.time()
        sid = key.split('/', 1)[1]

        def go():
            try:
                self._call(m['name'], {'verb': 'rename', 'sid': sid, 'name': name}, timeout=20)
                self._refresh_soon(m['name'], 0.5)
            except HttpError as e:
                if e.code == 400 and name and not has_any and not chatnames.old_name_ok(name):
                    self.mark_name_refused(key, name)
                    log(f'rename refused on {m["name"]} (helper needs an update): {e}')
                else:
                    log(f'rename on {m["name"]}: {e}')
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
            raise HttpError(400, 'unknown computer')
        with self.chrome_lock:
            d = self.chrome_machines()
            d.pop(f'{name}/{sid}', None)
            if chrome:
                d[f'{name}/{sid}'] = chrome
            self._save_json('chrome.json', dict(list(d.items())[-2000:]), force=True)
        self.bump()

    def _prefs_raw(self):
        return self._load_json('prefs.json')

    def prefs(self, raw=None):
        """raw: what _prefs_raw() gave, for a change: both of its parts then come from one read of the file."""
        d = self._prefs_raw() if raw is None else raw
        return dict({'chrome_machine': d.get('chrome_machine'), 'last': d.get('last'), 'presets': d.get('presets') or [],
                     'appearance': appearance(d.get('appearance')),
                     'summary_model': d.get('summary_model') if d.get('summary_model') in SUMMARY_MODELS else 'opus',
                     'migrations': [m for m in (d['migrations'] if isinstance(d.get('migrations'), list) else []) if isinstance(m, str)],
                     'auto_stop_h': features_mod.auto_hours(d.get('auto_stop_h')),
                     'cmd_stop_h': features_mod.cmd_hours(d.get('cmd_stop_h')),
                     'show_claude_procs': d.get('show_claude_procs') is True,
                     'show_all_chats': d.get('show_all_chats') is True,  # also the chats Claude started (features.Started)
                     'notify': options_mod.notify_clean(d.get('notify')),
                     'quiet_hours': options_mod.quiet_clean(d.get('quiet_hours')),
                     'hide_alert_text': d.get('hide_alert_text') is True,
                     'antigravity': d.get('antigravity') is True,  # Antigravity chats on this server (#95)
                     'opencode': d.get('opencode') is True,  # and OpenCode's (#715)
                     'copilot': d.get('copilot') is True,  # and GitHub Copilot's (#716)
                     'model_notes_updates': d.get('model_notes_updates') is not False,  # the daily look (notesfeed.py)
                     # chats may start chats of their own (#627). Off while the file is lost: someone may have turned it off
                     'chat_starts': self._bool_pref(d, 'chat_starts', True, lost=False),
                     # Per-provider "Never ask me before using this provider" (all True by default). Replaces sub_ask as what counts
                     'never_ask': self._never_ask_pref(d),
                     # Kept for older apps: True when every provider asks (all False in never_ask)
                     'sub_ask': not any(self._never_ask_pref(d).values()),
                     # "Notify me about sub-chats too", off by default (including on existing installs without changing settings)
                     'sub_notify': self._bool_pref(d, 'sub_notify', False),
                     # "Messages between chats", off by default; requires explicit confirmation in an app to turn on
                     'chat_notify': self._bool_pref(d, 'chat_notify', False),
                     'sub_limits': subchats_mod.limits(d.get('sub_limits')),  # how many of the chats that chats start work at a time
                     'continue_at_reset': d.get('continue_at_reset') is True,  # chats at a plan limit carry on by themselves (carryon.py)
                     'compact_at': options_mod.compact_at(d.get('compact_at'))}, **options_mod.clean(d))

    def _bool_pref(self, d, key, default, lost=None):
        """A boolean preference: `default` when absent or unreadable, logged once when unreadable or prefs.json is broken.
        lost: what counts while prefs.json is broken, where the default could undo what the person chose."""
        broken = durable.broken(self.state_dir / 'prefs.json')
        if broken and lost is not None:
            default = lost
        v = d.get(key)
        if broken or (v is not None and not isinstance(v, bool)):
            seen = getattr(self, '_logged_prefs', None)
            if seen is None:
                seen = self._logged_prefs = set()
            why = 'broken' if broken else 'bad'
            if (key, why) not in seen:
                seen.add((key, why))
                log(f'prefs.json: {key} could not be read, falling back to default ({default})')
            return default
        return default if v is None else v

    def _never_ask_pref(self, d):
        broken = durable.broken(self.state_dir / 'prefs.json')
        seen = getattr(self, '_logged_prefs', None)
        if seen is None:
            seen = self._logged_prefs = set()
        if broken:
            if ('never_ask', 'broken') not in seen:
                seen.add(('never_ask', 'broken'))
                log('prefs.json: never_ask could not be read, so sub-chats ask until it is saved again')
            return {p: False for p in subchats_mod.PROVIDERS}

        def bad(k):
            if (k, 'bad') not in seen:
                seen.add((k, 'bad'))
                log(f'prefs.json: {k} could not be read, falling back to default (true)')

        return subchats_mod.never_ask_clean(d.get('never_ask'), d.get('sub_ask') if isinstance(d.get('sub_ask'), bool) else None, bad)

    def sub_limits(self):
        return subchats_mod.limits(self._prefs_raw().get('sub_limits'))

    def sub_max(self, name, most):
        """The limit of one computer: its own, else the one for every computer."""
        return (self.fleet.machines.get(name) or {}).get('sub_max', most['computer'])

    @staticmethod
    def _by_person(origin):
        """For what only the person may change, in an app. A chat's tools and hooks and our helpers don't come as one."""
        if origin not in features_mod.APP_ORIGINS:
            raise HttpError(403, 'Only a person can change this, in the Switchboard app.')

    def _tell_helpers(self, raw):
        """What every poll says of the settings: only what someone chose here. The hub may have computers that another server
        set up, or this one before its data folder was lost, and they keep the rest as it is (#591). A new one has all off."""
        d, wait = self.prefs(raw), options_mod.unsent(raw)
        self.fleet.summary_model = None if 'summary_model' in wait else d['summary_model']
        self.fleet.options = options_mod.sent(d, wait)  # the opt-in settings (options.py)
        self.fleet.options_wait = wait
        self.fleet.servers_unset = raw.get(options_mod.SLEEP_UNSET) is True
        self.fleet.sub_limits = d['sub_limits']
        self.fleet.never_ask = d['never_ask']
        self.fleet.sub_ask = d['sub_ask']
        self.fleet.compact_at = None if 'compact_at' in wait else d['compact_at']  # where long chats compact, beside its switch

    def options(self):
        """The opt-in settings (options.py): {key: bool}."""
        return options_mod.clean(self._prefs_raw())

    def sleep_unset(self):
        """A server that began without settings puts no chat to sleep until someone sets that or finishes setup: the
        computers may be from before its data was lost, with the stars and Keep running that went with it (#598)."""
        return self._prefs_raw().get(options_mod.SLEEP_UNSET) is True

    def _migrate_options(self):
        """Once: the opt-in settings are turned on for a server whose prefs.json is from before they existed, so it
        keeps working as before. Recorded in prefs.json so it never runs again. With no prefs.json they start off,
        whatever other files there are: every release writes one, so the server is new or the file was lost (#276)."""
        path = self.state_dir / 'prefs.json'
        raw, status = durable.load(path, {}, dict, keep=True)
        if status in (durable.BROKEN, durable.RECOVERED):
            log('prefs.json could not be read: ' + ('its last good copy is in use' if status == durable.RECOVERED else
                'it has no good copy, so every setting is at its default and the opt-in settings are off until you save Settings again'))
        if status == durable.BROKEN:
            return  # a file that was lost says nothing about what was on: nothing is turned on, nothing written
        d = self.prefs(raw)
        existing = status != durable.ABSENT
        # Preserve explicit off choices. prefs() fills in missing keys with False.
        opts, done, ran = options_mod.migrate(raw, existing)
        if options_mod.NOTIFY_QUIET_MIGRATION not in done:
            chosen = {k for k in raw['notify_chosen'] if isinstance(k, str)} if isinstance(raw.get('notify_chosen'), list) else set()
            if existing and isinstance(raw.get('notify'), dict):
                n = dict(d['notify'])
                for k in options_mod.NOTIFY_DEFAULT_OFF:
                    if k not in chosen:
                        n[k] = False
                d['notify'] = n
            done = done + [options_mod.NOTIFY_QUIET_MIGRATION]
            ran = True
        if not ran:
            return
        d.update(opts, migrations=done)
        if not existing:
            d.update({options_mod.ANSWERED: True, options_mod.UNSENT: list(options_mod.SENT), options_mod.SLEEP_UNSET: True})
        self._save_json('prefs.json', dict(raw, **d))
        log('options: ' + ('kept saved choices and applied defaults for missing settings' if existing
                           else 'a new server, or one that lost prefs.json: every opt-in setting starts off'))

    def _model_reports(self):
        with self.fleet.lock:
            return [dict(models=self.fleet.state[n].get('models'), accounts=self.fleet.state[n].get('accounts'))
                    for n in self.fleet.order]

    def model_ok(self, m, account=None):
        """No model (the machine's default), an alias or a full model id, or any model a machine's Claude Code
        reports (its help, its model catalog, availableModels: flags.model_ok, models.py), so a model or family that
        ships later is taken with no change here. On an endpoint account (Silk Compute), also a model its API lists."""
        snap = self._model_reports()
        more = models_mod.reported_names(snap) + (models_mod.account_ids(snap, account) if account else [])
        return m is None or flags_mod.model_ok(m, more)

    def effort_ok(self, e):
        """No effort, a known level, or a level a machine's Claude Code catalog names for a model."""
        return e in EFFORTS or (isinstance(e, str) and e in models_mod.reported_efforts(self._model_reports()))

    def reported(self):
        """(model names, effort levels) the machines' Claude Code reports, for flags.parse and flags.plan."""
        snap = self._model_reports()
        return models_mod.reported_names(snap), models_mod.reported_efforts(snap)

    def flag_set(self, d):
        """A New sheet setup (the last one used, or a preset), checked: model, effort, mode, flags, Other flags."""
        if not isinstance(d, dict):
            raise HttpError(400, 'a setup is an object')
        out = {'model': d.get('model') or None, 'effort': d.get('effort') or None, 'mode': d.get('mode') or 'normal',
               'flags': d.get('flags') or [], 'other': d.get('other') or ''}
        if not all(isinstance(out[k], (str, type(None))) for k in ('model', 'effort', 'mode')):
            raise HttpError(400, 'This choice is unavailable. Check the model, effort level and mode.')
        acct = d.get('account')  # a setup on an endpoint account (Silk Compute) may name one of its models
        if isinstance(acct, str) and fleet_mod.ACCOUNT_ID_RE.fullmatch(acct) and acct != fleet_mod.ACCOUNT_DEFAULT:
            out['account'] = acct
        if not self.model_ok(out['model'], out.get('account')) or not self.effort_ok(out['effort']) or out['mode'] not in MODES:
            raise HttpError(400, 'This choice is unavailable. Check the model, effort level and mode.')
        try:
            flags_mod.parse(out['flags'], out['other'], *self.reported())
        except flags_mod.FlagError as e:
            raise HttpError(400, str(e))
        return out

    def set_prefs(self, body, origin='web'):
        with self.prefs_lock:  # two devices saving at once: each change lands on top of the other, none is lost
            out = self._set_prefs(body, origin=origin)
        if 'sub_limits' in body:
            self.feat.later.tick()  # a higher limit counts at once for what waits in line
        if 'sub_ask' in body or 'never_ask' in body:
            for name in list(self.fleet.machines):
                self._poll_soon(name, 0)
        if 'sub_notify' in body:
            self.alerts.soon(0)
            self.bump()
        elif 'chat_notify' in body:
            self.bump()
        return out

    def _set_prefs(self, body, answered=False, origin='web'):
        raw, lost = self._prefs_raw(), durable.broken(self.state_dir / 'prefs.json')
        d = self.prefs(raw)
        if lost:  # saved by hand now: never "an older install"
            d['migrations'] = d['migrations'] + [m for m in options_mod.MIGRATIONS if m not in d['migrations']]
            raw = dict(raw, **{options_mod.ANSWERED: True})  # they were all off, so what is on from here was chosen
        if 'chrome_machine' in body:
            v = body['chrome_machine']
            if v not in (None, '') and (not isinstance(v, str) or v not in self.fleet.machines):
                raise HttpError(400, 'unknown computer')
            d['chrome_machine'] = v or None
        if 'presets' in body:
            ps = body['presets']
            if not isinstance(ps, list) or len(ps) > PRESETS_MAX:
                raise HttpError(400, f'at most {PRESETS_MAX} presets')
            out = []
            for p in ps:
                if not isinstance(p, dict) or not isinstance(p.get('name'), str) or chatnames.name_wrong(p['name'].strip()):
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
        for k in fleet_mod.ACP:
            if k in body:
                if not isinstance(body[k], bool):
                    raise HttpError(400, f'{k} is true or false')
                d[k] = body[k]
        if 'model_notes_updates' in body:  # look for newer model notes once a day
            if not isinstance(body['model_notes_updates'], bool):
                raise HttpError(400, 'model_notes_updates is true or false')
            d['model_notes_updates'] = body['model_notes_updates']
        if 'chat_starts' in body:
            if not isinstance(body['chat_starts'], bool):
                raise HttpError(400, 'chat_starts is true or false')
            d['chat_starts'] = body['chat_starts']
        if 'sub_ask' in body:
            if not isinstance(body['sub_ask'], bool):
                raise HttpError(400, 'sub_ask is true or false')
            if body['sub_ask'] != d['sub_ask']:
                log(f"sub-chats {'ask before they act' if body['sub_ask'] else 'act without asking'}, changed in the app ({origin})")
            d['sub_ask'] = body['sub_ask']
            d['never_ask'] = {p: not body['sub_ask'] for p in subchats_mod.PROVIDERS}
        if 'never_ask' in body:
            try:
                was = dict(d['never_ask'])
                d['never_ask'] = subchats_mod.never_ask_check(body['never_ask'], was)
            except ValueError as e:
                raise HttpError(400, str(e))
            for p, v in d['never_ask'].items():
                if v != was.get(p):
                    log(f"{p}: sub-chats {'act without asking' if v else 'ask before they act'}, changed in the app ({origin})")
            d['sub_ask'] = not any(d['never_ask'].values())
        if 'sub_notify' in body:
            if not isinstance(body['sub_notify'], bool):
                raise HttpError(400, 'sub_notify is true or false')
            if body['sub_notify'] != d['sub_notify']:
                log(f"sub-chat notifications {'on' if body['sub_notify'] else 'off'}, changed in the app ({origin})")
            d['sub_notify'] = body['sub_notify']
        if 'chat_notify' in body:
            if not isinstance(body['chat_notify'], bool):
                raise HttpError(400, 'chat_notify is true or false')
            if body['chat_notify'] and body.get('chat_notify_confirm') is not True:
                raise HttpError(400, 'Turning on "Messages between chats" requires explicit confirmation (chat_notify_confirm: true).')
            if body['chat_notify'] != d['chat_notify']:
                log(f"messages between chats notifications {'on' if body['chat_notify'] else 'off'}, changed in the app ({origin})")
            d['chat_notify'] = body['chat_notify']
        if 'sub_limits' in body:  # {limit: number} for the limits given; the others stay as they were
            try:
                d['sub_limits'] = subchats_mod.limits_check(body['sub_limits'], d['sub_limits'])
            except ValueError as e:
                raise HttpError(400, str(e))
        if 'continue_at_reset' in body:
            if not isinstance(body['continue_at_reset'], bool):
                raise HttpError(400, 'continue_at_reset is true or false')
            d['continue_at_reset'] = body['continue_at_reset']
        if 'notify' in body:  # {kind: bool} for the kinds given; the others stay as they were
            n = body['notify']
            if not isinstance(n, dict) or any(k not in options_mod.NOTIFY_KEYS + options_mod.NOTIFY_OLD or not isinstance(v, bool) for k, v in n.items()):
                raise HttpError(400, 'notify is {kind: true or false} for ' + ', '.join(options_mod.NOTIFY_KEYS))
            picked = {k: v for k, v in n.items() if k in options_mod.NOTIFY_KEYS}
            d['notify'] = dict(d['notify'], **picked)
            chosen = {k for k in raw['notify_chosen'] if isinstance(k, str)} if isinstance(raw.get('notify_chosen'), list) else set()
            d['notify_chosen'] = sorted(chosen | set(picked))
        if 'quiet_hours' in body:  # {on, from, to}: no phone notifications between two times of day
            try:
                d['quiet_hours'] = options_mod.quiet_check(body['quiet_hours'], d['quiet_hours'])
            except ValueError as e:
                raise HttpError(400, str(e))
        if 'hide_alert_text' in body:  # phone notifications without names or words
            if not isinstance(body['hide_alert_text'], bool):
                raise HttpError(400, 'hide_alert_text is true or false')
            d['hide_alert_text'] = body['hide_alert_text']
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
        if body.get('options_seen') is True:  # from setup: the person has been shown every optional setting there is
            d['options_seen'] = list(options_mod.SETUP_KEYS)
        if answered or not options_mod.asked(raw) or not options_mod.asked(dict(raw, **d)):
            d[options_mod.ANSWERED] = True  # none of them was on, or none is now: what is on from here was chosen
        if options_mod.UNSENT in raw:
            d[options_mod.UNSENT] = options_mod.still_unsent(raw, body, answered)
        if raw.get(options_mod.SLEEP_UNSET) and ('auto_stop_h' in body or answered or body.get('options_seen') is True):
            d[options_mod.SLEEP_UNSET] = False
        self._save_json('prefs.json', dict(raw, **d), force=True)  # keys this server does not know stay in the file
        self._tell_helpers(dict(raw, **d))
        if not d[features_mod.OWN_CODEX]:
            self.feat.forget_own_codex()
        self.bump()
        return dict(d, ok=True)

    def setup_options(self):
        """GET /api/setup/options: what setup asks about (options.setup_view)."""
        return dict(options_mod.setup_view(self._prefs_raw()), ok=True)

    def set_setup_options(self, body):
        """POST /api/setup/options {key: true or false}: saves all of them or none, and counts every setting as
        mentioned. {} only does that. A setting that isn't named stays as it is. "answered": true with it says the
        person was shown them all and chose, which also answers the one-time question (answer_options)."""
        answered = False
        if isinstance(body, dict) and 'answered' in body:
            body = dict(body)
            answered = body.pop('answered')
            if not isinstance(answered, bool):
                raise HttpError(400, 'answered is true or false')
        with self.prefs_lock:
            raw = self._prefs_raw()
            before = options_mod.notify_clean(raw.get('notify'))
            if isinstance(body, dict) and 'restore_notify' in body:
                receipt = body['restore_notify']
                if (len(body) != 1 or answered or not isinstance(receipt, dict) or set(receipt) != {'was', 'now'}
                        or not all(isinstance(row, dict) and set(row) == set(options_mod.NOTIFY_KEYS)
                                   and all(isinstance(v, bool) for v in row.values()) for row in receipt.values())):
                    raise HttpError(400, 'Check the phone notification settings again.')
                if before == receipt['was']:
                    return self.setup_options()  # retry after a lost response
                if before != receipt['now']:
                    raise HttpError(409, 'Phone notifications have changed. Check them again.')
                self._set_prefs({'notify': receipt['was']})
                return self.setup_options()
            live = {o['key']: o['on'] for o in options_mod.setup_view(raw)['options']}
            try:
                if isinstance(body, dict) and 'restore' in body:
                    body = dict(body)
                    expected = body.pop('restore')
                    if len(body) != 1 or not isinstance(expected, bool) or live.get(next(iter(body))) is not expected:
                        raise HttpError(409, 'This setting has changed. Check it again.')
                change = options_mod.setup_changes(raw, body)
            except ValueError as e:
                raise HttpError(400, str(e))
            self._set_prefs(dict(change, options_seen=True), answered=answered)
            result = self.setup_options()
            result['changed'] = [o['key'] for o in result['options']
                                 if o['key'] in body and live.get(o['key']) is not o['on']]
            if 'notify' in change:
                result['undo_notify'] = {'was': before, 'now': change['notify']}
            return result

    def answer_options(self, body):
        """POST /api/setup/options/answer {"answer": "keep" or "off"}: the one-time question to an earlier install. The
        first answer counts. A later one changes nothing and gets "took": false."""
        answer = body.get('answer') if isinstance(body, dict) else None
        if answer not in options_mod.ANSWERS:
            raise HttpError(400, 'the answer is ' + ' or '.join(options_mod.ANSWERS))
        with self.prefs_lock:
            ask = options_mod.asked(self._prefs_raw())
            if ask:
                self._set_prefs({k: False for k in ask} if answer == 'off' else {}, answered=True)
            return dict(self.setup_options(), took=bool(ask))

    def _remember(self, body):
        """The New sheet opens with the setup used last."""
        try:
            last = self.flag_set({k: body.get(k) for k in ('model', 'effort', 'mode', 'flags', 'other', 'account')})
            with self.prefs_lock:
                raw = self._prefs_raw()
                self._save_json('prefs.json', dict(raw, **dict(self.prefs(raw), last=last)))
        except durable.Broken:
            pass  # prefs.json was lost: only a save in Settings starts it again
        except Exception:
            log('could not remember the setup: ' + traceback.format_exc(limit=1))

    # ---- server-side jobs: the request is taken at once and finished here, so the app can be closed right away.
    # The machine is reached with retries, the launch is watched to the end, and a push says how it went.
    def _jobs_save(self):  # caller holds jobs_lock
        now, told = self.clock(), self.feat.told_since()  # what the queue and the sent tasks couldn't hear yet stays
        # The phone retries the same message ID for up to 23 hours, including
        # answers and resumes that have no independent helper-side receipt.
        def retention(job):
            said = (job.get('plan') or {}).get('said')
            if isinstance(said, list) and any(isinstance(x, dict) and x.get('personal') and x.get('id') for x in said):
                return 86400
            return JOB_KEEP

        for jid in [k for k, j in self.jobs.items() if told is not None and j.get('finished') and now - max(j['finished'], told) > retention(j)
                    and not (j.get('kind') == 'continue' and j.get('unclear') and j.get('want'))]:
            del self.jobs[jid]
        try:
            # Older homes resume only numeric wait_from values. Keep the same
            # key so restoring a backup still strips permission to resume.
            saved = self.jobs.copy()
            for jid, j in self.jobs.items():
                if isinstance(j.get('wait_from'), (float, int)) and not j.get('started') and j.get('state') == 'queued':
                    plan = j.get('plan') or {}
                    req = plan.get('req')
                    codex = req.get('codex') if isinstance(req, dict) else None
                    if plan.get('after_approval') or (isinstance(codex, dict) and codex.get('approval')):
                        saved[jid] = dict(j, wait_from={'approval': j['wait_from']})
            self.jobs_mem.save(saved)
            self._jobs_unsaved = self._jobs_uncertain = False
            return True
        except OSError as exc:
            self._jobs_uncertain = isinstance(exc, durable.Unsure) or getattr(self, '_jobs_uncertain', False)
            self._jobs_unsaved = True
            log('could not save jobs: ' + traceback.format_exc())
            return False

    def _set(self, jid, **kw):
        with self.jobs_lock:
            j = self.jobs[jid]
            # ACP can wait for another turn without passing through _wait_idle.
            # Claim dispatch in the same write as out, serialized with Cancel.
            if kw.get('out') is not None and (j.get('plan') or {}).get('in_turn'):
                if j.get('cancel'):
                    raise HttpError(409, 'Cancelled. Nothing was changed.')
                kw['started'] = True
            changed = {k for k in kw if k not in j or j[k] != kw[k]}
            moved = j.get('live') and changed & {'step', 'note', 'state'}
            j.update(kw)
            # A job that waits for hours is looked at every few seconds.
            saved = self._jobs_save() if changed or self._jobs_unsaved else True
            seen = dict(j) if changed & {'step', 'note'} else None
        if seen:
            self.trace.step(jid, seen)
        if moved:
            threading.Thread(target=self._live, args=(jid,), daemon=True).start()
        return saved

    LIVE_STEPS = {'sent': (0.1, 'Sending'), 'retrying': (0.1, 'Trying to reach the computer'), 'waiting': (0.15, None),
                  'choosing': (0.15, 'Picking a computer'), 'queued': (0.3, 'Queued on the computer'),
                  'handoff': (0.4, 'Writing the handoff'), 'gather': (0.2, "Gathering the thread's chats"),
                  'summary': (0.4, 'Writing the summary, about a minute'), 'starting': (0.65, 'Starting the new chat'),
                  'running': (0.7, 'Starting Claude')}

    @staticmethod
    def _handover_target(j, hide=False):
        if hide:
            return 'another agent or model'
        req = (j.get('plan') or {}).get('req') or {}
        model = req.get('model') or (req.get('codex') or {}).get('model')
        agent = AGENT_LABELS.get(req.get('agent'))
        return model or agent or 'another agent or model'

    def live_state(self, j):
        """A job as the iPhone app's Live Activity draws it (JobActivityAttributes.ContentState). With "Hide text" on it
        names no chat and no computer."""
        hide = self.prefs()['hide_alert_text']
        if j.get('state') == 'done':
            sid = j.get('sid')
            link = f'switchboard://session/{"-" if hide else j["machine"]}/{sid}' if sid and SID_RE.fullmatch(sid) else None
            where = 'another computer' if hide else self._label(j['machine'])
            if j.get('unchecked'):
                return {'step': "Couldn't verify the chat. Check Chats.", 'progress': 1.0,
                        'done': True, 'unchecked': True, 'failed': False, 'link': link}
            return {'step': (not hide and j.get('name')) or DONE_TITLES[j['kind']].format(where=where, target=self._handover_target(j, hide=hide)), 'progress': 1.0,
                    'done': True, 'failed': False, 'link': link}
        if j.get('state') == 'error':
            step = FAIL_TITLES[j['kind']] if hide else (j.get('error') or 'Something went wrong.')[:120]
            return {'step': step, 'progress': 1.0, 'done': False, 'failed': True, 'link': None}
        frac, word = self.LIVE_STEPS.get(j.get('step'), (0.2, None))
        return {'step': (word or (not hide and j.get('note')) or 'Waiting for its work to finish')[:120], 'progress': frac, 'done': False,
                'failed': False, 'link': None}

    def _live(self, jid):
        if not self.live_pusher:
            return
        self.phones.sync_quietly(log)
        with self.jobs_lock:
            j = dict(self.jobs.get(jid) or {})
        if self._is_chat_message(j) and not self.prefs()['chat_notify']:
            return
        tok = j.get('live')
        if not tok:
            return
        end = j.get('state') in ('done', 'error')
        # The push that ends the activity matters most: missed, the Lock Screen shows "Starting..." for hours. It
        # is tried a few times before the token is let go. live_pusher answers True (the token is gone), 'retry'
        # (Apple was not reached, or said to come back), or anything else (sent).
        for wait in (*LIVE_END_RETRY, None) if end else (None,):
            if (self.jobs.get(jid) or {}).get('live') != tok:
                return  # its phone was removed, or it gave a newer token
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
            # A due message can wait for a remote helper. Share one worker across
            # refreshes, with a trailing pass for polls completed during a tick.
            with self._refresh_cv:
                if self._queue_worker:
                    self._queue_again = True
                else:
                    threading.Thread(target=self._refresh_queue, daemon=True).start()
                    self._queue_worker = True
        finally:
            with self._refresh_cv:
                self._refresh_on, self._refresh_done = False, mine  # also when it failed: nobody waits for ever
                self._refresh_cv.notify_all()

    def _refresh_queue(self):
        while True:
            try:
                self.feat.later.tick()
            except Exception:
                log('queue failed: ' + traceback.format_exc())
            with self._refresh_cv:
                if not self._queue_again:
                    self._queue_worker = False
                    return
                self._queue_again = False

    def jobs_open(self):
        """Whether the list of jobs is what jobs.json holds (durable.Memory). Called with no lock held: the first time
        it is, at the start or when the file opens at last, what the jobs were in the middle of goes on."""
        with self.jobs_lock:
            if not self.jobs_mem.open():
                return False
            new, self._jobs_new = self._jobs_new, False
        if new:
            self.feat.later.recover()
            try:
                self.feat.started.backfill()  # start jobs still on record say who started their chats
            except Exception:
                log('started: ' + traceback.format_exc(limit=2))
            if self._carry:
                self.carry_on()
        return True

    def need_jobs(self):
        if not self.jobs_open():
            raise HttpError(503, "Switchboard couldn't read its task list. Nothing started or changed. Wait a moment and try again.")

    def _take_jobs(self, jobs, status):  # under jobs_lock
        """After a restart: keep watching launches already handed to a machine, and go on waiting with the ones that
        had only waited for their chat. A start that was on its way is looked up there by the id picked for it (_landed).
        Any other that was may have reached its machine, so it is not sent again: it ends here, the words say so, and
        `untold` keeps what is owed about it. carry_on starts all of it."""
        if not self.jobs_mem.loaded:
            if not self.jobs_mem.late:
                log('jobs.json could not be opened: no job is taken until it opens')
            self.jobs = {}  # (an older copy would be a step behind)
            return
        # A file that is empty or cut short is put aside and the list starts over (durable.load; there is no copy to go
        # back to). One that is there and will not open is left as it is, and read again (jobs_open).
        path, jobs = self.jobs_mem.path, jobs or {}
        if status in (durable.RECOVERED, durable.BROKEN):
            log('jobs.json could not be read: the file is kept beside it, and the list of jobs starts over'
                if status == durable.BROKEN else 'jobs.json could not be read: a copy beside it is in use')
        if not all(isinstance(k, str) and job_ok(j) for k, j in jobs.items()):
            # A file edited by hand never stops the server from starting: what can be read is kept, and the file as
            # it was is put aside.
            log(f'jobs.json could not be read in full: kept as {durable.aside(path) or "it was"}')
            jobs = {k: j for k, j in jobs.items() if isinstance(k, str) and job_ok(j)}
        for j in jobs.values() if self.jobs_mem.late else ():
            if j.get('live') and self.phones.is_removed(j.get('live_device')):
                j.pop('live')  # its phone was removed while the file would not open
        now, num = self.clock(), lambda x: x if isinstance(x, (int, float)) else 0
        self.jobs = jobs
        for jid, j in self.jobs.items():
            if j.get('state') in ('done', 'error'):
                continue
            if isinstance(j.get('wait_from'), dict) and 'approval' in j['wait_from']:
                j['wait_from'] = j['wait_from']['approval']
            if isinstance(j.get('inner'), str) and now - (num(j.get('inner_at')) or num(j.get('created'))) < WATCH_FOR:
                self._resume.append((self._rewatch, jid))
                continue
            if (status != durable.RECOVERED and j.get('kind') == 'message' and j.get('out', True) is None and not j.get('cancel')
                    and not j.get('inner') and 0 <= now - num(j.get('created')) < 86400
                    and any(isinstance(x, dict) and self._patient(x) for x in ((j.get('plan') or {}).get('said') or []))):
                j['started'] = False
                for k in ('attach_at', 'attach_from', 'attach_over', 'attach_close'):
                    j.pop(k, None)
                plan = j['plan']
                plan.pop('tried_attach', None)  # Enter was never pressed
                # Older versions put the deferred job ahead of an ordinary send.
                if not plan.get('wait_awake') and isinstance(plan.get('after_messages'), list):
                    for key in list(plan['after_messages']):
                        other = self.jobs.get(key, {}) if isinstance(key, str) else {}
                        if (other.get('kind') == 'message' and other.get('state') not in ('done', 'error')
                                and (other.get('plan') or {}).get('wait_awake') and not other.get('started')
                                and isinstance(other['plan'].get('after_messages', []), list)
                                and other.get('out', True) is None and not other.get('inner')):
                            plan['after_messages'].remove(key)
                            other['plan'].setdefault('after_messages', []).append(jid)
                self._resume.append((self._drive, jid))
                continue
            # _reach saves out before sending. Only a recent, explicitly unsent
            # start from this version can resume the original submission.
            if (j.get('kind') == 'start' and j.get('request_receipt') and j.get('out', True) is None
                    and not j.get('cancel') and not j.get('inner') and not j.get('want')
                    and j.get('state') == 'queued' and not (j.get('plan') or {}).get('wait_idle')
                    and 0 <= now - num(j.get('created')) < ONCE_KEEP):
                self._resume.append((self._drive, jid))
                continue
            # wait_from is only there when the server that wrote it also wrote down `started` (_go)
            waited = (j.get('plan') or {}).get('wait_idle') and num(j.get('wait_from')) and not j.get('started') and not j.get('inner')
            if waited and not j.get('cancel') and now <= (num(j.get('wait_to')) or num(j['wait_from']) + CHILD_WAIT):
                self._resume.append((self._drive, jid))
                continue
            sent = not waited and (j.get('inner') or j.get('out', True))  # (no `out` at all: from a server that didn't write it down)
            if sent and not j.get('inner') and isinstance(j.get('want'), str) and num(j.get('out')):
                self._resume.append((self._rewatch, jid))
                continue
            maybe = bool(sent) and j.get('step') != 'handoff'  # (as _maybe_sent)
            j.update(state='error', step='error', finished=now, maybe_sent=maybe, error=self._unsent(j, maybe) + (
                'Cancelled. Nothing was changed.' if waited and j.get('cancel') else
                'It waited too long while Switchboard was off, so nothing changed. Try again.' if waited else
                self._maybe(j) if sent else
                'Switchboard restarted before this reached the computer. Check the list, then try again.'),
                unclear=bool(sent), unsent=not (sent or waited))  # (what the queue goes by, as in _refused)
            if not j.get('cancel') and not (j['unsent'] and j.get('start_id')):  # one from the queue waits again
                j['untold'] = True
        self._jobs_save()

    def carry_on(self):
        """Once notifications can go out (main): the jobs a restart interrupted go on, and what it ended is told."""
        self._carry = True
        if not self.jobs_open():
            return  # when it opens
        with self.jobs_lock:
            over = {jid: dict(j) for jid, j in self.jobs.items() if j.get('state') in ('done', 'error')}
        resume, self._resume = self._resume, []
        for run, jid in resume:
            threading.Thread(target=run, args=(jid,), daemon=True).start()
        for jid, j in over.items():
            if j.get('live'):  # its Live Activity still shows it under way
                threading.Thread(target=self._live, args=(jid,), daemon=True).start()
            if j.get('untold'):
                try:
                    self._tell(j)
                except Exception:
                    log('could not tell about a job: ' + traceback.format_exc(limit=2))
                with self.jobs_lock:
                    if jid in self.jobs:
                        self.jobs[jid].pop('untold', None)
                        self._jobs_save()

    @staticmethod
    def _maybe(j):
        return (('No answer came when this was sent' if j.get('no_answer') else 'Switchboard restarted while this was being sent') +
                ', so it may have gone through. ' +
                ('Ask the user before you send the task again.' if (j.get('plan') or {}).get('sent') else
                 'Check the list before you try again.'))

    @staticmethod
    def _unsent(j, maybe):
        """What became of the messages that a failed job was to carry, to say before the reason (maybe: _maybe_sent)."""
        n = len((j.get('plan') or {}).get('said') or []) or int(j.get('kind') == 'message')
        if not n or j.get('kind') not in ('continue', 'message') or j.get('cancel'):
            return ''
        return f"Your message{'s' if n > 1 else ''} " + ('may not have been' if maybe else "weren't" if n > 1 else "wasn't") + ' sent. '

    @staticmethod
    def _maybe_sent(j, res):
        """A job failed: can its message have reached a chat all the same? Yes once its computer took the start, unless
        that computer says that Claude never started (`unstarted`; an older helper doesn't say). Never while a move was
        still at the old chat's notes, which are a job of their own."""
        return j.get('step') != 'handoff' and bool(res.get('unclear') or (j.get('inner') and res.get('unstarted') is not True))

    def _landed(self, jid, j):
        """The server ended while a start was on its way, or no answer came to one: did it reach its computer? Its job's id there, or an HttpError
        that says what is known. Only "unknown job" from that computer is a no: it has then called the id off (drop), so
        a start that is still on its way, or waits in a computer that sleeps, is refused when it comes."""
        name, began = j['machine'], self.clock()
        while True:
            asked = self.clock()
            try:
                self._call(name, {'verb': 'job', 'id': j['want'], 'drop': True}, timeout=30)
                self._set(jid, inner=j['want'], inner_at=self.clock())
                return j['want']
            except HttpError as e:
                if e.code == 400 and str(e) == 'unknown job':
                    if asked - j['out'] > LAND_KEEP:
                        break
                    self._set(jid, start_id=None)  # this id is called off: the next try needs another
                    raise HttpError(502, f"The request didn't reach {self._label(name)}. Check its connection and try again." if j.get('no_answer') else
                                    f'Switchboard restarted before this reached {self._label(name)}. Try again.')
            if self.clock() - began > WATCH_FOR:
                break
            self.sleep(self.poll_every)
        err = HttpError(502, self._maybe(j))
        err.maybe_delivered = True
        raise err

    @staticmethod
    def new_job():
        return 's-' + uuid.uuid4().hex[:12]

    def _submit(self, kind, machine, plan, title, jid=None, start_id=None):
        """jid: an id written down for the launch before it goes out. start_id: it's from the queue, so no app follows it,
        and this is the id its computer knows the start by, the same for every try (_reach)."""
        if kind == 'message' and any(x.get('wait_awake') for x in plan.get('said', [])):
            plan = dict(plan, wait_idle=True, wait_awake=True)
        jid = jid or self.new_job()
        now = self.clock()
        req = (plan or {}).get('req') or {}
        self.need_jobs()
        with self.jobs_lock:
            if kind == 'continue':
                src, sid, rid = plan['src'], plan['sid'], plan.get('request_id')
                for other, j in self.jobs.items():
                    if j.get('kind') != 'continue':
                        continue
                    jp = j.get('plan') or {}
                    same_rid = bool(rid and jp.get('request_id') == rid)
                    same_plan = self._continued(jp) == self._continued(plan)
                    if same_rid and not same_plan:
                        raise HttpError(409, 'This request was for a different move. Check the chat list first.')
                    if j.get('unclear') and j.get('want') and (jp.get('src'), jp.get('sid')) == (src, sid):
                        if not same_plan:
                            raise HttpError(409, 'The earlier move may have started. Check its destination first.')
                        # Retry only the status lookup, even after a restart or a long outage.
                        if j.get('state') == 'error' and j.get('out'):
                            previous = dict(j)
                            j.update(state='running', step='starting', watched=now)
                            for key in ('finished', 'error', 'unclear', 'maybe_sent'):
                                j.pop(key, None)
                            self._jobs_save()
                            try:
                                threading.Thread(target=self._rewatch, args=(other,), daemon=True).start()
                            except RuntimeError:
                                j.clear()
                                j.update(previous)
                                self._jobs_save()
                        return {'ok': True, 'job': other, 'machine': 'server'}
                    if same_rid and j.get('state') != 'error' and not j.get('cancel'):
                        return {'ok': True, 'job': other, 'machine': 'server'}
            if start_id and kind in ONE_JOB and any(j.get('state') not in ('done', 'error') and self._chat_of(j.get('kind'), j.get('machine'), j.get('plan'))
                                                    == self._chat_of(kind, machine, plan) for j in self.jobs.values()):
                raise HttpError(502, 'This chat is doing something else right now.')  # never added to that: the queue waits for it
            for x in (plan or {}).get('said') or ():
                old = self._sent_before(machine, req.get('sid'), x['id'], x['text'])
                if old:  # sent twice at the same moment
                    return old
            # Claim the displayed question once, including ACP jobs which skip _one_job.
            # The next text is an ordinary message behind the first, never a competing answer.
            if kind == 'message' and plan.get('said'):
                turn = plan['said'][0]
                question = turn.get('answer_first')
                if question and any(
                        other.get('kind') == 'message' and other.get('state') not in ('done', 'error')
                        and not other.get('cancel') and other['machine'] == machine
                        and other['plan']['req'].get('sid') == req['sid']
                        and any(t.get('answer_first') == question for t in other['plan'].get('said', []))
                        for other in self.jobs.values()):
                    turn.pop('answer_first')
            same = self._one_job(kind, machine, plan, title) if kind in ONE_JOB and req.get('verb') != 'say' else None
            if same:
                return same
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
                            before = dict(j)
                            j['go'] = True
                            self._save_edit(j, before)
                        return {'ok': True, 'job': other, 'machine': 'server'}
            if (plan or {}).get('in_turn') and req.get('verb') == 'say':
                # Record dependencies while the queue is locked. The clock can repeat or go backwards.
                plan['after_changes'] = [key for key, other in self.jobs.items()
                                         if other.get('state') not in ('done', 'error') and (other.get('plan') or {}).get('in_turn')
                                         and other['plan']['req']['verb'] == 'resume'
                                         and self._chat_of(other['kind'], other['machine'], other['plan']) == (machine, req['sid'])]
                # ACP orders all immediate sends together, including voice. Otherwise
                # deferred -> typed -> voice -> deferred can wait in a circle.
                if kind == 'message' and not plan['after_changes'] and not plan.get('wait_awake'):
                    plan['passes'] = [key for key, other in self.jobs.items()
                                      if other.get('kind') == 'message' and other.get('state') not in ('done', 'error')
                                      and not other.get('cancel') and other['plan'].get('wait_awake')
                                      and not other.get('started') and other.get('out') is None and not other.get('inner')
                                      and self._chat_of('message', other['machine'], other['plan']) == (machine, req['sid'])]
            self.feat.library.plan_tools(kind, machine, plan)  # the tools the chat starts with
            self.jobs[jid] = {'kind': kind, 'machine': machine, 'plan': plan, 'title': title, 'state': 'queued',
                              'step': 'sent', 'created': now, 'watched': 0 if start_id else now, 'out': None}
            # Reverse only the dependency on an explicitly deferred message. Save both together.
            for deferred in (plan or {}).pop('passes', []):
                self.jobs[deferred]['plan'].setdefault('after_messages', []).append(jid)
            receipt = getattr(self.start_receipt, 'current', None)
            if receipt and kind == 'start':
                self.jobs[jid]['request_receipt'] = receipt
            if start_id:
                self.jobs[jid]['start_id'] = start_id
            if (plan or {}).get('wait_idle'):
                self.jobs[jid]['wait_from'] = now
            if not self._jobs_save():
                self.jobs.pop(jid)
                self._check_job_disk()
                raise HttpError(507, "Couldn't save this request. Nothing was sent. Check storage and try again.")
            # _drive takes jobs_lock first. Don't let a second caller join a job
            # until we know there is a thread to run it.
            try:
                threading.Thread(target=self._drive, args=(jid,), daemon=True).start()
            except RuntimeError:
                self.jobs.pop(jid)
                if not self._jobs_save():
                    self._jobs_uncertain = True
                    self._check_job_disk()
                raise HttpError(503, "Couldn't start the request. Nothing was sent. Try again shortly.")
        return {'ok': True, 'job': jid, 'machine': 'server'}

    @staticmethod
    def _chat_of(kind, machine, plan):
        """(computer, chat) a job is about: a move is submitted for the computer it goes to."""
        plan = plan or {}
        return (plan.get('src'), plan.get('sid')) if kind == 'continue' else (machine, (plan.get('req') or {}).get('sid'))

    def _check_job_disk(self):
        if getattr(self, '_jobs_uncertain', False):
            error = HttpError(503, "Couldn't confirm what was saved. Check the chat and waiting requests before trying again.")
            error.maybe_delivered = True
            raise error

    def _save_edit(self, job, before):  # caller holds jobs_lock
        if not self._jobs_save():
            job.clear()
            job.update(before)
            self._check_job_disk()
            raise HttpError(507, "Couldn't save that change. The previous request still stands. Check storage and try again.")

    def _one_job(self, kind, machine, plan, title):  # caller holds jobs_lock
        """A chat has one relaunch, message, move or compact on its way at a time: two that went would be two copies of
        it. The answer to a new request that belongs to a job there already is, or None. While that job only waits for
        the chat's work, what is asked adds up in it (_add_up). The same request again is the same job."""
        chat = self._chat_of(kind, machine, plan)
        for jid, j in self.jobs.items():
            if j.get('kind') not in ONE_JOB or j.get('state') in ('done', 'error') or j.get('cancel') \
                    or self._chat_of(j['kind'], j['machine'], j.get('plan')) != chat:
                continue
            incoming = (plan or {}).get('said') or []
            earlier = j['plan'].get('said') or []
            if (kind == j['kind'] == 'message' and incoming and not plan.get('wait_awake')
                    and (incoming[0].get('personal') or incoming[0].get('owned_send'))):
                if (j['plan'].get('wait_awake') and not j.get('started')
                        and j.get('out') is None and not j.get('inner')):
                    plan.setdefault('passes', []).append(jid)
                    continue
                # Each send of a person or a chat owns a receipt, including while its predecessor is already launching.
                plan.setdefault('after_messages', []).append(jid)
                continue
            if (kind == 'message' and incoming and incoming[0].get('owned_send') and plan.get('wait_idle')
                    and (j['kind'] == 'compact' or (j['kind'] == 'relaunch' and j.get('started')
                         and not (j['plan']['req'].get('codex') or {}).get('approval')))):
                # Keep the addressed sid even when compact creates a separate summary chat.
                plan.setdefault('after_messages', []).append(jid)
                if j['kind'] == 'relaunch':
                    plan['after_switch'] = jid
                continue
            if any(x.get('answer_first') for x in earlier) or any(x.get('answer_first') for x in incoming):
                raise HttpError(409, 'A reply is being delivered to this chat.')
            pending_approval = ((j['plan'].get('req') or {}).get('codex') or {}).get('approval')
            if pending_approval and kind == 'message' and plan.get('said'):
                # Separate receipts. The message keeps its own wake and delivery rules.
                plan['after_approval'] = jid
                continue
            if (plan or {}).get('wait_awake') or (j.get('plan') or {}).get('wait_awake'):
                raise HttpError(409, 'A request is waiting for this chat. Cancel it or let it finish first.')
            if (plan or {}).get('in_turn') and (j.get('plan') or {}).get('in_turn') and j['plan']['req']['verb'] == 'say':
                continue  # an Antigravity or OpenCode chat takes both, one after the other (_in_turn)
            waits, out = (j.get('plan') or {}).get('wait_idle') and not j.get('started'), {'ok': True, 'job': jid, 'machine': 'server'}
            if 'compact' in (kind, j['kind']):  # it opens another chat from the whole thread: nothing adds to that
                if kind != j['kind']:
                    raise HttpError(409, f"This chat is waiting to be {ONE_JOB[j['kind']]}. Try again when that's done, or cancel it." if waits
                                    else f"This chat is already being {ONE_JOB[j['kind']]}. Try again when that's done.")
                return out
            if 'handover' in (kind, j['kind']):  # nor to this: another agent takes over
                if kind != j['kind'] or self._handed(plan) != self._handed(j['plan']):
                    raise HttpError(409, f"This chat is waiting to be {ONE_JOB[j['kind']]}. Try again when that's done, or cancel it." if waits
                                    else f"This chat is already being {ONE_JOB[j['kind']]}. Try again when that's done.")
                if waits and not plan.get('wait_idle'):
                    before = json.loads(json.dumps(j))
                    j['go'] = True
                    j['plan']['req']['handover'].update({'cut': True} if plan['req']['handover'].get('cut') else {})
                    self._save_edit(j, before)
                return out
            before = json.loads(json.dumps(j))
            new = self._add_up(j, kind, machine, plan)
            if new:
                if not waits:
                    raise HttpError(409, f"This chat is already being {ONE_JOB[j['kind']]}. Try again when that's done.")
                kind, machine, p, note = new
                self.feat.library.plan_tools(kind, machine, p)
                now = self.clock()
                # wait_idle stays on the plan: _drive is in the wait, and `go` is what ends it
                j.update(kind=kind, machine=machine, plan=dict(p, wait_idle=True), title=title, watched=now, wait_from=now)
                if note:
                    out['note'] = note
            if waits and not plan.get('wait_idle'):
                j['go'] = True
                if plan.get('now') and (j['plan'].get('req') or {}).get('message'):
                    j['plan']['req']['cut'] = True  # "now" was said knowing what it stops
            self._save_edit(j, before)
            return out

    def _add_up(self, j, kind, machine, plan):
        """(kind, machine, plan, note) of a waiting job with one more request in it, or None when it asks for nothing
        new. Each job keeps the changes asked for in their order (`changes`) and the messages (`said`), so the newest
        value wins for one setting and every other one stays. A move takes both along to the new chat."""
        old = json.loads(json.dumps(j['plan']))
        if any(((p.get('req') or {}).get('codex') or {}).get('approval') for p in (old, plan)):
            if old == plan:
                return None
            raise HttpError(409, 'Let the pending change finish before changing Codex approvals or sending a message.')
        if (old.get('req') or {}).get('model_once') or (plan.get('req') or {}).get('model_once'):
            if old == plan:
                return None
            raise HttpError(409, 'A change is waiting. Let it finish before changing the next message.')
        changes, said, note = old.get('changes') or [], old.get('said') or [], None
        if kind == 'continue':
            p = {k: v for k, v in plan.items() if k not in ('changes', 'said')}
            if j['kind'] == 'continue':
                same_target = p.get('dst_agent') == old.get('dst_agent') and p.get('account') == old.get('account')
                if not p.get('model') and same_target:
                    p['model'] = old.get('model')
                where = ('dst', 'folder', 'account', 'create', 'trust', 'dst_agent', 'mode', 'carry_work', 'allow_ignored')
                if all(p.get(k) == old.get(k) for k in (*where, 'model')):
                    return None
                if any(p.get(k) != old.get(k) for k in where):
                    note = f"This replaces the move to {self._label(old['dst'])} that was waiting."
            if p.get('model') and changes:
                changes.append({'model': p['model']})
            return kind, machine, dict(p, changes=changes, said=said), note
        more, new = plan.get('changes') or [], plan.get('said') or []
        text = '\n\n'.join(x['text'].strip() for x in said)
        if len(text) + sum(len(x['text']) + 2 for x in new) > SAY_MAX and said and new:
            raise HttpError(409, 'Another message is waiting for this chat, and together they are too long. Send this one after it.')
        if j['kind'] == 'continue':
            if not new and more == changes[-1:]:
                return None
            return 'continue', j['machine'], dict(old, changes=changes + more, said=said + new), None
        req = dict(old['req'])
        for c in more:
            try:
                req['flags'] = flags_mod.put(req.get('flags') or [], c)
            except flags_mod.FlagError as e:
                raise HttpError(400, str(e))
            req.update({k: c[k] for k in ('model', 'effort', 'computer') if k in c})
        if req == old['req'] and not new:
            return None
        if any(c.get('computer') is True for c in more) and said:
            req['carry_at'] = len(text)  # a chat that asked for computer use is told it has it, after what was said before
        if new:
            if not said and any(c.get('computer') is True for c in changes):
                req['carry_at'] = 0
            said = said + new
            req.update(message=True, cut=req.get('cut') is True,
                       prompt='\n\n'.join(x['text'].strip() for x in said) if len(said) > 1 else said[0]['text'])
        return 'message' if said else kind, machine, dict(old, req=req, changes=changes + more, said=said), None

    def _in_turn(self, jid):
        """An Antigravity or OpenCode chat takes its messages and the changes of its model in the order they were asked for, also when one of them
        has to be tried again. A message whose change of the model didn't go through isn't sent: it was meant for that model."""
        with self.jobs_lock:
            me = self.jobs[jid]
            chat = self._chat_of(me['kind'], me['machine'], me['plan'])
            before = []
            changes = me['plan'].get('after_changes', [])
            if any(k not in self.jobs for k in changes):
                raise HttpError(409, "Couldn't check the model change. Your message wasn't sent. Check the chat and try again.")
            for k, j in self.jobs.items():
                if k == jid:
                    break
                p = j.get('plan') or {}
                if p.get('wait_awake') and jid in p.get('after_messages', []):
                    continue  # this deferred message now follows us
                if p.get('in_turn') and (j.get('state') not in ('done', 'error') or k in changes) \
                        and self._chat_of(j['kind'], j['machine'], p) == chat:
                    before.append(k)
        waiting = None
        for k in before:
            while True:
                with self.jobs_lock:
                    if self.jobs[jid].get('cancel'):
                        raise HttpError(409, 'Cancelled. Nothing was changed.')
                    j = dict(self.jobs.get(k) or {'state': 'error' if k in changes else 'done'})
                if j.get('state') == 'error' and k in changes:
                    raise HttpError(409, "Couldn't change the model. Your message wasn't sent. Choose a model and try again.")
                if j.get('state') in ('done', 'error') or (j.get('inner') and k not in changes):
                    break
                if waiting != k:
                    self._set(jid, step='waiting', note='Waiting for the model change.' if k in changes else 'Sending the previous message.')
                    waiting = k
                self.sleep(min(self.poll_every, QUICK_POLL))

    def _reach(self, jid, name, req):
        """One machine call; an unreachable machine gets a few more tries before the job gives up. A call that went
        out and got no answer (a timeout, a hub link that dropped mid-call) is never sent again: the machine may have
        queued the launch already, and a second copy is a second chat. That it is going out is saved first, and a start
        gets its job's id from here, so a server that restarts meanwhile can ask what became of it (_take_jobs)."""
        mark = {}
        if req.get('verb') == 'start':
            self._check_start_action(name, req.get('agent') or 'claude')
        if req.get('verb') == 'start' and req.get('agent') in tuple(fleet_mod.ACP) and req['agent'] not in ((self.fleet.state.get(name) or {}).get('features') or []):
            self._sure_acp(name, req['agent'])  # (one that waited, and its computer has an older helper now)
        with self.jobs_lock:
            j = self.jobs.get(jid) or {}
            kept = j.get('start_id') or (j.get('plan') or {}).get('want')
        if (req.get('verb') in ('start', 'say') or (req.get('verb') == 'import_chat' and req.get('stage') != 'chunk')) \
                and 'start_id' in ((self.fleet.state.get(name) or {}).get('features') or []):
            mark = {'want': kept or os.urandom(6).hex(), 'machine': name}
            req = dict(req, job=mark['want'])
        for wait in (*self.retry_waits, None):
            if req.get('verb') == 'resume' and (req.get('codex') or {}).get('approval'):
                state = self.fleet.state.get(name) or {}
                if ('codex_restart_approval' not in (state.get('features') or [])
                        or not fleet_mod.allows_control(state, 'codex', 'relaunch')):
                    raise HttpError(409, 'Codex approvals are no longer available on this computer.')
            if req.get('wait_awake'):
                features = (self.fleet.state.get(name) or {}).get('features') or []
                if 'wait_awake' not in features or (req.get('verb') == 'say' and 'acp_wait_awake' not in features):
                    raise HttpError(409, 'Update the chat computer first. Nothing was sent.')
            if req.get('verb') not in AGAIN_OK:
                if not self._set(jid, out=self.clock(), **mark):  # after a restart it would look as if this never went out
                    raise HttpError(507, f"Your home computer couldn't save the request. Nothing was sent to {self._label(name)}. "
                                         "Check the home computer's storage and try again.")
            try:
                reply = self._call(name, req)
                verb = req.get('verb')
                if (verb == 'resume' and req.get('queue_if_busy') and reply.get('still_busy') is True
                        and reply.get('before_send') is True and 'job' not in reply):
                    return reply
                if (verb in ('start', 'resume', 'fresh', 'handoff', 'compact')
                        or (verb == 'import_chat' and req.get('stage') != 'chunk')
                        or (verb == 'say' and mark)):
                    ticket = reply.get('job')
                    if not isinstance(ticket, str) or not ticket.strip():
                        err = HttpError(502, f"{self._label(name)} didn't return a job ID.")
                        err.maybe_delivered = True
                        raise err
                return reply
            except HttpError as e:
                again = req.get('verb') in AGAIN_OK  # asking twice changes nothing there
                if e.code == 502 and (e.maybe_delivered or '(timed out)' in str(e)) and not again:
                    err = HttpError(502, f'{e} It may have gone through anyway: check the list before trying again.')
                    err.maybe_delivered = True
                    raise err
                if e.code != 502 or wait is None:
                    raise
                # A definite connection failure is still unsent during the backoff.
                pending = j.get('kind') == 'message' and req.get('verb') in ('resume', 'say')
                self._set(jid, step='retrying', note=str(e), **({'out': None} if pending else {}))
                self.sleep(wait)

    def _watch(self, jid, name, inner, step=None, voice=False):
        key = (name, inner)
        with self.jobs_lock:
            share = self.jobs.get(jid, {}).get('kind') == 'start' and key not in self._start_polls
            if share:
                self._start_polls[key] = None
        try:
            return self._watch_loop(jid, name, inner, step, voice, share)
        finally:
            if share:
                with self.jobs_lock:
                    self._start_polls.pop(key, None)

    def _read_start(self, name, inner):
        """Return the status and when it arrived. Another watcher may read it while we sleep."""
        # The first watcher reads the other outstanding tickets on this computer too. No gathering
        # delay. Each watcher consumes its own answer once. Older helpers ignore the optional list.
        key = (name, inner)
        with self.jobs_lock:
            pending = self._start_polls[key]
            if pending is None:
                single = self._single_reads.get(name)
                others = {} if single is not None and self.clock() < single else {
                    k: Future() for k, v in self._start_polls.items() if k != key and k[0] == name and v is None}
                self._start_polls.update(others)
                self._start_polls[key] = True  # this watcher is already reading its own ticket
        try:
            if pending is not None:
                result = pending.result()
                if result is not None:
                    return result
                return self._call(name, {'verb': 'job', 'id': inner}, timeout=30), self.clock()
            req = {'verb': 'job', 'id': inner}
            if others:
                req['also'] = [k[1] for k in others]
            rows, received = {}, None
            try:
                answer = self._call(name, req, timeout=30)
                received = self.clock()
                extra = answer.pop('also', None)
                if isinstance(extra, dict):
                    rows = extra
                elif others and answer.get('ok') is True:
                    # Old helpers ignore also. Recheck periodically in case of an upgrade.
                    with self.jobs_lock:
                        self._single_reads[name] = received + 300
                return answer, received
            finally:
                for (_, ticket), future in others.items():
                    row = rows.get(ticket)
                    future.set_result((row, received) if isinstance(row, dict) and row.get('ok') is True else None)
        finally:
            with self.jobs_lock:
                self._start_polls[key] = None

    def _watch_loop(self, jid, name, inner, step, voice, share):
        began = self.clock()
        deadline = began + WATCH_FOR
        while True:
            received = None
            try:
                if share:
                    r, received = self._read_start(name, inner)
                else:
                    r = self._call(name, {'verb': 'job', 'id': inner}, timeout=30)
                if r.get('state') in ('done', 'error'):
                    return r
                progress = step or r.get('step') or r.get('state') or 'queued'
                note = r.get('note') if isinstance(r.get('note'), str) else None
                if self.jobs.get(jid, {}).get('kind') == 'message' and self.clock() - began >= 15:
                    # Phones display the explanation on a waiting step. A helper can keep
                    # returning just running/queued for the entire half-hour watch.
                    progress = 'waiting'
                    if not note or note.strip().rstrip('.…') in ('', 'Working', 'Sending', 'Sent'):
                        note = 'Waiting for the computer to confirm delivery.'
                self._set(jid, state='running' if r.get('state') == 'running' else 'queued',
                          step=progress, **({'note': note} if note is not None else {}))
            except HttpError as e:
                if e.code != 502:
                    return {'state': 'error', 'error': str(e), 'unclear': True}
                # the machine dropped off for a moment; the launch carries on there, so keep watching
                if self.jobs.get(jid, {}).get('kind') == 'message':
                    self._set(jid, step='waiting', note='Waiting for the computer to confirm delivery.')
            if self.clock() > deadline:
                return {'state': 'error', 'error': f'This is taking too long. Check {self._label(name)} in the list in a minute.',
                        'unclear': True}
            elapsed = self.clock() - began
            interval = 0.16 if voice and elapsed < 1 else QUICK_POLL
            delay = min(self.poll_every, interval) if elapsed < QUICK_FOR else self.poll_every
            if received is not None:
                delay = max(0, delay - max(0, self.clock() - received))
            self.sleep(delay)

    def _launch_raced(self, jid, j, res):
        # The launcher can see a new reply even after the helper accepted a ticket.
        if (j['kind'] != 'message' or res.get('state') != 'error' or res.get('unclear')
                or res.get('unstarted') is not True or res.get('before_send') is not True
                or res.get('still_busy') is not True or not j['plan'].get('wait_idle')
                or not any(t.get('owned_send') for t in j['plan'].get('said', []))):
            return False
        with self.jobs_lock:
            self.jobs[jid]['plan'].pop('tried_attach', None)
        if not self._set(jid, inner=None, inner_at=None, started=False, out=None, state='queued',
                         step='waiting', note='Waiting for the current reply.'):
            raise HttpError(507, 'Could not save the message.')
        return True

    def _follow(self, jid, j, res):
        """A chat gets a new id each time it is resumed. A message a person sent to the id before that, in the seconds
        until the next list, is refused there before anything starts, with where the chat went (`moved`): it goes on to
        that chat, as the same job. What Switchboard sends by itself stays refused."""
        to, turns, was = res.get('moved'), j['plan'].get('said') or [], j['plan'].get('was') or []
        old = [j['machine'], (j['plan'].get('req') or {}).get('sid')]
        if (j['kind'] != 'message' or res.get('state') != 'error' or res.get('unclear') or j.get('cancel')
                or res.get('unstarted') is not True or res.get('before_send') is not True
                or not turns or not all(t.get('personal') or t.get('voice') for t in turns)
                or not isinstance(to, dict) or to.get('machine') not in self.fleet.state
                or not isinstance(to.get('sid'), str) or not SID_RE.fullmatch(to['sid'])
                or [to['machine'], to['sid']] in [old, *was] or len(was) >= 8):
            return False
        name, sid = to['machine'], to['sid']
        self.fleet.look(name)
        with self.fleet.lock:
            row = next((s for s in self.fleet.state[name].get('sessions') or [] if s.get('sid') == sid), None)
        if (row.get('agent') or 'claude') != 'claude' if row else name != old[0]:
            return False
        with self.jobs_lock:
            plan = self.jobs[jid]['plan']
            plan.update(was=[*was, old], wait_idle=True)
            plan.pop('tried_attach', None)
            plan['req'].update(sid=sid, cut=False)
            if row and not plan.get('changes'):  # as it runs now: the restart may have changed the model
                flags, model, effort = self._runs_with(row)
                plan['req'].update(flags=flags_mod.fit_perm(flags, self.ask_mode(name)), model=model, effort=effort)
            self.jobs[jid].pop('go', None)
        if not self._set(jid, machine=name, inner=None, inner_at=None, started=False, out=None, state='queued',
                         step='waiting', wait_from=self.clock(), note='Waiting for the current reply.'):
            raise HttpError(507, 'Could not save the message.')
        return True

    def _drive(self, jid):
        taptrace.here.job = jid
        while self._drive_once(jid):
            pass

    def _drive_once(self, jid):
        with self.jobs_lock:
            j = json.loads(json.dumps(self.jobs[jid]))
        try:
            if j['machine'] == 'auto':
                j = self.feat.resolve_auto(jid, j)
            turns = j['plan'].get('said') or []
            if len(turns) == 1 and turns[0].get('answer_first'):
                turn = turns[0]
                name, sid = j['machine'], j['plan']['req']['sid']
                # Record the attempt before calling the helper. A lost answer must never
                # become a new turn on HTTP retry, concurrent submission or server restart.
                self._go(jid)
                if not self._set(jid, out=self.clock()):
                    raise HttpError(507, 'Could not save the reply. Nothing was sent.')
                try:
                    done, _ = self._answer_waiting(name, sid, turn['answer_first'], turn['text'].strip(), turn['by'])
                except HttpError as error:
                    if error.maybe_delivered:
                        raise
                    if not (error.extra.get('before_send') or error.code == 502):
                        # An old helper can report failure after delivering the answer.
                        error.maybe_delivered = True
                        raise
                    done = None
                if done:
                    # A card answer need not create a user turn in the transcript.
                    return self._finish(jid, {'state': 'done', 'sid': sid, 'answered': True})
                # Refresh a stale waiting row now. The idle gate still protects a replacement prompt.
                if self._row_status(name, sid) == 'waiting':
                    self._poll_soon(name, 0)
                # Nothing carried the text. The normal job can safely resume after a restart.
                with self.jobs_lock:
                    self.jobs[jid]['plan']['said'][0].pop('answer_first', None)
                    self.jobs[jid].update(started=False, out=None)
                    if not self._jobs_save():
                        raise HttpError(507, 'Could not save the message.')
            if j['plan'].get('wait_idle') or j['plan'].get('after_approval'):
                chat = self._chat_of(j['kind'], j['machine'], j['plan'])
                if self._wait_idle(jid, *chat, lasting_ok=j['kind'] in ('fresh', 'handover')):
                    return self._finish(jid, {'state': 'done', 'sid': chat[1]})
                with self.jobs_lock:
                    j = json.loads(json.dumps(self.jobs[jid]))  # a newer request may have taken its place (_one_job)
            plan, name = j['plan'], j['machine']
            if plan.get('in_turn'):
                self._in_turn(jid)
            if plan.get('wait_awake') and self._message_hold(name, plan['req']['sid']):
                raise HttpError(409, 'The chat changed before delivery. Nothing was sent.')
            if plan.get('said'):
                self.feat.subs.still(name, plan)  # one from a chat: it may have waited since it was allowed
            spoken = False
            if j['kind'] == 'continue':
                name, inner = self._continue_steps(jid, plan)
            elif j['kind'] == 'compact':
                name, inner = self._compact_steps(jid, plan)
            else:
                req = dict(plan['req'])
                turns = plan.get('said') or []
                if req.get('verb') == 'resume' and any(x.get('personal') or x.get('owned_send') for x in turns):
                    req['agreed'] = True
                if req.get('verb') == 'say' and len(turns) == 1 and turns[0].get('owned_send'):
                    req['personal_message'] = True
                if len(turns) == 1 and turns[0].get('voice') and req.get('verb') in ('resume', 'say'):
                    spoken = True
                    req['voice_mid'] = turns[0]['id']
                master = getattr(self.feat, 'master', None)
                if master and req.get('verb') == 'resume' and master.job_of_master(f"{name}/{req.get('sid')}"):
                    req['master_job'] = True
                if plan.get('mkdir') is not None:
                    req['folder'] = self._reach(jid, name, {'verb': 'mkdir', 'folder': plan['mkdir']}).get('folder') or plan['mkdir']
                req = self.feat.library.ready(name, plan, req, jid)  # tools the machine lacks go there first
                if plan.get('wait_awake'):
                    req['wait_awake'] = True
                if (req.get('verb') == 'resume' and plan.get('wait_idle')
                        and (not req.get('message') or 'busy_send' in (self.fleet.state.get(name, {}).get('features') or []))
                        and req.get('prompt') and any(x.get('owned_send') for x in turns)):
                    req['queue_if_busy'] = True
                raced = False
                while True:
                    if j['kind'] == 'message' and self.jobs[jid].get('cancel'):
                        raise HttpError(409, 'Cancelled. Nothing was changed.')
                    try:
                        receipt = self._reach(jid, name, req)
                    except HttpError as error:
                        # Lost the computer between checking the chat and submitting.
                        # _reach marks even a plain timeout as possibly delivered.
                        if (error.code != 502 or error.maybe_delivered or j['kind'] != 'message'
                                or req.get('verb') not in ('resume', 'say')
                                or not any(t.get('owned_send') for t in turns)):
                            raise
                        if not self._set(jid, started=False, out=None, step='waiting',
                                         note='Waiting for the computer to reconnect.'):
                            raise HttpError(507, 'Could not save the message.')
                        return True
                    inner = receipt.get('job')
                    if inner or not req.get('queue_if_busy') or receipt.get('still_busy') is not True:
                        break
                    # Only a proven pre-send race can come back here: a turn began after the idle check.
                    with self.jobs_lock:
                        self.jobs[jid]['plan'].pop('tried_attach', None)
                    if not self._set(jid, started=False, out=None, step='waiting', note='Waiting for the current reply.'):
                        raise HttpError(507, 'Could not save the message.')
                    if raced:
                        self.sleep(self.poll_every)
                    raced = True
                    if self._wait_idle(jid, name, req['sid']):
                        return self._finish(jid, {'state': 'done', 'sid': req['sid']})
            if inner is None:  # a verb that is done when it answers (stop)
                res = {'state': 'done'}
            else:
                self._set(jid, inner=inner, inner_at=self.clock(), machine=name, state='queued', step='queued',
                          **({'note': 'Queued on the computer.'} if j['kind'] == 'message' else {}))
                if spoken:
                    res = self._watch(jid, name, inner, voice=True)
                else:
                    res = self._watch(jid, name, inner)
                if self._launch_raced(jid, j, res) or self._follow(jid, j, res):
                    return True
            if j['kind'] == 'continue' and res.get('state') == 'done':
                self._superseded(plan, name, res)
                res = self._continued_done(plan, name, res)
            if j['kind'] == 'handover' and res.get('state') == 'done':
                res = self._handed_over(j, name, res)
        except HttpError as e:
            with self.jobs_lock:
                j = self.jobs[jid]
                ask = e.maybe_delivered and (j.get('start_id') or j['kind'] in ('start', 'handover', 'continue')) and j.get('want') and not j.get('inner')
                if ask:
                    j['no_answer'] = True
            if ask:  # nobody looks at this one, so its computer is asked whether the start got there
                return self._rewatch(jid)
            res = self._refused(e)
        except Exception as e:
            log('job failed: ' + traceback.format_exc())
            res = {'state': 'error', 'error': f'Switchboard hit an error: {e}', 'unclear': True}
        self._finish(jid, res)

    def _rewatch(self, jid):
        with self.jobs_lock:
            j = dict(self.jobs[jid])
        try:
            res = self._watch(jid, j['machine'], j.get('inner') or self._landed(jid, j))
            if self._launch_raced(jid, j, res) or self._follow(jid, j, res):
                return self._drive(jid)
            if j['kind'] == 'continue' and res.get('state') == 'done' and (j.get('plan') or {}).get('src'):
                self._superseded(j['plan'], j['machine'], res)  # as _drive does: the old chat steps aside
                res = self._continued_done(j['plan'], j['machine'], res)
            if j['kind'] == 'handover' and res.get('state') == 'done':
                res = self._handed_over(j, j['machine'], res)
        except HttpError as e:
            res = self._refused(e)
        except Exception as e:
            log('job failed: ' + traceback.format_exc())
            res = {'state': 'error', 'error': f'Switchboard hit an error: {e}', 'unclear': True}
        self._finish(jid, res)

    @staticmethod
    def _refused(e):
        """A launch that ended in an HttpError. What the queue goes by (later.py): unsent, the computer never got it, so
        nothing started there; unclear, no answer came back, so it may have."""
        return {'state': 'error', 'error': str(e), 'unclear': e.maybe_delivered, 'unsent': e.code == 502 and not e.maybe_delivered,
                'need': e.extra.get('need')}

    def _continued_done(self, plan, dst, res):
        """Adds what came along and what didn't (e.g. uncommitted files) to a finished cross-computer move."""
        info = plan.get('move_summary')
        if not info:
            if plan.get('left_out') and not res.get('note'):
                return dict(res, note=plan['left_out'])
            return res
        note, carried, not_carried = _move_done_summary(
            info.get('mode') or 'summary', info.get('delivery') or 'summary',
            self._label(plan['src']), self._label(dst),
            uncommitted=int(info.get('uncommitted') or 0),
            dropped_flags=res.get('dropped_flags') or (),
            left_out=plan.get('left_out'),
        )
        out = dict(res, carried=carried, not_carried=not_carried)
        if not out.get('note'):
            out['note'] = note
        return out

    def _continue_steps(self, jid, p):
        src, dst = p['src'], p['dst']
        mode = p.get('mode') or 'summary'
        src_agent = p.get('src_agent') or 'claude'
        dst_agent = p.get('dst_agent') or src_agent
        # Only the built-in Claude account has a known standard endpoint.
        standard = (p.get('account') == fleet_mod.ACCOUNT_DEFAULT and
                    (not hasattr(self, '_chat_account') or self._chat_account(src, p['sid']) == fleet_mod.ACCOUNT_DEFAULT))

        def carry_uncommitted(folder_now):
            if not p.get('carry_work'):
                return None, folder_now
            self._set(jid, step='copying_files')
            w = self.feat.workspace.transfer(jid, src, dst, {'sid': p['sid']}, folder_now,
                                             allow_ignored=p.get('allow_ignored') or [])
            self._set(jid, work=w)
            return w, w['folder']

        if mode == 'summary' and src_agent == 'claude' and dst_agent == 'claude' and standard:
            self._set(jid, state='running', step='handoff')
            hj = self._reach(jid, src, {'verb': 'handoff', 'sid': p['sid']})['job']
            r = self._watch(jid, src, hj, step='handoff')
            if r.get('state') == 'error':
                raise HttpError(400, r.get('error') or 'the handoff did not finish')
            ht = self._reach(jid, src, {'verb': 'handoff_text', 'sid': p['sid']})
            text, carry = ht['text'], ht.get('carry') or {}
            if not (self.fleet.state.get(dst) or {}).get('updated'):  # just after a restart: what it can take is not known yet
                self.fleet.poll_one(dst)
            folder = p['folder']
            if p.get('create'):
                folder = self._reach(jid, dst, {'verb': 'mkdir', 'folder': folder}).get('folder') or folder
            work, folder = carry_uncommitted(folder)
            if work is not None:
                note = self.feat.workspace.work_note(work)
                if note:
                    text = text.rstrip() + '\n\n' + note
            self._set(jid, step='starting')
            req = {'verb': 'start', 'folder': folder, 'handoff_text': text, 'from': self._label(src)}
            if p.get('account') and (p['account'] != fleet_mod.ACCOUNT_DEFAULT or self._has_accounts(dst)):
                req['account'] = p['account']  # the default one too: a folder there tied to another account must not win
            if p.get('trust') or work is not None:
                req['trust'] = True
            if p.get('topic'):
                req['topic'] = p['topic']
            if carry.get('chrome') is True:  # what the old chat could do comes along: Claude in Chrome, its effort, its model
                req['chrome'] = True
            if isinstance(carry.get('effort'), str):
                req['effort'] = carry['effort']
            if p.get('model') or isinstance(carry.get('model'), str):
                req['model'] = p.get('model') or carry['model']
            flags = [f for f in carry.get('flags') or [] if isinstance(f, list) and f and all(isinstance(x, str) for x in f)] \
                if isinstance(carry.get('flags'), list) else []
            if p.get('changes'):  # what was asked of the chat while the move waited
                self._add_changes(dst, p, req, flags)
                flags = req.pop('flags')
            if p.get('said'):
                req['prompt'] = '\n\n'.join(x['text'].strip() for x in p['said'])
            flags = self._carried_flags(dst, flags)  # and how it ran: permissions, folders, agent, instructions
            if flags:
                req['flags'] = flags
            try:
                req = self.feat.library.ready(dst, p, req, jid)  # the chat's tools come along
                if 'move_whole' in ((self.fleet.state.get(src) or {}).get('features') or []):
                    p['move_summary'] = {'mode': 'summary', 'delivery': 'summary',
                                         'uncommitted': 0 if work is not None else int(ht.get('uncommitted') or 0)}
                return dst, self._reach(jid, dst, req)['job']
            except Exception as e:
                if work is not None and isinstance(e, HttpError) and e.code < 500 and not e.maybe_delivered:
                    self.feat.workspace.rollback(dst, work.get('snap_id'))
                raise
        if not (self.fleet.state.get(dst) or {}).get('updated'):
            self.fleet.poll_one(dst)
        if 'move_whole' not in (self.fleet.state.get(src) or {}).get('features', []):
            raise HttpError(409, 'Update Switchboard on the source computer before moving this chat.')
        if not {'start_id', 'move_whole'}.issubset((self.fleet.state.get(dst) or {}).get('features') or []):
            raise HttpError(409, 'Update Switchboard on the destination before moving this chat.')
        # Whole-chat move (native session file for Claude/Codex same-agent, or full conversation text)
        # or non-Claude summary move
        if self.busy(src, p['sid'])['live']:
            raise HttpError(409, 'The chat is still working. Wait for it to finish or stop it before moving.')
        self._set(jid, state='running', step='reading')
        folder = p['folder']
        if p.get('create'):
            folder = self._reach(jid, dst, {'verb': 'mkdir', 'folder': folder}).get('folder') or folder
        work, folder = carry_uncommitted(folder)
        try:
            if mode == 'summary':
                exp = self._reach(jid, src, {'verb': 'export_chat', 'sid': p['sid'], 'kind': 'summary'})
                actual_src_agent = exp.get('agent') or src_agent
                p['snapshot_at'] = exp.get('snapshot_at')
                carry = exp.get('carry') or {}
                text = exp['text']
                if work is not None:
                    note = self.feat.workspace.work_note(work)
                    if note:
                        text = text.rstrip() + '\n\n' + note
                p['move_summary'] = {'mode': 'summary', 'delivery': 'summary',
                                     'uncommitted': 0 if work is not None else int(exp.get('uncommitted') or 0)}
                self._set(jid, step='starting')
                req = {'verb': 'import_chat', 'stage': 'finish', 'kind': 'summary', 'agent': dst_agent,
                       'folder': folder, 'text': text, 'word': exp.get('word') or '', 'from': self._label(src)}
                if self.busy(src, p['sid'])['live']:
                    raise HttpError(409, 'The chat resumed during the move. Wait for it to finish and try again.')
                self._attach_move_opts(dst, dst_agent, actual_src_agent, p, req, carry, jid, work=work)
                self._save_move_details(jid, p)
                return dst, self._reach(jid, dst, req)['job']
            # Whole-chat transfer: stream from an immutable export snapshot, verifying the real source agent before
            # forwarding any native bytes, and falling back to masked whole_text if the destination cannot create a
            # Claude project directory for a long path.
            want_native = src_agent == dst_agent and (src_agent == 'codex' or src_agent == 'claude' and standard)
            kind = 'native' if want_native else 'whole_text'

            def cleanup_export(eid):
                if eid:
                    try:
                        self._call(src, {'verb': 'export_chat', 'export_id': eid, 'cleanup': True}, timeout=15)
                    except Exception:
                        pass

            def export_and_send(send_kind):
                ask_exp = {'verb': 'export_chat', 'sid': p['sid'], 'kind': send_kind, 'offset': 0}
                if send_kind == 'native':
                    ask_exp['expect_agent'] = dst_agent
                try:
                    first = self._reach(jid, src, ask_exp)
                except HttpError as e:
                    if send_kind == 'native' and not e.maybe_delivered and e.code != 502:
                        raise HttpError(409, str(e), {'need': 'native_unsupported'})
                    raise
                eid = first.get('export_id')
                try:
                    actual_agent = first.get('agent') or src_agent
                    p['snapshot_at'] = first.get('snapshot_at')
                    if send_kind == 'native' and first.get('agent') != dst_agent:
                        # Source helper reported a different agent than dst_agent: never forward raw native bytes!
                        raise HttpError(409, 'agent mismatch', {'need': 'native_unsupported'})
                    carry = first.get('carry') or {}
                    p['move_summary'] = {'mode': 'whole', 'delivery': 'native_file' if send_kind == 'native' else 'full_text',
                                         'uncommitted': 0 if work is not None else int(first.get('uncommitted') or 0)}
                    self._set(jid, step='transfer')
                    with self.jobs_lock:
                        want_id = self.jobs[jid].get('start_id') or (self.jobs[jid].get('plan') or {}).get('want') or os.urandom(6).hex()
                        self.jobs[jid].setdefault('plan', {})['want'] = want_id
                        self._jobs_save()
                    chunk = first
                    while not chunk.get('done'):
                        self._reach(jid, dst, {'verb': 'import_chat', 'stage': 'chunk', 'job': want_id,
                                               'offset': chunk['offset'], 'data': chunk['data']})
                        nxt_ask = {'verb': 'export_chat', 'sid': p['sid'], 'kind': send_kind, 'offset': chunk['next_offset']}
                        if eid:
                            nxt_ask['export_id'] = eid
                        chunk = self._reach(jid, src, nxt_ask)
                    if self.busy(src, p['sid'])['live']:
                        raise HttpError(409, 'The chat resumed during the move. Wait for it to finish and try again.')
                    self._set(jid, step='starting')
                    req = {'verb': 'import_chat', 'stage': 'finish', 'kind': send_kind, 'agent': dst_agent,
                           'folder': folder, 'offset': chunk['offset'], 'data': chunk['data'],
                           'sha256': chunk.get('sha256') or '', 'from': self._label(src),
                           **({'src_sid': first.get('src_sid'), 'src_cwd': first.get('src_cwd')} if send_kind == 'native' else {}),
                           **({'word': first.get('word')} if first.get('word') else {})}
                    self._attach_move_opts(dst, dst_agent, actual_agent, p, req, carry, jid, work=work)
                    self._save_move_details(jid, p)
                    return self._reach(jid, dst, req)['job']
                finally:
                    cleanup_export(eid)

            if kind == 'native':
                try:
                    return dst, export_and_send('native')
                except HttpError as e:
                    if e.extra.get('need') != 'native_unsupported':
                        raise
                    return dst, export_and_send('whole_text')
            return dst, export_and_send('whole_text')
        except Exception as e:
            if work is not None and isinstance(e, HttpError) and e.code < 500 and not e.maybe_delivered:
                self.feat.workspace.rollback(dst, work.get('snap_id'))
            raise

    def _save_move_details(self, jid, plan):
        # Recovery follows the stored plan, not the worker's private copy.
        with self.jobs_lock:
            self.jobs[jid]['plan'].update(snapshot_at=plan.get('snapshot_at'), move_summary=plan['move_summary'])
            self._jobs_save()

    def _attach_move_opts(self, dst, dst_agent, src_agent, p, req, carry, jid, work=None):
        """Attaches account, trust, topic, prompt, and compatible model/effort/flags to a move's import_chat request.
        Model, effort, chrome, and flags carry over only between the same agent; across agents, only an explicitly
        selected destination model is forwarded."""
        same_agent = src_agent == dst_agent and (dst_agent != 'claude' or
                    (p.get('account') == 'default' and self._chat_account(p['src'], p['sid']) == 'default'))
        if p.get('account') and (p['account'] != fleet_mod.ACCOUNT_DEFAULT or self._has_accounts(dst)):
            req['account'] = p['account']
        if p.get('trust') or work is not None:
            req['trust'] = True
        if p.get('topic'):
            req['topic'] = p['topic']
        if dst_agent == 'claude':
            if same_agent and carry.get('chrome') is True:
                req['chrome'] = True
            if same_agent and isinstance(carry.get('effort'), str):
                req['effort'] = carry['effort']
            if p.get('model') or (same_agent and isinstance(carry.get('model'), str)):
                req['model'] = p.get('model') or carry['model']
            flags = [f for f in carry.get('flags') or [] if isinstance(f, list) and f and all(isinstance(x, str) for x in f)] \
                if same_agent and isinstance(carry.get('flags'), list) else []
            if same_agent and p.get('changes'):
                self._add_changes(dst, p, req, flags)
                flags = req.pop('flags')
            flags = self._carried_flags(dst, flags)
            if flags:
                req['flags'] = flags
            opts = self.feat.library.ready(dst, p, dict(req, verb='resume'), jid)
            req.update(opts, verb='import_chat')
        else:
            if p.get('model') or (same_agent and isinstance(carry.get('model'), str)):
                req['model'] = p.get('model') or carry['model']
            if same_agent and isinstance(carry.get('effort'), str):
                req['effort'] = carry['effort']
            if same_agent and p.get('src_agent') == src_agent:
                # A model edit can join a move while it waits for the current reply.
                for change in p.get('changes') or ():
                    for key in ('model', 'effort'):
                        if key in change:
                            if change[key]:
                                req[key] = change[key]
                            else:
                                req.pop(key, None)
            if (same_agent and dst_agent == 'codex' and req.get('model') and req.get('effort')
                    and (req['model'] != carry.get('model') or p.get('changes'))):
                last = next((c for c in reversed(p.get('changes') or []) if 'effort' in c or 'model' in c), {})
                if 'effort' not in last:
                    snap = [m for m in self.fleet.snapshot()['machines'] if m['name'] == dst]
                    rows = models_mod.codex_view(snap, p.get('account'))['models']
                    if any(r['id'] == req['model'] and req['effort'] not in (r.get('efforts') or []) for r in rows):
                        req.pop('effort')
        if p.get('said'):
            req['prompt'] = '\n\n'.join(x['text'].strip() for x in p['said'])

    def _add_changes(self, dst, p, req, flags):
        """The start of a moved chat (`req`) with the changes that waited along with the move."""
        flags = flags + ([['--chrome']] if req.pop('chrome', None) else [])
        for c in p['changes']:
            try:
                flags = flags_mod.put(flags, c)
            except flags_mod.FlagError as e:
                raise HttpError(400, f'{e} Nothing was moved.')
            req.update({k: c[k] for k in ('model', 'effort', 'computer') if k in c})
        for k in ('model', 'effort'):
            if not req.get(k):  # back to the default
                req.pop(k, None)
        if ['--chrome'] in flags:
            req['chrome'] = True
        req['flags'] = [f for f in flags if f != ['--chrome']]
        if 'computer' in req and ('computer_use' not in ((self.fleet.state.get(dst) or {}).get('features') or [])
                                  or ((self.feat.auto.detected(dst) or {}).get('computer_use') or {}).get('supported') is False):
            if req.pop('computer'):
                p['left_out'] = f"Computer use is unavailable on {self._label(dst)}. Turn it off or choose a computer that supports it."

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
            raise HttpError(400, 'There are no earlier chats to include. Use Start fresh to summarize this chat alone.')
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
                raise HttpError(400, f'Update Switchboard on {self._label(m)}, then try combining the chats again.')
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
        self._check_chat_action(newest['machine'], newest['sid'], 'compact')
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
        req = self.feat.library.ready(newest['machine'], p, {'verb': 'compact', 'sid': newest['sid'], 'pieces': pieces}, jid)
        return newest['machine'], self._reach(jid, newest['machine'], req)['job']

    def handoff_text(self, name, sid):
        """GET /api/handoff/<machine>/<sid>: a chat's written summary, for History's Additional history."""
        try:
            r = self._call(name, {'verb': 'handoff_text', 'sid': sid})
        except HttpError as e:
            if e.code == 502:
                raise HttpError(502, f"{self._label(name)} can't be reached right now, so this summary can't be shown. Try again when it's back.")
            if str(e) == 'no handoff yet':  # its computer's own word (agent/sb.py handoff_text)
                raise HttpError(404, 'That chat has no summary yet.')
            raise
        return {'ok': True, 'text': r.get('text') or ''}

    def _superseded(self, plan, dst, res):
        """The session now lives on dst: the source leaves its machine's list (under Replaced). Not when dst could not
        check the launch and named no chat: then the old one would be hidden with nothing in its place."""
        if res.get('unchecked') and not res.get('sid'):
            return
        try:
            self._call(plan['src'], {'verb': 'supersede', 'sid': plan['sid'],
                                     **({'snapshot_at': plan['snapshot_at']} if plan.get('snapshot_at') else {}),
                                     'by': {'machine': dst, 'sid': res.get('sid') or ''}}, timeout=20)
            self._refresh_soon(plan['src'], 0.5)
        except Exception as e:
            log(f'could not mark {plan["sid"]} as continued: {e}')

    def _finish(self, jid, res):
        now = self.clock()
        keep = {k: res.get(k) for k in ('url', 'name', 'sid', 'bg_id', 'error', 'missing_tools', 'skipped_tools',
                                         'unclear', 'unsent', 'need') if res.get(k)}
        if res.get('stopped') is True:  # a switch that failed after it stopped the old chat, which doesn't start again by itself
            j = self.jobs[jid]
            keep['stopped'] = {'machine': j['machine'], 'sid': j['plan']['req']['sid']}
        if isinstance(res.get('tools'), list):  # what the chat was started with (an auto chat: only tools with their keys)
            keep['tools'] = res['tools']
        if isinstance(res.get('dropped_flags'), list) and res['dropped_flags']:
            # flags the old chat ran with that its machine would not start it with again: the chat came back without
            keep['dropped_flags'] = [str(x)[:60] for x in res['dropped_flags']][:24]
        state = 'done' if res.get('state') == 'done' else 'error'
        if state == 'done' and isinstance(res.get('note'), str) and res['note'].strip():
            keep['note'] = res['note'][:500]
        if state == 'done' and isinstance(res.get('carried'), list):
            keep['carried'] = [str(x)[:200] for x in res['carried']][:12]
        if state == 'done' and isinstance(res.get('not_carried'), list):
            keep['not_carried'] = [str(x)[:200] for x in res['not_carried']][:12]
        if state == 'done' and res.get('unchecked') is True:
            keep['unchecked'] = True
        if state == 'error' and not keep.get('error'):
            keep['error'] = 'Something went wrong.'
        with self.jobs_lock:
            j = self.jobs[jid]
            if state == 'error':
                keep['maybe_sent'] = self._maybe_sent(j, res)
                if j.get('kind') == 'continue' and j.get('want') and keep['maybe_sent']:
                    keep['unclear'] = True
                    keep['error'] += ' The new chat may have started. Retrying checks that same start.'
                keep['error'] = self._unsent(j, keep['maybe_sent']) + keep['error']
                if j.get('kind') in ('continue', 'handover') and res.get('stopped') is not True:
                    low = keep['error'].lower()
                    if not any(w in low for w in ('unchanged', 'still there', 'nothing is lost', 'nothing changed', 'nothing was moved')):
                        keep['error'] = keep['error'].rstrip() + ' The old chat is still there, unchanged and usable.'
            if j.get('kind') == 'message':
                if state == 'done' and res.get('answered') is True:
                    keep['answered'] = True
                j.pop('note', None)  # a waiting explanation is no longer true
            j.update(keep, state=state, step=state, finished=now)  # not the last watch's "queued"
            watched = now - j.get('watched', 0) <= WATCH_GRACE
            j = dict(j)
            self._jobs_save()
        self.trace.done(jid, j, (j.get('machine'), j.get('sid')))
        if j.get('live'):
            threading.Thread(target=self._live, args=(jid,), daemon=True).start()
        if self.feat.later.finished(jid, j):
            return  # the computer went off again before it got there: it waits for it, and nothing has failed
        self._chrome_carry(j)
        self.feat.job_done(j, jid)
        stopped = ((j.get('plan') or {}).get('req') or {}).get('sid')
        if j.get('kind') == 'stop' and state == 'done' and isinstance(stopped, str):
            self.fleet.mark_stopped(j['machine'], stopped)  # a queued stop: off the board as soon as it runs
            self.bump()
        elif isinstance(stopped, str) and (j.get('kind') == 'stop' or state == 'done' and not j['plan']['req'].get('fork')):
            # resumed or relaunched since: running again (a copy or a failed start leaves it asleep)
            self.fleet.mark_stopped(j['machine'], stopped, on=False)
        if j['kind'] == 'start':
            self._poll_soon(j['machine'], 0.5)
        else:
            self._refresh_soon(j['machine'], 0.5)
        if watched or j.get('cancel'):  # the app is showing this job and says so itself, or the user called it off
            return
        self._tell(j)

    def _tell(self, j):
        """The notification for a job that is over."""
        state, plan = j['state'], j.get('plan') or {}
        is_chat_msg = self._is_chat_message(j)
        if is_chat_msg:
            if not self.prefs()['chat_notify']:
                return
        else:
            about = (plan.get('req') or {}).get('sid') or j.get('sid')
            if (plan.get('sub') or plan.get('parent') or self._is_sub_chat(j.get('machine'), about)) and not self.prefs()['sub_notify']:
                return
            try:  # nor a chat Claude started some other way, or anything done to one, while such chats are hidden
                hide = self.feat.started.hider()
                if (self.feat.started.job_by(j) == 'claude' and not self.feat.started.show_all()) or \
                        (isinstance(about, str) and hide(f'{j["machine"]}/{about}')):
                    return
            except Exception:
                log('started failed: ' + traceback.format_exc(limit=2))
        where, what = self._label(j['machine']), j.get('name') or j.get('title') or 'The chat'
        if state == 'done':
            title = DONE_TITLES[j['kind']].format(where=where, target=self._handover_target(j))
            body = f'{what} on {where}.' + ('' if j['kind'] in ('handoff', 'stop') else ' Tap to open it.')
            if j.get('unchecked'):
                title, body = "Couldn't check the new chat", f'{what} on {where}. {j.get("note") or ""}'.strip()
        else:
            title, body = FAIL_TITLES[j['kind']], f'{j.get("title") or where}: {j["error"]}'
            if j['kind'] == 'message':  # the title says it, so the text doesn't
                title = 'Message may not have been sent' if j.get('maybe_sent') else title
                body = f'{j.get("title") or where}: {j["error"].removeprefix(self._unsent(j, j.get("maybe_sent")))}'
        if any((x.get('by') or {}).get('app') == 'queue' for x in (j.get('plan') or {}).get('said') or ()):  # it waited for its limit (carryon.py)
            if j.get('unchecked') or j.get('maybe_sent'):
                title = 'Chat may not have carried on'
            else:
                title = 'Chat carried on' if state == 'done' else "Chat didn't carry on"
        url = f'/s/{j["machine"]}/{j["sid"]}' if state == 'done' and j.get('sid') and SID_RE.fullmatch(j['sid']) else '/'
        if state == 'error' and ((j.get('plan') or {}).get('req') or {}).get('sid'):
            url = f'/s/{j["machine"]}/{j["plan"]["req"]["sid"]}'
        if is_chat_msg:
            self._push(title, body[:220], url, 'jobs', None, True)
        else:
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
            self.need_jobs()
            with self.jobs_lock:
                j = self.jobs.get(jid)
                if j:
                    j['watched'] = self.clock()
                    j = dict(j)
            if not j:
                raise HttpError(404, 'unknown job')
            return {'ok': True, **{k: j.get(k) for k in ('state', 'step', 'note', 'error', 'url', 'name', 'sid', 'bg_id', 'kind', 'picked', 'by',
                                                          'missing_tools', 'dropped_flags', 'maybe_sent', 'need', 'stopped', 'carried', 'not_carried', 'unchecked', 'answered')
                                   if k not in ('need', 'stopped', 'carried', 'not_carried', 'unchecked', 'answered') or j.get(k)},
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

    def _check_term_client(self, host, ua):
        """An older desktop app (<0.9.38) on a paired computer tries the home's hub port instead of its own local 8132."""
        if (self.terms.hub_port != ports_mod.USUAL[2] and self.server_cfg and self.server_cfg.keys != keys_mod.OFF
                and term_mod.loopback_host(host) and term_mod.old_desktop_for_ports(ua)):
            raise HttpError(409, "Update Switchboard on this computer. The home computer uses a different terminal port.")

    def term_ticket(self, body, host, ua=''):
        self._check_term_client(host, ua)
        try:
            return self.terms.ticket(body, host, SID_RE)
        except term_mod.NotFound as e:
            raise HttpError(404, str(e))
        except term_mod.BadRequest as e:
            raise HttpError(400, str(e))
        except OSError as e:
            log(f'terminal key: {e}')
            raise HttpError(500, "Switchboard couldn't read the terminal key. Check the terminal service on your home computer and try again.")

    def provider_icons(self):
        return {'icons': provider_icons_mod.list_icons(self.state_dir)}

    def provider_icon(self, name):
        return provider_icons_mod.read_icon(self.state_dir, name)

    # ---- routes
    def get(self, path, query=None, host='', peer=None, preview_limit=None):
        r = self.feat.get(path, query)
        if r is not None:
            return r
        if path == '/api/sessions':
            show_all = (query or {}).get('all', [''])[0] == '1'
            board = chatnames.titled_for_apps(self.sessions(all=show_all))
            if not show_all and (query or {}).get('changes') == ['1']:
                raw = board_stream.encode(board)
                self.boards.remember(raw)
                return raw
            return board
        if path == '/api/machines':
            if query and ('limit' in query or 'after' in query):
                return self.destinations(query, peer, computers=True)
            return self.machines_view()
        if path == '/api/provider-icons':
            return self.provider_icons()
        if path == '/api/setup/options':
            return self.setup_options()
        if path == '/api/alerts':
            return self.alerts.view()
        if path == '/api/prefs':
            push = self.push_state()  # first: it may find that a broken setup was fixed, which sets push_ready
            raw = self._prefs_raw()
            prefs = self.prefs(raw)
            return dict(prefs, ok=True, flags=sorted(flags_mod.START_FLAGS), chips=flags_mod.CHIP_FLAGS,
                        takes={k: v is not None for k, v in flags_mod.START_FLAGS.items()}, aliases=flags_mod.ALIASES,
                        live=flags_mod.LIVE, labels=flags_mod.LABELS,
                        **options_mod.view(options_mod.clean(raw), self.push_ready, raw.get('notify'), prefs['compact_at'], push,
                                           options_mod.unsent(raw)))
        if path == '/api/summary':
            return self.summary()
        if path == '/api/usage':
            self.fleet.usage_open_until = self.clock() + 660
            return self.usage((query or {}).get('account', [None])[0])
        if path == '/api/accounts/destinations':
            return self.destinations(query or {}, peer)
        if path == '/api/accounts':
            if query and ('limit' in query or 'after' in query):
                return self.destinations(query, peer)
            return self.accounts_view()
        if path == '/api/app':
            return self.app_latest(host)
        if path == '/api/updates':
            return self.updates_view(query or {}, host)
        if path == '/api/models':  # the New sheet's and flags drawer's model picker (models.py)
            return self.models_view(query or {})
        if path == '/api/server':  # Settings > Server (serverctl.py)
            return dict(serverctl.info(self.state_dir, keys=self.server_cfg.keys if self.server_cfg else None), stores=self.stores())
        if path == '/api/connections':
            try:
                info = nodes_mod.connection()
                if info['method'] == 'switchboard':
                    try:
                        info['files'] = relay_files.Meter(self.state_dir).take()
                    except relay_files.Refused as e:
                        raise HttpError(503, str(e))
                return info
            except OSError as e:
                raise HttpError(502, f"Couldn't check the home connection. {e}")
        if path == '/api/keys/readiness':  # would switching to keys only cut anything off (keys.py)
            return self.keys_readiness((query or {}).get('days', [''])[0], peer)
        if path == '/api/keys/devices':  # the paired devices, from the node on this computer (nodes.py)
            try:
                devices = self.phones.named(nodes_mod.devices())
                warning = devices.get('claimed')
                if warning and warning.get('pair'):
                    here = nodes_mod.own_machine(self.cfg_dir)
                    if isinstance(here, str) and here:
                        warning['line'] = f"Connected to {self._label(here)}. " + warning['line']
                return devices
            except OSError as e:
                raise HttpError(502, f'The node on this computer did not answer ({e}).')
        if path == '/api/push/devices':  # the phones that get notifications (phones.py)
            return self.phones.view()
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
                if preview_limit is not None:
                    req['preview_limit'] = preview_limit
            result = self._call(name, req)
            if result.get('preview_too_large'):
                raise HttpError(429, relay_files.FULL)
            return result
        m = re.fullmatch(r'/api/asks/([a-z0-9]+)/([0-9a-f-]{36})', path)
        if m:  # what a chat asks now, in full, and what was answered before
            ours = self.feat.subs.asks(m.group(1), m.group(2))  # what the server asks for it (subchats.py)
            try:
                name, sid = self._answerable({'machine': m.group(1), 'sid': m.group(2)})
                r = self._call(name, {'verb': 'asks', 'sid': sid}, timeout=30)
            except HttpError:
                if not ours:
                    raise
                r = {'ok': True, 'sid': m.group(2), 'past': []}  # a Codex chat, or an older helper: ours can be answered all the same
            return dict(r, asks=(r.get('asks') or []) + ours, can=True, why=None, says=None) if ours else r
        m = re.fullmatch(r'/api/transcript/([a-z0-9]+)/([0-9a-f-]{36})', path)
        if m:  # a chat as its messages, a slice at a time: ?before=<start> pages back, ?after=<end> asks for what is new
            name = self._machine(m.group(1))
            st = self.fleet.state.get(name, {})
            if 'transcript' not in (st.get('features') or []):
                if not st.get('updated'):  # not asked yet since this server started: the apps ask again, where a 409 ends it
                    raise HttpError(503, f'{self._label(name)} has not answered yet.')
                raise HttpError(409, f'Update Switchboard on {self._label(name)} to read its chats here.')
            req = {'verb': 'transcript', 'sid': m.group(2)}
            sub = (query or {}).get('subagent', [''])[0]
            if sub:  # one of its subagents in place of the chat: an older helper would answer with the chat itself
                self._reads_agents(name)
                if not re.fullmatch(r'[A-Za-z0-9_-]{1,80}', sub):
                    raise HttpError(400, 'bad subagent id')
                req['subagent'] = sub
            around = [k for k in ('at', 'from') if (query or {}).get(k, [''])[0]]  # a search result's place, and on from there
            if around and 'search' not in (self.fleet.state.get(name, {}).get('features') or []):
                raise HttpError(409, f'Update Switchboard on {self._label(name)} to open a chat at one message.')
            find = (query or {}).get('find', [''])[0]  # only what holds this text, out of the whole chat, a step at a time
            if find:
                if 'transcript_find' not in (self.fleet.state.get(name, {}).get('features') or []):
                    raise HttpError(409, f'Update Switchboard on {self._label(name)} to find text in all of a long chat.')
                if len(find) > 400 or not find.strip():
                    raise HttpError(400, 'bad text to find')
                req['find'] = find
            for k in ('before', 'after', *around):
                v = (query or {}).get(k, [''])[0]
                if v:
                    if not (v.isascii() and v.isdigit()) or len(v) > 15:
                        raise HttpError(400, 'bad position')
                    req[k] = int(v)
            if 'after' in req and not find and not around and (query or {}).get('follow') == ['1']:
                req['follow'] = True
            return self._call(name, req, timeout=20)
        m = re.fullmatch(r'/api/subagents/([a-z0-9]+)/([0-9a-f-]{36})', path)
        if m:  # what a chat's subagents are doing, as a tree
            name = self._machine(m.group(1))
            self._reads_agents(name)
            return self._call(name, {'verb': 'subagents', 'sid': m.group(2)}, timeout=20)
        raise HttpError(404, 'not found')

    def _take_onces(self, raw, _status):
        if not isinstance(raw, dict):
            return
        now = self.clock()
        loaded = {}
        for rid, rec in raw.items():
            if not isinstance(rid, str) or not REQUEST_RE.fullmatch(rid) or not isinstance(rec, dict):
                continue
            at = rec.get('at')
            if not isinstance(at, (int, float)) or now - at > ONCE_KEEP:
                continue
            ev = threading.Event()
            ev.set()
            err = None
            raw_err = rec.get('err')
            if isinstance(raw_err, dict) and isinstance(raw_err.get('code'), int) and isinstance(raw_err.get('msg'), str):
                err = HttpError(raw_err['code'], raw_err['msg'], raw_err.get('extra'))
                err.maybe_delivered = raw_err.get('uncertain') is True
            elif 'out' not in rec or raw_err is not None:
                err = HttpError(504, 'This request may have arrived. Check before trying again.')
                err.maybe_delivered = True
            loaded[rid] = {'save': True, 'reserved': rec.get('reserved', at), 'path': rec.get('path'), 'digest': rec.get('digest'), 'done': ev, 'at': at, 'out': rec.get('out'), 'err': err}
        # Merge instead of replacing so in-flight or non-saved request ids are kept if onces.json opens late
        for rid, entry in loaded.items():
            self.onces.setdefault(rid, entry)

    def _save_onces(self, now):
        payload = {}
        # Persist the reservation before delivery. A crash or uncacheable answer must
        # never turn an already delivered message into a fresh request.
        # Keep the original bound on full replies. Older IDs retain a small receipt.
        recent = sorted(((rid, o) for rid, o in self.onces.items() if o.get('save')),
                        key=lambda pair: pair[1]['at'], reverse=True)
        for index, (rid, o) in enumerate(recent):
            if not o.get('save') or (o['done'].is_set() and now - o['at'] > ONCE_KEEP):
                continue
            rec = {'at': now if not o['done'].is_set() else o['at'], 'path': o.get('path'), 'digest': o.get('digest')}
            if o.get('path') == '/api/new':
                rec['reserved'] = o.get('reserved', o['at'])
            payload[rid] = dict(rec, err={'code': 504, 'uncertain': True,
                                          'msg': 'This request may have arrived. Check before trying again.'})
            if not o['done'].is_set() or o.get('path') == '/api/prep':
                continue
            # A small server job ticket is enough to recover a start after full replies age out.
            out = o['out']
            if (isinstance(out, dict) and out.get('ok') is True and out.get('machine') == 'server'
                    and isinstance(out.get('job'), str) and JOB_RE.fullmatch(out['job'])):
                payload[rid] = dict(rec, out={'ok': True, 'machine': 'server', 'job': out['job']})
            if index >= 500:
                continue
            if o['err'] is not None:
                if not isinstance(o['err'], HttpError):
                    continue
                if len(str(o['err'])) > ONCE_SIZE:
                    continue
                rec['err'] = {'code': o['err'].code, 'msg': str(o['err']), 'uncertain': o['err'].maybe_delivered}
                # Restore actionable refusals without recording arbitrary helper payloads.
                extra = {k: v for k, v in o['err'].extra.items()
                         if k in ('need', 'folder_shown', 'declined', 'own', 'agent', 'folder', 'pushed', 'kind')
                         and isinstance(v, (str, bool)) and len(str(v)) <= 512}
                if extra:
                    rec['err']['extra'] = extra
            else:
                try:
                    if len(json.dumps(o['out'])) > ONCE_SIZE:
                        continue
                except (TypeError, ValueError):
                    continue
                rec['out'] = o['out']
            payload[rid] = rec
        try:
            self.once_mem.save(payload)
            if os.name != 'nt':
                try:
                    os.chmod(self.once_mem.path, 0o600)
                except OSError:
                    pass
        except OSError:
            return False
        return True

    def once(self, rid, run, path=None, body=None):
        """Run a request, unless one with the same id came before: then this is a repeat (the helper asks at the
        server's next address when no answer came), and it gets the first one's result, waited for if need be."""
        if path == '/api/voice_plan' or not isinstance(rid, str) or not REQUEST_RE.fullmatch(rid):
            return run()
        save = path == 'voice-turn' or path in ONCE_SAVED or (path == '/api/prep' and isinstance(body, dict) and body.get('op') == 'run')
        digest = None
        if body is not None:
            digest = hashlib.sha256(json.dumps(body, sort_keys=True, separators=(',', ':')).encode()).hexdigest()
        now = self.clock()
        with self.once_lock:
            loaded = self.once_mem.open()
            expired = [k for k, o in self.onces.items() if o['done'].is_set() and now - o['at'] > ONCE_KEEP]
            for k in expired:
                del self.onces[k]
            first = self.onces.get(rid)
            if first and ((path and first.get('path') and path != first['path'])
                          or (digest and first.get('digest') and digest != first['digest'])):
                raise HttpError(409, 'That request ID was used for a different action. Check the original action first.')
            if not first:
                mine = self.onces[rid] = {'done': threading.Event(), 'at': now, 'reserved': now, 'out': None, 'err': None,
                                         'save': save, 'path': path, 'digest': digest}
                if mine['save'] and (not loaded or not self._save_onces(now)):
                    del self.onces[rid]
                    raise HttpError(503, 'Could not save the request ID. Check the home computer and try again.')
        if first:
            if not first['done'].wait(ONCE_WAIT):
                error = HttpError(504, 'Switchboard is still working on this. Look at the list before trying again.')
                error.maybe_delivered = True
                raise error
            if first['err']:
                # A crash between jobs.json and the final onces.json save leaves
                # an uncertain reservation. Return only its exact persisted ticket.
                if path == '/api/new' and digest and getattr(first['err'], 'maybe_delivered', False):
                    self.need_jobs()
                    with self.jobs_lock:
                        for jid, job in self.jobs.items():
                            if job.get('request_receipt') == [rid, digest, first.get('reserved', first['at'])]:
                                return {'ok': True, 'job': jid, 'machine': 'server'}
                raise first['err']
            return first['out']
        previous = getattr(self.start_receipt, 'current', None)
        self.start_receipt.current = [rid, digest, now] if path == '/api/new' and digest else None
        try:
            mine['out'] = run()
            return mine['out']
        except Exception as e:
            mine['err'] = e
            raise
        finally:
            self.start_receipt.current = previous
            with self.once_lock:
                mine['at'] = self.clock()
                mine['done'].set()
                if mine['save']:
                    self._save_onces(mine['at'])

    def _reads_agents(self, name):
        if 'subagents' not in (self.fleet.state.get(name, {}).get('features') or []):
            raise HttpError(409, f'Update Switchboard on {self._label(name)} to see its chats\' subagents.')

    def post(self, path, body, ua='', host='', peer=''):
        ua = ua or ''
        origin = ('iPhone' if 'SwitchboardApp' in ua else 'Android' if 'SwitchboardAndroid' in ua
                  else 'desktop' if 'SwitchboardDesktop' in ua else 'web')
        if path == '/api/voice_plan':
            return self.voice_plan.post(body, origin)
        if path == '/api/voice' and body.get('op') != 'board':
            return self.voice.post(body, origin, peer, ua)
        if path == '/api/voice_mode':  # a spoken conversation with one chat (#181)
            if origin not in features_mod.APP_ORIGINS or self._non_person_sender(body, origin, ua):
                raise HttpError(403, 'Open this in the Switchboard app.')
            if body.get('op') == 'board':
                return self.voice.post(body, origin, peer, ua)
            return voice_mod.mode(self, body, HttpError)
        if path == '/api/term':
            return self.term_ticket(body, host, ua)
        if path == '/api/accounts':  # the Accounts window: add, change, remove, sign in or out, an API key
            return self.accounts_op(body, host, ua)
        if path == '/api/pair':  # Add a machine: a code for switchboard-node (nodes.py)
            try:
                return nodes_mod.pair(host, cfg_dir=self.cfg_dir, origins=self.server_cfg.origins if self.server_cfg else ())
            except OSError as e:
                raise HttpError(502, f"Your home computer couldn't create a pairing code ({e}).")
        if path == '/api/pair_device':  # a code and a link that pair one more device with this home computer
            try:
                return nodes_mod.pair_device()
            except nodes_mod.TooOld as e:
                raise HttpError(409, str(e))
            except OSError as e:
                raise HttpError(502, f'The node on this computer could not make a code ({e}).')
        if path == '/api/keys/mode':  # keys off, on beside the addresses, or only
            return self.keys_mode(body)
        # {"remove": "<device id>"}: that device's key stops working. Not /api/devices, which is where a phone
        # registers for notifications.
        if path == '/api/keys/devices':
            if 'stay_for' in body or body.get('stay') is True:
                pair = body.get('stay_for')
                if 'stay_for' in body and (not isinstance(pair, str) or not 0 < len(pair) <= 512 or len(body) != 1):
                    raise HttpError(400, 'Check the home computers again.')
                try:
                    return nodes_mod.home_stay(pair=pair)
                except nodes_mod.Refused as e:
                    raise HttpError(409, str(e))
                except OSError as e:
                    raise HttpError(502, f'The node on this computer could not settle it ({e}).')
            if 'rename' in body:
                try:
                    return self.phones.rename(body)
                except OSError:
                    raise HttpError(503, 'Could not check or save the device name. Try again.')
            dev = body.get('remove')
            if not isinstance(dev, str) or not nodes_mod.DEVICE_ID_RE.fullmatch(dev):
                raise HttpError(400, 'Say which device to remove.')
            try:
                return self.keys_device_remove(dev)
            except OSError as e:
                raise HttpError(502, f'The node on this computer could not remove it ({e}).')
        if path == '/api/machines':
            if body.get('op') == 'sub_max' and self._non_person_sender(body, origin, ua):
                self._by_person('chat')
            return self.machines_post(body, origin)
        if path == '/api/relaunch':
            return self.relaunch(body)
        if path == '/api/answer':
            return self.answer(body, origin, peer, ua)
        if path == '/api/trace':  # a test build of the iPhone app: where the time of its taps went (taptrace.py)
            self._by_person('chat' if self._non_person_sender(body, origin, ua) else origin)
            if not self.trace.on():
                raise HttpError(404, 'not recording')
            took = self.trace.phone(body)
            if took is None:
                raise HttpError(400, 'bad lines')
            return {'ok': True, 'took': took}
        if path == '/api/message_receipt':
            self._by_person('chat' if self._non_person_sender(body, origin, ua) else origin)
            return self.message_receipt(body)
        if path == '/api/message':
            return self.message(body, 'chat' if self._non_person_sender(body, origin, ua) else origin, peer)
        if path == '/api/interrupt':
            return self.interrupt(body, origin, peer, host)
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
            owner = self.phones.claim(body.get('device'), tok)
            self.need_jobs()
            with self.jobs_lock:
                j = self.jobs.get(jid) if isinstance(jid, str) else None
                if not j:
                    raise HttpError(404, 'unknown job')
                if self._is_chat_message(j) and not self.prefs()['chat_notify']:
                    return {'ok': True, 'done': j.get('state') in ('done', 'error'), 'suppressed': True}
                now_live = {'live': tok, 'live_device': owner.get('device'), 'live_paired': owner.get('paired', False)}
                if any(j.get(k) != v for k, v in now_live.items()):
                    j.update(now_live)
                    self._jobs_save()
                done = j.get('state') in ('done', 'error')
            threading.Thread(target=self._live, args=(jid,), daemon=True).start()  # catch it up now
            return {'ok': True, 'done': done}
        if path == '/api/job/cancel':  # a relaunch, stop, move or fresh start still waiting for the chat's work to end
            jid = body.get('job')
            self.need_jobs()
            with self.jobs_lock:
                j = self.jobs.get(jid) if isinstance(jid, str) else None
                if not j or j.get('step') != 'waiting' or j.get('state') != 'queued' or j.get('started'):
                    raise HttpError(409, "That's not waiting anymore.")
                before = dict(j)
                j['cancel'] = True
                self._save_edit(j, before)
            return {'ok': True}
        if path == '/api/updates/later':
            return self.updates_later(body)
        if path == '/api/server/login':
            self._by_person(origin)
            on = body.get('on')
            if type(on) is not bool or serverctl.mode() != 'windows' or serverctl.stuck():
                raise HttpError(409, 'This needs a Windows server installed with sign-in tasks.')
            if (serverctl.update_state(self.state_dir) or {}).get('ok', False) is None:
                raise HttpError(409, 'Wait for the update to finish.')
            if serverctl.winhome.login(on) is not on:
                raise HttpError(409, 'Could not verify all the tasks. Check Task Scheduler on this PC.')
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
            return chatnames.titled_for_apps(self.sessions())
        if path == '/api/usage/refresh':  # Refresh on the usage page: Claude Code's own report, asked for now
            acct = self.feat.account_arg(body.get('account'))
            asked = self.fleet.refresh_usage(self.prefs().get('antigravity', False)) if acct == fleet_mod.ACCOUNT_DEFAULT else self.fleet.refresh_account(account=acct)
            return dict(self.usage(acct), asked=asked)
        if path == '/api/action':
            name, verb = self._machine(body), body.get('verb')
            if isinstance(verb, str) and verb in self.feat.ACTIONS:
                return self.feat.action(name, verb, body)
            if verb == 'cancel_card':
                self._by_person(origin)
                if self._non_person_sender(body, origin, ua):
                    raise HttpError(403, 'Only a person can cancel this card.')
                sid = body.get('sid')
                if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
                    raise HttpError(400, 'bad session id')
                return self._call(name, {'verb': verb, 'sid': sid, 'ticket': body.get('ticket')})
            if verb == 'relaunch':  # the iPhone app's form of POST /api/relaunch
                return self.relaunch_edit(body, origin=origin, ua=ua)
            if not isinstance(verb, str) or verb not in ACTION_VERBS:
                raise HttpError(400, 'unknown action')
            sid = body.get('sid')
            if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
                raise HttpError(400, 'bad session id')
            req = {'verb': verb, 'sid': sid}
            if verb in ('fresh', 'handoff', 'resume', 'rename', 'keep'):
                self._check_chat_action(name, sid, 'fork' if verb == 'resume' and body.get('fork') is True else verb)
            if verb == 'handoff':
                req['close'] = bool(body.get('close'))
            if verb == 'resume' and body.get('fork') is True:  # a copy of the chat under a new id; the original stays
                if 'fork' not in ((self.fleet.state.get(name) or {}).get('features') or []):
                    raise HttpError(409, f'Update Switchboard on {self._label(name)} to fork its chats.')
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
            held = verb == 'stop' and self.feat.subs.hold_reports(name, sid)
            try:
                r = self._call(name, req)
            except HttpError as e:
                if held and not getattr(e, 'maybe_delivered', False):
                    self.feat.subs.hold_reports(name, sid, False, created=held)
                raise
            if verb == 'stop' and isinstance(r, dict) and r.get('ok'):
                self.fleet.mark_stopped(name, sid)  # off the board now, not at the next poll
                self.bump()
            self._refresh_soon(name)
            return r
        if path == '/api/start-receipt':
            # A phone lost the reply. A miss must never reserve an ID or start a chat.
            rid, start = body.get('id'), body.get('start')
            if not isinstance(rid, str) or not REQUEST_RE.fullmatch(rid) or not isinstance(start, dict):
                raise HttpError(400, 'Expected the original request ID and start.')
            digest = hashlib.sha256(json.dumps(start, sort_keys=True, separators=(',', ':')).encode()).hexdigest()
            with self.once_lock:
                self.once_mem.open()
                first = self.onces.get(rid)
                if (not first or first.get('path') != '/api/new' or first.get('digest') != digest
                        or not first['done'].is_set() or self.clock() - first['at'] > ONCE_KEEP):
                    return {'ok': True}
                out = first.get('out')
                if (isinstance(out, dict) and out.get('ok') is True and out.get('machine') == 'server'
                        and isinstance(out.get('job'), str) and JOB_RE.fullmatch(out['job'])):
                    return {'ok': True, 'machine': 'server', 'job': out['job']}
            if getattr(first.get('err'), 'maybe_delivered', False):
                self.need_jobs()
                with self.jobs_lock:
                    for jid, job in self.jobs.items():
                        if job.get('request_receipt') == [rid, digest, first.get('reserved', first['at'])]:
                            return {'ok': True, 'job': jid, 'machine': 'server'}
            return {'ok': True}
        if path == '/api/new':
            return self._new_session(body, origin)
        if path == '/api/continue':
            by = 'chat' if self._non_person_sender(body, origin, ua) else ('you' if origin in features_mod.APP_ORIGINS else 'web')
            return self.continue_chat(body, by)
        if path == '/api/handover':
            return self.handover(body, 'chat' if self._non_person_sender(body, origin, ua) else origin, peer)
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
                self.bump()  # the answer clears the hold before the confirming poll
            self._poll_soon(body['machine'], 0.3)
            return {'ok': True}
        if path == '/api/prefs':
            if any(k in body for k in ('sub_limits', 'sub_ask', 'never_ask', 'sub_notify', 'chat_notify')):
                self._by_person('chat' if self._non_person_sender(body, origin, ua) else origin)
            return self.set_prefs(body, origin=origin)
        if path == '/api/setup/options':
            if isinstance(body, dict) and 'restore_notify' in body:
                self._by_person(origin)
            return self.set_setup_options(body)
        if path == '/api/setup/options/answer':
            return self.answer_options(body)
        if path == '/api/alerts':  # {"dismiss": id} or {"machine", "sid"}: gone from every device
            return self.alerts.post(body)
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
            self._token_add('widget_tokens.json', tok, body.get('name'), 8, owner=self.phones.claim(body.get('device'), tok))
            return {'ok': True}
        if path == '/api/devices':
            tok = body.get('token')
            import apns as apns_mod
            platform = body.get('platform', 'apns')
            valid = apns_mod.FCM_TOKEN_RE if platform == 'fcm' else TOKEN_RE
            if platform not in ('apns', 'fcm') or not isinstance(tok, str) or not valid.fullmatch(tok):
                raise HttpError(400, 'bad device token')
            seal = body.get('seal')  # optional: the phone's key for sealed notifications (32 bytes, base64url)
            seal = seal if isinstance(seal, str) and re.fullmatch(r'[A-Za-z0-9_-]{43}', seal) else None
            name = body.get('name') or ('Android' if platform == 'fcm' else 'iPhone')
            self._token_add('devices.json', tok, name, DEVICES_MAX, seal, self.phones.claim(body.get('device'), tok),
                            platform=platform,
                            can=['clear'] if isinstance(body.get('can'), list) and 'clear' in body['can'] else ())
            if platform == 'fcm' and not self.fcm_ready:
                return {'ok': True, 'push': False, 'note': 'Android notifications need the push gateway.'}
            if not self.push_ready:  # the phone is kept, so pushes start once the server is set up
                return {'ok': True, 'push': False, 'note': options_mod.push_view(False, self.push_state())['explain']}
            return {'ok': True, 'push': True}
        if path == '/api/push/devices':  # {"remove": id}: one phone's token, from the list in Settings
            if not isinstance(body.get('remove'), str):
                raise HttpError(400, 'Say which phone to remove.')
            return self.phones.remove(body['remove'])
        if path == '/api/push/test':  # "Send a test" in an app's settings: one notification to every registered phone
            if not self.push_test:
                return {'ok': False, 'why': options_mod.push_view(False, self.push_state())['explain'], 'devices': []}
            return self.push_test()
        r = self.feat.post(path, body, origin, peer, ua=ua)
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


# Answers that are packed for a client that asks for it. A list by name, so that an answer with a key or a pairing code in it can't
# get in by itself. Not the transcripts and browse either: they have what people wrote, and people paste keys into chats.
PACKED = {'/api/sessions', '/api/machines', '/api/models', '/api/chats'}
PACK_FROM = 8192


def takes_gzip(accept):
    """Whether an Accept-Encoding header asks for gzip. Python's own clients send "identity", and older apps send nothing."""
    for part in (accept or '').lower().split(','):
        name, _, q = part.partition(';')
        if name.strip() == 'gzip':
            return not re.fullmatch(r'\s*q\s*=\s*0(\.0*)?\s*', q)
    return False


def make_handler(app):
    class H(BaseHTTPRequestHandler):
        server_version = 'Switchboard'
        protocol_version = 'HTTP/1.1'
        timeout = 60  # a client that sends nothing for this long is dropped (slow or idle sockets never hold a thread)

        def setup(self):
            super().setup()
            try:  # head and body are two writes: a small body waited 40 ms for the client's ACK of the head
                self.connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, True)
            except OSError:  # the client already left (macOS says so here)
                pass

        def log_message(self, fmt, *args):
            pass

        def _send(self, code, data, ctype='application/json', cache='no-store', pack=False):
            if not isinstance(data, bytes):
                data = json.dumps(data).encode()
            pack = pack and len(data) >= PACK_FROM and takes_gzip(self.headers.get('Accept-Encoding'))
            if pack:
                data = gzip.compress(data, 1, mtime=0)
            self.send_response(code)
            self.send_header('Content-Type', ctype)
            self.send_header('Content-Length', str(len(data)))
            if pack:
                self.send_header('Content-Encoding', 'gzip')
                self.send_header('Vary', 'Accept-Encoding')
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

        def _file(self, machine, size, commit=True):
            cfg = getattr(app, 'server_cfg', None)
            if not cfg or cfg.keys == keys_mod.OFF:
                return None, 0
            # The second leg uses the hub target, which may differ from the display ID.
            # SSH never travels through a paired device with the same name.
            target = (app.fleet.machines.get(machine) or {}).get('target') or ''
            machine = target[len(nodes_mod.PREFIX):] if target.startswith(nodes_mod.PREFIX) else None
            if machine and machine == app.fleet.own_machine():
                machine = None
            port = self.client_address[1] if keys_mod.is_loopback(self.client_address[0]) else 0
            try:
                return relay_files.admit(app.state_dir, nodes_mod, port, machine, size, commit)
            except relay_files.Refused as e:
                raise HttpError(429, str(e))

        def _upload_body(self, machine, n):
            meter, slow = self._file(machine, n)
            if not slow:
                raw = self._body(n)
                if len(raw) != n:
                    raise HttpError(400, 'Upload interrupted. Try again.')
                return raw
            self._left = 0
            data = bytearray(self.rfile.read(n - slow))
            while slow:
                step = min(slow, 65536)
                meter.pace(step)
                chunk = self.rfile.read(step)
                data.extend(chunk)
                if len(chunk) != step:
                    break
                slow -= step
            if len(data) != n:
                raise HttpError(400, 'Upload interrupted. Try again.')
            return bytes(data)

        def _body(self, n):
            self._left = 0
            data = self.rfile.read(n) if n else b''
            if len(data) != n:
                self.close_connection = True
                raise HttpError(400, 'The request was interrupted.')
            return data

        def _refused(self):
            """Answers 403 and says True when this request is not for us: it comes from an address outside the
            user's own networks (whatever Host it sends), or it asks for a Host that is not this server's."""
            peer = self.client_address[0] if self.client_address else ''
            fwd = forwarded_for(self.headers)
            if not app.peer_ok(peer):
                self._send(403, {'ok': False, 'error': 'forbidden address'})
            elif self.headers.get(FUNNEL_HEADER) and not (app.server_cfg and app.server_cfg.any_peer):
                # through Tailscale Funnel: from the open internet, whatever address the proxy puts on it
                self._send(403, {'ok': False, 'error': 'forbidden address'})
            elif fwd is not None and not all(app.peer_ok(a) for a in fwd):
                # a proxy, here or elsewhere at home, passed on a request from an address the server does not answer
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
            if len(v) > 20 or not (v.isascii() and v.isdigit()) or len(self.headers.get_all('Content-Length') or []) > 1:
                self._left = None
                raise HttpError(400, 'bad Content-Length')
            return int(v)

        def _guarded(self, fn, pack=False):
            if self._refused():
                return
            try:
                code, data = 200, fn()
                data = data if isinstance(data, bytes) else json.dumps(data).encode()
            except HttpError as e:
                code, data = e.code, {'ok': False, 'error': str(e), **e.extra}
            except durable.Broken as e:
                log(f'not saved: {e}')
                code, data = 503, {'ok': False, 'error': str(e)}
            except Exception as exc:
                log('error: ' + traceback.format_exc())
                why = 'server error'
                if isinstance(exc, OSError):
                    if exc.errno == errno.ENOSPC or getattr(exc, 'winerror', None) in (39, 112):
                        why = "The home server's disk is full. Free up space there and check what was saved."
                    elif exc.errno == errno.EROFS:
                        why = "The home server's disk is read-only. Check write access and what was saved."
                code, data = 500, {'ok': False, 'error': why}
            try:
                self._send(code, data, pack=pack and code == 200)
            except OSError:  # the app went away: nobody is left to tell
                self.close_connection = True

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
                try:
                    length = str(headers.get('Content-Length') or '')
                    size = int(length) if length.isdecimal() and len(length) <= 18 else 0
                    meter, slow = self._file(None, size)
                    if meter and not size:
                        raise HttpError(409, 'Unknown file size. Connect directly to download it.')
                except HttpError as e:
                    return self._send(e.code, {'ok': False, 'error': str(e)})
                self.send_response(status)
                for k, v in headers.items():
                    self.send_header(k, v)
                self.send_header('Cache-Control', 'no-store')
                if 'Content-Length' not in headers:
                    self.send_header('Connection', 'close')
                    self.close_connection = True
                self.end_headers()
                left = int(headers['Content-Length']) if str(headers.get('Content-Length')).isdigit() else 0
                try:
                    while chunk := resp.read(releases_mod.CHUNK):
                        if slow:
                            meter.pace(min(len(chunk), max(0, slow - left + len(chunk))))
                        self.wfile.write(chunk)
                        left -= len(chunk)
                    if left > 0:  # GitHub went away, which reads as the end: closed now, so the app resumes at once
                        self.close_connection = True
                except OSError:  # the app went away; it resumes from where it stopped
                    self.close_connection = True

        def _stream(self, query):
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
                changes = query.get('changes') == ['1']
                since = query.get('since', [''])[0]

                def tell(event):
                    nonlocal since
                    # Capture before taking the snapshot. A bump during it must wake us again.
                    version = app.version
                    data = {'v': version}
                    if changes:
                        data = app.boards.change(version, lambda: app.get('/api/sessions'), since)
                        since = data['id']
                    self.wfile.write(f'event: {event}\ndata: {json.dumps(data)}\n\n'.encode())
                    return version

                self.wfile.write(b'retry: 2000\n')
                v = tell('hello')
                self.wfile.flush()
                end = time.monotonic() + STREAM_FOR
                told = time.monotonic()
                while time.monotonic() < end:
                    nv = app.wait_change(v, STREAM_BEAT)
                    if nv == v and time.monotonic() - told < STREAM_IDLE:
                        self.wfile.write(b': beat\n\n')
                    else:
                        # Also when nothing changed for a while: the phone loads the list only on a change, and
                        # on a quiet fleet its copy grew old enough to grey every chat as "as of 2m ago".
                        if nv != v:
                            time.sleep(0.12)  # a burst of changes goes out as one
                        v, told = tell('change'), time.monotonic()
                    self.wfile.flush()
            except OSError:
                pass
            finally:
                app.stream_slot(False)

        def _provider_icon(self, query):
            if self._refused():
                return
            names = query.get('name') or []
            data = app.provider_icon(names[0]) if len(names) == 1 else None
            if data is None:
                return self._send(404, {'ok': False, 'error': 'not found'})
            self._send(200, data, 'image/png', 'no-store')

        def do_GET(self):
            u = urlsplit(self.path)
            path = u.path
            if path == '/api/stream':
                return self._stream(parse_qs(u.query))
            if path == '/api/file-check':
                def check_file():
                    q = parse_qs(u.query)
                    size = q.get('size', [''])[0]
                    if not size.isdecimal() or len(size) > 10:
                        raise HttpError(400, 'Check the file size.')
                    meter, slow = self._file(q.get('machine', [''])[0], int(size), False)
                    return {'ok': True, 'shared_relay': bool(meter), 'slower': bool(slow)}
                return self._guarded(check_file)
            artifact = re.fullmatch(r'/api/remote_run/(r-[0-9a-f]{12})/file', path)
            if artifact:
                def fetch_artifact():
                    try:
                        return app.feat.workspace.fetch_remote_file(artifact.group(1), parse_qs(u.query),
                                                                    admit=lambda m: self._file(m, 1, False)[0])
                    except relay_files.Refused as e:
                        raise HttpError(429, str(e))
                return self._guarded(fetch_artifact)
            if path.startswith('/api/files/') and 'name' in parse_qs(u.query, keep_blank_values=True):
                def preview_file():
                    meter, _ = self._file(path.split('/')[-1], 1, False)
                    query = parse_qs(u.query, keep_blank_values=True)
                    if not meter:
                        return app.get(path, query)
                    try:
                        data = app.get(path, query, preview_limit=meter.take()['left'])
                        text = (data.get('file') or {}).get('text')
                        if text:
                            meter.pace(meter.take(len(text.encode()), True)['slow'])
                        return data
                    except relay_files.Refused as e:
                        raise HttpError(429, str(e))
                return self._guarded(preview_file)
            if path.startswith('/api/app/files/'):
                return self._app_file(path[len('/api/app/files/'):])
            if path == '/api/provider-icon':
                return self._provider_icon(parse_qs(u.query, keep_blank_values=True))
            if path.startswith('/api/'):
                return self._guarded(lambda: app.get(path, parse_qs(u.query, keep_blank_values=True),
                                                     self.headers.get('Host') or '',
                                                     self.client_address[0] if self.client_address else ''), pack=path in PACKED)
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
            self._left = int(v) if len(v) <= 20 and v.isascii() and v.isdigit() and not self.headers.get('Transfer-Encoding') else None

            def deliver(query, raw):
                rid = self.headers.get('X-Request-Id') or ''
                if re.fullmatch(r'[0-9A-Fa-f]{8}(?:-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}', rid):
                    rid = uuid.UUID(rid).hex  # iPhone uploads use UUID strings.
                if not REQUEST_RE.fullmatch(rid):
                    return app.upload(query, raw)
                signature = {'machine': query.get('machine', [''])[0], 'name': query.get('name', [''])[0],
                             'sha256': hashlib.sha256(raw).hexdigest()}
                return app.once(rid, lambda: app.upload(query, raw), path, signature)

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
                    meter, slow = self._file(b['machine'], len(raw))
                    if slow:
                        meter.pace(slow)
                    return deliver({'machine': [b['machine']], 'name': [str(b.get('name') or 'file')[:120]]}, raw)
                if self.headers.get('X-Switchboard') != '1' or 'application/octet-stream' not in ctype:
                    raise HttpError(403, 'missing X-Switchboard header')
                n = self._length()
                if n > UPLOAD_MAX:
                    raise HttpError(413, f'That file is {_mb(n)}. Files up to {_mb(UPLOAD_MAX)} can be attached.')
                query = parse_qs(u.query, keep_blank_values=True)
                return deliver(query, self._upload_body(query.get('machine', [''])[0], n))
            if path == '/api/upload':
                return self._guarded(lambda: app.trace.request(path, self.headers.get('X-Switchboard-Trace'), upload))

            def run():
                if self.headers.get('X-Switchboard') != '1' or 'application/json' not in (self.headers.get('Content-Type') or ''):
                    raise HttpError(403, 'missing X-Switchboard header')
                n = self._length()
                if n > {'/api/voice_mode': 5_000_000, '/api/trace': taptrace.PHONE_MAX}.get(path, 1_000_000):
                    raise HttpError(413, 'too large')
                try:
                    body = json.loads(self._body(n) or b'{}')
                except (ValueError, RecursionError):  # RecursionError: brackets nested thousands deep; it was a 500
                    raise HttpError(400, 'bad json')
                if not isinstance(body, dict):
                    raise HttpError(400, 'bad json')
                # Voice checks the sender before consulting its own message receipt. Never cache
                # spoken text in the generic HTTP reply cache or reuse a lease renewal.
                if path == '/api/voice_mode':
                    rid = self.headers.get('X-Request-Id')
                    if body.get('op') == 'board' and body.get('counts') is True and body.get('text'):
                        return app.once(rid, lambda: app.post(
                            path, body, self.headers.get('User-Agent') or '', self.headers.get('Host') or '',
                            self.client_address[0] if self.client_address else ''), 'voice-board', body)
                    if body.get('op') == 'next' and 'message_id' not in body and rid and REQUEST_RE.fullmatch(rid):
                        body['message_id'] = rid
                    return app.post(path, body, self.headers.get('User-Agent') or '', self.headers.get('Host') or '',
                                    self.client_address[0] if self.client_address else '')
                if path == '/api/failover' and body.get('op') == 'resolve':
                    rid = self.headers.get('X-Request-Id') or ''
                    body['_choice_request'] = rid if REQUEST_RE.fullmatch(rid) else ''
                return app.once(self.headers.get('X-Request-Id'), lambda: app.post(
                    path, body, self.headers.get('User-Agent') or '', self.headers.get('Host') or '',
                    self.client_address[0] if self.client_address else ''), path, body)
            self._guarded(lambda: app.trace.request(path, self.headers.get('X-Switchboard-Trace'), run))
    return H


GONE = (ConnectionResetError, BrokenPipeError, ConnectionAbortedError, TimeoutError, socket.timeout)


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def server_bind(self):
        """http.server's own looks up this computer's full name before anything can connect. Where DNS is slow or
        missing that takes long enough for an update to give the new server up. Nothing here uses the name."""
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]

    def handle_error(self, request, client_address):
        """A client that went away mid-request (a phone leaving wifi, an app quitting, a power cut) is not an error
        of ours: no traceback for it. Anything else is still printed in full."""
        if isinstance(sys.exc_info()[1], GONE):
            return
        super().handle_error(request, client_address)


class Server6(Server):
    address_family = socket.AF_INET6

    def server_bind(self):
        # "::" is every IPv6 address: Linux would add every IPv4 one to it, which was not asked for
        self.socket.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
        super().server_bind()


def make_server(host, port, app):
    if ':' in host:  # getaddrinfo: the scope of a link-local address (fe80::1%en0) becomes its number
        addr = socket.getaddrinfo(host, port, socket.AF_INET6, socket.SOCK_STREAM, 0, socket.AI_NUMERICHOST)[0][4]
        return Server6(addr, make_handler(app))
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
        # Concurrent alerts must never change the Apple sender's platform.
        self.fcm = None
        if isinstance(apns, self.m.Gateway):
            from copy import copy
            self.fcm = copy(apns)
            self.fcm.platform = 'fcm'
        self.router = self.m.Router(apns, self.sleep) if apns else None
        self.apns = apns

    def attach(self, app):
        self.app = app
        app.push_state, app.push_test = self.state, self.test
        self._wire()

    def _wire(self):
        self.app.push_ready = bool(self.apns)
        self.app.fcm_ready = self.fcm is not None
        if self.apns:
            self.app.widget_pusher, self.app.live_pusher, self.app.clear_pusher = self.widgets, self.live, self.clear

    def _reload(self):
        with self.lock:
            self._reload_locked()

    def _reload_locked(self):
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

    def _alert_one(self, tok, title, body, url, kind, group, registration):
        """One alert to one phone: (outcome, why not). The token is forgotten when Apple says it is gone."""
        sender = self.fcm if isinstance(registration, dict) and registration.get('platform') == 'fcm' else self.apns
        if sender is None:
            return self.m.FAILED, 'Android notifications need the push gateway.'
        seen = []

        def call(sb):
            seen.append(sender.push(tok, title, body, url, thread=kind, collapse=group, sandbox=sb))
            return seen[-1]
        try:
            got = self.router.send(tok, call, lambda line: log(f'apns {kind} {line}'))
            status, resp = seen[-1] if seen else (0, '')
            why = None if got == self.m.SENT else self.m.why(status, resp or '')
            if got == self.m.GONE:
                self.app.token_gone('devices.json', tok, registration)
        except Exception as e:
            log(f'apns {kind} {self.m.phone_id(tok)} failed: {type(e).__name__}')
            got, why = self.m.FAILED, 'The home computer could not send it.'
        return got, why

    def alert(self, title, body, url, kind='jobs', group=None):
        """Every registered phone gets it. [{name, ok, why}] per phone, for a caller that wants to say how it went."""
        self._reload()
        if not self.apns:
            return []
        self.app.phones.sync_quietly(log)
        out = []
        for tok, d in list(self.app.devices().items()):  # one phone's trouble never keeps the push from the others
            if tok not in self.app.devices():
                continue  # removed while the push went to the phones before it
            got, why = self._alert_one(tok, title, body, url, kind, group, d)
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
        self.app.phones.sync_quietly(log)
        for tok, d in list(self.app.widget_tokens().items()):
            if tok not in self.app.widget_tokens():
                continue
            try:
                got = self.router.send(tok, lambda sb: self.apns.push_widgets(tok, sandbox=sb), lambda line: log('widget push ' + line))
                if got == self.m.GONE:
                    self.app.token_gone('widget_tokens.json', tok, d)
            except Exception as e:
                log(f'widget push {self.m.phone_id(tok)} failed: {type(e).__name__}')

    def clear(self, group, before):
        """The alert sent with this `group` is answered or dismissed: every phone whose app can take it off its screen
        is told to, silently. One that came after `before` stays."""
        self.app.phones.sync_quietly(log)
        for tok, d in list(self.app.devices().items()):
            if not isinstance(d, dict) or 'clear' not in (d.get('can') or []) or tok not in self.app.devices():
                continue
            try:
                sender = self.fcm if d.get('platform') == 'fcm' else self.apns
                if sender is None:
                    continue
                got = self.router.send(tok, lambda sb: sender.push_clear(tok, group, before, sandbox=sb), lambda line: log('clear push ' + line))
                if got == self.m.GONE:
                    self.app.token_gone('devices.json', tok, d)
            except Exception as e:
                log(f'clear push {self.m.phone_id(tok)} failed: {type(e).__name__}')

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
    """Announces the server on the local network (bonjour.py), unless nothing there could reach it: keys only,
    a server.json that was lost, or one that listens on 127.0.0.1 and names no other address. How it was announced, or None."""
    if not server_cfg.announce:
        log('bonjour: not announced, because this server answers this computer only'
            + (' (keys only)' if server_cfg.keys == keys_mod.ONLY else ''))
        return None
    if how is None:
        how = bonjour_mod.announce  # the iPhone app finds the server on the network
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
    sender = apns_mod.Apns(apns_key_path(cfg, conf), conf['key_id'], conf['team'], conf['topic'], sandbox=conf.get('sandbox', True))
    why = apns_mod.cannot_send()
    if why:
        raise ValueError(why)
    return sender


def folders(env=None):
    """(config, state): ~/.config/switchboard and ~/.local/share/switchboard, unless SWITCHBOARD_CONFIG_DIR and
    SWITCHBOARD_STATE_DIR name others (a run beside the installed one, with SWITCHBOARD_PORT)."""
    env, home = os.environ if env is None else env, Path.home()
    return (Path(env.get('SWITCHBOARD_CONFIG_DIR') or home / '.config' / 'switchboard'),
            Path(env.get('SWITCHBOARD_STATE_DIR') or home / '.local' / 'share' / 'switchboard'))


def first_start(cfg, state):
    """A new server's prefs.json (options.fresh), before this start writes anything: phone notifications start off
    there too. A machine list with no prefs.json is a server that lost it: that one's alerts stay as they are by
    default, and App._migrate_options does the rest."""
    path = Path(state) / 'prefs.json'
    if not (Path(cfg) / 'fleet.json').exists() and durable.load(path, {}, dict, keep=True)[1] == durable.ABSENT:
        durable.put(path, json.dumps(options_mod.fresh(), indent=1))
        log('options: a new server: every optional setting starts off')


def _start_after_poll(gate, work):
    if not gate.acquire(blocking=False):
        return

    def run():
        try:
            work()
        finally:
            gate.release()

    try:
        threading.Thread(target=run, daemon=True).start()
    except Exception:
        gate.release()
        raise


def main():
    global REPEATS
    REPEATS = logfile.Repeats(_write_log)
    logfile.keep(serverctl.log_folder(), REPEATS)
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
    try:
        ports_mod.recover(cfg)
    except OSError:
        log('Could not finish updating local addresses. Check the settings files and restart the server.')
    first_start(cfg, state)
    holder = []  # the Pushers, once made: a gateway sender asks its app for a phone's sealing key
    load = lambda: load_push(cfg, lambda tok: holder[0].app.push_key(tok) if holder and holder[0].app else None)  # noqa: E731
    apns, why = load()
    if not apns:
        log(f'push disabled: {why}' if why else 'push disabled: no apns.json')
    push = Pushers(apns, why=why, load=load)
    holder.append(push)

    try:
        server_cfg = ServerConfig(cfg, state)
    except BadConfig as e:
        log(str(e))
        raise SystemExit(1)
    fleet_cfg = fleet_mod.FleetConfig(cfg / 'fleet.json', seed=state / 'machines.json')
    app = App(fleet_mod.Fleet(fleet_cfg.load(), transport=nodes_mod.transport), state, Path(__file__).resolve().parent / 'web',
              pusher=push.alert, cfg_dir=cfg, server_cfg=server_cfg)
    push.attach(app)
    app.carry_on()
    app.alerts.start()
    announce(server_cfg)
    if app.addresses:
        app.addresses.get()  # start working out the addresses, so the first app to connect gets them

    after = threading.Lock()

    def poller():
        while True:
            try:
                app.fleet_open()  # when fleet.json would not open at the start
                nodes_mod.sync(app.fleet, poll_new=False)  # the full poll below includes newly linked computers
                app.fleet.poll()
                app.alerts.soon()  # also when nothing changed: quiet hours end, a question has waited long enough
                _start_after_poll(after, app.feat.after_poll)  # stops and probes never hold up a poll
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
    notesfeed_mod.Feed(state, on=lambda: app.prefs()['model_notes_updates'], log=log).start()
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
    logfile.safe_output()
    main()
