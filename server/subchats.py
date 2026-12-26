"""Sub-chats (#627): chats that belong to another chat, their parent.

A chat starts one with the start_chat tool (started_by "chat"), or a person starts one from an app with POST /api/new
and `parent` (started_by "you"). What a chat starts is a task of the same kind run_on sends, kept, followed and read by
features.Dispatch; its record says `sub`. This file has what is different about it: who may start one, with which
permissions, the messages to it, and the link to its parent, which is kept in subs.json for as long as the chat may show.

What a chat may do is decided here from the computers' own lists, never from what the request says about itself:
- a sub-chat never gets broader permissions than its parent has right now, and starts no sub-chats and no tasks;
- a chat reads and writes only to the sub-chats that it, or the same chat under an earlier id, started;
- what can't be compared or handed on is for the person to decide (_needs): rules of the parent that the other agent doesn't
  follow, a folder outside the parent's, a sub-chat that may do more than its parent may now. The start or the message is
  held, the parent's row gets a question (the same kind as a chat's own, docs/specs/2026-12-24-feature-push/answering.md),
  and the answer comes in by POST /api/answer. Yes and no are kept in subasks.json, for this parent and this agent, until
  the rules, the folder or the permissions are others;
- a sub-chat that the person switched to another agent is the chat that took over (_now). What its parent writes goes there or
  nowhere, never to the old one;
- a parent may answer an ordinary question at the end of a report, since that is what a conversation is. Never a permission
  prompt, nor a question the person was asked."""
import hashlib, json, os, re, threading, time

import chatnames
import durable
import fleet as fleet_mod
import flags as flags_mod

CLAUDE, CODEX, AGY, ACP = 'claude', 'codex', 'antigravity', fleet_mod.ACP
AGENTS = (CLAUDE, CODEX, *ACP)
AGENT_WORD = {CLAUDE: 'Claude Code', CODEX: 'Codex', **{k: a['name'] for k, a in ACP.items()}}
FEATURE = 'sub_chats'  # the server says it in GET /api/sessions, and each computer's helper in its own list: apps look at both
# How much of what chats start works at a time: tasks they sent (run_on) and their sub-chats, counted together (Places). Those a person
# started don't count. Over a limit a sub-chat is refused, and a task waits in line (later.py).
WORK_MAX = 5            # of one chat, with those that wait for the person's yes
COMPUTER_MAX = 5        # on one computer: all of one chat's can be there, and two chats can't pile up ten on it
ALL_MAX = 12            # on all computers together: they share the plan
LINE_MAX = 20           # tasks of one chat that wait in line
LINES_MAX = 80          # and of all chats: the line has 100 places (later.MAX_WAITING), and the person's own plans need some
NO_PLACE = 'Waiting for a place'  # how the reason of a task in line for a limit begins
LINKS_KEEP = 3000
HELD_KEEP, SAID_KEEP = 7 * 86400, 3000  # a start or message the person never answered; answers that are remembered
SHOWN = 12               # rules named in a question; the others are counted
SAME_FOR = 3600         # the same task asked for again this soon is the chat there is, also when that one is done
WAKES = ('resume', 'relaunch', 'message', 'fresh', 'compact', 'continue', 'handover')  # jobs after which a chat goes on under a new id
RUNS = ('idle', 'busy', 'waiting')  # the states of a chat that runs
SAY_SAME = 120          # and the same message, this soon after it was sent
TASK_MAX, SAY_MAX = 18_000, 18_000
COMMAND_RE = re.compile(r'[\s\x00-\x1f\x7f-\x9f]*!')  # Codex runs a first message that starts with ! as a shell command (#728)
SID_RE = re.compile(r'[0-9a-f-]{36}')
MESSAGE_RE = re.compile(r'[A-Za-z0-9_-]{8,64}')
REPORT = ('end with a short report in plain text under these four headings, exactly as written, each on a line of its own: "Result:" (what you '
          'did and found), "Files changed:" (one path a line), "Checks run:" (each with how it went; say so when none ran), "What\'s left:". '
          'Write None where there is nothing. If you cannot go on without an answer, end with the question.')  # read by senttasks.report_parts
NOTE = 'Another chat on {a} started you with the task above. The user did not type it. Do the work, then ' + REPORT
SAID = 'This message is from the chat that started you. The user did not type it.\n\n{text}'
UNSURE = ('It may have started. Ask the user to look at the list in Switchboard before you start it again. To start another one '
          'anyway, give it a different name.')
SWITCH_SLACK = 60       # seconds the old chat of a switch may look used after the new one: it is stopped once that one is there.
                        # Also how long the new one may take to be on the list
WAKE_LOOKS, WAKE_EVERY = 20, 0.25  # a chat that asks right after it was woken is looked for this often, this many seconds apart
WAKE_KEEP = 10          # seconds until what a finished job made is written down for sure
NOT_YET = "Switchboard doesn't know yet whether this chat started that one, because it was only just woken."
NOT_SURE = ("Switchboard can't tell yet which chat this is, because a chat on that computer was only just started or woken. Nothing was "
            'done. Try again in a few seconds.')
LOST, GUESS = 'lost', 'guess'
IS_LOST = ("Switchboard can't tell whether another chat started this one: a chat was started or woken on that computer around the time this one "
           'first showed up, and it never heard which chat that made. Until that is clear this one may not start chats or send tasks, so nothing '
           'was done. If the user started this chat, they can write to it themselves, in the Switchboard app or in its own terminal, and then it '
           'may. Or they start a new chat.')
NO_SID = ("Could not tell which chat this is, and a chat that another chat started may be working on that computer. That one can't send tasks to other "
          'computers, so nothing was sent. Do the work here, or tell the user what is left.')
LAUNCH_MAX = 7200       # a launch can wait in its computer's queue and for its turn at a summary. After this many seconds of answers it can't start any more
HEARD_GAP = 180         # two lists of a computer this close together: it was there in between
ASK_EVERY, ASK_AT_ONCE = 60, 5  # a launch of which nobody heard the end is asked about this often, and so many at a time
LANDED_FOR = 43200      # a computer that got a start knows its job at least this long
LOST_KEEP, OWN_KEEP, MADE_KEEP = 500, 3000, 5000
NO_CHAT = 'No sub-chat of this chat has that id.'
NEWER = 'To answer, open the newest Switchboard app on a computer.'  # for apps that can't show the question: they show `needs` only

# What limits a Claude chat and has no equal in Codex or Antigravity. It goes along to another Claude chat, whole or not at all.
LIMITS = ('--disallowed-tools', '--tools', '--restricted', '--safe-mode', '--strict-mcp-config', '--setting-sources',
          '--disable-slash-commands', '--agent')
EXTRAS = ('--allowed-tools', '--add-dir')  # and what lets one do more
EXTRA_WORDS = {'--search': 'Web search', '--profile': 'Codex profile'}
ASKS = {'approval': 'on-request', 'sandbox': 'read-only'}
# A Claude chat's permission mode as Codex options that allow no more. Codex has no "ask before every command": in its
# read-only sandbox a command can read, and asks before it writes or uses the network.
TO_CODEX = {'plan': ASKS, 'default': ASKS, 'manual': ASKS, 'dontAsk': {'approval': 'never', 'sandbox': 'read-only'},
            'acceptEdits': ASKS,  # Codex can't let edits through and ask before commands: its workspace-write runs both
            'auto': {'approval': 'auto', 'sandbox': 'workspace-write'}, 'bypassPermissions': {'bypass': True}}


# What runs without anyone being asked, from least to most. Each step has all of the one before it:
# nothing but reading; edits in the folder; also commands in the folder's sandbox; also what a reviewer model lets through;
# everything. Whether the rest is refused or asked about makes no chat wider.
NOTHING, EDITS, COMMANDS, REVIEWED, ALL = range(5)
CLAUDE_RUNS = {'plan': NOTHING, 'default': NOTHING, 'manual': NOTHING, 'dontAsk': NOTHING, 'acceptEdits': EDITS, 'auto': REVIEWED,
               'bypassPermissions': ALL}


def ck(machine, sid):
    return f'{machine}/{sid}'


def codex_rights(row):
    """The options a Codex chat runs with now, as its computer lists them. What it doesn't say counts as the narrowest."""
    now = row.get('now') or {}
    approval, sandbox = now.get('approval'), now.get('sandbox')
    if now.get('bypass') and approval in (None, 'never') and sandbox in (None, 'danger-full-access'):
        return {'bypass': True}
    if approval not in (None, 'never', 'on-request', 'on-failure', 'auto'):
        return dict(ASKS)  # untrusted asks before most commands, wherever they run. So may one that isn't known here
    sandbox = sandbox if sandbox in ('workspace-write', 'danger-full-access') else 'read-only'
    if approval == 'auto':  # Codex reviews its own requests only in workspace-write
        return {'approval': 'auto', 'sandbox': 'workspace-write'} if sandbox == 'workspace-write' else dict(ASKS)
    return {'approval': 'never' if approval == 'never' else 'on-request', 'sandbox': sandbox}


def codex_mode(o):
    """Those options as a Claude chat's permission mode that allows no more."""
    if o.get('bypass'):
        return 'bypassPermissions'
    if o['sandbox'] == 'read-only':
        return 'dontAsk' if o['approval'] == 'never' else 'manual'
    return 'auto' if o['approval'] == 'auto' else 'acceptEdits'


def codex_runs(o):
    """The most a Codex chat with these options runs without asking. What they don't say counts as everything."""
    o = o if isinstance(o, dict) else {}
    approval, sandbox = o.get('approval'), o.get('sandbox')
    if sandbox == 'read-only' and approval in ('never', 'on-request', 'untrusted'):
        return NOTHING
    if sandbox == 'workspace-write' and approval in ('never', 'on-request', 'untrusted'):
        return COMMANDS
    return REVIEWED if approval == 'auto' and sandbox in ('read-only', 'workspace-write') else ALL


def codex_extras(row):
    """What else a Codex chat was started with that lets it do more, written as Claude's flags where they have the same."""
    o = row.get('flags') or {}
    return ([['--add-dir', d] for d in o.get('dirs') or []] + [['--search']] * bool(o.get('search')) + [['--chrome']] * bool(o.get('chrome'))
            + ([['--profile', str(o['profile'])]] if o.get('profile') else []))


def digest(x):
    return hashlib.sha256(json.dumps(x, sort_keys=True).encode()).hexdigest()


def clip(s, n):
    s = ' '.join(str(s or '').split())
    return s if len(s) <= n else s[:n - 1].rstrip() + '\u2026'


class Unsure(Exception):
    """The person switched a sub-chat, and nobody can say for sure which chat it is now. soon: it may be clear in a moment."""
    def __init__(self, why, soon=False):
        super().__init__(why)
        self.soon = soon


class Places:
    """Who takes a place now, for the three limits. chats: {task: the chat it counts for, by its first id}, at: {task: its computer}.
    A start or message that waits for the person's yes takes one of its chat's places and none on a computer."""
    def __init__(self, app, recs, root):
        self.app, self.recs, self.root, self.chats, self.at = app, recs, root, {}, {}

    def take(self, did, chat=None):
        rec = self.recs.get(did)
        if rec:
            self.at[did] = rec['machine']
        if rec or chat:
            self.chats[did] = self.root(chat or rec.get('from'))

    def of(self, chat, but=None):
        root = self.root(chat)
        return sum(1 for did, k in self.chats.items() if k == root and did != but)

    def full(self, chat, machine):
        """Why a task has to wait, in plain words. None when it can start."""
        if chat and self.of(chat) >= WORK_MAX:
            return f'{NO_PLACE}: the chat that sent it has {WORK_MAX} chats working or waiting for an answer, the most at a time.'
        if sum(1 for m in self.at.values() if m == machine) >= COMPUTER_MAX:
            return f'{NO_PLACE} on {self.app._label(machine)}: {COMPUTER_MAX} chats that other chats started work there, the most at a time.'
        if len(self.at) >= ALL_MAX:
            return f'{NO_PLACE}: {ALL_MAX} chats that other chats started work on your computers, the most at a time.'
        return None


class SubChats:
    def __init__(self, app, dispatch, http_error, log):
        self.app, self.dispatch, self.HttpError, self.log = app, dispatch, http_error, log
        self.going = threading.Lock()  # one start or message at a time: what is counted and compared can't change meanwhile
        self.lock = threading.Lock()   # the links. Nothing else is locked while it is held
        # {"machine/sid" (or "machine/bg:<id>", until its chat has an id): {'machine', 'sid', 'by', 'id'?, 'at'}}
        self.links, self.mem = {}, durable.Memory(app.state_dir / 'subs.json', self._take)
        # What the person is asked about, by the id of its task: {'kind': 'start' or 'tell', 'body', 'machine', 'sid' (the
        # parent's), 'needs': [[key, words]], 'q': {the question}, 'at', 'over'?: why nothing came of it}. And what they
        # said: {"<parent> <key>": {'yes', 'at'}}, and by the id of the question
        self.held, self.said, self.asksm = {}, {}, durable.Memory(app.state_dir / 'subasks.json', self._take_asks)
        # Launches that ended without anyone knowing which chat they made, when that chat may have a sub-chat's limits: {job: as in
        # _launches, 'closed': since when it can't start any more, 'settled': it has its answer now}. The answers of launches like that: {"machine/sid": {'old', 'start', 'at'}}.
        # And the chats that are the person's own: {"machine/sid": at} (wrote, _keep_lost). None of it ends by itself: a chat doesn't
        # become the person's by waiting
        self.lost, self.made, self.own, self.lostm = {}, {}, {}, durable.Memory(app.state_dir / 'sublost.json', self._take_lost)
        self.asking, self.asked_at = threading.Lock(), {}
        with self.lock:
            self.mem.open()
            self.asksm.open()
            self.lostm.open()

    def _take_lost(self, d, status):
        good = lambda k, *keys: {a: b for a, b in ((d or {}).get(k) or {}).items() if isinstance(b, dict) and all(x in b for x in keys)}
        self.lost, self.made = good('lost', 'machine', 'old', 'start', 'out', 'over', 'bg_id'), good('made', 'old', 'start', 'at')
        self.own = {k: at for k, at in ((d or {}).get('own') or {}).items() if isinstance(at, (int, float))}

    def _save_lost(self):  # caller holds lock
        while True:  # too many: two become one that stands for both, so nothing gets through for being forgotten
            left = [(k, j) for k, j in self.lost.items() if not j.get('settled')]
            on = [j['machine'] for _, j in left]
            if len(left) <= LOST_KEEP:
                break
            (a, x), (b, y) = sorted((kv for kv in left if kv[1]['machine'] == max(on, key=on.count)), key=lambda kv: kv[1]['out'])[:2]
            closed = x.get('closed'), y.get('closed')
            both = dict(x, old=None, start={'link': {'by': 'chat'}, 'origin': {'sent': True}}, over=max(x['over'], y['over']), bg_id=None, job=None,
                        closed=None if None in closed else max(closed), heard=0)
            self.lost = {**{k: j for k, j in self.lost.items() if k not in (a, b)}, a: both}
        self.own = dict(sorted(self.own.items(), key=lambda kv: -kv[1])[:OWN_KEEP])
        self.made = dict(sorted(self.made.items(), key=lambda kv: -kv[1]['at'])[:MADE_KEEP])
        try:
            self.lostm.save({'lost': self.lost, 'made': self.made, 'own': self.own})
        except OSError:
            self.log('could not save sublost.json')

    def _take_asks(self, d, status):
        good = lambda k, *keys: {a: b for a, b in ((d or {}).get(k) or {}).items() if isinstance(b, dict) and all(x in b for x in keys)}
        self.held, self.said = good('held', 'kind', 'body', 'machine', 'sid', 'needs', 'q', 'at'), good('said', 'yes', 'at')

    def _asks_held(self):  # caller holds lock
        now = self.app.clock()
        self.held = {k: h for k, h in self.held.items() if now - h['at'] < HELD_KEEP}
        if len(self.said) > SAID_KEEP:
            self.said = dict(sorted(self.said.items(), key=lambda kv: -kv[1]['at'])[:SAID_KEEP])
        return {'held': self.held, 'said': self.said}

    def _take(self, d, status):
        self.links = {k: v for k, v in (d or {}).items() if isinstance(v, dict) and isinstance(v.get('sid'), str)
                      and isinstance(v.get('machine'), str) and v.get('by') in ('chat', 'you')}

    def _held(self):  # caller holds lock
        if len(self.links) > LINKS_KEEP:
            self.links = dict(sorted(self.links.items(), key=lambda kv: -(kv[1].get('at') or 0))[:LINKS_KEEP])
        return self.links

    # ---- the links
    def _link(self, k, rec):
        with self.lock:
            if not self.mem.open() or k in self.links:
                return
            self.links = dict(self.links, **{k: rec})  # (a new one: whoever reads it now has a whole one)
            try:
                self.mem.save(self._held())
            except OSError:
                self.log('could not save subs.json')
        threads = self.dispatch.threads
        if threads:
            threads._version += 1  # a sub-chat is no older or newer part of a chat with a similar name (Threads.parents)

    def born(self, did, rec):
        """A task's chat has an id."""
        src = rec.get('from') or {}
        if isinstance(rec.get('sid'), str) and isinstance(src.get('sid'), str):
            self._link(ck(rec['machine'], rec['sid']), {'machine': src['machine'], 'sid': src['sid'], 'by': 'chat', 'id': did,
                                                        'at': rec.get('created') or self.app.clock()})

    def job_done(self, job):
        """A chat that a person started under another one is there. And what a launch made, or that nobody knows it, is remembered."""
        self.catch_up()
        up = (job.get('plan') or {}).get('parent')
        if not isinstance(up, dict) or job.get('kind') != 'start' or job.get('state') != 'done':
            return
        key = job['sid'] if isinstance(job.get('sid'), str) else f"bg:{job['bg_id']}" if job.get('bg_id') else None
        if key:
            self._link(ck(job['machine'], key), {'machine': up['machine'], 'sid': up['sid'], 'by': 'you', 'at': self.app.clock()})

    def of(self, key, parents=None):
        """The link of this chat, or of the chat it carries on. None for one that is no sub-chat."""
        return self.dispatch._origin_of(self.links, key, self.dispatch._parents() if parents is None else parents)[0] if self.links else None

    def catch_up(self):
        """Links that are in the tasks and not in subs.json: it would not open or save when the chat started."""
        with self.dispatch.lock:
            recs = [(did, dict(r)) for did, r in self.dispatch.d.items() if r.get('sub') and isinstance(r.get('sid'), str)
                    and ck(r['machine'], r['sid']) not in self.links]
        for did, r in recs:
            self.born(did, r)
        self._keep_lost()

    def _line(self, key, parents):
        """This chat and those it carries on (Start fresh, Resume, Continue, compact), the newest first."""
        out = []
        while key and key not in out:
            out.append(key)
            up = parents.get(key)
            key = up[0] if up and up[1] in self.dispatch.LINKS else None
        return out

    # ---- a switch to another agent
    def _now(self, name, sid):
        """(computer, row) of the chat that took over from this one, or None when the person never switched it. Unsure when that
        can't be said: the caller then writes to nobody, and never to the old chat."""
        machines, threads, me = self.app.fleet.snapshot()['machines'], self.dispatch.threads, ck(name, sid)
        if threads:
            threads.observe(machines, save=False)
        parents, chats = self.dispatch._parents(), dict(threads.chats) if threads else {}
        rows = {ck(m['name'], s['sid']): (m, s) for m in machines for s in m.get('sessions') or [] if isinstance(s.get('sid'), str)}
        took = {}  # {chat: the one it took over from}, as the computers say it
        for k, c in [*chats.items(), *((k, dict(s, machine=m['name'])) for k, (m, s) in rows.items())]:
            if c.get('handover_of'):
                took[k] = ck(c['machine'], c['handover_of'])
        after = {}
        for k, (up, how) in parents.items():
            if how in self.dispatch.LINKS:
                after.setdefault(up, []).append(k)
        line = [me]  # this chat and all that came after it
        for k in line:
            line += [x for x in after.get(k, ()) if x not in line]
        switched = any(k != me and (parents[k][1] == 'handover' or k in took) for k in line)
        with self.app.jobs_lock:
            jobs = [{k: j.get(k) for k in ('state', 'machine', 'sid', 'unclear', 'cancel', 'finished')} for j in self.app.jobs.values() if j.get('kind') == 'handover'
                    and ck(*self.app._chat_of('handover', j.get('machine'), j.get('plan'))) in line]
        for j in jobs:
            if j['state'] not in ('done', 'error'):
                if not j['cancel']:
                    raise Unsure('The user is switching this chat to another agent right now.', soon=True)
            elif j['state'] == 'done' and j['sid'] and ck(j['machine'], j['sid']) not in line or not switched and (j['state'] == 'done' or j['unclear']):
                if j['state'] == 'done' and self.app.clock() - (j['finished'] or 0) < SWITCH_SLACK:
                    raise Unsure("The user just switched this chat to another agent, and the new chat isn't on the list yet.", soon=True)
                raise Unsure("The user switched this chat to another agent, and Switchboard can't find the new chat.")
        if any(up in line and k not in line for k, up in took.items()):  # the person took the two apart, say
            raise Unsure("The user switched this chat to another agent, and the new chat doesn't belong to it on the board.")
        if not switched:
            return None
        ends = [k for k in line if not after.get(k)]
        if len(ends) != 1:
            raise Unsure('The user switched this chat to another agent, and more than one chat goes on from it.')
        m, s = rows.get(ends[0], (None, None))
        if s is None:
            raise Unsure("The user switched this chat to another agent, and the new chat isn't on the list.")
        if not m.get('online') or m.get('agents_ok') is False:
            raise Unsure(f"The user switched this chat to another agent, and {self.app._label(m['name'])} can't say how the new chat is right now.", soon=True)
        used = lambda k: (chats.get(k) or {}).get('ended') or 0
        if any(used(k) > used(ends[0]) + SWITCH_SLACK for k in line[:-1]):
            raise Unsure('The user switched this chat to another agent, and has used the old chat since.')
        return m['name'], s

    def follow(self, did):
        """The task of a sub-chat that the person switched goes on in the chat that took over. Unsure when that isn't clear."""
        d = self.dispatch
        with d.lock:
            rec = dict(d.d.get(did) or {})
        if not rec.get('sub') or not rec.get('sid'):  # (a message on its way has none, and still() looks before it goes out)
            return
        now = self._now(rec['machine'], rec['sid'])
        if now is None:
            return
        name, row = now
        agent = row.get('agent') or CLAUDE
        # a message that failed is still one that failed. Else the task goes by what the new chat does
        drop = ('bg_id',) if rec['state'] == 'failed' and rec.get('unsent') else d.PER_TURN + ('bg_id',)
        new = {k: v for k, v in rec.items() if k not in drop}
        new.update(machine=name, sid=row['sid'], url=row.get('url'), agent=agent, folder=row['folder'] if row.get('folder') is not None else rec.get('folder'),
                   account=row.get('account') or (agent if agent in ACP else fleet_mod.ACCOUNT_DEFAULT),
                   switched={'from': rec.get('agent') or CLAUDE, 'to': agent})
        if drop != ('bg_id',):
            new.update(state='working', launched=row.get('started') or self.app.clock())
        with d.lock:
            cur = d.d.get(did)
            if cur is not None and (cur.get('sid'), cur.get('job')) == (rec['sid'], rec.get('job')):
                d.d[did] = new
                d._save()

    @staticmethod
    def switch_note(rec):
        """What the parent is told about a switch, or ''."""
        sw = rec.get('switched')
        if not sw:
            return ''
        a, b = AGENT_WORD.get(sw['from'], 'another agent'), AGENT_WORD.get(sw['to'], 'another agent')
        return (f'The user switched this chat from {a} to {b}, so {b} answers now.' if a != b else
                f'The user switched this chat to a new {b} chat, which answers now.')

    # ---- the board
    def mark(self, machines):
        """A sub-chat's row gets `parent`, and the row of its parent `subs`."""
        self.catch_up()
        if not self.links:
            return
        rows = {}
        for m in machines:
            for part in ('replaced', 'sessions'):
                for s in m.get(part) or []:
                    s.pop('parent', None)
                    s.pop('subs', None)
                    if isinstance(s.get('sid'), str):
                        rows[ck(m['name'], s['sid'])] = (m, s, part)
                        wait = self.links.get(ck(m['name'], f"bg:{s.get('bg_id')}")) if s.get('bg_id') else None
                        if wait:
                            self._link(ck(m['name'], s['sid']), wait)
        parents, heads = self.dispatch._parents(), {}
        for k, (m, s, part) in sorted(rows.items(), key=lambda x: (x[1][2] == 'sessions', x[1][1].get('started') or 0)):
            for old in self._line(k, parents):
                heads[old] = k  # the newest chat that carries `old` on is where it is now
        chats = self.dispatch.threads.chats if self.dispatch.threads else {}
        for k, (m, s, part) in rows.items():
            link = self.of(k, parents)
            up = link and ck(link['machine'], link['sid'])
            head = heads.get(up, up)
            if not link or head == k:
                continue
            name, sid = head.split('/', 1)
            over = rows[head][1] if head in rows else None
            s['parent'] = {'machine': name, 'sid': sid, 'title': (over or chats.get(up) or {}).get('title')}
            if over is not None and part == 'sessions':
                n = over.setdefault('subs', {'total': 0, 'working': 0, 'asking': 0})
                n['total'] += 1
                n['working'] += s.get('activity') in ('working', 'stalled')
                n['asking'] += s.get('activity') in ('needs', 'parked')

    # ---- whose limits a chat has. Every call that a sub-chat may not make asks limited(), and nothing else.
    # The rule: a launch is a start or wake that went out. Only its own answer says which chat it made: its job, or its computer
    # by the background id. Until then every chat that it could have made is in doubt, when it may have made one with the limit.
    # The person ends the doubt about a chat by writing in it. Nothing else does, and no time.
    def limited(self, what, name, sid):
        """Does this chat have the limit `what`? 'send': tasks to other computers (run_on), 'start': chats of its own (start_chat),
        'under': chats that a person starts under it. A chat is started, or goes on under a new id, before the server hears which id that is,
        and it may ask something meanwhile. So as long as it may be such a chat this waits a moment, with nothing locked, and then
        refuses. sid None: a caller that couldn't say which chat it is (run_on)."""
        self.app.need_jobs()
        with self.dispatch.lock:
            self.dispatch._need()
        with self.lock:
            self.mem.need()
            self.lostm.need()
        self.catch_up()
        seen = lambda: self.dispatch.threads and self.dispatch.threads.observe(self.app.fleet.snapshot()['machines'], save=False)
        seen()  # it is there from now on, whatever is started or woken after this
        if not sid:  # any chat that runs there now may be the one that asks, so an old list won't do
            since = self.app.fleet.clock()
            self.app.fleet.look(name)
            seen()
            st = self.app.fleet.state.get(name) or {}
            if not st.get('online') or st.get('agents_ok') is False or (st.get('asked') or 0) < since or self._limit(what, name, None) is not False:
                raise self.HttpError(409, NO_SID)
            return False
        until = time.monotonic() + WAKE_LOOKS * WAKE_EVERY
        for n in range(WAKE_LOOKS + 1):
            is_ = self._limit(what, name, sid)
            if is_ in (True, GUESS, False):
                return is_ is not False
            if n == 0:  # the computer may know already which chat goes on from which
                self.app.fleet.look(name, timeout=3)
                seen()
            elif is_ == LOST or time.monotonic() > until:
                break
            else:
                self.app.sleep(WAKE_EVERY)
        raise self.HttpError(409, IS_LOST if is_ == LOST else NOT_SURE)

    def _limit(self, what, name, sid):
        """limited() as far as it can be said now: True, GUESS (its name says so), False, None while a launch is on its way that could have made
        this chat, or LOST when its job has ended and didn't say."""
        verdict, rows, may, _, _ = self._judge(what)
        if sid:
            return verdict(ck(name, sid))
        on = [k for k, s in rows.items() if k.split('/', 1)[0] == name and s.get('status') not in (None, 'stopped')]
        return None if any(j['machine'] == name and j.get('closed') is None for j in may) or any(verdict(k) is not False for k in on) else False

    def _judge(self, what):
        """(verdict(chat) -> as _limit, {chat: its row}, the launches without an answer that may have made a chat with this limit, all without an
        answer, {chat: (the one it goes on from, what started it, is it a copy)} as the launches themselves say)."""
        launches = self._launches()  # (before the links are read: what a job has made is in one of the two)
        threads, parents = self.dispatch.threads, self.dispatch._parents()
        store, chats = threads.store() if threads else {'auto': {}, 'unlinked': {}}, dict(threads.chats) if threads else {}
        with self.dispatch.lock:
            origins = dict(self.dispatch.o)
        with self.lock:
            links, lost, own, was = self.links, dict(self.lost), dict(self.own), dict(self.made)
        machines, rows, bgs, marks, made, still = self.app.fleet.snapshot()['machines'], {}, {}, {}, {}, []
        skew, now = {m['name']: abs(m.get('skew') or 0) for m in machines}, self.app.clock()
        for m in machines:
            for part in ('replaced', 'sessions'):
                for s in m.get(part) or []:
                    if isinstance(s.get('sid'), str):
                        rows[ck(m['name'], s['sid'])] = s
                        if s.get('bg_id') and not s.get('unsent'):  # (unsent: a Codex chat without an id of its own yet)
                            bgs.setdefault((m['name'], s['bg_id']), []).append(ck(m['name'], s['sid']))
        for k, c in chats.items():  # what the computers themselves say goes on from what. Threads.parents also guesses, from names
            by = c.get('by') or {}
            if by.get('sid'):
                marks.setdefault(ck(by.get('machine') or c['machine'], by['sid']), []).append(k)
            if c.get('handover_of'):
                marks.setdefault(k, []).append(ck(c['machine'], c['handover_of']))
        for j in [*(dict(lost.get(j['id']) or {}, **j) for j in launches), *(dict(j, id=k) for k, j in lost.items() if k not in {x['id'] for x in launches})]:
            j['bg_id'] = j['bg_id'] or (lost.get(j['id']) or {}).get('bg_id')  # (its computer may have told it only later)
            there = bgs.get((j['machine'], j['bg_id']), []) if j['bg_id'] else []
            for k in [*([j['new']] if j.get('new') else []), *there]:
                if k != j['old']:  # (else it went on under its own id, which says nothing about where it is from)
                    made.setdefault(k, (j['old'], j['start'], j.get('fork')))
            if not there and not j.get('new') and not j.get('settled'):
                still.append(j)
        says = {**{k: (v['old'], v['start'], None) for k, v in was.items()}, **made}

        def has(link, origin):
            return bool(link and link['by'] == 'chat' if what == 'send' else link if what == 'under' else link or origin and not origin.get('mine'))

        def walk(me, guess):
            """(Is there such a limit on this chat, or on one it goes on from? The first chats on the way of which nobody knows where they are
            from: [(chat, when it was first listed, when it began)].) guess: also go by names. A link counts as soon as it is known, also
            while the computers don't list both chats."""
            todo, done, ends = [(me, now, None, None, None, False)], set(), []
            while todo:
                k, seen, began, link, origin, sure = todo.pop()
                if (k, sure) in done:
                    continue
                done.add((k, sure))
                c = chats.get(k)
                at = (rows.get(k) or {}).get('started') or (0 if not c or c.get('start_guess') else c.get('started')) or 0  # (it may be off the list)
                at = max(0, at) - skew.get(k.split('/', 1)[0], 0)
                if c or k == me:  # one that goes on from another was there no earlier than that one. (No `seen`: listed long ago)
                    seen, began = min(seen, c.get('seen') or 0) if c else seen, at if began is None else min(began, at)
                old, start, _ = says.get(k) or (None, None, None)
                link, origin = link or links.get(k) or (start or {}).get('link'), origin or origins.get(k) or (start or {}).get('origin')
                if has(link, origin):
                    return True, []
                up = parents.get(k)
                cut = k in store['unlinked'] or bool(up) and up[1] == 'linked'  # the person said what it belongs to
                on = [] if cut else [x for x in (old, (store['auto'].get(k) or {}).get('to'), *marks.get(k, [])) if x and x != k]
                sure = sure or k in own or k in links or k in origins or start is not None  # the person or its own start says what it is
                if not on and not sure:
                    ends.append((k, seen, began))
                    if guess and not cut and up and up[1] in self.dispatch.LINKS:
                        on = [up[0]]
                todo += [(x, seen, began, link, origin, sure) for x in on]
            return False, ends

        def could(end, j):
            k, seen, began = end
            return j['machine'] == k.split('/', 1)[0] and seen >= j['out'] and (j.get('closed') is None or began <= j['closed'])

        olds = {j['old']: walk(j['old'], True) for j in still if j['old']}
        may = [j for j in still if has((j['start'] or {}).get('link'), (j['start'] or {}).get('origin')) or j['old'] and olds[j['old']][0]]
        while True:  # and those that went on from a chat that one of these could have made
            ids = {j['id'] for j in may}
            more = [j for j in still if j['id'] not in ids and j['old'] and any(could(e, x) for e in olds[j['old']][1] for x in may)]
            if not more:
                break
            may += more

        def verdict(me):
            is_, ends = walk(me, False)
            if is_:
                return True
            if walk(me, True)[0]:
                return GUESS
            by = [j for j in may if any(could(e, j) for e in ends)]
            return False if not by else LOST if all(j['over'] is not None for j in by) else None
        return verdict, rows, may, still, made

    @staticmethod
    def _starts(job):
        """What a start makes: {'link'} or {'origin'}, {} for a person's own chat. None for a job that is no start."""
        plan = job.get('plan') or {}
        if job.get('kind') != 'start':
            return None
        if plan.get('sub') or plan.get('parent'):
            return {'link': {'by': 'chat' if plan.get('sub') else 'you'}}
        return {'origin': {'sent': True}} if plan.get('sent') else {}

    def _launches(self):
        """What the jobs say about new chats. `new`: the chat, None while nobody knows. `old`: the one it goes on from. `over`: when the job
        ended. `job`: its id on its computer, `there` when that computer has said it has it."""
        out = []
        with self.app.jobs_lock:
            for jid, j in self.app.jobs.items():
                kind, state = j.get('kind'), j.get('state')
                if kind != 'start' and kind not in WAKES:
                    continue
                new = ck(j['machine'], j['sid']) if state == 'done' and isinstance(j.get('sid'), str) else None
                if not new and not ((j.get('out') or j.get('inner')) and (state != 'error' or j.get('unclear') or j.get('maybe_sent'))):
                    continue
                out.append({'id': jid, 'machine': j.get('machine'), 'old': None if kind == 'start' else ck(*self.app._chat_of(kind, j.get('machine'), j.get('plan'))),
                            'start': self._starts(j), 'out': j.get('out') or 0, 'bg_id': j.get('bg_id'), 'new': new,
                            'over': (j.get('finished') or 0) if state in ('done', 'error') else None, 'job': j.get('inner') or j.get('want'),
                            'there': bool(j.get('inner')), 'fork': ((j.get('plan') or {}).get('req') or {}).get('fork') is True})
        return out

    def _keep_lost(self):
        """Jobs are forgotten after an hour. What they say about a chat that has limits or may have them is kept here, and a launch that ended
        without an answer until it has one."""
        jobs = {j['id']: j for j in self._launches()}
        if not self.lost and not jobs:
            return
        verdict, _, may, still, made = self._judge('start')
        with self.lock:
            if not self.lostm.open():
                return
            lost, was, own = dict(self.lost), self.made, self.own
        now, threads = self.app.clock(), self.dispatch.threads
        for k, (old, start, fork) in made.items():
            if old and not fork and threads and k not in threads.store()['auto'] and any(old == j['old'] for j in lost.values()):
                threads.record(k, old, 'resumed')
        plain = lambda j, **kw: dict({x: v for x, v in j.items() if x not in ('id', 'new')}, **kw)
        new, open_ = {j['id']: plain(j) for j in may if j['over'] is not None and j['id'] not in lost}, {j['id'] for j in still}
        # one that its computer listed: its job doesn't know it, and the chat may be off the list at the next look
        new.update({k: plain(lost.get(k) or j, settled=True) for k, j in jobs.items()
                    if j['over'] is not None and not j['new'] and k not in open_ and not (lost.get(k) or {}).get('settled')})
        gone = set(lost) - open_ - set(jobs)
        says = {k: {'old': old, 'start': start, 'at': now} for k, (old, start, _) in made.items()
                if k not in was and (start or old and verdict(old) is not False)}
        mine = {k: now for k, (old, start, _) in made.items() if start == {} and k not in own}
        if new or gone or says or mine:
            with self.lock:
                self.lost = {k: j for k, j in {**self.lost, **new}.items() if k not in gone}
                self.made, self.own = {**self.made, **says}, {**self.own, **mine}
                self._save_lost()

    def ask_lost(self):
        """After a poll: what became of the launches that ended without an answer? Their computer is asked, and as long as it says
        nothing final, the time it was there is counted."""
        if not self.lost or not self.asking.acquire(blocking=False):
            return
        try:
            left = ASK_AT_ONCE
            for jid, j in list(self.lost.items()):
                st, now = self.app.fleet.state.get(j['machine']) or {}, self.app.clock()
                at = st.get('as_of')
                if j.get('closed') is not None or j.get('settled') or not st.get('online') or not at:
                    continue
                gap, heard = at - (j.get('last') or 0), j.get('heard') or 0
                more = {'last': at, 'heard': heard + gap if 0 < gap <= HEARD_GAP else heard}
                if more['heard'] >= LAUNCH_MAX:
                    more['closed'] = now
                elif j.get('job') and left and now - self.asked_at.get(jid, 0) >= ASK_EVERY:
                    left, self.asked_at[jid] = left - 1, now
                    more.update(self._ask_one(j, now))
                self._heard(jid, more, save=len(more) > 2 or more['heard'] // 600 != heard // 600)
        finally:
            self.asking.release()

    def _ask_one(self, j, now):
        """What its computer says about one launch: {} while it can still start, else {'closed'} with what came of it."""
        try:
            r = self.app._call(j['machine'], {'verb': 'job', 'id': j['job'], 'drop': True}, timeout=10)
        except self.HttpError as e:
            if 'unknown job' not in str(e):
                return {}
            return {'closed': self.app.clock(), 'settled': not j.get('there') and now - j['out'] < LANDED_FOR}  # it is called off now (drop)
        if not r.get('finished'):  # ("took too long" isn't the end: it may start all the same)
            return {}
        return {'closed': self.app.clock(), 'settled': r.get('unstarted') is True or isinstance(r.get('sid'), str), **({'bg_id': r['bg_id']} if r.get('bg_id') else {}),
                **({'new': ck(j['machine'], r['sid'])} if isinstance(r.get('sid'), str) else {})}

    def _heard(self, jid, more, save):
        with self.lock:
            j = self.lost.get(jid)
            if not j:
                return
            new = more.pop('new', None)
            self.lost = dict(self.lost, **{jid: dict(j, **more)})  # (one that is settled now goes with its job, _keep_lost)
            if new and new != j['old']:
                self.made = {new: {'old': j['old'], 'start': j['start'], 'at': self.app.clock()}, **self.made}
            if save:
                self._save_lost()

    def wrote(self, name, sid, typed=False):
        """The person wrote in this chat: from an app or (typed) in the terminal it is open in. One that nobody can place, or that only its
        name makes a sub-chat, is their own then. A known sub-chat stays one."""
        if typed:
            row = next((s for m in self.app.fleet.snapshot()['machines'] if m['name'] == name for s in m.get('sessions') or [] if s.get('sid') == sid), {})
            if row.get('kind') != 'interactive' or row.get('status') not in RUNS:  # what a chat sends another one is a prompt there too
                return
        try:
            if self._limit('start', name, sid) in (None, LOST, GUESS):
                with self.lock:
                    if self.lostm.open() and ck(name, sid) not in self.own:
                        self.own[ck(name, sid)] = self.app.clock()
                        self._save_lost()
        except Exception as e:  # the message goes out all the same
            self.log(f'could not note whose chat this is: {e!r}')

    def maybe_one(self, name, sid):
        """Is this a sub-chat, or may it be one? For what can't wait."""
        return self._limit('under', name, sid) is not False

    # ---- who may do what
    def _caller(self, src):
        """(computer, chat) a request says it comes from, its shape checked."""
        src = src if isinstance(src, dict) else {}
        name, sid = src.get('machine'), src.get('sid')
        if not isinstance(name, str) or name not in self.app.fleet.machines or not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise self.HttpError(400, 'Could not tell which chat this is.')
        return name, sid

    def person(self, body):
        """`parent` of a chat that a person starts (POST /api/new), checked, as a piece of its plan."""
        if body.get('parent') is None:
            return {}
        name, sid = self._caller(body['parent'])
        self.app._session(name, sid, look=True)
        if self.limited('under', name, sid):
            raise self.HttpError(409, "This chat belongs to another chat, so it can't have chats of its own.")
        return {'parent': {'machine': name, 'sid': sid}}

    def under(self, name, body):
        """The body of POST /api/new, for a chat under another one: refused where a link can't be made, and on its parent's own
        account when the agent is the same and the person picked none. Never the folder's account, nor another one instead."""
        if body.get('parent') is None:
            return body
        app = self.app
        if name == 'auto':
            raise self.HttpError(400, 'Pick a computer for a chat under another one.')
        up = self.person(body)['parent']
        app.sure_of(name, 'whether a chat under another one can start there')
        if FEATURE not in ((app.fleet.state.get(name) or {}).get('features') or []):
            raise self.HttpError(409, f'Update Switchboard on {app._label(name)} to start a chat under another one there.')
        row, agent = app._session(up['machine'], up['sid'], look=True)[1], body.get('agent') or CLAUDE
        if body.get('account') or agent in ACP or (row.get('agent') or CLAUDE) != agent:
            return body
        acct = row.get('account') or (fleet_mod.ACCOUNT_DEFAULT if agent == CLAUDE else None)
        if acct and acct not in app.fleet.accounts_of(name):
            raise self.HttpError(409, f"{app._label(name)} doesn't have the account this chat is on. Pick an account there.")
        return dict(body, account=acct) if acct else body

    def fits(self, name, req):
        """HttpError when a start names a model that its account is known not to have: Codex and an account with an API of its
        own (Silk Compute) list theirs. A name like opus counts when the account has a model for it."""
        row = next((a for a in (self.app.fleet.state.get(name) or {}).get('accounts') or [] if a.get('id') == req.get('account')), None)
        asked = [req.get('model') or (req.get('codex') or {}).get('model')]
        asked += [m for f in req.get('flags') or [] if f[0] == '--fallback-model' and len(f) > 1 for m in f[1].split(',')]
        asked = [m for m in asked if m]
        if not row or not asked or not (row.get('endpoint') or row.get('agent') == CODEX):
            return
        slots = (row.get('endpoint') or {}).get('models') or {}
        has = {m['id'] for m in row.get('models') or []} | set(slots.values()) | (set(slots) - {'default', 'small_fast'})
        if not has:
            if row.get('endpoint'):
                raise self.HttpError(409, f"Switchboard doesn't know yet which models {row['name']} has. Try again in a minute, or leave the model out.")
            return
        for m in asked:
            if m not in has and re.sub(r'\[1m\]$', '', m) not in has:
                raise self.HttpError(400, f"{row['name']} has no model called {m[:60]}.")

    def _live(self, src):
        """(computer, row) of the chat that asks, which has to run: what it may do now is what its sub-chats may."""
        name, sid = self._caller(src)
        self.app.fleet.look(name)  # its mode may have changed since the last list
        try:
            m, s = self.app._session(name, sid, look=True)
        except self.HttpError:
            m, s = None, None
        if s is None or not m.get('online') or m.get('agents_ok') is False or s.get('status') not in RUNS:
            raise self.HttpError(409, "Switchboard can't see this chat running right now, so it can't act for it. Try again in a minute.")
        return name, s

    def _goes_on(self, src):
        """The chat that asked for something earlier or, once it is over, the newest one that carries it on (Start fresh, a
        switch to another agent). What it may do is read there."""
        name, sid = self._caller(src)
        self.app.fleet.look(name)
        on = [(s.get('started') or 0, m['name'], s['sid']) for m in self.app.fleet.snapshot()['machines'] for s in m.get('sessions') or []
              if isinstance(s.get('sid'), str) and s.get('status') in RUNS]
        if any((m, s) == (name, sid) for _, m, s in on):
            return src
        parents = self.dispatch._parents()
        on = [x for x in on if ck(name, sid) in self._line(ck(x[1], x[2]), parents)]
        return dict(zip(('machine', 'sid'), max(on)[1:])) if on else src

    def _parent(self, src):
        """(computer, row) of the chat that asks for a sub-chat. Only a person started it."""
        name, s = self._live(src)
        if self.limited('start', name, s['sid']):
            raise self.HttpError(409, "Another chat started this one, so it can't start chats of its own. Do the work here, or say in your report what is left.")
        if s.get('agent') in ACP:  # it has no tools of Switchboard's, and what it follows can't be read
            raise self.HttpError(409, f"An {AGENT_WORD[s['agent']]} chat can't start other chats.")
        return name, s

    def may_send(self, name, sid):
        """run_on from a chat. One that a chat started doesn't send tasks on: they'd have their computer's own permissions."""
        if self.limited('send', name, sid):
            raise self.HttpError(409, "Another chat started this one, so it can't send tasks to other computers.")

    def mine(self, did, src, any_=False):
        """The task record of this caller's own sub-chat, or a 404 that says no more than that. any_: also of a task it sent with run_on.
        Another chat's gets a 409 then: a "no such task" would have it sent again."""
        name, sid = self._caller(src)
        with self.dispatch.lock:
            self.dispatch._need()
            rec = dict(self.dispatch.d.get(did) or {})
        up = rec.get('from') or {}
        if any_ and rec and not rec.get('sub'):
            if not up.get('sid'):
                raise self.HttpError(409, "Switchboard doesn't know which chat sent that task, so only the user can message or stop it.")
            if ck(up.get('machine'), up['sid']) not in self._line(ck(name, sid), self.dispatch._parents()):
                raise self.HttpError(409, "Another chat sent that task, so this one can't read, message or stop it.")
            return rec
        if not rec.get('sub') or ck(up.get('machine'), up.get('sid')) not in self._line(ck(name, sid), self.dispatch._parents()):
            raise self.HttpError(404, NO_CHAT)
        return rec

    def _askers(self, did):
        """The chat that started this task, or whose start or message the person is asked about. Nobody for a task of an unknown chat."""
        with self.dispatch.lock:
            self.dispatch._need()
            rec = self.dispatch.d.get(did) or {}
            ups = [rec['from']] if (rec.get('from') or {}).get('sid') else []
        with self.lock:
            ups += [self.held[did]] if did in self.held else []
        return {ck(u.get('machine'), u.get('sid')) for u in ups}

    def open_to(self, did, src):
        """May this one read the task without naming a chat? The apps do, and only a sub-chat's answers are for its parent alone."""
        with self.dispatch.lock:
            rec = self.dispatch.d.get(did)
        return not (src or {}).get('sid') and rec is not None and not rec.get('sub')

    def _is_sub(self, did):
        with self.dispatch.lock:
            return bool((self.dispatch.d.get(did) or {'sub': True}).get('sub'))  # (one that waits for its start has no record yet)

    def _waking(self, did, name, sid):
        """Can't it be said yet whether this caller started that task? A Claude chat goes on under a new id when it is woken, and may ask
        something before its job says which id that is. Only while the chat that did start the task is being woken on the caller's
        computer: any other caller gets its no at once. 'made': the job is done, and only the list doesn't have the new chat yet."""
        ups, me, parents = self._askers(did), ck(name, sid), self.dispatch._parents()
        if not ups or ups & set(self._line(me, parents)):
            return False
        now = self.app.clock()
        with self.app.jobs_lock:
            jobs = [(ck(*self.app._chat_of(j.get('kind'), j.get('machine'), j.get('plan'))), j.get('sid')) for j in self.app.jobs.values()
                    if j.get('machine') == name and j.get('kind') in WAKES and (j.get('out') or j.get('inner')) and
                    (j.get('state') not in ('done', 'error') or j['state'] == 'done' and now - (j.get('finished') or 0) < WAKE_KEEP)]
        jobs = [new for old, new in jobs if new in (None, sid) and old != me and ups & set(self._line(old, parents))]
        return 'made' if sid in jobs else bool(jobs)

    def woken(self, did, src):
        """Wait a moment for a caller that was only just woken. False: it still can't be said whether the task is its own. Nothing is
        locked meanwhile, and mine() has the last word all the same."""
        if not self._askers(did):
            return True
        if self.open_to(did, src):
            return True
        name, sid = self._caller(src)
        until = time.monotonic() + WAKE_LOOKS * WAKE_EVERY  # (a look at a slow computer takes a while too)
        for _ in range(WAKE_LOOKS):
            waking = self._waking(did, name, sid)
            if not waking:
                return True
            if waking == 'made':  # a link counts once both chats have been listed
                self.app.fleet.look(name, timeout=3)
                if self.dispatch.threads:
                    self.dispatch.threads.observe(self.app.fleet.snapshot()['machines'], save=False)
                if not self._waking(did, name, sid):
                    return True
            if time.monotonic() > until:
                break
            self.app.sleep(WAKE_EVERY)
        return not self._waking(did, name, sid)

    def just_woken(self, name, sid):
        """May this caller be a chat that was woken a moment ago, so that nobody knows yet under which ids it sent tasks?"""
        parents, seen = self.dispatch._parents(), ((self.dispatch.threads.chats if self.dispatch.threads else {}).get(ck(name, sid)) or {}).get('seen')
        now = self.app.clock()
        with self.app.jobs_lock:
            return ck(name, sid) not in parents and any(
                j.get('machine') == name and j.get('kind') in WAKES and (j.get('out') or j.get('inner')) and j.get('sid') in (None, sid)
                and (seen is None or seen >= (j.get('out') or 0))
                and (j.get('state') not in ('done', 'error') or j['state'] == 'done' and now - (j.get('finished') or 0) < WAKE_KEEP) for j in self.app.jobs.values())

    def _on(self):
        if not self.app.prefs()['chat_starts']:
            raise self.HttpError(409, 'The user turned off chats that start chats, in Settings. They can still start one under this chat themselves.')

    # ---- permissions
    def _mode(self, row):
        """What a chat may do now, as a Claude permission mode."""
        if row.get('agent') == CODEX:
            return codex_mode(codex_rights(row))
        return next((f[1] for f in self.app._runs_with(row)[0] if f[0] == '--permission-mode' and len(f) > 1), 'manual')

    def _rights(self, name, row, agent, target):
        """What a sub-chat of `row` starts with: {'flags': [...]} for Claude, {'codex': {...}} for Codex, {} for Antigravity
        and OpenCode, which ask before each step. Never more than the parent may do now."""
        app, label = self.app, self.app._label(target)
        limits = []
        if row.get('agent') == CODEX:
            codex = codex_rights(row)
            mode = codex_mode(codex)
        else:
            flags = app._runs_with(row)[0]
            mode = self._mode(row)
            limits = [f for f in flags if f[0] in LIMITS]  # (the person is asked about those another agent can't have)
            codex = TO_CODEX.get(mode, ASKS)
        if agent != CLAUDE:
            return {'codex': dict(codex)} if agent == CODEX else {}
        if target != name and any(f[0] == '--agent' for f in limits):
            raise self.HttpError(409, 'This chat runs as a saved agent of its own computer, so its chats can only start there.')
        perms, ask = ((app.fleet.state.get(target) or {}).get('models') or {}).get('perms') or (), app.ask_mode(target)
        if mode in flags_mod.ASK_MODES or mode not in perms:
            mode = ask  # by name: left out, the chat would start in that computer's own mode
        if not mode:
            raise self.HttpError(409, f"Update Switchboard on {label} to start chats there from another chat. It can't be told yet which permissions the chat may have.")
        flags = [['--permission-mode', mode]] + limits
        if app._carried_flags(target, flags) != flags:
            raise self.HttpError(409, f"{label} can't start a chat with the limits this chat runs with.")
        return {'flags': flags}

    def _rules(self, name, req):
        """({key: words}, unread, inside) of chat_rules on a computer. One that can't say has rules nobody knows."""
        try:
            if 'chat_rules' not in ((self.app.fleet.state.get(name) or {}).get('features') or []):
                raise ValueError
            r = self.app._call(name, dict(req, verb='chat_rules'), timeout=20)
            return {x['key']: x['text'] for x in r['rules']}, r['unread'] is not False, r.get('inside') is True
        except (self.HttpError, KeyError, TypeError, ValueError):
            return {}, True, False

    def _needs(self, home, up, agent, target, folder, acct, tell=None):
        """[(key, words)] of what the person has to agree to before this parent may have, or write to, such a sub-chat. The
        one place that decides it, for a start and for every message. A key changes with what it is about, so an answer
        counts for as long as nothing did. tell: (task record, message) for a message."""
        own, word = up.get('agent') or CLAUDE, AGENT_WORD[agent]
        same = agent == own and target == home and (acct or fleet_mod.ACCOUNT_DEFAULT) == (up.get('account') or fleet_mod.ACCOUNT_DEFAULT)
        out, here = [], target == home and up.get('folder') is not None and (folder or '').rstrip('/') == up['folder'].rstrip('/')
        if not (same and here):
            ask = {'agent': own, 'account': up.get('account'), 'cwd': up.get('cwd')}
            if target == home and not here:
                ask['look'] = folder or ''
            rules, unread, inside = self._rules(home, ask)
            if agent == own:  # it follows the rules that count there too
                there, _, _ = self._rules(target, {'agent': agent, 'account': acct, 'folder': folder or ''})
                rules = {k: v for k, v in rules.items() if k not in there}
            elif own == CLAUDE:
                for f in self.app._runs_with(up)[0]:
                    if f[0] in LIMITS:
                        rules[json.dumps(f)] = ': '.join([flags_mod.LABELS.get(f[0], f[0])] + [', '.join(f[1:])] * (len(f) > 1))
            if rules or unread:
                what = 'the new chat' if agent == own else word
                lines = [f'- {clip(x, 200)}' for x in list(rules.values())[:SHOWN]] + [f'- and {len(rules) - SHOWN} more'] * (len(rules) > SHOWN)
                said = [f"This chat has rules that {what} won't follow" + (' there:' if agent == own else ':')] + lines if rules else []
                if unread:
                    said.append(f"Switchboard couldn't read all the rules this chat follows, so there may be {'more' if rules else 'some'} that {what} won't follow.")
                out.append((f'rules {agent} {digest([sorted(rules), unread])[:24]}', '\n'.join(said)))
            if not (here or inside):
                out.append((f'folder {agent} {target} {folder}', f"It would work in {folder or 'the Claude folder'} on {self.app._label(target)}, outside this chat's folder."))
        if agent == AGY:
            out += self._lifts(target, folder)
        if tell:
            out += self._wider(up, *tell)
        return out

    def _tell_needs(self, home, up, rec, said):
        """_needs of a message. A task sent with run_on follows its own computer's rules and works in its folder from the start, so what
        counts there is only whether it may do more than its sender."""
        if not rec.get('sub'):
            return self._wider(up, rec, said)
        return self._needs(home, up, rec.get('agent') or CLAUDE, rec['machine'], rec.get('folder'),
                           rec.get('account') if rec.get('agent') not in ACP else None, (rec, said))

    def _lifts(self, name, folder):
        """What the person's own Antigravity settings on that computer let a chat there do without a question, as a need of _needs. Its
        helper goes by the same key (agy_lifts in sb.py), so a yes counts there until one of them changes."""
        try:
            r = self.app._call(name, {'verb': 'chat_rules', 'agent': AGY, 'folder': folder or ''}, timeout=20)
            says, key = [x['text'] for x in r['rules']], r['lifts']
            more = max(r.get('count') or 0, len(says)) - SHOWN
            if not isinstance(key, (str, type(None))):
                raise ValueError
        except (self.HttpError, KeyError, TypeError, ValueError):
            return [(f'lifts {name} unread', "Switchboard couldn't check whether your own Antigravity settings there let it act without asking you first.")]
        if key is None:  # a yes could not be kept to what is there now, so there is nothing to ask
            raise self.HttpError(409, f"{self.app._label(name)} can't read all of this, so nobody can tell what it lets Antigravity do without asking the user: "
                                      f"{clip(', '.join(says), 300)}. So nothing was started or sent. The user can start an Antigravity chat themselves.")
        lines = [f'- {clip(x, 200)}' for x in says[:SHOWN]] + [f'- and {more} more'] * (more > 0)
        return [(f'lifts {name} {key}', '\n'.join(['Your own Antigravity settings there may let it act without asking you first:'] + lines))] if key else []

    @staticmethod
    def _agreed(needs):
        """For the helper: the key of _lifts among needs that the person said yes to."""
        return next(({'lifts': k.split(' ')[-1]} for k, _ in needs if k.startswith('lifts ') and not k.endswith(' unread')), {})

    def _wider(self, up, rec, said):
        """What a sub-chat may do that its parent may not now, as a need of _needs. What a message starts it with counts, and
        what it runs with: Codex is resumed with the options it was launched with, whatever /permissions says since."""
        name, sid = rec['machine'], rec['sid']
        self.app.fleet.look(name)
        row, limits = self.app._session(name, sid, look=True)[1], []
        ours = self.app._runs_with(up)[0] if up.get('agent') != CODEX else codex_extras(up)
        if rec.get('agent') in ACP:
            if not rec.get('switched'):  # it asks before each step, and has no limits that could be missing unseen (_needs)
                return []
            # the person's own chat goes by the person's rules, and nothing there tells who wrote. So every message is asked about, also
            # the same words again (told)
            word = AGENT_WORD[rec['agent']]
            return [(f"wider {digest([name, sid, 'switched', said, rec.get('told') or 0])[:32]}",
                     f"You switched this chat to {word}. It follows your own {word} settings, also for what another chat writes to it.")]
        if rec.get('agent') == CODEX:
            has = codex_extras(row)
            runs = max(codex_runs(row.get('now')), ALL if (row.get('flags') or {}).get('bypass') else codex_runs(row.get('flags')))
        else:
            flags, now = self.app._runs_with(row)[0], (row.get('now') or {}).get('perm')
            modes = [m for m in (now, next((f[1] for f in flags if f[0] == '--permission-mode' and len(f) > 1), None)) if m]
            runs = max([CLAUDE_RUNS.get(m, ALL) for m in modes] or [ALL])
            has = [f for f in flags if f[0] in EXTRAS]
            if up.get('agent') != CODEX:
                limits = [f for f in ours if f[0] in LIMITS and f not in flags]
        extra = [f for f in has if f not in ours]  # only a person can have given it those
        may = CLAUDE_RUNS.get(self._mode(up), NOTHING) if up.get('agent') != CODEX else codex_runs(codex_rights(up))
        if runs <= may and not limits and not extra:
            return []
        more = [f"“{clip(row.get('title') or rec.get('name'), 80)}” may do more without asking than this chat may now."] if runs > may else []
        more += [f"It doesn't have a limit this chat has: {flags_mod.LABELS.get(f[0], f[0])}{': ' + ', '.join(f[1:]) if f[1:] else ''}." for f in limits]
        more += [f"It has something this chat doesn't have: {': '.join([EXTRA_WORDS.get(f[0]) or flags_mod.LABELS.get(f[0], f[0])] + [', '.join(f[1:])] * (len(f) > 1))}." for f in extra]
        return [(f'wider {digest([name, sid, runs, may, limits, extra, said])[:32]}', '\n'.join(more))]  # each message is a question of its own

    def still(self, name, plan):
        """A message is about to go out (App._drive). One that a chat sent may have waited, and its sender been narrowed."""
        if not any((x.get('by') or {}).get('app') == 'chat' for x in plan.get('said') or [] if isinstance(x, dict)):
            return
        sid = (plan.get('req') or {}).get('sid')
        self.app.fleet.look(name)
        try:
            moved = self._now(name, sid) and 'The user switched this chat to another agent meanwhile.'
        except Unsure as e:
            moved = str(e)
        if moved:
            raise self.HttpError(409, f'{moved} So the message was kept back.')
        with self.dispatch.lock:
            rec = next((dict(r) for r in self.dispatch.d.values() if r.get('machine') == name and r.get('state') == 'starting'
                        and (r.get('before') or {}).get('sid') == sid), None)
        if rec is None:
            return
        home, up = self._live(self._goes_on((rec.get('tell') or {}).get('from') or rec['from']))
        needs = self._tell_needs(home, up, dict(rec, sid=sid, told=(rec.get('told') or 1) - 1), (rec.get('tell') or {}).get('text'))
        if self._open_needs(home, up['sid'], needs):
            raise self.HttpError(409, 'That chat may do more than the chat that wrote to it may now, so the message was kept back. Sent again, it is '
                                      'held and the user is asked.')

    # ---- what the person is asked
    def _open_needs(self, name, sid, needs):
        """Those the person hasn't said yes to for this parent."""
        line = self._line(ck(name, sid), self.dispatch._parents())
        wider = next((k for k, _ in needs if k.startswith('wider ')), None)
        with self.lock:
            yes = lambda key: any((self.said.get(f'{k} {key}') or {}).get('yes') for k in line)
            needs = [n for n in needs if not yes(n[0])]
            if not wider:
                return needs
            # asked together with what counts for this message only, a yes to the rules or the folder counts for no more either
            return [n for n in ((k if k == wider else f'{wider} + {k}', w) for k, w in needs) if not yes(n[0])]

    def _hold(self, kind, did, body, home, up, agent, needs, at, **more):
        """Keep a start or a message until the person said yes to its open needs, and ask them. What the chat gets back."""
        name, start = ck(home, up['sid']), kind == 'start'
        qid = 'q-' + digest([name, sorted(k for k, _ in needs)])[:32]
        with self.lock:
            self.asksm.need()
            said = self.said.get(qid)
        if said and not said['yes']:
            raise self.HttpError(409, f"The user said no to {'this chat' if start else 'this message'}, so nothing was {'started' if start else 'sent'}. "
                                      "Don't ask for it another way. Do the work here, or tell the user what is left.")
        title, word = clip(up.get('title') or 'A chat', 80), {CLAUDE: 'a Claude', CODEX: 'a Codex', **{k: f"a{'' if a['name'][0] == 'G' else 'n'} {a['name']}" for k, a in ACP.items()}}[agent]
        lead = (f"“{title}” wants to start {word} chat: “{clip(body['task'], 200)}”" if start else
                f"“{title}” wants to write to its chat “{clip(more.get('name'), 80)}”: “{clip(body['text'], 200)}”")
        yes, no = ('Start it anyway', "Don't start") if start else ('Send it anyway', "Don't send")
        line = clip(f"Start {word} chat? " + ' '.join(w.split('\n')[0].rstrip(':') + '.' * w.split('\n')[0].endswith(':') for _, w in needs) if start else
                    f"Send a message to “{clip(more.get('name'), 60)}”? " + needs[0][1].split('\n')[0], 160)
        why = []  # the same words as in the question, each reason with its list apart so an app can fold it
        for w in '\n'.join(w for _, w in needs).split('\n'):
            if w.startswith('- ') and why:
                why[-1]['items'].append(w[2:])
            else:
                why.append({'text': w, 'items': []})
        about = dict(at, do=kind, agent=agent, name=more.get('name'), task=clip(body['task' if start else 'text'], 200), why=why, yes=yes, no=no,
                     on=self.app._label(at['machine']), lasts=all(not k.startswith('wider ') for k, _ in needs))
        now = self.app.clock()
        q = {'id': qid, 'kind': 'question', 'title': 'Start another chat' if start else 'Message to another chat', 'line': line, 'detail': [],
             'questions': [{'question': '\n\n'.join([lead] + [w for _, w in needs]), 'header': 'Another chat', 'multi': False,
                            'options': [{'label': yes, 'description': 'Counts for this chat and this agent, until something here changes.' if start else 'Only this message.'},
                                        {'label': no, 'description': 'The chat is told that you said no.'}]}],
             'choices': ['answer'], 'asked': now, 'expires': now + HELD_KEEP, 'note': None, 'agent': up.get('agent') or CLAUDE, 'by': 'switchboard',
             'about': about, 'hint': f"{'Wants to start ' + word + ' chat.' if start else 'Wants to write to its chat “' + clip(more.get('name'), 60) + '”.'} " + NEWER}
        with self.lock, self.asksm.change(self._asks_held):
            old = next((h['q'] for h in self.held.values() if h['q']['id'] == qid and not h.get('over')), None)
            self.held[did] = dict({'kind': kind, 'body': body, 'machine': home, 'sid': up['sid'], 'agent': agent, 'needs': [list(n) for n in needs],
                                   'q': old or q, 'at': now}, **more)
        self.app.bump()
        return self._waiting(did)

    def _waiting(self, did):
        with self.lock:
            h = self.held[did]
        what = 'before this chat starts' if h['kind'] == 'start' else 'before your message goes out'
        out = {'ok': True, 'id': did, 'state': 'waiting', 'sub': self._is_sub(did), 'agent': h.get('agent'), 'name': h.get('name'),
               'note': (h['switched'] + ' ' if h.get('switched') else '') +
                       f"Waiting for the user {what}. {h['q']['line']} The question is in Needs you, and only the user can answer it."}
        return out if h['kind'] == 'start' else dict(out, note=f"Your message waits for the user. {out['note']}")

    def _theirs(self, h, name, sid):
        return ck(h['machine'], h['sid']) in self._line(ck(name, sid), self.dispatch._parents())

    def waits(self, did, src):
        """check() of a start or message the person is asked about (Dispatch.status). None when there is nothing to say of it."""
        with self.lock:
            self.asksm.open()
            h = self.held.get(did)
        if h is None or not self._theirs(h, *self._caller(src)):
            return None
        if not h.get('over') and not self._open_needs(h['machine'], h['sid'], h['needs']):
            self._go(did)  # they said yes, and the server ended before it could go on
            with self.lock:
                h = self.held.get(did)
            if h is None:
                return None
        if not h.get('over'):
            return self._waiting(did)
        if h['kind'] == 'tell' and self.dispatch.d.get(did, {}).get('state') in ('starting', 'working'):
            return None
        return {'ok': True, 'id': did, 'state': 'failed', 'sub': self._is_sub(did), 'agent': h.get('agent'), 'name': h.get('name'), 'error': h['over']}

    def _questions(self):
        """(chat) -> its open questions, the oldest first."""
        with self.lock:
            open_ = sorted((h for h in self.held.values() if not h.get('over')), key=lambda h: h['at'])
        if not open_ or not self.app.prefs()['chat_starts']:
            return lambda key: []
        parents = self.dispatch._parents()

        def of(key):
            line, qs = self._line(key, parents), {}
            for h in open_:
                if ck(h['machine'], h['sid']) not in line:
                    continue
                q = qs.get(h['q']['id'])
                if q:  # the same question about another chat: one answer is for both, so it says so
                    q['about']['also'].append(clip(h.get('name'), 80))
                else:
                    qs[h['q']['id']] = dict(h['q'], about=dict(h['q'].get('about') or {}, also=[]))
            return list(qs.values())
        return of

    def asks(self, name, sid):
        return [dict(q) for q in self._questions()(ck(name, sid))]

    def surface(self, machines):
        """The parent's row says that it needs the person, and shows the question beside those of the chat itself."""
        of = self._questions() if self.held else None
        for m in machines if of else ():
            for s in m.get('sessions') or []:
                qs = of(ck(m['name'], s['sid'])) if isinstance(s.get('sid'), str) else []
                if qs:
                    s['asks'] = list(s.get('asks') or []) + [dict({k: v for k, v in q.items() if k not in ('detail', 'questions')}, more=True) for q in qs]
                    s.pop('asks_why', None)
                    if s.get('activity') not in ('needs', 'held'):
                        s.update(activity='needs', stalled=False, needs=qs[0]['hint'])

    def asked(self, qid):
        """Is this id one of the questions asked here?"""
        with self.lock:
            return isinstance(qid, str) and (qid in self.said or any(h['q']['id'] == qid for h in self.held.values()))

    def answer(self, body):
        """POST /api/answer to one of these questions: yes or no, by the person. It goes to the server only, never to the chat."""
        name, sid = self._caller(body)
        a = body.get('answers')
        pick = a[0].get('pick') if isinstance(a, list) and len(a) == 1 and isinstance(a[0], dict) else None
        if body.get('choice') != 'answer' or not isinstance(pick, list) or len(pick) != 1 or type(pick[0]) is not int or pick[0] not in (0, 1):
            raise self.HttpError(400, 'Pick one of the two answers.')
        yes, qid = pick[0] == 0, body['id']
        with self.lock:
            self.asksm.need()
            said, mine = self.said.get(qid), {k: h for k, h in self.held.items() if h['q']['id'] == qid}
        if said:
            if said['yes'] != yes:
                raise self.HttpError(409, 'This was answered already.')
            return {'ok': True, 'already': True}
        if not any(self._theirs(h, name, sid) for h in mine.values()):
            raise self.HttpError(400, 'That question is not of this chat.')
        now = self.app.clock()
        with self.lock, self.asksm.change(self._asks_held):  # first of all: whatever ends the server now, the answer is kept
            self.said[qid] = {'yes': yes, 'at': now}
            for k, h in mine.items():
                if yes:
                    self.said.update({f"{ck(h['machine'], h['sid'])} {n[0]}": {'yes': True, 'at': now} for n in h['needs']})
                else:
                    self.held[k] = dict(h, over=f"The user said no, so nothing was {'started' if h['kind'] == 'start' else 'sent'}. Don't ask for it another way.")
        why = [w for w in (self._go(k) for k, h in mine.items() if not h.get('over')) if w] if yes else []
        self.app.bump()
        return {'ok': True, **({'note': ' '.join(dict.fromkeys(why))} if why else {})}

    def _go(self, did):
        """The person said yes: the start or message goes its whole way again, so with what the parent may do by now. The task's
        id makes it one, however often this runs. Why nothing came of it, or None."""
        with self.lock:
            h = self.held.get(did)
        if h is None or h.get('over'):
            return None
        why = None
        try:
            body = dict(h['body'], **{'from': self._goes_on(h['body']['from'])})
            if (self.start(body) if h['kind'] == 'start' else self.tell(did, body)).get('state') == 'waiting':
                return None  # something changed meanwhile, and is asked about
        except Exception as e:
            if not isinstance(e, self.HttpError):
                self.log(f'held {did}: {e!r}')
            why = f"The user said yes, but it couldn't be {'started' if h['kind'] == 'start' else 'sent'}. {e}"
        if why:
            with self.lock, self.asksm.change(self._asks_held):
                self.held[did] = dict(h, over=why)
        else:
            self._went(did)
        return why

    def _went(self, did):
        """This start or message is on its way: there is nothing to ask about it any more."""
        with self.lock:
            if did in self.held:
                try:
                    with self.asksm.change(self._asks_held):
                        self.held.pop(did)
                except OSError:  # it is on its way all the same, and asked again it is the same one
                    self.log('could not save subasks.json')

    # ---- starting one
    def start(self, body):
        """POST /api/subchats {id?, from, task, agent?, model?, account?, machine?, folder?, name?}."""
        out = self.dispatch.start(body, self._start)
        if out.get('state') != 'waiting':
            self.mine(out['id'], body.get('from'))  # an id somebody else's task has is not this caller's to read
        return out

    def _start(self, did, body):
        app, bad = self.app, lambda why: self.HttpError(400, why)
        self._on()
        for k in ('agent', 'model', 'account', 'machine', 'folder', 'name'):
            if not isinstance(body.get(k), (str, type(None))) or len(body.get(k) or '') > 300:
                raise bad(f'{k} must be a short text')
        task = body.get('task')
        if not isinstance(task, str) or not task.strip():
            raise bad('The task is empty.')
        if len(task) > TASK_MAX:
            raise bad(f'The task is too long (at most {TASK_MAX} characters).')
        name = body.get('name') or None
        why = chatnames.name_wrong(name) if name else None
        if why:
            raise bad(chatnames.NAME_ERRORS[why])
        home, up = self._parent(body.get('from'))
        with self.lock:
            had = self.held.get(did)
        if had and not self._theirs(had, home, up['sid']):
            raise self.HttpError(404, NO_CHAT)
        target = body.get('machine') or home
        if target not in app.fleet.machines:
            raise bad(f'There is no computer called {target[:40]}. machines() lists them.')
        label = app._label(target)
        there = app.fleet.state.get(target) or {}
        if not there.get('online'):
            raise self.HttpError(409, f"{label} is off or can't be reached, so nothing was started.")
        acct = body.get('account') or None
        agent = (body.get('agent') or '').strip().lower() or (acct and app._account_agent(target, acct)) or up.get('agent') or CLAUDE
        if agent not in AGENTS:
            raise bad(fleet_mod.AGENTS_ARE)
        self._opens(target, agent)
        folder, shares, note = self._folder(home, up, target, body.get('folder'))
        same_agent = (up.get('agent') or CLAUDE) == agent
        if agent not in ACP and not acct and same_agent and (up.get('account') or fleet_mod.ACCOUNT_DEFAULT) in app.fleet.accounts_of(target):
            acct = up.get('account') or fleet_mod.ACCOUNT_DEFAULT  # its own account, as run_on has it. Never one picked by usage
        rights = self._rights(home, up, agent, target)
        can = 'any_name' in (there.get('features') or [])
        title = name or self.dispatch.topic(task, 64, can)
        # what the chat's own computer checks goes through the same doors as a chat a person starts
        ask = {'folder': folder, 'name': title, 'account': acct, 'model': body.get('model') or None,
               'prompt': f'{"Your task: " if COMMAND_RE.match(task) else ""}{task.strip()}\n\n{NOTE.format(a=app._label(home))}'}
        got = []
        keep = lambda n, plan, when=None: got.append(plan)
        if agent == CODEX:
            app._new_codex(target, dict(ask, agent=CODEX, codex=rights['codex']), 'web', keep)
        elif agent in ACP:
            if 'acp_report' not in (there.get('features') or []):
                raise self.HttpError(409, f'Update Switchboard on {label} to start {AGENT_WORD[agent]} chats there from another chat.')
            app._new_acp(target, dict(ask, agent=agent), 'web', keep)
            got[0]['req']['asks'] = True  # only if it asks before each step: the person's own OpenCode settings can turn that off
        else:
            got.append(self._claude(target, ask, rights['flags']))
        self.fits(target, got[0]['req'])
        plan = dict(got[0], by='chat', sent=True, sub=True)  # sent: no push for its launch
        key = hashlib.sha256(json.dumps([task.strip()] + [body.get(k) or None for k in ('agent', 'model', 'account', 'machine', 'folder', 'name')])
                             .encode()).hexdigest()[:24]
        rec = {'job': app.new_job(), 'from': {'machine': home, 'sid': up['sid']}, 'machine': target, 'task': task[:300], 'folder': folder,
               'name': title, 'created': app.clock(), 'state': 'starting', 'account': acct or (agent if agent in ACP else fleet_mod.ACCOUNT_DEFAULT),
               'sub': True, 'agent': agent, 'key': key}
        d, needs = self.dispatch, self._needs(home, up, agent, target, folder, rec['account'] if agent not in ACP else None)
        with self.going:
            there_is = self._again(home, up['sid'], key, did)
            if there_is:
                return there_is
            self._room(home, up['sid'], did)
            plan['req'].update(self._agreed(needs))
            needs = self._open_needs(home, up['sid'], needs)
            if needs:
                return self._hold('start', did, dict(body, id=did), home, up, agent, needs,
                                  {'model': body.get('model') or None, 'machine': target, 'folder': folder}, key=key, name=title)
            with d.placing:
                self._room(home, up['sid'], did)  # (a task may have taken the last place since)
                with d.lock:  # before its launch goes out: a server that ends in between still knows it
                    d.d[did] = rec
                    d._save()
            try:
                app._submit('start', target, plan, title, rec['job'])
            except Exception:
                with d.lock:
                    d.d.pop(did, None)
                    d._save()
                raise
        self._went(did)
        said = [f'It works in {folder or "the Claude folder"} on {label}, the same folder as this chat. Agree on who changes which files, so that '
                "you don't edit the same ones."] if shares else []
        return dict(d._answer(did, rec), agent=agent, name=title, folder=folder, shares_folder=shares, note=' '.join(said + note))

    def _opens(self, name, agent):
        """HttpError when macOS may ask the person at that Mac before it opens the agent's program (#638): the start would hang there
        until somebody answers, and nobody but the parent would know. It gets the sentence that says what to do."""
        st, os_ = self.app.fleet.state.get(name) or {}, self.app._os(name)
        if agent in ACP:
            self.app._sure_acp(name, agent)  # (turned off comes first)
            why = fleet_mod.acp_view(st.get(agent), os_, agent).get('why')
        else:
            has = fleet_mod.setup_view(st.get('agent_setup'), os_).get(agent) or {}
            why = has.get('why') if has.get('state') == 'unknown' else None
        if why:
            raise self.HttpError(409, f'Nothing was started. Somebody has to allow it on {self.app._label(name)} first. {why}')

    def _claude(self, target, ask, flags):
        app, acct, model = self.app, ask['account'], ask['model']
        if 'flags' not in ((app.fleet.state.get(target) or {}).get('features') or []):
            raise self.HttpError(409, f'Update Switchboard on {app._label(target)} to start chats there from another chat.')
        if acct and acct != fleet_mod.ACCOUNT_DEFAULT and acct not in app.fleet.accounts_of(target):
            raise self.HttpError(400, f'{app._label(target)} does not have that account.')
        if acct and app._account_agent(target, acct) not in (None, CLAUDE):
            raise self.HttpError(400, 'That account is not a Claude Code account.')
        if not app.model_ok(model, acct):
            raise self.HttpError(400, f'Claude Code has no model called {model[:60]}. machines() lists them.')
        app.check_folder(target, ask['folder'], False)
        req = {'verb': 'start', 'folder': ask['folder'], 'prompt': ask['prompt'], 'mode': 'normal', 'name': ask['name'], 'flags': flags}
        if acct and (acct != fleet_mod.ACCOUNT_DEFAULT or fleet_mod.ACCOUNTS_FEATURE in (app.fleet.state[target].get('features') or [])):
            req['account'] = acct
        if model:
            req['model'] = model
        return {'req': req, 'mkdir': None, 'chrome_machine': None, 'tools': None}

    def _folder(self, home, up, target, asked):
        """(folder, is it the one the parent works in, what to say about it)."""
        own = up.get('folder')
        if asked:
            return asked, target == home and asked.rstrip('/') == own, []
        if target == home:
            if own is None:
                raise self.HttpError(400, 'Say which folder: Switchboard may not open the one this chat works in.')
            return own, True, []
        here = re.split(r'[\\/]', (up.get('cwd') or '').rstrip('\\/'))[-1].lower()
        for rel in (self.app.feat.auto.caps(target) or {}).get('repos') or []:
            if here and isinstance(rel, str) and rel.rsplit('/', 1)[-1].lower() == here:
                return rel, False, [f'It works in {rel} on {self.app._label(target)}. Changes that are only on this computer are not there.']
        return '', False, [f"It works in {self.app._label(target)}'s Claude folder: no folder there has the name of this chat's."]

    def _all(self, name, sid):
        """{id: record} of what this chat started, also under its earlier ids."""
        line = self._line(ck(name, sid), self.dispatch._parents())
        with self.dispatch.lock:
            return {k: dict(r) for k, r in self.dispatch.d.items()
                    if r.get('sub') and ck((r.get('from') or {}).get('machine'), (r.get('from') or {}).get('sid')) in line}

    def _works(self, rec, machines=None):
        """Is this chat working, or on its way? One that sits there quiet isn't, also when it asked something in its report. What
        a computer that is away was doing counts as it was last seen. A task sent with run_on is over once it reported: only a
        person writes to it after that."""
        if rec['state'] == 'queued':
            return False  # in line
        if not rec.get('sid'):
            return rec['state'] != 'failed' or bool(rec.get('unsure')) and self.app.clock() - rec['created'] < SAME_FOR
        if rec['state'] in ('starting', 'working'):
            return True
        if not rec.get('sub') and rec['state'] != 'asked':
            return False
        m = next((m for m in machines or self.app.fleet.snapshot()['machines'] if m['name'] == rec['machine']), None) or {}
        row = next((s for s in m.get('sessions') or [] if s.get('sid') == rec['sid']), None)
        if not m.get('online') or m.get('agents_ok') is False or row is None:
            return rec['state'] == 'asked' and rec.get('asked') != 'report'
        return row.get('status') in ('busy', 'waiting')

    def places(self):
        """The places taken now (Places). None while the files that say so can't be read: then nobody knows."""
        d = self.dispatch
        with self.lock:
            if not self.asksm.open():
                return None
            held = {k: {'machine': h['machine'], 'sid': h['sid']} for k, h in self.held.items() if not h.get('over')}
        with d.lock:
            if not d._open():
                return None
            recs = {k: dict(r) for k, r in d.d.items() if isinstance(r.get('machine'), str) and isinstance(r.get('state'), str)
                    and isinstance(r.get('created'), (int, float))}
        parents, machines = d._parents(), self.app.fleet.snapshot()['machines']
        # a chat goes on under new ids: it counts as the first of them
        p = Places(self.app, recs, lambda c: self._line(ck((c or {}).get('machine'), (c or {}).get('sid')), parents)[-1])
        for did, chat in held.items():
            p.take(did, chat)
        for did, rec in recs.items():
            if rec['machine'] in self.app.fleet.machines and self._works(rec, machines):  # (one that was removed: nobody hears of it again)
                p.take(did)
        return p

    def line_full(self, chat):
        """Why this chat can't put one more task in the waiting line, or None."""
        parents = self.dispatch._parents()
        root = lambda c: self._line(ck((c or {}).get('machine'), (c or {}).get('sid')), parents)[-1]
        with self.dispatch.lock:
            ups = [r.get('from') for r in self.dispatch.d.values() if r.get('state') == 'queued']
        if sum(1 for u in ups if root(u) == root(chat)) >= LINE_MAX:
            return f'{LINE_MAX} tasks of this chat are waiting already, the most at a time. This one was not sent. Wait until some have started, or stop one.'
        if len(ups) >= LINES_MAX:
            return f'{LINES_MAX} tasks of all chats are waiting already, the most at a time. This one was not sent. Try again when some have started.'
        return None

    def _room(self, name, sid, did):
        """May one more of this chat's sub-chats work? Called for a start and for a message, which wakes one."""
        p = self.dispatch.later.places()
        if p is None:
            raise self.HttpError(503, "Switchboard can't read right now which chats are working, so nothing was started or sent. Try again in a moment.")
        if p.of({'machine': name, 'sid': sid}, did) >= WORK_MAX:
            raise self.HttpError(409, f'{WORK_MAX} chats of this chat are working or wait for the user, which is the most at a time. Wait with check until '
                                      'one is done.')

    def _again(self, name, sid, key, did_now):
        """The same chat asked for a second time under another id: an answer that got lost, or a model that repeats itself."""
        now = self.app.clock()
        with self.lock:
            held = next((k for k, h in self.held.items() if k != did_now and h.get('key') == key and not h.get('over') and self._theirs(h, name, sid)), None)
        if held:
            return self._waiting(held)
        for did, rec in sorted(self._all(name, sid).items(), key=lambda kv: -kv[1]['created']):
            if rec.get('key') != key:
                continue
            if rec['state'] == 'failed' and not rec.get('unsent'):  # (unsent: a message to it failed. The chat is there)
                if rec.get('unsure'):
                    raise self.HttpError(409, f'You started this before, and nobody knows what became of it. {UNSURE}')
                continue
            if now - rec['created'] < SAME_FOR or self._works(rec):
                return dict(self.dispatch._answer(did, rec), agent=rec.get('agent'), name=rec.get('name'), folder=rec.get('folder'), again=True,
                            note='You started this chat before, so this is the same one and nothing new was started. '
                                 + ("Your last message didn't reach it. Send it again with tell_chat. " if rec['state'] == 'failed' else '') +
                                 'To start another one with the same task, give it a different name.')
        return None

    # ---- a message to one
    def tell(self, did, body):
        """POST /api/subchats/<id>/tell {from, text, id?}: the caller's own sub-chat, or the chat of a task it sent, gets a message. The
        same id is one message."""
        d, text, mid = self.dispatch, body.get('text'), body.get('id')
        if not isinstance(text, str) or not text.strip() or len(text) > SAY_MAX:
            raise self.HttpError(400, f'Write a message of up to {SAY_MAX} characters.')
        if mid is not None and not (isinstance(mid, str) and MESSAGE_RE.fullmatch(mid)):
            raise self.HttpError(400, 'bad message id')
        said = hashlib.sha256(text.strip().encode()).hexdigest()[:24]
        self.app.need_jobs()
        if not self.woken(did, body.get('from')):
            raise self.HttpError(409, f'{NOT_YET} Nothing was sent. Send it again in a few seconds.')
        with self.going:
            last = self.mine(did, body.get('from'), True).get('tell') or {}
            self._on()
            self.app.need_jobs()  # a switch may be on its way
            self.app.fleet.look(self.mine(did, body.get('from'), True)['machine'])
            try:
                self.follow(did)
            except Unsure as e:
                raise self.HttpError(409, f"{e} So nothing was sent. {'Try again in a minute.' if e.soon else 'Ask the user which chat to use.'}")
            d.status(did)  # what it does now
            rec = self.mine(did, body.get('from'), True)
            why = None if rec.get('sub') else d.sent.persons(rec)
            if why:
                raise self.HttpError(409, f'{why} So only they can write to it, and nothing was sent.')
            if rec.get('stop'):
                raise self.HttpError(409, "It's being stopped, so nothing was sent.")
            told = {'note': self.switch_note(rec)} if rec.get('switched') else {}
            state, lost = rec['state'], rec['state'] == 'failed' and bool(rec.get('unsent'))
            if lost and rec.get('unsure') and last.get('text') == said and self.app.clock() - last['at'] < SAY_SAME:
                raise self.HttpError(409, 'Nobody knows whether this message arrived. Ask the user to look at that chat before you send it again.')
            if mid and mid == last.get('id') and (not lost or last.get('text') != said):
                if last.get('text') != said:
                    raise self.HttpError(409, 'That message id was used for another message.')
                return {'ok': True, 'id': did, 'state': 'working', **told}
            if not lost and last.get('text') == said and (state in ('starting', 'working') or self.app.clock() - last['at'] < SAY_SAME):
                return {'ok': True, 'id': did, 'state': state if state != 'starting' else 'working', 'again': True,
                        'note': 'You sent this message already, so it was not sent again.'}
            if not rec.get('sid'):
                raise self.HttpError(409, "It hasn't started yet. Call check first." if state == 'starting' else
                                     f"It didn't start, so there is nobody to tell. {rec.get('error') or ''}".strip())
            if state in ('starting', 'working'):
                raise self.HttpError(409, 'It is still working. Wait for its report with check, then tell it more.')
            if state == 'asked' and rec.get('asked') != 'report':  # a permission, or a question in the middle of its work
                raise self.HttpError(409, 'It waits at a prompt that only the user can answer, in Needs you.')
            if state == 'asked' and rec.get('passed_on'):
                raise self.HttpError(409, 'The user was asked that, so only they can answer it, in Needs you.')
            home, up = self._live(body.get('from'))
            with self.lock:
                held = self.held.get(did)
            if held and not held.get('over') and held.get('said') != said:
                raise self.HttpError(409, 'Another message to that chat waits for the user. Wait with check until they answered.')
            self._room(home, up['sid'], did)
            needs = self._tell_needs(home, up, rec, said)
            agreed, needs = self._agreed(needs), self._open_needs(home, up['sid'], needs)
            if needs:
                return self._hold('tell', did, dict(body, id=mid or 'm-' + os.urandom(8).hex()), home, up, rec.get('agent') or CLAUDE, needs,
                                  {'model': None, 'machine': rec['machine'], 'folder': rec.get('folder') or ''}, said=said, name=rec.get('name'),
                                  switched=told.get('note'))
            try:  # what it said last, so that this isn't taken for its answer
                r = self.app._call(rec['machine'], {'verb': 'report', 'sid': rec['sid']}, timeout=20)
                old = {'text': r.get('text') or '', 'at': r.get('at')}
            except self.HttpError as e:
                raise self.HttpError(409, f"{self.app._label(rec['machine'])} can't reach that chat right now, so nothing was sent. {e}")
            with d.placing:
                self._room(home, up['sid'], did)  # (a task may have taken the last place since)
                with d.lock:  # written down before it goes out: after a restart in between it counts as maybe sent, not as not sent
                    was = d.d.get(did)
                    if was is None:
                        raise self.HttpError(404, NO_CHAT)
                    if was.get('stop') or any(was.get(k) != rec.get(k) for k in ('state', 'sid', 'job')):
                        raise self.HttpError(409, 'It was stopped or changed meanwhile, so nothing was sent. Call check to see where it stands.')
                    # (later: how its first launch went. This message has a job of its own)
                    new = {k: v for k, v in was.items() if k not in d.PER_TURN + ('sid', 'url', 'bg_id', 'later')}
                    new.update(state='starting', job=None, told=(was.get('told') or 0) + 1,
                               tell={'id': mid, 'text': said, 'at': self.app.clock(), 'from': {'machine': home, 'sid': up['sid']}}, old=old,
                               before={k: was.get(k) for k in ('sid', 'url')})
                    d.d[did], d.arriving[did] = new, threading.Event()  # (arriving: it is not lost for having no job yet)
                    d._save()
            try:
                r = self._say(rec, SAID.format(text=text.strip()), 'm-' + os.urandom(8).hex() if lost else mid, agreed)  # (the job of the old id failed)
                if r.get('ok') is False:
                    raise self.HttpError(409, r.get('error') or 'It could not take the message.')
                with d.lock:
                    d.d[did]['job'] = r['job']  # (not `new`: a stop meanwhile puts another one in its place)
                    d._save()
            except Exception:
                with d.lock:  # it never went out: a job is what goes out, and there is none
                    stop = d.d[did].get('stop')  # asked for meanwhile: one that isn't over is still to be stopped
                    d.d[did] = dict(was, stop=stop) if stop and was['state'] in ('asked', 'working') else was
                    d._save()
                raise
            finally:
                with d.lock:
                    d.arriving.pop(did).set()
        self._went(did)
        return {'ok': True, 'id': did, 'state': 'working', **told}

    def _say(self, rec, text, mid, agreed=None):
        name, sid = rec['machine'], rec['sid']
        if rec.get('agent') != CODEX:
            return self.app.message({'machine': name, 'sid': sid, 'text': text, 'when': 'idle', 'id': mid}, 'chat', None, agreed)
        _, s = self.app._session(name, sid, look=True)
        if s.get('kind') == 'interactive' and s.get('status') not in (None, 'stopped'):
            raise self.HttpError(409, f'The user has this chat open in a terminal on {self.app._label(name)}, so only they can write to it now.')
        if s.get('status') == 'waiting':
            raise self.HttpError(409, 'It waits at a prompt that only the user can answer, in Needs you.')
        # Codex is resumed with the message as its next prompt, once it is quiet
        return self.app._submit('message', name, {'req': {'verb': 'resume', 'sid': sid, 'relaunch': True, 'prompt': text}, 'wait_idle': True,
                                                  'said': [{'text': text, 'id': mid, 'by': {'app': 'chat'}}]}, rec.get('name') or 'Codex chat')
