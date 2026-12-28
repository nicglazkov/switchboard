"""Short lived voice turns. Speech stays on the device. Never log inputs or exceptions."""
import hashlib
import re
import secrets
import threading
import time


def key(s):
    return ' '.join(s.casefold().replace('-', ' ').replace('_', ' ').split())


def plain(s):
    return isinstance(s, str) and bool(re.fullmatch(r"[\w .,?'’-]{1,140}", s)) and not re.search(
        r"(?i)\b(token|secret|password|passphrase|api key|bearer|https?|www)\b|\.\S|--|\S{32}|\d{7}", s)


def harmless(q):
    if (not q.get('id') or q.get('agent') != 'claude' or q.get('cut') or q.get('hidden')
            or q.get('by') is not None or q.get('note') is not None):
        return {}
    if (q.get('kind') == 'permission' and q.get('title') == 'Read a file' and q.get('line') == 'README.md'
            and q.get('tool', 'Read') == 'Read' and not q.get('more')
            and q.get('choices') == ['allow', 'deny'] and q.get('questions') is None
            and q.get('detail') == [{'name': 'file_path', 'value': 'README.md'}]):
        return {'allow once': {'choice': 'allow'}, 'deny': {'choice': 'deny'}}
    if (q.get('kind') != 'question' or q.get('tool', 'AskUserQuestion') != 'AskUserQuestion'
            or q.get('title') != 'Claude has a question' or q.get('choices') != ['answer']
            or q.get('detail') != [] or len(q.get('questions') or []) != 1):
        return {}
    item = q['questions'][0]
    options = item.get('options') or []
    if (item.get('multi') or item.get('header') not in (None, '', 'Color', 'Colour', 'Theme', 'Style')
            or item.get('question') != q.get('line') or q['line'] not in ('Which color?', 'Which colour?', 'Which theme?', 'Which style?')
            or not 2 <= len(options) <= 4 or any(o.get('description') for o in options)):
        return {}
    labels = [o['label'] for o in options]
    if len(set(labels)) != len(labels) or not set(labels) <= set('Blue Green Orange Red Purple Yellow Black White Light Dark System Compact Roomy'.split()):
        return {}
    return {word: {'choice': 'answer', 'answers': [{'pick': [i]}]}
            for i, n in enumerate(['one', 'two', 'three', 'four'][:len(options)])
            for word in (n, str(i+1), 'option '+n, 'option '+str(i+1))}


def reply(say, **extra):
    return dict(ok=True, say=say, **extra)


class Voice:
    def __init__(self, app, clock=time.monotonic):
        self.app, self.clock = app, clock
        self.lock, self.tickets = threading.Lock(), {}

    def keep(self, owner, data, say, seconds=45, **extra):
        token = secrets.token_urlsafe(24)
        with self.lock:
            if len(self.tickets) >= 512:
                return reply('Voice is busy. Try again shortly.')
            self.tickets[token] = (owner, self.clock() + seconds, data)
        return reply(say, ticket=token, **extra)

    def post(self, body, origin, peer, ua):
        try:
            return self.turn(body, origin, peer, ua)
        except Exception:
            return reply('I could not confirm what happened. Check the chat before trying again.')

    def turn(self, body, origin, peer, ua):
        owner = (origin, peer, body['session'])
        if not isinstance(owner[2], str) or not re.fullmatch('[A-Za-z0-9_-]{16,80}', owner[2]):
            return reply('Open voice again.')
        text = body.get('text', '').strip()
        if len(text) > 4000 or not text.isprintable():
            return reply('Try a shorter message.')
        word = text.lower().rstrip('?.!')
        # Lowercasing can expand one character into two. Capture message offsets
        # in the original text so no leading character gets dropped.
        token = body.get('ticket')
        with self.lock:
            self.tickets = {k: v for k, v in self.tickets.items() if v[1] > self.clock() and (token or v[0] != owner)}
            item = self.tickets.get(token)
            if token and (not item or item[0] != owner):
                return reply('That request expired or was already used.')
            if token and (not item[2].get('watch') or word in ('cancel', 'no', 'stop')):
                del self.tickets[token]
        if word in ('cancel', 'no', 'stop'):
            return reply('Cancelled.')
        if token and item[2].get('watch'):
            result = self.watch(owner, token, item[2])
            if not result.get('watch'):
                with self.lock:
                    self.tickets.pop(token, None)
            return result
        if token:
            action = item[2]
            if body.get('heard') is not True:
                return reply('Nothing sent. Listen to the question first.')
            if action.pop('follow', False):
                if not word or word == 'yes':
                    return reply('Nothing sent.')
                if re.match(r'(tell|ask|message|send to|which chats|who needs|read the question|start work|go check) ', word):
                    return self.turn(dict(session=owner[2], text=text), origin, peer, ua)
                return self.confirm(owner, dict(action, text=text), 'Send this reply')
            if 'ask' in action and 'answer' not in action:
                chosen = harmless(action['ask']).get(word)
                if not chosen:
                    return reply('Nothing sent. Answer in the chat.')
                action['answer'] = chosen
                if chosen['choice'] == 'answer':
                    option = action['ask']['questions'][0]['options'][chosen['answers'][0]['pick'][0]]
                    return self.confirm(owner, action, 'Choose ' + option['label'])
                return self.confirm(owner, action, 'Allow once' if word == 'allow once' else 'Deny')
            if word != 'yes':
                return reply('Nothing sent. Say the request again.')
            return self.apply(owner, action, origin, peer, ua)

        board = self.app.fleet.snapshot()['machines']
        chats = self.chats(board)
        if re.fullmatch(r'(?:which|what) chats? (?:need|needs|are waiting for) me|what needs (?:me|my attention)|who needs me', word):
            needed = [self.label(c) for c in chats if c.get('activity') in ('held', 'needs')
                      or (not c.get('activity') and (c.get('asks') or c.get('status') == 'waiting'))]
            partial = not board or any(not m.get('online') or m.get('sessions') is None for m in board)
            if not needed:
                return reply("I couldn't check every computer. Check the board." if partial else 'No chats need you right now.')
            more = f' And {len(needed) - 5} more.' if len(needed) > 5 else ''
            if partial:
                more += " I couldn't check every computer."
            return reply('Needs you. ' + '. '.join(needed[:5]) + '.' + more, listen=True)
        m = re.fullmatch(r'(?:please )?(?:go )?(?:check|look)(?: on| at)? (?:the )?(?:ci|c i|build|tests) (?:for|in|on) (.+)', word)
        if m:
            return self.project(owner, m[1], text)
        m = re.fullmatch(r'(?:start work|start a chat|start) (?:in|for|on) (.+?) (?:to|and) (.+)', text, re.I)
        if m:
            return self.project(owner, m[1], m[2])
        question = re.fullmatch(r'(?:read(?: out)? (?:the )?(?:question|request) (?:in|from|for)|what is) (.+?)(?: asking)?', word)
        send = re.fullmatch(r'(?:tell|ask|message|send to) (.+?) (?:to|that|saying) (.+)', text, re.I)
        if not question and not send:
            return reply('Try “Which chats need me?” or “Tell Atlas to check the tests.”')
        name = (question or send)[1]
        matches = self.matches(chats, name)
        if len(matches) != 1:
            return self.clarify(matches)
        c = matches[0]
        action = dict(name=name, chat=self.identity(c), label=self.label(c))
        if action['label'] == 'a chat with a private title':
            return reply('Open that chat on screen.')
        if question:
            q = self.ask(c)
            allowed = harmless(q)
            if not q:
                return reply('I found no single question to read. Check the chat.')
            if not allowed:
                return reply('Check the details and click to answer in ' + action['label'] + '.')
            action['ask'] = q
            line = 'Read the project readme? Say allow once or deny.'
            if 'deny' not in allowed:
                line = q['line'] + ' ' + ' '.join(f"Option {i+1}, {o['label']}." for i, o in enumerate(q['questions'][0]['options']))
            return self.keep(owner, action, action['label'] + '. ' + line)
        if c.get('status') == 'waiting' or c.get('asks'):
            return reply('Answer the open question first.')
        action['text'] = send[2]
        return self.confirm(owner, action, 'Send this message')

    @staticmethod
    def matches(chats, name):
        return [c for c in chats if key(name) in (key(c['title']), key(c['title'] + ' on ' + c['machine']),
                                                  key(c['title'] + ' on ' + c['computer']))]

    def chats(self, board=None):
        names = self.app.names()
        rows = []
        for m in (board if board is not None else self.app.fleet.snapshot()['machines']):
            for c in m.get('sessions') or []:
                title = names.get(f"{m['name']}/{c.get('sid')}") or c.get('title')
                if c.get('sid') and title and not c.get('archived'):
                    rows.append(dict(c, title=title, machine=m['name'], computer=m.get('label') or m['name']))
        return rows

    @staticmethod
    def identity(c):
        return tuple(c.get(k) for k in ('machine', 'sid', 'title', 'folder', 'agent', 'account'))

    @staticmethod
    def label(c):
        computer = c['computer'] if plain(c['computer']) else c['machine']
        return c['title'] + ' on ' + computer if plain(c['title']) and plain(computer) else 'a chat with a private title'

    def clarify(self, rows):
        if not rows:
            return reply('I could not find that name. Nothing sent.')
        if len({key(self.label(c)) for c in rows}) != len(rows):
            return reply('More than one has that name on the same computer. Choose it on screen.')
        return reply('Which one? ' + '. '.join(self.label(c) for c in rows[:4]) + '. Repeat the request with the computer name.', listen=True)

    def projects(self, name):
        rows = [dict(title=p['name'], machine=c['machine'], computer=c.get('label') or c['machine'],
                     folder=c['folder'], project=p['id'])
                for p in self.app.feat.projects.view()['projects'] for c in p['copies']]
        return self.matches(rows, name)

    def project(self, owner, name, text):
        rows = self.projects(name)
        if len(rows) != 1:
            return self.clarify(rows)
        c = rows[0]
        return self.confirm(owner, dict(project=c, name=name, label=self.label(c), text=text), 'Start a new chat')

    def confirm(self, owner, action, what):
        if not plain(action['label']) or action['label'] == 'a chat with a private title' or action.get('text', '').lstrip().startswith(('/', '!')):
            return reply('Open the chat to do that.')
        return self.keep(owner, action, f"{what} in {action['label']}? Say yes or no.", confirm=True)

    def ask(self, c):
        asks = self.app.get('/api/asks/{machine}/{sid}'.format(**c))['asks']
        return asks[0] if len(asks) == 1 else {}

    def apply(self, owner, a, origin, peer, ua):
        stale = reply('That changed. Nothing sent.')
        sid = None
        if 'project' in a:
            c = a['project']
            if self.projects(a['name']) != [c] or self.projects(a['label']) != [c]:
                return stale
            result = self.app.post('/api/new', dict(machine=c['machine'], folder=c['folder'], prompt=a['text']), ua, peer=peer)
        else:
            chats = self.chats()
            matches = self.matches(chats, a['name'])
            if len(matches) != 1 or self.identity(matches[0]) != a['chat']:
                return stale
            c = matches[0]
            if self.label(c) != a['label'] or self.matches(chats, a['label']) != [c]:
                return stale
            sid = c['sid']
            target = dict(machine=c['machine'], sid=sid)
            if 'answer' in a:
                if self.ask(c) != a['ask']:
                    return stale
                result = self.app.answer(dict(target, id=a['ask']['id'], **a['answer']), origin, peer)
            else:
                if c.get('asks') or c.get('status') == 'waiting':
                    return stale
                result = self.app.message(dict(target, text=a['text'], when='idle', id=secrets.token_hex(12), voice=True), origin, peer)
        if not result.get('ok') or result.get('already'):
            return reply('Check the chat. I could not confirm delivery.')
        data = dict(watch=True, job=result.get('job'), machine=c['machine'], sid=sid, label=a['label'], last=c.get('last_ts'),
                    answered=a.get('ask', {}).get('id'))
        return self.keep(owner, data, 'Sent. I’ll check for a reply.', 900, watch=True)

    def watch(self, owner, token, data):
        if data['job']:
            job = self.app.job('server', data['job'])
            if job.get('machine') != data['machine']:
                return reply('The computer changed. Check the chat.')
            if job.get('maybe_sent'):
                return reply('The request may have arrived. Check the chat before trying again.')
            if job['state'] == 'error':
                return reply('The request failed. Check the chat.')
            if job['state'] != 'done':
                return reply('', watch=True, ticket=token)
            data = dict(data, sid=job.get('sid') or data['sid'])
        for c in self.chats():
            if (c['machine'], c['sid']) != (data['machine'], data['sid']):
                continue
            if (c.get('status') == 'waiting' or c.get('asks')) and (
                    not data['answered'] or self.ask(c).get('id') != data['answered']):
                return reply(data['label'] + ' needs you.', listen=True)
            if (c.get('status') in ('idle', 'done', 'stopped') and not c.get('turn_open')
                    and c.get('last_ts') and c['last_ts'] != data['last']):
                rows = self.app.get('/api/transcript/{machine}/{sid}'.format(**c)).get('items', [])
                if rows and rows[-1].get('k') == 'note' and rows[-1].get('what') == 'turn':
                    rows = rows[:-1]
                if rows and data['last'] and rows[-1].get('ts') and rows[-1]['ts'] <= data['last']:
                    break
                if rows and rows[-1].get('what') == 'error':
                    return reply(data['label'] + ' reported an error. Check the chat.')
                if rows and rows[-1].get('k') == 'text':
                    text = rows[-1]['text']
                    line = data['label'] + ' replied. ' + (text if plain(text) else 'The answer is in the chat.')
                    label = self.label(c)
                    if plain(label) and len(self.matches(self.chats(), label)) == 1:
                        action = dict(follow=True, chat=self.identity(c), name=label, label=label)
                        return self.keep(owner, action, line + ' What should I say back?')
                    return reply(line)
            break
        return reply('', watch=True, ticket=token)


LONG = 19_000       # a message is at most 20,000 characters, so a longer one goes as a file
LONGEST = 400_000   # hours of talking


def mode(app, body, HttpError):
    """POST /api/voice_mode {machine, sid, id, op: on | off | next, text?, heard?, cut?, more?, message_id?, typed?}: a spoken conversation with a chat.
    `on` holds for 90 seconds and is renewed while it's open. `next` comes right before each spoken message and gives back `send`,
    the text to send: the same words, or the start of a very long message with the whole of it in a file on that computer.
    hidden: false: that computer can't tell the agent, so the chat goes on without the short spoken answers."""
    name, sid = app._answerable(body, asleep_ok=True)
    op, text = body.get('op'), body.get('text')
    if op not in ('on', 'off', 'next') or not re.fullmatch(r'[0-9a-f]{32}', str(body.get('id'))):
        raise HttpError(400, 'bad conversation')
    heard = body.get('heard') or ''
    if not isinstance(heard, str):
        raise HttpError(400, 'bad heard text')
    mid = body.get('message_id')
    if mid is not None and (op != 'next' or not isinstance(mid, str) or not re.fullmatch(r'[A-Za-z0-9_-]{8,64}', mid)):
        raise HttpError(400, 'bad message id')
    if op == 'next' and (not isinstance(text, str) or not text.strip() or len(text) > LONGEST):
        raise HttpError(400, 'That is too long for one message.' if isinstance(text, str) and text.strip() else 'Say something first.')

    def prompt(path):
        if not path:
            return text
        start = text[:1500].rsplit(' ', 1)[0]
        return (f'I talked for a long time, so all of my words are in this file: {path}\n'
                f'Read the whole file before you answer. It is {len(text.split())} words and starts like this:\n\n{start}')

    def prepare():
        path = None
        if op == 'next' and len(text) > LONG:
            path = app.upload({'machine': [name], 'name': ['spoken-message.txt']}, text.encode())['path']
        known = 'voice_turn' in ((app.fleet.state.get(name) or {}).get('features') or [])
        if known:
            req = {'verb': 'voice_mode', 'sid': sid, 'id': body['id'], 'op': op}
            if op == 'next':
                req.update(message_id=mid, typed=body.get('typed') is True, text=prompt(path), heard=heard[-2000:],
                           cut=body.get('cut') is True, more=body.get('more') is True)
            app._call(name, req, timeout=10)
        return {'path': path, 'hidden': known}

    # Keep the upload path and a digest, never the transcript. A retry must not re-arm a used note.
    if mid:
        rid = hashlib.sha256(f'voice:{name}:{sid}:{mid}'.encode()).hexdigest()[:32]
        prepared = app.once(rid, prepare, 'voice-turn', body)
    else:
        prepared = prepare()
    return dict(ok=True, hidden=prepared['hidden'], **({'send': prompt(prepared['path'])} if op == 'next' else {}))
