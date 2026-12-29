"""An alert when a chat asks something, and when a chat finishes a long turn (#158).

The server decides, from the same rows the apps are given (App.sessions), so a phone hears about a chat while its app
is closed and every device agrees on what is new. One alert for each question:

- A question is news once a chat has waited ASK_WAIT seconds and its computer has said so since. Answered sooner, or
  a ping that the computer did not agree with, it is never sent.
- The same question is not news again, whatever its row does in between, and also not after a restart. A prompt that
  can be answered from the apps has an id, which decides. Without one it is told from the next by `active` (when Claude
  last replied there). Two permissions in one reply share that: there it is told by Claude Code's own line for it, once
  the chat stopped waiting in between or wrote down an answer (`last_ts`). A card Claude wrote about it is never what
  tells it apart: the open alert just takes the new words.
- A chat Claude started, or one that a chat sent, asks the person only at a prompt that nobody else can answer
  (features.needs_person).
- Sub-chats produce no alerts by default (neither when they ask nor when they finish): they report to their parent.
  Only the setting "Notify me about sub-chats too" (`sub_notify`, off by default) turns alerts on for sub-chats.
- A computer that is offline, or whose Claude Code could not say what runs (agents_ok), says nothing new, and
  nothing is cleared for it either.

`open` is what has been alerted and is still true: GET /api/alerts, and `alerts` in GET /api/sessions. One goes when
its chat moves on, or when it is dismissed on any device, and the phones are then told to take it off their screens.

Kept in alerts.json: {"asked": {chat: {...}}, "open": {chat: {...}}}. A chat is "machine/sid"."""
import hashlib, secrets, threading, time, traceback
from collections import deque

import durable
import features as features_mod
import options as options_mod

FILE = 'alerts.json'
ASK, FINISHED = 'ask', 'finished'
ASK_WAIT = 10            # a question answered this soon was seen: no alert
OLD_NEWS = 600           # a chat first seen waiting, whose last reply is older than this, was waiting before we looked
SAME = 5                 # `active` moves by less than this between two looks at the same reply
LONG_TURN = 300          # a shorter turn than this ends without an alert: the person is likely still there
FINISHED_KEEP = 86400    # "finished" is dropped from the open ones after this long
FORGET = 7 * 86400       # what was asked is remembered this long after the chat was last seen waiting
SEEN_EVERY = 3600        # how often "last seen waiting" is written down: FORGET needs no better
STALE_AGAIN = 3          # the computer has not been asked since the wait was long enough: it is now, and looked at again
SAVE_AGAIN = 60          # alerts.json could not be read or written: tried again after this long at the latest
WORDS = 180
NO_LINE = ('Claude is waiting for your reply.', features_mod.ASKED_TEXT)  # said when there is no line (ASK_DEFAULT in sb.py)


def _group(machine, sid):
    # Short enough for both push services, without putting the computer name in a hidden notification.
    return 'chat2-' + hashlib.sha256(f'{machine}/{sid}'.encode()).hexdigest()[:32]


def words_of(s):
    """What a waiting chat wants, in its own words when there are any."""
    for w in ((s.get('ask') or {}).get('summary') if isinstance(s.get('ask'), dict) else None, s.get('needs')):
        w = ' '.join(w.split()) if isinstance(w, str) else ''
        if w:
            return w if len(w) <= WORDS else w[:WORDS - 1].rstrip() + '…'
    return "This chat needs your answer."


def which(s):
    """What tells this question from another: {id, line}, its id and Claude Code's own words, each None when not known. A
    card that Claude wrote about it doesn't count: its words come late, and change."""
    first = next(iter(s.get('asks') or []), None)
    ask = s.get('ask') if isinstance(s.get('ask'), dict) else {}
    lines = [' '.join(x.split())[:WORDS] for x in (s.get('needs'), ask.get('summary') if ask.get('source') != 'haiku' else None)
             if isinstance(x, str)]
    return {'id': str(first['id']) if isinstance(first, dict) and first.get('id') else None,
            'line': next((x for x in lines if x and x not in NO_LINE), None)}


def lasted(secs):
    m = int(secs // 60)
    h, m = divmod(m, 60)
    return f'{m} min' if not h else f'{h} h {m} min' if m else f'{h} h'


class Alerts:
    def __init__(self, app, http_error, log):
        self.app, self.HttpError, self.log = app, http_error, log
        self.check_lock = threading.Lock()
        self.lock = threading.RLock()
        self.asked, self.open, self.mem = {}, {}, durable.Memory(app.state_dir / FILE, self._take)
        self.mem.open()
        self.turns, self.seen = {}, set()  # chats at work; chats seen since the server started
        self.on, self._timer, self._due = False, None, None
        self.unsaved = False  # the last save failed
        self._out, self._send_lock = deque(), threading.Lock()

    def _take(self, d, status):
        if d is None and not self.mem.loaded:
            return
        part = lambda k: {c: dict(r) for c, r in (d.get(k) if d and isinstance(d.get(k), dict) else {}).items() if isinstance(r, dict)}  # noqa: E731
        self.asked, self.open = part('asked'), part('open')

    def _held(self):
        return {'asked': self.asked, 'open': self.open}

    # ---- when to look
    def start(self):
        """Only the real server calls this (main): from here on the chats are watched."""
        self.on = True
        self.soon(1)

    def soon(self, delay=1.0):
        """Look at the chats in `delay` seconds; a look that comes sooner stands for this one."""
        if not self.on:
            return
        with self.lock:
            due = time.monotonic() + delay
            if self._timer and self._due <= due:
                return
            if self._timer:
                self._timer.cancel()
            self._due = due
            self._timer = threading.Timer(delay, self._run)
            self._timer.daemon = True
            try:
                self._timer.start()
            except RuntimeError:
                self._timer = self._due = None
                raise

    def _run(self):
        with self.lock:
            self._timer = None
        try:
            again = self.check()
        except Exception:
            self.log('alerts failed: ' + traceback.format_exc(limit=3))
            again = None
        if again is not None:
            self.soon(max(0.5, again))

    # ---- one look
    def check(self):
        with self.check_lock:
            return self._check()

    def _check(self):
        """Every chat once. Seconds until it is worth looking again without anything changing, or None."""
        snap = self.app.sessions()
        now, prefs, again = self.app.clock(), self.app.prefs(), []
        with self.lock:
            if not self.mem.open():
                return SAVE_AGAIN  # what was told before isn't known, so nothing is told twice: looked at again then
            before = repr((self.asked, self.open))
            shown = repr(self.open)
            quiet = options_mod.quiet_now(prefs['quiet_hours'], now)
            for m in snap['machines']:
                if not m.get('online') or m.get('agents_ok') is False:
                    continue
                here = set()
                for s in m['sessions']:
                    k = f'{m["name"]}/{s.get("sid")}'
                    here.add(k)
                    try:
                        wait = self._look(k, m, s, now, prefs, quiet)
                    except Exception:
                        self.log(f'alerts {k[-8:]}: ' + traceback.format_exc(limit=2))
                        continue
                    if wait is not None:
                        again.append(wait)
                    self.seen.add(k)
                for k in [k for k in list(self.open) + list(self.turns) if k.startswith(m['name'] + '/') and k not in here]:
                    self.turns.pop(k, None)  # closed, dismissed or replaced
                    self._close(k, now)
                for k in [k for k in self.asked if k.startswith(m['name'] + '/') and k not in here]:
                    self._moved_on(k)  # a chat Claude started is listed only while it waits at a prompt
            listed = {m['name'] for m in snap['machines']}
            complete = not (self.app._fleet_shut or self.app.fleet.closed)
            for k, a in list(self.open.items()):
                if (complete and k.split('/')[0] not in listed) or (a['kind'] == FINISHED and now - a['at'] > FINISHED_KEEP):
                    self._close(k, now)
            self.asked = {k: w for k, w in self.asked.items() if now - w.get('seen', 0) < FORGET}
            if self.unsaved or repr((self.asked, self.open)) != before:
                self._save()
            if self.unsaved:
                again.append(SAVE_AGAIN)
            changed = repr(self.open) != shown
        if changed:
            self.app.bump()
        self._flush()
        return min(again) if again else None

    def _look(self, k, m, s, now, prefs, quiet):
        link = getattr(self.app, 'feat', None) and self.app.feat.subs.of(k)
        is_sub = (s.get('started_by') == 'chat' or bool(link and link.get('by') == 'chat')
                  or (bool(s.get('parent')) and s.get('started_by') != 'you' and not (link and link.get('by') == 'you')))
        if s.get('turn_error') or (is_sub and not prefs.get('sub_notify')):
            self._moved_on(k)
            self.turns.pop(k, None)
            self._close(k, now)
            return None
        act, active = s.get('activity'), s.get('active') or s.get('mtime') or 0
        by_chat = bool(s.get('sent')) or s.get('started_by') == 'claude'
        if act == 'needs' and by_chat and not features_mod.needs_person(s):
            act = 'quiet'  # a question for the chat that sent it
        if act == 'parked':
            return None  # a day old: not news, and not answered either
        if act == 'needs':
            self.turns.pop(k, None)
            return self._waiting(k, m, s, active, now, prefs, quiet)
        self._moved_on(k)
        if (self.open.get(k) or {}).get('kind') == ASK:
            self._close(k, now)
        if act in ('working', 'stalled'):
            t = self.turns.setdefault(k, {'since': now})
            t['since'] = min(t['since'], s.get('working_since') or now)
            t.pop('over', None)
            self._close(k, now)
            return None
        t = self.turns.get(k)
        if act != 'quiet' or not t:
            return None
        if s.get('status') in (None, 'stopped', 'done'):  # stopped, or closed: somebody did that
            del self.turns[k]
            return None
        t.setdefault('over', now)
        if now - t['over'] < ASK_WAIT:  # the next message may already be on its way in
            return ASK_WAIT - (now - t['over'])
        del self.turns[k]
        over = t['over']
        if s.get('status') == 'busy' and s.get('child_ts'):  # a command it left running kept it "working" past its reply
            over = min(over, max(active, s['child_ts']) + (m.get('skew') or 0))
        took = over - t['since']
        if took < LONG_TURN or by_chat or (is_sub and not prefs.get('sub_notify')) or quiet or not prefs['notify'][FINISHED]:
            return None
        self._tell(k, m, s, FINISHED, f'Reply finished after {lasted(took)}.', now)
        return None

    def _moved_on(self, k):
        """The chat isn't waiting now."""
        w = self.asked.get(k)
        if w and w.get('told'):
            w['left'] = True
        elif w:
            del self.asked[k]  # answered before anyone was told

    def _another(self, w, q, active, last):
        """Is this not the question `w` was told about?"""
        if q['id'] and w.get('id'):
            return q['id'] != w['id']
        if active > w['active'] + SAME:
            return True  # Claude has replied there since
        return bool(q['line'] and w.get('line') and q['line'] != w['line'] and (w.get('left') or last > w.get('last', last)))

    def _waiting(self, k, m, s, active, now, prefs, quiet):
        words, last, q, w = words_of(s), s.get('last_ts') or 0, which(s), self.asked.get(k)
        # Before delivery only a known ID change starts a fresh wait.
        if w and (w.get('told') or (w.get('id') and q['id'])) and self._another(w, q, active, last):
            w = None
            if (self.open.get(k) or {}).get('kind') == ASK:
                self._close(k, now)  # that one is answered
        if not w:
            w = self.asked[k] = {'since': now, 'active': active, 'words': words, 'last': last, 'told': False}
            if k not in self.seen and now - active > OLD_NEWS:
                w['told'] = True  # it was waiting before this server looked
        if now - w.get('seen', 0) >= SEEN_EVERY:
            w['seen'] = now
        w.pop('left', None)
        if w['told']:
            if q['id'] and q['id'] == w.get('id'):
                w['active'] = active  # Claude replied there while this prompt waits: still the same one without its id
            w.update(words=words, last=last, id=q['id'] or w.get('id'), line=q['line'] or w.get('line'))  # an entry seen before the words change is no answer
            if (self.open.get(k) or {}).get('kind') == ASK:
                self.open[k]['text'] = words
            if w.get('at') and k not in self.open and prefs['notify'][ASK]:
                alert = self._alert(m, s, ASK, words, w['at'])
                # The desktop remembers which alert IDs it already displayed.
                if w.get('alert_id'):
                    alert['id'] = w['alert_id']
                self.open[k] = alert
            return None
        w.update(active=active, words=words, last=last, id=q['id'] or w.get('id'), line=q['line'] or w.get('line'))
        if now - w['since'] < ASK_WAIT:
            return ASK_WAIT - (now - w['since'])
        if (m.get('asked') or 0) < w['since'] + ASK_WAIT:  # an older answer may be from before the person's
            self.app._poll_soon(m['name'], 0)
            return STALE_AGAIN
        if quiet:
            return None  # told when quiet hours end, if it still waits
        w['told'] = True
        if prefs['notify'][ASK]:
            w['at'] = now  # until it is dismissed
            self._tell(k, m, s, ASK, words, now)
            w['alert_id'] = self.open[k]['id']
        return None

    # ---- telling the devices
    def _alert(self, m, s, kind, text, now):
        sid, up = s['sid'], ' '.join(str((s.get('parent') or {}).get('title') or '').split())[:60]
        if up:  # a sub-chat: which chat it belongs to
            text = f'{text} Started by {up}.'
        return {'id': 'chat3-' + secrets.token_hex(16), 'kind': kind, 'machine': m['name'], 'where': m.get('label') or m['name'], 'sid': sid,
                'title': ' '.join(str(s.get('title') or 'A chat').split())[:80], 'text': text, 'at': now, 'url': f'/s/{m["name"]}/{sid}'}

    def _tell(self, k, m, s, kind, text, now):
        a = self.open[k] = self._alert(m, s, kind, text, now)
        act = getattr(getattr(self.app, 'feat', None), 'activity', None)
        if act is not None:
            try:
                act.record_alert(a)
            except Exception:
                pass
        self._out.append(lambda: self.app._push(a['title'], f'{a["where"]}: {a["text"]}', a['url'], kind, a["id"]))

    def _close(self, k, now):
        a = self.open.pop(k, None)
        if a:
            group = _group(a.get('machine'), a.get('sid'))
            if str(a.get('id')).startswith('chat3-'):
                group = a['id']
            elif not str(a.get('id')).startswith(f'{a.get("kind")}-{group}-'):
                group = f'chat-{a.get("sid")}'  # already delivered before the upgrade
            self._out.append(lambda: self.app.clear_pusher and self.app.clear_pusher(group, int(now)))

    def _flush(self):
        """What was decided goes out in the order it was decided, outside the lock: Apple can take seconds."""
        with self._send_lock:
            while self._out:
                try:
                    self._out.popleft()()
                except Exception:
                    self.log('alerts not sent: ' + traceback.format_exc(limit=2))

    def _save(self):
        try:
            self.mem.save(self._held())
            self.unsaved = False
        except OSError as e:  # what was decided is sent all the same
            if not self.unsaved:
                self.log(f'could not save alerts.json ({e}). Until it saves, a restart can send an alert again')
            self.unsaved = True

    # ---- the apps
    def listed(self):
        with self.lock:
            self.mem.open()
            return sorted((dict(a) for a in self.open.values()), key=lambda a: -a['at'])

    def view(self):
        """GET /api/alerts"""
        with self.lock:
            self.mem.need()
        p = self.app.prefs()
        return {'ok': True, 'now': self.app.clock(), 'alerts': self.listed(), 'quiet': options_mod.quiet_now(p['quiet_hours'], self.app.clock()),
                'settings': {'notify': p['notify'], 'quiet_hours': p['quiet_hours'], 'hide_alert_text': p['hide_alert_text'],
                             'sub_notify': p['sub_notify'], 'chat_notify': p['chat_notify']}}

    def post(self, body):
        """POST /api/alerts: {"dismiss": id}, or {"machine", "sid"} for whatever that chat has open (machine "-": a
        push with hidden text doesn't name it). One that is gone already was dismissed or answered somewhere else, which
        is what was asked for."""
        tid, name, sid = body.get('dismiss'), body.get('machine'), body.get('sid')
        if not isinstance(tid, str) and not (isinstance(name, str) and isinstance(sid, str)):
            raise self.HttpError(400, 'Say which alert to dismiss.')
        shut = []
        with self.lock:
            self.mem.need()
            gone = [k for k, a in self.open.items() if (a['id'] == tid if isinstance(tid, str) else
                                                        a['sid'] == sid if name == '-' else k == f'{name}/{sid}')]
            if len(gone) > 1:  # hidden link or an old alert ID shared by copies on different computers
                return {'ok': True, 'dismissed': 0}
            if gone:
                with self.mem.change(self._held):
                    for k in gone:
                        (self.asked.get(k) or {}).pop('at', None)  # it does not come back
                        shut.append((k, self.open.pop(k)))
                self.unsaved = False
                for k, a in shut:  # the phones hear of it only now that it is saved
                    self.open[k] = a
                    self._close(k, self.app.clock())
        if gone:
            self.app.bump()
            threading.Thread(target=self._flush, daemon=True).start()
        return {'ok': True, 'dismissed': len(gone)}
