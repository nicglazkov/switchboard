"""Putting chats to sleep and waking them (#645). A sleeping chat's process has ended and its conversation is kept.

`wait_h` says how long a finished chat stays up, from what its memory is worth on its computer and how likely it is to be
used again. What keeps a chat up whatever that says is features.Reaper.spoken_for and auto_refusal, and its own computer
has the last word. `offers` says how a sleeping chat can be woken and which way is recommended. Both are plain functions
of what they are given. `Wakes` is POST /api/wake."""
import re, threading

import fleet as fleet_mod

SID_RE = re.compile(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}')
QUIET_MIN_H = 0.25    # a chat used this recently is never put to sleep, however little memory is left
TIGHT, LOW = 0.10, 0.25  # less free memory than this share: the computer is short of it, or getting there
BIG = 0.05            # a chat that holds this share of the free memory is worth ending sooner
BACK_S = 86400        # a chat that was woken this soon after it was put to sleep is likely to be used again

SMALL, FULL = 80_000, 0.9  # tokens a chat may hold for starting it whole to stay cheap; and the share of its limit that is nearly full
QUESTION = 'This chat is asleep. Do you want to start it?'
JOBS = ('resume', 'fresh', 'relaunch', 'message', 'continue', 'compact', 'handoff')  # a chat with one of these on its way isn't started again
JUST = 60             # seconds after a start is done in which a second click is still the same click


def _n(v):
    return v if isinstance(v, (int, float)) and not isinstance(v, bool) and v >= 0 else None


def wait_h(limit_h, free_mb=None, total_mb=None, mb=None, back=False, sure=True):
    """Hours a finished chat stays up once its prompt cache is cold (before that, waking it would cost more than replying
    to it). None: never put to sleep. limit_h is the setting, and nothing waits longer than it; 0 is Never.
    free_mb, total_mb: its computer's memory. mb: the chat's own. back: it was woken within a day of being put to sleep.
    sure: False when nobody can say if something is typed in it. Such a chat, and one on a computer that doesn't say how
    much memory it has left (none at all is no answer), gets the setting."""
    if not _n(limit_h):
        return None
    free, total, mb = _n(free_mb), _n(total_mb), _n(mb)
    if not sure or not free or not total:
        return limit_h
    if free < total * TIGHT:
        return 0
    if back:
        return limit_h
    if free < total * LOW or (mb or 0) >= free * BIG:
        return min(limit_h, max(QUIET_MIN_H, limit_h / 4))
    return limit_h


def _size(n):
    return f'{round(n / 1000)}k'


def offers(agent, ctx=0, limit=None, warm=False, cost=None):
    """(ways to wake a sleeping chat, the one reason for the recommended way). cost: the row's own (agent/sb.py cost_model),
    None for a chat whose computer doesn't say. Codex can't start from a summary, and Antigravity and OpenCode start
    with a message."""
    if agent in fleet_mod.ACP:
        return [], 'It starts again when you send it a message.'
    cost = cost if isinstance(cost, dict) else {}
    part = lambda a, b: _n((cost.get(a) or {}).get(b)) if isinstance(cost.get(a), dict) else None
    ctx, limit = _n(ctx) or 0, _n(limit)
    whole = {'how': 'whole', 'label': 'Yes', 'why': 'Goes on with the whole conversation.',
             'tokens': part('resume', 'warm' if warm else 'cold')}
    if agent == 'codex' or not ctx:
        return [dict(whole, recommended=True)], 'It goes on where it left off.'
    pick = cost['pick'].get('cold') if isinstance(cost.get('pick'), dict) else None
    if limit and ctx >= limit * FULL:
        how, why = 'summary', "It's nearly full, so it would soon be shortened anyway."
    elif warm:
        how, why = 'whole', 'It was used a short while ago, so starting it whole costs little.'
    elif ctx < SMALL:
        how, why = 'whole', 'This chat is short, so it can go on as it is.'
    elif pick == 'fresh' or (pick != 'resume' and ctx >= SMALL):
        how, why = 'summary', f'This chat is long ({_size(ctx)} tokens). Starting it whole uses more of your plan.'
    else:
        how, why = 'whole', 'A summary would cost about as much, and this keeps everything.'
    out = [whole, {'how': 'summary', 'label': 'Yes, from a summary', 'why': 'Starts a new chat from a summary of this one.',
                   'tokens': part('fresh', 'total')}]
    return [dict(o, recommended=o['how'] == how) for o in out], why


class Wakes:
    def __init__(self, app, http_error):
        self.app, self.HttpError = app, http_error
        self.lock = threading.Lock()  # one start at a time is decided on: a second click finds the first one's job

    def post(self, body):
        """POST /api/wake {machine, sid}: what is offered, starting nothing. With how ("whole" or "summary") it starts the
        chat that way and answers with the job. One that is on its way, or just arrived, is the answer to a second click."""
        name, sid, how = self.app._machine(body), body.get('sid'), body.get('how')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise self.HttpError(400, 'bad session id')
        if how not in (None, 'whole', 'summary'):
            raise self.HttpError(400, 'how is "whole" or "summary"')
        if how is None:
            return self.ask(name, sid)
        with self.lock:
            now = self.ask(name, sid)
            if now.get('job'):
                return {'ok': True, 'job': now['job'], 'machine': now['job_machine']}
            if not now['asleep']:
                return {'ok': True, 'asleep': False}
            if not any(o['how'] == how for o in now['offers']):
                raise self.HttpError(409, "This chat can't be started from a summary." if now['offers'] else now['why'])
            return self.app.post('/api/action', {'machine': name, 'sid': sid, 'verb': 'resume' if how == 'whole' else 'fresh'})

    def ask(self, name, sid):
        m, s = self.app._session(name, sid, look=True)
        job = self.job(name, sid)
        if job or s.get('status') not in (None, 'stopped') and m.get('agents_ok') is not False:
            return dict({'ok': True, 'asleep': False, 'offers': []}, **({'job': job, 'job_machine': 'server'} if job else {}))
        agent, ways = s.get('agent') or 'claude', []
        if not m.get('online'):
            why = f"{self.app._label(name)} can't be reached right now. Try again when it's on."
        elif m.get('agents_ok') is False:
            why = f"{self.app._label(name)} can't tell right now if this chat is running. Try again in a minute."
        elif s.get('unsent'):
            why = "Nothing was sent in this chat yet, so there's nothing to go on with."
        else:
            live = fleet_mod.derive(s, self.app.clock(), m.get('skew') or 0.0, updated=m.get('updated'))
            ways, why = offers(agent, s.get('ctx'), s.get('limit'), live['cache'] == 'warm', s.get('cost'))
        return {'ok': True, 'asleep': True, 'question': QUESTION, 'offers': ways, 'why': why,
                'recommend': next((o['how'] for o in ways if o['recommended']), None),
                'message_wakes': bool(m.get('online')) and not s.get('unsent')}

    def job(self, name, sid):
        """The job that is starting this chat, or did a moment ago and its list doesn't show it yet. None: nothing is."""
        self.app.need_jobs()
        now, slept = self.app.clock(), self.app.fleet.stopped_at(name, sid)
        with self.app.jobs_lock:
            for jid, j in reversed(list(self.app.jobs.items())):
                if j.get('kind') not in JOBS or j.get('cancel') or self.app._chat_of(j['kind'], j.get('machine'), j.get('plan')) != (name, sid):
                    continue
                if ((j.get('plan') or {}).get('req') or {}).get('fork'):
                    continue  # a copy: this chat stays asleep
                done = _n(j.get('finished')) or 0
                if j.get('state') not in ('done', 'error') or (j['state'] == 'done' and j['kind'] != 'handoff'
                                                               and now - done < JUST and (slept or 0) <= done):
                    return jid
        return None

    def starting(self, name, sid, jid):
        """What busy() would say of a chat that another job is starting: a message waits for that, or there would be two
        copies of the chat. None when nothing is."""
        with self.app.jobs_lock:
            for other, j in self.app.jobs.items():
                if other == jid:
                    return None  # (only those from before it)
                if j.get('kind') == 'resume' and j.get('state') not in ('done', 'error') and not j.get('cancel') \
                        and not ((j.get('plan') or {}).get('req') or {}).get('fork') \
                        and self.app._chat_of('resume', j.get('machine'), j.get('plan')) == (name, sid):
                    return {'live': True, 'replying': True, 'subagents': [], 'commands': [], 'pending': [], 'lasting': [],
                            'summary': 'The chat is starting.'}
        return None
