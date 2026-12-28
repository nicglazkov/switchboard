"""Short lived voice turns. Speech stays on the device. Never log inputs or exceptions."""
import copy
import hashlib
import re
import secrets
import threading
import time
import unicodedata


def key(s):
    return ' '.join(unicodedata.normalize('NFC', s.casefold()).replace('-', ' ').replace('_', ' ').split())


def plain(s):
    return isinstance(s, str) and bool(re.fullmatch(r"[\w .,?'’-]{1,140}", s)) and not re.search(
        r"(?i)\b(token|secret|password|passphrase|api key|bearer|https?|www)\b|\.\S|--|\S{32}|\d{7}", s)


def spoken_reply(text):
    """A short answer from a watched chat, never a command or numbered list."""
    return (plain(text) and not PRIVATE.search(text) and len(text.split()) <= 32
            and len(re.split(r'[.?!]\s+(?=\S)', text)) <= 2
            and not re.search(r'^\s*(?:- |\d+\. )|_', text))


FILLER = set('uh um uhm er ah oh hmm hm well so like actually hey'.split())
YES = set("yes yeah yep yup yea ya sure absolutely definitely certainly ok okay alright fine perfect great cool totally please "
          "affirmative correct uhhuh mhm mmhm mmhmm".split())
YES_LINES = ('please do', 'go right ahead', 'you got it', 'yes indeed', 'please go ahead', 'go ahead', 'do it', 'do that', 'go for it', 'sounds good', 'sounds great', 'sounds good to me', 'fine by me', 'fine with me', 'sure thing', 'not a problem', 'uh huh', 'mm hm',
             'mm hmm', 'of course', 'start it', 'send it', 'open it',
             'wake it', 'make it so', 'why not', 'no problem', 'lets go', 'lets do it', 'lets do that', 'thats fine', 'thats good',
             'that works', 'works for me', 'im sure', 'thats right', 'i guess', 'i think so', 'by all means', 'be my guest', 'for sure',
             'you bet', 'all right', 'i would', 'i do', 'start the chat', 'start a chat', 'start a new chat', 'start one')
NO_LINES = ('not now', 'not yet', 'not really', 'not right now', 'never mind', 'nevermind', 'forget it', 'forget that', 'cancel that',
            'cancel it', 'stop that', 'leave it', 'skip it', 'hold off', 'dont', 'do not', 'dont do it', 'dont do that',
            'dont start it', 'dont send it', 'no way', 'id rather not', 'maybe later', 'later', 'do it later', 'not today', 'i dont think', 'id say no', 'i cant', 'cant', 'i wont', 'i dont want to', 'i dont want that')
NO = set('no nope nah not cancel stop negative never skip'.split())
MILD = set('great perfect cool fine please correct totally good'.split())  # a yes only when nothing follows
UNSURE_LINES = ('not sure', 'im not sure', 'i dont know', 'dont know', 'dunno', 'i dunno', 'no idea', 'what do you mean', 'say that again',
                'say it again', 'come again', 'what was the question', 'what did you say', 'repeat that', 'repeat the question',
                'let me think', 'hold on', 'one second', 'one moment', 'give me a second', 'i didnt hear you', 'i didnt hear that', 'sorry what')
UNSURE = set('maybe perhaps possibly what huh pardon sorry why repeat wait'.split())
SOFT = set('it that this thanks thank you i a the there now then just so me for one new chat right very much really too'.split())


# After a yes these change what was agreed to, so the question is asked again with them in it.
CAREFUL = set('no not dont cant wont never stop wait later tomorrow tonight if unless until after when before once except only instead'.split())

# "Sure, go ahead and start it" and "yes, that would be great" only agree again.
AGREES = re.compile(
    r"(?:please )?(?:(?:you (?:can|could|should|may)|lets|i want to|id to|to) )?(?:go ahead and )?"
    r"(?:you (?:can|could|should|may)|(?:go (?:right )?ahead|do|start|open|send|wake)(?: it| that| one| (?:a |the )?(?:new )?chat)?"
    r"|(?:that|this|it) (?:would be|is|sounds) (?:good|great|nice|awesome|perfect|fine)"
    r"|(?:that|this|it) works|(?:thatd be|thats|sounds) (?:good|great|nice|awesome|perfect|fine)"
    r"|(?:i want|i would|id|i would love|id love)(?: to| that| it)?|by all means)"
    r"(?: to me| for me| right now| now)?(?: please| thanks| thank you)?")
ALSO = {'check', 'compare', 'include', 'add', 'explain', 'show', 'tell', 'find', 'run', 'test', 'write', 'look', 'list', 'make', 'update', 'what', 'how'}


def answered(text):
    """What a spoken reply to "Start it?" means: ('yes' | 'no' | 'unsure' | None, what was said beyond that).
    Someone says "sure, go ahead", hardly ever the one word yes. A word that isn't known never counts as a yes."""
    spoken = re.findall(r"\S+", text)
    words = [re.sub(r"[^\w]", '', w.casefold()) for w in spoken]
    if ' '.join(words) in ('uh huh', 'mm hm', 'mm hmm'):
        return 'yes', ''
    kept = [(w, i) for i, w in enumerate(words) if w and w not in FILLER]
    if not kept:
        return 'unsure' if spoken else None, ''

    def lead(words, lines, single):
        """How many words at the start say this, without the small words after them."""
        n = sure = 0
        while n < len(words):
            line = max((len(x.split()) for x in lines if words[n:n + len(x.split())] == x.split()), default=0)
            if line or words[n] in single:
                n += line or 1
                sure = n
            elif n and words[n] in SOFT:
                n += 1
            else:
                break
        return n if n == len(words) else sure  # "yes, I want" keeps its "I"
    if [w for w, _ in kept[:2]] in (['i', 'said'], ['i', 'say']) and len(kept) > 2:
        kept = kept[2:]
    words = [w for w, _ in kept]
    found = [(lead(words, lines, single), kind) for kind, lines, single in
             (('unsure', UNSURE_LINES, UNSURE), ('no', NO_LINES, NO), ('yes', YES_LINES, YES))]
    n, kind = max(found, key=lambda x: x[0])
    if not n:
        return None, text.strip()
    joins = 0
    while n + joins < len(words) and words[n + joins] in ('and', 'but', 'also', 'or', 'then'):
        joins += 1
    rest = words[n + joins:]
    if not rest:
        return ('unsure' if joins and kind == 'yes' else kind), ''
    if kind == 'no' and set(words[:n]) & {'not', 'dont', 'never', 'cant', 'wont', 'stop', 'cancel', 'skip'}:
        return 'unsure', ''
    if kind == 'yes':
        # "Sure, not now" and "yes, but wait" take the careful half.
        no, unsure = lead(rest, NO_LINES, NO), lead(rest, UNSURE_LINES, UNSURE)
        if unsure < len(rest) and rest[0] in ('what', 'why', 'sorry', 'repeat', 'huh', 'pardon'):
            unsure = 0  # "yes, and what it costs" adds to the request
        if no or unsure:
            return ('no' if no == len(rest) else 'unsure'), ''
        if set(words[:n]) <= MILD | SOFT or CAREFUL & set(rest):
            return None, text.strip()
        # A qualification is not consent. Only explicit additions and a
        # destination that change() can resolve may travel with an assent.
        if 'but' in words[n:n + joins] or 'or' in words[n:n + joins]:
            return 'unsure', ''
        if set(rest) & {'cancel', 'hold', 'maybe', 'unsure', 'perhaps', 'pause', 'skip', 'delay', 'first', 'but', 'kidding', 'joking', 'forget', 'nevermind', 'reconsider'}:
            return 'unsure', ''
        if AGREES.fullmatch(' '.join(rest)):
            return 'yes', ''
        if rest[0] in ('what', 'how') and (len(rest) == 1 or rest[1] in {
                'do', 'does', 'did', 'would', 'should', 'can', 'could', 'will', 'is', 'are', 'about', 'if'}):
            return 'unsure', ''
        addition = rest[0] in ALSO and (joins or {'too', 'also'} & set(rest) or rest[-2:] == ['as', 'well'])
        if not addition and rest[0] not in ('on', 'with', 'use', 'using'):
            return 'unsure', ''
    return kind, ' '.join(spoken[kept[n + joins][1]:])


SECRET = re.compile(r"(?i)\b(token|secret|password|passphrase|api key|bearer)\b|\S{32}|\d{7}")


PRIVATE = re.compile(
    r"(?i)\b(?:api[-_ ]?key|access[-_ ]?key|private[-_ ]?key|password|passcode|secret|token|bearer|"
    r"pin (?:is|code|number)|(?:verification|login|security|access|auth) code|recovery code|one[- ]time code|confidential|do not read aloud|don['’]t read aloud)\b"
    r"|\b(?:pin|code)\b\s*(?:is\s+|[:#-]\s*)?\d|\bkey\b\s*(?:is\s+|:)"
    r"|(?:sk-|gh[pousr]_|github_pat_|AKIA|xox[baprs]-)[\w-]{5,}|@\S+\.\w+"
    r"|(?:\d[ -]?){7}|(?:^|\s)(?:/|~/|[a-z]:\\)\S+"
    r"|(?:^|[.!?]\s+)(?:(?:git|npm|sudo|curl|pip|python3?|echo|cd|cargo|ssh|docker)(?!\s+(?:is|was|has|can)\b)|(?-i:export|import|return|def|let|const))\s"
    r"|(?:^|[\s(\x22'\[])(?:[a-z]:|~|[\w.-]*)[/\\]\S+"
    r"|[={}`]|;\s*$|\w_\w|\w+://|\$[a-z_]")


def aloud(text, most=70):
    """The start of an answer as it can be said: whole sentences of prose, no code, lists, links or anything like a key.
    ('', False) when there is none, and whether something was left out."""
    if re.search(r"(?i)\b(?:confidential|do not read aloud|don['’]t read aloud)\b", text):
        return '', True
    prose, left, fence = [], False, False
    for line in text.splitlines():
        line = line.strip()
        if line.startswith(('```', '~~~')):
            fence, left = not fence, True
            continue
        if fence or re.match(r'(?:[-+*•>#|]|\d+[.)]\s|<)', line) or '|' in line:
            left = left or bool(line)
            continue
        if re.match(r'(?i)(?:git|npm|sudo|curl|pip|python3?|echo|cd|cargo|ssh|docker)(?!\s+(?:is|was|has|can)\b) ', line):
            left = True
            continue
        prose.append(line)
    said = ' '.join(' '.join(prose).split())
    said = re.sub(r'!?\[([^\]]*)\]\([^)]*\)', r'\1', said)
    out, n = [], 0
    for sentence in re.split(r'(?<=[.?!])\s+', said):
        if not sentence:
            continue
        if PRIVATE.search(sentence):
            left = True
            continue
        sentence = re.sub(r'[*_~]{1,3}(?=\S)|(?<=\S)[*_~]{1,3}', '', sentence)
        if SECRET.search(sentence) or re.search(r'`|https?:|www\.|\S/\S+/|\w\(', sentence):
            left = True
            continue
        n += len(sentence.split())
        if n > most:
            left = True
            break
        out.append(sentence)
    return ' '.join(out), left


def harmless(q):
    if (not q.get('id') or q.get('agent') != 'claude' or q.get('cut') or q.get('hidden')
            or q.get('by') is not None or q.get('note') is not None):
        return {}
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


AGENTS = {'claude': 'Claude Code', 'codex': 'Codex', 'antigravity': 'Antigravity',
          'opencode': 'OpenCode', 'copilot': 'GitHub Copilot'}


class Voice:
    def __init__(self, app, clock=time.monotonic):
        self.app, self.clock = app, clock
        self.lock, self.tickets = threading.Lock(), {}

    def keep(self, owner, data, say, seconds=None, replacing=None, **extra):
        seconds = seconds or (300 if owner[3] else 45)  # a person may think about it
        token = secrets.token_urlsafe(24)
        with self.lock:
            if replacing:
                current = self.tickets.get(replacing)
                if not current or current[0] != owner or current[1] <= self.clock():
                    return reply('That request expired or was already used.', keep=owner[3])
                del self.tickets[replacing]
            if owner[3]:
                self.tickets = {k: v for k, v in self.tickets.items() if v[0] != owner}
            if len(self.tickets) >= 512:
                return reply('Voice is busy. Try again shortly.', keep=True)
            self.tickets[token] = (owner, self.clock() + seconds, data)
        return reply(say, ticket=token, **extra)

    def post(self, body, origin, peer, ua):
        try:
            return self.turn(body, origin, peer, ua)
        except Exception:
            return reply('I could not confirm what happened. Check the chat before trying again.', keep=True)

    def turn(self, body, origin, peer, ua):
        board_mode = body.get('op') == 'board'
        owner = (origin, peer, body.get('session'), board_mode)
        if not isinstance(owner[2], str) or not re.fullmatch('[A-Za-z0-9_-]{16,80}', owner[2]):
            return reply('Open voice again.')
        if not isinstance(body.get('text', ''), str) or (body.get('ticket') is not None and not isinstance(body['ticket'], str)):
            return reply('Open voice again.')
        text = body.get('text', '').strip()
        if len(text) > (LONGEST if board_mode else 4000) or not text.isprintable():
            return reply('Try a shorter message.', keep=True)
        if not text and not body.get('ticket'):
            # A silent poll needs a ticket. Never clear pending words on empty input.
            return reply('What would you like to do?')
        word = text.lower().rstrip('?.!')
        if board_mode and (len(text) <= 500 or word.startswith('please start ')):
            polite = re.sub(r'^please +', '', word)
            if self.command(polite):
                word = polite
                text = re.sub(r'^please +', '', text, flags=re.I)
        # Lowercasing can expand one character into two. Capture message offsets
        # in the original text so no leading character gets dropped.
        token = body.get('ticket') or None
        dismiss = board_mode and word in ('never mind', 'nevermind', 'forget it', 'forget that')
        repeat = board_mode and word in ('what did it say', 'what did they say', 'say that again', 'repeat that')
        if board_mode and word in ('stop talking', 'end voice', 'go back', 'back to the board'):
            with self.lock:
                self.tickets = {k: v for k, v in self.tickets.items() if v[0] != owner}
            return reply('Back on the board.', end=word in ('stop talking', 'end voice'))
        with self.lock:
            self.tickets = {k: v for k, v in self.tickets.items() if v[1] > self.clock() and (token or v[0] != owner)}
            item = self.tickets.get(token)
            if token and (not item or item[0] != owner):
                return reply('That request expired or was already used.', keep=board_mode)
            if token and not text and not item[2].get('watch'):
                return reply('I didn’t hear an answer. Please say it again.', keep=True, ticket=token)
            means, more = answered(text) if token and not item[2].get('watch') and not item[2].get('follow') else (None, '')
            if token and item[2].get('watch') and board_mode:
                if dismiss or word in ('cancel', 'no', 'stop', 'stop working', 'cancel that'):
                    del self.tickets[token]
                    return reply('I stopped checking for a reply. The work may still be running. To stop it, open the chat and say stop.')
                if repeat:
                    return reply('I’m still waiting for the reply.', watch=True, ticket=token)
            # Keep the original valid during a status lookup. A cancellation or
            # answer in the meantime wins over the delayed replacement.
            revisit = (board_mode and token and not item[2].get('watch') and
                       (repeat or (not item[2].get('follow') and self.running(word))))
            if token and not revisit and (not item[2].get('watch') or word in ('cancel', 'no', 'stop')):
                del self.tickets[token]
        if dismiss:
            return reply('Cancelled.' if token else 'Nothing pending.')
        if board_mode and not token and word in ('stop', 'stop working', 'cancel that'):
            return reply('To stop work, say open and the chat name. Once you’re in that chat, say stop.')
        if repeat and not token:
            return reply('I don’t have a reply to repeat. Say open, then the chat name.')
        if (word in ('cancel', 'no', 'stop') or (board_mode and token and word in ('cancel that', 'stop working'))
                or (means == 'no' and not more)):
            return reply('Cancelled.')
        if token and item[2].get('watch'):
            if board_mode and word:
                if self.running(word):
                    return reply(self.running_summary(self.app.fleet.snapshot()['machines']), watch=True, ticket=token)
                if self.command(word):
                    return self.turn(dict(body, ticket=None, heard=False, text=text), origin, peer, ua)
                data = dict(item[2])
                if data.get('job'):
                    job = self.app.job('server', data['job'])
                    if job.get('state') == 'error' or job.get('maybe_sent') or (
                            job.get('state') == 'done' and job.get('machine') != data['machine']):
                        with self.lock:
                            self.tickets.pop(token, None)
                        return reply('Check the chat before sending. Your new words were not sent.', keep=True)
                    if job.get('state') != 'done':
                        return reply('Still waiting for the chat. Your words are saved.', keep=True, watch=True, ticket=token)
                    data = dict(data, sid=job.get('sid') or data['sid'])
                rows = [c for c in self.chats() if (c['machine'], c['sid']) == (data['machine'], data['sid'])]
                if len(rows) != 1 or text.startswith(('/', '!')) or word in ('yes', 'allow once', 'deny'):
                    return reply('Check the chat before sending.', keep=True, watch=True, ticket=token)
                c = rows[0]
                label = self.label(c)
                return self.confirm(owner, dict(name=label, label=label, text=text, chat=self.identity(c)), 'Send this reply', replacing=token)
            result = self.watch(owner, token, item[2], live=body.get('live') is True)
            if not result.get('watch'):
                with self.lock:
                    self.tickets.pop(token, None)
            return result
        if token:
            action = item[2]
            if revisit:
                if action.get('follow'):
                    matches = self.matches(self.chats(), action['label'])
                    if len(matches) != 1 or self.identity(matches[0]) != action['chat']:
                        with self.lock:
                            self.tickets.pop(token, None)
                        return reply('That chat changed. Open it to check the reply.')
                    return self.keep(owner, action, action.get('spoken') or 'Check the reply in the chat.',
                                     3600, replacing=token, follow=True)
                question = action.get('question') or action['say']
                lead = '' if repeat else self.running_summary(self.app.fleet.snapshot()['machines']) + ' '
                return self.keep(owner, action, lead + question, replacing=token, confirm=True,
                                 choices=action.get('choices'))
            if board_mode and 'ask' in action and body.get('tap_only'):
                return reply('Tap to answer in the chat.')
            if board_mode and 'choose' in action:
                if re.search(r'\b(?:new|another|different) (?:chat|one)\b', word):
                    return self.fresh(owner, body, action['text'])
                name = re.sub(r'^(?:(?:the|on|in|use|try|send it to|i mean|i meant) )+', '', word)
                name = re.sub(r' (?:please|one|chat)$', '', name)
                candidates = [c for c in self.chats() if self.identity(c) in action['choose']]
                selected = [c for c in candidates if key(name) in (key(c['machine']), key(c['computer']),
                                                                   key(self.label(c)), key(c['title']))]
                if body.get('heard') is not True or len(selected) != 1:
                    say = action.get('say') or 'Which chat should get your request?'
                    return self.keep(owner, action, say if body.get('heard') is not True else
                                     'I can’t find that one. Say the name of a chat, or ask for a new chat.',
                                     confirm=True, choices=action.get('choices'))
                c = selected[0]
                label = self.label(c)
                wake = c.get('status') not in ('busy', 'idle')
                return self.confirm(owner, dict(name=label, label=label, chat=self.identity(c), text=action['text'],
                                                wake=wake), 'Wake and send' if wake else 'Send this request')
            if board_mode and self.command(word) and not means:
                if not action.get('follow') and (action.get('text') or action.get('opening') or action.get('answer')):
                    return reply('I saved both requests. Check them before sending.', keep=True)
                return self.turn(dict(body, ticket=None, heard=False, text=text), origin, peer, ua)
            if body.get('heard') is not True:
                if board_mode and action.get('question'):
                    return self.again(owner, action)
                return reply('Nothing sent. Listen to the question first.', keep=board_mode)
            if action.pop('follow', False):
                if not word or word == 'yes':
                    return reply('Nothing sent.')
                if board_mode:
                    if word in ('allow', 'allow once', 'deny') or text.startswith(('/', '!')):
                        return reply('Open the chat to do that.')
                    if re.search(r'\b(?:in|for|on) (?:the )?(?:project|chat) ', word):
                        return self.turn(dict(body, ticket=None, heard=False, text=text), origin, peer, ua)
                    action['text'] = text
                    if action.get('wake'):
                        return self.confirm(owner, action, 'Wake and send')
                    return self.apply(owner, action, origin, peer, ua)
                if re.match(r'(tell|ask|message|send to|which chats|who needs|read the question|start work|go check) ', word):
                    return self.turn(dict(session=owner[2], text=text), origin, peer, ua)
                return self.confirm(owner, dict(action, text=text), 'Send this reply')
            if 'ask' in action and 'answer' not in action:
                chosen = harmless(action['ask']).get(word)
                if not chosen:
                    return reply('Nothing sent. Answer in the chat.')
                action['answer'] = chosen
                option = action['ask']['questions'][0]['options'][chosen['answers'][0]['pick'][0]]
                return self.confirm(owner, action, 'Choose ' + option['label'])
            if means == 'yes' and not more:
                return self.apply(owner, action, origin, peer, ua)
            if not board_mode:
                return reply('Nothing sent. Check your saved words.')
            if means == 'unsure' or 'ask' in action or not action.get('text') or text.startswith(('/', '!')):
                return self.again(owner, action)
            # Anything else belongs to the request: another computer or agent, or more to say.
            changed = self.change(action, more or text)
            if not changed and means == 'yes' and re.sub(r'[^\w]', '', more.split()[0].casefold()) in ('on', 'with', 'use', 'using'):
                return self.again(owner, action)
            if not changed:
                action['text'] += '\n' + (more or text)
            if means == 'yes':
                return self.apply(owner, action, origin, peer, ua)
            return self.confirm(owner, action, action['what'], lead='' if changed else 'Added that. ')

        board = self.app.fleet.snapshot()['machines']
        chats = self.chats(board)
        partial = self.partial(board)
        if board_mode:
            if word in ('allow once', 'deny', 'one', 'two', 'three', 'four') or answered(text) == ('yes', ''):
                return reply('Nothing pending. What would you like to do?')
            if self.running(word):
                return reply(self.running_summary(board, chats))

        if re.fullmatch(r'(?:which|what) chats? (?:need|needs|are waiting for) me|what needs (?:me|my attention)|who needs me', word):
            needed = [self.label(c) for c in chats if c.get('activity') in ('held', 'needs')
                      or (not c.get('activity') and (c.get('asks') or c.get('status') == 'waiting'))]
            if not needed:
                return reply("I couldn't check every computer. Check the board." if partial else 'No chats need you right now.')
            if board_mode:
                return reply(self.summary(needed, 'Needs you') + (" I couldn't check every computer." if partial else ''), listen=True)
            more = f' And {len(needed) - 5} more.' if len(needed) > 5 else ''
            if partial:
                more += " I couldn't check every computer."
            return reply('Needs you. ' + '. '.join(needed[:5]) + '.' + more, listen=True)
        # A long explanation is a request, even if it starts with a command word.
        short = not board_mode or len(text) <= 500
        if board_mode:
            topic = re.fullmatch(r'start (?:a |a new |another )?chat about +(.+)', text, re.I)
            if topic:
                return self.fresh(owner, body, topic[1], board)
            if short and re.fullmatch(r'(?:tell|ask) (?!me |us ).+ to stop(?: working)?|stop (?:the )?(?:other one|other chat|chat)', word):
                lead = self.running_summary(board, chats) + ' ' if 'other' in word else ''
                return reply(lead + 'Say open and the chat name. Once you’re in that chat, say stop.')
        m = short and re.fullmatch(r'(?:please )?(?:go )?(?:check|look)(?: on| at)? (?:the )?(?:ci|c i|build|tests) (?:for|in|on) (.+)', word)
        if m:
            return self.project(owner, m[1], text)
        m = re.fullmatch(r'(?:start work|start a chat|start) (?:in|for|on) (.+?) (?:to|and) (.+)', text, re.I)
        if m:
            return self.project(owner, m[1], m[2])
        answer = short and board_mode and re.fullmatch(r'answer (.+?) with (.+)', word)
        question = answer or short and re.fullmatch(r'(?:read(?: out| me)? (?:the )?(?:question|request) (?:in|from|for)|what is) (.+?)(?: asking)?', word)
        if board_mode and word.startswith('what is ') and not word.endswith(' asking'):
            question = None
        send = re.fullmatch(r'(?:tell|ask|message|send to) (.{1,160}?) (?:to|that|saying) (.+)', text, re.I)
        opening = short and board_mode and re.fullmatch(r'(?:open|talk to|switch to) (?:chat )?(.+)', word)
        if board_mode and send and key(send[1]).split(' ')[0] in ('me', 'us'):
            send = None
        if board_mode and not question and not send and not opening:
            # Preserve the original request, including politeness and punctuation.
            destination = re.search(r'\b(?:in|for|on) (?:the )?(?:chat )?([^.!?]{1,100})$', word)
            if destination:
                title = destination[1].strip()
                found = self.matches(chats, title)
                if len(found) > 1:
                    return self.choose_chat(owner, found, text)
                if found:
                    c = found[0]
                    if c.get('asks') or c.get('status') == 'waiting':
                        return reply('That chat has a question. Check your saved words.', keep=True)
                    wake = c.get('status') not in ('busy', 'idle')
                    return self.confirm(owner, dict(name=title, chat=self.identity(c), label=self.label(c),
                                                    text=text, wake=wake), 'Wake and send' if wake else 'Send this request')
                if self.projects(title):
                    return self.project(owner, title, text)
            named = re.fullmatch(r'(.+) (?:in|for|on) (?:the )?project (.{1,100})', text.rstrip('.?!'), re.I)
            if named:
                return self.project(owner, named[2], text)
            if not word:
                return reply('What would you like to work on?')
            if word in ('open', 'switch to', 'talk to', 'tell', 'ask', 'message', 'send'):
                return reply('Which chat did you mean?')
            return self.fresh(owner, body, text, board)
        if not question and not send and not opening:
            return reply('Try “Which chats need me?” or “Tell Atlas to check the tests.”')
        name = (question or send or opening)[1]
        matches = self.matches(chats, name)
        if send and board_mode:
            # A title may itself include a command separator.
            rest = text.split(' ', 1)[1]
            if text.lower().startswith('send to '):
                rest = rest[3:]
            candidates = [rest[:m.start()] for m in re.finditer(r' (?:to|that|saying) ', rest[:170], re.I)]
            if any(self.matches(chats, n) for n in candidates[1:]):
                return reply('Which chat did you mean?', keep=True)
        if len(matches) != 1:
            if board_mode and send:
                return self.choose_chat(owner, matches, send[2])
            return self.clarify(matches, keep=not opening)
        c = matches[0]
        action = dict(name=name, chat=self.identity(c), label=self.label(c))
        if action['label'] == 'a chat with a private title':
            return reply('Open that chat on screen.', keep=board_mode)
        if board_mode:
            action['wake'] = c.get('status') not in ('busy', 'idle', 'waiting')
            if opening:
                return self.confirm(owner, dict(action, opening=True), 'Talk')
        if question:
            q = self.ask(c)
            allowed = harmless(q)
            if not q:
                return reply('I found no single question to read. Check the chat.')
            if board_mode or body.get('tap_only') or q.get('kind') == 'permission':
                return reply('Tap to answer in the chat.')
            if not allowed:
                return reply('Check the details and answer in ' + action['label'] + '.')
            action['ask'] = copy.deepcopy(q)  # what was read out, whatever happens to the live one
            line = q['line'] + ' ' + ' '.join(f"Option {i+1}, {o['label']}." for i, o in enumerate(q['questions'][0]['options']))
            return self.keep(owner, action, action['label'] + '. ' + line)
        if c.get('status') == 'waiting' or c.get('asks'):
            return reply('Answer the open question first.', keep=board_mode)
        action['text'] = send[2]
        return self.confirm(owner, action, 'Wake and send' if action.get('wake') else 'Send this message')

    def fresh(self, owner, body, text, board=None):
        """Offer a new chat for these words, where New chat would start it."""
        board = self.app.fleet.snapshot()['machines'] if board is None else board
        defaults = body.get('defaults') or {}
        if not isinstance(defaults, dict):
            return reply('Check New chat settings.', keep=True)
        agent = defaults.get('agent') or 'claude'
        if not isinstance(agent, str) or agent not in AGENTS:
            return reply('Choose an agent in New chat.', keep=True)
        # Never replay trust, flags, tools, approvals or the old prompt.
        options = {k: defaults[k] for k in ('agent', 'account', 'model')
                   if isinstance(defaults.get(k), str) and defaults[k]}
        if agent in ('antigravity', 'opencode', 'copilot'):
            options.pop('account', None)
        machine = defaults.get('machine')
        folder = defaults.get('folder') or ''
        if machine and machine != 'auto':
            row = next((m for m in board if m['name'] == machine), None)
            if not row or not row.get('online'):
                return reply('The last computer is unavailable. Choose one in New chat.', keep=True)
            pick = dict(machine=machine, folder=folder, label=row.get('label') or machine)
        else:
            try:
                route = dict(rules_only=True)
                if defaults:
                    route.update(folder=folder, agent=agent, account=options.get('account'))
                pick = self.app.feat.auto.route(text, **route)
            except Exception:
                return reply('I couldn’t find an available computer. Check New chat.', keep=True)
        if not pick.get('machine') or pick.get('create'):
            return reply('Choose a computer and folder in New chat.', keep=True)
        c = dict(machine=pick['machine'], folder=pick.get('folder') or '',
                 computer=pick.get('label') or pick['machine'],
                 title=(pick.get('folder') or 'the main folder').replace('/', ' slash '))
        action = dict(new=c, text=text, label=self.label(c), options=options,
                      route=route if not machine or machine == 'auto' else None)
        return self.confirm(owner, action, 'Start a new chat with ' + AGENTS[agent])

    def again(self, owner, action):
        """Ask once more, with the request still there. An unclear answer never throws it away."""
        return self.keep(owner, action, 'Sorry, I didn’t get that. ' + action['question'], confirm=True, choices=action.get('choices'))

    def change(self, action, words):
        """"Use the laptop" or "with Codex" for a new chat. True when that was all it said."""
        if 'new' not in action or len(words.split()) > 12:
            return False
        candidate = action.copy()
        rest, changed, use = ' ' + key(re.sub(r'[^\w\s-]', '', words)) + ' ', False, r'.*\b(?:use|with|on|to|try|in)(?: the| my)?$'
        small = set('no use using try on with in the my to it please instead rather put start run do that go and a computer chat new i want'.split()) | FILLER | SOFT

        def named(name):
            """Said as a choice, "use the laptop", and not as a part of the request."""
            before, _, after = rest.partition(f' {name} ')
            return re.match(use, before) or set((before + ' ' + after).split()) <= small
        for name, agent in (('claude code', 'claude'), ('claude', 'claude'), ('codex', 'codex'), ('antigravity', 'antigravity'),
                            ('gemini', 'antigravity'), ('opencode', 'opencode'), ('github copilot', 'copilot'), ('copilot', 'copilot')):
            if f' {name} ' in rest and named(name):
                rest, changed = rest.replace(f' {name} ', ' '), True
                if candidate['options'].get('agent', 'claude') != agent:
                    candidate['options'] = dict(agent=agent)  # the other agent's model and account don't fit
                    if candidate['route']:
                        candidate['route'] = dict({k: v for k, v in candidate['route'].items() if k != 'account'}, agent=agent)
                    candidate['what'] = 'Start a new chat with ' + AGENTS[agent]
                break
        matches = []
        for m in self.app.fleet.snapshot()['machines']:
            names = [n for n in (key(m.get('label') or ''), key(m['name'])) if n and f' {n} ' in rest and named(n)]
            if names:
                matches.append((m, names))
        if len(matches) > 1:
            return False
        for m, names in matches:
            if m.get('online'):
                rest, changed = rest.replace(f' {names[0]} ', ' '), True
                if m['name'] != candidate['new']['machine']:
                    candidate['new'] = dict(machine=m['name'], folder='', computer=m.get('label') or m['name'], title='the main folder')
                    candidate['route'], candidate['label'] = None, self.label(candidate['new'])
                break
        if not changed or not set(rest.split()) <= small:
            return False
        action.update(candidate)
        return True

    @staticmethod
    def partial(board):
        return not board or any(not m.get('online') or m.get('slow') or m.get('error')
                                or m.get('agents_ok') is False or m.get('sessions') is None for m in board)

    def running_summary(self, board, chats=None):
        busy = [self.label(c) for c in (self.chats(board) if chats is None else chats) if c.get('status') == 'busy']
        if self.partial(board):
            lead = self.summary(busy, 'Working') + ' ' if busy else ''
            return lead + "I couldn't check every computer."
        return self.summary(busy, 'Working') if busy else 'I see no working chats.'

    @staticmethod
    def running(word):
        return re.fullmatch(r"(?:what|who)(?: is|['’]s) (?:working|running)|which chats are (?:working|busy|running)", word)

    @staticmethod
    def command(word):
        return Voice.running(word) or re.match(r"^(?:open|talk to|switch to|tell|ask|answer|message|send|start|read (?:out |me )?(?:the )?(?:question|request)|what needs|who needs|which chats|what chats|what is .+ asking|(?:please )?(?:go )?(?:check|look)(?: on| at)? (?:the )?(?:ci|c i|build|tests) (?:for|in|on))\b", word)

    @staticmethod
    def matches(chats, name):
        return [c for c in chats if key(name) and key(name) in (key(c['title']), key(c['title'] + ' on ' + c['machine']),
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

    @staticmethod
    def summary(labels, lead):
        more = f' and {len(labels)-2} more' if len(labels) > 2 else ''
        return lead + ', ' + ', '.join(labels[:2]) + more + '.'

    def choose_chat(self, owner, matches, text):
        if not matches:
            say = 'I could not find that name. Which chat should get your request?'
            choices = [dict(label='New chat', say='new chat'), dict(label='Cancel', say='cancel')]
            return self.keep(owner, dict(choose={self.identity(c) for c in self.chats()}, text=text, say=say, choices=choices),
                             say, confirm=True, choices=choices)
        labels = [self.label(c) for c in matches]
        if len(set(map(key, labels))) != len(labels) or not all(plain(label) for label in labels):
            return self.clarify(matches)
        say = 'Which one, ' + ' or '.join(labels[:2]) + '?'
        choices = [dict(label=label, say=label) for label in labels[:4]] + [dict(label='Cancel', say='cancel')]
        return self.keep(owner, dict(choose={self.identity(c) for c in matches}, text=text, say=say, choices=choices), say,
                         confirm=True, choices=choices)

    def clarify(self, rows, keep=True):
        if not rows:
            return reply('I could not find that name. Which chat did you mean?', keep=keep)
        if len({key(self.label(c)) for c in rows}) != len(rows):
            return reply('More than one has that name on the same computer. Choose it on screen.', keep=True)
        return reply('Which one, ' + ' or '.join(self.label(c) for c in rows[:2]) + '? Include the computer name.', listen=True, keep=keep)

    def projects(self, name):
        rows = [dict(title=p['name'], machine=c['machine'], computer=c.get('label') or c['machine'],
                     folder=c['folder'], project=p['id'])
                for p in self.app.feat.projects.view()['projects'] for c in p['copies']]
        return self.matches(rows, name)

    def project_pick(self, rows, text):
        if len(rows) == 1:
            return rows[0]
        if (not rows or len({r['project'] for r in rows}) != 1 or len({r['folder'] for r in rows}) != 1
                or len({r['machine'] for r in rows}) != len(rows)):
            return None
        try:
            pick = self.app.feat.auto.route(text, folder=rows[0]['folder'], rules_only=True,
                                            only=[r['machine'] for r in rows])
        except Exception:
            return None
        return next((r for r in rows if not pick.get('create') and r['machine'] == pick.get('machine')
                     and r['folder'] == pick.get('folder')), None)

    def project(self, owner, name, text):
        rows = self.projects(name)
        c = self.project_pick(rows, text)
        if not c:
            return self.clarify(rows)
        return self.confirm(owner, dict(project=c, name=name, label=self.label(c), text=text), 'Start a new chat with Claude Code')

    def confirm(self, owner, action, what, replacing=None, lead=''):
        action['what'] = what
        if not plain(action['label']) or action['label'] == 'a chat with a private title' or action.get('text', '').lstrip().startswith(('/', '!')):
            return reply('Open the chat to do that.', keep=owner[3])
        if len(action.get('text', '')) > LONG:
            what += ' with the full request attached'
        # Both board clients filter immediate repetitions of the speaker's last words.
        ending = '?' if owner[3] else '? Say yes or no.'
        say = (f"Talk to {action['label']}" if what == 'Talk' else f"{what} in {action['label']}") + ending
        go = {'Talk': 'Yes, open it', 'Wake and send': 'Yes, wake it'}.get(what) or (
            'Yes, start it' if what.startswith('Start') else 'Yes, send it' if what.startswith('Send') else 'Yes')
        action['question'], action['choices'] = say, [dict(label=go, say='yes'), dict(label='No', say='no')]
        return self.keep(owner, action, lead + say, confirm=True, replacing=None if what == 'Talk' else replacing,
                         choices=action['choices'])

    def ask(self, c):
        result = self.app.get('/api/asks/{machine}/{sid}'.format(**c))
        if result.get('can') is False or result.get('says') is not None:
            return {}
        asks = result['asks']
        return asks[0] if len(asks) == 1 else {}

    def apply(self, owner, a, origin, peer, ua):
        stale = reply('That changed. Nothing sent.', keep=owner[3])
        sid = None
        if 'new' in a:
            c = a['new']
            if a['route']:
                pick = self.app.feat.auto.route(a['text'], **a['route'])
            else:
                rows = self.app.fleet.snapshot()['machines']
                row = next((m for m in rows if m['name'] == c['machine'] and m.get('online')), None)
                if not row:
                    return stale
                pick = dict(machine=row['name'], label=row.get('label'), folder=c['folder'])
            if (pick.get('machine'), pick.get('folder') or '', pick.get('label') or pick.get('machine')) != (
                    c['machine'], c['folder'], c['computer']) or pick.get('create'):
                if not owner[3] or not a['route'] or not pick.get('machine') or pick.get('create'):
                    return stale
                # The best computer changed while they thought about it. Ask about that one, don't drop the request.
                new = dict(machine=pick['machine'], folder=pick.get('folder') or '', computer=pick.get('label') or pick['machine'],
                           title=(pick.get('folder') or 'the main folder').replace('/', ' slash '))
                return self.confirm(owner, dict(a, new=new, label=self.label(new)), a['what'], lead='Another computer fits better now. ')
            result = self.app.post('/api/new', dict(machine=c['machine'], folder=c['folder'], prompt=board_text(self.app, c['machine'], a['text']) + SPOKEN * owner[3], **a['options']), ua, peer=peer)
        elif 'project' in a:
            c = a['project']
            if self.project_pick(self.projects(a['name']), a['text']) != c or self.projects(a['label']) != [c]:
                return stale
            result = self.app.post('/api/new', dict(machine=c['machine'], folder=c['folder'], prompt=board_text(self.app, c['machine'], a['text']) + SPOKEN * owner[3]), ua, peer=peer)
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
            if owner[3] and 'answer' not in a and (c.get('held') or c.get('activity') == 'held'):
                return reply('This chat is on hold. Check the chat first.', keep=True)
            if a.pop('opening', False):
                return self.keep(owner, dict(a, follow=True), 'Talking to '+a['label']+'.', 3600, follow=True, focus=target)
            if 'answer' in a:
                if self.ask(c) != a['ask'] or a['answer'] not in harmless(a['ask']).values():
                    return stale
                result = self.app.answer(dict(target, id=a['ask']['id'], **a['answer']), origin, peer)
            else:
                if c.get('asks') or c.get('status') == 'waiting':
                    return stale
                if owner[3] and not a.get('wake') and c.get('status') not in ('idle', 'busy'):
                    return self.confirm(owner, dict(a, wake=True), 'Wake and send')
                message = dict(target, text=a['text'], when='idle', id=secrets.token_hex(12), voice=True)
                if owner[3]:
                    message['wake'] = bool(a.get('wake'))
                    if 'voice_turn' in ((getattr(self.app.fleet, 'state', {}).get(c['machine']) or {}).get('features') or []):
                        lease = hashlib.sha256(owner[2].encode()).hexdigest()[:32]
                        prepared = mode(self.app, dict(target, id=lease, op='next', text=a['text'], message_id=message['id']), ValueError)
                        message['text'] = prepared['send']
                    else:
                        message['text'] = board_text(self.app, c['machine'], a['text'])
                result = self.app.message(message, origin, peer)
        if not result.get('ok') or result.get('already'):
            return reply('Check the chat. I could not confirm delivery.', keep=True)
        data = dict(watch=True, job=result.get('job'), machine=c['machine'], sid=sid, label=a['label'], last=c.get('last_ts'),
                    answered=a.get('ask', {}).get('id'))
        data['fresh'] = bool(owner[3] and result.get('job') and not sid)
        return self.keep(owner, data, 'On it.' if owner[3] else 'I’ll check for a reply.', 3600 if owner[3] else 900, watch=True)

    def watch(self, owner, token, data, live=False):
        if data['job']:
            job = self.app.job('server', data['job'])
            if job.get('machine') != data['machine']:
                return reply('The computer changed. Check the chat.', keep=owner[3])
            if job.get('maybe_sent'):
                return reply('The request may have arrived. Check the chat before trying again.', keep=owner[3])
            if job['state'] == 'error':
                return reply('The request failed. Check the chat.', keep=owner[3])
            if job['state'] != 'done':
                return reply('', watch=True, ticket=token)
            # The job may expire long before a long-running chat finishes.
            with self.lock:
                if token not in self.tickets:
                    return reply('That request expired or was already used.', keep=owner[3])
                data.update(sid=job.get('sid') or data['sid'], job=None)
        for c in self.chats():
            if (c['machine'], c['sid']) != (data['machine'], data['sid']):
                continue
            if (c.get('status') == 'waiting' or c.get('asks')) and (
                    not data['answered'] or self.ask(c).get('id') != data['answered']):
                if owner[3]:
                    return reply(data['label'] + ' needs you.', focus=dict(machine=c['machine'], sid=c['sid']))
                return reply(data['label'] + ' needs you.', listen=True)
            if live and data.get('fresh') and c.get('status') == 'busy':
                # Hand over to the new chat while it works, so its answer is read as it comes. The app needs a moment to list it.
                since = data.setdefault('seen', self.clock())
                if self.clock() - since >= 2:
                    return reply('Working on it.', focus=dict(machine=c['machine'], sid=c['sid']), started=True)
                break
            if (c.get('status') in ('idle', 'done', 'stopped') and not c.get('turn_open')
                    and c.get('last_ts') and c['last_ts'] != data['last']):
                rows = self.app.get('/api/transcript/{machine}/{sid}'.format(**c)).get('items', [])
                ended = rows and rows[-1].get('k') == 'note' and rows[-1].get('what') == 'turn'
                if ended:
                    rows = rows[:-1]
                if rows and data['last'] and rows[-1].get('ts') and rows[-1]['ts'] <= data['last']:
                    break
                if rows and rows[-1].get('what') == 'error':
                    return reply(data['label'] + ' reported an error. Check the chat.')
                if rows and rows[-1].get('k') == 'text':
                    text = rows[-1]['text']
                    if owner[3]:
                        said, left = (text, False) if spoken_reply(text) else aloud(text)
                        line = (said + (' The rest is in the chat.' if left else '')) if said else data['label'] + ' replied. The answer is in the chat.'
                    else:
                        line = data['label'] + ' replied. ' + (text if spoken_reply(text) else 'The answer is in the chat.')
                    label = self.label(c)
                    if owner[3] and (not plain(label) or len(self.matches(self.chats(), label)) != 1):
                        return reply(line, focus=dict(machine=c['machine'], sid=c['sid']))
                    if plain(label) and len(self.matches(self.chats(), label)) == 1:
                        action = dict(follow=True, chat=self.identity(c), name=label, label=label)
                        if owner[3]:
                            action['spoken'] = line
                        return self.keep(owner, action, line if owner[3] else line + ' What should I say back?', 3600 if owner[3] else 45, follow=owner[3], replacing=token,
                                         **({'focus': dict(machine=c['machine'], sid=c['sid'])} if owner[3] else {}))
                    return reply(line)
                if owner[3] and rows and (rows[-1].get('k') not in ('user', 'tool') or
                                          (ended and rows[-1].get('k') == 'tool')):
                    return reply(data['label'] + ' finished. Check the chat.')
            break
        return reply('', watch=True, ticket=token)


# A new chat has no spoken style yet, so its first message asks for it.
SPOKEN = '\n\n(I’m asking out loud. Please answer in a few short sentences I can listen to.)'
LONG = 19_000       # a message is at most 20,000 characters, so a longer one goes as a file
LONGEST = 400_000   # hours of talking


def board_text(app, machine, text):
    if len(text) <= LONG:
        return text
    path = app.upload({'machine': [machine], 'name': ['spoken-message.txt']}, text.encode())['path']
    return f'Read my full spoken request in {path} before answering.'


def mode(app, body, HttpError):
    """POST /api/voice_mode {machine, sid, id, op: on | off | next, text?, heard?, cut?, played_ms?, more?, message_id?, typed?}: a spoken conversation with a chat.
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
    played = body.get('played_ms')
    if played is not None and (op != 'next' or type(played) is not int or played < 0):
        raise HttpError(400, 'bad playback time')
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
        features = (app.fleet.state.get(name) or {}).get('features') or []
        # Older helpers accept the request but treat a cut as an exact record of the words heard.
        known = 'voice_turn' in features and (played is None or 'voice_playback' in features)
        if known:
            req = {'verb': 'voice_mode', 'sid': sid, 'id': body['id'], 'op': op}
            if op == 'next':
                req.update(message_id=mid, typed=body.get('typed') is True, text=prompt(path), heard=heard[-2000:],
                           cut=body.get('cut') is True or played is not None, more=body.get('more') is True)
                if played is not None:
                    req['played_ms'] = played
            try:
                result = app._call(name, req, timeout=10)
                known = result.get('hidden', not req.get('cut')) is True
            except HttpError as error:
                # A missing style hint cannot undo a completed upload. Keep its
                # receipt so a retry uses exactly the same file and message.
                if not path or getattr(error, 'code', None) != 502:
                    raise
                known = False
        return {'path': path, 'hidden': known}

    # Keep the upload path and a digest, never the transcript. A retry must not re-arm a used note.
    if mid:
        rid = hashlib.sha256(f'voice:{name}:{sid}:{mid}'.encode()).hexdigest()[:32]
        prepared = app.once(rid, prepare, 'voice-turn', body)
    else:
        prepared = prepare()
    return dict(ok=True, hidden=prepared['hidden'], **({'send': prompt(prepared['path'])} if op == 'next' else {}))


class VoicePlan:
    """One in-memory slot per personal Switchboard home. Audio never enters this protocol."""
    def __init__(self, app, error, clock=time.monotonic):
        self.app, self.error, self.clock = app, error, clock
        self.lock = threading.Lock()
        self.owner = self.secret = None
        self.trial = False
        self.until = 0

    def post(self, body, origin):
        self.app._by_person(origin)
        if origin != 'iPhone':
            raise self.error(403, 'Open Talk in the iPhone app.')
        name = self.app._machine(body)
        sid, session, op = (body.get(k) for k in ('sid', 'session', 'op'))
        if not isinstance(sid, str) or not sid or not isinstance(session, str) or not re.fullmatch('[a-f0-9]{32}', session):
            raise self.error(400, 'Open Talk again.')
        owner = name, sid, session
        req = dict(verb='voice_plan', op=op)
        if op == 'start':
            offer = body.get('sdp')
            if body.get('confirmed') is not True or type(body.get('trial', False)) is not bool:
                raise self.error(403, 'Choose ChatGPT voice first.')
            if not isinstance(offer, str) or not offer.startswith('v=0') or len(offer) > 65536:
                raise self.error(400, 'Invalid voice offer.')
            self.app._session(name, sid)
            req['sdp'] = offer
        elif op == 'poll' and type(body.get('after')) is int and body['after'] >= 0:
            req['after'] = body['after']
        elif op == 'say' and isinstance(body.get('text'), str) and body['text'].strip():
            req['text'] = body['text']
        elif op not in ('renew', 'end'):
            raise self.error(400, 'Unknown voice request.')
        with self.lock:
            now = self.clock()
            if now >= self.until:
                self.owner = self.secret = None
            if op == 'start':
                if self.owner:
                    raise self.error(409, 'ChatGPT voice is already open.')
                self.trial = body.get('trial', False)
                self.owner, self.secret = owner, secrets.token_hex(32)
                self.until = now + 60
            elif self.owner != owner:
                raise self.error(409, 'ChatGPT voice ended.')
            if op == 'renew' and self.trial:
                raise self.error(409, 'The trial cannot be extended.')
            if op == 'renew':
                # Keep the slot through a renewal sent just before expiry.
                self.until = max(self.until, now + 9)
            req['secret'] = self.secret
        try:
            reply = self.app._call(name, req, timeout=28 if op == 'start' else 9)
        except Exception as exc:
            with self.lock:
                if self.secret == req['secret'] and op in ('start', 'renew'):
                    if op == 'start' and isinstance(exc, self.error) and not getattr(exc, 'maybe_delivered', True):
                        self.owner = self.secret = None
                    elif getattr(exc, 'maybe_delivered', True):
                        # The worker may have renewed even though its answer was lost.
                        self.until = self.clock() + 60
            raise self.error(502, 'ChatGPT voice is unavailable.') from None
        with self.lock:
            if self.secret != req['secret']:
                raise self.error(409, 'ChatGPT voice ended.')
            if op == 'end':
                self.owner = self.secret = None
            elif op in ('start', 'renew'):
                self.until = self.clock() + 60
            return {k: reply[k] for k in ('ok', 'events', 'sdp') if k in reply}
