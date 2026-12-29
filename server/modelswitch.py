"""Durable model and effort switch tracking (#176).

Supports one-message ("Next message only") switches on Claude, Codex, and ACP chats, and ensures
a switch cut off by a server restart is either finished automatically or clearly shown on the chat
with Finish switch / Dismiss actions."""
import os
import re
import threading
import uuid

import durable

SID_RE = re.compile(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}')


def _model_label(model, effort=None):
    m = (model or '').strip()
    e = (effort or '').strip()
    if m and e:
        return f'{m} ({e})'
    return m or e or 'default'


CLAUDE_FAMILIES = ('opus', 'sonnet', 'haiku', 'fable')


def _same_model(a, b):
    a, b = (a or '').strip().lower(), (b or '').strip().lower()
    if not a or not b:
        return a == b
    if a == b:
        return True

    def _bare_family(x):
        is_1m = x.endswith('[1m]')
        base = x[:-4] if is_1m else x
        return (base, is_1m) if base in CLAUDE_FAMILIES else (None, False)

    def _full_family(x):
        if not x.startswith('claude-'):
            return (None, False)
        is_1m = x.endswith('[1m]')
        base = x[:-4] if is_1m else x
        parts = base.split('-')
        for fam in CLAUDE_FAMILIES:
            if fam in parts[1:]:
                return (fam, is_1m)
        return (None, False)

    fa, a1m = _bare_family(a)
    fb, b1m = _bare_family(b)
    if fa and not fb:
        ff, f1m = _full_family(b)
        return ff == fa and (not a1m or f1m)
    if fb and not fa:
        ff, f1m = _full_family(a)
        return ff == fb and (not b1m or f1m)
    return False


def _matches_target(cur_model, cur_effort, want_model, want_effort):
    want_m = (want_model or '').strip()
    want_e = (want_effort or '').strip().lower()
    if not want_m and not want_e:
        return False
    if want_m and not _same_model(cur_model, want_m):
        return False
    if want_e and (cur_effort or '').strip().lower() != want_e:
        return False
    return True


class ModelSwitches:
    def __init__(self, app, cfg_dir, http_error):
        self.app = app
        self.HttpError = http_error
        self.items = {}  # key ("machine:sid") -> dict
        self.mem = durable.Memory(cfg_dir / 'model_switches.json', self._take)
        self.lock = threading.RLock()
        self.submitting = set()

    def _take(self, raw, _status):
        self.items = {k: dict(v, recovered=True) for k, v in raw.items() if isinstance(v, dict)} if isinstance(raw, dict) else {}

        for entry in self.items.values():
            if not entry.get('revision'):
                entry['revision'] = uuid.uuid4().hex

    def _save(self):
        self.mem.save(self.items)
        if os.name != 'nt':
            try:
                os.chmod(self.mem.path, 0o600)
            except OSError:
                pass

    def _key(self, machine, sid):
        return f'{machine}:{sid}'

    def _session_row(self, machine, sid):
        st = (getattr(self.app.fleet, 'state', None) or {}).get(machine) or {}
        for s in st.get('sessions') or ():
            if isinstance(s, dict) and s.get('sid') == sid:
                return s
        return None

    def _online(self, machine):
        st = (getattr(self.app.fleet, 'state', None) or {}).get(machine) or {}
        return bool(st.get('online'))

    def _catch_up(self, jid):
        # The job callback may already have run while this key was reserved.
        if jid and not self._job_live(jid):
            self.job_done((getattr(self.app, 'jobs', {}) or {}).get(jid), jid)

    def _job_live(self, jid):
        if not jid:
            return False
        jobs = getattr(self.app, 'jobs', None)
        if not isinstance(jobs, dict):
            return False
        j = jobs.get(jid)
        return isinstance(j, dict) and j.get('state') in ('queued', 'running')

    # ---------------------------------------------------------------- Lifecycle
    def begin(self, machine, sid, agent, from_model, from_effort, to_model, to_effort, once=False, job=None, had_message=False):
        """Record a model/effort switch durably so a restart never loses track of it."""
        if not machine or not sid or (not to_model and not to_effort):
            return None
        row = self._session_row(machine, sid) or {}
        active_now = max(row.get('active') or 0, row.get('mtime') or 0)
        key = self._key(machine, sid)
        entry = {
            'machine': machine,
            'sid': sid,
            'agent': agent or 'claude',
            'from_model': from_model or '',
            'from_effort': from_effort or '',
            'to_model': to_model or '',
            'to_effort': to_effort or '',
            'once': bool(once),
            'had_message': bool(had_message),
            'saw_busy': bool(had_message),
            'returning': False,
            'state': 'switching',
            'revision': uuid.uuid4().hex,
            'job': job or '',
            'at': self.app.clock(),
            'active_seen': active_now,
            'retried': False,
            'note': (
                f'Switching to {_model_label(to_model, to_effort)} for the next message, then returning to {_model_label(from_model, from_effort)}.'
                if once else
                f'Switching to {_model_label(to_model, to_effort)}.'
            ),
        }
        with self.lock:
            if self.mem.open():
                self.items[key] = entry
                self._save()
                self._catch_up(job)
        return entry

    def job_done(self, job, jid=None):
        """Follow relaunch/message job completion, including a new session id on Claude relaunches."""
        if not isinstance(job, dict):
            return
        machine = job.get('machine')
        req = (job.get('plan') or {}).get('req') or {}
        old_sid = req.get('sid')
        new_sid = job.get('sid') or old_sid
        state = job.get('state')

        with self.lock:
            if not self.mem.open():
                return
            match_key = None
            for k, v in list(self.items.items()):
                if v.get('state') not in ('switching', 'restoring'):
                    continue
                if jid and v.get('job') == jid:
                    match_key = k
                    break
            if not match_key and machine and old_sid:
                for k, v in list(self.items.items()):
                    if v.get('state') not in ('switching', 'restoring'):
                        continue
                    if v.get('machine') == machine and v.get('sid') == old_sid and (not jid or not v.get('job')):
                        match_key = k
                        break
            if not match_key:
                return
            entry = dict(self.items[match_key])
            if state == 'done':
                if entry.get('state') == 'restoring':
                    self.items.pop(match_key, None)
                    self._save()
                    return
                if entry.get('once'):
                    # Re-key if relaunch gave a new sid
                    if new_sid and new_sid != entry.get('sid'):
                        self.items.pop(match_key, None)
                        entry['sid'] = new_sid
                        match_key = self._key(entry['machine'], new_sid)
                    row = self._session_row(entry['machine'], entry['sid']) or {}
                    entry['state'] = 'waiting_reply'
                    entry['job'] = ''
                    if req.get('message') is True:
                        entry['had_message'] = True
                        entry['saw_busy'] = True
                    entry['active_seen'] = max(row.get('active') or 0, row.get('mtime') or 0)
                    entry['note'] = (
                        f'Using {_model_label(entry.get("to_model"), entry.get("to_effort"))} for the next reply, '
                        f'then returning to {_model_label(entry.get("from_model"), entry.get("from_effort"))}.'
                    )
                    self.items[match_key] = entry
                    self._save()
                    return
                # Normal switch completed
                self.items.pop(match_key, None)
                self._save()
                return
            if state == 'error':
                err = (job.get('error') or 'The switch did not finish.').strip()
                returning = entry.get('state') == 'restoring' or bool(entry.get('returning'))
                entry['returning'] = returning
                entry['state'] = 'interrupted'
                entry['job'] = ''
                entry['note'] = (
                    f'Returning to {_model_label(entry.get("from_model"), entry.get("from_effort"))} did not finish: {err}'
                    if returning else
                    f'Switch to {_model_label(entry.get("to_model"), entry.get("to_effort"))} did not finish: {err}'
                )
                self.items[match_key] = entry
                self._save()

    def _trigger_restore(self, entry):
        """Submit the return switch back to (from_model, from_effort) after a one-message reply finishes."""
        m, sid = entry['machine'], entry['sid']
        from_model = entry.get('from_model') or None
        from_effort = entry.get('from_effort') or None
        if not from_model and not from_effort:
            return None
        try:
            r = self.app._other_model(m, sid, entry.get('agent') or 'claude', from_model, from_effort, '', 'idle', None, track=False)
            return r.get('job') if isinstance(r, dict) else None
        except Exception:
            return None

    def after_poll(self):
        """Detect switches cut off by a server restart, and restore one-message switches after their reply."""
        to_restore = []
        changed = False
        with self.lock:
            if not self.mem.open():
                return
            for key, cur in list(self.items.items()):
                if key in self.submitting:
                    continue
                entry = dict(cur)
                m, sid = entry.get('machine'), entry.get('sid')
                row = self._session_row(m, sid)
                cur_model = (row or {}).get('model') or ((row or {}).get('flags') or {}).get('model') or ''
                cur_effort = ((row or {}).get('flags') or {}).get('effort') or ''
                st = entry.get('state')

                if st == 'switching' and not self._job_live(entry.get('job')):
                    if not row or not self._online(m):
                        continue
                    # Server restarted or job vanished mid-switch: check if the chat already switched!
                    target_hit = _matches_target(cur_model, cur_effort, entry.get('to_model'), entry.get('to_effort'))
                    if target_hit:
                        if entry.get('once'):
                            entry['state'] = 'waiting_reply'
                            entry['job'] = ''
                            entry['note'] = (
                                f'Using {_model_label(entry.get("to_model"), entry.get("to_effort"))} for the next reply, '
                                f'then returning to {_model_label(entry.get("from_model"), entry.get("from_effort"))}.'
                            )
                            self.items[key] = entry
                        else:
                            self.items.pop(key, None)
                        changed = True
                    else:
                        entry['state'] = 'interrupted'
                        entry['job'] = ''
                        was = _model_label(cur_model or entry.get('from_model'), cur_effort or entry.get('from_effort'))
                        want = _model_label(entry.get('to_model'), entry.get('to_effort'))
                        entry['note'] = f'Model switch was interrupted by a restart (still on {was}, wanted {want}).'
                        self.items[key] = entry
                        changed = True
                elif st == 'waiting_reply' and entry.get('once'):
                    # For ACP, helper handles return_pick; for Claude/Codex, restore when reply completes!
                    if entry.get('agent') not in ('claude', 'codex'):
                        if row and _matches_target(cur_model, cur_effort, entry.get('from_model'), entry.get('from_effort')):
                            self.items.pop(key, None)
                            changed = True
                        continue
                    if row and self._online(m):
                        status = row.get('status') or ''
                        act = max(row.get('active') or 0, row.get('mtime') or 0)
                        if status == 'busy':
                            if not entry.get('saw_busy'):
                                entry['saw_busy'] = True
                                self.items[key] = entry
                                changed = True
                        elif status != 'waiting':
                            if entry.get('had_message') or entry.get('saw_busy') or act > (entry.get('active_seen') or 0):
                                # A previous server may already have submitted the return.
                                # A rollback may also have stopped or changed this chat.
                                if entry.get('recovered') or status != 'idle':
                                    entry.update(state='interrupted', returning=True, job='',
                                                 note='Check the chat before choosing Finish switch to return to the previous model.')
                                    self.items[key] = entry
                                    changed = True
                                else:
                                    to_restore.append((key, entry))
                elif st == 'restoring' and not self._job_live(entry.get('job')):
                    if not row or not self._online(m):
                        continue
                    restored = _matches_target(cur_model, cur_effort, entry.get('from_model'), entry.get('from_effort'))
                    if restored and entry.get('to_effort') and not entry.get('from_effort') and _same_model(entry.get('from_model'), entry.get('to_model')):
                        restored = (cur_effort or '').strip().lower() != (entry.get('to_effort') or '').strip().lower()
                    if restored:
                        self.items.pop(key, None)
                        changed = True
                    else:
                        entry['state'] = 'interrupted'
                        entry['returning'] = True
                        entry['job'] = ''
                        want = _model_label(entry.get('from_model'), entry.get('from_effort'))
                        entry['note'] = f'One-message switch finished, but returning to {want} was interrupted by a restart.'
                        self.items[key] = entry
                        changed = True
            if changed:
                self._save()

        for key, entry in to_restore:
            with self.lock:
                if key in self.submitting or self.items.get(key) != entry:
                    continue
                self.submitting.add(key)
            jid = self._trigger_restore(entry)
            with self.lock:
                self.submitting.discard(key)
                if self.items.get(key) != entry:
                    continue
                cur = dict(entry)
                cur['returning'] = True
                if jid:
                    cur['state'] = 'restoring'
                    cur['job'] = jid
                    cur['note'] = f'Returning to {_model_label(cur.get("from_model"), cur.get("from_effort"))}.'
                else:
                    cur['state'] = 'interrupted'
                    cur['job'] = ''
                    cur['note'] = f'Could not return to {_model_label(cur.get("from_model"), cur.get("from_effort"))}. Choose Finish switch to try again.'
                self.items[key] = cur
                self._save()
                self._catch_up(jid)

    # ---------------------------------------------------------------- Decorate & API
    def decorate(self, snap):
        with self.lock:
            self.mem.open()
            if not self.items:
                return
            by_key = {key: dict(entry) for key, entry in self.items.items()}
        for m in snap.get('machines') or ():
            mname = m.get('name')
            for s in m.get('sessions') or ():
                if not isinstance(s, dict):
                    continue
                entry = by_key.get(self._key(mname, s.get('sid') or ''))
                if entry:
                    s['model_switch'] = {
                        'revision': entry.get('revision'),
                        'state': entry.get('state') or 'interrupted',
                        'from_model': entry.get('from_model') or '',
                        'from_effort': entry.get('from_effort') or '',
                        'to_model': entry.get('to_model') or '',
                        'to_effort': entry.get('to_effort') or '',
                        'once': bool(entry.get('once')),
                        'note': entry.get('note') or '',
                    }

    def post(self, body, origin='web'):
        self.app._by_person(origin)
        if not isinstance(body, dict):
            raise self.HttpError(400, 'request body must be a JSON object')
        op = body.get('op')
        machine = self.app._machine(body.get('machine'))
        sid = body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise self.HttpError(400, 'bad session id')
        key = self._key(machine, sid)

        def reviewed(entry):
            if 'revision' in body and (not entry or not body['revision']
                                       or body['revision'] != entry.get('revision')
                                       or entry.get('state') != 'interrupted' or key in self.submitting):
                raise self.HttpError(409, 'The switch changed. Check the chat again.')

        if op == 'dismiss':
            with self.lock:
                self.mem.need()
                reviewed(self.items.get(key))
                self.items.pop(key, None)
                self._save()
            if hasattr(self.app, 'bump'):
                self.app.bump()
            return {'ok': True}

        if op == 'finish':
            with self.lock:
                self.mem.open()
                entry = self.items.get(key)
                if not entry:
                    raise self.HttpError(404, 'No interrupted model switch for this chat.')
                reviewed(entry)
                if entry.get('state') != 'interrupted' or key in self.submitting:
                    raise self.HttpError(409, 'This switch is already in progress.')
                self.submitting.add(key)
                entry = dict(entry)
            restoring = bool(entry.get('once')) and (
                bool(entry.get('returning'))
                or entry.get('state') == 'restoring'
                or 'returning' in (entry.get('note') or '').lower()
            )
            target_model = (entry.get('from_model') if restoring else entry.get('to_model')) or None
            target_effort = (entry.get('from_effort') if restoring else entry.get('to_effort')) or None
            try:
                r = self.app._other_model(machine, sid, entry.get('agent') or 'claude', target_model, target_effort, '', 'idle', None, track=False)
            except Exception as error:
                changed = False
                with self.lock:
                    self.submitting.discard(key)
                    # A definite refusal may be retried after the person resolves it.
                    if (isinstance(error, self.HttpError) and 400 <= error.code < 500
                            and not getattr(error, 'maybe_delivered', False)
                            and self.mem.open() and self.items.get(key) == entry):
                        self.items[key]['revision'] = uuid.uuid4().hex
                        self._save()
                        changed = True
                if changed and hasattr(self.app, 'bump'):
                    self.app.bump()
                raise
            jid = r.get('job') if isinstance(r, dict) else ''
            with self.lock:
                self.submitting.discard(key)
                if jid and self.mem.open() and self.items.get(key) == entry:
                    cur = dict(entry)
                    cur['revision'] = uuid.uuid4().hex
                    cur['returning'] = restoring
                    cur['state'] = 'restoring' if restoring else 'switching'
                    cur['job'] = jid or ''
                    self.items[key] = cur
                    self._save()
                    self._catch_up(jid)
            if hasattr(self.app, 'bump'):
                self.app.bump()
            if isinstance(r, dict):
                return r if 'ok' in r else dict(r, ok=True)
            return {'ok': True}

        raise self.HttpError(400, 'op must be finish or dismiss')
