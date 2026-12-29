"""Which folders on which computers are the same project (issue #220).

Each helper lists the folders it has projects in and names what each is a copy of with a key (agent/sb.py
rpc_projects): `r:` a hash of where its git remote `origin` is. A folder without one gets a key of its own here (`f:`),
since nothing says two of those are the same. An address never gets here.

One key is one project, so two clones are together wherever they are, and a fork or another repo with the same name is
not. A folder without an origin that has another project's name is only suggested (`maybe_same`). A wrong join is worse
than a missing one, so what isn't sure stays apart: only the user can put two origins in one project, and what was taken
apart is never joined again by itself, also when both get the same origin. The user's own changes always win and are
kept in projects.json in the settings folder. Nothing is written over one that can't be opened:

  alias  {key: project}               every copy with this key is in this project
  pins   [[machine, folder, project]]  this one copy is
  added  [[machine, folder]]           folders the user made a project
  apart  [[project, project]]          not the same, so not suggested again
  joins  [{to, of, alias, pins, apart}]  what each join changed, as it was before, so it can be undone
  moves  [[[machine, folder], [..]]]   joined once because a chat moved between them
  left   [{project, machine, folder, origin, at}]  folders that went to another project because their origin changed

A project's id is made from its key, so it is the same after a lost file or on another home computer. It stays when a
folder gets its first origin. One made up here (`made`) is forgotten when nothing is in it anymore. Others ask
`project_of(machine, folder)` and `copies(project)`.

Nobody has looked at what is in the copies: not whether they hold the same files, nor whether work in one is committed or
pushed. Whoever needs that has to ask git when the user acts (#224), and no screen may say or suggest it before.
"""
import copy, hashlib, itertools, json, os, re, threading, time, uuid
from concurrent.futures import ThreadPoolExecutor, wait
from pathlib import Path

import durable

EVERY, RETRY, SOON = 15 * 60, 5 * 60, 60
CALL_S = 45  # the helper stops looking after 25 s
FEATURE = 'projects'
SHOWN = ('folder', 'git', 'branch', 'chat_at', 'worktree_of', 'unread')
JOINS = 50  # how many joins can be undone, and folders that left are kept
GONE_MAX = 200  # max missing folders remembered per computer for _moved comparison (#517)
GONE_DAYS = 90 * 86400  # how long a missing folder's last row is kept
GONE_KEEP = ('folder', 'key', 'label', 'unread', 'worktree_of', 'gone_at')
CFG = dict(auto=dict, alias=dict, pins=list, added=list, removed=list, apart=list, joins=list, moves=list, left=list)


def inspect_copies(app, pairs, timeout):
    """Read-only Git checks share one deadline, including time waiting for a worker."""
    if not pairs:
        return {}
    until = time.monotonic() + timeout
    late = {'known': False, 'reason': 'Checking this copy took too long. Try again.'}

    def inspect(machine, folder):
        remaining = until - time.monotonic()
        if remaining < 1:
            return late
        try:
            got = app._call(machine, {'verb': 'project_status', 'folder': folder}, timeout=remaining)
        except Exception as e:
            return {'known': False, 'reason': str(e)}
        if (not isinstance(got, dict) or got.get('ok') is not True or got.get('folder', folder) != folder
                or (got.get('known') is True and type(got.get('git')) is not bool)
                or (got.get('known') is True and got.get('git') is True
                    and (type(got.get('dirty')) is not bool
                         or not isinstance(got.get('commit'), (str, type(None)))
                         or not isinstance(got.get('branch'), (str, type(None)))))):
            return {'known': False, 'reason': 'Could not check this copy. Try again.'}
        return dict(got, known=got.get('known') is True)

    pool = ThreadPoolExecutor(max_workers=min(8, len(pairs)))
    try:
        try:
            calls = {pair: pool.submit(inspect, *pair) for pair in pairs}
        except RuntimeError:
            return {pair: {'known': False, 'reason': 'Could not start the project check. Try again.'} for pair in pairs}
        done, _ = wait(calls.values(), timeout=max(0, until - time.monotonic()))
        return {pair: call.result() if call in done else late for pair, call in calls.items()}
    finally:
        pool.shutdown(wait=False, cancel_futures=True)


def natural(key):
    return 'p-' + hashlib.sha256(key.encode()).hexdigest()[:12]


def made():
    """An id for a project that has no key of its own. The n is in no natural() one: those can always come back."""
    return 'p-n' + uuid.uuid4().hex[:11]


def clean_folder(v):
    """A folder as the apps name it ('app', 'work/app', '~/app', '@Drive/app'), from either kind of slash. None: bad."""
    f = v.replace('\\', '/').rstrip('/') if isinstance(v, str) else ''
    if not f or len(f) > 1024 or f.startswith('/') or re.match(r'[A-Za-z]:', f) or '..' in f.split('/') or any(ord(c) < 32 for c in f):
        return None
    return f


class Projects:
    def __init__(self, app, cfg_dir, http_error):
        self.app, self.HttpError = app, http_error
        self.cfg_file, self.file = Path(cfg_dir) / 'projects.json', app.state_dir / 'projects_seen.json'
        self.lock = threading.RLock()
        self.fetch_locks = {}
        self.busy, self.tried, self._map, self._for = set(), {}, None, ()
        self.seen, self.mem = {}, durable.Memory(self.file, self._take)  # machine -> {'at', 'folders', 'error'}
        self.mem.open()

    def _take(self, d, status):
        self.seen, self._map = {k: v for k, v in (d or {}).items() if isinstance(v, dict)}, None

    # ---- the user's changes
    def cfg(self):
        d = durable.load(self.cfg_file, {}, dict, check=lambda d: all(isinstance(d.get(k, t()), t) for k, t in CFG.items()))[0]
        return {k: d.get(k, t()) for k, t in CFG.items()}

    def _shut(self):
        """Whether projects.json is there but can't be opened. A damaged one was put aside, so saving loses nothing."""
        self.cfg()
        return durable.unopened(self.cfg_file) or durable.broken(self.cfg_file) and os.path.lexists(self.cfg_file)

    def _unsure(self):
        """Whether the user's changes are lost or can't be read. Then nothing is changed that the user didn't ask for."""
        return self._shut() or durable.broken(self.cfg_file)

    def _save(self, path, d):
        durable.put(path, json.dumps(d, indent=1), tmp=path.with_name(f'{path.name}.{os.getpid()}.{threading.get_ident()}.tmp'),
                    keep_bak=True, force=True)
        self._map = None

    def _keep(self, c):
        """Saves the user's changes, without what was said of projects nothing can be in again, or said twice."""
        used = {*c['alias'].values(), *(p for _, _, p in c['pins'])}
        for j in c['joins']:
            used.update((j['to'], *j['of'], *j['alias'].values(), *(p for _, _, p in j['pins'])))
        for x in (c, *c['joins']):
            x['apart'] = list({frozenset(y): y for y in x['apart'] if all(p in used or not p.startswith('p-n') for p in y)}.values())
        self._save(self.cfg_file, c)

    # ---- putting copies together
    def _fold(self, machine, folder):
        """A folder as its computer compares names."""
        return folder if (self.app.fleet.machines.get(machine) or {}).get('os') == 'linux' else folder.casefold()

    def _key(self, machine, row):
        return row.get('key') or f'f:{machine}:{self._fold(machine, row.get("worktree_of") or row["folder"])}'

    def _rows(self):
        """[(machine, row)] of the computers that are still here."""
        return [(m, r) for m in self.app.fleet.machines for r in (self.seen.get(m) or {}).get('folders') or []
                if isinstance(r, dict) and isinstance(r.get('folder'), str)]

    def _placer(self, c):
        """What says which project a row is in."""
        pins = {(m, self._fold(m, f)): p for m, f, p in c['pins']}

        def of(m, r):
            key = self._key(m, r)
            return pins.get((m, self._fold(m, r.get('worktree_of') or r['folder']))) or c['alias'].get(key) or natural(key)
        return of

    def _origins(self, c, project, rows=None):
        """The origins of a project's copies, also of copies that are gone. None in it: a copy whose origin couldn't be
        read. rows: the copies to look at, when not all that are known."""
        of = self._placer(c)
        rows = [r for m, r in (self._rows() if rows is None else rows) if of(m, r) == project]
        return ({r['key'] for r in rows if r.get('key')} | {k for k, p in c['alias'].items() if p == project and k.startswith('r:')}
                | {None for r in rows if r.get('unread') and not r.get('key')})

    def table(self):
        """{(machine, folder): (project, row)}, worked out again only after something changed."""
        with self.lock:
            if self._map is None or self._for != tuple(self.app.fleet.machines):
                c, out = self.cfg(), {}
                of = self._placer(c)
                added = {(m, self._fold(m, f)) for m, f in c['added']}
                removed = {(m, self._fold(m, f)) for m, f in c['removed']}
                for m, r in self._rows():
                    f = self._fold(m, r['folder'])
                    if not r.get('git') and (
                        (m, f) in removed
                        or ((m, f) not in added and any((m, a) in removed for a in _above(f)))
                        or any((m, a) in added for a in _above(f))
                    ):
                        continue  # removed by the user (or under a removed folder), or a subfolder of an added project
                    out[(m, f)] = (of(m, r), r)
                self._map, self._for = out, tuple(self.app.fleet.machines)
            return self._map

    def project_of(self, machine, folder, table=None):
        """The project a folder on a computer is in, itself or as part of it, or None."""
        if not isinstance(folder, str):
            return None
        t = self.table() if table is None else table
        if not t:
            return None
        f = self._fold(machine, folder.replace('\\', '/'))
        return next((t[(machine, x)][0] for x in [f, *_above(f)] if (machine, x) in t), None)

    def copies(self, project):
        """Every known copy of a project, the one with the newest chat first."""
        return self._copies((m, r) for (m, _), (p, r) in self.table().items() if p == project)

    def _copies(self, rows):
        out = [dict({k: r.get(k) for k in SHOWN}, machine=m, label=self.app._label(m), seen=(self.seen.get(m) or {}).get('at'),
                    online=bool((self.app.fleet.state.get(m) or {}).get('online')))
               for m, r in rows]
        return sorted(out, key=lambda c: (-(c['chat_at'] or 0), c['machine'], c['folder']))

    def view(self):
        by = {}
        for (m, _), (p, r) in self.table().items():
            by.setdefault(p, []).append((m, r))
        c = self.cfg()
        apart = {frozenset(x) for x in c['apart']}
        out, names, folders = [], {}, {}
        for p, rows in by.items():
            m, r = min(rows, key=lambda x: (natural(self._key(*x)) != p, not x[1].get('label'), bool(x[1].get('worktree_of')), x[0], x[1]['folder']))
            name = (r.get('label') or r['folder']).rsplit('/', 1)[-1] or self.app._label(m)
            copies = self._copies(rows)
            out.append({'id': p, 'auto': c['auto'].get(p), 'name': name, 'where': r.get('label') or f'{r["folder"]} on {self.app._label(m)}', 'git': any(x['git'] for x in copies),
                        'copies': copies, 'maybe_same': [], 'can_undo': bool(self._last(c, p, rows)), 'left': self._left(c, p)})
            for _, x in rows:
                if not x.get('label') and not x.get('worktree_of'):
                    leaf = x['folder'].rsplit('/', 1)[-1].casefold()
                    names.setdefault(leaf, set()).add(p)
                    folders.setdefault(p, set()).add(leaf)
        matches = {p: set() for p in by}
        for q in out:
            p = q['id']
            on = {c['machine'] for c in q['copies']}
            for leaf in folders.get(p, set()) | {q['name'].casefold()}:
                for other in names.get(leaf, ()):
                    if on.isdisjoint(m for m, _ in by[other]) and frozenset((p, other)) not in apart:
                        matches[p].add(other)
                        matches[other].add(p)
        for q in out:
            q['maybe_same'] = sorted(matches[q['id']])
        out.sort(key=lambda q: (-(q['copies'][0]['chat_at'] or 0), q['name'].casefold(), q['id']))
        return {'ok': True, 'projects': out,
                'computers': {m: {'at': (self.seen.get(m) or {}).get('at'), 'error': (self.seen.get(m) or {}).get('error'),
                                  'cut': bool((self.seen.get(m) or {}).get('cut'))}  # it has more folders than it lists
                              for m in self.app.fleet.machines}}

    def _left(self, c, project):
        """The folders that left a project by themselves, and where they are now."""
        now = [(x, self.project_of(x['machine'], x['folder'])) for x in c['left'] if x['project'] == project]
        return [{'machine': x['machine'], 'label': self.app._label(x['machine']), 'folder': x['folder'], 'origin': x['origin'], 'at': x['at'],
                 'project': p} for x, p in now if p not in (None, project)]

    def decorate(self, snap):
        t = self.table()
        for m in snap['machines']:
            name = m['name']
            for s in m.get('sessions') or []:
                s['project'] = self.project_of(name, s.get('folder'), table=t) if t else None
        grouped = {}
        for (m, _), (pid, r) in t.items():
            grouped.setdefault(pid, []).append((m, r))
        by_p = {}
        for pid, rows in grouped.items():
            cm, cr = min(rows, key=lambda x: (natural(self._key(*x)) != pid, not x[1].get('label'),
                                              bool(x[1].get('worktree_of')), x[0], x[1]['folder']))
            name = (cr.get('label') or cr['folder']).rsplit('/', 1)[-1] or (self.app._label(cm) if hasattr(self.app, '_label') else cm)
            copies = []
            for m, r in rows:
                folder = r.get('folder') or ''
                label = self.app._label(m) if hasattr(self.app, '_label') else m
                copies.append({'machine': m, 'label': label, 'folder': folder})
            copies.sort(key=lambda c: (c['label'].lower(), c['folder'].lower()))
            by_p[pid] = {'id': pid, 'name': name, 'copies': copies}
        snap['projects'] = sorted(by_p.values(), key=lambda p: (p['name'].lower(), p['id']))

    # ---- asking the computers
    def _able(self, name):
        st = self.app.fleet.state.get(name) or {}
        return bool(st.get('online')) and FEATURE in (st.get('features') or [])

    def refresh(self, machines, force=False, wait=None):
        """Ask the computers that were not asked for a while, or have a chat in a folder nobody has looked at."""
        now, ts = self.app.clock(), []
        for m in machines:
            n = m['name']
            if not self._able(n):
                continue
            with self.lock:
                asked = (self.seen.get(n) or {}).get('asked') or 0
                if n in self.busy or (not force and now - asked < SOON):
                    continue
                tried = self.tried.get(n, set())
            here = _chat_folders(m)
            if not force and now - asked < EVERY:
                candidates = here - tried
                if not candidates:
                    continue
                table = self.table()
                if all(self.project_of(n, f, table) is not None for f in candidates):
                    continue
            with self.lock:
                if n in self.busy or (not force and ((self.seen.get(n) or {}).get('asked') or 0) != asked):
                    continue
                self.busy.add(n)
                self.tried[n] = here
            t = threading.Thread(target=self._refresh_one, args=(n,), daemon=True)
            try:
                t.start()
            except RuntimeError:
                with self.lock:
                    self.busy.discard(n)
                raise
            ts.append(t)
        end = time.time() + (wait or 0)
        for t in ts if wait else ():
            t.join(max(0, end - time.time()))

    def _refresh_one(self, name):
        try:
            self.fetch(name)
        finally:
            with self.lock:
                self.busy.discard(name)

    def _fetch_gate(self, name):
        with self.lock:
            return self.fetch_locks.setdefault(name, threading.RLock())

    def fetch(self, name, also=()):
        with self._fetch_gate(name):
            return self._fetch(name, also)

    def _fetch(self, name, also):
        now = self.app.clock()
        c = self.cfg()
        mine = {f for m, f in c['added'] if m == name} | set(also)
        drop = {self._fold(name, f) for m, f in c['removed'] if m == name} - {self._fold(name, f) for f in also}
        # Only the helper can tell whether a nested chat has its own Git checkout.
        # Filter non-Git descendants in table() once we know.
        chats = {f for f in _chat_folders(self.app.fleet.state.get(name) or {}) if self._fold(name, f) not in drop}
        candidates = sorted(mine) + sorted(chats - mine)
        want = candidates[:200]
        try:
            r = self.app._call(name, {'verb': 'projects', 'folders': want}, timeout=CALL_S)
            rows = r.get('folders')
            if not isinstance(rows, list) or not all(isinstance(x, dict) and isinstance(x.get('folder'), str) for x in rows):
                raise ValueError('The computer returned an incomplete project list.')
            err = None
        except Exception as e:
            r, rows, err = {}, None, str(e)[:200]
        with self.lock:
            if not self.mem.open():
                return err  # dropped: the computer is asked again after the next poll
            old = self.seen.get(name) or {}
            if rows is None:
                rec = dict(old, asked=now - EVERY + RETRY, error=err)
            else:
                was_live = {self._fold(name, x['folder']): x for x in old.get('folders') or []
                            if isinstance(x, dict) and isinstance(x.get('folder'), str)}
                was_gone = {self._fold(name, x['folder']): x for x in old.get('gone') or []
                            if isinstance(x, dict) and isinstance(x.get('folder'), str)}
                was = {**was_gone, **was_live}
                got = {}
                for x in rows:
                    f = self._fold(name, x['folder'])
                    # Keep the last identity, but show that Git could not read the folder this time.
                    got[f] = dict(was_live[f], unread=True) if x.get('unread') and (was_live.get(f) or {}).get('key') else x
                if r.get('partial') or r.get('cut'):
                    got = {**was_live, **got}
                elif len(candidates) > len(want):
                    # A complete reply still says nothing about folders left out of the request.
                    for folder in candidates[len(want):]:
                        key = self._fold(name, folder)
                        if key in was_live:
                            got.setdefault(key, was_live[key])
                self._moved(name, was, got)
                # Keep the last row of missing folders (bounded and pruned) so one that returns with another project's
                # origin still compares against what the user took it apart from (#517).
                gone_rows = []
                for f, x in was_live.items():
                    if f not in got:
                        gone_rows.append({k: v for k, v in dict(x, gone_at=now).items() if k in GONE_KEEP})
                for f, x in was_gone.items():
                    if f not in got and f not in was_live and now - (x.get('gone_at') or 0) <= GONE_DAYS:
                        gone_rows.append({k: v for k, v in x.items() if k in GONE_KEEP})
                gone_rows.sort(key=lambda x: -(x.get('gone_at') or 0))
                gone_rows = gone_rows[:GONE_MAX]
                rec = {'at': now, 'asked': now, 'folders': list(got.values()), 'error': None,
                       'cut': bool(r.get('cut')) or len(candidates) > len(want),
                       **({'gone': gone_rows} if gone_rows else {})}
            self.seen[name] = rec
            self._map = None
            try:
                self.mem.save(self.seen)
            except OSError:
                pass  # asked again after the next start
        return err

    def _moved(self, name, was, got):
        """What becomes of a folder whose origin changed. With its first one it stays the project it was, unless that
        origin is already known as another project, or its project has one: then it goes there, or is on its own. With another
        one it always leaves: it may be a fork now. It never goes to a project the user took apart from the one it was in."""
        if self._unsure():
            return
        c, changed = self.cfg(), False
        known = {x['key'] for _, x in self._rows() if x.get('key')}
        there = [(m, x) for m, x in self._rows() if m != name]
        for f, x in got.items():
            o = was.get(f)
            if not o and x.get('key') and not x.get('worktree_of'):
                # projects_seen.json may have been lost: check against what the folder would be without an origin (#517).
                bare = {'folder': x['folder']}
                p_bare, q_now = self._placer(c)(name, bare), self._placer(c)(name, x)
                if q_now != p_bare and _told(c, p_bare, q_now):
                    o = bare
            if not o or x.get('worktree_of') or self._key(name, o) == self._key(name, x):
                continue
            old, new, has = self._key(name, o), self._key(name, x), bool(x.get('key'))
            rest = there + [(name, r) for g, r in got.items() if f not in (g, self._fold(name, r.get('worktree_of') or ''))]
            p, changed = self._placer(c)(name, o), True
            others = self._origins(c, p, rest) - {new}
            first = has and not old.startswith('r:')
            pinned = [y for y in c['pins'] if y[0] == name and self._fold(name, y[1]) == f]
            if first and not o.get('unread') and not others and new not in known and new not in c['alias'] \
                    and not _told(c, p, natural(new)):
                c['alias'][new] = p
                for j in c['joins']:  # undoing a join takes the folder along
                    if old in j['alias']:
                        j['alias'][new] = j['alias'][old] or natural(old)
            elif has and (not first or others):  # one whose origin was only taken off stays where the user put it
                c['pins'] = [y for y in c['pins'] if y not in pinned]
            q = self._placer(c)(name, x)
            if q != p and _told(c, p, q):
                q = p if first and not others else made()
                c['pins'].append([name, x['folder'], q])
            if has:
                known.add(new)
            of = self._placer(c)
            if q != p:  # what the user took apart from the folder's old project is apart from its new one too
                _apart_too(c, p, q)
            mine = [y for y in c['left'] if y['machine'] == name and self._fold(name, y['folder']) == f]
            c['left'] = [y for y in c['left'] if y not in mine]
            if q != p and not any(y['project'] == p for y in mine) and any(of(m, r) == p for m, r in rest):
                mine.append({'project': p})
            c['left'] = (c['left'] + [{'project': y['project'], 'machine': name, 'folder': x['folder'], 'origin': x.get('label'), 'at': self.app.clock()}
                                      for y in mine if y['project'] != q])[-JOINS:]
        if changed:
            self._keep(c)

    # ---- routes
    def get(self, path, query=None):
        if path == '/api/projects':
            return self.view()
        if path == '/api/projects/status':
            pid = ((query or {}).get('project') or [''])[0]
            return self.status(pid)
        return None

    def post(self, path, body):
        """POST /api/projects: {op: 'join', projects: [keep, other, ...]}, {op: 'undo', project} (the last
        join into it), {op: 'split', project, copies: [{machine,
        folder}]}, {op: 'apart', projects: [a, b]}, {op: 'add' | 'remove', machine, folder}, {op: 'refresh'},
        {op: 'status', project}. Answers with the projects as they are now (or on-demand copy status for 'status')."""
        if path != '/api/projects':
            return None
        op = body.get('op')
        if op == 'status':
            return self.status(body.get('project'))
        if op in ('join', 'undo', 'apart', 'split', 'auto'):
            with self.lock:
                self._writable()
                out = getattr(self, '_' + op)(body)
        elif op in ('add', 'remove'):
            out = self._folder(op, body)
        elif op == 'refresh':
            out = self.refresh(self.app.fleet.snapshot()['machines'], force=True, wait=30)
        else:
            self._bad('unknown op')
        self.app.bump()
        return dict(self.view(), **(out or {}))

    def _bad(self, msg, code=400):
        raise self.HttpError(code, msg)

    def status(self, project_id):
        """On-demand branch, commit and uncommitted state of every copy of one project (#220).
        Never runs in background polls; offline or unreadable copies report known=False instead of clean."""
        if not isinstance(project_id, str) or not project_id:
            self._bad('project is required')
        rows = [(m, r) for (m, _), (p, r) in self.table().items() if p == project_id]
        if not rows:
            self._bad("That project isn't there anymore.", 404)
        copies, pending = [], {}
        for m, r in sorted(rows, key=lambda x: (x[0], x[1]['folder'])):
            folder = r['folder']
            st = (self.app.fleet.state.get(m) or {}) if hasattr(self.app, 'fleet') else {}
            label = self.app._label(m) if hasattr(self.app, '_label') else m
            if st and (st.get('online') is False or st.get('ok') is False):
                copies.append({'machine': m, 'folder': folder, 'known': False, 'reason': f'{label} is offline right now.'})
                continue
            feats = st.get('features')
            if isinstance(feats, list) and 'workspace_snap' not in feats:
                copies.append({'machine': m, 'folder': folder, 'known': False,
                               'reason': f'Update Switchboard on {label} to check project status.'})
                continue
            pending[m, folder] = entry = {'machine': m, 'folder': folder}
            copies.append(entry)
        for pair, got in inspect_copies(self.app, pending, timeout=25).items():
            entry = pending[pair]
            entry.update(known=got['known'], git=got.get('git'))
            for k in ('branch', 'detached', 'unborn', 'commit', 'short_commit', 'dirty', 'staged', 'unstaged', 'untracked', 'ahead', 'behind', 'reason'):
                if got.get(k) is not None:
                    entry[k] = got[k]
        git_copies = [c for c in copies if c.get('git') is True]
        if any(not c.get('known') for c in copies) or not git_copies or len(git_copies) != len(copies):
            same_commit = None
        else:
            commits = {c.get('commit') for c in git_copies}
            same_commit = len(commits) == 1 and None not in commits and not any(c.get('dirty') for c in git_copies)
        return {'ok': True, 'project': project_id, 'copies': copies, 'same_commit': same_commit}

    def _writable(self):
        if self._shut():
            self._bad("Switchboard can't open projects.json on the home computer, so it left your projects as they are.", 503)

    def _ids(self, body):
        ids = body.get('projects')
        if not isinstance(ids, list) or len(ids) < 2 or not all(isinstance(p, str) for p in ids) or len(set(ids)) != len(ids):
            self._bad('Pick two or more projects.')
        if set(ids) - {p for p, _ in self.table().values()}:
            self._bad("That project isn't there anymore.", 404)
        return ids

    def _auto(self, body):
        project = body.get('project')
        if not isinstance(project, str) or not self.copies(project):
            self._bad('Reload the project list before picking a computer.')
        cfg = self.cfg()
        if 'machine' not in body:
            cfg['auto'].pop(project, None)
        else:
            target = [body.get('machine'), body.get('folder')]
            if not any([c['machine'], c['folder']] == target and not c.get('unread') for c in self.copies(project)):
                self._bad('Pick a readable folder on this project.')
            cfg['auto'][project] = target
        self._keep(cfg)

    def auto_copy(self, folder):
        """Only an explicit folder can identify a project. Never infer a rule from the prompt."""
        if not folder:
            return None
        with self.lock:
            rules = self.cfg()['auto']
            if not rules:
                return None
            projects = {p for (m, f), (p, _) in self.table().items() if f == self._fold(m, folder)}
            if not projects.intersection(rules):
                return None
            if len(projects) != 1:
                self._bad('This folder names several projects. Pick a computer instead of Auto.')
            project = next(iter(projects))
            target = rules[project]
            for copy in self.copies(project):
                if target == [copy['machine'], copy['folder']] and not copy.get('unread'):
                    return tuple(target)
            self._bad('The folder picked for Auto is missing or unreadable. Check Settings > Projects.')

    def _join(self, body):
        keep, *rest = self._ids(body)
        c = self.cfg()
        self._merge(c, keep, rest)
        self._keep(c)
        return {'project': keep}

    def _merge(self, c, keep, rest):
        """Everything in the projects `rest` goes into `keep`, and `joins` gets how it was."""
        pinned = {(m, self._fold(m, f)) for m, f, _ in c['pins']}
        keys = {self._key(m, r): None for (m, _), (p, r) in self.table().items()
                if (p in rest or p == keep and r.get('key') and r['key'] not in c['alias'])  # keep's origin: known for good
                and (m, self._fold(m, r.get('worktree_of') or r['folder'])) not in pinned}
        keys.update({k: p for k, p in c['alias'].items() if p in rest})
        ids, to = {keep, *rest}, lambda p: keep if p in rest else p
        c['left'] = [dict(x, project=to(x['project'])) for x in c['left']
                     if not (x['project'] in ids and self.project_of(x['machine'], x['folder']) in ids)]  # it is back
        c['joins'] = (c['joins'] + [{'to': keep, 'of': list(rest), 'alias': keys, 'pins': [x for x in c['pins'] if x[2] in rest],
                                     'apart': [x for x in c['apart'] if set(x) & set(rest)]}])[-JOINS:]
        c['alias'].update({k: keep for k in keys})
        c['pins'] = [[m, f, to(p)] for m, f, p in c['pins']]
        c['apart'] = [x for x in ([to(a), to(b)] for a, b in c['apart']) if x[0] != x[1]]

    def _last(self, c, project, rows):
        """The last join into a project that an undo would still change something of. rows: its copies. A folder that left
        since is not there to be taken apart."""
        for j in reversed(c['joins']):
            if j['to'] == project:
                d = copy.deepcopy(c)
                self._undone(d, j)
                of = self._placer(d)
                if any(of(m, r) != project for m, r in rows):
                    return j

    def _undo(self, body):
        """The last join into a project, taken back. What the user has moved elsewhere since stays there. They are not the
        same then, so nothing but the user joins them again."""
        c, to = self.cfg(), body.get('project')
        j = self._last(c, to, [(m, r) for (m, _), (p, r) in self.table().items() if p == to])
        if j is None:
            self._bad("There's nothing to undo here.", 404)
        self._undone(c, j)
        self._keep(c)
        return {'project': to}

    def _undone(self, c, j):
        to = j['to']
        c['joins'].remove(j)
        for k, was in j['alias'].items():
            if c['alias'].get(k) == to:
                c['alias'].pop(k) if was is None else c['alias'].update({k: was})
        was = {(m, self._fold(m, f)): p for m, f, p in j['pins']}
        c['pins'] = [[m, f, was.get((m, self._fold(m, f)), p) if p == to else p] for m, f, p in c['pins']]
        for p in j['of']:
            _apart_too(c, to, p)
        c['apart'] += [x for x in [*j['apart'], *(list(y) for y in itertools.combinations([to, *j['of']], 2))] if not _told(c, *x)]

    def moved(self, src, src_folder, dst, dst_folder):
        """A chat carried on in another computer's folder. When that has the same name and one of the two has no origin,
        nothing else could say they are the same project, so the move does. The user can undo it. Not when both projects have
        an origin, one of them couldn't be read, or a move joined these two folders before."""
        ends = [(m, clean_folder(f)) for m, f in ((src, src_folder), (dst, dst_folder))]
        if not all(f and m in self.app.fleet.machines for m, f in ends):
            return
        for m, f in ends:
            if (m, self._fold(m, f)) not in self.table() and self._able(m):
                self.fetch(m, [f])  # made for this chat, most likely
        with self.lock:
            (a, ra), (b, rb) = (self.table().get((m, self._fold(m, f))) or (None, None) for m, f in ends)
            c, pair = self.cfg(), [[m, self._fold(m, f)] for m, f in ends]
            if self._unsure() or not a or not b or a == b or pair in c['moves'] or pair[::-1] in c['moves'] or _told(c, a, b) \
                    or ra['folder'].rsplit('/', 1)[-1].casefold() != rb['folder'].rsplit('/', 1)[-1].casefold():
                return
            oa, ob = self._origins(c, a), self._origins(c, b)
            if oa and ob or None in oa | ob:
                return
            keep, other = (b, a) if ob else (a, b)
            self._merge(c, keep, [other])
            c['moves'].append(pair)
            self._keep(c)

    def _apart(self, body):
        ids, c = self._ids(body), self.cfg()
        c['apart'] += [[ids[0], p] for p in ids[1:]]
        c['left'] = [x for x in c['left'] if {x['project'], self.project_of(x['machine'], x['folder'])} not in [{ids[0], p} for p in ids[1:]]]
        self._keep(c)

    def _split(self, body):
        """The picked copies become a project of their own, with their worktrees. When they are all the copies of one
        remote, a copy made later goes with them too."""
        project, picked = body.get('project'), body.get('copies')
        if not isinstance(picked, list) or not all(isinstance(x, dict) and isinstance(x.get('machine'), str) and isinstance(x.get('folder'), str) for x in picked):
            self._bad('Pick the copies to split off.')
        rows = {(m, f): r for (m, f), (p, r) in self.table().items() if p == project}
        mains = {k: r for k, r in rows.items() if not r.get('worktree_of') or (k[0], self._fold(k[0], r['worktree_of'])) not in rows}
        want = set()
        for x in picked:
            k = (x['machine'], self._fold(x['machine'], x['folder'].replace('\\', '/')))
            if k not in rows:
                self._bad("That copy isn't in this project.", 404)
            want.add(k if k in mains else (k[0], self._fold(k[0], rows[k]['worktree_of'])))
        if not want or want == set(mains):
            self._bad('Pick some of the copies, not all of them.')
        c, new = self.cfg(), made()
        c['pins'] = [x for x in c['pins'] if (x[0], self._fold(x[0], x[1])) not in want]
        keys = {k: self._key(k[0], r) for k, r in mains.items()}
        for k in want:
            if any(keys[o] == keys[k] for o in mains if o not in want):
                c['pins'].append([k[0], mains[k]['folder'], new])
            else:
                c['alias'][keys[k]] = new
        _apart_too(c, project, new)
        c['apart'].append([project, new])
        self._keep(c)
        return {'project': new}

    def _folder(self, op, body):
        """A folder that is not in git, made a project by the user or taken off the list again."""
        name = self.app._machine(body.get('machine') if isinstance(body.get('machine'), str) else '')
        f = clean_folder(body.get('folder'))
        if not f:
            self._bad("Name a folder the way Switchboard shows it, like work/notes.")
        with self._fetch_gate(name):
            return self._edit_folder(name, f, op)

    def _edit_folder(self, name, f, op):
        self._writable()
        same = lambda x: x[0] == name and self._fold(name, x[1]) == self._fold(name, f)
        if op == 'add':
            if not self._able(name):
                self._bad(f'{self.app._label(name)} is offline, or its Switchboard needs an update first.', 409)
            err = self.fetch(name, [f])
            if err:
                self._bad(err, 502)
            seen_rows = (self.seen.get(name) or {}).get('folders') or []
            if not any(self._fold(name, r.get('folder') or '') == self._fold(name, f) for r in seen_rows if isinstance(r, dict)):
                self._bad("Switchboard can't find that folder there.", 404)
        with self.lock:
            self._writable()
            c = self.cfg()
            c['added'] = [x for x in c['added'] if not same(x)] + ([[name, f]] if op == 'add' else [])
            c['removed'] = [x for x in c['removed'] if not same(x)] + ([[name, f]] if op == 'remove' else [])
            self._keep(c)
        if op == 'remove':
            if self._able(name):
                self.fetch(name)
            return None
        return {'project': self.project_of(name, f)}


def _told(c, a, b):
    """Whether two projects are not the same, the user said."""
    return [a, b] in c['apart'] or [b, a] in c['apart']


def _apart_too(c, old, new):
    """What the user took apart from a project is also apart from the one that comes out of it."""
    for z in [b if a == old else a for a, b in c['apart'] if a != b and old in (a, b)]:
        if z != new and not _told(c, new, z):
            c['apart'].append([new, z])


def _chat_folders(m):
    return {s['folder'] for s in m.get('sessions') or [] if isinstance(s.get('folder'), str) and s['folder']}


def _above(f):
    """The folders a folder is in, nearest first, down to the first one named."""
    parts = f.split('/')
    return ['/'.join(parts[:i]) for i in range(len(parts) - 1, 0, -1) if parts[:i] != ['~']]
