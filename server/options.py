"""Opt-in settings: features that send chat text to Claude, and changes to each machine's own Claude setup.
All are off for a new server. A server whose prefs.json is from before this list turns them on once
(migrate), so an install that had them keeps them. They travel to the agents with every poll (fleet._list_req)."""
import datetime, re, sys

# One description of each, for Settings, the setup screens and the terminal installer: (key, kind, label, what it does,
# what it sends or changes, what it uses of a plan or '' for nothing, what happens when it's off). Shown as written.
# People agree to these words, so they name everything a request holds: tests/test_options_sends.py builds each one.
PLAN = 'This uses your Claude plan.'
OPTIONS = (
    ('ai_ask_cards', 'ai', 'Summarize waiting chats',
     'Show a short explanation of what a chat needs.',
     "Switchboard sends the chat's last message, the command waiting for permission and what the chat says it needs to Claude.",
     PLAN,
     "When off, the card shows the chat's own words."),
    ('ai_chat_names', 'ai', 'Name new chats',
     'Suggest a name for a new chat from its first message.',
     'Switchboard sends the first message of a new chat to Claude.', PLAN,
     'When off, Switchboard uses the first few words of the message.'),
    ('ai_auto_machine', 'ai', 'Let Claude choose a computer for Auto',
     'Choose a computer for tasks you send to Auto.',
     "Switchboard sends Claude the first 4,000 characters of your task and the folder you chose. For each available choice, "
     "it also sends the computer's ID and display name, operating system, processor, graphics card, total and free memory, "
     'available tools, connected phones, up to 40 repository folders, the number of working chats and the capabilities you '
     'added.', PLAN,
     "When off, or if Claude can't choose, Auto checks the tools the task needs, matching repositories and free memory."),
    ('ai_stop_check', 'ai', 'Check unused commands and scheduled tasks',
     'A small Claude model checks whether a command is still in use or a scheduled task needs your attention. Each kind of '
     'check runs at most once a day for a chat.',
     "For commands, Switchboard sends Claude how long the chat has been idle, the idle limit, each running program's ID, "
     'command line, running time, processor use and open ports, plus output file names, when they last changed and their '
     'last lines. For scheduled tasks, it sends the current time, task text, schedule, creation time, whether the task '
     'repeats, past runs, when the chat started, recent messages and tool errors with their times. Switchboard can put a '
     'chat to sleep if its command is no longer in use. It leaves scheduled tasks running and tells you if they need '
     'attention.', PLAN,
     'When off, neither check runs and these chats stay open.'),
    ('setup_subagent_rule', 'setup', 'Choose models for Claude Code subagents',
     'Add a rule to ~/.claude/CLAUDE.md on each computer. It asks Claude Code to use Haiku for single lookups, Sonnet for '
     'searches, reading and summaries, and the default model for design, judgment and code.',
     'Switchboard leaves your own rule alone.',
     'Applying this setting sends no chat text to a model and uses none of your plan. Running subagents uses your account as usual.',
     'When off, Switchboard removes only the rule it added.'),
    ('setup_explore_agent', 'setup', "Use Sonnet for Claude Code's Explore agent",
     'Switchboard adds ~/.claude/agents/Explore.md on each computer unless you already have one.',
     'It asks Explore to search and read without making changes, and disables several editing tools.',
     'Saving this setting sends no chat text to a model and uses none of your plan. Running Explore uses your Claude account.',
     "When off, Switchboard removes the file only if it added it and you haven't changed it."),
    # {k} and {n} are the value picked in Settings (compact_at), as "300k" and "300000": filled() puts them in
    ('setup_compact_window', 'setup', 'Summarize older messages at {k} tokens',
     'Switchboard sets CLAUDE_CODE_AUTO_COMPACT_WINDOW={n} in ~/.claude/settings.json on each computer without its own '
     'limit. Models with smaller windows summarize earlier.',
     'Applying the setting sends no chat text to a model and uses none of your plan.',
     'Summarizing and rereading a chat can use your plan.',
     'When off, Switchboard removes only the unchanged value it added. Claude Code then follows its remaining settings.'),
    ('setup_shared_context', 'setup', 'Share instructions between Claude Code and Codex',
     'When a Codex chat starts, Switchboard can send its model your Claude Code instructions, including CLAUDE.md files, '
     'their imports, .claude/rules, ~/.claude/CLAUDE.md, memory for the folder and information about available skills. A '
     'Claude Code chat can receive Codex instructions from AGENTS.md files and ~/.codex/AGENTS.md, plus information about '
     'Codex and .agents skills. The chat can read relevant skill files when needed.',
     "Large files and long instructions may be shortened or left out. Switchboard doesn't copy or change the source files "
     'or share MCP servers.', "The extra text uses more of the receiving account's plan or API credit.",
     'When off, each agent uses its own instructions and skills.'),
    ('setup_own_codex', 'setup', 'Show other Codex chats in History',
     'Read chats you started outside Switchboard from ~/.codex on each computer.',
     "Their text and details go to your home computer and the apps connected to it. Switchboard doesn't change those chats.",
     'Reading them uses none of your plan.',
     'When off, Switchboard removes those outside chats from its History. Chats started through your Switchboard Codex '
     'accounts remain available, including those stored in the same folder.'),
)
KEYS = tuple(o[0] for o in OPTIONS)
MIGRATION = 'opt-in-2026-10'  # recorded in prefs.json "migrations" once it has run, so it never runs again
# Options that came later, each with its own one-time step: (name, keys). A server that ran before gets them on if
# it already lets Claude read chat text for something (any "ai" option on); one with all of those off, and a new
# server, keep them off like every other.
LATER = (('stop-check-2026-12', ('ai_stop_check',)),)
LATER_KEYS = tuple(k for _, keys in LATER for k in keys)
# Options that start off on every server, new or not: an install only has one once the user turns it on.
OFF_KEYS = ('setup_shared_context', 'setup_own_codex')
SENT = KEYS + ('antigravity', 'opencode', 'copilot', 'compact_at', 'summary_model', 'chat_starts')  # what a poll tells the computers
NOTIFY_QUIET_MIGRATION = 'notify-quiet-2026-12'
MIGRATIONS = (MIGRATION,) + tuple(name for name, _ in LATER) + (NOTIFY_QUIET_MIGRATION,)
# In prefs.json: true where whatever is on was chosen, because the settings started off or the person was asked. Installs
# from before #276 was fixed don't have it, and are asked once whether to keep what that bug turned on (asked).
UNSENT = 'options_unsent'  # in prefs.json: the names in SENT nobody chose on this server yet, so no computer is told of them
ANSWERED = 'opt_in_answered'
SLEEP_UNSET = 'auto_stop_unset'  # in prefs.json: a new server, and nobody has chosen when chats go to sleep or finished setup (#598)
ASK_KEYS = tuple(k for k in KEYS if k not in OFF_KEYS)  # what the bug turned on
ANSWERS = ('keep', 'off')

# Setup asks about notifications too, as one switch over all the kinds in NOTIFY (each has its own in Settings).
NOTIFY_ALL = ('notifications', 'notify', 'Phone notifications',
              'Turning this on enables iPhone alerts for questions and held messages. Choose other alerts in Settings.',
              "Alert text is sent through Apple's push service or a configured notification gateway. Requires a "
              'notification setup in ~/.config/switchboard/apns.json on your home computer.',
              'Notifications use none of your plan.',
              'When off, Switchboard sends no alerts to your phone.')
SETUP = OPTIONS + (NOTIFY_ALL,)  # what setup asks about, in this order
SETUP_KEYS = tuple(o[0] for o in SETUP)
# The settings there were when setup began to ask. prefs.json "options_seen" lists the ones a person has been told
# about; a server from before it was kept knew these. One added later is off everywhere and is mentioned once.
SEEN_FIRST = ('ai_ask_cards', 'ai_chat_names', 'ai_auto_machine', 'ai_stop_check', 'setup_subagent_rule',
              'setup_explore_agent', 'setup_compact_window', 'setup_shared_context', 'notifications')
WHERE = {'ai': 'Settings > AI and agent settings', 'setup': 'Settings > AI and agent settings',
         'notify': 'Settings > Notifications'}
WHERE_KEY = {'setup_compact_window': 'Settings > Context window'}

# Compact long chats at (setup_compact_window is its switch): the tokens a chat may reach before Claude Code
# compacts it. Claude Code takes 100k to 1M and holds a bigger value to the model's own window. A server that had
# the switch before the value existed means 300k, which is also the value recommended.
COMPACT_MIN, COMPACT_MAX, COMPACT_DEFAULT = 100_000, 1_000_000, 300_000
COMPACT_STOPS = (150_000, 200_000, 300_000, 500_000)  # the slider's stops; the last stop after these is "off"


def compact_at(v):
    """The stored compact window: a whole number of tokens in range, else 300k (nothing stored yet, or not a value)."""
    return v if isinstance(v, int) and not isinstance(v, bool) and COMPACT_MIN <= v <= COMPACT_MAX else COMPACT_DEFAULT


def compact_check(v):
    """A compact window as POSTed: the same rule, but anything else is refused (ValueError) instead of replaced."""
    if compact_at(v) is not v:
        raise ValueError(f'compact_at is a whole number of tokens from {COMPACT_MIN} to {COMPACT_MAX}')
    return v


def compact_seen(d):
    """What a machine said its own Claude Code settings hold (agent compact_state), checked; None when it said
    nothing (an older helper) or nothing usable."""
    if not isinstance(d, dict) or not isinstance(d.get('set'), bool):
        return None
    v, raw = d.get('value'), d.get('raw')
    return {'set': d['set'], 'own': d.get('own') is True and d['set'],
            'value': v if isinstance(v, int) and not isinstance(v, bool) and COMPACT_MIN <= v <= COMPACT_MAX else None,
            'raw': raw[:24] if isinstance(raw, str) else None,
            'other': d.get('other') if d.get('other') in ('setting', 'models') else None}


def _k(n):
    return f'{n // 1000}k' if n % 1000 == 0 and n < 1_000_000 else '1M' if n == 1_000_000 else f'{n:,}'


# Notifications, one setting for each kind: (key, label, what it sends). See NOTIFY_DEFAULT_ON for the initial selection.
NOTIFY = (
    ('ask', 'Questions',
     'Get one alert when a chat asks a question or needs permission. Switchboard waits about 10 seconds first. This '
     'setting also controls when questions reach your computers.'),
    ('finished', 'Finished chats',
     'Get an alert when a chat you started finishes after five minutes or more. This also enables finished-chat alerts '
     'on your computers. Sub-chats are excluded.'),
    ('held', 'Held messages',
     'Get one alert for each message Switchboard holds before sending it to a long chat whose cache has expired.'),
    ('jobs', 'Finished tasks',
     "Get an alert when a task you started finishes or fails while you're away. You can also get an alert when a check "
     'finds that a scheduled task needs you.'),
    ('budget', 'Hard limit',
     'Get an alert when a daily or 5-hour hard limit blocks new messages. It tells you which limit you reached and '
     'whether Switchboard could stop your working background chats.'),
)
NOTIFY_KEYS = tuple(n[0] for n in NOTIFY)
NOTIFY_DEFAULT_ON = ('ask', 'held')  # only when a chat the person started cannot go on without them
NOTIFY_DEFAULT_OFF = tuple(k for k in NOTIFY_KEYS if k not in NOTIFY_DEFAULT_ON)
NOTIFY_OLD = ('cleanup',)  # not sent any more (#645). An older app may still turn it on or off, and nothing comes of it


def notify_clean(d):
    """{kind: bool} for every kind of notification. Only kinds where a chat the person started cannot go on without
    them ('ask', 'held') default to on; 'finished', 'jobs' and 'budget' default to off unless explicitly turned on.
    Where every saved kind is off (a fresh server before setup), all stay off."""
    d = d if isinstance(d, dict) else {}
    known = [d[k] for k in NOTIFY_KEYS if isinstance(d.get(k), bool)]
    default_on = any(known) or not known
    return {k: (d[k] is True if isinstance(d.get(k), bool) else (default_on and k in NOTIFY_DEFAULT_ON))
            for k in NOTIFY_KEYS}


# What a phone shows instead of the names and words while "Hide text in alerts" is on. The server can't know whether a
# phone is locked, so the words are left out of everything it sends.
HIDDEN = {'ask': 'A chat needs your answer.', 'finished': 'A chat finished working.', 'held': 'A message is held.',
          'jobs': 'A task finished or failed.', 'budget': 'New chats are stopped by your budget.'}
QUIET_DEFAULT = {'on': False, 'from': '22:00', 'to': '07:00'}


def _minutes(v):
    """'22:30' -> 1350, or None."""
    m = re.fullmatch(r'([01]\d|2[0-3]):([0-5]\d)', v) if isinstance(v, str) else None
    return int(m.group(1)) * 60 + int(m.group(2)) if m else None


def quiet_clean(d):
    """The stored quiet hours, whole and usable: {on, from, to}. Off unless turned on."""
    d = d if isinstance(d, dict) else {}
    out = {k: d[k] if _minutes(d.get(k)) is not None else QUIET_DEFAULT[k] for k in ('from', 'to')}
    return dict(out, on=d.get('on') is True and out['from'] != out['to'])


def quiet_check(d, was):
    """Quiet hours as POSTed, any of {on, from, to}, on top of the ones before. ValueError says what is wrong."""
    if not isinstance(d, dict) or any(k not in QUIET_DEFAULT for k in d) or not isinstance(d.get('on', False), bool) \
            or any(k in d and _minutes(d[k]) is None for k in ('from', 'to')):
        raise ValueError('quiet_hours is {"on": true or false, "from": "22:00", "to": "07:00"}')
    out = dict(was, **d)
    if out['on'] and out['from'] == out['to']:
        raise ValueError('Quiet hours need a start and an end that differ.')
    return out


def quiet_now(q, now, tz=None):
    """Whether `now` is in the quiet hours, by the clock of the time zone the week's days are counted in."""
    if not q.get('on'):
        return False
    if tz is None:
        import fleet
        tz = fleet._zone(fleet.DAY_TZ)
    t = datetime.datetime.fromtimestamp(now, tz)
    at, a, b = t.hour * 60 + t.minute, _minutes(q['from']), _minutes(q['to'])
    return a <= at < b if a < b else at >= a or at < b


PUSH_ON = ('Apple delivers notifications to your iPhone. With direct delivery, Apple receives chat and computer names, '
           'short status messages, questions and links to chats. With a notification gateway, Switchboard encrypts the '
           "alert for your phone when it has the phone's key. Otherwise the gateway sends a general alert. Hide text "
           'leaves names and question text out of alerts. Notifications use none of your plan.')
PUSH_OFF = ('Your home computer needs a notification setup in ~/.config/switchboard/apns.json. You can use your own '
            'Apple push key or a notification gateway. Open the setup guide to choose one.')
PUSH_BROKEN = ("Couldn't send notifications. {why} Check the notification settings on your home computer. Switchboard "
               'checks for changes within a minute.')
PUSH_NO_PHONE = 'Your home computer is ready. Open Switchboard on your iPhone and allow notifications.'


def push_view(ready, state=None):
    """The "push" part of GET /api/prefs. `state` (Pushers.state) adds what an app needs to say more than on or off:
    "state" (ready, unset, broken), "why" when broken, how many phones are registered, and what became of the last
    notification. Without it (an App with no Pushers, as in tests) only ready and the words are known."""
    state = dict(state or {})
    kind = state.get('state') or ('ready' if ready else 'unset')
    explain = PUSH_OFF if kind == 'unset' else PUSH_BROKEN.replace('{why}', state.get('why') or '') if kind == 'broken' else PUSH_ON
    if kind == 'ready' and state.get('devices') == 0:
        explain = PUSH_NO_PHONE
    return {'ready': bool(ready), 'explain': explain, 'setup': None if ready else '~/.config/switchboard/apns.json',
            'state': kind, 'why': state.get('why'), 'devices': state.get('devices'), 'last': state.get('last'), 'test': bool(ready)}


def clean(d):
    """{key: bool} for every option; anything missing or not a bool is off."""
    d = d if isinstance(d, dict) else {}
    return {k: d.get(k) is True for k in KEYS}


def sent(prefs, wait=()):
    """What every computer's helper hears of them, without the ones in `wait`. One setting of the server, `antigravity`,
    is two of the helper's: chats with it, and its questions as answer cards. OpenCode's and GitHub Copilot's are cards whenever their chats are on, and only a helper that hears
    `opencode_chats` or `copilot_chats` lists those chats: an app from before it would take them for Claude Code's. `chat_starts` is on until someone turns it off."""
    on = prefs.get('antigravity') is True
    return dict({k: v for k, v in clean(prefs).items() if k not in wait}, **({} if 'antigravity' in wait else {'acp_chats': on, 'acp_cards': on}),
                **{f'{k}_chats': prefs.get(k) is True for k in ('opencode', 'copilot') if k not in wait},
                **({} if 'chat_starts' in wait else {'chat_starts': prefs.get('chat_starts') is not False}))


def unsent(raw):
    """The settings nobody chose on this server yet, from prefs.json as read. Only a server that started without one has any."""
    v = raw.get(UNSENT)
    return [k for k in SENT if k in v] if isinstance(v, list) else []


def still_unsent(raw, body, answered=False):
    """unsent() after a save of `body`. `answered`: someone was shown every optional setting. The switch for long chats
    shows its size with it, so choosing the switch chooses the size too."""
    now = set(body) | (set(KEYS) if answered else set())
    if 'setup_compact_window' in now:
        now.add('compact_at')
    return [k for k in unsent(raw) if k not in now]


def fresh():
    """prefs.json for a new server: everything optional off, notifications too, and nothing left to migrate or mention."""
    return dict(clean({}), notify={k: False for k in NOTIFY_KEYS}, migrations=list(MIGRATIONS), options_seen=list(SETUP_KEYS),
                **{ANSWERED: True, UNSENT: list(SENT), SLEEP_UNSET: True})


def migrate(stored, existing):
    """The options after the one-time migrations: (options, migrations, ran). `stored` is prefs.json as read; an
    install that had one before the first step gets the old defaults only for absent keys. Each later option has
    a step of its own (LATER)."""
    markers = stored.get('migrations')
    done = [m for m in markers if isinstance(m, str)] if isinstance(markers, list) else []
    opts, ran = clean(stored), False
    if MIGRATION not in done:
        if existing:
            opts.update({k: True for k in KEYS if k not in stored and k in SEEN_FIRST and k not in LATER_KEYS and k not in OFF_KEYS})
        done, ran = done + [MIGRATION], True
    for name, keys in LATER:
        if name not in done:
            if existing and any(opts[k] for k, kind, *_ in OPTIONS if kind == 'ai' and k not in LATER_KEYS):
                opts.update({k: True for k in keys if k not in stored})
            done, ran = done + [name], True
    return opts, done, ran


def filled(option, compact=None):
    """One of OPTIONS as a dict of its words, with the compact window's value put in."""
    at = compact_at(compact)
    key, kind, *words = option
    label, does, sends, usage, off = (w.replace('{k}', _k(at)).replace('{n}', str(at)) for w in words)
    return {'key': key, 'kind': kind, 'label': label, 'does': does, 'sends': sends, 'usage': usage, 'off': off,
            'explain': ' '.join(w for w in (does, sends, usage) if w)}


def listed(rows, compact=None):
    """`rows` of OPTIONS as filled() gives them. One that isn't written like the others is left out and logged, so it
    can't take the whole list down, and nobody is asked about a setting that doesn't say what it sends."""
    out = []
    for o in rows:
        try:
            out.append(filled(o, compact))
        except (ValueError, TypeError, AttributeError) as e:
            print(f'options.py: {str(o[0])[:40] if o else "a setting"} is left out of the list, because it is not written '
                  f'like the others: {e}', file=sys.stderr, flush=True)
    return out


def asked(raw):
    """The settings to ask an earlier install about, from prefs.json as read: the ones that are on without anyone having
    said so. Empty once answered."""
    opts = clean(raw)
    return [] if raw.get(ANSWERED) is True else [k for k in ASK_KEYS if opts[k]]


def unseen(raw):
    """The settings nobody has been told about yet, on a server that ran before they came."""
    seen = raw.get('options_seen')
    seen = seen if isinstance(seen, list) else SEEN_FIRST
    return [k for k in SETUP_KEYS if k not in seen]


def pending(raw):
    """"optional" in the live state: what the apps have to bring up, or None. One thing at a time, the question first."""
    ask = asked(raw)
    new = [] if ask else unseen(raw)
    return {'ask': ask, 'new': new} if ask or new else None


def words(raw, options):
    """The question ("ask") and the note about new settings ("news") in words, or None. `options`: setup_view's."""
    p, by_key = pending(raw) or {'ask': [], 'new': []}, {o['key']: o for o in options}
    new, ask = [by_key[k] for k in p['new'] if k in by_key], [k for k in p['ask'] if k in by_key]
    return {'ask': {'keys': ask, 'title': 'Do you want to keep these settings on?',
                    'text': "They're on now. An earlier version may have turned them on without asking you, by mistake. "
                            'Nothing changes until you answer.',
                    'keep': 'Keep them on', 'off': 'Turn them off'} if ask else None,
            'news': {'keys': [o['key'] for o in new], 'title': 'New optional setting' + ('s' if len(new) > 1 else ''),
                     'text': '\n'.join(f"{o['label']}. It's {'on' if o['on'] else 'off'}. You can change it in {o['where']}."
                                       for o in new),
                     'done': 'OK'} if new else None}


def setup_view(raw):
    """GET /api/setup/options, from prefs.json as read: every optional setting with its words, if it's on and where to
    change it later, the keys nobody has been told about yet ("new"), and what the apps bring up ("ask", "news")."""
    opts = clean(raw)
    opts['notifications'] = any(notify_clean(raw.get('notify')).values())
    rows = [dict(o, on=opts.get(o['key'], False), where=WHERE_KEY.get(o['key']) or WHERE.get(o['kind'], 'Settings'))
            for o in listed(SETUP, raw.get('compact_at'))]
    keys = {o['key'] for o in rows}
    return dict(words(raw, rows), options=rows, new=[k for k in unseen(raw) if k in keys])


def setup_changes(raw, body):
    """The POST /api/prefs body for {key: true or false} as setup sends it. Turning on notifications selects the
    default kinds if none were already selected. ValueError when a key or a value isn't one."""
    if not isinstance(body, dict):
        raise ValueError('send {setting: true or false}')
    for k, v in body.items():
        if k not in SETUP_KEYS:
            raise ValueError(f'{str(k)[:40]} is not a setting. The settings are ' + ', '.join(SETUP_KEYS))
        if not isinstance(v, bool):
            raise ValueError(f'{k} is true or false')
    out = dict(body)
    on = out.pop('notifications', None)
    if on is not None and on != any(notify_clean(raw.get('notify')).values()):
        out['notify'] = {k: (k in NOTIFY_DEFAULT_ON if on else False) for k in NOTIFY_KEYS}
    return out


NOT_CHOSEN = "You haven't chosen this setting yet. Each computer keeps its current setting until you do. "


def view(opts, push_ready, notify=None, compact=None, push=None, wait=()):
    """GET /api/prefs: each option with its words, the compact window with its range and stops, and whether
    notifications are set up. `wait`: unsent()."""
    at = compact_at(compact)
    return {'options': [dict(o, on=bool(opts.get(o['key'])), chosen=o['key'] not in wait,
                             explain=(NOT_CHOSEN if o['key'] in wait else '') + o['explain']) for o in listed(OPTIONS, at)],
            'compact': {'at': at, 'on': bool(opts.get('setup_compact_window')), 'min': COMPACT_MIN, 'max': COMPACT_MAX,
                        'recommended': COMPACT_DEFAULT, 'stops': list(COMPACT_STOPS)},
            'notify_kinds': [{'key': k, 'label': label, 'explain': what, 'on': notify_clean(notify)[k]} for k, label, what in NOTIFY],
            'push': push_view(push_ready, push)}
