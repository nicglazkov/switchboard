"""One message followed from the phone's request to Claude and back. Off unless its owner turns it on:

    python3 server/taptrace.py on        for 14 days, or until "off", which also deletes what was recorded here
    python3 server/taptrace.py last [n]  the newest messages, each as a timeline
    python3 server/taptrace.py show ID   one message, by the start of its tap or job id
    python3 server/taptrace.py today     what was slow, refused or stuck in the last 24 hours
    python3 server/taptrace.py bad [n]   each press of "This was bad" on the phone, with the two minutes before it

One JSON line a step in <state>/trace/, 7 days of at most 2 MB each, and on the chat's computer beside sb.log
(sb.py trace_log). A test build of the iPhone app (SB_TRACE) sends its own steps to POST /api/trace. Lines hold codes, ids and numbers, never words, titles, names, paths or addresses."""
import hashlib, json, math, re, sys, threading, time, uuid
from pathlib import Path

ON_FOR, DAYS, DAY_MAX = 14 * 86400, 7, 2 * 1024 * 1024
ID_RE = re.compile(r'[0-9a-f]{8,32}')
CODE_RE = re.compile(r'(s-)?[a-z0-9_]{1,40}')  # what a text value may look like: anything else is left out
PATHS = {'/api/message': 'message', '/api/answer': 'answer', '/api/new': 'new', '/api/upload': 'upload'}
VERBS = ('busy_send', 'resume', 'say', 'start', 'answer', 'fresh')
SLOW = {'message': 5, 'start': 15}  # seconds from request to done; 30 for the rest
WHY = (('answer the question', 'question_open'), ('asking something', 'question_open'), ('terminal input', 'text_box_not_clear'),
       ('previous message', 'behind_another_message'), ('is starting', 'chat_starting'), ('current reply', 'still_replying'),
       ('work in this chat', 'background_work'), ('come online', 'computer_offline'), ('reconnect', 'computer_offline'),
       ('another terminal', 'open_in_a_terminal'), ('its terminal', 'open_in_a_terminal'), ('helper update', 'old_helper'),
       ('Queued on', 'queued_on_computer'))
# What a phone may send: its requests are outside input, so a line has these steps and fields or it is left out.
PHONE_STEPS = ('tap', 'shown', 'bubble_shown', 'request_out', 'reply_in', 'job_seen', 'in_the_chat', 'answer_shown', 'to_terminal',
               'working_shown', 'working_gone', 'stall', 'went_offline', 'back_online', 'app_closed', 'app_opened', 'bad', 'given_back')
PHONE_KEYS = ('at', 'id', 'step', 'ms', 'code', 'what', 'why', 'job')
PHONE_MAX, PHONE_ROWS, BAD_FOR = 100_000, 500, 120  # bytes and lines of one request; seconds before "This was bad"
here = threading.local()  # .job: the job this thread is sending; .tap: the request it is answering


def clean(row):
    return {k: v for k, v in row.items() if CODE_RE.fullmatch(str(k)) and (
        isinstance(v, (bool, int, float)) or isinstance(v, str) and CODE_RE.fullmatch(v))}


def number(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool) and abs(v) < 1e12 and math.isfinite(v)


def from_phone(row):
    """One line of a phone as it is kept here, or None. Numbers and code words in the fields above, nothing else."""
    if not isinstance(row, dict) or row.get('step') not in PHONE_STEPS or not number(row.get('at')):
        return None
    if not isinstance(row.get('id'), str) or not ID_RE.fullmatch(row['id']):
        return None
    return {k: row[k] for k in PHONE_KEYS if k in row and (
        number(row[k]) if k in ('at', 'ms', 'code') else isinstance(row[k], str) and CODE_RE.fullmatch(row[k]))}


def why(note):
    return next((code for words, code in WHY if words in note), 'other') if note else None


class Trace:
    def __init__(self, state):
        self.dir, self.turns = Path(state) / 'trace', {}

    def on(self):
        try:
            return 0 <= time.time() - (self.dir / 'on').stat().st_mtime < ON_FOR
        except OSError:
            return False

    def add(self, id, step, **kw):
        """Never raises and never waits for anything but one short write: a message goes on without its trace."""
        self.put(dict(dict(at=round(time.time(), 3), where='server', id=id, step=step), **kw))

    def put(self, row):
        try:
            if self.on():
                self._write(clean(row))
        except Exception:
            pass

    def _write(self, row):
        f = self.dir / time.strftime('%Y%m%d.jsonl')
        if not f.exists():
            for old in sorted(self.dir.glob('*.jsonl'))[:-(DAYS - 1)]:
                old.unlink()
        elif f.stat().st_size > DAY_MAX:
            return
        with open(f, 'a', encoding='ascii') as out:
            out.write(json.dumps(row) + '\n')

    def request(self, path, tap, run):
        """A request from an app. `tap` is the id its app gave the tap; one without gets an id here."""
        if path not in PATHS or not self.on():
            return run()
        tap = tap if isinstance(tap, str) and ID_RE.fullmatch(tap) else uuid.uuid4().hex[:16]
        t, out, code = time.monotonic(), None, 500
        self.add(tap, 'request', what=PATHS[path])
        try:
            out = run()
            code = 200
            return out
        except Exception as e:
            code = getattr(e, 'code', 500)
            raise
        finally:
            out = out if isinstance(out, dict) else {}
            self.add(tap, 'reply', code=code, ms=round((time.monotonic() - t) * 1000), job=out.get('job'), need=out.get('need'))

    def phone(self, body):
        """POST /api/trace: {now: the phone's clock, lines: [...]}. How many of them were taken."""
        now, lines, took = body.get('now'), body.get('lines'), 0
        if not number(now) or not isinstance(lines, list) or len(lines) > PHONE_ROWS:
            return None
        ahead = round(now - time.time(), 3)
        for row in map(from_phone, lines):
            if row:
                self.put(dict(row, where='phone', ahead=ahead))
                took += 1
        return took

    def step(self, jid, job):
        said = job.get('attach_why') if job.get('step') == 'waiting' and job.get('attach_at') else None  # the helper's own word
        self.add(jid, 'job', what=job.get('kind'), state=job.get('step'), why=said or why(job.get('note')))

    def done(self, jid, job, chat):
        self.add(jid, 'job_done', what=job.get('kind'), result=job.get('state'), unclear=job.get('unclear'),
                 unsent=job.get('unsent'), need=job.get('need'), s=round(max(0, job['finished'] - job.get('created', job['finished'])), 3))
        if job.get('state') == 'done' and self.on():
            self._expect(chat, jid)

    def _expect(self, chat, jid):
        if (self.turns.get(chat) or {}).get('jid') != jid:
            if len(self.turns) > 200:
                self.turns.clear()
            self.turns[chat] = {'jid': jid, 'at': time.time(), 'read': False}

    def turn(self, chat, what):
        """Claude Code's own word, from its hooks, that a prompt went in (prompt), it is asking (wait) or it is done (stop).
        Followed until the first stop after a prompt."""
        t = self.turns.get(chat)
        if t and what in ('prompt', 'wait', 'stop', 'end'):
            if time.time() - t['at'] < 4 * 3600:
                self.add(t['jid'], 'claude_' + what)
            if what == 'prompt':
                t['read'] = True
            elif what == 'stop' and t['read']:
                self.turns.pop(chat, None)

    def call(self, name, req, run):
        """One call to a chat's computer: when it went out and came back here, and what the helper there wrote down."""
        jid = getattr(here, 'job', None)
        if not jid or req.get('verb') not in VERBS or not self.on():
            return run(req)
        t, r, kw = time.monotonic(), None, dict(verb=req['verb'], pc=hashlib.sha256(name.encode()).hexdigest()[:6])
        sent = round(time.time(), 3)
        if isinstance(req.get('sid'), str):
            self._expect((name, req['sid']), jid)  # its hook can speak before the helper answers
        try:
            r = run(dict(req, trace=jid))
            return r
        except Exception as e:
            kw['why'] = 'no_answer' if getattr(e, 'maybe_delivered', False) else 'not_reached'
            raise
        finally:
            r = r if isinstance(r, dict) else {}
            rows = r.pop('trace', None)
            self.add(jid, 'helper_call', sent=sent, ms=round((time.monotonic() - t) * 1000), ok=r.get('ok'),
                     result=r.get('delivery'), **kw)
            for row in rows[:20] if isinstance(rows, list) else ():
                if isinstance(row, dict) and isinstance(row.get('at'), (int, float)) and isinstance(row.get('step'), str):
                    self.put(dict(row, id=jid, where='helper', sent=sent, pc=kw['pc']))


def load(folder):
    """The rows, oldest first, each helper's clock moved onto the server's. For one call the helper's clock is off by the
    middle of its work there minus the middle of the call here (as NTP does it), wrong by at most half the travel time.
    A phone's clock is lined up by a request of the same tap that got its answer, else by when its lines came, which is a
    little less exact. A tap can have many requests and some lines are still on their way, so of all pairs the one that
    fits that second way best counts."""
    rows = []
    for f in sorted(Path(folder).glob('*.jsonl')):
        for line in f.read_text(encoding='ascii', errors='replace').splitlines():
            try:
                rows.append(json.loads(line))
            except ValueError:
                pass
    calls = {(r['id'], r['sent']): r['sent'] + r['ms'] / 2000 for r in rows if r['step'] == 'helper_call'}
    off = {(r['id'], r['sent']): r['at'] - r.get('ms', 0) / 2000 - calls[r['id'], r['sent']]
           for r in rows if r['step'] == 'helper_done' and (r['id'], r.get('sent')) in calls}
    mid = {}
    for r in rows:
        if r['step'] == 'reply' or r['step'] == 'reply_in' and 'code' in r:
            mid.setdefault((r['where'], r['id']), []).append(r['at'] - r.get('ms', 0) / 2000)
    for r in rows:
        if r['where'] == 'helper':
            r['at'] -= off.get((r['id'], r.get('sent')), 0)
        elif r['where'] == 'phone':
            ahead = r.pop('ahead', 0)
            pairs = [b - a for a in mid.get(('server', r['id']), ()) for b in mid.get(('phone', r['id']), ())]
            r['at'] -= min(pairs, key=lambda x: abs(x - ahead), default=ahead)
    return sorted(rows, key=lambda r: r['at'])


def trips(rows):
    """{job or tap id: its rows}: a tap's own lines go under the job it made, so two taps in one job stay together."""
    jobs, out = {r['id']: r['job'] for r in rows if r.get('job')}, {}
    for r in rows:
        out.setdefault(jobs.get(r['id'], r['id']), []).append(r)
    return out


def line(r, start):
    more = ' '.join(f'{k}={v}' for k, v in r.items() if k not in ('at', 'where', 'id', 'step', 'sent', 'ms', 'job', 'pc', 'ahead'))
    return f"{r['at'] - start:+9.3f} s  {r['where']:6}  {r['step']:12} {str(r['ms']) + ' ms' if 'ms' in r else '':>9}  {more}".rstrip()


def show(key, rows, wrong=''):
    print(f"\n{key}  {time.strftime('%Y-%m-%d %H:%M:%S', time.localtime(rows[0]['at']))}  {wrong}".rstrip())
    print('\n'.join(line(r, rows[0]['at']) for r in rows))


def bad(rows, now):
    """What was wrong with one message, in codes, or ''."""
    end = next((r for r in reversed(rows) if r['step'] == 'job_done'), None)
    begun, what = any(r['step'] == 'job' for r in rows), next((r['what'] for r in rows if 'what' in r and r['where'] == 'server'), '')
    no = [r.get('why') or 'later' for r in rows if r['step'] == 'helper_done' and r.get('result') not in (None, 'sent')]
    took = (end['at'] if end else now) - rows[0]['at']
    out = [] if end or not begun else ['not finished']
    if end and end.get('result') != 'done' or any(r.get('code', 200) >= 400 for r in rows):
        out.append('failed')
    if (end or begun) and took > SLOW.get(what, 30):
        out.append(f'{took:.0f} s')
    steps = {r['step'] for r in rows}
    if 'bubble_shown' in steps and not steps & {'request', 'reply', 'to_terminal', 'job'} and now - rows[0]['at'] > 10:
        out.append('never reached the server')
    out += [f"{r.get('what', 'page')} {r['ms'] / 1000:.1f} s on the phone" for r in rows if r['step'] == 'shown' and r.get('ms', 0) > 1000]
    out += [f"phone stood still {r['ms'] / 1000:.1f} s" for r in rows if r['step'] == 'stall' and r.get('ms', 0) > 500]
    out += ['"This was bad"'] * ('bad' in steps)
    return ', '.join(out + [f'refused {no.count(w)}x {w}' for w in sorted(set(no))])


def main(argv, folder):
    cmd = argv[0] if argv else ''
    if cmd == 'on':
        folder.mkdir(parents=True, exist_ok=True)
        folder.chmod(0o700)
        (folder / 'on').write_text('', encoding='utf-8')
        print('On for 14 days.')
    elif cmd == 'off':
        for f in [folder / 'on', *folder.glob('*.jsonl')]:
            if f.exists():
                f.unlink()
        print('Off. The records on this computer are deleted.')
    elif cmd == 'bad':
        rows = load(folder)
        for press in [r for r in rows if r['step'] == 'bad'][-(int(argv[1]) if len(argv) > 1 else 1):]:
            near = {r['id'] for r in rows if press['at'] - BAD_FOR <= r['at'] <= press['at'] + 2}
            found = {k: v for k, v in trips(rows).items() if any(r['id'] in near for r in v)}
            print(f"\n\"This was bad\" at {time.strftime('%Y-%m-%d %H:%M:%S', time.localtime(press['at']))}")
            for k, v in sorted(found.items(), key=lambda x: x[1][0]['at']):
                if v != [press]:
                    show(k, v, bad(v, press['at']))
    elif cmd in ('last', 'show', 'today'):
        found = trips(load(folder))
        if cmd == 'show':
            want = argv[1] if len(argv) > 1 else '-'
            found = {k: v for k, v in found.items() if any(r['id'].startswith(want) for r in v)}
        if cmd == 'today':
            now = time.time()
            for k, v in found.items():
                if v[0]['at'] > now - 86400 and bad(v, now):
                    print(f"{time.strftime('%H:%M:%S', time.localtime(v[0]['at']))}  {k}  {bad(v, now)}")
            return 0
        n = int(argv[1]) if cmd == 'last' and len(argv) > 1 else 1 if cmd == 'last' else len(found)
        for k, v in list(found.items())[-n:]:
            show(k, v)
    else:
        print(__doc__)
        return 2
    return 0


if __name__ == '__main__':
    import server
    sys.exit(main(sys.argv[1:], server.folders()[1] / 'trace'))
