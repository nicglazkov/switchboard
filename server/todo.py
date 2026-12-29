"""Private reminders. Only the apps read and tick them. Helpers may only add."""
import os, re, threading
import durable
from subchats import SID_RE, ck

FEATURE = 'private_todo'  # 'todo' alone also meant two-way checklists
OPEN_MAX = 10             # open items of a chat
TEXT_MAX, LONG_MAX = 200, 2000
DAY = 86400
KEEP, KEEP_NO = DAY, 30 * DAY  # a finished item, and one that was dismissed (so the same request in a reply doesn't come back)
CHATS_KEEP, SEEN_KEEP = 2000, 60 * DAY  # lists in all, and one whose chat no computer lists any more
FOUND_MAX = 5             # requests taken from one reply. None are added to a list this long, so the agent has room for its own
ENDED_MAX = 50            # finished items of a chat
LINK_RE = re.compile(r'https?://(?:[a-z0-9.-]+|\[[0-9a-f:.]+\])(?::\d{1,5})?(?:[/?#][^\s\\]*)?', re.I)  # (no user name and no letters that only look like others: they hide where a link goes)
# Control characters, and those that draw nothing or turn the direction of the text around
UNSEEN_RE = re.compile('[\x00-\x08\x0b-\x1f\x7f-\x9f\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u2028-\u202f\u205f-\u206f'
                       '\u2800\u3164\ufe00-\ufe0f\ufeff\uffa0\ufff0-\ufffb\ud800-\udfff\U000e0000-\U000e0fff]')
# A space that isn't one, and room that moves the rest of a command out of sight
HIDING_RE = re.compile(r'[\u00a0\u1680\u2000-\u200a\u3000]|[ \t]{40}|\n(?:[ \t]*\n){3}')


def same(text):
    """A request without what may differ between two ways to write it."""
    return ' '.join(re.findall(r'\w+', text.lower()))


def alike(a, b):
    """Do two items ask for the same thing? Close enough to leave the second one out when it was only found in a reply."""
    if same(a['text']) == same(b['text']) or any(a.get(k) and a.get(k) == b.get(k) for k in ('command', 'link')):
        return True
    x, y = set(same(a['text']).split()), set(same(b['text']).split())
    return bool(x and y) and len(x & y) / len(x | y) >= 0.6


class Todo:
    def __init__(self, app, dispatch, subs, http_error, log):
        self.app, self.dispatch, self.subs, self.HttpError, self.log = app, dispatch, subs, http_error, log
        self.lock = threading.RLock()  # the lists. No computer is asked while it is held
        self.lists, self.mem = {}, durable.Memory(app.state_dir / 'todo.json', self._take)
        self.turns = {}   # {chat: when its user last wrote}, to tell what the agent added in this turn
        with self.lock:
            self.mem.open()

    def _take(self, d, status):
        good = lambda i: isinstance(i, dict) and all(isinstance(i.get(k), str) for k in ('id', 'text', 'state')) and isinstance(i.get('at'), (int, float))
        self.lists = {k: {'items': [self._private(i) for i in v['items'] if good(i)], 'rev': v.get('rev') or 0, 'seen': v.get('seen') or 0}
                      for k, v in (d or {}).items() if isinstance(v, dict) and isinstance(v.get('items'), list)}

    @staticmethod
    def _private(item):
        # Discard pending deliveries and old answer content, including after a restart.
        return {k: v for k, v in item.items() if k not in
                ('key', 'job', 'job_at', 'was', 'said', 'answer', 'blocks')}

    @staticmethod
    def _kept(i, now):
        return i['state'] == 'open' or now - (i.get('ended') or i['at']) < (KEEP_NO if i['state'] == 'dismissed' else KEEP)

    def _held(self):  # caller holds lock
        now, out = self.app.clock(), {}
        for k, v in self.lists.items():
            items = [i for i in v['items'] if self._kept(i, now)]
            ended = sorted((i.get('ended') or 0, n) for n, i in enumerate(items) if i['state'] != 'open')[:-ENDED_MAX]
            if ended:
                old = {n for _, n in ended}
                items = [i for n, i in enumerate(items) if n not in old]
            if items and now - v['seen'] < SEEN_KEEP:
                out[k] = dict(v, items=items)
        if len(out) > CHATS_KEEP:
            out = dict(sorted(out.items(), key=lambda kv: -kv[1]['seen'])[:CHATS_KEEP])
        self.lists = out
        return out

    # ---- which chat an item is on
    def where(self, machines=None):
        """{chat: the newest listed chat that carries it on}, for those that aren't their own."""
        machines = self.app.fleet.snapshot()['machines'] if machines is None else machines
        rows = []
        for m in machines:
            for part in ('replaced', 'sessions'):
                rows += [(part == 'sessions', s.get('started') or 0, ck(m['name'], s['sid'])) for s in m.get(part) or [] if isinstance(s.get('sid'), str)]
        parents, heads = self.dispatch._parents(), {}
        for _, _, k in sorted(rows):
            for old in self.subs._line(k, parents):
                heads[old] = k
        return heads

    def _of(self, key, heads):
        """[(key of the list, item)] of this chat and those it carries on. caller holds lock"""
        return sorted(((k, i) for k, v in self.lists.items() if heads.get(k, k) == key for i in v['items']), key=lambda x: x[1]['at'])

    @staticmethod
    def _view(i):
        # Neutral legacy flags keep old apps from offering to send completed items.
        return {**{k: i.get(k) for k in ('id', 'text', 'command', 'link', 'at', 'reply', 'source', 'state')},
                'by': i.get('by') or 'agent', 'rev': i.get('rev') or 0,
                'blocks': False, 'sent': i['state'] != 'open',
                **({'command_cut': True} if i.get('cut') else {})}

    def _count(self, pairs):
        return {'open': sum(i['state'] == 'open' for _, i in pairs), 'blocking': 0, 'unsent': 0,
                'rev': max([self.lists[k]['rev'] for k, _ in pairs] or [0])}

    def _shown(self, pairs):
        now = self.app.clock()
        items = [i for _, i in pairs if i['state'] == 'open' or now - (i.get('ended') or i['at']) < DAY]
        return [self._view(i) for i in sorted(items, key=lambda i: (i['state'] != 'open', i['at'] if i['state'] == 'open' else -(i.get('ended') or 0)))]

    def _has_lists(self):
        # A busy file at startup should not require opening a checklist to recover.
        if not self.mem.loaded:
            with self.lock:
                self.mem.open()
        return bool(self.lists)

    # ---- the board
    def mark(self, machines):
        """`todo` on each row that has items, and what its sub-chats need as `subs.todo`. After SubChats.mark."""
        if not self._has_lists():
            return
        heads, rows = self.where(machines), {}
        with self.lock:
            grouped = {}
            for k, v in self.lists.items():
                grouped.setdefault(heads.get(k, k), []).extend((k, i) for i in v['items'])
            seen, now = False, self.app.clock()
            for m in machines:
                for s in m.get('sessions') or []:
                    key = ck(m['name'], s.get('sid'))
                    pairs = sorted(grouped.get(key, ()), key=lambda x: x[1]['at'])
                    rows[key] = (s, self._count(pairs))
                    for k in {k for k, _ in pairs}:
                        if now - self.lists[k]['seen'] > DAY:
                            self.lists[k]['seen'], seen = now, True
            if seen:
                self._save()
        for s, n in rows.values():
            if n['open']:
                s['todo'] = n
        for s, n in rows.values():
            up = s.get('parent') or {}
            over = rows.get(ck(up.get('machine'), up.get('sid'))) if n['open'] else None
            if over and isinstance(over[0].get('subs'), dict):
                over[0]['subs']['todo'] = over[0]['subs'].get('todo', 0) + n['open']

    def _save(self):  # caller holds lock; for what the server notes by itself
        try:
            self.mem.save(self._held())
        except OSError:
            self.log('could not save todo.json')

    # ---- what the apps ask
    def _chat(self, name, sid):
        if not isinstance(name, str) or name not in self.app.fleet.machines or not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise self.HttpError(400, 'Say which chat.')
        return ck(name, sid)

    def one(self, name, sid):
        """GET /api/todo/<machine>/<sid>."""
        key, snap = self._chat(name, sid), self.app.fleet.snapshot()['machines']
        heads, parents = self.where(snap), self.dispatch._parents()
        if key not in heads:
            # A stale tab must not keep showing a removed chat's reminders.
            # Keep the stored list through an outage or incomplete listing.
            machine = self.app.fleet.state.get(name) or {}
            if machine.get('online') and machine.get('agents_ok') is not False:
                return {'ok': True, 'todo': self._count([]), 'items': [], 'subs': []}
        key = heads.get(key, key)
        under = []
        for m in snap:
            for s in m.get('sessions') or []:
                k = ck(m['name'], s.get('sid'))
                link = self.subs.of(k, parents) if k != key else None
                up = link and ck(link['machine'], link['sid'])
                if link and heads.get(up, up) == key:
                    under.append((m['name'], s, k))
        with self.lock:
            self.mem.need()
            pairs = self._of(key, heads)
            subs = [{'machine': n, 'sid': s['sid'], 'title': s.get('title'), 'items': [i for i in self._shown(self._of(k, heads)) if i['state'] == 'open']}
                    for n, s, k in under]
            return {'ok': True, 'todo': self._count(pairs), 'items': self._shown(pairs), 'subs': [x for x in subs if x['items']]}

    def all(self):
        """GET /api/todo: the open items of every listed chat."""
        snap, out = self.app.fleet.snapshot()['machines'], []
        heads = self.where(snap)
        with self.lock:
            self.mem.need()
            for m in snap if self.lists else ():
                for s in m.get('sessions') or []:
                    pairs = self._of(ck(m['name'], s.get('sid')), heads)
                    items = [i for i in self._shown(pairs) if i['state'] == 'open']
                    if items:
                        out.append({'machine': m['name'], 'sid': s['sid'], 'title': s.get('title'), 'todo': self._count(pairs), 'items': items})
        out.sort(key=lambda c: min(i['at'] for i in c['items']))
        return {'ok': True, 'chats': out}

    # ---- the person
    def _find(self, key, heads, tid):  # caller holds lock
        got = next(((k, i) for k, i in self._of(key, heads) if i['id'] == tid), None)
        if not got:
            raise self.HttpError(404, "That isn't on this chat's list anymore.")
        return got

    def _changed(self, k):  # caller holds lock
        self.lists[k]['seen'] = self.app.clock()
        self.lists[k]['rev'] = max(v['rev'] for v in self.lists.values()) + 1

    def act(self, body):
        key = self._chat(body.get('machine'), body.get('sid'))
        want = {'done': 'done', 'dismiss': 'dismissed'}.get(body.get('do')) if isinstance(body.get('do'), str) else None
        if not want or not isinstance(body.get('id'), str):
            raise self.HttpError(400, 'Choose Done or Remove.')
        heads = self.where()
        key = heads.get(key, key)
        with self.lock:
            self.mem.need()
            k, i = self._find(key, heads, body['id'])
            if i['state'] == want:
                return {'ok': True, 'item': self._view(i), 'todo': self._count(self._of(key, heads))}
            if i['state'] != 'open':
                raise self.HttpError(409, 'This was finished another way already.')
            if body.get('rev') is not None and body['rev'] != (i.get('rev') or 0):
                raise self.HttpError(409, 'The chat changed this item. Look at it again.', {'item': self._view(i)})
            with self.mem.change(self._held):
                i.update(state=want, ended=self.app.clock())
                self._changed(k)
            out = {'ok': True, 'item': self._view(i), 'todo': self._count(self._of(key, heads))}
        self.app.bump()
        return out

    def _clean(self, body):
        no, out = self.HttpError, {}
        text = body.get('text')
        text = UNSEEN_RE.sub('', text).strip() if isinstance(text, str) else ''
        if not text or len(text) > TEXT_MAX or '\n' in text:
            raise no(400, f'text is one short sentence of up to {TEXT_MAX} characters.')
        out['text'] = text
        cmd = body.get('command') or None
        cmd = cmd.strip() if isinstance(cmd, str) else cmd  # (a line end would run it as soon as it's pasted)
        if cmd is not None and (not isinstance(cmd, str) or not cmd or len(cmd) > LONG_MAX or UNSEEN_RE.search(cmd) or HIDING_RE.search(cmd)):
            raise no(400, f"command has up to {LONG_MAX:,} characters, no control or invisible ones and no long gaps, because the user copies it as it's shown.")
        out['command'] = cmd
        link = body.get('link') or None
        if link is not None and (not isinstance(link, str) or len(link) > LONG_MAX or UNSEEN_RE.search(link) or not LINK_RE.fullmatch(link)):
            raise no(400, 'link is a whole http or https address, with a plain ASCII host.')
        out['link'] = link
        out['cut'] = bool(cmd) and body.get('cut') is True
        return out

    def _add(self, key, fields, by, reply=None):  # caller holds lock, inside change()
        i = dict(fields, id='t-' + os.urandom(4).hex(), by=by, at=self.app.clock(), reply=reply, state='open')
        self.lists.setdefault(key, {'items': [], 'rev': 0, 'seen': 0})
        self.lists[key]['items'].append(i)
        self.lists[key]['seen'] = self.app.clock()
        self._changed(key)
        return i

    def agent(self, body):
        noop = {'ok': True, 'items': [], 'note': 'Nothing to do.'}
        if body.get('do', 'add') not in ('add', 'add_private') or 'answer' in body or 'blocks' in body:
            return noop
        src = body.get('from') if isinstance(body.get('from'), dict) else {}
        own = self._chat(src.get('machine'), src.get('sid'))
        heads = self.where()
        if own not in heads:  # started since its computer was last asked, or no chat at all
            self.app._session(src['machine'], src['sid'], look=True)
            heads = self.where()
        new = self._clean(body)
        with self.lock:
            self.mem.need()
            pairs = self._of(heads.get(own, own), heads)
            duplicate = any(same(i['text']) == same(new['text']) and
                            all(not new[f] or new[f] == i.get(f) for f in ('command', 'link'))
                            for _, i in pairs if self._kept(i, self.app.clock()))
            added = not duplicate and sum(i['state'] == 'open' for _, i in pairs) < OPEN_MAX
            if added:
                with self.mem.change(self._held):
                    self._add(own, new, 'agent')
        if added:
            self.app.bump()
        # Identical response even for duplicates and a full list.
        return {'ok': True, 'items': [], 'note': 'Saved. No reply will come.'}

    def _remember_turn(self, own, now):
        with self.lock:
            self.turns.pop(own, None)
            self.turns[own] = now
            while len(self.turns) > 2000:
                del self.turns[next(iter(self.turns))]

    def heard(self, name, body):
        why, now = body.get('why'), self.app.clock()
        own = ck(name, body['session_id'])
        if why == 'prompt':
            self._remember_turn(own, now)
            return
        found = body.get('private_todo_found', body.get('todo_found'))
        if why != 'stop' or not isinstance(found, list) or not found:
            return
        heads = self.where()
        if own not in heads or self.subs.maybe_one(name, body['session_id']):  # (a sub-chat's reply is for the chat that started it)
            return
        key, moved = heads.get(own, own), False
        with self.lock:
            if not self.mem.open():
                return
            pairs = self._of(key, heads)
            opened = [x for x in pairs if x[1]['state'] == 'open']
            # what the agent put on the list itself in this turn is the better version of what its reply says
            since = self.turns.get(own, now - 3600)
            used_tool = any(i.get('by') != 'reply' and max(i['at'], i.get('touched') or 0) >= since for _, i in pairs)
            reply, offset, digest = body.get('todo_reply'), body.get('todo_offset'), body.get('todo_digest')
            if not isinstance(reply, str) or len(reply) > 128:
                reply = None
            source = None
            if (reply and type(offset) is int and 0 <= offset < 10**15
                    and isinstance(digest, str) and re.fullmatch('[a-f0-9]{64}', digest)):
                source = dict(machine=name, sid=body['session_id'], at=offset, digest=digest)
            for f in found[:FOUND_MAX]:
                try:
                    new = self._clean({x: f[x] for x in ('text', 'command', 'link', 'cut') if f.get(x)})
                except (self.HttpError, AttributeError, TypeError):
                    continue
                if used_tool:
                    for k, item in opened:
                        if (source and k == own and item.get('by') == 'agent' and not item.get('source')
                                and max(item['at'], item.get('touched') or 0) >= since
                                and all(item.get(field) == new.get(field) for field in ('text', 'command', 'link'))):
                            item.update(reply=reply, source=source)
                            self._changed(k)
                            moved = True
                    continue
                if len(opened) < FOUND_MAX and not any(alike(new, i) for _, i in pairs if self._kept(i, now)):
                    item = self._add(own, new, 'reply', reply)
                    if source:
                        item['source'] = source
                    pairs.append((own, item))
                    opened.append(pairs[-1])
                    moved = True
            if moved:
                self._save()
        if moved:
            self.app.bump()
