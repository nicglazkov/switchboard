"""Switchboard v2 on the server: cleanup (chats nobody uses, offered for a one-click stop), threads (one chat per topic),
the auto machine (Claude picks where a task runs) and dispatch (a session asks another machine for work).

Kept apart from server.py so the parallel builds merge cleanly. server.App owns one Features and calls:
after_poll() from the poller, decorate(snap) from sessions(), get()/post()/action() from its routes, and
job_done() when a server job finishes."""
import json, math, os, re, threading, time, traceback, urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import activity as activity_mod
import budget as budget_mod
import changes as changes_mod
import chatnames
from fleet import ACCOUNT_DEFAULT
import durable
import failover as failover_mod
import flags as flags_mod
import fleet as fleet_mod
import later as later_mod
import limit_switch as limit_switch_mod
import library as library_mod
import master as master_mod
import modelswitch as modelswitch_mod
import nodes as nodes_mod
import prep as prep_mod
import projects as projects_mod
import senttasks
import serverctl
import sleep as sleep_mod
import subchats as subchats_mod
import syncfiles as syncfiles_mod
import todo as todo_mod
import workspace as workspace_mod

SID_RE = re.compile(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}')
LIVE = ('idle', 'busy', 'waiting')  # a background session that is running (stopped ones report 'stopped' or nothing)


def log(msg):
    print(time.strftime('%Y-%m-%d %H:%M:%S'), msg, flush=True)


def jload(p, default):
    """A store's JSON, or `default` when it is not there. One that cannot be read is put aside and its last good
    copy used (durable.load); with none it reads as `default`, and durable.broken(p) says so to whoever must not
    take "nothing" for an answer (Reaper.auto_due)."""
    return durable.load(p, default, type(default))[0]


def jsave(p, obj, fresh=False):
    """Every store here is either saved because the user changed it, or gathered by the server itself: both may
    start a lost file over (force). The file from before stays as its .bak; fresh: the .bak is this one too, when
    something was taken out for good."""
    p = Path(p)
    durable.put(p, json.dumps(obj, indent=1), tmp=p.with_name(f'{p.name}.{os.getpid()}.{threading.get_ident()}.tmp'),
                keep_bak=True, force=True, fresh=fresh)


class Open(set):
    """What the hub said is open. up: the seconds it has run by then, None from an older hub, which does not say."""
    up = None

    def __init__(self, rows=(), up=None):
        super().__init__(rows)
        self.up = up if isinstance(up, (int, float)) and not isinstance(up, bool) and up >= 0 else None


def hub_open_known(url=None, timeout=1.5):
    """{(machine, bg)} with a terminal open on the hub right now (Open); None when the hub could not be asked.
    The hub is the one nodes.py talks to, so a hub on SWITCHBOARD_HUB_PORT or SWITCHBOARD_HUB_URL is found too."""
    try:
        with nodes_mod.direct_open(url or nodes_mod.HUB + '/internal/open', timeout=timeout) as r:  # never a proxy
            d = json.loads(r.read())
    except Exception:
        return None
    rows = d.get('open') if isinstance(d, dict) else d
    if isinstance(d, dict) and d.get('ok') is False or not isinstance(rows, list):
        return None
    if not all(isinstance(x, dict) and all(isinstance(x.get(k), str) and x[k] for k in ('machine', 'bg')) for x in rows):
        return None
    return Open({(x['machine'], x['bg']) for x in rows}, d.get('up') if isinstance(d, dict) else None)


def hub_open(url=None, timeout=1.5):
    """hub_open_known, empty when the hub is down or says nothing."""
    return hub_open_known(url, timeout) or set()


def nfc(s):
    """One way to write an accent: a Mac's keyboard and a file name can write the same letter two ways."""
    return chatnames.unicodedata.normalize('NFC', s)


def query_words(q):
    """The words of a search, lower case, in any script. A search made only of signs (C++, a path) is looked for as
    it was typed, so it never matches everything."""
    q = nfc(q).lower() if isinstance(q, str) else ''
    return re.findall(r'\w+', q) or ([q.strip()] if q.strip() else [])


def quiet_s(s, now):
    """Seconds since anything was written in the chat."""
    return now - max(s.get('mtime') or 0, s.get('active') or 0)


# ---------------------------------------------------------------- Cleanup (spec section 2; was the reaper)
# It finds background chats nobody is using (archived in the Claude app, idle for days, stuck, replaced by a newer
# chat) and leftover claude processes, says why and how much memory they hold, and the apps show them in a card: Stop
# all, Stop, Keep. A person's click stops those.
#
# Some stop by themselves (Reaper.auto, the "Stop idle chats" setting): a background chat that finished its turn,
# has been left alone for hours, and whose prompt cache is cold, so resuming it later costs what replying to it would
# have. Nothing may be lost by it: the chat's own machine is asked first what a stop would cut off, and anything it
# names (a reply, a subagent, a background command at work, an undelivered result, a scheduled task) leaves the chat
# alone, as does a star, Keep running, a held message, a terminal attached to it, or any doubt.
#
# Since 0.9.6 (the owner's six rules, docs/decisions.md 2026-12-01), on machines whose helper can do it:
# 1. A tab in an app no longer keeps a chat up. Only a terminal attached to it does (the tab in front).
# 2. A chat that asked something and went cold stops too. Its machine saves the question first (a stop note); the
#    row keeps showing it, and a later resume is told it.
# 3. A chat held only by a leftover command stops after `cmd_stop_h` hours, once a small model on its machine has
#    looked and found the command not in use (at most one look a day).
# 4. A chat that says it is working with nothing happening for a day stops.
# 5. A leftover process Claude started itself is cleaned up by itself and hidden; one a person started outside
#    Switchboard is shown as that and never stopped without a click.
# 6. A chat with a scheduled task is never stopped; once a day a small model looks at it and the user is told if
#    they are needed (`check` on its row, one notification).
REAPER_DEFAULTS = {'enabled': True, 'idle_h': 72, 'stalled_h': 12, 'replaced_h': 1, 'archived_h': 1}
IDLE_MIN_H = 72          # an idle background chat younger than three days is never suggested
ORPHAN_H = 6
TABS_KEEP = 30 * 86400   # an app that has not sent its tabs for this long is gone; its tabs stop counting
DRAFTS_KEEP = 7 * 86400  # ... and the unsent text it named keeps no chat up once it wasn't heard of for this long
SLEEP_CHECK = 'sleep_check'  # a helper that looks for an open call itself, and can stop Codex. Without it: the waits from before, and a chat that asks stays up
TABS_LOST = '-lost'      # in tabs.json (no device's name): what the devices had said was lost at `at`
OPEN_TRUST = 300         # while the hub does not answer, the terminals it last listed still count as open for this long
OPEN_UNKNOWN = "Switchboard can't tell which chats are open right now, so it isn't suggesting any to stop."
REAPED_KEEP = 200
STOPPED_SHOW = 86400     # a chat stopped from the card stays there for a day, with Resume
AUTO_H = 0.5             # "Stop idle chats": hours a finished chat stays up after its cache went cold (0 is off)
AUTO_MIN_H = 0.5         # never sooner: a cold chat costs the same to bring back as to reply to, a warm one does not
COLD_AFTER = 3600        # with no word on when a chat's cache went cold, it is taken to last this long after its last use
OLD_AGENT_COLD = 2 * 3600  # a machine that cannot see a chat's own wake-up timer (no 'wake_check'): cold this long first,
                           # since Claude Code's wake-ups are at most an hour apart and a cache can be cold in five minutes
AUTO_MAX_H = 30 * 24
AUTO_EVERY = 60          # seconds between two looks
AUTO_BATCH = 2           # chats looked at closely (their machine asked) in one look
AUTO_RETRY = 30 * 60     # one that could not be stopped, or still had something running, is left for this long
# 'stalled' and 'command' only on a machine that can check them ('stop_notes')
AUTO_REASONS = ('idle', 'archived', 'replaced', 'stalled', 'command')
COMMAND_ACTS = ('quiet', 'needs', 'parked')  # what a chat held by a leftover command shows: never working, never stalled
ASKED_TEXT = 'It was waiting for your answer.'
NOTE_DROP_KINDS = ('resume', 'fresh', 'handoff', 'continue', 'relaunch', 'message')  # a job after which the chat carries on
AUTO_STALLED_H = 24      # a chat that says it is working stops by itself after this long with nothing happening
CMD_H, CMD_MIN_H, CMD_MAX_H = 24, 1, 30 * 24  # `cmd_stop_h`: hours a chat held only by a leftover command stays up
CHECK_WAIT = 86400       # a machine that looked whether a leftover command is in use is not asked again for this long
SCHED_QUIET = 86400      # a chat with a scheduled task is looked at once it has been quiet this long,
SCHED_EVERY = 86400      # and then at most this often
NOTES_KEEP = 300         # stop notes and schedule checks remembered
NOTE_DAYS = 60
ASKED = 'it asked for something'
STOP_CHECK = 'ai_stop_check'  # the option (options.py): a small model may look before a stop
AUTO_USE_KINDS = ('resume', 'relaunch', 'start')  # a job that brought the chat up: it writes nothing to the transcript
OPEN_SETTLE = 30         # a chat is not open when every answer of the hub for this long left it out: an app that lost its link tries
                         # again every 10 s
OPEN_GAP = 60            # nothing asked for this long is a silence too (a poll with a computer that is off takes over half a minute)
NEVER = float('-inf')
OPEN_FRESH = 45          # the hub must have said which terminals are open this recently for anything to stop by itself


def _zone():
    try:
        from zoneinfo import ZoneInfo
        from fleet import server_tz
        return ZoneInfo(server_tz())
    except Exception:
        return None


def day_label(ts):
    """'Sep 29' in the user's time zone (the server runs in UTC)."""
    import datetime as _dt
    d = _dt.datetime.fromtimestamp(ts, _zone())
    return f'{d.strftime("%b")} {d.day}'


def span(sec):
    """'19 days', '7 hours', '40 minutes'."""
    sec = max(0, int(sec))
    for unit, n in (('day', 86400), ('hour', 3600), ('minute', 60)):
        if sec >= n:
            k = sec // n
            return f'{k} {unit}{"s" if k != 1 else ""}'
    return 'a moment'


def auto_hours(v):
    """The "Stop idle chats" wait as stored: 0 (off) or AUTO_MIN_H to AUTO_MAX_H hours after the chat's cache went
    cold; anything else is the default."""
    if isinstance(v, bool) or not isinstance(v, (int, float)):
        return AUTO_H
    if v == 0:
        return 0
    return v if AUTO_MIN_H <= v <= AUTO_MAX_H else AUTO_H


def cmd_hours(v):
    """`cmd_stop_h` as stored: 0 (never) or CMD_MIN_H to CMD_MAX_H hours; anything else is the default."""
    if isinstance(v, bool) or not isinstance(v, (int, float)):
        return CMD_H
    return v if v == 0 or CMD_MIN_H <= v <= CMD_MAX_H else CMD_H


def clean_note(n, now):
    """A stop note as a machine sent it, cut to what the apps are promised: {kind, at, text, last} and, for a chat
    that had asked, its card (ask) and Claude Code's line (needs). None when it is not one."""
    if not isinstance(n, dict) or n.get('kind') not in ('asked', 'working', 'command'):
        return None
    text = lambda v, k: (' '.join(v.split()) if k else v.strip())[:k or 600] if isinstance(v, str) else ''
    out = {'kind': n['kind'], 'at': now, 'text': text(n.get('text'), 300), 'last': text(n.get('last'), 0)}
    if n['kind'] == 'asked':
        ask = fleet_mod.clean_ask(n.get('ask'))
        if isinstance(ask, dict) and len(json.dumps(ask)) <= 12000:
            out['ask'] = ask
        out['needs'] = text(n.get('needs'), 300) or out['text']
    return out


def last_use(s):
    """When the chat was last used: its own last message (or, from an older agent, the transcript's write time and
    last reply), or the newest write by its subagents and background commands, whichever is later."""
    own = s.get('last_ts') if s.get('last_ts') is not None else max(s.get('mtime') or 0, s.get('active') or 0)
    return max(own or 0, s.get('child_ts') or 0)


def why_text(reason, s, now):
    if reason == 'archived':
        return f'Archived in the Claude app {day_label(s["archived"])}'
    q = now - last_use(s)
    if reason == 'idle':
        return f'Idle {span(q)}'
    if reason == 'stalled':
        return f"Says it's working, but nothing's happened for {span(q)}"
    if reason == 'command':
        return f'A command has been running in it for {span(q)}'
    return f'Replaced by a newer chat {span(q)} ago'


class Reaper:
    def __init__(self, app, cfg_path, opened=hub_open_known, has_hub=serverctl.hub_installed):
        self.app, self.cfg_path, self.opened, self.has_hub = app, Path(cfg_path), opened, has_hub
        self.keep_path, self.log_path = app.state_dir / 'keep.json', app.state_dir / 'reaped.json'
        self.tabs_path, self._drafts = app.state_dir / 'tabs.json', None
        self.lock, self.busy = threading.Lock(), threading.Lock()
        self._open, self._open_at = (NEVER, set()), NEVER  # (asked when, what counts as open), and the last answer that counts for "not open"
        self._since, self._heard_at = None, NEVER  # since when the hub answers without a gap, and its last answer
        self._out = {}                             # {what counts as open: since when the answers leave it out, None while they name it}
        self.probe_lock = threading.RLock()
        self._asking = False                       # the hub is being asked on a thread of its own
        self.mono = time.monotonic                 # when the hub was asked and answered goes by this: a clock set back can't stop it
        self._auto_at, self._auto_later = 0, {}    # the last look at what may stop by itself; {key: not before}
        self._auto_used = {}                       # {key: when a resume, relaunch or start of it last finished}
        self.notes_path = app.state_dir / 'stop_notes.json'     # {key: what a chat was at when it stopped by itself}
        self.checks_path = app.state_dir / 'sched_checks.json'  # {key: {asked, check}}: the daily look at scheduled chats
        self._sched_busy = threading.Lock()        # one look at a time, off the poller's thread
        self.spawn = lambda fn: threading.Thread(target=fn, daemon=True).start()

    def open_now(self, listing=False):
        """Terminals open on the hub, asked at most every 10 s (every session list reads it). listing: for a list
        someone waits for. When the last time brought no answer that counts, such a list goes out with what is known and the
        hub is asked beside it: a hub that is down takes 1.5 s to say nothing (on Windows also with nothing there)."""
        t, was = self.mono(), self._open
        if t - was[0] > 10:
            # Before the first answer both timestamps are NEVER. No reply has counted yet.
            if not listing or (self._since is not None and self._open_at >= was[0]):
                self._hear(t, self.opened, tell=not listing)
            else:
                with self.probe_lock:
                    if self._asking:
                        return self._open[1]
                    self._asking = True
                try:
                    self.spawn(lambda: self._ask(t, was))
                except RuntimeError:  # no thread to be had: the list goes out all the same, and the next one asks
                    with self.probe_lock:
                        self._asking = False
        return self._open[1]

    def _ask(self, t, was):
        try:
            self._hear(t, self.opened, was)
        finally:
            with self.probe_lock:
                self._asking = False

    def _hear(self, t, ask, was=None, tell=True):
        before, got = (self._open[1], self._trusted()), ask()
        with self.probe_lock:
            if (was is not None and self._open is not was) or t < self._open[0]:
                return
            self._heard(t, got)
        if tell and (self._open[1], self._trusted()) != before:
            self.app.bump()  # the lists that went out before said something else

    def _heard(self, t, got):
        """A chat counts as open until every answer of the last OPEN_SETTLE seconds left it out, without a gap: an app
        whose link broke, or a hub that was restarted, leaves chats out that are open again a moment later."""
        if got is None:  # what was open still counts
            self._since = None
        else:
            if self._since is None or t - self._heard_at > OPEN_GAP:
                self._since = t
            if getattr(got, 'up', None) is not None:  # a chat opened and lost to a restart between two questions
                self._since = max(self._since, t - got.up)
            self._heard_at, out = t, dict.fromkeys(got)
            for k, left in self._out.items():
                if k not in out:
                    left = t if left is None else max(left, self._since)
                    if t - left < OPEN_SETTLE:
                        out[k] = left
            self._out = out
            if t - self._since >= OPEN_SETTLE:
                self._open_at = t
        self._open = (t, set(self._out))

    def _open_snapshot(self, listing=False, fresh=False):
        self.open_now(listing)
        # A background reply can arrive as open_now returns. Read the set and its age from the same reply.
        with self.probe_lock:
            known = (self._sure() or not self.has_hub()) if fresh else self._trusted()
            return self._open[1], known

    def open_known(self, listing=False):
        """Has the hub said which terminals are open, now or in the last OPEN_TRUST seconds? When it has not, any
        chat may be open, and none is offered. A server installed without a hub has no terminals to ask about."""
        return self._open_snapshot(listing)[1]

    def _trusted(self):
        return self.mono() - self._open_at < OPEN_TRUST or not self.has_hub()

    def _sure(self):
        """The last question got an answer that counts (_heard)."""
        # A forced recheck can finish on the same clock tick as the last good answer.
        return (self._since is not None and self._open_at - self._since >= OPEN_SETTLE
                and self._open_at == self._open[0] and self.mono() - self._open_at <= OPEN_FRESH)

    def config(self):
        """reaper.json, read on every run so a change needs no restart. A broken file turns suggestions off."""
        try:
            d = json.loads(self.cfg_path.read_text(encoding='utf-8'))
            if not isinstance(d, dict):
                raise ValueError('not an object')
        except FileNotFoundError:
            return dict(REAPER_DEFAULTS)
        except (OSError, ValueError) as e:
            return dict(REAPER_DEFAULTS, enabled=False, error=f'reaper.json unreadable: {e}'[:160])
        cfg = dict(REAPER_DEFAULTS)
        for k, v in d.items():
            if k == 'enabled' and isinstance(v, bool):
                cfg[k] = v
            elif k in ('idle_h', 'stalled_h', 'replaced_h', 'archived_h') and isinstance(v, (int, float)) and v > 0:
                cfg[k] = v
        cfg['idle_h'] = max(IDLE_MIN_H, cfg['idle_h'])
        return cfg

    # ---- Keep (never suggest it again)
    def keep(self):
        return jload(self.keep_path, {})

    # ---- tabs the apps have open. Until 0.9.6 a chat in a tab was never suggested or stopped. Now only a terminal
    # attached on the hub keeps a chat up (the tab in front: the apps let go of a hidden tab's terminal). The list
    # is still taken and kept, so an older app's report is not an error.
    def set_tabs(self, device, keys, drafts=None):
        """A desktop app's saved tabs, replacing what it sent before. keys: "machine:sid" or "machine/sid". drafts: the
        chats with text typed and not sent, in the same form. Without it, what the app said of those before stands.
        They hold while the device is heard of (drafts), so an app sends them again now and then."""
        if not isinstance(device, str) or not re.fullmatch(r'[a-z0-9][a-z0-9-]{0,39}', device):
            raise ValueError('bad device')
        if not isinstance(keys, list) or len(keys) > 200:
            raise ValueError('tabs is a list of up to 200 chats')
        if drafts is not None and (not isinstance(drafts, list) or len(drafts) > 200):
            raise ValueError('drafts is a list of up to 200 chats')

        def chats(ks):  # anything else (an older key, a tab still starting) is left out, not the whole list
            ms = [re.fullmatch(r'([a-z0-9]{1,32})[:/]([0-9a-f-]{36})', k) for k in ks if isinstance(k, str)]
            master = getattr(getattr(self.app, 'feat', None), 'master', None)
            return [f'{m.group(1)}/{m.group(2)}' for m in ms if m and not (master and master.is_worker(f'{m.group(1)}/{m.group(2)}'))]
        out = chats(keys)
        with self.lock:
            now = self.app.clock()
            d = self._reports()  # as known here, so a file damaged since is made whole again
            if not d and durable.broken(self.tabs_path):
                d = {TABS_LOST: {'at': now}}
            d = {k: v for k, v in d.items()  # an app not seen for weeks is forgotten
                 if isinstance(v.get('at'), (int, float)) and now - v['at'] < TABS_KEEP}
            typed = sorted(set(chats(drafts))) if drafts is not None else (d.get(device) or {}).get('drafts')
            # says: its last report named the drafts, so it can be trusted to (draft_sure)
            d[device] = {'at': now, 'keys': sorted(set(out)), 'says': drafts is not None, **({'drafts': typed} if typed is not None else {})}
            jsave(self.tabs_path, d)
            self._drafts = d
        return len(out)

    def _reports(self):
        """{device: its last report}. The file is read once: this is asked for every chat."""
        d = self._drafts
        if d is None:
            d = jload(self.tabs_path, {})
            d = {k: v for k, v in d.items() if isinstance(v, dict)} if isinstance(d, dict) else {}
            if not durable.shut(self.tabs_path):
                self._drafts = d
        return dict(d)

    def drafts(self):
        """{"machine/sid"} with text typed in an app and not sent, as each device last said. It holds for as long as the
        device is heard of, and DRAFTS_KEEP after."""
        now, out = self.app.clock(), set()
        for v in self._reports().values():
            if isinstance(v.get('drafts'), list) and now - (v.get('at') or 0) < DRAFTS_KEEP:
                out.update(k for k in v['drafts'] if isinstance(k, str))
        return out

    def draft_sure(self, key, now):
        """Would the server know if something was typed in this chat? Only when an app that names drafts is about, and every
        app that has the chat open is such a one. A stopped terminal loses the text, so the others keep the whole wait."""
        got = self._reports()
        if now - (got.pop(TABS_LOST, {}).get('at') or 0) < DRAFTS_KEEP:
            return False
        return (any(v.get('says') and now - (v.get('at') or 0) < DRAFTS_KEEP for v in got.values())
                and all(v.get('says') for v in got.values() if key in (v.get('keys') or []) and now - (v.get('at') or 0) < TABS_KEEP))

    def tab_keys(self, now=None):
        """{"machine/sid"} open in a tab of an app that reported in the last TABS_KEEP days. Nothing is decided
        by it any more."""
        now = now or self.app.clock()
        out = set()
        for v in jload(self.tabs_path, {}).values():
            if isinstance(v, dict) and now - (v.get('at') or 0) < TABS_KEEP:
                out.update(k for k in v.get('keys') or [] if isinstance(k, str))
        return out

    def set_keep(self, machine, sid, on=None):
        with self.lock:
            d = self.keep()
            key = f'{machine}/{sid}'
            on = (key not in d) if on is None else bool(on)
            if on:
                d[key] = self.app.clock()
            else:
                d.pop(key, None)
            jsave(self.keep_path, d)
        return on

    def migrate_codex(self, machines):
        """Move Keep running entries saved under a Codex stand-in id to the real chat id once it arrives."""
        pairs = _codex_id_moves(machines)
        if not pairs:
            return
        with self.lock:
            d = self.keep()
            changed = False
            for old_key, new_key in pairs:
                if old_key in d:
                    if new_key not in d:
                        d[new_key] = d[old_key]
                    del d[old_key]
                    changed = True
            if changed:
                jsave(self.keep_path, d)

    # ---- the rules
    def decide(self, machines, now, cfg, keep, opened, asked=False, claude=False):
        """Every background chat (never a terminal one) and leftover process the rules would suggest stopping now:
        [{machine, label, sid, bg_id, title, reason, why, since, idle_h, mb}] (orphans carry pid instead of sid).
        asked: also the chats whose finished reply ended with a question, marked `asked` (only the automatic stop takes
        those, and only on a machine that saves the question first), never one with a call open (open_call). claude: also
        the leftover processes Claude started itself (the card lists them only when Settings says so).
        'command': Claude Code calls a chat busy for as long as a background shell runs under it. One whose turn is
        over with nothing replying is such a chat, held by a command that stays up, and never a 'stalled' one. It
        waits cfg['command_h'] hours from its last message (the card: as long as a stalled one; 0: never)."""
        drafts = self.drafts()
        out = []
        for m in machines:
            if not m.get('online'):
                continue
            label = m.get('label') or m['name']
            notes = {'stop_notes', SLEEP_CHECK} <= set(m.get('features') or [])  # else nobody would notice a permission it stands at
            rows = [(s, False) for s in m.get('sessions') or []] + [(r, True) for r in m.get('replaced') or []]
            seen = set()
            for s, replaced in rows:
                sid = s.get('sid')
                if (s.get('kind') != 'background' or not s.get('bg_id') or s.get('status') not in LIVE or sid in seen
                        or (m['name'], s['bg_id']) in opened or f'{m["name"]}/{sid}' in keep):
                    continue
                seen.add(sid)
                used = last_use(s)
                q, busy = now - used, s.get('status') == 'busy'
                arch = s.get('archived')
                v = self.seen(m, s, now, drafts)
                command = busy and v.get('turn_open') is False and v.get('activity') in COMMAND_ACTS
                cmd_h = cfg.get('command_h', cfg['stalled_h'])
                if arch and now - max(arch, s.get('child_ts') or 0) >= cfg['archived_h'] * 3600 and q >= cfg['archived_h'] * 3600:
                    reason, since = 'archived', arch
                elif replaced and not busy and q >= cfg['replaced_h'] * 3600:
                    reason, since = 'replaced', used
                elif command:
                    if not cmd_h or q < cmd_h * 3600:
                        continue
                    reason, since = 'command', used
                elif busy and q >= cfg['stalled_h'] * 3600:
                    reason, since = 'stalled', used
                elif not busy and q >= cfg['idle_h'] * 3600:
                    reason, since = 'idle', used
                else:
                    continue
                why = self.spoken_for(v, bare_ok=reason == 'command')
                if why and not (asked and notes and why == ASKED and not self.open_call(v)):
                    continue  # old enough, but its user wants it or it is not done: never offered, never stopped
                d = {'machine': m['name'], 'label': label, 'sid': sid, 'bg_id': s['bg_id'], 'title': s.get('title'),
                     'reason': reason, 'why': why_text(reason, s, now), 'since': since, 'idle_h': int(q // 3600),
                     'quiet_s': q, 'mb': s.get('mb') if isinstance(s.get('mb'), int) else None}
                # was: what it asked, as the apps showed it, should the stop come back without a note of it
                out.append(dict(d, asked=True, was={'ask': v.get('ask'), 'needs': v.get('needs')}) if why else d)
            out += self.leftovers(m, now, keep, claude)
        out.sort(key=lambda d: -(d['mb'] or 0))
        return out

    @staticmethod
    def leftovers(m, now, keep, claude=True):
        """A machine's leftover claude processes, six hours old at least, as cleanup items. One a person started
        outside Switchboard says so and waits for a click. One Claude started itself (`by: claude`, `auto: true`)
        is the automatic pass's to stop, and is listed only when asked for (claude). A helper that does not say who
        started a process (no 'proc_by') gets the words from before, and nothing of it stops by itself."""
        out = []
        for o in (m.get('mem') or {}).get('orphans') or []:
            age = o.get('age_h') or 0
            if age < ORPHAN_H or not isinstance(o.get('pid'), int) or f'{m["name"]}/pid:{o["pid"]}' in keep:
                continue
            by = o.get('by') if o.get('by') in ('claude', 'outside') and 'proc_by' in (m.get('features') or []) else None
            if by == 'claude' and not claude:
                continue
            started = f'Started {span(age * 3600)} ago'
            d = {'machine': m['name'], 'label': m.get('label') or m['name'], 'pid': o['pid'], 'title': 'Leftover Claude process',
                 'reason': 'orphan', 'why': f'No chat owns it. {started}', 'since': now - age * 3600, 'idle_h': int(age),
                 'mb': o.get('mb') if isinstance(o.get('mb'), int) else None}
            if by == 'outside':
                d.update(title='Claude started outside Switchboard', why=f'Its terminal is gone. {started}')
            elif by == 'claude':
                d.update(title='Leftover Claude helper', why=f'Claude started it and no chat owns it. {started}', auto=True)
            if by:
                d.update(by=by, cmd=o['cmd'][:120] if isinstance(o.get('cmd'), str) else '')
            out.append(d)
        return out

    @staticmethod
    def open_call(s):
        """Does this chat stand at a call that a stop would cut off: a permission, a question asked with a tool, or a
        sub-chat's question? Else what it asked is the end of a finished reply, and an answer wakes it. Its own computer
        reads the transcript for the same, and there a doubt counts as yes."""
        ask = s.get('ask') if isinstance(s.get('ask'), dict) else {}
        return bool(s.get('status') == 'waiting' or s.get('turn_open') is True or s.get('asks') or ask.get('source') == 'question_tool')

    @staticmethod
    def spoken_for(s, bare_ok=False):
        """Why a chat is left alone however long it has sat: its user wants it, or something in it is not done.
        The one list for the card and for "Stop idle chats" (auto_refusal adds what only a stop nobody asked for
        needs), so the card never offers a chat that would not stop by itself for one of these reasons.
        s: the chat as the apps see it (seen). None: nothing here speaks for it.
        bare_ok: for a chat held by a leftover command. Claude Code calls such a chat blocked as well as busy, with
        nothing asked: state 'blocked' alone is then no question. A real one (its text, its card, a hook's word that
        it waits) still is."""
        if s.get('star') or s.get('keep'):
            return 'it is starred or kept running'
        if s.get('held') or s.get('activity') == 'held':
            return 'a message is held for it'
        if s.get('draft'):
            return 'something is typed in it and not sent'
        if (s.get('needs') or s.get('ask') or s.get('status') == 'waiting' or (s.get('state') == 'blocked' and not bare_ok)
                or s.get('activity') in ('needs', 'parked')):
            return ASKED
        if s.get('sched') is True:
            return 'it has a scheduled task'  # the task lives only in the running chat: it is looked at, never stopped
        if s.get('activity') == 'working':  # not 'stalled': it says so, but nothing has happened for hours
            return 'it is working'
        return None

    def seen(self, m, s, now, drafts=None):
        """The chat's row with what the apps show of it. A replaced chat is listed raw, and the machines' own list
        knows of no held message: its live state and the guard's word are added here."""
        held = bool(s.get('held') or self.app.guard.held(m['name'], s.get('sid')))
        if 'activity' not in s:
            s = dict(s, **fleet_mod.derive(s, now, m.get('skew') or 0.0, held, updated=m.get('updated')))
        draft = f'{m["name"]}/{s.get("sid")}' in (self.drafts() if drafts is None else drafts)
        return dict(s, **({'held': True} if held else {}), **({'draft': True} if draft else {})) if held or draft else s

    def decisions(self, cfg=None, snap=None):
        """What the card offers. snap: the session list being put together for the apps (decorate); without one it
        is asked for, since the rules need the chats as the apps see them: stars, hook pings newer than the list."""
        cfg = cfg or self.config()
        if not cfg['enabled']:
            return []
        keep = set(self.keep())
        listing = snap is not None
        now = self.app.clock()
        opened, known = self._open_snapshot(listing)
        try:  # "Show sessions started by Claude"; and with nothing stopping by itself they are the user's to stop
            claude = self.app.prefs().get('show_claude_procs') is True or not self.auto_wait()
        except Exception:
            claude = True
        if snap is None:
            out = self.decide(self.app.fleet.snapshot()['machines'], now, cfg, keep, opened, claude=claude)
            if not known:
                return [d for d in out if not d.get('sid')]  # a leftover process has no terminal: still offered
            if not any(d.get('sid') for d in out):
                return out  # no chat to offer, the usual answer: nothing a star could take away
            snap = self.app.sessions()
        out = self.decide(snap['machines'], now, cfg, keep, opened, claude=claude)
        return out if known else [d for d in out if not d.get('sid')]

    # ---- "Stop idle chats": what stops without a click
    def auto_wait(self):
        """Hours a finished, cold chat is left alone before it stops by itself; 0 when the setting is off."""
        try:
            h = auto_hours(self.app.prefs().get('auto_stop_h'))
            if self.app.sleep_unset():
                return 0  # nobody has said anything about it on this server, whose stars may be lost too (#598)
            # prefs.json was lost, and with it whether this was turned off: off until Settings is saved again
            return 0 if durable.broken(self.app.state_dir / 'prefs.json') else h
        except Exception:
            return 0

    def stop_check(self):
        """May a small model look before a stop (the "Check before stopping" option)? Never while the settings are lost."""
        try:
            return self.app.options().get(STOP_CHECK) is True and not durable.broken(self.app.state_dir / 'prefs.json')
        except Exception:
            return False

    def cmd_wait(self):
        """Hours a chat held only by a leftover command stays up; 0: such a chat is left (the setting, or no check)."""
        try:
            return cmd_hours(self.app.prefs().get('cmd_stop_h')) if self.stop_check() else 0
        except Exception:
            return 0

    @staticmethod
    def auto_refusal(m, s, now, cold_s=0, d=None):
        """Why this chat must not stop by itself, from what the apps show of it. None: nothing here speaks against
        it (its machine still has the last word, see auto). Anything unknown or missing is a reason. cold_s: how
        long its cache must have been cold (the setting's wait). d: what the rules said of it (decide): a chat
        they call stalled, one held by a leftover command, or one whose reply ended with a question, may go only on a
        machine that saves a note of it first."""
        feats = m.get('features') or []
        if s.get('agent') == 'codex' and SLEEP_CHECK not in feats:
            return 'Codex chats are only stopped when you ask'
        if s.get('agent') == 'codex' and ((d or {}).get('reason') in ('stalled', 'command') or (d or {}).get('asked')):
            return 'it is not finished'  # its computer keeps no note of what a Codex chat was at
        subs = s.get('subs') if isinstance(s.get('subs'), dict) else {}
        if subs.get('working') or subs.get('asking'):
            return 'a chat under it is still working'
        if not m.get('online') or (m.get('agents_ok') is False and not (
                s.get('kind') == 'background' and s.get('bg_id') and s.get('status') == 'idle')):
            return 'its computer has not said what is running'
        if 'stop_if_idle' not in feats:
            return 'its computer cannot check a stop itself yet'
        if 'activity' not in s:  # a replaced chat is listed raw
            s = dict(s, **fleet_mod.derive(s, now, m.get('skew') or 0.0, updated=m.get('updated')))
        notes, d = 'stop_notes' in feats, d or {}
        why = Reaper.spoken_for(s, bare_ok=d.get('reason') == 'command')  # what also keeps it off the card
        if d.get('reason') == 'command':  # busy only by Claude Code's word: its turn is over, a command stays up
            if s.get('kind') != 'background' or not notes:
                return 'it is not idle'
            if why and not (why == ASKED and SLEEP_CHECK in feats and d.get('asked') and not Reaper.open_call(s)):
                return why
            if s.get('status') != 'busy' or s.get('turn_open') is not False or s.get('activity') not in COMMAND_ACTS:
                return 'it is working'
        elif d.get('reason') == 'stalled':
            if s.get('kind') != 'background' or not notes:
                return 'it is not idle'
            if why:
                return why
            if s.get('status') != 'busy' or s.get('activity') != 'stalled':
                return 'it is working'
        elif why == ASKED and notes and SLEEP_CHECK in feats and d.get('asked') and not Reaper.open_call(s):
            if s.get('kind') != 'background' or s.get('status') != 'idle':
                return 'it is not idle'
            if s.get('activity') not in ('needs', 'parked', 'quiet') or s.get('state') in ('running', 'working'):
                return 'it is working'
        else:
            if s.get('kind') != 'background' or s.get('status') != 'idle':
                return 'it is not idle'
            if why:
                return why
            if s.get('activity') != 'quiet' or s.get('turn_open') is True or s.get('state') in ('blocked', 'running', 'working'):
                return 'it is working or waiting on you'
        if s.get('cache') != 'cold':
            return 'its cache is not known to be cold'
        cold_at = s.get('cold_at') if isinstance(s.get('cold_at'), (int, float)) and not isinstance(s.get('cold_at'), bool) else None
        if 'wake_check' not in feats:
            cold_s = max(cold_s, OLD_AGENT_COLD)
        if now - (cold_at if cold_at is not None else last_use(s) + COLD_AFTER) < cold_s:
            return 'its cache went cold a short while ago'
        return None

    def auto_waited_on(self, machine, sid):
        """Something still follows this chat: a task another chat sent (run_on) that has not reported, or a job
        (a stop when idle, a resume, a move) on its way."""
        feat = getattr(self.app, 'feat', None)
        if not (self.app.jobs_open() and feat.dispatch.ready()):
            return True  # what is on its way isn't known now
        with feat.dispatch.lock:
            records = [dict(r) for r in feat.dispatch.d.values()]
        for r in records:
            src = r.get('from') if isinstance(r.get('from'), dict) else {}
            mine = (r.get('machine') == machine and r.get('sid') == sid) or (src.get('machine') == machine and src.get('sid') == sid)
            if mine and r.get('state') not in (*ENDED, 'queued'):  # the chat doing the task, and the one that sent it
                return True
        with self.app.jobs_lock:
            jobs = list(self.app.jobs.values())
        for j in jobs:
            req = (j.get('plan') or {}).get('req') or {}
            if j.get('machine') == machine and sid in (req.get('sid'), j.get('sid')) and j.get('state') not in ('done', 'error'):
                return True
        return False

    def auto_cfg(self, cfg):
        """The rules with the setting's wait: an idle chat has been left alone at least that long (and cold that
        long, see auto_refusal), and a replaced or archived one never less."""
        wait = max(self.auto_wait(), AUTO_MIN_H)
        return dict(cfg, idle_h=wait, archived_h=max(cfg['archived_h'], wait), replaced_h=max(cfg['replaced_h'], wait),
                    stalled_h=max(cfg['stalled_h'], AUTO_STALLED_H, wait),  # the card still offers a stalled chat sooner
                    command_h=self.cmd_wait())  # 0: a chat held by a leftover command is left (the setting, or no check)

    def sleep_wait(self, m, d, acfg, backs):
        """(hours it stays up once its cache is cold, seconds it has to be quiet) for a chat the rules named (sleep.wait_h).
        One held by a leftover command, or stalled, has a wait of its own, and an older helper gets the waits from before."""
        if d['reason'] in ('stalled', 'command') or SLEEP_CHECK not in (m.get('features') or []):
            return acfg['idle_h'], acfg[d['reason'] + '_h'] * 3600
        mem = m.get('mem') or {}
        codex = any(s.get('sid') == d['sid'] and s.get('agent') == 'codex' for s in m.get('sessions') or [])  # its computer reads its box
        h = sleep_mod.wait_h(acfg['idle_h'], mem.get('free_mb'), mem.get('total_mb'), d.get('mb'), self.key(d) in backs,
                             codex or self.draft_sure(self.key(d), self.app.clock()))
        own = acfg['idle_h'] if d['reason'] == 'idle' else acfg[d['reason'] + '_h']
        return h, max(sleep_mod.QUIET_MIN_H, h if h < acfg['idle_h'] else own) * 3600

    def auto_used(self, now):
        """{key: when a resume, relaunch or start of that chat last finished}. Bringing a chat up writes nothing to
        its transcript, so its last message is as old as before; without this it would stop again within a minute.
        Kept here because the server forgets a finished job after an hour, and the wait is longer."""
        with self.app.jobs_lock:
            jobs = list(self.app.jobs.values())
        used = self._auto_used
        for j in jobs:
            t = j.get('finished')
            if j.get('kind') not in AUTO_USE_KINDS or j.get('state') != 'done' or isinstance(t, bool) or not isinstance(t, (int, float)):
                continue
            for sid in {((j.get('plan') or {}).get('req') or {}).get('sid'), j.get('sid')}:
                if isinstance(sid, str) and isinstance(j.get('machine'), str):
                    k = f'{j["machine"]}/{sid}'
                    used[k] = max(used.get(k, 0), t)
        for k in [k for k, t in used.items() if now - t > AUTO_MAX_H * 3600]:
            del used[k]
        return used

    def auto_notes(self, now):
        """Drop the note of a chat that was brought back, moved or handed on since: it carries on (under a new id,
        perhaps), and its stopped row would go on showing the old question for weeks. A note written after the job
        finished stays."""
        notes = self.notes()
        if not notes:
            return
        with self.app.jobs_lock:
            jobs = list(self.app.jobs.values())
        old = set()
        for j in jobs:
            t, plan = j.get('finished'), j.get('plan') if isinstance(j.get('plan'), dict) else {}
            if j.get('kind') not in NOTE_DROP_KINDS or j.get('state') != 'done' or isinstance(t, bool) or not isinstance(t, (int, float)):
                continue
            req = plan.get('req') if isinstance(plan.get('req'), dict) else {}
            for name in {j.get('machine'), plan.get('src')}:
                for sid in {req.get('sid'), j.get('sid'), plan.get('sid')}:
                    n = notes.get(f'{name}/{sid}') if isinstance(name, str) and isinstance(sid, str) else None
                    if isinstance(n, dict) and (n.get('at') or 0) <= t:
                        old.add(f'{name}/{sid}')
        if old:
            self.forget(self.notes_path, old)
            self.app.bump()

    def auto_due(self, cfg, now, opened):
        """The chats that may stop by themselves now, by everything the server knows: the rules (with the setting's
        wait), a resume or relaunch inside that wait counted as use, then auto_refusal on each as the apps see it."""
        skip, used = self._auto_later, self.auto_used(now)
        acfg = self.auto_cfg(cfg)
        sooner = dict(acfg, idle_h=min(acfg['idle_h'], sleep_mod.QUIET_MIN_H))  # each chat's own wait follows (sleep_wait)
        backs = {f'{r.get("machine")}/{r.get("sid")}' for r in self.entries()
                 if r.get('by') == 'auto' and r.get('sid') and now - (r.get('at') or 0) < sleep_mod.BACK_S}
        self.drafts()
        keep = set(self.keep())
        if any(durable.broken(p) or durable.shut(p) for p in (self.keep_path, self.tabs_path)):
            return []  # which chats are kept, or have unsent text, is not known: nothing stops until it is saved again

        def pick(ms):
            by, out = {m['name']: m for m in ms}, []
            for d in self.decide(ms, now, sooner, keep, opened, asked=True):
                if not d.get('sid') or d['reason'] not in AUTO_REASONS or skip.get(self.key(d), 0) > now:
                    continue
                cold_h, quiet = self.sleep_wait(by[d['machine']], d, acfg, backs)
                if d['quiet_s'] >= quiet and now - used.get(self.key(d), NEVER) >= quiet:
                    out.append(dict(d, cold_s=cold_h * 3600, wait_s=quiet))
            return out
        if not pick(self.app.fleet.snapshot()['machines']):
            return []  # the usual answer, and a cheap one
        snap = self.app.sessions(all=True)  # as the apps see them (held messages, hook pings, stars), hidden chats too
        if durable.broken(self.app.feat.stars.path) or durable.shut(self.app.feat.stars.path):
            return []
        rows = {}
        for m in snap['machines']:
            for r in (m.get('replaced') or []) + (m.get('sessions') or []):
                rows[(m['name'], r.get('sid'))] = (m, r)
        out = []
        for d in pick(snap['machines']):
            m, r = rows.get((d['machine'], d['sid']), (None, None))
            if (r is not None and self.auto_refusal(m, self.seen(m, r, now), now, d['cold_s'], d) is None
                    and not self.auto_waited_on(d['machine'], d['sid'])):
                out.append(d)
        return out

    def auto(self, cfg):
        """Stop idle chats, when the setting is on: a few at a time, each one checked three times. The server's own
        view first (auto_due), again right before its stop with a fresh list from its machine, and last by the machine itself,
        which stops the chat only if nothing would be cut off at that moment (the agent's stop with if_idle).
        The same look cleans up the leftover processes Claude started itself. And, whether the setting is on or
        not, since they stop nothing: it starts the day's look at one chat with a scheduled task, and drops the
        notes of chats that were brought back. Returns the keys of the chats it stopped."""
        now = self.app.clock()
        if abs(now - self._auto_at) < AUTO_EVERY:
            return []
        self._auto_at = now
        self._auto_later = {k: t for k, t in self._auto_later.items() if t > now}
        on = bool(cfg.get('enabled') and self.auto_wait())
        for step in ((self.auto_procs,) if on else ()) + (self.auto_sched, self.auto_notes):
            try:
                step(now)
            except Exception:
                log('cleanup: ' + traceback.format_exc(limit=3))
        if not on:
            return []
        opened, sure = self._open_snapshot(fresh=True)
        todo = self.auto_due(cfg, now, opened)[:AUTO_BATCH] if sure else []  # a hub that does not answer may have terminals open
        if not todo:
            return []
        stopped = []
        for k, name in [(self.key(d), d['machine']) for d in todo]:
            d = self.auto_still(cfg, k, name)
            if not d:
                continue  # used, opened, starred, typed in or asked about since the first look
            feats = {m['name']: m.get('features') or [] for m in self.app.fleet.snapshot()['machines']}
            # idle_s: the wait, so the machine can hold its own clock and the chat's process against it
            req = {'verb': 'stop', 'sid': d['sid'], 'if_idle': True, 'idle_s': int(d['wait_s'])}
            if 'stop_notes' in feats.get(d['machine'], ()):  # an older helper is sent what it always was
                cmd = self.cmd_wait()
                if d.get('asked'):
                    req['asked_ok'] = True  # its question is saved first
                if d['reason'] == 'stalled':
                    req['stalled_s'] = req['idle_s']
                elif d['reason'] == 'command':
                    req['cmd_s'] = req['idle_s']  # never stalled_s: this one is the leftover-command rule's
                elif cmd:
                    req['cmd_s'] = int(cmd * 3600)  # its machine may ask a small model: up to half a minute more
            note = None
            try:
                r = self.app._call(d['machine'], req, timeout=90 if 'cmd_s' in req else 60)
                note = clean_note(r.get('note'), now)
            except Exception as e:  # its machine found something running, or could not stop it: it waits
                again = getattr(e, 'retry_s', None)  # its machine looked into it today, and will not look again sooner
                again = min(again, CHECK_WAIT) if isinstance(again, (int, float)) and not isinstance(again, bool) else 0
                self._auto_later[k] = now + max(AUTO_RETRY, again)
                if not self.auto_gone(d):
                    log(f'cleanup: left {k} running: {str(e)[:200]}')
                    continue
                # no answer, or one that said no, yet the chat is stopped: its card still has to say why
                log(f'cleanup: {k} stopped although the stop did not say so: {str(e)[:200]}')
            self.app.fleet.mark_stopped(d['machine'], d['sid'])
            if not note and d.get('asked'):
                # no note came back (an answer without one, or none at all): the question as the apps showed it
                # a moment before the stop is kept, so it is never lost
                was = d.get('was') or {}
                ask = was.get('ask') if isinstance(was.get('ask'), dict) else None
                said = (ask or {}).get('summary')
                note = clean_note({'kind': 'asked', 'ask': ask, 'needs': was.get('needs'),
                                   'text': was.get('needs') if isinstance(was.get('needs'), str) and was['needs'].strip()
                                   else said if isinstance(said, str) and said.strip() else ASKED_TEXT}, now)
            if note:
                self.note_put(k, note)
            self._log(dict({'at': now, 'machine': d['machine'], 'sid': d['sid'], 'title': d.get('title'), 'reason': d['reason'],
                            'mb': d['mb'], 'idle_h': d['idle_h'], 'by': 'auto'}, **({'note': note['kind']} if note else {})))
            stopped.append(k)
        if stopped:
            self.app.bump()
            for name in {k.split('/', 1)[0] for k in stopped}:
                self.app._refresh_soon(name, 1)
        return stopped

    def auto_still(self, cfg, key, machine):
        """The chat with this key as auto_due names it now, right before its stop, or None: the stop of the one before it
        can take a minute. Its machine and the hub are asked again first, since they take the longest."""
        self.app.fleet.poll_one(machine)
        with self.probe_lock:
            self._open = (NEVER, self._open[1])  # a terminal opened a moment ago counts
        opened, sure = self._open_snapshot(fresh=True)
        due = self.auto_due(cfg, self.app.clock(), opened) if sure else []
        return next((d for d in due if self.key(d) == key), None)

    def auto_procs(self, now):
        """Leftover processes Claude started itself, six hours old: stopped without a click, one machine a look.
        Never one a person started, never on a machine that does not say who started what, never one that was kept."""
        keep = set(self.keep())
        if durable.broken(self.keep_path) or durable.shut(self.keep_path):
            return
        for m in self.app.fleet.snapshot()['machines']:
            if not m.get('online'):
                continue
            due = [d for d in self.leftovers(m, now, keep) if d.get('by') == 'claude' and self._auto_later.get(self.key(d), 0) <= now][:8]
            if not due:
                continue
            try:
                r = self.app._call(m['name'], {'verb': 'reap_orphans', 'min_age_h': ORPHAN_H, 'pids': [d['pid'] for d in due],
                                               'by_user': False}, timeout=60)
                killed = {o.get('pid') for o in r.get('killed') or [] if isinstance(o, dict)}
            except Exception as e:
                killed = set()
                log(f'cleanup: could not stop leftover processes on {m["name"]}: {str(e)[:200]}')
            for d in due:
                if d['pid'] in killed:
                    self._log({'at': now, 'machine': m['name'], 'pid': d['pid'], 'reason': 'orphan', 'mb': d['mb'],
                               'idle_h': d['idle_h'], 'by': 'auto'})
                else:
                    self._auto_later[self.key(d)] = now + AUTO_RETRY
            if killed:
                self.app.bump()
                self.app._refresh_soon(m['name'], 1)
            return

    # ---- a chat with a scheduled task: never stopped, looked at once a day
    def auto_sched(self, now):
        """Start the day's look at one chat that has a scheduled task and has been quiet for a day: its machine has
        a small model read what the task is doing (the agent's sched_check). Off the poller's thread, since the
        model can take half a minute; one look at a time, and each chat at most once a day."""
        if not self.stop_check() or self._sched_busy.locked():
            return
        checks = jload(self.checks_path, {})
        if durable.broken(self.checks_path):
            return
        best = None
        for m in self.app.fleet.snapshot()['machines']:
            if not m.get('online') or 'sched_check' not in (m.get('features') or []):
                continue
            for s in m.get('sessions') or []:
                if s.get('sched') is not True or s.get('kind') != 'background' or s.get('status') not in LIVE or not s.get('sid'):
                    continue
                k = f'{m["name"]}/{s["sid"]}'
                last = (checks.get(k) or {}).get('asked') or 0
                if now - last_use(s) - (m.get('skew') or 0.0) < SCHED_QUIET or now - last < SCHED_EVERY:
                    continue
                if best is None or last < best[0]:
                    best = (last, k, m['name'], s['sid'], s.get('title'))
        if not best:
            return
        _, k, name, sid, title = best
        with self.lock:  # written down first: a look that fails is not made again at every poll
            checks = jload(self.checks_path, {})
            checks = {x: v for x, v in checks.items() if isinstance(v, dict) and now - (v.get('asked') or 0) < NOTE_DAYS * 86400}
            checks[k] = dict(checks.get(k) or {}, asked=now)
            jsave(self.checks_path, dict(list(checks.items())[-NOTES_KEEP:]))
        self.spawn(lambda: self.sched_look(k, name, sid, title, now))

    def sched_look(self, k, name, sid, title, now):
        if not self._sched_busy.acquire(blocking=False):
            return
        try:
            r = self.app._call(name, {'verb': 'sched_check', 'sid': sid}, timeout=75)
            action = r.get('action')
            text = ' '.join(r['text'].split())[:300] if isinstance(r.get('text'), str) else ''
            tell = action == 'tell_user' and bool(text)
            with self.lock:
                checks = jload(self.checks_path, {})
                c = dict(checks.get(k) or {}, asked=now)
                had = isinstance(c.get('check'), dict)
                if tell and not had:
                    c['check'] = {'kind': 'schedule', 'at': now, 'text': text}
                elif not tell:
                    c.pop('check', None)  # it is doing its job: nothing to say any more
                checks[k] = c
                jsave(self.checks_path, checks)
            log(f'cleanup: looked at the scheduled task of {k}: {action}')
            if tell and not had and self.app.feat.started.hider()(k):
                log(f'cleanup: no notification for {k}: Claude started it and such chats are hidden')
            elif tell and not had and self.app._is_sub_chat(name, sid) and not self.app.prefs()['sub_notify']:
                log(f'cleanup: no notification for {k}: sub-chat notifications are off')
            elif tell and not had:  # one notification for one thing to hear; a chat still saying it is not pushed again
                self.app._push((str(title or '').strip() or 'A scheduled chat')[:80], text, f'/s/{name}/{sid}', 'jobs', f'check-{sid}')
            if tell != had:
                self.app.bump()
        except Exception as e:
            log(f'cleanup: could not look at the scheduled task of {k}: {str(e)[:200]}')
        finally:
            self._sched_busy.release()

    # ---- what a chat was at when it stopped by itself
    def notes(self):
        return jload(self.notes_path, {})

    def note_put(self, key, note):
        with self.lock:
            d = {k: v for k, v in self.notes().items() if isinstance(v, dict) and note['at'] - (v.get('at') or 0) < NOTE_DAYS * 86400}
            d.pop(key, None)
            d[key] = note
            jsave(self.notes_path, dict(list(d.items())[-NOTES_KEEP:]))

    def forget(self, path, keys, field=None):
        """Take chats out of the stop notes (or, with field, that part of their schedule checks)."""
        with self.lock:
            d = jload(path, {})
            for k in keys:
                if field is None:
                    d.pop(k, None)
                elif isinstance(d.get(k), dict):
                    d[k].pop(field, None)
            jsave(path, d)

    def auto_gone(self, d):
        """After a stop that failed or was not answered: its machine, asked again, lists the chat as stopped."""
        try:
            self.app.fleet.poll_one(d['machine'])
            for m in self.app.fleet.snapshot()['machines']:
                if m.get('name') == d['machine'] and m.get('online'):
                    return any(r.get('sid') == d['sid'] and r.get('status') == 'stopped'
                               for r in (m.get('sessions') or []) + (m.get('replaced') or []))
        except Exception:
            pass
        return False

    # ---- the log of what was stopped
    def entries(self):
        return jload(self.log_path, [])

    def _log(self, entry):
        with self.lock:
            rows = [r for r in self.entries() if not r.get('dry_run')]  # suggestions from before are not stops
            rows.append(entry)
            jsave(self.log_path, rows[-REAPED_KEEP:])
        what = 'could not stop' if entry.get('error') else 'stopped'
        log(f'cleanup: {what} {entry["machine"]} {entry.get("sid") or "pid " + str(entry.get("pid"))} ({entry["reason"]})'
            + (f': {entry["error"]}' if entry.get('error') else ''))

    def reaped(self):
        """{(machine, sid): newest stop} for the session JSON."""
        out = {}
        for r in self.entries():
            if not r.get('dry_run') and not r.get('error') and r.get('sid'):
                out[(r['machine'], r['sid'])] = r
        return out

    # ---- after each poll. Nobody is told about chats that could stop: that is Switchboard's own work (#645)
    def run(self):
        if not self.busy.acquire(blocking=False):
            return
        try:
            cfg = self.config()
            if cfg['enabled']:
                self.open_now()  # at every poll: only answers without a gap say that a chat is not open (_heard)
            try:
                self.auto(cfg)  # with the card off it stops nothing: only the day's look at scheduled chats is left
            except Exception:
                log('stopping idle chats failed: ' + traceback.format_exc())
        except Exception:
            log('cleanup failed: ' + traceback.format_exc())
        finally:
            self.busy.release()

    @staticmethod
    def key(d):
        return f'{d["machine"]}/{d.get("sid") or "pid:" + str(d.get("pid"))}'

    # ---- what a person asked for
    def stop(self, items):
        """Stop what a person picked in the card, if the rules still say it is not in use (the computers are asked
        again first). {'stopped', 'skipped', 'failed'}."""
        want = self.validate(items)
        return self._stop_validated(want)

    def validate(self, items):
        want = []
        for it in items:
            if not isinstance(it, dict) or not isinstance(it.get('machine'), str):
                raise ValueError('bad item')
            if it.get('sid') is not None and not (isinstance(it['sid'], str) and SID_RE.fullmatch(it['sid'])):
                raise ValueError('bad session id')
            if it.get('pid') is not None and not (isinstance(it['pid'], int) and it['pid'] > 1):
                raise ValueError('bad process id')
            if (it.get('sid') is None) == (it.get('pid') is None):
                raise ValueError('an item is a session (sid) or a process (pid)')
            want.append(self.key(it))
        if len(want) > 100:
            raise ValueError('too many items')
        return want

    @staticmethod
    def _batch(fn, rows):
        # The phones allow 570 seconds at most. For 100 chats, five rounds of
        # busy (30s), poll (15s) and stop (40s) fit. Keep the order of the request.
        if len(rows) < 2:
            return list(map(fn, rows))
        with ThreadPoolExecutor(min(20, len(rows))) as pool:
            return list(pool.map(fn, rows))

    def _stop_validated(self, want):
        self._batch(self.app.fleet.poll_one, {k.split('/', 1)[0] for k in want})
        with self.probe_lock:
            self._open = (NEVER, self._open[1])  # a terminal opened a moment ago counts
        now = self.app.clock()
        now_items = {self.key(d): d for d in self.decisions()}
        out = {'stopped': [], 'skipped': [], 'failed': []}
        orphans, chats = {}, []
        for k in dict.fromkeys(want):
            d = now_items.get(k)
            if not d:
                out['skipped'].append(k)  # used again since, kept, already gone, or never on the card
                log(f'cleanup: skipped {k}: not in use by the rules now')
                continue
            if d.get('pid'):
                orphans.setdefault(d['machine'], []).append(d)
                continue
            chats.append(d)

        def stop_chat(d):
            try:
                self.app._call(d['machine'], {'verb': 'stop', 'sid': d['sid']}, timeout=40)
                self.app.fleet.mark_stopped(d['machine'], d['sid'])
            except Exception as e:
                return str(e)[:160]
            return None

        for d, error in zip(chats, self._batch(stop_chat, chats)):
            k = self.key(d)
            entry = {'at': now, 'machine': d['machine'], 'sid': d['sid'], 'reason': d['reason'], 'by': 'user'}
            if error is None:
                self._log(dict(entry, title=d.get('title'), mb=d['mb'], idle_h=d['idle_h']))
                out['stopped'].append(k)
            else:
                self._log(dict(entry, error=error))
                out['failed'].append({'key': k, 'error': error})
        for name, ds in orphans.items():
            try:
                req = {'verb': 'reap_orphans', 'min_age_h': ORPHAN_H, 'pids': [d['pid'] for d in ds]}
                if any(d.get('by') for d in ds):  # a helper that tells who started what kills a person's own only on their word
                    req['by_user'] = True
                r = self.app._call(name, req, timeout=60)
                killed = {o.get('pid') for o in r.get('killed') or []}
            except Exception as e:
                killed, err = set(), str(e)[:160]
            else:
                err = 'not stopped'
            for d in ds:
                if d['pid'] in killed:
                    self._log({'at': now, 'machine': name, 'pid': d['pid'], 'reason': 'orphan', 'mb': d['mb'], 'idle_h': d['idle_h'], 'by': 'user'})
                    out['stopped'].append(self.key(d))
                else:
                    out['failed'].append({'key': self.key(d), 'error': err})
        for name in {k.split('/', 1)[0] for k in want}:
            self.app._refresh_soon(name, 1)
        return out

    # ---- what clients see
    def auto_marks(self, items, snap, now):
        """Marks with `auto: True` each chat on the card that stops by itself once its wait is over, so an app can
        leave it off the card: nobody has to click for it. Left unmarked is everything "Stop idle chats" never
        takes: a chat on a machine that cannot check a stop, one held by a command when no check may run, a stalled
        one on a machine that saves no note, one whose cache is not known to be cold. The wait itself is not
        looked at (cold_s 0): a chat that is only too early is still one that goes by itself."""
        if not self.auto_wait():
            return
        ms = (snap or self.app.fleet.snapshot())['machines']
        rows = {(m['name'], r.get('sid')): (m, r) for m in ms for r in (m.get('replaced') or []) + (m.get('sessions') or [])}
        cmd = self.cmd_wait()
        for d in items:
            if not d.get('sid') or d.get('reason') not in AUTO_REASONS or (d['reason'] == 'command' and not cmd):
                continue
            m, r = rows.get((d['machine'], d['sid']), (None, None))
            if r is not None and self.auto_refusal(m, self.seen(m, r, now), now, 0, d) is None:
                d['auto'] = True

    def report(self, snap=None):
        """The card: what could go, how much memory it holds, and what was stopped from it today (with Resume)."""
        cfg, now = self.config(), self.app.clock()
        items = self.decisions(cfg, snap)
        try:
            self.auto_marks(items, snap, now)
        except Exception:
            pass  # unmarked, a chat is offered for a click: the safe side
        entries = self.entries()
        live = ({(m['name'], s.get('sid')): s for m in (snap if snap is not None else self.app.fleet.snapshot())['machines']
                 for s in (m.get('sessions') or []) + (m.get('replaced') or [])} if entries else {})
        stopped, shown = [], set()
        try:  # a chat Claude started that the lists leave out is not named here either
            hide = self.app.feat.started.hider()
        except Exception:
            hide = lambda k, s=None: False
        for r in reversed(entries):
            k = (r.get('machine'), r.get('sid'))
            if r.get('error') or r.get('dry_run') or not r.get('sid') or k in shown or now - (r.get('at') or 0) > STOPPED_SHOW:
                continue
            if hide(f'{r.get("machine")}/{r.get("sid")}'):
                continue
            shown.add(k)
            s = live.get(k) or {}
            if s.get('status') in LIVE:
                continue  # running again
            stopped.append({'machine': r['machine'], 'label': self.app._label(r['machine']), 'sid': r['sid'],
                            'title': s.get('title') or r.get('title'), 'reason': r.get('reason'), 'at': r['at'], 'mb': r.get('mb'),
                            'by': r.get('by') or 'user'})
        for d in items:
            d.pop('quiet_s', None)
        out = {'ok': True, 'enabled': cfg['enabled'], 'show': False, 'items': items, 'count': len(items),  # show: for older apps only
               'mb': sum(d['mb'] or 0 for d in items), 'stopped': stopped}
        if cfg['enabled'] and not self.open_known(snap is not None):
            out['note'] = OPEN_UNKNOWN  # the list is short because of this, not because every chat is in use
        return out

    @staticmethod
    def newer(m, s, at):
        """Has the chat a message newer than this (a time by the server's clock)? Then what was noted is behind it."""
        return (s.get('last_ts') or 0) + (m.get('skew') or 0.0) > at + 60

    def asked(self, machines):
        """A chat that stopped by itself while it waited on its user still waits: it keeps its question, and needs
        them until they answer or dismiss it or a day has passed, as it would have running (derive in fleet.py)."""
        notes, now = {k: n for k, n in self.notes().items() if isinstance(n, dict) and n.get('kind') == 'asked'}, self.app.clock()
        for m in machines if notes else ():
            for s in (m.get('sessions') or []) + (m.get('replaced') or []):
                n = notes.get(f'{m["name"]}/{s.get("sid")}')
                if (not n or not isinstance(n.get('at'), (int, float)) or self.newer(m, s, n['at'])
                        or s.get('status') not in (None, 'stopped') or m.get('agents_ok') is False):
                    continue
                at = s.get('active') or s.get('mtime')
                late = bool(at) and now - (at + (m.get('skew') or 0.0)) > fleet_mod.PARKED
                s.update(activity='held' if s.get('held') else 'parked' if late else 'needs', needs=n.get('needs') or n.get('text') or '',
                         **({'ask': n['ask']} if isinstance(n.get('ask'), dict) else {}))
                if n.get('prompt'):
                    s['at_prompt'] = True

    def decorate(self, snap):
        keep, reaped = self.keep(), self.reaped()
        notes, checks = self.notes(), jload(self.checks_path, {})
        old_notes, old_checks = [], []
        rep = self.report(snap)  # from this very list: asking for the list again here would never end
        by = {(d['machine'], d.get('sid')): d for d in rep['items'] if d.get('sid')}
        for m in snap['machines']:
            for s in (m.get('sessions') or []) + (m.get('replaced') or []):
                k = f'{m["name"]}/{s.get("sid")}'
                n = notes.get(k)
                if isinstance(n, dict) and isinstance(n.get('at'), (int, float)):
                    if self.newer(m, s, n['at']):
                        old_notes.append(k)
                    else:
                        s['stop_note'] = {x: n.get(x) for x in ('kind', 'at', 'text', 'last')}
                c = (checks.get(k) or {}).get('check') if isinstance(checks.get(k), dict) else None
                if isinstance(c, dict) and isinstance(c.get('at'), (int, float)):
                    if self.newer(m, s, c['at']):
                        old_checks.append(k)
                    elif s.get('status') in LIVE:
                        s['check'] = {x: c.get(x) for x in ('kind', 'at', 'text')}
                if f'{m["name"]}/{s.get("sid")}' in keep:
                    s['keep'] = True
                d = by.get((m['name'], s.get('sid')))
                if d:
                    s['cleanup'] = {'reason': d['reason'], 'why': d['why']}
                r = reaped.get((m['name'], s.get('sid')))
                if r and m.get('agents_ok') is not False and s.get('status') in (None, 'stopped') and (s.get('active') or 0) <= r['at'] + 60:
                    s['reaped'] = {'at': r['at'], 'reason': r['reason'], 'idle_h': r.get('idle_h'), 'by': r.get('by') or 'user'}
                    if r.get('by') == 'auto' and 'stale' in s:
                        # nobody chose this stop, so it moves nothing: the chat stays on the board as long as it
                        # would have running, and goes to Older when it would have
                        s['stale'] = snap.get('now', r['at']) - (s.get('active') or s.get('mtime') or r['at']) > fleet_mod.STALE_OPEN
        snap['cleanup'] = {k: rep[k] for k in ('show', 'items', 'count', 'mb', 'stopped', 'note') if k in rep}
        try:
            if old_notes:
                self.forget(self.notes_path, old_notes)
            if old_checks:
                self.forget(self.checks_path, old_checks, 'check')
        except Exception:
            log('cleanup: ' + traceback.format_exc(limit=2))


def mb_text(mb):
    return f'{mb / 1024:.1f} GB' if mb >= 1024 else f'{int(mb)} MB'


# ---------------------------------------------------------------- Threads (spec section 3)
MONTHS = 'Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec'
STAMP_RE = re.compile(r'^(?:' + MONTHS + r') \d{1,2} \d{1,2}:\d{2}[ap]\s+')
TAG_RE = re.compile(r"\s*\((?:fresh(?: \d{1,3})?|part \d{1,3}|resumed|copy|from [A-Za-z0-9 ]{1,20}|for [A-Za-z0-9 ]{1,20}|\d{1,3}|"
                    r"(?:new|UltraCode|Max effort)(?:, [A-Za-z]{1,12})?)\)\s*$")
LEGACY_FRESH_RE = re.compile(r'(?:\s+fresh)+$', re.I)
FRESH_TAG_RE = re.compile(r'(?:\((?:fresh(?: \d{1,3})?|part \d{1,3})\)|\sfresh)$', re.I)  # the tag Start fresh gives the new chat
STOP = {'a', 'an', 'the', 'and', 'or', 'of', 'for', 'to', 'in', 'on', 'with', 'my', 'i', 'is', 'it', 'at', 'by', 'from'}
SAME_TOPIC = 0.6
SWITCH_SLACK = subchats_mod.SWITCH_SLACK
OVERLAP = 120          # the older chat may have been used up to this long after the newer one started
CHATS_KEEP = 2000      # chats remembered for history (they leave the machines' lists after three weeks)
CHATS_DAYS = 120
LOOK_BACK = 200        # the same-topic rule looks this many older chats back in a folder
HOWS = {'fresh': 'fresh', 'cleared': 'fresh', 'resumed': 'resumed', 'continued': 'continued', 'handoff': 'handoff',
        'same-name': 'same-topic', 'renamed': 'same-topic', 'same-topic': 'same-topic', 'linked': 'linked', 'compacted': 'compacted',
        'handover': 'handover'}  # another agent took over (#628)


def topic_of(title):
    """A chat's topic: its name without the start stamp or the trailing tag Switchboard adds."""
    t = ' '.join(str(title or '').split())
    t = STAMP_RE.sub('', t)
    for _ in range(3):
        t2 = LEGACY_FRESH_RE.sub('', TAG_RE.sub('', t)).strip()
        if t2 == t or not t2:
            break
        t = t2
    return t


def topic_words(title):
    return {w for w in re.findall(r'[a-z0-9]+', topic_of(title).lower()) if w not in STOP}


def jaccard(a, b):
    return len(a & b) / len(a | b) if a and b else 0.0


def repo_key(cwd):
    return re.split(r'[\\/]\.claude[\\/]worktrees[\\/]', cwd or '')[0].replace('\\', '/').rstrip('/').casefold()


def ck(machine, sid):
    return f'{machine}/{sid}'


class Stars:
    """Starred chats: {sid: when}, a chat's own sid and its thread's first. Rows get star: true when either matches, so
    a star survives Start fresh, Continue and Resume (the new chat joins the same thread)."""

    def __init__(self, path, threads=None):
        self.path, self.lock, self.threads = Path(path), threading.Lock(), threads

    def all(self):
        return jload(self.path, {})

    def starred_threads(self, d):
        """Thread roots holding any starred chat: a star stays on through /clear, Start fresh, Continue, Resume and
        a later link that gives the thread an older first chat."""
        if not self.threads:
            return set()
        try:
            chats, _, roots, _ = self.threads.graph()
        except Exception:
            return set()
        out = set()
        for k, r in roots.items():
            if (chats.get(k) or {}).get('sid') in d:
                out.add((chats.get(r) or {}).get('sid'))
        return out

    def starred(self, machine, sid):
        """Does this chat show a star? For a row that did not go through decorate."""
        d = self.all()
        if not d or sid in d or not self.threads:
            return sid in d
        chats, _, roots, _ = self.threads.graph()
        root = (chats.get(roots.get(ck(machine, sid))) or {}).get('sid')
        return root is not None and (root in d or root in self.starred_threads(d))

    def set(self, sid, thread=None, on=None, others=()):
        """Star or unstar a chat; `others` are the other chats of its thread, so an unstar clears every part."""
        with self.lock:
            d = self.all()
            keys = {sid} | ({thread} if isinstance(thread, str) and SID_RE.fullmatch(thread) else set())
            every = keys | {x for x in others if isinstance(x, str) and SID_RE.fullmatch(x)}
            on = not (every & d.keys()) if on is None else bool(on)
            for k in (keys if on else every):
                if on:
                    d[k] = time.time()
                else:
                    d.pop(k, None)
            jsave(self.path, d)
        return on

    def decorate(self, snap):
        d = self.all()
        if not d:
            return
        roots = self.starred_threads(d)
        for m in snap['machines']:
            for s in (m.get('sessions') or []) + (m.get('replaced') or []):
                if s.get('sid') in d or s.get('thread') in d or s.get('thread') in roots:
                    s['star'] = True


GROUP_COLORS = ('grey', 'blue', 'red', 'yellow', 'green', 'pink', 'purple', 'cyan')
GROUP_NAME_MAX = 40
GROUP_ID_RE = re.compile(r'[0-9a-f]{8}')


class Groups:
    """Tab groups, shared by every Mac: [{id, name, color, members: [thread sid, ...]}], in the order the tab row shows
    them. Members are thread sids, so a group follows Start fresh, Continue and Resume like a star does. A thread is in
    at most one group, and a group left empty is gone. Which tabs are open, and whether a group is collapsed, stays on
    each Mac."""

    def __init__(self, path, http_error):
        self.path, self.lock, self.HttpError = Path(path), threading.Lock(), http_error

    def all(self):
        out = []
        for g in jload(self.path, []):
            if isinstance(g, dict) and isinstance(g.get('id'), str) and isinstance(g.get('members'), list):
                out.append({'id': g['id'], 'name': g.get('name') if isinstance(g.get('name'), str) else '',
                            'color': g.get('color') if g.get('color') in GROUP_COLORS else 'grey',
                            'members': [t for t in g['members'] if isinstance(t, str)]})
        return out

    def _bad(self, msg):
        raise self.HttpError(400, msg)

    def _name(self, v):
        if not isinstance(v, str):
            self._bad('A group name is text.')
        v = ' '.join(v.split())
        if len(v) > GROUP_NAME_MAX:
            self._bad(f'A group name is up to {GROUP_NAME_MAX} characters.')
        if any(ord(c) < 32 for c in v):
            self._bad('A group name cannot hold control characters.')
        return v

    def _color(self, v):
        if v not in GROUP_COLORS:
            self._bad('A group color is one of ' + ', '.join(GROUP_COLORS) + '.')
        return v

    def _thread(self, v):
        if not (isinstance(v, str) and SID_RE.fullmatch(v)):
            self._bad('bad thread id')
        return v

    def _index(self, v, n):
        if v is None:
            return n
        if not isinstance(v, int) or isinstance(v, bool) or v < 0:
            self._bad('index is a whole number from 0')
        return min(v, n)

    def _find(self, gs, gid):
        if not (isinstance(gid, str) and GROUP_ID_RE.fullmatch(gid)):
            self._bad('bad group id')
        for g in gs:
            if g['id'] == gid:
                return g
        raise self.HttpError(404, 'That group is gone.')

    def _new_id(self, gs):
        taken = {g['id'] for g in gs}
        while True:
            gid = os.urandom(4).hex()
            if gid not in taken:
                return gid

    @staticmethod
    def _take(gs, thread):
        for g in gs:
            if thread in g['members']:
                g['members'].remove(thread)

    def op(self, body):
        """POST /api/groups: {op: create|update|delete|add|remove|move, ...}. Answers {ok, groups} (and the group for
        create)."""
        op = body.get('op')
        if op not in ('create', 'update', 'delete', 'add', 'remove', 'move'):
            self._bad('unknown group op')
        with self.lock:
            gs, out = self.all(), {}
            had = {g['id'] for g in gs if g['members']}
            if op == 'create':
                name = self._name(body.get('name', ''))
                color = self._color(body.get('color', 'grey'))
                members = body.get('members', [])
                if not isinstance(members, list) or len(members) > 500:
                    self._bad('members is a list of thread ids')
                members = list(dict.fromkeys(self._thread(t) for t in members))
                for t in members:
                    self._take(gs, t)
                g = {'id': self._new_id(gs), 'name': name, 'color': color, 'members': members}
                gs.append(g)
                out['group'] = g
            elif op == 'update':
                g = self._find(gs, body.get('id'))
                if 'name' in body:
                    g['name'] = self._name(body['name'])
                if 'color' in body:
                    g['color'] = self._color(body['color'])
            elif op == 'delete':  # ungroups; never closes a chat
                g = self._find(gs, body.get('id'))
                gs.remove(g)
            elif op == 'add':
                g = self._find(gs, body.get('id'))
                t = self._thread(body.get('thread'))
                self._take(gs, t)
                g['members'].insert(self._index(body.get('index'), len(g['members'])), t)
            elif op == 'remove':
                self._take(gs, self._thread(body.get('thread')))
            elif op == 'move':
                g = self._find(gs, body.get('id'))
                gs.remove(g)
                gs.insert(self._index(body.get('index'), len(gs)), g)
            gs = [g for g in gs if g['members'] or g['id'] not in had]  # emptied by this change: gone
            jsave(self.path, gs)
        return dict(out, ok=True, groups=gs)

    def decorate(self, snap):
        gs = self.all()
        snap['groups'] = gs
        of = {t: g['id'] for g in gs for t in g['members']}
        if not of:
            return
        for m in snap['machines']:
            for s in (m.get('sessions') or []) + (m.get('replaced') or []):
                gid = of.get(s.get('thread') or s.get('sid'))
                if gid:
                    s['group'] = gid


OWN_CODEX = 'setup_own_codex'


def own_codex(row):
    """Is this browse row a chat from the user's own ~/.codex? Those have no account, and say so."""
    return row.get('agent') == 'codex' and 'account' in row and row['account'] is None


class Threads:
    """Chats linked into threads, oldest first. Links, strongest first: manual ("This continues..."), how a chat was
    made (Start fresh, Resume, Continue: from the server's jobs and the machines' replaced marks), a chat that read
    another's handoff file, then the same topic in the same folder. "Not the same topic" makes a chat start its own
    thread. Every chat ever seen is remembered (chats.json), so history outlives the machines' three-week lists."""

    def __init__(self, app):
        self.app = app
        self.path, self.chats_path = app.state_dir / 'threads.json', app.state_dir / 'chats.json'
        self.lock = threading.Lock()
        self._cached_graph, self._cached_links = None, None
        self._version, self._row_version, self._dirty, self._fresh = 0, 0, False, False
        self.subs = None  # subchats.SubChats (Features)
        self.chats, self.mem = {}, durable.Memory(self.chats_path, self._take)
        self.mem.open()

    def _take(self, d, status):
        d = {k: v for k, v in (d or {}).items() if isinstance(v, dict)}
        self.chats, self._version, self._row_version = d, self._version + 1, self._row_version + 1
        if self.mem.late and self.mem.loaded and not self.app.options().get(OWN_CODEX):  # turned off while the file would not open
            self.chats = {k: v for k, v in d.items() if not v.get('own_codex')}
            self._dirty = self._fresh = len(self.chats) != len(d)

    def _save_chats(self):  # caller holds lock
        self.mem.save(self.chats, fresh=self._fresh)
        self._dirty = self._fresh = False

    # ---- stored state
    def store(self):
        d = jload(self.path, {})
        for k in ('links', 'auto', 'unlinked'):
            d.setdefault(k, {})
        return d

    def _save_store(self, d):
        jsave(self.path, d)

    def record(self, new, old, how):
        """A server job made `new` from `old` (keys "machine/sid")."""
        if new == old:
            return
        with self.lock:
            d = self.store()
            d['auto'][new] = {'to': old, 'how': HOWS.get(how, how), 'at': self.app.clock()}
            self._version += 1
            if len(d['auto']) > 3000:
                d['auto'] = dict(sorted(d['auto'].items(), key=lambda kv: -kv[1].get('at', 0))[:2000])
            self._save_store(d)

    def observe(self, machines, save=True):
        """Remember every chat the machines list, with what threads need. Written to disk after a poll."""
        changed = False
        with self.lock:
            if not self.mem.open():
                return  # dropped: the computers list the same chats at the next poll
            now = self.app.clock()
            # A chat that would be dropped again below is not taken in: History's index lists chats of any age, and
            # each look at one added it, dropped it, saved the file and worked every thread out again.
            floor = min((v.get('ended') or 0 for v in self.chats.values()), default=0) if len(self.chats) >= CHATS_KEEP else None
            own_on = self.app.options().get(OWN_CODEX) if any(own_codex(s) for m in machines for s in m.get('sessions') or []) else False
            for m in machines:
                for s in (m.get('sessions') or []) + (m.get('replaced') or []):
                    sid = s.get('sid')
                    if not isinstance(sid, str) or s.get('unsent'):  # a Codex chat with no id of its own yet
                        continue
                    k = ck(m['name'], sid)
                    was = self.chats.get(k) or {}
                    row = {'machine': m['name'], 'sid': sid, 'title': s.get('title') or was.get('title'),
                           'cwd': s.get('cwd') or was.get('cwd') or s.get('folder'),
                           'started': s.get('started') or was.get('started'),
                           'ended': s.get('active') or s.get('mtime') or was.get('ended'), 'ctx': s.get('ctx') or was.get('ctx') or 0,
                           'url': s.get('url') or was.get('url'), 'handoff_of': s.get('handoff_of') or was.get('handoff_of'),
                           'kind': s.get('kind'), 'status': s.get('status'), 'warm': warm(s),
                           'by': s.get('by') if isinstance(s.get('by'), dict) else was.get('by'),
                           'rhow': s.get('how') or was.get('rhow')}
                    if not was or was.get('seen'):  # when it was listed for the first time (subchats.py goes by it). None: long ago
                        row['seen'] = was.get('seen') or now
                    if s.get('handover_of') or was.get('handover_of'):  # its computer says which chat it took over from
                        row['handover_of'] = s.get('handover_of') or was['handover_of']
                    if own_codex(s):
                        if not own_on:  # asked for before it was turned off
                            continue
                        row['own_codex'] = True
                    if not s.get('started') and (not row['started'] or was.get('start_guess')):  # when it was used, not when it began
                        row['start_guess'] = True
                    if not row['started']:
                        row['started'] = min(row['ended'] or 0, s.get('mtime') or row['ended'] or 0) or None
                    if k not in self.chats and (now - (row['ended'] or now) >= CHATS_DAYS * 86400 or
                                                floor is not None and (row['ended'] or 0) <= floor):
                        continue
                    if self.chats.get(k) != row:
                        old = self.chats.get(k)
                        self.chats[k] = row
                        changed = True
                        self._row_version += 1
                        if (old is None
                                or any(old.get(f) != row.get(f) for f in ('title', 'cwd', 'started', 'handoff_of', 'handover_of', 'by', 'rhow', 'warm'))
                                or self._crossed_overlap(old, row)):
                            self._version += 1  # something a link depends on: work the threads out again
            if changed:
                before_n = len(self.chats)
                keep = sorted(self.chats.items(), key=lambda kv: -(kv[1].get('ended') or 0))
                self.chats = {k: v for k, v in keep[:CHATS_KEEP] if now - (v.get('ended') or now) < CHATS_DAYS * 86400}
                if len(self.chats) != before_n:
                    self._version += 1
                self._dirty = True
            if save and self._dirty:
                try:
                    self._save_chats()
                except OSError:
                    log('could not save chats: ' + traceback.format_exc(limit=1))

    def forget_own_codex(self):
        with self.lock:
            if not self.mem.open():
                return  # they are left out when the file opens (_take)
            keep = {k: v for k, v in self.chats.items() if not v.get('own_codex')}
            if len(keep) != len(self.chats):
                self.chats, self._dirty, self._fresh = keep, True, True
                self._version += 1
                self._row_version += 1
                self._save_chats()

    # ---- the graph
    def _crossed_overlap(self, old, row):
        if row.get('warm') or old.get('ended') == row.get('ended'):
            return False
        lo, hi = sorted((old.get('ended') or 0, row.get('ended') or 0))
        return any(c['machine'] == row['machine'] and (c.get('started') or 0) > (row.get('started') or 0)
                   and lo <= (c.get('started') or 0) + OVERLAP < hi for c in self.chats.values())

    def parents(self, chats=None, store=None):
        """{child key: (parent key, how)}."""
        chats = chats if chats is not None else self.chats
        d = self.store() if store is None else store
        out = {}
        apart = self.subs.links if self.subs else {}  # a sub-chat works beside its parent and is no newer part of it, or of another one
        older = lambda a, b: (chats[a].get('started') or 0) < (chats[b].get('started') or 0)
        # how a chat was made: replaced marks (machine side) and server jobs
        for k, c in chats.items():
            by = c.get('by') or {}
            if by.get('sid'):
                new = ck(by.get('machine') or c['machine'], by['sid'])
                if new in chats and new != k and new not in out:
                    out[new] = (k, HOWS.get(c.get('rhow') or 'fresh', 'same-topic'))
        for new, e in d['auto'].items():
            if new in chats and e.get('to') in chats:
                out[new] = (e['to'], HOWS.get(e.get('how'), 'fresh'))
        for k, c in chats.items():
            src = c.get('handover_of') and ck(c['machine'], c['handover_of'])
            if src and src in chats and src != k and k not in out:
                out[k] = (src, 'handover')
        # read another chat's handoff file
        for k, c in chats.items():
            h = c.get('handoff_of')
            if h and k not in out:
                src = ck(c['machine'], h)
                if src in chats and src != k:
                    out[k] = (src, 'handoff')
        # same topic, same folder, same machine: the newest older chat that is stopped, cold or reaped, and was not
        # used after this one started (two chats on one topic at once are two chats)
        groups = {}
        for k, c in chats.items():
            groups.setdefault((c['machine'], repo_key(c.get('cwd'))), []).append(k)
        for keys in groups.values():
            keys.sort(key=lambda k: chats[k].get('started') or 0)
            words = {k: topic_words(chats[k].get('title')) for k in keys}
            for i, k in enumerate(keys):
                if k in out or k in apart:
                    continue
                st = chats[k].get('started') or 0
                for j in range(i - 1, max(-1, i - 1 - LOOK_BACK), -1):
                    o = keys[j]
                    oc = chats[o]
                    if o in apart or (oc.get('ended') or 0) > st + OVERLAP or oc.get('warm') or not older(o, k):
                        continue
                    if jaccard(words[k], words[o]) >= SAME_TOPIC:
                        out[k] = (o, 'same-topic')
                        break
        # a chat Start fresh made, that nothing else links: a fresh start from a home-folder chat runs in the Claude
        # folder, and its handoff comes in without naming the file, so the rules above can all miss it. It joins the
        # newest older chat on its topic on the same machine, in any folder, that was done before it started.
        by_machine = {}
        for k, c in chats.items():
            by_machine.setdefault(c['machine'], []).append(k)
        for keys in by_machine.values():
            keys.sort(key=lambda k: chats[k].get('started') or 0)
            for i, k in enumerate(keys):
                if k in out or k in apart or not FRESH_TAG_RE.search(' '.join(str(chats[k].get('title') or '').split())):
                    continue
                st, words = chats[k].get('started') or 0, topic_words(chats[k].get('title'))
                for j in range(i - 1, max(-1, i - 1 - LOOK_BACK), -1):
                    o = keys[j]
                    oc = chats[o]
                    if o in apart or (oc.get('ended') or 0) > st + OVERLAP or oc.get('warm') or not older(o, k):
                        continue
                    if jaccard(words, topic_words(oc.get('title'))) >= SAME_TOPIC:
                        out[k] = (o, 'same-topic')
                        break
        for k in d['unlinked']:
            out.pop(k, None)
        for k, e in d['links'].items():
            if k in chats and e.get('to') in chats:
                out[k] = (e['to'], 'linked')
        done = set()
        for k in list(out):
            path, seen, cur = [], {}, k
            while cur in out and cur not in done:
                if cur in seen:
                    cycle = path[seen[cur]:]
                    weak = [x for x in cycle if out[x][1] != 'linked']
                    out.pop((weak or cycle)[-1])
                    break
                seen[cur] = len(path)
                path.append(cur)
                cur = out[cur][0]
            done.update(path)
        return out

    def root_of(self, k, parents):
        seen = {k}
        while k in parents:
            p = parents[k][0]
            if p in seen:  # a manual link closed a loop: stop here
                break
            seen.add(p)
            k = p
        return k

    def thread(self, machine, sid):
        k = ck(machine, sid)
        chats, parents, roots, members = self.graph()
        if k not in chats:
            return None
        root = roots[k]
        keys = sorted(members[root], key=lambda x: (chats[x].get('started') or 0, chats[x].get('ended') or 0))
        follow = {}
        for c in keys:  # how each chat ended: the link its first successor came by
            if c in parents:
                follow.setdefault(parents[c][0], parents[c][1])
        used = self.used(chats, parents)
        newest = max(keys, key=lambda x: (used[x], chats[x].get('started') or 0))  # the one used last (two fresh starts from one chat are two branches)
        out = []
        for c in keys:
            r = chats[c]
            out.append({'machine': r['machine'], 'label': self.app._label(r['machine']), 'sid': r['sid'], 'title': r.get('title'),
                        'started': r.get('started'), 'ended': r.get('ended'), 'ctx': r.get('ctx') or 0,
                        'how': 'current' if c == newest else follow.get(c, 'same-topic'), 'url': r.get('url'),
                        'this': c == k})
        return {'ok': True, 'thread': chats[root]['sid'], 'chats': out}

    # ---- the snapshot clients see
    def graph(self):
        """(chats, parents, roots, members), worked out again only when a chat or a link changed."""
        return self._graph_snapshot()[1]

    def _graph_snapshot(self):
        try:
            modified = self.path.stat().st_mtime_ns
        except FileNotFoundError:
            modified = 0
        with self.lock:
            link_sig = (self._version, modified)
            sig = (link_sig, self._row_version)
            cached = self._cached_graph
            if cached is not None and cached[0] == sig:
                return cached
            chats = dict(self.chats)
            cached_links = self._cached_links
        if cached_links is not None and cached_links[0] == link_sig:
            _, (parents, roots, members), (follow, links, history) = cached_links
        else:
            parents = self.parents(chats)
            roots, members = {}, {}
            for k in chats:
                roots[k] = r = self.root_of(k, parents)
                members.setdefault(r, []).append(k)
            follow = {}
            for c, (p, how) in sorted(parents.items(), key=lambda kv: chats.get(kv[0], {}).get('started') or 0):
                follow.setdefault(p, how)
            links = self.handovers(chats, parents)
            # A thread or start time change invalidates link_sig. Equal starts
            # count each other, including chats no longer listed on a machine.
            history = {}
            for group in members.values():
                if len(group) > 1:
                    starts = {k: chats[k].get('started') or 0 for k in group}
                    ranks = {start: i for i, start in enumerate(sorted(starts.values()))}
                    history.update((k, ranks[start]) for k, start in starts.items())
            cached_links = (link_sig, (parents, roots, members), (follow, links, history))
        used = self.used(chats, parents)
        cached = (sig, (chats, parents, roots, members), (follow, used, links, history))
        with self.lock:
            if (self._version, modified) == link_sig:
                self._cached_links = cached_links
                if self._row_version == sig[1]:
                    self._cached_graph = cached
        return cached

    @staticmethod
    def used(chats, parents):
        """{chat: when it was last used}, to tell which one of a thread is shown. A switch stops the old chat after the new one is there,
        which looks like a use of it: so close together, the old one counts as no later than the one that took over."""
        out = {k: c.get('ended') or 0 for k, c in chats.items()}
        handovers = [(k, p) for k, (p, how) in parents.items() if how == 'handover']
        if handovers:
            for k, p in sorted(handovers, key=lambda kp: -(chats[kp[0]].get('started') or 0)):
                if out[k] < out[p] <= out[k] + SWITCH_SLACK:
                    out[p] = out[k]
        return out

    def decorate(self, snap):
        self.observe(snap['machines'], save=False)
        _, (chats, _, roots, _), (follow, used, links, history) = self._graph_snapshot()
        last = lambda x: (used[x], chats[x].get('started') or 0)  # the chat of a thread used last is shown
        newest = {}  # per thread, the newest chat a machine lists now (one that is gone from disk cannot hide the others)
        for m in snap['machines']:
            for s in (m.get('sessions') or []) + (m.get('replaced') or []):
                k = ck(m['name'], s.get('sid'))
                if k in chats:
                    r = roots[k]
                    if r not in newest or last(k) > last(newest[r]):
                        newest[r] = k
        for m in snap['machines']:
            keep, moved = [], []
            for s in m.get('sessions') or []:
                k = ck(m['name'], s.get('sid'))
                r = roots.get(k, k)
                s['thread'] = chats[r]['sid'] if r in chats else s.get('sid')
                s['history'] = history.get(k, 0)
                top = newest.get(r, k)
                live = s.get('status') in ('busy', 'waiting') or s.get('held') or s.get('state') == 'running'
                if top != k and not live:  # an older chat of a thread: folded under Replaced, the newest one is shown
                    moved.append(dict(s, how=follow.get(k) or 'same-topic',
                                      by={'machine': chats[top]['machine'], 'sid': chats[top]['sid']}))
                else:
                    keep.append(s)
            m['sessions'] = keep
            if moved:
                m['replaced'] = moved + list(m.get('replaced') or [])
            for s in m.get('replaced') or []:
                k = ck(m['name'], s.get('sid'))
                r = roots.get(k, k)
                s.setdefault('thread', chats[r]['sid'] if r in chats else s.get('sid'))
        if links:
            for m in snap['machines']:
                for s in (m.get('sessions') or []) + (m.get('replaced') or []):
                    k = ck(m['name'], s.get('sid'))
                    if k in links:
                        s['link'] = dict(links[k], kind='handover')
        return snap

    @staticmethod
    def handovers(chats, parents):
        """{chat: {from, to}} for the chats on both sides of a switch to another agent. A Claude chat that is relaunched
        goes on under a new id: each id of it has the link, and the link names the newest."""
        went = {}
        for c, (p, how) in sorted(parents.items(), key=lambda kv: chats[kv[0]].get('started') or 0):
            if how == 'resumed':
                went[p] = c
        out = {}
        for c, (p, how) in sorted(parents.items(), key=lambda kv: chats[kv[0]].get('started') or 0):
            if how != 'handover':
                continue
            ways = []
            for k in (p, c):
                way = [k]
                while way[-1] in went and went[way[-1]] not in way:
                    way.append(went[way[-1]])
                ways.append(way)
            for mine, other, side in ((ways[1], ways[0][-1], 'from'), (ways[0], ways[1][-1], 'to')):
                for k in mine:
                    out.setdefault(k, {})[side] = {'machine': chats[other]['machine'], 'sid': chats[other]['sid']}
        return out

    def search(self, q='', exclude=None, limit=40):
        """Chats for "This continues...": older than `exclude` (the chat being linked), its own folder first."""
        words = query_words(q)
        _, _, roots, _ = self.graph()
        mine = roots.get(exclude)
        chats = dict(self.chats)  # a poll adds chats while this reads
        me = chats.get(exclude) or {}
        before, home = me.get('started'), (me.get('machine'), repo_key(me.get('cwd')))
        rows = []
        for k, c in chats.items():
            if k == exclude or (before and (c.get('started') or 0) >= before):
                continue
            hay = f'{c.get("title") or ""} {c.get("cwd") or ""} {c["machine"]} {self.app._label(c["machine"])}'
            hay = nfc(hay).lower()
            if all(w in hay for w in words):
                rows.append(c)
        rows.sort(key=lambda c: ((c['machine'], repo_key(c.get('cwd'))) != home, -(c.get('ended') or 0)))
        return [{'machine': c['machine'], 'label': self.app._label(c['machine']), 'sid': c['sid'], 'title': c.get('title'),
                 'started': c.get('started'), 'ended': c.get('ended'), 'ctx': c.get('ctx') or 0, 'folder': folder_name(c.get('cwd')),
                 'in_thread': bool(mine) and roots.get(ck(c['machine'], c['sid'])) == mine} for c in rows[:limit]]

    def link(self, child, to):
        with self.lock:
            if child not in self.chats or to not in self.chats:
                raise ValueError("Switchboard hasn't seen that chat.")
            if child == to:
                raise ValueError("A chat can't continue itself.")
            d = self.store()
            parents = self.parents(self.chats, d)
            cur = to
            while True:
                if cur == child:
                    raise ValueError('That chat already continues this one.')
                if cur not in parents:
                    break
                cur = parents[cur][0]
            d['links'][child] = {'to': to, 'at': self.app.clock()}
            d['unlinked'].pop(child, None)
            self._save_store(d)
            self._version += 1

    def unlink_newer(self, k):
        """The chats that carry on from k go their own way ("Not the same topic" on an older chat)."""
        _, parents, _, _ = self.graph()
        kids = [c for c, (p, _) in parents.items() if p == k]
        for c in kids:
            self.unlink(c)
        return kids

    def unlink(self, child):
        with self.lock:
            d = self.store()
            d['links'].pop(child, None)
            d['unlinked'][child] = self.app.clock()
            self._save_store(d)
            self._version += 1


def warm(s):
    """In use right now: working (not stuck for hours), waiting for an answer, or open with its cache still warm."""
    st = s.get('status')
    return bool((st == 'busy' and not s.get('stalled')) or st == 'waiting' or s.get('held') or
                (st == 'idle' and not s.get('cold') and not s.get('stale')))


def folder_name(cwd):
    """The folder a chat ran in, as a person would say it."""
    p = (cwd or '').replace('\\', '/').rstrip('/')
    if re.fullmatch(r'(?i)(?:[a-z]:)?/(?:users|home)/[^/]+', p):
        return 'home folder'
    return p.split('/')[-1]


def follow_how(parents, k, chats):
    """How the chat after k came from it, for a chat folded under a newer one."""
    for c, (p, how) in sorted(parents.items(), key=lambda kv: chats.get(kv[0], {}).get('started') or 0):
        if p == k:
            return how
    return None


# ---------------------------------------------------------------- Features: what server.App talks to
# ---------------------------------------------------------------- v2: auto machine (Claude picks where a task runs)
# Each machine says what it can do (agent verb caps); which machines share that is the user's choice, in caps.json next to
# the other settings. A pick is Claude's (Haiku, on one machine that is signed in, only when the user turned on
# ai_auto_machine) with the rules below as the fallback, and as the instant preview while a message is typed.
CAPS_EVERY, CAPS_RETRY, CAPS_FRESH_S = 15 * 60, 5 * 60, 8
ASK_TIMEOUT = 20  # one deadline for the whole ask, shared by the askers; then the rules pick
NEEDS = (  # (key, words that ask for it, what a machine needs)
    ('ios', r'ios|ipados|xcode|swift|swiftui|iphone|ipad|testflight|watchos|visionos|cocoapods|simulator'),
    ('android', r'android|apk|aab|gradle|kotlin|adb|jetpack|play store'),
    ('cuda', r'cuda|gpus?|train|training|fine-?tun\w*|pytorch|nvidia|tensorrt|vram'),
    ('windows', r'windows|msvc|visual studio|powershell|win32|winui|\.exe|wsl|directx'),
)
NEED_RE = [(k, re.compile(r'(?<![\w.])(?:' + w + r')(?![\w])', re.I)) for k, w in NEEDS]
NEED_NAME = {'ios': 'Xcode', 'android': 'the Android SDK', 'cuda': 'CUDA', 'windows': 'Windows'}
ASK_SYSTEM = ('You pick which of the user\'s computers should run a coding task in Claude Code. Answer with one JSON '
              'object and nothing else: {"machine": "<name>", "folder": "<one of that machine\'s repos, or empty>", '
              '"why": "<one short sentence, at most 12 words, naming the fact that decided it>"}. '
              'Pick a machine that has what the task needs: Xcode for iOS or macOS apps (a connected iPhone helps '
              'for on-device work), the Android SDK for Android (a connected device helps), CUDA for GPU work, '
              'Windows for Windows-only builds. If the task names a repo or a folder, prefer the machine that has '
              'it and give its path as the folder. "also" lists what the user says a machine can do besides; count it like a '
              'tool. If nothing decides it, pick the one with the most free memory. '
              'Use only names from the list. Never use a dash as punctuation in "why".')


def gpu_short(gpu):
    g = re.sub(r'\b(?:NVIDIA|GeForce|Apple|AMD|Radeon\(TM\)|Intel\(R\))\s+', '', gpu or '').strip()
    return g or gpu or ''


def has_need(caps, key):
    t = (caps or {}).get('tools') or {}
    value = {'ios': t.get('xcode'), 'android': t.get('android_sdk'), 'cuda': t.get('cuda'),
             'windows': (caps or {}).get('os') == 'windows'}[key]
    return bool(value) and value not in ('none', 'unknown')


def need_unknown(caps, key):
    if key == 'windows':
        return (caps or {}).get('os') in (None, '', 'unknown')
    field = {'ios': 'xcode', 'android': 'android_sdk', 'cuda': 'cuda'}[key]
    return ((caps or {}).get('tools') or {}).get(field, 'unknown') == 'unknown'


def need_phrase(caps, key):
    t = caps.get('tools') or {}
    if key == 'ios':
        return f'Xcode {str(t["xcode"]).split(".")[0]}' + (' and your iPhone connected' if t.get('iphone') == 'connected' else '')
    if key == 'android':
        return 'the Android SDK' + (' and a phone connected' if t.get('adb_devices') else '')
    if key == 'cuda':
        g = gpu_short(caps.get('gpu'))
        return f'CUDA {t["cuda"]}' + (f' on the {g}' if g else '')
    return 'Windows' + (f' with Visual Studio {t["msvc"]}' if t.get('msvc') else '')


def can_line(caps):
    """One line a person reads in the machine's header: 'iOS, Android SDK, CUDA (RTX 5070)'."""
    if not isinstance(caps, dict):
        return None
    t, out = caps.get('tools') or {}, []
    if t.get('xcode'):
        out.append('iOS' + (' + iPhone' if t.get('iphone') == 'connected' else ''))
    if t.get('android_sdk'):
        out.append('Android SDK' + (' + phone' if t.get('adb_devices') else ''))
    if t.get('cuda'):
        g = gpu_short(caps.get('gpu'))
        out.append(f'CUDA ({g})' if g else 'CUDA')
    if t.get('docker'):
        out.append('Docker')
    if t.get('msvc'):
        out.append('Visual Studio')
    out += [x for x in caps.get('also') or []][:3]
    return ', '.join(out) or 'General work'


def and_join(xs):
    xs = [x for x in xs if x]
    return xs[0] if len(xs) == 1 else ', '.join(xs[:-1]) + ' and ' + xs[-1] if xs else ''


def repo_match(repos, folder):
    """The repo path a typed folder means on a machine ('switchboard' or 'Claude/switchboard'), or None."""
    f = (folder or '').replace('\\', '/').strip('/').lower()
    if not f:
        return None
    for rel in repos or []:
        if rel.lower() == f:
            return rel
    for rel in repos or []:
        if rel.rsplit('/', 1)[-1].lower() == f.rsplit('/', 1)[-1]:
            return rel
    return None


def repos_named(repos, prompt):
    """Repos the task mentions by name (at least 3 letters, as a word)."""
    low, out = (prompt or '').lower(), []
    for rel in repos or []:
        name = rel.rsplit('/', 1)[-1].lower()
        if len(name) >= 3 and re.search(r'(?<![\w-])' + re.escape(name) + r'(?![\w-])', low):
            out.append(rel)
    return out


def clean_why(s):
    s = ' '.join(str(s or '').split())
    s = re.sub(r'\s*[\u2014\u2013]\s*', ', ', s).strip(' ,')
    if not s:
        return ''
    s = s[:140].rstrip(' ,;:')
    s = s[0].upper() + s[1:]
    return s if s[-1] in '.!?' else s + '.'


def route_tools(cands, prompt):
    # A general topic ("train", "Swift") is a preference. Concrete build commands need the actual tool.
    hard = [key for key, pattern in (
        ('ios', r'\b(?:xcodebuild|xcrun|requires? xcode)\b'),
        ('android', r'\b(?:adb (?:install|shell|devices)|requires? (?:the )?android sdk)\b'),
        ('cuda', r'\b(?:nvcc|requires? cuda)\b'),
        ('windows', r'\b(?:requires? windows|windows.only build)\b'),
    ) if re.search(pattern, prompt, re.I)]
    needs = [k for k, rx in NEED_RE if rx.search(prompt)]
    eligible = [c for c in cands if all(has_need(c[2], k) or need_unknown(c[2], k) for k in hard)]
    best = max((sum(has_need(c[2], k) for k in needs) for c in eligible), default=0)
    return [c for c in eligible if sum(has_need(c[2], k) or need_unknown(c[2], k) for k in needs) >= best], hard


def changed_copy(rows):
    # Only compare copies of the same revision. Independent clocks cannot order divergent edits.
    if len(rows) < 2 or any(not c.get('known') or not c.get('git') or not c.get('commit')
                            or type(c.get('dirty')) is not bool for c in rows):
        return None
    dirty = [c['machine'] for c in rows if c['dirty']]
    if len(dirty) == 1 and len({(c.get('branch'), c['commit']) for c in rows}) == 1:
        return dirty[0]
    return None


def rules_pick(cands, prompt, folder='', busy=None, recent=None):
    """cands: [(name, label, caps)]. (name, folder, why) by keywords, then a named repo, then room (busy chats, free memory)."""
    needs = [k for k, rx in NEED_RE if rx.search(prompt or '')]
    free = lambda c: (c.get('ram_free_gb') if isinstance(c.get('ram_free_gb'), (int, float)) else c.get('ram_gb') or 0)
    runs = lambda n: (busy or {}).get(n, 0)

    def score(item):
        name, _, caps = item
        met = [k for k in needs if has_need(caps, k)]
        t = caps.get('tools') or {}
        bonus = (('ios' in met and t.get('iphone') == 'connected') or ('android' in met and bool(t.get('adb_devices'))))
        repo = repo_match(caps.get('repos'), folder) if folder else (repos_named(caps.get('repos'), prompt) or [None])[0]
        cores = caps.get('cores')
        power = cores if isinstance(cores, int) and cores > 0 else 0
        return (len(met) + len(extras_hit(caps.get('also'), prompt)), bonus, bool(repo),
                (recent or {}).get(name, 0), -runs(name), free(caps), power), met, repo

    best = max(cands, key=lambda it: score(it)[0])
    (_, _, _, last, neg_busy, mem, _), met, repo = score(best)
    name, _, caps = best
    also = extras_hit(caps.get('also'), prompt)
    b = -neg_busy
    busy_decided = bool(busy) and any(runs(n) > b and free(c) >= mem for n, _, c in cands if n != name)
    if last and any(score(c)[0][3] < last for c in cands):
        return name, (repo or folder or ''), 'Has the most recent chat in this folder.'
    if also and not met:
        why = clean_why(f'You said it {also[0][0].lower() + also[0][1:]}') if re.match(r'(?i)(can|has|runs|is)\b', also[0]) else clean_why(f'You noted: {also[0]}')
        return name, (repo or folder or ''), why
    if met:
        why = 'Has ' + and_join([need_phrase(caps, k) for k in met] + ([f'{repo.rsplit("/", 1)[-1]} checked out'] if repo else [])) + '.'
    elif repo:
        why = f'Has {repo.rsplit("/", 1)[-1]} checked out.'
    elif any(need_unknown(caps, k) for k in needs):
        why = 'This computer hasn’t reported all its tools yet.'
    elif needs:
        why = f'No online computer has {and_join([NEED_NAME[k] for k in needs])}, so this is a fallback.'
    elif busy_decided:
        chats = 'no busy chats' if b == 0 else f'{b} busy chat{"s" if b != 1 else ""}'
        why = f'Most room right now ({chats}, {mem:g} GB free).' if mem else f'Most room right now ({chats}).'
    else:
        why = f'Most free memory right now ({mem:g} GB).' if mem else 'The only computer online.' if len(cands) == 1 else 'Most free memory right now.'
    return name, (repo or folder or ''), why


def parse_pick(text):
    m = re.search(r'\{.*\}', text or '', re.S)
    if not m:
        raise ValueError('no JSON in the answer')
    d = json.loads(m.group(0))
    if not isinstance(d, dict) or not isinstance(d.get('machine'), str):
        raise ValueError('The answer does not name a computer.')
    return d


# What Settings shows for a machine and lets the user switch off: (tool key, name). A switched-off tool is left out of
# what Auto sees, and what Auto sees also carries the user's own lines ("this machine can also do...").
CAP_TOOLS = (('xcode', 'Xcode'), ('ios_sim', 'iOS Simulator'), ('android_sdk', 'Android SDK'), ('emulator', 'Android emulator'),
             ('cuda', 'CUDA'), ('docker', 'Docker'), ('msvc', 'Visual Studio'), ('dotnet', '.NET'), ('java', 'Java'),
             ('rust', 'Rust'), ('go', 'Go'), ('node', 'Node'), ('python', 'Python'), ('tailscale', 'Tailscale'))
CAP_KEYS = {k for k, _ in CAP_TOOLS}
CAP_TIED = {'xcode': {'iphone': 'none', 'ios_sim': False}, 'android_sdk': {'adb_devices': None, 'emulator': False}}
EXTRA_MAX, EXTRA_CHARS = 8, 120


def cap_setting(v):
    """One machine's entry in caps.json: true (on, as detected) or {"on", "off": [tool keys], "extra": [lines]}."""
    if v is True:
        return {'on': True, 'off': [], 'extra': []}
    if not isinstance(v, dict):
        return {'on': False, 'off': [], 'extra': []}
    off = [k for k in v.get('off') or [] if isinstance(k, str) and k in CAP_KEYS] if isinstance(v.get('off'), list) else []
    extra = [str(x).strip()[:EXTRA_CHARS] for x in v.get('extra') or [] if str(x).strip()] if isinstance(v.get('extra'), list) else []
    return {'on': v.get('on') is True, 'off': sorted(set(off)), 'extra': extra[:EXTRA_MAX]}


def apply_setting(caps, st):
    """What Auto sees of a machine: its detected caps without the tools switched off, plus the user's own lines."""
    if not isinstance(caps, dict):
        return caps
    out = dict(caps, tools=dict(caps.get('tools') or {}))
    for k in st.get('off') or []:
        if k in out['tools'] or k in ('xcode', 'android_sdk', 'cuda'):
            out['tools'][k] = False if isinstance(out['tools'].get(k), bool) else None
        out['tools'].update(CAP_TIED.get(k, {}))
    if 'cuda' in (st.get('off') or []):
        out['gpu'] = None
    if st.get('extra'):
        out['also'] = list(st['extra'])
    return out


def cap_rows(caps, st):
    """Settings' list for one machine: every tool it was found to have, with its version, and whether Auto uses it."""
    t = (caps or {}).get('tools') or {}
    rows = []
    for k, name in CAP_TOOLS:
        v = t.get(k)
        if v in (None, False, 'none', 0, ''):
            continue
        detail = None if isinstance(v, bool) else str(v)
        if k == 'cuda' and caps.get('gpu'):
            detail = f'{v} on the {gpu_short(caps["gpu"])}'
        rows.append({'key': k, 'name': name, 'detail': detail, 'on': k not in (st.get('off') or [])})
    return rows


def extras_hit(extras, prompt):
    """The user's lines for a machine that the task matches: a word of 4 letters or more from the line, as a word."""
    low, hits = (prompt or '').lower(), []
    for line in extras or []:
        words = [w for w in re.findall(r'[a-z0-9][a-z0-9+#.-]{3,}', line.lower()) if w not in STOP_WORDS]
        if any(re.search(r'(?<![\w-])' + re.escape(w) + r'(?![\w-])', low) for w in words):
            hits.append(line)
    return hits


STOP_WORDS = {'this', 'that', 'with', 'from', 'have', 'machine', 'computer', 'also', 'can', 'does', 'into', 'runs', 'work'}


class Auto:
    def __init__(self, app, cfg_file, http_error):
        self.app, self.cfg_file, self.HttpError = app, Path(cfg_file), http_error
        self.file = app.state_dir / 'caps.json'
        self.lock = threading.Lock()
        self.cfg_lock = threading.Lock()  # caps.json: read, change and save as one step
        self.data, self.mem = {}, durable.Memory(self.file, self._take)  # name -> {'at', 'caps', 'error'}
        self.mem.open()
        self.busy, self._cfg = set(), (None, {})
        self._picks = {}  # start_id -> {'at': t, 'sig': (...), 'pick': dict}

    PICK_KEEP = 600  # seconds a queued start keeps its first Auto pick across retries (#512)

    def _take(self, d, status):
        self.data = {k: v for k, v in (d or {}).items() if isinstance(v, dict)}

    def settings(self):
        """{name: {'on', 'off', 'extra'}} from caps.json. Read again when the file changes."""
        try:
            st = self.cfg_file.stat()
            mt = (st.st_mtime_ns, st.st_size, st.st_dev, st.st_ino)
        except OSError:
            return {}
        if self._cfg[0] != mt:
            d = jload(self.cfg_file, {})
            if durable.shut(self.cfg_file):
                return {}
            self._cfg = (mt, {k: cap_setting(v) for k, v in (d.items() if isinstance(d, dict) else ())})
        return self._cfg[1]

    def enabled(self):
        """{name: True} for the machines the user lets share what they can do."""
        return {k: True for k, v in self.settings().items() if v['on']}

    def set_setting(self, name, body):
        """Settings: Auto on or off for a machine, tools it should not count on, and lines of its own."""
        if 'off' in body and not isinstance(body['off'], list) or 'extra' in body and not isinstance(body['extra'], list):
            raise self.HttpError(400, 'off and extra are lists')
        with self.cfg_lock:  # two devices at once: each change lands on top of the other, none is lost
            d = jload(self.cfg_file, {})
            d = d if isinstance(d, dict) else {}
            cur = cap_setting(d.get(name))
            st = cap_setting({'on': body.get('on', cur['on']) is True, 'off': body.get('off', cur['off']), 'extra': body.get('extra', cur['extra'])})
            d[name] = True if st['on'] and not st['off'] and not st['extra'] else st
            jsave(self.cfg_file, d)
            self._cfg = (None, {})
        return st

    def detected(self, name):
        with self.lock:
            c = (self.data.get(name) or {}).get('caps')
        return c if isinstance(c, dict) else None

    def caps(self, name, settings=None):
        st = (self.settings() if settings is None else settings).get(name)
        if not st or not st['on']:
            return None
        return apply_setting(self.detected(name), st)

    def view(self, name, fetch=False, settings=None):
        """Settings' Capabilities for one machine: Auto on or off, what was found (each with a switch), the user's lines."""
        if fetch:
            self.fetch(name, timeout=20)
        st = (self.settings() if settings is None else settings).get(name) or cap_setting(None)
        c = self.detected(name)
        with self.lock:
            rec = self.data.get(name) or {}
            if not self.mem.open():
                rec = dict(rec, error=f'{self.file.name} on this home computer can\'t be read right now. Try again in a moment.')
        return {'ok': True, 'on': st['on'], 'extra': st['extra'], 'off': st['off'], 'tools': cap_rows(c, st) if c else None,
                'measured': rec.get('at'), 'error': rec.get('error') if not c else None, 'can': can_line(apply_setting(c, st)) if c else None}

    def all(self):
        settings = self.settings()
        return {n: self.caps(n, settings) for n in self.app.fleet.machines}

    def fetch(self, name, timeout=20):
        try:
            c = self.app._call(name, {'verb': 'caps'}, timeout=timeout)['caps']
            rec = {'at': self.app.clock(), 'caps': c, 'error': None}
        except Exception as e:
            with self.lock:
                rec = dict(self.data.get(name) or {}, at=self.app.clock() - CAPS_EVERY + CAPS_RETRY, error=str(e)[:200])
        with self.lock:
            self.busy.discard(name)
            if not self.mem.open():
                return rec.get('caps')  # dropped: the computer is asked again after the next poll
            self.data[name] = rec
            try:
                self.mem.save(self.data)
            except OSError:
                log('could not save caps')
        return rec.get('caps')

    def refresh(self, machines, force=False, wait=None):
        """Ask the machines whose caps are old (or all of them, force) again; wait up to `wait` seconds for them."""
        on, now, ts = self.enabled(), self.app.clock(), []
        for m in machines:
            n = m['name']
            if not on.get(n) or not m.get('online'):
                continue
            with self.lock:
                if not self.mem.open():
                    break
                age = now - ((self.data.get(n) or {}).get('at') or 0)
                if n in self.busy or (not force and age < CAPS_EVERY):
                    continue
                self.busy.add(n)
            try:
                t = threading.Thread(target=self.fetch, args=(n,), daemon=True)
                t.start()
            except RuntimeError:
                with self.lock:
                    self.busy.discard(n)
                raise
            ts.append(t)
        end = time.time() + (wait or 0)
        for t in ts if wait else ():
            t.join(max(0, end - time.time()))

    def decorate(self, snap):
        settings = self.settings()
        for m in snap['machines']:
            c = self.caps(m['name'], settings)
            m['caps'], m['can'] = c, can_line(c)
            m['chrome'] = self.chrome(m['name'])
            m['chrome_pref'] = False  # no machine is everyone's Chrome machine: each chat picks its own (chrome_machine)
            cu = (self.detected(m['name']) or {}).get('computer_use')  # what the machine is, whatever Auto may use
            m['computer_use'] = dict({'supported': bool(cu.get('supported'))},
                                     **{k: cu.get(k) if isinstance(cu.get(k), str) else None for k in ('why', 'note', 'via')}) \
                if isinstance(cu, dict) else None  # None: its agent predates computer use

    def chrome(self, name):
        """Claude in Chrome on a machine: {'installed', 'connector', 'connected'}, or None before its agent says.
        Only whether Chrome and the extension's connector are there: never its profiles, cookies or logins."""
        with self.lock:
            c = ((self.data.get(name) or {}).get('caps') or {}).get('chrome')
        return {k: bool(c.get(k)) for k in ('installed', 'connector', 'connected')} if isinstance(c, dict) else None

    def chrome_pick(self, names=None, want=None):
        """(machine, why) for a session that uses Chrome: the Chrome machine picked for this chat when it is online,
        else the only online machine with the Chrome connector. None when that does not settle it."""
        snap = self.app.fleet.snapshot()
        online = [m['name'] for m in snap['machines'] if m.get('online') and (names is None or m['name'] in names)]
        if want in online:
            return want, f'{self.app._label(want)} is this chat\'s Chrome computer.'
        have = [n for n in online if (self.chrome(n) or {}).get('connector')]
        if len(have) == 1:
            return have[0], f'{self.app._label(have[0])} is the only computer online with Claude in Chrome.'
        return None

    def _agent_ok(self, m, agent='claude', account=None):
        """Whether online machine `m` has `agent` installed, enabled and signed in (and `account` when named)."""
        agent = (agent or 'claude').strip().lower()
        if not fleet_mod.allows_start(m, agent):
            return False
        need_of = self.app._account_need
        if agent == 'claude':
            setup = (m.get('agent_setup') or {}).get('claude') or {}
            if setup.get('here') is False:
                return False
            rows = [a for a in (m.get('accounts') or []) if (a.get('agent') or 'claude') == 'claude']
            # Not knowing yet whether somebody is signed in doesn't rule a computer out. Knowing they aren't does.
            row = next((a for a in rows if a.get('id') == (account or ACCOUNT_DEFAULT)), None)
            if row:
                return need_of(row) is None
            if account not in (None, '', ACCOUNT_DEFAULT):
                return 'accounts' not in m and setup.get('signed_in') is not False
            if rows:
                return any(need_of(a) is None for a in rows)
            return setup.get('signed_in') is not False
        if agent == 'codex':
            feats = m.get('features') or []
            if 'codex' not in feats:
                return False
            if m.get('os') == 'windows' and 'codex_windows' not in feats:
                return False
            setup = (m.get('agent_setup') or {}).get('codex') or {}
            if setup.get('here') is False:
                return False
            rows = [a for a in (m.get('accounts') or []) if (a.get('agent') or 'claude') == 'codex']
            if account:
                row = next((a for a in rows if a.get('id') == account), None)
                return need_of(row) is None if row else 'accounts' not in m and setup.get('signed_in') is not False
            if rows:
                return any(need_of(a) is None for a in rows)
            return setup.get('signed_in') is not False
        if agent in fleet_mod.ACP:
            if not self.app.prefs().get(agent):
                return False
            if agent not in (m.get('features') or []):
                return False
            info = m.get(agent)
            return not isinstance(info, dict) or (info.get('state') not in ('missing', 'signed_out', 'old')
                                                  and info.get('signed_in') is not False)
        return False

    def candidates(self, account=None, agent=None):
        """Online machines that share what they can do and can run `agent` (installed and signed in); with an account
        named, only those that have it ready (Auto picks a machine, never an account)."""
        snap = self.app.fleet.snapshot()
        ag = (agent or 'claude').strip().lower()
        settings = self.settings()
        out = [(m['name'], m.get('label') or m['name'], self.caps(m['name'], settings) or apply_setting({}, settings[m['name']]))
               for m in snap['machines'] if m.get('online') and settings.get(m['name'], {}).get('on')
               and self._agent_ok(m, ag, account)]
        return out, snap

    def _cands(self, account, agent=None):
        ag = (agent or 'claude').strip().lower()
        if account in (None, '') and ag == 'claude':
            return self.candidates()
        return self.candidates(account, agent=ag)

    def unavailable(self, snap, agent, account, allowed, prompt=""):
        enabled = self.enabled()
        eligible = [m for m in snap['machines'] if enabled.get(m['name'])
                    and (allowed is None or m['name'] in allowed)]
        _, required = route_tools([], prompt)
        away = [m for m in eligible if m.get('online') is False and self.caps(m['name'])
                and all(has_need(self.caps(m['name']), k) for k in required)
                and self._agent_ok(m, agent, account)]
        if away:
            labels = ', '.join(m.get('label') or m['name'] for m in away)
            return self.HttpError(400, f'Offline: {labels}. Wait for a connection and try again.',
                                  {'offline': [m['name'] for m in away]})
        if any(m.get('online') is None for m in eligible):
            return self.HttpError(400, 'Still checking which computers are available.')
        if agent == 'claude' and any(m.get('online') for m in eligible):
            return self.HttpError(400, 'No available computer has this agent and account ready. Check sign-in and Auto settings.')
        return self.HttpError(400, self.none_reason(agent))

    def start_unavailable(self, body, agent='claude'):
        """Use the preview's offline hint when a start is refused before routing."""
        folder = str(body.get('folder') or '').strip().strip('/\\')
        pinned = self.app.feat.projects.auto_copy(folder) if folder else None
        error = self.unavailable(self.app.fleet.snapshot(), agent, body.get('account'),
                                 {pinned[0]} if pinned else None, str(body.get('prompt') or '')[:8000])
        # Keep the short all-offline message for fleets, with the eligible IDs for clients.
        if len(error.extra.get('offline', [])) > 1:
            return self.HttpError(400, self.none_reason(agent), error.extra)
        return error

    def none_reason(self, agent=None):
        if not self.enabled():
            return 'Auto is off: no computer shares what it can do yet.'
        ag = (agent or 'claude').strip().lower()
        if ag != 'claude':
            word = {'codex': 'Codex', **{k: a['name'] for k, a in fleet_mod.ACP.items()}}.get(ag, ag)
            if ag in fleet_mod.ACP and not self.app.prefs().get(ag):
                return f'{word} is turned off in Switchboard.'
            return f'No online computer Auto can use has {word} ready right now.'
        return 'No computer Auto can use is online right now.'

    def route(self, prompt, folder='', rules_only=False, chrome=False, chrome_machine=None, account=None, agent=None, codex=False, only=None):
        """{'machine', 'label', 'folder', 'create', 'why', 'by'}: Claude's pick when the user turned that on
        (ai_auto_machine), else the rules'; the rules' also when Claude cannot. "ai": False says Claude picks are off. A
        session with Chrome goes to its own Chrome machine (chrome_machine), or the only one that has it.
        `only`: optional collection of machine names allowed (e.g. those with a free place for a waiting task, #872)."""
        prompt, folder = str(prompt or '')[:8000], str(folder or '').strip().strip('/\\')
        allowed = set(only) if only is not None else None
        projects = getattr(getattr(self.app, 'feat', None), 'projects', None)
        pinned = projects.auto_copy(folder) if projects and folder else None
        if pinned:
            machine, folder = pinned
            if not self.enabled().get(machine) or (allowed is not None and machine not in allowed):
                raise self.HttpError(400, 'The project computer is unavailable for Auto. Check Settings > Projects.')
            if chrome and chrome_machine and chrome_machine != machine:
                raise self.HttpError(400, 'The Chrome computer differs from the project computer. Pick one explicitly.')
            allowed, rules_only = {machine}, True
        ag = 'codex' if codex else (agent or 'claude').strip().lower()
        if ag != 'claude':
            # Never send another provider’s prompt to Claude for a routing decision.
            rules_only = True
        if ag not in ('claude', 'codex', *fleet_mod.ACP):
            raise self.HttpError(400, fleet_mod.AGENTS_ARE)
        cands, snap = self._cands(account, ag)
        if allowed is not None:
            cands = [x for x in cands if x[0] in allowed]
        fresh = False
        if not cands and not rules_only and any(m.get('online') and self.enabled().get(m['name']) and (allowed is None or m['name'] in allowed) for m in snap['machines']):
            # a first start: machines are online but none has said what it can do yet, so ask before saying none can
            self.refresh([m for m in snap['machines'] if self.enabled().get(m['name']) and (allowed is None or m['name'] in allowed)], force=True, wait=CAPS_FRESH_S)
            cands, snap, fresh = *self._cands(account, ag), True
            if allowed is not None:
                cands = [x for x in cands if x[0] in allowed]
        if not cands:
            raise self.unavailable(snap, ag, account, allowed, prompt)
        chrome_choice = None
        if chrome and ag == 'claude' and not pinned:
            chrome_choice = self.chrome_pick([n for n, _, _ in route_tools(cands, prompt)[0]], want=chrome_machine)
        if not rules_only and not fresh and not chrome_choice:
            self.refresh([m for m in snap['machines'] if self.enabled().get(m['name']) and (allowed is None or m['name'] in allowed)], force=True, wait=CAPS_FRESH_S)
            keep = {n for n, _, _ in cands}
            cands, snap = self._cands(account, ag)
            cands = [x for x in cands if x[0] in keep] or ([x for x in cands if x[0] in allowed] if allowed is not None else cands)
            if not cands:
                raise self.unavailable(snap, ag, account, allowed, prompt)
        by = {m['name']: m for m in snap['machines']}
        busy = {n: sum(1 for s in (by.get(n) or {}).get('sessions') or [] if s.get('status') == 'busy' and not s.get('stalled'))
                for n, _, _ in cands}
        askers = cands
        cands, required = route_tools(cands, prompt)
        if not cands:
            capable = {m['name'] for m in snap['machines'] if not m.get('online')
                       and (allowed is None or m['name'] in allowed)
                       and all(has_need(self.caps(m['name']), k) for k in required)}
            if capable and any(self.enabled().get(n) and self._agent_ok(by[n], ag, account) for n in capable):
                raise self.unavailable(snap, ag, account, capable)
            raise self.HttpError(400, 'No available computer has ' + and_join([NEED_NAME[k] for k in required]) + '.')
        tool_eligible = {n for n, _, _ in cands}
        if chrome and ag == 'claude' and not pinned:
            if not chrome_choice and not fresh and not rules_only:
                chrome_choice = self.chrome_pick([n for n, _, _ in cands], want=chrome_machine)
            if chrome_choice:
                rules_only = True
            else:
                connected = [x for x in cands if (self.chrome(x[0]) or {}).get('connector')]
                cands = connected or cands
        recent, copies = {}, {}
        if projects and folder and not chrome_choice:
            table = projects.table()
            for machine, _, caps in cands:
                path = repo_match(caps.get('repos'), folder) or folder
                row = table.get((machine, projects._fold(machine, path)))
                if row and not row[1].get('unread'):
                    if row[1].get('git'):
                        copies[machine] = (row[0], path)
                    at = row[1].get('chat_at')
                    if isinstance(at, (int, float)) and at > 0:
                        recent[machine] = at
        changed = None
        if (len(copies) == len(cands) > 1 and len({p for p, _ in copies.values()}) == 1
                and all('workspace_snap' in (by[n].get('features') or []) for n in copies)):
            statuses = projects_mod.inspect_copies(self.app, [(n, path) for n, (_, path) in copies.items()], timeout=3)
            changed = changed_copy([dict(row, machine=n) for (n, _), row in statuses.items()])
        confirmed = [c for c in cands if all(has_need(c[2], k) for k in required)]
        name, rfolder, why = rules_pick(confirmed or cands, prompt, folder, busy=busy, recent=recent)
        if changed:
            name, rfolder = changed, copies[changed][1]
            why = 'Only this copy has local edits on the same Git revision.'
            rules_only = True
        pick = {'machine': name, 'folder': rfolder, 'why': why, 'by': 'rules'}
        if chrome_choice:
            pick.update(machine=chrome_choice[0], why=chrome_choice[1], by='chrome', folder='')
        ai = self.ai_on()
        if not rules_only and not ai:  # Claude picks are opt-in (Settings): the rules pick, and the app says why
            pick['ai'] = False
        if not rules_only and ai:
            t0 = time.time()
            try:
                pick = self.ask_claude(cands, snap, prompt, folder, askers)
                pick['ms'] = round((time.time() - t0) * 1000)
            except Exception as e:
                log(f'auto: Claude did not pick ({e}); the rules did')
                pick['fallback'] = str(e)[:200]
        caps = dict((n, c) for n, _, c in cands)[pick['machine']]
        given = folder and repo_match(caps.get('repos'), folder)
        if folder:
            pick['folder'], pick['create'] = (given, False) if given else (folder, not chrome_choice or caps.get('repos') is not None)
        else:
            pick['folder'] = repo_match(caps.get('repos'), pick.get('folder')) or ''
            pick['create'] = False
        if changed:
            pick.update(folder=copies[changed][1], create=False)
        if pinned:
            pick.update(folder=folder, create=False, why='You picked this folder in Settings > Projects.')
        eligible = {n for n, _, _ in cands}
        alternatives = [{'machine': n, 'label': label, 'why': (
            'Missing ' + and_join([NEED_NAME[k] for k in sorted(set(required).union(
                k for k, rx in NEED_RE if rx.search(prompt))) if not has_need(c, k) and not need_unknown(c, k)]) + '.'
            if n not in tool_eligible else 'Chrome is on another computer.' if n not in eligible else ('Another option. ' + (f"{busy[n]} active chat" + ('s.' if busy[n] != 1 else '.') if busy[n] else 'No active chats.')))}
            for n, label, c in askers if n != pick['machine']]
        considered = {n for n, _, _ in askers}
        enabled = self.enabled()
        for n, machine in by.items():
            if n in considered:
                continue
            why = ('Auto is off here.' if not enabled.get(n) else
                   'Outside the project rule.' if pinned and n != pinned[0] else
                   'Not available for this task.' if allowed is not None and n not in allowed else
                   'Offline.' if machine.get('online') is False else
                   'Still checking the connection.' if machine.get('online') is None else
                   'Agent or account unavailable.' if not self._agent_ok(machine, ag, account) else
                   'No current setup report for this task.')
            alternatives.append({'machine': n, 'label': machine.get('label') or n, 'why': why})
        return dict(pick, ok=True, label=self.app._label(pick['machine']), alternatives=alternatives)

    def ai_on(self):
        """Whether the user turned on Claude picks for Auto (the ai_auto_machine setting, options.py)."""
        try:
            return self.app.options().get('ai_auto_machine') is True
        except Exception:
            return False

    def askers(self, cands, snap):
        """Who can run Claude for the pick: a PC runs it over SSH; a Mac only through its launcher."""
        by = {m['name']: m for m in snap['machines']}
        win = [n for n, _, c in cands if c.get('os') != 'mac']
        mac = [n for n, _, c in cands if c.get('os') == 'mac' and ((by.get(n) or {}).get('launcher') or {}).get('alive')]
        return win + mac

    def ask_claude(self, cands, snap, prompt, folder, available=None):
        askers = self.askers(available or cands, snap)
        if not askers:
            raise RuntimeError('no computer can ask Claude right now')
        by = {m['name']: m for m in snap['machines']}
        rows = []
        for n, label, c in cands:
            t = {k: v for k, v in (c.get('tools') or {}).items() if v not in (None, False, 'none', 0)}
            busy = sum(1 for s in (by.get(n) or {}).get('sessions') or [] if s.get('status') == 'busy' and not s.get('stalled'))
            rows.append({'name': n, 'label': label, 'os': c.get('os'), 'cpu': c.get('cpu'), 'ram_gb': c.get('ram_gb'),
                         'ram_free_gb': c.get('ram_free_gb'), 'gpu': c.get('gpu'), 'tools': t, 'running_chats': busy,
                         'repos': (c.get('repos') or [])[:40], 'also': c.get('also') or []})
        text = (f'Machines:\n{json.dumps(rows, separators=(",", ":"))}\n\n'
                f'Folder the user chose: {folder or "none"}\n\nTask:\n{prompt[:4000] or "(no message yet: an idle session)"}')
        last, end = None, time.time() + ASK_TIMEOUT
        for asker in askers[:2]:
            if end - time.time() < 1:
                last = last or TimeoutError('Claude took too long')
                break
            try:
                r = self.app._call(asker, {'verb': 'ask', 'prompt': text, 'system': ASK_SYSTEM}, timeout=end - time.time())
                d = parse_pick(r.get('text'))
                names = {n for n, _, _ in cands}
                if d['machine'] not in names:  # a label instead of the name, or something made up
                    d['machine'] = next((n for n, l, _ in cands if l.lower() == d['machine'].lower()), None)
                    if not d['machine']:
                        raise ValueError('it picked a computer that is not in the list')
                return {'machine': d['machine'], 'folder': str(d.get('folder') or ''), 'why': clean_why(d.get('why')) or 'Claude picked it.',
                        'by': 'claude', 'asker': asker}
            except Exception as e:
                last = e
        raise RuntimeError(str(last))

    def resolve_job(self, jid, j):
        """A server job sent to "auto": pick the machine, then it runs like any other job."""
        app = self.app
        app._set(jid, step='choosing')
        plan = j['plan']
        req, auto = dict(plan['req']), plan.get('auto') or {}
        agent = (auto.get('agent') or req.get('agent') or 'claude').strip().lower()
        did = auto.get('dispatch')
        acct = req.get('account') if req.get('account') not in (None, '', ACCOUNT_DEFAULT) else None
        if did:
            # A waiting auto dispatch task (#872): pick only among computers with a free place right now,
            # and verify the chosen computer still has a free place under dispatch.placing before committing it.
            dispatch, later = app.feat.dispatch, app.feat.later
            with dispatch.placing:
                places = later.places()
                from_chat = (places.recs.get(did) or {}).get('from') if places else None
                cands_raw = [x[0] if isinstance(x, (tuple, list)) else x for x in self._cands(acct, agent)[0]]
                free, _ = places.free_machines(from_chat, cands_raw, but=did) if places else ([], 'waiting')
            if not free:
                raise self.HttpError(502, 'No computer Auto can use has a free place right now.')
            pick = self.route(auto.get('task') or req.get('prompt') or '', auto.get('folder') or '',
                              chrome=req.get('chrome') is True, chrome_machine=plan.get('chrome_machine'), agent=agent,
                              only=free, **({'account': acct} if acct else {}))
            with dispatch.placing:
                places = later.places()
                from_chat = (places.recs.get(did) or {}).get('from') if places else None
                if places is None or places.over(from_chat, pick['machine'], but=did) is not None:
                    cands_raw = [x[0] if isinstance(x, (tuple, list)) else x for x in self._cands(acct, agent)[0]]
                    free2, _ = places.free_machines(from_chat, cands_raw, but=did) if places else ([], 'waiting')
                    if not free2:
                        raise self.HttpError(502, 'No computer Auto can use has a free place right now.')
                    pick = self.route(auto.get('task') or req.get('prompt') or '', auto.get('folder') or '',
                                      rules_only=True, chrome=req.get('chrome') is True,
                                      chrome_machine=plan.get('chrome_machine'), agent=agent,
                                      only=free2, **({'account': acct} if acct else {}))
                # Record the concrete computer on both the dispatch record and the queue item before launching,
                # so the per-computer limit counts it immediately and a restart never starts it twice.
                there = app.fleet.state.get(pick['machine']) or {}
                fm = auto.get('fm')
                if fm:
                    a = re.sub(r'[^A-Za-z0-9 ]', '', app._label(fm))[:20].strip() or 'another computer'
                    tail = f' (for {a})'
                    can = 'any_name' in (there.get('features') or [])
                    req['name'] = quick_topic(auto.get('task') or req.get('prompt') or '', 64 - len(tail), can) + tail
                if auto.get('named_default') and not acct and (fleet_mod.ACCOUNTS_FEATURE in (there.get('features') or []) or not there.get('updated')):
                    req['account'] = ACCOUNT_DEFAULT
                with dispatch.lock:
                    rec = dispatch.d.get(did)
                    if rec is not None:
                        rec.update(machine=pick['machine'], folder=pick['folder'], name=req.get('name') or rec.get('name'),
                                   why=pick['why'], by=pick['by'])
                        dispatch._save()
                later.assign_machine(jid, pick['machine'])
        else:
            prompt = req.get('prompt') or auto.get('task') or ''
            folder = auto.get('folder') or ''
            chrome = req.get('chrome') is True
            chrome_machine = plan.get('chrome_machine')
            account = req.get('account') or None
            key = j.get('start_id')
            sig = (prompt, folder, agent, account, chrome, chrome_machine)
            now = app.clock()
            pick = None
            if key:
                with self.lock:
                    self._picks = {k: v for k, v in self._picks.items() if now - v['at'] < self.PICK_KEEP}
                    hit = self._picks.get(key)
                    if hit and hit['sig'] == sig:
                        pick = dict(hit['pick'])
                if pick:
                    cands, _ = self._cands(account, agent=agent)
                    names = {c[0] if isinstance(c, tuple) else c for c in cands}
                    if pick['machine'] not in names and not (chrome and app.fleet.state.get(pick['machine'], {}).get('online')):
                        pick = None
            if pick is None:
                pick = self.route(prompt, folder, chrome=chrome, chrome_machine=chrome_machine, agent=agent,
                                  **({'account': account} if account else {}))
                if key:
                    with self.lock:
                        self._picks[key] = {'at': now, 'sig': sig, 'pick': dict(pick)}
        if agent == 'codex':
            if 'codex' not in (app.fleet.state.get(pick['machine'], {}).get('features') or []):
                raise self.HttpError(409, f'Update Switchboard on {pick["label"]} to start Codex chats there.')
        elif agent in fleet_mod.ACP:
            app._acp_starts(pick['machine'], agent)
            if auto.get('model') or auto.get('effort'):
                req.update(app._acp_pick(pick['machine'], agent, auto.get('model'), auto.get('effort')))
        else:
            if req.get('flags') and 'flags' not in (app.fleet.state.get(pick['machine'], {}).get('features') or []):
                raise self.HttpError(400, f'{pick["label"]} needs the Switchboard update before it can take these flags.')
            if req.get('flags'):  # "Asks first" by the name the picked machine's Claude Code takes
                req['flags'] = flags_mod.fit_perm(req['flags'], app.ask_mode(pick['machine']))
        req['folder'] = pick['folder']
        plan = dict(plan, req=req, mkdir=pick['folder'] if pick['create'] else None)
        picked = f'Auto picked {pick["label"]}. {pick["why"]}'
        app._set(jid, machine=pick['machine'], plan=plan, picked=picked, note=picked, by=pick['by'], step='sent')
        return dict(j, machine=pick['machine'], plan=plan)


# ---------------------------------------------------------------- v2: dispatch (one session asks another machine for work)
DISPATCH_KEEP, DISPATCH_MAX = 7 * 86400, 300  # tasks that are over: how long after their end, and how many. Others stay
SUB_KEEP = 30 * 86400  # a chat's own sub-chats are written to for longer
CODEX_TURN = 3600      # an open Codex turn that wrote nothing for this long is over (agent/sb.py CODEX_TURN_S). Others: fleet.CHILD_WORK
CUT_NOTE = 'It was stopped before it finished. The report is the last thing it wrote.'
CUT_OLD_NOTE = "It was stopped before it answered the last message. The report is from before that message, so it isn't an answer to it."
OLD_REPORT_S = 900     # a message is taken this long after it was sent, or the last report is what there is
DISPATCH_NOTE = 'You were sent this by a Claude Code session on {a}. Do the work here, then ' + subchats_mod.REPORT
TASK_MAX = 18_000
QUESTION_MAX = 2000
HEAD_ASKS_RE = re.compile(r'\W*what(.s| is) (left|next)[*_]*:[*_]*\s*\w', re.I)  # ... with the question right after it
REPORT_HEAD_RE = re.compile(r'\s*#|\W*(what (i did|(has )?changed)|what(.s| is) (left|next))\b', re.I)  # a heading of the report, not a question
NO_CHAT = 'session not found'  # how a helper says it has no chat with that id (find_session)
ENDED = ('done', 'failed', 'stopped')  # a task that is over; 'asked' is not
UNSEEN_S = 120      # a launch nobody could check failed when its computer answered this long without its chat
UNSEEN_STEP = 30    # what one answer adds to that at most: time between two answers may have been time away
SHOW_LIST_S = 120  # a launched chat shows up in its machine's list within a poll or two
ORIGINS_KEEP = 3000   # chats remembered as sent by a chat (far past the week a task's report is kept)
SENT_STOP_AFTER = 120  # a finished task's process is stopped this long after its report was kept
ASK_GRACE = 300       # a question nobody read goes to the person once the chat that sent the task sat idle this long
ASK_KEYS = ('asked', 'asked_at', 'asked_read_at', 'question', 'passed_on', 'seen_use', 'blocked')  # what a task keeps of its question
BLOCKED_NEEDS = 'It stopped, and it may need something. Its last message says more.'
ARRIVE_WAIT = 60  # how long a repeat waits for the same task's first request
LOST = 'Switchboard lost track of the launch, so it may have started. Ask the user before you send the task again.'
DISPATCH_RE = re.compile(r'd-[0-9a-f]{12}')
UNREAD_WAIT, UNREAD_MAX = 15, 300  # seconds until a report that couldn't be read is asked for again: the first wait, the longest
UNREAD_ERRORS = 5     # errors in a row a machine may answer with before the task fails
SENT_PER_PASS = 12    # tasks followed after one poll, so a long list never holds the next pass up
# Links a chat's origin follows: the same chat going on under a new id. Not "same topic", which is a guess.
ORIGIN_LINKS = ('fresh', 'resumed', 'continued', 'compacted', 'handoff', 'handover')
FOR_TAG_RE = re.compile(r'\(for ([A-Za-z0-9 ]{1,20})\)\s*$')


def closing_question(text):
    """The question a reply ends with, in plain words, or None. It is the last paragraph when that ends with a
    question mark; choices listed under the question belong to it."""
    lines = [l.rstrip() for l in str(text or '').rstrip().splitlines()]
    asks = lambda l: l.rstrip(' *_`"\')]\u201d\u2019').endswith(('?', '\uff1f'))
    n = len(lines)
    while n and (not lines[n - 1].strip() or (re.match(r'\s*([-*\u2022]|\(?\w{1,2}[.)])\s', lines[n - 1]) and not asks(lines[n - 1]))):
        n -= 1  # the choices, back to the line that asks
    if not n or not asks(lines[n - 1]) or (n < len(lines) and REPORT_HEAD_RE.match(lines[n - 1]) and not HEAD_ASKS_RE.match(lines[n - 1])):
        return None
    first = n - 1
    while first and lines[first - 1].strip():
        first -= 1
    return '\n'.join(lines[first:]).strip()[-QUESTION_MAX:]


def prompt_question(row):
    """What a chat stopped at a prompt waits for: ('question' or 'permission', the words)."""
    ask = row.get('ask') if isinstance(row.get('ask'), dict) else {}
    text = lambda *xs: next((x.strip() for x in xs if isinstance(x, str) and x.strip()), '')[:QUESTION_MAX]
    if ask.get('source') != 'question_tool':
        return 'permission', text(ask.get('summary'), row.get('needs'))
    parts = []
    for q in ask.get('questions') if isinstance(ask.get('questions'), list) else []:
        if isinstance(q, dict) and isinstance(q.get('q'), str):
            parts += [q['q']] + [f'- {o}' for o in q.get('options') or [] if isinstance(o, str)]
    return 'question', text('\n'.join(parts), ask.get('summary'), row.get('needs'))


def quick_topic(task, room, any_name=True):
    """A name for a sent task, from its first words. any_name: the computer takes names in any language."""
    first = next((l for l in str(task or '').splitlines() if l.strip()), '')
    first = re.sub(r'["“”*`()]', ' ', first) if any_name else re.sub(r"[^A-Za-z0-9 ._,:'+#-]", ' ', first)
    out = chatnames.name_clean(' '.join(first.split()[:8]), room).rstrip(' .,:-') or 'Task'
    return out[0].upper() + out[1:]


class Dispatch:
    LINKS, topic = ORIGIN_LINKS, staticmethod(quick_topic)
    # what a task's record keeps of one turn of its chat: a message to it starts over (subchats.tell)
    PER_TURN = ASK_KEYS + ('report', 'report_end', 'note', 'unread', 'blind', 'error', 'failed_at', 'unsure', 'done_at', 'read_at', 'stopped', 'stop_after', 'stop_tries',
                           'answered', 'without', 'launched', 'old', 'before', 'unsent', 'undelivered', 'stop')

    def __init__(self, app, auto, http_error):
        self.app, self.auto, self.HttpError = app, auto, http_error
        self.file = app.state_dir / 'dispatch.json'
        self.origins_file = app.state_dir / 'origins.json'
        self.lock = threading.Lock()
        self.placing = threading.Lock()  # from counting who works to writing down who starts. Taken before any other, and never while a computer is called
        self.d, self.mem = {}, durable.Memory(self.file, self._take)
        self.polled = {}
        self.threads, self.reaper, self.stars, self.later = None, None, None, None  # Features hands them over: origins follow threads, stops respect Keep and stars
        self.sent = senttasks.Sent(app, self, http_error, log)  # listing and stopping them
        self.subs = None  # subchats.SubChats: tasks with `sub` are the sub-chats a chat started
        self.todo = None  # todo.Todo
        self.passing = threading.Lock()
        self.arriving = {}  # {id: Event} of tasks on their way in: not unknown, and not lost for having no job yet
        # {"machine/sid": {'machine', 'sid', 'id', 'at'}}: the chat that sent this one, or {'mine': True, 'at'} once
        # the person took it over. Kept apart from the tasks: those go after a week, a chat's origin does not.
        self.o, self.omem, self._ready = {}, durable.Memory(self.origins_file, self._take_origins), False
        with self.lock:
            self._open()

    def _take(self, d, status):
        self.d = {k: v for k, v in (d or {}).items() if isinstance(v, dict)}

    def _take_origins(self, d, status):
        self.o = {k: v for k, v in (d or {}).items() if isinstance(v, dict)}

    def _open(self):  # caller holds lock
        """Whether the tasks and the origins are what their files hold (durable.Memory). Until both are, neither changes:
        a task that moved on meanwhile is found out by _settle and the pass after a poll, and its origin comes from it."""
        if not self._ready and all([self.mem.open(), self.omem.open()]):
            self._ready = True
            if any([self._origin(did, r) for did, r in list(self.d.items())]):  # tasks with no origin kept yet
                self._save_origins()
        return self._ready

    def _need(self):  # caller holds lock
        if not self._open():
            self.mem.need()
            self.omem.need()

    def ready(self):
        with self.lock:
            return self._open()

    def _held(self):  # caller holds lock
        now = self.app.clock()
        ended = lambda r: max(r.get('done_at') or 0, r.get('created') or 0)
        over = {k: ended(r) for k, r in self.d.items() if r.get('state') in ENDED}  # any other isn't finished, however long ago it was sent
        for k in [k for k, at in over.items() if now - at > (SUB_KEEP if self.d[k].get('sub') else DISPATCH_KEEP)]:
            del self.d[k], over[k]
        for k in sorted(over, key=over.get)[:-DISPATCH_MAX]:
            del self.d[k]
        return self.d

    def _save(self):  # caller holds lock
        try:
            self.mem.save(self._held())
        except OSError:
            log('could not save dispatch.json')

    def start(self, body, launch=None):
        did = body.get('id')  # run_on makes the task's id, so it can ask for the task when no answer came back
        if did is None:
            did = 'd-' + os.urandom(6).hex()
        elif not isinstance(did, str) or not DISPATCH_RE.fullmatch(did):
            raise self.HttpError(400, 'bad id')
        while True:
            with self.lock:
                self._need()
                had, first = dict(self.d.get(did) or {}), self.arriving.get(did)
                if not had and not first:
                    self.arriving[did] = threading.Event()
                    break
            if not first:  # the same request again: its chat is on its way already
                return self._answer(did, had)
            if not first.wait(ARRIVE_WAIT):  # (one that was refused leaves nothing, and this one takes its turn)
                raise self.HttpError(504, 'Switchboard is still sending this task.')
        try:
            return (launch or self._start)(did, body)
        finally:
            with self.lock:
                self.arriving.pop(did).set()

    def _start(self, did, body):
        app = self.app
        src = body.get('from') if isinstance(body.get('from'), dict) else {}
        fm, fsid = src.get('machine'), src.get('sid')
        if not isinstance(fm, str) or fm not in app.fleet.machines:
            raise self.HttpError(400, 'Choose a listed computer for from.machine.')
        if fsid is not None and not (isinstance(fsid, str) and SID_RE.fullmatch(fsid)):
            raise self.HttpError(400, 'bad from.sid')
        if self.subs:
            self.subs.may_send(fm, fsid)
        task, folder, mode = body.get('task'), body.get('folder') or '', body.get('mode') or 'normal'
        if not isinstance(task, str) or not task.strip():
            raise self.HttpError(400, 'The task is empty.')
        if len(task) > TASK_MAX:
            raise self.HttpError(400, f'The task is too long (at most {TASK_MAX} characters).')
        if not isinstance(folder, str) or len(folder) > 300:
            raise self.HttpError(400, 'bad folder')
        if mode not in ('normal', 'max', 'ultracode'):
            raise self.HttpError(400, 'unknown mode')
        acct = body.get('account')  # the sending chat's account unless it named another; never picked by usage
        named_default = acct == ACCOUNT_DEFAULT  # said outright: it wins over a folder tied to another account there
        if acct in (None, '', ACCOUNT_DEFAULT):
            acct = None
        elif not isinstance(acct, str) or acct not in app.fleet.account_ids():
            if isinstance(acct, str) and isinstance(body.get('machine'), str) and body['machine'] in app.fleet.machines:
                app.sure_of(body['machine'], 'that account')
            raise self.HttpError(400, 'No computer has that account.')
        target, pick, defer_auto = body.get('machine', 'auto'), None, False
        when = None
        if target == 'auto':
            when = self.later.parse(body.get('when'), 'auto', acct)
            cands_raw = [x[0] if isinstance(x, (tuple, list)) else x for x in self.auto._cands(acct)[0]]
            if not when and not cands_raw:
                # Let auto.route raise the usual error (e.g. Auto is off or no computer is online).
                self.auto.route(task, folder, **({'account': acct} if acct else {}))
            if when:
                defer_auto = True
            else:
                with self.placing:
                    free = self.later.free_for_auto({'machine': fm, 'sid': fsid}, cands_raw)
                if not free:
                    defer_auto = True
                else:
                    pick = self.auto.route(task, folder, only=free, **({'account': acct} if acct else {}))
                    target, folder = pick['machine'], pick['folder']
        elif not isinstance(target, str) or target not in app.fleet.machines:
            raise self.HttpError(400, 'unknown computer')
        elif acct and acct not in app.fleet.accounts_of(target):
            app.sure_of(target, 'that account')
            raise self.HttpError(400, f'{app._label(target)} does not have that account.')
        a = re.sub(r'[^A-Za-z0-9 ]', '', app._label(fm))[:20].strip() or 'another computer'
        tail = f' (for {a})'
        there = {} if target == 'auto' else (app.fleet.state.get(target) or {})
        can = 'any_name' in (there.get('features') or [])
        name = quick_topic(task, 64 - len(tail), can) + tail
        req = {'verb': 'start', 'folder': folder, 'prompt': f'{task.strip()}\n\n{DISPATCH_NOTE.format(a=app._label(fm))}',
               'mode': mode, 'name': name}
        if mode == 'ultracode':
            req['model'] = 'opus'
        if acct:
            req['account'] = acct
        elif named_default and target != 'auto' and (fleet_mod.ACCOUNTS_FEATURE in (there.get('features') or []) or not there.get('updated')):
            # (also when nothing is known of it yet: left out, the task could run on another account without a word)
            req['account'] = ACCOUNT_DEFAULT
        mkdir = folder if pick and pick.get('create') else None
        auto_meta = {'folder': body.get('folder') or '', 'task': task, 'dispatch': did, 'fm': fm, 'named_default': named_default}
        plan = {'req': req, 'mkdir': mkdir, 'sent': True, **({'auto': auto_meta} if defer_auto else {})}  # sent: no push for its launch
        if when is None and target != 'auto':
            when = self.later.parse(body.get('when'), target, acct)
        rec = {'job': None if (when or defer_auto) else app.new_job(), 'from': {'machine': fm, 'sid': fsid}, 'machine': target, 'task': task[:300],
               'folder': folder, 'name': name, 'created': app.clock(), 'state': 'starting', 'account': acct or ACCOUNT_DEFAULT}
        if when or defer_auto:
            when = when or {'kind': 'on'}
            rec.update(state='queued', later=self.later.new_id())
        if pick:
            rec.update(why=pick['why'], by=pick['by'])
        with self.placing:
            if not when and self.later.must_wait(rec):  # it waits in line, for its computer too if that goes off
                when = {'kind': 'on'}
                if pick:
                    # Picked computer filled up while route() ran: keep it as auto so it picks among free computers when its turn comes (#872).
                    target = 'auto'
                    rec['machine'] = 'auto'
                    rec.pop('why', None)
                    rec.pop('by', None)
                    plan['auto'] = auto_meta
                    plan['mkdir'] = None
                    pick = None
                rec.update(job=None, state='queued', later=self.later.new_id())
            why = self.subs.line_full(rec['from']) if when and self.subs else None
            if why:
                raise self.HttpError(409, why)
            with self.lock:  # before its launch goes out: a server that ends in between still knows the task
                try:
                    with self.mem.change(self._held):
                        self.d[did] = rec
                except durable.Broken as exc:
                    raise self.HttpError(503, "Couldn't save the task. Nothing was sent. Check the task before trying again.") from exc
        try:
            if when:
                self.later.add('start', target, plan, name, when, lid=rec['later'], dispatch=did)
            else:
                app._submit('start', target, plan, name, rec['job'])
        except Exception:
            with self.lock:
                self.d.pop(did, None)
                self._save()
            raise
        if pick and not when:
            picked = f'Auto picked {pick["label"]}. {pick["why"]}'
            app._set(rec['job'], picked=picked, note=picked, by=pick['by'])
        return self._answer(did, rec)

    def _answer(self, did, rec):
        label = 'Auto' if rec['machine'] == 'auto' else self.app._label(rec['machine'])
        out = {'ok': True, 'id': did, 'machine': rec['machine'], 'label': label, 'job': rec['job'],
               'account': rec.get('account') or ACCOUNT_DEFAULT}
        if rec.get('why'):
            out['why'] = rec['why']
        if rec.get('later'):
            note = self._line_note(rec)
            out.update(later=rec['later'], state='queued' if rec['state'] == 'queued' else 'starting', job=None, **({'note': note} if note else {}))
        return out

    def _line_note(self, rec):
        """Why a task waits, for the chat that sent it."""
        note = self.later.waiting(rec['later']) if rec.get('later') else None
        src = rec.get('from') or {}
        if note and note.startswith(subchats_mod.NO_PLACE) and src.get('sid') and self.origin(ck(src['machine'], src['sid'])):
            note += (" You're doing a sent task yourself, and that takes a place too, so don't wait for this one. Finish what you can, and say in "
                     'your report that it is still in line.')
        return note

    def _took(self, rec, j, now):
        """What a finished launch says goes into the task: the chat it started, or why it did not."""
        rec['machine'] = j.get('machine') if isinstance(j.get('machine'), str) else rec['machine']
        unsure = bool(j.get('unclear') or (rec.get('before') and j.get('maybe_sent')) or j.get('error') == LOST)
        if rec.get('before') and j.get('state') in ('done', 'error'):  # a message to a sub-chat, which is there whatever became of it
            was = rec.pop('before')
            rec.update(sid=j.get('sid') if j['state'] == 'done' and j.get('sid') else was.get('sid'), url=j.get('url') or was.get('url'))
            if j['state'] == 'done':
                rec['launched'] = j.get('finished') or now
            elif rec.get('stop') and rec['sid']:  # stopped while it was on its way: that chat is still to be stopped, whether it arrived or not
                rec.update(state='working', launched=now)
            else:
                why = 'Switchboard was interrupted while it sent it.' if j.get('error') == LOST else j.get('error') or 'It gave no reason.'
                text = next((x.get('text') for x in (j.get('plan') or {}).get('said') or () if isinstance(x, dict)), None)
                rec['undelivered'] = {'why': ('It may have arrived. Ask the user before you send it again. ' if unsure else '') + why,
                                      'text': text.partition('\n\n')[2] or text if isinstance(text, str) else None}
                if was.get('state') == 'working':  # it still does what it was told before
                    rec.update(state='working', launched=now, unsent=True, unsure=unsure)
                    return
                rec.update(state='failed', done_at=now, unsure=unsure, unsent=True, error=('The message may not have reached that chat. Ask the user before you '
                           'send it again. ' if unsure else 'The message did not reach that chat. ') + why)
                rec.pop('stop', None)
        elif j.get('state') == 'error':
            rec.update(state='failed', error=j.get('error') or "It didn't start.", done_at=now)
            rec.pop('stop', None)
            if unsure:
                rec['unsure'] = True
        elif j.get('state') == 'done' and j.get('sid'):
            for k in ('note', 'answered', 'without'):
                rec.pop(k, None)
            rec.update(sid=j['sid'], url=j.get('url'), launched=rec.get('launched') or j.get('finished') or now)
        elif j.get('state') == 'done' and isinstance(j.get('bg_id'), str) and j['bg_id']:
            # started, and its computer could not say yet that it runs: "failed" would have it sent again and done twice
            rec.update(bg_id=j['bg_id'], launched=rec.get('launched') or j.get('finished') or now,
                       note=f"Checking that the chat started on {self.app._label(rec['machine'])}.")
        elif j.get('state') == 'done':
            self._unseen(rec, now)

    def _unseen(self, rec, now):
        for k in ('note', 'stop'):
            rec.pop(k, None)
        rec.update(state='failed', done_at=now, unsure=True, error=f"The chat was started on {self.app._label(rec['machine'])}, but it never "
                   "showed up in the list there. It may still have run. Ask the user before you send the task again.")

    def _find(self, rec, now):
        """A launch nobody could check: the chat is the row on its computer with the launch's background id. The task fails
        only once that computer has answered for UNSEEN_S without one; time it was away, or could not say, doesn't count."""
        label = self.app._label(rec['machine'])
        m = next((m for m in self.app.fleet.snapshot()['machines'] if m['name'] == rec['machine']), None) or {}
        rows = [s for part in ('sessions', 'replaced') for s in m.get(part) or ()
                if s.get('bg_id') == rec['bg_id']]
        matches = {s['sid']: s for s in reversed(rows) if isinstance(s.get('sid'), str)
                   and SID_RE.fullmatch(s['sid']) and not s['sid'].endswith('-' + CODEX_STAND_IN)}
        if rows and len(matches) != 1:
            rec.pop('answered', None)
            rec.pop('without', None)
            rec['note'] = ('More than one chat matches this task. Check the chats before sending it again.'
                           if matches else 'Waiting for the chat ID.')
            return
        row = next(iter(matches.values()), None)
        if row:
            for k in ('note', 'answered', 'without'):
                rec.pop(k, None)
            rec.update(sid=row['sid'], url=row.get('url'))
            return
        if not m.get('online') or m.get('agents_ok') is False:
            rec.pop('answered', None)
            rec['note'] = f"{label} isn't answering, so it's not clear yet whether the chat started."
            return
        rec['note'] = f'Checking that the chat started on {label}.'
        at = m.get('as_of') or 0
        if at > rec['launched'] and at != rec.get('answered'):
            rec['without'] = rec.get('without', 0) + min(max(0, at - rec.get('answered', at)), UNSEEN_STEP)
            rec['answered'] = at
            if rec['without'] >= UNSEEN_S:
                self._unseen(rec, now)

    def queued(self, it):
        """The queue moved a task along (later.py): it waits, its launch began, or it never will start."""
        now = self.app.clock()
        with self.lock:
            rec = self.d.get(it['dispatch']) if self._open() else None
            if rec is None or rec.get('sid'):
                return
            was = rec.get('state')
            for k in ('error', 'done_at', 'unsure'):
                rec.pop(k, None)
            if it['state'] == 'waiting':
                rec.update(state='queued', job=None, machine=it['machine'])
            elif it['state'] == 'starting':
                rec.update(state='starting', job=it['job'], machine=it['machine'], created=now)
            elif it['state'] == 'started':
                rec['state'] = 'starting'  # it may still say queued
                self._took(rec, dict({k: it.get(k) for k in ('machine', 'sid', 'url', 'bg_id')}, state='done'), now)
                if self._origin(it['dispatch'], rec):
                    self._save_origins()
            else:
                rec.pop('stop', None)
                rec.update(state='failed', done_at=now, error='It was cancelled before it started.' if it['state'] == 'cancelled'
                           else it.get('error') or "It didn't start.")
                if it['state'] == 'unclear':
                    rec['unsure'] = True  # it may run, so it keeps its place for a while (SubChats._works)
                if was == 'queued':
                    rec['created'] = now  # kept from here on, however long it waited
            self._save()

    def launched(self, jid, j):
        """The launch job ended (App._finish). Its outcome is kept with the task right away: jobs are forgotten after
        an hour, tasks are kept a week, and a check() that comes later than the job must still find the chat."""
        with self.lock:
            if not self._open():
                return  # _settle asks the job once the tasks are known
            hit = [(k, r) for k, r in self.d.items() if r.get('job') == jid and r.get('state') == 'starting' and not r.get('sid')]
            for did, rec in hit:
                self._took(rec, j, self.app.clock())
                if self._origin(did, rec):
                    self._save_origins()
            if hit:
                self._save()

    @staticmethod
    def _launching(rec):
        """Only its launch job can still say what became of it."""
        return rec.get('state') == 'starting' and not rec.get('sid') and not rec.get('bg_id')

    def _settle(self, now):
        """Tasks still starting whose launch is over, or that no job stands for any more: a restart ends a launch
        with nobody told (App._recover_jobs). One with a background id is past its launch: _find follows it, and it needs
        no job."""
        with self.lock:
            open_ = {did: r.get('job') for did, r in self.d.items()
                     if (self._launching(r) or r.get('state') == 'queued') and did not in self.arriving}
            later = {did: self.d[did]['later'] for did in open_ if self.d[did].get('later')}
        if not open_:
            return
        with self.app.jobs_lock:
            jobs = {jid: dict(self.app.jobs.get(jid) or {}) for jid in open_.values()}
        for did, lid in later.items():
            if self.later.settle(lid):  # the queue has it, and says how it ends
                del open_[did]
        with self.lock:
            told = False
            for did, jid in open_.items():
                rec, j = self.d.get(did), jobs[jid]
                if not rec or not (self._launching(rec) or rec.get('state') == 'queued') or rec.get('job') != jid:
                    continue
                if j and j.get('state') not in ('done', 'error'):
                    continue
                self._took(rec, j or {'state': 'error', 'error': LOST}, now)
                told = told or not self._launching(rec)
                if self._origin(did, rec):
                    self._save_origins()
            if told:
                self._save()

    # ---- origins: which chats a chat started, and who sent each
    def _origin(self, did, rec):  # caller holds lock
        """Write down that the task's chat was sent by a chat. True when that is news."""
        if rec.get('sub'):  # it shows under the chat that started it, and is not one of Claude's hidden ones
            if self.subs:
                self.subs.born(did, rec)
            return False
        src = rec.get('from') if isinstance(rec.get('from'), dict) else {}
        if not (isinstance(rec.get('sid'), str) and isinstance(rec.get('machine'), str) and isinstance(src.get('machine'), str)):
            return False
        k = ck(rec['machine'], rec['sid'])
        if k in self.o:
            return False
        self.o[k] = {'machine': src['machine'], 'sid': src.get('sid'), 'id': did, 'at': rec.get('created') or self.app.clock()}
        return True

    def _origins(self):  # caller holds lock
        if len(self.o) > ORIGINS_KEEP:
            self.o = dict(sorted(self.o.items(), key=lambda kv: -(kv[1].get('at') or 0))[:ORIGINS_KEEP])
        return self.o

    def _save_origins(self):  # caller holds lock
        try:
            self.omem.save(self._origins())
        except OSError:
            log('could not save origins.json')

    def _parents(self):
        try:
            return self.threads.graph()[1] if self.threads else {}
        except Exception:
            return {}

    @staticmethod
    def _origin_of(origins, key, parents):
        """(record, own) for the chat that sent `key`, or (None, False) for a person's chat. A chat made from a sent
        one by Start fresh, Resume, Continue or a compact is the same task going on: it has its origin (own False).
        The first record met on the way up decides, so "this is my chat now" holds for what comes after it too."""
        seen, k = set(), key
        while k not in seen:
            seen.add(k)
            rec = origins.get(k)
            if rec:
                return (None, False) if rec.get('mine') else (rec, k == key)
            up = parents.get(k)
            if not up or up[1] not in ORIGIN_LINKS:
                break
            k = up[0]
        return None, False

    def origin(self, key):
        with self.lock:
            self._open()
            origins = dict(self.o)
        return self._origin_of(origins, key, self._parents())[0]

    def adopt(self, key, on=True):
        """The person takes a sent task over as their own chat (on), or hands it back (off)."""
        with self.lock:
            self._need()
            self._adopt(key, on)
        return on

    def _adopt(self, key, on):  # caller holds lock
        with self.omem.change(self._origins):
            rec = self.o.get(key) or {}
            if on:
                self.o[key] = {'mine': True, 'at': self.app.clock(), 'was': rec.get('was') if rec.get('mine') else (rec or None)}
            elif rec.get('mine'):
                if rec.get('was'):
                    self.o[key] = rec['was']
                else:
                    del self.o[key]

    def mark(self, machines):
        """Every chat a chat sent gets `sent`: {machine, label, sid, title} of the sender, and for the task itself
        its id and when it finished (done_at), was read by the sender (read_at) and was stopped (stopped_at).
        Sessions and replaced rows alike; a person's chat gets nothing.

        A chat with no record whose name still ends "(for <a machine>)" was sent before origins were kept: it gets
        the machine alone. Only a real machine's label counts, so "Gift ideas (for Mum)" stays a person's chat."""
        parents = self._parents()
        with self.lock:
            self._open()
            origins, tasks = dict(self.o), {k: dict(v) for k, v in self.d.items()}
        titles = {}
        if origins:
            for m in machines:
                mn = m['name']
                for part in ('sessions', 'replaced'):
                    for s in m.get(part) or ():
                        titles[f'{mn}/{s.get("sid")}'] = s.get('title')
        chats = self.threads.chats if self.threads else {}
        # the name's tag is cut to letters, digits and spaces (start): the machines' labels are cut the same way
        labels = {re.sub(r'[^A-Za-z0-9 ]', '', self.app._label(n))[:20].strip().lower(): n for n in self.app.fleet.machines}
        labels.pop('', None)
        has_subs = bool(self.subs and self.subs.has_any()) if hasattr(self.subs, 'has_any') else bool(self.subs)
        for m in machines:
            mn = m['name']
            for part in ('sessions', 'replaced'):
                for s in m.get(part) or ():
                    if 'sent' in s:
                        del s['sent']
                    k = f'{mn}/{s.get("sid")}'
                    if has_subs and self.subs.of(k, parents):
                        continue
                    rec, own = self._origin_of(origins, k, parents) if origins else (None, False)
                    if rec is None:
                        title = s.get('title')
                        if title and '(' in str(title):
                            tag = FOR_TAG_RE.search(' '.join(str(title).split()))
                            name = labels.get(tag.group(1).strip().lower()) if tag else None
                            if name and (not origins or not self._settled(origins, k, parents)):
                                s['sent'] = {'machine': name, 'label': self.app._label(name)}
                        continue
                    src = ck(rec['machine'], rec.get('sid'))
                    out = {'machine': rec['machine'], 'label': self.app._label(rec['machine']), 'sid': rec.get('sid'),
                           'title': titles.get(src) or (chats.get(src) or {}).get('title')}
                    t = tasks.get(rec.get('id')) if own else None
                    if own:
                        out['id'] = rec.get('id')
                    if t:
                        for a, b in (('done_at', 'done_at'), ('read_at', 'read_at'), ('stopped_at', 'stopped')):
                            if isinstance(t.get(b), (int, float)) and t[b] > 0:
                                out[a] = t[b]
                        if t.get('state') in ('failed', 'stopped'):
                            out['failed'] = True  # either way it ended without a report
                        if t.get('state') == 'asked':
                            if t.get('blocked'):
                                out['blocked'] = True
                            out.update(asked_at=t.get('asked_at'), question='' if t.get('blocked') else t.get('question') or '')
                    s['sent'] = out

    def surface(self, machines):
        """A task's question goes to the chat that sent it. Once that chat can't take it (_persons), the task's row
        says it waits, as one stopped at a prompt does: every list, count and app then has it need the person."""
        with self.lock:
            asked = {ck(r['machine'], r.get('sid')): r for did, r in self.d.items() if r.get('state') == 'asked'
                     and (r.get('sub') or (self.o.get(ck(r['machine'], r.get('sid'))) or {}).get('id') == did)}
        now = self.app.clock()
        for m in machines if asked else ():
            for s in m.get('sessions') or []:
                r = asked.get(ck(m['name'], s.get('sid')))
                if r and r.get('sub') and r.get('blocked'):
                    if (s.get('status') == 'idle' and s.get('state') == 'blocked' and last_use(s) <= r.get('seen_use', 0)
                            and not any(s.get(k) for k in ('held', 'asks', 'ask', 'needs'))):
                        s['activity'] = 'quiet'
                    continue
                if (r and s.get('status') == 'idle' and not s.get('held') and last_use(s) <= r.get('seen_use', 0)
                        and self._persons(r, machines, now)):
                    late = now - (r.get('asked_at') or now) > fleet_mod.PARKED
                    if not r.get('sub'):  # (a sub-chat stays idle: the chat that started it may answer too, with tell_chat)
                        s['status'] = 'waiting'
                    s.update(activity='parked' if late else 'needs',
                             needs=s.get('needs') or (BLOCKED_NEEDS if r.get('blocked') else ' '.join((r.get('question') or '').split())[:300]))

    @staticmethod
    def _persons(rec, machines, now):
        """Is a task's question the person's to answer? Yes when the chat that sent it passed it on or is gone, or
        when that chat sat idle for a while without reading it: nothing would ever wake it up to look."""
        if rec.get('passed_on'):
            return True
        src = rec.get('from') or {}
        m = next((m for m in machines if m['name'] == src.get('machine')), None)
        if not src.get('sid') or m is None or not m.get('online'):
            return True
        if m.get('agents_ok') is False:
            return False  # nobody knows what runs there now
        row = next((s for s in m.get('sessions') or [] if s.get('sid') == src['sid']), None)
        if row is None or row.get('status') not in LIVE:
            return True
        return (row['status'] == 'idle' and not rec.get('asked_read_at')
                and now - max(rec.get('asked_at') or 0, last_use(row)) > ASK_GRACE)

    def pass_on(self, did, src=None):
        """The chat that sent the task can't answer its question: it goes to the person."""
        self.app.need_jobs()
        if self.subs and not self.subs.woken(did, src):
            raise self.HttpError(409, f'{subchats_mod.NOT_YET} Try again in a few seconds.')
        self._reader(did, src)
        with self.lock:
            self._need()
            rec = self.d.get(did)
            if rec and rec.get('state') == 'asked':
                with self.mem.change(self._held):
                    rec['passed_on'] = self.app.clock()
        if not rec:
            raise self.HttpError(404, 'No task with that id. Ids are kept for a week.')
        if rec.get('state') != 'asked':
            raise self.HttpError(409, "This task isn't waiting for an answer.")
        self.app.bump()
        return {'ok': True}

    @staticmethod
    def _settled(origins, k, parents):
        """Someone said this chat is the person's own (it or a chat it came from): its old name tag says nothing."""
        seen = set()
        while k not in seen:
            seen.add(k)
            if (origins.get(k) or {}).get('mine'):
                return True
            up = parents.get(k)
            if not up or up[1] not in ORIGIN_LINKS:
                return False
            k = up[0]
        return False

    def decorate(self, snap):
        self.mark(snap['machines'])
        snap['origins'] = True  # rows say who sent them: an app need not guess from "(for <machine>)" names
        snap['features'] = [subchats_mod.FEATURE, todo_mod.FEATURE, 'todo', 'move_whole', 'wait_awake']  # what an older server would leave out without a word

    # ---- after each poll: follow the tasks nobody is checking, and stop the ones that are finished
    def after_poll(self):
        """A task is followed here too, not only when its sender calls check(): its report is kept as soon as it is
        done, and its process is stopped then (it holds memory for nothing; the chat can be resumed)."""
        if not self.passing.acquire(blocking=False):
            return
        try:
            now = self.app.clock()
            if not (self.ready() and self.app.jobs_open() and self.later.ready()):
                return  # a task whose job or place in the queue isn't known now would look lost
            self._settle(now)
            self.sent.removed(now)
            with self.lock:
                if not self.d and not self.mem.dirty and not self.omem.dirty:
                    return  # no tasks to compare against a copy of the fleet
            machines = self.app.fleet.snapshot()['machines']
            with self.lock:
                if self.omem.dirty:
                    self._save_origins()
                early = {did for did, r in self.d.items() if r.get('state') == 'done' and r.get('sid') and self._too_early(r, machines)}  # (asked once: a poll may come in between)
                todo = [(did, dict(r)) for did, r in self.d.items() if (r.get('sid') or r.get('bg_id')) and
                        (r.get('state') in ('starting', 'working', 'asked', 'stopped') or (r.get('state') == 'done' and ('stopped' not in r or did in early)))]
            # those on a computer that is away or gone come last: nothing is heard of them, and they'd hold up one that has finished
            up = lambda r: bool((self.app.fleet.state.get(r.get('machine')) or {}).get('online'))
            todo.sort(key=lambda x: (not up(x[1]), x[1].get('followed') or 0))
            news, stops = self.mem.dirty, []
            for did, rec in todo[:SENT_PER_PASS]:
                was = dict(rec)
                rec['followed'] = now
                try:
                    if not rec.get('sid'):
                        self._find(rec, now)
                    if rec.get('stop'):
                        if rec.get('sid'):
                            stops.append(did)
                    elif rec.get('sid') and (rec['state'] != 'done' or did in early):
                        if rec['state'] == 'done':
                            self._reopen(rec)
                        self._follow(rec, now, nudge=False)
                    if rec['state'] == 'done':
                        self._stop_done(rec, now)
                except Exception:
                    log('following a sent task failed: ' + traceback.format_exc(limit=2))
                with self.lock:
                    cur = self.d.get(did)
                    if cur is None or cur.get('job') != was.get('job') or was.get('sid') and cur.get('sid') != was['sid']:  # (gone, a message to it started a new turn, or switched)
                        continue
                    if self._read_elsewhere(rec, was, cur):
                        continue
                    if cur.get('state') == 'stopped' and cur.get('read_at'):
                        rec['read_at'] = cur['read_at']
                    if cur.get('state') == 'done' and did not in early:  # a check() got there first: what it read stands
                        rec.update({k: cur[k] for k in ('state', 'report', 'report_end', 'note', 'done_at', 'read_at') if k in cur})
                        rec.pop('error', None)
                    self._same_ask(rec, cur)
                    if cur.get('stop') and not was.get('stop') and rec['state'] not in ENDED:
                        rec['stop'] = cur['stop']  # asked for meanwhile
                    if self._origin(did, rec):  # its chat was found just now
                        self._save_origins()
                    self.d[did] = rec
                    news = news or dict(cur, followed=now) != rec  # one that waits is looked at every pass: nothing new, no write
                    if rec['state'] != cur.get('state') or rec.get('stopped') != cur.get('stopped'):
                        self._save()  # a report or a stop, right away: the next task may take a while
                        news = False
            if news:  # the rest once a pass, not once a task
                with self.lock:
                    self._save()
            for did in stops:  # asked for, and not over yet
                self.sent.step(did)
        finally:
            self.passing.release()

    @staticmethod
    def _read_elsewhere(rec, was, cur):
        """This look couldn't read the report, and another one at the same time could: what that one read stands. So does an end that
        came meanwhile (a stop), when this look still has it as open, and a report that was taken back or replaced meanwhile."""
        if was.get('state') == 'done' and (cur.get('state'), cur.get('done_at')) != ('done', was.get('done_at')):
            return True
        if cur.get('state') in ENDED and was.get('state') not in ENDED and rec.get('state') not in ENDED:
            return True
        return bool(rec.get('unread')) and any(cur.get(k) != was.get(k) for k in ('state', 'report', 'question'))

    @staticmethod
    def _same_ask(rec, cur):
        """Two passes can follow one task at once: who read its question or passed it on holds in both."""
        if rec.get('state') == cur.get('state') == 'asked' and rec.get('question') == cur.get('question'):
            rec.update({k: cur[k] for k in ('asked_at', 'asked_read_at', 'passed_on', 'ask_seq') if k in cur})
        if cur.get('up_delivered'):
            rec['up_delivered'] = list(dict.fromkeys([*(rec.get('up_delivered') or ()), *cur['up_delivered']]))[-20:]

    def _stop_done(self, rec, now):
        """Stop a finished task's process, unless someone has a use for it: it is open in a terminal or a tab, marked
        Keep running or starred, taken over by the person, working again, waiting on a prompt, or has a scheduled task
        (which lives only in the running chat). Its helper then has the last word: it alone sees that a chat is about
        to wake up by itself. `stopped` on the task is when
        (0: there was nothing to stop, or it is left alone for good)."""
        name, sid = rec['machine'], rec['sid']
        m = next((m for m in self.app.fleet.snapshot()['machines'] if m['name'] == name), None)
        if m is None or rec.get('switched'):  # (the person uses that one)
            rec['stopped'] = 0
            return
        row = next((s for s in m.get('sessions') or [] if s.get('sid') == sid), None)
        if not m.get('online') or (m.get('agents_ok') is False and not (
                row and row.get('bg_id') and row.get('status') == 'idle')):
            return
        k = ck(name, sid)
        with self.lock:
            mine = bool((self.o.get(k) or {}).get('mine'))
        if row is None or row.get('status') not in LIVE or row.get('kind') != 'background' or mine:
            rec['stopped'] = 0  # gone, stopped already, open in a terminal, or the person's chat now
            return
        if now - (rec.get('done_at') or now) < SENT_STOP_AFTER or row.get('status') != 'idle' or row.get('state') == 'blocked':
            return  # (blocked: it was used after its report, and asked something)
        if now - last_use(row) < SENT_STOP_AFTER:
            return  # used since it reported: someone is talking to it
        # Work can arrive after the busy check. Only ask a helper that can check again at the stop.
        feats = m.get('features') or []
        if 'stop_if_idle' not in feats or row.get('agent') in fleet_mod.ACP:
            return
        if row.get('agent') == 'codex' and (SLEEP_CHECK not in feats or m.get('os') == 'windows'):
            return
        if self.app.guard.held(name, sid):
            return
        if self.reaper is not None:
            if k in self.reaper.drafts() or k in self.reaper.keep():
                return
            opened, sure = self.reaper._open_snapshot(fresh=True)
            if not sure or (name, row.get('bg_id')) in opened:
                return  # (the hub does not say what is open: looked at again after the next poll)
        if Reaper.spoken_for(dict(row, star=bool(self.stars and self.stars.starred(name, sid)))):
            return
        paths = ([self.stars.path] if self.stars else []) + ([self.reaper.keep_path, self.reaper.tabs_path] if self.reaper else [])
        if any(durable.shut(p) or durable.broken(p) for p in paths):
            return
        if now < (rec.get('stop_after') or 0) or self.app.busy(name, sid)['live']:
            return
        req = {'verb': 'stop', 'sid': sid, 'if_idle': True, 'idle_s': SENT_STOP_AFTER}
        try:
            self.app._call(name, req, timeout=60)
        except Exception as e:
            rec['stop_after'] = now + AUTO_RETRY
            log(f'sent task {k}: left running after its report: {str(e)[:160]}')
            return
        self.app.fleet.mark_stopped(name, sid)
        rec['stopped'] = now
        log(f'sent task {k}: finished and reported, so its process was stopped')

    def _poll_soon(self, name):
        now = time.time()
        if now - self.polled.get(name, 0) < 10:
            return
        self.polled[name] = now
        threading.Thread(target=self.app.fleet.poll_one, args=(name,), daemon=True).start()

    def status(self, did, src=None):
        """GET /api/dispatch/<id>. src: the chat that asks, as it says itself. A sub-chat's answers are for its parent only."""
        app = self.app
        app.need_jobs()  # a task whose job isn't known now would look lost
        self.later.need()
        with self.lock:
            self._need()
            rec, arriving = dict(self.d.get(did) or {}), did in self.arriving
        if arriving:  # Auto may take a while to pick a computer. A 404 here would have it sent again
            return {'ok': True, 'id': did, 'state': 'starting', 'note': 'It is still being sent.'}
        if not rec and self.subs and src is not None:
            did = self.subs.repeated_id(did, src)
            with self.lock:
                rec = dict(self.d.get(did) or {})
        if self.subs and src is not None and not self.subs.woken(did, src):
            return {'ok': True, 'id': did, 'state': 'unknown', 'note': f'{subchats_mod.NOT_YET} Call check again in a few seconds.'}
        held = self.subs.waits(did, src) if self.subs and src is not None and not self.subs.open_to(did, src) else None  # the person is asked about it first
        if held:
            return held
        if not rec:
            raise self.HttpError(404, 'No task with that id. Ids are kept for a week.')
        if src is not None:
            self._reader(did, src)
        if self.subs and (src or {}).get('sid'):
            self.subs.checked[did] = app.clock()
        if rec.get('sub') and self.subs:
            try:
                self.subs.follow(did)  # the person may have switched it to another agent
            except subchats_mod.Unsure as e:  # what the old chat says is not the answer any more
                out = {'ok': True, 'id': did, 'machine': rec['machine'], 'label': app._label(rec['machine']), 'name': rec.get('name'), 'sub': True}
                return dict(out, state='working', note=str(e)) if e.soon else dict(out, state='failed', error=f'{e} Ask the user which chat to use.')
            with self.lock:
                rec = dict(self.d.get(did) or rec)
        now, was = app.clock(), dict(rec)
        if rec.get('later') and (rec['state'] == 'queued' or self._launching(rec)) and self.later.settle(rec['later']):
            with self.lock:
                rec = dict(self.d.get(did) or rec)
            was = dict(rec)
        early = rec['state'] == 'done' and self._too_early(rec)
        if early:
            self._reopen(rec)
        if rec['state'] == 'queued':
            rec['note'] = self._line_note(rec)
        elif rec['state'] not in ('done', 'failed'):
            with app.jobs_lock:
                j = app.jobs.get(rec['job'])
                if j:
                    j['watched'] = now  # the session that sent it is following along; no push for the launch
                    j = dict(j)
            if j and not rec.get('sid') and not (rec.get('later') and j.get('unsent')):  # (that one goes back to the queue)
                self._took(rec, j, now)
            if rec.get('bg_id') and not rec.get('sid') and rec['state'] == 'starting':
                self._find(rec, now)
                if not rec.get('sid') and rec['machine'] != 'auto':
                    self._poll_soon(rec['machine'])
            if rec.get('sid') and rec['state'] not in ('done', 'failed') and not rec.get('stop'):  # (Sent.step says when that one is over)
                self._follow(rec, now)
            elif not j and self._launching(rec) and not (rec.get('later') and self.later.settle(rec['later'])):
                self._took(rec, {'state': 'error', 'error': LOST}, now)
            with self.lock:
                if did in self.d and self._read_elsewhere(rec, was, self.d[did]):
                    rec = dict(self.d[did])
                elif did in self.d and self.d[did].get('job') == rec['job'] and (not was.get('sid') or self.d[did].get('sid') == was['sid']):
                    # (else it went back to the queue meanwhile, or was switched)
                    for k in ('stopped', 'stop_tries', 'stop_after', 'followed', 'stop'):  # what the pass after a poll wrote meanwhile
                        if k in self.d[did] and not (k == 'stop' and rec['state'] in ENDED) and not (early and k.startswith('stop')):
                            rec[k] = self.d[did][k]
                    if self._origin(did, rec):
                        self._save_origins()
                    self._same_ask(rec, self.d[did])
                    self.d[did] = rec
                    self._save()
        seen = bool(rec.get('asked_read_at'))
        if rec['state'] == 'asked' and not seen:  # the sender has the question now
            with self.lock:
                if did in self.d:
                    self.d[did]['asked_read_at'] = now
                    self._save()
        if rec['state'] in ('done', 'stopped') and not rec.get('read_at'):  # the sender has its report now
            rec['read_at'] = now
            with self.lock:
                if did in self.d and self.d[did].get('done_at') == rec.get('done_at'):  # (else it isn't this report any more)
                    self.d[did]['read_at'] = now
                    self._save()
        if rec['state'] == 'failed' and rec.get('sub') and (src or {}).get('sid') and not rec.get('read_at'):
            rec['read_at'] = now
            with self.lock:
                if did in self.d and self.d[did].get('done_at') == rec.get('done_at'):
                    self.d[did]['read_at'] = now
                    self._save()
        if rec.get('sub') and self.subs and (src or {}).get('sid') and rec['state'] in ('done', 'stopped', 'failed', 'asked'):
            self.subs.mark_read(did, rec)
        label = 'Auto' if rec['machine'] == 'auto' else app._label(rec['machine'])
        out = {'ok': True, 'id': did, 'state': rec['state'], 'machine': rec['machine'], 'label': label, 'sid': rec.get('sid'),
               'url': rec.get('url'), 'report': rec.get('report') if rec['state'] in ('done', 'asked', 'stopped') else None,
               'elapsed': int((rec.get('done_at') or now) - rec['created']), 'name': rec.get('name')}
        for k in ('error', 'note', 'why', 'sub', 'agent'):
            if rec.get(k):
                out[k] = rec[k]
        end = rec.get('report_end') if out['report'] else None  # its last piece, when it was cut: that one starts in the middle of a line
        parts = senttasks.report_parts(end.partition('\n')[2] if end else out['report'])
        if parts:
            out.update(report_parts=parts, **({'report_cut': True} if end else {}))  # (cut: a part that is missing may be in the text all the same)
        if rec['state'] == 'asked':
            blocked = bool(rec.get('blocked'))
            out.update(question=None if blocked else rec.get('question') or None, question_read=seen, asked=rec.get('asked'), **({'blocked': True} if blocked else {}))
            out['note'] = (f'Waiting at a prompt on {label}. With tell_chat you can answer its question. At a permission prompt your text counts as a no, and it reads what you want instead. Only the user can approve.' if rec.get('asked') != 'report' else
                           self._blocked_note(rec, label) if blocked else
                           f"It ended with a question and is still open on {label}. " +
                           ('Answer it yourself with tell_chat whenever you can; passing it on to the user with pass_on is only a last resort.' if rec.get('sub') else
                            'The user sees the question in Needs you, and you can still answer it with tell_chat.' if rec.get('passed_on') else
                            "Answer it yourself with tell_chat whenever you can. Only as a last resort, if only the user can decide, call check with pass_on."))
        if rec.get('undelivered'):
            out['note'] = ' '.join(x for x in (out.get('note'), subchats_mod.undelivered(rec)) if x)
        elif rec['state'] == 'starting' and rec.get('tell'):
            with app.jobs_lock:
                j = app.jobs.get(rec.get('job')) or {}
                if j.get('step') == 'waiting' and j.get('note'):
                    out['note'] = f"Your message has not arrived yet. {j['note']}"
        if rec.get('stop') and rec['state'] not in ENDED:
            out.update(stopping=True, note=self.sent.stopping_note(rec))
        if rec.get('switched'):
            out['note'] = ' '.join(x for x in (self.subs.switch_note(rec), out.get('note')) if x)
        return out

    @staticmethod
    def _blocked_note(rec, label):
        """For the chat that sent it. Only what is known: `blocked` doesn't say if it wants something or couldn't do everything."""
        return (f'It stopped and is still open on {label}. It may want something, or it may not have finished: Claude Code only says that it is '
                'blocked. Read the end of its report and decide. ' +
                ('The user sees it in Needs you, and you can still answer it with tell_chat.' if rec.get('passed_on') else
                 "If it asks for something, answer it yourself with tell_chat whenever you can; only ask the user as a last resort. If it doesn't, don't tell the user that it asked a question." if rec.get('sub') else
                 "Answer it yourself with tell_chat whenever you can. Only as a last resort, if only the user can decide, call check with pass_on. If it doesn't ask for anything, don't pass it on."))

    def _reader(self, did, src):
        """A chat reads what it started or sent itself. The apps, and helpers from before they said so, name no chat."""
        with self.lock:
            rec = self.d.get(did) or {}
            sub, known = rec.get('sub'), (rec.get('from') or {}).get('sid')
        if self.subs and (sub or known and src and src.get('sid')):
            self.subs.mine(did, src, not sub)

    def _ask(self, rec, now, kind, question, use, blocked=False):
        """The task waits for an answer. The same question found again keeps who read it and since when it waits. blocked: nobody knows
        if it asked anything. `question` is then only how the same report is known again, and no one is shown it."""
        if rec['state'] != 'asked' or (rec.get('question'), rec.get('asked')) != (question, kind):
            for k in ASK_KEYS:
                rec.pop(k, None)
            rec['asked_at'] = now
            rec['ask_seq'] = (rec.get('ask_seq') or 0) + 1
        rec.pop('unread', None)
        rec.pop('blocked', None)
        rec.update(state='asked', asked=kind, question=question, seen_use=use, **({'blocked': True} if blocked else {}))

    def _still_working(self, rec, row, now):
        """Its turn is over, but the work may not be: subagents and background commands it started can still run, and
        a report read now would be the one written before they finished. A note saying what is left, or None when
        it really is done.

        Two things end the wait, so a task can never be "working" for good: a machine that has not said what is
        running for 15 minutes, and a command left running on purpose (a dev server) that has written nothing for
        15 minutes."""
        b = self.app.busy(rec['machine'], rec['sid'])
        if b.get('unknown'):
            rec.setdefault('blind', now)
            if now - rec['blind'] > fleet_mod.CHILD_WORK:
                return None
            return f"{self.app._label(rec['machine'])} isn't answering, so it's not clear yet whether its work is finished."
        rec.pop('blind', None)
        if not b['live']:
            return None
        quiet = now - max(last_use(row), rec.get('launched') or 0)
        if not (b['subagents'] or b['pending'] or b['replying']) and quiet > fleet_mod.CHILD_WORK:
            return None
        return b['summary'] or 'Its subagents or commands are still running.'

    def _unlisted(self, rec, there):
        """A task's chat that isn't in its machine's list. That alone says nothing: the machine may not have answered
        since this server started, and a list leaves chats out. So the machine is asked about this one chat. Returns
        a row to go on with once it says the chat is idle, waiting or stopped; None while it works or nobody knows. The
        task fails only when the machine says it has no such chat."""
        name, sid = rec['machine'], rec['sid']
        away = f"{self.app._label(name)} isn't answering, so it's not clear yet how the task is going."
        if not there:
            rec['note'] = away
            return None
        try:
            self.app._call(name, {'verb': 'report', 'sid': sid}, timeout=20)
        except Exception as e:
            if getattr(e, 'code', None) == 400 and NO_CHAT in str(e):
                rec.update(state='failed', error=f'The chat isn\'t on {self.app._label(name)} anymore.', done_at=self.app.clock())
            else:
                rec['note'] = away
            return None
        b = self.app.busy(name, sid)
        if b['live']:
            if not b.get('unknown'):
                self._going_on(rec)
            rec['note'] = away if b.get('unknown') else b['summary'] or 'It is still working.'
            return None
        if b.get('status') not in ('idle', 'waiting', 'stopped'):  # an older helper: not live could be a chat at a prompt
            rec['note'] = f"It isn't in {self.app._label(name)}'s list, so it's not clear yet how the task is going."
            return None
        return {'sid': sid, 'status': b['status'], 'state': b.get('state'), 'ctx': 1}

    def _follow(self, rec, now, nudge=True):
        """A launched chat: working until it is idle after a reply (or stopped); then its last message is the report.
        nudge: ask its machine again soon (a sender is waiting in check(); the pass after a poll just looks again)."""
        poll_soon = self._poll_soon if nudge else (lambda name: None)
        row, blind, there = None, False, False
        for m in self.app.fleet.snapshot()['machines']:
            if m['name'] == rec['machine']:
                row = next((s for s in m['sessions'] + (m.get('replaced') or []) if s.get('sid') == rec['sid']), None)
                blind, there = m.get('agents_ok') is False, bool(m.get('online'))
        if rec['state'] in ('asked', 'stopped') and (blind or row is None and rec['state'] == 'stopped'):
            return  # it said its last word, and nothing says otherwise
        if (row and rec['state'] in ('asked', 'stopped') and row.get('status') not in ('busy', 'waiting')
                and rec.get('asked') not in ('question', 'permission') and last_use(row) <= rec.get('seen_use', 0)):
            return  # nothing new since: its report is not read again
        rec.pop('note', None)
        was = rec['state']
        if was != 'asked':
            rec['state'] = 'working'
        if blind:  # its machine could not say what runs: a row without a status is not a chat that stopped
            poll_soon(rec['machine'])
            return
        if row is None:
            if now - rec['launched'] > SHOW_LIST_S:
                row = self._unlisted(rec, there)
            if row is None:
                if rec['state'] == 'working':
                    poll_soon(rec['machine'])
                return
        status = row.get('status')
        if status == 'waiting':  # at a prompt, in the middle of its turn
            kind, words = prompt_question(row)
            rec.pop('report', None)
            self._ask(rec, now, kind, words, last_use(row))
            poll_soon(rec['machine'])
            return
        if row.get('turn_error') and status not in ('busy', 'waiting'):
            old = rec.get('old') or {}
            if (old.get('failure') == row['turn_error'] and old.get('failed_at') == row.get('last_ts')
                    and now - rec['launched'] < OLD_REPORT_S):
                self._going_on(rec)
                poll_soon(rec['machine'])
                return
            rec.pop('report', None)
            rec.pop('report_end', None)
            rec.pop('unread', None)
            self._over(rec, 'failed', now)
            rec['error'], rec['failed_at'] = row['turn_error'], row.get('last_ts')
            return
        replied = (row.get('ctx') or 0) > 0 or row.get('agent') in fleet_mod.ACP  # (busy there from the first message on)
        if (status == 'idle' and replied) or (status not in LIVE and (replied or now - rec['launched'] > 60)):
            left = self._still_working(rec, row, now) if status == 'idle' else None
            if left:
                self._going_on(rec)
                rec['note'] = left
                poll_soon(rec['machine'])
                return
            rec.pop('blind', None)
            if now < (rec.get('unread') or {}).get('again', 0):
                rec['note'] = self._unread_note(rec)
                return
            try:
                r = self.app._call(rec['machine'], {'verb': 'report', 'sid': rec['sid']}, timeout=20)
            except Exception as e:
                self._unread(rec, e, now)
                return
            rec.pop('unread', None)
            if self._from_before(rec, r) and now - rec['launched'] < OLD_REPORT_S:
                self._going_on(rec)  # what it said before the message it was sent since
                rec['note'] = "It hasn't answered the message yet."
                poll_soon(rec['machine'])
                return
            if status == 'idle' and r.get('open') is True and row.get('state') not in ('blocked', 'done', 'failed'):
                # Its own record has no end of this turn, so what it said last is no report (#938). One that was stopped and only
                # opened again stays stopped.
                if not (was == 'stopped' and (r.get('text') or '') == (rec.get('report') or r.get('text') or '')) and not self._dead_turn(rec, row, now):
                    self._going_on(rec)
                    rec['note'] = "Its turn doesn't look finished, so it counts as working."
                    poll_soon(rec['machine'])
                    return
                self._over(rec, 'stopped', rec.get('done_at') or now)
                rec.update(report=r.get('text') or '', report_end=r.get('end'), seen_use=last_use(row), note=self._cut_note(rec, r))
                return
            rec['report'], rec['report_end'] = r.get('text') or '', r.get('end')  # (its end, when the text was cut)
            if not rec['report']:
                rec['note'] = 'It finished without writing a report.'
            self._ended(rec, row, r, now)
            return
        self._going_on(rec)
        poll_soon(rec['machine'])

    @staticmethod
    def _from_before(rec, r):
        """Is this what it said before the message it was sent since?"""
        old = rec.get('old')
        return bool(old) and (r.get('text') or '') == old.get('text') and (r.get('at') or 0) <= (old.get('at') or 0)

    def _cut_note(self, rec, r):
        return CUT_OLD_NOTE if r.get('text') and self._from_before(rec, r) else CUT_NOTE

    def _dead_turn(self, rec, row, now):
        """Did an idle chat's open turn end without a word (its program was killed)? Only after a long silence and with nothing running
        in it. What still runs then may be a long tool call, or a server left running: that one is waited for until it counts as stuck."""
        quiet = now - max(last_use(row), rec.get('launched') or 0)
        if quiet <= (CODEX_TURN if row.get('agent') == 'codex' else fleet_mod.CHILD_WORK):
            return False
        return quiet > fleet_mod.STALLED or not self.app.busy(rec['machine'], rec['sid'])['live']

    def _reopen(self, rec):
        """A task called done too early works again, and its next report is a new one."""
        self._going_on(rec)
        for k in ('stopped', 'stop_after', 'stop_tries'):
            rec.pop(k, None)

    def _too_early(self, rec, machines=None):
        """Was this task called done in the middle of a turn? Its chat works, and on a turn that began before that. A turn that
        began later is somebody else's message, and the report stands."""
        for m in machines or self.app.fleet.snapshot()['machines']:
            for s in m['sessions'] if m['name'] == rec['machine'] and m.get('online') and m.get('agents_ok') is not False else ():
                if s.get('sid') == rec.get('sid') and s.get('status') in ('busy', 'waiting') and s.get('turn_started'):
                    return s['turn_started'] + (m.get('skew') or 0) < (rec.get('done_at') or 0)
        return False

    def _unread_note(self, rec):
        return (f"Its turn is over, but its last message couldn't be read from {self.app._label(rec['machine'])} yet. "
                "It may be done, or it may have asked something. Switchboard keeps trying.")

    def _unread(self, rec, e, now):
        """Its last message couldn't be read, so nobody knows if it finished or asked something. It stays open and is
        read again, a little later each time. No answer is never the end of it. The task fails, and its chat is left
        alone, only when its machine says it has no such chat, or answers with an error again and again."""
        said_no = getattr(e, 'code', None) == 400  # the machine answered; anything else is no answer
        u = rec.get('unread') or {}
        tries, errors = u.get('tries', 0) + 1, u.get('errors', 0) + 1 if said_no else 0
        if said_no and (NO_CHAT in str(e) or errors >= UNREAD_ERRORS):
            rec.pop('unread', None)
            rec.pop('report', None)
            self._over(rec, 'failed', now)
            rec['error'] = (f'Its chat could not be found on {self.app._label(rec["machine"])}, so its report could not be read.'
                            if NO_CHAT in str(e) else f'Could not read its report: {str(e)[:160]} The chat may have finished. '
                            'Ask the user to look at it before you send the task again.')
            return
        if rec['state'] != 'asked' or rec.get('asked') != 'report':  # the prompt it stood at is gone
            self._going_on(rec)
        rec['unread'] = {'tries': tries, 'errors': errors, 'again': now + min(UNREAD_WAIT * 2 ** min(tries - 1, 10), UNREAD_MAX)}
        rec['note'] = self._unread_note(rec)

    @staticmethod
    def _going_on(rec):
        rec['state'] = 'working'
        for k in ASK_KEYS + ('report', 'done_at', 'read_at', 'unread'):
            rec.pop(k, None)

    def _ended(self, rec, row, r, now):
        """The turn is over: it asked something, was stopped or failed on the way, or is done. r: its machine's
        answer about the last message. `open` there: the turn never finished (an older helper does not say)."""
        state, live, last = row.get('state'), row.get('status') in LIVE, r.get('end') or rec['report']
        cut = not live and (r['open'] if isinstance(r.get('open'), bool) else state == 'stopped' and not closing_question(last))
        if not live and state == 'failed':
            self._over(rec, 'failed', now)
            rec['error'] = rec['report'] or f'It ended with an error on {self.app._label(rec["machine"])}.'
        elif cut:
            self._over(rec, 'stopped', now)
            rec.update(seen_use=last_use(row), note=self._cut_note(rec, r))
        elif (closing_question(last) or (live and state == 'blocked')  # blocked: it wants something, or it couldn't do everything
              or (rec['state'] == 'asked' and rec.get('question') and last.strip().endswith(rec['question']))):
            told = row.get('needs') if row.get('agent') in fleet_mod.ACP and state == 'blocked' else None  # it was refused something
            sure = closing_question(last) or told
            self._ask(rec, now, 'report', sure or last.strip().rsplit('\n\n', 1)[-1][-QUESTION_MAX:], last_use(row),
                      blocked=not sure and (live and state == 'blocked' or bool(rec.get('blocked'))))
        else:
            self._over(rec, 'done', now)

    @staticmethod
    def _over(rec, state, now):
        for k in ASK_KEYS + ('stop',):
            rec.pop(k, None)
        rec.update(state=state, done_at=now)


# ---------------------------------------------------------------- v2: the session browser (every chat, every machine)
BROWSE_EVERY = 300      # a machine's index is asked for what changed at most this often (and when someone browses)
BROWSE_PAGE_MAX = 100
STATES = ('live', 'quiet', 'stopped', 'archived', 'replaced')


def browse_state(row, live):
    s = live or {}
    if s.get('status') in LIVE:
        return 'live'
    if row.get('archived'):
        return 'archived'
    if row.get('replaced') or s.get('by'):
        return 'replaced'
    if s.get('kind') == 'background' or s.get('status') == 'stopped':
        return 'stopped'
    return 'quiet'


# What each earlier chat of a thread carries, for History's Additional history.
OLDER_KEYS = ('machine', 'label', 'sid', 'title', 'last', 'state', 'folder', 'started', 'ctx', 'size', 'model', 'url',
              'first_prompt', 'last_prompt', 'handoff')


class Browse:
    """Every chat on every machine, indexed here from the machines' browse verb (only what changed since the last
    ask comes over), searched and paged for the session browser."""

    def __init__(self, app, threads):
        self.app, self.threads = app, threads
        self.path = app.state_dir / 'browse_index.json'
        self.lock, self.busy = threading.Lock(), set()
        self.idx, self.mem = {}, durable.Memory(self.path, self._take)  # machine -> {'rows': {sid: row}, 'since', 'at', 'error', 'partial'}
        self._dirty = self._fresh = False
        self.mem.open()

    def _take(self, d, status):
        self.idx = {k: v for k, v in (d or {}).items() if isinstance(v, dict)}
        if self.mem.late and self.mem.loaded and not self.app.options().get(OWN_CODEX):  # turned off while the file would not open
            self._drop_own_codex()

    def _drop_own_codex(self):
        for name, v in list(self.idx.items()):
            rows = {k: r for k, r in (v.get('rows') or {}).items() if not own_codex(r)}
            if len(rows) != len(v.get('rows') or {}):
                self.idx[name] = dict(v, rows=rows)
                self._dirty = self._fresh = True

    def _save(self):  # caller holds lock
        self._dirty = True
        try:
            self.mem.save(self.idx, fresh=self._fresh)
            self._dirty = self._fresh = False
        except OSError as e:
            log(f'the chat index is not saved yet: {e}')

    def _due(self, name, force):
        # Under self.lock. Recheck in the worker in case another read just started.
        cur = self.idx.get(name) or {}
        if name in self.busy:
            return False
        at = cur.get('at')
        now = self.app.clock()
        # A bad saved timestamp must not stop polling every computer after this one.
        return (force or bool(cur.get('partial')) or type(at) not in (int, float)
                or not now - BROWSE_EVERY < at <= now)

    def refresh(self, name, force=False):
        with self.lock:
            if not self.mem.open():
                return False  # the computer is asked once the index is known
            cur = self.idx.get(name) or {}
            if not self._due(name, force):
                return False
            self.busy.add(name)
        try:
            r = self.app._call(name, {'verb': 'browse', 'since': cur.get('since') or 0}, timeout=60)
            if (not isinstance(r.get('all'), dict) or not isinstance(r.get('rows'), list)
                    or not isinstance(r.get('partial', False), bool)
                    or any(not isinstance(row, dict) or not isinstance(row.get('sid'), str) or not row['sid']
                           for row in r['rows'])):
                raise ValueError('The computer did not send a complete chat list.')
            with self.lock:
                old = self.idx.get(name) or {}
                rows = dict(old.get('rows') or {})
                alive = dict(r['all'])
                if not self.app.options().get(OWN_CODEX):  # a computer that has not heard it was turned off
                    for row in r['rows']:
                        if own_codex(row):
                            alive.pop(row.get('sid'), None)
                            rows.pop(row.get('sid'), None)
                if not r.get('partial'):
                    rows = {k: v for k, v in rows.items() if k in alive}
                for row in r['rows']:
                    if row['sid'] in alive or not own_codex(row):
                        rows[row['sid']] = fleet_mod.clean_row(row)
                since = max([v.get('mtime') or 0 for v in rows.values()] + [0]) if not r.get('partial') else cur.get('since') or 0
                if any(k not in rows for k in alive):  # chats it did not list before, older than the last ask (an update
                    since = 0                          # that reads Codex's chats, a folder that came back): all of it again
                new = {'rows': rows, 'since': since, 'at': self.app.clock(), 'error': None, 'partial': bool(r.get('partial'))}
                self.idx[name] = new
                if any(old.get(k) != new[k] for k in ('rows', 'since', 'partial')) or self._dirty:  # when it was asked is not news
                    self._save()
            polled = {s.get('sid') for m in self.app.fleet.snapshot()['machines'] if m['name'] == name
                      for s in (m.get('sessions') or []) + (m.get('replaced') or [])}
            self.threads.observe([{'name': name, 'sessions': [dict(v, active=v.get('last'), how=v.get('replaced'))
                                                              for k, v in rows.items() if k not in polled]}])
            return True
        except Exception as e:
            with self.lock:
                if name in self.app.fleet.machines:
                    self.idx[name] = dict(self.idx.get(name, {}), at=self.app.clock(), error=str(e)[:200])
            return False
        finally:
            with self.lock:
                self.busy.discard(name)

    def refresh_all(self, force=False, wait=None):
        ts = []
        with self.lock:  # a machine removed in Settings: its index goes too
            complete = not (self.app._fleet_shut or self.app.fleet.closed)
            gone = [n for n in self.idx if n not in self.app.fleet.machines] if self.mem.open() and complete else []
            for name in gone:
                del self.idx[name]
            if gone or self._dirty:
                self._save()
        for m in self.app.fleet._machine_snap():
            if m.get('online') and 'browse' in (m.get('features') or []):
                with self.lock:
                    if self.mem.loaded and not self._due(m['name'], force):
                        continue
                t = threading.Thread(target=self.refresh, args=(m['name'], force), daemon=True)
                t.start()
                ts.append(t)
        end = time.time() + (wait or 0)
        for t in ts if wait else ():
            t.join(max(0, end - time.time()))

    def forget_own_codex(self):
        with self.lock:
            if not self.mem.open():
                return  # they are left out when the file opens (_take)
            self._drop_own_codex()
            if self._dirty:
                self._save()

    def rows(self):
        """Every chat as one row, live state from the last poll laid over the index."""
        snap = self.app.fleet.snapshot()
        live = {}
        for m in snap['machines']:
            for s in m.get('sessions') or []:
                live[(m['name'], s.get('sid'))] = s
            for s in m.get('replaced') or []:
                live.setdefault((m['name'], s.get('sid')), dict(s, by=s.get('by') or {'replaced': True}))
        names = self.app.names()
        out = {}
        with self.lock:
            idx = {n: dict(v.get('rows') or {}) for n, v in self.idx.items()}
        for name, rows in idx.items():
            if name not in self.app.fleet.machines:
                continue
            for sid, r in rows.items():
                out[(name, sid)] = dict(r, machine=name)
        for (name, sid), s in live.items():  # machines without the browse verb yet, and what changed since the index
            r = out.get((name, sid)) or {'sid': sid, 'machine': name}
            r = dict(r, title=s.get('title') or r.get('title'), cwd=s.get('cwd') or r.get('cwd'), folder=s.get('folder') or r.get('folder'),
                     model=s.get('model') or r.get('model'), ctx=s.get('ctx') or r.get('ctx') or 0,
                     last=max(s.get('last_ts') or s.get('active') or 0, r.get('last') or 0) or None,
                     started=r.get('started') or s.get('started'), url=s.get('url') or r.get('url'),
                     archived=s.get('archived') or r.get('archived'))
            if s.get('agent'):  # a Codex chat says so, so History offers only what Codex chats can do
                r['agent'] = s['agent']
            out[(name, sid)] = r
        res = []
        for (name, sid), r in out.items():
            s = live.get((name, sid))
            k = ck(name, sid)
            res.append(dict(r, label=self.app._label(name), title=names.get(k) or r.get('title') or 'Untitled',
                            state=browse_state(r, s), status=(s or {}).get('status'), kind=(s or {}).get('kind'),
                            bg_id=(s or {}).get('bg_id'), key=k))
        by = {}  # who sent each chat, worked out per machine exactly as the board's rows get it
        for r in res:
            by.setdefault(r['machine'], []).append(r)
        try:
            self.app.feat.dispatch.mark([{'name': n, 'sessions': rows} for n, rows in by.items()])
        except Exception:
            log('browse: could not mark sent tasks: ' + traceback.format_exc(limit=1))
        return res

    def query(self, q):
        """GET /api/browse: q, machine, folder, agent, from, to, state, by (claude: tasks a chat sent; you: the rest),
        thread=1 (group), offset, limit."""
        one = lambda k, d='': (q.get(k) or [d])[0]
        hide = self.app.feat.started.hider()  # chats Claude started are in History only with "Show all chats"
        rows = [r for r in self.rows() if not hide(r['key'], r)]
        text = query_words(one('q'))
        machine, folder, agent, state, by = one('machine'), one('folder').strip('/').lower(), one('agent').strip().lower(), one('state'), one('by')
        try:
            t_from, t_to = float(one('from', '0') or 0), float(one('to', '0') or 0)
            offset, limit = max(0, int(one('offset', '0'))), max(1, min(BROWSE_PAGE_MAX, int(one('limit', '50'))))
        except ValueError:
            raise ValueError('from, to, offset and limit are numbers')
        if state and state not in STATES:
            raise ValueError('unknown state')
        if by not in ('', 'claude', 'you'):
            raise ValueError('by is claude or you')
        if agent and agent not in ('claude', 'codex', *fleet_mod.ACP):
            known_rows = {str(r.get('agent') or '').lower() for r in rows if r.get('agent')}
            if not (re.fullmatch(r'[a-z0-9_-]{1,32}', agent) and agent in known_rows):
                raise ValueError('unknown agent')

        def keep(r):
            if machine and r['machine'] != machine:
                return False
            if folder and not (r.get('folder') or '').lower().startswith(folder):
                return False
            if agent and (r.get('agent') or 'claude').lower() != agent:
                return False
            if state and r['state'] != state:
                return False
            if by and (by == 'claude') != bool(r.get('sent')):
                return False
            last = r.get('last') or r.get('mtime') or 0
            if (t_from and last < t_from) or (t_to and last > t_to):
                return False
            if text:
                hay = nfc(' '.join(str(r.get(f) or '') for f in ('title', 'folder', 'first_prompt', 'last_prompt', 'label', 'model', 'agent'))).lower()
                return all(w in hay for w in text)
            return True
        found = [r for r in rows if keep(r)]
        found.sort(key=lambda r: -(r.get('last') or r.get('mtime') or 0))
        if one('thread') == '1':  # one row per thread: the newest chat, the older ones as its history
            _, parents, roots, _ = self.threads.graph()
            groups, order = {}, []
            for r in sorted(rows, key=lambda r: -(r.get('last') or r.get('mtime') or 0)):
                g = roots.get(r['key'], r['key'])
                groups.setdefault(g, []).append(r)
            seen = set()
            for r in found:
                g = roots.get(r['key'], r['key'])
                if g in seen:
                    continue
                seen.add(g)
                # The row is the newest chat that matches the filters, not the thread's newest: a thread continued on
                # another machine must not show under a machine, a folder or words it does not match.
                at = next((i for i, o in enumerate(groups[g]) if o['key'] == r['key']), 0)
                head, older = r, groups[g][at + 1:]
                order.append(dict(head, history=[{k: o.get(k) for k in OLDER_KEYS if o.get(k) is not None}
                                                 for o in older[:20]], history_count=len(older)))
            found = order
        facets = {'machines': sorted({(r['machine'], r['label']) for r in rows}),
                  'folders': sorted({r.get('folder') for r in rows if r.get('folder')})[:300],
                  'states': {s: sum(1 for r in rows if r['state'] == s) for s in STATES},
                  'sent': sum(1 for r in rows if r.get('sent'))}
        with self.lock:
            status = {n: {'at': v.get('at'), 'error': v.get('error'), 'partial': v.get('partial'), 'count': len(v.get('rows') or {})}
                      for n, v in self.idx.items()}
        page = found[offset:offset + limit]
        subs = getattr(getattr(self.app, 'feat', None), 'subs', None)
        if subs and subs.links:
            parents = self.app.feat.dispatch._parents()
            for row in page:
                link = subs.of(row['key'], parents)
                if link:
                    row['parent'] = {'machine': link['machine'], 'sid': link['sid']}
        slim = ('machine', 'label', 'sid', 'title', 'folder', 'cwd', 'model', 'ctx', 'size', 'last', 'mtime', 'started', 'state', 'status',
                'kind', 'bg_id', 'url', 'archived', 'first_prompt', 'last_prompt', 'history', 'history_count', 'replaced', 'handoff',
                'sent', 'agent', 'account', 'parent')
        return {'ok': True, 'total': len(found), 'offset': offset, 'rows': [{k: r.get(k) for k in slim if k in r} for r in page],
                'facets': {'machines': [{'name': n, 'label': l} for n, l in facets['machines']], 'folders': facets['folders'],
                           'states': facets['states'], 'sent': facets['sent']}, 'index': status}


# ---- search everything that was said
SEARCH_WAIT = 8  # seconds a computer has to answer
SEARCH_WHY = {'offline': '{} is offline. Reconnect it and search again.', 'old': 'Update Switchboard on {} to search its chats.',
              'off': 'Search is off on {}. Turn it on there to include its chats.',
              'error': "Couldn't search chats on {}. Check its connection and try again."}


class Search:
    """What was typed and answered, in every chat. Each computer searches its own index (the helper's search verb);
    this asks them all at once and puts the answers in order. No text of a chat is kept here."""

    def __init__(self, app, browse, started):
        self.app, self.browse, self.started = app, browse, started

    def _ask(self, names, make):
        """make(name)'s request to each computer, side by side: {name: answer, or why there is none}."""
        with self.app.fleet.lock:
            state = self.app.fleet.state
            snap = {}
            for n in names:
                if n in state:
                    features = state[n].get('features')
                    supported = 'search' in features if isinstance(features, (list, tuple, set)) else None
                    snap[n] = state[n].get('online'), supported

        def one(name):
            online, supported = snap.get(name, (None, None))
            if not isinstance(online, bool):
                return 'error', 'Still checking the connection.'
            if not online:
                return 'offline', None
            if supported is None:
                return 'error', 'Still checking whether this computer can search chats.'
            if not supported:
                return 'old', None
            try:
                r = self.app._call(name, make(name), timeout=SEARCH_WAIT)
                return ('off' if r.get('off') else None), r
            except Exception as e:
                if str(e) == 'agent is claude or codex':  # Older search helpers reject ACP filters.
                    return 'old', None
                return 'error', str(e)[:200]
        if not names:
            return {}
        with ThreadPoolExecutor(len(names)) as ex:
            return dict(zip(names, ex.map(one, names)))

    def _names(self, machine):
        return [self.app._machine(machine)] if machine else list(self.app.fleet.order)

    def _who(self, name):
        return {'machine': name, 'label': self.app._label(name)}

    def query(self, q):
        """GET /api/search: q, machine, folder, agent, from, to, before (the last answer's `next`), limit."""
        one = lambda k: (q.get(k) or [''])[0]
        req = {'verb': 'search', 'q': one('q').strip(), 'agent': one('agent') or None, 'folder': one('folder')}
        if not req['q']:
            raise ValueError('Type a word to search for.')
        if len(req['q']) > 400:
            raise ValueError('That search is too long.')
        if req['agent'] not in (None, 'claude', 'codex', *fleet_mod.ACP):
            raise ValueError('Unknown search agent.')
        try:
            at, *last = one('before').split(',', 2)  # time, chat, computer: more chats can have that same time
            if last and not (len(last) == 2 and SID_RE.fullmatch(last[0])):
                raise ValueError
            for k, x in (('from', one('from')), ('to', one('to')), ('before', at)):
                if x:
                    req[k] = float(x)
                    if not math.isfinite(req[k]):
                        raise ValueError
            limit = req['limit'] = max(1, min(100, int(one('limit') or 30)))
        except ValueError:
            raise ValueError("from, to and limit are numbers, and before is the last answer's next")
        names = self._names(one('machine'))
        rows = {r['key']: r for r in self.browse.rows()}
        hide = self.started.hider()
        skip = {}
        for k, r in rows.items():
            if hide(k, r):
                skip.setdefault(r['machine'], []).append(r['sid'])
        got = self._ask(names, lambda n: dict(req, skip=skip.get(n) or [], **({'after': last[0], 'same': n > last[1]} if last else {})))
        for attempt in range(7):
            retry = []
            for name, (why, r) in got.items():
                if why or not r.get('more'):
                    continue
                extra = []
                for c in r.get('chats') or []:
                    if not isinstance(c, dict) or not isinstance(c.get('sid'), str):
                        continue
                    k = ck(name, c['sid'])
                    if rows.get(k) is None and hide(k, None):
                        extra.append(c['sid'])
                if extra:
                    known = set(skip.get(name, ()))
                    unseen = [s for s in extra if s not in known]
                    if not unseen or attempt == 6:
                        # A cursor from a slower computer could jump past this one's visible matches.
                        raise ValueError('Too many hidden matches. Add another word or search one computer.')
                    skip.setdefault(name, []).extend(unseen)
                    retry.append(name)
            if not retry:
                break
            got.update(self._ask(retry, lambda n: dict(req, limit=100, skip=skip.get(n) or [], **({'after': last[0], 'same': n > last[1]} if last else {}))))
        chats, missing, reading, total, more = [], [], [], 0, False
        for name, (why, r) in got.items():
            if why:
                missing.append(dict(self._who(name), why=why, text=SEARCH_WHY[why].format(self.app._label(name)),
                                    **({'error': r} if why == 'error' else {})))
                continue
            total, more = total + (r.get('total') or 0), more or bool(r.get('more'))
            if r.get('partial') or r.get('cut') or r.get('full'):
                reading.append(dict(self._who(name), **{k: r[k] for k in ('partial', 'left', 'files', 'cut', 'full') if r.get(k)}))
            for c in r.get('chats') or []:
                if not isinstance(c, dict) or not isinstance(c.get('sid'), str) or not isinstance(c.get('last'), (int, float)):
                    continue
                k = ck(name, c['sid'])
                row = rows.get(k)
                if row is None and hide(k, None):  # a chat this server has not listed yet
                    total -= 1
                    continue
                chats.append(dict(c, **self._who(name), key=k, **({f: row[f] for f in ('title', 'state', 'model') if row.get(f)} if row else {})))
        total = max(0, total)
        chats.sort(key=lambda c: (-c['last'], c['sid'], c['machine']))
        page = chats[:limit]
        more = more or len(chats) > limit
        return {'ok': True, 'chats': page, 'total': total, 'more': more,
                'next': '{last!r},{sid},{machine}'.format(**page[-1]) if more and page else None,
                'missing': missing, 'reading': reading}

    def index(self, body=None):
        """GET /api/search/index: how big each computer's index is. POST {machine, on}: off deletes it."""
        if body is not None and not isinstance(body.get('on'), bool):
            raise ValueError('on must be true or false')
        if body is not None and not isinstance(body.get('machine'), str):
            raise ValueError('name a computer')
        req = {'verb': 'search_index', **({} if body is None else {'on': body['on']})}
        got = self._ask(self._names(body['machine'] if body else None), lambda n: dict(req))
        out = []
        for name, (why, r) in got.items():
            if why and body is not None:
                raise ValueError(r if why == 'error' else SEARCH_WHY[why].format(self.app._label(name)))
            out.append(dict(self._who(name), **({'why': why, 'text': SEARCH_WHY[why].format(self.app._label(name))} if why else
                                                {k: r.get(k) for k in ('on', 'made', 'size', 'max', 'chats', 'messages')})))
        return {'ok': True, 'machines': out}


CODEX_STAND_IN = '000000000000'
CODEX_RUN_RE = re.compile(r'^[0-9a-f]{20}$')


def _unnamed(job):
    """A finished job whose Codex chat had no id of its own yet, only its run's."""
    return (isinstance(job, dict) and job.get('state') == 'done' and not job.get('sid')
            and isinstance(job.get('machine'), str) and bool(job['machine']) and job['machine'] != 'auto'
            and isinstance(job.get('bg_id'), str) and bool(CODEX_RUN_RE.fullmatch(job['bg_id'])))


def _codex_ids(machines):
    named, clash = {}, set()
    for m in machines:
        mname = m.get('name')
        if not isinstance(mname, str) or not mname:
            continue
        for s in (*(m.get('sessions') or ()), *(m.get('replaced') or ())):
            bg, sid = s.get('bg_id'), s.get('sid')
            if (s.get('agent') == 'codex' and isinstance(bg, str) and CODEX_RUN_RE.fullmatch(bg)
                    and isinstance(sid, str) and SID_RE.fullmatch(sid) and not sid.endswith('-' + CODEX_STAND_IN)):
                key = (mname, bg)
                if key in named and named[key] != sid:
                    clash.add(key)
                else:
                    named[key] = sid
    for key in clash:
        named.pop(key, None)
    return named


def _codex_id_moves(machines):
    out = []
    for (name, run), sid in _codex_ids(machines or ()).items():
        old_sid = f'{run[:8]}-{run[8:12]}-{run[12:16]}-{run[16:20]}-{CODEX_STAND_IN}'
        out.append((ck(name, old_sid), ck(name, sid)))
    return out


# ---- who started a chat
STARTED_BY = ('you', 'claude')
STARTED_KEEP = 6000       # chats whose starter is remembered (far past the chats the computers still list)
STARTED_FIRM = ('mark', 'job')  # the person's own word, or the request that started the chat: a thread follows these
STARTED_RACE = 30         # a chat born this long before a start request was written down may still be the one it starts
APP_ORIGINS = ('iPhone', 'Android', 'desktop')  # the apps name themselves; anything else on /api/new is a script
WAKE_TITLE = 'switchboard-wake'  # the helper's own promptless chat that wakes the Mac launcher


def needs_person(s):
    """A chat Claude started surfaces only while it is stopped at a prompt that only the person can answer (a
    permission, a question in the middle of a turn), was when it stopped by itself, or holds a message the person sent it. A question at the end
    of its reply is for whoever started it, as with a task a chat sent (notes.py)."""
    return (bool(s.get('held')) or s.get('status') == 'waiting' or s.get('activity') == 'held'
            or bool(s.get('at_prompt')) and s.get('activity') == 'needs'  # it stopped by itself at that prompt
            or any(isinstance(q, dict) and q.get('by') == 'switchboard' for q in s.get('asks') or []))  # the server asks (subchats.py)


class Started:
    """Who started each chat: 'you' (a person, in a Switchboard app, a terminal or the Claude app) or 'claude' (a
    script or an assistant: a bare API call, run_on from another chat, a headless run, the helper's own chats).
    Decided when the chat is first seen and kept in started.json: {"machine/sid": {by, src, at, why?}}.

    src says how firm the answer is. 'mark': the person said so. 'job': the request that started it said so.
    'thread': it carries on a chat that had this answer (Start fresh, Resume, Continue, compact). 'seen': worked
    out from what its computer reports. A firm answer anywhere up a chat's thread decides for the chats after it;
    a guess counts only for the chat it was made for, and is replaced once something firmer is known.

    With "Show all chats" off (prefs show_all_chats), apply() takes Claude's chats out of the list the apps get, so
    nothing counts or names them. They keep running, and one that needs the person is left in."""

    def __init__(self, app, threads, dispatch):
        self.app, self.threads, self.dispatch = app, threads, dispatch
        self.path = app.state_dir / 'started.json'
        self.lock = threading.Lock()
        self.d, self.mem = {}, durable.Memory(self.path, self._take)
        self._dirty = False
        self.mem.open()

    # ---- stored answers
    def _take(self, d, status):
        self.d = {k: v for k, v in (d or {}).items() if isinstance(v, dict)}

    def _kept_ones(self):  # caller holds lock
        if len(self.d) > STARTED_KEEP:
            self.d = dict(sorted(self.d.items(), key=lambda kv: -(kv[1].get('at') or 0))[:STARTED_KEEP - 500])
        return self.d

    def _save(self):  # caller holds lock
        try:
            self.mem.save(self._kept_ones())
            self._dirty = False
        except OSError:
            log('could not save started.json')

    def put(self, k, by, src, why=None, save=True):
        """Write an answer down. A guess never replaces a firmer one. True when something changed. Dropped while
        started.json would not open: it is worked out again at the next look, and flush() reads the jobs again."""
        with self.lock:
            if by not in STARTED_BY or not self.mem.open() or not self._put(k, by, src, why):
                return False
            self._dirty = True
            if save:
                self._save()
        return True

    def _put(self, k, by, src, why=None):  # caller holds lock
        was = self.d.get(k) or {}
        rank = lambda x: STARTED_FIRM.index(x) if x in STARTED_FIRM else len(STARTED_FIRM)
        if rank(src) > rank(was.get('src')):
            return False  # the person's word stands over a start request, and either over a guess
        if was.get('by') == by and was.get('src') == src:
            return False
        rec = {'by': by, 'src': src, 'at': self.app.clock()}
        if why:
            rec['why'] = str(why)[:40]
        self.d[k] = rec
        return True

    def flush(self):
        with self.lock:
            again = self.mem.open() and self.mem.late
            self.mem.late = self.mem.late and not again
            if self._dirty:
                self._save()
        if again:
            self.backfill()  # what jobs said meanwhile

    def show_all(self):
        try:
            return self.app.prefs().get('show_all_chats') is True
        except Exception:
            return True  # the setting cannot be read: nothing is hidden on a guess

    # ---- what a start request says
    @staticmethod
    def job_by(job):
        """Who a start job's chat is started by, or None when the job does not say."""
        plan = job.get('plan') or {}
        if job.get('kind') != 'start':
            return None
        if plan.get('by') in STARTED_BY:
            return plan['by']
        if plan.get('sent'):  # run_on from another chat
            return 'claude'
        origin = (plan.get('req') or {}).get('origin')
        if origin in APP_ORIGINS:
            return 'you'
        return 'claude' if origin == 'web' else None  # no app named itself: a bare API call (on record before 0.9.12 too)

    def job_done(self, job):
        by = self.job_by(job)
        if (job.get('plan') or {}).get('sent'):
            return  # run_on: the task's origin says it (and "This is my chat now" takes it back)
        if by and job.get('state') == 'done' and isinstance(job.get('sid'), str) and isinstance(job.get('machine'), str):
            if self.put(ck(job['machine'], job['sid']), by, 'job', 'api' if by == 'claude' else 'app'):
                self.app.bump()

    def backfill(self):
        """Start jobs still on record from before answers were kept (the server remembers a job for an hour)."""
        with self.app.jobs_lock:
            jobs = [dict(j) for j in self.app.jobs.values() if isinstance(j, dict)]
        for j in jobs:
            by = self.job_by(j)
            if (by and not (j.get('plan') or {}).get('sent') and j.get('state') == 'done' and isinstance(j.get('sid'), str)
                    and isinstance(j.get('machine'), str) and ck(j['machine'], j['sid']) not in self.d):
                self.put(ck(j['machine'], j['sid']), by, 'job', 'api' if by == 'claude' else 'app', save=False)
        self.flush()

    def _starting(self, name, s):
        """A start that Claude asked for is on its way to this computer and this chat appeared since: very likely its
        chat. Held back as Claude's, and not written down, until the job says which chat it made."""
        try:
            with self.app.jobs_lock:
                jobs = [dict(j) for j in self.app.jobs.values() if j.get('kind') == 'start' and j.get('machine') in (name, 'auto')]
        except Exception:
            return False
        if s.get('bg_id') and any(_unnamed(j) and j['bg_id'] == s['bg_id'] and self.job_by(j) == 'claude' for j in jobs):
            return True  # started, and not yet named by Codex
        jobs = [j for j in jobs if j.get('state') not in ('done', 'error')]
        born = s.get('started') or s.get('mtime') or 0
        return any(self.job_by(j) == 'claude' and born >= (j.get('created') or 0) - STARTED_RACE for j in jobs)

    # ---- the answer for one chat
    @staticmethod
    def guess(s):
        """(by, why) from what a chat's computer reports about it. Only signs that leave no doubt say 'claude': hiding
        a person's own chat is the worse mistake."""
        spawn = s.get('spawn')
        if isinstance(spawn, str) and spawn:
            return 'claude', spawn  # the helper saw a headless run, its own wake chat or a subagent's transcript
        if s.get('script') is True:
            return 'claude', 'sdk'
        if ' '.join(str(s.get('title') or '').split()) == WAKE_TITLE:
            return 'claude', 'wake'
        if s.get('sent'):  # named "(for <a computer>)" by run_on before origins were kept
            return 'claude', 'sent'
        return 'you', None

    def _threads(self):
        parents = self.dispatch._parents()
        with self.dispatch.lock:
            return parents, dict(self.dispatch.o)

    def resolve(self, k, s=None, ctx=None, keep=True):
        """'you' or 'claude' for the chat with key k. s: its row, when there is one. ctx: _threads(), when the caller
        asks about many chats. keep: write a new answer down (flush() saves it)."""
        parents, origins = ctx or self._threads()
        d = self.d
        seen, cur = set(), k
        while True:
            seen.add(cur)
            rec = d.get(cur) or {}
            if rec.get('src') in STARTED_FIRM and rec.get('by') in STARTED_BY:
                return self._kept(k, cur, rec['by'], keep)
            o = self.dispatch.subs.links.get(cur) if self.dispatch.subs else None
            if o:  # a sub-chat (its link is kept, so the answer needn't be)
                return 'chat' if o['by'] == 'chat' else 'you'
            o = origins.get(cur)
            if o:  # a task a chat sent, unless the person took it over
                return self._kept(k, cur, 'you' if o.get('mine') else 'claude', keep)
            up = parents.get(cur)
            if not up or up[1] not in ORIGIN_LINKS or up[0] in seen:
                break
            cur = up[0]
        rec = d.get(cur) or {}
        if cur != k:  # the first chat of its thread decides, by what was worked out for it
            by = rec.get('by') if rec.get('by') in STARTED_BY else self.guess(self.threads.chats.get(cur) or {})[0]
            return self._kept(k, cur, by, keep)
        by, why = self.guess(s or self.threads.chats.get(k) or {})
        if rec.get('by') in STARTED_BY and not (rec.get('src') == 'seen' and rec['by'] == 'you' and by == 'claude'):
            return rec['by']  # decided before; a guess of 'you' still yields to a sure sign that came later
        if by == 'you' and s is not None and self._starting(k.split('/', 1)[0], s):
            return 'claude'
        if keep and s is not None:
            self.put(k, by, 'seen', why, save=False)
        return by

    def _kept(self, k, at, by, keep):
        """An answer that came from further up the thread stays with the chat, should the thread be forgotten."""
        if keep and at != k:
            self.put(k, by, 'thread', save=False)
        return by

    def mark(self, k, by):
        """The person says who started this chat. The chats it carries on from say the same from here on."""
        if by not in STARTED_BY:
            raise ValueError('by is "you" or "claude"')
        parents = self.dispatch._parents()
        with self.lock, self.mem.change(self._kept_ones):
            seen, cur = set(), k
            while cur not in seen:
                seen.add(cur)
                self._put(cur, by, 'mark')
                up = parents.get(cur)
                if not up or up[1] not in ORIGIN_LINKS:
                    break
                cur = up[0]
        self._dirty = False
        return by

    # ---- the list the apps get
    def hider(self, show=None):
        """hide(key, row=None): is this chat left out of everything the apps list? Never one that needs the person,
        except master job workers which stay off the board, counts, tabs, and search unless the job is opened."""
        master = getattr(self, 'master', None)
        if self.show_all() if show is None else show:
            return (lambda k, s=None: master.is_worker(k)) if master else (lambda k, s=None: False)
        ctx = self._threads()
        held = lambda k: self.app.guard.held(*k.split('/', 1))  # the guard's word: a list not yet overlaid lacks it
        return lambda k, s=None: (bool(master and master.is_worker(k))
                                  or (self.resolve(k, s, ctx, keep=False) == 'claude'
                                      and not (s is not None and (needs_person(s) or held(k)))))

    def migrate_codex(self, machines):
        """Move who-started-this entries saved under a Codex stand-in id to the real chat id once it arrives."""
        pairs = _codex_id_moves(machines)
        if not pairs:
            return
        with self.lock:
            if not self.mem.open():
                return
            changed = False
            for old_key, new_key in pairs:
                rec = self.d.get(old_key)
                if not isinstance(rec, dict) or rec.get('by') not in STARTED_BY:
                    continue
                if self._put(new_key, rec['by'], rec.get('src') or 'seen', rec.get('why')):
                    changed = True
                del self.d[old_key]
                changed = True
            if changed:
                self._dirty = True
                self._save()

    def apply(self, snap, show=None):
        """Every row says who started it (started_by). Unless all chats are shown, Claude's leave the list here,
        before anything is counted or decorated from it; one that needs the person stays. Master job workers always
        stay off the board until the job is opened."""
        self.migrate_codex(snap.get('machines') or ())
        show = self.show_all() if show is None else show
        master = getattr(self, 'master', None)
        try:
            self.dispatch.mark(snap['machines'])  # the old "(for <a computer>)" names count as sent
        except Exception:
            log('started: could not mark sent tasks: ' + traceback.format_exc(limit=1))
        ctx = self._threads()
        for m in snap['machines']:
            for part in ('sessions', 'replaced'):
                rows = []
                for s in m.get(part) or []:
                    k = ck(m['name'], s['sid']) if isinstance(s.get('sid'), str) else None
                    if k and master and master.is_worker(k):
                        continue
                    if k:
                        s['started_by'] = self.resolve(k, s, ctx)
                    if show or s.get('started_by') != 'claude' or (part == 'sessions' and needs_person(s)):
                        rows.append(s)
                if part in m:
                    m[part] = rows
        try:
            if master:
                master.mark_escalated(snap['machines'])
        except Exception:
            log('started: could not mark master escalated questions: ' + traceback.format_exc(limit=1))
        try:
            if self.dispatch.subs:
                self.dispatch.subs.mark(snap['machines'])
        except Exception:
            log('started: could not mark sub-chats: ' + traceback.format_exc(limit=1))
        try:
            if self.dispatch.todo:
                self.dispatch.todo.mark(snap['machines'])
        except Exception:
            log('started: could not mark checklists: ' + traceback.format_exc(limit=1))
        self.flush()
        return snap


class Features:
    ACTIONS = ('keep', 'link', 'unlink', 'rename', 'star', 'chat_icon', 'adopt', 'mark')

    def __init__(self, app, cfg_dir, http_error):
        self.app, self.cfg_dir, self.HttpError = app, Path(cfg_dir), http_error
        self._told = None  # told_since
        self.reaper = Reaper(app, self.cfg_dir / 'reaper.json')
        self.wakes = sleep_mod.Wakes(app, http_error)
        self.threads = Threads(app)
        self.auto = Auto(app, self.cfg_dir / 'caps.json', http_error)
        self.dispatch = Dispatch(app, self.auto, http_error)
        self.later = later_mod.Later(app, http_error)
        self.dispatch.threads, self.dispatch.reaper, self.dispatch.later = self.threads, self.reaper, self.later
        self.later.dispatch = self.dispatch
        self.subs = self.dispatch.subs = self.threads.subs = subchats_mod.SubChats(app, self.dispatch, http_error, log)
        self.todo = self.dispatch.todo = todo_mod.Todo(app, self.dispatch, self.subs, http_error, log)
        self.master = master_mod.MasterJobs(app, http_error, log)
        self.started = Started(app, self.threads, self.dispatch)
        self.started.master = self.master
        if hasattr(app.fleet, 'asked'):
            app.fleet.asked = self.reaper.asked
        if hasattr(app.fleet, 'hider'):
            app.fleet.hider = self.started.hider  # the counts on the widgets and the top line leave hidden chats out
        self.browse = Browse(app, self.threads)
        self.search = Search(app, self.browse, self.started)
        self.library = library_mod.Library(app, http_error)
        self.syncfiles = syncfiles_mod.SharedFiles(app, http_error)
        self.projects = projects_mod.Projects(app, self.cfg_dir, http_error)
        self.stars = self.dispatch.stars = Stars(self.cfg_dir / 'stars.json', self.threads)
        self.groups = Groups(self.cfg_dir / 'groups.json', http_error)
        self.budget = budget_mod.Budget(app, self.cfg_dir, http_error)
        self.changes = changes_mod.Changes(app, self.cfg_dir, http_error, lambda: self.started.hider())
        self.limit_switch = limit_switch_mod.LimitSwitch(app, http_error)
        self.activity = activity_mod.Activity(app, http_error)
        self.workspace = workspace_mod.Workspace(app, self.cfg_dir, http_error)
        self.prep = prep_mod.Prep(app, self.cfg_dir, http_error)
        self.failover = failover_mod.Failover(app, self.cfg_dir, http_error)
        self.switches = modelswitch_mod.ModelSwitches(app, self.cfg_dir, http_error)
        if not app.options().get(OWN_CODEX):  # turned off just before the server stopped
            self.forget_own_codex()
        self.budget_lock = threading.Lock()
        self.budgets, self._http_error = {}, http_error  # each other Claude Code account's own budget (budget_for)
        if hasattr(app.fleet, 'budget_view'):
            app.fleet.budget_view = self.budget.agent_view  # every poll carries it to the agents' hooks
            app.fleet.budget_views = lambda ids: {a: self.budget_for(a).agent_view() for a in ids}

    def forget_own_codex(self):
        """setup_own_codex is off: what is kept here of the chats in the user's own ~/.codex goes, for every computer."""
        for part in (self.browse, self.threads):
            try:
                part.forget_own_codex()
            except Exception:
                log('could not forget own Codex chats: ' + traceback.format_exc(limit=1))

    def after_poll(self):
        try:
            self.failover.reconnect()
        except Exception:
            log('Could not confirm push protection on reconnect.')
        try:
            self.later.tick()
        except Exception:
            log('queue failed: ' + traceback.format_exc())
        try:
            self.threads.observe(self.app.fleet.snapshot()['machines'])
        except Exception:
            log('threads failed: ' + traceback.format_exc())
        try:
            self.subs.catch_up()
            self.subs.ask_lost()
        except Exception:
            log('sub-chats failed: ' + traceback.format_exc())
        try:  # who started each chat is decided when it is first listed, whether or not an app is looking
            snap = self.app.fleet.snapshot()
            self._late_ids(snap['machines'])
            self.reaper.migrate_codex(snap['machines'])
            self.started.apply(snap, show=True)
        except Exception:
            log('started failed: ' + traceback.format_exc())
        self.reaper.run()
        try:
            self._refresh_inventory()
        except Exception:
            log('computer inventory failed: ' + traceback.format_exc())
        try:
            self.browse.refresh_all()
        except Exception:
            log('browse failed: ' + traceback.format_exc())
        try:
            self.library.after_poll()
        except Exception:
            log('library failed: ' + traceback.format_exc())
        self.budget.after_poll()
        for aid in (self.app.fleet.account_ids()[1:] if hasattr(self.app.fleet, 'account_ids') else ()):
            self.budget_for(aid).after_poll()  # each account's hard limit stops only its own chats
        try:
            self.dispatch.after_poll()
            self.later.tick()  # a task that just ended makes room for the next in line
        except Exception:
            log('sent tasks failed: ' + traceback.format_exc())
        try:
            self.subs.collect_up()
            self.subs.deliver_up()
        except Exception:
            log('sub-chat upward delivery failed: ' + traceback.format_exc())
        try:
            self.changes.after_poll()
        except Exception:
            log('pull requests failed: ' + traceback.format_exc())
        try:
            self.master.after_poll()
        except Exception:
            log('master jobs failed: ' + traceback.format_exc())
        try:
            self.activity.observe(self.app.fleet.snapshot()['machines'])
            with self.dispatch.lock:
                sent_recs = {k: dict(v) for k, v in self.dispatch.d.items()}
            self.activity.observe_sent(sent_recs)
        except Exception:
            log('activity failed: ' + traceback.format_exc())
        try:
            self.failover.after_poll()
        except Exception:
            log('failover failed: ' + traceback.format_exc())
        try:
            self.switches.after_poll()
        except Exception:
            log('model switches failed: ' + traceback.format_exc())

    def _refresh_inventory(self):
        # Both readers only inspect names, online state and folder names.
        # No derived chat state or per-session copy is needed for either.
        machines = self.app.fleet._machine_snap()
        for service, label in ((self.auto, 'caps'), (self.projects, 'projects')):
            try:
                service.refresh(machines)
            except Exception:
                log(label + ' failed: ' + traceback.format_exc())

    def decorate(self, snap):
        for m in snap['machines']:  # the fleet's stored rows stay as the machines sent them
            m['replaced'] = [dict(r) for r in m.get('replaced') or []]
            for s in m.get('sessions') or []:
                s.pop('project_png', None)
                s.pop('chat_icon', None)
        # stars, groups and who sent a chat after threads: they follow a thread. Stars before the cleanup card: it
        # never offers a starred chat
        for part in (self.threads, self.stars, self.reaper, self.auto, self.projects, self.library, self.groups, self.budget, self.dispatch, self.later, self.changes, self.master, self.activity, self.failover, self.switches):
            try:
                part.decorate(snap)
            except Exception:
                log('decorate failed: ' + traceback.format_exc())
        return snap

    def get(self, path, query=None):
        query = query or {}
        if path.startswith('/api/library'):
            return self.library.get(path, query)
        if path == '/api/shared_files' or path == '/api/project_notes':
            return self.syncfiles.get(path, query)
        if path in ('/api/cleanup', '/api/reaper'):
            return self.reaper.report()
        if path in ('/api/projects', '/api/projects/status'):
            return self.projects.get(path, query)
        if path == '/api/prep':
            return self.prep.get(query)
        if path == '/api/failover':
            return self.failover.get(query)
        if path == '/api/groups':
            return {'ok': True, 'groups': self.groups.all()}
        if path == '/api/budget':
            return self.budget_for(self.account_arg((query.get('account') or [None])[0])).view()
        m = re.fullmatch(r'/api/thread/([a-z0-9]+)/([0-9a-f-]{36})', path)
        if m:
            self.app._machine(m.group(1))
            r = self.threads.thread(m.group(1), m.group(2))
            if not r:
                raise self.HttpError(404, "Switchboard hasn't seen that chat.")
            return r
        if path == '/api/chats':
            ex = (query.get('exclude') or [''])[0]
            hide = self.started.hider()
            found = self.threads.search((query.get('q') or [''])[0][:200], ex or None, limit=200)
            return {'ok': True, 'chats': [c for c in found if not hide(ck(c['machine'], c['sid']))][:40]}
        if path == '/api/caps':
            return self.auto.all()
        if path in ('/api/search', '/api/search/index'):
            self.browse.refresh_all()  # in the background: titles and who started each chat
            try:
                return self.search.query(query) if path == '/api/search' else self.search.index()
            except ValueError as e:
                raise self.HttpError(400, str(e))
        if path == '/api/browse':
            with self.browse.lock:  # a refresh writes it from its own thread
                empty = not any(v.get('rows') for v in self.browse.idx.values())
            if empty:
                self.browse.refresh_all(wait=8)  # the first look: give the machines a moment
            else:
                self.browse.refresh_all()  # in the background; this answer uses what is indexed
            try:
                return self.browse.query(query)
            except ValueError as e:
                raise self.HttpError(400, str(e))
        m = re.fullmatch(r'/api/summary/([a-z0-9]+)/([0-9a-f-]{36})', path)
        if m:
            return self.app._call(self.app._machine(m.group(1)), {'verb': 'summary', 'sid': m.group(2)}, timeout=30)
        if path.startswith(('/api/changes/', '/api/pr/')):
            return self.changes.get(path, query)
        if path == '/api/todo':
            return self.todo.all()
        m = re.fullmatch(r'/api/todo/([a-z0-9]+)/([0-9a-f-]{36})', path)
        if m:
            return self.todo.one(m.group(1), m.group(2))
        if path == '/api/later':
            return {'ok': True, 'items': self.later.all()}
        if path == '/api/schedules':
            return {'ok': True, 'schedules': self.later.schedules.all(), 'tz': self.later.schedules._default_tz()}
        m = re.fullmatch(r'/api/schedules/(sch-[0-9a-f]{12})', path)
        if m:
            return self.later.schedules.get(m.group(1))
        if path == '/api/limit-switch':
            one_q = lambda k: (query.get(k) or [None])[0]
            return self.limit_switch.options(one_q('machine'), one_q('sid'))
        if path == '/api/activity':
            return self.activity.view()
        m = re.fullmatch(r'/api/later/(q-[0-9a-f]{12})', path)
        if m:
            return self.later.get(m.group(1))
        one = lambda k: (query.get(k) or [None])[0]
        if path == '/api/dispatch':
            return self.dispatch.sent.all({'machine': one('machine'), 'sid': one('sid')} if 'machine' in query or 'sid' in query else None)
        m = re.fullmatch(r'/api/dispatch/(d-[0-9a-f]{12})', path)
        if m:
            return self.dispatch.status(m.group(1), {'machine': one('machine'), 'sid': one('sid')})
        m = re.fullmatch(r'/api/remote_run/(r-[0-9a-f]{12})', path)
        if m:
            return self.workspace.poll_remote_run(m.group(1), query)
        m = re.fullmatch(r'/api/remote_run/(r-[0-9a-f]{12})/file', path)
        if m:
            return self.workspace.fetch_remote_file(m.group(1), query)
        if path == '/api/master':
            return self.master.list_jobs()
        m = re.fullmatch(r'/api/master/(m-[0-9a-f]{12})', path)
        if m:
            return self.master.get_job(m.group(1))
        return None

    def post(self, path, body, origin='web', peer=None, ua=''):
        if path.startswith('/api/library/'):
            return self.library.post(path, body)
        if path.startswith('/api/shared_files/'):
            if path == '/api/shared_files/note' and body.get('by') in ('chat', 'subchat', 'claude'):
                raise self.HttpError(403, 'Review project notes in the Switchboard app.')
            return self.syncfiles.post(path, body, origin)
        if path == '/api/route':
            prompt, folder = body.get('prompt') or '', body.get('folder') or ''
            if not isinstance(prompt, str) or not isinstance(folder, str):
                raise self.HttpError(400, 'prompt and folder are text')
            cm = body.get('chrome_machine') if isinstance(body.get('chrome_machine'), str) else None
            ag = body.get('agent') if isinstance(body.get('agent'), str) else None
            ac = body.get('account') if isinstance(body.get('account'), str) else None
            return self.auto.route(prompt, folder, rules_only=body.get('rules') is True, chrome=body.get('chrome') is True,
                                   chrome_machine=cm, account=ac, agent=ag)
        if path == '/api/later':
            return self.later.post(body)
        if path == '/api/schedules':
            return self.later.schedules.post(body, origin=origin)
        if path == '/api/limit-switch':
            return self.limit_switch.post(body, origin=origin, peer=peer)
        if path == '/api/activity':
            return self.activity.post(body)
        if path == '/api/dispatch':
            return self.dispatch.start(body)
        if path in ('/api/todo', '/api/todo/private'):
            return self.todo.act(body)
        if path == '/api/todo/send':
            return {'ok': True, 'state': 'none'}  # Legacy clients. Never dispatch.
        if path == '/api/todo/agent':  # user_todo, from a chat
            return self.todo.agent(body)
        if path == '/api/chat-evidence':
            self.app._by_person(origin)
            if self.app._non_person_sender(body, origin, ua) is True:
                raise self.HttpError(403, 'Only a person can change this, in the Switchboard app.')
            return self.changes.evidence(body)
        if path == '/api/subchats':  # start_chat, from a chat
            return self.subs.start(body)
        if path == '/api/subchats/tell_parent':  # tell_parent, from a sub-chat
            return self.subs.tell_parent(body)
        if path == '/api/subchats/decline/clear':  # take back a 'Don't start' decision (#655)
            return self.subs.clear_decline(body, origin=origin)
        m = re.fullmatch(r'/api/subchats/(d-[0-9a-f]{12})/tell', path)
        if m:
            return self.subs.tell(m.group(1), body)
        if path == '/api/pr':
            if 'watch_action' in body:
                if origin not in APP_ORIGINS or self.app._non_person_sender(body, origin, ua):
                    raise self.HttpError(403, 'Use the app to watch a pull request.')
                return self.changes.watch_action(body, origin, peer)
            return self.changes.open_pr(body)
        m = re.fullmatch(r'/api/dispatch/(d-[0-9a-f]{12})/pass_on', path)
        if m:
            return self.dispatch.pass_on(m.group(1), body.get('from'))
        m = re.fullmatch(r'/api/dispatch/(d-[0-9a-f]{12})/stop', path)
        if m:
            return self.dispatch.sent.stop(m.group(1), body.get('from'))
        if path == '/api/wake':
            return self.wakes.post(body)
        if path == '/api/cleanup':
            return self.cleanup(body)
        if path == '/api/tabs':
            try:
                return {'ok': True, 'tabs': self.reaper.set_tabs(body.get('device'), body.get('tabs'), body.get('drafts'))}
            except ValueError as e:
                raise self.HttpError(400, str(e))
        if path == '/api/search/index':
            try:
                return self.search.index(body)
            except ValueError as e:
                raise self.HttpError(400, str(e))
        if path == '/api/projects':
            if body.get('op') == 'auto' and (origin not in APP_ORIGINS or self.app._non_person_sender(body, origin, ua)):
                raise self.HttpError(403, 'Choose the project computer in Settings > Projects.')
            return self.projects.post(path, body)
        if path == '/api/prep':
            return self.prep.post(body, origin=origin)
        if path == '/api/failover':
            if body.get('op') == 'resolve' and self.app._non_person_sender(body, origin, ua):
                raise self.HttpError(403, 'Only a person can choose a copy.')
            return self.failover.post(body, origin=origin)
        if path == '/api/model_switch':
            return self.switches.post(body, origin=origin)
        if path == '/api/continue/preview':
            return self.workspace.preview_continue(body)
        if path == '/api/remote_run':
            return self.workspace.start_remote_run(body)
        m = re.fullmatch(r'/api/remote_run/(r-[0-9a-f]{12})/stop', path)
        if m:
            return self.workspace.stop_remote_run(m.group(1), body)
        if path == '/api/groups':
            out = self.groups.op(body)
            self.app.bump()
            return out
        if path == '/api/budget':
            body = dict(body)
            return self.budget_for(self.account_arg(body.pop('account', None))).op(body)
        if path.startswith('/api/master') and path not in ('/api/master/tool', '/api/master/estimate'):
            self.app._by_person('chat' if self.app._non_person_sender(body, origin, ua) else origin)
        if path == '/api/master/estimate':
            return self.master.estimate(body)
        if path == '/api/master':
            return self.master.create(body)
        if path == '/api/master/tool':
            return self.master.tool(body)
        m = re.fullmatch(r'/api/master/(m-[0-9a-f]{12})/(pause|resume|stop|replace_master|limits|answer|checks)', path)
        if m:
            jid, act = m.group(1), m.group(2)
            if act == 'pause':
                return self.master.pause(jid)
            if act == 'resume':
                return self.master.resume(jid)
            if act == 'stop':
                return self.master.stop(jid)
            if act == 'checks':
                if body.get('action') == 'inspect_conflict':
                    if self.app._non_person_sender(body, origin, ua):
                        raise self.HttpError(403, 'Open the job in the app to compare the copies.')
                    return self.master.inspect_conflict(jid, body.get('merge'))
                return self.master.action(jid, body)
            if act == 'replace_master':
                return self.master.replace_master(jid, body)
            if act == 'limits':
                return self.master.update_limits(jid, body)
            if act == 'answer':
                return self.master.answer_escalated(jid, body)
        return None

    def budget_for(self, aid):
        """The budget of one Claude Code account (the default one's is self.budget)."""
        if aid in (None, ACCOUNT_DEFAULT):
            return self.budget
        with self.budget_lock:
            b = self.budgets.get(aid)
            if b is None:
                b = self.budgets[aid] = budget_mod.Budget(self.app, self.cfg_dir, self._http_error, account=aid)
            return b

    def account_arg(self, aid):
        """An account a request names: one a machine reported, else 404. None: the default one."""
        if aid in (None, '', ACCOUNT_DEFAULT):
            return ACCOUNT_DEFAULT
        ids = self.app.fleet.account_ids() if hasattr(self.app.fleet, 'account_ids') else [ACCOUNT_DEFAULT]
        if not isinstance(aid, str) or aid not in ids:
            raise self.HttpError(404, 'No computer has that account.')
        return aid

    def cleanup(self, body):
        """The cleanup card: {action: 'stop', items: [{machine, sid} | {machine, pid}]} or {action: 'keep', machine,
        sid | pid} (never suggest it again)."""
        act = body.get('action')
        try:
            if act == 'stop':
                items = body.get('items')
                if not isinstance(items, list) or not items:
                    raise ValueError('nothing to stop')
                for it in items:
                    if isinstance(it, dict):
                        self.app._machine(it.get('machine') if isinstance(it.get('machine'), str) else '')
                return self._stop_checked(items, body.get('when'))
            if act == 'keep':
                name = self.app._machine(body.get('machine') if isinstance(body.get('machine'), str) else '')
                sid, pid = body.get('sid'), body.get('pid')
                if isinstance(sid, str) and SID_RE.fullmatch(sid):
                    return {'ok': True, 'keep': self.reaper.set_keep(name, sid, True)}
                if isinstance(pid, int) and pid > 1:
                    return {'ok': True, 'keep': self.reaper.set_keep(name, f'pid:{pid}', True)}
                raise ValueError('keep needs a session id or a process id')
        except ValueError as e:
            raise self.HttpError(400, str(e))
        raise self.HttpError(400, 'unknown cleanup action')

    def _stop_checked(self, items, when):
        """Stop, but never cut off a chat's subagents, background commands or reply without asking: with no `when`,
        busy chats come back as need 'busy'; 'idle' stops the rest now and queues those until their work ends;
        'now' stops them all."""
        self.reaper.validate(items)
        busy = []
        if when != 'now':
            chats = [it for it in items if it.get('sid')]
            checks = self.reaper._batch(lambda it: self.app.busy(it['machine'], it['sid']), chats)
            busy = [(it, b) for it, b in zip(chats, checks) if b['live']]
        if busy and when != 'idle':
            n = len(busy)
            lead = busy[0][1]['summary'] if n == 1 else f'{n} of these chats still have work running.'
            return {'ok': False, 'need': 'busy', 'error': f'{lead} Stop them when the work finishes, or now, which cuts it off.',
                    'busy': [dict(b, machine=it['machine'], sid=it['sid'], title=self.app._title(it['machine'], it['sid']))
                             for it, b in busy]}
        later = {(it['machine'], it['sid']) for it, _ in busy}
        rest = [it for it in items if not (isinstance(it, dict) and (it.get('machine'), it.get('sid')) in later)]
        out = dict(self.reaper.stop(rest), ok=True) if rest else {'ok': True, 'stopped': [], 'skipped': [], 'failed': []}
        out['queued'] = []
        for m, sid in sorted(later):
            r = self.app._submit('stop', m, {'req': {'verb': 'stop', 'sid': sid}, 'wait_idle': True}, self.app._title(m, sid))
            out['queued'].append({'key': ck(m, sid), 'job': r['job']})
        return out

    def resolve_auto(self, jid, job):
        return self.auto.resolve_job(jid, job)

    def _target(self, body, name):
        sid = body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise self.HttpError(400, 'bad session id')
        return ck(name, sid)

    def action(self, name, verb, body):
        k = self._target(body, name)
        sid = k.split('/', 1)[1]
        if verb == 'keep':
            on = body.get('on')
            return {'ok': True, 'keep': self.reaper.set_keep(name, sid, on if isinstance(on, bool) else None)}
        if verb == 'mark':  # who started this chat, when Switchboard guessed wrong: {by: "you" | "claude"}
            try:
                by = self.started.mark(k, body.get('by'))
            except ValueError as e:
                raise self.HttpError(400, str(e))
            self.app.bump()
            return {'ok': True, 'started_by': by}
        if verb == 'adopt':  # a task a chat sent becomes the person's own chat (on), or goes back (off)
            return {'ok': True, 'mine': self.dispatch.adopt(k, body.get('on') is not False)}
        if verb == 'chat_icon':
            return {'ok': True}
        if verb == 'star':  # a favorite: the chat and every later part of its thread
            on = body.get('on')
            t = self.threads.thread(name, sid) or {}
            others = [c.get('sid') for c in t.get('chats') or []]
            return {'ok': True, 'star': self.stars.set(sid, t.get('thread'), on if isinstance(on, bool) else None, others)}
        if verb == 'link':
            to = body.get('to') if isinstance(body.get('to'), dict) else {}
            target = self._target(to, self.app._machine(to.get('machine') if isinstance(to.get('machine'), str) else ''))
            try:
                self.threads.link(k, target)
            except ValueError as e:
                raise self.HttpError(400, str(e))
            return dict(self.threads.thread(name, sid), ok=True)
        if verb == 'rename':
            name_ = body.get('name')
            if isinstance(name_, str):  # an app offers the title it shows
                name_ = name_.removesuffix(chatnames.NOT_FOLLOWED)
            why = None if name_ == '' else chatnames.name_wrong(name_) if isinstance(name_, str) else 'empty'
            if why:
                raise self.HttpError(400, chatnames.NAME_ERRORS[why])
            name_ = nfc(name_)  # one way to write an accent, so a search finds it
            self.app.set_name(k, name_)
            note = None
            try:  # the machine keeps it too (and writes it into a stopped chat's transcript)
                self.app._call(name, {'verb': 'rename', 'sid': sid, 'name': name_}, timeout=20)
            except self.HttpError as e:
                has_any = 'any_name' in ((self.app.fleet.state.get(name) or {}).get('features') or [])
                if e.code == 400 and name_ and not has_any and not chatnames.old_name_ok(name_):
                    self.app.mark_name_refused(k, name_)
                    note = f'{self.app._label(name)} needs an update to take this chat name.'
                    log(f'rename refused on {name} (helper needs an update): {e}')
                else:
                    log(f'rename on {name}: {e}')
            except Exception as e:
                log(f'rename on {name}: {e}')
            self.app._refresh_soon(name, 0.5)
            return {'ok': True, 'name': name_, **({'note': note} if note else {})}
        if verb == 'unlink':
            if body.get('older') is True:
                self.threads.unlink_newer(k)
            else:
                self.threads.unlink(k)
            return dict(self.threads.thread(name, sid) or {'thread': sid, 'chats': []}, ok=True)
        raise self.HttpError(400, 'unknown action')

    def told_since(self):
        """Since when the queue and the sent tasks hear how jobs end: 0 is all along, None is not yet, because their files
        won't open. Jobs are remembered until then, and an hour more."""
        if self._told is None and self.dispatch._ready and self.later.mem.loaded:
            late = self.dispatch.mem.late or self.dispatch.omem.late or self.later.mem.late
            self._told = self.app.clock() if late else 0
        return self._told

    def _late_ids(self, machines):
        """A start can be over before Codex has named its chat (a slow computer): the job then has only the run's id.
        Once the chat is listed under that run, the job gets its id, and what goes by the id is saved after all."""
        jobs_open = getattr(self.app, 'jobs_open', None)
        if callable(jobs_open) and not jobs_open():
            return
        named = _codex_ids(machines)
        if not named:
            return
        with self.app.jobs_lock:
            if not any(_unnamed(j) for j in self.app.jobs.values()):
                return
            found = []
            for jid, j in self.app.jobs.items():
                sid = named.get((j.get('machine'), j.get('bg_id'))) if _unnamed(j) else None
                if sid:
                    j['sid'] = sid
                    found.append((jid, dict(j)))
            if found:
                self.app._jobs_save()
        for jid, j in found:
            for step in (
                lambda: self.library.job_done(j),
                lambda: self.dispatch.launched(jid, j),
                lambda: self.subs.job_done(j),
                lambda: self.later.late_id(jid, j['machine'], j.get('bg_id'), j['sid']),
                lambda: self.started.job_done(j),
                lambda: self.switches.job_done(j, jid=jid),
                lambda: self.activity.attach_sid(jid, j['machine'], j['sid'], title=j.get('title')),
                lambda: self._link(j),
            ):
                try:
                    step()
                except Exception:
                    log('late_id follow-up failed: ' + traceback.format_exc())
        if found:
            self.app.bump()

    def job_done(self, job, jid=None):
        """A server job finished: a fresh, resume or continue links the new chat to the one it came from, and the new
        chat keeps the tools it started with."""
        self.library.job_done(job)
        try:
            if jid:
                self.dispatch.launched(jid, job)
        except Exception:
            log('job_done failed: ' + traceback.format_exc())
        try:
            self.subs.job_done(job)
            if jid:
                self.subs.up_job_done(jid, job)
        except Exception:
            log('job_done failed: ' + traceback.format_exc())
        try:
            self.started.job_done(job)
        except Exception:
            log('job_done failed: ' + traceback.format_exc())
        try:
            self.switches.job_done(job, jid=jid)
        except Exception:
            log('model switch job_done failed: ' + traceback.format_exc())
        try:
            self.activity.record_job(job, jid=jid)
        except Exception:
            log('activity job_done failed: ' + traceback.format_exc())
        self._link(job)

    def _link(self, job):
        """The new chat of a finished job goes on from the chat it came from."""
        try:
            kind, plan = job.get('kind'), job.get('plan') or {}
            if job.get('state') != 'done' or not job.get('sid') or kind not in ('fresh', 'resume', 'continue', 'relaunch', 'message', 'compact', 'handover'):
                return
            if kind == 'continue':
                old = ck(plan.get('src'), plan.get('sid'))
                threading.Thread(target=self.projects.moved, daemon=True,
                                 args=(plan.get('src'), plan.get('src_folder'), plan.get('dst'), plan.get('folder'))).start()
            else:
                old = ck(job['machine'], (plan.get('req') or {}).get('sid'))
            new = ck(job['machine'], job['sid'])
            self.threads.record(new, old, {'fresh': 'fresh', 'resume': 'resumed', 'relaunch': 'resumed', 'message': 'resumed', 'continue': 'continued',
                                           'compact': 'compacted', 'handover': 'handover'}[kind])
        except Exception:
            log('job_done failed: ' + traceback.format_exc())
