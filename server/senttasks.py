"""What a chat sent, as a list, and how one of them is stopped (#161). The tasks are features.Dispatch's; messages are subchats.tell.

A chat sees and stops only what it sent itself, also under an earlier id. The person, who names no chat, sees and stops all.

Stopping. The wish is kept with the task (`stop`) and carried out by step(): right away, and again after every poll until the chat's
own computer says that it doesn't run any more. Only then the task is over. No answer, or a computer that is away, is never "stopped"."""
import re, threading

import fleet as fleet_mod
import subchats as subchats_mod

LIVE = ('idle', 'busy', 'waiting')
ENDED = ('done', 'failed', 'stopped')
SHOW = 50  # tasks that are over in one list; those that aren't are all there
IN_TERMINAL = 'open in a terminal'  # how a helper says that it won't stop a chat
NO_CHAT = 'session not found'
REMOVED_FOR = 3600  # a computer that is off the list this long was removed: one that links again, or a list read anew, takes less
ck = subchats_mod.ck

PARTS = {'result': r'results?', 'files': r'(?:files|paths) changed|changed files', 'checks': r'checks(?: run)?|tests run', 'left': r"what(?:['\u2019]s| is) left|left to do"}
# never a list item or an indented line
PART_RE = re.compile(r'(?:#+\s*)?[*_]*(?:' + '|'.join(f'(?P<{k}>{v})' for k, v in PARTS.items()) + r')[*_]*\s*(?::[*_]*\s*(?P<rest>.*))?', re.I)
NOTHING_RE = re.compile(r'(none|nothing|n/a|no (files|checks|changes)( (changed|run|ran|were (changed|run)))?)[.!]?', re.I)


def report_parts(text, fences=True):
    """{'result', 'files', 'checks', 'left'} of a report with the headings the task asked for (subchats.REPORT), as the chat wrote them, or
    None for plain text. Files, checks and left are lists. A part it doesn't name isn't there: nobody knows. [] is its own "None"."""
    found, now, fence = {}, None, False
    for line in str(text or '').splitlines():
        m = None if fence else PART_RE.fullmatch(line)
        if fences and line.lstrip().startswith('```') and (fence or '```' not in line.lstrip()[3:]):
            fence = not fence
        k = next(k for k in PARTS if m[k]) if m else None
        if k and k not in found:  # (a heading that comes again is a line of the part it stands in)
            now, found[k] = k, [m['rest'] or '']
        elif now:
            found[now].append(line)
    if fence:  # a block that never ends hides no headings
        return report_parts(text, fences=False)
    if len(found) < 2:  # one such word at the start of a line is no layout
        return None
    out = {}
    for k, lines in found.items():
        if k == 'result':
            out[k] = '\n'.join(lines).strip()
            continue
        items = []
        for x in lines:
            x = re.sub(r'^\s*(?:[-*\u2022]|\d+[.)])\s+', '', x).strip()
            if x and not x.startswith('```'):
                items.append(x[1:-1] if k == 'files' and re.fullmatch(r'`[^`]+`', x) else x)
        if items:
            out[k] = items[1:] if NOTHING_RE.fullmatch(items[0]) else items  # ("None.", and maybe a closing line after it)
    return out


class Sent:
    def __init__(self, app, dispatch, http_error, log):
        self.app, self.d, self.HttpError, self.log = app, dispatch, http_error, log
        self.lock, self.going = threading.Lock(), set()  # tasks that are being stopped right now

    # ---- the list
    def all(self, src=None):
        """GET /api/dispatch[?machine=&sid=]: what this chat sent and started, or without one everything any chat did. As last heard:
        nobody is asked, and nothing counts as read."""
        d, subs = self.d, self.d.subs
        self.app.need_jobs()
        d.later.need()
        with d.lock:
            d._need()
            recs = {k: dict(r) for k, r in d.d.items()}
        out, line = {'ok': True}, None
        if src is not None:
            name, sid = subs._caller(src)
            line = subs._line(ck(name, sid), d._parents())
            if subs.just_woken(name, sid):
                out['note'] = 'This chat was only just woken, so tasks it sent before may be missing here. Ask again in a few seconds.'
        theirs = lambda up: line is None or ck(up.get('machine'), up.get('sid')) in line
        mine = {k: r for k, r in recs.items() if theirs(r.get('from') or {})}
        chats = d.threads.chats if d.threads else {}
        rows = [self._row(k, r, chats) for k, r in mine.items()]
        with subs.lock:
            held = {k: dict(h) for k, h in subs.held.items() if h['kind'] == 'start' and k not in recs and theirs(h)}
        rows += [{'id': k, 'state': 'failed' if h.get('over') else 'waiting', 'name': h.get('name'), 'agent': h.get('agent'), 'sub': True,
                  'machine': h['body'].get('machine') or h['machine'], 'label': self.app._label(h['body'].get('machine') or h['machine']),
                  'task': str(h['body'].get('task') or '')[:300], 'created': h['at'], 'from': self._from(h, chats),
                  'note': h.get('over') or 'The user is asked before it starts.', 'can': [] if h.get('over') else ['stop']} for k, h in held.items()]
        rows.sort(key=lambda r: (r['state'] in ENDED, -(r.get('done_at') or r['created'] or 0)))
        n = sum(1 for r in rows if r['state'] not in ENDED)
        if len(rows) > n + SHOW:
            out['more'] = len(rows) - n - SHOW
        return dict(out, tasks=rows[:n + SHOW])

    def _from(self, up, chats):
        name = up.get('machine')
        return {'machine': name, 'label': self.app._label(name), 'sid': up.get('sid'), 'title': (chats.get(ck(name, up.get('sid'))) or {}).get('title')}

    def _row(self, did, rec, chats):
        state, now = rec.get('state'), self.app.clock()
        label = 'Auto' if rec['machine'] == 'auto' else self.app._label(rec['machine'])
        out = {'id': did, 'state': state, 'machine': rec['machine'], 'label': label, 'name': rec.get('name'),
               'task': rec.get('task'), 'agent': rec.get('agent') or 'claude', 'sub': bool(rec.get('sub')), 'created': rec.get('created'),
               'elapsed': int((rec.get('done_at') or now) - (rec.get('created') or now)), 'from': self._from(rec.get('from') or {}, chats)}
        for k in ('sid', 'url', 'folder', 'account', 'later', 'done_at', 'read_at', 'error', 'question'):
            if rec.get(k):
                out[k] = rec[k]
        note = rec.get('note')
        if state == 'queued':
            note = self.d._line_note(rec)
        elif state not in ENDED:
            if rec.get('stop'):
                out['stopping'], note = True, self.stopping_note(rec)
            elif not (self.app.fleet.state.get(rec['machine']) or {}).get('online'):
                note = f"{out['label']} isn't answering, so this is how it was last seen."
        if note:
            out['note'] = note
        can = [] if state in ENDED or rec.get('stop') else ['stop']
        if rec.get('sid') and not rec.get('stop') and (state in ('done', 'stopped') or state == 'asked' and rec.get('asked') == 'report' and not rec.get('passed_on')):
            can.append('tell')
        return dict(out, can=can)

    # ---- a computer that was removed
    def removed(self, now):
        """End the tasks whose computer was taken off the list. How they went isn't known, and that is what the task says."""
        app, d = self.app, self.d
        if app._fleet_shut or app.fleet.closed:  # the list in use may not be the whole one
            return
        with d.lock:
            changed = False
            for did, r in list(d.d.items()):
                if r.get('state') in ENDED or r.get('state') == 'queued':
                    continue
                away = r.get('machine') not in app.fleet.machines
                if away == bool(r.get('gone')) and not (away and now - r['gone'] >= REMOVED_FOR):
                    continue
                r, changed = dict(r), True
                if not away:
                    r.pop('gone')
                elif not r.get('gone'):
                    r['gone'] = now
                else:
                    for k in ('gone', 'stop', 'note', 'blind', 'unread'):
                        r.pop(k, None)
                    d._over(r, 'failed', now)
                    r['error'] = 'Its computer was removed from Switchboard, so nobody knows how this task went. It may still be running there.'
                d.d[did] = r
            if changed:
                d._save()

    # ---- whose it is by now
    def persons(self, rec):
        """Why a sent task's chat isn't the sender's to write to or stop any more, or None."""
        k = ck(rec['machine'], rec['sid']) if rec.get('sid') else None
        with self.d.lock:
            if k and (self.d.o.get(k) or {}).get('mine'):
                return 'The user took this chat over as their own.'
        return self._elsewhere(rec) if k else None

    def _elsewhere(self, rec):
        """The task's chat isn't the one that does the work any more: stopping it would end nothing."""
        name, sid, subs = rec['machine'], rec['sid'], self.d.subs
        try:
            if subs._now(name, sid):
                return 'The user switched this chat to another agent.'
        except subchats_mod.Unsure as e:
            return str(e)
        parents, k = self.d._parents(), ck(name, sid)
        for m in self.app.fleet.snapshot()['machines']:
            for s in m.get('sessions') or []:
                x = ck(m['name'], s.get('sid'))
                if x != k and s.get('status') in LIVE and k in subs._line(x, parents):
                    return f"The user went on with it in another chat, “{subchats_mod.clip(s.get('title') or 'untitled', 80)}”."
        return None

    # ---- stopping one
    def asked(self, did):
        with self.d.lock:
            return bool((self.d.d.get(did) or {}).get('stop'))

    def stopping_note(self, rec):
        label = self.app._label(rec['machine'])
        if not (self.app.fleet.state.get(rec['machine']) or {}).get('online'):
            return f"It's to be stopped, but {label} isn't answering, so it may still be running. Switchboard stops it once {label} is back."
        return "It's being stopped. It hasn't ended yet." if rec.get('sid') else "It's still starting. Switchboard stops it as soon as it's there."

    def stop(self, did, src=None):
        """POST /api/dispatch/<id>/stop {from?}. The answer is the task's state: only `stopped`, `done` and `failed` mean that it's over."""
        d, subs = self.d, self.d.subs
        self.app.need_jobs()
        d.later.need()
        if src is not None and not subs.woken(did, src):
            raise self.HttpError(409, f'{subchats_mod.NOT_YET} Nothing was stopped. Try again in a few seconds.')
        held = self._unask(did, src)
        if src is not None and not held:
            subs.mine(did, src, True)
        with d.lock:
            d._need()
            rec = dict(d.d.get(did) or {})
        if held and not rec:
            return {'ok': True, 'id': did, 'state': 'failed', 'note': held}
        if not rec:
            raise self.HttpError(404, 'No task with that id. Ids are kept for a week.')
        if rec['state'] == 'queued':
            try:
                d.later.post({'op': 'cancel', 'id': rec.get('later')})
            except self.HttpError as e:
                if e.code not in (404, 409):  # (it just started, or isn't there any more: it goes on below)
                    raise
            with d.lock:
                rec = dict(d.d.get(did) or rec)
        if rec['state'] in ENDED:
            return self._answer(did)
        if rec.get('sub'):
            try:
                subs.follow(did)  # the person may have switched it: the one that took over is stopped
            except subchats_mod.Unsure as e:
                raise self.HttpError(409, f'{e} So nothing was stopped.')
            with d.lock:
                rec = dict(d.d.get(did) or rec)
        why = rec.get('sid') and (self.persons(rec) if src is not None and not rec.get('sub') else self._elsewhere(rec))
        if why:
            raise self.HttpError(409, f"{why} So nothing was stopped. {'Only they can stop it.' if src is not None else 'Stop that one on the board.'}")
        with d.lock:
            d._need()
            with d.mem.change(d._held):  # kept first: a server that ends in between goes on with it
                cur = d.d.get(did)
                if cur and cur['state'] not in ENDED:
                    d.d[did] = dict(cur, stop=cur.get('stop') or {'at': self.app.clock(), 'by': 'you' if src is None else 'chat'})
        why = self.step(did)
        self.app.bump()
        if why:
            raise self.HttpError(409, why)
        return self._answer(did)

    def _unask(self, did, src):
        """A start or message to it that waits for the person's yes doesn't go out after this. What the chat is told of a start, or None."""
        subs = self.d.subs
        with subs.lock:
            h = subs.held.get(did)
        if not h or h.get('over') or src is not None and not subs._theirs(h, *subs._caller(src)):
            return None
        why = f"It was stopped before the user answered, so nothing was {'started' if h['kind'] == 'start' else 'sent'}."
        with subs.lock, subs.asksm.change(subs._asks_held):
            if did in subs.held:
                subs.held[did] = dict(subs.held[did], over=why)
        self.app.bump()
        return why if h['kind'] == 'start' else None

    def _answer(self, did):
        with self.d.lock:
            rec = dict(self.d.d.get(did) or {})
        out = {'ok': True, 'id': did, 'state': rec['state'], 'machine': rec['machine'], 'label': self.app._label(rec['machine'])}
        if rec['state'] in ENDED:
            note = rec.get('error') or rec.get('note') or ('It finished before it could be stopped.' if rec['state'] == 'done' else None)
        else:
            out['stopping'], note = True, self.stopping_note(rec)
        return dict(out, note=note) if note else out

    def step(self, did):
        """Carry out the stop of one task as far as it goes now. Why it can't be done at all, or None."""
        with self.lock:
            if did in self.going:
                return None
            self.going.add(did)
        try:
            with self.d.lock:
                rec = dict(self.d.d.get(did) or {})
            if not rec.get('stop') or rec['state'] in ENDED or not rec.get('sid') or not (self.app.fleet.state.get(rec['machine']) or {}).get('online'):
                return None
            why = self._elsewhere(rec) if rec.get('sub') or rec['stop']['by'] == 'you' else self.persons(rec)
            if why:
                self._put(did, rec, lambda r: r.pop('stop', None))
                return f'{why} So nothing was stopped.'
            return self._stop(did, rec)
        finally:
            with self.lock:
                self.going.discard(did)

    def _stop(self, did, rec):
        name, sid, label = rec['machine'], rec['sid'], self.app._label(rec['machine'])
        try:
            r = self.app._call(name, {'verb': 'stop', 'sid': sid}, timeout=60)
        except Exception as e:
            said_no = getattr(e, 'code', None) == 400
            if said_no and NO_CHAT in str(e):
                self._put(did, rec, lambda r: (self.d._over(r, 'failed', self.app.clock()), r.pop('stop', None), r.update(error=f"The chat isn't on {label} anymore.")))
            elif said_no and IN_TERMINAL in str(e):
                self._put(did, rec, lambda r: r.pop('stop', None))
                return f'This chat is open in a terminal on {label}, so it was not stopped. The user can close it there.'
            else:
                self.log(f'stopping task {did}: {str(e)[:160]}')
            return None
        self.app.fleet.mark_stopped(name, sid)
        if self._gone(name, sid):
            self._ended(did, rec)
        return None

    def _gone(self, name, sid):
        """Does its computer say, after the stop, that this chat doesn't run? Its list has the word, never the server's own note of the stop."""
        since = self.app.fleet.clock()
        self.app.fleet.look(name)
        st = self.app.fleet.state.get(name) or {}
        if not st.get('online') or st.get('agents_ok') is False or (st.get('asked') or 0) < since:
            return False
        row = next((s for s in (st.get('sessions') or []) + (st.get('replaced') or []) if s.get('sid') == sid), None)
        if row is not None:
            return row.get('status') not in LIVE
        try:  # a list leaves chats out: asked again, the computer says if there was still something to stop
            return self.app._call(name, {'verb': 'stop', 'sid': sid}, timeout=60).get('note') == 'not running'
        except self.HttpError:
            return False

    def _ended(self, did, rec):
        """It runs no more. What it wrote last is its report; one that had finished its turn by itself is done."""
        now, r = self.app.clock(), None
        try:
            r = self.app._call(rec['machine'], {'verb': 'report', 'sid': rec['sid']}, timeout=20)
        except self.HttpError as e:
            self.log(f'report of stopped task {did}: {str(e)[:160]}')
        unread = r is None
        r = r or {}
        text, old = r.get('text') or '', rec.get('old') or {}
        if old and text == old.get('text') and (r.get('at') or 0) <= (old.get('at') or 0):
            text = ''  # what it said before the message it was sent since
        done = bool(text) and rec['state'] == 'working' and r.get('open') is False

        def over(cur):
            stop_by = (cur.get('stop') or {}).get('by')
            for k in ('stop', 'unread', 'note', 'error', 'blind'):
                cur.pop(k, None)
            self.d._over(cur, 'done' if done else 'stopped', now)
            cur.update(report=text, report_end=r.get('end') if text else None, stopped=now, seen_use=now)
            if stop_by:
                cur['stop_by'] = stop_by
            if not done:
                note = "What it wrote last couldn't be read." if unread else 'There was no new reply.'
                if text:
                    note = 'The report is the last thing it wrote.'
                cur['note'] = 'It was stopped before it finished. ' + note
        self._put(did, rec, over)
        self.log(f"sent task {ck(rec['machine'], rec['sid'])}: stopped")

    def _put(self, did, was, fn):
        """Change the task, if it is still the same turn of the same chat."""
        with self.d.lock:
            cur = self.d.d.get(did)
            if cur is None or (cur.get('sid'), cur.get('job')) != (was.get('sid'), was.get('job')):
                return
            cur = dict(cur)
            fn(cur)
            self.d.d[did] = cur
            self.d._save()
