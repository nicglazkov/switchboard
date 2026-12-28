"""Chats in the queue (later.py): a chat that stopped at a plan limit carries on by itself once the limit has reset.

A person says so for one chat ("Continue at the reset"), or turns on continue_at_reset for all of theirs. The item is one
more in the same queue, so it starts exactly once, and is unclear when nobody can tell. Before it starts, everything is
looked at again: the reset, the daily budget and the hard limit of the chat's own account, its computer, and the chat.
Once the chat went on some other way, the item goes away. Its computer checks that too, right before it starts the chat
(agent/sb.py still_at_limit): what the last poll said can be a moment old.

A chat that the hard limit stopped (budget.py) can be told the same. It waits until that limit lets go.
"""
import fleet as fleet_mod

WENT_ON = 'This chat went on in the meantime'  # = agent/sb.py
AT_ONCE, APART = 3, 300        # chats of one account that carry on within this many seconds of each other
GONE_AFTER = 86400             # a chat that isn't listed this long after its reset isn't waited for anymore
SEEN_KEEP = 40 * 86400
SAME_RESET = 600               # two stops at one limit: their resets are this close
STOP_SLACK = 60                # what a stopped chat still writes is not the person going on with it
SAY = {'day': "You were stopped by today's usage limit, which has let go. Carry on where you left off."}
SAY_RESET = 'The plan limit has reset. Carry on where you left off.'
MOVED = ('message', 'continue', 'handover', 'fresh', 'compact')  # jobs after which the person has gone on with a chat
WINDOWS = {'five': '5-hour', 'week': 'weekly', 'day': 'daily'}


def num(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool) and abs(v) < 1e12


def limit_name(w):
    return WINDOWS.get(w.get('window')) or w.get('name') or 'plan'


class CarryOn:
    """What the queue asks about a chat. Every method is called with the queue's lock held."""

    def __init__(self, app, slack):
        self.app, self.slack = app, slack
        self.plans = {}  # each account's budget, read once per look at the list (Later.all, Later._pick)

    # ---- the chat, as its computer last said
    def row(self, name, sid):
        """(its row, where a newer chat took its place). Both None when that computer doesn't list it."""
        st = self.app.fleet.state.get(name) or {}
        for s in st.get('sessions') or []:
            if isinstance(s, dict) and s.get('sid') == sid:
                return s, None
        for s in st.get('replaced') or []:
            if isinstance(s, dict) and s.get('sid') == sid:
                return None, s.get('by') if isinstance(s.get('by'), dict) else {}
        return None, None

    def plan(self, account):
        """The budget of an account now, or None when it can't be read."""
        if account not in self.plans:
            try:
                self.plans[account] = self.app.feat.budget_for(account).status(self.app.clock())
            except Exception:
                self.plans[account] = None
        return self.plans[account]

    def stop_of(self, name, s, now):
        """The limit a chat stopped at, {'window', 'name', 'at': when it can go on, 'hit': which stop it was}, or None."""
        if not isinstance(s, dict) or s.get('archived') or s.get('status') in ('busy', 'waiting') or s.get('state') == 'running':
            return None
        if s.get('kind') == 'interactive' and s.get('status') not in (None, 'stopped'):
            return None  # open in a terminal: Switchboard can't type there
        return self._plan_stop(name, s) or self._hard_stop(name, s)

    def _plan_stop(self, name, s):
        h = s.get('limit_hit')
        if not isinstance(h, dict) or not num(h.get('at')) or not num(h.get('reset')):
            return None
        skew = (self.app.fleet.state.get(name) or {}).get('skew')
        return {'window': h.get('window') if h.get('window') in ('five', 'week') else 'other',
                'name': h['name'] if isinstance(h.get('name'), str) else '', 'hit': h['at'],
                'at': h['reset'] + (skew if num(skew) else 0) + self.slack}

    def _hard_stop(self, name, s):
        if s.get('status') not in (None, 'stopped'):
            return None
        acct = s.get('account') or fleet_mod.ACCOUNT_DEFAULT
        st = self.plan(acct)
        if not st or not st.get('blocking'):
            return None
        at = self.app.feat.budget_for(acct).stopped_at(name, s.get('sid'), st['day'])
        if at is None or self._used(name, s) > at + STOP_SLACK:
            return None
        return {'window': 'day', 'name': '', 'at': at, 'hit': at}

    def _used(self, name, s):
        skew = (self.app.fleet.state.get(name) or {}).get('skew')
        return (s['last_ts'] if num(s.get('last_ts')) else 0) + (skew if num(skew) else 0)

    def lets_go(self, w, account, now):
        """When a chat can go on, for the button: the reset, or when the hard limit lets go."""
        if w['window'] != 'day':
            return w['at']
        st = self.plan(account) or {}
        return st.get('five_hour_reset') if st.get('hard_reason') == 'five_hour' else fleet_mod.end_of_day(now, st.get('tz') or fleet_mod.DAY_TZ)

    # ---- an item
    def item(self, name, s, w, by, title):
        return {'kind': 'message', 'machine': name, 'title': title,
                'chat': {'sid': s['sid'], 'hit': w['hit'], 'account': s.get('account') or fleet_mod.ACCOUNT_DEFAULT},
                'when': {'kind': 'reset', 'window': w['window'], 'at': w['at'], **({'name': w['name']} if w['name'] else {})},
                'plan': {'req': {'sid': s['sid'], 'prompt': SAY.get(w['window'], SAY_RESET), 'account': s.get('account'),
                                 'agent': s.get('agent')}, 'by': by}}

    def look(self, it, now):
        """'gone' when its chat went on some other way; a dict of what changes in the item (it runs under a new id now);
        text when it can't start for good; else None."""
        name, chat = it['machine'], it['chat']
        with self.app.jobs_lock:
            jobs = list(self.app.jobs.items())
        for k, j in jobs:
            if k == it.get('job') or j.get('state') != 'done' or not num(j.get('finished')) or j['finished'] < it['created'] \
                    or self.app._chat_of(j.get('kind'), j.get('machine'), j.get('plan')) != (name, chat['sid']):
                continue
            if j.get('kind') in MOVED:
                return 'gone'
            if j.get('kind') in ('relaunch', 'resume') and not j['plan']['req'].get('fork') and isinstance(j.get('sid'), str) \
                    and j['sid'] != chat['sid']:
                return {'sid': j['sid']}  # restarted with other settings: it still stands at the limit
        state = self.app.fleet.state.get(name) or {}
        if not state.get('online') or state.get('slow') or state.get('agents_ok') is False:
            return None
        s, by = self.row(name, chat['sid'])
        if s is None and by is not None:
            new = by.get('sid') if by.get('machine') in (None, name) else None
            t = self.row(name, new)[0] if isinstance(new, str) else None
            hit = t and self._stands(name, t, it)
            return {'sid': new, 'hit': hit} if hit else 'gone'
        if s is None:
            return "Its chat isn't on the list anymore." if now > it['when']['at'] + GONE_AFTER and now > it['created'] + GONE_AFTER else None
        hit = self._stands(name, s, it)
        if not hit:
            return 'gone'
        if (s.get('account') or fleet_mod.ACCOUNT_DEFAULT) != chat['account']:
            return 'Its chat runs on another account now.'
        return {'hit': hit} if hit != chat['hit'] else None

    def _stands(self, name, s, it):
        """The stop the chat stands at, or None. It can be a newer one at the same limit: when a command it had left running
        ends, the chat hears of it and stops there once more. While a turn runs nobody can say: it is looked at after that."""
        when, old = it['when'], it['chat']['hit']
        if when['window'] == 'day':
            return old if self._used(name, s) <= old + STOP_SLACK else None
        if s.get('status') in ('busy', 'waiting') or s.get('state') == 'running':
            return old
        w = self._plan_stop(name, s)
        return w['hit'] if w and (w['window'], w['name']) == (when['window'], when.get('name') or '') and abs(w['at'] - when['at']) <= SAME_RESET else None

    def waits(self, it, now, items):
        """What it waits for once its reset has come and its computer is on, in plain words; None when it can start."""
        name, chat = it['machine'], it['chat']
        label = self.app._label(name)
        why = self._plan_waits(chat['account'])
        if why:
            return why
        st = self.app.fleet.state.get(name) or {}
        with self.app.jobs_lock:
            jobs = list(self.app.jobs.items())
        for k, j in jobs:
            if k != it.get('job') and self.app._chat_of(j.get('kind'), j.get('machine'), j.get('plan')) == (name, chat['sid']) and \
                    (j.get('state') not in ('done', 'error') or j.get('state') == 'done' and (j.get('finished') or 0) >= (st.get('updated') or 0)):
                return 'Waiting for what this chat is doing now.'
        s, _ = self.row(name, chat['sid'])
        if s is None or st.get('slow') or st.get('agents_ok') is False:
            return f'Waiting for {label} to list this chat.'
        latest = self._plan_stop(name, s)
        if latest and latest['at'] > now:
            return 'Waiting for the updated reset time.'
        if s.get('status') == 'waiting':
            return "Waiting for your answer: this chat is asking something."
        if s.get('status') == 'busy' or s.get('state') == 'running':
            return 'Waiting for what this chat is doing now.'
        if s.get('kind') == 'interactive' and s.get('status') not in (None, 'stopped'):
            return f'Waiting because this chat is open in a terminal on {label}. Close it there.'
        near = [x for x in items if x.get('chat') and x['id'] != it['id'] and x['chat']['account'] == chat['account'] and x.get('begun')
                and (x['state'] == 'starting' or x['state'] in ('started', 'unclear') and now - x['begun'] < APART)]
        if len(near) >= AT_ONCE:
            return 'Waiting for its turn. A few chats carry on at a time.'
        return None

    def _plan_waits(self, account):
        st = self.plan(account)
        if st is None:
            return "Waiting until Switchboard can read your usage budget."
        if st.get('metered'):
            return None
        if st.get('blocking'):
            return 'Waiting because the hard limit for the 5 hours is reached. It carries on when they reset, or when you lift the limit.' \
                if st.get('hard_reason') == 'five_hour' \
                else "Waiting because today's hard limit is reached. It carries on tomorrow, or when you lift the limit."
        if (st.get('five_hour') or 0) >= 100:
            return 'Waiting for the 5-hour limit to reset.'
        if (st.get('week') or 0) >= 100:
            return 'Waiting for the weekly limit to reset.'
        if st.get('lifted'):
            return None  # the person said to go on past the budget
        if st.get('over_daily'):
            return "Waiting because today's budget is used up. It carries on tomorrow, or when you raise the budget."
        if st.get('over_five_hour'):
            return 'Waiting because your budget for the 5 hours is used up. It carries on when they reset.'
        return None
