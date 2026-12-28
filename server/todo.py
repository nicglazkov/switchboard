"""What a chat still needs from its user (#652): a short list per chat, shown in the apps.

A chat's agent adds, changes and closes its own items with the tool user_todo (agent/sb.py), and its helper reports requests
it finds in a finished reply. Only the person ticks, answers or dismisses one. What they did reaches the agent with their next
message (attach, for one sent from an app, and the helper's hook for one typed in a terminal) or with "Send now".

An item is only text. Nothing here runs a command or opens a link, and an item can't answer a permission prompt.

Items are kept under the chat that made them. A chat that carries on another one (Start fresh, a switch of model, waking up)
shows that one's items too, so they are never moved or copied: where() finds the newest chat."""
import json, os, re, threading
import durable
from subchats import CODEX, ACP, SID_RE, ck

FEATURE = 'todo'          # the server says it in GET /api/sessions
HELPER = 'user_todo'      # and a helper that can deliver what the person did, in its own list
OPEN_MAX = 10             # open items of a chat
TEXT_MAX, LONG_MAX = 200, 2000
DAY = 86400
KEEP, KEEP_NO = DAY, 30 * DAY  # a finished item, and one that was dismissed (so the same request in a reply doesn't come back)
CHATS_KEEP, SEEN_KEEP = 2000, 60 * DAY  # lists in all, and one whose chat no computer lists any more
PUSH_AGAIN = 60           # a helper is asked again this often if it delivered what it holds
FOUND_MAX = 5             # requests taken from one reply. None are added to a list this long, so the agent has room for its own
ENDED_MAX = 50            # finished items of a chat
SAY_MAX = 20_000          # a message with what the person did
LINK_RE = re.compile(r'https?://(?:[a-z0-9.-]+|\[[0-9a-f:.]+\])(?::\d{1,5})?(?:[/?#][^\s\\]*)?', re.I)  # (no user name and no letters that only look like others: they hide where a link goes)
# Control characters, and those that draw nothing or turn the direction of the text around
UNSEEN_RE = re.compile('[\x00-\x08\x0b-\x1f\x7f-\x9f\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u2028-\u202f\u205f-\u206f'
                       '\u2800\u3164\ufe00-\ufe0f\ufeff\uffa0\ufff0-\ufffb\ud800-\udfff\U000e0000-\U000e0fff]')
CONTROL_RE = re.compile('[\x00-\x08\x0b-\x1f\x7f-\x9f\ud800-\udfff]')  # for what the person writes: an emoji may have a joiner in it
# A space that isn't one, and room that moves the rest of a command out of sight
HIDING_RE = re.compile(r'[\u00a0\u1680\u2000-\u200a\u3000]|[ \t]{40}|\n(?:[ \t]*\n){3}')
BY_PERSON = ('done', 'answered', 'dismissed')
FULL = f"The user's list already has {OPEN_MAX} open items, so nothing was added. Close the ones they no longer need to do, or combine some, then add this one."
STOPPED = ('stopped', 'done')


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
        # {"machine/sid": {'items': [...], 'rev', 'seen'}}. An item also has 'key' while the agent hasn't been told what the
        # person did, 'job' while a message with it is on its way, and 'was', the key of something the person took back
        self.lists, self.mem = {}, durable.Memory(app.state_dir / 'todo.json', self._take)
        self.turns = {}   # {chat: when its user last wrote}, to tell what the agent added in this turn
        self.pushed = {}  # {chat: (what its helper holds, when it was sent)}
        self.clear_pending = set()
        self.pushing = {}  # {computer: a lock}: one push at a time there
        self.spawn = lambda fn: threading.Thread(target=fn, daemon=True).start()
        with self.lock:
            self.mem.open()

    def _take(self, d, status):
        good = lambda i: isinstance(i, dict) and all(isinstance(i.get(k), str) for k in ('id', 'text', 'state')) and isinstance(i.get('at'), (int, float))
        self.lists = {k: {'items': [i for i in v['items'] if good(i)], 'rev': v.get('rev') or 0, 'seen': v.get('seen') or 0}
                      for k, v in (d or {}).items() if isinstance(v, dict) and isinstance(v.get('items'), list)}

    @staticmethod
    def _kept(i, now):
        return i['state'] == 'open' or bool(i.get('key')) or now - (i.get('ended') or i['at']) < (KEEP_NO if i['state'] == 'dismissed' else KEEP)

    def _held(self):  # caller holds lock
        now, out = self.app.clock(), {}
        for k, v in self.lists.items():
            items = [i for i in v['items'] if self._kept(i, now)]
            ended = sorted((i.get('ended') or 0, n) for n, i in enumerate(items) if i['state'] != 'open' and not i.get('key'))[:-ENDED_MAX]
            if ended:
                old = {n for _, n in ended}
                items = [i for n, i in enumerate(items) if n not in old]
            if items and now - v['seen'] < SEEN_KEEP:
                out[k] = dict(v, items=items)
        if len(out) > CHATS_KEEP:
            out = dict(sorted(out.items(), key=lambda kv: -kv[1]['seen'])[:CHATS_KEEP])
        self.lists = out
        if len(self.pushed) > CHATS_KEEP:
            live = set(out)
            kept = {k: v for k, v in self.pushed.items() if k in live or now - (v[1] or 0) < SEEN_KEEP}
            if len(kept) > CHATS_KEEP:
                kept = dict(sorted(kept.items(), key=lambda kv: -(kv[1][1] or 0))[:CHATS_KEEP])
            self.pushed = kept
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
        return {**{k: i.get(k) for k in ('id', 'text', 'command', 'link', 'answer', 'at', 'reply', 'source', 'state', 'said')}, 'by': i.get('by') or 'agent', 'rev': i.get('rev') or 0,
                'blocks': bool(i.get('blocks')), 'sent': i['state'] in BY_PERSON and not i.get('key') and not i.get('job'),
                **({'command_cut': True} if i.get('cut') else {})}

    def _count(self, pairs):
        items = [i for _, i in pairs]
        opened = [i for i in items if i['state'] == 'open']
        return {'open': len(opened), 'blocking': sum(bool(i.get('blocks')) for i in opened),
                'unsent': sum(bool(i.get('key')) and not i.get('job') for i in items),
                'rev': max([self.lists[k]['rev'] for k, _ in pairs] or [0])}

    def _shown(self, pairs):
        now = self.app.clock()
        items = [i for _, i in pairs if i['state'] == 'open' or now - (i.get('ended') or i['at']) < DAY]
        return [self._view(i) for i in sorted(items, key=lambda i: (i['state'] != 'open', not i.get('blocks'), i['at'] if i['state'] == 'open' else -(i.get('ended') or 0)))]

    def _has_lists(self):
        # A busy file at startup should not require opening a checklist to recover.
        if not self.mem.loaded:
            with self.lock:
                self.mem.open()
        return bool(self.lists)

    # ---- the board
    def surface(self, machines):
        """An item the chat can't go on without is its Needs you card once it stopped. A chat that already asks keeps its one
        card, which then says which item it is about. A permission stays what it is."""
        if not self._has_lists():
            return
        heads, now = self.where(machines), self.app.clock()
        with self.lock:
            block = {}
            for k, v in self.lists.items():
                for i in v['items']:
                    if i['state'] == 'open' and i.get('blocks'):
                        at = heads.get(k, k)
                        block[at] = min(block.get(at) or i, i, key=lambda x: x['at'])
            block = {k: dict(i) for k, i in block.items()}
        for m in machines if block else ():
            for s in m.get('sessions') or []:
                i = block.get(ck(m['name'], s.get('sid')))
                if not i or s.get('status') == 'waiting' or s.get('asks') or s.get('held') or s.get('activity') not in ('quiet', 'needs'):
                    continue
                if s.get('status') in STOPPED and now - i['at'] > DAY and s['activity'] == 'quiet':
                    continue  # asleep for a day: it is in the list, and not in Needs you, like any other question
                if s['activity'] == 'quiet':
                    s.update(activity='needs', stalled=False)
                if isinstance(s.get('ask'), dict):
                    s['ask'] = dict(s['ask'], todo=i['id'])
                else:
                    s['ask'] = {'kind': 'open', 'summary': i['text'], 'source': 'todo', 'for': i['at'], 'todo': i['id']}
                s['needs'] = s.get('needs') or i['text']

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
            if n['open'] or n['unsent']:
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
        """GET /api/todo: the open items of every listed chat, those a chat waits for first."""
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
        out.sort(key=lambda c: (not c['todo']['blocking'], min(i['at'] for i in c['items'])))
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
        """POST /api/todo {machine, sid, id, do, answer?, rev?}. rev: the item's, as the app showed it."""
        key, do, said = self._chat(body.get('machine'), body.get('sid')), body.get('do'), body.get('answer')
        if do not in ('done', 'answer', 'dismiss', 'reopen') or not isinstance(body.get('id'), str):
            raise self.HttpError(400, 'Say which item, and do: done, answer, dismiss or reopen.')
        heads = self.where()
        key = heads.get(key, key)
        want = {'done': 'done', 'answer': 'answered', 'dismiss': 'dismissed'}.get(do)
        with self.lock:
            self.mem.need()
            k, i = self._find(key, heads, body['id'])
            if do == 'answer':
                if not i.get('answer'):
                    raise self.HttpError(400, "This item doesn't ask for an answer.")
                said = said.replace('\r\n', '\n').strip() if isinstance(said, str) else said
                if i['answer'] == 'yesno' and said not in ('yes', 'no'):
                    raise self.HttpError(400, 'Answer yes or no.')
                if not isinstance(said, str) or not said or len(said) > LONG_MAX or CONTROL_RE.search(said):
                    raise self.HttpError(400, f'Write an answer of up to {LONG_MAX:,} characters.')
            else:
                said = None
            if i['state'] == (want or 'open') and i.get('said') == said:
                return {'ok': True, 'item': self._view(i), 'todo': self._count(self._of(key, heads))}  # the same tap twice
            if want and i['state'] != 'open':
                raise self.HttpError(409, 'This was finished another way already.')
            if want and body.get('rev') is not None and body['rev'] != (i.get('rev') or 0):
                raise self.HttpError(409, 'The chat changed this item. Look at it again.', {'item': self._view(i)})
            if not want and (i['state'] == 'closed' or not i.get('key') or i.get('job')):
                raise self.HttpError(409, 'The chat was told already. Write to it if something changed.')
            now = self.app.clock()
            with self.mem.change(self._held):
                if want:
                    i.update(state=want, said=said, ended=now, key=f"{i['id']}:{os.urandom(3).hex()}")
                else:
                    i['was'] = i.pop('key')  # its helper may have delivered it a moment ago (told)
                    i.update(state='open', said=None)
                    i.pop('ended', None)
                self._changed(k)
            i = self._find(key, heads, body['id'])[1]
            out = {'ok': True, 'item': self._view(i), 'todo': self._count(self._of(key, heads))}
        self._after(key)
        return out

    def _after(self, key):
        self.app.bump()
        self.spawn(lambda: self.push(key))

    # ---- the agent and its helper
    def _clean(self, body, old=None):
        """The fields of an item an agent asks for, checked. old: the item it changes, whose other fields stay."""
        no, out, old = self.HttpError, {}, old or {}
        text = body.get('text', old.get('text'))
        text = UNSEEN_RE.sub('', text).strip() if isinstance(text, str) else ''
        if not text or len(text) > TEXT_MAX or '\n' in text:
            raise no(400, f'text is one short sentence of up to {TEXT_MAX} characters.')
        out['text'] = text
        cmd = body.get('command', old.get('command')) or None
        cmd = cmd.strip() if isinstance(cmd, str) else cmd  # (a line end would run it as soon as it's pasted)
        if cmd is not None and (not isinstance(cmd, str) or not cmd or len(cmd) > LONG_MAX or UNSEEN_RE.search(cmd) or HIDING_RE.search(cmd)):
            raise no(400, f"command has up to {LONG_MAX:,} characters, no control or invisible ones and no long gaps, because the user copies it as it's shown.")
        out['command'] = cmd
        link = body.get('link', old.get('link')) or None
        if link is not None and (not isinstance(link, str) or len(link) > LONG_MAX or UNSEEN_RE.search(link) or not LINK_RE.fullmatch(link)):
            raise no(400, 'link is a whole http or https address, with a plain ASCII host.')
        out['link'] = link
        out['answer'] = body.get('answer', old.get('answer')) or None
        if out['answer'] not in (None, 'yesno', 'text'):
            raise no(400, 'answer is yesno or text.')
        out['blocks'] = body.get('blocks', bool(old.get('blocks')))
        if not isinstance(out['blocks'], bool):
            raise no(400, 'blocks is true or false.')
        out['cut'] = bool(cmd) and (body.get('cut') is True if 'command' in body else bool(old.get('cut')))
        return out

    def _add(self, key, fields, by, reply=None):  # caller holds lock, inside change()
        i = dict(fields, id='t-' + os.urandom(4).hex(), by=by, at=self.app.clock(), reply=reply, state='open', said=None)
        self.lists.setdefault(key, {'items': [], 'rev': 0, 'seen': 0})
        self.lists[key]['items'].append(i)
        self.lists[key]['seen'] = self.app.clock()
        self._changed(key)
        return i

    def agent(self, body):
        """POST /api/todo/agent {from: {machine, sid}, do: add|change|close|list, ...}, from the tool user_todo. It works on the
        list of the chat it comes from only, and has no way to say that the person did something."""
        src = body.get('from') if isinstance(body.get('from'), dict) else {}
        own, do = self._chat(src.get('machine'), src.get('sid')), body.get('do')
        if do not in ('add', 'change', 'close', 'list'):
            raise self.HttpError(400, 'do is add, change, close or list.')
        heads = self.where()
        if own not in heads:  # started since its computer was last asked, or no chat at all
            self.app._session(src['machine'], src['sid'], look=True)
            heads = self.where()
        key, note = heads.get(own, own), None
        with self.lock:
            self.mem.need()
            pairs, i, moved = self._of(key, heads), None, False
            if do in ('change', 'close'):
                k, i = self._find(key, heads, body.get('id'))
                if i['state'] in BY_PERSON:
                    note = 'The user finished this one already.'
                elif do == 'change' and i['state'] != 'open':
                    raise self.HttpError(409, 'That item is closed. Add a new one.')
                elif i['state'] == 'open':
                    new = self._clean(body, i) if do == 'change' else {'state': 'closed', 'ended': self.app.clock()}
                    with self.mem.change(self._held):
                        self._update(i, new)
                        self._changed(k)
                    moved = True
            elif do == 'add':
                new = self._clean(body)
                opened = [x for x in pairs if x[1]['state'] == 'open']
                twin = next((x for x in opened if same(x[1]['text']) == same(new['text'])
                             and all(not new[f] or not x[1].get(f) or new[f] == x[1][f] for f in ('command', 'link'))), None)
                if not twin and len(opened) >= OPEN_MAX:
                    raise self.HttpError(409, FULL)
                with self.mem.change(self._held):
                    if twin:  # the same request twice is one item, as it was said last
                        self._update(twin[1], {k: v for k, v in new.items() if v or k not in ('command', 'link', 'cut')}, by='agent')
                        self._changed(twin[0])
                        i = twin[1]
                    else:
                        i = self._add(own, new, 'agent')
                moved = True
            if i:
                i = self._find(key, heads, i['id'])[1]
            tell = [i]
            if do == 'list':  # and what the user did lately: an answer to this that got lost can be asked for again
                every = [x for _, x in self._of(key, heads)]
                late = sorted((x for x in every if x['state'] in BY_PERSON and not x.get('key') and self._kept(x, self.app.clock())), key=lambda x: x.get('ended') or 0)
                tell = [x for x in every if x['state'] == 'open' or x.get('key')] + late[-10:]
            out = {'ok': True, 'items': [self._for_agent(x) for x in tell], **({'note': note} if note else {})}
            if own == key and any(x.get('key') and not x.get('job') for x in tell):  # it has heard of these now (and one that was replaced isn't it)
                for x in tell:
                    if not x.get('job'):
                        x.pop('key', None)
                self._save()
                moved = True
        if moved:
            self._after(key)
        return out

    def _update(self, i, new, **more):
        """An item as the agent has it now. rev counts what the person can see of it, so that a yes to the old words isn't one to these."""
        if any(i.get(k) != new[k] for k in ('text', 'command', 'link', 'answer', 'cut') if k in new):
            i['rev'] = (i.get('rev') or 0) + 1
            i.pop('source', None)
            i['reply'] = None
        i.update(new, touched=self.app.clock(), **more)

    @staticmethod
    def _for_agent(i):
        return {k: v for k, v in (('id', i['id']), ('state', i['state']), ('text', i['text']), ('user_said', i.get('said')), ('blocks', i.get('blocks'))) if v}

    def _remember_turn(self, own, now):
        with self.lock:
            self.turns.pop(own, None)
            self.turns[own] = now
            while len(self.turns) > 2000:
                del self.turns[next(iter(self.turns))]

    def heard(self, name, body):
        """A ping of a chat's helper (App.ping): `todo_told`, what its user did that the agent now knows; `todo_done`, a message
        that only said it's done; `todo_found`, what a finished reply asks the user to do."""
        why, now = body.get('why'), self.app.clock()
        own = ck(name, body['session_id'])
        if why == 'prompt':
            self._remember_turn(own, now)
        told, said, found = body.get('todo_told'), body.get('todo_done') is True, body.get('todo_found')
        if isinstance(told, list):
            self.told([t for t in told if isinstance(t, str)])
        if not (said and self.lists or isinstance(found, list) and found):
            return
        heads = self.where()
        if own not in heads or found and self.subs.maybe_one(name, body['session_id']):  # (a sub-chat's reply is for the chat that started it)
            found = None
        key, moved = heads.get(own, own), False
        with self.lock:
            if not self.mem.open():
                return
            pairs = self._of(key, heads)
            opened = [x for x in pairs if x[1]['state'] == 'open']
            # Only when there is no doubt what it is about. A yes may answer something else, so the agent closes that one
            if why == 'prompt' and said and len(opened) == 1 and not opened[0][1].get('answer'):
                k, i = opened[0]
                i.update(state='done', ended=now)
                i.pop('key', None)  # (it reads that message)
                self._changed(k)
                moved = True
            # what the agent put on the list itself in this turn is the better version of what its reply says
            since = self.turns.get(own, now - 3600)
            used_tool = any(i.get('by') != 'reply' and max(i['at'], i.get('touched') or 0) >= since for _, i in pairs)
            if why == 'stop' and isinstance(found, list):
                reply, offset, digest = body.get('todo_reply'), body.get('todo_offset'), body.get('todo_digest')
                if not isinstance(reply, str) or len(reply) > 128:
                    reply = None
                source = None
                if (reply and type(offset) is int and 0 <= offset < 10**15
                        and isinstance(digest, str) and re.fullmatch('[a-f0-9]{64}', digest)):
                    source = dict(machine=name, sid=body['session_id'], at=offset, digest=digest)
                for f in found[:FOUND_MAX]:
                    try:
                        new = dict(self._clean({x: f[x] for x in ('text', 'command', 'link', 'cut') if f.get(x)}), answer=None, blocks=False)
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

    # ---- what the person did, on its way to the agent
    @staticmethod
    def line(i):
        text = json.dumps(i['text'], ensure_ascii=False)
        if i['state'] == 'answered':
            return f"- {text}: the user answered {json.dumps(i['said'], ensure_ascii=False)}"
        return f"- {text}: " + {'done': 'the user did it', 'dismissed': "the user won't do it", 'open': 'open again, the user took back what you were told'}[i['state']]

    def _marks(self, key, heads):  # caller holds lock
        return [{'key': i['key'], 'line': self.line(i)} for _, i in self._of(key, heads) if i.get('key') and not i.get('job')]

    def told(self, keys):
        """The agent knows these."""
        with self.lock:
            hit, again = False, set()
            for k, v in self.lists.items():
                for i in v['items']:
                    if i.get('key') in keys and not i.get('job'):
                        i.pop('key')
                        self._changed(k)
                        hit = True
                    if i.get('was') in keys:  # taken back too late: it hears that as well
                        i.pop('was')
                        if i['state'] == 'open':
                            i['key'] = f"{i['id']}:{os.urandom(3).hex()}"
                            again.add(k)
                        self._changed(k)
                        hit = True
            if hit:
                self._save()
        if hit:
            self.app.bump()
        for k in again:
            self.spawn(lambda k=k: self.push(self.where().get(k, k)))

    def push(self, key, now=False):
        """Give a chat's helper what its agent has to be told, for the next message typed in its terminal. Also when that is
        nothing anymore. An Antigravity or OpenCode chat has no terminal: its messages all come through the server (attach)."""
        name, sid = key.split('/', 1)
        with self.pushing.setdefault(name, threading.Lock()):
            # A chat can go offline before the RPC. Keep its previous marks due
            # even when the last list item has already been removed.
            with self.lock:
                if (self.pushed.get(key) or [None])[0]:
                    self.clear_pending.add(key)
            try:
                m, s = self.app._session(name, sid)
            except self.HttpError:
                return
            if not m.get('online') or HELPER not in ((self.app.fleet.state.get(name) or {}).get('features') or []) or s.get('agent') in ACP:
                return
            heads = self.where()
            with self.lock:
                marks = self._marks(key, heads)
                had = (self.pushed.get(key) or [None])[0]
                retry_clear = key in self.clear_pending
            if not marks and not now and not had and not retry_clear:
                return
            try:
                r = self.app._call(name, {'verb': 'todo_marks', 'sid': sid, 'marks': marks}, timeout=20)
            except self.HttpError:
                with self.lock:
                    self.pushed[key] = (had or [m['key'] for m in marks], self.app.clock())
                    if not marks:
                        self.clear_pending.add(key)
                return
            with self.lock:
                self.clear_pending.discard(key)
                self.pushed[key] = ([m['key'] for m in marks], self.app.clock())
        if isinstance(r.get('told'), list) and r['told']:
            self.told([t for t in r['told'] if isinstance(t, str)])

    def tick(self):
        """After each poll: what a computer didn't take, or delivered without the server hearing of it."""
        if not self._has_lists() and not self.clear_pending:
            return
        now, heads = self.app.clock(), self.where()
        with self.lock:
            finished = {}
            for v in self.lists.values():
                for i in v['items']:
                    jid = i.get('job')
                    if jid and now - (i.get('job_at') or 0) > PUSH_AGAIN:
                        job = self.app.jobs.get(jid)
                        if job and job.get('state') in ('done', 'error'):
                            finished[jid] = dict(job)
        for jid, job in finished.items():
            self.job_done(jid, job)
        with self.lock:
            due = {heads.get(k, k) for k, v in self.lists.items() if any(i.get('key') and not i.get('job') for i in v['items'])}
            due.update(self.clear_pending)
            ready = []
            for key in due:
                had, at = self.pushed.get(key) or (None, 0)
                if now - at > PUSH_AGAIN:
                    self.pushed[key] = (had, now)
                    ready.append(key)
        for key in ready:
            self.spawn(lambda key=key: self.push(key))

    def attach(self, jid, name, plan, req):
        """A message is about to go to a chat (App._drive): what the person did on its list goes along, once."""
        field = 'text' if req.get('verb') == 'say' else 'prompt'
        sid = req.get('sid')
        if plan.get('said') and isinstance(sid, str) and req.get('verb') == 'say':
            self._remember_turn(ck(name, sid), self.app.clock())  # (Antigravity and OpenCode have no hook that says it)
        if not plan.get('said') or not isinstance(sid, str) or not isinstance(req.get(field), str) or not self._has_lists():
            return req
        if req[field].lstrip().startswith('/'):
            return req  # a command would take it for its own words
        heads = self.where()
        key = heads.get(ck(name, sid), ck(name, sid))
        with self.lock:
            marks = self._marks(key, heads)
            text, keys = req[field], set()
            for m in marks:  # as many as fit. The rest goes with the next one
                more = '\n' + m['line'] if keys else '\n\n' + self.note([m['line']])
                if len(text) + len(more) > SAY_MAX:
                    break
                text += more
                keys.add(m['key'])
            if not keys:
                return req
            try:
                with self.mem.change(self._held):
                    for _, i in self._of(key, heads):
                        if i.get('key') in keys:
                            i.update(job=jid, job_at=self.app.clock())
            except OSError as exc:
                raise self.HttpError(503, "Couldn't save checklist delivery. Nothing was sent.") from exc
        self.push(key, now=True)  # first: its helper would add them to this message once more
        return dict(req, **{field: text})

    @staticmethod
    def note(lines):
        over = '' if any(': open again, ' in x for x in lines) else ' (the list is up to date, nothing to tick or close for these)'
        return f"From the user, on this chat's checklist in Switchboard{over}:\n" + '\n'.join(lines)

    def job_done(self, jid, job):
        """Only a definite failure releases the checklist for another message."""
        if job.get('state') != 'done' and (job.get('maybe_sent') or job.get('unclear')):
            return
        with self.lock:
            hit = False
            for k, v in self.lists.items():
                for i in v['items']:
                    if i.get('job') == jid:
                        i.pop('job')
                        i.pop('job_at', None)
                        if job.get('state') == 'done':
                            i.pop('key', None)
                        self._changed(k)
                        hit = True
            if hit:
                self._save()
        if hit:
            self.app.bump()

    def send(self, body, origin, peer):
        """POST /api/todo/send: a message now, instead of with the next one. It waits for a running reply."""
        key = self._chat(body.get('machine'), body.get('sid'))
        heads = self.where()
        name, sid = heads.get(key, key).split('/', 1)
        with self.lock:
            self.mem.need()
            marks = self._marks(ck(name, sid), heads)
        if not marks:
            return {'ok': True, 'state': 'none'}
        s = self.app._session(name, sid)[1]
        if s.get('agent') == CODEX and s.get('status') not in STOPPED:
            return {'ok': True, 'state': 'next'}  # nothing can write into a running Codex chat yet (#230)
        r = self.app.message({'machine': name, 'sid': sid, 'text': 'I went through your checklist.', 'when': 'idle',
                              **{k: body[k] for k in ('device',) if k in body}}, origin, peer)
        if r.get('need') == 'terminal':
            return {'ok': True, 'state': 'next'}
        return {'ok': True, 'state': 'sent', 'job': r['job']} if r.get('job') else r
