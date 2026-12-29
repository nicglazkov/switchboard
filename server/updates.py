"""GET /api/updates: every update that waits for a yes, in one list: the app that asks, the home server, and the helper
on each computer. Nothing here installs anything. The list is worked out from what runs each time it is asked for, so
an entry goes away by itself once that part is up to date.

An entry:
  id          "app", "app:<device>", "server" or "helper:<computer>"
  kind        "app", "server" or "helper"
  machine     the computer's name in the list, for a helper
  label       the computer, in words
  have, want  the versions; `have` is null when it isn't known
  target      what "later" is kept for: a newer version asks again
  parts       for a helper: "agent" (sb.py), "node" (switchboard-node)
  state       "ready", "running" (with `step`), "failed" (with `error`) or "off" (the computer can't be reached)
  can, why_not  whether a yes works from the app now, and if not, why
  restarts    what stops and starts again: "app", "server", "hub", "downloads", "link"
  chats       how many chats run there now. They keep going (chats_keep)
  command     for a helper: the line to run on that computer, or null when this server hands out no downloads
  needs_code  for a helper: the line also needs a code from Add a computer, because its link program is old too
  notes       the page that says what changed
  later       the person said later to this very version

Standard library only."""
import hashlib, re
from pathlib import Path

import serverctl

AGENT = Path(__file__).resolve().parents[1] / 'agent' / 'sb.py'
ID_RE = re.compile(r'app(:[A-Za-z0-9_.-]{1,64})?|server|helper:[a-z0-9_.-]{1,64}')
TARGET_RE = re.compile(r'[A-Za-z0-9.+-]{1,64}')
DEVICE_RE = re.compile(r'[A-Za-z0-9_.-]{1,64}')
LATER_MAX = 200


def agent_build(path=None):
    """The build of the helper this server hands out, as a helper says its own (sb.py's agent_version)."""
    try:
        return hashlib.sha256(Path(path or AGENT).read_bytes()).hexdigest()[:7]
    except OSError:
        return None


def older(a, b):
    """Whether version a is older than b. False when either isn't known."""
    a, b = serverctl.vkey(a), serverctl.vkey(b)
    return bool(a and b and a < b)


def app_item(latest, notes, version, build, system, device=''):
    """The app that asks, from what it says it is. It still checks the signed list itself before it offers it."""
    files = latest.get('files') if isinstance(latest.get('files'), dict) else {}
    f = files.get(system)
    want = latest.get('version')
    if not isinstance(f, dict) or not serverctl.vkey(version) or older(want, version) or not serverctl.vkey(want):
        return None
    newer = str(f.get('build') or '')
    if build.isdigit() and newer.isdigit():
        if int(newer) <= int(build):
            return None
    elif not older(version, want):
        return None
    return {'id': f'app:{device}' if device else 'app', 'kind': 'app', 'machine': None, 'label': 'This app',
            'have': version, 'want': want, 'target': f'{want}+{newer}' if newer else want, 'state': 'ready', 'can': True, 'why_not': None,
            'restarts': ['app'], 'notes': notes}


def server_item(latest, notes, have, state, why_not, host):
    """The home server: `state` is serverctl.update_state, `why_not` why it can't update itself."""
    want = latest.get('version')
    files = latest.get('files') if isinstance(latest.get('files'), dict) else {}
    if not isinstance(files.get('server'), dict) or not serverctl.vkey(want):
        return None
    if have and not older(have, want):
        return None
    out = {'id': 'server', 'kind': 'server', 'machine': None, 'label': host, 'have': have or None, 'want': want, 'target': want,
           'state': 'ready', 'can': why_not is None, 'why_not': why_not, 'restarts': ['server', 'hub', 'downloads'], 'notes': notes}
    if not serverctl.hub_installed():
        out['restarts'].remove('hub')
    if not have and why_not is None:
        out.update(can=False, why_not="This server can't tell its own version. Run the install line once on the server.")
    if state and state.get('version') == want:
        if state.get('ok') is None:
            out.update(state='running', step=state.get('step'), can=False, why_not='The update is running.')
        elif state.get('ok') is False:
            # Later on the offer must not hide a subsequent failed attempt.
            # The failure itself can still be dismissed until the next attempt.
            attempt = hashlib.sha256(str(state.get('started')).encode()).hexdigest()[:16]
            out.update(target=f'{want}+failed.{attempt}', state='failed', error=state.get('error') or "The update didn't finish.")
    return out


def helper_items(machines, nodes, version, build, notes, command=None):
    """One for each computer whose helper isn't the one this server hands out. `machines` is fleet.snapshot's list,
    `nodes` {name: the version its switchboard-node said}. A computer that hasn't answered yet isn't guessed about,
    and one that is off keeps what it last said."""
    out = []
    for m in machines:
        has, node = (m.get('versions') or {}).get('agent'), nodes.get(m['name'])
        if older(version, node):
            continue  # newer than this server: the server is what waits
        parts = (['agent'] if has and build and has != build else []) + (['node'] if older(node, version) else [])
        if not parts:
            continue
        on, line = bool(m.get('online')), command(m.get('os') or '') if command else None
        do = 'Run this update command on that computer.' if line else 'Update the helper on that computer.'
        out.append({'id': f'helper:{m["name"]}', 'kind': 'helper', 'machine': m['name'], 'label': m.get('label') or m['name'],
                    'have': node, 'want': version or None, 'target': f'{version or "0"}+{build}', 'parts': parts, 'state': 'ready' if on else 'off',
                    'can': False, 'why_not': do if on else 'This computer is offline. Update its helper when it reconnects.',
                    'restarts': ['link'] if 'node' in parts else [], 'command': line,
                    'needs_code': 'node' in parts, 'notes': notes})
    return out


def finish(items, later, running):
    """Adds the chats that run (`running`: {computer: count}) and what was put off."""
    for i in items:
        i['chats'] = running.get(i['machine'], 0) if i['kind'] == 'helper' else sum(running.values())
        i['chats_keep'] = True
        i['later'] = i['state'] != 'running' and later.get(i['id']) == i['target']
    return items


def put_off(later, body):
    """POST /api/updates/later {id, target, later?: false}: the new {id: target}. ValueError for anything else."""
    i, t, on = body.get('id'), body.get('target'), body.get('later', True)
    if not (isinstance(i, str) and ID_RE.fullmatch(i) and isinstance(t, str) and TARGET_RE.fullmatch(t) and isinstance(on, bool)):
        raise ValueError('Say which update: its id and its target.')
    out = {k: v for k, v in later.items() if k != i}
    if on:
        out[i] = t
    return dict(list(out.items())[-LATER_MAX:])
