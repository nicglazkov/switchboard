"""Scheduled chats (#165): run a chat once at a set time or repeat it (daily, weekly, custom).

Built on server/later.py so every run goes through the same exact-once queue, crash recovery and
offline-computer wait. Times are evaluated in the schedule's IANA time zone (zoneinfo) so clock
changes (DST spring-forward and fall-back) behave cleanly:
- Fall-back (ambiguous hour): runs once at the first occurrence (fold=0).
- Spring-forward (skipped wall time): runs at the first valid instant after the gap.

A schedule never runs two chats at once: if the previous run is still queued, starting, or actively
working/waiting, the new slot is skipped and recorded in history. Every run also respects the
account's usage budget hard limit.
"""
from datetime import date, datetime, time as dtime, timedelta, timezone
import json
import re
import threading
import time
import traceback
import uuid

import durable
import fleet as fleet_mod

FILE = 'schedules.json'
MAX_SCHEDULES = 100
HISTORY_MAX = 50
AHEAD = 366 * 86400
MISS_GRACE = 120  # seconds past next_at before a run counts as missed
WAIT_BUDGET = "Waiting until Switchboard can check the account's hard limit."
TIME_RE = re.compile(r'^([01]\d|2[0-3]):([0-5]\d)$')
DATE_RE = re.compile(r'^(\d{4})-(\d{2})-(\d{2})$')
DAY_NAMES = ('Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun')


def log(msg):
    print(time.strftime('%Y-%m-%d %H:%M:%S'), msg, flush=True)


def num(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool) and abs(v) < 1e12


def _get_zone(tz_name):
    """Return a ZoneInfo for tz_name, or None if invalid/unavailable."""
    if not isinstance(tz_name, str) or not tz_name.strip():
        return None
    try:
        from zoneinfo import ZoneInfo
        return ZoneInfo(tz_name.strip())
    except Exception:
        return None


def _parse_hhmm(s):
    if not isinstance(s, str):
        return None
    m = TIME_RE.fullmatch(s.strip())
    if not m:
        return None
    return int(m.group(1)), int(m.group(2))


def wall_to_ts(day, hour, minute, zone):
    """Convert local wall date + HH:MM in `zone` to a UTC epoch timestamp.

    Handles DST transitions:
    - Fall-back (ambiguous): fold=0 selects the first occurrence.
    - Spring-forward (nonexistent wall time): advances to the first valid instant after the gap.
    """
    if zone is None:
        return datetime(day.year, day.month, day.day, hour, minute).timestamp()
    naive = datetime(day.year, day.month, day.day, hour, minute)
    dt = naive.replace(tzinfo=zone, fold=0)
    utc = dt.astimezone(timezone.utc)
    back = utc.astimezone(zone)
    if (back.year, back.month, back.day, back.hour, back.minute) == (day.year, day.month, day.day, hour, minute):
        return utc.timestamp()
    # Nonexistent spring-forward time (e.g. 02:30 when 02:00 jumps to 03:00).
    # Find the earliest minute around utc whose local time is >= naive.
    base_utc = datetime(day.year, day.month, day.day, hour, minute, tzinfo=timezone.utc)
    # Use the offset from 3 hours earlier (pre-gap) as anchor, then step forward to the first valid local instant >= naive.
    pre_local = (naive - timedelta(hours=3)).replace(tzinfo=zone, fold=0)
    cur = pre_local.astimezone(timezone.utc)
    end = cur + timedelta(hours=6)
    while cur < end:
        loc = cur.astimezone(zone)
        if loc.replace(tzinfo=None) >= naive:
            return cur.timestamp()
        cur += timedelta(minutes=1)
    return utc.timestamp()


def _parse_cron_field(text, lo, hi, dow=False):
    """Parse one 5-field cron component into a sorted set of ints, or raise ValueError."""
    vals = set()
    for part in text.split(','):
        part = part.strip()
        if not part:
            raise ValueError('empty cron part')
        step = 1
        if '/' in part:
            base, step_s = part.split('/', 1)
            if not step_s.isdigit() or int(step_s) < 1:
                raise ValueError('bad cron step')
            step = int(step_s)
        else:
            base = part
        if base == '*':
            a, b = lo, hi
        elif '-' in base:
            a_s, b_s = base.split('-', 1)
            if not (a_s.isdigit() and b_s.isdigit()):
                raise ValueError('bad cron range')
            a, b = int(a_s), int(b_s)
        elif base.isdigit():
            a = b = int(base)
        else:
            raise ValueError('bad cron token')
        if dow:
            # Cron allows 0..7 where 0 and 7 both mean Sunday.
            if a < 0 or b > 7 or a > b:
                raise ValueError('bad cron weekday')
            for x in range(a, b + 1, step):
                # Convert cron weekday (0=Sun,1=Mon..6=Sat,7=Sun) to Python weekday (0=Mon..6=Sun).
                vals.add(6 if x in (0, 7) else x - 1)
        else:
            if a < lo or b > hi or a > b:
                raise ValueError('cron value out of range')
            for x in range(a, b + 1, step):
                vals.add(x)
    if not vals:
        raise ValueError('empty cron field')
    return sorted(vals)


def parse_cron(expr):
    """Validate and parse a 5-field cron expression: minute hour dom month dow."""
    if not isinstance(expr, str):
        raise ValueError('cron must be text')
    parts = expr.strip().split()
    if len(parts) != 5:
        raise ValueError('cron needs 5 fields: minute hour day month weekday')
    return {
        'min': _parse_cron_field(parts[0], 0, 59),
        'hour': _parse_cron_field(parts[1], 0, 23),
        'dom': _parse_cron_field(parts[2], 1, 31),
        'mon': _parse_cron_field(parts[3], 1, 12),
        'dow': _parse_cron_field(parts[4], 0, 7, dow=True),
        'dom_any': parts[2] == '*',
        'dow_any': parts[4] == '*',
    }


def parse_rule(spec, default_tz, now, bad):
    """Validate a schedule rule dict and return its normalized form."""
    if not isinstance(spec, dict):
        raise bad('Pick when this schedule should run.')
    kind = spec.get('kind')
    if kind not in ('once', 'daily', 'weekly', 'custom'):
        raise bad('kind is once, daily, weekly or custom')
    tz_name = (spec.get('tz') or default_tz or fleet_mod.DAY_TZ or 'UTC')
    if not isinstance(tz_name, str) or not tz_name.strip():
        raise bad('Pick a valid time zone.')
    tz_name = tz_name.strip()
    zone = _get_zone(tz_name)
    if zone is None and tz_name != 'local':
        if _get_zone('UTC') is None and not spec.get('tz'):
            tz_name = 'local'
        elif _get_zone('UTC') is None:
            raise bad("Time zone data is missing. Choose local time on the home computer.")
        else:
            raise bad(f'Unknown time zone: {tz_name}.')

    if kind == 'once':
        if num(spec.get('at')):
            at = float(spec['at'])
        elif isinstance(spec.get('date'), str) and isinstance(spec.get('time'), str):
            dm = DATE_RE.fullmatch(spec['date'].strip())
            hm = _parse_hhmm(spec['time'])
            if not dm or not hm:
                raise bad('Pick a valid date (YYYY-MM-DD) and time (HH:MM).')
            try:
                d = date(int(dm.group(1)), int(dm.group(2)), int(dm.group(3)))
            except ValueError:
                raise bad('That date does not exist.')
            try:
                at = wall_to_ts(d, hm[0], hm[1], zone)
            except (ValueError, OverflowError, OSError):
                raise bad('Pick a time within a year.')
        else:
            raise bad('Pick a date and time to run.')
        if at <= now:
            raise bad('That time has passed. Pick a later one.')
        if at > now + AHEAD:
            raise bad('Pick a time within a year.')
        out = {'kind': 'once', 'at': at, 'tz': tz_name}
        if isinstance(spec.get('date'), str) and isinstance(spec.get('time'), str):
            out['date'] = spec['date'].strip()
            out['time'] = spec['time'].strip()
        return out

    if kind == 'daily':
        hm = _parse_hhmm(spec.get('time'))
        if not hm:
            raise bad('Pick a time of day (HH:MM).')
        return {'kind': 'daily', 'time': f'{hm[0]:02d}:{hm[1]:02d}', 'tz': tz_name}

    if kind == 'weekly':
        hm = _parse_hhmm(spec.get('time'))
        if not hm:
            raise bad('Pick a time of day (HH:MM).')
        days = spec.get('days')
        if not isinstance(days, list) or not days or not all(isinstance(d, int) and not isinstance(d, bool) and 0 <= d <= 6 for d in days):
            raise bad('Pick at least one day of the week.')
        return {'kind': 'weekly', 'days': sorted(set(days)), 'time': f'{hm[0]:02d}:{hm[1]:02d}', 'tz': tz_name}

    # kind == 'custom'
    if isinstance(spec.get('cron'), str) and spec['cron'].strip():
        try:
            parse_cron(spec['cron'])
        except ValueError as e:
            raise bad(f'Bad custom schedule: {e}.')
        return {'kind': 'custom', 'cron': ' '.join(spec['cron'].strip().split()), 'tz': tz_name}

    every = spec.get('every')
    if isinstance(every, dict):
        unit = every.get('unit')
        count = every.get('count')
        if unit not in ('minutes', 'hours', 'days'):
            raise bad('every.unit is minutes, hours or days')
        if not isinstance(count, int) or isinstance(count, bool) or count < 1 or count > (365 if unit == 'days' else 1440):
            raise bad('every.count is out of range')
        if unit == 'minutes' and count < 5:
            raise bad('Custom repeat must be at least 5 minutes.')
        out = {'kind': 'custom', 'every': {'unit': unit, 'count': count}, 'tz': tz_name}
        if unit == 'days':
            hm = _parse_hhmm(spec.get('time') or '09:00')
            if not hm:
                raise bad('Pick a time of day (HH:MM).')
            out['time'] = f'{hm[0]:02d}:{hm[1]:02d}'
            anchor = spec.get('anchor')
            if isinstance(anchor, str) and DATE_RE.fullmatch(anchor.strip()):
                y, mo, da = (int(x) for x in anchor.strip().split('-'))
                try:
                    start = date(y, mo, da)
                    wall_to_ts(start, hm[0], hm[1], zone)
                    out['anchor'] = start.isoformat()
                except (ValueError, OverflowError, OSError):
                    raise bad('Pick a valid start date (YYYY-MM-DD).')
            else:
                out['anchor'] = datetime.fromtimestamp(now, zone).date().isoformat()
        else:
            out['anchor_ts'] = float(spec['anchor_ts']) if num(spec.get('anchor_ts')) else float(now)
        return out

    times = spec.get('times')
    if isinstance(times, list) and times:
        parsed = []
        for t in times:
            hm = _parse_hhmm(t)
            if not hm:
                raise bad('Each custom time must be HH:MM.')
            parsed.append(f'{hm[0]:02d}:{hm[1]:02d}')
        if len(set(parsed)) > 24:
            raise bad('Use at most 24 times per day.')
        days = spec.get('days')
        if days is not None:
            if not isinstance(days, list) or not days or not all(isinstance(d, int) and not isinstance(d, bool) and 0 <= d <= 6 for d in days):
                raise bad('Pick valid days of the week (0-6).')
            days = sorted(set(days))
        else:
            days = [0, 1, 2, 3, 4, 5, 6]
        return {'kind': 'custom', 'days': days, 'times': sorted(set(parsed)), 'tz': tz_name}

    raise bad('Custom schedule needs cron, every, or times.')


def next_run(rule, after_ts):
    """Earliest UTC epoch timestamp strictly > after_ts matching `rule`, or None."""
    kind = rule.get('kind')
    zone = _get_zone(rule.get('tz') or fleet_mod.DAY_TZ or 'UTC')
    if kind == 'once':
        at = rule.get('at')
        return float(at) if num(at) and at > after_ts else None

    loc = datetime.fromtimestamp(after_ts, zone) if zone else datetime.fromtimestamp(after_ts)
    start_day = loc.date()

    if kind == 'daily':
        hm = _parse_hhmm(rule.get('time'))
        if not hm:
            return None
        for offset in range(0, 4):
            ts = wall_to_ts(start_day + timedelta(days=offset), hm[0], hm[1], zone)
            if ts > after_ts:
                return ts
        return None

    if kind == 'weekly':
        hm = _parse_hhmm(rule.get('time'))
        days = set(rule.get('days') or ())
        if not hm or not days:
            return None
        for offset in range(0, 15):
            d = start_day + timedelta(days=offset)
            if d.weekday() in days:
                ts = wall_to_ts(d, hm[0], hm[1], zone)
                if ts > after_ts:
                    return ts
        return None

    if kind == 'custom':
        if rule.get('every'):
            ev = rule['every']
            unit, count = ev['unit'], ev['count']
            if unit in ('minutes', 'hours'):
                step = count * (60 if unit == 'minutes' else 3600)
                anchor = float(rule['anchor_ts']) if num(rule.get('anchor_ts')) else after_ts
                if anchor > after_ts:
                    return anchor
                n = int((after_ts - anchor) // step) + 1
                return anchor + n * step
            # unit == 'days'
            hm = _parse_hhmm(rule.get('time') or '09:00')
            if not hm:
                return None
            anchor_s = rule.get('anchor')
            dm = DATE_RE.fullmatch(anchor_s) if isinstance(anchor_s, str) else None
            anchor_day = date(int(dm.group(1)), int(dm.group(2)), int(dm.group(3))) if dm else start_day
            start_day = max(start_day, anchor_day)
            diff = (start_day - anchor_day).days
            rem = diff % count
            first = start_day if rem == 0 else start_day + timedelta(days=count - rem)
            for k in range(0, 4):
                try:
                    d = first + timedelta(days=k * count)
                    ts = wall_to_ts(d, hm[0], hm[1], zone)
                except (OverflowError, ValueError, OSError):
                    return None
                if ts > after_ts:
                    return ts
            return None

        if rule.get('times'):
            days = set(rule.get('days') or range(7))
            times = [_parse_hhmm(t) for t in rule['times']]
            times = sorted(hm for hm in times if hm)
            if not days or not times:
                return None
            for offset in range(0, 15):
                d = start_day + timedelta(days=offset)
                if d.weekday() not in days:
                    continue
                for h, m in times:
                    ts = wall_to_ts(d, h, m, zone)
                    if ts > after_ts:
                        return ts
            return None

        if rule.get('cron'):
            try:
                c = parse_cron(rule['cron'])
            except ValueError:
                return None
            # Leap days can be eight years apart across a century.
            for offset in range(8 * 366 + 1):
                d = start_day + timedelta(days=offset)
                if d.month not in c['mon']:
                    continue
                dom_ok = d.day in c['dom']
                dow_ok = d.weekday() in c['dow']
                if c['dom_any'] and c['dow_any']:
                    day_ok = True
                elif c['dom_any']:
                    day_ok = dow_ok
                elif c['dow_any']:
                    day_ok = dom_ok
                else:
                    day_ok = dom_ok or dow_ok
                if not day_ok:
                    continue
                for h in c['hour']:
                    for m in c['min']:
                        ts = wall_to_ts(d, h, m, zone)
                        if ts > after_ts:
                            return ts
            return None

    return None


def describe_rule(rule):
    """Short human-readable summary of a rule."""
    kind = rule.get('kind')
    if kind == 'once':
        return f"Once at {rule.get('date', '')} {rule.get('time', '')}".strip() if rule.get('date') else 'Once'
    if kind == 'daily':
        return f"Daily at {rule.get('time', '')}"
    if kind == 'weekly':
        days = rule.get('days') or []
        if days == [0, 1, 2, 3, 4]:
            d = 'Weekdays'
        elif days == [5, 6]:
            d = 'Weekends'
        else:
            d = ', '.join(DAY_NAMES[i] for i in days if 0 <= i < 7)
        return f"{d} at {rule.get('time', '')}"
    if kind == 'custom':
        if rule.get('every'):
            ev = rule['every']
            u = ev['unit'][:-1] if ev['count'] == 1 else ev['unit']
            base = f"Every {ev['count']} {u}"
            return f"{base} at {rule['time']}" if ev['unit'] == 'days' and rule.get('time') else base
        if rule.get('times'):
            days = rule.get('days') or []
            d = 'Daily' if len(days) == 7 else ', '.join(DAY_NAMES[i] for i in days if 0 <= i < 7)
            return f"{d} at {', '.join(rule['times'])}"
        if rule.get('cron'):
            return f"Custom ({rule['cron']})"
    return 'Scheduled'


def good(sc):
    return (isinstance(sc, dict) and isinstance(sc.get('id'), str) and isinstance(sc.get('machine'), str)
            and isinstance(sc.get('plan'), dict) and isinstance(sc['plan'].get('req'), dict)
            and isinstance(sc.get('rule'), dict) and sc['rule'].get('kind') in ('once', 'daily', 'weekly', 'custom')
            and sc.get('missed') in ('run', 'skip'))


class Schedules:
    """Persistent recurring and one-shot chat schedules, executed through Later."""

    def __init__(self, app, later, http_error):
        self.app, self.later, self.HttpError = app, later, http_error
        self.path = app.state_dir / FILE
        self.submitting = set()
        self.lock = threading.RLock()
        self.items = []
        self.mem = durable.Memory(self.path, self._take, bak=False)
        self.mem.open()

    def _take(self, d, status):
        if not self.mem.loaded:
            if not self.mem.late:
                log('schedules.json could not be opened: no schedules will run until it opens')
            self.items = []
            return
        if status == durable.BROKEN:
            log('schedules.json could not be read: kept beside it, starting empty')
        rows = d.get('schedules') if d and isinstance(d.get('schedules'), list) else []
        self.items = [sc for sc in rows if good(sc)]

    def ready(self):
        with self.lock:
            return self.mem.open()

    def need(self):
        if not self.ready():
            raise self.HttpError(503, "Schedules (schedules.json) can't be read right now. Try again in a moment.")

    def _save(self):
        for sc in self.items:
            hist = sc.get('history')
            if isinstance(hist, list) and len(hist) > HISTORY_MAX:
                sc['history'] = hist[-HISTORY_MAX:]
        self.mem.save({'schedules': self.items})

    def _change(self, fn):
        self.need()
        with self.lock:
            before = json.dumps(self.items)
            try:
                got = fn()
                self._save()
            except OSError:
                self.items = json.loads(before)
                log('could not save schedules.json: ' + traceback.format_exc(limit=1))
                raise self.HttpError(500, "Switchboard couldn't save that schedule.")
            except Exception:
                self.items = json.loads(before)
                raise
        self.app.bump()
        return got

    def _get(self, sid):
        sc = next((x for x in self.items if x['id'] == sid), None) if isinstance(sid, str) else None
        if sc is None:
            raise self.HttpError(404, "That schedule isn't there anymore.")
        return sc

    def _default_tz(self):
        return self.app.tz if hasattr(self.app, 'tz') and isinstance(self.app.tz, str) and self.app.tz else fleet_mod.DAY_TZ

    def _account_of(self, sc):
        req = (sc.get('plan') or {}).get('req') or {}
        return req.get('account') or fleet_mod.ACCOUNT_DEFAULT

    def _model_of(self, sc):
        req = (sc.get('plan') or {}).get('req') or {}
        return req.get('model') or (req.get('codex') or {}).get('model')

    def _budget_block(self, sc, now):
        """Return blocking text if the schedule's account hard limit currently blocks, else None."""
        req = (sc.get('plan') or {}).get('req') or {}
        if req.get('agent') and req.get('agent') != 'claude':
            return None  # budget hard limit is per Claude account
        try:
            budget = self.app.feat.budget_for(self._account_of(sc))
            st = budget.status(now)
            if durable.broken(budget.path) or durable.unopened(budget.path):
                return WAIT_BUDGET
            if st.get('blocking'):
                return st.get('block') or 'Blocked by your usage hard limit.'
        except Exception:
            return WAIT_BUDGET
        return None

    def _is_running(self, sc):
        """True if this schedule's last run is still queued, starting, or actively working/waiting."""
        return self._run_status(sc)[0]

    def _run_status(self, sc):
        """Whether to prevent overlap, plus an explanation if we cannot verify the previous run."""
        if sc['id'] in self.submitting:
            return True, None
        lid = sc.get('active_later')
        chat = sc.get('active_chat')
        if lid:
            with self.later.lock:
                it = next((x for x in self.later.items if x['id'] == lid), None)
                # Later can save the start just before a restart interrupts its callback.
                if it and it['state'] == 'started' and it.get('machine') and it.get('sid'):
                    chat = {'machine': it['machine'], 'sid': it['sid']}
                elif it and it['state'] in ('waiting', 'starting'):
                    return True, None
                elif not it or it['state'] not in ('failed', 'cancelled'):
                    return True, "Can't confirm the last start. Check Starts later and Chats before starting again."
        if chat is not None:
            if not isinstance(chat, dict) or not all(isinstance(chat.get(k), str) and chat[k].strip()
                                                     for k in ('machine', 'sid')):
                return True, "Can't identify the last run. Check Chats before starting again."
            st = self.app.fleet.state.get(chat['machine']) or {}
            label = self.app._label(chat['machine'])
            if not st.get('online') or st.get('agents_ok') is False or st.get('slow') or st.get('error'):
                return True, f"Can't check the last run on {label}. Check the connection to that computer."
            for s in st.get('sessions') or []:
                if isinstance(s, dict) and s.get('sid') == chat['sid']:
                    if s.get('state') == 'running' or s.get('status') in ('busy', 'waiting'):
                        return True, None
                    # A helper may report idle while the transcript still shows an open turn or question.
                    if s.get('status') == 'idle' and (s.get('state') == 'blocked' or s.get('turn_open') is True
                                                       or s.get('ask') or s.get('asks') or s.get('waiting')):
                        return True, None
                    if s.get('status') in ('idle', 'stopped', 'done', 'sleeping'):
                        return False, None
                    break
            return True, f"Can't confirm the last run ended. Check Chats on {label}. New runs will wait."
        return False, None

    def _record(self, sc, entry):
        hist = sc.setdefault('history', [])
        hist.append(entry)
        if len(hist) > HISTORY_MAX:
            del hist[:-HISTORY_MAX]

    # ---- CRUD
    def create(self, body, origin='web'):
        if not isinstance(body, dict):
            raise self.HttpError(400, 'body must be a JSON object')
        now = self.app.clock()
        bad = lambda msg: self.HttpError(400, msg)
        rule = parse_rule(body.get('rule'), self._default_tz(), now, bad)
        missed = body.get('missed') or 'skip'
        if missed not in ('run', 'skip'):
            raise bad('missed is run or skip')
        prompt = body.get('prompt')
        if not isinstance(prompt, str) or not prompt.strip():
            raise bad('Say what the chat should do. It starts without you.')
        # Validate and build the exact same launch plan that /api/new builds.
        plan_body = {k: v for k, v in body.items() if k not in ('op', 'rule', 'missed', 'enabled', 'when')}
        plan_body['when'] = {'kind': 'on'} if (body.get('machine') or 'auto') != 'auto' else {'kind': 'at', 'at': now + 3600}
        machine, plan = self.app.build_new_plan(plan_body, origin)
        nxt = next_run(rule, now)
        name = (body.get('name') or '').strip() if isinstance(body.get('name'), str) else ''
        sc = {
            'id': 'sch-' + uuid.uuid4().hex[:12],
            'name': name or (plan['req'].get('name') or ''),
            'machine': machine,
            'plan': json.loads(json.dumps(plan)),
            'rule': rule,
            'missed': missed,
            'enabled': body.get('enabled', True) is not False,
            'created': now,
            'next_at': nxt,
            'history': [],
        }

        def put():
            if len(self.items) >= MAX_SCHEDULES:
                raise self.HttpError(409, f'{MAX_SCHEDULES} schedules exist already. Delete one first.')
            self.items.append(sc)

        self._change(put)
        return {'ok': True, 'schedule': self.view(sc), 'schedules': self.all()}

    def get(self, sid):
        """Return one schedule with its full untruncated prompt (GET /api/schedules/<id>)."""
        self.need()
        with self.lock:
            return {'ok': True, 'schedule': self.view(self._get(sid), full=True)}

    def post(self, body, origin='web'):
        op = body.get('op') if isinstance(body, dict) else None
        if op == 'create':
            return self.create(body, origin=origin)
        sid = body.get('id') if isinstance(body, dict) else None
        if op == 'run':
            return self.run_now(sid)
        if op == 'update':
            self.need()
            with self.lock:
                before = json.loads(json.dumps(self._get(sid)))
            updated = json.loads(json.dumps(before))
            self._update(updated, body, origin=origin)

            def install():
                current = self._get(sid)
                if current != before:
                    raise self.HttpError(409, 'The schedule changed. Open it again before saving.')
                current.clear()
                current.update(updated)
            self._change(install)
            return {'ok': True, 'schedules': self.all()}
        fn = {
            'pause': self._pause,
            'resume': self._resume,
            'delete': self._delete,
        }.get(op)
        if fn is None:
            raise self.HttpError(400, 'op is create, update, pause, resume, run or delete')
        self._change(lambda: fn(self._get(sid), body))
        return {'ok': True, 'schedules': self.all()}

    def _update(self, sc, body, origin='web'):
        now = self.app.clock()
        bad = lambda msg: self.HttpError(400, msg)
        req = sc['plan']['req']
        cur_folder = req.get('folder') or (sc['plan'].get('auto') or {}).get('folder') or ''
        cur_agent = req.get('agent') or 'claude'
        cur_model = self._model_of(sc)
        cur_acct = req.get('account')
        plan_keys = ('machine', 'folder', 'agent', 'model', 'account')
        if any(k in body for k in plan_keys):
            new_machine = body.get('machine') if 'machine' in body else sc['machine']
            new_folder = body.get('folder') if 'folder' in body else cur_folder
            new_agent = body.get('agent') if 'agent' in body else cur_agent
            if new_agent in (None, ''):
                new_agent = 'claude'
            agent_changed = new_agent != cur_agent
            new_model = body.get('model') if 'model' in body else (None if agent_changed else cur_model)
            new_acct = body.get('account') if 'account' in body else (None if agent_changed else cur_acct)
            new_prompt = body.get('prompt') if 'prompt' in body else (req.get('prompt') or '')
            if not isinstance(new_prompt, str) or not new_prompt.strip():
                raise bad('Say what the chat should do.')
            new_name = body.get('name').strip() if isinstance(body.get('name'), str) else sc.get('name') or ''
            plan_body = {
                'machine': new_machine, 'folder': new_folder or '', 'prompt': new_prompt,
                'when': {'kind': 'on'} if (new_machine or 'auto') != 'auto' else {'kind': 'at', 'at': now + 3600},
            }
            if not agent_changed:
                for k in ('flags', 'mode', 'effort', 'chrome', 'computer'):
                    if k in req:
                        plan_body[k] = req[k]
                for k in ('tools', 'chrome_machine'):
                    if sc['plan'].get(k):
                        plan_body[k] = sc['plan'][k]
                if req.get('codex'):
                    plan_body['codex'] = {k: v for k, v in req['codex'].items() if k != 'model'}
                if (new_machine, new_folder, new_acct) == (sc['machine'], cur_folder, cur_acct) and req.get('trust'):
                    plan_body['trust'] = True
            if new_agent and new_agent != 'claude':
                plan_body['agent'] = new_agent
            if new_model:
                plan_body['model'] = new_model
            if new_acct:
                plan_body['account'] = new_acct
            if new_name:
                plan_body['name'] = new_name
            machine, plan = self.app.build_new_plan(plan_body, origin)
            sc['machine'] = machine
            sc['plan'] = json.loads(json.dumps(plan))
            if 'name' in body:
                sc['name'] = new_name
        else:
            if 'name' in body:
                if not isinstance(body['name'], str):
                    raise bad('name must be text')
                sc['name'] = body['name'].strip()
                if sc['name']:
                    sc['plan']['req']['name'] = sc['name']
                else:
                    sc['plan']['req'].pop('name', None)
            if 'prompt' in body:
                if not isinstance(body['prompt'], str) or not body['prompt'].strip():
                    raise bad('Say what the chat should do.')
                sc['plan']['req']['prompt'] = body['prompt']
        if 'missed' in body:
            if body['missed'] not in ('run', 'skip'):
                raise bad('missed is run or skip')
            sc['missed'] = body['missed']
        if 'rule' in body:
            sc['rule'] = parse_rule(body['rule'], self._default_tz(), now, bad)
            sc['next_at'] = next_run(sc['rule'], now)
            sc.pop('blocked_at', None)
        if 'enabled' in body:
            en = bool(body['enabled'])
            if en and sc['rule']['kind'] == 'once' and next_run(sc['rule'], now) is None:
                raise bad('That one-time schedule has already passed. Edit its time to run it again.')
            sc['enabled'] = en
            if sc['enabled'] and (not sc.get('next_at') or sc['next_at'] <= now):
                sc['next_at'] = next_run(sc['rule'], now)

    def _pause(self, sc, body):
        sc['enabled'] = False

    def _resume(self, sc, body):
        now = self.app.clock()
        nxt = next_run(sc['rule'], now) if sc['rule']['kind'] != 'once' or (sc.get('next_at') or 0) <= now else sc.get('next_at')
        if sc['rule']['kind'] == 'once' and nxt is None:
            raise self.HttpError(400, 'That one-time schedule has already passed. Edit its time to run it again.')
        sc['enabled'] = True
        sc['next_at'] = nxt
        sc.pop('blocked_at', None)

    def _delete(self, sc, body):
        self.items.remove(sc)

    def run_now(self, sid):
        """Manually trigger one run now, still respecting no-overlap and budget."""
        self.need()
        now = self.app.clock()
        with self.lock:
            sc = self._get(sid)
            running, reason = self._run_status(sc)
            if running:
                raise self.HttpError(409, reason or 'The previous run may still be going. Check its chat before starting another run.')
            block = self._budget_block(sc, now)
            if block:
                raise self.HttpError(409, block)
            launch = self._prepare_launch(sc, now, now, advance=False)
        self._submit_launch(launch)
        return {'ok': True, 'schedules': self.all()}

    def _prepare_launch(self, sc, now, scheduled_for, advance=True, late=False):  # caller holds lock
        before = json.loads(json.dumps(sc))
        lid = self.later.new_id()
        run_id = 'r-' + uuid.uuid4().hex[:10]
        sc['active_later'] = lid
        sc.pop('active_chat', None)
        sc.pop('blocked_at', None)
        sc['last_run'] = now
        entry = {'id': run_id, 'at': now, 'scheduled_for': scheduled_for, 'state': 'queued', 'later': lid}
        if late:
            entry['late'] = True
        self._record(sc, entry)
        if advance:
            sc['next_at'] = next_run(sc['rule'], now)
            if sc['rule']['kind'] == 'once':
                sc['enabled'] = False
        try:
            self._save()
        except OSError:
            sc.clear()
            sc.update(before)
            raise
        title = sc.get('name') or str(sc['plan']['req'].get('prompt') or '').partition('\n')[0][:60] or 'Scheduled chat'
        when = {'kind': 'on'} if sc['machine'] != 'auto' else {'kind': 'at', 'at': now}
        self.submitting.add(sc['id'])
        return (sc['id'], run_id, lid, sc['machine'], json.loads(json.dumps(sc['plan'])), title, when)

    def _submit_launch(self, launch):
        sch_id, run_id, lid, machine, plan, title, when = launch
        try:
            self.later.add('start', machine, plan, title, when, lid=lid, schedule={'id': sch_id, 'run': run_id})
        except Exception as e:
            # Later may already have committed the item before tick or view failed.
            with self.later.lock:
                accepted = next((dict(x) for x in self.later.items if x['id'] == lid), None)
            if accepted:
                if accepted['state'] not in ('waiting', 'starting'):
                    self.on_later_done(accepted)
                return
            with self.lock:
                sc = next((x for x in self.items if x['id'] == sch_id), None)
                if sc:
                    if sc.get('active_later') == lid and not getattr(e, 'maybe_delivered', False):
                        sc.pop('active_later', None)
                    for h in reversed(sc.get('history') or []):
                        if h.get('id') == run_id:
                            h.update(state='unclear' if getattr(e, 'maybe_delivered', False) else 'failed',
                                     error=str(e), over=self.app.clock())
                            break
                    try:
                        self._save()
                    except OSError:
                        pass
            raise
        finally:
            with self.lock:
                self.submitting.discard(sch_id)

    def _recover_started(self):
        """A restart can split the saves of the job, queue item and schedule. Only restore links."""
        with self.lock:
            active = {sc['active_later'] for sc in self.items if isinstance(sc.get('active_later'), str)}
        if not active:
            return
        with self.later.lock:
            ended = [dict(it) for it in self.later.items if it['id'] in active and it['state'] in ('started', 'failed', 'cancelled')]
        for it in ended:
            if it['state'] != 'started' or it.get('sid'):
                self.on_later_done(it)
                continue
            jid = it.get('job')
            if not isinstance(jid, str) or not it.get('bg_id'):
                continue
            with self.app.jobs_lock:
                job = dict(self.app.jobs.get(jid) or {})
            if (job.get('state') == 'done' and job.get('machine') == it['machine']
                    and job.get('bg_id') == it['bg_id'] and job.get('sid')):
                self.later.late_id(jid, it['machine'], it['bg_id'], job['sid'])

    # ---- tick & callbacks from Later
    def tick(self):
        """Check enabled schedules and enqueue due runs via Later."""
        if not self.ready() or not self.app.jobs_open():
            return
        launches, changed = [], False
        try:
            self._recover_started()
            notices = []
            changed = self._collect_due(self.app.clock(), launches, notices)
            for title, reason, key in notices:
                self.app.feat.activity.record('failed', title, reason, dedup=key)
        finally:
            # A later schedule can fail after we reserved an earlier one.
            for launch in launches:
                try:
                    self._submit_launch(launch)
                except Exception:
                    log('scheduled run failed to queue: ' + traceback.format_exc(limit=2))
            if changed or launches:
                self.app.bump()

    def _collect_due(self, now, launches, notices):
        changed = False
        with self.lock:
            for sc in self.items:
                if not sc.get('enabled'):
                    continue
                nxt = sc.get('next_at')
                if not num(nxt) or now < nxt:
                    continue
                # 1. Never two at once.
                running, reason = self._run_status(sc)
                if running:
                    if reason:
                        name = sc.get('name') or describe_rule(sc['rule'])
                        notices.append((f"Skipped scheduled work: {name}", reason, f"schedule:{sc['id']}:{sc.get('last_run')}"))
                    self._record(sc, {'id': 'r-' + uuid.uuid4().hex[:10], 'at': now, 'scheduled_for': nxt,
                                      'state': 'skipped', 'reason': reason or 'The previous run may still be going. Check its chat.'})
                    sc['next_at'] = next_run(sc['rule'], now)
                    if sc['rule']['kind'] == 'once':
                        sc['enabled'] = False
                    changed = True
                    continue
                # 2. Missed run handling (only when past grace window).
                is_late = now > nxt + MISS_GRACE
                if is_late and sc.get('missed') == 'skip':
                    self._record(sc, {'id': 'r-' + uuid.uuid4().hex[:10], 'at': now, 'scheduled_for': nxt,
                                      'state': 'skipped', 'reason': 'Missed while offline or stopped.'})
                    sc['next_at'] = next_run(sc['rule'], now)
                    if sc['rule']['kind'] == 'once':
                        sc['enabled'] = False
                    changed = True
                    continue
                # 3. Budget check: never launch over a hard limit.
                block = self._budget_block(sc, now)
                if block:
                    if block == WAIT_BUDGET and sc.get('missed') == 'skip':
                        continue  # retry during the ordinary grace period before counting this run as missed
                    if sc.get('blocked_at') != nxt:
                        self._record(sc, {'id': 'r-' + uuid.uuid4().hex[:10], 'at': now, 'scheduled_for': nxt,
                                          'state': 'blocked', 'reason': block})
                        sc['blocked_at'] = nxt
                        if sc.get('missed') == 'skip':
                            sc['next_at'] = next_run(sc['rule'], now)
                            if sc['rule']['kind'] == 'once':
                                sc['enabled'] = False
                        changed = True
                    continue
                # 4. Due now (or running late because missed=='run').
                try:
                    launches.append(self._prepare_launch(sc, now, nxt, advance=True, late=is_late))
                except OSError:
                    log('could not save a scheduled run')
                    break
                changed = False  # _prepare_launch already saved
            if changed:
                try:
                    self._save()
                except OSError:
                    log('could not save schedules.json: ' + traceback.format_exc(limit=1))
        return changed

    def reserve_retry(self, it):
        """Caller holds both locks. A failed queue save leaves a link to a terminal item, which is safe."""
        self.need()
        sc = next((x for x in self.items if x['id'] == it['schedule']['id']), None)
        if sc is None or sc.get('active_later') == it['id']:
            return
        running, reason = self._run_status(sc)
        if running:
            raise self.HttpError(409, reason or 'Another run of this schedule may still be going. Check its chat first.')

        def reserve():
            sc.pop('active_chat', None)
            sc['active_later'] = it['id']

        self._change(reserve)

    def on_later_done(self, it, clearing=False):
        """Called by Later when a scheduled queue item finishes (started, failed, unclear, cancelled)."""
        meta = it.get('schedule')
        if not isinstance(meta, dict):
            return
        sch_id, run_id = meta.get('id'), meta.get('run')
        now = self.app.clock()
        with self.lock:
            sc = next((x for x in self.items if x['id'] == sch_id), None)
            if not sc or (clearing and sc.get('active_later') != it.get('id')):
                return
            with self.later.lock:
                current = next((x for x in self.later.items if x['id'] == it.get('id')), None)
                if current and current['state'] != it['state']:
                    return  # an earlier attempt finished just before a retry
            if sc.get('active_later') == it.get('id'):
                if it['state'] in ('failed', 'cancelled'):
                    sc.pop('active_later', None)
                elif it['state'] == 'started' and it.get('sid') and it.get('machine'):
                    sc.pop('active_later', None)
                    sc['active_chat'] = {'machine': it['machine'], 'sid': it['sid']}
            elif (not sc.get('active_chat') and not sc.get('active_later')
                  and it['state'] == 'started' and it.get('sid')):
                latest = (sc.get('history') or [None])[-1]
                if latest and (latest.get('id') == run_id or latest.get('later') == it.get('id')):
                    sc['active_chat'] = {'machine': it['machine'], 'sid': it['sid']}
            for h in reversed(sc.get('history') or []):
                if h.get('id') == run_id or h.get('later') == it.get('id'):
                    h['state'] = it['state']
                    h['over'] = it.get('over') or now
                    if it.get('sid'):
                        h['sid'] = it['sid']
                        h['machine'] = it['machine']
                    if it.get('error'):
                        h['error'] = it['error']
                    break
            try:
                self._save()
            except OSError:
                log('could not save schedules.json after run: ' + traceback.format_exc(limit=1))

    # ---- view
    def view(self, sc, full=False):
        req = sc['plan']['req']
        prompt = str(req.get('prompt') or '')
        running, reason = self._run_status(sc)
        out = {
            'id': sc['id'],
            'name': sc.get('name') or '',
            'prompt': prompt if full else prompt[:300],
            'prompt_cut': False if full else len(prompt) > 300,
            'machine': sc['machine'],
            'label': 'Auto' if sc['machine'] == 'auto' else self.app._label(sc['machine']),
            'folder': req.get('folder') or (sc['plan'].get('auto') or {}).get('folder') or '',
            'agent': req.get('agent') or 'claude',
            'model': self._model_of(sc),
            'account': req.get('account'),
            'rule': dict(sc['rule']),
            'summary': describe_rule(sc['rule']) + (' (home computer time)' if sc['rule'].get('tz') == 'local' else ''),
            'missed': sc['missed'],
            'enabled': bool(sc.get('enabled')),
            'next_at': sc.get('next_at'),
            'last_run': sc.get('last_run'),
            'running': running,
            'history': list(reversed((sc.get('history') or [])[-15:])),
        }
        if reason:
            out['hold_reason'] = reason
        if sc.get('blocked_at') and sc.get('blocked_at') == sc.get('next_at'):
            out['blocked'] = True
        return out

    def all(self):
        with self.lock:
            return [self.view(sc) for sc in self.items]
