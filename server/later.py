"""Work that starts later: the one queue behind "when that computer is on", "at a time" and "when the plan resets".

An item is a launch that was checked and written down but not sent. Its rule (`when`) says what it waits for:
{'kind': 'on'} the computer, {'kind': 'at', 'at': time}, or {'kind': 'reset', 'window': 'five'|'week', 'at': the
reset}. One whose time has come and whose computer is off waits for the computer too.

Exactly once. An item is written down as `starting`, with the id of its job, before anything is sent, and is sent
only when that write succeeded. From then on it goes back to waiting only when its computer surely never got the
launch: it could not be reached, or it says itself that it doesn't have it. Until then Auto stays with that computer
too. Each try has the same `want`, the id its computer knows the start by (agent/sb.py came_before). When nobody can tell (no answer came back, or the server stopped in between) it is
`unclear`: shown, and started again only when a person says so.

One launch at a time per computer, in the order of the list. A task a chat sent (`dispatch`) also needs a place under the limits
in subchats.py: one sent while there is none waits here. It holds up nobody who has a place.

An item with `chat` is a chat that stopped at a plan limit and carries on once that has reset (carryon.py). Its plan is made
when it starts, from what the chat is then.

States: waiting, starting, then started, failed, unclear or cancelled.
"""
import json
import os
import threading
import time
import traceback
import uuid

import carryon
import durable
import schedules as schedules_mod

FILE = 'later.json'
MAX_WAITING = 100                # of the person's own. What chats sent has limits of its own (subchats.line_full)
KEEP, KEEP_MAX = 7 * 86400, 50   # items that are over: how long they are listed, and how many
AHEAD = 366 * 86400              # the furthest a start time can be
RESET_SLACK = 60                 # the plan's numbers can trail its reset by a moment
AGAIN = 60                       # a computer that was on and could not be reached is tried again after this
LIVE = ('waiting', 'starting')
STATES = LIVE + ('started', 'failed', 'unclear', 'cancelled')
WINDOWS = {'five': '5-hour', 'week': 'weekly'}
TEXT_MAX = 300                   # characters of the first message in a list; the whole of it is in one item's answer


def log(msg):
    print(time.strftime('%Y-%m-%d %H:%M:%S'), msg, flush=True)


def num(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool) and abs(v) < 1e12


def good(it):
    """Whether a row of the file is an item: one edited by hand never stops the server from starting."""
    return (isinstance(it, dict) and isinstance(it.get('id'), str) and it.get('state') in STATES and isinstance(it.get('machine'), str)
            and isinstance(it.get('plan'), dict) and isinstance(it['plan'].get('req'), dict) and isinstance(it.get('when'), dict)
            and it['when'].get('kind') in ('on', 'at', 'reset') and (it['when']['kind'] == 'on' or num(it['when'].get('at')))
            and (it.get('chat') is None or good_chat(it)))


def good_chat(it):
    c = it['chat']
    return (isinstance(c, dict) and isinstance(c.get('sid'), str) and num(c.get('hit')) and isinstance(c.get('account'), str)
            and it['when']['kind'] == 'reset' and num(it.get('created')))


class Later:
    def __init__(self, app, http_error):
        self.app, self.HttpError = app, http_error
        self.dispatch = None  # Features hands it over: a task a chat sent follows its item
        self.path = app.state_dir / FILE
        self.lock = threading.RLock()  # never held while a computer is called or a job is submitted
        self.carry = carryon.CarryOn(app, RESET_SLACK)
        self.seen = {}  # the stop of each chat that was put here once: the setting never does it a second time, also after a cancel
        self.items, self.owed = [], set()  # owed: what was starting when the server ended, not looked at yet (recover)
        # No copy is kept beside it: a copy is a step behind, and would start again what has started since.
        self.mem = durable.Memory(self.path, self._take, bak=False)
        self.mem.open()
        self.schedules = schedules_mod.Schedules(app, self, http_error)

    def _take(self, d, status):
        if not self.mem.loaded:
            if not self.mem.late:
                log('later.json could not be opened: nothing is queued or started from it until it opens')
            self.items = []
            return
        if status == durable.BROKEN:
            log('later.json could not be read: it is kept beside it, and the queue starts over')
        rows = d.get('items') if d and isinstance(d.get('items'), list) else []
        self.items = [it for it in rows if good(it)]
        self.seen = {k: v for k, v in d['seen'].items() if num(v)} if d and isinstance(d.get('seen'), dict) else {}
        self.owed = {it['id'] for it in self.items if it['state'] == 'starting'}
        if len(self.items) < len(rows):
            log(f'later.json: {len(rows) - len(self.items)} rows could not be read and are left out')

    def ready(self):
        """Whether the queue is what its file holds (durable.Memory). Called with no lock held: the first time it is, what
        a restart interrupted is settled."""
        with self.lock:
            if not self.mem.open():
                return False
            owed = self.owed
        if owed and self.app.jobs_open():
            self.recover()
        return True

    def need(self):
        if not self.ready():
            raise self.HttpError(503, "Couldn't load scheduled work (later.json). Nothing changed. Wait a moment and try again.")

    # ---- keeping it
    def _save(self):  # caller holds lock; an OSError is the caller's: nothing starts on a write that failed
        now = self.app.clock()
        over = [it for it in self.items if it['state'] not in LIVE]
        over.sort(key=lambda it: -(it.get('over') or it.get('created') or 0))
        gone = {it['id'] for i, it in enumerate(over) if i >= KEEP_MAX or now - (it.get('over') or it.get('created') or 0) > KEEP}
        self.items = [it for it in self.items if it['id'] not in gone]
        self.seen = {k: v for k, v in self.seen.items() if now - v < carryon.SEEN_KEEP}
        self.mem.save({'items': self.items, **({'seen': self.seen} if self.seen else {})})

    def _change(self, fn):
        """Run fn under the lock and save, all or nothing."""
        self.need()
        with self.lock:
            before, seen = json.dumps(self.items), dict(self.seen)
            try:
                got = fn()
                self._save()
            except OSError as exc:
                self.items, self.seen = json.loads(before), seen
                if isinstance(exc, durable.Unsure):
                    error = self.HttpError(503, "Couldn't confirm the saved waiting list. Check storage and the list before trying again.")
                    error.maybe_delivered = True
                    raise error from exc
                log('could not save later.json: ' + traceback.format_exc(limit=1))
                raise self.HttpError(500, "Couldn't save the scheduled task. Nothing changed. Check the home computer's storage and try again.")
            except Exception:
                self.items, self.seen = json.loads(before), seen
                raise
        self.app.bump()
        return got

    def _get(self, lid):  # caller holds lock
        it = next((x for x in self.items if x['id'] == lid), None) if isinstance(lid, str) else None
        if it is None:
            raise self.HttpError(404, "This task is no longer scheduled. Check the latest task list.")
        return it

    # ---- the rule
    def parse(self, spec, machine, account=None):
        """The `when` of a request as a rule, or None to start now. HttpError 400 when it makes no sense."""
        bad = lambda msg: self.HttpError(400, msg)
        if isinstance(spec, str):
            spec = {'kind': spec}
        if spec is None or spec == {'kind': 'now'}:
            return None
        kind = spec.get('kind') if isinstance(spec, dict) else None
        now = self.app.clock()
        if kind == 'on':
            if machine == 'auto':
                raise bad('Pick the computer to wait for.')
            return {'kind': 'on'}
        if kind == 'at':
            at = spec.get('at')
            if not num(at):
                raise bad('Pick a time to start.')
            if at <= now:
                raise bad('That time has passed. Pick a later one.')
            if at > now + AHEAD:
                raise bad('Pick a time within a year.')
            return {'kind': 'at', 'at': at}
        if kind == 'reset':
            window = spec.get('window') or 'five'
            if not isinstance(window, str) or window not in WINDOWS:
                raise bad('window is five or week')
            u = self.app.fleet.usage(account=account) if account else self.app.fleet.usage()
            at = (u.get(window) or {}).get('reset')
            if not num(at) or at <= now:
                raise bad(f"The reset time for the {WINDOWS[window]} limit is unknown. Choose a specific time instead.")
            if 'at' in spec and (not num(spec['at']) or abs(spec['at'] - at - RESET_SLACK) > 0.001):
                raise self.HttpError(409, 'The reset time changed. Check the new time before scheduling.')
            pct = u[window].get('pct')
            if 'at' in spec and not (num(pct) and 0 <= pct <= 100):
                raise self.HttpError(409, 'Wait for plan usage to update, then schedule again.')
            return {'kind': 'reset', 'window': window, 'at': at + RESET_SLACK,
                    **({'before_pct': pct} if num(pct) else {})}
        raise bad('when is now, on, at or reset')

    def _online(self, name):
        if name == 'auto':
            return bool(self.app.feat.auto.candidates()[0])
        return bool((self.app.fleet.state.get(name) or {}).get('online'))

    def places(self):
        """The places taken now (subchats.Places). None when that can't be said. For a decision, dispatch.placing is held."""
        with self.lock:  # first: from here on such a task is `starting` here, in its own record, or in both
            if not self.mem.open():
                return None
            going = [it['dispatch'] for it in self.items if it['state'] == 'starting' and it.get('dispatch')]
        p = self.dispatch.subs.places()
        for did in going if p else ():
            p.take(did)
        return p

    def _once(self):
        """places(), counted when the first one asks and then the same for all of a list."""
        got = []

        def places():
            if not got:
                got.append(self.places())
            return got[0]

        # A long queue only needs one budget read per account in this pass.
        places.blocks = {}
        return places

    def dispatch_block(self, rec):
        """A free place never overrides a Claude account's hard stop. A soft budget remains a notice."""
        if rec.get('agent') not in (None, 'claude'):
            return None
        try:
            st = self.app.feat.budget_for(rec.get('account') or 'default').status(self.app.clock())
        except Exception:
            return "Waiting until Switchboard can check the account's hard limit."
        if st.get('blocking'):
            return st.get('block') or 'Waiting for your usage hard limit to clear.'
        return None

    def must_wait(self, rec):
        """Has a task that a chat sends now to wait in line? Also when there is a place and others are due before it."""
        now, places = self.app.clock(), self.places()
        if self.dispatch_block(rec) or places is None or places.full(rec['from'], rec['machine']):
            return True
        with self.lock:
            return any(it['state'] == 'waiting' and it.get('dispatch') and self._due(it, now) is None for it in self.items)

    def free_for_auto(self, from_chat, candidates):
        """Computers from `candidates` that have a free place for an immediate auto dispatch, or [] if it must wait (#872)."""
        now, places = self.app.clock(), self.places()
        if places is None:
            return []
        with self.lock:
            if any(it['state'] == 'waiting' and it.get('dispatch') and self._due(it, now) is None for it in self.items):
                return []
        free, _ = places.free_machines(from_chat, candidates)
        return free

    def assign_machine(self, jid, machine):
        """Record the concrete computer chosen for a starting auto item before launching (#872)."""
        with self.lock:
            it = next((x for x in self.items if x.get('job') == jid and x['state'] == 'starting'), None)
            if it is not None and it['machine'] != machine:
                it['machine'] = machine
                self._save()

    def _waits(self, it, now, places):
        """What an item waits for, in plain words; None when it can start. places: a function that says them."""
        why = self._due(it, now)
        if not why and it.get('chat'):
            return self.carry.waits(it, now, self.items)
        if not why and it.get('dispatch'):
            req = (it.get('plan') or {}).get('req') or {}
            if req.get('agent') in (None, 'claude'):
                account = req.get('account') or 'default'
                blocks = getattr(places, 'blocks', {})
                if account not in blocks:
                    blocks[account] = self.dispatch_block(req)
                why = blocks[account]
        if not why and it.get('schedule'):
            why = self.schedules._budget_block(it, now)
        if why or not it.get('dispatch'):
            return why
        p = places()
        if p is None:
            return "Waiting until Switchboard can read which chats are working."
        if it['machine'] == 'auto':
            acct = (it.get('plan') or {}).get('req', {}).get('account')
            cands = [x[0] if isinstance(x, (tuple, list)) else x for x in self.app.feat.auto._cands(acct)[0]]
            _, reason = p.free_machines((p.recs.get(it['dispatch']) or {}).get('from'), cands)
            return reason
        return p.full((p.recs.get(it['dispatch']) or {}).get('from'), it['machine'])

    def _due(self, it, now):
        """The same without the limits: its rule, and its computer."""
        w = it['when']
        if w['kind'] != 'on' and now < w['at']:
            return f'Waiting for the {carryon.limit_name(w)} limit to reset.' if w['kind'] == 'reset' \
                else 'Waiting for its start time.'
        if w['kind'] == 'reset' and not it.get('chat'):
            req = it['plan']['req']
            aid = req.get('account') or ('codex-default' if req.get('agent') == 'codex' else None)
            usage = self.app.fleet.usage(account=aid) if aid else self.app.fleet.usage()
            report = usage.get('account') or {}
            confirmed = False
            for key in WINDOWS:
                row = usage.get(key) or {}
                seen = row.get('seen', usage.get('updated'))
                kind = 'session' if key == 'five' else 'weekly_all'
                direct = next((r for r in report.get('limits') or [] if r.get('kind') == kind), None)
                if key == 'five' and report.get('no_session') is True:
                    direct = {'pct': 0}
                at = report.get('at')
                if direct and num(at) and at <= now and (not num(seen) or at >= seen):
                    row, seen = direct, at
                if not num(seen) or not (w['at'] - RESET_SLACK <= seen <= now and now - seen <= 600):
                    continue
                reset, pct = row.get('reset'), row.get('pct')
                closed = num(reset) and reset <= seen
                if not closed and num(pct) and pct >= 100:
                    return f'Waiting for the {WINDOWS[key]} limit to reset.'
                if key == w['window']:
                    confirmed = closed or (num(pct) and 0 <= pct < 100)
            # The grace period is for missing reports. A fresh exhausted window
            # above still applies when the computer reconnects after the deadline.
            if not confirmed and now < w['at'] + 15 * 60:
                return 'Waiting for the computer to report the reset.'
        if it.get('chat') and self._online(it['machine']) and now < (it.get('after') or 0):
            return f'{self.app._label(it["machine"])} could not be reached a moment ago. Waiting to try again.'
        if not self._online(it['machine']) or now < (it.get('after') or 0):
            return 'Waiting for a computer Auto can use.' if it['machine'] == 'auto' \
                else f'Waiting for {self.app._label(it["machine"])} to come online.'
        return None

    # ---- putting work in
    @staticmethod
    def new_id():
        return 'q-' + uuid.uuid4().hex[:12]

    def add(self, kind, machine, plan, title, when, lid=None, dispatch=None, schedule=None):
        """Keep a launch for later. Answers only once it is on disk."""
        if not str((plan.get('req') or {}).get('prompt') or '').strip():
            raise self.HttpError(400, 'Say what the chat should do. It starts without you.')
        it = {'id': lid or self.new_id(), 'kind': kind, 'machine': machine, 'plan': json.loads(json.dumps(plan)), 'title': title,
              'when': when, 'state': 'waiting', 'created': self.app.clock()}
        if dispatch:
            it['dispatch'] = dispatch
        if schedule:
            it['schedule'] = schedule

        def put():
            if not dispatch and self._full():
                raise self.HttpError(409, f'{MAX_WAITING} chats are waiting already. Cancel one first.')
            self.items.append(it)
        self._change(put)
        self.tick()
        with self.lock:
            return {'ok': True, 'queued': True, 'later': it['id'], 'item': self.view(self._get(it['id']))}

    # ---- chats that stopped at a plan limit
    def carry_on(self, body):
        """POST /api/later {op: 'continue', machine, sid}: this chat carries on by itself once its limit has reset."""
        name, sid = self.app._machine(body), body.get('sid')
        now = self.app.clock()

        def put():
            self.carry.plans = {}
            old = self._of_chat(name, sid)
            if old:
                return old
            s, _ = self.carry.row(name, sid)
            if s is None:
                raise self.HttpError(404, "Look for this chat in History.")
            w = self.carry.stop_of(name, s, now)
            if w is None:
                raise self.HttpError(409, "This chat isn't paused at a usage limit with a reset time. Choose a specific time instead.")
            if self._full():
                raise self.HttpError(409, f'{MAX_WAITING} chats are waiting already. Cancel one first.')
            return self._put_chat(name, s, w, 'you', now)
        lid = self._change(put)['id']
        self.tick()
        with self.lock:
            it = next((x for x in self.items if x['id'] == lid), None)
            return {'ok': True, 'later': lid, 'item': self.view(it) if it else None, 'items': self.all()}

    def _full(self):
        return sum(1 for x in self.items if x['state'] == 'waiting' and not x.get('dispatch')) >= MAX_WAITING

    def _of_chat(self, name, sid):  # caller holds lock
        return next((x for x in self.items if x.get('chat') and x['state'] in LIVE and x['machine'] == name and x['chat']['sid'] == sid), None)

    def _put_chat(self, name, s, w, by, now):  # caller holds lock
        it = dict(self.carry.item(name, s, w, by, self.app._title(name, s['sid'])), id=self.new_id(), state='waiting', created=now)
        self.items.append(it)
        self.seen[f'{name}/{s["sid"]}'] = w['hit']
        return it

    def _carry_all(self):
        """The setting continue_at_reset: every chat of the person's own that stopped at a plan limit, once for each stop."""
        if not self.app.prefs()['continue_at_reset']:
            return
        now, who = self.app.clock(), self.app.feat.started.resolve  # never one that Claude or another chat started
        new = []
        with self.lock:
            for name in self.app.fleet.machines:
                st = self.app.fleet.state.get(name) or {}
                for s in (st.get('sessions') or []) if st.get('online') else ():
                    if not isinstance(s, dict) or not s.get('limit_hit') or not isinstance(s.get('sid'), str):
                        continue
                    w = self.carry.stop_of(name, s, now)
                    if w and w['window'] != 'day' and w['at'] > now and self.seen.get(f'{name}/{s["sid"]}') != w['hit'] \
                            and not self._of_chat(name, s['sid']):
                        new.append((name, s, w))
        new = [x for x in new if who(f'{x[0]}/{x[1]["sid"]}', x[1], keep=False) == 'you']
        if new:
            self._change(lambda: [self._put_chat(n, s, w, 'auto', now) for n, s, w in new if not self._full()
                                  and not self._of_chat(n, s['sid']) and self.seen.get(f'{n}/{s["sid"]}') != w['hit']])

    def _settle_chats(self, now, lost):  # caller holds lock
        """Chats that went on some other way leave the queue. True when anything changed."""
        changed = False
        for it in [x for x in self.items if x.get('chat') and x['state'] == 'waiting']:
            r = self.carry.look(it, now)
            if r == 'gone':
                self.items.remove(it)
            elif isinstance(r, dict):
                it['chat'].update(r)
                it['plan']['req']['sid'] = it['chat']['sid']
                self.seen[f'{it["machine"]}/{it["chat"]["sid"]}'] = it['chat']['hit']
            elif r:
                it.update(state='failed', over=now, error=r)
                lost.append(dict(it))
            changed = changed or bool(r)
        return changed

    # ---- starting it
    def tick(self):
        """Start what is due. Runs after every poll, and right after a change."""
        if not self.ready() or not self.app.jobs_open():
            return  # it waits: what started already isn't known now
        try:
            self._carry_all()
        except Exception:  # what is in the queue already starts all the same
            log('chats at a limit could not be queued: ' + traceback.format_exc(limit=2))
        try:
            self.schedules.tick()
        except Exception:
            log('schedules tick failed: ' + traceback.format_exc(limit=2))
        with self.lock:
            if not any(it['state'] == 'waiting' for it in self.items):
                return
        now, go, lost = self.app.clock(), [], []
        with self.dispatch.placing:
            places = self._once()
            if any(it['state'] == 'waiting' and it.get('dispatch') for it in list(self.items)):
                places()  # (counted with no lock of the queue's held)
            self._pick(now, places, go, lost)
        for it in lost:
            self._tell(it)
        for it in go:
            try:
                self._tell(it)
                if it.get('chat'):
                    self._say(it)
                else:
                    self.app._submit(it['kind'], it['machine'], it['plan'], it['title'], jid=it['job'], start_id=it['want'])
            except Exception as e:
                log('a queued chat could not be started: ' + traceback.format_exc(limit=2))
                unsent = isinstance(e, self.HttpError) and e.code == 502 and not e.maybe_delivered  # its computer never heard of it
                message = str(e) if isinstance(e, self.HttpError) else 'The start was not confirmed. Check the chat list before trying again.'
                self.finished(it['job'], {'state': 'error', 'error': message, 'unsent': unsent,
                                          'unclear': not isinstance(e, self.HttpError) or e.maybe_delivered})
        if go or lost:
            self.app.bump()

    def _say(self, it):
        """The chat of an item gets its message, as if the person had sent it now."""
        chat = it['chat']
        r = self.app.message({'machine': it['machine'], 'sid': chat['sid'], 'text': it['plan']['req']['prompt'], 'when': 'idle'}, 'queue', None,
                             queue={'jid': it['job'], 'start_id': it['want'], 'still': chat['hit'] if it['when']['window'] != 'day' else None})
        if not r.get('ok') or not r.get('job'):
            raise self.HttpError(409, r.get('error') or "This chat can't accept a message right now. Open it to check whether it needs an answer.")

    def _pick(self, now, places, go, lost):
        """Write down what starts now (go) and what never will (lost)."""
        with self.lock:
            before, seen = json.dumps(self.items), dict(self.seen)
            try:
                self.carry.plans = {}
                changed = self._settle_chats(now, lost)
                taken = {it['machine'] for it in self.items if it['state'] == 'starting'}
                for it in self.items:
                    if it['state'] != 'waiting':
                        continue
                    if it['machine'] != 'auto' and it['machine'] not in self.app.fleet.machines:
                        if self.app._fleet_shut or self.app.fleet.closed:
                            continue
                        it.update(state='failed', over=now, error='Its computer was removed from Switchboard.')
                        lost.append(dict(it))
                    elif it.get('dispatch') and self.dispatch.sent.asked(it['dispatch']):  # it came back here while its stop was on the way
                        it.update(state='cancelled', over=now)
                        lost.append(dict(it))
                    elif it['machine'] not in taken and self._waits(it, now, places) is None:
                        taken.add(it['machine'])
                        if it.get('dispatch'):
                            places().take(it['dispatch'])
                        it.update(state='starting', job='s-' + uuid.uuid4().hex[:12], begun=now)
                        it.setdefault('want', os.urandom(6).hex())
                        for k in ('error', 'need', 'after', 'over'):
                            it.pop(k, None)
                        go.append(json.loads(json.dumps(it)))
                if not go and not lost and not changed:
                    return
                self._save()
            except Exception as exc:
                # Even a failure evaluating a later item must undo earlier
                # reservations. No driver has been started for them yet.
                self.items, self.seen = json.loads(before), seen
                go.clear()
                lost.clear()
                if not isinstance(exc, OSError):
                    raise
                log('could not save later.json, so nothing was started: ' + traceback.format_exc(limit=1))

    def finished(self, jid, job):
        """Its launch job ended (App._finish). True when the item went back to waiting, so nothing has failed."""
        now = self.app.clock()
        with self.lock:
            it = next((x for x in self.items if x.get('job') == jid and x['state'] == 'starting'), None)
            if it is None:
                return False
            went_on = bool(it.get('chat')) and job.get('state') != 'done' and carryon.WENT_ON in (job.get('error') or '')
            if went_on:
                self.items.remove(it)
            elif job.get('state') == 'done':
                it.update(state='started', over=now, machine=job.get('machine') or it['machine'],
                          **{k: job[k] for k in ('sid', 'url', 'name', 'bg_id') if job.get(k)})
            elif job.get('unsent'):
                if it.get('dispatch') and ((it.get('plan') or {}).get('auto') or {}).get('dispatch'):
                    it['machine'] = 'auto'  # never reached a computer: pick again among free ones next turn (#872)
                it.update(state='waiting', after=now + AGAIN)
                it.pop('job', None)
                if not job.get('start_id'):
                    it.pop('want', None)  # its computer called that id off (App._landed)
            else:
                it.update(state='unclear' if job.get('unclear') or it.get('chat') and job.get('maybe_sent') else 'failed', over=now, error=job.get('error') or 'Something went wrong.')
                if job.get('need'):
                    it['need'] = job['need']
            try:
                self._save()
            except OSError:  # on disk it is still starting: a restart asks its job, and never sends it again
                log('could not save later.json: ' + traceback.format_exc(limit=1))
            it = dict(it)
        self._tell(it)
        if it.get('schedule') and it['state'] not in LIVE:
            self.schedules.on_later_done(it)
        self.app.bump()
        # nothing has failed, unless a message of the person's own went along: the queue sends only its own again
        return (went_on or it['state'] == 'waiting') and len((job.get('plan') or {}).get('said') or ()) < 2

    def recover(self):
        """After a restart: what was starting is settled by its job, and is unclear when no job is left to ask."""
        with self.lock:
            self.mem.open()
            owed, self.owed = self.owed, set()  # (never one that started since)
            mine = [(it['id'], it.get('job')) for it in self.items if it['state'] == 'starting' and it['id'] in owed]
        for lid, jid in mine:
            with self.app.jobs_lock:
                j = dict(self.app.jobs.get(jid) or {})
            if j and j.get('state') not in ('done', 'error'):
                continue  # its launch is still followed (App._rewatch)
            self.finished(jid, j or {'state': 'error', 'unclear': True,
                                     'error': 'Switchboard restarted before it could confirm the chat started. Check the board before trying again.'})

    def late_id(self, jid, machine, bg_id, sid):
        """A Codex chat was named after its start job ended: backfill sid on its waiting item and schedule."""
        if not (isinstance(machine, str) and isinstance(sid, str) and sid):
            return
        updated = []
        with self.lock:
            if not self.mem.open():
                return
            for it in self.items:
                if it.get('state') != 'started' or it.get('sid'):
                    continue
                if (jid and it.get('job') == jid) or (bg_id and it.get('machine') == machine and it.get('bg_id') == bg_id):
                    it['sid'] = sid
                    updated.append(dict(it))
            if updated:
                try:
                    self._save()
                except OSError:
                    log('could not save later.json after late_id: ' + traceback.format_exc(limit=1))
        for it in updated:
            if it.get('schedule'):
                self.schedules.on_later_done(it)

    def _tell(self, it):
        if it.get('dispatch') and self.dispatch:
            try:
                with self.lock:  # as the item is now: a poll may have moved it on since
                    self.dispatch.queued(next((x for x in self.items if x['id'] == it['id']), it))
            except Exception:
                log('a queued task was not updated: ' + traceback.format_exc(limit=2))

    def settle(self, lid):
        """For a task no job stands for: it hears how its item ended, or that it waits again when the server ended before
        it was told. False when there is no such item."""
        with self.lock:
            it = next((x for x in self.items if x['id'] == lid), None)
            missed = it and it['state'] == 'waiting' and self.dispatch.d.get(it.get('dispatch'), {}).get('state') == 'starting'
            if it and (it['state'] not in LIVE or missed):
                self._tell(it)
            return it is not None

    # ---- what the apps see
    def view(self, it, whole=False, places=None):
        req, now = it['plan']['req'], self.app.clock()
        prompt = str(it.get('task') or req.get('prompt') or '')
        out = {'id': it['id'], 'state': it['state'], 'machine': it['machine'],
               'label': 'Auto' if it['machine'] == 'auto' else self.app._label(it['machine']), 'when': dict(it['when']),
               'name': it.get('name') or req.get('name'), 'prompt': prompt if whole else prompt[:TEXT_MAX],
               'folder': req.get('folder') or (it['plan'].get('auto') or {}).get('folder') or '',
               'agent': req.get('agent') or 'claude', 'account': req.get('account'), 'created': it['created'],
               'by': 'claude' if it['plan'].get('sent') else it['plan'].get('by') or 'you'}
        if it.get('chat'):  # a chat there already is. `by` can be "auto": the setting put it here
            out.update(chat=it['chat']['sid'], name=it['title'])
        if len(prompt) > TEXT_MAX and not whole:
            out['prompt_cut'] = True
        for k in ('error', 'need', 'sid', 'url', 'begun', 'over'):
            if it.get(k):
                out[k] = it[k]
        if it.get('dispatch'):
            out['dispatch'] = it['dispatch']
            places = places or self._once()
            taken = places()
            rec = (taken.recs.get(it['dispatch']) or {}) if taken else {}
            src = rec.get('from') or {}
            if src.get('machine') and src.get('sid'):
                threads = self.dispatch.threads
                who = self.dispatch.sent._from(src, threads.chats if threads else {})
                title = str(who.get('title') or '').strip() or 'Chat ' + str(src['sid'])[:8]
                out['sender'] = f"{title[:100]} on {who['label']}"
        if it['state'] == 'waiting':
            places = places or self._once()
            out['waiting'] = self._waits(it, now, places) or f'Next to start on {out["label"]}.'
        elif it['state'] == 'starting':
            out['waiting'] = f'Starting on {out["label"]}.'
        elif it['state'] == 'started' and it.get('sid') and it['when']['kind'] == 'reset' and not it.get('chat'):
            state = self.app.fleet.state.get(it['machine']) or {}
            if state.get('online') and any(s.get('sid') == it['sid'] and s.get('limit_hit')
                                           for s in state.get('sessions') or [] if isinstance(s, dict)):
                out['waiting'] = 'Started, but the chat reached a plan limit.'
        sent = bool(it.get('dispatch'))
        out['can'] = {'waiting': ['cancel', 'move', 'change'], 'starting': [], 'started': ['clear']}.get(it['state'], ['retry', 'clear'])
        if it.get('chat') and it['state'] == 'waiting':
            out['can'] = ['cancel', 'move']
        out['fixed'] = ['prompt', 'name'] if sent else []  # a task another chat wrote: only when it starts can be changed
        return out

    def all(self):
        """Waiting and starting in the order they start, then what is over, newest first."""
        with self.lock:
            self.carry.plans = {}
            live = [it for it in self.items if it['state'] in LIVE]
            over = sorted((it for it in self.items if it['state'] not in LIVE), key=lambda it: -(it.get('over') or 0))
            places = self._once()
            return [self.view(it, places=places) for it in live + over]

    def decorate(self, snap):
        snap['later'] = self.all()
        snap['schedules'] = self.schedules.all()
        now = self.app.clock()
        with self.lock:
            for m in snap['machines']:
                for s in m.get('sessions') or []:
                    w = self.carry.stop_of(m['name'], s, now)
                    it = self._of_chat(m['name'], s.get('sid'))
                    if not w or (w['at'] <= now and w['window'] != 'day' and not it):
                        continue
                    s['at_limit'] = {'window': w['window'], 'limit': carryon.limit_name(w),
                                     'at': self.carry.lets_go(w, s.get('account') or 'default', now), **({'later': it['id']} if it else {})}

    def waiting(self, lid):
        with self.lock:
            it = next((x for x in self.items if x['id'] == lid), None)
            return self.view(it).get('waiting') if it else None

    def get(self, lid):
        self.need()
        with self.lock:
            return {'ok': True, 'item': self.view(self._get(lid), whole=True)}

    def _check_unclear(self, lid):
        """Before retrying an unclear item whose computer tracks start_id, check whether that start already landed
        so Retry never duplicates work that already started or is still starting (#491)."""
        self.need()
        with self.lock:
            it = self._get(lid)
            if it['state'] != 'unclear':
                return None
            want, machine = it.get('want'), it.get('machine')
            if not isinstance(want, str) or not want or not machine or machine == 'auto' or machine not in self.app.fleet.machines:
                return None
            st = self.app.fleet.state.get(machine) or {}
            if 'start_id' not in (st.get('features') or ()):
                return None
        try:
            r = self.app._call(machine, {'verb': 'job', 'id': want, 'drop': True}, timeout=15)
        except self.HttpError as e:
            if e.code == 400 and str(e) == 'unknown job':
                return None
            r = None
        except OSError:
            r = None
        state = r.get('state') if isinstance(r, dict) else None
        if state not in ('queued', 'running', 'done', 'error'):
            raise self.HttpError(409, "Couldn't check the earlier start. Reconnect and check the board, or clear this task without retrying.")
        if state in ('queued', 'running'):
            raise self.HttpError(409, f'This chat is already starting on {self.app._label(machine)}. Check the board before trying again.')
        if state == 'done':
            now = self.app.clock()

            def settle():
                cur = self._get(lid)
                if cur['state'] != 'unclear' or cur.get('want') != want:
                    return None
                cur.update(state='started', over=now, machine=r.get('machine') or cur['machine'],
                           **{k: r[k] for k in ('sid', 'url', 'name', 'bg_id') if r.get(k)})
                for k in ('error', 'need'):
                    cur.pop(k, None)
                return dict(cur)

            settled = self._change(settle)
            if settled is not None:
                self._tell(settled)
                if settled.get('schedule'):
                    self.schedules.on_later_done(settled)
            return {'ok': True, 'items': self.all()}
        return None

    # ---- what people do with it
    def post(self, body):
        op, lid = body.get('op'), body.get('id')
        if op == 'continue':
            return self.carry_on(body)
        fn = {'cancel': self._cancel, 'change': self._edit, 'move': self._move, 'retry': self._retry, 'clear': self._clear}.get(op) \
            if isinstance(op, str) else None
        if fn is None:
            raise self.HttpError(400, 'op is cancel, change, move, retry, clear or continue')
        if op == 'retry':
            self.need()
            with self.lock:
                reviewed = dict(self._get(lid))
                self._retry_target(reviewed)
            checked = self._check_unclear(lid)
            if checked is not None:
                return checked
            # Schedule before queue, as in _run_status. A retry must occupy its run
            # before another tick can see the next occurrence as free.
            def retry():
                current = self._get(lid)
                if current != reviewed:
                    raise self.HttpError(409, 'This task changed. Check it before retrying.')
                return dict(fn(current, body))

            with self.schedules.lock:
                it = self._change(retry)
        else:
            it = self._change(lambda: dict(fn(self._get(lid), body)))
        if op in ('cancel', 'retry'):
            self._tell(it)
            if op == 'cancel' and it.get('schedule'):
                self.schedules.on_later_done(it)
        elif op == 'clear' and it.get('schedule') and it['state'] in ('failed', 'cancelled'):
            self.schedules.on_later_done(it, clearing=True)
        self.tick()
        return {'ok': True, 'items': self.all()}

    def _must_wait(self, it):
        if it['state'] == 'starting':
            raise self.HttpError(409, "It's already starting.")
        if it['state'] != 'waiting':
            raise self.HttpError(409, "This task is no longer waiting. Check its current status.")

    def _cancel(self, it, body):
        if it['state'] != 'cancelled':
            self._must_wait(it)
            it.update(state='cancelled', over=self.app.clock())
        return it

    def _rule(self, it, spec):
        req = it['plan']['req']
        account = req.get('account') or ('codex-default' if req.get('agent') == 'codex' else None)
        when = self.parse(spec, it['machine'], account)
        return when or ({'kind': 'on'} if it['machine'] != 'auto' else {'kind': 'at', 'at': self.app.clock()})

    def _edit(self, it, body):
        self._must_wait(it)
        if it.get('chat'):
            raise self.HttpError(400, "This chat carries on at its reset. You can cancel that, or send it a message yourself.")
        req = it['plan']['req']
        prev = body.get('previous_prompt')
        if prev is not None and not isinstance(prev, str):
            raise self.HttpError(400, 'previous_prompt must be text')
        if ('prompt' in body and prev is not None
                and req.get('prompt', '') not in (prev, body['prompt'])):
            raise self.HttpError(409, 'The first message changed elsewhere. Copy your draft and reopen the item.')
        for k in ('prompt', 'name'):
            if k not in body:
                continue
            if it.get('dispatch'):
                raise self.HttpError(400, 'Another chat wrote this task. You can change when it starts, or cancel it.')
            if not isinstance(body[k], str) or (k == 'prompt' and not body[k].strip()):
                raise self.HttpError(400, 'Say what the chat should do. It starts without you.' if k == 'prompt' else 'name must be text')
            req[k] = body[k]
            if not body[k]:
                del req[k]
        if 'when' in body:
            it['when'] = self._rule(it, body['when'])
            it.pop('after', None)
        return it

    def _move(self, it, body):
        self._must_wait(it)
        before = body.get('before')
        if before == it['id']:
            return it
        if before is not None:
            self._must_wait(self._get(before))
        self.items.remove(it)
        at = self.items.index(self._get(before)) if before is not None else len(self.items)
        self.items.insert(at, it)
        return it

    def _retry_target(self, it):
        if it['state'] not in ('failed', 'unclear', 'cancelled'):
            raise self.HttpError(409, "It's already in the queue." if it['state'] in LIVE else 'It has started.')
        name, fleet = it['machine'], self.app.fleet
        if name == 'auto':
            return
        machine = fleet.machines.get(name)
        if machine is None or (name in getattr(fleet, 'unlinked', ()) and str(machine.get('target') or '').startswith('node:')):
            if self.app._fleet_shut or fleet.closed:
                raise self.HttpError(503, "Can't read the full computer list yet. Try again in a moment.")
            raise self.HttpError(409, 'This computer is no longer connected. Reconnect it or clear the task. Clearing does not stop work that may have started.')

    def _retry(self, it, body):
        self._retry_target(it)
        if it.get('chat'):
            if self._of_chat(it['machine'], it['chat']['sid']):
                raise self.HttpError(409, 'This chat is in the queue already.')
        else:
            it['when'] = self._rule(it, body.get('when'))
        if body.get('trust') is True:  # the person said yes to the folder it was refused for
            it['plan']['req']['trust'] = True
        if it.get('schedule'):
            self.schedules.reserve_retry(it)
        it['state'] = 'waiting'
        for k in ('job', 'error', 'need', 'over', 'after', 'begun', 'want'):
            it.pop(k, None)
        self.items.remove(it)
        self.items.append(it)  # to the end: it lost its place when it ended
        return it

    def _clear(self, it, body):
        if it['state'] in LIVE:
            raise self.HttpError(409, 'Cancel it first.')
        self.items.remove(it)
        return it
