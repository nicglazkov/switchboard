"""The one status line every client shows under the plan gauges: the thing most worth knowing right now, from the
user's own sessions and usage. In order: something needs them (a chat waiting on them, warm or cold, for up to a day), a
big warm chat is about to go cold, usage is climbing much faster than usual, the week or the 5-hour window is
running out, something needs them on a computer that is offline, then plain pace. Short and calm; None when there is nothing to say.

{"kind": "need"|"cooling"|"burn"|"week"|"five"|"pace", "tone": "need"|"warm"|"warn"|"bad"|"ok", "text": "...",
 "machine": "<name>", "sid": "<session id>"}   (machine and sid only when the line is about one chat)
"""
import time

from chatnames import name_letters

GUARD_CTX = 150_000      # a chat this big re-reads a lot once its cache is cold
COOLING_SOON = 5 * 60    # say so when a big warm chat has this long left
BURN_MIN = 3.0           # points of the week in the last hour, at least,
BURN_TIMES = 3.0         # and this many times the week's hourly average, before it counts as unusual
WEEK = 7 * 86400
OLD_LIMITS = 3600        # usage numbers older than this are named as old in any advice built on them


def _left(secs):
    secs = max(0, int(secs))
    if secs < 90:
        return '1 min' if secs >= 30 else 'under a minute'
    if secs < 3600:
        return f'{round(secs / 60)} min'
    if secs < 86400:
        h = secs / 3600
        return f'{round(h)} h' if h >= 3 else f'{h:.1f} h'.replace('.0 h', ' h')
    d = round(secs / 86400)
    return '1 day' if d == 1 else f'{d} days'


def _title(s):
    t = ' '.join(str(s.get('title') or 'A chat').split())
    letters = name_letters(t)
    return t if len(letters) <= 48 else ''.join(letters[:47]).rstrip() + '…'


def _waiting(s, now=None):
    """Claude waits on the person in this chat. It does until they answer or dismiss it, or until it has waited a day
    (derive() calls it parked then). A cache gone cold changes what an answer costs, not whether one is wanted."""
    if s.get('sent') and s.get('status') != 'waiting' and not s.get('at_prompt'):
        # A task a chat sent (run_on) reports to that chat. A question in its last message is the chat's to read;
        # only a prompt it is stopped at (a permission, a question mid-turn) waits for the person.
        return False
    if 'activity' in s:  # the server's derive() (fleet.py) already decided
        return s['activity'] == 'needs'
    # Older snapshots have no derived activity. Use the same strict day
    # boundary, leaving the separate held-message rule to pick().
    active = s.get('active')
    if now is not None and type(active) in (int, float) and now - active > 86400:
        return False
    return not s.get('stalled') and (s.get('status') == 'waiting' or (s.get('state') == 'blocked' and s.get('status') not in (None, 'busy', 'stopped')))


def _week_rate(sm, now):
    """(points in the last hour, the week's average points per hour), or None when the trace cannot tell."""
    trace, week, reset = sm.get('week_trace') or [], sm.get('seven_day'), sm.get('seven_day_reset')
    if week is None or not reset or len(trace) < 2:
        return None
    since = sm.get('week_since') or 0  # the plan was reset inside the week: only what came after counts
    trace = [x for x in trace if x[0] >= since]
    hours = (now - max(reset - WEEK, since)) / 3600
    if hours < 6:  # too early in the week for an average
        return None
    ago = [p for t, p in trace if t <= now - 3600]
    if not ago:
        return None
    return float(week) - float(ago[-1]), float(week) / hours


def pick(machines, sm, now=None, held=lambda m, sid: False, sub_notify=False, counts=None):
    """machines: the snapshot's machines (sessions marked with stale, stalled); sm: the fleet summary."""
    now = time.time() if now is None else now
    every = [(m, s) for m in machines for s in m.get('sessions') or [] if not s.get('stale')]
    live = [(m, s) for m, s in every if m.get('online') is not False]
    # 1. Something needs you: Claude asked a question less than a day ago, or a message is held at the cold-chat guard.
    # The count is the apps' red number, so chats on an offline computer are in it. Sub-chats stay quiet unless
    # sub_notify ("Notify me about sub-chats too") is on. One on an offline computer leads the line only when
    # nothing that can be answered now waits, and then only before the plain pace.
    quiet_sub = lambda s: bool(s.get('started_by') == 'chat' or (s.get('parent') and s.get('started_by') != 'you'))
    need, off = [(m, s) for m, s in every if (sub_notify or not quiet_sub(s)) and (_waiting(s, now) or held(m['name'], s.get('sid')))], None
    if counts is not None:
        counts['needs_you'] = len(need)
    if need:
        # the person's own chats first: a sent task leads the line only when nothing of theirs waits
        m, s = max(need, key=lambda x: (x[0].get('online') is not False, not x[1].get('sent'), x[1].get('active') or 0))
        more = len(need) - 1
        if held(m['name'], s.get('sid')) and not _waiting(s, now):
            text = f'Review the held message in {_title(s)}.'
        elif s.get('sent'):
            text = f'A sub-chat needs you. {_title(s)} on {m.get("label") or m["name"]}.'
        else:
            of = f" (from {_title(s['parent'])})" if (s.get('parent') or {}).get('title') else ''
            text = f'{_title(s)}{of} is waiting for you on {m.get("label") or m["name"]}.'
        if m.get('online') is False:
            text += ' Its computer is offline.'
        if more:
            text += f' {more} more {"needs" if more == 1 else "need"} you too.'
        line = {'kind': 'need', 'tone': 'need', 'text': text, 'machine': m['name'], 'sid': s.get('sid')}
        if m.get('online') is not False:
            return line
        off = line
    # 2. A big chat is warm for a few more minutes: replying now is cheap, later it re-reads everything.
    cooling = []
    for m, s in live:
        if 'activity' in s:
            left = (s['cold_at'] - now) if s.get('cold_at') and s.get('activity') == 'quiet' else 0
        else:
            left = (s.get('cache_left') or 0) - max(0, now - (m.get('updated') or now))
        if 0 < left <= COOLING_SOON and (s.get('ctx') or 0) >= GUARD_CTX and s.get('status') != 'busy':
            cooling.append((left, m, s))
    if cooling:
        left, m, s = min(cooling, key=lambda x: x[0])
        k = f'{round((s.get("ctx") or 0) / 1000)}k'
        return {'kind': 'cooling', 'tone': 'warm', 'text': f'The cache for {_title(s)} expires in about {_left(left)}. '
                f'After that, the next message may need to read {k} tokens again.',
                'machine': m['name'], 'sid': s.get('sid')}
    week, five, proj = sm.get('seven_day'), sm.get('five_hour'), sm.get('week_projected')
    reset, five_reset = sm.get('seven_day_reset'), sm.get('five_hour_reset')
    # Switchboard only learns the plan's numbers when a session replies. Advice from an old number says how old.
    seen = sm.get('limits_updated')
    age = now - seen if isinstance(seen, (int, float)) and seen > 0 else None
    old = age is not None and age > OLD_LIMITS
    if week is not None and reset and reset <= now:
        return off or {'kind': 'pace', 'tone': 'ok', 'text': 'Your weekly limit has reset. Usage will update after a chat replies.'}
    aged = (lambda text: f'{text} (Updated {_left(age)} ago.)') if old else (lambda text: text)
    # 3. Usage is climbing much faster than this week's usual.
    rate = _week_rate(sm, now)
    if rate and rate[0] >= BURN_MIN and rate[0] >= BURN_TIMES * rate[1]:
        return {'kind': 'burn', 'tone': 'warn', 'text': aged(f'You used {round(rate[0])}% of your weekly allowance in the last hour. '
                f"That's about {round(rate[0] / max(rate[1], 0.1))} times your usual rate.")}
    # 4. The plan: the 5-hour window nearly full, or the week on pace to run out.
    if five is not None and five >= 80 and five_reset and five_reset > now:
        return {'kind': 'five', 'tone': 'bad' if five >= 95 else 'warn',
                'text': aged(f"You've used {round(five)}% of your five-hour allowance. It resets in {_left(five_reset - now)}.")}
    if proj is not None and proj > 100 and reset and reset > now:
        # At this pace the week is used up 100/proj of the way through it; the rest of the week is the shortfall.
        short = min((reset - max(reset - WEEK, sm.get('week_since') or 0)) * (1 - 100 / proj), reset - now)
        return {'kind': 'week', 'tone': 'bad', 'text': aged(f'At your current rate, you may reach your weekly limit {_left(short)} before it resets.')}
    if proj is not None and proj > 85:
        return {'kind': 'week', 'tone': 'warn', 'text': aged(f"At your current rate, you'll use about {proj}% of your weekly allowance.")}
    # 5. Something needs you on a computer that is offline, else plain pace, or nothing.
    if off:
        return off
    if week is None:
        return {'kind': 'pace', 'tone': 'ok', 'text': 'Usage will appear after a chat replies.'}
    if proj is not None:
        return {'kind': 'pace', 'tone': 'ok', 'text': aged(f"At your current rate, you'll use about {proj}% of your weekly allowance.")}
    if old:  # too old for a pace (fleet.PACE_OLD): say how old, and what keeps new ones away
        why = sm.get('limits_why')
        return {'kind': 'pace', 'tone': 'ok', 'text': f'Usage was last updated {_left(age)} ago.' + (f' {why}' if why else '')}
    return None
