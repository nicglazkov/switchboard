#!/usr/bin/env python3
"""A stand-in Switchboard server for screenshots and driving the desktop app with no fleet behind it.

Serves native/scripts/fixtures/fixture.json as /api/sessions (times shifted to now, so warm chats stay warm), the status
note from server/notes.py, and small canned replies for the other GETs. POSTs are accepted and remembered
(prefs and machines change in memory); nothing reaches a real machine.

    python3 native/scripts/fixture-server.py [port]          default port 8139
    SWITCHBOARD_URL=http://127.0.0.1:8139 target/shots/Switchboard
"""
import copy, json, re, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'server'))
import notes  # noqa: E402
import os  # noqa: E402
sys.path.insert(0, str(ROOT / 'agent'))
os.environ.setdefault('SB_HOME', str(Path(os.environ.get('TMPDIR', '/tmp')) / 'sb-fixture-home'))
import sb  # noqa: E402  (the agent's cost model, so every chat carries the cost a real agent sends)
# How old the plan numbers are, in seconds (SB_FIXTURE_LIMITS_AGE), to see the "as of" states.
LIMITS_AGE = float(os.environ.get('SB_FIXTURE_LIMITS_AGE') or 60)
import features  # noqa: E402  (tab groups: the server's own store and rules, kept in a scratch file)
import options as options_mod  # noqa: E402  (the opt-in switches, as the server words them)
import flags as flags_mod  # noqa: E402  (what a chat runs with, in the server's words)
import models as models_mod  # noqa: E402  (the model menu, as the server builds it)
import fleet as fleet_mod  # noqa: E402  (what a computer says of OpenCode, as the server passes it on)

# The model catalog an agent reports (agent model_catalog), for GET /api/models: a new Fable the chats have not run on.
CATALOG = {'fetched': 1, 'targets': {'fable': 'claude-fable-5-2', 'opus': 'claude-opus-5-5', 'sonnet': 'claude-sonnet-5-5',
                                     'haiku': 'claude-haiku-5-5'},
           'models': [{'id': 'claude-opus-5-5', 'name': 'Opus 5.5', 'desc': 'For complex work and everyday tasks', 'main': True},
                      {'id': 'claude-fable-5-2', 'name': 'Fable 5.2', 'desc': 'For your toughest challenges', 'main': True},
                      {'id': 'claude-sonnet-5-5', 'name': 'Sonnet 5.5', 'desc': 'Most efficient for simpler tasks', 'main': True},
                      {'id': 'claude-haiku-5-5', 'name': 'Haiku 5.5', 'desc': 'Fastest for quick answers', 'main': True}]
           + [{'id': f'claude-{m}', 'name': n, 'main': False} for m, n in
              [('fable-5-1', 'Fable 5.1'), ('fable-5', 'Fable 5'), ('opus-5', 'Opus 5'), ('opus-4-8', 'Opus 4.8'),
               ('sonnet-5', 'Sonnet 5'), ('sonnet-4-6', 'Sonnet 4.6'), ('haiku-4-5-20251001', 'Haiku 4.5')]]}


# The effort levels each model takes, as a newer server adds them to GET /api/models (efforts, default_effort).
EFFORTS = {'haiku': [], 'sonnet': ['low', 'medium', 'high', 'max']}

# A whole address, at a port where nothing listens: the app completes a short one with the hub's port, and on a computer
# with a Switchboard that is the real one.
NO_TERM = 'ws://127.0.0.1:1/term?t=fixture'


def with_efforts(v):
    every = []
    for r in list(v.get('models') or []) + list(v.get('more') or []):
        fam = next((f for f in ('haiku', 'sonnet') if f in r.get('id', '') or f in r.get('version', '')), None)
        r['efforts'] = EFFORTS[fam] if fam else ['low', 'medium', 'high', 'xhigh', 'max']
        r['default_effort'] = 'high' if r['efforts'] else None
        every += [e for e in r['efforts'] if e not in every]
    v['efforts'] = every
    return v


# A Codex account's list (GET /api/models?account=codex), as its Codex reports it.
CODEX_MODELS = {'agent': 'codex', 'models': [
    {'id': 'gpt-5.5-codex', 'label': 'gpt-5.5-codex', 'description': 'Tuned for coding work', 'default': True,
     'efforts': ['low', 'medium', 'high', 'xhigh'], 'default_effort': 'medium'},
    {'id': 'gpt-5.5', 'label': 'gpt-5.5', 'description': 'For broad work', 'efforts': ['minimal', 'low', 'medium', 'high'],
     'default_effort': 'medium'},
    {'id': 'gpt-5.5-mini', 'label': 'gpt-5.5-mini', 'description': 'Faster and cheaper', 'efforts': ['medium', 'high'],
     'default_effort': 'medium'}], 'more': [], 'efforts': ['minimal', 'low', 'medium', 'high', 'xhigh']}


# What a model is good and bad at (#629), from the server's own file, for the newest version of each alias.
try:
    NOTES = json.loads((ROOT / 'server/model_notes.json').read_text(encoding='utf-8'))['models']
except OSError:
    NOTES = {}


# SB_FIXTURE_HANDOVER: the pictures show this month's models.
NOW_MODELS = {'claude-opus-5-5': 'claude-opus-5-6', 'claude-sonnet-5-5': 'claude-sonnet-5-6', 'gpt-5.5-codex': 'gpt-6.3-astra',
              'gemini-3-pro': 'gemini-4-neon'}


def list_of(agent, *rows):
    return {'agent': agent, 'models': [{'id': i, 'label': n, 'description': '', 'efforts': [], 'default': k == 0} for k, (i, n) in enumerate(rows)],
            'more': [], 'efforts': []}


CODEX_NOW = list_of('codex', ('gpt-6.3-astra', 'GPT-6.3 Astra'), ('gpt-6.2-sol', 'GPT-6.2 Sol'), ('gpt-6.1-terra', 'GPT-6.1 Terra'), ('gpt-6-luna', 'GPT-6 Luna'))
AGY_NOW = list_of('antigravity', ('gemini-4-neon', 'Gemini 4 Neon'), ('gemini-4-carbon', 'Gemini 4 Carbon'), ('gemini-helium', 'Gemini Helium'))
for _r in AGY_NOW['models'][:2]:
    _r['efforts'] = ['low', 'medium', 'high']


def with_about(v):
    for r in (v.get('models') or []) + (v.get('more') or []):
        newest = 'claude-' + re.sub(r'[ .]', '-', (r.get('detail') or '').lower())  # "Opus 5.5", behind an alias
        about = NOTES.get(r['id']) or NOTES.get(newest)
        if about:
            r['about'] = about
    return v


# SB_FIXTURE_HANDOVER=1: every computer can hand a chat to another provider's model (#628), and the preview has a note.
HANDOVER = bool(os.environ.get('SB_FIXTURE_HANDOVER'))
HANDOVER_VIEW = {
    'ok': True, 'messages': 84, 'tokens_guess': 31000,
    'note': 'Goal: make the importer read last year\'s files without a second pass.\n\nDecided: keep the old date format for'
            ' reading only. Write the new one everywhere.\n\nWhere it stands: the parser is done and its tests pass. The'
            ' command line still uses the old reader.\n\nNext: switch the command line over, then remove the old reader.',
    'carries': ['The full transcript, as a file it can read.', 'The folder and its files'],
    'lost': ['Tools and connectors that were on in this chat', 'Permissions you gave in this chat']}


# SB_FIXTURE_SERVER=ok|old|updating|failed|stopped: Settings > Server. "old" is a server from before 0.8.11 (no
# /api/server), "updating" is part way through a download, "stopped" has the hub down.
SERVER_MODE = os.environ.get('SB_FIXTURE_SERVER') or 'ok'


def server_info():
    now = time.time()
    up = None
    if SERVER_MODE == 'updating':
        up = {'step': 'downloading', 'version': '0.8.12', 'from': '0.8.11', 'started': now - 8, 'at': now, 'ok': None,
              'got': 3_100_000, 'total': 7_400_000}
    elif SERVER_MODE == 'failed':
        up = {'step': 'downloading', 'version': '0.8.12', 'from': '0.8.11', 'started': now - 300, 'at': now - 240,
              'ok': False, 'finished': now - 240, 'error': "the download doesn't match the release's signed list, so it was not installed"}
    return {'ok': True, 'version': '0.8.11', 'commit': 'abc1234', 'mode': 'systemd', 'started': now - 3 * 86400 - 5000,
            'host': 'homeserver', 'os': 'Ubuntu 24.04.1 LTS', 'python': '3.12.3',
            'hub': {'installed': True, 'running': SERVER_MODE != 'stopped', 'version': '0.8.11', 'open': 3, 'linked': 2},
            'downloads': {'running': True}, 'disk': {'free': 182_000_000_000, 'total': 250_000_000_000},
            'can_manage': True, 'why_not': None, 'update': up,
            'install_line': 'curl -fsSL https://github.com/nicglazkov/switchboard/releases/latest/download/get-server.sh | bash'}


SERVER_LOG = '\n'.join(f'2026-10-23T09:{m:02d}:00-0700 homeserver python3[812]: GET /api/sessions 200 ({m % 7 + 2} ms)'
                        for m in range(0, 40))


class HttpError(Exception):
    def __init__(self, code, msg):
        super().__init__(msg)
        self.code, self.msg = code, msg


GROUPS = features.Groups(Path(os.environ['SB_HOME']) / 'fixture-groups.json', HttpError)
# SB_FIXTURE_GROUPS=1: three tab groups to start with (a long name, a short one, one with no name), 8 of the chats.
SEED_GROUPS = [
    {'id': 'a1b2c3d4', 'name': 'Switchboard Mac and iPhone polish pass', 'color': 'blue',
     'members': ['c03ef0d9-fb19-40d7-ba39-eca0294f5d87', '0cc479d1-37ab-40d6-872d-23f341ecf872', 'f81f1ac9-8f5d-4eb3-a97f-d1067b4497b7']},
    {'id': 'b2c3d4e5', 'name': 'Kitchen', 'color': 'red',
     'members': ['5c283686-ec27-4c97-b3d1-5495d5faa56b', 'eb945c42-96ca-48a5-8b10-94cd51d1bf18', 'a0ef6336-80ee-4b71-9202-e0da39469e21']},
    {'id': 'c3d4e5f6', 'name': '', 'color': 'green',
     'members': ['df98b800-4ebc-42da-ac85-2792f47625d7', '784a23de-69e0-4424-995c-b30a4edb42bb']},
]
GROUPS.path.parent.mkdir(parents=True, exist_ok=True)
GROUPS.path.write_text(json.dumps(SEED_GROUPS if os.environ.get('SB_FIXTURE_GROUPS') else []))

# SB_FIXTURE_CHANGES=pr,shared: code changes and a pull request on every chat (the words are in fixtures/code_changes.py).
# Default is pr,shared so SB_SHOT=changes works out of the box; set SB_FIXTURE_CHANGES=off to disable.
sys.path.insert(0, str(ROOT / 'native/scripts/fixtures'))
import code_changes  # noqa: E402
_CHANGES_ENV = os.environ.get('SB_FIXTURE_CHANGES')
CHANGES = None if _CHANGES_ENV in ('0', 'off') else code_changes.Changes(_CHANGES_ENV or 'pr,shared')
FIX = json.loads((ROOT / 'native/scripts/fixtures/fixture.json').read_text(encoding='utf-8'))
START = time.time()
# SB_FIXTURE_AUTOSTOP=off: Stop idle chats set to Never, so every idle chat shows on the cleanup card. On (the
# default), the chats that stop by themselves are marked `auto` and the card leaves them off; the last one is held
# by a command and is not marked, so it stays. SB_FIXTURE_AUTOSTOP=all: every chat is marked, nothing is left.
PREFS = {'chrome_machine': None, 'last': None, 'presets': [], 'summary_model': 'opus',
         'auto_stop_h': 0 if os.environ.get('SB_FIXTURE_AUTOSTOP') == 'off' else 6,
         'chat_starts': True, 'sub_limits': {'chat': 5, 'computer': 5, 'all': 12, 'line': 20, 'lines': 80},
         'cmd_stop_h': 24, 'show_claude_procs': False, 'model_notes_updates': True,
         'quiet_hours': {'on': True, 'from': '22:00', 'to': '07:00'}, 'hide_alert_text': False,
         'appearance': {'theme': 'system', 'term': {'scheme': 'converge-dark', 'size': None, 'size_phone': None,
                                                    'cursor': 'block', 'blink': True}}}
VERSION = {'version': '0.1.0', 'build': 'fixture'}
# The opt-in switches, worded by the server's own options.py. SB_FIXTURE_OPTIONS=on starts them all on (an install
# that had them before); SB_FIXTURE_PUSH=1 has iPhone notifications set up.
OPTIONS = {k: os.environ.get('SB_FIXTURE_OPTIONS') == 'on' for k in options_mod.KEYS}
if os.environ.get('SB_FIXTURE_LATER'):
    PREFS['continue_at_reset'] = False
PUSH_READY = bool(os.environ.get('SB_FIXTURE_PUSH'))

# SB_FIXTURE_COMPACT: Settings > Context window. Words separated by commas:
#   a number (500000, 250000)  the value the server starts with, switched on
#   on                         switched on at 300000
#   mixed   Laptop has a value its user set (500000), Tower's helper is older (knows 300k only, reports nothing)
#   models  Laptop has a window per model saved in Claude Code (/autocompact) instead
#   slow    computers follow a change a few seconds late, to see "Changing to ..."
#   old     a server from before the value existed: the switch only, and nothing reported per computer
COMPACT_WORDS = [w for w in (os.environ.get('SB_FIXTURE_COMPACT') or '').split(',') if w]
COMPACT_OLD = 'old' in COMPACT_WORDS
COMPACT = {'at': next((int(w) for w in COMPACT_WORDS if w.isdigit()), options_mod.COMPACT_DEFAULT), 'changed': 0.0}
if any(w.isdigit() or w == 'on' for w in COMPACT_WORDS):
    OPTIONS['setup_compact_window'] = True
COMPACT['was'] = (OPTIONS['setup_compact_window'], COMPACT['at'])  # what the computers have until they follow


def compact_seen(name):
    """What one computer's helper reports about its own compact window (agent/sb.py compact_state)."""
    if COMPACT_OLD or ('mixed' in COMPACT_WORDS and name == 'tower'):
        return None
    if 'mixed' in COMPACT_WORDS and name == 'laptop':
        return {'set': True, 'raw': '500000', 'value': 500_000, 'own': False, 'other': None}
    if 'models' in COMPACT_WORDS and name == 'laptop':
        return {'set': False, 'raw': None, 'value': None, 'own': False, 'other': 'models'}
    late = 'slow' in COMPACT_WORDS and time.time() - COMPACT['changed'] < 6
    on, at = COMPACT['was'] if late else (OPTIONS['setup_compact_window'], COMPACT['at'])
    if not late:
        COMPACT['was'] = (on, at)
    return {'set': on, 'raw': str(at) if on else None, 'value': at if on else None, 'own': on, 'other': None}


def prefs_view():
    view = options_mod.view(OPTIONS, PUSH_READY, PREFS.get('notify'), COMPACT['at'])
    if COMPACT_OLD:
        view.pop('compact')
    return dict(PREFS, ok=True, **view)


# SB_FIXTURE_LIBRARY=auto: a tool library from a server that knows Auto (tools say `auto` and `when`, chats say
# `tools_mode`); SB_FIXTURE_LIBRARY=old: the same library from an older server, with no Auto.
LIB_MODE = os.environ.get('SB_FIXTURE_LIBRARY') or ''
LIB = {'tools': [
    {'name': 'web-fetch', 'description': 'Fetch pages that block plain requests', 'kinds': ['mcp'], 'mode': 'local', 'latest': 3,
     'auto': True, 'when': 'A page answers with a Cloudflare or Akamai block, after a normal fetch failed'},
    {'name': 'video-notes', 'description': 'Search YouTube and read transcripts, comments and frames', 'kinds': ['skill'], 'mode': 'local', 'latest': 2,
     'auto': True, 'when': ''},
    {'name': 'price-check', 'description': 'Prices, sold listings and seller details from online marketplaces', 'kinds': ['skill'], 'mode': 'local', 'latest': 1,
     'auto': True, 'when': ''},
    {'name': 'home-assistant', 'description': 'Read and switch lights, blinds and sensors at home', 'kinds': ['mcp'], 'mode': 'local', 'latest': 4,
     'auto': True, 'when': 'Anything about lights, blinds, curtains or sensors at home'},
    {'name': 'personal-gdocs', 'description': 'Personal Sheets and Docs', 'kinds': ['mcp'], 'mode': 'local', 'latest': 1,
     'auto': True, 'when': 'Reading or writing a Sheet or Doc the user shared with it'},
    {'name': 'image-edit', 'description': 'Image editing through a local editor', 'kinds': ['mcp'], 'mode': 'local', 'latest': 1,
     'auto': True, 'when': ''},
    {'name': 'api-hub', 'description': 'Paid scrapers and data APIs (costs money per call)', 'kinds': ['mcp'], 'mode': 'local', 'latest': 1,
     'auto': False, 'when': 'Only when nothing local can get the page, and say the cost'},
], 'defaults': ['video-notes'], 'machines': {}}


# SB_FIXTURE_BUDGET=ok|over|hard|lifted: the usage budget (docs/specs/2026-10-13-usage-budget.md) with today at 7%,
# 18% (over the 14.3% budget), 22% (past a 20% hard limit) or 22% with the hard limit lifted.
BUDGET_MODE = os.environ.get('SB_FIXTURE_BUDGET') or ''
BUDGET = {'daily': 14.3, 'five_hour': None, 'hard': {'on': BUDGET_MODE in ('hard', 'lifted'), 'daily': 20.0, 'five_hour': None},
          'lifted_until': time.time() + 3 * 3600 if BUDGET_MODE == 'lifted' else None}


def budget():
    """Settings and a status worked out the way server/budget.py does, from a fixed today."""
    s = copy.deepcopy(BUDGET)
    today = {'ok': 7.0, 'over': 18.0}.get(BUDGET_MODE, 22.0)
    h = s['hard']
    lifted = bool(s['lifted_until'] and s['lifted_until'] > time.time())
    over_daily = s['daily'] is not None and today >= s['daily']
    over_hard = h['on'] and h['daily'] is not None and today >= h['daily']
    fmt = lambda x: f'{x:g}'
    summary = f'Today: {fmt(today)}% of the week' + (f' (budget {fmt(s["daily"])}%, {"over" if over_daily else "under"}).' if s['daily'] is not None else '.')
    summary += ' Week: 51%, on pace for 112%. 5 hours: 4%. Hard limit: ' + (f'{fmt(h["daily"])}% a day' if h['on'] else 'off') + '.'
    st = {'known': True, 'today': today, 'week': 51.0, 'five_hour': 4.0, 'over_daily': over_daily, 'over_five_hour': False,
          'over_budget': over_daily, 'over_hard': over_hard, 'hard_reason': 'daily' if over_hard else None, 'lifted': lifted,
          'blocking': over_hard and not lifted, 'summary': summary}
    return {'settings': s, 'status': st}


def budget_post(body):
    op = body.get('op')
    if op == 'lift':
        BUDGET['lifted_until'] = time.time() + 3 * 3600
    elif op == 'unlift':
        BUDGET['lifted_until'] = None
    elif op == 'set':
        for k in ('daily', 'five_hour'):
            if k in body:
                BUDGET[k] = body[k]
        for k, v in (body.get('hard') or {}).items():
            BUDGET['hard'][k] = v
    else:
        raise HttpError(400, 'Unknown op.')
    return dict(budget(), ok=True)


def library():
    d = copy.deepcopy(LIB)
    if LIB_MODE != 'auto':
        for t in d['tools']:
            t.pop('auto', None)
            t.pop('when', None)
    return d


# SB_FIXTURE_SENT=1: tasks that chats sent with run_on, in every state: working, stopped at a prompt, finished with
# the report read or not, and stopped without one. They carry `sent` as the server's Dispatch.mark writes it.
# On by default so SB_SHOT=sent shows real entries; set SB_FIXTURE_SENT=0 to disable.
SENT = os.environ.get('SB_FIXTURE_SENT', '1') not in ('0', 'off', 'false')


def dispatch_list(d):
    """GET /api/dispatch: sent tasks shown in the Scheduled work popover."""
    boss = next((s for s in d['machines'][0]['sessions'] if s.get('kind') == 'interactive'), d['machines'][0]['sessions'][0])
    sender = {'title': boss.get('title'), 'label': d['machines'][0].get('label') or 'Studio', 'sid': boss['sid']}
    return {'ok': True, 'tasks': [
        {'id': 'd-000000000001', 'state': 'working', 'name': 'Run the maps API test suite',
         'task': 'Run the full maps API test suite on Tower and report any flaky tests.',
         'machine': 'tower', 'label': 'Tower', 'from': sender, 'note': 'Running 42 integration tests.',
         'error': None, 'stopping': False, 'later': None, 'can': ['stop']},
        {'id': 'd-000000000002', 'state': 'asked', 'name': 'Install the test tools for the parser',
         'task': 'Install parser test fixtures on Laptop.',
         'machine': 'laptop', 'label': 'Laptop', 'from': sender, 'note': 'Waiting for permission to run npm install.',
         'error': None, 'stopping': False, 'later': None, 'can': ['stop']},
        {'id': 'd-000000000003', 'state': 'queued', 'name': 'Check the Windows build of the tile cache',
         'task': 'Verify the Windows release build for the tile cache.',
         'machine': 'tower', 'label': 'Tower', 'from': sender, 'note': 'Waiting for a free slot on Tower.',
         'error': None, 'stopping': False, 'later': None, 'can': ['stop']},
    ]}


def sent_tasks(d):
    now = d['now']
    boss = next(s for s in d['machines'][0]['sessions'] if s.get('kind') == 'interactive')
    who = {'machine': d['machines'][0]['name'], 'label': d['machines'][0].get('label') or d['machines'][0]['name'],
           'sid': boss['sid'], 'title': boss['title']}
    n = [0]

    def task(title, status, state, ago, ctx=42000, **facts):
        n[0] += 1
        facts = {k: now - v if k.endswith('_at') else v for k, v in facts.items()}
        return {'sid': f'5e170000-0000-4000-8000-{n[0]:012d}', 'title': f'{title} (for {who["label"]})',
                'cwd': '/Users/you/Claude', 'folder': '', 'mtime': now - ago, 'active': now - ago, 'ctx': ctx,
                'model': 'claude-opus-5-5', 'cold': ago > 3600, 'cache_left': max(0, 3600 - ago), 'kind': 'background',
                'status': status, 'state': state, 'bg_id': f'5e17{n[0]:04d}', 'url': None, 'handoff': False,
                'held': False, 'sent': dict(who, id=f'd-{n[0]:012x}', **facts)}

    by = {m['name']: m for m in d['machines']}
    if 'tower' in by:
        by['tower']['sessions'][:0] = [
            task('Run the maps API test suite', 'busy', 'working', 40),
            task('Check the Windows build of the tile cache', 'stopped', 'done', 380, done_at=380, read_at=240, stopped_at=260),
            task('Profile the tile cache under load', 'stopped', 'done', 7400, ctx=88000, done_at=7400, stopped_at=7280),
            task('List the fonts the installer ships', 'stopped', None, 3000, ctx=0, failed=True, done_at=3000)]
    if 'laptop' in by:
        ask = task('Install the test tools for the parser', 'waiting', 'blocked', 540)
        ask['needs'] = 'Allow it to run npm install in parser/tools?'
        by['laptop']['sessions'][:0] = [
            ask,
            task('Review the parser diff for missed cases', 'busy', 'working', 15, ctx=61000),
            task('Summarise the course notes on recursion', 'idle', 'done', 90, done_at=80)]
    d['origins'] = True


# SB_FIXTURE_LATER=1: work that starts later, in every state (server/later.py writes the real list), and chats that
# stopped at a plan limit: one that waits for the reset, two that don't yet. Continue, Cancel, Clear, Retry and Move work.
# On by default so schedules, waiting and limit-switch work out of the box; set SB_FIXTURE_LATER=0 to disable.
LATER_MODE = os.environ.get('SB_FIXTURE_LATER', '1') not in ('0', 'off', 'false')
LATER_CAN = {'waiting': ['cancel', 'move', 'change'], 'starting': [], 'started': ['clear']}
LATER = []
LATER_AT = {}
SCHEDULES = []


def later_item(n, state, machine, name, **more):
    it = {'id': f'l-{n:012x}', 'state': state, 'machine': machine, 'label': machine.capitalize(), 'when': 'on', 'name': name,
          'prompt': None, 'folder': None, 'by': 'you', 'chat': None, 'sid': None, 'error': None, 'need': None,
          'waiting': None, 'can': LATER_CAN.get(state, ['retry', 'clear']), 'fixed': []}
    return dict(it, **more)


def later_wait(it):
    return dict(it, state='waiting', error=None, need=None, can=LATER_CAN['waiting'], waiting='Waiting for the weekly limit to reset.'
                if it['chat'] else f'Waiting for {it["label"]} to come online.')


def default_schedules(d):
    now = d['now']
    studio_sids = [s['sid'] for s in d['machines'][0]['sessions']]
    first_sid = studio_sids[0] if studio_sids else None
    if not SCHEDULES:
        SCHEDULES.extend([
            {'id': 'sch-0123456789ab', 'name': 'Daily build check',
             'prompt': 'Run the smoke tests and report any new warnings in one short list.',
             'prompt_cut': False, 'machine': 'studio', 'label': 'Studio', 'folder': 'switchboard',
             'agent': 'claude', 'model': 'sonnet', 'account': 'work',
             'rule': {'kind': 'daily', 'time': '09:00'}, 'summary': 'Every day at 09:00',
             'missed': 'skip', 'enabled': True, 'running': False, 'blocked': False,
             'next_at': now + 14 * 3600, 'last_run': now - 10 * 3600,
             'history': [
                 {'id': 'run-1', 'at': now - 10 * 3600, 'scheduled_for': now - 10 * 3600, 'state': 'started',
                  'late': False, 'reason': None, 'error': None, 'machine': 'studio', 'sid': first_sid},
                 {'id': 'run-2', 'at': now - 34 * 3600, 'scheduled_for': now - 34 * 3600, 'state': 'started',
                  'late': True, 'reason': 'Studio came online 12 minutes later', 'error': None,
                  'machine': 'studio', 'sid': first_sid},
             ]},
            {'id': 'sch-1234567890cd', 'name': 'Weekly dependency audit',
             'prompt': 'Check outdated dependencies and list any security fixes.',
             'prompt_cut': False, 'machine': 'laptop', 'label': 'Laptop', 'folder': 'parser',
             'agent': 'codex', 'model': 'gpt-5.5-codex', 'account': 'codex',
             'rule': {'kind': 'weekly', 'days': [0, 3], 'time': '08:30'}, 'summary': 'Mon, Thu at 08:30',
             'missed': 'run', 'enabled': True, 'running': False, 'blocked': False,
             'next_at': now + 38 * 3600, 'last_run': now - 4 * 86400,
             'history': []},
            {'id': 'sch-2345678901ef', 'name': 'Nightly archive backup check',
             'prompt': 'Check that last night backup finished without errors.',
             'prompt_cut': False, 'machine': 'tower', 'label': 'Tower', 'folder': 'home',
             'agent': 'claude', 'model': 'haiku', 'account': 'default',
             'rule': {'kind': 'daily', 'time': '02:00'}, 'summary': 'Every day at 02:00',
             'missed': 'run', 'enabled': False, 'running': False, 'blocked': False,
             'next_at': None, 'last_run': now - 2 * 86400,
             'history': []},
        ])
    return SCHEDULES


def schedules_post(body):
    op = body.get('op')
    sid = body.get('id')
    sc = next((x for x in SCHEDULES if x['id'] == sid), None)
    if op == 'pause' and sc:
        sc['enabled'] = False
    elif op == 'resume' and sc:
        sc['enabled'] = True
    elif op == 'delete' and sc:
        SCHEDULES.remove(sc)
    elif op == 'create':
        SCHEDULES.insert(0, {
            'id': f'sch-{len(SCHEDULES) + 1:012x}', 'name': body.get('name') or 'New schedule',
            'prompt': body.get('prompt') or '', 'prompt_cut': False,
            'machine': body.get('machine') or 'studio', 'label': (body.get('machine') or 'studio').title(),
            'folder': body.get('folder') or '', 'agent': body.get('agent') or 'claude',
            'model': body.get('model'), 'account': body.get('account'),
            'rule': body.get('rule') or {'kind': 'daily', 'time': '09:00'},
            'summary': 'Every day at 09:00', 'missed': body.get('missed') or 'skip',
            'enabled': True, 'running': False, 'blocked': False,
            'next_at': time.time() + 3600, 'last_run': None, 'history': [],
        })
    elif op == 'update' and sc:
        for k in ('name', 'prompt', 'machine', 'folder', 'agent', 'model', 'account', 'rule', 'missed'):
            if k in body:
                sc[k] = body[k]
    return {'ok': True, 'schedules': SCHEDULES}


def later_chats(d):
    studio = d['machines'][0]['sessions']
    rows = {s.get('title'): s for s in studio if s.get('kind') == 'interactive'}
    fallback = [s for s in studio if not s.get('parent') and not s.get('sent')]
    pick = lambda title, idx: rows.get(title) or (fallback[idx] if idx < len(fallback) else studio[0])
    s0, s1, s2 = pick('Tax summary', 0), pick('Garden planner', 1), pick('Fix login bug', 2)
    if not LATER_AT:
        LATER_AT.update({s0['sid']: ('week', 'weekly', d['now'] + 26 * 3600),
                         s1['sid']: ('week', 'weekly', d['now'] + 26 * 3600),
                         s2['sid']: ('day', 'daily', d['now'] + 5 * 3600)})
        LATER.extend([
            later_wait(later_item(1, 'waiting', 'studio', s1.get('title') or 'Garden planner', chat=s1['sid'], can=['cancel', 'move'])),
            later_item(2, 'waiting', 'tower', 'Check the Windows build of the tile cache', folder='~/code/maps', by='claude',
                       waiting='Waiting for Tower to come online.'),
            later_item(3, 'waiting', 'laptop', 'Sort the course notes by week', folder='~/Documents/course-notes',
                       prompt='Sort the course notes by week, and list what is missing.', waiting='Waiting for Laptop to come online.'),
            later_item(4, 'unclear', 'tower', 'Run the maps API test suite', folder='~/code/maps', by='claude',
                       error="Tower went offline while this was starting. Switchboard can't tell whether it started."),
            later_item(5, 'failed', 'laptop', 'Try the new parser', folder='~/code/parser', need='trust',
                       error='Claude has not worked in ~/code/parser on this machine yet.'),
            later_item(6, 'started', 'studio', 'Write the release notes', folder='~/code/site', sid=s0['sid'])])
    by_sid = {s['sid']: s for s in studio}
    for sid, (window, limit, at) in LATER_AT.items():
        if sid in by_sid:
            # asleep: a chat that is open in a terminal is not offered it
            by_sid[sid].update(kind='background', status='stopped', at_limit={'window': window, 'limit': limit, 'at': at})
    d['later'] = LATER
    d['schedules'] = default_schedules(d)


def later_post(b):
    it = next((i for i in LATER if i['id'] == b.get('id')), None)
    op = b.get('op')
    if op == 'continue':
        title = next(s.get('title') for m in FIX['machines'] for s in m['sessions'] if s['sid'] == b.get('sid'))
        LATER.insert(0, later_wait(later_item(100 + len(LATER), 'waiting', b['machine'], title, chat=b['sid'])))
    elif it and op == 'retry':
        LATER[LATER.index(it)] = later_wait(it)
    elif it and op == 'change':
        it['prompt'] = b.get('prompt') or it['prompt']
    elif it and op in ('cancel', 'clear'):
        LATER.remove(it)
    elif it and op == 'move':
        LATER.remove(it)
        LATER.insert(next((n for n, i in enumerate(LATER) if i['id'] == b.get('before')), len(LATER)), it)
    return {'ok': True, 'items': LATER}


# SB_FIXTURE_SUBS=1,3,9: sub-chats under the first chats that can have them (working first, then the others), that many
# each, of all three agents and in every state; some with long names, some on another computer. 0 leaves one without.
# "9d": nine that are all done. "20a": twenty that all ask.
# Defaults to 4,2 so SB_SHOT=subs and SB_SHOT=subs-list work out of the box; set SB_FIXTURE_SUBS=0 to disable.
_SUBS_ENV = os.environ.get('SB_FIXTURE_SUBS')
if _SUBS_ENV is None:
    SUBS = [(4, '4'), (2, '2')]
else:
    SUBS = [(int(n.strip('ad ')), n.strip()[-1]) for n in _SUBS_ENV.split(',') if n.strip('ad ').isdigit() and int(n.strip('ad ')) > 0]
SUB_NAMES = ['Check the importer against last year\'s files', 'Write the tests', 'Find every place that still reads the old settings file and list them with line numbers',
             'Compare three date libraries', 'Draw the empty states', 'Read the crash logs', 'Look for slow queries',
             'Translate the new strings', 'Tidy the release notes']


def sub_chats(d):
    now, by = d['now'], {m['name']: m for m in d['machines']}
    works = lambda s: s.get('status') == 'busy'
    bosses = [(m, s) for m in d['machines'] for s in m['sessions'] if s.get('status') and not s.get('sent') and not s.get('stale')]
    bosses = sorted(bosses, key=lambda x: not works(x[1]))
    bosses = [next(b for b in bosses if b[0]['name'] == n) for n in ('studio',)] + [b for b in bosses[1:] if b[1].get('status') == 'idle']
    kinds = [('codex', 'gpt-5.5-codex'), (None, 'claude-sonnet-5-5'), ('antigravity', 'gemini-3-pro')]
    states = [('busy', 'working', 30), ('idle', None, 900), ('busy', 'working', 60), ('waiting', 'blocked', 200)] + [('idle', None, 3000 * k) for k in range(1, 9)]
    for b, ((count, kind), (home, boss)) in enumerate(zip(SUBS, bosses)):
        for i in range(count):
            agent, model = kinds[(i + b) % 3]
            # past the first nine: one in fifty asks, one in seven works, the rest are done
            more = ('waiting', 'blocked', 400) if i % 50 == 40 else ('busy', 'working', 20 + i) if i % 7 == 2 else ('idle', None, 2000 * i)
            status, state, ago = states[i] if i < 9 else more
            if kind == 'a':
                status, state, ago = 'waiting', 'blocked', 200 + 60 * i
            if kind == 'd':
                status, state, ago = 'idle', None, 4000 + 1500 * i
            m = home if i % 4 != 2 or 'tower' not in by else by['tower']
            row = {'sid': f'5b{b:02d}{i:04d}-0000-4000-8000-000000000000', 'title': SUB_NAMES[i % 9] + (f', part {i // 9 + 1}' if i > 8 else ''), 'cwd': boss.get('cwd'),
                   'folder': boss.get('folder'), 'mtime': now - ago, 'active': now - ago, 'ctx': 21000 + 4000 * i, 'model': model,
                   'cold': ago > 3600, 'cache_left': max(0, 3600 - ago), 'kind': 'background', 'status': status, 'state': state,
                   'bg_id': f'5b{b:02d}{i:04d}', 'url': None, 'handoff': False, 'held': False, 'started_by': 'chat',
                   'parent': {'machine': home['name'], 'sid': boss['sid']}}
            if agent:
                row['agent'] = agent
            if status == 'waiting':
                row['needs'] = 'Allow it to run npm install in parser/tools?'
            m['sessions'].append(row)


# SB_FIXTURE_START=long,tell: the server's question about a sub-chat (#627), on that many chats, working ones first.
# long: many rules and a folder outside; short: two rules; tell: a message; two: a second question after the first.
STARTS = [w for w in (os.environ.get('SB_FIXTURE_START') or '').split(',') if w]
START_DONE = {}
START_RULES = ['Bash(git push:*)', 'Bash(git reset --hard:*)', 'Bash(rm -rf:*)', 'Read(.env)', 'Read(config/production/**)',
               'Edit(migrations/**)', 'Bash(npm publish:*)', 'WebFetch(domain:example.com)', 'Bash(kubectl delete:*)',
               'Edit(.github/workflows/**)', 'Bash(terraform apply:*)', 'Read(~/Library/Keychains/**)']


def start_asks(d):
    now, n = d['now'], 0
    rows = [(m, s) for st in ('busy', 'idle') for m in d['machines'] for s in m['sessions'] if s.get('status') == st and not s.get('parent')]
    for what, (m, s) in zip(STARTS, rows):
        asks = []
        for k in range(2 if what == 'two' else 1):
            n += 1
            qid = f'q-{n:032x}'
            if qid in START_DONE:
                continue
            tell = what == 'tell'
            why = [{'text': "This chat has rules that Codex won't follow:", 'items': START_RULES if what == 'long' else START_RULES[:2]}]
            if what == 'long':
                why.append({'text': "It would work in site/checkout on Tower, outside this chat's folder.", 'items': []})
            if tell:
                why = [{'text': 'That chat may change files without asking. This one asks first.', 'items': []}]
            hint = (('Wants to write to its chat “Write the tests”.' if tell else 'Wants to start a Codex chat.')
                    + ' To answer, open the newest Switchboard app on a computer.')
            asks.append({'id': qid, 'by': 'switchboard', 'kind': 'question', 'title': hint, 'line': hint, 'choices': ['answer'],
                         'more': True, 'asked': now - 190, 'expires': now + 600000, 'agent': 'claude', 'hint': hint,
                         'about': {'do': 'tell' if tell else 'start', 'agent': 'codex', 'model': None if tell else 'gpt-5.5',
                                   'machine': 'tower', 'on': 'Tower', 'folder': 'site/checkout', 'name': 'Write the tests',
                                   'task': 'Write tests for the new checkout page, the error states and the empty basket, and'
                                           ' run them until they pass. Leave the page itself alone.',
                                   'why': why, 'also': ['Review the diff'] if what == 'two' else [], 'lasts': not tell,
                                   'yes': 'Send it anyway' if tell else 'Start it anyway',
                                   'no': "Don't send" if tell else "Don't start"}})
        if asks:
            s.update(asks=asks, activity='needs', needs=asks[0]['hint'])


# SB_FIXTURE_REQUESTS=1: Claude chats that stand at a prompt, as a computer with answering on lists them: a short command, a
# change, a command with characters that don't show, a question with two parts, a plan, and one where answering is off.
# =unsure or =refused: what an answer gets back. The requests are made by the helper's own gate_card.
REQUESTS = os.environ.get('SB_FIXTURE_REQUESTS')
REQUESTS_DONE = {}
REQUEST_CHATS = [
    ('Fix the contact form', 'Bash', {'command': 'npm test -- contact-form', 'description': 'Run the form tests'}),
    ('Update the prices page', 'Edit', {'file_path': 'site/prices.html', 'old_string': '<td>Basic</td>\n<td>8</td>',
                                        'new_string': '<td>Basic</td>\n<td>9</td>', 'replace_all': False}),
    ('Clean up the build folder', 'Bash', {'command': 'rm -r build\u200b/old', 'description': 'Remove old builds'}),
    ('Plan the photo page', 'AskUserQuestion', {'questions': [
        {'question': 'How should the photos be sorted?', 'header': 'Order', 'multiSelect': False, 'options': [
            {'label': 'Newest first', 'description': 'The way most galleries do it'},
            {'label': 'By album', 'description': 'Keeps trips together'}]},
        {'question': 'What should a photo show?', 'header': 'Details', 'multiSelect': True, 'options': [
            {'label': 'Date', 'description': ''}, {'label': 'Place', 'description': ''}]}]}),
    ('Move the blog', 'ExitPlanMode', {'plan': '# Move the blog\n\n1. Copy the posts into content/blog\n2. Redirect the old addresses\n'
                                               '3. Check every link\n\nThe old blog stays until the links are checked.'}),
    ('Sort the invoices', None, None),
]


def request_chats(d):
    """The rows, and every request in full by its chat."""
    now, full = d['now'], {}
    rows = [(m, s) for m in d['machines'] if m['name'] == 'studio' for s in m['sessions']]
    for n, ((title, tool, inp), (m, s)) in enumerate(zip(REQUEST_CHATS, rows)):
        s.update(title=title, kind='background', bg_id=f'req{n}', status='waiting', activity='needs', state='blocked', held=False,
                 stale=False, active=now - 240 - 60 * n, mtime=now - 240 - 60 * n, needs='Permission to run a command')
        s.pop('ask', None)
        if not tool:
            s['asks_why'] = 'off'
            continue
        rec = dict(sb.gate_card(tool, inp), id=f'q-{n:032x}', tool=tool, asked=now - 240, expires=now + 80000, agent='claude')
        if rec['id'] in REQUESTS_DONE:
            s.update(status='busy', activity='working', state='working')
            s.pop('needs')
            continue
        s['asks'], full[s['sid']] = [sb.gate_short(rec)], rec
    return full


def shifted():
    """The fixture as if it were fetched now: every timestamp moves by the time since the fixture was taken."""
    d = copy.deepcopy(FIX)
    dt = time.time() - d['now']
    d['now'] += dt
    for m in d['machines']:
        if m.get('updated'):
            m['updated'] += dt
        for s in m['sessions']:
            for k in ('mtime', 'active'):
                if s.get(k):
                    s[k] += dt
    sm = d['summary']
    for k in ('five_hour_reset', 'seven_day_reset'):
        if sm.get(k):
            sm[k] += dt
    sm['limits_updated'] = d['now'] - LIMITS_AGE
    if SENT:
        sent_tasks(d)
    if LATER_MODE:
        later_chats(d)
    if BOARD:
        board_chats(d)
    if SUBS:
        sub_chats(d)
    if STARTS:
        start_asks(d)
    if HANDOVER:
        d['features'] = ['sub_chats']
        for s in [s for m in d['machines'] for s in m['sessions']]:
            s['model'] = NOW_MODELS.get(s.get('model'), s.get('model'))
    if REST:
        rest_chats(d)
    for m in d['machines']:
        seen = compact_seen(m['name'])
        for s in m['sessions']:
            if seen is not None:  # where the chat compacts: the computer's window, or the model's own with none set
                s['limit'] = seen['value'] or 1_000_000
            if s.get('ctx'):
                ready = bool(s.get('handoff'))
                s.setdefault('handoff_fresh', ready)
                s['cost'] = sb.cost_model(s['ctx'], min(round(s['ctx'] * 0.38), 55_000), ready, 5_500 if ready else None)
    sm['note'] = notes.pick(d['machines'], sm, d['now'])
    # Memory per machine, and the cleanup card: open chats nobody used for an hour.
    items = []
    for m in d['machines']:
        m['features'] = ['files', 'upload', 'flags', 'summary', 'rename', 'browse', 'mcp', 'settings_flags', 'fork',
                         'computer_use', 'handover', 'codex', 'sub_chats', 'project_prep', 'workspace_snap'] + (
                             ['places'] if PLACES and m['name'] in ROAM else []) + (['agy_model'] if AGY else [])
        if CHANGES:
            m['features'].append('changes')
            for s in m['sessions']:
                s['git'] = CHANGES.row()
        if PLACES and m['name'] == 'studio' and len(m['sessions']) > 2:
            m['sessions'][1]['folder'], m['sessions'][2]['folder'] = '~/Documents/site', ICLOUD + '/Notes'
        alive = [s for s in m['sessions'] if s.get('status') == 'idle']
        m.setdefault('mem', {'claude_mb': 380.0 * max(1, len(alive)) + 410, 'procs': len(alive) + 1, 'orphans': []})
        for s in alive:
            if d['now'] - (s.get('active') or d['now']) > 3600 and len(items) < 6:
                items.append({'machine': m['name'], 'label': m.get('label'), 'sid': s['sid'], 'title': s.get('title'),
                              'reason': 'idle', 'why': 'not used for over an hour', 'mb': 380.0})
    if PREFS.get('auto_stop_h'):
        for it in items:
            it['auto'] = True
        if items and os.environ.get('SB_FIXTURE_AUTOSTOP') != 'all':
            del items[-1]['auto']
            items[-1].update(reason='command', why='A command has been running in it for 3 hours')
    if os.environ.get('SB_FIXTURE_PROCS') and d['machines']:
        # Leftover processes, labelled by who started them (0.9.6): one started by hand, one helper Claude left.
        m0 = d['machines'][0]
        items.append({'machine': m0['name'], 'label': m0.get('label'), 'pid': 4242, 'reason': 'orphan', 'mb': 310.0,
                      'by': 'outside', 'cmd': 'claude --resume ~/code/example',
                      'title': 'Claude started outside Switchboard', 'why': 'Its terminal is gone. Started 9h ago'})
        if PREFS.get('show_claude_procs'):
            items.append({'machine': m0['name'], 'label': m0.get('label'), 'pid': 4243, 'reason': 'orphan',
                          'mb': 120.0, 'by': 'claude', 'auto': True, 'cmd': 'claude -p "summarize the diff"',
                          'title': 'Leftover Claude helper',
                          'why': 'Claude started it and no chat owns it. Started 7h ago'})
    d['cleanup'] = {'items': items}
    if ASKS:
        asks(d)
    if REQUESTS:
        request_chats(d)
        for m in d['machines']:
            m['features'] = m['features'] + ['answer', 'claude_answers']
    if BUDGET_MODE:
        d['budget'] = budget()
    if LIB_MODE == 'auto':
        # One chat started with Auto, one with tools picked by hand.
        ss = [s for m in d['machines'] for s in m['sessions'] if s['sid'][:8] in ('eb945c42', 'f81f1ac9')]
        for s, mode, tools in zip(ss, ('auto', 'pick'), (['video-notes', 'price-check', 'web-fetch', 'home-assistant', 'personal-gdocs'], ['video-notes', 'web-fetch', 'api-hub'])):
            s['tools_mode'], s['tools'] = mode, tools
    d['v'] = 1
    return d


# SB_FIXTURE_REST=1: chats that are not running, as 0.9.6 to 0.9.8 show them, first on the first machine. One
# Switchboard put to rest while it was quiet, one that was in the middle of something ("Where it left off"), one
# with a command it had left running, one that asked a question and kept it, and a running chat whose daily look at
# a scheduled task found something (Check). None of them may say it was stopped.
REST = os.environ.get('SB_FIXTURE_REST')
REST_SIDS = {'quiet': '0a000001-0000-4000-8000-000000000001', 'left': '0a000002-0000-4000-8000-000000000002',
             'command': '0a000003-0000-4000-8000-000000000003', 'asked': '0a000004-0000-4000-8000-000000000004',
             'check': '0a000005-0000-4000-8000-000000000005', 'checklong': '0a000006-0000-4000-8000-000000000006'}


def rest_chats(d):
    if not d['machines']:
        return
    m, now = d['machines'][0], d['now']

    def chat(which, title, ago, ctx, status='stopped', **more):
        at = now - ago
        s = {'sid': REST_SIDS[which], 'title': title, 'cwd': m.get('root') or '/Users/you/code', 'folder': 'example',
             'mtime': at, 'active': at, 'ctx': ctx, 'model': 'claude-opus-5-5', 'cold': True, 'cache_left': 0,
             'cache': 'cold', 'cold_at': at + 3600, 'kind': 'background', 'status': status,
             'state': 'done' if status == 'stopped' else 'idle', 'activity': 'quiet', 'bg_id': REST_SIDS[which][:8],
             'handoff': False, 'handoff_fresh': False, 'held': False}
        if status == 'stopped':
            s['reaped'] = {'at': at + 5400, 'reason': 'idle', 'idle_h': 0.5, 'by': 'auto'}
        s.update(more)
        return s

    question = 'Should the export keep the old column names, or switch to the new ones everywhere?'
    rows = [
        chat('quiet', 'Tidy the photo import script', 3 * 3600, 61000),
        chat('left', 'Migrate the tile cache to SQLite', 11 * 3600, 118000,
             reaped={'at': now - 2 * 3600, 'reason': 'stalled', 'idle_h': 24, 'by': 'auto'},
             stop_note={'kind': 'working', 'at': now - 2 * 3600, 'last': 'On it.',
                        'text': 'Running the migration tests. 41 of 63 had passed, and the next step was to rerun the '
                                'three that timed out with a longer limit.'}),
        chat('command', 'Preview the docs site', 13 * 3600, 47000,
             reaped={'at': now - 6 * 3600, 'reason': 'command', 'idle_h': 24, 'by': 'auto'},
             stop_note={'kind': 'command', 'at': now - 6 * 3600, 'last': 'The preview is up.',
                        'text': 'npm run dev -- --port 4321 --host'}),
        chat('asked', 'Rename the export columns', 12 * 3600 + 420, 39000, activity='parked', state='blocked',
             needs=question,
             ask={'kind': 'choose', 'summary': question, 'for': now - 12 * 3600 - 420,
                  'options': [{'label': 'Keep the old names', 'reply': 'Keep the old names.', 'recommended': True},
                              {'label': 'Switch to the new names', 'reply': 'Switch to the new names.'}]},
             stop_note={'kind': 'asked', 'at': now - 4 * 3600, 'text': question, 'last': 'Both work.'}),
        chat('check', 'Nightly backup report', 5 * 3600, 52000, status='idle',
             check={'kind': 'needs', 'at': now - 1800,
                    'text': 'The 02:00 backup failed twice with a full disk on the archive drive.'}),
        chat('checklong', 'Weekly dependency review', 9 * 3600, 44000, status='idle',
             check={'kind': 'needs', 'at': now - 2400,
                    'text': 'Three packages have security updates waiting, and one of them, the image library, changes how '
                            'thumbnails are cached, so it needs a decision from you before the next scheduled run on Friday.'}),
    ]
    m['sessions'][:0] = rows


# SB_FIXTURE_BOARD=mine|all: a board with chats in every column on every computer (working, needs you, warm with much
# and little time left, gone cold, quiet), a dozen of them started by Claude, and "Show all chats" as the server has
# it since 0.9.12: "mine" starts with the box off (Claude's chats leave the list, but for one that waits on a prompt
# only a person can answer), "all" with it on (they show, each with its Claude tag). The box works: POST /api/prefs.
BOARD = os.environ.get('SB_FIXTURE_BOARD') or ''
# computer, row in the fixture: what it becomes, the minutes it has been quiet (warm: the minutes of cache left),
# its context size, and who started it
BOARD_ROWS = [
    ('studio', 2, 'warm', 41, 96_000, 'claude'), ('studio', 3, 'warm', 8, 185_000, 'you'),
    ('studio', 4, 'warm', 55, 162_000, 'you'), ('studio', 5, 'cold', 95, 171_000, 'claude'),
    ('studio', 6, 'cold', 140, 204_000, 'you'), ('studio', 7, 'quiet', 200, 38_000, 'claude'),
    ('laptop', 0, 'working', 0, 74_000, 'claude'), ('laptop', 1, 'needs', 4, 88_000, 'claude'),
    ('laptop', 2, 'warm', 23, 120_000, 'you'), ('laptop', 3, 'cold', 75, 233_000, 'claude'),
    ('laptop', 4, 'cold', 310, 158_000, 'you'), ('laptop', 5, 'quiet', 420, 52_000, 'claude'),
    ('laptop', 6, 'needs', 12, 61_000, 'you'),
    ('tower', 0, 'warm', 30, 47_000, 'claude'), ('tower', 1, 'working', 0, 139_000, 'you'),
    ('tower', 2, 'warm', 3, 210_000, 'claude'), ('tower', 3, 'cold', 180, 190_000, 'claude'),
    ('tower', 4, 'quiet', 260, 23_000, 'claude'), ('tower', 5, 'cold', 500, 166_000, 'you'),
]
if BOARD:
    PREFS['show_all_chats'] = BOARD == 'all'


def board_chats(d):
    now = d['now']
    by_name = {m['name']: m for m in d['machines']}
    for name, i, what, mins, ctx, by in BOARD_ROWS:
        rows = by_name.get(name, {}).get('sessions') or []
        if i >= len(rows):
            continue
        s = rows[i]
        s.update(ctx=ctx, started_by=by, kind=s.get('kind') or 'interactive', status='idle', state=None, held=False)
        if what == 'warm':
            at = now - (60 - mins) * 60
            s.update(active=at, mtime=at, cache='warm', cold_at=now + mins * 60, cold=False, cache_left=mins * 60)
            continue
        at = now - max(mins, 0.1) * 60
        s.update(active=at, mtime=at)
        if what in ('working', 'needs'):
            s.update(cache='warm', cold_at=at + 3600, cold=False, cache_left=3600 - mins * 60)
            if what == 'working':
                s.update(status='busy', state='working', mtime=now - 3)
            else:
                s.update(status='waiting', state='blocked', needs='Allow it to run the test suite in this folder?')
        else:
            s.update(cache='cold', cold_at=at + 3600, cold=True, cache_left=0)
    for m in d['machines']:
        for s in m['sessions']:
            s.setdefault('started_by', 'you')
        if not PREFS.get('show_all_chats'):  # as the server (features.Started.apply)
            m['sessions'] = [s for s in m['sessions'] if s['started_by'] != 'claude' or s.get('status') == 'waiting']


# SB_FIXTURE_ASKS=1: waiting chats with one `ask` of each kind (docs/specs/2026-10-13-needs-shaped-replies.md), with
# the long strings the no-collision rule is checked against: a 300-character need, a 120-character chat name, and
# 5 questions with 5 long options each. SB_FIXTURE_ASKS=long puts the long ones first.
ASKS = os.environ.get('SB_FIXTURE_ASKS') or ''
LONG_NEED = ('Answer five questions about the garden plan before I order: whether you already have raised beds, which tools '
             'are in the shed, whether seedlings bought the same week are fine to plant out, how many hours of sun the back '
             'fence gets and whether any of it is shaded, and when you want the soil delivered so it all arrives before Saturday.')[:300]
LONG_NAME = ('Garden plan for the spring: bed layout, seed order, watering schedule, the compost bins and what can be planted '
             'the week before')[:120]
LONG_OPT = ['Yes, every single one of them, and some extra', 'No, none at all, please plan around that',
            'Only some, I will say which in the box below', 'Not sure yet, ask me again on Thursday morning',
            'Something else entirely that I will type out']
FIXTURE_ASKS = [
    {'kind': 'choose', 'summary': 'Pick option 1 (a new Builder window, which Claude recommends) or option 2, and check four assumptions.',
     'options': [{'label': 'Option 1: new Builder window', 'reply': 'Option 1.', 'recommended': True},
                 {'label': 'Option 2: grow the Vibes editor', 'reply': 'Option 2.'}],
     'assumptions': ['OR within a field, AND across fields', 'Songs added by search have no tags', 'Saving again only adds songs',
                     'Show a song count, not total time'], 'source': 'haiku'},
    {'kind': 'questions', 'summary': LONG_NEED, 'source': 'question_tool',
     'questions': [{'q': 'Do you already have raised beds, and if so how many and how big are they?', 'options': LONG_OPT, 'about_you': True},
                   {'q': 'What tools do you have in the shed at the house right now?', 'options': LONG_OPT, 'multi': True, 'about_you': True},
                   {'q': 'Are seedlings bought the same week fine to plant out that weekend?', 'options': LONG_OPT, 'recommended': 0},
                   {'q': 'How many hours of sun does the back fence get?', 'options': LONG_OPT},
                   {'q': 'When should the soil be delivered so everything arrives in time?', 'options': LONG_OPT, 'multi': True}]},
    {'kind': 'task', 'summary': 'Load root.pem onto the door sensor over USB, then confirm.', 'done_reply': 'root.pem is on the door sensor.',
     'steps': ['Plug the sensor in over micro-USB', 'Open the vendor configurator', 'Security > Certificates > Upload',
               'Pick ~/Desktop/Claude/door-sensor/tls/root.pem (keep the name)', 'Change nothing else, then unplug']},
    {'kind': 'fix', 'summary': 'Claude in Chrome never connected, so it cannot drive the browser.',
     'fix': {'action': 'relaunch_chrome', 'label': 'Restart this chat with Chrome', 'alt_reply': 'Chrome is open and signed in now. Try again.'}},
    {'kind': 'open', 'summary': LONG_NEED},
]


def asks(d):
    """Makes the first chats on the board wait, one per ask kind; the second one has the long name."""
    order = FIXTURE_ASKS if ASKS != 'long' else [FIXTURE_ASKS[1], FIXTURE_ASKS[4]] + [FIXTURE_ASKS[i] for i in (0, 2, 3)]
    rows = [s for m in d['machines'] for s in m['sessions'] if s.get('kind') == 'background' or s.get('status') in ('waiting', 'idle', 'busy')]
    for i, (s, a) in enumerate(zip(rows, order)):
        s['status'], s['state'] = 'waiting', 'blocked'
        s['stale'] = False
        s['held'] = False
        s['active'] = s['mtime'] = d['now'] - (2 * 86400 + 600 if i == 3 else 600 + 300 * i)
        s['needs'] = a['summary']
        s['ask'] = dict(a, **{'for': s['active']})
        if i in (0, 3):
            s['star'] = True  # starred: a star on the card and the tab, the tab at the left
        if a['summary'] == LONG_NEED:
            s['title'] = LONG_NAME


def usage():
    """This week by day (local days since the reset, made up but adding up to the week's percent) and 4 past weeks."""
    import datetime
    sm = shifted()['summary']
    now, reset, pct = time.time(), sm.get('seven_day_reset') or time.time() + 3 * 86400, sm.get('seven_day') or 0
    while reset < now:
        reset += 7 * 86400
    start = datetime.date.fromtimestamp(reset - 7 * 86400)
    today = datetime.date.fromtimestamp(now)
    days = [start + datetime.timedelta(n) for n in range((today - start).days + 1)]
    shape = [6, 9, 3, 12, 8, 11, 4][:len(days)]
    used = [round(pct * x / sum(shape), 1) for x in shape]
    out = {'ok': True, 'now': now, 'week': {'pct': pct, 'reset': reset, 'pace': min(100, pct * 1.3)},
           'five': {'pct': sm.get('five_hour'), 'reset': sm.get('five_hour_reset')},
           'days': [{'day': d.isoformat(), 'used': u} for d, u in zip(days, used)],
           'weeks': [{'reset': reset - 7 * 86400 * k, 'pct': x} for k, x in ((4, 62), (3, 88), (2, 71), (1, 97))]}
    if USAGE_MODE != 'old':
        out.update(account_usage(now, reset, pct, sm))
        out['top'] = top_chats(reset - 7 * 86400)
    return out


# SB_FIXTURE_TOP: "Most used this week" on the usage panel. Unset: the fixture's own chats, biggest first (one a
# thread of three chats, one sent by Claude when SB_FIXTURE_SENT is set, one that no machine lists any more) and
# more chats than are shown. `long`: the first row has a very long name and a long machine name. `none`: nobody
# has used anything yet this week. `old`: no machine's helper can count. `reading`: the helpers are still reading
# their transcripts. An old server (SB_FIXTURE_USAGE=old) has no `top` at all.
TOP_MODE = os.environ.get('SB_FIXTURE_TOP') or ''


def top_chats(since):
    """What server/fleet.py top_chats answers under GET /api/usage `top`."""
    d = shifted()
    n = len(d['machines'])
    out = {'since': since, 'total': 0, 'chats': 0, 'rows': [], 'able': n, 'machines': n, 'pending': 0}
    if TOP_MODE in ('none', 'old', 'reading'):
        return dict(out, able=0 if TOP_MODE == 'old' else n, pending=n if TOP_MODE == 'reading' else 0)
    listed = [(m, x) for m in d['machines'] for x in m['sessions'] if not x.get('stale')]
    sent = [mx for mx in listed if mx[1].get('sent')][:1]
    seen, plain = set(), []
    for mx in listed:
        if not mx[1].get('sent') and mx[1].get('title') not in seen:
            seen.add(mx[1].get('title'))
            plain.append(mx)
    picks = plain[:5] + sent
    weights = [61_400_000, 34_900_000, 21_300_000, 9_800_000, 2_400_000, 14_600_000]
    rows = []
    for i, ((m, x), w) in enumerate(zip(picks, weights)):
        rows.append({'machine': m['name'], 'sid': x['sid'], 'name': x.get('title') or '', 'label': m.get('label') or m['name'],
                     'weighted': w, 'alive': True, 'sent': bool(x.get('sent')), 'parts': 3 if i == 1 else 1})
    if d['machines']:
        m = d['machines'][-1]  # a chat that was stopped and cleared mid-week: named, with nothing to open
        rows.append({'machine': m['name'], 'sid': '90ee0000-0000-4000-8000-000000000001', 'name': 'Sort the photo library by year',
                     'label': m.get('label') or m['name'], 'weighted': 17_200_000, 'alive': False, 'sent': False, 'parts': 1})
    if TOP_MODE == 'long' and rows:
        rows[0].update(name=LONG_NAME, label='Workshop computer in the back room', parts=4)
    rows.sort(key=lambda r: -r['weighted'])
    total = sum(r['weighted'] for r in rows) + 11_900_000  # 23 small chats that are not listed
    for r in rows:
        r['share'] = round(100.0 * r['weighted'] / total, 1)
    return dict(out, total=total, chats=len(rows) + 23, rows=rows[:10])


# SB_FIXTURE_USAGE: the account's own usage report on the usage panel. Unset: a full one (every limit, extra usage
# on, the week by product). `reached`: extra usage at its monthly limit. `failed`: the last refresh failed and the
# report is hours old. `none`: no machine's helper can report one. `old`: a server from before the report.
USAGE_MODE = os.environ.get('SB_FIXTURE_USAGE') or ''


def account_usage(now, reset, pct, sm):
    """What server/fleet.py adds to /api/usage: when the numbers were seen, the report, and who could give one."""
    if USAGE_MODE == 'none':
        return {'updated': now - 240, 'account': None, 'account_support': {'able': 0, 'online': 0, 'machines': 3}}
    usd = lambda minor: {'minor': minor, 'currency': 'USD', 'exp': 2}
    reached, failed = USAGE_MODE == 'reached', USAGE_MODE == 'failed'
    at = now - (5 * 3600 if failed else 40)
    limits = []
    if sm.get('five_hour') is not None:
        limits.append({'kind': 'session', 'pct': sm['five_hour'], 'reset': sm.get('five_hour_reset'), 'label': None,
                       'severity': 'normal', 'active': False})
    limits += [{'kind': 'weekly_all', 'pct': pct, 'reset': reset, 'label': None, 'severity': 'normal', 'active': True},
               {'kind': 'weekly_scoped', 'pct': 18, 'reset': reset, 'label': 'Fable', 'severity': 'normal', 'active': False},
               {'kind': 'weekly_scoped', 'pct': 77, 'reset': reset, 'label': 'Sonnet', 'severity': 'warning', 'active': False}]
    extra = {'enabled': not reached, 'used': usd(7725 if reached else 1234), 'limit': usd(7500), 'balance': None if reached else usd(2500),
             'pct': 100 if reached else 16, 'reason': 'org_level_disabled_until' if reached else None, 'limit_reached': reached,
             'auto_reload': None}
    products = {'as_of': at - 60, 'start': reset - 7 * 86400,
                'rows': [{'key': 'claude_code', 'name': 'Claude Code', 'pct': 81, 'of_limit': round(pct * 0.81)},
                         {'key': 'chat', 'name': 'Chats', 'pct': 12, 'of_limit': round(pct * 0.12)},
                         {'key': 'cowork', 'name': 'Cowork', 'pct': 4, 'of_limit': round(pct * 0.04)},
                         {'key': 'other', 'name': 'Other', 'pct': 3, 'of_limit': round(pct * 0.03)}]}
    account = {'at': at, 'tried': now - 300 if failed else at, 'error': 'Claude Code took too long to answer' if failed else None,
               'machine': 'studio', 'plan': 'max', 'available': True, 'limits': limits, 'extra': extra, 'products': products}
    return {'updated': at, 'account': account, 'account_support': {'able': 2, 'online': 2, 'machines': 3}}



# SB_FIXTURE_ACCOUNTS: accounts on the computers (docs/features/accounts.md). Unset or `one`: only the default
# account (an older install). `several`: Personal (the default) on every computer plus Work and Client on Studio,
# some chats on Work. `signedout`: as several, Client signed out. `error`: as several, Work's sign-in check failed.
# `four`: as several, and a fourth one on Studio. `limit`: as several, Work at its 5-hour limit and the focused chat on Work. `added`: an account is added and its
# sign-in waits (the add flow's last step stays waiting, nothing signs in).
ACCT_MODE = os.environ.get('SB_FIXTURE_ACCOUNTS') or ''
ACCT_ADDED = []


def acct_rows(machine):
    """The account rows one computer reports (agent accounts_wire), [] for the default only."""
    if ACCT_MODE == 'one':
        return []
    now = time.time()
    sm = FIX['summary']
    base = {'agent': 'claude', 'auth': 'plan', 'endpoint': None, 'has_key': None, 'method': 'claude.ai', 'signed_in': True}
    rows = [dict(base, id='default', name='Personal', color='#0C7480', default=True, folders=[])]
    if machine != 'studio':
        return rows
    work_five = 100 if ACCT_MODE == 'limit' else 34
    work = dict(base, id='work', name='Work', color='#6B4FD8', default=False, folders=['/Users/you/Claude/work', '/Users/you/Claude/site'],
                home='/Users/you/.claude-work',
                limits={'five_hour': work_five, 'five_hour_reset': now + 2 * 3600 + 600, 'seven_day': 62,
                        'seven_day_reset': now + 3 * 86400 + 5000, 'updated': now - 120, 'merged': False},
                usage={'plan': 'team', 'at': now - 120})
    client = dict(base, id='client', name='Client', color='#B4541A', default=False, folders=[], home='/Users/you/.claude-client',
                  limits={'five_hour': 12, 'five_hour_reset': now + 4 * 3600, 'seven_day': 88,
                          'seven_day_reset': now + 1 * 86400 + 3600, 'updated': now - 300, 'merged': False},
                  usage={'plan': 'pro', 'at': now - 300})
    if ACCT_MODE == 'signedout':
        client.update(signed_in=False, method='none', limits=None, usage=None)
    if ACCT_MODE == 'error':
        work['error'] = "Claude Code didn't answer the sign-in check"
    extra = []
    if ACCT_MODE in ('', 'codex'):
        # Codex (#94): a Plus account with no 5-hour window and credits, and an API-key one with no key yet.
        extra = [dict(id='codex', name='Codex', color='#2E7D4F', agent='codex', auth='plan', default=False, folders=[],
                      home='/Users/you/.codex-codex', signed_in=True, method='chatgpt', installed=True, no_five_hour=True,
                      limits={'seven_day': 22, 'seven_day_reset': now + 4 * 86400, 'updated': now - 60, 'no_five_hour': True},
                      usage={'plan': 'plus', 'at': now - 60, 'no_session': True,
                             'limits': [{'kind': 'weekly_all', 'pct': 22, 'reset': now + 4 * 86400}],
                             'credits': {'has': True, 'unlimited': False, 'balance': '2500.0000000000'}})]
    if ACCT_MODE == 'codex':
        extra += [dict(id='codex-api', name='Codex API', color='#3A6EA5', agent='codex', auth='api_key', default=False,
                       folders=[], home='/Users/you/.codex-codex-api', signed_in=False, has_key=False, installed=True),
                  # Silk Compute (#96): a Claude Code account on Silk's API, paid by credit, with that API's models.
                  dict(id='silk', name='Silk', color='#9A4FB0', agent='claude', auth='api_key', default=False, folders=[],
                       home='/Users/you/.claude-silk', signed_in=True, has_key=True, method='api_key', metered=True,
                       no_five_hour=True, endpoint={'preset': 'silk', 'base_url': 'https://api.example.com', 'models': {}},
                       models=[{'id': 'kimi-k3', 'label': 'Kimi K3'}, {'id': 'glm-5.4', 'label': 'GLM 5.4'},
                               {'id': 'qwen-4-coder', 'label': 'Qwen 4 Coder'}],
                       models_note='GLM 5.3 is no longer offered, so chats that used it now start on GLM 5.4.',
                       usage={'at': now - 90, 'plan': 'Silk Compute', 'available': True, 'metered': True, 'no_session': True,
                              'limits': [], 'balance': 42.5, 'currency': 'USD', 'plan_active': True, 'plan_remaining': 3.75,
                              'plan_allowance': None, 'plan_used_pct': None, 'resets_at': now + 3 * 86400 + 7200})]
        if HANDOVER:  # two Codex plans, one of them used up
            side = copy.deepcopy(extra[0])
            side.update(id='codex-2', name='Side projects', color='#7A5C1E', home='/Users/you/.codex-codex-2')
            extra[0]['limits']['seven_day'] = extra[0]['usage']['limits'][0]['pct'] = 100
            extra.insert(1, side)
    if ACCT_MODE == 'four':
        extra = [dict(client, id='school', name='School', color='#3F55C9', home='/Users/you/.claude-school')]
    return rows + [work, client] + extra + ACCT_ADDED


def acct_decorate(d):
    """Rows on each computer, and an account on each chat (some of Studio's on Work)."""
    for m in d['machines']:
        m['accounts'] = acct_rows(m['name'])
        if ACCT_MODE == 'codex' and m['name'] == 'studio':
            m['features'] = list(m.get('features') or []) + ['codex', 'codex_fork']
        for i, x in enumerate(m['sessions']):
            if x.get('parent') or x.get('agent') in ('antigravity', 'opencode', 'copilot'):
                continue
            x['agent'] = 'claude'
            x['account'] = 'work' if (m['name'] == 'studio' and ACCT_MODE != 'one' and i in (0, 1, 3)) else 'default'
            if ACCT_MODE == 'codex' and m['name'] == 'studio' and i == 4:
                x.update(account='silk', model='kimi-k3')
            if ACCT_MODE == 'codex' and m['name'] == 'studio' and i == 2:
                x.update(agent='codex', account='codex', title='Fix the flaky upload tests', model='gpt-6.3-astra', status='idle',
                         kind='background', bg_id='b78eb26082b98e3fb564',
                         activity='quiet', cost=None, limit=258_400, **(  # SB_FIXTURE_CODEX=cold: big and gone cold
                             dict(cache='cold', cold_at=time.time() - 7200, ctx=173_000, heavy=True) if os.environ.get('SB_FIXTURE_CODEX') == 'cold'
                             else dict(cache='warm', cold_at=time.time() + 1500, ctx=73_000, heavy=False)),
                         flags={'model': 'gpt-6.3-astra', 'effort': 'medium', 'perm': 'dontAsk', 'chrome': True})


def accounts_view():
    d = shifted()
    acct_decorate(d)
    out, seen = [], {}
    for m in d['machines']:
        rows = m['accounts'] or [{'id': 'default', 'name': 'Default', 'color': None, 'agent': 'claude', 'default': True}]
        out.append({'machine': m['name'], 'label': m.get('label') or m['name'], 'online': True, 'can': True, 'accounts': m['accounts']})
        for r in rows:
            s = seen.setdefault(r['id'], {k: r.get(k) for k in ('id', 'name', 'color', 'agent', 'default')} | {'machines': []})
            s['machines'].append(m['name'])
    return {'ok': True, 'machines': out, 'accounts': list(seen.values())}


def accounts_post(body):
    op, machine = body.get('op'), body.get('machine') or 'studio'
    if op == 'status' and body.get('agent'):
        return {'ok': True, 'agent_setup': {k: v for k, v in setup_view(machine).items() if k == body['agent']}}
    if SETUP and op == 'login':
        raise HttpError(502, f'{machine.title()} did not answer in time.')
    if op == 'status':
        return {'ok': True, 'accounts': acct_rows(machine)}
    if op == 'add':
        name = (body.get('name') or '').strip()
        if any(r['name'].lower() == name.lower() for r in acct_rows(machine)):
            raise HttpError(400, 'There is already an account with that name.')
        row = {'id': name.lower().replace(' ', '-'), 'name': name, 'color': body.get('color'), 'agent': body.get('agent') or 'claude',
               'auth': body.get('auth') or 'plan',
               'default': False, 'folders': [], 'home': f'/Users/you/.claude-{name.lower()}', 'signed_in': False, 'method': 'none'}
        ACCT_ADDED.append(row)
        return {'ok': True, 'account': row}
    if op in ('login', 'logout'):
        return {'ok': True, 'ws': NO_TERM, 'bg': '0' * 32, 'machine': machine, 'account': body.get('account'),
                'action': op, 'label': machine.title()}
    if op == 'remove':
        return {'ok': True, 'removed': body.get('account'), 'deleted': bool(body.get('delete')), 'home': ''}
    if op == 'set':
        return {'ok': True, 'account': next((r for r in acct_rows(machine) if r['id'] == body.get('account')), None)}
    raise HttpError(400, 'Unknown op')


def session_of(machine, sid):
    for m in FIX['machines']:
        if m['name'] == machine:
            for x in m['sessions']:
                if x['sid'] == sid:
                    return m, x
    return None, None


def flags_view(machine, sid):
    m, x = session_of(machine, sid)
    d = shifted()
    acct_decorate(d)
    x = next((y for n in d['machines'] if n['name'] == machine for y in n['sessions'] if y['sid'] == sid), x)
    if (x or {}).get('agent') == 'codex':  # the server's own words for it
        return dict(flags_mod.view(dict(x, now=x.get('flags'))), ok=True, kind=x.get('kind'), status=x.get('status'))
    active = [{'name': '--model', 'value': 'opus', 'label': 'Model', 'text': 'Opus', 'how': 'live'},
              {'name': '--effort', 'value': 'high', 'label': 'Effort', 'text': 'High', 'how': 'live'},
              {'name': '--permission-mode', 'value': 'default', 'label': 'Permissions', 'text': 'Asks first', 'how': 'relaunch'},
              {'name': '--add-dir', 'value': 'notes', 'label': 'Also open', 'text': 'notes', 'how': 'live'},
              {'name': '--remote-control', 'value': None, 'label': 'Remote Control', 'text': 'On', 'how': 'locked'}]
    return {'ok': True, 'active': active, 'other': [], 'summary': 'Opus · High · Asks first · 1 more', 'short': 'Opus · High',
            'complete': True, 'kind': (x or {}).get('kind'), 'status': (x or {}).get('status'),
            'running': (x or {}).get('kind') == 'background'}


WORD = {'opus': 'Opus', 'sonnet': 'Sonnet', 'haiku': 'Haiku', 'fable': 'Fable', 'low': 'Low', 'medium': 'Medium', 'high': 'High',
        'xhigh': 'Extra high', 'max': 'Max', 'ultracode': 'UltraCode', 'default': 'Asks first', 'acceptEdits': 'Accept edits',
        'plan': 'Plan', 'auto': 'Auto', 'bypassPermissions': 'Bypass', 'dontAsk': 'Never asks'}


def flags_plan(body):
    w = body.get('want') or {}
    ch = []
    for k, cur, name, label in (('model', 'opus', '--model', 'Model'), ('effort', 'high', '--effort', 'Effort'), ('perm', 'default', '--permission-mode', 'Permissions')):
        if w.get(k) and w[k] != cur:
            live = k != 'perm' or w[k] == 'plan'
            ch.append({'name': name, 'label': label, 'from': WORD[cur], 'to': WORD.get(w[k], w[k]), 'how': 'live' if live else 'relaunch',
                       'cmd': f'/{"model" if k == "model" else "effort" if k == "effort" else "plan"} {w[k]}' if live else None})
    if w.get('chrome'):
        ch.append({'name': '--chrome', 'label': 'Claude in Chrome', 'from': 'Off', 'to': 'On', 'how': 'relaunch'})
    relaunch = any(c['how'] == 'relaunch' for c in ch)
    return {'ok': True, 'changes': ch, 'cmds': [] if relaunch else [c['cmd'] for c in ch if c.get('cmd')], 'relaunch': relaunch,
            'running': True, 'busy': False, 'dropped': [], 'body': {'model': w.get('model'), 'effort': w.get('effort'), 'flags': []}}


# SB_FIXTURE_SEARCH=1: every search finds the same made-up messages, one computer is off and one still reads its chats.
SEARCH = os.environ.get('SB_FIXTURE_SEARCH') == '1'
SAID = [
    ('user', 'Can you make the header on the shop page calmer? It fights with the product photos.'),
    ('tool', 'Read', 'src/components/Header.tsx'), ('tool', 'Edited', 'src/components/Header.tsx'), ('tool', 'Ran', 'npm test'),
    ('text', 'The header is calmer now. It has one line of links, the logo is smaller, and the sale banner moved below the photos. '
             'All 41 tests pass.'),
    ('user', 'Good. Keep the header at 64 pixels on phones, and line it up with the footer.'),
    ('tool', 'Edited', 'src/styles/layout.css'), ('tool', 'Ran', 'npm run build'),
    ('text', 'Done. The header is 64 pixels high on phones and 72 on wider screens. Its links now start at the same left edge as the '
             'footer.\n\nOne thing to decide: on tablets the menu button and the links both fit. I kept the links.'),
    ('user', 'Keep the links. What about the dark version?'),
    ('text', 'The dark version uses the same sizes. I only changed the background so the edge of the header stays visible over dark photos.'),
    ('user', 'It still jumps on my phone. This is what the page has now.', '\n'.join(
        [f'.card-{n} {{ margin: 0 0 {n * 4}px; }}' for n in range(1, 21)] + ['.shop header { position: sticky; top: 0; height: 72px; }'] +
        [f'.photo-{n} {{ width: {n * 40}px; }}' for n in range(1, 21)]))]


def said_text(x):
    return '\n'.join(x[1:])


def search_said(q):
    word = (q.get('q') or [''])[0].split()[0]
    d = shifted()

    def hit(n, ago):
        text = said_text(SAID[n])
        at = text.lower().find(word.lower())
        lo = max(0, at - 60)
        parts = [[('...' if lo else '') + text[lo:at], False], [text[at:at + len(word)], True], [text[at + len(word):at + 110], False]]
        return {'o': n * 100, 'ts': d['now'] - ago, 'who': 'you' if SAID[n][0] == 'user' else 'agent', 'parts': parts}
    hits = [n for n, x in enumerate(SAID) if x[0] != 'tool' and word.lower() in said_text(x).lower()][::-1]
    chats, ms = [], [m for m in d['machines'] if m.get('online')]
    for i, (m, s) in enumerate([(m, s) for m in ms for s in m['sessions']][:5] if hits else []):
        some = hits[i % len(hits):][:3 if i == 0 else 1 + i % 2]
        ago = 3600 * (2 + 31 * i)
        chats.append({'machine': m['name'], 'label': m.get('label'), 'key': m['name'] + ':' + s['sid'], 'sid': s['sid'], 'title': s.get('title'),
                      'folder': s.get('folder'), 'agent': 'codex' if i == 2 else 'claude', 'last': d['now'] - ago, 'count': len(hits) if i == 0 else len(some),
                      'hits': [hit(n, ago + 900 * j) for j, n in enumerate(some)]})
    return {'ok': True, 'chats': chats, 'total': len(chats), 'more': False, 'next': None,
            'missing': [{'machine': 'laptop', 'label': 'Laptop', 'why': 'offline', 'text': 'Laptop is off or out of reach.'}],
            'reading': [{'machine': ms[-1]['name'], 'label': ms[-1].get('label'), 'partial': True, 'left': 340, 'files': 900}]}


def said_slice():
    items = []
    for n, x in enumerate(SAID):
        items.append({'k': 'tool', 'o': n * 100, 'id': str(n), 'verb': x[1], 'arg': x[2]} if x[0] == 'tool' else
                     {'k': x[0], 'o': n * 100, 'text': x[1], **({'paste': x[2]} if len(x) > 2 else {})})
    return {'ok': True, 'items': items, 'start': 100, 'end': 5000, 'more': True, 'newer': True, 'reset': False}


def browse(q):
    d = shifted()
    if ACP:
        agy_decorate(d)
    rows = []
    for m in d['machines']:
        for x in m['sessions']:
            state = 'live' if x.get('status') in ('busy', 'waiting') else 'quiet' if x.get('status') == 'idle' else 'stopped'
            rows.append({'machine': m['name'], 'label': m.get('label'), 'sid': x['sid'], 'title': x.get('title'), 'folder': x.get('folder') or '',
                         'model': x.get('model'), 'ctx': x.get('ctx'), 'size': 180000, 'last': x.get('active') or x.get('mtime'),
                         'started': (x.get('active') or 0) - 7200, 'state': state, 'url': x.get('url'),
                         'first_prompt': 'Look at how this works and tell me what to change first.', 'history': [], 'history_count': 0,
                         **({'agent': x['agent']} if x.get('agent') else {}),
                         **({'sent': x['sent']} if x.get('sent') else {})})
    one = lambda k: (q.get(k) or [''])[0]
    if one('machine'):
        rows = [r for r in rows if r['machine'] == one('machine')]
    if one('state'):
        rows = [r for r in rows if r['state'] == one('state')]
    if one('by'):
        rows = [r for r in rows if (one('by') == 'claude') == bool(r.get('sent'))]
    if one('folder'):
        rows = [r for r in rows if (r['folder'] or '').lower().startswith(one('folder').lower())]
    if one('q'):
        rows = [r for r in rows if one('q').lower() in (r['title'] or '').lower()]
    rows.sort(key=lambda r: -(r['last'] or 0))
    for i, r in enumerate(rows):  # a summary is written for every third chat
        r['handoff'] = i % 3 == 1
        r['last_prompt'] = 'Make the header calmer, and line it up with the footer.'
    if one('thread') == '1':  # one row per thread: chats with the same topic, the newest first
        groups, order = {}, []
        for r in rows:
            g = (r['title'] or '').split(' (')[0][:22].lower()
            if g not in groups:
                groups[g] = []
                order.append(g)
            groups[g].append(r)
        rows = [dict(groups[g][0], history=groups[g][1:], history_count=len(groups[g]) - 1) for g in order]
    folders = sorted({r['folder'] for r in rows if r['folder']})
    return {'ok': True, 'total': len(rows), 'rows': rows, 'facets': {'machines': [{'name': m['name'], 'label': m.get('label')} for m in d['machines']],
                                                                     'folders': folders, 'states': {}, **({'sent': sum(1 for r in rows if r.get('sent'))} if SENT else {})}}


# Settings: each machine's Claude folder, versions, capabilities and MCP servers, changed in memory.
# SB_FIXTURE_NEEDS_ROOT=<name> leaves one machine without a picked folder, to see Settings ask for it.
NEEDS_ROOT = os.environ.get('SB_FIXTURE_NEEDS_ROOT') or ''
EDITS = {'order': None, 'labels': {}, 'roots': {}, 'caps': {}}
TOOLS = {'mac': [('xcode', 'Xcode', '26.3'), ('ios_sim', 'iOS Simulator', None), ('docker', 'Docker', '29'), ('node', 'Node', '22'),
                 ('python', 'Python', '3.13'), ('rust', 'Rust', '1.90'), ('tailscale', 'Tailscale', None)],
         'windows': [('android_sdk', 'Android SDK', '37'), ('cuda', 'CUDA', '13.2 on the RTX GPU'), ('docker', 'Docker', '29'),
                     ('msvc', 'Visual Studio', '2022'), ('dotnet', '.NET', '9.0'), ('node', 'Node', '22'), ('python', 'Python', '3.12')]}
MCP = [{'name': 'github', 'scope': 'user', 'type': 'stdio', 'command': 'npx', 'args': ['-y', '@modelcontextprotocol/server-github'],
        'env': ['GITHUB_PERSONAL_ACCESS_TOKEN'], 'headers': [], 'status': None},
       {'name': 'linear', 'scope': 'user', 'type': 'http', 'url': 'https://mcp.linear.app/sse', 'args': [], 'env': [],
        'headers': ['Authorization'], 'status': None},
       {'name': 'postgres', 'scope': 'project', 'type': 'stdio', 'command': 'uvx', 'args': ['mcp-server-postgres', '--password=•••', 'postgres://db.local:5432/app'],
        'env': [], 'headers': [], 'status': None, 'folder': ''},
       {'name': 'playwright', 'scope': 'plugin', 'plugin': 'browser-tools', 'type': 'stdio', 'command': 'npx',
        'args': ['@playwright/mcp@latest'], 'env': [], 'headers': [], 'status': None}]
# Subagents and output styles saved on the machine (~/.claude/agents, ~/.claude/output-styles), for the New sheet.
NAMED_AGENTS = [{'name': 'code-reviewer', 'description': 'Reviews a diff for bugs before you merge'},
                {'name': 'test-writer', 'description': 'Writes tests for the code you point it at'}]
NAMED_STYLES = [{'name': 'Teacher', 'description': 'Explains each step as it goes'}]
DIRS = {'': ['Applications', 'Desktop', 'Documents', 'Downloads', 'Library', 'Movies', 'Music', 'Pictures', 'Public'],
        'Desktop': ['Claude', 'Screenshots'], 'Desktop/Claude': ['switchboard', 'course-notes', 'parser'],
        'Documents': ['code', 'Taxes']}


# SB_FIXTURE_PLACES=1: places beyond the Claude folder (docs: Places). Studio roams its home (Desktop closed by
# macOS privacy, a missing added place, a folder said no to), Laptop keeps Anywhere in home off with one added place,
# Tower's agent is too old for places. New and Continue answer 409 need "trust" for a folder Claude was never let into.
PLACES = bool(os.environ.get('SB_FIXTURE_PLACES'))
ROAM = {'studio': True, 'laptop': False}
ICLOUD = '~/Library/Mobile Documents/com~apple~CloudDocs'
TRUST = {'~/Documents/site': 'yes', '@Data/work': 'no', '~/Documents/Papers': 'no'}
H_ = 3600


def _f(name, size, ago, open_=True):
    return {'name': name, 'size': size, 'mtime': time.time() - ago, 'open': open_}


FS = {
    'studio': {
        '~': (['Applications', 'Desktop', 'Developer', 'Documents', 'Downloads', 'Movies', 'Music', 'Pictures'],
              [_f('todo.txt', 812, 2 * H_)]),
        '~/Documents': (['Papers', 'Recipes', 'site', 'Taxes 2026'],
                        [_f('budget.xlsx', 48_200, 30 * H_), _f('notes.md', 3_900, 3 * H_), _f('resume.pdf', 182_000, 400 * H_)]),
        '~/Documents/site': (['public', 'src'], [_f('README.md', 2_400, 1.5 * H_), _f('index.html', 6_100, 20 * H_),
                                                 _f('logo.png', 38_000, 300 * H_), _f('package.json', 1_100, 20 * H_)]),
        '~/Documents/Papers': (['drafts'], [_f('review.md', 9_800, 50 * H_)]),
        '~/Downloads': ([], [_f('build.tar.gz', 48_000_000, 5 * H_), _f('invoice-0921.pdf', 92_000, 70 * H_),
                             _f('photo.heic', 2_800_000, 26 * H_), _f('talk.mov', 1_240_000_000, 300 * H_)]),
        '~/Developer': (['atlas', 'maps-api', 'parser'], []),
        ICLOUD: (['Notes', 'Shared'], [_f('packing list.md', 1_300, 100 * H_)]),
        ICLOUD + '/Notes': ([], [_f('garden.md', 2_200, 9 * H_), _f('ideas.md', 4_400, 50 * H_)]),
        '@Data': (['exports', 'work'], [_f('dump.csv', 12_400_000, 8 * H_)]),
        '@Data/work': ([], [_f('q3.sqlite', 220_000_000, 4 * H_), _f('schema.sql', 6_000, 4 * H_)]),
    },
    'laptop': {
        '@Courses': (['Physics 101', 'Music 210'], [_f('syllabus.pdf', 220_000, 900 * H_)]),
    },
}


def places_view(name):
    if name == 'tower' or name not in ROAM:
        return {'ok': True, 'roam': False, 'old': True, 'places': [{'kind': 'claude', 'name': 'Claude folder', 'folder': '',
                                                                    'shown': '~/Claude', 'state': 'ok'}]}
    pl = lambda kind, n, folder, state='ok': {'kind': kind, 'name': n, 'folder': folder, 'shown': folder, 'state': state}
    out = [pl('claude', 'Claude folder', '')]
    out[0]['shown'] = '~/Desktop/Claude'
    if ROAM[name] and name == 'studio':
        out += [pl('home', 'Home', '~'), pl('desktop', 'Desktop', '~/Desktop', 'privacy'), pl('documents', 'Documents', '~/Documents'),
                pl('downloads', 'Downloads', '~/Downloads'), pl('code', 'Developer', '~/Developer'), pl('icloud', 'iCloud Drive', ICLOUD)]
    elif ROAM[name]:
        out += [pl('home', 'Home', '~'), pl('documents', 'Documents', '~/Documents'), pl('downloads', 'Downloads', '~/Downloads')]
    if name == 'studio':
        out += [pl('place', 'Data', '@Data'), pl('place', 'Archive', '@Archive', 'missing')]
    else:
        out += [pl('place', 'Courses', '@Courses')]
    return {'ok': True, 'roam': ROAM[name], 'places': out, 'os': 'mac'}


def outside(folder):
    return folder == '~' or folder.startswith('~/') or folder.startswith('@')


def trust_of(folder):
    return TRUST.get(folder, 'ask') if outside(folder) else 'yes'


def shown_of(folder):
    return folder or '~/Desktop/Claude'


def files_view(name, folder, file=None):
    """GET /api/files with places: the listing, or (code, error) the way the agent words it."""
    if outside(folder) and folder[0] == '~' and not ROAM.get(name):
        return 400, 'This computer keeps chats in its Claude folder. Settings can let them start anywhere in home.'
    if folder.startswith('@Archive'):
        return 400, 'folder does not exist'
    base = {'ok': True, 'root': '/Users/you/Desktop/Claude', 'folder': folder, 'shown': shown_of(folder), 'trust': trust_of(folder), 'more': False}
    if folder == '~/Desktop':
        return dict(base, dirs=[], files=[], blocked='privacy',
                    hint='macOS permission not granted for ~/Desktop. On this Mac, open System Settings, Privacy & Security, Files and Folders, and turn it on for the app that runs Claude Code.')
    if file:
        return dict(base, dirs=[], files=[], file={'name': file, 'size': 2048, 'mtime': time.time() - 600,
                                                   'text': '# ' + file + '\n\nThe header and the footer share one grid.\n',
                                                   'binary': False, 'secret': False, 'cut': False})
    dirs, files = FS.get(name, {}).get(folder, ([], [_f('README.md', 1_200, 6 * H_)]))
    rel = lambda d: f'{folder}/{d}' if folder else d
    return dict(base, dirs=[{'folder': rel(d), 'name': d} for d in dirs], files=files)


def caps_view(m):
    st = EDITS['caps'].get(m['name']) or {'on': m['name'] != 'laptop', 'off': [], 'extra': ['Can print shipping labels'] if m.get('os') == 'windows' else []}
    tools = [{'key': k, 'name': n, 'detail': d, 'on': k not in st['off']} for k, n, d in TOOLS.get(m.get('os'), TOOLS['mac'])]
    on = [t['name'] for t in tools if t['on'] and t['key'] in ('xcode', 'android_sdk', 'cuda', 'docker', 'msvc')]
    return {'ok': True, 'on': st['on'], 'off': st['off'], 'extra': st['extra'], 'tools': tools, 'measured': time.time() - 600,
            'error': None, 'can': ', '.join(on + st['extra'][:3]) or 'General work'}


def machines():
    out = []
    byname = {m['name']: m for m in FIX['machines']}
    for name in EDITS['order'] or [m['name'] for m in FIX['machines']]:
        m = byname[name]
        root = EDITS['roots'].get(name, None if name == NEEDS_ROOT else m.get('root'))
        win = m.get('os') == 'windows'
        out.append({'name': name, 'label': EDITS['labels'].get(name) or m.get('label') or name, 'os': m.get('os') or '',
                    'form': None, 'icon': None, 'via': 'link', 'target': None, 'root': root, 'online': m.get('online'),
                    'root_shown': root or ('C:\\Users\\you' if win else '/Users/you'), 'needs_root': not root,
                    'root_suggest': '~/Desktop/Claude' if m.get('os') == 'mac' else '~', 'updated': time.time() - 20,
                    'versions': {'agent': '4e73c65'[:7], 'claude': '2.1.296' if name != 'tower' else '2.1.290'},
                    'features': ['mcp', 'root_dirs', 'files', 'settings_flags', 'fork', 'computer_use']
                    + (['places'] if PLACES and name in ROAM else [])
                    + (['compact_at'] if compact_seen(name) is not None else []),
                    'compact': compact_seen(name),
                    'auto': caps_view(m)['on'], 'can': caps_view(m)['can']})
        out[-1]['features'].append('agy_free')
        out[-1].update(agy_free=False, sub_max=None)
        out[-1].update(EDITS.setdefault('subs', {}).get(name, {}))
        if PLACES and name in ROAM:
            out[-1]['roam'] = ROAM[name]
        if REQUESTS:
            out[-1]['features'] += ['answer', 'claude_answers']
            out[-1]['claude_answers'] = EDITS.setdefault('answers', {}).get(name, False)
            if name == 'studio':
                out[-1]['versions']['claude'] = '2.1.358'
    return {'ok': True, 'machines': out, 'max': 12}


def machines_post(body):
    op, name = body.get('op'), body.get('machine')
    if op == 'rename':
        EDITS['labels'][name] = body.get('label')
    elif op == 'root':
        EDITS['roots'][name] = body.get('root')
    elif op == 'roam':
        ROAM[name] = bool(body.get('roam'))
    elif op in ('agy_free', 'sub_max'):
        EDITS.setdefault('subs', {}).setdefault(name, {})[op] = body.get(op)
    elif op == 'claude_answers':
        EDITS.setdefault('answers', {})[name] = body.get(op) is True
    elif op == 'order':
        EDITS['order'] = body.get('names')
    elif op == 'caps':
        m = next(x for x in FIX['machines'] if x['name'] == name)
        cur = caps_view(m)
        EDITS['caps'][name] = {k: body.get(k, cur[k]) for k in ('on', 'off', 'extra')}
    return machines()


def root_dirs(path):
    kids = DIRS.get(path, [])
    rel = lambda n: f'{path}/{n}' if path else n
    return {'ok': True, 'path': path, 'shown': '~/' + path if path else '~',
            'folders': [{'name': n, 'path': rel(n), 'kids': rel(n) in DIRS} for n in kids],
            'current': '~/Desktop/Claude', 'set': True, 'suggest': '~/Desktop/Claude'}


# Keys (devices that pair with the home computer): SB_FIXTURE_KEYS=both|ready|norelay|only|off answers the server's keys
# routes; unset, they are 404 as on a server from before keys. SB_FIXTURE_PAIR_AFTER=<seconds>: a new device joins
# that long after Add a device. SB_FIXTURE_PAIR_TTL=<seconds>: how long a code lasts (600).
# SB_FIXTURE_NODE=home|alone|member|relay|localnet|refused also answers the node's control API on this port (point the app at
# it with SWITCHBOARD_NODE_CONTROL=http://127.0.0.1:<port>); SB_FIXTURE_JOIN=ok|wrong_code|expired|unreachable|local_network|
# no_relay|link_no_relay is what POST /pair/join says (link_no_relay: until the join carries "addrs").
# SB_FIXTURE_SWITCH=ok|byhand|blocked|none is what POST /api/keys/mode says: it changes the mode ("restarting"), or the
# server cannot restart itself (409 with "command"), or keys only would cut something off (409 with "blockers"); none is
# a server from before the route (404, and no "switch" in the report). With SB_FIXTURE_KEYS=off the report says the app
# is on the home computer ("here"), so Devices shows Turn keys on.
KEYS_MODE = os.environ.get('SB_FIXTURE_KEYS') or ''
SWITCH = os.environ.get('SB_FIXTURE_SWITCH') or 'ok'
NODE_MODE = os.environ.get('SB_FIXTURE_NODE') or ''
JOIN_SAYS = os.environ.get('SB_FIXTURE_JOIN') or 'ok'
PAIR_AFTER = float(os.environ.get('SB_FIXTURE_PAIR_AFTER') or 0)
PAIR_TTL = float(os.environ.get('SB_FIXTURE_PAIR_TTL') or 600)
HOME_ID = '3f9a1c0e5b7d2a4c6e8f0a1b3c5d7e9f1a2b3c4d5e6f708192a3b4c5d6e7f809'
KEYS = {'removed': set(), 'offer_at': None, 'joined': False, 'mode': None, 'relay': None}


def keys_mode():
    """The mode in force: what SB_FIXTURE_KEYS said, until POST /api/keys/mode changed it."""
    return KEYS['mode'] or KEYS_MODE


def keys_devices():
    now = time.time()
    day = 86400
    out = [
        {'id': 'd-laptop', 'name': 'Laptop', 'kind': 'computer', 'machine': 'laptop', 'paired': now - 3 * day,
         'via': 'code', 'last_seen': now - 4, 'path': 'direct'},
        {'id': 'd-tower', 'name': 'Tower', 'kind': 'computer', 'machine': 'tower', 'paired': now - 12 * day,
         'via': 'upgrade', 'last_seen': now - 9, 'path': 'relay'},
        {'id': 'd-cabin', 'name': 'Cabin Mac mini', 'kind': 'computer', 'machine': None, 'paired': now - 40 * day,
         'via': 'link', 'last_seen': now - 2 * 3600, 'path': None},
        {'id': 'd-phone', 'name': 'iPhone', 'kind': 'phone', 'machine': None, 'paired': now - 600, 'via': 'code',
         'last_seen': None, 'path': None},
    ]
    if KEYS['offer_at'] and PAIR_AFTER and now - KEYS['offer_at'] >= PAIR_AFTER:
        out.append({'id': 'd-new', 'name': 'Workshop PC', 'kind': 'computer', 'machine': 'workshop',
                    'paired': KEYS['offer_at'] + PAIR_AFTER, 'via': 'code', 'last_seen': now - 1, 'path': 'direct'})
    return {'ok': True, 'devices': [d for d in out if d['id'] not in KEYS['removed']]}


def keys_readiness():
    now = time.time()
    was = keys_mode()
    mode = 'both' if was in ('ready', 'norelay') else was
    blockers = []
    if mode == 'off':
        blockers = [{'kind': 'mode', 'text': 'Keys are off.'}]
    if was == 'both' and KEYS['mode'] is None:
        blockers = [
            {'kind': 'machine', 'text': 'Tower has not paired yet.', 'machine': 'tower', 'label': 'Tower', 'paired': False},
            {'kind': 'direct', 'text': 'An iPhone connected by address.', 'client': 'iPhone', 'last': now - 1800},
            {'kind': 'direct', 'text': 'A browser connected by address.', 'client': 'web', 'last': now - 2 * 86400},
        ]
    machines = [
        {'name': 'studio', 'label': 'Studio', 'home': True, 'paired': True, 'seen': now - 2, 'path': None},
        {'name': 'laptop', 'label': 'Laptop', 'home': False, 'paired': True, 'seen': now - 4, 'path': 'direct'},
        {'name': 'tower', 'label': 'Tower', 'home': False, 'paired': KEYS_MODE != 'both', 'seen': now - 9,
         'path': None if KEYS_MODE == 'both' else 'relay'},
    ]
    out = {'ok': True, 'keys': mode, 'ready': mode == 'both' and not blockers, 'days': 7, 'blockers': blockers,
           'machines': machines, 'here': True}
    if SWITCH != 'none':
        out['switch'] = True
    return out


def keys_set_mode(body):
    """POST /api/keys/mode (server.py keys_mode): the answer and its status."""
    want = body.get('keys')
    if want not in ('off', 'both', 'only'):
        return {'ok': False, 'error': 'keys must be off, both or only'}, 400
    word = 'on' if want == 'both' else want
    if SWITCH == 'byhand':
        aim = {'both': 'To turn keys on', 'off': 'To turn keys off', 'only': 'To switch to keys only'}[want]
        command = f'python3 /srv/switchboard/server/keys.py {word}'  # server/keys.py by_hand, for a copy of the code
        return {'ok': False, 'command': command,
                'error': 'Nothing was changed. This server was started by hand from a copy of the code, so it cannot '
                         f'restart itself. {aim}, run this on the home computer, then start the server again: {command}'}, 409
    if SWITCH == 'blocked' and want == 'only':
        blockers = [{'kind': 'machine', 'text': 'Tower has not paired yet.', 'machine': 'tower', 'label': 'Tower'},
                    {'kind': 'direct', 'text': 'An iPhone connected by address 30 minutes ago.', 'client': 'iPhone'}]
        return {'ok': False, 'blockers': blockers,
                'error': 'Not yet: switching to keys only now would cut something off. ' + blockers[0]['text']}, 409
    same = keys_readiness()['keys'] == want
    KEYS['mode'] = want
    return {'ok': True, 'keys': want, 'restarting': not same}, 200


def keys_pair():
    KEYS['offer_at'] = time.time()
    if KEYS_MODE == 'norelay':
        return {'ok': True, 'code': None, 'expires': int(KEYS['offer_at'] + PAIR_TTL),
                'link': f'switchboard://pair/1?h={HOME_ID}&s=5d0c1b2a39485766&n=Studio'}
    return {'ok': True, 'code': 'K7PM-2XQ9', 'expires': int(KEYS['offer_at'] + PAIR_TTL),
            'link': f'switchboard://pair/1?h={HOME_ID}&r=https%3A%2F%2Frelay.example&s=5d0c1b2a39485766&n=Studio'}


def node_status():
    """The node's GET /status (sb-link control.rs `Status`). None: keys are not running here (503)."""
    relay = {'url': 'https://relay.example', 'source': 'home', 'connected': True, 'same_id': False}
    base = {'ok': True, 'version': '0.8.23', 'id': 'd-laptop', 'name': 'Laptop', 'machine': 'laptop', 'relay': relay,
            'forwarders': [], 'devices': 0, 'updates': [], 'problems': []}
    if NODE_MODE == 'home':
        if keys_mode() == 'off':
            return None
        mine = {'url': 'https://relay.example', 'source': 'built in', 'connected': True, 'same_id': False}
        if KEYS_MODE == 'norelay':
            mine = {'url': None, 'source': 'none', 'connected': False, 'same_id': False}
        if KEYS['relay'] is not None:
            mine = {'url': KEYS['relay'] or None, 'source': 'settings' if KEYS['relay'] else 'none',
                    'connected': bool(KEYS['relay']), 'same_id': False}
        return dict(base, role='home', id=HOME_ID, name='Studio', machine='studio', devices=4, relay=mine,
                    addrs=['192.0.2.20:41641', '[fe80::1c2d:3e4f]:41641'])
    if not (NODE_MODE in ('member', 'relay', 'localnet', 'refused') or KEYS['joined']):
        return None
    home = {'id': HOME_ID, 'name': 'Studio', 'connected': True, 'path': 'relay' if NODE_MODE == 'relay' else 'direct',
            'rtt_ms': 18, 'refused': False}
    # The port that leads to the home computer's server is this fixture's own, so a join made here ends on this
    # fixture's board and never on whatever answers on 8130.
    out = dict(base, role='member', home=home,
               forwarders=[{'target': 'api', 'addr': f"127.0.0.1:{KEYS.get('port') or 8139}", 'ok': True},
                           {'target': 'hub', 'addr': '127.0.0.1:8132', 'ok': True}])
    if NODE_MODE == 'localnet':
        words = ('This Mac is not letting switchboard-node use the local network. Turn it on in System Settings, '
                 'Privacy & Security, Local Network.')
        home.update(connected=False, path=None, rtt_ms=None, error='No route to host (os error 65)')
        out['relay'] = dict(relay, connected=False, error='No route to host (os error 65)')
        out['problems'] = [words]
    if NODE_MODE == 'refused':
        home.update(connected=False, path=None, rtt_ms=None, refused=True)
        out['problems'] = ['The home computer no longer lists this computer. Pair it again: switchboard-node pair <code or link>']
    return out


# The home computer is away (keys phase 4a): SB_FIXTURE_AWAY=two|one|three|none|asking|update|stale makes this
# fixture answer the way the helper's stand-in does in its place (sb-link standin.rs): /api/sessions and
# /api/summary carry "away", the home computer's row is empty with a reason, and everything that needs the home
# computer is 503 with kind home_away. With SB_FIXTURE_NODE=member the node's GET /roster and POST
# /devices/block and /devices/unblock answer too (SB_FIXTURE_ROSTER=none|stale: no list, or one past its 7 days).
AWAY = os.environ.get('SB_FIXTURE_AWAY') or ''
ROSTER_MODE = os.environ.get('SB_FIXTURE_ROSTER') or ''
HOME_AWAY = 'The home computer is away. This needs the home computer.'
LACKS = ['new_chat', 'move', 'history', 'files', 'usage', 'library', 'settings', 'notifications']
LACKS_LINE = ('Not available while the home computer is away: new chats, moving a chat, history, files, usage, '
              'library, settings, notifications.')
BLOCKED = {'d-cabin'}


def listed(names):
    return names[0] if len(names) == 1 else ', '.join(names[:-1]) + ' and ' + names[-1]


def away_board(d):
    """The board as the stand-in gives it: the computers that answered, the others empty with why."""
    now = d['now']
    mini = {'name': 'mini', 'label': 'Mini', 'os': 'macos', 'online': True, 'sessions': [], 'replaced': []}
    rows = {m['name']: m for m in d['machines']}
    rows['mini'] = mini
    showing = {'two': ['laptop', 'tower'], 'one': ['laptop'], 'three': ['laptop', 'tower', 'mini'],
               'update': ['laptop']}.get(AWAY, [])
    order = ['studio', 'laptop', 'tower'] + (['mini'] if AWAY in ('three', 'update') else [])
    why = {'studio': 'is_home'}
    for name in order[1:]:
        if name not in showing:
            why[name] = 'needs_update' if (AWAY == 'update' and name == 'mini') else (
                'refused' if AWAY == 'stale' else 'unreachable')
    says = {'is_home': 'The home computer is away.', 'unreachable': "{} can't be reached right now.",
            'needs_update': '{} needs an update before it can answer while the home computer is away.',
            'refused': "{} isn't answering this device."}
    machines, missing = [], []
    for name in order:
        m = rows[name]
        if name in why:
            missing.append({'machine': name, 'label': m['label'], 'why': why[name]})
            machines.append({'name': name, 'label': m['label'], 'os': m.get('os'), 'online': False, 'sessions': [],
                             'replaced': [], 'error': says[why[name]].format(m['label']), 'why': why[name]})
        else:
            machines.append(dict(m, online=True))
    labels = [rows[n]['label'] for n in showing]
    line = 'Home is away. Showing chats from %s.' % listed(labels) if labels else (
        'Home is away. No other computer can be reached.')
    if AWAY == 'asking':
        line = 'Home is away. Asking the other computers for their chats.'
    if AWAY == 'stale':
        line = ('What this device knows about your computers is 7 days old, so they no longer answer it. Start the '
                'home computer, or replace it.')
    at = now - (8 * 86400 if AWAY == 'stale' else 2 * 3600)
    away = {'since': now - 300, 'home': {'id': HOME_ID, 'name': 'Studio', 'last_seen': now - 320},
            'showing': [{'machine': n, 'label': rows[n]['label']} for n in showing], 'missing': missing,
            'roster': {'at': at, 'expires': at + 7 * 86400}, 'line': line,
            'notes': [says['needs_update'].format(m['label']) for m in missing if m['why'] == 'needs_update'],
            'lacks': LACKS, 'lacks_line': LACKS_LINE}
    chats = [s for m in machines for s in m['sessions'] if not s.get('stale')]
    summary = {'five_hour': None, 'seven_day': None, 'five_hour_reset': None, 'seven_day_reset': None,
               'limits_updated': None, 'week_projected': None, 'sessions': len(chats),
               'running': sum(1 for s in chats if s.get('activity') == 'working'), 'cold': 0,
               'online': len(showing), 'machines': len(machines), 'away': away}
    return {'machines': machines, 'now': now, 'summary': summary, 'v': int(now) // 5, 'prefs': {}, 'away': away}


def node_roster():
    """The node's GET /roster on a computer that joined a home."""
    if ROSTER_MODE == 'none':
        return {'ok': True, 'roster': None, 'devices': []}
    now = time.time()
    at = now - (8 * 86400 if ROSTER_MODE == 'stale' else 2 * 3600)
    row = lambda i, name, kind, machine, **k: dict(  # noqa: E731
        {'id': i, 'name': name, 'kind': kind, 'machine': machine, 'ver': '0.8.23', 'home': False, 'this': False,
         'blocked': i in BLOCKED}, **k)
    devices = [row(HOME_ID, 'Studio', 'computer', 'studio', home=True),
               row('d-laptop', 'Laptop', 'computer', 'laptop', this=True),
               row('d-tower', 'Tower', 'computer', 'tower'),
               row('d-cabin', 'Cabin Mac mini', 'computer', None),
               row('d-phone', 'iPhone', 'phone', None, ver=None)]
    return {'ok': True, 'roster': {'epoch': 1, 'seq': 7, 'at': at, 'expires': at + 7 * 86400}, 'devices': devices}


JOIN_ERRORS = {  # the node's own sentences (sb-link pairing.rs, sb-node keys.rs), all 409
    'wrong_code': 'That code is wrong. Check it and try again.',
    'expired': 'That code has expired or was already used. Make a new one.',
    'unreachable': 'Cannot reach the home computer (timed out).',
    'local_network': 'This Mac is not letting switchboard-node use the local network. Turn it on in System Settings, '
                     'Privacy & Security, Local Network.',
    'no_relay': 'A short code finds the home computer through a relay, and none is set here. Use the link instead, or '
                'set the relay first: switchboard-node relay <url>',
    'link_no_relay': "That link names no relay, so this computer needs the home computer's address: add --addr <ip:port> "
                     "(the home computer's status shows it).",
}


# SB_FIXTURE_ANTIGRAVITY=1: Antigravity (#95), with its setting on (=off: off). Studio can start it, Laptop is signed out, Tower doesn't have it. Studio
# has three such chats: one asking, one working, one done. A message to the done one is answered a moment later.
# On by default so chatpage and Install & sign in get agent status; set SB_FIXTURE_ANTIGRAVITY=off to disable.
# With SB_FIXTURE_HANDOVER=1 their model can be picked. SB_FIXTURE_AGY_MODELS=fail: the list can't be read; =windows: Tower (Windows) has Antigravity too.
_AGY_ENV = os.environ.get('SB_FIXTURE_ANTIGRAVITY')
AGY = _AGY_ENV != '0'
AGY_ON = {
    'studio': {'state': 'ok', 'signed_in': True, 'version': '1.5.30', 'need': '1.5.28'},
    'laptop': {'state': 'signed_out', 'signed_in': False, 'version': '1.5.30', 'need': '1.5.28'},
    'tower': {'state': 'missing', 'signed_in': None, 'need': '1.5.28', 'install': {
        'command': 'curl -fsSL https://antigravity.google/cli/install.sh | bash', 'page': 'https://antigravity.google/docs'}}}
AGY_CHATS = {
    'a1': ('Tidy the photo export script', 'waiting', 41_000), 'a2': ('Check the links in the handbook', 'busy', 18_500),
    'a3': ('Sort the receipts folder by month', 'idle', 9_200)}
AGY_SAID = {
    'a1': [{'k': 'user', 'text': 'The export script writes every photo twice. Find out why and fix it.'},
           {'k': 'text', 'text': 'I will read the script first, check the diff, then run its tests.'},
           {'k': 'tool', 'id': '1', 'verb': 'Read', 'arg': 'export.py'}, {'k': 'result', 'id': '1', 'out': '148 lines'},
           {'k': 'tool', 'id': '2', 'verb': 'Edited', 'arg': 'export.py'},
           {'k': 'result', 'id': '2', 'out': 'export.py: skipped "All photos" virtual album in loop'},
           {'k': 'tool', 'id': '3', 'verb': 'Ran', 'arg': 'Check the diff', 'cmd': 'git diff --stat export.py'},
           {'k': 'result', 'id': '3', 'out': ' export.py | 12 +++---\n 1 file changed, 6 insertions(+), 6 deletions(-)'},
           {'k': 'text', 'text': 'The loop over albums also walked the "All photos" album, so each photo was written twice. I fixed the loop and would like to run the tests to verify nothing else depends on it.'}],
    'a2': [{'k': 'user', 'text': 'Go through docs/handbook and tell me which links no longer work.'},
           {'k': 'tool', 'id': '1', 'verb': 'Ran', 'arg': 'List the pages', 'cmd': 'ls docs/handbook'},
           {'k': 'result', 'id': '1', 'out': 'start.md\nmoney.md\nholidays.md'},
           {'k': 'text', 'text': 'Three pages. I am opening each link now.'},
           {'k': 'tool', 'id': '2', 'verb': 'Ran', 'arg': 'Check the links in money.md', 'cmd': 'python3 check.py money.md'}],
    'a3': [{'k': 'user', 'text': 'Put the receipts into one folder per month.'},
           {'k': 'tool', 'id': '1', 'verb': 'Ran', 'arg': 'Move the files', 'cmd': 'python3 sort.py'},
           {'k': 'result', 'id': '1', 'err': True, 'out': 'PermissionError: march.pdf'},
           {'k': 'text', 'text': 'Done, except for march.pdf, which another program has open. The other 41 receipts are in 9 folders, from January to September.'}]}
AGY_ASK = {'id': 'q1', 'kind': 'permission', 'title': 'Antigravity wants to run a command', 'line': 'python3 -m unittest',
           'detail': [{'name': 'Command', 'value': 'python3 -m unittest tests.test_export'}, {'name': 'Folder', 'value': '~/code/photos'}],
           'choices': ['allow', 'deny']}
AGY_IDS, AGY_JOBS = set(), {}
if AGY:
    PREFS['antigravity'] = _AGY_ENV != 'off'
# SB_FIXTURE_OPENCODE=1: OpenCode (#715), with its setting on (=off: off, =missing: on, and Studio doesn't have it, =refuse: on, and a new chat
# is refused as it starts). Status is reported by default so Install & sign in always sees agent status.
OC_MODE = os.environ.get('SB_FIXTURE_OPENCODE') or ''
OC_MODELS = [{'id': i, 'label': n} for i, n in (
    ('opencode/north-3-free', 'OpenCode Zen: North 3 Free'), ('opencode/pebble-free', 'OpenCode Zen: Pebble Free'),
    ('house/coder-large', 'House: Coder Large'), ('house/coder-small', 'House: Coder Small'))]
OC_ON = {'studio': {'state': 'ok', 'version': '2.6.7', 'need': '2.6.7', 'models': OC_MODELS},
         'laptop': {'state': 'missing', 'need': '2.6.7'}}
if OC_MODE == 'missing':
    OC_ON['studio'] = OC_ON['laptop']
# SB_FIXTURE_COPILOT=1: GitHub Copilot (#716) the same way, with one chat, which asks (=missing: Studio doesn't have it, =off: its setting is off).
COP_MODE = os.environ.get('SB_FIXTURE_COPILOT') or ''
COP_ON = {'studio': {'state': 'ok', 'version': '1.0.129', 'need': '1.0.129', 'signed_in': True,
                     'models': [{'id': 'auto', 'label': 'Auto'}, {'id': 'house-large', 'label': 'House Large'}]},
          'laptop': {'state': 'missing', 'need': '1.0.129'}}
if COP_MODE == 'missing':
    COP_ON['studio'] = COP_ON['laptop']
ACP = bool(AGY or OC_MODE or COP_MODE)
PREFS.setdefault('opencode', OC_MODE != 'off')
PREFS.setdefault('copilot', COP_MODE != 'off')
OC_CHATS = {'o1': ('Sort the seed list', 'waiting', 12_400), 'o2': ('Shorten the welcome page', 'idle', 8_100)}
if OC_MODE:
    AGY_CHATS.update(OC_CHATS)
    PREFS['opencode'] = OC_MODE != 'off'
    AGY_SAID.update({
        'o1': [{'k': 'user', 'text': 'Sort seeds.csv by the month to sow in, and check that nothing got lost.'},
               {'k': 'tool', 'id': '1', 'verb': 'Read', 'arg': 'seeds.csv'}, {'k': 'result', 'id': '1', 'out': '64 lines'},
               {'k': 'text', 'text': 'The months are written in three ways. I will sort them with a short script and count the lines before and after.'}],
        'o2': [{'k': 'user', 'text': 'Make the welcome page half as long.'},
               {'k': 'tool', 'id': '1', 'verb': 'Edited', 'arg': 'welcome.md'}, {'k': 'result', 'id': '1', 'out': '1 file changed'},
               {'k': 'text', 'text': 'Done. It went from 310 words to 150. I kept the three links and the opening hours.'}]})
if COP_MODE:
    AGY_CHATS['p1'] = ('Check the links', 'waiting', 9_300)
    PREFS['copilot'] = COP_MODE != 'off'
    AGY_SAID['p1'] = [{'k': 'user', 'text': 'Check that every link in links.md still works.'},
                      {'k': 'tool', 'id': '1', 'verb': 'Read', 'arg': 'links.md'}, {'k': 'result', 'id': '1', 'out': '18 lines'},
                      {'k': 'text', 'text': 'There are 18 links. I will open each one and list the ones that fail.'}]


def acp_name(sid):
    return 'opencode' if sid in OC_CHATS else 'copilot' if sid == 'p1' else 'antigravity'


def cop_ask():
    call = {'toolCallId': 'c1', 'title': 'Check the links', 'kind': 'execute', 'rawInput': {'command': 'python3 check_links.py links.md', 'description': 'Check the links'}}
    opts = [{'id': 'allow_once', 'name': 'Allow once', 'kind': 'allow_once'}, {'id': 'reject_once', 'name': 'Reject', 'kind': 'reject_once'}]
    return dict(sb.acp_card(call, opts, '/Users/you/code/garden', sb.acp_who('copilot')), id='q3')


def oc_ask():
    call = {'toolCallId': 'c1', 'title': 'Sort the seeds and count the lines', 'kind': 'execute',
            'rawInput': {'command': 'python3 sort_seeds.py && wc -l seeds.csv sorted.csv', 'description': 'Sort the seeds and count the lines'}}
    opts = [{'id': 'once', 'name': 'Allow once', 'kind': 'allow_once'}, {'id': 'always', 'name': 'Always allow', 'kind': 'allow_always'},
            {'id': 'no', 'name': 'Reject', 'kind': 'reject_once'}]
    return dict(sb.acp_card(call, opts, '/Users/you/code/garden', sb.acp_who('opencode')), id='q2')


# SB_FIXTURE_SETUP=1: Install and Update of Claude Code and Codex. Agent setup status is always populated so the
# Install & sign in window gets real status from the fixture; SB_FIXTURE_SETUP=1 also simulates Tower slow/login errors.
SETUP = bool(os.environ.get('SB_FIXTURE_SETUP'))
SETUP_PAGE = {'claude': 'https://code.claude.com/docs/en/setup', 'codex': 'https://learn.chatgpt.com/docs/codex/cli'}
SETUP_ON = {
    'studio': {'claude': ('2.1.88', 'update', 'claude update'), 'codex': ('0.60.1', 'update', 'brew upgrade --cask codex')},
    'laptop': {'claude': ('2.1.88', 'update', 'claude update'), 'codex': (None, 'install', 'curl -fsSL https://chatgpt.com/codex/install.sh | sh')},
    'tower': {'claude': (None, 'install', 'curl -fsSL https://claude.ai/install.sh | bash'), 'codex': ('0.58.0', None, None)}}


def setup_view(name):
    return {a: dict({'version': v, 'action': act, 'command': cmd, 'page': SETUP_PAGE[a]},
                    **({'state': 'unknown'} if SETUP and (name, a) == ('tower', 'claude') else {}))
            for a, (v, act, cmd) in SETUP_ON.get(name, {}).items()}


def setup_decorate(d):
    for m in d['machines']:
        m['agent_setup'] = setup_view(m['name'])


# Default rich state data for For You, Jobs, Projects/Prep, Activity, Shared Files, Limit Switch, and Offline.
OFFLINE_MODE = bool(os.environ.get('SB_FIXTURE_OFFLINE'))
MASTER_ID = 'm-0123456789ab'
TODO_ITEMS = {}
ACTIVITY_READ = set()
SHARED_MODES = {'claude-md': 'shared', 'claude-style': 'shared', 'codex-agents': 'only_here'}


def todo_decorate(d):
    """Put 'For you' item counts on two Studio chats so the For you list opens with real entries."""
    now = d['now']
    studio = next((m for m in d['machines'] if m['name'] == 'studio'), None)
    if not studio:
        return
    picked = [s for s in studio['sessions'] if not s.get('parent') and not s.get('sent')][:2]
    for i, s in enumerate(picked):
        sid = s['sid']
        if sid not in TODO_ITEMS:
            if i == 0:
                TODO_ITEMS[sid] = [
                    {'id': 'td-1', 'text': 'Check the migration status before deploying the schema change.',
                     'command': 'npx prisma migrate status', 'blocks': True, 'at': now - 900,
                     'state': 'open', 'sent': False, 'rev': 1},
                    {'id': 'td-2', 'text': 'Should the export keep the old column names?',
                     'answer': 'yesno', 'blocks': False, 'at': now - 420,
                     'state': 'open', 'sent': False, 'rev': 1},
                    {'id': 'td-3', 'text': 'Add the staging API key to .env.local',
                     'blocks': False, 'at': now - 1800, 'state': 'done', 'sent': False, 'rev': 1},
                ]
            else:
                TODO_ITEMS[sid] = [
                    {'id': 'td-4', 'text': 'Confirm the release notes link before tagging 0.9.39.',
                     'link': 'https://example.com/releases/0.9.39', 'blocks': False, 'at': now - 600,
                     'state': 'open', 'sent': False, 'rev': 1},
                ]
        items = TODO_ITEMS[sid]
        s['todo'] = {
            'open': sum(1 for it in items if it.get('state') == 'open'),
            'blocking': sum(1 for it in items if it.get('state') == 'open' and it.get('blocks')),
            'unsent': sum(1 for it in items if it.get('state') != 'open' and not it.get('sent')),
            'rev': 1,
        }


def todo_get(machine, sid):
    items = TODO_ITEMS.get(sid)
    if items is None:
        now = time.time()
        items = [{'id': 'td-default-1', 'text': 'Review the updated test fixtures before merging.',
                  'blocks': True, 'at': now - 300, 'state': 'open', 'sent': False, 'rev': 1}]
    return {'ok': True, 'items': items}


def todo_post(body):
    sid, tid, op = body.get('sid'), body.get('id'), body.get('op')
    for items in ([TODO_ITEMS[sid]] if sid in TODO_ITEMS else TODO_ITEMS.values()):
        for it in items:
            if it['id'] == tid:
                if op in ('done', 'answer', 'dismiss', 'open'):
                    it['state'] = 'answered' if op == 'answer' else op
                    if body.get('said'):
                        it['said'] = body['said']
                    it['sent'] = False
                return {'ok': True, 'item': it}
    return {'ok': True, 'item': None}


def projects_decorate(d):
    """Canonical projects and session tags for Board by project and Prepare a project."""
    d['projects'] = [
        {'id': 'proj-switchboard', 'name': 'Switchboard', 'copies': [
            {'machine': 'studio', 'label': 'Studio', 'folder': 'switchboard'},
            {'machine': 'laptop', 'label': 'Laptop', 'folder': 'switchboard'},
        ]},
        {'id': 'proj-parser', 'name': 'Parser', 'copies': [
            {'machine': 'laptop', 'label': 'Laptop', 'folder': 'parser'},
            {'machine': 'tower', 'label': 'Tower', 'folder': 'parser'},
        ]},
        {'id': 'proj-photos', 'name': 'Photo export', 'copies': [
            {'machine': 'studio', 'label': 'Studio', 'folder': 'photos'},
        ]},
        {'id': 'proj-home', 'name': 'Home notes', 'copies': [
            {'machine': 'studio', 'label': 'Studio', 'folder': 'home'},
            {'machine': 'tower', 'label': 'Tower', 'folder': 'home'},
        ]},
    ]
    by_machine = {'studio': ['proj-switchboard', 'proj-photos', 'proj-home'],
                  'laptop': ['proj-parser', 'proj-switchboard'],
                  'tower': ['proj-parser', 'proj-home']}
    for m in d['machines']:
        choices = by_machine.get(m['name'], ['proj-switchboard'])
        for i, s in enumerate(m['sessions']):
            if s.get('sid') in ('a1', 'a2', 'a3'):
                s['project'] = 'proj-photos'
            else:
                s.setdefault('project', choices[i % len(choices)])


def prep_plan(machine, folder, copy_from=None):
    label = machine.title() if machine else 'Studio'
    folder = folder or 'switchboard'
    plan = {
        'ok': True, 'supported': True, 'machine': machine or 'studio', 'label': label, 'folder': folder,
        'setup_files': ['package.json', 'Makefile', '.env.example'],
        'steps': [
            {'id': 'step-1', 'label': 'Install Node dependencies', 'file': 'package.json',
             'command': ['npm', 'ci'], 'display': 'npm ci'},
            {'id': 'step-2', 'label': 'Build local verification helpers', 'file': 'Makefile',
             'command': ['make', 'check-tools'], 'display': 'make check-tools'},
        ],
        'skipped_commands': [
            {'file': 'Makefile', 'display': 'sudo apt-get install ffmpeg',
             'reason': 'Requires administrator permission; run by hand if needed.'},
        ],
        'missing_tools': ['jq'],
        'missing_keys': ['STRIPE_TEST_KEY'],
        'missing_accounts': [],
        'plan_hash': 'a' * 64,
        'ready': False, 'ready_at': None, 'needs_approval': True, 'needs_copy_from': None,
        'scope': 'project',
        'note': 'Read-only inspection. Nothing runs on this computer until you approve these exact commands.',
    }
    if not folder or copy_from or machine == 'tower':
        plan['needs_copy_from'] = {'machine': 'studio', 'label': 'Studio', 'folder': 'switchboard'}
    return plan


def prep_post(body):
    op = body.get('op') or 'plan'
    if op == 'run':
        return {'ok': True, 'folder': body.get('folder') or 'switchboard', 'ready': True, 'ready_at': time.time(),
                'plan_hash': body.get('plan_hash') or ('a' * 64),
                'results': [
                    {'id': 'step-1', 'display': 'npm ci', 'exit_code': 0, 'ok': True, 'output': 'added 142 packages'},
                    {'id': 'step-2', 'display': 'make check-tools', 'exit_code': 0, 'ok': True, 'output': 'tools ok'},
                ],
                'missing_keys': ['STRIPE_TEST_KEY'], 'missing_tools': ['jq']}
    return prep_plan(body.get('machine') or 'studio', body.get('folder') or 'switchboard', body.get('copy_from'))


def master_decorate(d):
    studio = next((m for m in d['machines'] if m['name'] == 'studio'), d['machines'][0])
    master_sid = studio['sessions'][0]['sid'] if studio['sessions'] else '00000000-0000-4000-8000-000000000001'
    d['master_jobs'] = [{
        'id': MASTER_ID,
        'title': 'Desktop states and layout polish',
        'state': 'running',
        'workers_total': 5,
        'workers_done': 2,
        'master': {'machine': 'studio', 'sid': master_sid},
    }]


def master_get(job_id):
    d = shifted()
    studio = next((m for m in d['machines'] if m['name'] == 'studio'), d['machines'][0])
    sids = [s['sid'] for s in studio['sessions']]
    pick = lambda i: sids[i] if i < len(sids) else f'00000000-0000-4000-8000-00000000000{i}'
    return {
        'ok': True,
        'id': job_id,
        'title': 'Desktop states and layout polish',
        'goal': 'Ensure every desktop screenshot state opens its real screen and fix narrow-width layout clipping.',
        'state': 'running',
        'tasks_done': 2,
        'workers_total': 5,
        'workers_done': 2,
        'merge_queue_len': 1,
        'retries': 2,
        'master': {'machine': 'studio', 'sid': pick(0), 'status': 'working'},
        'limits': {'max_workers': 4},
        'usage': {'master_tokens': 48200, 'workers_tokens': 192400, 'review_tokens': 31800,
                  'total_tokens': 272400, 'total_weighted': 1420000},
        'check_summary': {'checked': ['w-1', 'w-2'], 'failed': [], 'not checked': ['w-3'], 'needs a person': ['w-4']},
        'tasks': [
            {'status': 'done', 'check': 'passed', 'title': 'Audit broken screenshot states', 'note': '7 states fixed'},
            {'status': 'done', 'check': 'passed', 'title': 'Populate fixture server data', 'note': 'all endpoints ready'},
            {'status': 'in_progress', 'check': 'checking', 'title': 'Verify narrow widths at 760 and 900 px', 'note': 'header & inspector'},
            {'status': 'blocked', 'check': 'needs a person', 'title': 'Approve new wording on limit switch', 'note': 'waiting on reply'},
            {'status': 'todo', 'check': 'not checked', 'title': 'Update linux-shots.sh list', 'note': ''},
        ],
        'workers': [
            {'id': 'w-4', 'name': 'Limit switch wording', 'state': 'asked', 'machine': 'studio', 'sid': pick(1),
             'question': {'text': 'Should the confirmation card show weekly usage first or 5-hour usage first?'}},
            {'id': 'w-3', 'name': 'Narrow layout audit', 'state': 'working', 'machine': 'studio', 'sid': pick(2),
             'note': 'Testing board note bar at 760 px and 820 px.'},
            {'id': 'w-5', 'name': 'Fixture endpoints', 'state': 'merging', 'machine': 'laptop', 'sid': pick(3),
             'branch': 'feat/fixture-endpoints', 'note': 'Merging into integration branch.'},
            {'id': 'w-6', 'name': 'Linux shot script', 'state': 'queued', 'machine': 'tower', 'sid': None,
             'note': 'Waiting for a worker slot on Tower.'},
            {'id': 'w-1', 'name': 'Broken SB_SHOT states', 'state': 'done', 'machine': 'studio', 'sid': pick(4),
             'check': {'status': 'passed', 'reason': 'All targeted tests passed.'}},
        ],
    }


def activity_decorate(d):
    now = d['now']
    by = {m['name']: m for m in d['machines']}
    s_studio = by['studio']['sessions'][0]['sid'] if 'studio' in by and by['studio']['sessions'] else None
    s_laptop = by['laptop']['sessions'][0]['sid'] if 'laptop' in by and by['laptop']['sessions'] else None
    s_tower = by['tower']['sessions'][0]['sid'] if 'tower' in by and by['tower']['sessions'] else None
    items = [
        {'id': 'act-000000000001', 'kind': 'ask', 'tone': 'info', 'title': 'Tidy the photo export script',
         'text': 'Asked permission to run python3 -m unittest tests.test_export.',
         'machine': 'studio', 'label': 'Studio', 'sid': 'a1', 'at': now - 180, 'read': 'act-000000000001' in ACTIVITY_READ},
        {'id': 'act-000000000002', 'kind': 'limit', 'tone': 'bad', 'title': 'Work account reached 5-hour limit',
         'text': 'One chat paused on Studio. Pick another account or wait for the reset.',
         'machine': 'studio', 'label': 'Studio', 'sid': s_studio, 'at': now - 900, 'read': 'act-000000000002' in ACTIVITY_READ},
        {'id': 'act-000000000003', 'kind': 'finished', 'tone': 'ok', 'title': 'Phase 2 parser.cpp security review',
         'text': 'Finished review: 41 checks passed, 2 minor bounds notes left in the report.',
         'machine': 'laptop', 'label': 'Laptop', 'sid': s_laptop, 'at': now - 2400, 'read': True},
        {'id': 'act-000000000004', 'kind': 'sent', 'tone': 'info', 'title': 'Run the maps API test suite',
         'text': 'Sent to Tower from Studio. Running integration tests now.',
         'machine': 'tower', 'label': 'Tower', 'sid': s_tower, 'at': now - 3600, 'read': True},
        {'id': 'act-000000000005', 'kind': 'failed', 'tone': 'bad', 'title': 'List the fonts the installer ships',
         'text': 'Stopped on Tower before finishing: font cache command timed out.',
         'machine': 'tower', 'label': 'Tower', 'sid': s_tower, 'at': now - 7200, 'read': True},
    ]
    d['activity'] = {'unread': sum(1 for it in items if not it['read']), 'keep_days': 14, 'items': items}


def activity_post(body):
    op = body.get('op')
    d = shifted()
    activity_decorate(d)
    if op == 'read_all':
        ACTIVITY_READ.update(it['id'] for it in d['activity']['items'])
    elif op == 'read' and body.get('id'):
        ACTIVITY_READ.add(body['id'])
    elif op == 'unread' and body.get('id'):
        ACTIVITY_READ.discard(body['id'])
    activity_decorate(d)
    return dict(d['activity'], ok=True)


def shared_files_get():
    now = time.time()
    return {
        'ok': True,
        'machines': [
            {'name': 'studio', 'label': 'Studio', 'online': True, 'supported': True, 'error': None},
            {'name': 'laptop', 'label': 'Laptop', 'online': True, 'supported': True, 'error': None},
            {'name': 'tower', 'label': 'Tower', 'online': True, 'supported': True, 'error': None},
        ],
        'files': [
            {'id': 'claude-md', 'path_shown': '~/.claude/CLAUDE.md', 'agent': 'claude', 'group': 'instructions',
             'mode': SHARED_MODES['claude-md'], 'source': 'studio', 'status': 'different', 'refused': [],
             'can_undo': True,
             'last_apply': {'batch_id': 'b-1', 'at': now - 86400, 'source': 'studio', 'targets': ['laptop', 'tower']},
             'copies': [
                 {'machine': 'studio', 'label': 'Studio', 'online': True, 'supported': True, 'exists': True,
                  'sha256': '1111aaaa', 'size': 2840, 'mtime': now - 600, 'refused': None, 'error': None},
                 {'machine': 'laptop', 'label': 'Laptop', 'online': True, 'supported': True, 'exists': True,
                  'sha256': '2222bbbb', 'size': 2610, 'mtime': now - 86400, 'refused': None, 'error': None},
                 {'machine': 'tower', 'label': 'Tower', 'online': True, 'supported': True, 'exists': True,
                  'sha256': '1111aaaa', 'size': 2840, 'mtime': now - 3600, 'refused': None, 'error': None},
             ]},
            {'id': 'claude-style', 'path_shown': '~/.claude/rules/code-style.md', 'agent': 'claude', 'group': 'rules',
             'mode': SHARED_MODES['claude-style'], 'source': 'studio', 'status': 'same', 'refused': [],
             'can_undo': False, 'last_apply': None,
             'copies': [
                 {'machine': 'studio', 'label': 'Studio', 'online': True, 'supported': True, 'exists': True,
                  'sha256': '3333cccc', 'size': 1120, 'mtime': now - 7200, 'refused': None, 'error': None},
                 {'machine': 'laptop', 'label': 'Laptop', 'online': True, 'supported': True, 'exists': True,
                  'sha256': '3333cccc', 'size': 1120, 'mtime': now - 7200, 'refused': None, 'error': None},
                 {'machine': 'tower', 'label': 'Tower', 'online': True, 'supported': True, 'exists': True,
                  'sha256': '3333cccc', 'size': 1120, 'mtime': now - 7200, 'refused': None, 'error': None},
             ]},
            {'id': 'codex-agents', 'path_shown': '~/.codex/AGENTS.md', 'agent': 'codex', 'group': 'instructions',
             'mode': SHARED_MODES['codex-agents'], 'source': None, 'status': 'only_on_one', 'refused': [],
             'can_undo': False, 'last_apply': None,
             'copies': [
                 {'machine': 'studio', 'label': 'Studio', 'online': True, 'supported': True, 'exists': True,
                  'sha256': '4444dddd', 'size': 940, 'mtime': now - 14400, 'refused': None, 'error': None},
                 {'machine': 'laptop', 'label': 'Laptop', 'online': True, 'supported': True, 'exists': False,
                  'sha256': None, 'size': 0, 'mtime': None, 'refused': None, 'error': None},
                 {'machine': 'tower', 'label': 'Tower', 'online': True, 'supported': True, 'exists': False,
                  'sha256': None, 'size': 0, 'mtime': None, 'refused': None, 'error': None},
             ]},
        ],
    }


def shared_files_post(op, body):
    fid = body.get('id') or 'claude-md'
    if op == 'mode':
        if fid in SHARED_MODES and body.get('mode') in ('shared', 'only_here'):
            SHARED_MODES[fid] = body['mode']
        return {'ok': True}
    if op == 'diff':
        return {'ok': True, 'id': fid, 'path_shown': '~/.claude/CLAUDE.md', 'source': 'studio',
                'source_label': 'Studio', 'source_sha256': '1111aaaa',
                'diffs': [{'machine': 'laptop', 'label': 'Laptop', 'changed': True, 'target_exists': True,
                           'changed_since_share': False, 'target_sha256': '2222bbbb', 'refused': None,
                           'diff': '@@ -12,2 +12,4 @@\n Always run targeted tests first.\n+Keep commit messages short and plain.\n+Avoid em dashes in UI copy.\n'}],
                'skipped_offline': []}
    if op == 'apply':
        return {'ok': True, 'id': fid, 'path_shown': '~/.claude/CLAUDE.md', 'batch_id': 'b-2',
                'written': ['laptop'], 'unchanged': ['tower'], 'refused': [], 'offline': []}
    if op == 'undo':
        return {'ok': True, 'id': fid, 'path_shown': '~/.claude/CLAUDE.md', 'restored': ['laptop'], 'offline': []}
    return {'ok': True}


def limit_switch_get(machine, sid):
    now = time.time()
    return {
        'ok': True,
        'machine': machine or 'studio',
        'label': (machine or 'studio').title(),
        'sid': sid or '',
        'current_agent': 'claude',
        'current_account': 'work',
        'can_switch': True,
        'at_limit': True,
        'candidates': [
            {'id': 'default', 'name': 'Personal', 'agent': 'claude', 'auth': 'plan', 'same_provider': True,
             'metered': False, 'five_pct': 18.0, 'five_reset': now + 3 * 3600, 'week_pct': 42.0,
             'week_reset': now + 4 * 86400, 'credits': None, 'at_limit': False, 'available': True, 'why': None,
             'cost_note': 'Same provider. Carries over the summary and folder.'},
            {'id': 'codex', 'name': 'Codex', 'agent': 'codex', 'auth': 'plan', 'same_provider': False,
             'metered': False, 'five_pct': None, 'five_reset': None, 'week_pct': 22.0,
             'week_reset': now + 4 * 86400, 'credits': 2500.0, 'at_limit': False, 'available': True, 'why': None,
             'cost_note': 'Hands off a compact summary to Codex on this computer.'},
            {'id': 'client', 'name': 'Client', 'agent': 'claude', 'auth': 'plan', 'same_provider': True,
             'metered': False, 'five_pct': 100.0, 'five_reset': now + 2 * 3600, 'week_pct': 88.0,
             'week_reset': now + 86400, 'credits': None, 'at_limit': True, 'available': False,
             'why': 'This account is also at its limit right now.', 'cost_note': ''},
        ],
    }


def limit_switch_post(body):
    op = body.get('op')
    if op == 'preview':
        return HANDOVER_VIEW
    if op == 'confirm':
        if body.get('confirmed') is not True:
            return {'ok': False, 'error': 'Explicit confirmation is required before switching accounts.'}, 400
        return {'ok': True, 'job': 'ls-1'}, 200
    return {'ok': False, 'error': 'Unknown op'}, 400


def offline_decorate(d):
    if not OFFLINE_MODE:
        return
    for m in d['machines']:
        if m['name'] == 'tower':
            m['online'] = False
            m['error'] = "Tower can't be reached right now."
        elif m['name'] == 'laptop':
            m['slow'] = True


def setup_post(body):
    if body['op'] == 'update' and body.get('agent') == 'claude' and body.get('anyway') is not True:
        return {'ok': False, 'need': 'running', 'running': 2,
                'error': '2 Claude Code chats are running on Studio. An update can disturb a chat while it runs.'}
    return {'ok': True, 'ws': NO_TERM, 'bg': '0' * 32, 'machine': body['machine'], 'label': body['machine'].title()}




# SB_FIXTURE_ASLEEP=<summary|yes|one|none|old|codex>[,fail|,slow]: a sleeping chat first on the first machine, with a
# conversation to read, and what the server offers for it (#645): both ways with that one recommended, only Yes,
# nothing, or a server that doesn't know the question. "fail": its start goes wrong. "slow": it never ends.
ASLEEP = [x for x in (os.environ.get('SB_FIXTURE_ASLEEP') or '').split(',') if x]
ASLEEP_SID = '0b000001-0000-4000-8000-000000000001'
ASLEEP_SAID = [
    ('user', 'The photo import stops halfway on big folders. Can you find out why?'),
    ('text', 'It reads every photo into memory before it writes the first one, so a folder with a few thousand of them '
             'runs out. I can change it to work through them one at a time.'),
    ('user', 'Yes, do that. Keep the progress bar.'),
    ('text', 'Done. The import now takes one photo at a time and the progress bar counts them as they are written. I ran '
             'it on a folder of 4,200 photos: it finished in six minutes and memory stayed flat.'),
    ('text', 'One thing left: photos without a date still go into a folder called "Unknown". Do you want them sorted by '
             'the day they were copied instead?'),
]


def asleep_decorate(d):
    m, now = d['machines'][0], d['now']
    s = {'sid': ASLEEP_SID, 'title': 'Fix the photo import', 'cwd': m.get('root') or '/Users/you/code', 'folder': 'photos',
         'mtime': now - 5 * 3600, 'active': now - 5 * 3600, 'ctx': 165000, 'model': 'claude-opus-5-5', 'cold': True,
         'cache_left': 0, 'cache': 'cold', 'cold_at': now - 4 * 3600, 'kind': 'background', 'status': 'stopped',
         'state': 'done', 'activity': 'quiet', 'bg_id': ASLEEP_SID[:8], 'handoff': False, 'handoff_fresh': False,
         'held': False, 'reaped': {'at': now - 3 * 3600, 'reason': 'idle', 'idle_h': 2, 'by': 'auto'}}
    if ASLEEP[0] == 'codex':
        s['agent'] = s['account'] = 'codex'
    m['sessions'].insert(0, s)


def asleep_wake(body):
    kind = ASLEEP[0]
    if kind == 'old':
        return {'ok': False, 'error': 'not found'}, 404
    if body.get('how'):
        return {'ok': True, 'job': 's-asleep', 'machine': 'server'}, 200
    offers = [{'how': 'whole', 'label': 'Yes', 'why': 'Goes on with the whole conversation.', 'recommended': kind != 'summary',
               'tokens': 275000},
              {'how': 'summary', 'label': 'Yes, from a summary', 'why': 'Starts a new chat from a summary of this one.',
               'recommended': kind == 'summary', 'tokens': 93000}]
    offers = offers[:{'none': 0, 'one': 1, 'codex': 1}.get(kind, 2)]
    why = {'summary': 'This chat is long (165k tokens). Starting it whole uses more of your plan.',
           'none': 'Studio is busy with an update. Try again in a few minutes.',
           'yes': 'This chat is short, so it can go on as it is.'}.get(kind)
    return {'ok': True, 'asleep': True, 'recommend': next((o['how'] for o in offers if o['recommended']), None),
            'question': 'This chat is asleep. Do you want to start it?', 'why': why, 'offers': offers}, 200


def asleep_get(p):
    if p.startswith('/api/job/'):
        if 'fail' in ASLEEP:
            return {'ok': True, 'state': 'error', 'error': 'Claude Code on Studio is signed out. Sign in there, then try again.'}
        return {'ok': True, 'state': 'running', 'step': 'Starting it on its computer'}
    items = [{'k': k, 'text': t} for k, t in ASLEEP_SAID]
    return {'ok': True, 'items': items, 'start': 0, 'end': len(items), 'more': False, 'reset': True, 'agent': 'claude',
            'working': False}


def agy_decorate(d):
    now = time.time()
    for m in d['machines']:
        if AGY and PREFS.get('antigravity'):
            m['antigravity'] = AGY_ON.get(m['name'])
            if m['name'] == 'tower' and os.environ.get('SB_FIXTURE_AGY_MODELS') == 'windows':
                m['antigravity'] = AGY_ON['studio']
                m['features'] = [f for f in m['features'] if f != 'agy_model']
        if m['name'] in OC_ON and OC_MODE != 'off':
            m['features'] = list(m.get('features') or []) + ['opencode', 'opencode_model']
            m['opencode_answers'] = m['name'] == 'studio'
            if PREFS.get('opencode'):
                m['opencode'] = fleet_mod.acp_view(fleet_mod.clean_acp(OC_ON[m['name']], 'opencode'), m.get('os'), 'opencode')
        if m['name'] in COP_ON and COP_MODE != 'off':
            m['features'] = list(m.get('features') or []) + ['copilot', 'copilot_model']
            m['copilot_answers'] = m['name'] == 'studio'
            if PREFS.get('copilot'):
                m['copilot'] = fleet_mod.acp_view(fleet_mod.clean_acp(COP_ON[m['name']], 'copilot'), m.get('os'), 'copilot')
        if m['name'] == 'studio':
            for i, (sid, (title, status, ctx)) in enumerate(AGY_CHATS.items()):
                oc, cop = sid in OC_CHATS, sid == 'p1'
                if not (OC_MODE if oc else COP_MODE if cop else AGY):
                    continue
                where = 'garden' if oc or cop else 'photos'
                m['sessions'].append({
                    'sid': sid, 'title': title, 'cwd': f'/Users/you/code/{where}', 'folder': where, 'mtime': now - 60 * i, 'active': now - 60 * i,
                    'ctx': ctx, 'limit': 200_000 if oc or cop else 1_000_000, 'model': OC_MODELS[0]['id'] if oc else None, 'kind': 'background', 'status': status,
                    'agent': acp_name(sid), 'account': acp_name(sid), 'url': None,
                    'needs': ('Run python3 sort_seeds.py?' if oc else 'Run python3 check_links.py?' if cop else 'Run python3 -m unittest tests.test_export?') if status == 'waiting' else None})
                if HANDOVER and sid == 'a3':
                    m['sessions'][-1].update(model='gemini-4-neon', flags={'model': 'gemini-4-neon', 'effort': 'medium'})


def agy_get(p):
    sid = p.rsplit('/', 1)[-1]
    if p.startswith('/api/asks/'):
        if sid not in AGY_CHATS:
            return {'ok': True, 'asks': []}
        return {'ok': True, 'asks': [oc_ask() if sid in OC_CHATS else cop_ask() if sid == 'p1' else AGY_ASK] if AGY_CHATS[sid][1] == 'waiting' else []}
    if sid not in AGY_SAID:
        return said_slice()
    items = AGY_SAID[sid]
    return {'ok': True, 'items': items, 'start': 0, 'end': len(items), 'more': False, 'reset': True, 'agent': acp_name(sid),
            'working': AGY_CHATS[sid][1] == 'busy'}


def agy_post(p, body):
    sid = body.get('sid')
    if p == '/api/message':
        if body['id'] not in AGY_IDS:  # the same id again is the same message
            AGY_IDS.add(body['id'])
            AGY_SAID[sid].append({'k': 'user', 'text': body['text']})
            AGY_SAID[sid].append({'k': 'text', 'text': 'All right. I will look at that next.'})
        job = f'm{len(AGY_JOBS)}'
        AGY_JOBS[job] = {'ok': True, 'state': 'done'}
        return {'ok': True, 'job': job}
    if p == '/api/new':
        oc, cop, folder = body['agent'] == 'opencode', body['agent'] == 'copilot', body.get('folder') or ''
        if (oc or cop) and folder and not body.get('trust'):  # (one in the Claude folder brings settings of its own)
            return {'ok': False, 'error': f'{sb.acp_who(body["agent"]).name} has not worked in {folder} yet. {sb.COP_RUNS if cop else sb.OC_RUNS}', 'need': 'trust',
                    'folder_shown': folder, 'declined': False, **({'own': 'changed' if folder.startswith('~') else 'new'} if not folder.startswith(('~/D', '/')) else {})}
        AGY_JOBS['n1'] = {'ok': True, 'state': 'done', 'sid': 'o2' if oc else 'p1' if cop else 'a3', 'machine': 'studio'}
        if OC_MODE == 'refuse' and oc:
            AGY_JOBS['n1'] = {'ok': True, 'state': 'error', 'error': sb.OC_PROJECT}
        return {'ok': True, 'job': 'n1'}
    title, _, ctx = AGY_CHATS[sid]
    AGY_CHATS[sid] = (title, 'busy' if p == '/api/answer' and body.get('choice') == 'allow' else 'idle', ctx)
    return {'ok': True}


class H(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass

    def _json(self, data, code=200):
        raw = json.dumps(data).encode()
        self.send_response(code)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(raw)))
        # Each answer ends its connection (HTTP/1.0), and says so: a client that kept it for the next request would
        # lose a POST sent right after a GET.
        self.send_header('Connection', 'close')
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        u = urlsplit(self.path)
        p, q = u.path, parse_qs(u.query)
        if AWAY and p in ('/api/sessions', '/api/summary'):
            d = away_board(shifted())
            return self._json(d if p == '/api/sessions' else d['summary'])
        if NODE_MODE and p == '/roster':
            return self._json(node_roster())
        if AWAY and p.startswith('/api/'):
            return self._json({'ok': False, 'kind': 'home_away', 'error': HOME_AWAY}, 503)
        if p == '/api/sessions':
            d = shifted()
            GROUPS.decorate(d)
            acct_decorate(d)
            if ACP:
                agy_decorate(d)
            setup_decorate(d)
            todo_decorate(d)
            projects_decorate(d)
            master_decorate(d)
            activity_decorate(d)
            offline_decorate(d)
            d['summary']['note'] = notes.pick(d['machines'], d['summary'], d['now'])
            if ASLEEP:
                asleep_decorate(d)
            return self._json(d)
        if p.startswith('/api/todo/'):
            parts = p.split('/')
            return self._json(todo_get(parts[3] if len(parts) > 3 else 'studio', parts[4] if len(parts) > 4 else ''))
        if p.startswith('/api/master/'):
            return self._json(master_get(p.split('/')[3]))
        if p == '/api/projects':
            d = shifted()
            projects_decorate(d)
            return self._json({'ok': True, 'projects': d['projects']})
        if p == '/api/prep':
            return self._json(prep_plan((q.get('machine') or ['studio'])[0], (q.get('folder') or ['switchboard'])[0]))
        if p == '/api/activity':
            d = shifted()
            activity_decorate(d)
            return self._json(dict(d['activity'], ok=True))
        if p == '/api/shared_files':
            return self._json(shared_files_get())
        if p == '/api/dispatch':
            return self._json(dispatch_list(shifted()))
        if p.startswith('/api/schedules/'):
            sid = p.split('/')[3]
            d = shifted()
            sc = next((x for x in default_schedules(d) if x['id'] == sid), default_schedules(d)[0])
            return self._json({'ok': True, 'schedule': sc})
        if p == '/api/limit-switch':
            return self._json(limit_switch_get((q.get('machine') or ['studio'])[0], (q.get('sid') or [''])[0]))
        if ASLEEP and (p == '/api/job/server/s-asleep' or p.startswith('/api/transcript/') and p.endswith(ASLEEP_SID)):
            return self._json(asleep_get(p))
        if REQUESTS and p.startswith('/api/asks/'):
            rec = request_chats(copy.deepcopy(FIX)).get(p.rsplit('/', 1)[-1])
            return self._json({'ok': True, 'asks': [rec] if rec else [], 'can': bool(rec), 'why': None, 'says': None, 'past': []})
        if ACP and p.startswith(('/api/transcript/', '/api/asks/')):
            return self._json(agy_get(p))
        if ACP and p.startswith('/api/job/'):
            return self._json(AGY_JOBS.get(p.rsplit('/', 1)[-1]) or {'ok': True, 'state': 'done'})
        if CHANGES and p.startswith(('/api/changes/', '/api/pr/')):
            return self._json(CHANGES.get(p, q))
        if SEARCH and p == '/api/search':
            return self._json(search_said(q))
        if SEARCH and p.startswith('/api/transcript/'):
            return self._json(said_slice())
        if p == '/api/accounts':
            return self._json(accounts_view())
        if p == '/api/usage' and (q.get('account') or [''])[0] not in ('', 'default'):
            a = (q.get('account') or [''])[0]
            u = usage()
            row = next((r for r in acct_rows('studio') if r['id'] == a), None)
            if not row:
                return self._json({'ok': False, 'error': 'No such account'}, 404)
            lim = row.get('limits') or {}
            u['week'] = {'pct': lim.get('seven_day'), 'reset': lim.get('seven_day_reset'), 'pace': None}
            u['days'] = [dict(x, used=round((x['used'] or 0) * (1.4 if a == 'work' else 0.6), 1)) for x in u['days']]
            u['account_id'] = a
            u['account'] = None
            return self._json(u)
        if p == '/api/budget' and (q.get('account') or [''])[0] == 'silk':
            return self._json({'ok': True, 'settings': {'daily': None, 'five_hour': None, 'hard': {'on': False, 'daily': None},
                                                        'lifted_until': None},
                               'status': {'known': True, 'metered': True, 'blocking': False, 'over_budget': False,
                                          'summary': 'This account pays by credit on its API, so it has no plan limits '
                                                     'to budget. Its balance is on its usage page.'}})
        if p == '/api/budget' and (q.get('account') or [''])[0] not in ('', 'default'):
            return self._json({'ok': True, 'settings': {'daily': 12.0, 'five_hour': None, 'hard': {'on': True, 'daily': 20.0},
                                                        'lifted_until': None},
                               'status': {'known': True, 'today': 9.0, 'daily': 12.0}})
        if p == '/api/groups':
            return self._json({'ok': True, 'groups': GROUPS.all()})
        if p == '/api/usage':
            return self._json(usage())
        if p == '/api/budget' and BUDGET_MODE:
            return self._json(dict(budget(), ok=True, events=[]))
        if p == '/api/library' and LIB_MODE:
            return self._json(library())
        if p == '/api/summary':
            return self._json(shifted()['summary'])
        if p == '/api/models':
            acct = (q.get('account') or [''])[0]
            if OC_MODE and (q.get('agent') or [''])[0] == 'opencode':
                return self._json(models_mod.acp_view([{'opencode': OC_ON['studio']}], 'opencode'))
            if COP_MODE and (q.get('agent') or [''])[0] == 'copilot':
                return self._json(models_mod.acp_view([{'copilot': COP_ON['studio']}], 'copilot'))
            if HANDOVER and (q.get('agent') or [''])[0] == 'antigravity':
                if os.environ.get('SB_FIXTURE_AGY_MODELS') == 'fail':
                    return self._json({'ok': False, 'error': 'No answer'}, 502)
                return self._json(with_about(copy.deepcopy(AGY_NOW)))
            if acct in ('codex', 'codex-2', 'codex-api') or (q.get('agent') or [''])[0] == 'codex':
                return self._json(with_about(copy.deepcopy(CODEX_NOW if HANDOVER else CODEX_MODELS)))
            ms = [dict(m, models={'aliases': ['fable', 'opus', 'sonnet'], 'allowed': None, 'catalog': CATALOG})
                  for m in shifted().get('machines') or []]
            return self._json(with_about(with_efforts(models_mod.view(ms))))
        if p == '/api/prefs':
            return self._json(prefs_view())
        if PLACES and p.startswith('/api/places/'):
            return self._json(places_view(p.split('/')[3]))
        if PLACES and p.startswith('/api/folder_check/'):
            f = (q.get('folder') or [''])[0]
            return self._json({'ok': True, 'folder': f, 'shown': shown_of(f), 'trust': trust_of(f)})
        if PLACES and p.startswith('/api/files/'):
            r = files_view(p.split('/')[3], (q.get('folder') or [''])[0], (q.get('name') or [None])[0])
            if isinstance(r, tuple):
                return self._json({'ok': False, 'error': r[1]}, r[0])
            return self._json(r)
        if p == '/api/machines':
            return self._json(machines())
        if p.startswith('/api/machines/'):
            name, what = p.split('/')[3:5]
            m = next((x for x in FIX['machines'] if x['name'] == name), None)
            if m is None:
                return self._json({'ok': False, 'error': 'unknown machine'}, 400)
            if what == 'caps':
                return self._json(caps_view(m))
            if what == 'mcp':
                return self._json({'ok': True, 'servers': MCP if m.get('os') == 'mac' else MCP[:2], 'root': m.get('root'),
                                   'agents': NAMED_AGENTS, 'styles': NAMED_STYLES})
            return self._json(root_dirs((q.get('path') or [''])[0]))
        if p == '/api/flags':
            return self._json(flags_view((q.get('machine') or [''])[0], (q.get('sid') or [''])[0]))
        if p == '/api/browse':
            return self._json(browse(q))
        if p.startswith('/api/handoff/'):
            return self._json({'ok': True, 'text': '# Handoff: Parser\n\n## Goal\nA recursive-descent parser for the course project.\n\n'
                               '## Standing instructions from the user\n- "Keep the grammar in one file."\n- "Never change the tests."'})
        if p.startswith('/api/summary/'):
            return self._json({'ok': True, 'first': {'text': 'Look at how this works and tell me what to change first.', 'ts': time.time() - 9000},
                               'recent': [{'text': 'Make the header calmer, and line it up with the footer.', 'ts': time.time() - 4000}],
                               'answer': 'Done. The header and the footer now share one grid and baseline.'})
        if p.startswith('/api/files/'):
            folder = (q.get('folder') or [''])[0]
            if q.get('name'):
                return self._json({'ok': True, 'root': '/Users/you/Claude', 'folder': folder, 'dirs': [], 'files': [], 'file': {
                    'name': q['name'][0], 'size': 2048, 'mtime': time.time() - 600, 'text': '# Notes\n\nThe header and the footer share one grid.\n',
                    'binary': False, 'secret': False, 'cut': False}})
            dirs = [] if folder else [{'folder': 'switchboard', 'name': 'switchboard'}, {'folder': 'notes', 'name': 'notes'}]
            files = [{'name': 'README.md', 'size': 4096, 'mtime': time.time() - 3600, 'open': True},
                     {'name': 'plan.md', 'size': 2048, 'mtime': time.time() - 600, 'open': True},
                     {'name': '.env', 'size': 120, 'mtime': time.time() - 86400, 'open': False}]
            return self._json({'ok': True, 'root': '/Users/you/Claude', 'folder': folder, 'dirs': dirs, 'files': files, 'more': False})
        if p == '/api/version':
            return self._json(dict(VERSION, ok=True))
        if p == '/api/server' and SERVER_MODE != 'old':
            return self._json(server_info())
        if p == '/api/server/logs' and SERVER_MODE != 'old':
            return self._json({'ok': True, 'text': SERVER_LOG})
        if p.startswith('/api/folders/'):
            return self._json({'ok': True, 'root': '~/Claude', 'folders': [
                {'folder': '', 'name': 'Claude', 'kids': True}, {'folder': 'switchboard', 'name': 'switchboard', 'kids': True},
                {'folder': 'notes', 'name': 'notes', 'kids': False}]})
        if p == '/api/stream':
            self.send_response(404)
            self.end_headers()
            return
        if KEYS_MODE and p == '/api/keys/readiness':
            return self._json(keys_readiness())
        if KEYS_MODE and p == '/api/keys/devices':
            return self._json(keys_devices())
        if NODE_MODE and p == '/status':
            st = node_status()
            if st is None:
                return self._json({'ok': False, 'error': 'Keys are off on this computer.', 'kind': 'off'}, 503)
            return self._json(st)
        if NODE_MODE and p == '/devices':
            return self._json(keys_devices())
        return self._json({'ok': False, 'error': 'not in the fixture'}, 404)

    def do_POST(self):
        n = int(self.headers.get('Content-Length') or 0)
        try:
            body = json.loads(self.rfile.read(n) or b'{}')
        except ValueError:
            body = {}
        p = urlsplit(self.path).path
        if p == '/api/answer' and REQUESTS:
            if REQUESTS in ('unsure', 'refused'):
                return self._json({'ok': False, 'error': 'That was already answered from iPhone. Nothing was changed.'},
                                  502 if REQUESTS == 'unsure' else 400)
            REQUESTS_DONE[body.get('id')] = body
            return self._json({'ok': True})
        if p == '/api/answer' and STARTS and str(body.get('id')).startswith('q-'):
            if START_DONE.setdefault(body['id'], body.get('answers')) != body.get('answers'):
                return self._json({'ok': False, 'error': 'This was answered already.'}, 409)
            return self._json({'ok': True})
        if ACP and (p in ('/api/message', '/api/answer', '/api/interrupt') or p == '/api/new' and body.get('agent') in ('antigravity', 'opencode', 'copilot')):
            said = agy_post(p, body)
            return self._json(said, 200 if said['ok'] else 409)
        if CHANGES and p == '/api/pr':
            return self._json(*CHANGES.post(body))
        if ASLEEP and p == '/api/wake':
            return self._json(*asleep_wake(body))
        if ASLEEP and p == '/api/action' and body.get('sid') == ASLEEP_SID:
            return self._json({'ok': True, 'job': 's-asleep', 'machine': 'server'})
        if SETUP and p == '/api/accounts' and body.get('op') in ('install', 'update'):
            return self._json(setup_post(body))
        if p == '/api/accounts':
            try:
                return self._json(accounts_post(body))
            except HttpError as e:
                return self._json({'ok': False, 'error': e.msg}, e.code)
        if p == '/api/todo':
            return self._json(todo_post(body))
        if p == '/api/todo/send':
            return self._json({'ok': True, 'state': 'next', 'job': None})
        if p.startswith('/api/master/'):
            return self._json(master_get(p.split('/')[3]))
        if p == '/api/prep':
            return self._json(prep_post(body))
        if p == '/api/activity':
            return self._json(activity_post(body))
        if p.startswith('/api/shared_files/'):
            return self._json(shared_files_post(p.split('/')[3], body))
        if p == '/api/schedules':
            return self._json(schedules_post(body))
        if p.startswith('/api/dispatch/') and p.endswith('/stop'):
            return self._json({'ok': True, 'state': 'stopped', 'stopping': False, 'note': 'Stopped.'})
        if p == '/api/limit-switch':
            res = limit_switch_post(body)
            if isinstance(res, tuple):
                return self._json(*res)
            return self._json(res)
        if LATER_MODE and p == '/api/later':
            return self._json(later_post(body))
        if p == '/api/upload':
            # Where the file lands on its machine, in that machine's own path style (a Windows one gets C:\...).
            q = parse_qs(urlsplit(self.path).query)
            machine, name = (q.get('machine') or [''])[0], (q.get('name') or ['file'])[0]
            m = next((m for m in FIX.get('machines', []) if m.get('name') == machine), {})
            path = ('C:\\Users\\you\\Claude\\uploads\\' if m.get('os') == 'windows' else '/Users/you/Claude/uploads/') + name
            return self._json({'ok': True, 'path': path})
        if p == '/api/prefs' and isinstance(body, dict):
            if 'compact_at' in body and not COMPACT_OLD:
                try:
                    options_mod.compact_check(body['compact_at'])
                except ValueError as e:  # as the server: a refused save changes nothing
                    return self._json({'ok': False, 'error': str(e)}, 400)
            for k, v in body.items():
                if k == 'compact_at':
                    if not COMPACT_OLD:
                        COMPACT.update(at=v, changed=time.time())
                elif k == 'setup_compact_window':
                    OPTIONS[k] = v is True
                    COMPACT['changed'] = time.time()
                elif k == 'appearance' and isinstance(v, dict):
                    PREFS['appearance']['theme'] = v.get('theme', PREFS['appearance']['theme'])
                    PREFS['appearance']['term'].update(v.get('term') or {})
                elif k in options_mod.KEYS:
                    OPTIONS[k] = v is True
                elif k == 'notify' and isinstance(v, dict):
                    PREFS['notify'] = dict(PREFS.get('notify') or {}, **{a: b is not False for a, b in v.items()})
                elif k == 'quiet_hours' and isinstance(v, dict):
                    PREFS[k] = dict(PREFS[k], **v)
                else:
                    PREFS[k] = v
            return self._json(dict(PREFS, ok=True))
        if p == '/api/usage/refresh':  # Refresh on the usage panel: the same report, as if just asked for
            return self._json(dict(usage(), asked=USAGE_MODE not in ('none', 'old')))
        if p == '/api/action' and body.get('verb') == 'star':
            on = body.get('on')
            return self._json({'ok': True, 'star': True if on is None else bool(on)})
        if p == '/api/budget' and BUDGET_MODE:
            try:
                return self._json(budget_post(body))
            except HttpError as e:
                return self._json({'ok': False, 'error': e.msg}, e.code)
        if p == '/api/library/update' and LIB_MODE == 'auto':
            t = next((x for x in LIB['tools'] if x['name'] == body.get('tool')), None)
            if t:
                if 'auto' in body:
                    t['auto'] = bool(body['auto'])
                if 'when' in body:
                    t['when'] = str(body.get('when') or '')[:200]
            return self._json({'ok': bool(t)})
        if p == '/api/groups':
            try:
                return self._json(GROUPS.op(body))
            except HttpError as e:
                return self._json({'ok': False, 'error': e.msg}, e.code)
        if p == '/api/machines':
            return self._json(machines_post(body))
        if PLACES and p == '/api/privacy_settings':
            return self._json({'ok': True, 'opened': True})
        if PLACES and p in ('/api/new', '/api/continue'):
            f = body.get('folder') or ''
            if outside(f) and trust_of(f) != 'yes' and not body.get('trust'):
                return self._json({'ok': False, 'error': f'Claude has not worked in {f} on this machine yet.', 'need': 'trust',
                                   'folder_shown': shown_of(f), 'declined': trust_of(f) == 'no'}, 409)
        if HANDOVER and p == '/api/handover':
            if body.get('agent') == 'opencode' and not body.get('preview') and not body.get('trust'):
                return self._json({'ok': False, 'error': sb.OC_RUNS, 'need': 'trust', 'folder_shown': 'code/site', 'own': 'new'}, 409)
            return self._json(HANDOVER_VIEW if body.get('preview') else {'ok': True, 'job': 'h1'})
        if p == '/api/flags':
            return self._json(flags_plan(body))
        if p.startswith('/api/keys/') or p == '/api/pair_device':
            if not KEYS_MODE:
                return self._json({'ok': False, 'error': 'not in the fixture'}, 404)
            if p == '/api/pair_device':
                return self._json(keys_pair())
            if p == '/api/keys/devices' and body.get('remove'):
                time.sleep(0.4)
                KEYS['removed'].add(body['remove'])
                return self._json({'ok': True})
            if p == '/api/keys/mode' and SWITCH != 'none':
                time.sleep(0.4)
                out, code = keys_set_mode(body)
                return self._json(out, code)
            return self._json({'ok': False, 'error': 'not in the fixture'}, 404)
        if NODE_MODE and p in ('/devices/block', '/devices/unblock'):
            (BLOCKED.add if p.endswith('/block') else BLOCKED.discard)(body.get('id'))
            return self._json({'ok': True})
        if AWAY and p.startswith('/api/') and p not in ('/api/refresh', '/api/event'):
            return self._json({'ok': False, 'kind': 'home_away', 'error': HOME_AWAY}, 503)
        if AWAY and p == '/api/refresh':
            return self._json(away_board(shifted()))
        if p in ('/pair/join', '/pair/new', '/devices/remove', '/relay'):
            if not NODE_MODE:
                return self._json({'ok': False, 'error': 'not in the fixture'}, 404)
            if p == '/pair/new':
                return self._json(keys_pair())
            if p == '/devices/remove':
                KEYS['removed'].add(body.get('id'))
                return self._json({'ok': True})
            if p == '/relay':
                KEYS['relay'] = str(body.get('url') or '')
                return self._json({'ok': True})
            time.sleep(1.5)
            if JOIN_SAYS in JOIN_ERRORS and not (JOIN_SAYS == 'link_no_relay' and body.get('addrs')):
                return self._json({'ok': False, 'error': JOIN_ERRORS[JOIN_SAYS], 'kind': JOIN_SAYS}, 409)
            KEYS['joined'] = True
            return self._json({'ok': True, 'home': {'id': HOME_ID, 'name': 'Studio'}, 'machine': 'laptop'})
        if p == '/api/compact':
            if body.get('confirm'):
                return self._json({'ok': True, 'job': 's-0123456789ab', 'machine': 'server'})
            cost = sb.compact_cost(2 * 18_000)
            return self._json({'ok': True, 'chats': 2, 'found': 2, 'notes': 1, 'machine': body.get('machine'), 'label': None,
                               'sid': body.get('sid'), 'cost': cost})
        return self._json({'ok': True, 'fixture': True})


if __name__ == '__main__':
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8139
    KEYS['port'] = port
    ThreadingHTTPServer(('127.0.0.1', port), H).serve_forever()
