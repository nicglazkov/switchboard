"""Activity history (#171): one quiet, synced list of what happened across all chats.

Records questions, finished work, failures, plan/budget limits, and sent tasks. Read and unread state is
kept on the server so every device sees the same state. Old entries are removed automatically after
`keep_days` days. Recording here never triggers notifications or pushes on its own.
"""
import re
import secrets
import threading

import durable

KEEP_DAYS = 14
MIN_KEEP_DAYS = 1
MAX_KEEP_DAYS = 90
KEEP_MAX = 200
SNAP_LIMIT = KEEP_MAX  # The desktop tray renders this list directly, including older unread items.
DEDUP_MAX = 300
ID_RE = re.compile(r'act-[0-9a-f]{12}')
KINDS = ('ask', 'finished', 'done', 'failed', 'limit', 'sent')
TONES = ('ok', 'info', 'bad')


def _newest_sent(items):
    """One row per chat that was sent a task, the newest. A chat that gets forty follow-ups would otherwise push
    everything else out of the list. Newest first, and rows without a chat all stay."""
    out, had = [], set()
    for it in items:
        if it.get('kind') == 'sent' and it.get('sid'):
            key = (it.get('machine'), it['sid'])
            if key in had:
                continue
            had.add(key)
        out.append(it)
    return out


def _clip(text, limit):
    s = ' '.join(str(text or '').split())
    return s[:limit]


class Activity:
    """Persistent, cross-device activity feed stored in state_dir/activity.json."""

    def __init__(self, app, http_error):
        self.app, self.HttpError = app, http_error
        self.path = app.state_dir / 'activity.json'
        self.lock = threading.Lock()
        self.items = []
        self.keep_days = KEEP_DAYS
        self.current_sent = set()
        self.seen = {}  # dedup_key -> timestamp
        self.mem = durable.Memory(self.path, self._take, bak=False)

    def _take(self, raw, _status=None):
        if not isinstance(raw, dict):
            return
        kd = raw.get('keep_days')
        if isinstance(kd, int) and not isinstance(kd, bool) and MIN_KEEP_DAYS <= kd <= MAX_KEEP_DAYS:
            self.keep_days = kd
        rows = raw.get('items')
        if isinstance(rows, list):
            clean = []
            for r in rows:
                if isinstance(r, dict) and isinstance(r.get('id'), str) and ID_RE.fullmatch(r['id']):
                    clean.append(dict(r))
            self.items = _newest_sent(clean)[:KEEP_MAX]
        seen = raw.get('seen')
        if isinstance(seen, dict):
            self.seen = {str(k): float(v) for k, v in list(seen.items())[-2 * DEDUP_MAX:]
                         if isinstance(v, (int, float)) and not isinstance(v, bool)}

    def _held(self):
        return {'keep_days': self.keep_days, 'items': self.items, 'seen': self.seen}

    def _prune(self, now):
        cutoff = now - self.keep_days * 86400
        before = len(self.items)
        self.items = [it for it in self.items if (it.get('at') or 0) >= cutoff]
        self.items.sort(key=lambda it: -(it.get('at') or 0))
        self.items = _newest_sent(self.items)
        if len(self.items) > KEEP_MAX:
            self.items = self.items[:KEEP_MAX]
        seen_before = len(self.seen)
        self.seen = {k: ts for k, ts in self.seen.items() if ts >= cutoff}
        if len(self.seen) > DEDUP_MAX:
            live = {k: ts for k, ts in self.seen.items() if k in self.current_sent}
            other = [(k, ts) for k, ts in self.seen.items() if k not in live]
            self.seen = dict(sorted(other, key=lambda kv: -kv[1])[:DEDUP_MAX])
            self.seen.update(live)
        return len(self.items) != before or len(self.seen) != seen_before

    def _save(self):
        try:
            self.mem.save(self._held())
        except Exception:
            pass

    def _row(self, it):
        out = {
            'id': it['id'],
            'kind': it.get('kind') or 'done',
            'tone': it.get('tone') or 'info',
            'title': it.get('title') or '',
            'text': it.get('text') or '',
            'at': it.get('at') or 0,
            'read': bool(it.get('read')),
        }
        for k in ('machine', 'label', 'sid', 'url'):
            if it.get(k):
                out[k] = it[k]
        return out

    # ---- recording (always quiet: never pushes or notifies)
    def record(self, kind, title, text='', *, machine=None, label=None, sid=None, tone=None, at=None, dedup=None, job=None):
        entry = self._entry(kind, title, text, machine=machine, label=label, sid=sid, tone=tone, at=at, job=job)
        return self._record_many([entry], dedup)

    def _entry(self, kind, title, text, *, machine=None, label=None, sid=None, tone=None, at=None, job=None):
        if kind not in KINDS:
            kind = 'done'
        if tone not in TONES:
            tone = 'bad' if kind in ('failed', 'limit') else 'ok' if kind in ('finished', 'done', 'sent') else 'info'
        now = float(at) if isinstance(at, (int, float)) else self.app.clock()
        if machine and not label:
            label = self.app._label(machine) if hasattr(self.app, '_label') else machine
        url = f'/s/{machine}/{sid}' if machine and sid else None
        entry = {
            'id': f'act-{secrets.token_hex(6)}',
            'kind': kind,
            'tone': tone,
            'title': _clip(title or 'Activity', 120),
            'text': _clip(text, 300),
            'at': now,
            'read': False,
        }
        if machine:
            entry['machine'] = machine
        if label:
            entry['label'] = _clip(label, 80)
        if sid:
            entry['sid'] = sid
        if url:
            entry['url'] = url
        if job:
            entry['job'] = job
        return entry

    def attach_sid(self, jid, machine, sid, title=None):
        """Backfill the chat id and link when a Codex chat is named after its start job finished."""
        if not (isinstance(jid, str) and jid and isinstance(machine, str) and machine and isinstance(sid, str) and sid):
            return False
        changed = False
        with self.lock:
            if not self.mem.open():
                return False
            for it in self.items:
                if it.get('job') == jid and not it.get('sid'):
                    it['machine'] = machine
                    if not it.get('label'):
                        it['label'] = _clip(self.app._label(machine) if hasattr(self.app, '_label') else machine, 80)
                    it['sid'] = sid
                    it['url'] = f'/s/{machine}/{sid}'
                    if title and it.get('title') == 'A chat':
                        it['title'] = _clip(title, 120)
                    changed = True
            if changed:
                self._save()
        if changed and hasattr(self.app, 'bump'):
            self.app.bump()
        return changed

    def _record_many(self, entries, dedup=None):
        now = self.app.clock()
        with self.lock:
            if not self.mem.open():
                return None
            if dedup and self.seen.get(dedup, float("-inf")) >= now - self.keep_days * 86400:
                return None
            self.items[0:0] = entries
            if dedup:
                self.seen[dedup] = now
            self._prune(now)
            self._save()
        if hasattr(self.app, 'bump'):
            self.app.bump()
        return self._row(entries[0])

    def record_alert(self, alert):
        if not isinstance(alert, dict):
            return None
        kind = 'ask' if alert.get('kind') == 'ask' else 'finished'
        tone = 'info' if kind == 'ask' else 'ok'
        dedup = f"alert:{alert.get('id')}" if alert.get('id') else None
        return self.record(
            kind,
            alert.get('title') or 'A chat',
            alert.get('text') or '',
            machine=alert.get('machine'),
            label=alert.get('where'),
            sid=alert.get('sid'),
            tone=tone,
            at=alert.get('at'),
            dedup=dedup,
        )

    def record_job(self, job, jid=None):
        if not isinstance(job, dict) or job.get('cancel'):
            return None
        state = job.get('state')
        kind = job.get('kind') or ''
        machine = job.get('machine')
        plan = job.get('plan') or {}
        req = plan.get('req') or {}
        sid = job.get('sid') or req.get('sid')
        if kind == 'continue' and not job.get('sid'):
            # A failed move may never create a destination chat.
            machine, sid = plan.get('src') or machine, plan.get('sid') or sid
        title = job.get('title') or (self.app._title(machine, sid) if machine and sid and hasattr(self.app, '_title') else None) or 'A chat'
        dedup = f'job:{jid}:{state}' if jid else None
        if state == 'error':
            return self.record(
                'failed',
                title,
                job.get('error') or 'Something went wrong.',
                machine=machine,
                sid=sid,
                tone='bad',
                at=job.get('finished'),
                dedup=dedup,
                job=jid,
            )
        if state == 'done' and kind in ('start', 'continue', 'handover', 'fresh', 'compact', 'relaunch', 'stop'):
            verbs = {'start': 'Started a chat.', 'continue': 'Continued chat on another computer.',
                     'handover': 'Switched chat to another model or account.', 'fresh': 'Started a fresh handoff.',
                     'compact': 'Compacted the chat.', 'relaunch': 'Restarted the chat.', 'stop': 'Stopped the chat.'}
            return self.record(
                'done',
                title,
                job.get('note') or verbs.get(kind, 'Finished.'),
                machine=machine,
                sid=sid,
                tone='ok',
                at=job.get('finished'),
                dedup=dedup,
                job=jid,
            )
        return None

    @staticmethod
    def _sent_key(did, rec):
        return f'sent:{did}:{rec["state"]}:{int(rec.get("done_at") or 0)}'

    def record_sent(self, did, rec):
        entry = self._sent_entry(rec)
        if entry:
            return self._record_many([entry], self._sent_key(did, rec))

    def _sent_entry(self, rec):
        if not isinstance(rec, dict):
            return None
        state = rec.get('state')
        if state not in ('done', 'failed', 'stopped'):
            return None
        machine, sid = rec.get('machine'), rec.get('sid')
        title = rec.get('name') or _clip(rec.get('task') or 'Sent task', 80)
        if state == 'failed':
            text = rec.get('error') or 'Sent task failed.'
            tone = 'bad'
        elif state == 'stopped':
            text = rec.get('note') or 'Sent task was stopped.'
            tone = 'info'
        else:
            text = 'Sent task finished.'
            tone = 'ok'
        entry = self._entry('sent', title, text, machine=machine, sid=sid, tone=tone, at=rec.get('done_at'))
        # The chat that sent it gets the answer. It is here to look up, and only a failure counts as news.
        entry['read'] = state != 'failed'
        return entry

    def record_budget_stop(self, account, text, stopped, failed, at=None):
        title = 'Hard limit hit' if not account or account == 'default' else f'Hard limit hit ({account})'
        # One destination per affected chat. A machine-only failure has no chat to open.
        targets = {}
        for row in [*(stopped or []), *(failed or [])]:
            if isinstance(row, dict) and row.get('machine') and row.get('sid'):
                targets.setdefault((row['machine'], row['sid']), row.get('title'))
        if not targets:
            return self.record('limit', title, text or 'Usage limit reached.', tone='bad', at=at)
        return self._record_many([
            self._entry('limit', f'{title}: {topic}' if topic else title, text or 'Usage limit reached.',
                        machine=machine, sid=sid, tone='bad', at=at)
            for (machine, sid), topic in targets.items()
        ])

    def observe_sent(self, recs):
        now = self.app.clock()
        rows = [(self._sent_key(did, r), r) for did, r in list((recs or {}).items())
                if isinstance(r, dict) and r.get('state') in ('done', 'failed', 'stopped')]
        with self.lock:
            if not self.mem.open():
                return
            self.current_sent = {key for key, _ in rows[-DEDUP_MAX:]}
            cutoff = now - self.keep_days * 86400
            entries = []
            for key, rec in rows:
                if self.seen.get(key, float('-inf')) >= cutoff or (rec.get('done_at') or now) < cutoff:
                    continue
                entries.append(self._sent_entry(rec))
                self.seen[key] = now
            if entries:
                self.items[0:0] = reversed(entries)
                self._prune(now)
            if entries or self.mem.dirty:
                self._save()
        if entries and hasattr(self.app, 'bump'):
            self.app.bump()

    def observe(self, machines):
        """Quietly notice plan-limit stops reported by helpers and prune expired entries."""
        now = self.app.clock()
        pruned = False
        with self.lock:
            if not self.mem.open():
                return
            pruned = self._prune(now)
            if pruned:
                self._save()
        for m in machines or ():
            if not isinstance(m, dict) or not m.get('online'):
                continue
            name, label = m.get('name'), m.get('label') or m.get('name')
            for s in m.get('sessions') or ():
                if not isinstance(s, dict):
                    continue
                h = s.get('limit_hit')
                sid = s.get('sid')
                if not isinstance(h, dict) or not isinstance(sid, str):
                    continue
                sub = s.get('started_by') == 'chat' or (s.get('parent') and s.get('started_by') != 'you')
                if (sub or getattr(self.app, '_is_sub_chat', lambda *_: False)(name, sid)) and not self.app.prefs().get('sub_notify'):
                    continue
                hit = h.get('at')
                if not isinstance(hit, (int, float)) or isinstance(hit, bool):
                    continue
                if now - hit > self.keep_days * 86400:
                    continue
                win = {'five': '5-hour', 'week': 'weekly'}.get(h.get('window')) or h.get('name') or 'plan'
                self.record(
                    'limit',
                    s.get('title') or 'A chat',
                    f'Stopped at the {win} limit.',
                    machine=name,
                    label=label,
                    sid=sid,
                    tone='bad',
                    at=hit,
                    dedup=f'limit:{name}:{sid}:{int(hit)}',
                )
        if pruned and hasattr(self.app, 'bump'):
            self.app.bump()

    # ---- reading & mutating
    def view(self, limit=None):
        now = self.app.clock()
        with self.lock:
            opened = self.mem.open()
            if opened and self._prune(now):
                self._save()
            items = [self._row(it) for it in (self.items[:limit] if limit else self.items)]
            unread = sum(1 for it in self.items if not it.get('read'))
            kd = self.keep_days
        return {'ok': True, 'items': items, 'unread': unread, 'keep_days': kd}

    def decorate(self, snap):
        v = self.view(limit=SNAP_LIMIT)
        snap['activity'] = {'unread': v['unread'], 'keep_days': v['keep_days'], 'items': v['items']}

    def post(self, body):
        if not isinstance(body, dict):
            raise self.HttpError(400, 'bad request')
        op = body.get('op')
        now = self.app.clock()
        if op in ('read', 'unread'):
            aid = body.get('id')
            if not isinstance(aid, str) or not ID_RE.fullmatch(aid):
                raise self.HttpError(400, 'bad activity id')
            want = op == 'read'
            with self.lock:
                self.mem.need()
                self._prune(now)
                hit = next((it for it in self.items if it['id'] == aid), None)
                if hit is None:
                    raise self.HttpError(404, 'No activity entry with that id.')
                changed = bool(hit.get('read')) != want
                if changed:
                    with self.mem.change(self._held):
                        hit['read'] = want
            if changed and hasattr(self.app, 'bump'):
                self.app.bump()
            return self.view()
        if op == 'read_all':
            with self.lock:
                self.mem.need()
                self._prune(now)
                changed = any(not it.get('read') for it in self.items)
                if changed:
                    with self.mem.change(self._held):
                        for it in self.items:
                            it['read'] = True
            if changed and hasattr(self.app, 'bump'):
                self.app.bump()
            return self.view()
        if op == 'clear':
            with self.lock:
                self.mem.need()
                changed = bool(self.items)
                if changed:
                    with self.mem.change(self._held):
                        self.items = []
            if changed and hasattr(self.app, 'bump'):
                self.app.bump()
            return self.view()
        if op == 'keep':
            days = body.get('days')
            if not isinstance(days, int) or isinstance(days, bool) or not (MIN_KEEP_DAYS <= days <= MAX_KEEP_DAYS):
                raise self.HttpError(400, f'keep days must be between {MIN_KEEP_DAYS} and {MAX_KEEP_DAYS}.')
            with self.lock:
                self.mem.need()
                with self.mem.change(self._held):
                    self.keep_days = days
                    self._prune(now)
            if hasattr(self.app, 'bump'):
                self.app.bump()
            return self.view()
        raise self.HttpError(400, 'unknown activity action')
